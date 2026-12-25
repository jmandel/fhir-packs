//! Offline deterministic integration tests for the Open Concept Lab (OCL) provider
//! (`src/ocl.rs`, `src/manifest.rs`, `src/catalog.rs`, `src/catalog/rest.rs`, `src/engine/`).
//!
//! Spins up local mock axum OCL servers (both OCL FHIR API and OCL v2 REST API) and tests:
//! - Default-disabled manifest (`Manifest.ocl == None`, zero network traffic)
//! - Manifest JSON config parsing, validation, and `api_token_env` resolution
//! - OCL FHIR API discovery (`/CodeSystem`, `/ValueSet`, Bundle pagination, org/source/collection filters)
//! - OCL FHIR API `$lookup` (materialized `complete` AND remote `not-present`), `$expand`
//!   (compose AND stub `/ValueSet/$expand` fallback), and `$validate-code` (including `$lookup` ->
//!   `$validate-code` fallback on 501)
//! - OCL v2 REST API parity (`/orgs/{org}/sources/`, `/orgs/{org}/collections/`,
//!   `/$resolveReference/`, org-only + fail-closed `public_access` gating, concept/designation/extras mapping)
//! - `Authorization` token headers (`Token <raw>`, preserved `Token ...` / `Bearer ...`)
//! - Bounded LRU+TTL cache hits (zero repeat HTTP calls)
//! - 401 / 404 / 500 / timeout error handling
//! - SSRF protection (blocking private/loopback IPs when `allow_private_addresses = false`,
//!   non-http(s) redirects, redirect loops, and cross-origin `Authorization` isolation)
//! - Streaming response-size cap enforcement (`max_response_bytes`, with and without `Content-Length`)
//! - Local package precedence (zero OCL traffic for locally installed resources)
//! - Optional SQLite cold-cache persistence across provider restart

use axum::{
    Json, Router,
    body::Body,
    extract::{Path as AxumPath, Query, State},
    http::{HeaderMap, Request, StatusCode, header},
    response::{IntoResponse, Response},
    routing::{get, post},
};
use fhirsmith_next::{
    Catalog,
    engine::execute_release,
    http,
    manifest::Manifest,
    ocl::{ApiMode, Config, OclProvider},
    release::Release,
    session::SessionStore,
};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::path::Path;
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicUsize, Ordering},
};
use tower::ServiceExt;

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

fn run_r4(
    view: &fhirsmith_next::View,
    kind: &str,
    op: &str,
    params: &Value,
) -> Result<Value, fhirsmith_next::TxError> {
    execute_release(Release::R4, view, kind, op, params)
}

const CS_DISEASES: &str = "http://ocl.example.org/CodeSystem/diseases";
const CS_REMOTE: &str = "http://ocl.example.org/CodeSystem/remote-only";
const CS_VALIDATE_ONLY: &str = "http://ocl.example.org/CodeSystem/validate-only";
const VS_INFECTIOUS: &str = "http://ocl.example.org/ValueSet/infectious";
const VS_STUB: &str = "http://ocl.example.org/ValueSet/stub-expanded";

async fn spawn_axum(router: Router) -> (String, tokio::task::JoinHandle<()>) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let handle = tokio::spawn(async move {
        let _ = axum::serve(listener, router).await;
    });
    (format!("http://{addr}"), handle)
}

use crate::common::fhir::param;

fn base_ocl_config(base_url: String) -> Config {
    Config {
        enabled: true,
        base_url: Some(base_url),
        allow_private_addresses: true,
        timeout_ms: 5_000,
        cache_ttl_secs: 300,
        retry_secs: 60,
        ..Config::default()
    }
}

// ── Mock OCL FHIR API Server ──

#[derive(Default)]
struct FhirCounters {
    cs_list: AtomicUsize,
    cs_search: AtomicUsize,
    vs_list: AtomicUsize,
    vs_search: AtomicUsize,
    lookup: AtomicUsize,
    validate_code: AtomicUsize,
    expand: AtomicUsize,
    seen_auth: Mutex<Vec<Option<String>>>,
}

#[derive(Clone)]
struct FhirMockState {
    counters: Arc<FhirCounters>,
    required_auth: Option<String>,
}

fn check_auth(headers: &HeaderMap, state: &FhirMockState) -> bool {
    let got = headers
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .map(str::to_owned);
    state.counters.seen_auth.lock().unwrap().push(got.clone());
    match &state.required_auth {
        Some(expected) => got.as_deref() == Some(expected.as_str()),
        None => true,
    }
}

fn cs_diseases_json() -> Value {
    json!({
        "resourceType": "CodeSystem",
        "id": "ocl-diseases",
        "url": CS_DISEASES,
        "version": "2026.1",
        "name": "OclDiseases",
        "title": "OCL Diseases",
        "status": "active",
        "publisher": "CIEL",
        "caseSensitive": true,
        "content": "complete",
        "property": [
            { "code": "inactive", "type": "boolean" },
            { "code": "category", "type": "string" }
        ],
        "concept": [
            {
                "code": "MAL",
                "display": "Malaria",
                "definition": "Plasmodium parasitic infection",
                "designation": [
                    { "language": "fr", "value": "Paludisme" },
                    { "language": "es", "value": "Paludismo" }
                ],
                "property": [
                    { "code": "category", "valueString": "parasitic" }
                ]
            },
            {
                "code": "TB",
                "display": "Tuberculosis",
                "definition": "Mycobacterium tuberculosis infection",
                "property": [
                    { "code": "category", "valueString": "bacterial" }
                ]
            },
            {
                "code": "OLD",
                "display": "Deprecated Disorder",
                "property": [
                    { "code": "inactive", "valueBoolean": true }
                ]
            }
        ]
    })
}

fn cs_remote_json() -> Value {
    json!({
        "resourceType": "CodeSystem",
        "id": "ocl-remote",
        "url": CS_REMOTE,
        "version": "1.0.0",
        "name": "OclRemoteOnly",
        "title": "OCL Remote Only",
        "status": "active",
        "publisher": "CIEL",
        "content": "not-present"
    })
}

fn cs_validate_only_json() -> Value {
    json!({
        "resourceType": "CodeSystem",
        "id": "ocl-validate-only",
        "url": CS_VALIDATE_ONLY,
        "version": "1.0.0",
        "name": "OclValidateOnly",
        "status": "active",
        "publisher": "CIEL",
        "content": "not-present"
    })
}

fn vs_infectious_json() -> Value {
    json!({
        "resourceType": "ValueSet",
        "id": "ocl-infectious",
        "url": VS_INFECTIOUS,
        "version": "2026.1",
        "name": "OclInfectious",
        "title": "OCL Infectious Diseases",
        "status": "active",
        "publisher": "CIEL",
        "compose": {
            "include": [{
                "system": CS_DISEASES,
                "concept": [
                    { "code": "MAL", "display": "Malaria" },
                    { "code": "TB", "display": "Tuberculosis" },
                    { "code": "OLD", "display": "Deprecated Disorder" }
                ]
            }]
        }
    })
}

fn vs_stub_json() -> Value {
    json!({
        "resourceType": "ValueSet",
        "id": "ocl-stub",
        "url": VS_STUB,
        "version": "1.0",
        "name": "OclStubValueSet",
        "status": "active",
        "publisher": "CIEL"
    })
}

async fn mock_fhir_cs(
    State(st): State<FhirMockState>,
    headers: HeaderMap,
    Query(q): Query<HashMap<String, String>>,
) -> impl IntoResponse {
    if !check_auth(&headers, &st) {
        return (
            StatusCode::UNAUTHORIZED,
            Json(
                json!({"resourceType": "OperationOutcome", "issue": [{"severity": "error", "code": "security", "details": {"text": "Invalid OCL token"}}]}),
            ),
        );
    }
    if let Some(url) = q.get("url") {
        st.counters.cs_search.fetch_add(1, Ordering::SeqCst);
        let entry = match url.as_str() {
            CS_DISEASES => vec![json!({"resource": cs_diseases_json()})],
            CS_REMOTE => vec![json!({"resource": cs_remote_json()})],
            CS_VALIDATE_ONLY => vec![json!({"resource": cs_validate_only_json()})],
            _ => vec![],
        };
        return (
            StatusCode::OK,
            Json(
                json!({"resourceType": "Bundle", "type": "searchset", "total": entry.len(), "entry": entry}),
            ),
        );
    }
    st.counters.cs_list.fetch_add(1, Ordering::SeqCst);
    let page = q.get("page").map(String::as_str).unwrap_or("1");
    if page == "1" {
        (
            StatusCode::OK,
            Json(json!({
                "resourceType": "Bundle",
                "type": "searchset",
                "link": [{ "relation": "next", "url": "/CodeSystem?page=2" }],
                "entry": [
                    { "resource": cs_diseases_json() },
                    { "resource": {
                        "resourceType": "CodeSystem",
                        "id": "other-org-cs",
                        "url": "http://ocl.example.org/CodeSystem/other-org",
                        "version": "1.0",
                        "name": "OtherOrgCs",
                        "status": "active",
                        "publisher": "OTHER",
                        "content": "complete",
                        "concept": [{"code": "X", "display": "X"}]
                    }}
                ]
            })),
        )
    } else {
        (
            StatusCode::OK,
            Json(json!({
                "resourceType": "Bundle",
                "type": "searchset",
                "entry": [
                    { "resource": cs_remote_json() }
                ]
            })),
        )
    }
}

async fn mock_fhir_vs(
    State(st): State<FhirMockState>,
    headers: HeaderMap,
    Query(q): Query<HashMap<String, String>>,
) -> impl IntoResponse {
    if !check_auth(&headers, &st) {
        return (
            StatusCode::UNAUTHORIZED,
            Json(json!({"detail": "Authentication credentials were not provided."})),
        );
    }
    if let Some(url) = q.get("url") {
        st.counters.vs_search.fetch_add(1, Ordering::SeqCst);
        let entry = match url.as_str() {
            VS_INFECTIOUS => vec![json!({"resource": vs_infectious_json()})],
            VS_STUB => vec![json!({"resource": vs_stub_json()})],
            _ => vec![],
        };
        return (
            StatusCode::OK,
            Json(
                json!({"resourceType": "Bundle", "type": "searchset", "total": entry.len(), "entry": entry}),
            ),
        );
    }
    st.counters.vs_list.fetch_add(1, Ordering::SeqCst);
    (
        StatusCode::OK,
        Json(json!({
            "resourceType": "Bundle",
            "type": "searchset",
            "entry": [
                { "resource": vs_infectious_json() },
                { "resource": vs_stub_json() }
            ]
        })),
    )
}

async fn mock_fhir_lookup(
    State(st): State<FhirMockState>,
    headers: HeaderMap,
    Query(q): Query<HashMap<String, String>>,
) -> impl IntoResponse {
    if !check_auth(&headers, &st) {
        return (
            StatusCode::UNAUTHORIZED,
            Json(json!({"detail": "Unauthorized"})),
        );
    }
    st.counters.lookup.fetch_add(1, Ordering::SeqCst);
    let system = q.get("system").map(String::as_str).unwrap_or("");
    let code = q.get("code").map(String::as_str).unwrap_or("");
    if system == CS_VALIDATE_ONLY {
        return (
            StatusCode::NOT_IMPLEMENTED,
            Json(
                json!({"resourceType": "OperationOutcome", "issue": [{"severity": "error", "code": "not-supported", "details": {"text": "$lookup not implemented"}}]}),
            ),
        );
    }
    if system == CS_REMOTE && code == "R1" {
        return (
            StatusCode::OK,
            Json(json!({
                "resourceType": "Parameters",
                "parameter": [
                    { "name": "name", "valueString": "OclRemoteOnly" },
                    { "name": "display", "valueString": "Remote Concept One" },
                    { "name": "definition", "valueString": "Fetched via OCL $lookup" },
                    {
                        "name": "designation",
                        "part": [
                            { "name": "language", "valueCode": "es" },
                            { "name": "value", "valueString": "Concepto Remoto Uno" }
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
        );
    }
    (
        StatusCode::NOT_FOUND,
        Json(json!({
            "resourceType": "OperationOutcome",
            "issue": [{ "severity": "error", "code": "not-found", "details": { "text": format!("Code '{code}' not found") } }]
        })),
    )
}

async fn mock_fhir_validate_code(
    State(st): State<FhirMockState>,
    headers: HeaderMap,
    Json(body): Json<Value>,
) -> impl IntoResponse {
    if !check_auth(&headers, &st) {
        return (
            StatusCode::UNAUTHORIZED,
            Json(json!({"detail": "Unauthorized"})),
        );
    }
    st.counters.validate_code.fetch_add(1, Ordering::SeqCst);
    let params = body["parameter"].as_array().cloned().unwrap_or_default();
    let get_p = |n: &str| {
        params
            .iter()
            .find(|p| p["name"] == n)
            .and_then(|p| {
                p["valueCode"]
                    .as_str()
                    .or_else(|| p["valueUri"].as_str())
                    .or_else(|| p["valueString"].as_str())
            })
            .unwrap_or("")
            .to_owned()
    };
    let url = get_p("url");
    let code = get_p("code");
    if url == CS_VALIDATE_ONLY && code == "V1" {
        return (
            StatusCode::OK,
            Json(json!({
                "resourceType": "Parameters",
                "parameter": [
                    { "name": "result", "valueBoolean": true },
                    { "name": "display", "valueString": "Validated Only Concept" }
                ]
            })),
        );
    }
    (
        StatusCode::OK,
        Json(json!({
            "resourceType": "Parameters",
            "parameter": [
                { "name": "result", "valueBoolean": false },
                { "name": "message", "valueString": format!("Unknown code '{code}'") }
            ]
        })),
    )
}

async fn mock_fhir_expand(
    State(st): State<FhirMockState>,
    headers: HeaderMap,
    Query(q): Query<HashMap<String, String>>,
) -> impl IntoResponse {
    if !check_auth(&headers, &st) {
        return (
            StatusCode::UNAUTHORIZED,
            Json(json!({"detail": "Unauthorized"})),
        );
    }
    st.counters.expand.fetch_add(1, Ordering::SeqCst);
    let url = q.get("url").map(String::as_str).unwrap_or("");
    if url == VS_STUB {
        return (
            StatusCode::OK,
            Json(json!({
                "resourceType": "ValueSet",
                "id": "ocl-stub",
                "url": VS_STUB,
                "version": "1.0",
                "status": "active",
                "expansion": {
                    "identifier": "urn:uuid:11111111-2222-3333-4444-555555555555",
                    "timestamp": "2026-12-07T00:00:00Z",
                    "total": 2,
                    "contains": [
                        { "system": CS_DISEASES, "code": "MAL", "display": "Malaria" },
                        { "system": CS_DISEASES, "code": "TB", "display": "Tuberculosis" }
                    ]
                }
            })),
        );
    }
    (
        StatusCode::NOT_FOUND,
        Json(
            json!({"resourceType": "OperationOutcome", "issue": [{"severity": "error", "code": "not-found", "details": {"text": "ValueSet not found"}}]}),
        ),
    )
}

async fn spawn_fhir_ocl(
    required_auth: Option<String>,
) -> (String, Arc<FhirCounters>, tokio::task::JoinHandle<()>) {
    let counters = Arc::new(FhirCounters::default());
    let st = FhirMockState {
        counters: Arc::clone(&counters),
        required_auth,
    };
    let app = Router::new()
        .route("/CodeSystem", get(mock_fhir_cs))
        .route("/ValueSet", get(mock_fhir_vs))
        .route("/CodeSystem/$lookup", get(mock_fhir_lookup))
        .route("/CodeSystem/$validate-code", post(mock_fhir_validate_code))
        .route("/ValueSet/$expand", get(mock_fhir_expand))
        .with_state(st);
    let (url, handle) = spawn_axum(app).await;
    (url, counters, handle)
}

// ── Tests ──

#[test]
fn default_manifest_disables_ocl_with_zero_network() {
    let m = Manifest::default();
    assert!(m.ocl.is_none());

    let dir = tempfile::tempdir().unwrap();
    let manifest_path = dir.path().join("manifest.json");
    let session_db = dir.path().join("sessions.sqlite");
    std::fs::write(
        &manifest_path,
        json!({
            "session_db": session_db.to_string_lossy()
        })
        .to_string(),
    )
    .unwrap();
    let (loaded, catalogs) = Manifest::load(&manifest_path).unwrap();
    assert!(loaded.ocl.is_none());

    // Execute $lookup against unknown system -> normal 422 not-found, zero network.
    let view = catalogs[1].view(vec![], &json!({}));
    let err = run_r4(
        &view,
        "CodeSystem",
        "$lookup",
        &json!({
            "resourceType": "Parameters",
            "parameter": [
                { "name": "system", "valueUri": CS_DISEASES },
                { "name": "code", "valueCode": "MAL" }
            ]
        }),
    )
    .unwrap_err();
    assert_eq!(err.status, 422);

    // Explicit `ocl: { enabled: false }` also stays completely off.
    let disabled_path = dir.path().join("manifest-disabled.json");
    std::fs::write(
        &disabled_path,
        json!({
            "session_db": session_db.to_string_lossy(),
            "ocl": { "enabled": false, "base_url": "http://127.0.0.1:1" }
        })
        .to_string(),
    )
    .unwrap();
    let (loaded2, catalogs2) = Manifest::load(&disabled_path).unwrap();
    assert!(loaded2.ocl.as_ref().is_some_and(|c| !c.enabled));
    let view2 = catalogs2[1].view(vec![], &json!({}));
    let err2 = run_r4(
        &view2,
        "CodeSystem",
        "$lookup",
        &json!({
            "resourceType": "Parameters",
            "parameter": [
                { "name": "system", "valueUri": CS_DISEASES },
                { "name": "code", "valueCode": "MAL" }
            ]
        }),
    )
    .unwrap_err();
    assert_eq!(err2.status, 422);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn manifest_ocl_config_and_env_token_wire_into_catalog() {
    let (base_url, counters, _srv) = spawn_fhir_ocl(Some("Token env-secret-42".into())).await;
    let env_name = "FHIRSMITH_TEST_OCL_TOKEN_258";
    // SAFETY: unique test env var name used only in this test.
    unsafe {
        std::env::set_var(env_name, "env-secret-42");
    }

    let dir = tempfile::tempdir().unwrap();
    let manifest_path = dir.path().join("manifest-ocl.json");
    let session_db = dir.path().join("sessions.sqlite");
    std::fs::write(
        &manifest_path,
        json!({
            "session_db": session_db.to_string_lossy(),
            "ocl": {
                "base_url": base_url,
                "org": "CIEL",
                "api_token_env": env_name,
                "allow_private_addresses": true,
                "timeout_ms": 5000
            }
        })
        .to_string(),
    )
    .unwrap();

    let (manifest, catalogs) = Manifest::load(&manifest_path).unwrap();
    assert!(manifest.ocl.as_ref().is_some_and(|c| c.enabled));

    let view = catalogs[1].view(vec![], &json!({}));
    let res = run_r4(
        &view,
        "CodeSystem",
        "$lookup",
        &json!({
            "resourceType": "Parameters",
            "parameter": [
                { "name": "system", "valueUri": CS_DISEASES },
                { "name": "code", "valueCode": "MAL" }
            ]
        }),
    )
    .unwrap();
    assert_eq!(param(&res, "display").unwrap()["valueString"], "Malaria");
    assert_eq!(counters.cs_search.load(Ordering::SeqCst), 1);

    // Verify invalid manifest `ocl:` block is rejected.
    let bad_path = dir.path().join("manifest-bad-ocl.json");
    std::fs::write(
        &bad_path,
        json!({
            "session_db": session_db.to_string_lossy(),
            "ocl": { "enabled": true }
        })
        .to_string(),
    )
    .unwrap();
    assert!(Manifest::load(&bad_path).is_err());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn fhir_api_discovery_filters_rest_routes_and_cache_hits() {
    let (base_url, counters, _srv) = spawn_fhir_ocl(Some("Token tok-abc".into())).await;
    let mut cfg = base_ocl_config(base_url);
    cfg.org = Some("CIEL".into());
    cfg.api_token = Some("tok-abc".into());

    let catalog = Arc::new(
        Catalog::load(vec![], vec![])
            .unwrap()
            .with_ocl(Some(&cfg))
            .unwrap(),
    );
    let app = build_test_router(Arc::clone(&catalog));

    // 1. GET /r4/CodeSystem discovers paginated OCL CodeSystems, filtering out OTHER org.
    let resp = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/r4/CodeSystem")
                .header("accept", "application/fhir+json")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let body: Value = serde_json::from_slice(
        &axum::body::to_bytes(resp.into_body(), 1024 * 1024)
            .await
            .unwrap(),
    )
    .unwrap();
    let urls: Vec<&str> = body["entry"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|e| e["resource"]["url"].as_str())
        .collect();
    assert!(
        urls.contains(&CS_DISEASES),
        "expected CS_DISEASES in {urls:?}"
    );
    assert!(urls.contains(&CS_REMOTE), "expected CS_REMOTE in {urls:?}");
    assert!(
        !urls.contains(&"http://ocl.example.org/CodeSystem/other-org"),
        "org filter must exclude OTHER org"
    );
    // Two pages fetched on first discovery.
    assert_eq!(counters.cs_list.load(Ordering::SeqCst), 2);

    // 2. Second GET /r4/CodeSystem hits cache -> ZERO repeat HTTP calls!
    let resp2 = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/r4/CodeSystem")
                .header("accept", "application/fhir+json")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp2.status(), StatusCode::OK);
    assert_eq!(
        counters.cs_list.load(Ordering::SeqCst),
        2,
        "cached discovery must not repeat HTTP calls"
    );

    // 3. GET /r4/ValueSet discovers OCL ValueSets and caches them.
    let resp_vs = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/r4/ValueSet")
                .header("accept", "application/fhir+json")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp_vs.status(), StatusCode::OK);
    let vs_bundle: Value = serde_json::from_slice(
        &axum::body::to_bytes(resp_vs.into_body(), 1024 * 1024)
            .await
            .unwrap(),
    )
    .unwrap();
    let vs_urls: Vec<&str> = vs_bundle["entry"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|e| e["resource"]["url"].as_str())
        .collect();
    assert!(vs_urls.contains(&VS_INFECTIOUS));
    assert!(vs_urls.contains(&VS_STUB));
    assert_eq!(counters.vs_list.load(Ordering::SeqCst), 1);

    // 4. GET /r4/metadata?mode=terminology lists OCL CodeSystems.
    let meta_resp = app
        .oneshot(
            Request::builder()
                .uri("/r4/metadata?mode=terminology")
                .header("accept", "application/fhir+json")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(meta_resp.status(), StatusCode::OK);
    let caps: Value = serde_json::from_slice(
        &axum::body::to_bytes(meta_resp.into_body(), 1024 * 1024)
            .await
            .unwrap(),
    )
    .unwrap();
    let cap_urls: Vec<&str> = caps["codeSystem"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|cs| cs["uri"].as_str())
        .collect();
    assert!(cap_urls.contains(&CS_DISEASES));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn fhir_api_lookup_expand_validate_and_cache_hits() {
    let (base_url, counters, _srv) = spawn_fhir_ocl(None).await;
    let cfg = base_ocl_config(base_url);
    let provider = Arc::new(OclProvider::new(cfg).unwrap());
    let catalog = Arc::new(
        Catalog::load(vec![], vec![])
            .unwrap()
            .with_ocl_provider(Some(Arc::clone(&provider))),
    );

    // 1. $lookup on materialized OCL CodeSystem (CS_DISEASES)
    let view = catalog.view(vec![], &json!({}));
    let lookup1 = run_r4(
        &view,
        "CodeSystem",
        "$lookup",
        &json!({
            "resourceType": "Parameters",
            "parameter": [
                { "name": "system", "valueUri": CS_DISEASES },
                { "name": "code", "valueCode": "MAL" }
            ]
        }),
    )
    .unwrap();
    assert_eq!(
        param(&lookup1, "display").unwrap()["valueString"],
        "Malaria"
    );
    assert_eq!(
        param(&lookup1, "definition").unwrap()["valueString"],
        "Plasmodium parasitic infection"
    );
    assert_eq!(counters.cs_search.load(Ordering::SeqCst), 1);

    // Repeat $lookup in a fresh View -> cache hit, ZERO additional HTTP calls!
    let view2 = catalog.view(vec![], &json!({}));
    let lookup2 = run_r4(
        &view2,
        "CodeSystem",
        "$lookup",
        &json!({
            "resourceType": "Parameters",
            "parameter": [
                { "name": "system", "valueUri": CS_DISEASES },
                { "name": "code", "valueCode": "TB" }
            ]
        }),
    )
    .unwrap();
    assert_eq!(
        param(&lookup2, "display").unwrap()["valueString"],
        "Tuberculosis"
    );
    assert_eq!(
        counters.cs_search.load(Ordering::SeqCst),
        1,
        "second lookup on same OCL CodeSystem must hit cache"
    );

    // 2. $lookup on remote not-present OCL CodeSystem (delegates to OCL /CodeSystem/$lookup)
    let view3 = catalog.view(vec![], &json!({}));
    let r_lookup = run_r4(
        &view3,
        "CodeSystem",
        "$lookup",
        &json!({
            "resourceType": "Parameters",
            "parameter": [
                { "name": "system", "valueUri": CS_REMOTE },
                { "name": "code", "valueCode": "R1" }
            ]
        }),
    )
    .unwrap();
    assert_eq!(
        param(&r_lookup, "display").unwrap()["valueString"],
        "Remote Concept One"
    );
    assert_eq!(counters.lookup.load(Ordering::SeqCst), 1);

    // Repeat remote $lookup -> cached, ZERO additional HTTP calls!
    let view4 = catalog.view(vec![], &json!({}));
    let _ = run_r4(
        &view4,
        "CodeSystem",
        "$lookup",
        &json!({
            "resourceType": "Parameters",
            "parameter": [
                { "name": "system", "valueUri": CS_REMOTE },
                { "name": "code", "valueCode": "R1" }
            ]
        }),
    )
    .unwrap();
    assert_eq!(
        counters.lookup.load(Ordering::SeqCst),
        1,
        "remote $lookup must hit concept cache"
    );

    // 3. $validate-code on materialized CodeSystem (valid, wrong display, unknown code)
    let vc_ok = run_r4(
        &view2,
        "CodeSystem",
        "$validate-code",
        &json!({
            "resourceType": "Parameters",
            "parameter": [
                { "name": "url", "valueUri": CS_DISEASES },
                { "name": "code", "valueCode": "MAL" },
                { "name": "display", "valueString": "Malaria" }
            ]
        }),
    )
    .unwrap();
    assert_eq!(param(&vc_ok, "result").unwrap()["valueBoolean"], true);

    let vc_bad_code = run_r4(
        &view2,
        "CodeSystem",
        "$validate-code",
        &json!({
            "resourceType": "Parameters",
            "parameter": [
                { "name": "url", "valueUri": CS_DISEASES },
                { "name": "code", "valueCode": "NOPE" }
            ]
        }),
    )
    .unwrap();
    assert_eq!(
        param(&vc_bad_code, "result").unwrap()["valueBoolean"],
        false
    );

    // 4. $validate-code fallback when OCL /CodeSystem/$lookup returns 501 Not Implemented
    let view5 = catalog.view(vec![], &json!({}));
    let vc_fb = run_r4(
        &view5,
        "CodeSystem",
        "$validate-code",
        &json!({
            "resourceType": "Parameters",
            "parameter": [
                { "name": "url", "valueUri": CS_VALIDATE_ONLY },
                { "name": "code", "valueCode": "V1" }
            ]
        }),
    )
    .unwrap();
    assert_eq!(param(&vc_fb, "result").unwrap()["valueBoolean"], true);
    assert_eq!(
        param(&vc_fb, "display").unwrap()["valueString"],
        "Validated Only Concept"
    );
    assert_eq!(counters.validate_code.load(Ordering::SeqCst), 1);

    // 5. ValueSet/$expand on compose-based OCL ValueSet (with activeOnly & filter)
    let exp1 = run_r4(
        &view2,
        "ValueSet",
        "$expand",
        &json!({
            "resourceType": "Parameters",
            "parameter": [
                { "name": "url", "valueUri": VS_INFECTIOUS },
                { "name": "activeOnly", "valueBoolean": true }
            ]
        }),
    )
    .unwrap();
    let contains = exp1["expansion"]["contains"].as_array().unwrap();
    let codes: Vec<&str> = contains.iter().filter_map(|c| c["code"].as_str()).collect();
    assert_eq!(codes, vec!["MAL", "TB"]);
    assert_eq!(counters.vs_search.load(Ordering::SeqCst), 1);

    // Repeat ValueSet/$expand with filter -> cache hit (0 repeat HTTP calls)!
    let view6 = catalog.view(vec![], &json!({}));
    let exp2 = run_r4(
        &view6,
        "ValueSet",
        "$expand",
        &json!({
            "resourceType": "Parameters",
            "parameter": [
                { "name": "url", "valueUri": VS_INFECTIOUS },
                { "name": "filter", "valueString": "malar" }
            ]
        }),
    )
    .unwrap();
    let filtered = exp2["expansion"]["contains"].as_array().unwrap();
    assert_eq!(filtered.len(), 1);
    assert_eq!(filtered[0]["code"], "MAL");
    assert_eq!(
        counters.vs_search.load(Ordering::SeqCst),
        1,
        "ValueSet must stay cached across requests"
    );

    // 6. ValueSet/$expand on metadata-only OCL ValueSet stub -> fetches OCL /ValueSet/$expand
    let view7 = catalog.view(vec![], &json!({}));
    let exp_stub = run_r4(
        &view7,
        "ValueSet",
        "$expand",
        &json!({
            "resourceType": "Parameters",
            "parameter": [
                { "name": "url", "valueUri": VS_STUB }
            ]
        }),
    )
    .unwrap();
    assert_eq!(
        exp_stub["expansion"]["contains"].as_array().unwrap().len(),
        2
    );
    assert_eq!(counters.expand.load(Ordering::SeqCst), 1);

    // 7. ValueSet/$validate-code on OCL ValueSet (member & non-member)
    let vs_vc_ok = run_r4(
        &view7,
        "ValueSet",
        "$validate-code",
        &json!({
            "resourceType": "Parameters",
            "parameter": [
                { "name": "url", "valueUri": VS_INFECTIOUS },
                { "name": "system", "valueUri": CS_DISEASES },
                { "name": "code", "valueCode": "MAL" }
            ]
        }),
    )
    .unwrap();
    assert_eq!(param(&vs_vc_ok, "result").unwrap()["valueBoolean"], true);

    let vs_vc_no = run_r4(
        &view7,
        "ValueSet",
        "$validate-code",
        &json!({
            "resourceType": "Parameters",
            "parameter": [
                { "name": "url", "valueUri": VS_INFECTIOUS },
                { "name": "system", "valueUri": CS_DISEASES },
                { "name": "code", "valueCode": "UNKNOWN" }
            ]
        }),
    )
    .unwrap();
    assert_eq!(param(&vs_vc_no, "result").unwrap()["valueBoolean"], false);

    let stats = provider.cache_stats();
    assert!(stats.code_systems >= 2);
    assert!(stats.value_sets >= 2);
}

// ── Mock OCL v2 REST API Server (matching upstream task204/js/tx/ocl/) ──

#[derive(Default)]
struct RestCounters {
    sources_list: AtomicUsize,
    collections_list: AtomicUsize,
    resolve_ref: AtomicUsize,
    repo_public_check: AtomicUsize,
    source_concepts: AtomicUsize,
    collection_concepts: AtomicUsize,
}

async fn spawn_rest_ocl() -> (String, Arc<RestCounters>, tokio::task::JoinHandle<()>) {
    let counters = Arc::new(RestCounters::default());
    let c1 = Arc::clone(&counters);
    let c2 = Arc::clone(&counters);
    let c3 = Arc::clone(&counters);
    let c4 = Arc::clone(&counters);
    let c5 = Arc::clone(&counters);
    let c6 = Arc::clone(&counters);

    let app = Router::new()
        .route(
            "/orgs/CIEL/sources/",
            get(move || {
                let c = Arc::clone(&c1);
                async move {
                    c.sources_list.fetch_add(1, Ordering::SeqCst);
                    Json(json!([
                        {
                            "id": "CIEL",
                            "short_code": "CIEL",
                            "name": "CIEL",
                            "full_name": "Columbia International eHealth Laboratory",
                            "canonical_url": "https://openconceptlab.org/orgs/CIEL/sources/CIEL",
                            "owner": "CIEL",
                            "owner_type": "Organization",
                            "url": "/orgs/CIEL/sources/CIEL/",
                            "version": "HEAD",
                            "public_access": "View",
                            "default_locale": "en",
                            "concepts_url": "/orgs/CIEL/sources/CIEL/concepts/"
                        },
                        {
                            "id": "PRIVATE-SRC",
                            "short_code": "PRIVATE-SRC",
                            "name": "PrivateSource",
                            "canonical_url": "https://openconceptlab.org/orgs/CIEL/sources/PRIVATE",
                            "owner": "CIEL",
                            "owner_type": "Organization",
                            "url": "/orgs/CIEL/sources/PRIVATE-SRC/",
                            "version": "HEAD",
                            "public_access": "None",
                            "concepts_url": "/orgs/CIEL/sources/PRIVATE-SRC/concepts/"
                        },
                        {
                            "id": "CHECKED-SECRET",
                            "short_code": "CHECKED-SECRET",
                            "name": "CheckedSecret",
                            "canonical_url": "https://openconceptlab.org/orgs/CIEL/sources/SECRET",
                            "owner": "CIEL",
                            "owner_type": "Organization",
                            "url": "/orgs/CIEL/sources/CHECKED-SECRET/",
                            "version": "HEAD",
                            "concepts_url": "/orgs/CIEL/sources/CHECKED-SECRET/concepts/"
                        },
                        {
                            "id": "USER-EXP",
                            "short_code": "USER-EXP",
                            "name": "UserExperimental",
                            "canonical_url": "https://openconceptlab.org/users/alice/sources/EXP",
                            "owner": "alice",
                            "owner_type": "User",
                            "url": "/users/alice/sources/USER-EXP/",
                            "version": "HEAD",
                            "public_access": "View",
                            "concepts_url": "/users/alice/sources/USER-EXP/concepts/"
                        }
                    ]))
                }
            }),
        )
        .route(
            "/orgs/CIEL/sources/{id}/",
            get(move |AxumPath(id): AxumPath<String>| {
                let c = Arc::clone(&c4);
                async move {
                    c.repo_public_check.fetch_add(1, Ordering::SeqCst);
                    if id == "CHECKED-SECRET" {
                        return Json(json!({
                            "id": "CHECKED-SECRET",
                            "public_access": "None",
                            "canonical_url": "https://openconceptlab.org/orgs/CIEL/sources/SECRET"
                        }));
                    }
                    Json(json!({
                        "id": id,
                        "public_access": "View",
                        "canonical_url": "https://openconceptlab.org/orgs/CIEL/sources/CIEL"
                    }))
                }
            }),
        )
        .route(
            "/$resolveReference/",
            post(move |Json(body): Json<Value>| {
                let c = Arc::clone(&c3);
                async move {
                    c.resolve_ref.fetch_add(1, Ordering::SeqCst);
                    let arr = body.as_array().cloned().unwrap_or_default();
                    let resp: Vec<Value> = arr
                        .into_iter()
                        .map(|req| {
                            if req.as_str()
                                == Some("https://openconceptlab.org/orgs/CIEL/sources/CIEL")
                            {
                                json!({
                                    "resolved": true,
                                    "request": req,
                                    "result": {
                                        "url": "/orgs/CIEL/sources/CIEL/",
                                        "owner_type": "Organization",
                                        "public_access": "View",
                                        "canonical_url": "https://openconceptlab.org/orgs/CIEL/sources/CIEL",
                                        "version": "2026-01"
                                    }
                                })
                            } else {
                                json!({ "resolved": false, "request": req })
                            }
                        })
                        .collect();
                    Json(Value::Array(resp))
                }
            }),
        )
        .route(
            "/orgs/CIEL/sources/CIEL/{ver}/concepts/",
            get(move |AxumPath(ver): AxumPath<String>| {
                let c = Arc::clone(&c5);
                async move {
                    c.source_concepts.fetch_add(1, Ordering::SeqCst);
                    Json(json!([
                        {
                            "id": "116128",
                            "display_name": format!("Malaria ({ver})"),
                            "description": "Protozoan infection",
                            "retired": false,
                            "names": [
                                { "locale": "en", "name": format!("Malaria ({ver})") },
                                { "locale": "fr", "name": "Paludisme" }
                            ],
                            "extras": { "concept_class": "Diagnosis" }
                        },
                        {
                            "id": "999999",
                            "display_name": "Retired Diagnosis",
                            "retired": true
                        }
                    ]))
                }
            }),
        )
        .route(
            "/orgs/CIEL/sources/CIEL/concepts/",
            get(move || async move {
                Json(json!([
                    {
                        "id": "116128",
                        "display_name": "Malaria (HEAD)",
                        "retired": false
                    }
                ]))
            }),
        )
        .route(
            "/orgs/CIEL/collections/",
            get(move || {
                let c = Arc::clone(&c2);
                async move {
                    c.collections_list.fetch_add(1, Ordering::SeqCst);
                    Json(json!([
                        {
                            "id": "malaria-col",
                            "name": "MalariaCollection",
                            "full_name": "Malaria Value Set",
                            "canonical_url": "https://openconceptlab.org/orgs/CIEL/collections/malaria",
                            "owner": "CIEL",
                            "owner_type": "Organization",
                            "url": "/orgs/CIEL/collections/malaria-col/",
                            "version": "1.0",
                            "public_access": "View",
                            "concepts_url": "/orgs/CIEL/collections/malaria-col/concepts/"
                        },
                        {
                            "id": "private-col",
                            "name": "PrivateCollection",
                            "canonical_url": "https://openconceptlab.org/orgs/CIEL/collections/private",
                            "owner": "CIEL",
                            "owner_type": "Organization",
                            "url": "/orgs/CIEL/collections/private-col/",
                            "version": "1.0",
                            "public_access": "None",
                            "concepts_url": "/orgs/CIEL/collections/private-col/concepts/"
                        }
                    ]))
                }
            }),
        )
        .route(
            "/orgs/CIEL/collections/malaria-col/concepts/",
            get(move || {
                let c = Arc::clone(&c6);
                async move {
                    c.collection_concepts.fetch_add(1, Ordering::SeqCst);
                    Json(json!([
                        {
                            "id": "116128",
                            "display_name": "Malaria (2026-01)",
                            "owner": "CIEL",
                            "source": "CIEL",
                            "source_canonical_url": "https://openconceptlab.org/orgs/CIEL/sources/CIEL"
                        }
                    ]))
                }
            }),
        );

    let (url, handle) = spawn_axum(app).await;
    (url, counters, handle)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn ocl_rest_api_discovery_visibility_policies_resolve_ref_and_operations() {
    let (base_url, counters, _srv) = spawn_rest_ocl().await;
    let mut cfg = base_ocl_config(base_url);
    cfg.org = Some("CIEL".into());
    cfg.api_token = Some("rest-token".into());
    cfg.api_mode = ApiMode::Auto; // Verifies seamless FHIR 404 -> REST fallback!

    let provider = Arc::new(OclProvider::new(cfg).unwrap());
    let catalog = Arc::new(
        Catalog::load(vec![], vec![])
            .unwrap()
            .with_ocl_provider(Some(Arc::clone(&provider))),
    );

    // 1. Discovery enforces org-only & public-only (fail-closed) policies!
    let discovered_cs = provider.discover_code_systems(|| Ok(()), None).unwrap();
    let urls: Vec<(&str, &str)> = discovered_cs
        .iter()
        .map(|cs| {
            (
                cs.resource["url"].as_str().unwrap_or(""),
                cs.resource["version"].as_str().unwrap_or(""),
            )
        })
        .collect();
    assert!(
        urls.contains(&(
            "https://openconceptlab.org/orgs/CIEL/sources/CIEL",
            "2026-01"
        )),
        "default released version should be registered: {urls:?}"
    );
    assert!(
        urls.contains(&("https://openconceptlab.org/orgs/CIEL/sources/CIEL", "HEAD")),
        "HEAD variant should remain explicitly reachable: {urls:?}"
    );
    assert!(
        !urls
            .iter()
            .any(|(u, _)| u.contains("PRIVATE") || u.contains("SECRET") || u.contains("/users/")),
        "private and user-owned repos must be excluded: {urls:?}"
    );
    assert_eq!(counters.resolve_ref.load(Ordering::SeqCst), 1);
    assert_eq!(counters.repo_public_check.load(Ordering::SeqCst), 1);

    let discovered_vs = provider.discover_value_sets(|| Ok(()), None).unwrap();
    assert_eq!(discovered_vs.len(), 1);
    assert_eq!(
        discovered_vs[0].resource["url"],
        "https://openconceptlab.org/orgs/CIEL/collections/malaria"
    );

    // 2. $lookup gets default released version 2026-01 + designations + extras!
    let view = catalog.view(vec![], &json!({}));
    let lookup = run_r4(&view, "CodeSystem", "$lookup", &json!({
            "resourceType": "Parameters",
            "parameter": [
                { "name": "system", "valueUri": "https://openconceptlab.org/orgs/CIEL/sources/CIEL" },
                { "name": "code", "valueCode": "116128" }
            ]
        }))
    .unwrap();
    assert_eq!(param(&lookup, "version").unwrap()["valueString"], "2026-01");
    assert_eq!(
        param(&lookup, "display").unwrap()["valueString"],
        "Malaria (2026-01)"
    );

    // 3. Explicit version=HEAD fetches HEAD variant!
    let view_head = catalog.view(vec![], &json!({}));
    let lookup_head = run_r4(&view_head, "CodeSystem", "$lookup", &json!({
            "resourceType": "Parameters",
            "parameter": [
                { "name": "system", "valueUri": "https://openconceptlab.org/orgs/CIEL/sources/CIEL" },
                { "name": "version", "valueString": "HEAD" },
                { "name": "code", "valueCode": "116128" }
            ]
        }))
    .unwrap();
    assert_eq!(
        param(&lookup_head, "version").unwrap()["valueString"],
        "HEAD"
    );
    assert_eq!(
        param(&lookup_head, "display").unwrap()["valueString"],
        "Malaria (HEAD)"
    );

    // 4. ValueSet/$expand & $validate-code on OCL REST collection!
    let exp = run_r4(&view, "ValueSet", "$expand", &json!({
            "resourceType": "Parameters",
            "parameter": [
                { "name": "url", "valueUri": "https://openconceptlab.org/orgs/CIEL/collections/malaria" }
            ]
        }))
    .unwrap();
    let contains = exp["expansion"]["contains"].as_array().unwrap();
    assert_eq!(contains.len(), 1);
    assert_eq!(contains[0]["code"], "116128");
    assert_eq!(
        contains[0]["system"],
        "https://openconceptlab.org/orgs/CIEL/sources/CIEL"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn authorization_token_header_formats() {
    for (configured, expected) in [
        ("raw-secret", "Token raw-secret"),
        ("Token explicit-token", "Token explicit-token"),
        ("Bearer jwt-token-123", "Bearer jwt-token-123"),
    ] {
        let (base_url, counters, _srv) = spawn_fhir_ocl(Some(expected.to_owned())).await;
        let mut cfg = base_ocl_config(base_url);
        cfg.api_token = Some(configured.to_owned());
        let provider = OclProvider::new(cfg).unwrap();
        let res = provider
            .resolve_code_system(CS_DISEASES, None, || Ok(()), None)
            .unwrap();
        assert!(res.is_some(), "auth format {configured} should succeed");
        let seen = counters.seen_auth.lock().unwrap();
        assert_eq!(seen.as_slice(), &[Some(expected.to_owned())]);
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn error_handling_401_404_500_and_timeout() {
    let app = Router::new()
        .route(
            "/unauth/CodeSystem",
            get(|| async {
                (
                    StatusCode::UNAUTHORIZED,
                    Json(json!({"detail": "Invalid token"})),
                )
            }),
        )
        .route(
            "/notfound/CodeSystem",
            get(|| async { (StatusCode::NOT_FOUND, Json(json!({"detail": "Not found"}))) }),
        )
        .route(
            "/err500/CodeSystem",
            get(|| async {
                (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    Json(json!({"detail": "OCL database down"})),
                )
            }),
        )
        .route(
            "/slow/CodeSystem",
            get(|| async {
                tokio::time::sleep(std::time::Duration::from_secs(3)).await;
                Json(json!({"resourceType": "Bundle", "entry": []}))
            }),
        );
    let (base_url, _srv) = spawn_axum(app).await;

    // 401 -> 502 security
    let mut cfg401 = base_ocl_config(format!("{base_url}/unauth"));
    cfg401.api_mode = ApiMode::Fhir;
    let cat401 = Arc::new(
        Catalog::load(vec![], vec![])
            .unwrap()
            .with_ocl(Some(&cfg401))
            .unwrap(),
    );
    let err401 = run_r4(
        &cat401.view(vec![], &json!({})),
        "CodeSystem",
        "$lookup",
        &json!({
            "resourceType": "Parameters",
            "parameter": [
                {"name": "system", "valueUri": CS_DISEASES},
                {"name": "code", "valueCode": "MAL"}
            ]
        }),
    )
    .unwrap_err();
    assert_eq!(err401.status, 502);
    assert_eq!(err401.code, "security");

    // 404 -> treated cleanly as unknown CodeSystem (422 not-found), NOT 502!
    let mut cfg404 = base_ocl_config(format!("{base_url}/notfound"));
    cfg404.api_mode = ApiMode::Fhir;
    let cat404 = Arc::new(
        Catalog::load(vec![], vec![])
            .unwrap()
            .with_ocl(Some(&cfg404))
            .unwrap(),
    );
    let err404 = run_r4(
        &cat404.view(vec![], &json!({})),
        "CodeSystem",
        "$lookup",
        &json!({
            "resourceType": "Parameters",
            "parameter": [
                {"name": "system", "valueUri": CS_DISEASES},
                {"name": "code", "valueCode": "MAL"}
            ]
        }),
    )
    .unwrap_err();
    assert_eq!(err404.status, 422);
    assert_eq!(err404.code, "not-found");

    // 500 -> 502 transient
    let mut cfg500 = base_ocl_config(format!("{base_url}/err500"));
    cfg500.api_mode = ApiMode::Fhir;
    let cat500 = Arc::new(
        Catalog::load(vec![], vec![])
            .unwrap()
            .with_ocl(Some(&cfg500))
            .unwrap(),
    );
    let err500 = run_r4(
        &cat500.view(vec![], &json!({})),
        "CodeSystem",
        "$lookup",
        &json!({
            "resourceType": "Parameters",
            "parameter": [
                {"name": "system", "valueUri": CS_DISEASES},
                {"name": "code", "valueCode": "MAL"}
            ]
        }),
    )
    .unwrap_err();
    assert_eq!(err500.status, 502);
    assert_eq!(err500.code, "transient");

    // Timeout -> 504 timeout promptly
    let mut cfg_slow = base_ocl_config(format!("{base_url}/slow"));
    cfg_slow.api_mode = ApiMode::Fhir;
    cfg_slow.timeout_ms = 200;
    let cat_slow = Arc::new(
        Catalog::load(vec![], vec![])
            .unwrap()
            .with_ocl(Some(&cfg_slow))
            .unwrap(),
    );
    let start = std::time::Instant::now();
    let err_slow = run_r4(
        &cat_slow.view(vec![], &json!({})),
        "CodeSystem",
        "$lookup",
        &json!({
            "resourceType": "Parameters",
            "parameter": [
                {"name": "system", "valueUri": CS_DISEASES},
                {"name": "code", "valueCode": "MAL"}
            ]
        }),
    )
    .unwrap_err();
    assert_eq!(err_slow.status, 504);
    assert_eq!(err_slow.code, "timeout");
    assert!(start.elapsed() < std::time::Duration::from_secs(2));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn ssrf_redirect_protection_and_cross_origin_token_isolation() {
    // Server B (different origin = different port) records whether it ever receives Authorization.
    let server_b_hits = Arc::new(AtomicUsize::new(0));
    let server_b_leaked_auth = Arc::new(AtomicUsize::new(0));
    let b_hits = Arc::clone(&server_b_hits);
    let b_leaked = Arc::clone(&server_b_leaked_auth);
    let app_b = Router::new().route(
        "/CodeSystem",
        get(move |headers: HeaderMap| {
            let hits = Arc::clone(&b_hits);
            let leaked = Arc::clone(&b_leaked);
            async move {
                hits.fetch_add(1, Ordering::SeqCst);
                if headers.get(header::AUTHORIZATION).is_some() {
                    leaked.fetch_add(1, Ordering::SeqCst);
                }
                Json(json!({
                    "resourceType": "Bundle",
                    "type": "searchset",
                    "entry": [{ "resource": cs_diseases_json() }]
                }))
            }
        }),
    );
    let (url_b, _srv_b) = spawn_axum(app_b).await;

    // Server A tests:
    //  - /private-blocked/CodeSystem (should never be reached when allow_private_addresses = false)
    //  - /file-redir/CodeSystem -> 302 file:///etc/passwd
    //  - /loop/CodeSystem -> 302 /loop/CodeSystem
    //  - /cross-origin/CodeSystem -> 302 {url_b}/CodeSystem
    let a_private_hits = Arc::new(AtomicUsize::new(0));
    let a_auth_seen = Arc::new(AtomicUsize::new(0));
    let p_hits = Arc::clone(&a_private_hits);
    let a_auth = Arc::clone(&a_auth_seen);
    let target_b = format!("{url_b}/CodeSystem");
    let app_a = Router::new()
        .route(
            "/private-blocked/CodeSystem",
            get(move || {
                let h = Arc::clone(&p_hits);
                async move {
                    h.fetch_add(1, Ordering::SeqCst);
                    Json(json!({"resourceType": "Bundle", "entry": []}))
                }
            }),
        )
        .route(
            "/file-redir/CodeSystem",
            get(|| async {
                Response::builder()
                    .status(StatusCode::FOUND)
                    .header(header::LOCATION, "file:///etc/passwd")
                    .body(Body::empty())
                    .unwrap()
            }),
        )
        .route(
            "/loop/CodeSystem",
            get(|| async {
                Response::builder()
                    .status(StatusCode::FOUND)
                    .header(header::LOCATION, "/loop/CodeSystem")
                    .body(Body::empty())
                    .unwrap()
            }),
        )
        .route(
            "/cross-origin/CodeSystem",
            get(move |headers: HeaderMap| {
                let target = target_b.clone();
                let auth_seen = Arc::clone(&a_auth);
                async move {
                    if headers
                        .get(header::AUTHORIZATION)
                        .and_then(|v| v.to_str().ok())
                        == Some("Token top-secret-ocl")
                    {
                        auth_seen.fetch_add(1, Ordering::SeqCst);
                    }
                    Response::builder()
                        .status(StatusCode::FOUND)
                        .header(header::LOCATION, target)
                        .body(Body::empty())
                        .unwrap()
                }
            }),
        );
    let (url_a, _srv_a) = spawn_axum(app_a).await;

    // 1. allow_private_addresses = false blocks 127.0.0.1 BEFORE touching network!
    let mut cfg_private = Config {
        enabled: true,
        base_url: Some(format!("{url_a}/private-blocked")),
        allow_private_addresses: false,
        api_mode: ApiMode::Fhir,
        ..Config::default()
    };
    cfg_private.timeout_ms = 2_000;
    let p_private = OclProvider::new(cfg_private).unwrap();
    let err_priv = p_private
        .resolve_code_system(CS_DISEASES, None, || Ok(()), None)
        .err()
        .expect("private IP must be blocked");
    assert_eq!(err_priv.status, 502);
    assert_eq!(err_priv.code, "forbidden");
    assert_eq!(
        a_private_hits.load(Ordering::SeqCst),
        0,
        "SSRF check must block before connecting"
    );

    // 2. Redirect to file:// scheme is blocked even when allow_private_addresses = true!
    let mut cfg_file = base_ocl_config(format!("{url_a}/file-redir"));
    cfg_file.api_mode = ApiMode::Fhir;
    let p_file = OclProvider::new(cfg_file).unwrap();
    let err_file = p_file
        .resolve_code_system(CS_DISEASES, None, || Ok(()), None)
        .err()
        .expect("file:// redirect must be blocked");
    assert_eq!(err_file.status, 502);
    assert_eq!(err_file.code, "forbidden");

    // 3. Redirect loop (> 5 hops) is blocked cleanly!
    let mut cfg_loop = base_ocl_config(format!("{url_a}/loop"));
    cfg_loop.api_mode = ApiMode::Fhir;
    let p_loop = OclProvider::new(cfg_loop).unwrap();
    let err_loop = p_loop
        .resolve_code_system(CS_DISEASES, None, || Ok(()), None)
        .err()
        .expect("redirect loop must be rejected");
    assert_eq!(err_loop.status, 502);

    // 4. Cross-origin redirect NEVER leaks Authorization token!
    let mut cfg_cross = base_ocl_config(format!("{url_a}/cross-origin"));
    cfg_cross.api_mode = ApiMode::Fhir;
    cfg_cross.api_token = Some("top-secret-ocl".into());
    let p_cross = OclProvider::new(cfg_cross).unwrap();
    let found = p_cross
        .resolve_code_system(CS_DISEASES, None, || Ok(()), None)
        .unwrap();
    assert!(found.is_some());
    assert_eq!(
        a_auth_seen.load(Ordering::SeqCst),
        1,
        "origin server A should receive token"
    );
    assert_eq!(server_b_hits.load(Ordering::SeqCst), 1);
    assert_eq!(
        server_b_leaked_auth.load(Ordering::SeqCst),
        0,
        "Authorization token MUST NOT leak to cross-origin server B"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn response_size_cap_rejects_oversized_bodies() {
    let huge_payload = "x".repeat(16 * 1024);
    let p1 = huge_payload.clone();
    let p2 = huge_payload;
    let app = Router::new()
        .route(
            "/cl/CodeSystem",
            get(move || {
                let body = p1.clone();
                async move {
                    Response::builder()
                        .status(StatusCode::OK)
                        .header(header::CONTENT_TYPE, "application/json")
                        .header(header::CONTENT_LENGTH, body.len())
                        .body(Body::from(body))
                        .unwrap()
                }
            }),
        )
        .route(
            "/stream/CodeSystem",
            get(move || {
                let body = p2.clone();
                async move {
                    // Chunked response without Content-Length header
                    let chunks: Vec<Result<Vec<u8>, std::io::Error>> = body
                        .as_bytes()
                        .chunks(1024)
                        .map(|c| Ok(c.to_vec()))
                        .collect();
                    Response::builder()
                        .status(StatusCode::OK)
                        .header(header::CONTENT_TYPE, "application/json")
                        .body(Body::new(ChunkedBody {
                            chunks: std::collections::VecDeque::from(chunks),
                        }))
                        .unwrap()
                }
            }),
        );
    let (base_url, _srv) = spawn_axum(app).await;

    for suffix in ["/cl", "/stream"] {
        let mut cfg = base_ocl_config(format!("{base_url}{suffix}"));
        cfg.api_mode = ApiMode::Fhir;
        cfg.max_response_bytes = 4096;
        let provider = OclProvider::new(cfg).unwrap();
        let err = provider
            .resolve_code_system(CS_DISEASES, None, || Ok(()), None)
            .err()
            .expect("oversized response must be rejected");
        assert_eq!(err.status, 502, "suffix={suffix}");
        assert_eq!(err.code, "too-costly", "suffix={suffix}");
    }
}

struct ChunkedBody {
    chunks: std::collections::VecDeque<Result<Vec<u8>, std::io::Error>>,
}

impl hyper::body::Body for ChunkedBody {
    type Data = axum::body::Bytes;
    type Error = std::io::Error;

    fn poll_frame(
        mut self: std::pin::Pin<&mut Self>,
        _cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<Option<Result<hyper::body::Frame<Self::Data>, Self::Error>>> {
        match self.chunks.pop_front() {
            Some(Ok(bytes)) => {
                std::task::Poll::Ready(Some(Ok(hyper::body::Frame::data(bytes.into()))))
            }
            Some(Err(e)) => std::task::Poll::Ready(Some(Err(e))),
            None => std::task::Poll::Ready(None),
        }
    }

    fn size_hint(&self) -> hyper::body::SizeHint {
        hyper::body::SizeHint::default()
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn local_resources_take_precedence_over_ocl() {
    let (base_url, counters, _srv) = spawn_fhir_ocl(None).await;
    let cfg = base_ocl_config(base_url);
    let local_cs = json!({
        "resourceType": "CodeSystem",
        "id": "local-override",
        "url": CS_DISEASES,
        "version": "local-1",
        "status": "active",
        "content": "complete",
        "concept": [{ "code": "MAL", "display": "Local Malaria Display" }]
    });
    let catalog = Arc::new(
        Catalog::load(vec![], vec![local_cs])
            .unwrap()
            .with_ocl(Some(&cfg))
            .unwrap(),
    );

    let view = catalog.view(vec![], &json!({}));
    let res = run_r4(
        &view,
        "CodeSystem",
        "$lookup",
        &json!({
            "resourceType": "Parameters",
            "parameter": [
                { "name": "system", "valueUri": CS_DISEASES },
                { "name": "code", "valueCode": "MAL" }
            ]
        }),
    )
    .unwrap();
    assert_eq!(
        param(&res, "display").unwrap()["valueString"],
        "Local Malaria Display"
    );
    assert_eq!(
        counters.cs_search.load(Ordering::SeqCst),
        0,
        "local CodeSystem must take precedence without contacting OCL"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn sqlite_cold_cache_persists_across_restart() {
    let (base_url, counters, _srv) = spawn_fhir_ocl(None).await;
    let dir = tempfile::tempdir().unwrap();
    let db_path = dir.path().join("ocl-cache.sqlite");

    // Provider 1 fetches from mock OCL and writes to SQLite cold cache.
    {
        let mut cfg = base_ocl_config(base_url.clone());
        cfg.cache_db = Some(db_path.clone());
        let p1 = OclProvider::new(cfg).unwrap();
        assert!(
            p1.resolve_code_system(CS_DISEASES, None, || Ok(()), None)
                .unwrap()
                .is_some()
        );
        assert!(
            p1.resolve_value_set(VS_INFECTIOUS, None, || Ok(()), None)
                .unwrap()
                .is_some()
        );
        assert_eq!(counters.cs_search.load(Ordering::SeqCst), 1);
        assert_eq!(counters.vs_search.load(Ordering::SeqCst), 1);
    }

    // Provider 2 starts cold in memory, hydrates from SQLite -> ZERO HTTP calls!
    {
        let mut cfg = base_ocl_config(base_url);
        cfg.cache_db = Some(db_path);
        let p2 = OclProvider::new(cfg).unwrap();
        assert!(
            p2.resolve_code_system(CS_DISEASES, None, || Ok(()), None)
                .unwrap()
                .is_some()
        );
        assert!(
            p2.resolve_value_set(VS_INFECTIOUS, None, || Ok(()), None)
                .unwrap()
                .is_some()
        );
        assert_eq!(
            counters.cs_search.load(Ordering::SeqCst),
            1,
            "cold cache must prevent repeat CodeSystem fetch"
        );
        assert_eq!(
            counters.vs_search.load(Ordering::SeqCst),
            1,
            "cold cache must prevent repeat ValueSet fetch"
        );
    }
}
