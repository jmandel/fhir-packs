//! Local HTTP server (`fhirpack serve`) backed by `WorkerPool`.
//!
//! Endpoints:
//!   GET  /health
//!   POST /$validate
//!   POST /{resourceType}/$validate
//!   GET  /tx/metadata, /{release}/metadata
//!   POST /tx/{CodeSystem,ValueSet}/$validate-code, /$expand, /$lookup, /$subsumes (plus GET query form)
//!   POST /{release}/{CodeSystem,ValueSet}/$validate-code, /$expand, /$lookup, /$subsumes (plus GET query form)

use crate::workers::{JobKind, JobReply, WorkerPool};
use axum::{
    Router,
    body::Bytes,
    extract::{DefaultBodyLimit, Path, Query, State},
    http::{HeaderMap, HeaderValue, StatusCode, header},
    response::{IntoResponse, Response},
    routing::{get, post},
};
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    net::SocketAddr,
    sync::{Arc, atomic::AtomicBool},
    time::Duration,
};

const MAX_BODY_BYTES: usize = 16 * 1024 * 1024;
const TX_TIMEOUT: Duration = Duration::from_secs(30);

struct AppState {
    pool: Arc<WorkerPool>,
}

pub fn router(pool: Arc<WorkerPool>) -> Router {
    let rel = pool.release.to_ascii_lowercase();
    let state = Arc::new(AppState { pool });

    let tx_routes = Router::new()
        .route("/metadata", get(tx_metadata))
        .route("/ValueSet/$validate-code", post(tx_vs_validate).get(tx_vs_validate_get))
        .route("/CodeSystem/$validate-code", post(tx_cs_validate).get(tx_cs_validate_get))
        .route("/ValueSet/$expand", post(tx_vs_expand).get(tx_vs_expand_get))
        .route("/CodeSystem/$lookup", post(tx_cs_lookup).get(tx_cs_lookup_get))
        .route("/CodeSystem/$subsumes", post(tx_cs_subsumes).get(tx_cs_subsumes_get));

    Router::new()
        .route("/health", get(health))
        .route("/$validate", post(validate_root))
        .route("/{resource_type}/$validate", post(validate_typed))
        .nest("/tx", tx_routes.clone())
        .nest(&format!("/{rel}"), tx_routes)
        .layer(DefaultBodyLimit::max(MAX_BODY_BYTES))
        .with_state(state)
}

pub async fn serve(pool: Arc<WorkerPool>, bind: SocketAddr) -> Result<(), String> {
    let app = router(pool.clone());
    let listener = tokio::net::TcpListener::bind(bind)
        .await
        .map_err(|e| format!("bind {bind}: {e}"))?;
    eprintln!(
        "fhirpack serving on http://{bind} (release={}, workers={}, offline={}, lock={})",
        pool.release,
        pool.worker_count,
        pool.offline,
        &pool.lock_sha[..12.min(pool.lock_sha.len())]
    );
    axum::serve(listener, app)
        .with_graceful_shutdown(shutdown_signal())
        .await
        .map_err(|e| format!("server error: {e}"))?;
    pool.shutdown();
    Ok(())
}

async fn shutdown_signal() {
    let ctrl_c = async {
        let _ = tokio::signal::ctrl_c().await;
    };
    #[cfg(unix)]
    let terminate = async {
        if let Ok(mut sig) =
            tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
        {
            sig.recv().await;
        }
    };
    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>();
    tokio::select! {
        _ = ctrl_c => {}
        _ = terminate => {}
    }
}

fn fhir_json_response(status: StatusCode, body: String, extra: &[(&str, String)]) -> Response {
    let mut headers = HeaderMap::new();
    headers.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/fhir+json; charset=utf-8"),
    );
    for (k, v) in extra {
        if let (Ok(name), Ok(val)) = (
            header::HeaderName::from_bytes(k.as_bytes()),
            HeaderValue::from_str(v),
        ) {
            headers.insert(name, val);
        }
    }
    (status, headers, body).into_response()
}

fn operation_outcome_error(status: StatusCode, code: &str, msg: &str) -> Response {
    let body = json!({
        "resourceType": "OperationOutcome",
        "issue": [{
            "severity": "error",
            "code": code,
            "diagnostics": msg,
        }]
    })
    .to_string();
    fhir_json_response(status, body, &[])
}

async fn health(State(state): State<Arc<AppState>>) -> Response {
    let p = &state.pool;
    let body = json!({
        "ok": true,
        "ready": true,
        "release": p.release,
        "language": p.language,
        "snapshotSha": p.snapshot_sha,
        "lockSha": p.lock_sha,
        "roots": p.roots,
        "editions": p.editions,
        "offline": p.offline,
        "workers": p.worker_count,
        "inFlight": p.in_flight(),
        "uptimeSec": p.started_at.elapsed().as_secs(),
    })
    .to_string();
    let mut headers = HeaderMap::new();
    headers.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/json; charset=utf-8"),
    );
    (StatusCode::OK, headers, body).into_response()
}

async fn validate_root(
    State(state): State<Arc<AppState>>,
    Query(query): Query<HashMap<String, String>>,
    body: Bytes,
) -> Response {
    handle_validate(state, None, query, body).await
}

async fn validate_typed(
    State(state): State<Arc<AppState>>,
    Path(resource_type): Path<String>,
    Query(query): Query<HashMap<String, String>>,
    body: Bytes,
) -> Response {
    handle_validate(state, Some(resource_type), query, body).await
}

fn detect_resource_type(bytes: &[u8]) -> Option<String> {
    let trimmed = bytes.iter().position(|b| !b.is_ascii_whitespace())?;
    if bytes[trimmed] == b'<' {
        // Minimal XML root element tag extraction (skipping <?xml ...?> / comments)
        let s = std::str::from_utf8(&bytes[trimmed..]).ok()?;
        let mut rest = s;
        while rest.starts_with("<?") || rest.starts_with("<!--") {
            if rest.starts_with("<?") {
                let end = rest.find("?>")?;
                rest = rest[end + 2..].trim_start();
            } else {
                let end = rest.find("-->")?;
                rest = rest[end + 3..].trim_start();
            }
        }
        let after = rest.strip_prefix('<')?;
        let tag: String = after
            .chars()
            .take_while(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '-')
            .collect();
        if tag.is_empty() { None } else { Some(tag) }
    } else {
        let v: Value = serde_json::from_slice(bytes).ok()?;
        v.get("resourceType")?.as_str().map(str::to_owned)
    }
}

async fn handle_validate(
    state: Arc<AppState>,
    route_type: Option<String>,
    query: HashMap<String, String>,
    body: Bytes,
) -> Response {
    if body.is_empty() {
        return operation_outcome_error(StatusCode::BAD_REQUEST, "required", "empty request body");
    }
    let query_profile = query
        .get("profile")
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty());
    let query_lang = query
        .get("language")
        .or_else(|| query.get("displayLanguage"))
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty());

    let mut payload_bytes = body.to_vec();
    let mut profiles: Vec<String> = Vec::new();
    let mut language = query_lang.clone();

    // Support FHIR Parameters input (with `resource`, `profile`, `language` parameters)
    if let Ok(v) = serde_json::from_slice::<Value>(&payload_bytes)
        && v.get("resourceType").and_then(Value::as_str) == Some("Parameters")
    {
        let mut embedded: Option<&Value> = None;
        let mut body_profiles = Vec::new();
        let mut body_lang: Option<String> = None;
        for p in v["parameter"].as_array().into_iter().flatten() {
            match p["name"].as_str() {
                Some("resource") => {
                    if embedded.is_some() {
                        return operation_outcome_error(
                            StatusCode::BAD_REQUEST,
                            "invalid",
                            "Parameters must contain at most one resource parameter",
                        );
                    }
                    embedded = p.get("resource");
                }
                Some("profile") => {
                    if let Some(u) = p["valueCanonical"]
                        .as_str()
                        .or_else(|| p["valueUri"].as_str())
                        .or_else(|| p["valueString"].as_str())
                    {
                        body_profiles.push(u.to_owned());
                    }
                }
                Some("language") | Some("displayLanguage") => {
                    if let Some(l) = p["valueCode"]
                        .as_str()
                        .or_else(|| p["valueString"].as_str())
                    {
                        body_lang = Some(l.to_owned());
                    }
                }
                _ => {}
            }
        }
        let Some(res) = embedded else {
            return operation_outcome_error(
                StatusCode::BAD_REQUEST,
                "required",
                "Parameters missing 'resource' parameter",
            );
        };
        if let Some(ref qp) = query_profile {
            if !body_profiles.is_empty() && !body_profiles.iter().any(|p| p == qp) {
                return operation_outcome_error(
                    StatusCode::BAD_REQUEST,
                    "invalid",
                    "conflicting profile in query and Parameters body",
                );
            }
            if body_profiles.is_empty() {
                body_profiles.push(qp.clone());
            }
        }
        if let (Some(ql), Some(bl)) = (&query_lang, &body_lang)
            && ql != bl
        {
            return operation_outcome_error(
                StatusCode::BAD_REQUEST,
                "invalid",
                "conflicting language in query and Parameters body",
            );
        }
        if language.is_none() {
            language = body_lang;
        }
        profiles = body_profiles;
        payload_bytes = match serde_json::to_vec(res) {
            Ok(b) => b,
            Err(e) => {
                return operation_outcome_error(
                    StatusCode::BAD_REQUEST,
                    "invalid",
                    &format!("serialize resource: {e}"),
                );
            }
        };
    } else if let Some(p) = query_profile {
        profiles.push(p);
    }

    if let Some(expected_type) = route_type {
        match detect_resource_type(&payload_bytes) {
            Some(actual) if actual == expected_type => {}
            Some(actual) => {
                return operation_outcome_error(
                    StatusCode::BAD_REQUEST,
                    "invalid",
                    &format!("route expects {expected_type}, body has {actual}"),
                );
            }
            None => {
                return operation_outcome_error(
                    StatusCode::BAD_REQUEST,
                    "invalid",
                    "could not determine resourceType from body",
                );
            }
        }
    }

    match state
        .pool
        .submit(JobKind::Validate {
            bytes: payload_bytes,
            profiles,
            language,
        })
        .await
    {
        Ok(JobReply::Validate { result, elapsed_ms }) => match result {
            Ok(v) => fhir_json_response(
                StatusCode::OK,
                v.outcome_json,
                &[
                    ("X-FHIR-Valid", v.valid.to_string()),
                    ("X-FHIR-Complete", v.complete.to_string()),
                    ("X-FHIR-Duration-Ms", format!("{elapsed_ms:.1}")),
                ],
            ),
            Err(e) => operation_outcome_error(StatusCode::UNPROCESSABLE_ENTITY, "processing", &e),
        },
        Ok(_) => operation_outcome_error(
            StatusCode::INTERNAL_SERVER_ERROR,
            "exception",
            "unexpected worker reply",
        ),
        Err(msg) => operation_outcome_error(StatusCode::SERVICE_UNAVAILABLE, "throttled", msg),
    }
}

async fn tx_metadata(State(state): State<Arc<AppState>>) -> Response {
    let rel = state.pool.release.as_str();
    let fhir_version = match rel.to_ascii_uppercase().as_str() {
        "R5" => "5.0.0",
        "R4B" => "4.3.0",
        "R3" => "3.0.2",
        _ => "4.0.1",
    };
    let ops_for = |kind: &str| -> Vec<Value> {
        fhir_wasm_sqlite_runner::native::TX_OPERATIONS
            .iter()
            .filter(|(k, _)| *k == kind)
            .map(|(k, op)| {
                json!({
                    "name": op,
                    "definition": format!("http://hl7.org/fhir/OperationDefinition/{k}-{op}")
                })
            })
            .collect()
    };
    let cs = json!({
        "resourceType": "CapabilityStatement",
        "status": "active",
        "kind": "instance",
        "fhirVersion": fhir_version,
        "format": ["json"],
        "software": {
            "name": "fhirpack",
            "version": env!("CARGO_PKG_VERSION"),
        },
        "rest": [{
            "mode": "server",
            "resource": [
                { "type": "CodeSystem", "operation": ops_for("CodeSystem") },
                { "type": "ValueSet", "operation": ops_for("ValueSet") }
            ]
        }]
    });
    fhir_json_response(StatusCode::OK, cs.to_string(), &[])
}

fn query_to_parameters(query: HashMap<String, String>) -> Value {
    let mut params = Vec::with_capacity(query.len());
    for (k, v) in query {
        let entry = match k.as_str() {
            "url" | "system" => json!({"name": k, "valueUri": v}),
            "code" | "codeA" | "codeB" | "displayLanguage" => json!({"name": k, "valueCode": v}),
            "count" | "offset" => {
                if let Ok(n) = v.parse::<i64>() {
                    json!({"name": k, "valueInteger": n})
                } else {
                    json!({"name": k, "valueString": v})
                }
            }
            "activeOnly" | "includeDesignations" | "includeDefinition" | "excludeNested"
            | "inferSystem" => {
                if let Ok(b) = v.parse::<bool>() {
                    json!({"name": k, "valueBoolean": b})
                } else {
                    json!({"name": k, "valueString": v})
                }
            }
            _ => json!({"name": k, "valueString": v}),
        };
        params.push(entry);
    }
    json!({"resourceType": "Parameters", "parameter": params})
}

async fn run_tx(state: Arc<AppState>, kind: &str, op: &str, params: Value) -> Response {
    let cancel = Arc::new(AtomicBool::new(false));
    match state
        .pool
        .submit(JobKind::ExecuteTx {
            kind: kind.to_owned(),
            op: op.to_owned(),
            params,
            cancel,
            timeout: TX_TIMEOUT,
        })
        .await
    {
        Ok(JobReply::Tx { result, elapsed_ms }) => match result {
            Ok(v) => fhir_json_response(
                StatusCode::OK,
                v.to_string(),
                &[("X-FHIR-Duration-Ms", format!("{elapsed_ms:.1}"))],
            ),
            Err(e) => {
                let status =
                    StatusCode::from_u16(e.status).unwrap_or(StatusCode::UNPROCESSABLE_ENTITY);
                fhir_json_response(status, e.outcome().to_string(), &[])
            }
        },
        Ok(_) => operation_outcome_error(
            StatusCode::INTERNAL_SERVER_ERROR,
            "exception",
            "unexpected worker reply",
        ),
        Err(msg) => operation_outcome_error(StatusCode::SERVICE_UNAVAILABLE, "throttled", msg),
    }
}

async fn parse_tx_post(
    state: Arc<AppState>,
    kind: &str,
    op: &str,
    query: HashMap<String, String>,
    body: Bytes,
) -> Response {
    let params = if body.is_empty() {
        query_to_parameters(query)
    } else {
        match serde_json::from_slice::<Value>(&body) {
            Ok(v) => v,
            Err(e) => {
                return operation_outcome_error(
                    StatusCode::BAD_REQUEST,
                    "invalid",
                    &format!("invalid JSON body: {e}"),
                );
            }
        }
    };
    run_tx(state, kind, op, params).await
}

async fn tx_vs_validate(
    State(s): State<Arc<AppState>>,
    Query(q): Query<HashMap<String, String>>,
    b: Bytes,
) -> Response {
    parse_tx_post(s, "ValueSet", "validate-code", q, b).await
}
async fn tx_vs_validate_get(
    State(s): State<Arc<AppState>>,
    Query(q): Query<HashMap<String, String>>,
) -> Response {
    run_tx(s, "ValueSet", "validate-code", query_to_parameters(q)).await
}
async fn tx_cs_validate(
    State(s): State<Arc<AppState>>,
    Query(q): Query<HashMap<String, String>>,
    b: Bytes,
) -> Response {
    parse_tx_post(s, "CodeSystem", "validate-code", q, b).await
}
async fn tx_cs_validate_get(
    State(s): State<Arc<AppState>>,
    Query(q): Query<HashMap<String, String>>,
) -> Response {
    run_tx(s, "CodeSystem", "validate-code", query_to_parameters(q)).await
}
async fn tx_vs_expand(
    State(s): State<Arc<AppState>>,
    Query(q): Query<HashMap<String, String>>,
    b: Bytes,
) -> Response {
    parse_tx_post(s, "ValueSet", "expand", q, b).await
}
async fn tx_vs_expand_get(
    State(s): State<Arc<AppState>>,
    Query(q): Query<HashMap<String, String>>,
) -> Response {
    run_tx(s, "ValueSet", "expand", query_to_parameters(q)).await
}
async fn tx_cs_lookup(
    State(s): State<Arc<AppState>>,
    Query(q): Query<HashMap<String, String>>,
    b: Bytes,
) -> Response {
    parse_tx_post(s, "CodeSystem", "lookup", q, b).await
}
async fn tx_cs_lookup_get(
    State(s): State<Arc<AppState>>,
    Query(q): Query<HashMap<String, String>>,
) -> Response {
    run_tx(s, "CodeSystem", "lookup", query_to_parameters(q)).await
}
async fn tx_cs_subsumes(
    State(s): State<Arc<AppState>>,
    Query(q): Query<HashMap<String, String>>,
    b: Bytes,
) -> Response {
    parse_tx_post(s, "CodeSystem", "subsumes", q, b).await
}
async fn tx_cs_subsumes_get(
    State(s): State<Arc<AppState>>,
    Query(q): Query<HashMap<String, String>>,
) -> Response {
    run_tx(s, "CodeSystem", "subsumes", query_to_parameters(q)).await
}
