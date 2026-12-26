//! Worker-thread request dispatch (`work`, `run`), instance binding, tracing, and timing headers.
use super::{
    App, CACHE_HEADER, ECOSYSTEM_FORWARDED_HEADER, Error,
    cache_control::cache_control,
    capabilities, duplicates,
    negotiate::{
        BodyKind, WireFormat, body_response_ct, bytes_response_ct, catalog_response_as, json_bytes,
        ok_as, parse_xml_body, scan_checked_json_body,
    },
    params::{
        self, cache_id, decode_parameters, param_entries, parameters, parse_query,
        remove_transport_params, supplied_uploads,
    },
    resources::{capability_statement, read},
    route::Route,
    search::{self, search_body},
    uploads, version,
};
use axum::{
    body::Bytes,
    http::{HeaderMap, HeaderValue, Method, StatusCode, header},
    response::Response,
};
use fhirsmith_next::{Indexed, ParameterIndex, engine, release::Release};
use serde_json::{Value, json};
use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

#[derive(Default)]
pub(super) struct PointTiming {
    pub(super) queue: Duration,
    pub(super) body: Duration,
    pub(super) dispatch: Duration,
    pub(super) serialize: Duration,
    pub(super) execute: Duration,
    pub(super) edition: fhirsmith_next::timing::EditionTiming,
}

impl PointTiming {
    pub(super) fn header(&self, total: Duration) -> HeaderValue {
        let ms = |dur: Duration| dur.as_secs_f64() * 1_000.;
        HeaderValue::from_str(&format!(
            "queue;dur={:.3}, body;dur={:.3}, dispatch;dur={:.3}, work;dur={:.3}, execute;dur={:.3}, edition;dur={:.3}, open;dur={:.3}, resolve;dur={:.3}, probe;dur={:.3}, serialize;dur={:.3}",
            ms(self.queue), ms(self.body), ms(self.dispatch),
            ms(total.saturating_sub(self.serialize)), ms(self.execute), ms(self.edition.checkout), ms(self.edition.open), ms(self.edition.resolve), ms(self.edition.probe), ms(self.serialize),
        ))
        .expect("numeric timing fields are valid HTTP headers")
    }
}

/// `_trace` of the query (JS reads its first value); every `_trace` is removed.
fn take_trace_query(query: &mut Vec<(String, String)>) -> Option<fhirsmith_next::trace::Mode> {
    let mode = query
        .iter()
        .find(|(name, _)| name == "_trace")
        .and_then(|(_, value)| fhirsmith_next::trace::Mode::parse(value));
    query.retain(|(name, _)| name != "_trace");
    mode
}

/// `_trace` of a Parameters body, removed: `valueString`, `valueCode` or `valueBoolean`.
fn take_trace_parameter(payload: &mut Value) -> Option<fhirsmith_next::trace::Mode> {
    let entries = payload.get_mut("parameter")?.as_array_mut()?;
    let mode = entries
        .iter()
        .find(|p| p["name"] == "_trace")
        .and_then(|p| {
            ["valueString", "valueCode", "valueBoolean"]
                .iter()
                .find_map(|k| p.get(*k))
                .and_then(|v| match v {
                    Value::Bool(b) => Some(b.to_string()),
                    Value::String(s) => Some(s.clone()),
                    _ => None,
                })
                .and_then(|v| fhirsmith_next::trace::Mode::parse(&v))
        });
    entries.retain(|p| p["name"] != "_trace");
    mode
}

/// The path within the endpoint, as the trace's root span names it (`/ValueSet/$expand`).
pub(super) fn endpoint_path(path: &str) -> &str {
    let path = path.strip_prefix("/tx").unwrap_or(path);
    path.strip_prefix("/r3")
        .or_else(|| path.strip_prefix("/r4"))
        .or_else(|| path.strip_prefix("/r5"))
        .or_else(|| path.strip_prefix("/r6"))
        .unwrap_or(path)
}

/// What `run` needs to start a request's trace.
pub(super) struct TraceRequest {
    /// the manifest enables traces
    pub(super) enabled: bool,
    /// `_trace` of the query
    pub(super) mode: Option<fhirsmith_next::trace::Mode>,
    pub(super) at: Instant,
    pub(super) method: Method,
    pub(super) uri: axum::http::Uri,
}

impl TraceRequest {
    pub(super) fn begin(&self, mode: fhirsmith_next::trace::Mode) {
        fhirsmith_next::trace::begin(
            mode,
            self.at,
            self.method.as_str(),
            endpoint_path(self.uri.path()),
            &self.uri.to_string(),
        );
    }
}

/// The expansion size limit `$expand` reads (`__Too-Costly-Threshold`, from the
/// `X-Too-Costly-Threshold` header or the request's own parameters, else 10,000) held to
/// `bound` (`max_too_costly_threshold`; 0: no bound). A value that is not a number is left
/// for the engine to refuse.
pub(super) fn bound_too_costly_threshold(payload: &mut Value, bound: usize) {
    /// The engine's limit when none is asked for (`engine::expand`).
    const DEFAULT_LIMIT: usize = 10_000;
    const NAME: &str = "__Too-Costly-Threshold";
    if bound == 0 {
        return;
    }
    let Some(entries) = payload["parameter"].as_array_mut() else {
        if bound < DEFAULT_LIMIT && payload.is_object() {
            payload["parameter"] = json!([{"name":NAME,"valueInteger":bound}]);
        }
        return;
    };
    let mut found = false;
    for entry in entries.iter_mut().filter(|entry| entry["name"] == NAME) {
        found = true;
        let Some(object) = entry.as_object_mut() else {
            continue;
        };
        for (key, value) in object.iter_mut() {
            if !key.starts_with("value") {
                continue;
            }
            let asked = value
                .as_u64()
                .or_else(|| value.as_str().and_then(|s| s.parse().ok()));
            if asked.is_some_and(|asked| asked > bound as u64) {
                *value = if value.is_string() {
                    bound.to_string().into()
                } else {
                    bound.into()
                };
            }
        }
    }
    if !found && bound < DEFAULT_LIMIT {
        entries.push(json!({"name":NAME,"valueInteger":bound}));
    }
}

/// How a request body was read before its request was routed: a JSON operation's in full
/// (`uploads::prepare`), else checked for duplicate properties with where its large uploads
/// are (`duplicates::check`), or an XML body already parsed into canonical FHIR JSON.
enum BodyRead {
    Scanned(Vec<(usize, std::ops::Range<usize>)>),
    Prepared(uploads::Prepared),
    Xml(Option<Value>),
    Search(Vec<(String, search::Param)>),
}

/// A request on a worker thread (`pool`): its body read as the operation reads it, then
/// answered (`run`).
pub(super) fn work(
    app: &App,
    (parts, route, body_kind, format): (
        axum::http::request::Parts,
        Route,
        Option<BodyKind>,
        WireFormat,
    ),
    body: Bytes,
    (deadline, cancelled): (Instant, Arc<AtomicBool>),
    mut timing: Option<PointTiming>,
    cache_added: Arc<AtomicBool>,
) -> Result<Response, Error> {
    let work_at = timing.is_some().then(Instant::now);
    // (the trace's clock: when the worker took the request)
    let taken_at = Instant::now();
    let mut query = parse_query(parts.uri.query().unwrap_or_default());
    let trace_mode = if app.config.trace {
        take_trace_query(&mut query)
    } else {
        None
    };
    // tx/tx.js: a JSON body with a property twice in an object is refused, before any route
    // (the same reading finds where its large tx-resources are: `uploads`)
    // (an operation's body is read here, once: `uploads::prepare`, which finds a property
    // given twice as it reads; one it is not sure of is checked and read as before)
    let mut body_read = BodyRead::Scanned(Vec::new());
    if body_kind == Some(BodyKind::Json) {
        if matches!(route, Route::Operation { .. }) && app.release != Release::R3 {
            let has_cache_header = parts.headers.contains_key(CACHE_HEADER);
            match uploads::prepare_fast(&app.catalog, &body, has_cache_header) {
                Ok(prepared) => body_read = BodyRead::Prepared(prepared),
                Err(uploads::PrepareError::TooDeep(at)) => {
                    return Err(Error::new(
                        400,
                        "invalid",
                        fhirsmith_next::json_deep::too_deep_message(&body, at),
                    ));
                }
                Err(uploads::PrepareError::Fallback) => {
                    body_read = BodyRead::Scanned(scan_checked_json_body(&body, &parts.headers)?);
                }
            }
        } else {
            body_read = BodyRead::Scanned(scan_checked_json_body(&body, &parts.headers)?);
        }
    } else if body_kind == Some(BodyKind::Xml) && !matches!(route, Route::Search { .. }) {
        body_read = BodyRead::Xml(parse_xml_body(&body, app.release)?);
    }
    // a search posted to `_search` reads its parameters from the query and the body
    // (tx/workers/search.js extractParams, FHIRsmith 865f1b35)
    let body = if matches!(route, Route::Search { .. }) && parts.method == Method::POST {
        body_read = BodyRead::Search(search::posted_search_parameters(
            body_kind,
            &body,
            app.release,
            &query,
        )?);
        query.clear();
        Bytes::new()
    } else {
        body
    };
    // a form body is read as FHIRsmith reads it, as parameters that win over the query's
    let body = if body_kind == Some(BodyKind::Form) {
        let mut pairs = parse_query(&String::from_utf8_lossy(&body));
        pairs.append(&mut query);
        query = pairs;
        Bytes::new()
    } else {
        body
    };
    let _trace = fhirsmith_next::trace::scope();
    let traced = TraceRequest {
        enabled: app.config.trace,
        mode: trace_mode,
        at: taken_at,
        method: parts.method.clone(),
        uri: parts.uri.clone(),
    };
    let scope = fhirsmith_next::edition::typed::RequestScope::start(
        parts.headers.contains_key("x-fhirsmith-provider"),
    );
    let statements_scope = fhirsmith_next::client_statements::Scope::start();
    let result = run(
        app,
        route,
        query,
        parts.headers,
        (body, body_read),
        format,
        (deadline, cancelled),
        timing.as_mut(),
        traced,
        &cache_added,
    )
    .map_err(Error::with_trace);
    let statements = statements_scope.statements();
    let mut response = match result {
        Ok(response) => response,
        Err(error) if !statements.is_empty() => error.into_response_as(format, app.release),
        Err(error) => return Err(error),
    };
    for stmt in statements {
        if let Ok(val) =
            HeaderValue::from_str(&fhirsmith_next::client_statements::header_value(stmt))
        {
            response
                .headers_mut()
                .append(fhirsmith_next::client_statements::HEADER_NAME, val);
        }
    }
    if let (Some(timing), Some(at)) = (timing, work_at) {
        response
            .headers_mut()
            .insert("server-timing", timing.header(at.elapsed()));
    }
    if let Some(report) = scope.report()
        && let Ok(val) = report.parse()
    {
        response.headers_mut().insert("x-fhirsmith-provider", val);
    }
    Ok(response)
}

#[expect(
    clippy::too_many_arguments,
    reason = "one argument per part of the request; a struct would only rename them"
)]
fn run(
    app: &App,
    route: Route,
    query: Vec<(String, String)>,
    headers: HeaderMap,
    (body, body_read): (Bytes, BodyRead),
    format: WireFormat,
    control: (Instant, Arc<AtomicBool>),
    mut timing: Option<&mut PointTiming>,
    traced: TraceRequest,
    cache_added: &AtomicBool,
) -> Result<Response, Error> {
    if let Some(mode) = traced.mode {
        traced.begin(mode);
    }
    let release = app.release;
    let (deadline, cancelled) = control;
    if matches!(route, Route::CacheControl) {
        let mode = query
            .iter()
            .find(|(name, _)| name == "mode")
            .map(|(_, value)| value.as_str());
        let filtered = query
            .iter()
            .filter(|(name, _)| name != "mode")
            .cloned()
            .collect::<Vec<_>>();
        let mut payload = match body_read {
            BodyRead::Xml(xml_body) => {
                params::parameters_of(&filtered, &headers, xml_body, "cache-control")?
            }
            _ => decode_parameters(&filtered, &headers, body, "cache-control")?,
        };
        if release == Release::R3 {
            fhirsmith_next::release::parameters_to_r5(&mut payload, Release::R3);
        }
        return cache_control(
            &app.catalog,
            &app.sessions,
            &headers,
            payload,
            mode,
            format,
            release,
        );
    }
    let snapshot = |id: &str,
                    uploads: &mut [crate::session::Upload<'_>]|
     -> Result<crate::session::Snapshot<Arc<Indexed>>, Error> {
        app.sessions
            .snapshot(
                id,
                uploads,
                |key| app.catalog.session_index(key),
                |digest, bytes, value| app.catalog.index_session(digest, bytes, value),
            )
            .map_err(|error| Error::from_session(error, id, &headers))
    };
    let Some(operation) = route.operation() else {
        let payload = parameters(vec![]);
        let resources = Vec::new();
        // a read or a search does not use a cache (tx/workers/read.js, search.js)
        let view = app
            .catalog
            .view_indexed(resources, &payload)
            .with_control(deadline, cancelled);
        return match route {
            Route::Metadata
                if query
                    .iter()
                    .any(|(key, value)| key == "mode" && value == "terminology") =>
            {
                let caps = capabilities(app, &view);
                match format {
                    WireFormat::Json(ct) => {
                        Ok(bytes_response_ct(StatusCode::OK, ct, json_bytes(caps)))
                    }
                    WireFormat::Xml(ct) => match fhirsmith_next::xml::to_xml(caps, release) {
                        Ok(xml) => Ok(bytes_response_ct(StatusCode::OK, ct, Bytes::from(xml))),
                        Err(err) => Err(Error::new(
                            500,
                            "exception",
                            format!("XML serialization failed: {err}"),
                        )),
                    },
                }
            }
            Route::Metadata => Ok(ok_as(capability_statement(app), format, release)),
            // tx/workers/metadata.js handleVersions: a Parameters resource for a client that
            // asks for FHIR (JSON or XML, or any XML response), plain JSON otherwise
            Route::Versions
                if format.is_xml()
                    || headers
                        .get(header::ACCEPT)
                        .and_then(|value| value.to_str().ok())
                        .is_some_and(|accept| {
                            accept.contains("application/fhir+json")
                                || accept.contains("application/fhir+xml")
                        }) =>
            {
                Ok(ok_as(
                    parameters(vec![
                        json!({"name": "version", "valueCode": version(app).0}),
                        json!({"name": "default", "valueCode": version(app).0}),
                    ]),
                    format,
                    release,
                ))
            }
            Route::Versions => Ok(ok_as(
                json!({
                    "versions": [version(app).0],
                    "default": version(app).0
                }),
                format,
                release,
            )),
            Route::Read { kind, id } => {
                if kind == "CodeSystem"
                    && release != Release::R3
                    && let WireFormat::Json(ct) = format
                    && let Some(bytes) = view.rest_code_system_json(&id)
                {
                    return Ok(bytes_response_ct(StatusCode::OK, ct, Bytes::from(bytes)));
                }
                Ok(ok_as(read(&view, kind, &id, app.release)?, format, release))
            }
            Route::Search { kind, path } => {
                let params = match body_read {
                    BodyRead::Search(params) => params,
                    _ => search::grouped(&query),
                };
                let chunked = search_body(&view, kind, &path, &params, &app.base_url, app.release)?;
                match format {
                    WireFormat::Json(ct) => Ok(body_response_ct(ct, chunked.into_body())),
                    WireFormat::Xml(_) => {
                        let raw = chunked.into_vec();
                        let bundle: Value = serde_json::from_slice(&raw).map_err(|err| {
                            Error::new(
                                500,
                                "exception",
                                format!("Search bundle decode error: {err}"),
                            )
                        })?;
                        Ok(ok_as(bundle, format, release))
                    }
                }
            }
            _ => unreachable!(),
        };
    };
    let Route::Operation { kind, id, .. } = route else {
        unreachable!()
    };
    // `$lookup` and `$translate` read a cache only from a Parameters body (lookup.js and
    // translate.js hand setupAdditionalResources `req.body`): a GET or a form ignores the
    // cache-id, header or parameter
    let reads_cache = !matches!(operation, "lookup" | "translate") || !body.is_empty();
    let large_body = body.len() >= duplicates::UPLOAD_BYTES;
    let (mut payload, mut uploaded) = match body_read {
        BodyRead::Prepared(prepared) => {
            uploads::decode_prepared(prepared, &query, &headers, operation)?
        }
        BodyRead::Scanned(_) if app.release == Release::R3 => (
            decode_parameters(&query, &headers, body, operation)?,
            uploads::Uploads::default(),
        ),
        BodyRead::Scanned(ranges) => {
            uploads::decode(&app.catalog, &query, &headers, body, operation, &ranges)?
        }
        BodyRead::Xml(xml_body) => (
            params::parameters_of(&query, &headers, xml_body, operation)?,
            uploads::Uploads::default(),
        ),
        BodyRead::Search(_) => unreachable!("search route handled above"),
    };
    if app.release == Release::R3 {
        fhirsmith_next::release::parameters_to_r5(&mut payload, Release::R3);
    }
    params::read_http_languages(&app.catalog, &mut payload);
    if traced.enabled
        && let Some(mode) = take_trace_parameter(&mut payload)
        && !fhirsmith_next::trace::active()
    {
        traced.begin(mode);
    }
    if matches!(
        operation,
        "expand" | "validate-code" | "lookup" | "compare" | "subsumes"
    ) {
        fhirsmith_next::engine::read_as_fhirsmith(&mut payload)?;
    }
    if operation == "expand" {
        params::read_paging_as_fhirsmith(&mut payload, app.release.is_legacy());
    }
    if operation == "expand"
        && let Some(threshold) = headers
            .get("x-too-costly-threshold")
            .and_then(|value| value.to_str().ok())
            .and_then(|value| value.trim().parse::<i32>().ok())
            .filter(|&value| value > 0)
        && let Some(entries) = payload["parameter"].as_array_mut()
    {
        entries.retain(|entry| entry["name"] != "__Too-Costly-Threshold");
        entries.push(json!({"name":"__Too-Costly-Threshold","valueInteger":threshold}));
    }
    if operation == "expand" {
        bound_too_costly_threshold(&mut payload, app.config.max_too_costly_threshold);
    }
    let batch = operation == "batch-validate-code";
    // Refuse inline CodeSystems the server supports itself before reading caches or indexing
    // supplied resources (FHIRsmith `TerminologyWorker.collectSuppliedResources`, `05a916c9`).
    // For `$batch-validate-code`, Pass 1 (`frontLoadBatch`) only runs at the outer batch level
    // when an unsealed session cache is active; sessionless and sealed-cache batches evaluate
    // supplied resources per-entry inside `engine::batch` so one bad entry yields an embedded
    // `OperationOutcome` inside HTTP 200 rather than failing the whole batch.
    if !batch {
        uploads::refuse_special_code_systems(&app.catalog, &payload, &uploaded, false)?;
    }
    // (a JSON body's cache-id parameter was refused (param_types): one here came in a form)
    let session_id = if reads_cache {
        cache_id(&payload, &headers)?
    } else {
        None
    };
    if batch {
        let batch_unsealed = if let Some(id) = session_id.as_deref() {
            !app.sessions
                .check(id)
                .map_err(|error| Error::from_session(error, id, &headers))?
                .sealed
        } else {
            false
        };
        if batch_unsealed {
            uploads::refuse_special_code_systems(&app.catalog, &payload, &uploaded, true)?;
            uploads::check_batch_frontload(&payload, &uploaded)?;
        } else {
            uploads::materialize_invalid_deferred_tx(&app.catalog, &mut payload, &uploaded);
        }
    }
    if session_id.is_none() {
        uploads::restore(&mut payload, &uploaded.known);
    }
    if batch
        && param_entries(&payload)
            .iter()
            .filter(|entry| entry["name"] == "validation")
            .count()
            > app.config.max_batch_entries
    {
        return Err(Error::new(
            413,
            "too-costly",
            "Batch exceeds the configured entry limit",
        ));
    }
    // (the uploads are borrowed from the payload until the session has them)
    // The indexes the payload's placeholders name: those of the uploads known by their text,
    // then those the session holds for the request's own `valueSet` (`Upload::slot`), which
    // the request then reads through a placeholder rather than as its copy.
    let mut supplied_indexes: Vec<Arc<Indexed>> =
        uploaded.known.iter().map(|k| k.index.clone()).collect();
    let mut taken: Vec<Arc<Indexed>> = Vec::new();
    let mut lazy_extra: Option<std::rc::Rc<fhirsmith_next::LazyExtra>> = None;
    let include_code_system = kind == "CodeSystem" && operation == "validate-code";
    let snapshot = match session_id.as_deref() {
        Some(id) => {
            uploaded.resolve_fresh();
            let mut supplied = supplied_uploads(&mut payload, batch, &uploaded);
            let snapshot = snapshot(id, &mut supplied)?;
            if !snapshot.sealed && snapshot.merged.iter().any(Option::is_some) {
                cache_added.store(true, Ordering::Relaxed);
            }
            for (n, upload) in supplied.iter_mut().enumerate() {
                if upload.slot
                    && let Some(at) = snapshot.indexes[n]
                {
                    *upload.resource = fhirsmith_next::placeholder(supplied_indexes.len());
                    supplied_indexes.push(snapshot.resources[at].clone());
                }
            }
            drop(supplied);
            uploads::remember(&uploaded.fresh, &snapshot.merged);
            if snapshot.sealed {
                uploads::restore(&mut payload, &uploaded.known);
            }
            Some(snapshot)
        }
        None => {
            let known = supplied_indexes.len();
            if let Some((request, _instance)) = uploads::build_lazy_extra(
                &app.catalog,
                &mut payload,
                &uploaded,
                &mut supplied_indexes,
                include_code_system,
                false,
            ) {
                lazy_extra = Some(std::rc::Rc::new(request));
            }
            if lazy_extra.is_none() {
                uploads::index_read(&app.catalog, &mut payload, &uploaded, &mut supplied_indexes);
            }
            // (the indexes of a large request's own resources are freed after it is
            // answered, as a large answer is: a large tree takes milliseconds to free)
            if large_body {
                taken = supplied_indexes[known..].to_vec();
            }
            None
        }
    };
    let front_loaded = snapshot.as_ref().is_some_and(|snapshot| !snapshot.sealed);
    let visible = snapshot.map_or_else(Vec::new, |snapshot| snapshot.resources);
    remove_transport_params(&mut payload, front_loaded);
    if let Some(id) = id {
        // FHIRsmith resolves instance-level `/{Type}/{id}/$op` strictly against installed
        // server resources (`provider.get*ById`), never request-local `tx-resource` or
        // session-cached resources (tx/workers/expand.js, validate.js, subsumes.js,
        // lookup.js, translate.js).
        let resolve = app
            .catalog
            .view(vec![], &json!({"resourceType":"Parameters"}));
        // (a code system instance is bound by its url and version alone: `bind_instance`)
        let identity = (kind == "CodeSystem")
            .then(|| resolve.rest_read_identity(kind, &id))
            .flatten();
        let resource = identity
            .map(Ok)
            // Keep the internal R5 shape for operation execution (only REST read/search
            // down-converts outgoing ValueSets for R4).
            .unwrap_or_else(|| read(&resolve, kind, &id, Release::R5))
            .map_err(|mut error| {
                // a value set FHIRsmith expands or validates against by id is a 422 when it is
                // not there (tx/workers/expand.js, validate.js), as one named by url is
                if (kind == "ValueSet" && matches!(operation, "expand" | "validate-code"))
                    || (kind == "CodeSystem" && operation == "validate-code")
                {
                    error.status = 422;
                }
                // tx/workers/translate.js and tx/workers/subsumes.js throw an Issue, which has no diagnostics
                if (kind == "ConceptMap" || (kind == "CodeSystem" && operation == "subsumes"))
                    && let Some(issue) = error.outcome["issue"][0].as_object_mut()
                {
                    issue.remove("diagnostics");
                }
                error
            })?;
        if matches!(kind, "ValueSet" | "CodeSystem")
            && operation == "validate-code"
            && !engine::has_validation_input(kind, &payload)
        {
            // FHIRsmith answers the request by id with its own text and a 400, before the
            // instance is bound (tx/workers/validate.js handleValueSetInstance,
            // handleCodeSystemInstance): a code needs a system there too
            return Err(Error::new(
                400,
                "invalid",
                "Unable to find code to validate (looked for coding | codeableConcept | code in parameters =codingX:Coding)",
            ));
        }
        bind_instance(&mut payload, kind, operation, resource)?;
    }
    // a `codeSystem` resource is the code system of a CodeSystem/$validate-code only
    // (validate.js resolveCodeSystem); no other operation reads it, nor is it one of the
    // request's additional resources (worker.js setupAdditionalResources)
    let index = if lazy_extra.is_some() {
        ParameterIndex::AlreadyIndexed
    } else if include_code_system {
        ParameterIndex::All
    } else {
        ParameterIndex::WithoutCodeSystem
    };
    let (visible, lazy_extra) = if lazy_extra.is_none() && !visible.is_empty() {
        (
            Vec::new(),
            Some(std::rc::Rc::new(fhirsmith_next::LazyExtra::from_indexed(
                visible,
            ))),
        )
    } else {
        (visible, lazy_extra)
    };
    let ecosystem_forwarded = headers
        .get(&ECOSYSTEM_FORWARDED_HEADER)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| !v.is_empty());
    let view = app
        .catalog
        .view_with_index_policy(visible, supplied_indexes, lazy_extra, &payload, index)
        .with_ecosystem_forwarded(ecosystem_forwarded)
        .with_control(deadline, cancelled);
    let execute = || {
        engine::execute_release_wire(
            app.release,
            &view,
            kind,
            operation,
            &payload,
            !format.is_xml(),
        )
    };
    let output_res = if let Some(timing) = timing.as_deref_mut() {
        let at = Instant::now();
        let (output, measured) = fhirsmith_next::timing::with_edition_timing(execute);
        timing.execute = at.elapsed();
        timing.edition = measured;
        output
    } else {
        execute()
    };
    // Remember validated/materialized sessionless deferred tx-resources even when the
    // operation returned a 4xx (e.g., 422), so repeat calls skip re-scanning/re-indexing.
    if session_id.is_none() {
        uploads::remember_sessionless(&app.catalog, &view, &uploaded);
    }
    let output = output_res?;
    view.check()?;
    let mut output = output;
    // (the readers go back to the pool, and their statements are explained when traced)
    if large_body {
        taken.extend(view.materialized_lazy_indexes());
    }
    drop(view);
    if fhirsmith_next::trace::active() {
        let result = fhirsmith_next::trace::summarise(&output.resource, 200);
        if let Some(trace) = fhirsmith_next::trace::finish(result) {
            fhirsmith_next::trace::attach(&mut output.resource, &trace);
        }
    }
    let serialize_at = timing.as_ref().map(|_| Instant::now());
    let response = catalog_response_as(output, format, release);
    if let (Some(timing), Some(at)) = (timing, serialize_at) {
        timing.serialize = at.elapsed();
    }
    // (a request of many parameters is freed off the request, as a large answer is)
    if param_entries(&payload).len() >= FREE_LATER_PARAMETERS {
        fhirsmith_next::free_later(payload);
    }
    if !taken.is_empty() {
        fhirsmith_next::free_later(taken);
    }
    Ok(response)
}

/// A request with this many parameters is freed after it is answered (`run`).
const FREE_LATER_PARAMETERS: usize = 1024;

fn bind_instance(
    params: &mut Value,
    kind: &str,
    operation: &str,
    resource: Value,
) -> Result<(), Error> {
    if kind == "ConceptMap" {
        // FHIRsmith's instance-level $translate (handleInstanceLevelTranslate) reads the
        // source concept (system, not sourceSystem), version, targetScope and targetSystem,
        // and translates with the instance alone
        let entries = params["parameter"]
            .as_array_mut()
            .expect("validated Parameters");
        entries.retain(|entry| {
            !matches!(
                entry["name"].as_str(),
                Some(
                    "url"
                        | "conceptMapVersion"
                        | "reverse"
                        | "source"
                        | "sourceScope"
                        | "target"
                        | "targetsystem"
                        | "sourceSystem"
                        | "sourceVersion"
                        | "targetCode"
                        | "targetcode"
                        | "targetCoding"
                        | "targetCodeableConcept"
                        | "targetVersion"
                )
            )
        });
        let mut parameter = json!({"name": fhirsmith_next::engine::TRANSLATE_INSTANCE});
        parameter["resource"] = resource;
        entries.push(parameter);
        return Ok(());
    }
    if kind == "ValueSet" && operation == "compare" {
        // FHIRsmith tx/workers/compare.js: the instance is the value set compared, "this"
        let entries = params["parameter"]
            .as_array_mut()
            .expect("validated Parameters");
        entries.retain(|entry| !matches!(entry["name"].as_str(), Some("thisUrl" | "thisValueSet")));
        entries.push(fhirsmith_next::object([
            ("name", "thisValueSet".into()),
            ("resource", resource),
        ]));
        return Ok(());
    }
    let url = resource["url"]
        .as_str()
        .ok_or_else(|| Error::new(400, "invalid", "Instance resource has no canonical URL"))?;
    let (name, version_name) = match (kind, operation) {
        ("ValueSet", _) => ("url", "valueSetVersion"),
        ("CodeSystem", "lookup" | "subsumes" | "batch-validate-code") => ("system", "version"),
        _ => ("url", "version"),
    };
    let version = resource["version"].as_str();
    let primary = if kind == "ValueSet" {
        "valueSet"
    } else {
        "codeSystem"
    };
    let identity_conflicts = |entry: &Value| {
        let name = entry["name"].as_str().unwrap_or_default();
        let has_value = |expected: &str| {
            entry.as_object().is_some_and(|entry| {
                entry
                    .iter()
                    .any(|(key, value)| key.starts_with("value") && value == expected)
            })
        };
        let version_conflict = name == version_name && version.is_some_and(|v| !has_value(v));
        let url_conflict = matches!(name, "url" | "system")
            && !(kind == "ValueSet" && name == "system")
            && !has_value(url);
        version_conflict || url_conflict || name == primary
    };
    if param_entries(params).iter().any(identity_conflicts) {
        return Err(Error::new(
            400,
            "invalid",
            "Parameters conflict with the requested resource instance",
        ));
    }
    let entries = params["parameter"]
        .as_array_mut()
        .expect("validated Parameters");
    if !entries.iter().any(|p| p["name"] == name) {
        entries.push(json!({"name":name,"valueUri":url}));
    }
    if let Some(version) = version
        && !entries.iter().any(|p| p["name"] == version_name)
    {
        entries.push(json!({"name":version_name,"valueString":version}));
    }
    Ok(())
}
