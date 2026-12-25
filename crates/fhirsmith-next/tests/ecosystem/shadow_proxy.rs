//! Offline deterministic integration tests for the `tx-shadow` shadow-diff proxy.

use axum::Router;
use axum::body::Bytes;
use axum::extract::Request;
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::IntoResponse;
use fhirsmith_next::metrics::PROMETHEUS_CONTENT_TYPE;
use fhirsmith_next::shadow::{MetricsSnapshot, ShadowConfig, ShadowMetrics, ShadowProxy};
use serde_json::{Value, json};
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tempfile::NamedTempFile;
use tokio::net::TcpListener;
use tokio::sync::Notify;

async fn spawn_router(router: Router) -> (String, tokio::task::JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind ephemeral port");
    let addr = listener.local_addr().expect("local addr");
    let handle = tokio::spawn(async move {
        let _ = axum::serve(listener, router).await;
    });
    (format!("http://{addr}"), handle)
}

async fn spawn_proxy(
    config: ShadowConfig,
) -> (
    String,
    Arc<ShadowMetrics>,
    tokio::task::JoinHandle<()>,
    ShadowProxyGuard,
) {
    let proxy = ShadowProxy::build(config).expect("build shadow proxy");
    let metrics = Arc::clone(&proxy.metrics);
    let router = proxy.router.clone();
    let (url, server_handle) = spawn_router(router).await;
    (url, metrics, server_handle, ShadowProxyGuard(proxy))
}

struct ShadowProxyGuard(ShadowProxy);

impl Drop for ShadowProxyGuard {
    fn drop(&mut self) {
        self.0.abort_dispatcher();
    }
}

fn http_client() -> reqwest::Client {
    reqwest::Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(5))
        .build()
        .expect("build test client")
}

async fn wait_for_metrics<F>(metrics: &ShadowMetrics, pred: F) -> MetricsSnapshot
where
    F: Fn(MetricsSnapshot) -> bool,
{
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let snap = metrics.snapshot();
        if pred(snap) {
            return snap;
        }
        assert!(
            Instant::now() < deadline,
            "timed out waiting for shadow metrics; last snapshot: {snap:?}"
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

fn read_ndjson(path: &Path) -> Vec<Value> {
    let content = std::fs::read_to_string(path).expect("read diff log");
    content
        .lines()
        .filter(|l| !l.trim().is_empty())
        .map(|l| serde_json::from_str::<Value>(l).expect("valid NDJSON line"))
        .collect()
}

fn parse_prom_metric(body: &str, prefix: &str) -> Option<u64> {
    body.lines().find_map(|line| {
        if line.starts_with('#') {
            return None;
        }
        let rest = line.strip_prefix(prefix)?;
        if !rest.starts_with(' ') {
            return None;
        }
        rest.trim().parse::<u64>().ok()
    })
}

#[derive(Debug, Clone)]
struct CapturedRequest {
    method: String,
    uri: String,
    accept: Option<String>,
    accept_language: Option<String>,
    content_type: Option<String>,
    cache_id: Option<String>,
    body: String,
}

fn capture_from_parts(
    req_method: &axum::http::Method,
    uri: &axum::http::Uri,
    headers: &HeaderMap,
    body: &Bytes,
) -> CapturedRequest {
    let hdr = |name: &str| {
        headers
            .get(name)
            .and_then(|v| v.to_str().ok())
            .map(str::to_owned)
    };
    CapturedRequest {
        method: req_method.to_string(),
        uri: uri.to_string(),
        accept: hdr("accept"),
        accept_language: hdr("accept-language"),
        content_type: hdr("content-type"),
        cache_id: hdr("x-cache-id"),
        body: String::from_utf8_lossy(body).into_owned(),
    }
}

#[tokio::test]
async fn exact_match_forwards_headers_and_body_with_zero_diffs() {
    let primary_seen: Arc<Mutex<Vec<CapturedRequest>>> = Arc::new(Mutex::new(Vec::new()));
    let shadow_seen: Arc<Mutex<Vec<CapturedRequest>>> = Arc::new(Mutex::new(Vec::new()));

    let make_backend = |seen: Arc<Mutex<Vec<CapturedRequest>>>, custom_hdr: &'static str| {
        Router::new().fallback(move |req: Request| {
            let seen = Arc::clone(&seen);
            async move {
                let (parts, body) = req.into_parts();
                let bytes = axum::body::to_bytes(body, 1024 * 1024).await.unwrap();
                seen.lock().unwrap().push(capture_from_parts(
                    &parts.method,
                    &parts.uri,
                    &parts.headers,
                    &bytes,
                ));
                let payload = json!({
                    "resourceType": "Parameters",
                    "parameter": [
                        { "name": "result", "valueBoolean": true },
                        { "name": "display", "valueString": "Active" }
                    ]
                });
                let mut resp = (StatusCode::OK, axum::Json(payload)).into_response();
                resp.headers_mut()
                    .insert("x-backend-origin", HeaderValue::from_static(custom_hdr));
                resp
            }
        })
    };

    let (primary_url, p_handle) =
        spawn_router(make_backend(Arc::clone(&primary_seen), "primary")).await;
    let (shadow_url, s_handle) =
        spawn_router(make_backend(Arc::clone(&shadow_seen), "shadow")).await;

    let diff_file = NamedTempFile::new().expect("temp diff file");
    let mut cfg = ShadowConfig::new(&primary_url, &shadow_url);
    cfg.diff_log = Some(diff_file.path().to_path_buf());
    let (proxy_url, metrics, proxy_handle, _guard) = spawn_proxy(cfg).await;

    let client = http_client();

    // 1. GET with query string & FHIR headers
    let resp_get = client
        .get(format!(
            "{proxy_url}/r4/CodeSystem/$validate-code?url=http%3A%2F%2Fexample.org%2Fcs&code=active"
        ))
        .header("Accept", "application/fhir+json")
        .header("Accept-Language", "en-US")
        .header("X-Cache-Id", "cache-123")
        .send()
        .await
        .expect("GET through proxy");
    assert_eq!(resp_get.status(), StatusCode::OK);
    assert_eq!(
        resp_get
            .headers()
            .get("x-backend-origin")
            .and_then(|v| v.to_str().ok()),
        Some("primary"),
        "primary response headers must pass through untouched"
    );
    let body_get: Value = serde_json::from_slice(&resp_get.bytes().await.unwrap()).unwrap();
    assert_eq!(body_get["resourceType"], "Parameters");

    // 2. POST with JSON Parameters body
    let post_payload =
        r#"{"resourceType":"Parameters","parameter":[{"name":"code","valueCode":"active"}]}"#;
    let resp_post = client
        .post(format!("{proxy_url}/r4/ValueSet/$validate-code"))
        .header("Accept", "application/fhir+json")
        .header("Content-Type", "application/fhir+json")
        .header("Accept-Language", "fr")
        .header("X-Cache-Id", "cache-456")
        .body(post_payload)
        .send()
        .await
        .expect("POST through proxy");
    assert_eq!(resp_post.status(), StatusCode::OK);

    let snap = wait_for_metrics(&metrics, |s| {
        s.shadow_compared_total == 2 && s.shadow_in_flight == 0
    })
    .await;
    assert_eq!(snap.primary_requests_total, 2);
    assert_eq!(snap.shadow_equal_total, 2);
    assert_eq!(snap.shadow_diff_status_total, 0);
    assert_eq!(snap.shadow_diff_body_total, 0);
    assert_eq!(snap.shadow_diff_error_total, 0);
    assert_eq!(snap.shadow_dropped_total, 0);
    assert_eq!(snap.shadow_errors_total, 0);

    // Verify both primary and shadow received identical method, path, query, headers, and body
    let p_reqs = primary_seen.lock().unwrap().clone();
    let s_reqs = shadow_seen.lock().unwrap().clone();
    assert_eq!(p_reqs.len(), 2);
    assert_eq!(s_reqs.len(), 2);
    for (p, s) in p_reqs.iter().zip(s_reqs.iter()) {
        assert_eq!(p.method, s.method);
        assert_eq!(p.uri, s.uri);
        assert_eq!(p.accept, s.accept);
        assert_eq!(p.accept_language, s.accept_language);
        assert_eq!(p.content_type, s.content_type);
        assert_eq!(p.cache_id, s.cache_id);
        assert_eq!(p.body, s.body);
    }
    assert_eq!(s_reqs[0].cache_id.as_deref(), Some("cache-123"));
    assert_eq!(s_reqs[0].accept_language.as_deref(), Some("en-US"));
    assert_eq!(s_reqs[1].body, post_payload);
    assert_eq!(
        s_reqs[1].content_type.as_deref(),
        Some("application/fhir+json")
    );

    // Zero diffs written to NDJSON log
    assert!(read_ndjson(diff_file.path()).is_empty());

    // Check /shadow/healthz and /shadow/metrics exposition
    let health = client
        .get(format!("{proxy_url}/shadow/healthz"))
        .send()
        .await
        .expect("GET /shadow/healthz");
    assert_eq!(health.status(), StatusCode::OK);
    assert_eq!(
        health
            .headers()
            .get(header::CACHE_CONTROL)
            .and_then(|v| v.to_str().ok()),
        Some("no-store")
    );
    let health_json: Value = serde_json::from_slice(&health.bytes().await.unwrap()).unwrap();
    assert_eq!(health_json["status"], "ok");
    assert_eq!(health_json["service"], "tx-shadow");

    let metrics_resp = client
        .get(format!("{proxy_url}/shadow/metrics"))
        .send()
        .await
        .expect("GET /shadow/metrics");
    assert_eq!(metrics_resp.status(), StatusCode::OK);
    assert_eq!(
        metrics_resp
            .headers()
            .get(header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok()),
        Some(PROMETHEUS_CONTENT_TYPE)
    );
    assert_eq!(
        metrics_resp
            .headers()
            .get(header::CACHE_CONTROL)
            .and_then(|v| v.to_str().ok()),
        Some("no-store")
    );
    let prom_text = metrics_resp.text().await.unwrap();
    assert_eq!(
        parse_prom_metric(&prom_text, "primary_requests_total"),
        Some(2)
    );
    assert_eq!(
        parse_prom_metric(&prom_text, "shadow_compared_total"),
        Some(2)
    );
    assert_eq!(parse_prom_metric(&prom_text, "shadow_equal_total"), Some(2));
    assert_eq!(
        parse_prom_metric(&prom_text, "shadow_diff_total{kind=\"status\"}"),
        Some(0)
    );
    assert_eq!(
        parse_prom_metric(&prom_text, "shadow_diff_total{kind=\"body\"}"),
        Some(0)
    );
    assert_eq!(
        parse_prom_metric(&prom_text, "shadow_diff_total{kind=\"shadow-error\"}"),
        Some(0)
    );
    assert_eq!(
        parse_prom_metric(&prom_text, "shadow_dropped_total"),
        Some(0)
    );
    assert_eq!(
        parse_prom_metric(&prom_text, "shadow_errors_total"),
        Some(0)
    );
    assert_eq!(parse_prom_metric(&prom_text, "shadow_in_flight"), Some(0));

    proxy_handle.abort();
    p_handle.abort();
    s_handle.abort();
}

#[tokio::test]
async fn volatile_only_differences_normalize_cleanly_as_equal() {
    let primary_router = Router::new().fallback(|req: Request| async move {
        if req.uri().path().contains("$expand") {
            let body = json!({
                "resourceType": "ValueSet",
                "id": "primary-id-1",
                "meta": { "lastUpdated": "2026-01-01T00:00:00Z" },
                "date": "2026-01-01",
                "text": { "status": "generated", "div": "<div>primary narrative</div>" },
                "expansion": {
                    "identifier": "urn:uuid:11111111-1111-4111-8111-111111111111",
                    "timestamp": "2026-01-01T00:00:01Z",
                    "total": 1,
                    "parameter": [
                        { "name": "x-system-cache-id", "valueString": "dc8fd4bc-091a-424a-8a3b-6198ef146891" },
                        { "name": "server", "valueUri": "http://127.0.0.1:3000/r4" }
                    ],
                    "contains": [{ "system": "http://example.org/cs", "code": "A", "display": "Alpha" }]
                }
            });
            (StatusCode::OK, axum::Json(body)).into_response()
        } else {
            let body = json!({
                "resourceType": "Parameters",
                "parameter": [
                    { "name": "result", "valueBoolean": true },
                    { "name": "diagnostics", "valueString": "validated in 123 microseconds on 127.0.0.1:3000" },
                    { "name": "property", "part": [{ "name": "code", "valueCode": "p1" }] },
                    { "name": "display", "valueString": "Alpha" },
                    { "name": "property", "part": [{ "name": "code", "valueCode": "p2" }] }
                ]
            });
            (StatusCode::OK, axum::Json(body)).into_response()
        }
    });

    let shadow_router = Router::new().fallback(|req: Request| async move {
        if req.uri().path().contains("$expand") {
            let body = json!({
                "resourceType": "ValueSet",
                "id": "shadow-id-999",
                "meta": { "lastUpdated": "2026-12-07T12:34:56Z" },
                "date": "2026-12-07",
                "text": { "status": "generated", "div": "<div>different shadow narrative</div>" },
                "expansion": {
                    "identifier": "urn:uuid:99999999-9999-4999-8999-999999999999",
                    "timestamp": "2026-12-07T12:34:57Z",
                    "total": 1,
                    "parameter": [
                        { "name": "x-system-cache-id", "valueString": "aaaaaaaa-bbbb-4ccc-8ddd-eeeeeeeeeeee" },
                        { "name": "server", "valueUri": "http://localhost:19730/r4" }
                    ],
                    "contains": [{ "system": "http://example.org/cs", "code": "A", "display": "Alpha" }]
                }
            });
            (StatusCode::OK, axum::Json(body)).into_response()
        } else {
            // Parameters in different order across names, same repeated-name order, different diagnostics
            let body = json!({
                "resourceType": "Parameters",
                "parameter": [
                    { "name": "display", "valueString": "Alpha" },
                    { "name": "property", "part": [{ "name": "code", "valueCode": "p1" }] },
                    { "name": "property", "part": [{ "name": "code", "valueCode": "p2" }] },
                    { "name": "result", "valueBoolean": true },
                    { "name": "diagnostics", "valueString": "shadow took 999 microseconds" }
                ]
            });
            (StatusCode::OK, axum::Json(body)).into_response()
        }
    });

    let (primary_url, p_handle) = spawn_router(primary_router).await;
    let (shadow_url, s_handle) = spawn_router(shadow_router).await;

    let diff_file = NamedTempFile::new().expect("temp diff file");
    let mut cfg = ShadowConfig::new(&primary_url, &shadow_url);
    cfg.diff_log = Some(diff_file.path().to_path_buf());
    let (proxy_url, metrics, proxy_handle, _guard) = spawn_proxy(cfg).await;

    let client = http_client();
    let r1 = client
        .get(format!(
            "{proxy_url}/r4/ValueSet/$expand?url=http://example.org/vs"
        ))
        .send()
        .await
        .unwrap();
    assert_eq!(r1.status(), StatusCode::OK);
    let r1_json: Value = serde_json::from_slice(&r1.bytes().await.unwrap()).unwrap();
    // Primary response must be untouched (keeps primary's exact timestamp and UUID!)
    assert_eq!(r1_json["id"], "primary-id-1");
    assert_eq!(
        r1_json["expansion"]["identifier"],
        "urn:uuid:11111111-1111-4111-8111-111111111111"
    );

    let r2 = client
        .post(format!("{proxy_url}/r4/CodeSystem/$lookup"))
        .header("Content-Type", "application/fhir+json")
        .body(r#"{"resourceType":"Parameters"}"#)
        .send()
        .await
        .unwrap();
    assert_eq!(r2.status(), StatusCode::OK);

    let snap = wait_for_metrics(&metrics, |s| {
        s.shadow_compared_total == 2 && s.shadow_in_flight == 0
    })
    .await;
    assert_eq!(snap.primary_requests_total, 2);
    assert_eq!(snap.shadow_equal_total, 2);
    assert_eq!(snap.shadow_diff_body_total, 0);
    assert_eq!(snap.shadow_diff_status_total, 0);
    assert!(read_ndjson(diff_file.path()).is_empty());

    proxy_handle.abort();
    p_handle.abort();
    s_handle.abort();
}

#[tokio::test]
async fn real_status_and_body_diffs_logged_as_redacted_bounded_ndjson() {
    let primary_router = Router::new().fallback(|req: Request| async move {
        if req.uri().path().contains("status-diff") {
            let body = json!({
                "resourceType": "Parameters",
                "parameter": [{ "name": "result", "valueBoolean": true }]
            });
            (StatusCode::OK, axum::Json(body)).into_response()
        } else {
            let body = json!({
                "resourceType": "Parameters",
                "parameter": [
                    { "name": "result", "valueBoolean": true },
                    { "name": "note", "valueString": format!("Bearer super-secret-jwt-123 {}", "x".repeat(500)) }
                ]
            });
            (StatusCode::OK, axum::Json(body)).into_response()
        }
    });

    let shadow_router = Router::new().fallback(|req: Request| async move {
        if req.uri().path().contains("status-diff") {
            let body = json!({
                "resourceType": "OperationOutcome",
                "issue": [{ "severity": "error", "code": "not-found" }]
            });
            (StatusCode::UNPROCESSABLE_ENTITY, axum::Json(body)).into_response()
        } else {
            let body = json!({
                "resourceType": "Parameters",
                "parameter": [
                    { "name": "result", "valueBoolean": false },
                    { "name": "note", "valueString": "shadow-different" }
                ]
            });
            (StatusCode::OK, axum::Json(body)).into_response()
        }
    });

    let (primary_url, p_handle) = spawn_router(primary_router).await;
    let (shadow_url, s_handle) = spawn_router(shadow_router).await;

    let diff_file = NamedTempFile::new().expect("temp diff file");
    let mut cfg = ShadowConfig::new(&primary_url, &shadow_url);
    cfg.diff_log = Some(diff_file.path().to_path_buf());
    cfg.snippet_bytes = 180;
    let (proxy_url, metrics, proxy_handle, _guard) = spawn_proxy(cfg).await;

    let client = http_client();

    // 1. Status diff
    let r1 = client
        .get(format!(
            "{proxy_url}/r4/ValueSet/status-diff?code=123&api_key=leakme"
        ))
        .send()
        .await
        .unwrap();
    assert_eq!(r1.status(), StatusCode::OK);

    // 2. Semantic body diff
    let r2 = client
        .post(format!(
            "{proxy_url}/r4/CodeSystem/$validate-code?token=secret99"
        ))
        .header("Content-Type", "application/fhir+json")
        .body(r#"{"resourceType":"Parameters"}"#)
        .send()
        .await
        .unwrap();
    assert_eq!(r2.status(), StatusCode::OK);

    let snap = wait_for_metrics(&metrics, |s| {
        s.shadow_compared_total == 2 && s.shadow_in_flight == 0
    })
    .await;
    assert_eq!(snap.primary_requests_total, 2);
    assert_eq!(snap.shadow_equal_total, 0);
    assert_eq!(snap.shadow_diff_status_total, 1);
    assert_eq!(snap.shadow_diff_body_total, 1);
    assert_eq!(snap.shadow_errors_total, 0);

    let records = read_ndjson(diff_file.path());
    assert_eq!(records.len(), 2);

    let status_rec = records
        .iter()
        .find(|r| r["kind"] == "status")
        .expect("status diff record");
    assert_eq!(status_rec["method"], "GET");
    assert_eq!(status_rec["path"], "/r4/ValueSet/status-diff");
    assert_eq!(status_rec["query"], "code=123&api_key=[REDACTED]");
    assert_eq!(status_rec["primary_status"], 200);
    assert_eq!(status_rec["shadow_status"], 422);

    let body_rec = records
        .iter()
        .find(|r| r["kind"] == "body")
        .expect("body diff record");
    assert_eq!(body_rec["method"], "POST");
    assert_eq!(body_rec["path"], "/r4/CodeSystem/$validate-code");
    assert_eq!(body_rec["query"], "token=[REDACTED]");
    assert_eq!(body_rec["primary_status"], 200);
    assert_eq!(body_rec["shadow_status"], 200);
    let primary_snippet = body_rec["primary_snippet"].as_str().unwrap();
    assert!(
        primary_snippet.len() <= 180,
        "snippet must be bounded: len={}",
        primary_snippet.len()
    );
    assert!(primary_snippet.ends_with("...[truncated]"));
    assert!(
        !primary_snippet.contains("super-secret-jwt-123"),
        "Bearer token must be redacted in snippet: {primary_snippet}"
    );
    assert!(primary_snippet.contains("Bearer [REDACTED]"));

    // Verify /shadow/metrics matches exact counts
    let prom_text = client
        .get(format!("{proxy_url}/shadow/metrics"))
        .send()
        .await
        .unwrap()
        .text()
        .await
        .unwrap();
    assert_eq!(
        parse_prom_metric(&prom_text, "primary_requests_total"),
        Some(2)
    );
    assert_eq!(
        parse_prom_metric(&prom_text, "shadow_compared_total"),
        Some(2)
    );
    assert_eq!(parse_prom_metric(&prom_text, "shadow_equal_total"), Some(0));
    assert_eq!(
        parse_prom_metric(&prom_text, "shadow_diff_total{kind=\"status\"}"),
        Some(1)
    );
    assert_eq!(
        parse_prom_metric(&prom_text, "shadow_diff_total{kind=\"body\"}"),
        Some(1)
    );
    assert_eq!(
        parse_prom_metric(&prom_text, "shadow_diff_total{kind=\"shadow-error\"}"),
        Some(0)
    );

    proxy_handle.abort();
    p_handle.abort();
    s_handle.abort();
}

#[tokio::test]
async fn slow_hung_and_unreachable_shadow_never_delay_or_fail_primary() {
    let primary_router = Router::new().fallback(|| async {
        (
            StatusCode::OK,
            axum::Json(json!({"resourceType": "Parameters", "parameter": [{"name": "ok", "valueBoolean": true}]})),
        )
    });
    let (primary_url, p_handle) = spawn_router(primary_router).await;

    // Case A: Hung shadow server sleeping 3 seconds while shadow_timeout_ms = 120ms
    let slow_shadow_router = Router::new().fallback(|| async {
        tokio::time::sleep(Duration::from_secs(3)).await;
        StatusCode::OK
    });
    let (slow_shadow_url, s_handle) = spawn_router(slow_shadow_router).await;

    let diff_file = NamedTempFile::new().expect("temp diff file");
    let mut cfg = ShadowConfig::new(&primary_url, &slow_shadow_url);
    cfg.shadow_timeout_ms = 120;
    cfg.diff_log = Some(diff_file.path().to_path_buf());
    let (proxy_url, metrics, proxy_handle, _guard) = spawn_proxy(cfg).await;

    let client = http_client();
    let started = Instant::now();
    let resp = client
        .get(format!("{proxy_url}/r4/ValueSet/$expand"))
        .send()
        .await
        .expect("primary must succeed even when shadow hangs");
    let elapsed = started.elapsed();
    assert_eq!(resp.status(), StatusCode::OK);
    assert!(
        elapsed < Duration::from_millis(500),
        "primary response must not wait on hung shadow (elapsed={elapsed:?})"
    );

    let snap = wait_for_metrics(&metrics, |s| {
        s.shadow_errors_total == 1 && s.shadow_in_flight == 0
    })
    .await;
    assert_eq!(snap.primary_requests_total, 1);
    assert_eq!(snap.shadow_compared_total, 0);
    assert_eq!(snap.shadow_diff_error_total, 1);

    let records = read_ndjson(diff_file.path());
    assert_eq!(records.len(), 1);
    assert_eq!(records[0]["kind"], "shadow-error");
    assert_eq!(records[0]["primary_status"], 200);
    assert!(records[0]["shadow_status"].is_null());
    assert!(
        records[0]["error"]
            .as_str()
            .unwrap_or("")
            .contains("timeout")
    );

    proxy_handle.abort();
    s_handle.abort();

    // Case B: Unreachable shadow server (ephemeral port immediately closed)
    let closed_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let closed_addr = closed_listener.local_addr().unwrap();
    drop(closed_listener);

    let diff_file2 = NamedTempFile::new().expect("temp diff file 2");
    let mut cfg2 = ShadowConfig::new(&primary_url, format!("http://{closed_addr}"));
    cfg2.diff_log = Some(diff_file2.path().to_path_buf());
    let (proxy_url2, metrics2, proxy_handle2, _guard2) = spawn_proxy(cfg2).await;

    let started2 = Instant::now();
    let resp2 = client
        .get(format!("{proxy_url2}/r4/CodeSystem/$lookup"))
        .send()
        .await
        .expect("primary must succeed when shadow is unreachable");
    assert_eq!(resp2.status(), StatusCode::OK);
    assert!(started2.elapsed() < Duration::from_millis(500));

    let snap2 = wait_for_metrics(&metrics2, |s| {
        s.shadow_errors_total == 1 && s.shadow_in_flight == 0
    })
    .await;
    assert_eq!(snap2.primary_requests_total, 1);
    assert_eq!(snap2.shadow_diff_error_total, 1);
    let records2 = read_ndjson(diff_file2.path());
    assert_eq!(records2.len(), 1);
    assert_eq!(records2[0]["kind"], "shadow-error");

    proxy_handle2.abort();
    p_handle.abort();
}

#[tokio::test]
async fn backpressure_queue_overflow_drops_excess_shadow_tasks_without_blocking_primary() {
    let primary_router = Router::new().fallback(|| async {
        (
            StatusCode::OK,
            axum::Json(json!({"resourceType": "Parameters", "parameter": []})),
        )
    });

    // Gate shadow requests using a deterministic barrier so the single in-flight worker stays busy
    // until we explicitly release it.
    let first_entered = Arc::new(Notify::new());
    let release_gate = Arc::new(Notify::new());
    let shadow_hits = Arc::new(AtomicUsize::new(0));

    let shadow_router = Router::new().fallback({
        let first_entered = Arc::clone(&first_entered);
        let release_gate = Arc::clone(&release_gate);
        let shadow_hits = Arc::clone(&shadow_hits);
        move || {
            let first_entered = Arc::clone(&first_entered);
            let release_gate = Arc::clone(&release_gate);
            let shadow_hits = Arc::clone(&shadow_hits);
            async move {
                let n = shadow_hits.fetch_add(1, Ordering::SeqCst);
                if n == 0 {
                    first_entered.notify_one();
                    release_gate.notified().await;
                }
                (
                    StatusCode::OK,
                    axum::Json(json!({"resourceType": "Parameters", "parameter": []})),
                )
            }
        }
    });

    let (primary_url, p_handle) = spawn_router(primary_router).await;
    let (shadow_url, s_handle) = spawn_router(shadow_router).await;

    let diff_file = NamedTempFile::new().expect("temp diff file");
    let mut cfg = ShadowConfig::new(&primary_url, &shadow_url);
    cfg.max_in_flight = 1;
    cfg.queue_capacity = 2;
    cfg.shadow_timeout_ms = 5_000;
    cfg.diff_log = Some(diff_file.path().to_path_buf());
    let (proxy_url, metrics, proxy_handle, _guard) = spawn_proxy(cfg).await;

    let client = http_client();

    // Request 1 occupies the single in-flight shadow permit and parks on `release_gate`.
    let r1 = client
        .get(format!("{proxy_url}/r4/ValueSet/$expand?n=1"))
        .send()
        .await
        .unwrap();
    assert_eq!(r1.status(), StatusCode::OK);
    tokio::time::timeout(Duration::from_secs(2), first_entered.notified())
        .await
        .expect("first shadow task should enter handler");
    assert_eq!(metrics.snapshot().shadow_in_flight, 1);

    // Send 9 more requests while the 1 worker is occupied:
    // queue_capacity = 2 accepts exactly 2 queued items, and the remaining 7 drop immediately!
    let burst_started = Instant::now();
    for i in 2..=10 {
        let resp = client
            .get(format!("{proxy_url}/r4/ValueSet/$expand?n={i}"))
            .send()
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
    }
    assert!(
        burst_started.elapsed() < Duration::from_secs(1),
        "backpressure must never block primary traffic"
    );

    let mid = metrics.snapshot();
    assert_eq!(mid.primary_requests_total, 10);
    assert_eq!(mid.shadow_in_flight, 1);
    assert_eq!(
        mid.shadow_dropped_total, 7,
        "with max_in_flight=1 and queue_capacity=2, exactly 7 of 10 burst requests must drop"
    );

    // Release the barrier and verify the 3 accepted shadow requests (1 in-flight + 2 queued) complete cleanly.
    release_gate.notify_waiters();
    let final_snap = wait_for_metrics(&metrics, |s| {
        s.shadow_compared_total == 3 && s.shadow_in_flight == 0
    })
    .await;
    assert_eq!(final_snap.primary_requests_total, 10);
    assert_eq!(final_snap.shadow_equal_total, 3);
    assert_eq!(final_snap.shadow_dropped_total, 7);
    assert_eq!(final_snap.shadow_errors_total, 0);
    assert_eq!(shadow_hits.load(Ordering::SeqCst), 3);

    // Confirm /shadow/metrics reports exact numbers
    let prom_text = client
        .get(format!("{proxy_url}/shadow/metrics"))
        .send()
        .await
        .unwrap()
        .text()
        .await
        .unwrap();
    assert_eq!(
        parse_prom_metric(&prom_text, "primary_requests_total"),
        Some(10)
    );
    assert_eq!(
        parse_prom_metric(&prom_text, "shadow_compared_total"),
        Some(3)
    );
    assert_eq!(parse_prom_metric(&prom_text, "shadow_equal_total"), Some(3));
    assert_eq!(
        parse_prom_metric(&prom_text, "shadow_dropped_total"),
        Some(7)
    );
    assert_eq!(parse_prom_metric(&prom_text, "shadow_in_flight"), Some(0));

    proxy_handle.abort();
    p_handle.abort();
    s_handle.abort();
}

#[tokio::test]
async fn ignore_metadata_and_max_body_bytes_enforcement() {
    let shadow_hits = Arc::new(AtomicUsize::new(0));
    let primary_router = Router::new().fallback(|req: Request| async move {
        let body = if req.uri().path().ends_with("/metadata") {
            json!({"resourceType": "CapabilityStatement", "software": {"name": "PrimaryJS"}})
        } else {
            json!({"resourceType": "Parameters", "parameter": [{"name": "ok", "valueBoolean": true}]})
        };
        (StatusCode::OK, axum::Json(body))
    });
    let shadow_router = Router::new().fallback({
        let shadow_hits = Arc::clone(&shadow_hits);
        move || {
            let shadow_hits = Arc::clone(&shadow_hits);
            async move {
                shadow_hits.fetch_add(1, Ordering::SeqCst);
                let body = json!({"resourceType": "Parameters", "parameter": [{"name": "ok", "valueBoolean": true}]});
                (StatusCode::OK, axum::Json(body))
            }
        }
    });

    let (primary_url, p_handle) = spawn_router(primary_router).await;
    let (shadow_url, s_handle) = spawn_router(shadow_router).await;

    let diff_file = NamedTempFile::new().expect("temp diff file");
    let mut cfg = ShadowConfig::new(&primary_url, &shadow_url);
    cfg.ignore_metadata = true;
    cfg.max_body_bytes = 128;
    cfg.diff_log = Some(diff_file.path().to_path_buf());
    let (proxy_url, metrics, proxy_handle, _guard) = spawn_proxy(cfg).await;

    let client = http_client();

    // 1. /r4/metadata must be served by primary, NOT sent to shadow
    let meta = client
        .get(format!("{proxy_url}/r4/metadata?mode=terminology"))
        .send()
        .await
        .unwrap();
    assert_eq!(meta.status(), StatusCode::OK);
    let meta_json: Value = serde_json::from_slice(&meta.bytes().await.unwrap()).unwrap();
    assert_eq!(meta_json["software"]["name"], "PrimaryJS");

    // 2. Non-metadata request IS shadowed
    let op = client
        .post(format!("{proxy_url}/r4/CodeSystem/$validate-code"))
        .header("Content-Type", "application/fhir+json")
        .body(r#"{"resourceType":"Parameters"}"#)
        .send()
        .await
        .unwrap();
    assert_eq!(op.status(), StatusCode::OK);

    // 3. Oversized request body (> 128 bytes) returns HTTP 413 immediately
    let huge = client
        .post(format!("{proxy_url}/r4/ValueSet/$expand"))
        .body("x".repeat(256))
        .send()
        .await
        .unwrap();
    assert_eq!(huge.status(), StatusCode::PAYLOAD_TOO_LARGE);

    let snap = wait_for_metrics(&metrics, |s| {
        s.shadow_compared_total == 1 && s.shadow_in_flight == 0
    })
    .await;
    assert_eq!(snap.primary_requests_total, 2);
    assert_eq!(snap.shadow_equal_total, 1);
    assert_eq!(shadow_hits.load(Ordering::SeqCst), 1);
    assert!(read_ndjson(diff_file.path()).is_empty());

    proxy_handle.abort();
    p_handle.abort();
    s_handle.abort();
}
