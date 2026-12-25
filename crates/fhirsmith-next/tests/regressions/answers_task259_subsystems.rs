//! Offline deterministic regression tests for Task 259 Track 1:
//! - Remote / Virtual Ecosystem Providers (`src/ecosystem.rs`, `src/catalog.rs`, `src/engine/validate.rs`)
//! - Open Concept Lab (OCL) provider (`src/ocl.rs`)
//! - FHIR R6 nested `filter.filter`, `property-value-of`, and R6/R4/R3 conversions (`src/engine/compose.rs`, `src/release.rs`)

use crate::common::fhir::{expanded_codes, issues_slice as issues_of, param};
use axum::{
    Json, Router,
    extract::{Path as AxumPath, Query, State},
    http::{HeaderMap, StatusCode},
    response::IntoResponse,
    routing::{get, post},
};
use fhirsmith_next::{
    Catalog,
    ecosystem::{self, FORWARDED_HEADER},
    engine::execute_release,
    ocl::{ApiMode, Config as OclConfig, OclProvider},
    release::{self, Release},
    vcl,
};
use serde_json::{Value, json};
use std::collections::{BTreeSet, HashMap};
use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};

async fn spawn_axum(router: Router) -> (String, tokio::task::JoinHandle<()>) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let handle = tokio::spawn(async move {
        let _ = axum::serve(listener, router).await;
    });
    (format!("http://{addr}"), handle)
}

// ============================================================================
// 1. Ecosystem Differential Regressions (`src/ecosystem.rs`, `src/catalog.rs`, `src/engine/validate.rs`)
// ============================================================================

const ECO_CS_AUTH: &str = "http://remote.t259.example/cs/auth";
const ECO_CS_FILTER_ERR: &str = "http://remote.t259.example/cs/filter-err";
const ECO_CS_FB_405: &str = "http://remote.t259.example/cs/fb-405";
const ECO_CS_CAND: &str = "http://remote.t259.example/cs/cand";
const SCT: &str = "http://snomed.info/sct";

#[derive(Clone)]
struct EcoMock {
    base: String,
    missing_fwd: Arc<AtomicUsize>,
}

fn check_fwd(headers: &HeaderMap, counter: &AtomicUsize) {
    let ok = headers
        .get(FORWARDED_HEADER.to_ascii_lowercase())
        .and_then(|v| v.to_str().ok())
        == Some("true");
    if !ok {
        counter.fetch_add(1, Ordering::SeqCst);
    }
}

async fn eco_reg_resolve(
    State(st): State<EcoMock>,
    headers: HeaderMap,
    Query(q): Query<HashMap<String, String>>,
) -> impl IntoResponse {
    check_fwd(&headers, &st.missing_fwd);
    let url = q.get("url").map(String::as_str).unwrap_or("");
    let base_sys = url.split('|').next().unwrap_or(url);
    match base_sys {
        ECO_CS_AUTH | ECO_CS_FILTER_ERR | ECO_CS_FB_405 => Json(json!({
            "formatVersion": "1",
            "authoritative": [{
                "url": format!("{}/tx-main", st.base),
                "security": "open",
                "open": true
            }]
        })),
        ECO_CS_CAND => Json(json!({
            "formatVersion": "1",
            "candidates": [
                {
                    "url": format!("{}/tx-frag", st.base),
                    "security": "open",
                    "open": true,
                    "content": "fragment"
                },
                {
                    "url": format!("{}/tx-full", st.base),
                    "security": "open",
                    "open": true,
                    "content": "complete"
                }
            ]
        })),
        _ => Json(json!({ "formatVersion": "1" })),
    }
}

async fn eco_metadata(
    State(st): State<EcoMock>,
    AxumPath(srv): AxumPath<String>,
    headers: HeaderMap,
) -> impl IntoResponse {
    check_fwd(&headers, &st.missing_fwd);
    match srv.as_str() {
        "tx-main" => Json(json!({
            "resourceType": "TerminologyCapabilities",
            "codeSystem": [
                { "uri": ECO_CS_AUTH, "version": [{ "code": "1.0", "isDefault": true }] },
                { "uri": ECO_CS_FILTER_ERR, "version": [{ "code": "1.0", "isDefault": true }] },
                { "uri": ECO_CS_FB_405, "version": [{ "code": "1.0", "isDefault": true }] }
            ]
        })),
        "tx-frag" => Json(json!({
            "resourceType": "TerminologyCapabilities",
            "codeSystem": [
                { "uri": ECO_CS_CAND, "version": [{ "code": "frag-1", "isDefault": true }] }
            ]
        })),
        "tx-full" => Json(json!({
            "resourceType": "TerminologyCapabilities",
            "codeSystem": [
                { "uri": ECO_CS_CAND, "version": [{ "code": "full-1", "isDefault": true }] }
            ]
        })),
        _ => Json(json!({ "resourceType": "TerminologyCapabilities", "codeSystem": [] })),
    }
}

async fn eco_lookup(
    State(st): State<EcoMock>,
    AxumPath(srv): AxumPath<String>,
    headers: HeaderMap,
    Query(q): Query<HashMap<String, String>>,
) -> impl IntoResponse {
    check_fwd(&headers, &st.missing_fwd);
    let system = q.get("system").map(String::as_str).unwrap_or("");
    let code = q.get("code").map(String::as_str).unwrap_or("");
    if srv == "tx-full" {
        return (
            StatusCode::OK,
            Json(json!({
                "resourceType": "Parameters",
                "parameter": [{ "name": "display", "valueString": "From Full Server" }]
            })),
        );
    }
    if srv == "tx-frag" {
        return (
            StatusCode::OK,
            Json(json!({
                "resourceType": "Parameters",
                "parameter": [{ "name": "display", "valueString": "From Frag Server" }]
            })),
        );
    }
    if system == ECO_CS_FB_405 {
        return (
            StatusCode::METHOD_NOT_ALLOWED,
            Json(json!({ "error": "lookup disabled" })),
        );
    }
    if system == ECO_CS_FILTER_ERR && code == "F1" {
        return (
            StatusCode::OK,
            Json(json!({
                "resourceType": "Parameters",
                "parameter": [{ "name": "display", "valueString": "Filter Code" }]
            })),
        );
    }
    if system == ECO_CS_AUTH && code == "A1" {
        return (
            StatusCode::OK,
            Json(json!({
                "resourceType": "Parameters",
                "parameter": [
                    { "name": "display", "valueString": "Alpha One" },
                    {
                        "name": "designation",
                        "part": [
                            { "name": "language", "valueCode": "en" },
                            { "name": "use", "valueCoding": { "system": SCT, "code": "900000000000003001" } },
                            { "name": "value", "valueString": "Alpha FSN (thing)" }
                        ]
                    },
                    {
                        "name": "designation",
                        "part": [
                            { "name": "language", "valueCode": "en" },
                            { "name": "use", "valueCoding": { "system": SCT, "code": "900000000000013009" } },
                            { "name": "value", "valueString": "Alpha Synonym" }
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
            "issue": [{
                "severity": "error",
                "code": "not-found",
                "details": { "text": format!("Remote says code '{code}' absent") }
            }]
        })),
    )
}

async fn eco_cs_vc(
    State(st): State<EcoMock>,
    headers: HeaderMap,
    Json(body): Json<Value>,
) -> impl IntoResponse {
    check_fwd(&headers, &st.missing_fwd);
    let url = body["parameter"]
        .as_array()
        .and_then(|arr| arr.iter().find(|p| p["name"] == "url"))
        .and_then(|p| p["valueUri"].as_str())
        .unwrap_or("");
    if url == ECO_CS_FB_405 {
        return (
            StatusCode::OK,
            Json(json!({
                "resourceType": "Parameters",
                "parameter": [
                    { "name": "result", "valueBoolean": false },
                    { "name": "message", "valueString": "Fallback rejected code" }
                ]
            })),
        );
    }
    (StatusCode::INTERNAL_SERVER_ERROR, Json(json!({})))
}

async fn eco_vs_vc(
    State(st): State<EcoMock>,
    headers: HeaderMap,
    Json(body): Json<Value>,
) -> impl IntoResponse {
    check_fwd(&headers, &st.missing_fwd);
    let sys = body["parameter"]
        .as_array()
        .and_then(|arr| arr.iter().find(|p| p["name"] == "system"))
        .and_then(|p| p["valueUri"].as_str())
        .unwrap_or("");
    if sys == ECO_CS_FILTER_ERR {
        return (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({
                "resourceType": "OperationOutcome",
                "issue": [{
                    "severity": "error",
                    "code": "exception",
                    "details": { "text": "Remote filter engine failed" }
                }]
            })),
        );
    }
    (
        StatusCode::OK,
        Json(json!({
            "resourceType": "Parameters",
            "parameter": [{ "name": "result", "valueBoolean": true }]
        })),
    )
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn ecosystem_designations_filter_error_and_not_found_parity() {
    let missing_fwd = Arc::new(AtomicUsize::new(0));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let base = format!("http://{addr}");
    let st = EcoMock {
        base: base.clone(),
        missing_fwd: Arc::clone(&missing_fwd),
    };
    let app = Router::new()
        .route("/tx-reg/resolve", get(eco_reg_resolve))
        .route("/{srv}/metadata", get(eco_metadata))
        .route("/{srv}/CodeSystem/$lookup", get(eco_lookup))
        .route("/{srv}/CodeSystem/$validate-code", post(eco_cs_vc))
        .route("/{srv}/ValueSet/$validate-code", post(eco_vs_vc))
        .with_state(st);
    let handle = tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });

    let eco_cfg = ecosystem::Config {
        enabled: true,
        registry_url: format!("{base}/tx-reg"),
        allow_private_addresses: true,
        timeout_ms: 5_000,
        ..ecosystem::Config::default()
    };
    let cat = Arc::new(
        Catalog::load(vec![], vec![])
            .unwrap()
            .with_ecosystem(Some(&eco_cfg))
            .unwrap(),
    );

    // 1. Synonym accepted, FSN rejected, AND wrong display lists BOTH display + synonym (matching cs-virtual.js:228)
    let vs_auth = json!({
        "resourceType": "ValueSet",
        "url": "http://example.org/vs/eco-auth",
        "status": "active",
        "compose": { "include": [{ "system": ECO_CS_AUTH }] }
    });
    let run_vs_vc = |body: Value| {
        let view = cat.view(vec![], &body);
        execute_release(Release::R4, &view, "ValueSet", "validate-code", &body).unwrap()
    };

    let syn_ok = run_vs_vc(json!({
        "resourceType": "Parameters",
        "parameter": [
            { "name": "valueSet", "resource": vs_auth },
            { "name": "coding", "valueCoding": { "system": ECO_CS_AUTH, "code": "A1", "display": "Alpha Synonym" } }
        ]
    }));
    assert_eq!(param(&syn_ok, "result").unwrap()["valueBoolean"], true);

    let fsn_bad = run_vs_vc(json!({
        "resourceType": "Parameters",
        "parameter": [
            { "name": "valueSet", "resource": vs_auth },
            { "name": "coding", "valueCoding": { "system": ECO_CS_AUTH, "code": "A1", "display": "Alpha FSN (thing)" } }
        ]
    }));
    assert_eq!(param(&fsn_bad, "result").unwrap()["valueBoolean"], false);

    let wrong_disp = run_vs_vc(json!({
        "resourceType": "Parameters",
        "parameter": [
            { "name": "valueSet", "resource": vs_auth },
            { "name": "coding", "valueCoding": { "system": ECO_CS_AUTH, "code": "A1", "display": "Wrong" } }
        ]
    }));
    assert_eq!(param(&wrong_disp, "result").unwrap()["valueBoolean"], false);
    let msg = param(&wrong_disp, "message").unwrap()["valueString"]
        .as_str()
        .unwrap();
    assert!(
        msg.contains("one of 2 choices: 'Alpha One' (en) or 'Alpha Synonym' (en)"),
        "expected both primary display and synonym in choices, got: {msg}"
    );

    // 2. Remote filter 500 OO diagnostic MUST be surfaced in `message` even when `$lookup` found the code!
    let vs_flt = json!({
        "resourceType": "ValueSet",
        "url": "http://example.org/vs/eco-flt",
        "status": "active",
        "compose": {
            "include": [{
                "system": ECO_CS_FILTER_ERR,
                "filter": [{ "property": "prop", "op": "=", "value": "v" }]
            }]
        }
    });
    let flt_err = run_vs_vc(json!({
        "resourceType": "Parameters",
        "parameter": [
            { "name": "valueSet", "resource": vs_flt },
            { "name": "system", "valueUri": ECO_CS_FILTER_ERR },
            { "name": "code", "valueCode": "F1" }
        ]
    }));
    assert_eq!(param(&flt_err, "result").unwrap()["valueBoolean"], false);
    assert_eq!(
        param(&flt_err, "display").unwrap()["valueString"],
        "Filter Code"
    );
    let flt_msg = param(&flt_err, "message").unwrap()["valueString"]
        .as_str()
        .unwrap();
    assert!(
        flt_msg.contains("Unable to check 'F1' against the filter prop = v")
            && flt_msg.contains("Remote filter engine failed"),
        "expected remote filter diagnostic in message, got: {flt_msg}"
    );

    // 3. Remote NotFound message from $lookup 404 OO AND from $lookup 405 -> $validate-code false
    //    emitted as informational `code-invalid` issue (matching JS cs-virtual.js)
    let not_found_oo = run_vs_vc(json!({
        "resourceType": "Parameters",
        "parameter": [
            { "name": "valueSet", "resource": vs_auth },
            { "name": "system", "valueUri": ECO_CS_AUTH },
            { "name": "code", "valueCode": "NOPE" }
        ]
    }));
    assert_eq!(
        param(&not_found_oo, "result").unwrap()["valueBoolean"],
        false
    );
    assert!(
        issues_of(&not_found_oo).iter().any(|i| {
            i["severity"] == "information"
                && i["code"] == "code-invalid"
                && i["details"]["text"] == "Remote says code 'NOPE' absent"
        }),
        "expected informational remote not-found issue: {not_found_oo}"
    );

    let vs_fb = json!({
        "resourceType": "ValueSet",
        "url": "http://example.org/vs/eco-fb",
        "status": "active",
        "compose": { "include": [{ "system": ECO_CS_FB_405 }] }
    });
    let fb_false = run_vs_vc(json!({
        "resourceType": "Parameters",
        "parameter": [
            { "name": "valueSet", "resource": vs_fb },
            { "name": "system", "valueUri": ECO_CS_FB_405 },
            { "name": "code", "valueCode": "F1" }
        ]
    }));
    assert_eq!(param(&fb_false, "result").unwrap()["valueBoolean"], false);
    assert!(
        issues_of(&fb_false).iter().any(|i| {
            i["severity"] == "information"
                && i["code"] == "code-invalid"
                && i["details"]["text"] == "Fallback rejected code"
        }),
        "expected informational fallback not-found issue: {fb_false}"
    );

    // 4. Candidate ordering: complete candidate chosen ahead of fragment candidate
    let vs_cand = json!({
        "resourceType": "ValueSet",
        "url": "http://example.org/vs/eco-cand",
        "status": "active",
        "compose": { "include": [{ "system": ECO_CS_CAND }] }
    });
    let cand_res = run_vs_vc(json!({
        "resourceType": "Parameters",
        "parameter": [
            { "name": "valueSet", "resource": vs_cand },
            { "name": "system", "valueUri": ECO_CS_CAND },
            { "name": "code", "valueCode": "C1" }
        ]
    }));
    assert_eq!(param(&cand_res, "result").unwrap()["valueBoolean"], true);
    assert_eq!(
        param(&cand_res, "display").unwrap()["valueString"],
        "From Full Server"
    );
    assert_eq!(
        param(&cand_res, "version").unwrap()["valueString"],
        "full-1"
    );

    // 5. All outbound requests carried X-FHIRsmith-Ecosystem-Forwarded: true
    assert_eq!(missing_fwd.load(Ordering::SeqCst), 0);

    handle.abort();
}

// ============================================================================
// 2. OCL Differential & Corrupt Cache Regressions (`src/ocl.rs`)
// ============================================================================

const OCL_CS_DIAG: &str = "http://ocl.t259.example/CodeSystem/diag";
const OCL_CS_STRICT: &str = "http://ocl.t259.example/CodeSystem/strict";
const OCL_VS_INF: &str = "http://ocl.t259.example/ValueSet/inf";

async fn spawn_mock_ocl_rest() -> (String, Arc<AtomicUsize>, tokio::task::JoinHandle<()>) {
    let concept_fetches = Arc::new(AtomicUsize::new(0));
    let fetches_srv = Arc::clone(&concept_fetches);
    let app = Router::new()
        .route(
            "/sources/",
            get(|Query(q): Query<HashMap<String, String>>| async move {
                if q.get("page").map(String::as_str).unwrap_or("1") != "1" {
                    return Json(json!([]));
                }
                Json(json!([
                    {
                        "id": "DIAG",
                        "short_code": "DIAG",
                        "name": "Diag",
                        "canonical_url": OCL_CS_DIAG,
                        "url": "/orgs/CIEL/sources/DIAG/",
                        "concepts_url": "/orgs/CIEL/sources/DIAG/concepts/",
                        "owner": "CIEL",
                        "owner_type": "Organization",
                        "version": "HEAD",
                        "default_locale": "en"
                    },
                    {
                        "id": "STRICT",
                        "short_code": "STRICT",
                        "name": "Strict",
                        "canonical_url": OCL_CS_STRICT,
                        "url": "/orgs/CIEL/sources/STRICT/",
                        "concepts_url": "/orgs/CIEL/sources/STRICT/concepts/",
                        "owner": "CIEL",
                        "owner_type": "Organization",
                        "version": "HEAD",
                        "case_sensitive": true
                    }
                ]))
            }),
        )
        .route(
            "/orgs/CIEL/sources/DIAG/",
            get(|| async {
                Json(json!({
                    "id": "DIAG",
                    "canonical_url": OCL_CS_DIAG,
                    "url": "/orgs/CIEL/sources/DIAG/",
                    "owner": "CIEL",
                    "owner_type": "Organization",
                    "public_access": "View"
                }))
            }),
        )
        .route(
            "/orgs/CIEL/sources/STRICT/",
            get(|| async {
                Json(json!({
                    "id": "STRICT",
                    "canonical_url": OCL_CS_STRICT,
                    "url": "/orgs/CIEL/sources/STRICT/",
                    "owner": "CIEL",
                    "owner_type": "Organization",
                    "public_access": "Edit"
                }))
            }),
        )
        .route(
            "/orgs/CIEL/sources/DIAG/concepts/",
            get({
                let fetches = Arc::clone(&fetches_srv);
                move |Query(q): Query<HashMap<String, String>>| {
                    let fetches = Arc::clone(&fetches);
                    async move {
                        if q.get("page").map(String::as_str).unwrap_or("1") != "1" {
                            return Json(json!([]));
                        }
                        fetches.fetch_add(1, Ordering::SeqCst);
                        Json(json!([
                            {
                                "id": "MAL",
                                "code": "MAL",
                                "display_name": "Malaria",
                                "retired": false
                            },
                            {
                                "id": "OLD",
                                "code": "OLD",
                                "display_name": "Deprecated Disorder",
                                "retired": true
                            },
                            {
                                "id": "Y",
                                "code": "Y",
                                "display_name": "Yes Code",
                                "retired": false
                            }
                        ]))
                    }
                }
            }),
        )
        .route(
            "/orgs/CIEL/sources/STRICT/concepts/",
            get(|Query(q): Query<HashMap<String, String>>| async move {
                if q.get("page").map(String::as_str).unwrap_or("1") != "1" {
                    return Json(json!([]));
                }
                Json(json!([
                    { "id": "Y", "code": "Y", "display_name": "Strict Yes", "retired": false }
                ]))
            }),
        )
        .route(
            "/collections/",
            get(|Query(q): Query<HashMap<String, String>>| async move {
                if q.get("page").map(String::as_str).unwrap_or("1") != "1" {
                    return Json(json!([]));
                }
                Json(json!([{
                    "id": "INF",
                    "short_code": "INF",
                    "name": "Inf",
                    "canonical_url": OCL_VS_INF,
                    "url": "/orgs/CIEL/collections/INF/",
                    "concepts_url": "/orgs/CIEL/collections/INF/concepts/",
                    "owner": "CIEL",
                    "owner_type": "Organization",
                    "version": "HEAD"
                }]))
            }),
        )
        .route(
            "/orgs/CIEL/collections/INF/",
            get(|| async {
                Json(json!({
                    "id": "INF",
                    "canonical_url": OCL_VS_INF,
                    "url": "/orgs/CIEL/collections/INF/",
                    "owner": "CIEL",
                    "owner_type": "Organization",
                    "public_access": "View"
                }))
            }),
        )
        .route(
            "/orgs/CIEL/collections/INF/concepts/",
            get(|Query(q): Query<HashMap<String, String>>| async move {
                if q.get("page").map(String::as_str).unwrap_or("1") != "1" {
                    return Json(json!([]));
                }
                Json(json!([
                    {
                        "id": "MAL",
                        "code": "MAL",
                        "display_name": "Malaria",
                        "source_canonical_url": OCL_CS_DIAG,
                        "retired": false
                    },
                    {
                        "id": "OLD",
                        "code": "OLD",
                        "display_name": "Deprecated Disorder",
                        "source_canonical_url": OCL_CS_DIAG,
                        "retired": true
                    }
                ]))
            }),
        );
    let (base, handle) = spawn_axum(app).await;
    (base, concept_fetches, handle)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn ocl_rest_retired_concepts_inactive_active_only_and_case_variants() {
    let (base, _fetches, handle) = spawn_mock_ocl_rest().await;
    let cfg = OclConfig {
        enabled: true,
        base_url: Some(base),
        api_mode: ApiMode::Rest,
        allow_private_addresses: true,
        timeout_ms: 5_000,
        ..OclConfig::default()
    };
    let cat = Arc::new(
        Catalog::load(vec![], vec![])
            .unwrap()
            .with_ocl(Some(&cfg))
            .unwrap(),
    );

    // 1. $lookup on retired concept emits a SINGLE `inactive: true` property (not duplicate [false, true])
    let lp = json!({
        "resourceType": "Parameters",
        "parameter": [
            { "name": "system", "valueUri": OCL_CS_DIAG },
            { "name": "code", "valueCode": "OLD" }
        ]
    });
    let view = cat.view(vec![], &lp);
    let lookup_old = execute_release(Release::R4, &view, "CodeSystem", "lookup", &lp).unwrap();
    let inactive_vals: Vec<bool> = lookup_old["parameter"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|p| p["name"] == "property")
        .filter_map(|p| {
            let parts = p["part"].as_array()?;
            let is_inact = parts
                .iter()
                .any(|x| x["name"] == "code" && x["valueCode"] == "inactive");
            if !is_inact {
                return None;
            }
            parts
                .iter()
                .find(|x| x["name"] == "value")?
                .get("valueBoolean")?
                .as_bool()
        })
        .collect();
    assert!(
        !inactive_vals.is_empty() && inactive_vals.iter().all(|&b| b),
        "retired concept must report inactive=true (never inactive=false): {lookup_old}"
    );

    // 2. CodeSystem/$validate-code on retired concept: activeOnly=false -> true + inactive=true + warning
    let vc_inactive = json!({
        "resourceType": "Parameters",
        "parameter": [
            { "name": "url", "valueUri": OCL_CS_DIAG },
            { "name": "code", "valueCode": "OLD" }
        ]
    });
    let view = cat.view(vec![], &vc_inactive);
    let res = execute_release(
        Release::R4,
        &view,
        "CodeSystem",
        "validate-code",
        &vc_inactive,
    )
    .unwrap();
    assert_eq!(param(&res, "result").unwrap()["valueBoolean"], true);
    assert_eq!(param(&res, "inactive").unwrap()["valueBoolean"], true);
    assert!(
        issues_of(&res).iter().any(|i| i["severity"] == "warning"),
        "expected inactive warning: {res}"
    );

    // 3. CodeSystem/$validate-code on retired concept: activeOnly=true -> result=false!
    let vc_active_only = json!({
        "resourceType": "Parameters",
        "parameter": [
            { "name": "url", "valueUri": OCL_CS_DIAG },
            { "name": "code", "valueCode": "OLD" },
            { "name": "activeOnly", "valueBoolean": true }
        ]
    });
    let view = cat.view(vec![], &vc_active_only);
    let res = execute_release(
        Release::R4,
        &view,
        "CodeSystem",
        "validate-code",
        &vc_active_only,
    )
    .unwrap();
    assert_eq!(
        param(&res, "result").unwrap()["valueBoolean"],
        false,
        "retired concept must fail activeOnly=true: {res}"
    );
    assert_eq!(param(&res, "inactive").unwrap()["valueBoolean"], true);

    // 4. ValueSet/$validate-code activeOnly=true rejects retired concept
    let vs_vc = json!({
        "resourceType": "Parameters",
        "parameter": [
            { "name": "url", "valueUri": OCL_VS_INF },
            { "name": "system", "valueUri": OCL_CS_DIAG },
            { "name": "code", "valueCode": "OLD" },
            { "name": "activeOnly", "valueBoolean": true }
        ]
    });
    let view = cat.view(vec![], &vs_vc);
    let res = execute_release(Release::R4, &view, "ValueSet", "validate-code", &vs_vc).unwrap();
    assert_eq!(
        param(&res, "result").unwrap()["valueBoolean"],
        false,
        "retired concept in OCL ValueSet must fail activeOnly=true: {res}"
    );

    // 5. ValueSet/$expand marks OLD inactive=true and excludes OLD under activeOnly=true
    let exp_all = json!({
        "resourceType": "Parameters",
        "parameter": [{ "name": "url", "valueUri": OCL_VS_INF }]
    });
    let view = cat.view(vec![], &exp_all);
    let vs_all = execute_release(Release::R4, &view, "ValueSet", "expand", &exp_all).unwrap();
    let old_entry = vs_all["expansion"]["contains"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["code"] == "OLD")
        .unwrap();
    assert_eq!(old_entry["inactive"], true, "{vs_all}");

    let exp_active = json!({
        "resourceType": "Parameters",
        "parameter": [
            { "name": "url", "valueUri": OCL_VS_INF },
            { "name": "activeOnly", "valueBoolean": true }
        ]
    });
    let view = cat.view(vec![], &exp_active);
    let vs_active = execute_release(Release::R4, &view, "ValueSet", "expand", &exp_active).unwrap();
    assert_eq!(
        expanded_codes(&vs_active),
        BTreeSet::from(["MAL".into()]),
        "activeOnly=true must exclude retired OLD: {vs_active}"
    );

    // 6. Case-variant lookup: default OCL REST matches 'y' -> 'Y', while explicit case_sensitive:true rejects 'y'
    let lp_lower = json!({
        "resourceType": "Parameters",
        "parameter": [
            { "name": "system", "valueUri": OCL_CS_DIAG },
            { "name": "code", "valueCode": "y" }
        ]
    });
    let view = cat.view(vec![], &lp_lower);
    let res = execute_release(Release::R4, &view, "CodeSystem", "lookup", &lp_lower).unwrap();
    assert_eq!(param(&res, "display").unwrap()["valueString"], "Yes Code");

    let lp_strict_lower = json!({
        "resourceType": "Parameters",
        "parameter": [
            { "name": "system", "valueUri": OCL_CS_STRICT },
            { "name": "code", "valueCode": "y" }
        ]
    });
    let view = cat.view(vec![], &lp_strict_lower);
    let err =
        execute_release(Release::R4, &view, "CodeSystem", "lookup", &lp_strict_lower).unwrap_err();
    assert_eq!(err.status, 404);

    handle.abort();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn ocl_cold_cache_corrupt_sqlite_and_poisoned_json_rows_recover_gracefully() {
    let (base, fetches, handle) = spawn_mock_ocl_rest().await;
    let dir = tempfile::tempdir().unwrap();

    // A. Corrupt non-SQLite garbage file at `cache_db` -> OclProvider::new recovers & recreates cleanly
    let garbage_db = dir.path().join("garbage.sqlite");
    std::fs::write(&garbage_db, b"THIS IS DEFINITELY NOT A SQLITE DATABASE!!!").unwrap();
    {
        let cfg = OclConfig {
            enabled: true,
            base_url: Some(base.clone()),
            api_mode: ApiMode::Rest,
            allow_private_addresses: true,
            cache_db: Some(garbage_db.clone()),
            ..OclConfig::default()
        };
        let prov = OclProvider::new(cfg).expect("corrupt SQLite cache must not crash startup");
        assert!(
            prov.resolve_code_system(OCL_CS_DIAG, None, || Ok(()), None)
                .unwrap()
                .is_some()
        );
        assert_eq!(fetches.load(Ordering::SeqCst), 1);
    }

    // B. Corrupt JSON, wrong resourceType, depth-bomb JSON (>128 levels), and future fetched_at
    //    in `ocl_resources` rows -> all safely ignored and refetched without panicking!
    {
        let conn = rusqlite::Connection::open(&garbage_db).unwrap();
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs() as i64;
        let depth_bomb = format!("{}1{}", "{\"a\":".repeat(180), "}".repeat(180));
        let poisoned_rows: [(&str, i64); 5] = [
            ("{not valid json", now),
            ("[1, 2, 3]", now),
            (r#"{"resourceType":"OperationOutcome","issue":[]}"#, now),
            (&depth_bomb, now),
            (
                r#"{"resourceType":"CodeSystem","url":"http://ocl.t259.example/CodeSystem/diag","content":"complete"}"#,
                now + 86_400,
            ),
        ];
        for (idx, (payload, ts)) in poisoned_rows.iter().enumerate() {
            conn.execute(
                "INSERT OR REPLACE INTO ocl_resources (kind, url, version, json, fetched_at) VALUES (?1, ?2, ?3, ?4, ?5)",
                rusqlite::params!["CodeSystem", OCL_CS_DIAG, "", payload, ts],
            )
            .unwrap();
            let before = fetches.load(Ordering::SeqCst);
            let cfg = OclConfig {
                enabled: true,
                base_url: Some(base.clone()),
                api_mode: ApiMode::Rest,
                allow_private_addresses: true,
                cache_db: Some(garbage_db.clone()),
                ..OclConfig::default()
            };
            let prov = OclProvider::new(cfg).unwrap();
            assert!(
                prov.resolve_code_system(OCL_CS_DIAG, None, || Ok(()), None)
                    .unwrap()
                    .is_some(),
                "poisoned row case {idx} must fall back to network"
            );
            assert_eq!(
                fetches.load(Ordering::SeqCst),
                before + 1,
                "poisoned row case {idx} must NOT be served as a cold-cache hit"
            );
        }
    }

    // C. Unusable path (existing directory passed as `cache_db`) -> degrades to in-memory without error
    let as_dir = dir.path().join("is-a-directory");
    std::fs::create_dir_all(&as_dir).unwrap();
    let cfg = OclConfig {
        enabled: true,
        base_url: Some(base),
        api_mode: ApiMode::Rest,
        allow_private_addresses: true,
        cache_db: Some(as_dir),
        ..OclConfig::default()
    };
    let prov = OclProvider::new(cfg).expect("unusable cache_db path must degrade gracefully");
    assert!(
        prov.resolve_code_system(OCL_CS_DIAG, None, || Ok(()), None)
            .unwrap()
            .is_some()
    );

    handle.abort();
}

// ============================================================================
// 3. R6 Nested `filter.filter`, `property-value-of`, and R6->R4/R3 Conversion Regressions
// ============================================================================

const CS_BIO: &str = "http://example.org/cs/t259-r6-bio";

fn bio_cs() -> Value {
    json!({
        "resourceType": "CodeSystem",
        "id": "t259-r6-bio",
        "url": CS_BIO,
        "version": "1.0.0",
        "status": "active",
        "content": "complete",
        "hierarchyMeaning": "is-a",
        "property": [
            { "code": "colour", "type": "code" },
            { "code": "origin", "type": "code" }
        ],
        "concept": [
            {
                "code": "animal",
                "display": "Animal",
                "property": [{ "code": "colour", "valueCode": "none" }],
                "concept": [
                    {
                        "code": "mammal",
                        "display": "Mammal",
                        "property": [
                            { "code": "colour", "valueCode": "brown" },
                            { "code": "origin", "valueCode": "animal" }
                        ],
                        "concept": [
                            {
                                "code": "dog",
                                "display": "Dog",
                                "property": [
                                    { "code": "colour", "valueCode": "brown" },
                                    { "code": "origin", "valueCode": "mammal" }
                                ]
                            }
                        ]
                    },
                    {
                        "code": "bird",
                        "display": "Bird",
                        "property": [
                            { "code": "colour", "valueCode": "blue" },
                            { "code": "origin", "valueCode": "animal" }
                        ],
                        "concept": [
                            {
                                "code": "robin",
                                "display": "Robin",
                                "property": [
                                    { "code": "colour", "valueCode": "red" },
                                    { "code": "origin", "valueCode": "bird" }
                                ]
                            }
                        ]
                    }
                ]
            }
        ]
    })
}

fn eval_r6(
    release: Release,
    op: &str,
    vs: Value,
    extra: Vec<Value>,
) -> Result<Value, (u16, Value)> {
    let cat = Arc::new(Catalog::load(vec![], vec![]).unwrap());
    let mut params = vec![
        json!({"name": "valueSet", "resource": vs}),
        json!({"name": "tx-resource", "resource": bio_cs()}),
    ];
    params.extend(extra);
    let body = json!({"resourceType": "Parameters", "parameter": params});
    let view = cat.view(vec![], &body);
    execute_release(release, &view, "ValueSet", op, &body).map_err(|e| (e.status, e.outcome()))
}

#[test]
fn r6_nested_filter_vsd13_strict_and_depth_and_indirect_cycle_guards() {
    // 1. vsd-13: empty string, numeric, and boolean `value` alongside nested `filter` MUST return 400 vsd-13
    for bad_val in [json!(""), json!(123), json!(true)] {
        let vs = json!({
            "resourceType": "ValueSet",
            "status": "active",
            "compose": {
                "include": [{
                    "system": CS_BIO,
                    "filter": [{
                        "property": "origin",
                        "op": "in",
                        "value": bad_val,
                        "filter": [{ "property": "colour", "op": "=", "value": "brown" }]
                    }]
                }]
            }
        });
        let (st, oo) = eval_r6(Release::R6, "expand", vs, vec![]).unwrap_err();
        assert_eq!(st, 400, "value={bad_val}: {oo}");
        assert!(oo.to_string().contains("vsd-13"), "value={bad_val}: {oo}");
    }

    // 2. Non-string `value` alone (no nested filter) -> 400 invalid
    let vs_bad_scalar = json!({
        "resourceType": "ValueSet",
        "status": "active",
        "compose": {
            "include": [{
                "system": CS_BIO,
                "filter": [{ "property": "colour", "op": "=", "value": 42 }]
            }]
        }
    });
    let (st, _) = eval_r6(Release::R6, "expand", vs_bad_scalar, vec![]).unwrap_err();
    assert_eq!(st, 400);

    // 3. Depth boundary: 32 succeeds, 33 fails with 400 VS_FILTER_TOO_DEEP
    let build_nested = |depth: usize| {
        let mut f = json!({ "property": "colour", "op": "=", "value": "brown" });
        for _ in 0..depth {
            f = json!({ "property": "origin", "op": "in", "filter": [f] });
        }
        json!({
            "resourceType": "ValueSet",
            "status": "active",
            "compose": { "include": [{ "system": CS_BIO, "filter": [f] }] }
        })
    };
    assert!(eval_r6(Release::R6, "expand", build_nested(32), vec![]).is_ok());
    let (st, oo) = eval_r6(Release::R6, "expand", build_nested(33), vec![]).unwrap_err();
    assert_eq!(st, 400, "{oo}");
    assert!(oo.to_string().contains("VS_FILTER_TOO_DEEP"), "{oo}");

    // 4. Indirect depth across 2 ValueSets (18 + 18 = 36 > 32) -> 400 VS_FILTER_TOO_DEEP
    let mut inner_b = json!({ "property": "colour", "op": "=", "value": "brown" });
    for _ in 0..18 {
        inner_b = json!({ "property": "origin", "op": "in", "filter": [inner_b] });
    }
    let vs_b = json!({
        "resourceType": "ValueSet",
        "url": "http://example.org/vs/t259-deep-b",
        "status": "active",
        "compose": { "include": [{ "system": CS_BIO, "filter": [inner_b] }] }
    });
    let mut inner_a =
        json!({ "property": "origin", "op": "in", "value": "http://example.org/vs/t259-deep-b" });
    for _ in 0..18 {
        inner_a = json!({ "property": "origin", "op": "in", "filter": [inner_a] });
    }
    let vs_a = json!({
        "resourceType": "ValueSet",
        "url": "http://example.org/vs/t259-deep-a",
        "status": "active",
        "compose": { "include": [{ "system": CS_BIO, "filter": [inner_a] }] }
    });
    let (st, oo) = eval_r6(
        Release::R6,
        "expand",
        vs_a,
        vec![json!({"name": "tx-resource", "resource": vs_b})],
    )
    .unwrap_err();
    assert_eq!(st, 400, "{oo}");
    assert!(oo.to_string().contains("VS_FILTER_TOO_DEEP"), "{oo}");

    // 5. Mutual 2-ValueSet cycle via nested `filter.filter` -> 400 VALUESET_CIRCULAR_REFERENCE
    let cyc_a = json!({
        "resourceType": "ValueSet",
        "url": "http://example.org/vs/t259-cyc-a",
        "status": "active",
        "compose": {
            "include": [{
                "system": CS_BIO,
                "filter": [{
                    "property": "origin",
                    "op": "in",
                    "filter": [{
                        "property": "origin",
                        "op": "in",
                        "value": "http://example.org/vs/t259-cyc-b"
                    }]
                }]
            }]
        }
    });
    let cyc_b = json!({
        "resourceType": "ValueSet",
        "url": "http://example.org/vs/t259-cyc-b",
        "status": "active",
        "compose": {
            "include": [{
                "system": CS_BIO,
                "filter": [{
                    "property": "origin",
                    "op": "in",
                    "filter": [{
                        "property": "origin",
                        "op": "in",
                        "value": "http://example.org/vs/t259-cyc-a"
                    }]
                }]
            }]
        }
    });
    let (st, oo) = eval_r6(
        Release::R6,
        "expand",
        cyc_a.clone(),
        vec![
            json!({"name": "tx-resource", "resource": cyc_a}),
            json!({"name": "tx-resource", "resource": cyc_b}),
        ],
    )
    .unwrap_err();
    assert_eq!(st, 400, "{oo}");
    assert!(
        oo.to_string().contains("VALUESET_CIRCULAR_REFERENCE"),
        "{oo}"
    );
}

#[test]
fn r6_property_value_of_comma_trim_missing_contained_and_r4_r3_downgrade() {
    // 1. Comma-separated codes with whitespace (`"dog, robin"`) must trim spaces and match BOTH
    let vs_spaced = json!({
        "resourceType": "ValueSet",
        "status": "active",
        "compose": {
            "include": [{
                "system": CS_BIO,
                "filter": [{
                    "property": "origin",
                    "op": "property-value-of",
                    "value": "dog,  robin , "
                }]
            }]
        }
    });
    let exp = eval_r6(Release::R6, "expand", vs_spaced, vec![]).unwrap();
    assert_eq!(
        expanded_codes(&exp),
        BTreeSet::from(["mammal".into(), "bird".into()])
    );

    // 2. Missing `#contained` ValueSet in `property-value-of` must return error (not silent empty 200)
    let vs_missing_contained = json!({
        "resourceType": "ValueSet",
        "status": "active",
        "compose": {
            "include": [{
                "system": CS_BIO,
                "filter": [{
                    "property": "origin",
                    "op": "property-value-of",
                    "value": "#does-not-exist"
                }]
            }]
        }
    });
    let (st, oo) = eval_r6(Release::R6, "expand", vs_missing_contained, vec![]).unwrap_err();
    assert!(
        st == 404 || st == 422,
        "expected 404/422 for missing #contained ValueSet, got {st}: {oo}"
    );

    // 3. Downgrading `property-value-of` to R4/R3 moves `op` into `_op.extension` (`vcl::OF_EXTENSION`)
    //    and preserves native `op: "property-value-of"` on R5/R6
    for target in [Release::R3, Release::R4] {
        let mut compose = json!({
            "include": [{
                "system": CS_BIO,
                "filter": [{
                    "property": "origin",
                    "op": "property-value-of",
                    "value": "dog"
                }]
            }]
        });
        assert!(release::compose_from_r5_for(&mut compose, target));
        let flt = &compose["include"][0]["filter"][0];
        assert!(
            flt.get("op").is_none(),
            "R3/R4 wire compose must not emit raw R6 op: {flt}"
        );
        assert_eq!(flt["_op"]["extension"][0]["url"], vcl::OF_EXTENSION);
        assert_eq!(flt["_op"]["extension"][0]["valueCode"], "property-value-of");
    }

    // Round-trip: expanding on /r4 with includeDefinition=true produces valid R4 `_op` extension
    let vs_pvo = json!({
        "resourceType": "ValueSet",
        "status": "active",
        "compose": {
            "include": [{
                "system": CS_BIO,
                "filter": [{
                    "property": "origin",
                    "op": "property-value-of",
                    "value": "dog"
                }]
            }]
        }
    });
    let r4_exp = eval_r6(
        Release::R4,
        "expand",
        vs_pvo,
        vec![json!({"name": "includeDefinition", "valueBoolean": true})],
    )
    .unwrap();
    assert_eq!(expanded_codes(&r4_exp), BTreeSet::from(["mammal".into()]));
    let wire_flt = &r4_exp["compose"]["include"][0]["filter"][0];
    assert!(
        wire_flt.get("op").is_none(),
        "R4 includeDefinition must downgrade property-value-of to _op extension: {wire_flt}"
    );
    assert_eq!(wire_flt["_op"]["extension"][0]["url"], vcl::OF_EXTENSION);

    // 4. `code_system_from_r5_for` strips R6-only `property-value-of` from R3/R4 `filter.operator`
    let mut cs_r6 = json!({
        "resourceType": "CodeSystem",
        "url": CS_BIO,
        "status": "active",
        "content": "complete",
        "filter": [{
            "code": "origin",
            "operator": ["=", "in", "property-value-of"],
            "value": "code"
        }]
    });
    assert!(release::codesystem_from_r5(&mut cs_r6, Release::R4));
    assert_eq!(cs_r6["filter"][0]["operator"], json!(["=", "in"]));
}
