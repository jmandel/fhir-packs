use super::*;
use serde_json::Value;

#[test]
fn normalizes_volatile_fields_and_uuids_and_ports() {
    let primary = json!({
        "resourceType": "ValueSet",
        "id": "abc-1",
        "meta": { "lastUpdated": "2026-01-01T00:00:00Z" },
        "date": "2026-01-01",
        "text": { "status": "generated", "div": "<div>primary</div>" },
        "expansion": {
            "identifier": "urn:uuid:11111111-2222-3333-4444-555555555555",
            "timestamp": "2026-01-01T12:00:00Z",
            "total": 1,
            "parameter": [
                { "name": "x-system-cache-id", "valueString": "dc8fd4bc-091a-424a-8a3b-6198ef146891" },
                { "name": "source", "valueUri": "http://127.0.0.1:3000/r4/CodeSystem/cs" }
            ],
            "contains": [
                { "system": "http://example.org/cs", "code": "A", "display": "Alpha" }
            ]
        }
    });
    let shadow = json!({
        "resourceType": "ValueSet",
        "id": "xyz-9",
        "meta": { "lastUpdated": "2026-12-07T23:59:59Z" },
        "date": "2026-12-07",
        "text": { "status": "generated", "div": "<div>shadow</div>" },
        "expansion": {
            "identifier": "urn:uuid:aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee",
            "timestamp": "2026-12-07T23:59:59Z",
            "total": 1,
            "parameter": [
                { "name": "x-system-cache-id", "valueString": "99999999-8888-7777-6666-555555555555" },
                { "name": "source", "valueUri": "http://localhost:19730/r4/CodeSystem/cs" }
            ],
            "contains": [
                { "system": "http://example.org/cs", "code": "A", "display": "Alpha" }
            ]
        }
    });

    assert_eq!(normalize_json(&primary), normalize_json(&shadow));
}

#[test]
fn parameters_order_insensitive_by_name_but_keeps_repeated_name_order() {
    let p1 = json!({
        "resourceType": "Parameters",
        "parameter": [
            { "name": "result", "valueBoolean": true },
            { "name": "property", "part": [{ "name": "code", "valueCode": "p1" }] },
            { "name": "diagnostics", "valueString": "ran in 42 microseconds on 127.0.0.1:3000" },
            { "name": "display", "valueString": "Test" },
            { "name": "property", "part": [{ "name": "code", "valueCode": "p2" }] }
        ]
    });
    let p2 = json!({
        "resourceType": "Parameters",
        "parameter": [
            { "name": "display", "valueString": "Test" },
            { "name": "property", "part": [{ "name": "code", "valueCode": "p1" }] },
            { "name": "property", "part": [{ "name": "code", "valueCode": "p2" }] },
            { "name": "result", "valueBoolean": true }
        ]
    });
    let p_swapped_repeated = json!({
        "resourceType": "Parameters",
        "parameter": [
            { "name": "display", "valueString": "Test" },
            { "name": "property", "part": [{ "name": "code", "valueCode": "p2" }] },
            { "name": "property", "part": [{ "name": "code", "valueCode": "p1" }] },
            { "name": "result", "valueBoolean": true }
        ]
    });

    assert_eq!(normalize_json(&p1), normalize_json(&p2));
    assert_ne!(normalize_json(&p1), normalize_json(&p_swapped_repeated));
}

#[test]
fn redacts_secrets_and_bounds_utf8_safely() {
    let raw = r#"{"authorization":"Bearer secret-token-123","api_key":"k999","note":"café ☕"}"#;
    let redacted = redact_and_bound(raw, 256);
    assert!(!redacted.contains("secret-token-123"));
    assert!(!redacted.contains("k999"));
    assert!(redacted.contains("[REDACTED]"));

    let bounded = redact_and_bound("hello café world with lots of trailing text", 24);
    assert!(bounded.len() <= 24);
    assert!(bounded.ends_with("...[truncated]"));

    assert_eq!(
        redact_query("url=http%3A%2F%2Fexample.org&api_key=supersecret&code=123"),
        "url=http%3A%2F%2Fexample.org&api_key=[REDACTED]&code=123"
    );
}

#[test]
fn detects_metadata_paths() {
    assert!(is_metadata_path("/metadata"));
    assert!(is_metadata_path("/r4/metadata"));
    assert!(is_metadata_path("/tx/r5/metadata/"));
    assert!(is_metadata_path("/r4/METADATA"));
    assert!(!is_metadata_path("/r4/ValueSet/$expand"));
    assert!(!is_metadata_path("/r4/metadata-other"));
}

#[test]
fn compare_bodies_handles_deep_fhir_json_above_128_levels() {
    // Build a valid 160-level nested FHIR CodeSystem (exceeds serde_json's default 128-level
    // recursion limit, well within json_deep::MAX_DEPTH = 512) differing only in volatile `id`.
    fn deep_codesystem(id: &str, levels: usize) -> String {
        let mut s = format!(r#"{{"resourceType":"CodeSystem","id":"{id}","concept":["#);
        for i in 0..levels {
            s.push_str(&format!(r#"{{"code":"c{i}","concept":["#));
        }
        s.push_str(r#"{"code":"leaf"}"#);
        for _ in 0..levels {
            s.push_str("]}");
        }
        s.push_str("]}");
        s
    }

    let primary = deep_codesystem("primary-id", 80); // 160+ nested array/object levels
    let shadow = deep_codesystem("shadow-id", 80);
    assert!(serde_json::from_str::<Value>(&primary).is_err());
    assert_eq!(
        compare_responses(200, primary.as_bytes(), 200, shadow.as_bytes()),
        ComparisonOutcome::Equal
    );

    let deeper_diff = deep_codesystem("shadow-id", 81);
    assert!(matches!(
        compare_responses(200, primary.as_bytes(), 200, deeper_diff.as_bytes()),
        ComparisonOutcome::Diff {
            kind: DiffKind::Body,
            ..
        }
    ));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn oversized_primary_streams_through_and_byte_budget_drops_slow_shadow_payloads() {
    use tokio::sync::Notify;

    // 1. Oversized primary response (> max_body_bytes) passes through untouched while skipping shadow.
    let shadow_hits = Arc::new(AtomicUsize::new(0));
    let shadow_hits_srv = Arc::clone(&shadow_hits);
    let big_payload = "A".repeat(4096);
    let big_srv = big_payload.clone();
    let primary_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let primary_addr = primary_listener.local_addr().unwrap();
    let primary_app = Router::new().fallback(move || {
        let body = big_srv.clone();
        async move { (StatusCode::OK, body) }
    });
    let p_handle = tokio::spawn(async move {
        let _ = axum::serve(primary_listener, primary_app).await;
    });

    let shadow_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let shadow_addr = shadow_listener.local_addr().unwrap();
    let shadow_app = Router::new().fallback(move || {
        let hits = Arc::clone(&shadow_hits_srv);
        async move {
            hits.fetch_add(1, Ordering::SeqCst);
            (StatusCode::OK, "small")
        }
    });
    let s_handle = tokio::spawn(async move {
        let _ = axum::serve(shadow_listener, shadow_app).await;
    });

    let mut cfg = ShadowConfig::new(
        format!("http://{primary_addr}"),
        format!("http://{shadow_addr}"),
    );
    cfg.max_body_bytes = 512;
    let proxy = ShadowProxy::build(cfg).unwrap();
    let proxy_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let proxy_addr = proxy_listener.local_addr().unwrap();
    let metrics = Arc::clone(&proxy.metrics);
    let router = proxy.router;
    let dispatcher = proxy.dispatcher;
    let proxy_handle = tokio::spawn(async move {
        let _ = axum::serve(proxy_listener, router).await;
    });

    let client = reqwest::Client::builder().no_proxy().build().unwrap();
    let resp = client
        .get(format!("http://{proxy_addr}/r4/CodeSystem/big"))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let received = resp.bytes().await.unwrap();
    assert_eq!(received.len(), big_payload.len());
    let snap = metrics.snapshot();
    assert_eq!(snap.primary_requests_total, 1);
    assert_eq!(snap.shadow_dropped_total, 1);
    assert_eq!(shadow_hits.load(Ordering::SeqCst), 0);

    proxy_handle.abort();
    dispatcher.abort();
    p_handle.abort();
    s_handle.abort();

    // 2. Byte-budget Semaphore drops queued shadow tasks when slow shadow server holds bytes.
    let entered = Arc::new(Notify::new());
    let release = Arc::new(Notify::new());
    let entered_srv = Arc::clone(&entered);
    let release_srv = Arc::clone(&release);

    let p2_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let p2_addr = p2_listener.local_addr().unwrap();
    let p2_app = Router::new().fallback(|| async { (StatusCode::OK, "B".repeat(200)) });
    let p2_handle = tokio::spawn(async move {
        let _ = axum::serve(p2_listener, p2_app).await;
    });

    let s2_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let s2_addr = s2_listener.local_addr().unwrap();
    let s2_app = Router::new().fallback(move || {
        let e = Arc::clone(&entered_srv);
        let r = Arc::clone(&release_srv);
        async move {
            e.notify_one();
            r.notified().await;
            (StatusCode::OK, "B".repeat(200))
        }
    });
    let s2_handle = tokio::spawn(async move {
        let _ = axum::serve(s2_listener, s2_app).await;
    });

    let mut cfg2 = ShadowConfig::new(format!("http://{p2_addr}"), format!("http://{s2_addr}"));
    cfg2.max_in_flight = 1;
    cfg2.queue_capacity = 16; // Plenty of queue slots, but tight byte budget!
    cfg2.max_queue_bytes = 250; // Fits only 1 x 200B payload, NOT 2!
    let proxy2 = ShadowProxy::build(cfg2).unwrap();
    let p2_proxy_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let p2_proxy_addr = p2_proxy_listener.local_addr().unwrap();
    let metrics2 = Arc::clone(&proxy2.metrics);
    let router2 = proxy2.router;
    let dispatcher2 = proxy2.dispatcher;
    let p2_proxy_handle = tokio::spawn(async move {
        let _ = axum::serve(p2_proxy_listener, router2).await;
    });

    // First request occupies 200 of 250 byte permits and blocks in slow shadow.
    let r1 = client
        .get(format!("http://{p2_proxy_addr}/r4/a"))
        .send()
        .await
        .unwrap();
    assert_eq!(r1.status(), StatusCode::OK);
    tokio::time::timeout(Duration::from_secs(2), entered.notified())
        .await
        .unwrap();

    // Second request needs 200 bytes (> 50 remaining) -> dropped immediately by byte budget!
    let r2 = client
        .get(format!("http://{p2_proxy_addr}/r4/b"))
        .send()
        .await
        .unwrap();
    assert_eq!(r2.status(), StatusCode::OK);
    assert_eq!(metrics2.snapshot().shadow_dropped_total, 1);

    release.notify_waiters();
    for _ in 0..100 {
        let s = metrics2.snapshot();
        if s.shadow_equal_total == 1 && s.shadow_in_flight == 0 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert_eq!(metrics2.snapshot().shadow_equal_total, 1);

    p2_proxy_handle.abort();
    dispatcher2.abort();
    p2_handle.abort();
    s2_handle.abort();
}

#[test]
fn normalize_string_ascii_precheck_matches_all_volatile_patterns() {
    // Plain strings without volatile tokens pass through unchanged.
    assert_eq!(
        normalize_string("http://snomed.info/sct"),
        "http://snomed.info/sct"
    );
    assert_eq!(normalize_string("active"), "active");
    // UUID only
    assert_eq!(
        normalize_string("id 550e8400-e29b-41d4-a716-446655440000 done"),
        "id <uuid> done"
    );
    // Loopback host:port variants
    assert_eq!(
        normalize_string("http://127.0.0.1:8080/r4/ValueSet"),
        "http://HOST/r4/ValueSet"
    );
    assert_eq!(
        normalize_string("http://LOCALHOST:3000/r4"),
        "http://HOST/r4"
    );
    assert_eq!(normalize_string("http://[::1]:9000/r4"), "http://HOST/r4");
    // Microseconds timing
    assert_eq!(
        normalize_string("completed in 42 microseconds"),
        "completed in N microseconds"
    );
    // Combined
    assert_eq!(
        normalize_string(
            "req 550e8400-e29b-41d4-a716-446655440000 at http://127.0.0.1:8080 finished in 999 microseconds"
        ),
        "req <uuid> at http://HOST finished in N microseconds"
    );
}

#[tokio::test]
async fn shadow_diff_comparison_offloaded_records_diff() {
    let primary_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let primary_addr = primary_listener.local_addr().unwrap();
    let primary_app = Router::new().fallback(|| async {
        (
            StatusCode::OK,
            r#"{"resourceType":"Parameters","parameter":[{"name":"result","valueBoolean":true}]}"#,
        )
    });
    let primary_handle = tokio::spawn(async move {
        let _ = axum::serve(primary_listener, primary_app).await;
    });

    let shadow_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let shadow_addr = shadow_listener.local_addr().unwrap();
    let shadow_app = Router::new().fallback(|| async {
        (
            StatusCode::OK,
            r#"{"resourceType":"Parameters","parameter":[{"name":"result","valueBoolean":false}]}"#,
        )
    });
    let shadow_handle = tokio::spawn(async move {
        let _ = axum::serve(shadow_listener, shadow_app).await;
    });

    let cfg = ShadowConfig::new(
        format!("http://{primary_addr}"),
        format!("http://{shadow_addr}"),
    );
    let proxy = ShadowProxy::build(cfg).unwrap();
    let proxy_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let proxy_addr = proxy_listener.local_addr().unwrap();
    let metrics = Arc::clone(&proxy.metrics);
    let router = proxy.router;
    let dispatcher = proxy.dispatcher;
    let proxy_handle = tokio::spawn(async move {
        let _ = axum::serve(proxy_listener, router).await;
    });

    let client = reqwest::Client::new();
    let resp = client
        .get(format!("http://{proxy_addr}/r4/CodeSystem/$validate-code"))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);

    for _ in 0..100 {
        let s = metrics.snapshot();
        if s.shadow_diff_body_total == 1 && s.shadow_in_flight == 0 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert_eq!(metrics.snapshot().shadow_diff_body_total, 1);

    proxy_handle.abort();
    dispatcher.abort();
    primary_handle.abort();
    shadow_handle.abort();
}

#[test]
fn compare_responses_normalizes_volatile_fhir_xml_and_parameters() {
    let vs_primary = r#"<?xml version="1.0" encoding="UTF-8"?>
<ValueSet xmlns="http://hl7.org/fhir">
  <id value="vs-1"/>
  <meta><lastUpdated value="2026-01-01T00:00:00Z"/></meta>
  <date value="2026-01-01"/>
  <text><status value="generated"/><div xmlns="http://www.w3.org/1999/xhtml">primary</div></text>
  <expansion>
    <identifier value="urn:uuid:11111111-2222-3333-4444-555555555555"/>
    <timestamp value="2026-12-08T20:09:42.123Z"/>
    <total value="1"/>
    <contains>
      <system value="http://hl7.org/fhir/administrative-gender"/>
      <code value="female"/>
      <display value="Female"/>
    </contains>
  </expansion>
</ValueSet>"#;
    let vs_shadow = r#"<ValueSet xmlns="http://hl7.org/fhir"><id value="vs-9"/><meta><lastUpdated value="2026-12-08T12:00:00Z"/></meta><expansion><identifier value="urn:uuid:aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee"/><timestamp value="2026-12-08T14:09:43-06:00"/><total value="1"/><contains><system value="http://hl7.org/fhir/administrative-gender"/><code value="female"/><display value="Female"/></contains></expansion></ValueSet>"#;
    assert_eq!(
        compare_responses(200, vs_primary.as_bytes(), 200, vs_shadow.as_bytes()),
        ComparisonOutcome::Equal
    );

    let vs_diff = vs_shadow.replace(r#"<code value="female"/>"#, r#"<code value="male"/>"#);
    match compare_responses(200, vs_primary.as_bytes(), 200, vs_diff.as_bytes()) {
        ComparisonOutcome::Diff {
            kind: DiffKind::Body,
            summary,
        } => {
            assert!(
                summary.starts_with("normalized XML body differs at "),
                "unexpected summary: {summary}"
            );
        }
        other => panic!("expected XML body diff, got {other:?}"),
    }

    let params_primary = r#"<Parameters xmlns="http://hl7.org/fhir">
  <parameter><name value="result"/><valueBoolean value="true"/></parameter>
  <parameter><name value="diagnostics"/><valueString value="ran in 42 microseconds"/></parameter>
  <parameter><name value="display"/><valueString value="Diabetes mellitus"/></parameter>
</Parameters>"#;
    let params_shadow = r#"<Parameters xmlns="http://hl7.org/fhir">
  <parameter><name value="display"/><valueString value="Diabetes mellitus"/></parameter>
  <parameter><name value="result"/><valueBoolean value="true"/></parameter>
</Parameters>"#;
    assert_eq!(
        compare_responses(
            200,
            params_primary.as_bytes(),
            200,
            params_shadow.as_bytes()
        ),
        ComparisonOutcome::Equal
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn translates_cache_control_session_ids_between_primary_and_shadow() {
    const PRIMARY_CID: &str = "11111111-1111-4111-8111-111111111111";
    const SHADOW_CID: &str = "22222222-2222-4222-8222-222222222222";

    let primary_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let primary_addr = primary_listener.local_addr().unwrap();
    let primary_app = Router::new().fallback(|req: Request| async move {
        let path = req.uri().path().to_owned();
        let query = req.uri().query().unwrap_or_default().to_owned();
        let hdr = req
            .headers()
            .get("x-cache-id")
            .and_then(|v| v.to_str().ok())
            .map(str::to_owned);
        if path.ends_with("/$cache-control") && query.contains("mode=start") {
            let mut resp = (
                StatusCode::OK,
                format!(
                    r#"{{"resourceType":"Parameters","parameter":[{{"name":"cache-id","valueId":"{PRIMARY_CID}"}},{{"name":"sealed","valueBoolean":false}}]}}"#
                ),
            )
                .into_response();
            resp.headers_mut().insert(
                HeaderName::from_static("x-cache-id"),
                HeaderValue::from_static(PRIMARY_CID),
            );
            return resp;
        }
        if hdr.as_deref() == Some(PRIMARY_CID) {
            return (
                StatusCode::OK,
                r#"{"resourceType":"Parameters","parameter":[{"name":"result","valueBoolean":true}]}"#,
            )
                .into_response();
        }
        (StatusCode::NOT_FOUND, r#"{"resourceType":"OperationOutcome"}"#).into_response()
    });
    let primary_handle = tokio::spawn(async move {
        let _ = axum::serve(primary_listener, primary_app).await;
    });

    let shadow_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let shadow_addr = shadow_listener.local_addr().unwrap();
    let shadow_app = Router::new().fallback(|req: Request| async move {
        let path = req.uri().path().to_owned();
        let query = req.uri().query().unwrap_or_default().to_owned();
        let hdr = req
            .headers()
            .get("x-cache-id")
            .and_then(|v| v.to_str().ok())
            .map(str::to_owned);
        if path.ends_with("/$cache-control") && query.contains("mode=start") {
            // Delay shadow mode=start slightly to exercise pending-slot waiting.
            tokio::time::sleep(Duration::from_millis(40)).await;
            return (
                StatusCode::OK,
                format!(
                    r#"{{"resourceType":"Parameters","parameter":[{{"name":"cache-id","valueId":"{SHADOW_CID}"}},{{"name":"sealed","valueBoolean":false}}]}}"#
                ),
            )
                .into_response();
        }
        if hdr.as_deref() == Some(SHADOW_CID) {
            return (
                StatusCode::OK,
                r#"{"resourceType":"Parameters","parameter":[{"name":"result","valueBoolean":true}]}"#,
            )
                .into_response();
        }
        (StatusCode::NOT_FOUND, r#"{"resourceType":"OperationOutcome"}"#).into_response()
    });
    let shadow_handle = tokio::spawn(async move {
        let _ = axum::serve(shadow_listener, shadow_app).await;
    });

    let cfg = ShadowConfig::new(
        format!("http://{primary_addr}"),
        format!("http://{shadow_addr}"),
    );
    let proxy = ShadowProxy::build(cfg).unwrap();
    let proxy_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let proxy_addr = proxy_listener.local_addr().unwrap();
    let metrics = Arc::clone(&proxy.metrics);
    let router = proxy.router;
    let dispatcher = proxy.dispatcher;
    let proxy_handle = tokio::spawn(async move {
        let _ = axum::serve(proxy_listener, router).await;
    });

    let client = reqwest::Client::builder().no_proxy().build().unwrap();
    let start_resp = client
        .post(format!("http://{proxy_addr}/r4/$cache-control?mode=start"))
        .body(
            r#"{"resourceType":"Parameters","parameter":[{"name":"sealed","valueBoolean":false}]}"#,
        )
        .send()
        .await
        .unwrap();
    assert_eq!(start_resp.status(), StatusCode::OK);
    assert_eq!(
        start_resp
            .headers()
            .get("x-cache-id")
            .and_then(|v| v.to_str().ok()),
        Some(PRIMARY_CID)
    );

    // Immediately fire $validate-code and mode=end using primary's cache-id while shadow's
    // mode=start is still completing.
    let val_resp = client
        .post(format!("http://{proxy_addr}/r4/CodeSystem/$validate-code"))
        .header("x-cache-id", PRIMARY_CID)
        .body(r#"{"resourceType":"Parameters"}"#)
        .send()
        .await
        .unwrap();
    assert_eq!(val_resp.status(), StatusCode::OK);

    let end_resp = client
        .post(format!("http://{proxy_addr}/r4/$cache-control?mode=end"))
        .header("x-cache-id", PRIMARY_CID)
        .send()
        .await
        .unwrap();
    assert_eq!(end_resp.status(), StatusCode::OK);

    for _ in 0..100 {
        let s = metrics.snapshot();
        if s.shadow_compared_total == 3 && s.shadow_in_flight == 0 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(15)).await;
    }
    let snap = metrics.snapshot();
    assert_eq!(snap.primary_requests_total, 3);
    assert_eq!(snap.shadow_compared_total, 3);
    assert_eq!(snap.shadow_equal_total, 3);
    assert_eq!(snap.shadow_diff_status_total, 0);
    assert_eq!(snap.shadow_diff_body_total, 0);
    assert_eq!(snap.shadow_errors_total, 0);

    proxy_handle.abort();
    dispatcher.abort();
    primary_handle.abort();
    shadow_handle.abort();
}
