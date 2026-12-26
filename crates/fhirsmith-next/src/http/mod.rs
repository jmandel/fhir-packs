mod body;
mod cache_control;
mod closure;
mod dispatch;
mod duplicates;
mod error;
mod fuzz;
mod negotiate;
mod param_types;
mod params;
mod pool;
mod resources;
mod route;
mod search;
mod serve;
mod uploads;
mod validation;
mod vcl;
pub use validation::{ValidationFactory, ValidationReply, ValidationWorker};

#[cfg(test)]
mod tests;

pub use fuzz::fuzz_surface;
pub(crate) use fuzz::rest_fuzz_http;
pub use pool::activity;
pub use serve::{Connections, serve};

use crate::session::{SessionError, SessionStore};
use axum::{
    Router,
    body::{Body, Bytes},
    extract::State,
    http::{HeaderMap, HeaderName, HeaderValue, Method, Request, StatusCode, header},
    response::{IntoResponse, Response},
};
use closure::closure_request;
use dispatch::{PointTiming, work};
use error::{Error, client_too_busy, queue_full};
use fhirsmith_next::{Catalog, Indexed, View, manifest::Manifest, release::Release};
use negotiate::{
    BodyKind, WireFormat, body_media_type, bytes_response_ct, json_bytes, negotiate_format, ok_as,
    resolve_format, respond, unrouted_body_error, unrouted_xml_body_error,
};
use params::{
    cache_id, decode_parameters, explicit_parameter, parameters, parse_query,
    remove_transport_params,
};
use resources::terminology_capabilities;
use route::Route;
use serde_json::{Value, json};
use std::{
    sync::{
        Arc, RwLock,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};

const CACHE_HEADER: &str = "x-cache-id";
const CACHE_ADDED_HEADER: &str = "x-cache-added";
const ECOSYSTEM_FORWARDED_HEADER: HeaderName =
    HeaderName::from_static("x-fhirsmith-ecosystem-forwarded");
/// Per-layer switches and hit, miss, store, eviction and bypass counts.
pub const REUSE_REPORT_PATH: &str = "/metrics/answer-reuse";
/// The `$closure` tables, concepts and entries kept, and the database's size (when on).
pub const CLOSURE_REPORT_PATH: &str = "/metrics/closure";
/// Liveness probe endpoint (JSON).
pub const HEALTHZ_PATH: &str = "/healthz";
/// Readiness probe endpoint (JSON).
pub const READYZ_PATH: &str = "/readyz";
/// Prometheus text exposition metrics endpoint.
pub const METRICS_PATH: &str = "/metrics";

/// Immutable server-wide configuration shared across all endpoints and per-request snapshots
/// behind a single `Arc`.
#[derive(Clone)]
struct ServerConfig {
    /// The worker threads and the requests waiting for one; shared by every endpoint.
    pool: Arc<pool::Pool>,
    /// Optional per-client concurrency cap for costly requests; shared by every endpoint.
    client_costly: Arc<pool::ClientCostlyLimiter>,
    trust_proxy_headers: bool,
    timeout: Duration,
    max_request_bytes: usize,
    /// Request bodies, read before a request is admitted (`body`); shared by every endpoint.
    bodies: Arc<body::Bodies>,
    max_batch_entries: usize,
    max_too_costly_threshold: usize,
    /// The manifest's `trace` is `request`: `_trace` asks for a trace (fhirsmith_next::trace).
    trace: bool,
    /// `$closure`'s tables, when the manifest turns it on (`fhirsmith_next::closure`)
    closure: Option<Arc<fhirsmith_next::closure::Closure>>,
}

/// Immutable snapshot of a bound endpoint's catalog and cached `TerminologyCapabilities`,
/// swapped atomically on live reload (`SIGHUP`).
struct EndpointSnapshot {
    validator: Option<Arc<dyn ValidationFactory>>,
    catalog: Arc<Catalog>,
    capabilities: Arc<std::sync::OnceLock<Value>>,
}

type EndpointSlot = Arc<RwLock<Arc<EndpointSnapshot>>>;
type EndpointEntry = (Release, Arc<str>, EndpointSlot);
type CapabilitiesWarmTarget = (
    Release,
    Arc<str>,
    Arc<Catalog>,
    Arc<std::sync::OnceLock<Value>>,
);

/// Handle returned by [`router`] to hot-swap R3, R4, R5 and R6 catalogs without dropping
/// active connections or interrupting in-flight requests.
#[derive(Clone)]
pub struct ReloadHandle {
    endpoints: Arc<Vec<EndpointEntry>>,
    reuse: Arc<RwLock<Arc<fhirsmith_next::reuse::Reuse>>>,
    closure_enabled: bool,
    metrics: Arc<fhirsmith_next::metrics::Metrics>,
}

impl ReloadHandle {
    /// The aliases of a project share a single endpoint slot.
    pub fn swap_project(&self, validator: Arc<dyn ValidationFactory>) -> Result<(), String> {
        let (_, _, slot) = self.endpoints.first().ok_or("no endpoint")?;
        let mut current = slot.write().unwrap_or_else(|e| e.into_inner());
        if current
            .validator
            .as_ref()
            .is_none_or(|v| v.release() != validator.release())
        {
            return Err("release change requires restart".into());
        }
        let catalog = validator.catalog();
        *self.reuse.write().unwrap_or_else(|e| e.into_inner()) = catalog.reuse().clone();
        *current = Arc::new(EndpointSnapshot {
            catalog,
            validator: Some(validator),
            capabilities: Default::default(),
        });
        self.metrics.record_reload();
        Ok(())
    }
    /// Atomically replaces the active R3, R4, R5 and R6 catalogs across all bound endpoints and
    /// pre-warms fresh `TerminologyCapabilities` documents for the new catalogs.
    pub fn swap(&self, catalogs: [Arc<Catalog>; 4]) {
        let [r3_catalog, r4_catalog, r5_catalog, r6_catalog] = catalogs;
        let mut to_warm: Vec<CapabilitiesWarmTarget> = Vec::with_capacity(self.endpoints.len());

        // Prepare all new snapshots before taking any write locks so all endpoints flip
        // together and pre-warm TerminologyCapabilities off the request path.
        let mut pending: Vec<(&EndpointSlot, Arc<EndpointSnapshot>)> =
            Vec::with_capacity(self.endpoints.len());
        for (release, base_url, slot) in self.endpoints.iter() {
            let catalog = match release {
                Release::R3 => Arc::clone(&r3_catalog),
                Release::R4 => Arc::clone(&r4_catalog),
                Release::R5 => Arc::clone(&r5_catalog),
                Release::R6 => Arc::clone(&r6_catalog),
            };
            let caps = Arc::new(std::sync::OnceLock::new());
            to_warm.push((
                *release,
                Arc::clone(base_url),
                Arc::clone(&catalog),
                Arc::clone(&caps),
            ));
            let snap = Arc::new(EndpointSnapshot {
                validator: None,
                catalog,
                capabilities: caps,
            });
            pending.push((slot, snap));
        }

        // Pre-compute TerminologyCapabilities before swapping so the first request after
        // SIGHUP does not pay the capabilities build latency.
        for (release, base_url, catalog, caps) in to_warm {
            let view = catalog.view_indexed(Vec::new(), &parameters(vec![]));
            let _ = caps.set(terminology_capabilities(
                &view,
                &base_url,
                release,
                self.closure_enabled,
                release.version_parts().2,
            ));
        }

        for (slot, snap) in pending {
            *slot.write().unwrap_or_else(|e| e.into_inner()) = snap;
        }
        *self.reuse.write().unwrap_or_else(|e| e.into_inner()) = r4_catalog.reuse().clone();
        self.metrics.record_reload();
    }

    /// Records a failed SIGHUP reload attempt in operational metrics.
    pub fn record_reload_error(&self) {
        self.metrics.record_reload_error();
    }

    /// Updates readiness reported by `/readyz` and `/metrics` (e.g., `false` during shutdown).
    pub fn set_ready(&self, ready: bool) {
        self.metrics.set_ready(ready);
    }

    /// Returns the currently active answer-reuse handle (for shutdown reporting).
    pub fn reuse(&self) -> Arc<fhirsmith_next::reuse::Reuse> {
        Arc::clone(&self.reuse.read().unwrap_or_else(|e| e.into_inner()))
    }
}

#[derive(Clone)]
struct App {
    validator: Option<Arc<dyn ValidationFactory>>,
    release: Release,
    catalog: Arc<Catalog>,
    sessions: Arc<SessionStore>,
    base_url: Arc<str>,
    config: Arc<ServerConfig>,
    /// This endpoint's TerminologyCapabilities, made on the first request for it: it reads
    /// only the immutable catalog and the endpoint's base URL (one per bound endpoint).
    capabilities: Arc<std::sync::OnceLock<Value>>,
}

/// Router-bound endpoint state that holds no strong `Arc<Catalog>` outside `live`, so
/// `ReloadHandle::swap` drops the previous generation's catalogs, SQLite edition pools,
/// mmaps, and file descriptors as soon as in-flight requests finish.
#[derive(Clone)]
struct LiveRoute {
    release: Release,
    sessions: Arc<SessionStore>,
    base_url: Arc<str>,
    config: Arc<ServerConfig>,
    live: EndpointSlot,
    metrics: Arc<fhirsmith_next::metrics::Metrics>,
}

impl LiveRoute {
    fn snapshot(&self) -> App {
        self.app(&self.live.read().unwrap_or_else(|e| e.into_inner()))
    }
    fn app(&self, snap: &EndpointSnapshot) -> App {
        App {
            validator: snap.validator.clone(),
            release: self.release,
            catalog: Arc::clone(&snap.catalog),
            sessions: Arc::clone(&self.sessions),
            base_url: Arc::clone(&self.base_url),
            config: Arc::clone(&self.config),
            capabilities: Arc::clone(&snap.capabilities),
        }
    }
}

pub fn router(
    catalogs: [Arc<Catalog>; 4],
    sessions: [Arc<SessionStore>; 4],
    closure: Option<Arc<fhirsmith_next::closure::Closure>>,
    manifest: &Manifest,
) -> (Router, Connections, ReloadHandle) {
    build_router(catalogs, sessions, closure, manifest, None)
}
pub fn project_router(
    v: Arc<dyn ValidationFactory>,
    sessions: Arc<SessionStore>,
    closure: Option<Arc<fhirsmith_next::closure::Closure>>,
    m: &Manifest,
) -> (Router, Connections, ReloadHandle) {
    let catalog = v.catalog();
    build_router(
        std::array::from_fn(|_| catalog.clone()),
        std::array::from_fn(|_| sessions.clone()),
        closure,
        m,
        Some(v),
    )
}
fn build_router(
    catalogs: [Arc<Catalog>; 4],
    sessions: [Arc<SessionStore>; 4],
    closure: Option<Arc<fhirsmith_next::closure::Closure>>,
    manifest: &Manifest,
    validator: Option<Arc<dyn ValidationFactory>>,
) -> (Router, Connections, ReloadHandle) {
    let [r3_catalog, r4_catalog, r5_catalog, r6_catalog] = catalogs;
    let [r3_sessions, r4_sessions, r5_sessions, r6_sessions] = sessions;
    let bodies = Arc::new(body::Bodies::new(
        manifest.max_body_memory_bytes,
        Duration::from_secs(manifest.body_timeout_seconds),
        manifest.body_min_bytes_per_second,
    ));
    let config = Arc::new(ServerConfig {
        pool: Arc::new(pool::Pool::new(manifest.workers, manifest.queue)),
        client_costly: Arc::new(pool::ClientCostlyLimiter::new(
            manifest.max_costly_per_client,
        )),
        trust_proxy_headers: manifest.trust_proxy_headers,
        timeout: Duration::from_secs(manifest.timeout_seconds),
        max_request_bytes: manifest.max_request_bytes,
        bodies: Arc::clone(&bodies),
        max_batch_entries: manifest.max_batch_entries,
        max_too_costly_threshold: manifest.max_too_costly_threshold,
        trace: manifest.trace == "request",
        closure: closure.clone(),
    });
    let root_base_url = manifest
        .public_base_url
        .clone()
        .unwrap_or_else(|| format!("http://{}/r4", manifest.listen));
    let r4_reuse = r4_catalog.reuse().clone();
    let metrics = Arc::new(fhirsmith_next::metrics::Metrics::new(
        vec!["r3", "r4", "r5", "r6"],
        closure.is_some(),
    ));

    let mut router = Router::new();
    let mut endpoints = Vec::new();
    let mut reload_slots = Vec::new();
    let mut default_route = None;
    for (endpoint, release, catalog, endpoint_sessions) in [
        ("/r3", Release::R3, &r3_catalog, &r3_sessions),
        ("/tx/r3", Release::R3, &r3_catalog, &r3_sessions),
        ("/r4", Release::R4, &r4_catalog, &r4_sessions),
        ("/tx/r4", Release::R4, &r4_catalog, &r4_sessions),
        ("/r5", Release::R5, &r5_catalog, &r5_sessions),
        ("/tx/r5", Release::R5, &r5_catalog, &r5_sessions),
        ("/r6", Release::R6, &r6_catalog, &r6_sessions),
        ("/tx/r6", Release::R6, &r6_catalog, &r6_sessions),
    ] {
        let project_path;
        let endpoint = if let Some(v) = &validator {
            project_path = format!("/{}", v.release().to_ascii_lowercase());
            if endpoint
                != (if project_path == "/r4b" {
                    "/r4"
                } else {
                    &project_path
                })
            {
                continue;
            }
            project_path.as_str()
        } else {
            endpoint
        };
        // public_base_url is the historical external R4 endpoint. Retain any proxy mount.
        let prefix = root_base_url
            .strip_suffix("/tx/r4")
            .or_else(|| root_base_url.strip_suffix("/r4"));
        let base_url: Arc<str> = if let Some(prefix) = prefix {
            format!("{prefix}{endpoint}")
        } else if endpoint == "/r4" {
            root_base_url.clone()
        } else {
            format!("{root_base_url}{endpoint}")
        }
        .into();
        let slot = Arc::new(RwLock::new(Arc::new(EndpointSnapshot {
            validator: validator.clone(),
            catalog: Arc::clone(catalog),
            capabilities: Arc::default(),
        })));
        let live_route = LiveRoute {
            release,
            sessions: Arc::clone(endpoint_sessions),
            base_url: Arc::clone(&base_url),
            config: Arc::clone(&config),
            live: Arc::clone(&slot),
            metrics: Arc::clone(&metrics),
        };
        reload_slots.push((release, base_url, slot));
        endpoints.push(live_route.snapshot());
        if validator.is_some() {
            default_route = Some(live_route.clone());
        }
        router = router
            .route(
                &format!("{endpoint}/{{*remaining}}"),
                axum::routing::any(live_request).with_state(live_route.clone()),
            )
            .route(
                &format!("{endpoint}/"),
                axum::routing::any(live_request).with_state(live_route),
            )
            .route(endpoint, axum::routing::any(redirect));
    }
    let _ = make_capabilities(endpoints);
    if let Some(closure) = closure.clone() {
        // the closure tables' totals (FHIRsmith shows them on its home page)
        router = router.route(
            CLOSURE_REPORT_PATH,
            axum::routing::get(move || {
                let closure = closure.clone();
                async move {
                    match tokio::task::spawn_blocking(move || closure.totals()).await {
                        Ok(Ok(totals)) => respond(StatusCode::OK, totals),
                        Ok(Err(error)) => Error::from(error).into_response(),
                        Err(_) => Error::worker_failed().into_response(),
                    }
                }
            }),
        );
    }
    let live_reuse = Arc::new(RwLock::new(r4_reuse));
    let metrics_reuse = Arc::clone(&live_reuse);
    router = router.route(
        REUSE_REPORT_PATH,
        axum::routing::get(move || {
            let reuse = Arc::clone(&metrics_reuse.read().unwrap_or_else(|e| e.into_inner()));
            async move { respond(StatusCode::OK, reuse.report()) }
        }),
    );
    let health_metrics = Arc::clone(&metrics);
    router = router.route(
        HEALTHZ_PATH,
        axum::routing::get(move || {
            let m = Arc::clone(&health_metrics);
            async move {
                bytes_response_ct(
                    StatusCode::OK,
                    "application/json; charset=utf-8",
                    json_bytes(&m.healthz_json()),
                )
            }
        }),
    );
    let ready_metrics = Arc::clone(&metrics);
    let project_release = validator.as_ref().map(|v| v.release().to_ascii_lowercase());
    router = router.route(
        READYZ_PATH,
        axum::routing::get(move || {
            let m = Arc::clone(&ready_metrics);
            let project_release = project_release.clone();
            async move {
                let (ready, mut payload) = m.readyz_json();
                if let Some(r) = project_release {
                    payload["releases"] = json!([r]);
                    payload["endpoints"] = json!([format!("/{r}"), "/tx", format!("/tx/{r}")]);
                }
                let status = if ready {
                    StatusCode::OK
                } else {
                    StatusCode::SERVICE_UNAVAILABLE
                };
                bytes_response_ct(
                    status,
                    "application/json; charset=utf-8",
                    json_bytes(&payload),
                )
            }
        }),
    );
    let prom_metrics = Arc::clone(&metrics);
    let prom_closure = closure.clone();
    router = router.route(
        METRICS_PATH,
        axum::routing::get(move || {
            let m = Arc::clone(&prom_metrics);
            let c = prom_closure.clone();
            async move {
                let closure_snap = match c {
                    Some(store) => tokio::task::spawn_blocking(move || store.totals())
                        .await
                        .ok()
                        .and_then(Result::ok)
                        .and_then(|v| fhirsmith_next::metrics::closure_snapshot_from_totals(&v)),
                    None => None,
                };
                let body = m.render_prometheus(closure_snap, pool::activity().1);
                bytes_response_ct(
                    StatusCode::OK,
                    fhirsmith_next::metrics::PROMETHEUS_CONTENT_TYPE,
                    Bytes::from(body),
                )
            }
        }),
    );
    let connections = Connections {
        bodies,
        max_request_bytes: manifest.max_request_bytes,
        idle: Duration::from_secs(manifest.connection_idle_seconds),
        max_connections: manifest.max_connections,
    };
    let router = router.fallback(move |request: Request<Body>| {
        let route = default_route.clone();
        async move {
            if let Some(r) = route {
                return validation::alias(r, request).await;
            }
            if vcl::is_vcl(&request) {
                return vcl::answer(&request);
            }
            let format = negotiate_format(request.uri().query(), None, request.headers())
                .unwrap_or(WireFormat::DEFAULT_JSON);
            Error::new(404, "not-found", "Unknown endpoint").into_response_as(format, Release::R4)
        }
    });
    let reload = ReloadHandle {
        endpoints: Arc::new(reload_slots),
        reuse: live_reuse,
        closure_enabled: closure.is_some(),
        metrics,
    };
    (router, connections, reload)
}

fn version(app: &App) -> (&'static str, &'static str, &'static str) {
    // R4B shares R4 TX conversions but has its own endpoint identity.
    if app.validator.as_ref().is_some_and(|v| v.release() == "R4B") {
        ("4.3", "4.3.0", "R4B")
    } else {
        app.release.version_parts()
    }
}

struct CancelOnDrop(Arc<AtomicBool>);
impl Drop for CancelOnDrop {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Relaxed);
    }
}

async fn live_request(State(route): State<LiveRoute>, req: Request<Body>) -> Response {
    let operation =
        fhirsmith_next::metrics::classify_operation(req.method(), req.uri().path(), route.release);
    let _in_flight = route.metrics.track_in_flight();
    let snap = route.live.read().unwrap_or_else(|e| e.into_inner()).clone();
    let app = route.app(&snap);
    let response = if let Some(v) = &snap.validator {
        validation::dispatch(app, v.clone(), req).await
    } else {
        request(State(app), req).await
    };
    route
        .metrics
        .record_request(route.release, operation, response.status().as_u16());
    response
}

async fn request(State(app): State<App>, request: Request<Body>) -> Response {
    request_with_cors(app, request, None).await
}
async fn request_with_cors(
    app: App,
    request: Request<Body>,
    validation: Option<(Arc<dyn ValidationFactory>, Option<String>)>,
) -> Response {
    let validating = validation.is_some();
    static REQUESTS: AtomicU64 = AtomicU64::new(0);
    let request_id = format!("tx-{}", REQUESTS.fetch_add(1, Ordering::Relaxed) + 1);
    let preflight = request.method() == Method::OPTIONS;
    let has_cache_id_header = !preflight
        && request
            .headers()
            .get_all(CACHE_HEADER)
            .iter()
            .any(|v| !v.as_bytes().is_empty());
    let cache_added = Arc::new(AtomicBool::new(false));
    let allow_headers = request
        .headers()
        .get(header::ACCESS_CONTROL_REQUEST_HEADERS)
        .cloned();
    let mut response = if preflight {
        // the cors middleware's preflight answer (server.js, cors defaults)
        let mut response = StatusCode::NO_CONTENT.into_response();
        let headers = response.headers_mut();
        headers.insert(
            header::ACCESS_CONTROL_ALLOW_METHODS,
            HeaderValue::from_static("GET,HEAD,PUT,PATCH,POST,DELETE"),
        );
        if let Some(allow) = allow_headers {
            headers.insert(header::ACCESS_CONTROL_ALLOW_HEADERS, allow);
            headers.insert(
                header::VARY,
                HeaderValue::from_static("Access-Control-Request-Headers"),
            );
        }
        response
    } else if let Some((v, typed)) = validation {
        validation::validate_request(app, v, typed, request).await
    } else {
        handle_request(app, request, Arc::clone(&cache_added)).await
    };
    let headers = response.headers_mut();
    headers.insert(
        header::ACCESS_CONTROL_ALLOW_ORIGIN,
        HeaderValue::from_static("*"),
    );
    if !preflight {
        headers.insert(
            header::ACCESS_CONTROL_EXPOSE_HEADERS,
            HeaderValue::from_static(if validating {
                "X-FHIR-Valid, X-FHIR-Complete, X-FHIR-Duration-Ms"
            } else {
                "X-Copyright-Statement, X-Cache-Added"
            }),
        );
        if has_cache_id_header {
            headers.insert(
                CACHE_ADDED_HEADER,
                if cache_added.load(Ordering::Relaxed) {
                    HeaderValue::from_static("true")
                } else {
                    HeaderValue::from_static("false")
                },
            );
        }
        if let Ok(id) = HeaderValue::from_str(&request_id) {
            headers.insert("x-request-id", id);
        }
    }
    response
}

/// `/r4` without the slash: FHIRsmith redirects to the endpoint's root (tx/tx.js).
async fn redirect(request: Request<Body>) -> Response {
    let location = format!("{}/", request.uri().path());
    let mut response = StatusCode::MOVED_PERMANENTLY.into_response();
    if let Ok(location) = HeaderValue::from_str(&location) {
        response.headers_mut().insert(header::LOCATION, location);
    }
    response
}

/// Upstream `eb687db2` (`tx/tx.js` `refuseUnknownCache`): a POST or PUT to a tx endpoint
/// carrying a single `X-Cache-Id` that this endpoint does not currently hold (never issued,
/// closed, or expired) is answered 404 `cache-id-unknown` before the body is read or parsed.
/// `$cache-control`, `$closure`, GET/HEAD, and headers with multiple/comma-separated ids (or
/// malformed/overlong values) are left to the operation.
fn refuse_unknown_cache(app: &App, parts: &axum::http::request::Parts) -> Option<Response> {
    if !matches!(parts.method, Method::POST | Method::PUT) {
        return None;
    }
    let mut values = parts.headers.get_all(CACHE_HEADER).iter();
    let first = values.next()?;
    // Multiple X-Cache-Id headers -> Node joins with ", " -> contains ',' -> left to operation.
    if values.next().is_some() {
        return None;
    }
    let Ok(cache_id) = first.to_str() else {
        return None;
    };
    if cache_id.is_empty() || cache_id.contains(',') || cache_id.len() > 128 {
        return None;
    }
    let path = parts.uri.path();
    let trimmed = path.strip_suffix('/').unwrap_or(path);
    if let Some(last) = trimmed.rsplit('/').next()
        && (last.eq_ignore_ascii_case("$cache-control") || last.eq_ignore_ascii_case("$closure"))
    {
        return None;
    }
    match app.sessions.check_active(cache_id) {
        Ok(()) => None,
        Err(error @ (SessionError::Unknown | SessionError::Expired | SessionError::Closed)) => {
            // Upstream `eb687db2` (`tx/tx.js` `refuseUnknownCache`) intentionally always
            // responds with `application/fhir+json` before format negotiation or body parsing.
            Some(
                Error::from_session(error, cache_id, &parts.headers)
                    .into_response_as(WireFormat::DEFAULT_JSON, app.release),
            )
        }
        Err(_) => None,
    }
}

/// Result of checking the optional per-client costly request concurrency cap.
enum CostlyPermit {
    Allowed(Option<pool::ClientCostlyGuard>),
    TooBusy,
}

/// Acquire the per-client costly request guard when enabled.
fn acquire_client_costly(app: &App, parts: &axum::http::request::Parts) -> CostlyPermit {
    if !app.config.client_costly.enabled() {
        return CostlyPermit::Allowed(None);
    }
    let Some(ip) = client_ip(parts, app.config.trust_proxy_headers) else {
        return CostlyPermit::Allowed(None);
    };
    match app.config.client_costly.acquire(ip) {
        Some(guard) => CostlyPermit::Allowed(Some(guard)),
        None => CostlyPermit::TooBusy,
    }
}

/// Wait for a worker pool ticket up to `deadline`, mapping worker failure and timeout to `Error`.
async fn await_pool_with_deadline<T>(
    deadline: Instant,
    answer: pool::Ticket<T>,
) -> Result<T, Error> {
    match tokio::time::timeout_at(deadline.into(), answer).await {
        Ok(Ok(value)) => Ok(value),
        Ok(Err(pool::Failed)) => Err(Error::worker_failed()),
        Err(_) => Err(Error::timeout()),
    }
}

/// Wait for a worker pool ticket for up to `timeout`.
async fn await_pool_timeout<T>(timeout: Duration, answer: pool::Ticket<T>) -> Result<T, Error> {
    await_pool_with_deadline(Instant::now() + timeout, answer).await
}

/// tx/tx.js parses a POST or PUT body before any route is chosen, so a path it does not serve
/// still refuses an unreadable JSON/XML body or duplicate JSON property. Offloads non-empty
/// body parsing off the Tokio reactor thread onto `app.config.pool`.
async fn check_unrouted_body(
    app: &App,
    route_err: Error,
    body_kind: BodyKind,
    headers: HeaderMap,
    body: Body,
    format: WireFormat,
) -> Response {
    let release = app.release;
    let Ok((bytes, held)) =
        body::read(&app.config.bodies, app.config.max_request_bytes, body).await
    else {
        return route_err.into_response_as(format, release);
    };
    let empty = match body_kind {
        BodyKind::Json => bytes.is_empty(),
        BodyKind::Xml => bytes.iter().all(u8::is_ascii_whitespace),
        BodyKind::Form => return route_err.into_response_as(format, release),
    };
    if empty {
        return route_err.into_response_as(format, release);
    }
    let class = if bytes.len() >= duplicates::UPLOAD_BYTES {
        pool::Class::Costly
    } else {
        pool::Class::Quick
    };
    let Ok(answer) = app.config.pool.run(class, move || {
        let _held = held;
        match body_kind {
            BodyKind::Json => unrouted_body_error(&bytes, &headers),
            BodyKind::Xml => unrouted_xml_body_error(&bytes, release),
            BodyKind::Form => None,
        }
    }) else {
        return queue_full(format, release);
    };
    match await_pool_timeout(app.config.timeout, answer).await {
        Ok(Some(body_err)) => body_err.into_response_as(format, release),
        Ok(None) => route_err.into_response_as(format, release),
        Err(error) => error.into_response_as(format, release),
    }
}

async fn handle_request(
    app: App,
    request: Request<Body>,
    cache_added: Arc<AtomicBool>,
) -> Response {
    let (mut parts, body) = request.into_parts();
    // Express answers HEAD with the GET route, without the body
    if parts.method == Method::HEAD {
        parts.method = Method::GET;
    }
    let release = app.release;
    if let Some(response) = refuse_unknown_cache(&app, &parts) {
        return response;
    }
    let body_kind = if matches!(parts.method, Method::POST | Method::PUT) {
        match body_media_type(&parts.method, &parts.headers) {
            Ok(kind) => Some(kind),
            Err(error) => {
                let format = negotiate_format(parts.uri.query(), None, &parts.headers)
                    .unwrap_or(WireFormat::DEFAULT_JSON);
                return error.into_response_as(format, release);
            }
        }
    } else {
        None
    };
    // Negotiate response format early for non-form requests (form POSTs may specify `_format`
    // in the body, so their negotiation runs right after reading the form body).
    let early_format = if body_kind != Some(BodyKind::Form) {
        match negotiate_format(parts.uri.query(), None, &parts.headers) {
            Ok(format) => Some(format),
            Err(error) => return error.into_response_as(WireFormat::DEFAULT_JSON, release),
        }
    } else {
        None
    };
    let fallback_format = early_format.unwrap_or(WireFormat::DEFAULT_JSON);
    // tx/tx.js checks the query's values first, whatever the path: a withdrawn cache-id
    // parameter, or a value of the wrong kind for a parameter the operations know
    if let Err(error) =
        param_types::query_type_issue(&parse_query(parts.uri.query().unwrap_or_default()))
    {
        return error.into_response_as(fallback_format, release);
    }
    let parsed = Route::parse(&parts.method, parts.uri.path(), app.release).and_then(|route| {
        if matches!(route, Route::Closure) && app.config.closure.is_none() {
            return Err(Error::new(
                501,
                "not-supported",
                "This server does not support $closure (it has to be turned on by the administrator)",
            ));
        }
        Ok(route)
    });
    let route = match parsed {
        Ok(Route::Closure) => {
            return closure_request(app, parts, body_kind, early_format, body).await;
        }
        Ok(Route::Root) => {
            let text = format!("FHIR Terminology Server - FHIR v{}", version(&app).0);
            return ok_as(
                json!({"resourceType":"OperationOutcome","issue":[{
                    "severity":"information","code":"informational","details":{"text":text},"diagnostics":text}]}),
                fallback_format,
                release,
            );
        }
        Ok(route) => route,
        Err(error) if matches!(body_kind, Some(BodyKind::Json | BodyKind::Xml)) => {
            return check_unrouted_body(
                &app,
                error,
                body_kind.expect("matched Some"),
                parts.headers,
                body,
                fallback_format,
            )
            .await;
        }
        Err(error) => return error.into_response_as(fallback_format, release),
    };
    let timed = matches!(
        route,
        Route::Operation {
            kind: "CodeSystem",
            operation: "lookup" | "subsumes" | "validate-code",
            ..
        }
    ) && parts
        .headers
        .get("x-fhirsmith-timing")
        .is_some_and(|value| value == "1");
    if parts.method != Method::POST && route.operation() == Some("batch-validate-code") {
        let err = Error::new(
            405,
            "not-supported",
            format!("Method {} is not supported", parts.method),
        );
        let mut response = if matches!(body_kind, Some(BodyKind::Json | BodyKind::Xml)) {
            check_unrouted_body(
                &app,
                err,
                body_kind.expect("matched Some"),
                parts.headers,
                body,
                fallback_format,
            )
            .await
        } else {
            err.into_response_as(fallback_format, release)
        };
        if response.status() == StatusCode::METHOD_NOT_ALLOWED {
            response
                .headers_mut()
                .insert(header::ALLOW, HeaderValue::from_static("POST"));
        }
        return response;
    }
    // The body is read before the request is queued, under its own limits (`body`): a
    // client sending one slowly holds no worker or queue place. Its memory stays reserved
    // until the request ends.
    let body_at = timed.then(Instant::now);
    let (body, body_memory) = if parts.method == Method::POST {
        match body::read(&app.config.bodies, app.config.max_request_bytes, body).await {
            Ok(read) => read,
            Err(error) => return error.into_response_as(fallback_format, release),
        }
    } else {
        (Bytes::new(), None)
    };
    let body_time = body_at.map(|at| at.elapsed());
    let format = match resolve_format(early_format, &parts, &body) {
        Ok(format) => format,
        Err(error) => return error.into_response_as(WireFormat::DEFAULT_JSON, release),
    };
    // What the request carries decides its class (`pool`), before its body is parsed on the
    // reactor thread: a large body is immediately `Costly` (and checked for `too_deep` inside
    // `work` on `app.config.pool`), and any JSON `"url"` parse needed to classify
    // `ValueSet/$validate-code` is offloaded onto `app.config.pool` along with its `too_deep`
    // check so no CPU-heavy JSON scanning or parsing runs on Tokio async worker threads.
    let class = if body.len() >= duplicates::UPLOAD_BYTES {
        pool::Class::Costly
    } else {
        let mut query = parse_query(parts.uri.query().unwrap_or_default());
        let carried: &[u8] = if body_kind == Some(BodyKind::Form) {
            let mut pairs = parse_query(&String::from_utf8_lossy(&body));
            pairs.append(&mut query);
            query = pairs;
            b""
        } else {
            &body
        };
        match route.classify_cheap(&query, carried, body_kind == Some(BodyKind::Json), |url| {
            fhirsmith_next::engine::costly_value_set(&app.catalog, url)
        }) {
            Some(true) => pool::Class::Costly,
            Some(false) => pool::Class::Quick,
            None => {
                let bytes = body.clone();
                let catalog = app.catalog.clone();
                let Ok(answer) = app.config.pool.run(pool::Class::Quick, move || {
                    if let Some(at) = fhirsmith_next::json_deep::too_deep(&bytes) {
                        return Err(negotiate::invalid_json(
                            fhirsmith_next::json_deep::too_deep_message(&bytes, at),
                        ));
                    }
                    let costly = fhirsmith_next::json_deep::from_slice::<Value>(&bytes).is_ok_and(
                        |payload| {
                            explicit_parameter(&payload, "url").is_some_and(|url| {
                                fhirsmith_next::engine::costly_value_set(&catalog, url)
                            })
                        },
                    );
                    Ok(costly)
                }) else {
                    return queue_full(format, release);
                };
                match await_pool_timeout(app.config.timeout, answer).await {
                    Ok(Ok(true)) => pool::Class::Costly,
                    Ok(Ok(false)) => pool::Class::Quick,
                    Ok(Err(error)) | Err(error) => return error.into_response_as(format, release),
                }
            }
        }
    };
    let client_costly_guard = if class == pool::Class::Costly {
        match acquire_client_costly(&app, &parts) {
            CostlyPermit::Allowed(guard) => guard,
            CostlyPermit::TooBusy => return client_too_busy(format, release),
        }
    } else {
        None
    };
    let deadline = Instant::now() + app.config.timeout;
    let cancel = CancelOnDrop(Arc::new(AtomicBool::new(false)));
    let cancelled = cancel.0.clone();
    let queued_at = timed.then(Instant::now);
    let pool = app.config.pool.clone();
    let job = move || {
        let _held = (body_memory, client_costly_guard);
        if cancelled.load(Ordering::Relaxed) || Instant::now() >= deadline {
            return Err(Error::timeout());
        }
        let timing = queued_at.map(|at| PointTiming {
            queue: at.elapsed(),
            body: body_time.unwrap_or_default(),
            ..PointTiming::default()
        });
        work(
            &app,
            (parts, route, body_kind, format),
            body,
            (deadline, cancelled),
            timing,
            cache_added,
        )
    };
    let Ok(answer) = pool.run(class, job) else {
        return queue_full(format, release);
    };
    let result = await_pool_with_deadline(deadline, answer).await;
    drop(cancel);
    match result {
        Ok(Ok(response)) => response,
        Ok(Err(error)) | Err(error) => error.into_response_as(format, release),
    }
}

/// The client a per-client limit counts a request against: the connection's peer, or behind
/// a trusted reverse proxy (`trust_proxy_headers`) the last `X-Forwarded-For` entry, the
/// address that proxy appended (earlier entries are the client's to write). A last entry
/// that is not an address: the peer.
fn client_ip(parts: &axum::http::request::Parts, trust_proxy: bool) -> Option<std::net::IpAddr> {
    let peer = parts.extensions.get::<serve::ClientIp>().map(|c| c.0);
    if !trust_proxy {
        return peer;
    }
    let forwarded = parts
        .headers
        .get_all("x-forwarded-for")
        .iter()
        .next_back()
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.rsplit(',').next())
        .and_then(|last| last.trim().parse::<std::net::IpAddr>().ok());
    forwarded.or(peer)
}

/// Each endpoint's TerminologyCapabilities, made on a thread of its own at start, so that the
/// first request for it does not make it (one that comes first waits for it).
fn make_capabilities(endpoints: Vec<App>) -> Option<std::thread::JoinHandle<()>> {
    std::thread::Builder::new()
        .name("capabilities".into())
        .spawn(move || {
            for app in endpoints {
                let view = app.catalog.view_indexed(Vec::new(), &parameters(vec![]));
                capabilities(&app, &view);
            }
        })
        .ok()
}

/// The endpoint's TerminologyCapabilities (`App::capabilities`); a read or search view has
/// no request resources, so the statement is the same for every request.
fn capabilities<'a>(app: &'a App, view: &View) -> &'a Value {
    // (kept as a copy: a copy is laid out in the order it is written out, which the value
    // as built, its lists made among other work, is not: served in 0.56 ms, not 0.65)
    app.capabilities.get_or_init(|| {
        terminology_capabilities(
            view,
            &app.base_url,
            app.release,
            app.config.closure.is_some(),
            version(app).2,
        )
        .clone()
    })
}
