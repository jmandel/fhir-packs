//! Pure HTTP route parsing, segment percent-decoding, operation naming, and request cost classification.
use super::Error;
use axum::http::Method;
use fhirsmith_next::release::Release;

#[derive(Debug)]
pub(super) enum Route {
    Root,
    Metadata,
    Versions,
    Search {
        kind: &'static str,
        /// The path after the endpoint, as asked for: a search's links repeat it
        /// (tx/workers/search.js buildSearchBundle, `req.path`).
        path: String,
    },
    Read {
        kind: &'static str,
        id: String,
    },
    Operation {
        kind: &'static str,
        id: Option<String>,
        operation: &'static str,
    },
    CacheControl,
    /// `$closure`: answered by `closure_request` when turned on, else 501
    Closure,
}

impl Route {
    /// The route of a request, as FHIRsmith's router finds it (tx/tx.js setupRoutes): literal
    /// segments match without regard to case (Express), every terminology operation answers
    /// GET and POST, a read answers GET (and HEAD, which is a GET without the body), and
    /// anything else gets the router's own answers: 405 for another method on a resource,
    /// 501 for `$closure` (off unless an administrator turns it on), and the fallback's 404
    /// naming what was not found.
    pub(super) fn parse(method: &Method, path: &str, release: Release) -> Result<Self, Error> {
        let endpoint = release.endpoint();
        let mount = if path.starts_with("/tx/") { "/tx" } else { "" };
        let rest = path
            .strip_prefix(mount)
            .and_then(|p| p.strip_prefix(endpoint))
            .filter(|rest| rest.starts_with('/'))
            .ok_or_else(|| Error::new(404, "not-found", "Unknown endpoint"))?;
        let unknown = || {
            let what = if rest.contains('$') {
                "operation"
            } else {
                "path"
            };
            Error::new(
                404,
                "not-found",
                format!("Unknown {what} on this server: {method} {mount}{endpoint}{rest}"),
            )
        };
        let read = *method == Method::GET;
        let call = read || *method == Method::POST;
        // Express ignores one trailing slash
        let segments: Vec<_> = rest[1..]
            .strip_suffix('/')
            .unwrap_or(&rest[1..])
            .split('/')
            .collect();
        let literal = |segment: &str, expected: &str| segment.eq_ignore_ascii_case(expected);
        match segments.as_slice() {
            [""] if read && rest == "/" => return Ok(Self::Root),
            [one] if read && literal(one, "metadata") => return Ok(Self::Metadata),
            [one] if read && literal(one, "$versions") => return Ok(Self::Versions),
            [one] if call && literal(one, "$cache-control") => return Ok(Self::CacheControl),
            [one] if call && literal(one, "$closure") => return Ok(Self::Closure),
            _ => {}
        }
        let Some(kind) = ["ValueSet", "CodeSystem", "ConceptMap"]
            .into_iter()
            .find(|kind| literal(segments[0], kind))
        else {
            return Err(unknown());
        };
        match segments.as_slice() {
            [_] if read => Ok(Self::Search {
                kind,
                path: rest.to_owned(),
            }),
            [_, search] if *method == Method::POST && literal(search, "_search") => {
                Ok(Self::Search {
                    kind,
                    path: rest.to_owned(),
                })
            }
            [_, operation] if call && operation_name(kind, operation, false).is_some() => {
                Ok(Self::Operation {
                    kind,
                    id: None,
                    operation: operation_name(kind, operation, false).unwrap_or_default(),
                })
            }
            [_, operation]
                if matches!(kind, "CodeSystem" | "ValueSet")
                    && literal(operation, "$batch-validate-code") =>
            {
                Ok(Self::Operation {
                    kind,
                    id: None,
                    operation: "batch-validate-code",
                })
            }
            [_, id] if decoded(id).starts_with('$') && read => Err(Error::new(
                404,
                "not-found",
                format!("Unknown operation: {}", decoded(id)),
            )),
            [_, id] if id.starts_with('$') => Err(unknown()),
            [_, id] if read => Ok(Self::Read {
                kind,
                id: decoded(id),
            }),
            [_, _]
                if matches!(
                    *method,
                    Method::PUT | Method::POST | Method::DELETE | Method::PATCH
                ) =>
            {
                Err(Error::new(
                    405,
                    "not-supported",
                    format!("Method {method} is not supported"),
                ))
            }
            [_, id, operation] if call && operation_name(kind, operation, true).is_some() => {
                Ok(Self::Operation {
                    kind,
                    id: Some(decoded(id)),
                    operation: operation_name(kind, operation, true).unwrap_or_default(),
                })
            }
            _ => Err(unknown()),
        }
    }

    pub(super) fn operation(&self) -> Option<&'static str> {
        match self {
            Self::Operation { operation, .. } => Some(operation),
            _ => None,
        }
    }

    /// Cheap classification without JSON parsing: `Some(true)` if known costly, `Some(false)`
    /// if known quick, or `None` when a JSON `ValueSet/$validate-code` body must be parsed
    /// off the async reactor thread to inspect its `"url"` parameter.
    pub(super) fn classify_cheap(
        &self,
        query: &[(String, String)],
        body: &[u8],
        is_json_body: bool,
        costly: impl Fn(&str) -> bool,
    ) -> Option<bool> {
        let carries = |name: &[u8]| body.windows(name.len()).any(|w| w == name);
        match self {
            Self::Operation {
                operation: "expand" | "batch-validate-code",
                ..
            } => Some(true),
            Self::Operation {
                kind: "ValueSet",
                operation: "validate-code",
                id: None,
            } => {
                if carries(b"\"valueSet\"")
                    || carries(b"\"tx-resource\"")
                    || carries(b"value=\"valueSet\"")
                    || carries(b"value=\"tx-resource\"")
                    || query
                        .iter()
                        .any(|(key, value)| key == "url" && costly(value))
                {
                    Some(true)
                } else if is_json_body && carries(b"\"url\"") {
                    None
                } else {
                    Some(false)
                }
            }
            Self::Operation {
                kind: "ValueSet",
                operation: "validate-code",
                ..
            } => Some(
                carries(b"\"valueSet\"")
                    || carries(b"\"tx-resource\"")
                    || carries(b"value=\"valueSet\"")
                    || carries(b"value=\"tx-resource\""),
            ),
            _ => Some(false),
        }
    }

    /// Whether the request may run long, so that it must leave one worker to the others: an
    /// expansion, a batch, or a ValueSet validation that brings its own definitions (an inline
    /// `valueSet` or `tx-resource`), whose cost has no bound, or names one by `url` that
    /// `costly` says needs a costly set evaluation (an ECL or regex filter). A validation
    /// against another value set the server holds is not.
    #[cfg(test)]
    pub(super) fn is_expensive(
        &self,
        query: &[(String, String)],
        body: &[u8],
        costly: impl Fn(&str) -> bool,
    ) -> bool {
        match self.classify_cheap(query, body, true, &costly) {
            Some(v) => v,
            None => fhirsmith_next::json_deep::from_slice::<serde_json::Value>(body).is_ok_and(
                |payload| super::params::explicit_parameter(&payload, "url").is_some_and(&costly),
            ),
        }
    }
}

/// A path segment with its percent-escapes decoded, as Express decodes a route parameter.
pub(super) fn decoded(segment: &str) -> String {
    let bytes = segment.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        let hex = |b: u8| (b as char).to_digit(16);
        match (
            bytes[i],
            bytes.get(i + 1).copied().and_then(hex),
            bytes.get(i + 2).copied().and_then(hex),
        ) {
            (b'%', Some(high), Some(low)) => {
                out.push((high * 16 + low) as u8);
                i += 3;
            }
            (byte, _, _) => {
                out.push(byte);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// The operation a path segment names, as FHIRsmith registers its routes (tx/tx.js); a batch
/// is a type-level operation only.
pub(super) fn operation_name(kind: &str, segment: &str, instance: bool) -> Option<&'static str> {
    let operations: &[(&str, &str)] = match kind {
        "ValueSet" => &[
            ("$expand", "expand"),
            ("$compare", "compare"),
            ("$validate-code", "validate-code"),
            ("$batch-validate-code", "batch-validate-code"),
        ],
        "CodeSystem" => &[
            ("$subsumes", "subsumes"),
            ("$lookup", "lookup"),
            ("$validate-code", "validate-code"),
            ("$batch-validate-code", "batch-validate-code"),
        ],
        _ => &[("$translate", "translate")],
    };
    operations
        .iter()
        .find(|(name, operation)| {
            name.eq_ignore_ascii_case(segment) && !(instance && *operation == "batch-validate-code")
        })
        .map(|(_, operation)| *operation)
}
