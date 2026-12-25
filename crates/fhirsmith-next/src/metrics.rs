//! Operational health, readiness, and Prometheus metrics for `fhirsmith-next`.
//!
//! Kept lightweight and lock-minimal so `/healthz`, `/readyz`, and `/metrics` never block on
//! the terminology worker pool (except the optional `$closure` SQLite totals read on `/metrics`,
//! which runs via `spawn_blocking` just like `/metrics/closure`).

use crate::release::Release;
use axum::http::Method;
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// Prometheus text exposition format 0.0.4 media type.
pub const PROMETHEUS_CONTENT_TYPE: &str = "text/plain; version=0.0.4; charset=utf-8";

const SERVICE_NAME: &str = env!("CARGO_PKG_NAME");
const SERVICE_VERSION: &str = env!("CARGO_PKG_VERSION");

/// Snapshot of `$closure` totals for Prometheus exposition.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ClosureSnapshot {
    pub tables: i64,
    pub concepts: i64,
    pub entries: i64,
    pub bytes: Option<u64>,
}

/// Extracts a [`ClosureSnapshot`] from the JSON payload returned by `Closure::totals`.
pub fn closure_snapshot_from_totals(totals: &Value) -> Option<ClosureSnapshot> {
    Some(ClosureSnapshot {
        tables: totals.get("tables")?.as_i64()?,
        concepts: totals.get("concepts")?.as_i64()?,
        entries: totals.get("entries")?.as_i64()?,
        bytes: totals.get("bytes").and_then(Value::as_u64),
    })
}

/// RAII guard that decrements the in-flight HTTP request gauge on drop.
pub struct InFlightGuard {
    metrics: Arc<Metrics>,
}

impl Drop for InFlightGuard {
    fn drop(&mut self) {
        self.metrics.in_flight.fetch_sub(1, Ordering::Relaxed);
    }
}

/// Process-scoped operational metrics and readiness state bound to an HTTP router.
pub struct Metrics {
    started_at: Instant,
    ready: AtomicBool,
    releases: Vec<&'static str>,
    closure_enabled: bool,
    in_flight: AtomicUsize,
    reloads: AtomicU64,
    reload_errors: AtomicU64,
    last_reload_unix: AtomicU64,
    requests: Mutex<BTreeMap<(&'static str, &'static str, &'static str), u64>>,
}

impl Metrics {
    /// Creates a new metrics collector for the given bound release prefixes (e.g. `["r3", "r4", "r5"]`).
    /// Starts ready because `http::router` is constructed after catalogs finish loading.
    pub fn new(releases: Vec<&'static str>, closure_enabled: bool) -> Self {
        Self {
            started_at: Instant::now(),
            ready: AtomicBool::new(true),
            releases,
            closure_enabled,
            in_flight: AtomicUsize::new(0),
            reloads: AtomicU64::new(0),
            reload_errors: AtomicU64::new(0),
            last_reload_unix: AtomicU64::new(0),
            requests: Mutex::new(BTreeMap::new()),
        }
    }

    /// Updates readiness (e.g. set `false` when graceful shutdown starts draining).
    pub fn set_ready(&self, ready: bool) {
        self.ready.store(ready, Ordering::Release);
    }

    /// Returns whether the router is currently ready to accept traffic.
    pub fn is_ready(&self) -> bool {
        self.ready.load(Ordering::Acquire)
    }

    /// Elapsed wall time since this router was initialized.
    pub fn uptime(&self) -> Duration {
        self.started_at.elapsed()
    }

    /// Marks one FHIR HTTP request as in-flight until the returned guard is dropped.
    pub fn track_in_flight(self: &Arc<Self>) -> InFlightGuard {
        self.in_flight.fetch_add(1, Ordering::Relaxed);
        InFlightGuard {
            metrics: Arc::clone(self),
        }
    }

    /// Records a completed FHIR HTTP request by release, low-cardinality operation, and HTTP status class.
    pub fn record_request(&self, release: Release, operation: &'static str, status: u16) {
        let key = (release_label(release), operation, status_class(status));
        let mut counts = self.requests.lock().unwrap_or_else(|e| e.into_inner());
        *counts.entry(key).or_insert(0) += 1;
    }

    /// Records a successful SIGHUP catalog reload and updates the last-reload Unix timestamp.
    pub fn record_reload(&self) {
        self.reloads.fetch_add(1, Ordering::Relaxed);
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs();
        self.last_reload_unix.store(now, Ordering::Relaxed);
    }

    /// Records a failed SIGHUP catalog reload attempt.
    pub fn record_reload_error(&self) {
        self.reload_errors.fetch_add(1, Ordering::Relaxed);
    }

    /// JSON payload for `GET /healthz`.
    pub fn healthz_json(&self) -> Value {
        json!({
            "status": "ok",
            "service": SERVICE_NAME,
            "version": SERVICE_VERSION,
            "uptimeSeconds": self.uptime().as_secs(),
        })
    }

    /// Readiness boolean and JSON payload for `GET /readyz`.
    pub fn readyz_json(&self) -> (bool, Value) {
        let ready = self.is_ready();
        let last_reload = self.last_reload_unix.load(Ordering::Relaxed);
        let endpoints: Vec<String> = self.releases.iter().map(|r| format!("/{r}")).collect();
        (
            ready,
            json!({
                "status": if ready { "ready" } else { "not_ready" },
                "service": SERVICE_NAME,
                "version": SERVICE_VERSION,
                "releases": self.releases,
                "endpoints": endpoints,
                "uptimeSeconds": self.uptime().as_secs(),
                "reloads": self.reloads.load(Ordering::Relaxed),
                "lastReloadUnixSeconds": (last_reload > 0).then_some(last_reload),
            }),
        )
    }

    /// Renders all metrics in Prometheus text exposition format 0.0.4.
    pub fn render_prometheus(
        &self,
        closure: Option<ClosureSnapshot>,
        worker_running: usize,
    ) -> String {
        let mut out = String::with_capacity(2048);

        let _ = writeln!(
            out,
            "# HELP fhirsmith_up Whether the fhirsmith-next HTTP process is alive (1 = up)."
        );
        let _ = writeln!(out, "# TYPE fhirsmith_up gauge");
        let _ = writeln!(out, "fhirsmith_up 1");

        let _ = writeln!(
            out,
            "# HELP fhirsmith_ready Whether fhirsmith-next endpoints are ready to serve traffic (1 = ready, 0 = not ready)."
        );
        let _ = writeln!(out, "# TYPE fhirsmith_ready gauge");
        let _ = writeln!(out, "fhirsmith_ready {}", u8::from(self.is_ready()));

        let _ = writeln!(
            out,
            "# HELP fhirsmith_uptime_seconds Seconds since the fhirsmith-next router started."
        );
        let _ = writeln!(out, "# TYPE fhirsmith_uptime_seconds gauge");
        let _ = writeln!(
            out,
            "fhirsmith_uptime_seconds {:.3}",
            self.uptime().as_secs_f64()
        );

        let _ = writeln!(
            out,
            "# HELP fhirsmith_http_requests_in_flight Number of FHIR HTTP requests currently in flight."
        );
        let _ = writeln!(out, "# TYPE fhirsmith_http_requests_in_flight gauge");
        let _ = writeln!(
            out,
            "fhirsmith_http_requests_in_flight {}",
            self.in_flight.load(Ordering::Relaxed)
        );

        let _ = writeln!(
            out,
            "# HELP fhirsmith_worker_running Number of jobs currently running on the terminology worker pool."
        );
        let _ = writeln!(out, "# TYPE fhirsmith_worker_running gauge");
        let _ = writeln!(out, "fhirsmith_worker_running {worker_running}");

        let _ = writeln!(
            out,
            "# HELP fhirsmith_http_requests_total Total completed FHIR HTTP requests by release, operation, and HTTP status class."
        );
        let _ = writeln!(out, "# TYPE fhirsmith_http_requests_total counter");
        {
            let counts = self.requests.lock().unwrap_or_else(|e| e.into_inner());
            for ((release, operation, status_class), count) in counts.iter() {
                let _ = writeln!(
                    out,
                    "fhirsmith_http_requests_total{{release=\"{release}\",operation=\"{operation}\",status_class=\"{status_class}\"}} {count}"
                );
            }
        }

        let _ = writeln!(
            out,
            "# HELP fhirsmith_reload_total Total successful SIGHUP catalog reloads."
        );
        let _ = writeln!(out, "# TYPE fhirsmith_reload_total counter");
        let _ = writeln!(
            out,
            "fhirsmith_reload_total {}",
            self.reloads.load(Ordering::Relaxed)
        );

        let _ = writeln!(
            out,
            "# HELP fhirsmith_reload_errors_total Total failed SIGHUP catalog reload attempts."
        );
        let _ = writeln!(out, "# TYPE fhirsmith_reload_errors_total counter");
        let _ = writeln!(
            out,
            "fhirsmith_reload_errors_total {}",
            self.reload_errors.load(Ordering::Relaxed)
        );

        let _ = writeln!(
            out,
            "# HELP fhirsmith_last_reload_timestamp_seconds Unix timestamp in seconds of the last successful SIGHUP reload (0 if never reloaded)."
        );
        let _ = writeln!(out, "# TYPE fhirsmith_last_reload_timestamp_seconds gauge");
        let _ = writeln!(
            out,
            "fhirsmith_last_reload_timestamp_seconds {}",
            self.last_reload_unix.load(Ordering::Relaxed)
        );

        let _ = writeln!(
            out,
            "# HELP fhirsmith_closure_enabled Whether the $closure operation is enabled (1 = enabled, 0 = disabled)."
        );
        let _ = writeln!(out, "# TYPE fhirsmith_closure_enabled gauge");
        let _ = writeln!(
            out,
            "fhirsmith_closure_enabled {}",
            u8::from(self.closure_enabled)
        );

        if let Some(c) = closure {
            let _ = writeln!(
                out,
                "# HELP fhirsmith_closure_tables Number of active $closure tables."
            );
            let _ = writeln!(out, "# TYPE fhirsmith_closure_tables gauge");
            let _ = writeln!(out, "fhirsmith_closure_tables {}", c.tables);

            let _ = writeln!(
                out,
                "# HELP fhirsmith_closure_concepts Total concepts across all $closure tables."
            );
            let _ = writeln!(out, "# TYPE fhirsmith_closure_concepts gauge");
            let _ = writeln!(out, "fhirsmith_closure_concepts {}", c.concepts);

            let _ = writeln!(
                out,
                "# HELP fhirsmith_closure_entries Total subsumption entries across all $closure tables."
            );
            let _ = writeln!(out, "# TYPE fhirsmith_closure_entries gauge");
            let _ = writeln!(out, "fhirsmith_closure_entries {}", c.entries);

            if let Some(bytes) = c.bytes {
                let _ = writeln!(
                    out,
                    "# HELP fhirsmith_closure_database_bytes Size of the $closure SQLite database and WAL in bytes."
                );
                let _ = writeln!(out, "# TYPE fhirsmith_closure_database_bytes gauge");
                let _ = writeln!(out, "fhirsmith_closure_database_bytes {bytes}");
            }
        }

        out
    }
}

/// Low-cardinality release label (`r3`, `r4`, `r5`, ...).
pub fn release_label(release: Release) -> &'static str {
    release.endpoint().trim_start_matches('/')
}

/// Low-cardinality HTTP status class label (`1xx`..`5xx`).
pub const fn status_class(status: u16) -> &'static str {
    match status {
        100..=199 => "1xx",
        200..=299 => "2xx",
        300..=399 => "3xx",
        400..=499 => "4xx",
        500..=599 => "5xx",
        _ => "other",
    }
}

/// Maps a FHIR HTTP request method and path to a bounded, low-cardinality Prometheus operation label.
pub fn classify_operation(method: &Method, path: &str, release: Release) -> &'static str {
    if *method == Method::OPTIONS {
        return "preflight";
    }
    let rest = path
        .strip_prefix("/tx")
        .unwrap_or(path)
        .strip_prefix(release.endpoint())
        .unwrap_or("");
    let trimmed = rest.trim_start_matches('/');
    let trimmed = trimmed.strip_suffix('/').unwrap_or(trimmed);
    if trimmed.is_empty() {
        return "root";
    }
    let mut parts = trimmed.split('/');
    let first = parts.next().unwrap_or("");
    let second = parts.next();
    let third = parts.next();
    if parts.next().is_some() {
        return "other";
    }
    if second.is_none() {
        if first.eq_ignore_ascii_case("metadata") {
            return "metadata";
        }
        if first.eq_ignore_ascii_case("$versions") {
            return "versions";
        }
        if first.eq_ignore_ascii_case("$cache-control") {
            return "cache-control";
        }
        if first.eq_ignore_ascii_case("$closure") {
            return "closure";
        }
        if is_fhir_resource(first) {
            return "search";
        }
        return "other";
    }
    if !is_fhir_resource(first) {
        return "other";
    }
    let second = second.unwrap_or("");
    match third {
        None => {
            if second.eq_ignore_ascii_case("_search") {
                "search"
            } else if let Some(op) = classify_fhir_op(second, false) {
                op
            } else if second.starts_with('$') {
                "other"
            } else {
                "read"
            }
        }
        Some(op_seg) => classify_fhir_op(op_seg, true).unwrap_or("other"),
    }
}

fn is_fhir_resource(segment: &str) -> bool {
    segment.eq_ignore_ascii_case("ValueSet")
        || segment.eq_ignore_ascii_case("CodeSystem")
        || segment.eq_ignore_ascii_case("ConceptMap")
}

fn classify_fhir_op(segment: &str, instance: bool) -> Option<&'static str> {
    if segment.eq_ignore_ascii_case("$expand") {
        Some("expand")
    } else if segment.eq_ignore_ascii_case("$validate-code") {
        Some("validate-code")
    } else if !instance && segment.eq_ignore_ascii_case("$batch-validate-code") {
        Some("batch-validate-code")
    } else if segment.eq_ignore_ascii_case("$lookup") {
        Some("lookup")
    } else if segment.eq_ignore_ascii_case("$subsumes") {
        Some("subsumes")
    } else if segment.eq_ignore_ascii_case("$translate") {
        Some("translate")
    } else if segment.eq_ignore_ascii_case("$compare") {
        Some("compare")
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn operation_classification_is_bounded_and_case_insensitive() {
        assert_eq!(
            classify_operation(&Method::GET, "/r4/", Release::R4),
            "root"
        );
        assert_eq!(
            classify_operation(&Method::GET, "/r4/metadata", Release::R4),
            "metadata"
        );
        assert_eq!(
            classify_operation(&Method::GET, "/tx/r5/$versions", Release::R5),
            "versions"
        );
        assert_eq!(
            classify_operation(&Method::POST, "/r4/$closure", Release::R4),
            "closure"
        );
        assert_eq!(
            classify_operation(&Method::GET, "/r4/$cache-control", Release::R4),
            "cache-control"
        );
        assert_eq!(
            classify_operation(&Method::GET, "/r4/ValueSet/$expand", Release::R4),
            "expand"
        );
        assert_eq!(
            classify_operation(&Method::POST, "/r4/ValueSet/my-id/$expand", Release::R4),
            "expand"
        );
        assert_eq!(
            classify_operation(&Method::POST, "/r4/CodeSystem/$validate-code", Release::R4),
            "validate-code"
        );
        assert_eq!(
            classify_operation(
                &Method::POST,
                "/r4/ValueSet/$batch-validate-code",
                Release::R4
            ),
            "batch-validate-code"
        );
        assert_eq!(
            classify_operation(&Method::GET, "/r3/CodeSystem/$lookup", Release::R3),
            "lookup"
        );
        assert_eq!(
            classify_operation(&Method::GET, "/r4/CodeSystem/x-sct", Release::R4),
            "read"
        );
        assert_eq!(
            classify_operation(&Method::POST, "/r5/ValueSet/_search", Release::R5),
            "search"
        );
        assert_eq!(
            classify_operation(&Method::OPTIONS, "/r4/ValueSet/$expand", Release::R4),
            "preflight"
        );
        assert_eq!(
            classify_operation(&Method::GET, "/r4/Patient/123", Release::R4),
            "other"
        );
    }

    #[test]
    fn prometheus_rendering_contains_expected_families() {
        let metrics = Arc::new(Metrics::new(vec!["r3", "r4", "r5"], true));
        {
            let _guard = metrics.track_in_flight();
            let text = metrics.render_prometheus(None, 2);
            assert!(text.contains("fhirsmith_http_requests_in_flight 1\n"));
            assert!(text.contains("fhirsmith_worker_running 2\n"));
        }
        metrics.record_request(Release::R4, "expand", 200);
        metrics.record_request(Release::R4, "expand", 200);
        metrics.record_request(Release::R5, "lookup", 404);
        metrics.record_reload();
        metrics.record_reload_error();

        let text = metrics.render_prometheus(
            Some(ClosureSnapshot {
                tables: 2,
                concepts: 15,
                entries: 30,
                bytes: Some(65536),
            }),
            0,
        );
        assert!(text.contains("fhirsmith_up 1\n"));
        assert!(text.contains("fhirsmith_ready 1\n"));
        assert!(text.contains("fhirsmith_http_requests_in_flight 0\n"));
        assert!(text.contains(
            "fhirsmith_http_requests_total{release=\"r4\",operation=\"expand\",status_class=\"2xx\"} 2\n"
        ));
        assert!(text.contains(
            "fhirsmith_http_requests_total{release=\"r5\",operation=\"lookup\",status_class=\"4xx\"} 1\n"
        ));
        assert!(text.contains("fhirsmith_reload_total 1\n"));
        assert!(text.contains("fhirsmith_reload_errors_total 1\n"));
        assert!(text.contains("fhirsmith_closure_enabled 1\n"));
        assert!(text.contains("fhirsmith_closure_tables 2\n"));
        assert!(text.contains("fhirsmith_closure_concepts 15\n"));
        assert!(text.contains("fhirsmith_closure_entries 30\n"));
        assert!(text.contains("fhirsmith_closure_database_bytes 65536\n"));
    }
}
