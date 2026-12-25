//! Offline deterministic integration tests for Remote / Virtual Ecosystem Providers
//! (`src/ecosystem.rs`, `src/catalog.rs`, `src/engine/`, `src/http.rs`).
//!
//! Spins up local mock axum HTTP servers (mock `tx-reg` + mock remote FHIR terminology servers)
//! and exercises:
//! - All 12 official HL7 `ecosystem` test cases offline (Swiss + Estonian split SNOMED ValueSet,
//!   R4 and R5 endpoints, FHIR version fallback between 4.0 and 5.0)
//! - Designations & FSN filtering (synonyms valid, FSN rejected as display)
//! - `$lookup` -> `$validate-code` fallback on 403/500 and refusal memoization
//! - Bounded response & registry caching (call counts do not increase on repeat)
//! - Loop-prevention header (`X-FHIRsmith-Ecosystem-Forwarded`) outgoing & incoming rejection
//! - HTTP 422 `not-supported` on `$expand`, `$lookup`, and `$subsumes` for virtual providers
//! - Unreachable / timeout remote server & registry error handling (clean error, never 500/panic)
//! - Excluded servers (including authoritative self-exclusion), excluded patterns, `unknown-host`,
//!   API key forwarding, `authoritative_only`, `CodeSystem` search fallback, and default-off manifest.

use axum::{
    Json, Router,
    body::Body,
    extract::{Query, State},
    http::{HeaderMap, Request, StatusCode},
    response::IntoResponse,
    routing::{get, post},
};
use fhirsmith_next::{
    Catalog,
    ecosystem::{self, Config, EcosystemResolver, FORWARDED_HEADER},
    engine::execute_release,
    http,
    manifest::Manifest,
    release::Release,
    session::SessionStore,
};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::path::Path;
use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};
use tower::ServiceExt;

const SCT: &str = "http://snomed.info/sct";
const CH_EDITION: &str = "http://snomed.info/sct/2011000195101";
const CH_VERSION: &str = "http://snomed.info/sct/2011000195101/version/20251207";
const EE_EDITION: &str = "http://snomed.info/sct/11000181102";
const EE_VERSION: &str = "http://snomed.info/sct/11000181102/version/20260530";
const VS_SPLIT_URL: &str = "http://hl7.org/fhir/test/ValueSet/ecosystem-sct-split";

fn valueset_sct_split() -> Value {
    json!({
        "resourceType": "ValueSet",
        "id": "ecosystem-sct-split",
        "url": VS_SPLIT_URL,
        "version": "5.0.0",
        "name": "EcosystemSctSplit",
        "title": "SNOMED CT Swiss + Estonian",
        "status": "active",
        "experimental": false,
        "compose": {
            "include": [
                {
                    "system": SCT,
                    "version": CH_EDITION,
                    "filter": [{ "property": "concept", "op": "is-a", "value": "46635009" }]
                },
                {
                    "system": SCT,
                    "version": EE_EDITION,
                    "filter": [{ "property": "concept", "op": "is-a", "value": "49436004" }]
                }
            ],
            "exclude": [
                {
                    "system": SCT,
                    "version": CH_EDITION,
                    "concept": [{ "code": "290002008" }]
                },
                {
                    "system": SCT,
                    "version": CH_EDITION,
                    "filter": [{ "property": "concept", "op": "is-a", "value": "70694009" }]
                },
                {
                    "system": SCT,
                    "version": EE_EDITION,
                    "concept": [{ "code": "314208002" }]
                },
                {
                    "system": SCT,
                    "version": EE_EDITION,
                    "filter": [{ "property": "concept", "op": "is-a", "value": "282825002" }]
                }
            ]
        }
    })
}

use crate::common::fhir::{issues_slice as issues_of, param};

async fn spawn_axum(router: Router) -> (String, tokio::task::JoinHandle<()>) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let handle = tokio::spawn(async move {
        let _ = axum::serve(listener, router).await;
    });
    (format!("http://{addr}"), handle)
}

#[derive(Default)]
struct MockCounters {
    reg_resolve: AtomicUsize,
    reg_listing: AtomicUsize,
    ch_metadata: AtomicUsize,
    ch_lookup: AtomicUsize,
    ch_vs_validate: AtomicUsize,
    ee_metadata: AtomicUsize,
    ee_lookup: AtomicUsize,
    ee_codes: std::sync::Mutex<Vec<String>>,
    ee_vs_validate: AtomicUsize,
    missing_forwarded_header: AtomicUsize,
}

#[derive(Clone)]
struct EcosystemMockState {
    register_dated_ee: bool,
    ch_url: String,
    ee_url: String,
    counters: Arc<MockCounters>,
}

fn assert_forwarded(headers: &HeaderMap, counters: &MockCounters) {
    let ok = headers
        .get(FORWARDED_HEADER.to_ascii_lowercase())
        .and_then(|v| v.to_str().ok())
        == Some("true");
    if !ok {
        counters
            .missing_forwarded_header
            .fetch_add(1, Ordering::SeqCst);
    }
}

async fn mock_reg_listing(
    State(st): State<EcosystemMockState>,
    headers: HeaderMap,
) -> impl IntoResponse {
    assert_forwarded(&headers, &st.counters);
    st.counters.reg_listing.fetch_add(1, Ordering::SeqCst);
    Json(json!({
        "results": [
            { "url": st.ch_url, "server-code": "tx-ch" },
            { "url": st.ee_url, "server-code": "tx-ee" }
        ]
    }))
}

async fn mock_reg_resolve(
    State(st): State<EcosystemMockState>,
    headers: HeaderMap,
    Query(q): Query<HashMap<String, String>>,
) -> impl IntoResponse {
    assert_forwarded(&headers, &st.counters);
    st.counters.reg_resolve.fetch_add(1, Ordering::SeqCst);
    let url = q.get("url").map(String::as_str).unwrap_or("");
    let fv = q.get("fhirVersion").map(String::as_str).unwrap_or("");
    // Mirror real HL7 tx-reg: Swiss server is registered under R4 (4.0),
    // Estonian server under R5 (5.0), testing cross-FHIR-version fallback!
    if url == format!("{SCT}|{CH_EDITION}") && fv == "4.0" {
        return Json(json!({
            "formatVersion": "1",
            "authoritative": [{
                "server-name": "Mock Swiss Server",
                "url": st.ch_url,
                "fhirVersion": "4.0.1",
                "security": "open",
                "open": true
            }]
        }));
    }
    if fv == "5.0"
        && (url == format!("{SCT}|{EE_EDITION}")
            || (st.register_dated_ee && url == format!("{SCT}|{EE_VERSION}")))
    {
        return Json(json!({
            "formatVersion": "1",
            "authoritative": [{
                "server-name": "Mock Estonian Server",
                "url": st.ee_url,
                "fhirVersion": "5.0.0",
                "security": "open",
                "open": true
            }]
        }));
    }
    Json(json!({ "formatVersion": "1" }))
}

async fn mock_ch_metadata(
    State(st): State<EcosystemMockState>,
    headers: HeaderMap,
) -> impl IntoResponse {
    assert_forwarded(&headers, &st.counters);
    st.counters.ch_metadata.fetch_add(1, Ordering::SeqCst);
    Json(json!({
        "resourceType": "TerminologyCapabilities",
        "codeSystem": [{
            "uri": SCT,
            "version": [{ "code": CH_VERSION, "isDefault": true }]
        }]
    }))
}

async fn mock_ch_lookup(
    State(st): State<EcosystemMockState>,
    headers: HeaderMap,
    Query(q): Query<HashMap<String, String>>,
) -> impl IntoResponse {
    assert_forwarded(&headers, &st.counters);
    st.counters.ch_lookup.fetch_add(1, Ordering::SeqCst);
    let code = q.get("code").map(String::as_str).unwrap_or("");
    match code {
        "46635009" => (
            StatusCode::OK,
            Json(json!({
                "resourceType": "Parameters",
                "parameter": [
                    { "name": "display", "valueString": "Type 1 diabetes mellitus" },
                    {
                        "name": "designation",
                        "part": [
                            { "name": "language", "valueCode": "en" },
                            { "name": "use", "valueCoding": { "system": SCT, "code": "900000000000003001", "display": "Fully specified name" } },
                            { "name": "value", "valueString": "Diabetes mellitus type 1 (disorder)" }
                        ]
                    },
                    {
                        "name": "designation",
                        "part": [
                            { "name": "language", "valueCode": "en" },
                            { "name": "use", "valueCoding": { "system": SCT, "code": "900000000000013009", "display": "Synonym" } },
                            { "name": "value", "valueString": "Insulin dependent diabetes mellitus" }
                        ]
                    },
                    {
                        "name": "property",
                        "part": [
                            { "name": "code", "valueCode": "inactive" },
                            { "name": "value", "valueBoolean": false }
                        ]
                    }
                ]
            })),
        ),
        "290002008" => (
            StatusCode::OK,
            Json(json!({
                "resourceType": "Parameters",
                "parameter": [
                    { "name": "display", "valueString": "Brittle type 1 diabetes mellitus" }
                ]
            })),
        ),
        "1285518004" => (
            StatusCode::OK,
            Json(json!({
                "resourceType": "Parameters",
                "parameter": [
                    { "name": "display", "valueString": "Wolfram syndrome type 1" }
                ]
            })),
        ),
        "70694009" => (
            StatusCode::OK,
            Json(json!({
                "resourceType": "Parameters",
                "parameter": [
                    { "name": "display", "valueString": "Wolfram syndrome" }
                ]
            })),
        ),
        _ => (
            StatusCode::NOT_FOUND,
            Json(json!({
                "resourceType": "OperationOutcome",
                "issue": [{
                    "severity": "error",
                    "code": "not-found",
                    "details": { "text": format!("Code '{code}' not found") }
                }]
            })),
        ),
    }
}

async fn mock_ch_vs_validate(
    State(st): State<EcosystemMockState>,
    headers: HeaderMap,
    Json(body): Json<Value>,
) -> impl IntoResponse {
    assert_forwarded(&headers, &st.counters);
    st.counters.ch_vs_validate.fetch_add(1, Ordering::SeqCst);
    let params = body["parameter"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or(&[]);
    let code = params
        .iter()
        .find(|p| p["name"] == "code")
        .and_then(|p| p["valueCode"].as_str())
        .unwrap_or("");
    let vs = params
        .iter()
        .find(|p| p["name"] == "valueSet")
        .map(|p| &p["resource"]);
    let filter_val = vs
        .and_then(|v| v["compose"]["include"][0]["filter"][0]["value"].as_str())
        .unwrap_or("");
    let matched = match filter_val {
        // is-a 46635009 (Type 1 diabetes mellitus)
        "46635009" => matches!(code, "46635009" | "290002008" | "1285518004"),
        // is-a 70694009 (Wolfram syndrome)
        "70694009" => matches!(code, "70694009" | "1285518004"),
        _ => false,
    };
    Json(json!({
        "resourceType": "Parameters",
        "parameter": [{ "name": "result", "valueBoolean": matched }]
    }))
}

async fn mock_ee_metadata(
    State(st): State<EcosystemMockState>,
    headers: HeaderMap,
) -> impl IntoResponse {
    assert_forwarded(&headers, &st.counters);
    st.counters.ee_metadata.fetch_add(1, Ordering::SeqCst);
    Json(json!({
        "resourceType": "TerminologyCapabilities",
        "codeSystem": [{
            "uri": SCT,
            "version": [{ "code": EE_VERSION, "isDefault": true }]
        }]
    }))
}

async fn mock_ee_lookup(
    State(st): State<EcosystemMockState>,
    headers: HeaderMap,
    Query(q): Query<HashMap<String, String>>,
) -> impl IntoResponse {
    assert_forwarded(&headers, &st.counters);
    st.counters.ee_lookup.fetch_add(1, Ordering::SeqCst);
    let code = q.get("code").map(String::as_str).unwrap_or("");
    st.counters.ee_codes.lock().unwrap().push(code.to_owned());
    match code {
        "49436004" => (
            StatusCode::OK,
            Json(json!({
                "resourceType": "Parameters",
                "parameter": [
                    { "name": "display", "valueString": "Atrial fibrillation" }
                ]
            })),
        ),
        "314208002" => (
            StatusCode::OK,
            Json(json!({
                "resourceType": "Parameters",
                "parameter": [
                    { "name": "display", "valueString": "Rapid atrial fibrillation" }
                ]
            })),
        ),
        "1010405004" => (
            StatusCode::OK,
            Json(json!({
                "resourceType": "Parameters",
                "parameter": [
                    { "name": "display", "valueString": "Paroxysmal atrial fibrillation with rapid ventricular response" }
                ]
            })),
        ),
        "282825002" => (
            StatusCode::OK,
            Json(json!({
                "resourceType": "Parameters",
                "parameter": [
                    { "name": "display", "valueString": "Paroxysmal atrial fibrillation" }
                ]
            })),
        ),
        _ => (
            StatusCode::NOT_FOUND,
            Json(json!({
                "resourceType": "OperationOutcome",
                "issue": [{
                    "severity": "error",
                    "code": "not-found",
                    "details": { "text": format!("Code '{code}' not found") }
                }]
            })),
        ),
    }
}

async fn mock_ee_vs_validate(
    State(st): State<EcosystemMockState>,
    headers: HeaderMap,
    Json(body): Json<Value>,
) -> impl IntoResponse {
    assert_forwarded(&headers, &st.counters);
    st.counters.ee_vs_validate.fetch_add(1, Ordering::SeqCst);
    let params = body["parameter"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or(&[]);
    let code = params
        .iter()
        .find(|p| p["name"] == "code")
        .and_then(|p| p["valueCode"].as_str())
        .unwrap_or("");
    let vs = params
        .iter()
        .find(|p| p["name"] == "valueSet")
        .map(|p| &p["resource"]);
    let filter_val = vs
        .and_then(|v| v["compose"]["include"][0]["filter"][0]["value"].as_str())
        .unwrap_or("");
    let matched = match filter_val {
        // is-a 49436004 (Atrial fibrillation)
        "49436004" => matches!(code, "49436004" | "314208002" | "1010405004"),
        // is-a 282825002 (Paroxysmal atrial fibrillation)
        "282825002" => matches!(code, "282825002" | "1010405004"),
        _ => false,
    };
    Json(json!({
        "resourceType": "Parameters",
        "parameter": [{ "name": "result", "valueBoolean": matched }]
    }))
}

async fn start_split_ecosystem_mocks(
    register_dated_ee: bool,
) -> (String, Arc<MockCounters>, Vec<tokio::task::JoinHandle<()>>) {
    let counters = Arc::new(MockCounters::default());

    let ch_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let ch_addr = ch_listener.local_addr().unwrap();
    let ch_url = format!("http://{ch_addr}/r4");

    let ee_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let ee_addr = ee_listener.local_addr().unwrap();
    let ee_url = format!("http://{ee_addr}/fhir");

    let state = EcosystemMockState {
        register_dated_ee,
        ch_url: ch_url.clone(),
        ee_url: ee_url.clone(),
        counters: Arc::clone(&counters),
    };

    let ch_app = Router::new()
        .route("/r4/metadata", get(mock_ch_metadata))
        .route("/r4/CodeSystem/$lookup", get(mock_ch_lookup))
        .route("/r4/ValueSet/$validate-code", post(mock_ch_vs_validate))
        .with_state(state.clone());
    let ch_handle = tokio::spawn(async move {
        let _ = axum::serve(ch_listener, ch_app).await;
    });

    let ee_app = Router::new()
        .route("/fhir/metadata", get(mock_ee_metadata))
        .route("/fhir/CodeSystem/$lookup", get(mock_ee_lookup))
        .route("/fhir/ValueSet/$validate-code", post(mock_ee_vs_validate))
        .with_state(state.clone());
    let ee_handle = tokio::spawn(async move {
        let _ = axum::serve(ee_listener, ee_app).await;
    });

    let reg_app = Router::new()
        .route("/tx-reg", get(mock_reg_listing))
        .route("/tx-reg/resolve", get(mock_reg_resolve))
        .with_state(state);
    let (reg_base, reg_handle) = spawn_axum(reg_app).await;

    (
        format!("{reg_base}/tx-reg"),
        counters,
        vec![ch_handle, ee_handle, reg_handle],
    )
}

fn make_catalog(registry_url: &str, extra_resources: Vec<Value>) -> Arc<Catalog> {
    let cfg = Config {
        enabled: true,
        registry_url: registry_url.to_owned(),
        allow_private_addresses: true,
        timeout_ms: 5_000,
        ..Config::default()
    };
    Arc::new(
        Catalog::load(vec![], extra_resources)
            .unwrap()
            .with_ecosystem(Some(&cfg))
            .unwrap(),
    )
}

fn build_test_router(catalog: Arc<Catalog>) -> Router {
    let manifest = Manifest::default();
    let sessions = [
        Arc::new(SessionStore::open(Path::new(":memory:"), "/r3".into(), 60, 1024 * 1024).unwrap()),
        Arc::new(SessionStore::open(Path::new(":memory:"), "/r4".into(), 60, 1024 * 1024).unwrap()),
        Arc::new(SessionStore::open(Path::new(":memory:"), "/r5".into(), 60, 1024 * 1024).unwrap()),
        Arc::new(SessionStore::open(Path::new(":memory:"), "/r6".into(), 60, 1024 * 1024).unwrap()),
    ];
    let (router, _conns, _reload) = http::router(
        [catalog.clone(), catalog.clone(), catalog.clone(), catalog],
        sessions,
        None,
        &manifest,
    );
    router
}

async fn post_json(
    app: &Router,
    uri: &str,
    body: &Value,
    extra_headers: &[(&str, &str)],
) -> (StatusCode, Value) {
    let mut builder = Request::builder()
        .method("POST")
        .uri(uri)
        .header("content-type", "application/fhir+json")
        .header("accept", "application/fhir+json");
    for (k, v) in extra_headers {
        builder = builder.header(*k, *v);
    }
    let req = builder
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

#[test]
fn manifest_ecosystem_is_disabled_by_default() {
    let m = Manifest::default();
    assert!(m.ecosystem.is_none());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn all_12_official_ecosystem_cases_pass_offline_r4_and_r5() {
    let (reg_url, counters, handles) = start_split_ecosystem_mocks(false).await;
    let catalog = make_catalog(&reg_url, vec![valueset_sct_split()]);

    for release in [Release::R4, Release::R5] {
        // 1. ecosystem-ch-in
        let req = json!({
            "resourceType": "Parameters",
            "parameter": [
                { "name": "url", "valueUri": VS_SPLIT_URL },
                { "name": "system", "valueUri": SCT },
                { "name": "systemVersion", "valueString": CH_EDITION },
                { "name": "code", "valueCode": "46635009" }
            ]
        });
        let view = catalog.view(vec![], &req);
        let res = execute_release(release, &view, "ValueSet", "validate-code", &req).unwrap();
        assert_eq!(param(&res, "result").unwrap()["valueBoolean"], true);
        assert_eq!(
            param(&res, "display").unwrap()["valueString"],
            "Type 1 diabetes mellitus"
        );
        assert_eq!(param(&res, "version").unwrap()["valueString"], CH_VERSION);

        // 2. ecosystem-ch-excluded-code
        let req = json!({
            "resourceType": "Parameters",
            "parameter": [
                { "name": "url", "valueUri": VS_SPLIT_URL },
                { "name": "system", "valueUri": SCT },
                { "name": "systemVersion", "valueString": CH_EDITION },
                { "name": "code", "valueCode": "290002008" }
            ]
        });
        let view = catalog.view(vec![], &req);
        let res = execute_release(release, &view, "ValueSet", "validate-code", &req).unwrap();
        assert_eq!(param(&res, "result").unwrap()["valueBoolean"], false);
        assert_eq!(
            param(&res, "display").unwrap()["valueString"],
            "Brittle type 1 diabetes mellitus"
        );
        assert_eq!(param(&res, "version").unwrap()["valueString"], CH_EDITION);
        assert_eq!(issues_of(&res).len(), 1);
        assert_eq!(
            issues_of(&res)[0]["details"]["coding"][0]["code"],
            "not-in-vs"
        );

        // 3. ecosystem-ch-excluded-filter
        let req = json!({
            "resourceType": "Parameters",
            "parameter": [
                { "name": "url", "valueUri": VS_SPLIT_URL },
                { "name": "system", "valueUri": SCT },
                { "name": "systemVersion", "valueString": CH_EDITION },
                { "name": "code", "valueCode": "1285518004" }
            ]
        });
        let view = catalog.view(vec![], &req);
        let res = execute_release(release, &view, "ValueSet", "validate-code", &req).unwrap();
        assert_eq!(param(&res, "result").unwrap()["valueBoolean"], false);
        assert_eq!(
            param(&res, "display").unwrap()["valueString"],
            "Wolfram syndrome type 1"
        );
        assert_eq!(param(&res, "version").unwrap()["valueString"], CH_EDITION);
        assert_eq!(issues_of(&res).len(), 1);
        assert_eq!(
            issues_of(&res)[0]["details"]["coding"][0]["code"],
            "not-in-vs"
        );

        // 4. ecosystem-ee-in
        let req = json!({
            "resourceType": "Parameters",
            "parameter": [
                { "name": "url", "valueUri": VS_SPLIT_URL },
                { "name": "system", "valueUri": SCT },
                { "name": "systemVersion", "valueString": EE_EDITION },
                { "name": "code", "valueCode": "49436004" }
            ]
        });
        let view = catalog.view(vec![], &req);
        let res = execute_release(release, &view, "ValueSet", "validate-code", &req).unwrap();
        assert_eq!(param(&res, "result").unwrap()["valueBoolean"], true);
        assert_eq!(
            param(&res, "display").unwrap()["valueString"],
            "Atrial fibrillation"
        );
        assert_eq!(param(&res, "version").unwrap()["valueString"], EE_VERSION);

        // 5. ecosystem-ee-excluded-code
        let req = json!({
            "resourceType": "Parameters",
            "parameter": [
                { "name": "url", "valueUri": VS_SPLIT_URL },
                { "name": "system", "valueUri": SCT },
                { "name": "systemVersion", "valueString": EE_EDITION },
                { "name": "code", "valueCode": "314208002" }
            ]
        });
        let view = catalog.view(vec![], &req);
        let res = execute_release(release, &view, "ValueSet", "validate-code", &req).unwrap();
        assert_eq!(param(&res, "result").unwrap()["valueBoolean"], false);
        assert_eq!(
            param(&res, "display").unwrap()["valueString"],
            "Rapid atrial fibrillation"
        );
        assert_eq!(param(&res, "version").unwrap()["valueString"], EE_EDITION);
        assert_eq!(issues_of(&res).len(), 1);
        assert_eq!(
            issues_of(&res)[0]["details"]["coding"][0]["code"],
            "not-in-vs"
        );

        // 6. ecosystem-ee-excluded-filter
        let req = json!({
            "resourceType": "Parameters",
            "parameter": [
                { "name": "url", "valueUri": VS_SPLIT_URL },
                { "name": "system", "valueUri": SCT },
                { "name": "systemVersion", "valueString": EE_EDITION },
                { "name": "code", "valueCode": "1010405004" }
            ]
        });
        let view = catalog.view(vec![], &req);
        let res = execute_release(release, &view, "ValueSet", "validate-code", &req).unwrap();
        assert_eq!(param(&res, "result").unwrap()["valueBoolean"], false);
        assert_eq!(
            param(&res, "display").unwrap()["valueString"],
            "Paroxysmal atrial fibrillation with rapid ventricular response"
        );
        assert_eq!(param(&res, "version").unwrap()["valueString"], EE_EDITION);
        assert_eq!(issues_of(&res).len(), 1);
        assert_eq!(
            issues_of(&res)[0]["details"]["coding"][0]["code"],
            "not-in-vs"
        );

        // 7. ecosystem-cc-ch-in-ee-out
        let req = json!({
            "resourceType": "Parameters",
            "parameter": [
                { "name": "url", "valueUri": VS_SPLIT_URL },
                {
                    "name": "codeableConcept",
                    "valueCodeableConcept": {
                        "coding": [
                            { "system": SCT, "version": CH_EDITION, "code": "46635009" },
                            { "system": SCT, "version": EE_EDITION, "code": "314208002" }
                        ]
                    }
                }
            ]
        });
        let view = catalog.view(vec![], &req);
        let res = execute_release(release, &view, "ValueSet", "validate-code", &req).unwrap();
        assert_eq!(param(&res, "result").unwrap()["valueBoolean"], true);
        assert_eq!(param(&res, "code").unwrap()["valueCode"], "46635009");
        assert_eq!(
            param(&res, "display").unwrap()["valueString"],
            "Type 1 diabetes mellitus"
        );
        assert_eq!(param(&res, "version").unwrap()["valueString"], CH_VERSION);
        assert_eq!(issues_of(&res).len(), 1);
        assert_eq!(issues_of(&res)[0]["severity"], "information");
        assert_eq!(
            issues_of(&res)[0]["details"]["coding"][0]["code"],
            "this-code-not-in-vs"
        );
        assert_eq!(
            issues_of(&res)[0]["expression"][0],
            "CodeableConcept.coding[1].code"
        );

        // 8. ecosystem-cc-ch-out-ee-in
        let req = json!({
            "resourceType": "Parameters",
            "parameter": [
                { "name": "url", "valueUri": VS_SPLIT_URL },
                {
                    "name": "codeableConcept",
                    "valueCodeableConcept": {
                        "coding": [
                            { "system": SCT, "version": CH_EDITION, "code": "290002008" },
                            { "system": SCT, "version": EE_EDITION, "code": "49436004" }
                        ]
                    }
                }
            ]
        });
        let view = catalog.view(vec![], &req);
        let res = execute_release(release, &view, "ValueSet", "validate-code", &req).unwrap();
        assert_eq!(param(&res, "result").unwrap()["valueBoolean"], true);
        assert_eq!(param(&res, "code").unwrap()["valueCode"], "49436004");
        assert_eq!(
            param(&res, "display").unwrap()["valueString"],
            "Atrial fibrillation"
        );
        assert_eq!(param(&res, "version").unwrap()["valueString"], EE_VERSION);
        assert_eq!(issues_of(&res).len(), 1);
        assert_eq!(issues_of(&res)[0]["severity"], "information");
        assert_eq!(
            issues_of(&res)[0]["details"]["coding"][0]["code"],
            "this-code-not-in-vs"
        );
        assert_eq!(
            issues_of(&res)[0]["expression"][0],
            "CodeableConcept.coding[0].code"
        );

        // 9. ecosystem-cs-ch-good
        let req = json!({
            "resourceType": "Parameters",
            "parameter": [
                { "name": "url", "valueUri": SCT },
                { "name": "version", "valueString": CH_EDITION },
                { "name": "code", "valueCode": "46635009" }
            ]
        });
        let view = catalog.view(vec![], &req);
        let res = execute_release(release, &view, "CodeSystem", "validate-code", &req).unwrap();
        assert_eq!(param(&res, "result").unwrap()["valueBoolean"], true);
        assert_eq!(
            param(&res, "display").unwrap()["valueString"],
            "Type 1 diabetes mellitus"
        );
        assert_eq!(param(&res, "version").unwrap()["valueString"], CH_VERSION);

        // 10. ecosystem-cs-ee-good
        let req = json!({
            "resourceType": "Parameters",
            "parameter": [
                { "name": "url", "valueUri": SCT },
                { "name": "version", "valueString": EE_EDITION },
                { "name": "code", "valueCode": "49436004" }
            ]
        });
        let view = catalog.view(vec![], &req);
        let res = execute_release(release, &view, "CodeSystem", "validate-code", &req).unwrap();
        assert_eq!(param(&res, "result").unwrap()["valueBoolean"], true);
        assert_eq!(
            param(&res, "display").unwrap()["valueString"],
            "Atrial fibrillation"
        );
        assert_eq!(param(&res, "version").unwrap()["valueString"], EE_VERSION);

        // 11. ecosystem-cs-ch-bad-code
        let req = json!({
            "resourceType": "Parameters",
            "parameter": [
                { "name": "url", "valueUri": SCT },
                { "name": "version", "valueString": CH_EDITION },
                { "name": "code", "valueCode": "1234567" }
            ]
        });
        let view = catalog.view(vec![], &req);
        let res = execute_release(release, &view, "CodeSystem", "validate-code", &req).unwrap();
        assert_eq!(param(&res, "result").unwrap()["valueBoolean"], false);
        assert_eq!(issues_of(&res).len(), 1);
        assert_eq!(
            issues_of(&res)[0]["details"]["coding"][0]["code"],
            "invalid-code"
        );
        let msg = param(&res, "message").unwrap()["valueString"]
            .as_str()
            .unwrap();
        assert!(msg.contains("Unknown code '1234567'"), "{msg}");
        assert!(msg.contains(CH_EDITION), "{msg}");

        // 12. ecosystem-cs-ch-bad-display
        let req = json!({
            "resourceType": "Parameters",
            "parameter": [
                { "name": "url", "valueUri": SCT },
                { "name": "version", "valueString": CH_EDITION },
                { "name": "code", "valueCode": "46635009" },
                { "name": "display", "valueString": "Type 2 diabetes mellitus" }
            ]
        });
        let view = catalog.view(vec![], &req);
        let res = execute_release(release, &view, "CodeSystem", "validate-code", &req).unwrap();
        assert_eq!(param(&res, "result").unwrap()["valueBoolean"], false);
        assert_eq!(
            param(&res, "display").unwrap()["valueString"],
            "Type 1 diabetes mellitus"
        );
        assert_eq!(issues_of(&res).len(), 1);
        assert_eq!(
            issues_of(&res)[0]["details"]["coding"][0]["code"],
            "invalid-display"
        );
        let msg = param(&res, "message").unwrap()["valueString"]
            .as_str()
            .unwrap();
        assert!(
            msg.contains("Wrong Display Name 'Type 2 diabetes mellitus'")
                && msg.contains("Type 1 diabetes mellitus"),
            "{msg}"
        );
    }

    // Synonym designation is accepted as a valid display; FSN is rejected.
    let syn_req = json!({
        "resourceType": "Parameters",
        "parameter": [
            { "name": "url", "valueUri": SCT },
            { "name": "version", "valueString": CH_EDITION },
            { "name": "code", "valueCode": "46635009" },
            { "name": "display", "valueString": "Insulin dependent diabetes mellitus" }
        ]
    });
    let view = catalog.view(vec![], &syn_req);
    let syn_res =
        execute_release(Release::R4, &view, "CodeSystem", "validate-code", &syn_req).unwrap();
    assert_eq!(param(&syn_res, "result").unwrap()["valueBoolean"], true);

    let fsn_req = json!({
        "resourceType": "Parameters",
        "parameter": [
            { "name": "url", "valueUri": SCT },
            { "name": "version", "valueString": CH_EDITION },
            { "name": "code", "valueCode": "46635009" },
            { "name": "display", "valueString": "Diabetes mellitus type 1 (disorder)" }
        ]
    });
    let view = catalog.view(vec![], &fsn_req);
    let fsn_res =
        execute_release(Release::R4, &view, "CodeSystem", "validate-code", &fsn_req).unwrap();
    assert_eq!(param(&fsn_res, "result").unwrap()["valueBoolean"], false);

    // Every outgoing call must have carried the loop-prevention header.
    assert_eq!(counters.missing_forwarded_header.load(Ordering::SeqCst), 0);

    for h in handles {
        h.abort();
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn caches_registry_capabilities_and_answers_across_requests() {
    let (reg_url, counters, handles) = start_split_ecosystem_mocks(false).await;
    let catalog = make_catalog(&reg_url, vec![valueset_sct_split()]);

    let req = json!({
        "resourceType": "Parameters",
        "parameter": [
            { "name": "url", "valueUri": VS_SPLIT_URL },
            { "name": "system", "valueUri": SCT },
            { "name": "systemVersion", "valueString": EE_EDITION },
            { "name": "code", "valueCode": "49436004" }
        ]
    });

    // First call populates registry, capabilities, lookup, and filter caches.
    let view1 = catalog.view(vec![], &req);
    let res1 = execute_release(Release::R5, &view1, "ValueSet", "validate-code", &req).unwrap();
    assert_eq!(param(&res1, "result").unwrap()["valueBoolean"], true);

    let reg_after_1 = counters.reg_resolve.load(Ordering::SeqCst);
    let ee_meta_after_1 = counters.ee_metadata.load(Ordering::SeqCst);
    let ee_lookup_after_1 = counters.ee_lookup.load(Ordering::SeqCst);
    let ee_vs_after_1 = counters.ee_vs_validate.load(Ordering::SeqCst);
    assert!(reg_after_1 >= 2);
    assert_eq!(ee_meta_after_1, 1);
    // Validation checks both filter operands for unknown codes. The submitted
    // code is also the include operand and should only be looked up once.
    let mut codes = counters.ee_codes.lock().unwrap().clone();
    codes.sort();
    assert_eq!(codes, ["282825002", "49436004"]);
    assert!(ee_vs_after_1 >= 1);

    // Second identical call must be 100% served from caches (zero additional remote HTTP calls).
    let view2 = catalog.view(vec![], &req);
    let res2 = execute_release(Release::R5, &view2, "ValueSet", "validate-code", &req).unwrap();
    assert_eq!(param(&res2, "result").unwrap()["valueBoolean"], true);
    assert_eq!(counters.reg_resolve.load(Ordering::SeqCst), reg_after_1);
    assert_eq!(counters.ee_metadata.load(Ordering::SeqCst), ee_meta_after_1);
    assert_eq!(counters.ee_lookup.load(Ordering::SeqCst), ee_lookup_after_1);
    assert_eq!(
        counters.ee_vs_validate.load(Ordering::SeqCst),
        ee_vs_after_1
    );

    for h in handles {
        h.abort();
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn lookup_403_and_500_fall_back_to_validate_code_and_remember_refusal() {
    #[derive(Clone)]
    struct FallbackState {
        status: u16,
        lookup_calls: Arc<AtomicUsize>,
        validate_calls: Arc<AtomicUsize>,
    }

    for fail_status in [403u16, 500u16] {
        let lookup_calls = Arc::new(AtomicUsize::new(0));
        let validate_calls = Arc::new(AtomicUsize::new(0));
        let st = FallbackState {
            status: fail_status,
            lookup_calls: Arc::clone(&lookup_calls),
            validate_calls: Arc::clone(&validate_calls),
        };
        let remote_app = Router::new()
            .route(
                "/fhir/metadata",
                get(|| async {
                    Json(json!({
                        "resourceType": "TerminologyCapabilities",
                        "codeSystem": [{
                            "uri": "http://example.org/cs/cz",
                            "version": [{ "code": "2026", "isDefault": true }]
                        }]
                    }))
                }),
            )
            .route(
                "/fhir/CodeSystem/$lookup",
                get(|State(st): State<FallbackState>| async move {
                    st.lookup_calls.fetch_add(1, Ordering::SeqCst);
                    (
                        StatusCode::from_u16(st.status).unwrap(),
                        "<html><body>Forbidden/Error</body></html>",
                    )
                }),
            )
            .route(
                "/fhir/CodeSystem/$validate-code",
                post(
                    |State(st): State<FallbackState>, Json(body): Json<Value>| async move {
                        st.validate_calls.fetch_add(1, Ordering::SeqCst);
                        let code = body["parameter"]
                            .as_array()
                            .and_then(|ps| ps.iter().find(|p| p["name"] == "code"))
                            .and_then(|p| p["valueCode"].as_str())
                            .unwrap_or("");
                        match code {
                            "A" => Json(json!({
                                "resourceType": "Parameters",
                                "parameter": [
                                    { "name": "result", "valueBoolean": true },
                                    { "name": "display", "valueString": "Alpha" }
                                ]
                            })),
                            "B" => Json(json!({
                                "resourceType": "Parameters",
                                "parameter": [
                                    { "name": "result", "valueBoolean": true },
                                    { "name": "display", "valueString": "Beta" },
                                    { "name": "inactive", "valueBoolean": true }
                                ]
                            })),
                            _ => Json(json!({
                                "resourceType": "Parameters",
                                "parameter": [
                                    { "name": "result", "valueBoolean": false },
                                    { "name": "message", "valueString": "Code not present" }
                                ]
                            })),
                        }
                    },
                ),
            )
            .with_state(st);
        let (remote_base, remote_handle) = spawn_axum(remote_app).await;
        let remote_fhir = format!("{remote_base}/fhir");

        let reg_url_target = remote_fhir.clone();
        let reg_app = Router::new().route(
            "/tx-reg/resolve",
            get(move || {
                let target = reg_url_target.clone();
                async move {
                    Json(json!({
                        "authoritative": [{ "url": target, "open": true }]
                    }))
                }
            }),
        );
        let (reg_base, reg_handle) = spawn_axum(reg_app).await;
        let catalog = make_catalog(&format!("{reg_base}/tx-reg"), vec![]);

        // Validate a CodeableConcept with two codes ("A" and "B") in ONE request:
        // $lookup is attempted ONCE (returns 403/500), falls back to $validate-code,
        // and the second code skips $lookup entirely!
        let req = json!({
            "resourceType": "Parameters",
            "parameter": [
                { "name": "url", "valueUri": "http://example.org/cs/cz" },
                {
                    "name": "codeableConcept",
                    "valueCodeableConcept": {
                        "coding": [
                            { "system": "http://example.org/cs/cz", "code": "A" },
                            { "system": "http://example.org/cs/cz", "code": "B" }
                        ]
                    }
                }
            ]
        });
        let view = catalog.view(vec![], &req);
        let res = execute_release(Release::R4, &view, "CodeSystem", "validate-code", &req).unwrap();
        assert_eq!(param(&res, "result").unwrap()["valueBoolean"], true);
        assert_eq!(param(&res, "display").unwrap()["valueString"], "Alpha");
        assert_eq!(
            lookup_calls.load(Ordering::SeqCst),
            1,
            "$lookup should only be attempted once before memoizing refusal (status {fail_status})"
        );
        assert_eq!(validate_calls.load(Ordering::SeqCst), 2);

        remote_handle.abort();
        reg_handle.abort();
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn http_loop_prevention_header_blocks_delegation_and_expand_lookup_subsumes_return_422() {
    let (reg_url, counters, handles) = start_split_ecosystem_mocks(false).await;
    let catalog = make_catalog(&reg_url, vec![valueset_sct_split()]);
    let app = build_test_router(catalog);

    // 1. Incoming request WITH X-FHIRsmith-Ecosystem-Forwarded: true must NOT call registry/remote.
    let validate_req = json!({
        "resourceType": "Parameters",
        "parameter": [
            { "name": "url", "valueUri": SCT },
            { "name": "version", "valueString": CH_EDITION },
            { "name": "code", "valueCode": "46635009" }
        ]
    });
    let (status, body) = post_json(
        &app,
        "/r4/CodeSystem/$validate-code",
        &validate_req,
        &[(FORWARDED_HEADER, "true")],
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(param(&body, "result").unwrap()["valueBoolean"], false);
    assert_eq!(
        counters.reg_resolve.load(Ordering::SeqCst),
        0,
        "forwarded request must never query ecosystem registry"
    );
    assert_eq!(counters.ch_lookup.load(Ordering::SeqCst), 0);

    // 2. Without the header, CodeSystem/$validate-code succeeds over HTTP.
    let (status, body) = post_json(&app, "/r4/CodeSystem/$validate-code", &validate_req, &[]).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(param(&body, "result").unwrap()["valueBoolean"], true);
    assert_eq!(
        param(&body, "display").unwrap()["valueString"],
        "Type 1 diabetes mellitus"
    );

    // 3. ValueSet/$expand on a virtual ValueSet returns HTTP 422 `not-supported`.
    let expand_req = json!({
        "resourceType": "Parameters",
        "parameter": [{ "name": "url", "valueUri": VS_SPLIT_URL }]
    });
    let (status, body) = post_json(&app, "/r4/ValueSet/$expand", &expand_req, &[]).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(body["resourceType"], "OperationOutcome");
    assert_eq!(body["issue"][0]["code"], "not-supported");

    // 4. CodeSystem/$lookup on a virtual code system returns HTTP 422 `not-supported`.
    let lookup_req = json!({
        "resourceType": "Parameters",
        "parameter": [
            { "name": "system", "valueUri": SCT },
            { "name": "version", "valueString": CH_EDITION },
            { "name": "code", "valueCode": "46635009" }
        ]
    });
    let (status, body) = post_json(&app, "/r4/CodeSystem/$lookup", &lookup_req, &[]).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(body["resourceType"], "OperationOutcome");
    assert_eq!(body["issue"][0]["code"], "not-supported");

    // 5. CodeSystem/$subsumes on a virtual code system returns HTTP 422 `not-supported`.
    let subsumes_req = json!({
        "resourceType": "Parameters",
        "parameter": [
            { "name": "system", "valueUri": SCT },
            { "name": "version", "valueString": CH_EDITION },
            { "name": "codeA", "valueCode": "46635009" },
            { "name": "codeB", "valueCode": "290002008" }
        ]
    });
    let (status, body) = post_json(&app, "/r4/CodeSystem/$subsumes", &subsumes_req, &[]).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(body["resourceType"], "OperationOutcome");
    assert_eq!(body["issue"][0]["code"], "not-supported");

    for h in handles {
        h.abort();
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn unreachable_and_timeout_errors_produce_clean_transient_issue_never_500() {
    // A. Unreachable remote server (TCP port closed immediately)
    let dead_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let dead_addr = dead_listener.local_addr().unwrap();
    drop(dead_listener);
    let dead_url = format!("http://{dead_addr}/fhir");

    let target = dead_url.clone();
    let reg_app = Router::new().route(
        "/tx-reg/resolve",
        get(move || {
            let t = target.clone();
            async move { Json(json!({ "authoritative": [{ "url": t, "open": true }] })) }
        }),
    );
    let (reg_base, reg_handle) = spawn_axum(reg_app).await;
    let catalog = make_catalog(&format!("{reg_base}/tx-reg"), vec![]);
    let app = build_test_router(catalog);

    let req = json!({
        "resourceType": "Parameters",
        "parameter": [
            { "name": "url", "valueUri": "http://example.org/cs/dead" },
            { "name": "version", "valueString": "1.0" },
            { "name": "code", "valueCode": "X" }
        ]
    });
    let (status, body) = post_json(&app, "/r4/CodeSystem/$validate-code", &req, &[]).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(param(&body, "result").unwrap()["valueBoolean"], false);
    let issues = issues_of(&body);
    assert!(
        issues.iter().any(|i| i["code"] == "transient"
            && i["extension"][0]["valueString"] == "ECOSYSTEM_SERVER_UNAVAILABLE"),
        "expected ECOSYSTEM_SERVER_UNAVAILABLE transient issue, got {issues:?}"
    );
    reg_handle.abort();

    // B. Slow server exceeding timeout_ms
    let slow_app = Router::new().route(
        "/fhir/metadata",
        get(|| async {
            tokio::time::sleep(std::time::Duration::from_secs(3)).await;
            Json(json!({ "resourceType": "TerminologyCapabilities", "codeSystem": [] }))
        }),
    );
    let (slow_base, slow_handle) = spawn_axum(slow_app).await;
    let slow_fhir = format!("{slow_base}/fhir");
    let reg_slow_app = Router::new().route(
        "/tx-reg/resolve",
        get(move || {
            let t = slow_fhir.clone();
            async move { Json(json!({ "authoritative": [{ "url": t, "open": true }] })) }
        }),
    );
    let (reg_slow_base, reg_slow_handle) = spawn_axum(reg_slow_app).await;
    let fast_timeout_cfg = Config {
        enabled: true,
        registry_url: format!("{reg_slow_base}/tx-reg"),
        allow_private_addresses: true,
        timeout_ms: 150,
        ..Config::default()
    };
    let slow_catalog = Arc::new(
        Catalog::load(vec![], vec![])
            .unwrap()
            .with_ecosystem(Some(&fast_timeout_cfg))
            .unwrap(),
    );
    let slow_router = build_test_router(slow_catalog);
    let (status, body) = post_json(&slow_router, "/r4/CodeSystem/$validate-code", &req, &[]).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(param(&body, "result").unwrap()["valueBoolean"], false);
    assert!(
        issues_of(&body)
            .iter()
            .any(|i| i["extension"][0]["valueString"] == "ECOSYSTEM_SERVER_UNAVAILABLE"),
        "expected ECOSYSTEM_SERVER_UNAVAILABLE after timeout, got {body}"
    );
    slow_handle.abort();
    reg_slow_handle.abort();

    // C. Both $lookup and $validate-code fail with 502 after metadata succeeded -> clean 502, never 500
    let broken_app = Router::new()
        .route(
            "/fhir/metadata",
            get(|| async {
                Json(json!({
                    "resourceType": "TerminologyCapabilities",
                    "codeSystem": [{
                        "uri": "http://example.org/cs/broken",
                        "version": [{ "code": "1", "isDefault": true }]
                    }]
                }))
            }),
        )
        .route(
            "/fhir/CodeSystem/$lookup",
            get(|| async { (StatusCode::FORBIDDEN, "forbidden") }),
        )
        .route(
            "/fhir/CodeSystem/$validate-code",
            post(|| async { (StatusCode::BAD_GATEWAY, "bad gateway") }),
        );
    let (broken_base, broken_handle) = spawn_axum(broken_app).await;
    let broken_fhir = format!("{broken_base}/fhir");
    let reg_broken = Router::new().route(
        "/tx-reg/resolve",
        get(move || {
            let t = broken_fhir.clone();
            async move { Json(json!({ "authoritative": [{ "url": t, "open": true }] })) }
        }),
    );
    let (reg_broken_base, reg_broken_handle) = spawn_axum(reg_broken).await;
    let broken_catalog = make_catalog(&format!("{reg_broken_base}/tx-reg"), vec![]);
    let broken_router = build_test_router(broken_catalog);
    let req_broken = json!({
        "resourceType": "Parameters",
        "parameter": [
            { "name": "url", "valueUri": "http://example.org/cs/broken" },
            { "name": "code", "valueCode": "123" }
        ]
    });
    let (status, body) = post_json(
        &broken_router,
        "/r4/CodeSystem/$validate-code",
        &req_broken,
        &[],
    )
    .await;
    assert_eq!(status, StatusCode::BAD_GATEWAY);
    assert_eq!(body["resourceType"], "OperationOutcome");
    assert_eq!(body["issue"][0]["code"], "transient");
    broken_handle.abort();
    reg_broken_handle.abort();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn excluded_servers_patterns_unknown_host_and_api_keys_behave_as_upstream() {
    let reg_calls = Arc::new(AtomicUsize::new(0));
    let seen_api_key = Arc::new(std::sync::Mutex::new(None::<String>));

    let seen_key_clone = Arc::clone(&seen_api_key);
    let keyed_app = Router::new()
        .route(
            "/fhir/metadata",
            get(move |headers: HeaderMap| {
                let seen = Arc::clone(&seen_key_clone);
                async move {
                    if let Some(v) = headers.get("api-key").and_then(|v| v.to_str().ok()) {
                        *seen.lock().unwrap() = Some(v.to_owned());
                    }
                    Json(json!({
                        "resourceType": "TerminologyCapabilities",
                        "codeSystem": []
                    }))
                }
            }),
        )
        .route(
            "/fhir/CodeSystem",
            get(|| async {
                // Not in TerminologyCapabilities -> CodeSystem search fallback finds complete content!
                Json(json!({
                    "resourceType": "Bundle",
                    "type": "searchset",
                    "entry": [{
                        "resource": {
                            "resourceType": "CodeSystem",
                            "url": "http://keyed.example/cs/one",
                            "version": "2026",
                            "content": "complete"
                        }
                    }]
                }))
            }),
        )
        .route(
            "/fhir/CodeSystem/$lookup",
            get(|| async {
                Json(json!({
                    "resourceType": "Parameters",
                    "parameter": [{ "name": "display", "valueString": "Keyed Display" }]
                }))
            }),
        );
    let (keyed_base, keyed_handle) = spawn_axum(keyed_app).await;
    let keyed_fhir = format!("{keyed_base}/fhir");

    let reg_calls_clone = Arc::clone(&reg_calls);
    let keyed_for_listing = keyed_fhir.clone();
    let keyed_for_resolve = keyed_fhir.clone();
    let reg_app = Router::new()
        .route(
            "/tx-reg",
            get(move || {
                let k = keyed_for_listing.clone();
                async move {
                    Json(json!({
                        "results": [{ "url": k, "server-code": "keyed-srv" }]
                    }))
                }
            }),
        )
        .route(
            "/tx-reg/resolve",
            get(move |Query(q): Query<HashMap<String, String>>| {
                let calls = Arc::clone(&reg_calls_clone);
                let k = keyed_for_resolve.clone();
                async move {
                    calls.fetch_add(1, Ordering::SeqCst);
                    let url = q.get("url").map(String::as_str).unwrap_or("");
                    if url == "http://keyed.example/cs/one" {
                        return Json(json!({
                            "authoritative": [{ "url": k, "security": "api-key", "token": true }]
                        }));
                    }
                    if url == "http://self-auth.example/cs" {
                        return Json(json!({
                            "authoritative": [{ "url": "https://self.example/r4", "open": true }],
                            "candidates": [{ "url": k, "open": true }]
                        }));
                    }
                    if url.starts_with("http://nobody.example/") {
                        return Json(json!({ "unknown-host": "nobody.example" }));
                    }
                    Json(json!({}))
                }
            }),
        );
    let (reg_base, reg_handle) = spawn_axum(reg_app).await;

    let mut api_keys = HashMap::new();
    api_keys.insert("keyed-srv".to_owned(), "secret-key-42".to_owned());
    let cfg = Config {
        enabled: true,
        registry_url: format!("{reg_base}/tx-reg"),
        allow_private_addresses: true,
        excluded_servers: vec!["self.example".to_owned()],
        excluded_patterns: vec!["http://excluded.example/*".to_owned()],
        api_keys,
        ..Config::default()
    };
    let resolver = Arc::new(EcosystemResolver::new(cfg).unwrap());
    let catalog = Arc::new(
        Catalog::load(vec![], vec![])
            .unwrap()
            .with_ecosystem_resolver(Some(Arc::clone(&resolver))),
    );

    // 1. Excluded pattern never hits registry.
    let req_excl = json!({
        "resourceType": "Parameters",
        "parameter": [
            { "name": "url", "valueUri": "http://excluded.example/cs/a" },
            { "name": "code", "valueCode": "1" }
        ]
    });
    let view = catalog.view(vec![], &req_excl);
    let res =
        execute_release(Release::R4, &view, "CodeSystem", "validate-code", &req_excl).unwrap();
    assert_eq!(param(&res, "result").unwrap()["valueBoolean"], false);
    assert_eq!(reg_calls.load(Ordering::SeqCst), 0);

    // 2. Excluded authoritative server stops delegation (even though candidate exists).
    let req_self = json!({
        "resourceType": "Parameters",
        "parameter": [
            { "name": "url", "valueUri": "http://self-auth.example/cs" },
            { "name": "code", "valueCode": "1" }
        ]
    });
    let view = catalog.view(vec![], &req_self);
    let res =
        execute_release(Release::R4, &view, "CodeSystem", "validate-code", &req_self).unwrap();
    assert_eq!(param(&res, "result").unwrap()["valueBoolean"], false);

    // 3. Keyed server receives `Api-Key` header and falls back to CodeSystem search when unlisted in caps.
    let req_keyed = json!({
        "resourceType": "Parameters",
        "parameter": [
            { "name": "url", "valueUri": "http://keyed.example/cs/one" },
            { "name": "code", "valueCode": "K1" }
        ]
    });
    let view = catalog.view(vec![], &req_keyed);
    let res = execute_release(
        Release::R4,
        &view,
        "CodeSystem",
        "validate-code",
        &req_keyed,
    )
    .unwrap();
    assert_eq!(param(&res, "result").unwrap()["valueBoolean"], true);
    assert_eq!(
        param(&res, "display").unwrap()["valueString"],
        "Keyed Display"
    );
    assert_eq!(param(&res, "version").unwrap()["valueString"], "2026");
    assert_eq!(
        seen_api_key.lock().unwrap().as_deref(),
        Some("secret-key-42")
    );

    // 4. unknown-host caches host so a second CS on the same host makes zero registry requests.
    let before = reg_calls.load(Ordering::SeqCst);
    let req_u1 = json!({
        "resourceType": "Parameters",
        "parameter": [
            { "name": "url", "valueUri": "http://nobody.example/cs1" },
            { "name": "code", "valueCode": "1" }
        ]
    });
    let view = catalog.view(vec![], &req_u1);
    let _ = execute_release(Release::R4, &view, "CodeSystem", "validate-code", &req_u1).unwrap();
    let after_u1 = reg_calls.load(Ordering::SeqCst);
    assert_eq!(after_u1 - before, 2, "asked 4.0 and 5.0");

    let req_u2 = json!({
        "resourceType": "Parameters",
        "parameter": [
            { "name": "url", "valueUri": "http://nobody.example/cs2" },
            { "name": "code", "valueCode": "1" }
        ]
    });
    let view = catalog.view(vec![], &req_u2);
    let _ = execute_release(Release::R4, &view, "CodeSystem", "validate-code", &req_u2).unwrap();
    assert_eq!(
        reg_calls.load(Ordering::SeqCst),
        after_u1,
        "unknown-host must suppress registry calls for other CS on the same host"
    );

    assert!(resolver.cache_count() > 0);
    resolver.clear_caches();
    assert_eq!(resolver.cache_count(), 0);

    keyed_handle.abort();
    reg_handle.abort();
}

#[test]
fn config_validation_and_helpers() {
    let bad = Config {
        registry_url: "not-a-url".into(),
        ..Config::default()
    };
    assert!(bad.validate().is_err());

    let bad_timeout = Config {
        timeout_ms: 0,
        ..Config::default()
    };
    assert!(bad_timeout.validate().is_err());

    // Deserialization supports both snake_case and JS camelCase aliases.
    let parsed: ecosystem::Config = serde_json::from_value(json!({
        "use": true,
        "registry": "https://tx.fhir.org/tx-reg",
        "timeoutMs": 10000,
        "excludedServers": ["tx.fhir.org"],
        "excludedPatterns": ["http://hl7.org/*"],
        "allowPrivateAddresses": false
    }))
    .unwrap();
    assert!(parsed.enabled);
    assert_eq!(parsed.registry_url, "https://tx.fhir.org/tx-reg");
    assert_eq!(parsed.timeout_ms, 10_000);
    assert_eq!(parsed.excluded_servers, vec!["tx.fhir.org"]);
    assert_eq!(parsed.excluded_patterns, vec!["http://hl7.org/*"]);
}

/// Run a local comparison against live servers with a local Swiss edition.
/// The child gets a registry URL valid only for the duration of the run.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "requires a local Swiss edition and an external ecosystem suite runner"]
async fn mixed_local_swiss_remote_estonian() {
    let runner =
        std::env::var_os("ECOSYSTEM_RUNNER").expect("set ECOSYSTEM_RUNNER to the test executable");
    // JS resolves again by the full version returned in TerminologyCapabilities.
    let dated = std::env::var_os("ECOSYSTEM_EDITION_ONLY").is_none();
    let (registry, calls, handles) = start_split_ecosystem_mocks(dated).await;
    let status = std::process::Command::new(runner)
        .env("ECOSYSTEM_REGISTRY_URL", registry)
        .status()
        .unwrap();
    for handle in handles {
        handle.abort();
    }
    let count = |counter: &AtomicUsize| counter.load(Ordering::SeqCst);
    eprintln!(
        "EE lookups {}, validations {}, CH lookups {}, validations {}",
        count(&calls.ee_lookup),
        count(&calls.ee_vs_validate),
        count(&calls.ch_lookup),
        count(&calls.ch_vs_validate)
    );
    assert_eq!(count(&calls.ch_lookup) + count(&calls.ch_vs_validate), 0);
    assert!(count(&calls.ee_lookup) > 0 && count(&calls.ee_vs_validate) > 0);
    assert!(status.success());
}

fn uncached_catalog(registry_url: String, resources: Vec<Value>) -> Arc<Catalog> {
    let cfg = Config {
        enabled: true,
        registry_url,
        allow_private_addresses: true,
        // No answer fits. A duplicate check must make another HTTP call.
        max_cache_bytes: 1,
        ..Config::default()
    };
    Arc::new(
        Catalog::load(vec![], resources)
            .unwrap()
            .with_ecosystem(Some(&cfg))
            .unwrap(),
    )
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn single_filter_is_evaluated_once_without_answer_cache() {
    let (registry_url, calls, handles) = start_split_ecosystem_mocks(false).await;
    let catalog = uncached_catalog(registry_url, vec![]);
    let validate = |code: &str| {
        let req = json!({"resourceType":"Parameters","parameter":[
            {"name":"valueSet","resource":{"resourceType":"ValueSet","status":"active","compose":{
                "include":[{"system":SCT,"version":EE_EDITION,
                    "filter":[{"property":"concept","op":"is-a","value":"282825002"}]}]}}},
            {"name":"system","valueUri":SCT},
            {"name":"systemVersion","valueString":EE_EDITION},
            {"name":"code","valueCode":code}
        ]});
        let view = catalog.view(vec![], &req);
        execute_release(Release::R5, &view, "ValueSet", "validate-code", &req).unwrap()
    };
    let answer = validate("49436004");
    assert_eq!(param(&answer, "result").unwrap()["valueBoolean"], false);
    assert_eq!(
        issues_of(&answer)[0]["details"]["coding"][0]["code"],
        "not-in-vs"
    );
    // Only the operand and the submitted concept need a lookup on rejection.
    let mut codes = calls.ee_codes.lock().unwrap().clone();
    codes.sort();
    assert_eq!(codes, ["282825002", "49436004"]);
    assert_eq!(calls.ee_vs_validate.load(Ordering::SeqCst), 1);

    let member = validate("1010405004");
    assert_eq!(param(&member, "result").unwrap()["valueBoolean"], true);
    assert_eq!(calls.ee_vs_validate.load(Ordering::SeqCst), 2);
    for handle in handles {
        handle.abort();
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn whole_system_imports_reuse_the_validated_fact_without_an_answer_cache() {
    let (registry_url, calls, handles) = start_split_ecosystem_mocks(false).await;
    let child = "http://example.org/vs/ee";
    let vs = json!({"resourceType":"ValueSet","url":child,"status":"active",
        "compose":{"inactive":false,"include":[{"system":SCT,"version":EE_EDITION}]}});
    let catalog = uncached_catalog(registry_url, vec![vs]);
    let req = json!({"resourceType":"Parameters","parameter":[
        {"name":"valueSet","resource":{"resourceType":"ValueSet","status":"active",
            "compose":{"include":[{"valueSet":[child]}]}}},
        {"name":"system","valueUri":SCT},
        {"name":"systemVersion","valueString":EE_EDITION},
        {"name":"code","valueCode":"49436004"}
    ]});
    let view = catalog.view(vec![], &req);
    let answer = execute_release(Release::R5, &view, "ValueSet", "validate-code", &req).unwrap();
    for handle in handles {
        handle.abort();
    }
    assert_eq!(param(&answer, "result").unwrap()["valueBoolean"], true);
    assert_eq!(
        param(&answer, "display").unwrap()["valueString"],
        "Atrial fibrillation"
    );
    assert_eq!(*calls.ee_codes.lock().unwrap(), ["49436004"]);
}
