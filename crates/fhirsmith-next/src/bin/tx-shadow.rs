//! `tx-shadow` — Production/CI shadow-diff HTTP proxy for FHIR terminology servers.

use fhirsmith_next::shadow::{
    DEFAULT_MAX_BODY_BYTES, DEFAULT_MAX_IN_FLIGHT, DEFAULT_PRIMARY_TIMEOUT_MS,
    DEFAULT_QUEUE_CAPACITY, DEFAULT_SHADOW_TIMEOUT_MS, DEFAULT_SNIPPET_BYTES, ShadowConfig,
    parse_listen_addr, serve,
};
use std::error::Error;
use std::net::SocketAddr;
use std::path::PathBuf;

const DEFAULT_LISTEN: &str = "127.0.0.1:19740";

fn usage() -> String {
    format!(
        "Usage: tx-shadow --primary URL --shadow URL [OPTIONS]\n\
         \n\
         Proxies FHIR terminology HTTP traffic synchronously to --primary (returning\n\
         its response untouched) while asynchronously teeing a bounded copy to --shadow,\n\
         normalizing volatile FHIR fields, and logging diffs as NDJSON.\n\
         \n\
         Required:\n\
         \x20 --primary URL              Primary upstream base URL (e.g. http://127.0.0.1:3000)\n\
         \x20 --shadow URL               Shadow upstream base URL (e.g. http://127.0.0.1:19730)\n\
         \n\
         Options:\n\
         \x20 --listen ADDR              Bind address [default: {DEFAULT_LISTEN}]\n\
         \x20 --max-in-flight N          Max concurrent shadow requests [default: {DEFAULT_MAX_IN_FLIGHT}]\n\
         \x20 --queue-capacity N         Bounded shadow queue size; excess dropped [default: {DEFAULT_QUEUE_CAPACITY}]\n\
         \x20 --shadow-timeout-ms MS     Shadow request timeout in ms [default: {DEFAULT_SHADOW_TIMEOUT_MS}]\n\
         \x20 --primary-timeout-ms MS    Primary request timeout in ms [default: {DEFAULT_PRIMARY_TIMEOUT_MS}]\n\
         \x20 --max-body-bytes N         Max request / shadow body bytes [default: {DEFAULT_MAX_BODY_BYTES}]\n\
         \x20 --diff-log PATH            Append NDJSON diffs to PATH [default: stderr]\n\
         \x20 --ignore-metadata          Skip shadow comparison for /metadata endpoints\n\
         \x20 --snippet-bytes N          Max bytes per redacted diff snippet [default: {DEFAULT_SNIPPET_BYTES}]\n\
         \x20 -h, --help                 Show this help message and exit\n\
         \n\
         Operational endpoints:\n\
         \x20 GET /shadow/healthz        JSON liveness probe\n\
         \x20 GET /shadow/metrics        Prometheus text exposition metrics"
    )
}

struct CliArgs {
    listen: SocketAddr,
    config: ShadowConfig,
}

fn parse_args<I>(args: I) -> Result<Option<CliArgs>, String>
where
    I: IntoIterator<Item = String>,
{
    let mut iter = args.into_iter();
    let mut listen_raw = DEFAULT_LISTEN.to_owned();
    let mut primary: Option<String> = None;
    let mut shadow: Option<String> = None;
    let mut max_in_flight = DEFAULT_MAX_IN_FLIGHT;
    let mut queue_capacity = DEFAULT_QUEUE_CAPACITY;
    let mut shadow_timeout_ms = DEFAULT_SHADOW_TIMEOUT_MS;
    let mut primary_timeout_ms = DEFAULT_PRIMARY_TIMEOUT_MS;
    let mut max_body_bytes = DEFAULT_MAX_BODY_BYTES;
    let mut diff_log: Option<PathBuf> = None;
    let mut ignore_metadata = false;
    let mut snippet_bytes = DEFAULT_SNIPPET_BYTES;

    while let Some(arg) = iter.next() {
        if arg == "-h" || arg == "--help" {
            return Ok(None);
        }
        if arg == "--ignore-metadata" {
            ignore_metadata = true;
            continue;
        }
        let (flag, inline_val) = match arg.split_once('=') {
            Some((k, v)) => (k, Some(v.to_owned())),
            None => (arg.as_str(), None),
        };
        let next_val = |inline: Option<String>, it: &mut I::IntoIter| -> Result<String, String> {
            inline
                .or_else(|| it.next())
                .ok_or_else(|| format!("missing value for {flag}"))
        };
        match flag {
            "--listen" => listen_raw = next_val(inline_val, &mut iter)?,
            "--primary" => primary = Some(next_val(inline_val, &mut iter)?),
            "--shadow" => shadow = Some(next_val(inline_val, &mut iter)?),
            "--max-in-flight" => {
                let raw = next_val(inline_val, &mut iter)?;
                max_in_flight = raw
                    .parse()
                    .map_err(|e| format!("invalid --max-in-flight '{raw}': {e}"))?;
            }
            "--queue-capacity" => {
                let raw = next_val(inline_val, &mut iter)?;
                queue_capacity = raw
                    .parse()
                    .map_err(|e| format!("invalid --queue-capacity '{raw}': {e}"))?;
            }
            "--shadow-timeout-ms" => {
                let raw = next_val(inline_val, &mut iter)?;
                shadow_timeout_ms = raw
                    .parse()
                    .map_err(|e| format!("invalid --shadow-timeout-ms '{raw}': {e}"))?;
            }
            "--primary-timeout-ms" => {
                let raw = next_val(inline_val, &mut iter)?;
                primary_timeout_ms = raw
                    .parse()
                    .map_err(|e| format!("invalid --primary-timeout-ms '{raw}': {e}"))?;
            }
            "--max-body-bytes" => {
                let raw = next_val(inline_val, &mut iter)?;
                max_body_bytes = raw
                    .parse()
                    .map_err(|e| format!("invalid --max-body-bytes '{raw}': {e}"))?;
            }
            "--diff-log" => {
                let raw = next_val(inline_val, &mut iter)?;
                diff_log = Some(PathBuf::from(raw));
            }
            "--snippet-bytes" => {
                let raw = next_val(inline_val, &mut iter)?;
                snippet_bytes = raw
                    .parse()
                    .map_err(|e| format!("invalid --snippet-bytes '{raw}': {e}"))?;
            }
            _ => return Err(format!("unknown argument: {arg}")),
        }
    }

    let primary_url = primary.ok_or_else(|| "missing required --primary URL".to_owned())?;
    let shadow_url = shadow.ok_or_else(|| "missing required --shadow URL".to_owned())?;
    let listen = parse_listen_addr(&listen_raw)?;

    let mut config = ShadowConfig::new(primary_url, shadow_url);
    config.max_in_flight = max_in_flight;
    config.queue_capacity = queue_capacity;
    config.shadow_timeout_ms = shadow_timeout_ms;
    config.primary_timeout_ms = primary_timeout_ms;
    config.max_body_bytes = max_body_bytes;
    config.diff_log = diff_log;
    config.ignore_metadata = ignore_metadata;
    config.snippet_bytes = snippet_bytes;
    config.validate()?;

    Ok(Some(CliArgs { listen, config }))
}

async fn shutdown_signal() {
    #[cfg(unix)]
    if let Ok(mut terminate) =
        tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
    {
        tokio::select! {
            _ = tokio::signal::ctrl_c() => {}
            _ = terminate.recv() => {}
        }
        return;
    }
    let _ = tokio::signal::ctrl_c().await;
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn Error>> {
    let parsed = match parse_args(std::env::args().skip(1)) {
        Ok(Some(args)) => args,
        Ok(None) => {
            println!("{}", usage());
            return Ok(());
        }
        Err(msg) => {
            eprintln!("error: {msg}\n\n{}", usage());
            std::process::exit(2);
        }
    };

    let listener = tokio::net::TcpListener::bind(parsed.listen).await?;
    let bound = listener.local_addr()?;
    eprintln!(
        "tx-shadow listening on http://{bound} -> primary={} shadow={} (max_in_flight={}, queue_capacity={}, shadow_timeout_ms={}, ignore_metadata={})",
        parsed.config.primary_url,
        parsed.config.shadow_url,
        parsed.config.max_in_flight,
        parsed.config.queue_capacity,
        parsed.config.shadow_timeout_ms,
        parsed.config.ignore_metadata,
    );

    serve(listener, parsed.config, shutdown_signal()).await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_cli_flags_and_equals_form() {
        let parsed = parse_args([
            "--listen=127.0.0.1:28080".to_owned(),
            "--primary".to_owned(),
            "http://127.0.0.1:3000".to_owned(),
            "--shadow=http://127.0.0.1:19730".to_owned(),
            "--max-in-flight".to_owned(),
            "16".to_owned(),
            "--queue-capacity".to_owned(),
            "64".to_owned(),
            "--shadow-timeout-ms".to_owned(),
            "2500".to_owned(),
            "--max-body-bytes".to_owned(),
            "1048576".to_owned(),
            "--diff-log".to_owned(),
            "/tmp/diffs.ndjson".to_owned(),
            "--ignore-metadata".to_owned(),
            "--snippet-bytes".to_owned(),
            "512".to_owned(),
        ])
        .expect("parse args")
        .expect("not help");

        assert_eq!(parsed.listen, "127.0.0.1:28080".parse().unwrap());
        assert_eq!(parsed.config.primary_url, "http://127.0.0.1:3000");
        assert_eq!(parsed.config.shadow_url, "http://127.0.0.1:19730");
        assert_eq!(parsed.config.max_in_flight, 16);
        assert_eq!(parsed.config.queue_capacity, 64);
        assert_eq!(parsed.config.shadow_timeout_ms, 2500);
        assert_eq!(parsed.config.max_body_bytes, 1_048_576);
        assert_eq!(
            parsed.config.diff_log,
            Some(PathBuf::from("/tmp/diffs.ndjson"))
        );
        assert!(parsed.config.ignore_metadata);
        assert_eq!(parsed.config.snippet_bytes, 512);
    }

    #[test]
    fn help_returns_none_and_missing_required_errors() {
        assert!(parse_args(["--help".to_owned()]).unwrap().is_none());
        assert!(parse_args(["--primary".to_owned(), "http://127.0.0.1:3000".to_owned()]).is_err());
    }
}
