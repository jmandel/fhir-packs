//! Pure HTTP format negotiation, body media-type classification/parsing, and response encoding.
use super::{Error, duplicates, param_types};
use axum::{
    body::{Body, Bytes},
    http::{HeaderMap, Method, StatusCode, header},
    response::{IntoResponse, Response},
};
use fhirsmith_next::{engine, release::Release};
use serde_json::Value;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum WireFormat {
    Json(&'static str),
    Xml(&'static str),
}

impl WireFormat {
    pub(super) const DEFAULT_JSON: Self = Self::Json("application/fhir+json; charset=utf-8");
    pub(super) const DEFAULT_XML: Self = Self::Xml("application/fhir+xml; charset=utf-8");

    pub(super) fn is_xml(self) -> bool {
        matches!(self, Self::Xml(_))
    }

    pub(super) fn content_type(self) -> &'static str {
        match self {
            Self::Json(ct) | Self::Xml(ct) => ct,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum BodyKind {
    Json,
    Xml,
    Form,
}

/// Extract `_format` from an `application/x-www-form-urlencoded` body (matching Express's
/// `req.body?._format` in tx/tx.js `acceptsJson`/`acceptsXml`: repeated keys become an array
/// in Express and are ignored by `typeof _fmt !== 'string'`).
pub(super) fn form_body_format(body: &[u8]) -> Option<String> {
    let mut matches =
        form_urlencoded::parse(body).filter_map(|(k, v)| (k == "_format").then(|| v.into_owned()));
    let first = matches.next()?;
    if matches.next().is_some() || first.is_empty() {
        return None;
    }
    Some(first)
}

/// Negotiate the response wire format from `query._format`, else `query.format`, else form
/// `body._format`, else HTTP `Accept` (with RFC 9110 `q=` quality factors and specificity).
/// Matches `tx/library/accept.js` (PR #494 `1fd53e86`): XML is selected by `xml`, `fhir+xml`,
/// `application/fhir+xml`, `application/xml+fhir`, `application/xml`, or `text/xml` (echoing the
/// requested XML/JSON media type, mapping `text/xml` to `application/fhir+xml; charset=utf-8`),
/// while unsupported non-HTML values fall back to `application/fhir+json; charset=utf-8`. Returns
/// `406` when only HTML (`text/html`, `html`, `html/...`) is requested or all supported
/// representations are explicitly rejected (`q=0`).
pub(super) fn negotiate_format(
    query: Option<&str>,
    body_format: Option<&str>,
    headers: &HeaderMap,
) -> Result<WireFormat, Error> {
    let explicit = query
        .and_then(|q| {
            let mut fallback: Option<String> = None;
            for (key, value) in form_urlencoded::parse(q.as_bytes()) {
                if value.is_empty() {
                    continue;
                }
                if key == "_format" {
                    return Some(value.into_owned());
                }
                if key == "format" && fallback.is_none() {
                    fallback = Some(value.into_owned());
                }
            }
            fallback
        })
        .or_else(|| body_format.filter(|v| !v.is_empty()).map(str::to_owned));

    if let Some(raw) = explicit {
        // In URL query strings, an unencoded `+` in `?_format=application/fhir+xml` decodes
        // to a space (`application/fhir xml`); accept both forms.
        let base = raw
            .split(';')
            .next()
            .unwrap_or_default()
            .trim()
            .to_ascii_lowercase();
        return match base.as_str() {
            "json"
            | "application/fhir+json"
            | "application/fhir json"
            | "fhir+json"
            | "fhir json" => Ok(WireFormat::DEFAULT_JSON),
            "application/json+fhir" | "application/json fhir" => {
                Ok(WireFormat::Json("application/json+fhir; charset=utf-8"))
            }
            "application/json" => Ok(WireFormat::Json("application/json; charset=utf-8")),
            "xml"
            | "application/fhir+xml"
            | "application/fhir xml"
            | "fhir+xml"
            | "fhir xml"
            | "text/xml" => Ok(WireFormat::DEFAULT_XML),
            "application/xml+fhir" | "application/xml fhir" => {
                Ok(WireFormat::Xml("application/xml+fhir; charset=utf-8"))
            }
            "application/xml" => Ok(WireFormat::Xml("application/xml; charset=utf-8")),
            "html" | "text/html" => Err(Error::new(
                406,
                "not-supported",
                format!(
                    "Unsupported _format '{raw}'; supported formats are application/fhir+json and application/fhir+xml"
                ),
            )),
            other if other.starts_with("html/") => Err(Error::new(
                406,
                "not-supported",
                format!(
                    "Unsupported _format '{raw}'; supported formats are application/fhir+json and application/fhir+xml"
                ),
            )),
            // tx/library/accept.js: unknown non-HTML formats fall back to default FHIR JSON.
            _ => Ok(WireFormat::DEFAULT_JSON),
        };
    }

    let accept_values: Vec<&str> = headers
        .get_all(header::ACCEPT)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .filter(|s| !s.trim().is_empty())
        .collect();
    if accept_values.is_empty() {
        return Ok(WireFormat::DEFAULT_JSON);
    }

    // Track the most specific matching Accept media-range for each representation (RFC 9110):
    // (specificity: 3=exact, 2=type/*, 1=*/*, q, first_order_index, content_type).
    let mut best_json: Option<(u8, f32, usize, &'static str)> = None;
    let mut best_xml: Option<(u8, f32, usize, &'static str)> = None;
    let mut wants_html = false;

    let update_best = |slot: &mut Option<(u8, f32, usize, &'static str)>,
                       spec: u8,
                       q: f32,
                       idx: usize,
                       ct: &'static str| {
        let replace = match *slot {
            None => true,
            Some((cur_spec, cur_q, _, _)) => spec > cur_spec || (spec == cur_spec && q > cur_q),
        };
        if replace {
            *slot = Some((spec, q, idx, ct));
        }
    };

    let mut idx = 0usize;
    for header_val in accept_values {
        for range in header_val.split(',') {
            let mut parts = range.split(';');
            let media = parts.next().unwrap_or_default().trim().to_ascii_lowercase();
            if media.is_empty() {
                continue;
            }
            let mut q = 1.0_f32;
            let mut bad_q = false;
            for param in parts {
                if let Some((k, v)) = param.split_once('=')
                    && k.trim().eq_ignore_ascii_case("q")
                {
                    match v.trim().parse::<f32>() {
                        Ok(parsed) if parsed.is_finite() && (0.0..=1.0).contains(&parsed) => {
                            q = parsed;
                        }
                        _ => bad_q = true,
                    }
                }
            }
            if bad_q {
                continue;
            }
            match media.as_str() {
                "application/fhir+json" => {
                    update_best(
                        &mut best_json,
                        3,
                        q,
                        idx,
                        "application/fhir+json; charset=utf-8",
                    );
                }
                "application/json+fhir" => {
                    update_best(
                        &mut best_json,
                        3,
                        q,
                        idx,
                        "application/json+fhir; charset=utf-8",
                    );
                }
                "application/json" => {
                    update_best(&mut best_json, 3, q, idx, "application/json; charset=utf-8");
                }
                "application/fhir+xml" => {
                    update_best(
                        &mut best_xml,
                        3,
                        q,
                        idx,
                        "application/fhir+xml; charset=utf-8",
                    );
                }
                "application/xml+fhir" => {
                    update_best(
                        &mut best_xml,
                        3,
                        q,
                        idx,
                        "application/xml+fhir; charset=utf-8",
                    );
                }
                "application/xml" => {
                    update_best(&mut best_xml, 3, q, idx, "application/xml; charset=utf-8");
                }
                "text/xml" => {
                    update_best(
                        &mut best_xml,
                        3,
                        q,
                        idx,
                        "application/fhir+xml; charset=utf-8",
                    );
                }
                "text/*" => {
                    update_best(
                        &mut best_xml,
                        2,
                        q,
                        idx,
                        "application/fhir+xml; charset=utf-8",
                    );
                }
                "application/*" => {
                    update_best(
                        &mut best_json,
                        2,
                        q,
                        idx,
                        "application/fhir+json; charset=utf-8",
                    );
                    update_best(
                        &mut best_xml,
                        2,
                        q,
                        idx,
                        "application/fhir+xml; charset=utf-8",
                    );
                }
                "*/*" => {
                    update_best(
                        &mut best_json,
                        1,
                        q,
                        idx,
                        "application/fhir+json; charset=utf-8",
                    );
                    update_best(
                        &mut best_xml,
                        1,
                        q,
                        idx,
                        "application/fhir+xml; charset=utf-8",
                    );
                }
                "text/html" if q > 0.0 => {
                    wants_html = true;
                }
                _ => {}
            }
            idx += 1;
        }
    }

    let explicitly_rejected = best_json.is_some() || best_xml.is_some();
    let json_cand = best_json.filter(|&(_, q, _, _)| q > 0.0);
    let xml_cand = best_xml.filter(|&(_, q, _, _)| q > 0.0);

    match (json_cand, xml_cand) {
        (None, None) if wants_html || explicitly_rejected => Err(Error::new(
            406,
            "not-supported",
            "Not Acceptable: supported formats are application/fhir+json and application/fhir+xml",
        )),
        // tx/library/accept.js: unknown non-HTML Accept media types fall back to default FHIR JSON.
        (None, None) => Ok(WireFormat::DEFAULT_JSON),
        (Some((_, _, _, ct)), None) => Ok(WireFormat::Json(ct)),
        (None, Some((_, _, _, ct))) => Ok(WireFormat::Xml(ct)),
        (Some((js, jq, ji, jct)), Some((xs, xq, xi, xct))) => {
            if xq > jq {
                Ok(WireFormat::Xml(xct))
            } else if jq > xq {
                Ok(WireFormat::Json(jct))
            } else if xs > js {
                Ok(WireFormat::Xml(xct))
            } else if js > xs {
                Ok(WireFormat::Json(jct))
            } else if xs == 3 && xi < ji {
                // Exact tie between explicit XML and explicit JSON media types: honor client order.
                Ok(WireFormat::Xml(xct))
            } else {
                // Tie via wildcards or JSON listed first: default to JSON.
                Ok(WireFormat::Json(jct))
            }
        }
    }
}

/// Complete format negotiation after reading a form body (or return the already-negotiated
/// format for non-form requests).
pub(super) fn resolve_format(
    early_format: Option<WireFormat>,
    parts: &axum::http::request::Parts,
    body: &[u8],
) -> Result<WireFormat, Error> {
    match early_format {
        Some(format) => Ok(format),
        None => {
            let body_format = form_body_format(body);
            negotiate_format(parts.uri.query(), body_format.as_deref(), &parts.headers)
        }
    }
}

/// How FHIRsmith reads a POST or PUT body, from its Content-Type, before the route is
/// looked at (tx/tx.js): JSON (`application/json`, `application/fhir+json`,
/// `application/json+fhir`), XML (`application/fhir+xml`, `application/xml+fhir`,
/// `application/xml`, `text/xml`), a form (`application/x-www-form-urlencoded`), or a 415.
pub(super) fn body_media_type(method: &Method, headers: &HeaderMap) -> Result<BodyKind, Error> {
    let content_type = headers
        .get(header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .unwrap_or_default();
    let base = content_type
        .split(';')
        .next()
        .unwrap_or_default()
        .trim()
        .to_ascii_lowercase();
    match base.as_str() {
        "application/json" | "application/fhir+json" | "application/json+fhir" => {
            Ok(BodyKind::Json)
        }
        "application/xml" | "application/fhir+xml" | "application/xml+fhir" | "text/xml" => {
            Ok(BodyKind::Xml)
        }
        "application/x-www-form-urlencoded" => Ok(BodyKind::Form),
        "" => Err(Error::new(
            415,
            "invalid",
            format!(
                "No Content-Type was given for this {method}; use application/fhir+json or application/fhir+xml"
            ),
        )),
        _ => Err(Error::new(
            415,
            "invalid",
            format!("Unsupported Media Type: {content_type}"),
        )),
    }
}

/// Parse an XML request body into canonical FHIR JSON, returning `Ok(None)` for empty/whitespace.
pub(super) fn parse_xml_body(body: &[u8], release: Release) -> Result<Option<Value>, Error> {
    if body.iter().all(u8::is_ascii_whitespace) {
        return Ok(None);
    }
    let text = std::str::from_utf8(body)
        .map_err(|_| Error::new(400, "invalid", "Invalid XML: body is not valid UTF-8"))?;
    fhirsmith_next::xml::from_xml(text, release)
        .map(Some)
        .map_err(|error| Error::new(400, "invalid", format!("Invalid XML: {error}")))
}

/// Check JSON nesting depth and duplicate properties, returning upload byte ranges.
/// PR `#492` (`a85027db`): malformed JSON returns a 400 FHIR `OperationOutcome` carrying
/// `INVALID_JSON` and no `diagnostics`.
pub(super) fn invalid_json(message: impl Into<String>) -> Error {
    Error::new(400, "invalid", message)
        .with_message_id("INVALID_JSON")
        .into_issue()
}

pub(super) fn scan_checked_json_body(
    body: &[u8],
    headers: &HeaderMap,
) -> Result<Vec<(usize, std::ops::Range<usize>)>, Error> {
    if let Some(at) = fhirsmith_next::json_deep::too_deep(body) {
        return Err(invalid_json(fhirsmith_next::json_deep::too_deep_message(
            body, at,
        )));
    }
    duplicates::check(
        body,
        headers
            .get(header::ACCEPT_LANGUAGE)
            .and_then(|value| value.to_str().ok()),
    )
    .map_err(|outcome| Error {
        status: 400,
        outcome,
        retry: false,
    })
}

/// Parse and validate a JSON body once at `json_deep::MAX_DEPTH` (512 levels), checking
/// duplicate properties and Parameters modifier/type rules. Returns `Ok(None)` for whitespace-only
/// bodies so callers like `$closure` can reuse the parsed `Value` without parsing a second time.
pub(super) fn parse_checked_json_body(
    body: &[u8],
    headers: &HeaderMap,
) -> Result<Option<Value>, Error> {
    if body.iter().all(u8::is_ascii_whitespace) {
        return Ok(None);
    }
    if let Some(at) = fhirsmith_next::json_deep::too_deep(body) {
        return Err(invalid_json(fhirsmith_next::json_deep::too_deep_message(
            body, at,
        )));
    }
    let value = fhirsmith_next::json_deep::from_slice::<Value>(body)
        .map_err(|error| invalid_json(format!("Invalid JSON: {error}")))?;
    let language = headers
        .get(header::ACCEPT_LANGUAGE)
        .and_then(|value| value.to_str().ok());
    if let Some(outcome) = duplicates::outcome(body, language) {
        return Err(Error {
            status: 400,
            outcome,
            retry: false,
        });
    }
    // a Parameters body: a parameter with a modifier extension, then the values' types
    if value["resourceType"] == "Parameters" {
        fhirsmith_next::modifiers::check_parameters(&value)
            .map_err(Error::from)
            .and_then(|()| param_types::parameter_type_issue(&value))?;
    }
    Ok(Some(value))
}

/// What FHIRsmith's body parser answers for a JSON body before the router looks at the path
/// (tx/tx.js): an unreadable body, then a property given twice, then for a Parameters body a
/// parameter with a modifier extension or a value of the wrong type; None when the body is fine.
pub(super) fn unrouted_body_error(body: &[u8], headers: &HeaderMap) -> Option<Error> {
    parse_checked_json_body(body, headers).err()
}

pub(super) fn unrouted_xml_body_error(body: &[u8], release: Release) -> Option<Error> {
    let value = match parse_xml_body(body, release) {
        Ok(Some(value)) => value,
        Ok(None) => return None,
        Err(error) => return Some(error),
    };
    if value["resourceType"] == "Parameters" {
        return fhirsmith_next::modifiers::check_parameters(&value)
            .map_err(Error::from)
            .and_then(|()| param_types::parameter_type_issue(&value))
            .err();
    }
    None
}

pub(super) fn respond(status: StatusCode, resource: Value) -> Response {
    respond_as(status, resource, WireFormat::DEFAULT_JSON, Release::R4)
}

pub(super) fn respond_as(
    status: StatusCode,
    resource: Value,
    format: WireFormat,
    release: Release,
) -> Response {
    match format {
        WireFormat::Json(ct) => bytes_response_ct(status, ct, json_bytes(&resource)),
        WireFormat::Xml(ct) => match fhirsmith_next::xml::to_xml(&resource, release) {
            Ok(xml) => bytes_response_ct(status, ct, Bytes::from(xml)),
            Err(err) => {
                let fallback =
                    Error::new(500, "exception", format!("XML serialization failed: {err}"));
                bytes_response_ct(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    WireFormat::DEFAULT_JSON.content_type(),
                    json_bytes(&fallback.outcome),
                )
            }
        },
    }
}

pub(super) fn catalog_response_as(
    output: engine::WireResponse,
    format: WireFormat,
    release: Release,
) -> Response {
    match format {
        WireFormat::Json(ct) => {
            let body = json_bytes(&output);
            // (a large answer's tree is freed off the request: thousands of small allocations)
            if body.len() >= FREE_LATER_BYTES {
                fhirsmith_next::free_later(output.resource);
            }
            bytes_response_ct(StatusCode::OK, ct, body)
        }
        WireFormat::Xml(ct) => match fhirsmith_next::xml::to_xml(&output.resource, release) {
            Ok(xml) => {
                if xml.len() >= FREE_LATER_BYTES {
                    fhirsmith_next::free_later(output.resource);
                }
                bytes_response_ct(StatusCode::OK, ct, Bytes::from(xml))
            }
            Err(err) => Error::new(500, "exception", format!("XML serialization failed: {err}"))
                .into_response_as(WireFormat::DEFAULT_JSON, release),
        },
    }
}

/// An answer this large (its JSON text) is freed after it is sent (`catalog_response_as`).
const FREE_LATER_BYTES: usize = 256 * 1024;

/// The compact JSON text of `value` (the bytes `to_string` gives, written to a buffer
/// directly rather than through `fmt`).
pub(super) fn json_bytes(value: &impl serde::Serialize) -> Bytes {
    Bytes::from(serde_json::to_vec(value).expect("JSON is serializable"))
}

/// A successful response for a body already in compact JSON form.
pub(super) fn body_response_ct(content_type: &'static str, body: Body) -> Response {
    (
        StatusCode::OK,
        [
            (header::CONTENT_TYPE, content_type),
            (header::CACHE_CONTROL, "no-store"),
        ],
        body,
    )
        .into_response()
}

pub(super) fn bytes_response_ct(
    status: StatusCode,
    content_type: &'static str,
    body: Bytes,
) -> Response {
    (
        status,
        [
            (header::CONTENT_TYPE, content_type),
            (header::CACHE_CONTROL, "no-store"),
        ],
        body,
    )
        .into_response()
}

pub(super) fn ok_as(resource: Value, format: WireFormat, release: Release) -> Response {
    respond_as(StatusCode::OK, resource, format, release)
}
