//! Security, OOM, SSRF-Redirect, Slow-Drip Timeout, Adversarial JSON Fuzzing,
//! 16-Worker Stampede, and Live Reload Regression Suite for `src/ecosystem.rs`.
//!
//! 100% offline & deterministic: uses local mock axum/TCP servers and a fixed-seed
//! mutation fuzzer. Never reaches external networks.

use axum::{
    Json, Router,
    body::Body,
    extract::{Query, State},
    http::{HeaderMap, Request, StatusCode, header},
    response::IntoResponse,
    routing::{get, post},
};
use fhirsmith_next::{
    Catalog,
    ecosystem::{
        self, Config, EcosystemResolver, is_non_public_ip, is_valid_remote_base_url, outcome_text,
        parse_json_object_bounded, parse_lookup_parameters,
    },
    engine::execute_release,
    http,
    manifest::Manifest,
    release::Release,
    session::SessionStore,
};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::net::IpAddr;
use std::path::Path;
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, AtomicUsize, Ordering},
};
use std::time::{Duration, Instant};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tower::ServiceExt;

fn param<'a>(res: &'a Value, name: &str) -> Option<&'a Value> {
    res["parameter"]
        .as_array()?
        .iter()
        .find(|p| p["name"] == name)
}

async fn spawn_axum(router: Router) -> (String, tokio::task::JoinHandle<()>) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let handle = tokio::spawn(async move {
        let _ = axum::serve(listener, router).await;
    });
    (format!("http://{addr}"), handle)
}

fn build_test_router(catalog: Arc<Catalog>) -> (Router, http::ReloadHandle) {
    let manifest = Manifest::default();
    let sessions = [
        Arc::new(SessionStore::open(Path::new(":memory:"), "/r3".into(), 60, 1024 * 1024).unwrap()),
        Arc::new(SessionStore::open(Path::new(":memory:"), "/r4".into(), 60, 1024 * 1024).unwrap()),
        Arc::new(SessionStore::open(Path::new(":memory:"), "/r5".into(), 60, 1024 * 1024).unwrap()),
        Arc::new(SessionStore::open(Path::new(":memory:"), "/r6".into(), 60, 1024 * 1024).unwrap()),
    ];
    let (router, _conns, reload) = http::router(
        [catalog.clone(), catalog.clone(), catalog.clone(), catalog],
        sessions,
        None,
        &manifest,
    );
    (router, reload)
}

async fn post_json(app: &Router, uri: &str, body: &Value) -> (StatusCode, Value) {
    let req = Request::builder()
        .method("POST")
        .uri(uri)
        .header("content-type", "application/fhir+json")
        .header("accept", "application/fhir+json")
        .body(Body::from(serde_json::to_vec(body).unwrap()))
        .unwrap();
    let resp = app.clone().oneshot(req).await.unwrap();
    let status = resp.status();
    let bytes = axum::body::to_bytes(resp.into_body(), 4 * 1024 * 1024)
        .await
        .unwrap();
    let json: Value = serde_json::from_slice(&bytes).unwrap_or_else(|e| {
        panic!(
            "non-JSON response (status {status}): {e}: {}",
            String::from_utf8_lossy(&bytes)
        )
    });
    (status, json)
}

// -----------------------------------------------------------------------------
// 1. SSRF IP classification matrix (IPv4, IPv6, mapped, compatible, CGNAT, etc.)
// -----------------------------------------------------------------------------

#[test]
fn ssrf_ip_range_classification_covers_all_rfc6890_special_ranges() {
    let blocked = [
        // IPv4 non-public
        "0.0.0.0",
        "0.1.2.3",
        "0.255.255.255",
        "10.0.0.1",
        "10.255.255.254",
        "100.64.0.1",
        "100.127.255.254",
        "127.0.0.1",
        "127.0.0.2",
        "127.255.255.254",
        "169.254.0.1",
        "169.254.169.254",
        "172.16.0.1",
        "172.31.255.254",
        "192.0.0.1",
        "192.0.2.1",
        "192.88.99.1",
        "192.168.0.1",
        "192.168.255.254",
        "198.18.0.1",
        "198.19.255.254",
        "198.51.100.1",
        "203.0.113.1",
        "224.0.0.1",
        "239.255.255.255",
        "240.0.0.1",
        "255.255.255.255",
        // IPv6 non-public
        "::",
        "::1",
        "::ffff:0.0.0.0",
        "::ffff:127.0.0.1",
        "::ffff:10.0.0.1",
        "::ffff:100.64.0.1",
        "::ffff:169.254.169.254",
        "::ffff:192.168.1.1",
        "::ffff:198.18.0.1",
        "::ffff:224.0.0.1",
        "::127.0.0.1",
        "::169.254.169.254",
        "::8.8.8.8", // deprecated IPv4-compatible ::/96
        "::ffff:0:127.0.0.1",
        "64:ff9b::127.0.0.1",
        "64:ff9b::169.254.169.254",
        "64:ff9b:1::1",
        "100::1",
        "fc00::1",
        "fd12:3456:789a::1",
        "fe80::1",
        "febf::1",
        "fec0::1",
        "ff02::1",
        "ff0e::1",
        "2001::1",
        "2001:2::1",
        "2001:10::1",
        "2001:20::1",
        "2001:db8::1",
        "2002:7f00:0001::1",
    ];
    for s in blocked {
        let ip: IpAddr = s.parse().unwrap_or_else(|e| panic!("bad test IP {s}: {e}"));
        assert!(
            is_non_public_ip(ip),
            "expected non-public IP {s} to be blocked"
        );
    }

    let allowed = [
        "1.1.1.1",
        "8.8.8.8",
        "9.9.9.9",
        "100.63.255.254",
        "100.128.0.1",
        "172.15.255.254",
        "172.32.0.1",
        "198.17.255.254",
        "198.20.0.1",
        "203.0.114.1",
        "2606:4700:4700::1111",
        "2001:4860:4860::8888",
        "2a00:1450:4001::1",
        "::ffff:8.8.8.8",
        "::ffff:1.1.1.1",
    ];
    for s in allowed {
        let ip: IpAddr = s.parse().unwrap_or_else(|e| panic!("bad test IP {s}: {e}"));
        assert!(
            !is_non_public_ip(ip),
            "expected public IP {s} to be allowed"
        );
    }
}

// -----------------------------------------------------------------------------
// 2. Direct SSRF blocking when allow_private_addresses = false (0 packets hit)
// -----------------------------------------------------------------------------

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn ssrf_blocks_direct_private_loopback_imds_and_localhost_requests() {
    let hits = Arc::new(AtomicUsize::new(0));
    let hits_srv = Arc::clone(&hits);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let app = Router::new().route(
        "/{*rest}",
        get(move || {
            let h = Arc::clone(&hits_srv);
            async move {
                h.fetch_add(1, Ordering::SeqCst);
                Json(json!({ "authoritative": [] }))
            }
        }),
    );
    let handle = tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });

    let blocked_registries = vec![
        format!("http://127.0.0.1:{}/tx-reg", addr.port()),
        format!("http://localhost:{}/tx-reg", addr.port()),
        format!("http://sub.localhost:{}/tx-reg", addr.port()),
        format!("http://2130706433:{}/tx-reg", addr.port()),
        format!("http://0x7f000001:{}/tx-reg", addr.port()),
        format!("http://[::1]:{}/tx-reg", addr.port()),
        format!("http://[::ffff:127.0.0.1]:{}/tx-reg", addr.port()),
        format!("http://0.0.0.0:{}/tx-reg", addr.port()),
        "http://169.254.169.254/tx-reg".to_owned(),
        "http://100.64.0.1/tx-reg".to_owned(),
        "http://10.0.0.1/tx-reg".to_owned(),
    ];

    for reg in blocked_registries {
        let cfg = Config {
            enabled: true,
            registry_url: reg.clone(),
            allow_private_addresses: false,
            timeout_ms: 1_500,
            ..Config::default()
        };
        let resolver = EcosystemResolver::new(cfg).unwrap();
        let outcome = resolver
            .resolve_provider(
                "http://example.org/cs/ssrf",
                None,
                Release::R4,
                || Ok(()),
                None,
            )
            .unwrap();
        assert!(
            outcome.provider.is_none(),
            "SSRF URL {reg} must not resolve"
        );
        assert!(
            outcome
                .problems
                .iter()
                .any(|(_, why)| why.contains("Blocked request to non-public address")),
            "expected SSRF block diagnostic for {reg}, got {:?}",
            outcome.problems
        );
    }

    assert_eq!(
        hits.load(Ordering::SeqCst),
        0,
        "local listener must receive ZERO requests when allow_private_addresses=false"
    );
    handle.abort();
}

// -----------------------------------------------------------------------------
// 3. HTTP Redirect security: unsafe schemes, loops, cross-origin API-key leak
// -----------------------------------------------------------------------------

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn redirects_block_unsafe_schemes_loops_and_cross_origin_api_key_leak() {
    // Target server B on a DIFFERENT port (different origin) that must NEVER receive API key!
    let b_hits = Arc::new(AtomicUsize::new(0));
    let b_leaked_keys = Arc::new(Mutex::new(Vec::<String>::new()));
    let b_hits_srv = Arc::clone(&b_hits);
    let b_leaked_srv = Arc::clone(&b_leaked_keys);
    let b_app = Router::new().route(
        "/{*rest}",
        get(move |headers: HeaderMap| {
            let hits = Arc::clone(&b_hits_srv);
            let leaked = Arc::clone(&b_leaked_srv);
            async move {
                hits.fetch_add(1, Ordering::SeqCst);
                if let Some(k) = headers.get("api-key").and_then(|v| v.to_str().ok()) {
                    leaked.lock().unwrap().push(k.to_owned());
                }
                Json(json!({ "resourceType": "TerminologyCapabilities", "codeSystem": [] }))
            }
        }),
    );
    let (b_base, b_handle) = spawn_axum(b_app).await;

    // Server A (keyed with "srv-a" -> "super-secret-api-key") redirects to configurable Location.
    #[derive(Clone)]
    struct RedirState {
        status: Arc<Mutex<StatusCode>>,
        location: Arc<Mutex<String>>,
        same_origin_key: Arc<Mutex<Option<String>>>,
        post_body_seen: Arc<Mutex<Option<String>>>,
    }

    let state = RedirState {
        status: Arc::new(Mutex::new(StatusCode::FOUND)),
        location: Arc::new(Mutex::new(String::new())),
        same_origin_key: Arc::new(Mutex::new(None)),
        post_body_seen: Arc::new(Mutex::new(None)),
    };

    let a_app = Router::new()
        .route(
            "/fhir/metadata",
            get(|State(st): State<RedirState>| async move {
                let status = *st.status.lock().unwrap();
                let loc = st.location.lock().unwrap().clone();
                let mut h = HeaderMap::new();
                h.insert(header::LOCATION, loc.parse().unwrap());
                (status, h, "redirecting")
            }),
        )
        .route(
            "/fhir/v2/metadata",
            get(
                |State(st): State<RedirState>, headers: HeaderMap| async move {
                    if let Some(k) = headers.get("api-key").and_then(|v| v.to_str().ok()) {
                        *st.same_origin_key.lock().unwrap() = Some(k.to_owned());
                    }
                    Json(json!({
                        "resourceType": "TerminologyCapabilities",
                        "codeSystem": [{
                            "uri": "http://example.org/cs/redir",
                            "version": [{ "code": "1.0", "isDefault": true }]
                        }]
                    }))
                },
            ),
        )
        .route(
            "/fhir/CodeSystem/$lookup",
            get(|| async { (StatusCode::FORBIDDEN, "use validate-code") }),
        )
        .route(
            "/fhir/CodeSystem/$validate-code",
            post(|State(st): State<RedirState>| async move {
                let status = *st.status.lock().unwrap();
                let mut h = HeaderMap::new();
                h.insert(
                    header::LOCATION,
                    "/fhir/v2/CodeSystem/$validate-code".parse().unwrap(),
                );
                (status, h, "redirect post")
            }),
        )
        .route(
            "/fhir/v2/CodeSystem/$validate-code",
            post(|State(st): State<RedirState>, body: String| async move {
                *st.post_body_seen.lock().unwrap() = Some(body);
                Json(json!({
                    "resourceType": "Parameters",
                    "parameter": [
                        { "name": "result", "valueBoolean": true },
                        { "name": "display", "valueString": "Preserved POST" }
                    ]
                }))
            }),
        )
        .route(
            "/loop",
            get(|| async {
                let mut h = HeaderMap::new();
                h.insert(header::LOCATION, "/loop".parse().unwrap());
                (StatusCode::FOUND, h, "infinite loop")
            }),
        )
        .with_state(state.clone());
    let (a_base, a_handle) = spawn_axum(a_app).await;
    let a_fhir = format!("{a_base}/fhir");

    let a_fhir_list = a_fhir.clone();
    let a_fhir_res = a_fhir.clone();
    let a_loop = format!("{a_base}/loop");
    let reg_app = Router::new()
        .route(
            "/tx-reg",
            get(move || {
                let target = a_fhir_list.clone();
                async move {
                    Json(json!({
                        "results": [{ "url": target, "server-code": "srv-a" }]
                    }))
                }
            }),
        )
        .route(
            "/tx-reg/resolve",
            get(move |Query(q): Query<HashMap<String, String>>| {
                let target = a_fhir_res.clone();
                let lp = a_loop.clone();
                async move {
                    let u = q.get("url").map(String::as_str).unwrap_or("");
                    if u == "http://example.org/cs/loop" {
                        return Json(json!({
                            "authoritative": [{ "url": lp, "open": true }]
                        }));
                    }
                    Json(json!({
                        "authoritative": [{ "url": target, "security": "api-key", "token": true }]
                    }))
                }
            }),
        );
    let (reg_base, reg_handle) = spawn_axum(reg_app).await;

    let mut api_keys = HashMap::new();
    api_keys.insert("srv-a".to_owned(), "super-secret-api-key".to_owned());
    let cfg = Config {
        enabled: true,
        registry_url: format!("{reg_base}/tx-reg"),
        allow_private_addresses: true,
        api_keys,
        timeout_ms: 2_000,
        ..Config::default()
    };
    let resolver = EcosystemResolver::new(cfg).unwrap();

    // A. Cross-origin redirects (different port, different hostname) MUST be refused across all 301/302/303/307/308!
    let b_port = b_base.rsplit(':').next().unwrap();
    let cross_origin_targets = [
        (StatusCode::MOVED_PERMANENTLY, format!("{b_base}/stolen")),
        (StatusCode::FOUND, format!("{b_base}/stolen")),
        (StatusCode::SEE_OTHER, format!("{b_base}/stolen")),
        (
            StatusCode::TEMPORARY_REDIRECT,
            format!("http://localhost:{b_port}/stolen"),
        ),
        (StatusCode::PERMANENT_REDIRECT, format!("{b_base}/stolen")),
    ];
    for (st, loc) in cross_origin_targets {
        *state.status.lock().unwrap() = st;
        *state.location.lock().unwrap() = loc.clone();
        resolver.clear_caches();
        let outcome = resolver
            .resolve_provider(
                "http://example.org/cs/redir",
                None,
                Release::R4,
                || Ok(()),
                None,
            )
            .unwrap();
        assert!(
            outcome.provider.is_none(),
            "cross-origin credentialed redirect {st} -> {loc} must fail"
        );
    }
    assert_eq!(
        b_hits.load(Ordering::SeqCst),
        0,
        "different-origin redirect target must NEVER be contacted when request has credentials"
    );
    assert!(
        b_leaked_keys.lock().unwrap().is_empty(),
        "API key must NEVER leak across origins"
    );

    // B. Non-http(s) schemes & userinfo on redirects MUST be blocked even with allow_private_addresses=true.
    for bad_loc in [
        "file:///etc/passwd",
        "ftp://example.com/file",
        "gopher://127.0.0.1:6379/_INFO",
        "javascript:alert(1)",
        "data:application/json,{}",
        "http://user:pass@127.0.0.1/secret",
    ] {
        *state.status.lock().unwrap() = StatusCode::FOUND;
        *state.location.lock().unwrap() = bad_loc.to_owned();
        resolver.clear_caches();
        let outcome = resolver
            .resolve_provider(
                "http://example.org/cs/redir",
                None,
                Release::R4,
                || Ok(()),
                None,
            )
            .unwrap();
        assert!(
            outcome.provider.is_none(),
            "unsafe redirect target {bad_loc} must be blocked"
        );
    }

    // C. Infinite redirect loop (> MAX_REDIRECTS) terminates cleanly without hanging.
    resolver.clear_caches();
    let loop_outcome = resolver
        .resolve_provider(
            "http://example.org/cs/loop",
            None,
            Release::R4,
            || Ok(()),
            None,
        )
        .unwrap();
    assert!(loop_outcome.provider.is_none());

    // D. Same-origin redirect WITH API key succeeds and forwards Api-Key, and 307 preserves POST body!
    *state.status.lock().unwrap() = StatusCode::TEMPORARY_REDIRECT;
    *state.location.lock().unwrap() = "/fhir/v2/metadata".to_owned();
    resolver.clear_caches();
    let ok_outcome = resolver
        .resolve_provider(
            "http://example.org/cs/redir",
            None,
            Release::R4,
            || Ok(()),
            None,
        )
        .unwrap();
    let vp = ok_outcome
        .provider
        .expect("same-origin redirect with credentials should succeed");
    assert_eq!(
        state.same_origin_key.lock().unwrap().as_deref(),
        Some("super-secret-api-key")
    );
    let (loc_outcome, _) = resolver.locate(&vp, "C1", None, || Ok(()), None).unwrap();
    match loc_outcome {
        ecosystem::LocateOutcome::Found(c) => {
            assert_eq!(c.display.as_deref(), Some("Preserved POST"));
        }
        other => panic!("expected Found via 307 POST redirect, got {other:?}"),
    }
    assert!(
        state
            .post_body_seen
            .lock()
            .unwrap()
            .as_deref()
            .is_some_and(|b| b.contains("\"C1\"")),
        "307 redirect must preserve POST JSON body"
    );

    b_handle.abort();
    a_handle.abort();
    reg_handle.abort();
}

// -----------------------------------------------------------------------------
// 4. OOM bomb / streaming response byte cap & bounded answers cache memory
// -----------------------------------------------------------------------------

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn oom_response_body_cap_rejects_oversized_streaming_and_content_length_bombs() {
    let streamed_chunks = Arc::new(AtomicUsize::new(0));
    let streamed_chunks_srv = Arc::clone(&streamed_chunks);

    // Raw TCP Content-Length bomb: advertises 100 MB upfront without sending body bytes.
    // Must be rejected immediately from the response header without waiting or allocating.
    let cl_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let cl_addr = cl_listener.local_addr().unwrap();
    let bomb_handle = tokio::spawn(async move {
        loop {
            let Ok((mut sock, _)) = cl_listener.accept().await else {
                break;
            };
            tokio::spawn(async move {
                let mut buf = [0u8; 1024];
                let _ = sock.read(&mut buf).await;
                let hdr = "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: 104857600\r\n\r\n";
                let _ = sock.write_all(hdr.as_bytes()).await;
                let _ = sock.flush().await;
                tokio::time::sleep(Duration::from_secs(5)).await;
            });
        }
    });
    let bomb_base = format!("http://{cl_addr}");

    // Raw TCP chunked streaming bomb: sends 100 x 1 KiB chunks (no Content-Length) with tiny
    // pacing so client disconnect is observed immediately once the 4 KiB cap trips.
    let stream_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let stream_addr = stream_listener.local_addr().unwrap();
    let stream_handle = tokio::spawn(async move {
        loop {
            let Ok((mut sock, _)) = stream_listener.accept().await else {
                break;
            };
            let counter = Arc::clone(&streamed_chunks_srv);
            tokio::spawn(async move {
                let mut buf = [0u8; 1024];
                let _ = sock.read(&mut buf).await;
                let hdr = "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nTransfer-Encoding: chunked\r\n\r\n";
                if sock.write_all(hdr.as_bytes()).await.is_err() {
                    return;
                }
                let chunk_payload = vec![b'A'; 1024];
                for _ in 0..100 {
                    if sock.write_all(b"400\r\n").await.is_err()
                        || sock.write_all(&chunk_payload).await.is_err()
                        || sock.write_all(b"\r\n").await.is_err()
                        || sock.flush().await.is_err()
                    {
                        return;
                    }
                    counter.fetch_add(1, Ordering::SeqCst);
                    tokio::time::sleep(Duration::from_millis(5)).await;
                }
                let _ = sock.write_all(b"0\r\n\r\n").await;
            });
        }
    });

    // A. Content-Length bomb (> 4096 bytes) rejected immediately.
    let cfg_cl = Config {
        enabled: true,
        registry_url: format!("{bomb_base}/cl-bomb"),
        allow_private_addresses: true,
        max_response_bytes: 4096,
        timeout_ms: 2_000,
        ..Config::default()
    };
    let res_cl = EcosystemResolver::new(cfg_cl).unwrap();
    let out_cl = res_cl
        .resolve_provider(
            "http://example.org/cs/cl",
            None,
            Release::R4,
            || Ok(()),
            None,
        )
        .unwrap();
    assert!(out_cl.provider.is_none());
    assert!(
        out_cl
            .problems
            .iter()
            .any(|(_, why)| why.contains("exceeds 4096 bytes")),
        "expected response size cap error, got {:?}",
        out_cl.problems
    );

    // B. Chunked streaming bomb (> 4096 bytes) aborts mid-stream without buffering all 100 KiB.
    let cfg_stream = Config {
        enabled: true,
        registry_url: format!("http://{stream_addr}/stream-bomb"),
        allow_private_addresses: true,
        max_response_bytes: 4096,
        timeout_ms: 2_000,
        ..Config::default()
    };
    let res_stream = EcosystemResolver::new(cfg_stream).unwrap();
    let out_stream = res_stream
        .resolve_provider(
            "http://example.org/cs/stream",
            None,
            Release::R4,
            || Ok(()),
            None,
        )
        .unwrap();
    assert!(out_stream.provider.is_none());
    assert!(
        out_stream
            .problems
            .iter()
            .any(|(_, why)| why.contains("exceeds 4096 bytes")),
        "expected streaming size cap error, got {:?}",
        out_stream.problems
    );
    let sent = streamed_chunks.load(Ordering::SeqCst);
    assert!(
        sent < 30,
        "streaming cap must drop connection early instead of draining 100 chunks (saw {sent})"
    );

    // C. Bounded answers cache memory budget (`max_cache_bytes`).
    let payload_app = Router::new()
        .route(
            "/fhir/metadata",
            get(|| async {
                Json(json!({
                    "resourceType": "TerminologyCapabilities",
                    "codeSystem": [{
                        "uri": "http://example.org/cs/bounded",
                        "version": [{ "code": "1.0", "isDefault": true }]
                    }]
                }))
            }),
        )
        .route(
            "/fhir/CodeSystem/$lookup",
            get(|Query(q): Query<HashMap<String, String>>| async move {
                let code = q.get("code").cloned().unwrap_or_default();
                let pad = "X".repeat(900);
                Json(json!({
                    "resourceType": "Parameters",
                    "parameter": [
                        { "name": "display", "valueString": format!("{code}-{pad}") }
                    ]
                }))
            }),
        );
    let (p_base, p_handle) = spawn_axum(payload_app).await;
    let p_fhir = format!("{p_base}/fhir");
    let p_fhir_reg = p_fhir.clone();
    let reg_p = Router::new().route(
        "/tx-reg/resolve",
        get(move || {
            let t = p_fhir_reg.clone();
            async move { Json(json!({ "authoritative": [{ "url": t, "open": true }] })) }
        }),
    );
    let (reg_p_base, reg_p_handle) = spawn_axum(reg_p).await;

    let max_cache_bytes = 8 * 1024;
    let cfg_cache = Config {
        enabled: true,
        registry_url: format!("{reg_p_base}/tx-reg"),
        allow_private_addresses: true,
        max_cache_entries: 1000,
        max_cache_bytes,
        timeout_ms: 2_000,
        ..Config::default()
    };
    let resolver = EcosystemResolver::new(cfg_cache).unwrap();
    let vp = resolver
        .resolve_provider(
            "http://example.org/cs/bounded",
            None,
            Release::R4,
            || Ok(()),
            None,
        )
        .unwrap()
        .provider
        .unwrap();
    for i in 0..30 {
        let (loc, _) = resolver
            .locate(&vp, &format!("C{i}"), None, || Ok(()), None)
            .unwrap();
        assert!(matches!(loc, ecosystem::LocateOutcome::Found(_)));
    }
    assert!(
        resolver.cached_answer_bytes() <= max_cache_bytes,
        "cached answer bytes {} exceeded budget {max_cache_bytes}",
        resolver.cached_answer_bytes()
    );

    // D. Oversized OperationOutcome diagnostics truncated cleanly to <= 4 KiB.
    let huge_oo = json!({
        "resourceType": "OperationOutcome",
        "issue": [{
            "severity": "error",
            "code": "not-found",
            "diagnostics": "é".repeat(5_000)
        }]
    });
    let text = outcome_text(&huge_oo).unwrap();
    assert!(text.len() <= 4096, "outcome_text must be bounded to 4 KiB");

    bomb_handle.abort();
    stream_handle.abort();
    p_handle.abort();
    reg_p_handle.abort();
}

// -----------------------------------------------------------------------------
// 5. Slow-drip / stall timeouts & deadline cancellation without wedging runtime
// -----------------------------------------------------------------------------

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn slow_drip_and_stall_servers_honor_timeout_and_never_wedge_runtime() {
    // Raw TCP slow-drip server: sends HTTP 200 headers immediately, then drips 1 byte / 70ms for 10s.
    let drip_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let drip_addr = drip_listener.local_addr().unwrap();
    let drip_handle = tokio::spawn(async move {
        loop {
            let Ok((mut sock, _)) = drip_listener.accept().await else {
                break;
            };
            tokio::spawn(async move {
                let mut buf = [0u8; 1024];
                let _ = sock.read(&mut buf).await;
                let hdr = "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nTransfer-Encoding: chunked\r\n\r\n";
                if sock.write_all(hdr.as_bytes()).await.is_err() {
                    return;
                }
                for _ in 0..150 {
                    if sock.write_all(b"1\r\n \r\n").await.is_err() {
                        return;
                    }
                    let _ = sock.flush().await;
                    tokio::time::sleep(Duration::from_millis(70)).await;
                }
            });
        }
    });

    // Raw TCP header-stall server: accepts connection and stays silent forever.
    let stall_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let stall_addr = stall_listener.local_addr().unwrap();
    let stall_handle = tokio::spawn(async move {
        loop {
            let Ok((sock, _)) = stall_listener.accept().await else {
                break;
            };
            tokio::spawn(async move {
                let _keep = sock;
                tokio::time::sleep(Duration::from_secs(30)).await;
            });
        }
    });

    // Fast healthy server to verify 2-thread Tokio runtime is NOT wedged by slow-drip servers.
    let fast_app = Router::new()
        .route(
            "/fhir/metadata",
            get(|| async {
                Json(json!({
                    "resourceType": "TerminologyCapabilities",
                    "codeSystem": [{
                        "uri": "http://example.org/cs/fast",
                        "version": [{ "code": "1.0", "isDefault": true }]
                    }]
                }))
            }),
        )
        .route(
            "/fhir/CodeSystem/$lookup",
            get(|| async {
                Json(json!({
                    "resourceType": "Parameters",
                    "parameter": [{ "name": "display", "valueString": "Fast OK" }]
                }))
            }),
        );
    let (fast_base, fast_handle) = spawn_axum(fast_app).await;
    let fast_fhir = format!("{fast_base}/fhir");

    let drip_fhir = format!("http://{drip_addr}/fhir");
    let stall_fhir = format!("http://{stall_addr}/fhir");
    let mut static_servers = HashMap::new();
    static_servers.insert("http://example.org/cs/drip".to_owned(), drip_fhir.clone());
    static_servers.insert("http://example.org/cs/stall".to_owned(), stall_fhir);
    static_servers.insert("http://example.org/cs/fast".to_owned(), fast_fhir);

    let cfg = Config {
        enabled: true,
        registry_url: format!("{fast_base}/unused"),
        allow_private_addresses: true,
        timeout_ms: 250,
        servers: static_servers,
        ..Config::default()
    };
    let resolver = Arc::new(EcosystemResolver::new(cfg).unwrap());

    // A. Slow-drip body aborts cleanly near timeout_ms (250ms), NOT 10s!
    let t0 = Instant::now();
    let r = Arc::clone(&resolver);
    let drip_out = tokio::task::spawn_blocking(move || {
        r.resolve_provider(
            "http://example.org/cs/drip",
            None,
            Release::R4,
            || Ok(()),
            None,
        )
    })
    .await
    .unwrap()
    .unwrap();
    let elapsed_drip = t0.elapsed();
    assert!(drip_out.provider.is_none());
    assert!(
        elapsed_drip < Duration::from_millis(1_500),
        "slow-drip body took too long: {elapsed_drip:?}"
    );
    assert!(
        drip_out
            .problems
            .iter()
            .any(|(_, why)| why.contains("timed out")),
        "expected timeout problem, got {:?}",
        drip_out.problems
    );

    // B. Header-stall aborts cleanly near timeout_ms.
    let t1 = Instant::now();
    let r = Arc::clone(&resolver);
    let stall_out = tokio::task::spawn_blocking(move || {
        r.resolve_provider(
            "http://example.org/cs/stall",
            None,
            Release::R4,
            || Ok(()),
            None,
        )
    })
    .await
    .unwrap()
    .unwrap();
    let elapsed_stall = t1.elapsed();
    assert!(stall_out.provider.is_none());
    assert!(
        elapsed_stall < Duration::from_millis(1_500),
        "header stall took too long: {elapsed_stall:?}"
    );

    // C. Concurrently saturate slow-drip calls while running fast calls on the SAME resolver!
    resolver.clear_caches();
    let mut slow_tasks = Vec::new();
    for i in 0..6 {
        let r = Arc::clone(&resolver);
        let vp = ecosystem::VirtualProvider {
            server: drip_fhir.clone(),
            system: format!("http://example.org/cs/drip-{i}"),
            version: Some("1".to_owned()),
        };
        slow_tasks.push(tokio::task::spawn_blocking(move || {
            let _ = r.locate(&vp, &format!("SLOW{i}"), None, || Ok(()), None);
        }));
    }
    let fast_start = Instant::now();
    let mut fast_tasks = Vec::new();
    for i in 0..8 {
        let r = Arc::clone(&resolver);
        fast_tasks.push(tokio::task::spawn_blocking(move || {
            let out = r
                .resolve_provider(
                    "http://example.org/cs/fast",
                    None,
                    Release::R4,
                    || Ok(()),
                    None,
                )
                .unwrap();
            let vp = out.provider.expect("fast server must resolve");
            let (loc, _) = r
                .locate(&vp, &format!("F{i}"), None, || Ok(()), None)
                .unwrap();
            assert!(matches!(loc, ecosystem::LocateOutcome::Found(_)));
        }));
    }
    for ft in fast_tasks {
        ft.await.unwrap();
    }
    let fast_elapsed = fast_start.elapsed();
    assert!(
        fast_elapsed < Duration::from_millis(1_000),
        "2-thread ecosystem runtime wedged by slow-drip servers! fast calls took {fast_elapsed:?}"
    );
    for st in slow_tasks {
        st.await.unwrap();
    }

    // D. Cancellation check aborts in-flight task promptly before timeout_ms.
    let cancel_cfg = Config {
        enabled: true,
        registry_url: format!("http://{stall_addr}/tx-reg"),
        allow_private_addresses: true,
        timeout_ms: 10_000,
        ..Config::default()
    };
    let cancel_resolver = Arc::new(EcosystemResolver::new(cancel_cfg).unwrap());
    let cancelled = Arc::new(AtomicBool::new(false));
    let c_flag = Arc::clone(&cancelled);
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(50)).await;
        c_flag.store(true, Ordering::SeqCst);
    });
    let t_cancel = Instant::now();
    let c_check = Arc::clone(&cancelled);
    let cancel_res = tokio::task::spawn_blocking(move || {
        cancel_resolver.resolve_provider(
            "http://example.org/cs/cancel",
            None,
            Release::R4,
            || {
                if c_check.load(Ordering::SeqCst) {
                    Err(fhirsmith_next::TxError::new(503, "timeout", "cancelled"))
                } else {
                    Ok(())
                }
            },
            None,
        )
    })
    .await
    .unwrap();
    assert!(cancel_res.is_err());
    assert!(
        t_cancel.elapsed() < Duration::from_millis(500),
        "cancellation took too long: {:?}",
        t_cancel.elapsed()
    );

    drip_handle.abort();
    stall_handle.abort();
    fast_handle.abort();
}

// -----------------------------------------------------------------------------
// 6. Malformed / adversarial JSON & intensive deterministic property fuzzing
// -----------------------------------------------------------------------------

#[test]
fn fuzz_adversarial_json_and_parsers_never_panic_or_stack_overflow() {
    // A. Deeply nested JSON bombs (workspace enables serde_json/unbounded_depth, so verify
    //    parse_json_object_bounded enforces the default recursion limit without stack overflow!).
    for depth in [128usize, 129, 256, 1_000, 10_000, 50_000] {
        let mut nested_obj = String::with_capacity(depth * 6 + 2);
        for _ in 0..depth {
            nested_obj.push_str(r#"{"a":"#);
        }
        nested_obj.push('1');
        for _ in 0..depth {
            nested_obj.push('}');
        }
        assert!(
            parse_json_object_bounded(nested_obj.as_bytes()).is_none(),
            "depth {depth} nested JSON object must be rejected cleanly"
        );

        let mut nested_arr = String::with_capacity(depth * 2 + 12);
        nested_arr.push_str(r#"{"a":"#);
        for _ in 0..depth {
            nested_arr.push('[');
        }
        for _ in 0..depth {
            nested_arr.push(']');
        }
        nested_arr.push('}');
        assert!(
            parse_json_object_bounded(nested_arr.as_bytes()).is_none(),
            "depth {depth} nested JSON array must be rejected cleanly"
        );
    }

    // B. Huge array & allocation caps in parse_lookup_parameters & outcome_text.
    let mut huge_params = Vec::with_capacity(10_000);
    for i in 0..10_000 {
        huge_params.push(json!({
            "name": "designation",
            "part": [
                { "name": "language", "valueCode": "en" },
                { "name": "value", "valueString": format!("syn-{i}") }
            ]
        }));
    }
    let concept = parse_lookup_parameters(
        "C1",
        &json!({ "resourceType": "Parameters", "parameter": huge_params }),
    );
    assert!(
        concept.designations.len() <= 4_096,
        "designations must be capped at 4096, got {}",
        concept.designations.len()
    );
    let _fact = concept.to_fact();

    // C. Deterministic xorshift64 mutation fuzzer: 5,000 adversarial inputs across all parsers.
    let mut state: u64 = 0x5EED_C0DE_0258_A11Eu64;
    let mut next_u64 = || -> u64 {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        state
    };

    let seed_json_blobs: [&[u8]; 12] = [
        br#"{"resourceType":"Parameters","parameter":[{"name":"display","valueString":"ok"}]}"#,
        br#"{"resourceType":"Parameters","parameter":[null,123,"str",[],{}]}"#,
        br#"{"resourceType":"Parameters","parameter":[{"name":"designation","part":[{"name":"use","valueCoding":42},{"name":"value","valueString":"\u0000\u0001\r\n"}]}]}"#,
        br#"{"resourceType":"Parameters","parameter":[{"name":"property","part":[{"name":"code","valueCode":"inactive"},{"name":"value","valueBoolean":"not-a-bool"}]}]}"#,
        br#"{"resourceType":"OperationOutcome","issue":[null,{"details":123,"diagnostics":"\u0000err"}]}"#,
        br#"{"resourceType":"TerminologyCapabilities","codeSystem":[null,{"uri":"","version":[null,{"code":123,"isDefault":"yes"}]}]}"#,
        br#"{"authoritative":[null,123,{"url":"file:///etc/passwd","open":true}],"candidates":"not-array"}"#,
        br#"[]"#,
        br#"null"#,
        br#"42"#,
        b"\xff\xfe\x00\x01{\"a\":",
        br#"{"resourceType":"Parameters","parameter":[{"name":"display","valueString":"a"}]},trailing"#,
    ];

    let weird_urls = [
        "",
        "not-a-url",
        "file:///etc/passwd",
        "ftp://tx.fhir.org/r4",
        "http://user:pass@tx.fhir.org/r4",
        "https://tx.fhir.org/r4?query=1",
        "https://tx.fhir.org/r4#frag",
        "https://tx.fhir.org/r4\r\nX-Injected: 1",
        "https://tx.fhir.org/\0null",
        "https://tx.fhir.org/r4",
        "http://127.0.0.1:8080/r4",
    ];
    for u in weird_urls {
        let valid = is_valid_remote_base_url(u);
        if u == "https://tx.fhir.org/r4" || u == "http://127.0.0.1:8080/r4" {
            assert!(valid, "expected valid base URL: {u}");
        } else {
            assert!(!valid, "expected invalid base URL to be rejected: {u:?}");
        }
    }

    // Validate Config rejects CRLF / empty API keys and invalid max_response_bytes.
    let mut bad_keys = HashMap::new();
    bad_keys.insert("srv".to_owned(), "secret\r\nX-Evil: 1".to_owned());
    assert!(
        Config {
            api_keys: bad_keys,
            ..Config::default()
        }
        .validate()
        .is_err()
    );
    assert!(
        Config {
            max_response_bytes: 0,
            ..Config::default()
        }
        .validate()
        .is_err()
    );
    assert!(
        Config {
            max_response_bytes: 128 * 1024 * 1024,
            ..Config::default()
        }
        .validate()
        .is_err()
    );

    let tokens = [
        b"{" as &[u8],
        b"}",
        b"[",
        b"]",
        b":",
        b",",
        b"null",
        b"true",
        b"false",
        b"0",
        b"-9999999999999999999999",
        b"\"\"",
        b"\"\\u0000\"",
        b"\"resourceType\"",
        b"\"Parameters\"",
        b"\"OperationOutcome\"",
        b"\"parameter\"",
        b"\"designation\"",
        b"\"property\"",
        b"\"part\"",
        b"\"name\"",
        b"\"valueString\"",
        b"\"valueCode\"",
        b"\"valueBoolean\"",
        b"\"valueCoding\"",
        b"\"issue\"",
        b"\"details\"",
        b"\"diagnostics\"",
        b"\xff\xfe",
        b"\x00\x01\x02",
    ];

    for iter in 0..5_000usize {
        let mut buf = if iter % 3 == 0 {
            let base = seed_json_blobs[iter % seed_json_blobs.len()].to_vec();
            let mut mutated = base;
            let edits = (next_u64() % 6) as usize;
            for _ in 0..edits {
                if mutated.is_empty() {
                    break;
                }
                let pos = (next_u64() as usize) % mutated.len();
                match next_u64() % 4 {
                    0 => mutated[pos] = (next_u64() & 0xff) as u8,
                    1 => mutated.truncate(pos),
                    2 => mutated.insert(pos, (next_u64() & 0xff) as u8),
                    _ => {
                        let tok = tokens[(next_u64() as usize) % tokens.len()];
                        mutated.splice(pos..pos, tok.iter().copied());
                    }
                }
            }
            mutated
        } else {
            let n = 1 + (next_u64() % 24) as usize;
            let mut built = Vec::with_capacity(n * 8);
            for _ in 0..n {
                built.extend_from_slice(tokens[(next_u64() as usize) % tokens.len()]);
            }
            built
        };

        if buf.len() > 8192 {
            buf.truncate(8192);
        }

        if let Some(obj) = parse_json_object_bounded(&buf) {
            let code = String::from_utf8_lossy(&buf[..buf.len().min(32)]);
            let concept = parse_lookup_parameters(&code, &obj);
            let _fact = concept.to_fact();
            let _oo = outcome_text(&obj);
        }
        let s = String::from_utf8_lossy(&buf);
        let _ = is_valid_remote_base_url(&s);
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn live_http_adversarial_payloads_never_panic_or_return_500() {
    let mode = Arc::new(AtomicUsize::new(0));
    let mode_reg = Arc::clone(&mode);
    let mode_srv = Arc::clone(&mode);

    let srv_app = Router::new()
        .route(
            "/fhir/metadata",
            get(move || {
                let m = mode_srv.load(Ordering::SeqCst);
                async move {
                    match m {
                        0 => (StatusCode::OK, vec![0xff, 0xfe, 0x00, 0x01]).into_response(),
                        1 => (StatusCode::OK, "<html>not json</html>").into_response(),
                        2 => (StatusCode::OK, "[]").into_response(),
                        3 => (StatusCode::OK, "null").into_response(),
                        4 => {
                            let mut deep = String::new();
                            for _ in 0..300 {
                                deep.push_str(r#"{"a":"#);
                            }
                            deep.push('1');
                            for _ in 0..300 {
                                deep.push('}');
                            }
                            (StatusCode::OK, deep).into_response()
                        }
                        5 => Json(json!({
                            "resourceType": "TerminologyCapabilities",
                            "codeSystem": "not-an-array"
                        }))
                        .into_response(),
                        _ => Json(json!({
                            "resourceType": "TerminologyCapabilities",
                            "codeSystem": [{
                                "uri": "http://example.org/cs/fuzz",
                                "version": [{ "code": "1.0", "isDefault": true }]
                            }]
                        }))
                        .into_response(),
                    }
                }
            }),
        )
        .route(
            "/fhir/CodeSystem",
            get(|| async { (StatusCode::OK, "not a bundle") }),
        )
        .route(
            "/fhir/CodeSystem/$lookup",
            get({
                let mode_l = Arc::clone(&mode);
                move || {
                    let m = mode_l.load(Ordering::SeqCst);
                    async move {
                        match m {
                            6 => (StatusCode::OK, vec![0xff, 0xfe, b'{']).into_response(),
                            7 => Json(json!({
                                "resourceType": "Parameters",
                                "parameter": [
                                    null,
                                    123,
                                    { "name": "display", "valueString": "nul\0ctrl\x07ok" },
                                    { "name": "inactive", "valueBoolean": "wrong" },
                                    { "name": "designation", "part": "not-array" }
                                ]
                            }))
                            .into_response(),
                            8 => (
                                StatusCode::BAD_REQUEST,
                                Json(json!({
                                    "resourceType": "OperationOutcome",
                                    "issue": [null, { "details": { "text": "bad\0code" } }]
                                })),
                            )
                                .into_response(),
                            _ => (StatusCode::OK, "{truncated").into_response(),
                        }
                    }
                }
            }),
        )
        .route(
            "/fhir/CodeSystem/$validate-code",
            post(|| async { (StatusCode::OK, "{invalid") }),
        );
    let (srv_base, srv_handle) = spawn_axum(srv_app).await;
    let srv_fhir = format!("{srv_base}/fhir");

    let reg_app = Router::new().route(
        "/tx-reg/resolve",
        get(move || {
            let m = mode_reg.load(Ordering::SeqCst);
            let target = srv_fhir.clone();
            async move {
                match m {
                    10 => (StatusCode::OK, vec![0xff, 0xfe, 0x00]).into_response(),
                    11 => Json(json!({
                        "authoritative": [
                            { "url": "file:///etc/passwd", "open": true },
                            { "url": "http://user:pass@127.0.0.1/fhir", "open": true },
                            { "url": "https://evil.example/fhir?a=1#b", "open": true },
                            { "url": "https://evil.example/fhir\r\nX: 1", "open": true }
                        ]
                    }))
                    .into_response(),
                    _ => Json(json!({
                        "authoritative": [{ "url": target, "open": true }]
                    }))
                    .into_response(),
                }
            }
        }),
    );
    let (reg_base, reg_handle) = spawn_axum(reg_app).await;

    let cfg = Config {
        enabled: true,
        registry_url: format!("{reg_base}/tx-reg"),
        allow_private_addresses: true,
        timeout_ms: 2_000,
        ..Config::default()
    };
    let resolver = Arc::new(EcosystemResolver::new(cfg).unwrap());
    let catalog = Arc::new(
        Catalog::load(vec![], vec![])
            .unwrap()
            .with_ecosystem_resolver(Some(Arc::clone(&resolver))),
    );
    let (app, _reload) = build_test_router(catalog);

    let req = json!({
        "resourceType": "Parameters",
        "parameter": [
            { "name": "url", "valueUri": "http://example.org/cs/fuzz" },
            { "name": "code", "valueCode": "CODE1" }
        ]
    });

    for m in 0..=11 {
        mode.store(m, Ordering::SeqCst);
        resolver.clear_caches();
        let (status, body) = post_json(&app, "/r4/CodeSystem/$validate-code", &req).await;
        assert_ne!(
            status,
            StatusCode::INTERNAL_SERVER_ERROR,
            "mode {m} must never produce HTTP 500: {body}"
        );
    }

    srv_handle.abort();
    reg_handle.abort();
}

// -----------------------------------------------------------------------------
// 7. 16-worker concurrent stampede & single-flight coalescing + cache bounds
// -----------------------------------------------------------------------------

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn concurrent_16_worker_stampede_coalesces_and_respects_cache_bounds() {
    let reg_calls = Arc::new(AtomicUsize::new(0));
    let meta_calls = Arc::new(AtomicUsize::new(0));
    let lookup_calls = Arc::new(AtomicUsize::new(0));

    let meta_srv = Arc::clone(&meta_calls);
    let lookup_srv = Arc::clone(&lookup_calls);
    let remote_app = Router::new()
        .route(
            "/fhir/metadata",
            get(move || {
                let c = Arc::clone(&meta_srv);
                async move {
                    c.fetch_add(1, Ordering::SeqCst);
                    tokio::time::sleep(Duration::from_millis(40)).await;
                    Json(json!({
                        "resourceType": "TerminologyCapabilities",
                        "codeSystem": [{
                            "uri": "http://example.org/cs/stampede",
                            "version": [{ "code": "1.0", "isDefault": true }]
                        }]
                    }))
                }
            }),
        )
        .route(
            "/fhir/CodeSystem/$lookup",
            get(move |Query(q): Query<HashMap<String, String>>| {
                let c = Arc::clone(&lookup_srv);
                async move {
                    c.fetch_add(1, Ordering::SeqCst);
                    tokio::time::sleep(Duration::from_millis(30)).await;
                    let code = q.get("code").cloned().unwrap_or_default();
                    if code.starts_with("FAIL") {
                        return (StatusCode::INTERNAL_SERVER_ERROR, "boom").into_response();
                    }
                    if code.starts_with("MISS") {
                        return (
                            StatusCode::NOT_FOUND,
                            Json(json!({
                                "resourceType": "OperationOutcome",
                                "issue": [{ "severity": "error", "code": "not-found", "details": { "text": "missing" } }]
                            })),
                        )
                            .into_response();
                    }
                    Json(json!({
                        "resourceType": "Parameters",
                        "parameter": [{ "name": "display", "valueString": format!("Disp-{code}") }]
                    }))
                    .into_response()
                }
            }),
        )
        .route(
            "/fhir/CodeSystem/$validate-code",
            post(|| async { (StatusCode::BAD_GATEWAY, "upstream err") }),
        );
    let (remote_base, remote_handle) = spawn_axum(remote_app).await;
    let remote_fhir = format!("{remote_base}/fhir");

    let reg_srv = Arc::clone(&reg_calls);
    let reg_target = remote_fhir.clone();
    let reg_app = Router::new().route(
        "/tx-reg/resolve",
        get(move |Query(q): Query<HashMap<String, String>>| {
            let c = Arc::clone(&reg_srv);
            let target = reg_target.clone();
            async move {
                c.fetch_add(1, Ordering::SeqCst);
                tokio::time::sleep(Duration::from_millis(40)).await;
                let u = q.get("url").map(String::as_str).unwrap_or("");
                if u == "http://example.org/cs/stampede" {
                    return Json(json!({
                        "authoritative": [{ "url": target, "open": true }]
                    }))
                    .into_response();
                }
                (StatusCode::SERVICE_UNAVAILABLE, "reg down").into_response()
            }
        }),
    );
    let (reg_base, reg_handle) = spawn_axum(reg_app).await;

    let max_entries = 16;
    let max_known = 16;
    let cfg = Config {
        enabled: true,
        registry_url: format!("{reg_base}/tx-reg"),
        allow_private_addresses: true,
        max_cache_entries: max_entries,
        max_known_entries: max_known,
        timeout_ms: 5_000,
        ..Config::default()
    };
    let resolver = Arc::new(EcosystemResolver::new(cfg).unwrap());
    let catalog = Arc::new(
        Catalog::load(vec![], vec![])
            .unwrap()
            .with_ecosystem_resolver(Some(Arc::clone(&resolver))),
    );

    // Phase 1: 16 concurrent threads stampede the exact same uncached remote code!
    let cat1 = Arc::clone(&catalog);
    tokio::task::spawn_blocking(move || {
        let barrier = Arc::new(std::sync::Barrier::new(16));
        std::thread::scope(|s| {
            for _ in 0..16 {
                let c = Arc::clone(&cat1);
                let b = Arc::clone(&barrier);
                s.spawn(move || {
                    let req = json!({
                        "resourceType": "Parameters",
                        "parameter": [
                            { "name": "url", "valueUri": "http://example.org/cs/stampede" },
                            { "name": "code", "valueCode": "HOT1" }
                        ]
                    });
                    b.wait();
                    let view = c.view(vec![], &req);
                    let res =
                        execute_release(Release::R4, &view, "CodeSystem", "validate-code", &req)
                            .unwrap();
                    assert_eq!(param(&res, "result").unwrap()["valueBoolean"], true);
                    assert_eq!(param(&res, "display").unwrap()["valueString"], "Disp-HOT1");
                });
            }
        });
    })
    .await
    .unwrap();

    // Single-flight coalescing MUST collapse the 16-worker stampede into ~1 call each!
    assert_eq!(
        reg_calls.load(Ordering::SeqCst),
        1,
        "16-worker stampede should coalesce registry /resolve into 1 call"
    );
    assert_eq!(
        meta_calls.load(Ordering::SeqCst),
        1,
        "16-worker stampede should coalesce /metadata into 1 call"
    );
    assert_eq!(
        lookup_calls.load(Ordering::SeqCst),
        1,
        "16-worker stampede should coalesce /$lookup into 1 call"
    );

    // Phase 2: 16 concurrent threads hammer uncached, evicted, missing, and failing systems + clear_caches().
    let cat2 = Arc::clone(&catalog);
    let res2 = Arc::clone(&resolver);
    tokio::task::spawn_blocking(move || {
        std::thread::scope(|s| {
            for worker in 0..16usize {
                let c = Arc::clone(&cat2);
                let r = Arc::clone(&res2);
                s.spawn(move || {
                    for iter in 0..8usize {
                        if worker == 0 && iter == 4 {
                            r.clear_caches();
                        }
                        let (sys, code) = match (worker + iter) % 4 {
                            0 => (
                                "http://example.org/cs/stampede".to_owned(),
                                format!("C{}", worker * 8 + iter),
                            ),
                            1 => (
                                "http://example.org/cs/stampede".to_owned(),
                                format!("MISS{}", worker),
                            ),
                            2 => (
                                "http://example.org/cs/stampede".to_owned(),
                                format!("FAIL{}", worker),
                            ),
                            _ => (
                                format!("http://example.org/cs/failing-{}", (worker + iter) % 25),
                                "X".to_owned(),
                            ),
                        };
                        let req = json!({
                            "resourceType": "Parameters",
                            "parameter": [
                                { "name": "url", "valueUri": sys },
                                { "name": "code", "valueCode": code }
                            ]
                        });
                        let view = c.view(vec![], &req);
                        let _ = execute_release(
                            Release::R4,
                            &view,
                            "CodeSystem",
                            "validate-code",
                            &req,
                        );
                    }
                });
            }
        });
    })
    .await
    .unwrap();

    // Total entries across all 7 bounded caches must never exceed sum of limits.
    let upper_bound = max_entries + max_known * 5 + 16;
    assert!(
        resolver.cache_count() <= upper_bound,
        "cache_count {} exceeded upper bound {upper_bound}",
        resolver.cache_count()
    );

    remote_handle.abort();
    reg_handle.abort();
}

// -----------------------------------------------------------------------------
// 8. Live SIGHUP-equivalent hot-reload while 16 workers run remote ecosystem calls
// -----------------------------------------------------------------------------

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn live_reload_swap_while_16_workers_execute_remote_ecosystem_calls() {
    async fn spawn_gen_mock(
        display_text: &'static str,
    ) -> (String, Vec<tokio::task::JoinHandle<()>>) {
        let srv_app = Router::new()
            .route(
                "/fhir/metadata",
                get(|| async {
                    tokio::time::sleep(Duration::from_millis(15)).await;
                    Json(json!({
                        "resourceType": "TerminologyCapabilities",
                        "codeSystem": [{
                            "uri": "http://example.org/cs/reload",
                            "version": [{ "code": "1.0", "isDefault": true }]
                        }]
                    }))
                }),
            )
            .route(
                "/fhir/CodeSystem/$lookup",
                get(move || async move {
                    tokio::time::sleep(Duration::from_millis(15)).await;
                    Json(json!({
                        "resourceType": "Parameters",
                        "parameter": [{ "name": "display", "valueString": display_text }]
                    }))
                }),
            );
        let (srv_base, srv_h) = spawn_axum(srv_app).await;
        let srv_fhir = format!("{srv_base}/fhir");
        let reg_app = Router::new().route(
            "/tx-reg/resolve",
            get(move || {
                let t = srv_fhir.clone();
                async move {
                    tokio::time::sleep(Duration::from_millis(10)).await;
                    Json(json!({ "authoritative": [{ "url": t, "open": true }] }))
                }
            }),
        );
        let (reg_base, reg_h) = spawn_axum(reg_app).await;
        (format!("{reg_base}/tx-reg"), vec![srv_h, reg_h])
    }

    let (reg1, handles1) = spawn_gen_mock("Gen1 Display").await;
    let (reg2, handles2) = spawn_gen_mock("Gen2 Display").await;

    let make_cat = |reg: &str| {
        let cfg = Config {
            enabled: true,
            registry_url: reg.to_owned(),
            allow_private_addresses: true,
            timeout_ms: 5_000,
            ..Config::default()
        };
        Arc::new(
            Catalog::load(vec![], vec![])
                .unwrap()
                .with_ecosystem(Some(&cfg))
                .unwrap(),
        )
    };

    let gen1_catalog = make_cat(&reg1);
    let weak_gen1 = Arc::downgrade(&gen1_catalog);
    let (app, reload) = build_test_router(gen1_catalog);

    let stop = Arc::new(AtomicBool::new(false));
    let completed = Arc::new(AtomicUsize::new(0));
    let mut workers = Vec::new();
    for worker_id in 0..16usize {
        let app_c = app.clone();
        let stop_c = Arc::clone(&stop);
        let done_c = Arc::clone(&completed);
        workers.push(tokio::spawn(async move {
            let mut n = 0usize;
            while !stop_c.load(Ordering::Relaxed) {
                let req = json!({
                    "resourceType": "Parameters",
                    "parameter": [
                        { "name": "url", "valueUri": "http://example.org/cs/reload" },
                        { "name": "code", "valueCode": format!("R-{worker_id}-{n}") }
                    ]
                });
                let (status, body) = post_json(&app_c, "/r4/CodeSystem/$validate-code", &req).await;
                assert_eq!(
                    status,
                    StatusCode::OK,
                    "unexpected status during reload: {body}"
                );
                assert_eq!(param(&body, "result").unwrap()["valueBoolean"], true);
                let disp = param(&body, "display").unwrap()["valueString"]
                    .as_str()
                    .unwrap();
                assert!(
                    disp == "Gen1 Display" || disp == "Gen2 Display",
                    "unexpected display during live reload: {disp}"
                );
                done_c.fetch_add(1, Ordering::Relaxed);
                n += 1;
            }
        }));
    }

    // Perform 5 live reloads (the exact atomic swap SIGHUP executes) while 16 workers are active!
    for round in 0..5 {
        tokio::time::sleep(Duration::from_millis(35)).await;
        let reg = if round % 2 == 0 { &reg2 } else { &reg1 };
        let next = make_cat(reg);
        reload.swap([next.clone(), next.clone(), next.clone(), next]);
    }
    // Final swap to Gen2.
    let final_gen2 = make_cat(&reg2);
    reload.swap([
        final_gen2.clone(),
        final_gen2.clone(),
        final_gen2.clone(),
        final_gen2,
    ]);

    tokio::time::sleep(Duration::from_millis(80)).await;
    stop.store(true, Ordering::Relaxed);
    for w in workers {
        w.await.unwrap();
    }
    assert!(
        completed.load(Ordering::Relaxed) >= 32,
        "expected >= 32 completed requests across 16 workers during live reloads"
    );

    // Gen1 catalog & its EcosystemResolver must have been cleanly dropped (0 leaks!).
    assert_eq!(
        weak_gen1.strong_count(),
        0,
        "previous generation Catalog/EcosystemResolver leaked after live reload"
    );

    // Post-reload requests deterministically serve Gen2.
    let final_req = json!({
        "resourceType": "Parameters",
        "parameter": [
            { "name": "url", "valueUri": "http://example.org/cs/reload" },
            { "name": "code", "valueCode": "AFTER-RELOAD" }
        ]
    });
    let (status, body) = post_json(&app, "/r4/CodeSystem/$validate-code", &final_req).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        param(&body, "display").unwrap()["valueString"],
        "Gen2 Display"
    );

    for h in handles1.into_iter().chain(handles2) {
        h.abort();
    }
}
