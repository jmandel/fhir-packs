//! HTTP error mapping (`OperationOutcome` responses, session errors, overload refusals).
use super::{
    CACHE_HEADER,
    negotiate::{WireFormat, bytes_response_ct, json_bytes, respond_as},
};
use crate::session::SessionError;
use axum::{
    body::Bytes,
    http::{HeaderMap, HeaderValue, StatusCode, header},
    response::{IntoResponse, Response},
};
use fhirsmith_next::release::Release;
use serde_json::{Value, json};

pub(super) struct Error {
    pub(super) status: u16,
    pub(super) outcome: Value,
    /// An overload refusal: the response says when to try again (`Retry-After`).
    pub(super) retry: bool,
}

impl Error {
    pub(super) fn new(status: u16, code: &str, message: impl Into<String>) -> Self {
        let tx_code = match code {
            "exception" | "invalid" => "invalid-data",
            other => other,
        };
        Self::coded(status, code, tx_code, message)
    }

    pub(super) fn coded(
        status: u16,
        code: &str,
        tx_code: &str,
        message: impl Into<String>,
    ) -> Self {
        let message = message.into();
        Self {
            status,
            outcome: json!({"resourceType":"OperationOutcome","issue":[{
                "severity":"error","code":code,"diagnostics":message,
                "details":{"text":message,"coding":[{"system":"http://hl7.org/fhir/tools/CodeSystem/tx-issue-type","code":tx_code}]}
            }]}),
            retry: false,
        }
    }

    pub(super) fn queue_full() -> Self {
        Self::busy("Terminology request queue is full")
    }

    /// 503 for a server that is busy now: the request may be sent again in a second.
    pub(super) fn busy(message: &str) -> Self {
        Self {
            retry: true,
            ..Self::new(503, "too-costly", message)
        }
    }

    pub(super) fn unavailable() -> Self {
        Self::new(503, "exception", "Terminology worker pool is shutting down")
    }

    pub(super) fn timeout() -> Self {
        Self::new(503, "too-costly", "Terminology request deadline exceeded")
    }

    pub(super) fn worker_failed() -> Self {
        Self::new(500, "exception", "Terminology worker failed")
    }

    /// FHIRsmith's CACHE_ID_DUPLICATE (tx/workers/worker.js setupAdditionalResources), a
    /// thrown Issue: no diagnostics.
    pub(super) fn duplicate_cache_id(combined: &str) -> Self {
        Self::coded(
            400,
            "invalid",
            "cache-id-duplicate",
            format!("The request carried multiple {CACHE_HEADER} headers (combined value '{combined}'). This is a client error: each request must carry exactly one cache-id. It usually means the client started a second cache on a connection that already had one, without removing the first header."),
        )
        .with_message_id("CACHE_ID_DUPLICATE")
        .into_issue()
    }

    /// As FHIRsmith reports a thrown Issue: no diagnostics.
    pub(super) fn into_issue(mut self) -> Self {
        if let Some(issue) = self.outcome["issue"][0].as_object_mut() {
            issue.remove("diagnostics");
        }
        self
    }

    pub(super) fn with_message_id(mut self, id: &str) -> Self {
        self.outcome["issue"][0]["extension"] = json!([{
            "url":"http://hl7.org/fhir/StructureDefinition/operationoutcome-message-id",
            "valueString":id
        }]);
        self
    }

    pub(super) fn from_session(error: SessionError, cache_id: &str, headers: &HeaderMap) -> Self {
        let (state, message_id) = match error {
            SessionError::Unknown => ("was never issued on this endpoint", "CACHE_ID_UNKNOWN"),
            SessionError::Expired => ("expired after being idle", "CACHE_ID_EXPIRED"),
            SessionError::Closed => ("was closed by the client", "CACHE_ID_CLOSED"),
            SessionError::TooLarge => {
                return Self::new(
                    413,
                    "too-costly",
                    "Resources exceed the configured session size limit",
                );
            }
            SessionError::StoreFull => {
                return Self::busy("Session storage capacity is full");
            }
            SessionError::Busy(error) => {
                eprintln!("Session store busy: {error}");
                return Self::busy("Resource session store is busy; retry the request");
            }
            SessionError::Storage(error) => {
                eprintln!("Session store failed: {error}");
                return Self::new(
                    500,
                    "exception",
                    "Unable to access the resource session store",
                );
            }
        };
        // FHIRsmith throws an Issue (no diagnostics); its CACHE_ID_UNKNOWN text
        // (translations/Messages.properties). Its other texts name times this server
        // does not keep.
        let english = if message_id == "CACHE_ID_UNKNOWN" {
            format!(
                "The cache '{cache_id}' was never issued by this server, and this server has no record of it ever existing. Caches are created with $cache-control?mode=start, and a cache-id is only valid on the server instance and endpoint that issued it - either it was issued somewhere else, or this server has restarted since it was issued"
            )
        } else {
            format!("Cache-id '{cache_id}' {state}")
        };
        let accept_language = headers
            .get(header::ACCEPT_LANGUAGE)
            .and_then(|value| value.to_str().ok());
        let text = fhirsmith_next::engine::localise_message(accept_language, message_id, &english);
        Self::coded(404, "not-found", "cache-id-unknown", text)
            .with_message_id(message_id)
            .into_issue()
    }

    /// The error answer of a traced request carries the trace (fhirsmith_next::trace).
    pub(super) fn with_trace(mut self) -> Self {
        let result = fhirsmith_next::trace::summarise(&self.outcome, self.status);
        if let Some(trace) = fhirsmith_next::trace::finish(result) {
            fhirsmith_next::trace::attach(&mut self.outcome, &trace);
        }
        self
    }

    pub(super) fn into_response_as(self, format: WireFormat, release: Release) -> Response {
        let mut response = respond_as(
            StatusCode::from_u16(self.status).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR),
            self.outcome,
            format,
            release,
        );
        if self.retry {
            response
                .headers_mut()
                .insert(header::RETRY_AFTER, HeaderValue::from_static("1"));
        }
        response
    }
}

impl From<fhirsmith_next::TxError> for Error {
    fn from(error: fhirsmith_next::TxError) -> Self {
        Self {
            status: error.status,
            outcome: error.outcome(),
            retry: false,
        }
    }
}

impl IntoResponse for Error {
    fn into_response(self) -> Response {
        self.into_response_as(WireFormat::DEFAULT_JSON, Release::R4)
    }
}

pub(super) fn client_too_busy(format: WireFormat, release: Release) -> Response {
    let mut response = match format {
        WireFormat::Json(ct) => {
            static BODY: std::sync::OnceLock<Bytes> = std::sync::OnceLock::new();
            let body = BODY.get_or_init(|| {
                json_bytes(
                    &Error::new(
                        429,
                        "too-costly",
                        "Too many concurrent costly terminology requests for this client",
                    )
                    .outcome,
                )
            });
            bytes_response_ct(StatusCode::TOO_MANY_REQUESTS, ct, body.clone())
        }
        WireFormat::Xml(_) => Error::new(
            429,
            "too-costly",
            "Too many concurrent costly terminology requests for this client",
        )
        .into_response_as(format, release),
    };
    response
        .headers_mut()
        .insert(header::RETRY_AFTER, HeaderValue::from_static("1"));
    response
}

/// `Error::queue_full`'s response, its body written once for JSON: refusing should cost little.
pub(super) fn queue_full(format: WireFormat, release: Release) -> Response {
    let mut response = match format {
        WireFormat::Json(ct) => {
            static BODY: std::sync::OnceLock<Bytes> = std::sync::OnceLock::new();
            let body = BODY.get_or_init(|| json_bytes(&Error::queue_full().outcome));
            bytes_response_ct(StatusCode::SERVICE_UNAVAILABLE, ct, body.clone())
        }
        WireFormat::Xml(_) => Error::queue_full().into_response_as(format, release),
    };
    response
        .headers_mut()
        .insert(header::RETRY_AFTER, HeaderValue::from_static("1"));
    response
}
