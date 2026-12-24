//! `$closure` endpoint orchestration: parameter decoding, per-table lock acquisition, and worker execution.
use super::{
    App, CancelOnDrop, CostlyPermit, Error, acquire_client_costly, await_pool_with_deadline, body,
    error::{client_too_busy, queue_full},
    negotiate::{
        BodyKind, WireFormat, ok_as, parse_checked_json_body, parse_xml_body, resolve_format,
    },
    params::{self, parse_query},
    pool,
};
use axum::{body::Body, http::Method, response::Response};
use std::{
    sync::{Arc, atomic::AtomicBool},
    time::Instant,
};

/// `$closure` (`fhirsmith_next::closure`): POST only (it changes the table); the parameters
/// read and checked, then the table waited for (not counted against the request's
/// deadline, as FHIRsmith's wait is not), then the call run on a worker, holding the
/// table until it is done. The client's cache (`cache-id`, `X-Cache-Id`) is not read.
pub(super) async fn closure_request(
    app: App,
    parts: axum::http::request::Parts,
    body_kind: Option<BodyKind>,
    early_format: Option<WireFormat>,
    body: Body,
) -> Response {
    let release = app.release;
    let fallback_format = early_format.unwrap_or(WireFormat::DEFAULT_JSON);
    let Some(closure) = app.config.closure.clone() else {
        return Error::unavailable().into_response_as(fallback_format, release);
    };
    if parts.method != Method::POST {
        return Error::from(
            fhirsmith_next::TxError::new(
                405,
                "invalid",
                "$closure changes the closure table held on the server, so it must be invoked with POST",
            )
            .with_terminology("invalid-data", "CLOSURE_POST_ONLY"),
        )
        .into_response_as(fallback_format, release);
    }
    let (bytes, body_memory) =
        match body::read(&app.config.bodies, app.config.max_request_bytes, body).await {
            Ok(read) => read,
            Err(error) => return error.into_response_as(fallback_format, release),
        };
    let format = match resolve_format(early_format, &parts, &bytes) {
        Ok(format) => format,
        Err(error) => return error.into_response_as(WireFormat::DEFAULT_JSON, release),
    };
    let client_costly_guard = match acquire_client_costly(&app, &parts) {
        CostlyPermit::Allowed(guard) => guard,
        CostlyPermit::TooBusy => return client_too_busy(format, release),
    };
    let (headers, query) = (
        parts.headers.clone(),
        parse_query(parts.uri.query().unwrap_or_default()),
    );
    let reader = closure.clone();
    let reader_catalog = app.catalog.clone();
    let read = app.config.pool.run(pool::Class::Quick, move || {
        // Hold `body_memory` only while `bytes` is alive and parsed into `ClosureCall`;
        // drop both before awaiting `closure.lock(&call.name)`.
        let _body_memory = body_memory;
        let mut payload = if body_kind == Some(BodyKind::Form) {
            let mut pairs = parse_query(&String::from_utf8_lossy(&bytes));
            pairs.extend(query);
            params::parameters_of(&pairs, &headers, None, "closure")?
        } else if body_kind == Some(BodyKind::Xml) {
            let body = parse_xml_body(&bytes, release)?;
            params::parameters_of(&query, &headers, body, "closure")?
        } else {
            let body = parse_checked_json_body(&bytes, &headers)?;
            params::parameters_of(&query, &headers, body, "closure")?
        };
        params::read_http_languages(&reader_catalog, &mut payload);
        Ok::<_, Error>(reader.read(&payload)?)
    });
    let Ok(read) = read else {
        return queue_full(format, release);
    };
    let call = match read.await {
        Ok(Ok(call)) => call,
        Ok(Err(error)) => return error.into_response_as(format, release),
        Err(pool::Failed) => return Error::worker_failed().into_response_as(format, release),
    };
    let table = match closure.lock(&call.name).await {
        Ok(table) => table,
        Err(error) => return Error::from(error).into_response_as(format, release),
    };
    let deadline = Instant::now() + app.config.timeout;
    let cancel = CancelOnDrop(Arc::new(AtomicBool::new(false)));
    let cancelled = cancel.0.clone();
    let catalog = app.catalog.clone();
    let run = app.config.pool.run(pool::Class::Costly, move || {
        // (the table is held until the call is done, whether or not anyone waits for it)
        let _held = (table, client_costly_guard);
        closure
            .run(&catalog, call, release, Some((deadline, cancelled)))
            .map(|res| ok_as(res, format, release))
            .map_err(Error::from)
    });
    let Ok(run) = run else {
        return queue_full(format, release);
    };
    let result = await_pool_with_deadline(deadline, run).await;
    drop(cancel);
    match result {
        Ok(Ok(response)) => response,
        Ok(Err(error)) | Err(error) => error.into_response_as(format, release),
    }
}
