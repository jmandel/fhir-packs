//! Operational deployment tests: `/healthz`, `/readyz`, `/metrics` (Prometheus exposition),
//! `/metrics/closure` preservation, SIGHUP reload counters, and `deploy/manifest.example.json`.

use axum::body::Body;
use axum::http::{Method, Request, StatusCode, header};
use fhirsmith_next::closure::{Closure, Settings as ClosureSettings};
use fhirsmith_next::manifest::Manifest;
use fhirsmith_next::metrics::PROMETHEUS_CONTENT_TYPE;
use fhirsmith_next::session::SessionStore;
use fhirsmith_next::{Catalog, http};
use http_body_util::BodyExt;
use serde_json::{Value, json};
use std::path::Path;
use std::sync::Arc;
use tower::ServiceExt;

fn test_catalog() -> Arc<Catalog> {
    let cs = json!({
        "resourceType": "CodeSystem",
        "id": "ops-test-cs",
        "url": "http://example.org/fhir/CodeSystem/ops-test",
        "version": "1.0.0",
        "name": "OpsTestCS",
        "status": "active",
        "content": "complete",
        "concept": [
            {
                "code": "parent",
                "display": "Parent Concept",
                "concept": [
                    { "code": "child", "display": "Child Concept" }
                ]
            }
        ]
    });
    let vs = json!({
        "resourceType": "ValueSet",
        "id": "ops-test-vs",
        "url": "http://example.org/fhir/ValueSet/ops-test",
        "version": "1.0.0",
        "status": "active",
        "compose": {
            "include": [{ "system": "http://example.org/fhir/CodeSystem/ops-test" }]
        }
    });
    Arc::new(Catalog::load(vec![], vec![cs, vs]).expect("load test catalog"))
}

fn test_sessions() -> [Arc<SessionStore>; 4] {
    let open = |scope: &str| {
        Arc::new(
            SessionStore::open(Path::new(":memory:"), scope.into(), 60, 1024 * 1024)
                .expect("open memory session store"),
        )
    };
    [open("/r3"), open("/r4"), open("/r5"), open("/r6")]
}

async fn send(
    router: &axum::Router,
    method: Method,
    uri: &str,
    body: Option<String>,
) -> (StatusCode, axum::http::HeaderMap, String) {
    let mut builder = Request::builder().method(method).uri(uri);
    if body.is_some() {
        builder = builder.header(header::CONTENT_TYPE, "application/fhir+json");
    }
    let req = builder
        .body(match body {
            Some(s) => Body::from(s),
            None => Body::empty(),
        })
        .expect("build request");
    let resp = router.clone().oneshot(req).await.expect("oneshot response");
    let status = resp.status();
    let headers = resp.headers().clone();
    let bytes = resp
        .into_body()
        .collect()
        .await
        .expect("collect body")
        .to_bytes();
    (
        status,
        headers,
        String::from_utf8_lossy(&bytes).into_owned(),
    )
}

fn parse_prom_sample(body: &str, metric_line_prefix: &str) -> Option<f64> {
    body.lines().find_map(|line| {
        if line.starts_with('#') {
            return None;
        }
        let rest = line.strip_prefix(metric_line_prefix)?;
        if !rest.starts_with(' ') {
            return None;
        }
        rest.trim().parse::<f64>().ok()
    })
}

fn assert_valid_prometheus_exposition(body: &str) {
    assert!(
        body.ends_with('\n'),
        "Prometheus exposition must end with a trailing newline"
    );
    let mut seen_help = false;
    let mut seen_type = false;
    for (idx, line) in body.lines().enumerate() {
        let trimmed = line.trim();
        assert!(!trimmed.is_empty(), "unexpected blank line at {}", idx + 1);
        if let Some(rest) = trimmed.strip_prefix("# HELP ") {
            seen_help = true;
            assert!(rest.contains(' '), "malformed HELP line: {trimmed}");
        } else if let Some(rest) = trimmed.strip_prefix("# TYPE ") {
            seen_type = true;
            let mut parts = rest.split_whitespace();
            let _name = parts.next().expect("metric name in TYPE");
            let kind = parts.next().expect("metric type in TYPE");
            assert!(
                matches!(kind, "counter" | "gauge" | "histogram" | "summary"),
                "invalid metric type '{kind}' in line: {trimmed}"
            );
            assert!(parts.next().is_none(), "extra tokens in TYPE: {trimmed}");
        } else {
            assert!(
                !trimmed.starts_with('#'),
                "unexpected comment line: {trimmed}"
            );
            let (metric_part, val_part) = trimmed
                .rsplit_once(' ')
                .unwrap_or_else(|| panic!("metric sample missing value: {trimmed}"));
            let val: f64 = val_part
                .parse()
                .unwrap_or_else(|_| panic!("non-numeric metric value in: {trimmed}"));
            assert!(val.is_finite(), "non-finite metric value in: {trimmed}");
            assert!(
                metric_part.starts_with("fhirsmith_"),
                "unexpected metric prefix in: {trimmed}"
            );
        }
    }
    assert!(seen_help && seen_type, "missing HELP/TYPE metadata lines");
}

#[test]
fn deploy_manifest_example_parses_cleanly() {
    let example_path = Path::new(env!("CARGO_MANIFEST_DIR")).join("deploy/manifest.example.json");
    let raw = std::fs::read_to_string(&example_path)
        .unwrap_or_else(|e| panic!("read {}: {e}", example_path.display()));
    let manifest: Manifest = serde_json::from_str(&raw)
        .unwrap_or_else(|e| panic!("parse {}: {e}", example_path.display()));

    assert_eq!(manifest.listen.to_string(), "127.0.0.1:19730");
    assert_eq!(
        manifest.public_base_url.as_deref(),
        Some("https://tx.example.org/r4")
    );
    assert!(manifest.closure.enabled);
    assert!(manifest.closure.require_uuid_names);
    assert_eq!(manifest.closure.retention_days, 30);
    assert!(manifest.trust_proxy_headers);
    assert!(manifest.max_connections > 0);
    assert!(manifest.max_costly_per_client > 0);

    let eco = manifest
        .ecosystem
        .as_ref()
        .expect("ecosystem example block present");
    assert!(!eco.enabled, "ecosystem should be disabled by default");
    eco.validate()
        .expect("ecosystem example configuration must pass validation");
}

#[tokio::test]
async fn healthz_readyz_and_prometheus_metrics_track_requests_and_closure() {
    let cat = test_catalog();
    let closure_settings = ClosureSettings {
        enabled: true,
        database: Some(":memory:".into()),
        retention_days: 7,
        ..ClosureSettings::default()
    };
    let closure = Arc::new(
        Closure::open(closure_settings.clone(), Path::new(":memory:"))
            .expect("open in-memory closure"),
    );
    let mut manifest = Manifest::default();
    manifest.closure = closure_settings;
    let (router, _connections, reload) = http::router(
        [
            Arc::clone(&cat),
            Arc::clone(&cat),
            Arc::clone(&cat),
            Arc::clone(&cat),
        ],
        test_sessions(),
        Some(Arc::clone(&closure)),
        &manifest,
    );

    // 1. /healthz
    let (status, headers, body) = send(&router, Method::GET, "/healthz", None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        headers
            .get(header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok()),
        Some("application/json; charset=utf-8")
    );
    let health: Value = serde_json::from_str(&body).expect("parse /healthz JSON");
    assert_eq!(health["status"], "ok");
    assert_eq!(health["service"], "fhirsmith-next");
    assert!(health["uptimeSeconds"].is_u64());

    // 2. /readyz
    let (status, _, body) = send(&router, Method::GET, "/readyz", None).await;
    assert_eq!(status, StatusCode::OK);
    let ready: Value = serde_json::from_str(&body).expect("parse /readyz JSON");
    assert_eq!(ready["status"], "ready");
    assert_eq!(ready["releases"], json!(["r3", "r4", "r5", "r6"]));
    assert_eq!(ready["endpoints"], json!(["/r3", "/r4", "/r5", "/r6"]));
    assert_eq!(ready["reloads"], 0);
    assert!(ready["lastReloadUnixSeconds"].is_null());

    // 3. Drive FHIR traffic across R3/R4/R5/R6 and operations (including 2xx and 4xx)
    let (s, _, _) = send(&router, Method::GET, "/r3/metadata", None).await;
    assert_eq!(s, StatusCode::OK);
    let (s, _, _) = send(&router, Method::GET, "/r4/metadata", None).await;
    assert_eq!(s, StatusCode::OK);
    let (s, _, _) = send(&router, Method::GET, "/r5/$versions", None).await;
    assert_eq!(s, StatusCode::OK);
    let (s, _, _) = send(&router, Method::GET, "/r6/metadata", None).await;
    assert_eq!(s, StatusCode::OK);
    let (s, _, _) = send(
        &router,
        Method::GET,
        "/r4/ValueSet/$expand?url=http://example.org/fhir/ValueSet/ops-test",
        None,
    )
    .await;
    assert_eq!(s, StatusCode::OK);
    let (s, _, _) = send(
        &router,
        Method::GET,
        "/tx/r4/CodeSystem/$lookup?system=http://example.org/fhir/CodeSystem/ops-test&code=child",
        None,
    )
    .await;
    assert_eq!(s, StatusCode::OK);
    let (s, _, _) = send(&router, Method::GET, "/r4/CodeSystem/does-not-exist", None).await;
    assert_eq!(s, StatusCode::NOT_FOUND);

    // 4. Create a $closure table and add two related concepts
    let (s, _, _) = send(
        &router,
        Method::POST,
        "/r4/$closure",
        Some(
            json!({
                "resourceType": "Parameters",
                "parameter": [{ "name": "name", "valueString": "ops-table" }]
            })
            .to_string(),
        ),
    )
    .await;
    assert_eq!(s, StatusCode::OK);
    let (s, _, _) = send(
        &router,
        Method::POST,
        "/r4/$closure",
        Some(
            json!({
                "resourceType": "Parameters",
                "parameter": [
                    { "name": "name", "valueString": "ops-table" },
                    { "name": "concept", "valueCoding": { "system": "http://example.org/fhir/CodeSystem/ops-test", "code": "parent" } },
                    { "name": "concept", "valueCoding": { "system": "http://example.org/fhir/CodeSystem/ops-test", "code": "child" } }
                ]
            })
            .to_string(),
        ),
    )
    .await;
    assert_eq!(s, StatusCode::OK);

    // 5. Verify existing /metrics/closure JSON endpoint is unchanged
    let (s, _, closure_body) = send(&router, Method::GET, "/metrics/closure", None).await;
    assert_eq!(s, StatusCode::OK);
    let closure_json: Value =
        serde_json::from_str(&closure_body).expect("parse /metrics/closure JSON");
    assert_eq!(closure_json["tables"], 1);
    assert_eq!(closure_json["concepts"], 2);
    assert_eq!(closure_json["entries"], 1);
    assert_eq!(closure_json["retentionDays"], 7);

    // 6. Verify existing /metrics/answer-reuse still responds 200
    let (s, _, _) = send(&router, Method::GET, "/metrics/answer-reuse", None).await;
    assert_eq!(s, StatusCode::OK);

    // 7. Trigger in-process catalog reload and reload error
    reload.swap([
        Arc::clone(&cat),
        Arc::clone(&cat),
        Arc::clone(&cat),
        Arc::clone(&cat),
    ]);
    reload.record_reload_error();

    // 8. Scrape /metrics in Prometheus text exposition format
    let (s, headers, prom) = send(&router, Method::GET, "/metrics", None).await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(
        headers
            .get(header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok()),
        Some(PROMETHEUS_CONTENT_TYPE)
    );
    assert_valid_prometheus_exposition(&prom);

    assert_eq!(parse_prom_sample(&prom, "fhirsmith_up"), Some(1.0));
    assert_eq!(parse_prom_sample(&prom, "fhirsmith_ready"), Some(1.0));
    assert!(
        parse_prom_sample(&prom, "fhirsmith_uptime_seconds").is_some_and(|v| v >= 0.0),
        "uptime missing in:\n{prom}"
    );
    assert_eq!(
        parse_prom_sample(&prom, "fhirsmith_http_requests_in_flight"),
        Some(0.0)
    );
    assert_eq!(
        parse_prom_sample(
            &prom,
            "fhirsmith_http_requests_total{release=\"r3\",operation=\"metadata\",status_class=\"2xx\"}"
        ),
        Some(1.0)
    );
    assert_eq!(
        parse_prom_sample(
            &prom,
            "fhirsmith_http_requests_total{release=\"r4\",operation=\"metadata\",status_class=\"2xx\"}"
        ),
        Some(1.0)
    );
    assert_eq!(
        parse_prom_sample(
            &prom,
            "fhirsmith_http_requests_total{release=\"r5\",operation=\"versions\",status_class=\"2xx\"}"
        ),
        Some(1.0)
    );
    assert_eq!(
        parse_prom_sample(
            &prom,
            "fhirsmith_http_requests_total{release=\"r6\",operation=\"metadata\",status_class=\"2xx\"}"
        ),
        Some(1.0)
    );
    assert_eq!(
        parse_prom_sample(
            &prom,
            "fhirsmith_http_requests_total{release=\"r4\",operation=\"expand\",status_class=\"2xx\"}"
        ),
        Some(1.0)
    );
    assert_eq!(
        parse_prom_sample(
            &prom,
            "fhirsmith_http_requests_total{release=\"r4\",operation=\"lookup\",status_class=\"2xx\"}"
        ),
        Some(1.0)
    );
    assert_eq!(
        parse_prom_sample(
            &prom,
            "fhirsmith_http_requests_total{release=\"r4\",operation=\"read\",status_class=\"4xx\"}"
        ),
        Some(1.0)
    );
    assert_eq!(
        parse_prom_sample(
            &prom,
            "fhirsmith_http_requests_total{release=\"r4\",operation=\"closure\",status_class=\"2xx\"}"
        ),
        Some(2.0)
    );
    assert_eq!(
        parse_prom_sample(&prom, "fhirsmith_reload_total"),
        Some(1.0)
    );
    assert_eq!(
        parse_prom_sample(&prom, "fhirsmith_reload_errors_total"),
        Some(1.0)
    );
    assert!(
        parse_prom_sample(&prom, "fhirsmith_last_reload_timestamp_seconds")
            .is_some_and(|v| v > 1_700_000_000.0)
    );
    assert_eq!(
        parse_prom_sample(&prom, "fhirsmith_closure_enabled"),
        Some(1.0)
    );
    assert_eq!(
        parse_prom_sample(&prom, "fhirsmith_closure_tables"),
        Some(1.0)
    );
    assert_eq!(
        parse_prom_sample(&prom, "fhirsmith_closure_concepts"),
        Some(2.0)
    );
    assert_eq!(
        parse_prom_sample(&prom, "fhirsmith_closure_entries"),
        Some(1.0)
    );

    // 9. Readiness flips to 503 during shutdown while liveness stays 200
    reload.set_ready(false);
    let (s, _, ready_down) = send(&router, Method::GET, "/readyz", None).await;
    assert_eq!(s, StatusCode::SERVICE_UNAVAILABLE);
    let ready_down_json: Value = serde_json::from_str(&ready_down).expect("parse not_ready JSON");
    assert_eq!(ready_down_json["status"], "not_ready");
    let (s, _, _) = send(&router, Method::GET, "/healthz", None).await;
    assert_eq!(s, StatusCode::OK);
    let (s, _, prom_down) = send(&router, Method::GET, "/metrics", None).await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(parse_prom_sample(&prom_down, "fhirsmith_ready"), Some(0.0));
}

#[cfg(unix)]
#[tokio::test]
async fn live_binary_sighup_increments_reload_metrics_and_preserves_closure() {
    use crate::common::server::TestServer;
    use std::time::Duration;

    let dir = tempfile::tempdir().expect("create tempdir");
    let cs_path = dir.path().join("CodeSystem-ops.json");
    std::fs::write(
        &cs_path,
        json!({
            "resourceType": "CodeSystem",
            "id": "ops-live",
            "url": "http://example.org/fhir/CodeSystem/ops-live",
            "version": "1.0.0",
            "status": "active",
            "content": "complete",
            "concept": [{ "code": "alpha", "display": "Alpha" }]
        })
        .to_string(),
    )
    .expect("write CodeSystem");

    let manifest_path = dir.path().join("manifest.json");
    let valid_manifest = json!({
        "listen": "127.0.0.1:0",
        "session_db": "sessions.sqlite",
        "closure": { "enabled": true, "database": "closure.db" },
        "r3_resources": ["CodeSystem-ops.json"],
        "resources": ["CodeSystem-ops.json"],
        "r5_resources": ["CodeSystem-ops.json"]
    })
    .to_string();
    std::fs::write(&manifest_path, &valid_manifest).expect("write manifest");

    let mut server = TestServer::start(&manifest_path);
    let addr = server.addr();

    let client = reqwest::Client::builder()
        .no_proxy()
        .timeout(Duration::from_secs(5))
        .build()
        .expect("build reqwest client");
    let base = format!("http://{addr}");

    // Initial probes
    let hz_text = client
        .get(format!("{base}/healthz"))
        .send()
        .await
        .expect("GET /healthz")
        .text()
        .await
        .expect("read /healthz");
    let hz: Value = serde_json::from_str(&hz_text).expect("parse /healthz");
    assert_eq!(hz["status"], "ok");

    let rz_text = client
        .get(format!("{base}/readyz"))
        .send()
        .await
        .expect("GET /readyz")
        .text()
        .await
        .expect("read /readyz");
    let rz: Value = serde_json::from_str(&rz_text).expect("parse /readyz");
    assert_eq!(rz["status"], "ready");
    assert_eq!(rz["reloads"], 0);

    // Hit /r4 lookup and /metrics/closure
    let lookup_resp = client
        .get(format!(
            "{base}/r4/CodeSystem/$lookup?system=http://example.org/fhir/CodeSystem/ops-live&code=alpha"
        ))
        .send()
        .await
        .expect("GET $lookup");
    assert_eq!(lookup_resp.status(), reqwest::StatusCode::OK);

    let closure_text = client
        .get(format!("{base}/metrics/closure"))
        .send()
        .await
        .expect("GET /metrics/closure")
        .text()
        .await
        .expect("read /metrics/closure");
    let closure_json: Value = serde_json::from_str(&closure_text).expect("parse /metrics/closure");
    assert_eq!(closure_json["tables"], 0);
    assert!(closure_json["bytes"].as_u64().is_some_and(|b| b > 0));

    // Send SIGHUP for valid reload
    server.send_sighup();
    server.wait_for_log("Reload complete", Duration::from_secs(10));

    let rz_after_text = client
        .get(format!("{base}/readyz"))
        .send()
        .await
        .expect("GET /readyz after reload")
        .text()
        .await
        .expect("read /readyz after reload");
    let rz_after: Value = serde_json::from_str(&rz_after_text).expect("parse /readyz after reload");
    assert_eq!(rz_after["reloads"], 1);
    assert!(
        rz_after["lastReloadUnixSeconds"]
            .as_u64()
            .is_some_and(|ts| ts > 1_700_000_000)
    );

    // Corrupt manifest and send SIGHUP to verify reload_errors_total increments
    std::fs::write(&manifest_path, "{ not valid json").expect("corrupt manifest");
    server.send_sighup();
    server.wait_for_log("Reload failed", Duration::from_secs(10));

    let prom_resp = client
        .get(format!("{base}/metrics"))
        .send()
        .await
        .expect("GET /metrics");
    assert_eq!(prom_resp.status(), reqwest::StatusCode::OK);
    assert_eq!(
        prom_resp
            .headers()
            .get(reqwest::header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok()),
        Some(PROMETHEUS_CONTENT_TYPE)
    );
    let prom = prom_resp.text().await.expect("read /metrics text");
    assert_valid_prometheus_exposition(&prom);
    assert_eq!(
        parse_prom_sample(&prom, "fhirsmith_reload_total"),
        Some(1.0)
    );
    assert_eq!(
        parse_prom_sample(&prom, "fhirsmith_reload_errors_total"),
        Some(1.0)
    );
    assert!(
        parse_prom_sample(&prom, "fhirsmith_last_reload_timestamp_seconds")
            .is_some_and(|v| v > 1_700_000_000.0)
    );
    assert_eq!(
        parse_prom_sample(
            &prom,
            "fhirsmith_http_requests_total{release=\"r4\",operation=\"lookup\",status_class=\"2xx\"}"
        ),
        Some(1.0)
    );
    assert!(
        parse_prom_sample(&prom, "fhirsmith_closure_database_bytes").is_some_and(|b| b > 0.0),
        "expected file-backed closure bytes metric in:\n{prom}"
    );

    // Graceful shutdown via SIGTERM
    server.send_sigterm();
    let status = server.wait_exit().expect("wait for child exit");
    assert!(status.success(), "server exited non-zero: {status:?}");
}
