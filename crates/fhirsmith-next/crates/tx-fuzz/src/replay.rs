//! Reproducible comparison inputs. Only non-exact cases retain a capture.
//! A capture may contain session identifiers. Keep run artifacts local.
use crate::comparator::{CompareOptions, compare_responses};
use crate::stateful::{mask_response, send_request};
use crate::types::{CaseRecord, FuzzCase, HttpResponse, Tier};
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, path::Path, time::Duration};

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Capture {
    pub case: FuzzCase,
    pub left: HttpResponse,
    pub right: HttpResponse,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub left_tokens: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub right_tokens: BTreeMap<String, String>,
}

#[derive(Serialize, Deserialize)]
struct Replay<T = Capture> {
    capture: T,
    tier: Tier,
    signature: String,
    allow_extra_properties: bool,
    js_sqlite_v2: bool,
}

pub(crate) fn save(dir: &Path, record: &CaseRecord, opts: CompareOptions) -> Result<(), String> {
    let (Some(capture), Some(file)) = (&record.capture, &record.replay_file) else {
        return Ok(());
    };
    use std::os::unix::fs::OpenOptionsExt;
    let path = dir.join(file);
    let mut out = std::io::BufWriter::new(
        std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&path)
            .map_err(|e| format!("{}: {e}", path.display()))?,
    );
    let replay = Replay {
        capture: capture.as_ref(),
        tier: record.tier,
        signature: record.signature.clone(),
        allow_extra_properties: opts.allow_extra_properties,
        js_sqlite_v2: opts.js_sqlite_v2,
    };
    serde_json::to_writer(&mut out, &replay).map_err(|e| e.to_string())?;
    std::io::Write::flush(&mut out).map_err(|e| e.to_string())
}

/// Offline by default. Live replay requires explicit release-specific base URLs.
pub async fn run(args: &[String]) -> Result<(), String> {
    let (file, live) = match args {
        [file] => (file, None),
        [file, flag, left, right] if flag == "--live" => (file, Some((left, right))),
        _ => {
            return Err(
                "usage: tx-fuzz replay CASE.json [--live LEFT_RELEASE_URL RIGHT_RELEASE_URL]"
                    .into(),
            );
        }
    };
    let saved: Replay =
        serde_json::from_slice(&std::fs::read(file).map_err(|e| format!("{file}: {e}"))?)
            .map_err(|e| format!("{file}: {e}"))?;
    let c = saved.capture;
    let (left, right) = if let Some((left, right)) = live {
        if !crate::generators::all_stateless_families()
            .iter()
            .any(|s| s.family == c.case.family)
        {
            return Err("session and concurrency captures support offline comparison only".into());
        }
        let client = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(Duration::from_secs(60))
            .build()
            .map_err(|e| e.to_string())?;
        tokio::join!(
            send_request(&client, left, &c.case),
            send_request(&client, right, &c.case)
        )
    } else {
        (
            mask_response(&c.left, &c.left_tokens),
            mask_response(&c.right, &c.right_tokens),
        )
    };
    let result = compare_responses(
        &c.case,
        &left,
        &right,
        &CompareOptions {
            allow_extra_properties: saved.allow_extra_properties,
            js_sqlite_v2: saved.js_sqlite_v2,
        },
    );
    println!(
        "{}",
        serde_json::to_string_pretty(&result).map_err(|e| e.to_string())?
    );
    if result.tier != saved.tier || result.signature != saved.signature {
        return Err(format!(
            "{} changed from {} to {}",
            c.case.case_id, saved.signature, result.signature
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::analysis::{RunMetadata, analyze_results};
    use crate::runner::write_run_artifacts;
    use crate::stateful::build_case_record;

    #[tokio::test]
    async fn replay_preserves_raw_inputs_and_flags() {
        let tmp = tempfile::tempdir().unwrap();
        let mut case = FuzzCase::get("../unsafe-id", "lookup", "raw", "r4", "/CodeSystem/$lookup");
        case.method = "POST".into();
        case.raw_body = Some(format!("{}<invalid>", " ".repeat(5000)));
        let left = HttpResponse {
            status: 200,
            raw_body: r#"{"x":1,"x":2}"#.into(),
            ..Default::default()
        };
        let right = HttpResponse {
            status: 200,
            raw_body: "a".repeat(1024),
            ..Default::default()
        };
        let opts = CompareOptions::with_extra_properties().with_js_sqlite_v2(true);
        let record = build_case_record(
            &case,
            &left,
            &right,
            compare_responses(&case, &left, &right, &opts),
        );
        let summary = analyze_results(
            std::slice::from_ref(&record),
            &[],
            &RunMetadata {
                allow_extra_properties: true,
                js_sqlite_v2: true,
                ..Default::default()
            },
        );
        write_run_artifacts(tmp.path(), &summary, &[record]).unwrap();
        let diffs: Vec<CaseRecord> =
            serde_json::from_slice(&std::fs::read(tmp.path().join("diffs.json")).unwrap()).unwrap();
        let file = tmp.path().join(diffs[0].replay_file.as_ref().unwrap());
        assert!(
            file.canonicalize()
                .unwrap()
                .starts_with(tmp.path().canonicalize().unwrap())
        );
        let saved: Replay = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
        assert_eq!(saved.capture.case.raw_body, case.raw_body);
        assert_eq!(saved.capture.left.raw_body, left.raw_body);
        assert_eq!(saved.capture.right.raw_body, right.raw_body);
        assert!(saved.allow_extra_properties && saved.js_sqlite_v2);
        run(&[file.to_string_lossy().into_owned()]).await.unwrap();
    }
}
