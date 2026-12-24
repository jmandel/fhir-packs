//! `$cache-control` endpoint handling (`start`, `end`, `check`, `list`) and `X-Cache-Id` header parsing.
use super::{
    CACHE_HEADER, Error,
    negotiate::{WireFormat, ok_as},
    params::{cache_id, explicit_parameter, param_entries, parameters, supplied_resources},
};
use crate::session::{SessionError, SessionStore};
use axum::{
    http::{HeaderMap, HeaderValue},
    response::Response,
};
use fhirsmith_next::{Catalog, release::Release};
use serde_json::{Value, json};

pub(super) fn cache_control(
    catalog: &Catalog,
    store: &SessionStore,
    headers: &HeaderMap,
    payload: Value,
    query_mode: Option<&str>,
    format: WireFormat,
    release: Release,
) -> Result<Response, Error> {
    match query_mode.or_else(|| explicit_parameter(&payload, "mode")) {
        Some("start") => {
            cache_id(&payload, headers)?;
            catalog.refuse_special_in_params(&payload, false, |_| None)?;
            let sealed = param_entries(&payload)
                .iter()
                .find(|p| p["name"] == "sealed")
                .is_some_and(|p| p["valueBoolean"] == true || p["valueString"] == "true");
            let uploads: Vec<&Value> = supplied_resources(&payload).collect();
            let id = store
                .start_refs(sealed, &uploads)
                .map_err(|e| Error::from_session(e, "", headers))?;
            let mut response = ok_as(
                parameters(vec![
                    json!({"name":"cache-id","valueId":id}),
                    json!({"name":"sealed","valueBoolean":sealed}),
                ]),
                format,
                release,
            );
            response.headers_mut().insert(
                CACHE_HEADER,
                HeaderValue::from_str(&id)
                    .map_err(|_| Error::new(500, "exception", "Invalid generated session id"))?,
            );
            Ok(response)
        }
        Some("end") => {
            let id = &header_cache_id(headers, "end")?;
            // FHIRsmith clears whatever is there: ending a cache that is gone is not an error
            match store.end(id) {
                Ok(())
                | Err(SessionError::Unknown | SessionError::Expired | SessionError::Closed) => {}
                Err(error) => return Err(Error::from_session(error, id, headers)),
            }
            Ok(ok_as(parameters(vec![]), format, release))
        }
        Some("check") => {
            let id = &header_cache_id(headers, "check")?;
            let mut fields = vec![json!({"name":"cache-id","valueId":id})];
            match store.check(id) {
                Ok(status) => fields.extend([
                    json!({"name":"valid","valueBoolean":true}),
                    json!({"name":"sealed","valueBoolean":status.sealed}),
                    json!({"name":"resource-count","valueUnsignedInt":status.resources}),
                    json!({"name":"idle","valueUnsignedInt":status.idle}),
                    json!({"name":"timeout","valueUnsignedInt":store.ttl()}),
                ]),
                Err(e @ (SessionError::Unknown | SessionError::Expired | SessionError::Closed)) => {
                    fields.extend([
                        json!({"name":"valid","valueBoolean":false}),
                        json!({"name":"outcome","resource":Error::from_session(e, id, headers).outcome}),
                    ])
                }
                Err(error) => return Err(Error::from_session(error, id, headers)),
            }
            Ok(ok_as(parameters(fields), format, release))
        }
        Some("list") => {
            let id = &header_cache_id(headers, "list")?;
            let mut fields = vec![json!({"name":"cache-id","valueId":id})];
            match store.list(id) {
                Ok(listed) => {
                    fields.extend([
                        json!({"name":"valid","valueBoolean":true}),
                        json!({"name":"sealed","valueBoolean":listed.sealed}),
                        json!({"name":"resource-count","valueUnsignedInt":listed.resources.len()}),
                    ]);
                    for entry in listed.resources {
                        let mut part = Vec::with_capacity(2);
                        if !entry.kind.is_empty() {
                            part.push(json!({"name":"type","valueCode":entry.kind}));
                        }
                        if let Some(url) = entry.url {
                            let canonical = match entry.version {
                                Some(version) => format!("{url}|{version}"),
                                None => url,
                            };
                            part.push(json!({"name":"url","valueCanonical":canonical}));
                        }
                        fields.push(json!({"name":"resource","part":part}));
                    }
                }
                Err(e @ (SessionError::Unknown | SessionError::Expired | SessionError::Closed)) => {
                    fields.extend([
                        json!({"name":"valid","valueBoolean":false}),
                        json!({"name":"outcome","resource":Error::from_session(e, id, headers).outcome}),
                    ])
                }
                Err(error) => return Err(Error::from_session(error, id, headers)),
            }
            Ok(ok_as(parameters(fields), format, release))
        }
        mode => Err(Error::new(
            400,
            "invalid",
            format!(
                "$cache-control requires a 'mode' of 'start', 'end', 'check' or 'list' ({})",
                mode.map_or_else(
                    || "none supplied".to_owned(),
                    |mode| format!("got '{mode}'")
                )
            ),
        )),
    }
}

/// The cache a `$cache-control` check or end is about: FHIRsmith reads it from the header
/// only (tx/workers/cache-control.js).
/// Repeated headers are read as Node joins them, separated by ", " (so a repeated header on
/// `mode=check` is reported as an unknown cache-id, matching FHIRsmith); non-UTF-8 and
/// overlong (> 128 bytes) header values are refused with 400.
pub(super) fn header_cache_id(headers: &HeaderMap, mode: &str) -> Result<String, Error> {
    let mut values = Vec::new();
    for value in headers.get_all(CACHE_HEADER) {
        values.push(
            value
                .to_str()
                .map_err(|_| Error::new(400, "invalid", "Invalid cache-id header"))?,
        );
    }
    let id = if values.is_empty() || values.iter().all(|v| v.is_empty()) {
        return Err(Error::new(
            400,
            "invalid",
            format!(
                "$cache-control mode={mode} requires the cache-id in the '{CACHE_HEADER}' header"
            ),
        ));
    } else {
        values.join(", ")
    };
    if id.len() > 128 {
        return Err(Error::new(400, "invalid", "Invalid cache-id"));
    }
    Ok(id)
}
