//! Production/CI shadow-diff HTTP proxy for FHIR terminology servers.
//!
//! Proxies incoming FHIR terminology requests (`GET`, `POST`, etc.) synchronously to a
//! `--primary` server and returns the primary response untouched with zero added tail latency.
//! In parallel, tees a bounded asynchronous copy of each request to a `--shadow` server,
//! normalizes volatile FHIR fields (matching `tools/gate/replay_cmp.py`), logs any semantic,
//! status, or transport diffs as structured NDJSON, and exposes `/shadow/healthz` and
//! `/shadow/metrics` (Prometheus exposition format).

mod compare;
mod session;
#[cfg(test)]
mod tests;

pub use compare::{
    ComparisonOutcome, DiffKind, compare_responses, normalize_json, normalize_string,
    redact_and_bound,
};

use crate::metrics::PROMETHEUS_CONTENT_TYPE;
use axum::Router;
use axum::body::{Body, Bytes};
use axum::extract::{Request, State};
use axum::http::header::{self, HeaderName, HeaderValue};
use axum::http::{HeaderMap, Method, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use chrono::{SecondsFormat, Utc};
use compare::{redact_query, redact_text, snippet_from_bytes};
use serde::Serialize;
use serde_json::json;
use std::collections::HashSet;
use std::fmt::Write as _;
use std::fs::OpenOptions;
use std::io::Write;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::sync::{Semaphore, mpsc};
use url::Url;

const SERVICE_NAME: &str = "tx-shadow";
const SERVICE_VERSION: &str = env!("CARGO_PKG_VERSION");

/// Default maximum incoming request body and shadow response body size (32 MiB).
pub const DEFAULT_MAX_BODY_BYTES: usize = 32 * 1024 * 1024;
/// Default maximum concurrent in-flight shadow requests.
pub const DEFAULT_MAX_IN_FLIGHT: usize = 32;
/// Default bounded shadow task queue capacity.
pub const DEFAULT_QUEUE_CAPACITY: usize = 256;
/// Default byte budget across all queued and in-flight shadow task payloads (256 MiB).
pub const DEFAULT_MAX_QUEUE_BYTES: usize = 256 * 1024 * 1024;
/// Default per-request shadow timeout in milliseconds.
pub const DEFAULT_SHADOW_TIMEOUT_MS: u64 = 10_000;
/// Default per-request primary timeout in milliseconds.
pub const DEFAULT_PRIMARY_TIMEOUT_MS: u64 = 60_000;
/// Default maximum bytes per redacted snippet in NDJSON diff logs.
pub const DEFAULT_SNIPPET_BYTES: usize = 1024;

/// Configuration for the shadow-diff proxy.
#[derive(Debug, Clone)]
pub struct ShadowConfig {
    /// Upstream primary FHIR terminology base URL (e.g. `http://127.0.0.1:3000`).
    pub primary_url: String,
    /// Upstream shadow FHIR terminology base URL (e.g. `http://127.0.0.1:19730`).
    pub shadow_url: String,
    /// Maximum concurrent in-flight shadow requests.
    pub max_in_flight: usize,
    /// Bounded queue capacity for waiting shadow tasks; excess tasks are dropped immediately.
    pub queue_capacity: usize,
    /// Byte budget across queued and in-flight shadow payloads; excess tasks are dropped immediately.
    pub max_queue_bytes: usize,
    /// Per-request timeout for shadow upstream calls (ms).
    pub shadow_timeout_ms: u64,
    /// Per-request timeout for primary upstream calls (ms).
    pub primary_timeout_ms: u64,
    /// Maximum request body size accepted (and maximum primary/shadow response bytes buffered for comparison).
    pub max_body_bytes: usize,
    /// Optional path to append structured NDJSON diff logs (defaults to `stderr` when `None`).
    pub diff_log: Option<PathBuf>,
    /// Skip shadow teeing/comparison on `/metadata` endpoints (e.g. `/r4/metadata`).
    pub ignore_metadata: bool,
    /// Maximum bytes retained for `primary_snippet` and `shadow_snippet` in NDJSON diff records.
    pub snippet_bytes: usize,
}

impl ShadowConfig {
    /// Creates a new configuration with production defaults for the given primary and shadow URLs.
    pub fn new(primary_url: impl Into<String>, shadow_url: impl Into<String>) -> Self {
        Self {
            primary_url: primary_url.into(),
            shadow_url: shadow_url.into(),
            max_in_flight: DEFAULT_MAX_IN_FLIGHT,
            queue_capacity: DEFAULT_QUEUE_CAPACITY,
            max_queue_bytes: DEFAULT_MAX_QUEUE_BYTES,
            shadow_timeout_ms: DEFAULT_SHADOW_TIMEOUT_MS,
            primary_timeout_ms: DEFAULT_PRIMARY_TIMEOUT_MS,
            max_body_bytes: DEFAULT_MAX_BODY_BYTES,
            diff_log: None,
            ignore_metadata: false,
            snippet_bytes: DEFAULT_SNIPPET_BYTES,
        }
    }

    /// Validates configuration values and normalizes base URLs.
    pub fn validate(&self) -> Result<(), String> {
        validate_http_url("primary", &self.primary_url)?;
        validate_http_url("shadow", &self.shadow_url)?;
        if self.max_in_flight == 0 {
            return Err("--max-in-flight must be >= 1".into());
        }
        if self.queue_capacity == 0 {
            return Err("--queue-capacity must be >= 1".into());
        }
        if self.max_queue_bytes == 0 {
            return Err("--max-queue-bytes must be >= 1".into());
        }
        if self.shadow_timeout_ms == 0 {
            return Err("--shadow-timeout-ms must be >= 1".into());
        }
        if self.primary_timeout_ms == 0 {
            return Err("--primary-timeout-ms must be >= 1".into());
        }
        if self.max_body_bytes == 0 {
            return Err("--max-body-bytes must be >= 1".into());
        }
        Ok(())
    }
}

fn validate_http_url(label: &str, raw: &str) -> Result<(), String> {
    let parsed = Url::parse(raw).map_err(|e| format!("invalid --{label} URL '{raw}': {e}"))?;
    match parsed.scheme() {
        "http" | "https" => {}
        other => {
            return Err(format!(
                "invalid --{label} URL '{raw}': unsupported scheme '{other}' (expected http or https)"
            ));
        }
    }
    if parsed.host_str().is_none() {
        return Err(format!("invalid --{label} URL '{raw}': missing host"));
    }
    Ok(())
}

/// Snapshot of shadow-proxy metrics for programmatic inspection and tests.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MetricsSnapshot {
    pub primary_requests_total: u64,
    pub shadow_compared_total: u64,
    pub shadow_equal_total: u64,
    pub shadow_diff_status_total: u64,
    pub shadow_diff_body_total: u64,
    pub shadow_diff_error_total: u64,
    pub shadow_dropped_total: u64,
    pub shadow_errors_total: u64,
    pub shadow_in_flight: usize,
}

/// Atomic counters and gauges backing `GET /shadow/metrics` and `GET /shadow/healthz`.
pub struct ShadowMetrics {
    started_at: Instant,
    primary_requests_total: AtomicU64,
    shadow_compared_total: AtomicU64,
    shadow_equal_total: AtomicU64,
    shadow_diff_status_total: AtomicU64,
    shadow_diff_body_total: AtomicU64,
    shadow_diff_error_total: AtomicU64,
    shadow_dropped_total: AtomicU64,
    shadow_errors_total: AtomicU64,
    shadow_in_flight: AtomicUsize,
}

impl Default for ShadowMetrics {
    fn default() -> Self {
        Self::new()
    }
}

impl ShadowMetrics {
    pub fn new() -> Self {
        Self {
            started_at: Instant::now(),
            primary_requests_total: AtomicU64::new(0),
            shadow_compared_total: AtomicU64::new(0),
            shadow_equal_total: AtomicU64::new(0),
            shadow_diff_status_total: AtomicU64::new(0),
            shadow_diff_body_total: AtomicU64::new(0),
            shadow_diff_error_total: AtomicU64::new(0),
            shadow_dropped_total: AtomicU64::new(0),
            shadow_errors_total: AtomicU64::new(0),
            shadow_in_flight: AtomicUsize::new(0),
        }
    }

    pub fn uptime(&self) -> Duration {
        self.started_at.elapsed()
    }

    pub fn snapshot(&self) -> MetricsSnapshot {
        MetricsSnapshot {
            primary_requests_total: self.primary_requests_total.load(Ordering::Relaxed),
            shadow_compared_total: self.shadow_compared_total.load(Ordering::Relaxed),
            shadow_equal_total: self.shadow_equal_total.load(Ordering::Relaxed),
            shadow_diff_status_total: self.shadow_diff_status_total.load(Ordering::Relaxed),
            shadow_diff_body_total: self.shadow_diff_body_total.load(Ordering::Relaxed),
            shadow_diff_error_total: self.shadow_diff_error_total.load(Ordering::Relaxed),
            shadow_dropped_total: self.shadow_dropped_total.load(Ordering::Relaxed),
            shadow_errors_total: self.shadow_errors_total.load(Ordering::Relaxed),
            shadow_in_flight: self.shadow_in_flight.load(Ordering::Relaxed),
        }
    }

    fn inc_primary(&self) {
        self.primary_requests_total.fetch_add(1, Ordering::Relaxed);
    }

    fn inc_dropped(&self) {
        self.shadow_dropped_total.fetch_add(1, Ordering::Relaxed);
    }

    fn record_equal(&self) {
        self.shadow_compared_total.fetch_add(1, Ordering::Relaxed);
        self.shadow_equal_total.fetch_add(1, Ordering::Relaxed);
    }

    fn record_diff(&self, kind: DiffKind) {
        match kind {
            DiffKind::Status => {
                self.shadow_compared_total.fetch_add(1, Ordering::Relaxed);
                self.shadow_diff_status_total
                    .fetch_add(1, Ordering::Relaxed);
            }
            DiffKind::Body => {
                self.shadow_compared_total.fetch_add(1, Ordering::Relaxed);
                self.shadow_diff_body_total.fetch_add(1, Ordering::Relaxed);
            }
            DiffKind::ShadowError => {
                self.shadow_errors_total.fetch_add(1, Ordering::Relaxed);
                self.shadow_diff_error_total.fetch_add(1, Ordering::Relaxed);
            }
        }
    }

    fn track_in_flight(self: &Arc<Self>) -> InFlightGuard {
        self.shadow_in_flight.fetch_add(1, Ordering::Relaxed);
        InFlightGuard {
            metrics: Arc::clone(self),
        }
    }

    /// Renders metrics in Prometheus text exposition format 0.0.4.
    pub fn render_prometheus(&self) -> String {
        let s = self.snapshot();
        let mut out = String::with_capacity(1024);

        let _ = writeln!(
            out,
            "# HELP primary_requests_total Total HTTP requests proxied to the primary upstream."
        );
        let _ = writeln!(out, "# TYPE primary_requests_total counter");
        let _ = writeln!(out, "primary_requests_total {}", s.primary_requests_total);

        let _ = writeln!(
            out,
            "# HELP shadow_compared_total Total shadow responses received and compared against primary."
        );
        let _ = writeln!(out, "# TYPE shadow_compared_total counter");
        let _ = writeln!(out, "shadow_compared_total {}", s.shadow_compared_total);

        let _ = writeln!(
            out,
            "# HELP shadow_equal_total Total shadow comparisons matching primary after volatile normalization."
        );
        let _ = writeln!(out, "# TYPE shadow_equal_total counter");
        let _ = writeln!(out, "shadow_equal_total {}", s.shadow_equal_total);

        let _ = writeln!(
            out,
            "# HELP shadow_diff_total Total shadow diffs by kind (status, body, shadow-error)."
        );
        let _ = writeln!(out, "# TYPE shadow_diff_total counter");
        let _ = writeln!(
            out,
            "shadow_diff_total{{kind=\"status\"}} {}",
            s.shadow_diff_status_total
        );
        let _ = writeln!(
            out,
            "shadow_diff_total{{kind=\"body\"}} {}",
            s.shadow_diff_body_total
        );
        let _ = writeln!(
            out,
            "shadow_diff_total{{kind=\"shadow-error\"}} {}",
            s.shadow_diff_error_total
        );

        let _ = writeln!(
            out,
            "# HELP shadow_dropped_total Total shadow tasks dropped due to bounded backpressure queue overflow."
        );
        let _ = writeln!(out, "# TYPE shadow_dropped_total counter");
        let _ = writeln!(out, "shadow_dropped_total {}", s.shadow_dropped_total);

        let _ = writeln!(
            out,
            "# HELP shadow_errors_total Total shadow requests that failed due to transport, timeout, or size errors."
        );
        let _ = writeln!(out, "# TYPE shadow_errors_total counter");
        let _ = writeln!(out, "shadow_errors_total {}", s.shadow_errors_total);

        let _ = writeln!(
            out,
            "# HELP shadow_in_flight Number of shadow requests currently executing."
        );
        let _ = writeln!(out, "# TYPE shadow_in_flight gauge");
        let _ = writeln!(out, "shadow_in_flight {}", s.shadow_in_flight);

        out
    }
}

struct InFlightGuard {
    metrics: Arc<ShadowMetrics>,
}

impl Drop for InFlightGuard {
    fn drop(&mut self) {
        self.metrics
            .shadow_in_flight
            .fetch_sub(1, Ordering::Relaxed);
    }
}

/// Structured NDJSON record written whenever a status, body, or shadow-error diff occurs.
#[derive(Debug, Clone, Serialize)]
pub struct DiffRecord {
    pub ts: String,
    pub method: String,
    pub path: String,
    pub query: Option<String>,
    pub kind: DiffKind,
    pub primary_status: u16,
    pub shadow_status: Option<u16>,
    pub primary_ms: u64,
    pub shadow_ms: u64,
    pub diff_summary: String,
    pub primary_snippet: String,
    pub shadow_snippet: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// Thread-safe single-line NDJSON diff sink (file or stderr), flushing off async worker threads.
struct DiffSink {
    writer: Arc<Mutex<Box<dyn Write + Send>>>,
}

impl DiffSink {
    fn open(path: Option<&PathBuf>) -> Result<Self, String> {
        let writer: Box<dyn Write + Send> = match path {
            Some(p) => {
                if let Some(parent) = p.parent().filter(|parent| !parent.as_os_str().is_empty()) {
                    std::fs::create_dir_all(parent).map_err(|e| {
                        format!(
                            "failed to create diff-log parent directory '{}': {e}",
                            parent.display()
                        )
                    })?;
                }
                let file = OpenOptions::new()
                    .create(true)
                    .append(true)
                    .open(p)
                    .map_err(|e| format!("failed to open diff-log '{}': {e}", p.display()))?;
                Box::new(file)
            }
            None => Box::new(std::io::stderr()),
        };
        Ok(Self {
            writer: Arc::new(Mutex::new(writer)),
        })
    }

    async fn write_record(&self, record: &DiffRecord) {
        let Ok(mut line) = serde_json::to_string(record) else {
            return;
        };
        line.push('\n');
        let writer = Arc::clone(&self.writer);
        let _ = tokio::task::spawn_blocking(move || {
            let mut guard = writer.lock().unwrap_or_else(|e| e.into_inner());
            let _ = guard.write_all(line.as_bytes());
            let _ = guard.flush();
        })
        .await;
    }
}

/// Constructed shadow proxy ready to be served via `axum::serve` or `tower::ServiceExt`.
pub struct ShadowProxy {
    pub router: Router,
    pub metrics: Arc<ShadowMetrics>,
    dispatcher: tokio::task::JoinHandle<()>,
}

impl ShadowProxy {
    /// Builds a shadow-diff proxy router and starts its bounded background dispatcher task.
    pub fn build(config: ShadowConfig) -> Result<Self, String> {
        config.validate()?;

        let primary_client = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .no_proxy()
            .timeout(Duration::from_millis(config.primary_timeout_ms))
            .build()
            .map_err(|e| format!("failed to build primary HTTP client: {e}"))?;

        let shadow_client = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .no_proxy()
            .timeout(Duration::from_millis(config.shadow_timeout_ms))
            .build()
            .map_err(|e| format!("failed to build shadow HTTP client: {e}"))?;

        let diff_sink = Arc::new(DiffSink::open(config.diff_log.as_ref())?);
        let metrics = Arc::new(ShadowMetrics::new());
        let sessions = Arc::new(session::SessionMap::new());
        let (shadow_tx, shadow_rx) = mpsc::channel::<ShadowTask>(config.queue_capacity);

        let worker_ctx = Arc::new(ShadowWorkerContext {
            shadow_base: config.shadow_url.trim_end_matches('/').to_owned(),
            shadow_client,
            shadow_timeout: Duration::from_millis(config.shadow_timeout_ms),
            max_body_bytes: config.max_body_bytes,
            snippet_bytes: config.snippet_bytes,
            metrics: Arc::clone(&metrics),
            diff_sink,
            sessions: Arc::clone(&sessions),
        });

        let dispatcher = spawn_shadow_dispatcher(shadow_rx, config.max_in_flight, worker_ctx);

        let state = Arc::new(ProxyState {
            primary_base: config.primary_url.trim_end_matches('/').to_owned(),
            shadow_base: config.shadow_url.trim_end_matches('/').to_owned(),
            primary_client,
            max_body_bytes: config.max_body_bytes,
            ignore_metadata: config.ignore_metadata,
            shadow_tx,
            queue_byte_budget: Arc::new(Semaphore::new(
                config.max_queue_bytes.min(u32::MAX as usize),
            )),
            metrics: Arc::clone(&metrics),
            sessions,
        });

        let router = Router::new()
            .route("/shadow/healthz", get(handle_healthz))
            .route("/shadow/metrics", get(handle_metrics))
            .fallback(handle_proxy)
            .with_state(state);

        Ok(Self {
            router,
            metrics,
            dispatcher,
        })
    }

    /// Aborts the background shadow dispatcher (useful when tearing down in tests).
    pub fn abort_dispatcher(&self) {
        self.dispatcher.abort();
    }
}

/// Runs the shadow-diff proxy on `listener` until `shutdown` resolves.
pub async fn serve<F>(
    listener: tokio::net::TcpListener,
    config: ShadowConfig,
    shutdown: F,
) -> Result<(), String>
where
    F: std::future::Future<Output = ()> + Send + 'static,
{
    let proxy = ShadowProxy::build(config)?;
    let router = proxy.router;
    let dispatcher = proxy.dispatcher;

    axum::serve(listener, router)
        .with_graceful_shutdown(shutdown)
        .await
        .map_err(|e| format!("proxy server error: {e}"))?;

    // Wait briefly for already-queued shadow comparisons to finish once the HTTP listener closes.
    let _ = tokio::time::timeout(Duration::from_secs(5), dispatcher).await;
    Ok(())
}

/// Parses a `SocketAddr` for `--listen` (exposed for CLI convenience).
pub fn parse_listen_addr(raw: &str) -> Result<SocketAddr, String> {
    raw.parse::<SocketAddr>()
        .map_err(|e| format!("invalid --listen address '{raw}': {e}"))
}

struct ProxyState {
    primary_base: String,
    shadow_base: String,
    primary_client: reqwest::Client,
    max_body_bytes: usize,
    ignore_metadata: bool,
    shadow_tx: mpsc::Sender<ShadowTask>,
    queue_byte_budget: Arc<Semaphore>,
    metrics: Arc<ShadowMetrics>,
    sessions: Arc<session::SessionMap>,
}

struct ShadowWorkerContext {
    shadow_base: String,
    shadow_client: reqwest::Client,
    shadow_timeout: Duration,
    max_body_bytes: usize,
    snippet_bytes: usize,
    metrics: Arc<ShadowMetrics>,
    diff_sink: Arc<DiffSink>,
    sessions: Arc<session::SessionMap>,
}

struct ShadowTask {
    method: Method,
    path: String,
    query: Option<String>,
    path_and_query: String,
    headers: Vec<(HeaderName, HeaderValue)>,
    request_body: Bytes,
    primary_status: u16,
    primary_body: Bytes,
    primary_ms: u64,
    session_start: Option<session::SessionSlotHandle>,
    _byte_permit: tokio::sync::OwnedSemaphorePermit,
}

/// Streaming response body backed by a bounded chunk channel so oversized primary responses
/// pass through to clients without unbounded in-memory buffering.
struct ChannelBody {
    rx: mpsc::Receiver<Result<Bytes, std::io::Error>>,
}

impl hyper::body::Body for ChannelBody {
    type Data = Bytes;
    type Error = std::io::Error;

    fn poll_frame(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<Option<Result<hyper::body::Frame<Self::Data>, Self::Error>>> {
        match self.rx.poll_recv(cx) {
            std::task::Poll::Ready(Some(Ok(bytes))) => {
                std::task::Poll::Ready(Some(Ok(hyper::body::Frame::data(bytes))))
            }
            std::task::Poll::Ready(Some(Err(err))) => std::task::Poll::Ready(Some(Err(err))),
            std::task::Poll::Ready(None) => std::task::Poll::Ready(None),
            std::task::Poll::Pending => std::task::Poll::Pending,
        }
    }
}

fn stream_primary_remainder(
    prefix: Vec<u8>,
    first_overflow: Option<Bytes>,
    mut resp: reqwest::Response,
) -> Body {
    let (tx, rx) = mpsc::channel::<Result<Bytes, std::io::Error>>(4);
    tokio::spawn(async move {
        if !prefix.is_empty() && tx.send(Ok(Bytes::from(prefix))).await.is_err() {
            return;
        }
        if let Some(chunk) = first_overflow
            && !chunk.is_empty()
            && tx.send(Ok(chunk)).await.is_err()
        {
            return;
        }
        loop {
            match resp.chunk().await {
                Ok(Some(chunk)) => {
                    if !chunk.is_empty() && tx.send(Ok(chunk)).await.is_err() {
                        break;
                    }
                }
                Ok(None) => break,
                Err(err) => {
                    let _ = tx.send(Err(std::io::Error::other(err.to_string()))).await;
                    break;
                }
            }
        }
    });
    Body::new(ChannelBody { rx })
}

fn spawn_shadow_dispatcher(
    mut rx: mpsc::Receiver<ShadowTask>,
    max_in_flight: usize,
    ctx: Arc<ShadowWorkerContext>,
) -> tokio::task::JoinHandle<()> {
    let semaphore = Arc::new(Semaphore::new(max_in_flight));
    tokio::spawn(async move {
        loop {
            // Acquire an execution permit BEFORE dequeuing so the bounded channel strictly
            // enforces `queue_capacity` buffered items and `max_in_flight` active items.
            let Ok(permit) = semaphore.clone().acquire_owned().await else {
                break;
            };
            let Some(task) = rx.recv().await else {
                drop(permit);
                break;
            };
            let task_ctx = Arc::clone(&ctx);
            let guard = task_ctx.metrics.track_in_flight();
            tokio::spawn(async move {
                let _permit = permit;
                let _guard = guard;
                execute_shadow_task(task_ctx, task).await;
            });
        }
    })
}

async fn execute_shadow_task(ctx: Arc<ShadowWorkerContext>, mut task: ShadowTask) {
    let mut ended_primary_cid: Option<String> = None;
    if task.session_start.is_none()
        && let Some(req_cid) = session::extract_request_cache_id(
            &task.headers,
            task.query.as_deref(),
            &task.request_body,
        )
        && let Some(shadow_cid) = ctx.sessions.resolve(&req_cid, ctx.shadow_timeout).await
    {
        session::rewrite_request_cache_id(
            &mut task.headers,
            &mut task.path_and_query,
            &mut task.request_body,
            &req_cid,
            &shadow_cid,
        );
        if session::is_cache_control_path(&task.path)
            && session::cache_control_mode(task.query.as_deref(), &task.request_body).as_deref()
                == Some("end")
        {
            ended_primary_cid = Some(req_cid);
        }
    }

    let url = join_upstream_url(&ctx.shadow_base, &task.path_and_query);
    let started = Instant::now();

    let mut req = ctx.shadow_client.request(task.method.clone(), &url);
    for (name, value) in &task.headers {
        req = req.header(name, value);
    }
    if !task.request_body.is_empty() {
        req = req.body(task.request_body.clone());
    }

    let shadow_result = match req.send().await {
        Ok(resp) => {
            let status = resp.status().as_u16();
            let headers = resp.headers().clone();
            match read_response_capped(resp, ctx.max_body_bytes).await {
                Ok(body) => Ok((status, headers, body)),
                Err(err) => Err(err),
            }
        }
        Err(err) => Err(classify_reqwest_error(&err)),
    };
    let shadow_ms = started.elapsed().as_millis() as u64;

    if let Some(ended_cid) = ended_primary_cid {
        ctx.sessions.remove(&ended_cid);
    }

    let session_start = task.session_start.take();
    match shadow_result {
        Err(err_msg) => {
            drop(session_start);
            ctx.metrics.record_diff(DiffKind::ShadowError);
            let record = DiffRecord {
                ts: Utc::now().to_rfc3339_opts(SecondsFormat::Millis, true),
                method: task.method.to_string(),
                path: task.path,
                query: task.query.as_deref().map(redact_query),
                kind: DiffKind::ShadowError,
                primary_status: task.primary_status,
                shadow_status: None,
                primary_ms: task.primary_ms,
                shadow_ms,
                diff_summary: format!("shadow request failed: {err_msg}"),
                primary_snippet: snippet_from_bytes(&task.primary_body, ctx.snippet_bytes),
                shadow_snippet: String::new(),
                error: Some(redact_text(&err_msg)),
            };
            ctx.diff_sink.write_record(&record).await;
        }
        Ok((shadow_status, shadow_headers, shadow_body)) => {
            if let Some(slot_handle) = session_start {
                if shadow_status == StatusCode::OK.as_u16()
                    && let Some(shadow_cid) =
                        session::extract_response_cache_id(&shadow_headers, &shadow_body)
                {
                    slot_handle.complete(shadow_cid);
                } else {
                    drop(slot_handle);
                }
            }
            let primary_status = task.primary_status;
            let primary_body = task.primary_body.clone();
            let shadow_body_cmp = shadow_body.clone();
            let comparison = match tokio::task::spawn_blocking(move || {
                compare_responses(
                    primary_status,
                    &primary_body,
                    shadow_status,
                    &shadow_body_cmp,
                )
            })
            .await
            {
                Ok(cmp) => cmp,
                Err(err) => ComparisonOutcome::Diff {
                    kind: DiffKind::ShadowError,
                    summary: format!("shadow comparison task failed: {err}"),
                },
            };
            match comparison {
                ComparisonOutcome::Equal => {
                    ctx.metrics.record_equal();
                }
                ComparisonOutcome::Diff { kind, summary } => {
                    ctx.metrics.record_diff(kind);
                    let record = DiffRecord {
                        ts: Utc::now().to_rfc3339_opts(SecondsFormat::Millis, true),
                        method: task.method.to_string(),
                        path: task.path,
                        query: task.query.as_deref().map(redact_query),
                        kind,
                        primary_status: task.primary_status,
                        shadow_status: Some(shadow_status),
                        primary_ms: task.primary_ms,
                        shadow_ms,
                        diff_summary: summary,
                        primary_snippet: snippet_from_bytes(&task.primary_body, ctx.snippet_bytes),
                        shadow_snippet: snippet_from_bytes(&shadow_body, ctx.snippet_bytes),
                        error: None,
                    };
                    ctx.diff_sink.write_record(&record).await;
                }
            }
        }
    }
}

async fn read_response_capped(
    mut resp: reqwest::Response,
    max_bytes: usize,
) -> Result<Bytes, String> {
    if let Some(len) = resp.content_length()
        && len as usize > max_bytes
    {
        return Err(format!(
            "shadow response content-length {len} exceeds max_body_bytes {max_bytes}"
        ));
    }
    let mut buf = Vec::new();
    while let Some(chunk) = resp.chunk().await.map_err(|e| classify_reqwest_error(&e))? {
        if buf.len().saturating_add(chunk.len()) > max_bytes {
            return Err(format!(
                "shadow response body exceeded max_body_bytes ({max_bytes})"
            ));
        }
        buf.extend_from_slice(&chunk);
    }
    Ok(Bytes::from(buf))
}

fn classify_reqwest_error(err: &reqwest::Error) -> String {
    if err.is_timeout() {
        format!("timeout: {err}")
    } else if err.is_connect() {
        format!("connect error: {err}")
    } else {
        err.to_string()
    }
}

async fn handle_healthz(State(state): State<Arc<ProxyState>>) -> Response {
    let snap = state.metrics.snapshot();
    let payload = json!({
        "status": "ok",
        "service": SERVICE_NAME,
        "version": SERVICE_VERSION,
        "uptimeSeconds": state.metrics.uptime().as_secs(),
        "primary": state.primary_base,
        "shadow": state.shadow_base,
        "inFlight": snap.shadow_in_flight,
    });
    let mut resp = (StatusCode::OK, axum::Json(payload)).into_response();
    resp.headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    resp
}

async fn handle_metrics(State(state): State<Arc<ProxyState>>) -> Response {
    let body = state.metrics.render_prometheus();
    let mut resp = (StatusCode::OK, body).into_response();
    resp.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static(PROMETHEUS_CONTENT_TYPE),
    );
    resp.headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    resp
}

async fn handle_proxy(State(state): State<Arc<ProxyState>>, req: Request) -> Response {
    let (parts, body) = req.into_parts();
    let method = parts.method;
    let path = parts.uri.path().to_owned();
    let query = parts.uri.query().map(str::to_owned);
    let path_and_query = parts
        .uri
        .path_and_query()
        .map(|pq| pq.as_str().to_owned())
        .unwrap_or_else(|| "/".to_owned());

    let req_body = match axum::body::to_bytes(body, state.max_body_bytes).await {
        Ok(bytes) => bytes,
        Err(_) => {
            return (
                StatusCode::PAYLOAD_TOO_LARGE,
                "request body exceeds configured max_body_bytes",
            )
                .into_response();
        }
    };

    let forward_headers = collect_forwardable_headers(&parts.headers);
    let primary_url = join_upstream_url(&state.primary_base, &path_and_query);
    let started = Instant::now();

    let mut primary_req = state.primary_client.request(method.clone(), &primary_url);
    for (name, value) in &forward_headers {
        primary_req = primary_req.header(name, value);
    }
    if !req_body.is_empty() {
        primary_req = primary_req.body(req_body.clone());
    }

    let primary_resp = match primary_req.send().await {
        Ok(resp) => resp,
        Err(err) => {
            state.metrics.inc_primary();
            let status = if err.is_timeout() {
                StatusCode::GATEWAY_TIMEOUT
            } else {
                StatusCode::BAD_GATEWAY
            };
            return (status, format!("primary upstream error: {err}")).into_response();
        }
    };

    let primary_status = primary_resp.status();
    let primary_headers = primary_resp.headers().clone();
    let should_shadow = !(state.ignore_metadata && is_metadata_path(&path));

    // Stream directly without buffering if shadow comparison is skipped or declared Content-Length
    // exceeds `max_body_bytes`.
    if !should_shadow
        || primary_resp
            .content_length()
            .is_some_and(|len| len > state.max_body_bytes as u64)
    {
        state.metrics.inc_primary();
        if should_shadow {
            state.metrics.inc_dropped();
        }
        let body = stream_primary_remainder(Vec::new(), None, primary_resp);
        return build_passthrough_response(primary_status, &primary_headers, body);
    }

    // Buffer primary response up to `max_body_bytes`; if a chunked/oversized response crosses the
    // cap, immediately switch to streaming passthrough and skip shadow teeing.
    let initial_cap = primary_resp
        .content_length()
        .and_then(|l| usize::try_from(l).ok())
        .map(|l| {
            l.min(state.max_body_bytes)
                .min(crate::outbound::MAX_PREALLOC_BYTES)
        })
        .unwrap_or(0);
    let mut primary_buf = Vec::with_capacity(initial_cap);
    let mut primary_resp = primary_resp;
    loop {
        match primary_resp.chunk().await {
            Ok(Some(chunk)) => {
                if primary_buf.len().saturating_add(chunk.len()) > state.max_body_bytes {
                    state.metrics.inc_primary();
                    state.metrics.inc_dropped();
                    let body = stream_primary_remainder(primary_buf, Some(chunk), primary_resp);
                    return build_passthrough_response(primary_status, &primary_headers, body);
                }
                primary_buf.extend_from_slice(&chunk);
            }
            Ok(None) => break,
            Err(err) => {
                state.metrics.inc_primary();
                return (
                    StatusCode::BAD_GATEWAY,
                    format!("primary response read error: {err}"),
                )
                    .into_response();
            }
        }
    }
    let primary_body = Bytes::from(primary_buf);
    let primary_ms = started.elapsed().as_millis() as u64;
    state.metrics.inc_primary();

    // Non-blocking enqueue to the bounded shadow worker pipeline (capped by both queue slots AND
    // byte budget) so primary latency is never affected and slow shadow servers cannot bloat RAM.
    let task_bytes = req_body.len().saturating_add(primary_body.len()).max(1);
    let byte_permit = u32::try_from(task_bytes).ok().and_then(|n| {
        Arc::clone(&state.queue_byte_budget)
            .try_acquire_many_owned(n)
            .ok()
    });
    match byte_permit {
        Some(permit) => {
            let session_start = if primary_status == StatusCode::OK
                && session::is_cache_control_path(&path)
                && session::cache_control_mode(query.as_deref(), &req_body).as_deref()
                    == Some("start")
            {
                session::extract_response_cache_id(&primary_headers, &primary_body)
                    .map(|primary_cid| state.sessions.register_pending(primary_cid))
            } else {
                None
            };
            let shadow_task = ShadowTask {
                method,
                path,
                query,
                path_and_query,
                headers: forward_headers,
                request_body: req_body,
                primary_status: primary_status.as_u16(),
                primary_body: primary_body.clone(),
                primary_ms,
                session_start,
                _byte_permit: permit,
            };
            if state.shadow_tx.try_send(shadow_task).is_err() {
                state.metrics.inc_dropped();
            }
        }
        None => {
            state.metrics.inc_dropped();
        }
    }

    build_passthrough_response(primary_status, &primary_headers, Body::from(primary_body))
}

fn build_passthrough_response(status: StatusCode, headers: &HeaderMap, body: Body) -> Response {
    let mut builder = Response::builder().status(status);
    let hop_nominated = connection_nominated_headers(headers);
    for (name, value) in headers {
        if is_hop_by_hop_header(name, &hop_nominated) || name == header::CONTENT_LENGTH {
            continue;
        }
        builder = builder.header(name, value);
    }
    builder
        .body(body)
        .unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response())
}

fn collect_forwardable_headers(headers: &HeaderMap) -> Vec<(HeaderName, HeaderValue)> {
    let hop_nominated = connection_nominated_headers(headers);
    let mut out = Vec::with_capacity(headers.len());
    for (name, value) in headers {
        if is_hop_by_hop_header(name, &hop_nominated)
            || name == header::HOST
            || name == header::CONTENT_LENGTH
        {
            continue;
        }
        out.push((name.clone(), value.clone()));
    }
    out
}

fn connection_nominated_headers(headers: &HeaderMap) -> HashSet<String> {
    let mut set = HashSet::new();
    for val in headers.get_all(header::CONNECTION) {
        if let Ok(s) = val.to_str() {
            for token in s.split(',') {
                let t = token.trim();
                if !t.is_empty() {
                    set.insert(t.to_ascii_lowercase());
                }
            }
        }
    }
    set
}

fn is_hop_by_hop_header(name: &HeaderName, nominated: &HashSet<String>) -> bool {
    let lower = name.as_str();
    matches!(
        lower,
        "connection"
            | "keep-alive"
            | "proxy-authenticate"
            | "proxy-authorization"
            | "te"
            | "trailers"
            | "transfer-encoding"
            | "upgrade"
    ) || nominated.contains(lower)
}

/// Joins an upstream base URL (trimmed of trailing `/`) with a request's path-and-query.
pub fn join_upstream_url(base: &str, path_and_query: &str) -> String {
    let base_trimmed = base.trim_end_matches('/');
    if path_and_query.is_empty() {
        base_trimmed.to_owned()
    } else if path_and_query.starts_with('/') {
        format!("{base_trimmed}{path_and_query}")
    } else {
        format!("{base_trimmed}/{path_and_query}")
    }
}

/// Returns true if `path` targets a FHIR `/metadata` endpoint (e.g. `/metadata`, `/r4/metadata`, `/tx/r5/metadata/`).
pub fn is_metadata_path(path: &str) -> bool {
    let trimmed = path.trim_end_matches('/');
    trimmed
        .rsplit('/')
        .next()
        .is_some_and(|seg| seg.eq_ignore_ascii_case("metadata"))
}
