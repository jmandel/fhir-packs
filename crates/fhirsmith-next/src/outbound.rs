//! Shared outbound HTTP transport, SSRF protection, and lazy process-wide async I/O runtime.
//!
//! Used by remote terminology providers (`ecosystem`, `ocl`, and `hgvs`) so SSRF IP/DNS
//! filtering, manual redirect handling, credential isolation, streaming byte caps, and
//! cancellable sync-to-async bridging live in one canonical place.

use crate::TxError;
use reqwest::header::{CONTENT_TYPE, HeaderMap};
use reqwest::{Client, Url};
use std::net::{IpAddr, SocketAddr};
use std::sync::{LazyLock, Mutex, MutexGuard, mpsc};
use std::time::{Duration, Instant};

/// Cap upfront `Vec::with_capacity` so a spoofed `Content-Length` cannot force a giant allocation.
pub const MAX_PREALLOC_BYTES: usize = 64 * 1024;

/// Maximum redirect hops followed by [`send_with_redirects`].
pub const MAX_REDIRECTS: usize = 5;

/// Marker string included in SSRF error messages so callers can reliably distinguish SSRF blocks
/// from transient network errors across reqwest error chains.
pub const SSRF_BLOCK_MARKER: &str = "Blocked request to non-public address";

/// Sensitive headers stripped whenever a redirect crosses a credential-safe origin boundary.
pub const SENSITIVE_REDIRECT_HEADERS: [&str; 5] = [
    "api-key",
    "x-api-key",
    "authorization",
    "cookie",
    "proxy-authorization",
];

/// Lock a mutex, recovering the inner guard if another thread panicked while holding it.
pub fn lock_unpoison<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// Process-wide shared async I/O runtime for outbound providers (`ecosystem`, `ocl`, `hgvs`).
///
/// Lazily initialized only on first outbound call so offline servers never spawn idle runtime
/// threads at startup and `SIGHUP` reloads never spawn/detach extra runtimes.
static SHARED_IO_RUNTIME: LazyLock<Result<tokio::runtime::Runtime, String>> = LazyLock::new(|| {
    tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .thread_name("fhirsmith-io")
        .enable_all()
        .build()
        .map_err(|e| format!("Cannot initialize shared outbound I/O runtime: {e}"))
});

/// Return a handle to the lazily-initialized shared outbound async I/O runtime.
pub fn shared_io_runtime() -> Result<&'static tokio::runtime::Runtime, TxError> {
    SHARED_IO_RUNTIME
        .as_ref()
        .map_err(|msg| TxError::new(503, "transient", msg.clone()))
}

/// Execute an async outbound future on [`shared_io_runtime`] from a synchronous worker thread,
/// polling `check` every 20 ms to honour request cancellation and optional wall-clock `deadline`.
pub fn run_sync_cancellable<T, F>(
    fut: F,
    check: impl Fn() -> Result<(), TxError>,
    deadline: Option<Instant>,
    on_timeout: impl FnOnce() -> TxError + Send + 'static,
    on_interrupted: impl FnOnce() -> TxError,
) -> Result<T, TxError>
where
    T: Send + 'static,
    F: std::future::Future<Output = Result<T, TxError>> + Send + 'static,
{
    check()?;
    let runtime = shared_io_runtime()?;
    let (send, recv) = mpsc::sync_channel(1);
    let task = runtime.spawn(async move {
        let answer = match deadline {
            Some(dl) => {
                let remaining = dl.saturating_duration_since(Instant::now());
                match tokio::time::timeout(remaining, fut).await {
                    Ok(res) => res,
                    Err(_) => Err(on_timeout()),
                }
            }
            None => fut.await,
        };
        let _ = send.send(answer);
    });
    loop {
        if let Err(e) = check() {
            task.abort();
            return Err(e);
        }
        match recv.recv_timeout(Duration::from_millis(20)) {
            Ok(answer) => {
                check()?;
                return answer;
            }
            Err(mpsc::RecvTimeoutError::Timeout) => continue,
            Err(mpsc::RecvTimeoutError::Disconnected) => return Err(on_interrupted()),
        }
    }
}

/// True if `ip` is anything other than a globally routable public unicast IP address
/// (RFC 6890 / `ipaddr.js` `range() !== 'unicast'`).
///
/// Blocks loopback, RFC 1918 private, link-local (incl. cloud IMDS `169.254.169.254`),
/// CGNAT `100.64.0.0/10`, `0.0.0.0/8`, IETF protocol assignments `192.0.0.0/24`,
/// documentation, 6to4 relay anycast `192.88.99.0/24`, benchmarking `198.18.0.0/15`,
/// multicast, reserved `240.0.0.0/4`, broadcast, IPv4-mapped non-public IPv6 (`::ffff:127.0.0.1`),
/// IPv4-compatible IPv6 (`::/96`), IPv4-translated, NAT64 (`64:ff9b::/96`, `64:ff9b:1::/48`),
/// discard-only (`100::/64`), Teredo (`2001::/32`), 6to4 (`2002::/16`), ORCHID (`2001:10::/28`,
/// `2001:20::/28`), IPv6 documentation (`2001:db8::/32`) & benchmarking (`2001:2::/48`),
/// ULA (`fc00::/7`), link-local (`fe80::/10`), deprecated site-local (`fec0::/10`), and
/// any non-`2000::/3` IPv6 address.
pub fn is_non_public_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => {
            let o = v4.octets();
            o[0] == 0 // 0.0.0.0/8 ("This network", RFC 1122, incl. 0.0.0.0)
                || v4.is_private() // 10/8, 172.16/12, 192.168/16
                || v4.is_loopback() // 127.0.0.0/8
                || v4.is_link_local() // 169.254.0.0/16 (incl. 169.254.169.254)
                || v4.is_broadcast() // 255.255.255.255
                || v4.is_documentation() // 192.0.2/24, 198.51.100/24, 203.0.113/24
                || v4.is_unspecified() // 0.0.0.0
                || v4.is_multicast() // 224.0.0.0/4
                || (o[0] == 100 && (o[1] & 0b1100_0000) == 64) // CGNAT 100.64.0.0/10
                || (o[0] == 192 && o[1] == 0 && o[2] == 0) // IETF Protocol Assignments 192.0.0.0/24
                || (o[0] == 192 && o[1] == 88 && o[2] == 99) // 6to4 Relay Anycast 192.88.99.0/24
                || (o[0] == 198 && (o[1] & 0xfe) == 18) // Benchmarking 198.18.0.0/15
                || o[0] >= 240 // Reserved 240.0.0.0/4
        }
        IpAddr::V6(v6) => {
            if let Some(v4) = v6.to_ipv4_mapped() {
                return is_non_public_ip(IpAddr::V4(v4));
            }
            let s = v6.segments();
            // Only Global Unicast 2000::/3 may be public; everything outside (::, ::1,
            // IPv4-compatible ::/96, IPv4-translated ::ffff:0:0:0/96, NAT64 64:ff9b::/96 &
            // 64:ff9b:1::/48, discard 100::/64, ULA fc00::/7, link-local fe80::/10,
            // deprecated site-local fec0::/10, multicast ff00::/8) is non-public.
            if (s[0] & 0xe000) != 0x2000 {
                return true;
            }
            // Exclude non-public subranges within 2000::/3:
            let is_teredo = s[0] == 0x2001 && s[1] == 0x0000; // 2001::/32
            let is_benchmarking = s[0] == 0x2001 && s[1] == 0x0002 && s[2] == 0x0000; // 2001:2::/48
            let is_orchid =
                s[0] == 0x2001 && ((s[1] & 0xfff0) == 0x0010 || (s[1] & 0xfff0) == 0x0020); // 2001:10::/28, 2001:20::/28
            let is_documentation = s[0] == 0x2001 && s[1] == 0x0db8; // 2001:db8::/32
            let is_6to4 = s[0] == 0x2002; // 2002::/16
            is_teredo || is_benchmarking || is_orchid || is_documentation || is_6to4
        }
    }
}

/// True if `host` is empty, `localhost`, `*.localhost`, or any trailing-dot variant (`localhost.`).
pub fn is_localhost_domain(host: &str) -> bool {
    let trimmed = host.trim_end_matches('.');
    if trimmed.is_empty() || trimmed.eq_ignore_ascii_case("localhost") {
        return true;
    }
    let bytes = trimmed.as_bytes();
    bytes.len() > 10 && bytes[bytes.len() - 10..].eq_ignore_ascii_case(b".localhost")
}

/// Custom DNS resolver installed directly on `reqwest::Client` so every resolved IP is validated
/// atomically right before TCP connect, eliminating DNS-rebinding TOCTOU windows.
pub struct GuardedDnsResolver {
    pub allow_private: bool,
    #[cfg(test)]
    pub allowed_test_ip: Option<IpAddr>,
}

impl GuardedDnsResolver {
    pub fn new(allow_private: bool) -> Self {
        Self {
            allow_private,
            #[cfg(test)]
            allowed_test_ip: None,
        }
    }
}

impl reqwest::dns::Resolve for GuardedDnsResolver {
    fn resolve(&self, name: reqwest::dns::Name) -> reqwest::dns::Resolving {
        let host = name.as_str().to_owned();
        let allow_private = self.allow_private;
        #[cfg(test)]
        let allowed_test_ip = self.allowed_test_ip;
        Box::pin(async move {
            if !allow_private && is_localhost_domain(&host) {
                return Err(Box::new(std::io::Error::new(
                    std::io::ErrorKind::PermissionDenied,
                    format!("{SSRF_BLOCK_MARKER} (localhost: '{host}')"),
                ))
                    as Box<dyn std::error::Error + Send + Sync>);
            }
            let addrs: Vec<SocketAddr> =
                tokio::net::lookup_host((host.as_str(), 0)).await?.collect();
            if addrs.is_empty() {
                return Err(Box::new(std::io::Error::new(
                    std::io::ErrorKind::AddrNotAvailable,
                    format!("DNS lookup for '{host}' returned no addresses"),
                ))
                    as Box<dyn std::error::Error + Send + Sync>);
            }
            if !allow_private {
                for addr in &addrs {
                    let ip = addr.ip();
                    #[cfg(test)]
                    if allowed_test_ip == Some(ip) {
                        continue;
                    }
                    if is_non_public_ip(ip) {
                        return Err(Box::new(std::io::Error::new(
                            std::io::ErrorKind::PermissionDenied,
                            format!("{SSRF_BLOCK_MARKER} ({ip}) for host '{host}'"),
                        ))
                            as Box<dyn std::error::Error + Send + Sync>);
                    }
                }
            }
            let iter: reqwest::dns::Addrs = Box::new(addrs.into_iter());
            Ok(iter)
        })
    }
}

/// Origin `(scheme, host, port)` used to enforce same-origin credential boundaries across redirects.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UrlOrigin {
    pub scheme: String,
    pub host: String,
    pub port: u16,
}

impl UrlOrigin {
    pub fn from_url(url: &Url) -> Self {
        Self {
            scheme: url.scheme().to_ascii_lowercase(),
            host: url.host_str().unwrap_or_default().to_ascii_lowercase(),
            port: url.port_or_known_default().unwrap_or(0),
        }
    }

    pub fn try_from_url(url: &Url) -> Option<Self> {
        let host = url.host_str()?.to_ascii_lowercase();
        let port = url.port_or_known_default()?;
        Some(Self {
            scheme: url.scheme().to_ascii_lowercase(),
            host,
            port,
        })
    }

    /// True if credentials from `origin` may safely be forwarded to `self`:
    /// exact same `(scheme, host, port)` OR a strict `http:80 -> https:443` upgrade on the same host.
    /// Rejects cross-host, cross-port, and `https -> http` downgrade redirects.
    pub fn is_credential_safe_from(&self, origin: &Self) -> bool {
        if self.host.is_empty() || self.host != origin.host {
            return false;
        }
        if self.scheme == origin.scheme && self.port == origin.port {
            return true;
        }
        origin.scheme == "http" && self.scheme == "https" && origin.port == 80 && self.port == 443
    }
}

/// Synchronous pre-flight SSRF check for a URL (scheme, userinfo, literal IP, and localhost names).
///
/// Non-literal hostnames are resolved and validated atomically at TCP connect time by
/// [`GuardedDnsResolver`], avoiding redundant double DNS lookups and TOCTOU rebinding windows.
pub fn validate_url_ssrf_sync(
    url: &Url,
    allow_private: bool,
    #[cfg(test)] allowed_test_addr: Option<SocketAddr>,
) -> Result<(), String> {
    if !matches!(url.scheme(), "http" | "https") {
        return Err(format!(
            "{url}: unsupported URL scheme '{}' (only http and https are allowed)",
            url.scheme()
        ));
    }
    if !url.username().is_empty() || url.password().is_some() {
        return Err(format!("{url}: embedded URL credentials are not allowed"));
    }
    let Some(host) = url.host() else {
        return Err(format!("{url}: missing host"));
    };
    if allow_private {
        return Ok(());
    }
    #[cfg(test)]
    if let Some(allowed) = allowed_test_addr
        && url.port_or_known_default() == Some(allowed.port())
    {
        match host {
            url::Host::Ipv4(v4) if IpAddr::V4(v4) == allowed.ip() => return Ok(()),
            url::Host::Ipv6(v6) if IpAddr::V6(v6) == allowed.ip() => return Ok(()),
            _ => {}
        }
    }
    match host {
        url::Host::Ipv4(v4) => {
            let ip = IpAddr::V4(v4);
            if is_non_public_ip(ip) {
                return Err(format!("{url}: {SSRF_BLOCK_MARKER} ({ip})"));
            }
            Ok(())
        }
        url::Host::Ipv6(v6) => {
            let ip = IpAddr::V6(v6);
            if is_non_public_ip(ip) {
                return Err(format!("{url}: {SSRF_BLOCK_MARKER} ({ip})"));
            }
            Ok(())
        }
        url::Host::Domain(domain) => {
            if is_localhost_domain(domain) {
                return Err(format!(
                    "{url}: {SSRF_BLOCK_MARKER} (localhost: '{domain}')"
                ));
            }
            Ok(())
        }
    }
}

/// Async URL SSRF validator (scheme + literal IP / DNS resolution).
///
/// Exposed for direct SSRF validation checks and tests; HTTP requests themselves rely on
/// [`validate_url_ssrf_sync`] + [`GuardedDnsResolver`] so DNS is resolved only once at connect time.
pub async fn check_ssrf_url(url: &Url, allow_private_addresses: bool) -> Result<(), String> {
    validate_url_ssrf_sync(
        url,
        allow_private_addresses,
        #[cfg(test)]
        None,
    )?;
    if allow_private_addresses {
        return Ok(());
    }
    let Some(url::Host::Domain(domain)) = url.host() else {
        return Ok(());
    };
    let port = url.port_or_known_default().unwrap_or(443);
    let addrs = tokio::net::lookup_host((domain, port))
        .await
        .map_err(|e| format!("{url}: DNS lookup failed: {e}"))?;
    let mut resolved_any = false;
    for addr in addrs {
        resolved_any = true;
        if is_non_public_ip(addr.ip()) {
            return Err(format!("{url}: {SSRF_BLOCK_MARKER} ({})", addr.ip()));
        }
    }
    if !resolved_any {
        return Err(format!("{url}: DNS lookup returned no addresses"));
    }
    Ok(())
}

/// Classification of errors produced by [`send_with_redirects`].
#[derive(Clone, Debug)]
pub enum OutboundError {
    /// Blocked by SSRF, scheme, userinfo, invalid/control-char Location, or HTTPS->HTTP downgrade.
    Ssrf(String),
    /// Timed out waiting for headers or streaming body chunks.
    Timeout(String),
    /// Declared `Content-Length` or streamed response body exceeded `max_response_bytes`.
    TooLarge(String),
    /// Redirect policy violation (cross-origin credentialed redirect, too many redirects, bad URL).
    Redirect(String),
    /// Transient transport/connect/read error.
    Network(String),
}

impl OutboundError {
    pub fn message(&self) -> &str {
        match self {
            Self::Ssrf(m)
            | Self::Timeout(m)
            | Self::TooLarge(m)
            | Self::Redirect(m)
            | Self::Network(m) => m,
        }
    }
}

/// Parameters for [`send_with_redirects`].
pub struct SendOptions<'a> {
    pub initial_url: &'a str,
    pub body: Option<&'a str>,
    pub headers: &'a HeaderMap,
    /// Origin to which sensitive headers are scoped (defaults to `UrlOrigin::from_url(initial_url)`).
    pub credential_origin: Option<UrlOrigin>,
    /// When true, cross-origin redirects are refused instead of stripping credentials and following.
    pub block_cross_origin_redirects: bool,
    pub allow_private_addresses: bool,
    #[cfg(test)]
    pub allowed_test_addr: Option<SocketAddr>,
    pub timeout: Duration,
    pub max_response_bytes: usize,
}

/// Raw HTTP status + bounded response bytes returned by [`send_with_redirects`].
pub struct RawHttpResponse {
    pub status: u16,
    pub body: Vec<u8>,
}

fn classify_reqwest_error(url: &Url, e: reqwest::Error, timeout: Duration) -> OutboundError {
    if e.is_timeout() {
        return OutboundError::Timeout(format!(
            "{url}: timed out after {} ms",
            timeout.as_millis()
        ));
    }
    let mut cause: &dyn std::error::Error = &e;
    let mut ssrf_blocked = false;
    loop {
        if cause.to_string().contains(SSRF_BLOCK_MARKER) {
            ssrf_blocked = true;
        }
        match cause.source() {
            Some(next) => cause = next,
            None => break,
        }
    }
    let msg = format!("{url}: {cause}");
    if ssrf_blocked {
        OutboundError::Ssrf(msg)
    } else {
        OutboundError::Network(msg)
    }
}

/// Send an HTTP GET/POST with manual redirect handling, SSRF/userinfo/scheme validation on every
/// hop, `https -> http` downgrade blocking, cross-origin credential stripping (or refusal),
/// `Content-Type` stripping on `301..=303` POST->GET conversion, capped upfront preallocation,
/// streaming response-size caps, and an end-to-end wall-clock deadline across hops and chunks.
pub async fn send_with_redirects(
    client: &Client,
    opts: SendOptions<'_>,
) -> Result<RawHttpResponse, OutboundError> {
    let deadline = Instant::now() + opts.timeout;
    let mut current_url = Url::parse(opts.initial_url)
        .map_err(|e| OutboundError::Redirect(format!("{}: invalid URL ({e})", opts.initial_url)))?;
    let origin = opts
        .credential_origin
        .unwrap_or_else(|| UrlOrigin::from_url(&current_url));
    let mut current_headers = opts.headers.clone();
    let mut current_body = opts.body.map(str::to_owned);

    // Strip sensitive headers even on hop 0 if the initial URL does not match `credential_origin`.
    if !UrlOrigin::from_url(&current_url).is_credential_safe_from(&origin) {
        for h in SENSITIVE_REDIRECT_HEADERS {
            current_headers.remove(h);
        }
    }

    for hop in 0..=MAX_REDIRECTS {
        validate_url_ssrf_sync(
            &current_url,
            opts.allow_private_addresses,
            #[cfg(test)]
            opts.allowed_test_addr,
        )
        .map_err(OutboundError::Ssrf)?;

        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Err(OutboundError::Timeout(format!(
                "{current_url}: timed out after {} ms",
                opts.timeout.as_millis()
            )));
        }

        let req = match &current_body {
            Some(b) => client.post(current_url.clone()).body(b.clone()),
            None => client.get(current_url.clone()),
        };

        let mut resp = match tokio::time::timeout(
            remaining,
            req.headers(current_headers.clone())
                .timeout(remaining)
                .send(),
        )
        .await
        {
            Ok(Ok(r)) => r,
            Ok(Err(e)) => return Err(classify_reqwest_error(&current_url, e, opts.timeout)),
            Err(_) => {
                return Err(OutboundError::Timeout(format!(
                    "{current_url}: timed out after {} ms",
                    opts.timeout.as_millis()
                )));
            }
        };

        let status = resp.status().as_u16();
        if matches!(status, 301 | 302 | 303 | 307 | 308)
            && let Some(loc) = resp.headers().get(reqwest::header::LOCATION)
        {
            let loc_str = loc.to_str().map_err(|_| {
                OutboundError::Ssrf(format!("{current_url}: invalid non-UTF8 redirect location"))
            })?;
            if loc_str.bytes().any(|b| b.is_ascii_control()) {
                return Err(OutboundError::Ssrf(format!(
                    "{current_url}: invalid redirect location containing control characters"
                )));
            }
            if hop == MAX_REDIRECTS {
                return Err(OutboundError::Redirect(format!(
                    "{}: too many redirects (limit {MAX_REDIRECTS})",
                    opts.initial_url
                )));
            }
            let next_url = current_url.join(loc_str.trim()).map_err(|e| {
                OutboundError::Redirect(format!("{current_url}: invalid redirect location ({e})"))
            })?;
            // Validate scheme, userinfo, literal IP, and localhost on the redirect target.
            validate_url_ssrf_sync(
                &next_url,
                opts.allow_private_addresses,
                #[cfg(test)]
                opts.allowed_test_addr,
            )
            .map_err(OutboundError::Ssrf)?;

            // Block insecure HTTPS -> HTTP downgrades unconditionally.
            if current_url.scheme().eq_ignore_ascii_case("https")
                && next_url.scheme().eq_ignore_ascii_case("http")
            {
                return Err(OutboundError::Ssrf(format!(
                    "{current_url}: refused insecure HTTPS->HTTP redirect to {next_url}"
                )));
            }

            let next_origin = UrlOrigin::from_url(&next_url);
            let credential_safe = next_origin.is_credential_safe_from(&origin);
            if opts.block_cross_origin_redirects && !credential_safe {
                return Err(OutboundError::Redirect(format!(
                    "{} redirects to another origin ({}): not followed, since the request has credentials",
                    opts.initial_url,
                    next_url.origin().ascii_serialization()
                )));
            }
            if !credential_safe {
                for h in SENSITIVE_REDIRECT_HEADERS {
                    current_headers.remove(h);
                }
            }
            if matches!(status, 301..=303) {
                current_body = None;
                current_headers.remove(CONTENT_TYPE);
            }
            current_url = next_url;
            continue;
        }

        if let Some(len) = resp.content_length()
            && len > opts.max_response_bytes as u64
        {
            return Err(OutboundError::TooLarge(format!(
                "{current_url}: response exceeds {} bytes",
                opts.max_response_bytes
            )));
        }

        let initial_cap = resp
            .content_length()
            .and_then(|l| usize::try_from(l).ok())
            .map(|l| l.min(opts.max_response_bytes).min(MAX_PREALLOC_BYTES))
            .unwrap_or(0);
        let mut data = Vec::with_capacity(initial_cap);
        loop {
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return Err(OutboundError::Timeout(format!(
                    "{current_url}: timed out after {} ms",
                    opts.timeout.as_millis()
                )));
            }
            let chunk_opt = match tokio::time::timeout(remaining, resp.chunk()).await {
                Ok(Ok(chunk)) => chunk,
                Ok(Err(e)) => return Err(classify_reqwest_error(&current_url, e, opts.timeout)),
                Err(_) => {
                    return Err(OutboundError::Timeout(format!(
                        "{current_url}: timed out after {} ms",
                        opts.timeout.as_millis()
                    )));
                }
            };
            let Some(chunk) = chunk_opt else {
                break;
            };
            if data.len().saturating_add(chunk.len()) > opts.max_response_bytes {
                return Err(OutboundError::TooLarge(format!(
                    "{current_url}: response exceeds {} bytes",
                    opts.max_response_bytes
                )));
            }
            data.extend_from_slice(&chunk);
        }
        return Ok(RawHttpResponse { status, body: data });
    }

    Err(OutboundError::Redirect(format!(
        "{}: too many redirects (limit {MAX_REDIRECTS})",
        opts.initial_url
    )))
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{
        Router,
        http::{HeaderMap as AxumHeaders, HeaderValue, StatusCode, header},
        routing::post,
    };
    use reqwest::dns::Resolve;
    use std::sync::Arc;

    #[test]
    fn canonical_ip_filter_closes_all_ipv4_and_ipv6_ssrf_ranges() {
        // Covers all 7 ranges previously missing from ocl.rs alongside core RFC 6890 ranges:
        // 192.88.99.0/24 (6to4 relay), 100::/64 (discard), ::ffff:0:0:0/96 (IPv4-translated),
        // 2001:2::/48 (benchmarking), 2001:10::/28 & 2001:20::/28 (ORCHID/ORCHIDv2),
        // 2002::/16 (6to4 even with public embedded IPv4), and non-2000::/3 space (e.g. 4000::1).
        let blocked = [
            "0.0.0.1",
            "10.0.0.1",
            "100.64.0.1",
            "127.0.0.1",
            "169.254.169.254",
            "172.16.0.1",
            "192.0.0.1",
            "192.0.2.1",
            "192.88.99.1", // 6to4 Relay Anycast (RFC 3068)
            "192.168.1.1",
            "198.18.0.1",
            "224.0.0.1",
            "240.0.0.1",
            "255.255.255.255",
            "::",
            "::1",
            "::127.0.0.1",
            "::8.8.8.8",         // IPv4-compatible outside 2000::/3
            "::ffff:127.0.0.1",  // IPv4-mapped loopback
            "::ffff:0:8.8.8.8",  // IPv4-translated (RFC 2765)
            "64:ff9b::8.8.8.8",  // NAT64 well-known prefix
            "64:ff9b:1::1",      // NAT64 local-use
            "100::1",            // Discard-Only (RFC 6666)
            "2001::1",           // Teredo
            "2001:2::1",         // IPv6 Benchmarking (RFC 5180)
            "2001:10::1",        // ORCHID (RFC 4843)
            "2001:20::1",        // ORCHIDv2 (RFC 7343)
            "2001:db8::1",       // Documentation
            "2002:0808:0808::1", // 6to4 with public IPv4 8.8.8.8
            "4000::1",           // Reserved outside 2000::/3
            "fc00::1",
            "fd12:3456::1",
            "fe80::1",
            "fec0::1",
            "ff02::1",
        ];
        for raw in blocked {
            let ip: IpAddr = raw.parse().unwrap();
            assert!(is_non_public_ip(ip), "expected {raw} to be non-public");
        }

        let public = [
            "1.1.1.1",
            "8.8.8.8",
            "93.184.216.34",
            "2001:4860:4860::8888",
            "2606:2800:220:1:248:1893:25c8:1946",
        ];
        for raw in public {
            let ip: IpAddr = raw.parse().unwrap();
            assert!(!is_non_public_ip(ip), "expected {raw} to be public");
        }
    }

    #[test]
    fn localhost_domain_handles_trailing_dots_and_subdomains() {
        for blocked in [
            "",
            ".",
            "localhost",
            "LOCALHOST",
            "localhost.",
            "LOCALHOST..",
            "sub.localhost",
            "deep.SUB.LOCALHOST.",
        ] {
            assert!(
                is_localhost_domain(blocked),
                "expected '{blocked}' to be treated as localhost"
            );
        }
        for allowed in ["notlocalhost", "localhost.example.com", "tx.fhir.org"] {
            assert!(
                !is_localhost_domain(allowed),
                "expected '{allowed}' not to be treated as localhost"
            );
        }
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn guarded_dns_resolver_blocks_localhost_trailing_dot_consistently() {
        let strict = GuardedDnsResolver::new(false);
        for host in ["localhost", "LOCALHOST", "sub.localhost", "localhost."] {
            let name: reqwest::dns::Name = host.parse().unwrap();
            let err = match strict.resolve(name).await {
                Ok(_) => panic!("strict resolver must reject '{host}'"),
                Err(e) => e,
            };
            let msg = err.to_string();
            assert!(msg.contains(SSRF_BLOCK_MARKER), "got: {msg}");
            assert!(msg.contains("localhost"), "got: {msg}");
        }
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn send_with_redirects_strips_content_type_on_303_and_rejects_bad_location() {
        let saw_content_type = Arc::new(Mutex::new(None::<String>));
        let saw_ct_srv = Arc::clone(&saw_content_type);
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();

        let app = Router::new()
            .route(
                "/post-303",
                post(|| async {
                    let mut h = AxumHeaders::new();
                    h.insert(header::LOCATION, HeaderValue::from_static("/get-target"));
                    (StatusCode::SEE_OTHER, h, "")
                }),
            )
            .route(
                "/get-target",
                axum::routing::get(move |headers: AxumHeaders| {
                    let slot = Arc::clone(&saw_ct_srv);
                    async move {
                        *lock_unpoison(&slot) = headers
                            .get(header::CONTENT_TYPE)
                            .and_then(|v| v.to_str().ok())
                            .map(str::to_owned);
                        (StatusCode::OK, r#"{"ok":true}"#)
                    }
                }),
            )
            .route(
                "/bad-utf8-loc",
                axum::routing::get(|| async {
                    let mut h = AxumHeaders::new();
                    h.insert(
                        header::LOCATION,
                        HeaderValue::from_bytes(&[b'/', 0xff, 0xfe]).unwrap(),
                    );
                    (StatusCode::FOUND, h, "")
                }),
            );
        let srv = tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });

        let client = Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .dns_resolver(Arc::new(GuardedDnsResolver::new(true)))
            .build()
            .unwrap();

        let mut headers = HeaderMap::new();
        headers.insert(CONTENT_TYPE, HeaderValue::from_static("application/json"));

        let resp = send_with_redirects(
            &client,
            SendOptions {
                initial_url: &format!("http://{addr}/post-303"),
                body: Some(r#"{"a":1}"#),
                headers: &headers,
                credential_origin: None,
                block_cross_origin_redirects: false,
                allow_private_addresses: true,
                allowed_test_addr: None,
                timeout: Duration::from_secs(2),
                max_response_bytes: 1024,
            },
        )
        .await
        .expect("303 redirect should succeed");
        assert_eq!(resp.status, 200);
        assert_eq!(
            *lock_unpoison(&saw_content_type),
            None,
            "303 POST->GET redirect must strip Content-Type"
        );

        let err = send_with_redirects(
            &client,
            SendOptions {
                initial_url: &format!("http://{addr}/bad-utf8-loc"),
                body: None,
                headers: &HeaderMap::new(),
                credential_origin: None,
                block_cross_origin_redirects: false,
                allow_private_addresses: true,
                allowed_test_addr: None,
                timeout: Duration::from_secs(2),
                max_response_bytes: 1024,
            },
        )
        .await
        .err()
        .expect("non-UTF8 Location must fail");
        assert!(matches!(err, OutboundError::Ssrf(_)), "got: {err:?}");

        srv.abort();
    }
}
