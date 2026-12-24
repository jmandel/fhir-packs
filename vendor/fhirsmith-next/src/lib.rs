//! Shared request-scoped terminology execution.
#![cfg_attr(target_arch = "wasm32", allow(dead_code))] // Native test, warmup and fuzz entry points.
extern crate self as fhirsmith_next;

pub mod cache;
mod catalog;
pub mod client_statements;
#[cfg(not(target_arch = "wasm32"))]
pub mod closure;
mod concept_names;
#[cfg(not(target_arch = "wasm32"))]
pub mod digest_cache;
#[cfg(not(target_arch = "wasm32"))]
pub mod ecosystem;
pub mod edition;
pub mod engine;
pub mod fact;
mod finite;
mod finite_geography;
#[doc(hidden)]
#[cfg(not(target_arch = "wasm32"))]
pub mod fuzz_hooks;
#[cfg(not(target_arch = "wasm32"))]
mod hgvs;
#[doc(hidden)]
#[cfg(not(target_arch = "wasm32"))]
pub mod http;
mod indexed;
pub mod json_deep;
pub mod json_parse;
mod json_text;
mod layer_store;
#[cfg(not(target_arch = "wasm32"))]
pub mod manifest;
#[cfg(not(target_arch = "wasm32"))]
pub mod metrics;
#[cfg(not(target_arch = "wasm32"))]
pub mod ocl;
#[cfg(not(target_arch = "wasm32"))]
pub mod outbound;
pub mod package_store;
pub mod release;
pub mod reuse;
#[doc(hidden)]
#[cfg(not(target_arch = "wasm32"))]
pub mod session;
#[cfg(not(target_arch = "wasm32"))]
pub mod shadow;
pub mod text_search;
#[doc(hidden)]
pub mod timing;
pub mod trace;
pub mod vcl;
pub mod xml;
#[cfg(not(target_arch = "wasm32"))]
pub use hgvs::{DEFAULT_ENDPOINT as HGVS_DEFAULT_ENDPOINT, Limits as HgvsLimits};
pub use indexed::{FileStamp, Indexed, SourceFile, ValueSetRow, json_digest};
pub(crate) use indexed::{LanguagePreferences, compile_filter_regex};
pub mod modifiers;
mod packed;
mod parameter_policy;
pub mod parity;
mod procedural;
#[cfg(not(target_arch = "wasm32"))]
mod reclaim;
#[cfg(target_arch = "wasm32")]
mod reclaim {
    pub(crate) fn later<T>(v: T) {
        drop(v)
    }
    pub(crate) fn settle() {}
}
pub use catalog::{
    PackFallback, PointProvider,
    Catalog, EditionOverrides, Hit, IdSpace, LazyEntry, LazyExtra, ParameterIndex, RowSet,
    UnindexedCs, View, id_order, indexes_parameter, is_tx_support_package, needs_nesting_refusal,
    placeholder, placeholder_number,
};
use serde_json::{Value, json};

#[derive(Debug, Clone)]
pub struct TxError {
    pub status: u16,
    pub code: String,
    pub message: String,
    terminology: Option<(String, String)>,
    /// the expression and further issues, kept out of line so that the error stays small
    detail: Option<Box<Detail>>,
    diagnostics: bool,
}

#[derive(Debug, Clone, Default)]
struct Detail {
    expression: Option<Box<str>>,
    /// further issues reported beside the error (warnings that may explain it)
    issues: Vec<Value>,
    /// diagnostics of their own beside the terminology coding (an explanation)
    diagnostics: Option<Box<str>>,
}

/// The expression of an error that names the filters of the clause it came from, which
/// the clause fills in (`Clause::locate`) where the selection does not know it.
pub(crate) const CLAUSE_FILTER: &str = "\u{0}clause.filter";

impl TxError {
    pub fn new(status: u16, code: &str, message: impl Into<String>) -> Self {
        Self {
            status,
            code: code.to_owned(),
            message: message.into(),
            terminology: None,
            detail: None,
            diagnostics: false,
        }
    }
    /// Repeats the message as diagnostics beside the terminology coding.
    pub(crate) fn with_diagnostics(mut self) -> Self {
        self.diagnostics = true;
        self
    }
    /// A text of its own as diagnostics beside the terminology coding (an explanation).
    pub(crate) fn with_diagnostics_text(mut self, text: String) -> Self {
        self.detail.get_or_insert_default().diagnostics = Some(text.into_boxed_str());
        self
    }
    pub fn with_terminology(mut self, tx_code: &str, message_id: &str) -> Self {
        self.terminology = Some((tx_code.to_owned(), message_id.to_owned()));
        self
    }
    pub(crate) fn expression(&self) -> Option<&str> {
        self.detail.as_ref().and_then(|d| d.expression.as_deref())
    }
    pub(crate) fn with_issues(mut self, issues: Vec<Value>) -> Self {
        if !issues.is_empty() {
            self.detail.get_or_insert_default().issues.extend(issues);
        }
        self
    }
    /// Whether the error carries the given FHIRsmith message id.
    pub(crate) fn has_message_id(&self, id: &str) -> bool {
        self.terminology.as_ref().is_some_and(|(_, m)| m == id)
    }
    /// The FHIRsmith message id carried by this error, if non-empty.
    pub(crate) fn message_id(&self) -> Option<&str> {
        self.terminology
            .as_ref()
            .map(|(_, m)| m.as_str())
            .filter(|m| !m.is_empty())
    }
    /// Further issues attached beside the primary error, if any.
    pub(crate) fn extra_issues_mut(&mut self) -> Option<&mut [Value]> {
        self.detail.as_mut().map(|d| d.issues.as_mut_slice())
    }
    pub(crate) fn with_expression(mut self, path: String) -> Self {
        self.detail.get_or_insert_default().expression = Some(path.into_boxed_str());
        self
    }
    pub fn outcome(&self) -> Value {
        let mut issue =
            json!({"severity":"error","code":self.code,"details":{"text":self.message}});
        // (a placeholder a clause fills in is never reported as it is: `CLAUSE_FILTER`)
        if let Some(path) = self.expression().filter(|p| *p != CLAUSE_FILTER) {
            issue["expression"] = json!([path]);
        }
        if let Some((tx, id)) = &self.terminology {
            issue["details"]["coding"] =
                json!([{"system":"http://hl7.org/fhir/tools/CodeSystem/tx-issue-type","code":tx}]);
            if !id.is_empty() {
                issue["extension"] = json!([{"url":"http://hl7.org/fhir/StructureDefinition/operationoutcome-message-id","valueString":id}]);
            }
            if let Some(text) = self.detail.as_ref().and_then(|d| d.diagnostics.as_deref()) {
                issue["diagnostics"] = text.into();
            } else if self.diagnostics {
                issue["diagnostics"] = self.message.clone().into();
            }
        } else {
            // Every error names a tx-issue-type; one raised without names the default for
            // its issue type (FHIRsmith tx/library/operation-outcome.js DEFAULT_TX_ISSUE_TYPE)
            issue["details"]["coding"] = json!([{"system":"http://hl7.org/fhir/tools/CodeSystem/tx-issue-type",
                "code":default_tx_issue_type(&self.code)}]);
            issue["diagnostics"] = self.message.clone().into();
        }
        let mut issues = vec![issue];
        issues.extend(self.detail.iter().flat_map(|d| d.issues.iter().cloned()));
        object([
            ("resourceType", "OperationOutcome".into()),
            ("issue", issues.into()),
        ])
    }
    pub fn unsupported(message: impl Into<String>) -> Self {
        Self::new(422, "not-supported", message)
    }
    /// The error as FHIRsmith reports a thrown `Issue` (operation-outcome.js Issue.asIssue):
    /// the default tx-issue-type for its issue type when none is named, and no diagnostics.
    pub(crate) fn into_issue(mut self) -> Self {
        if self.terminology.is_none() {
            self.terminology = Some((default_tx_issue_type(&self.code).to_owned(), String::new()));
        }
        self
    }
}
fn default_tx_issue_type(code: &str) -> &'static str {
    match code {
        "not-found" => "not-found",
        "code-invalid" => "invalid-code",
        "business-rule" => "business-rule",
        "too-costly" => "too-costly",
        "not-supported" => "not-supported",
        _ => "invalid-data",
    }
}
impl std::fmt::Display for TxError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.message)
    }
}
impl std::error::Error for TxError {}
pub struct Page {
    pub codes: Vec<String>,
    pub total: usize,
    pub closed: bool,
}
/// `v.get(k)`: a small object's names compared one by one (a JSON object keeps its order,
/// so its map hashes each name looked up, with SipHash: most of reading a concept's fields).
#[inline]
pub(crate) fn get<'a>(v: &'a Value, k: &str) -> Option<&'a Value> {
    let map = v.as_object()?;
    if map.len() <= 8 {
        return map
            .iter()
            .find(|(name, _)| name.as_str() == k)
            .map(|(_, value)| value);
    }
    map.get(k)
}
/// Frees `value` on the thread that frees evicted cache entries (`reclaim`), not on the
/// request: a large answer's tree is freed after it is sent.
pub fn free_later<T: Send + 'static>(value: T) {
    reclaim::later(value)
}
/// Wait until what was handed to the freeing thread (`free_later`) is freed.
#[doc(hidden)]
pub fn settle_freed() {
    reclaim::settle()
}
/// A Parameters entry's `name` (`get`: no hash of the name for a small entry).
pub fn parameter_name(v: &Value) -> Option<&str> {
    get(v, "name").and_then(Value::as_str)
}
pub(crate) fn list<'a>(v: &'a Value, k: &str) -> &'a [Value] {
    get(v, k)
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or_default()
}
/// A JSON object of the pairs, in order, the values moved in (`json!` copies a value it is
/// given by serialising it).
pub fn object<const N: usize>(pairs: [(&str, Value); N]) -> Value {
    let mut map = serde_json::Map::with_capacity(N);
    for (key, value) in pairs {
        map.insert(key.to_owned(), value);
    }
    Value::Object(map)
}
pub(crate) fn field<'a>(v: &'a Value, k: &str) -> &'a str {
    get(v, k).and_then(Value::as_str).unwrap_or("")
}
pub(crate) fn primitive(p: &Value) -> Option<&Value> {
    p.as_object()?
        .iter()
        .find(|(k, _)| k.starts_with("value"))
        .map(|(_, v)| v)
}

pub mod clock;
#[cfg(target_arch = "wasm32")]
mod ecosystem {
    use crate::TxError;
    pub enum EcosystemResolver {}
    #[derive(Clone)]
    pub struct VirtualProvider {
        pub server: String,
        pub system: String,
        pub version: Option<String>,
    }

    impl VirtualProvider {
        pub fn vurl(&self) -> String {
            match &self.version {
                Some(v) if !v.is_empty() => format!("{}|{v}", self.system),
                _ => self.system.clone(),
            }
        }

        /// HTTP 422 `not-supported` OperationOutcome matching `cs-virtual.js` `#notSupported`.
        pub fn not_supported(&self, operation: &str) -> TxError {
            TxError::new(
            422,
            "not-supported",
            format!(
                "{} is not held on this server, and is provided by {}, but '{operation}' isn't supported for code systems on other servers",
                self.vurl(),
                self.server
            ),
        )
        .with_terminology("not-found", "")
        }
    }
    pub(crate) fn unavailable_message(vurl: &str, why: &str) -> String {
        format!(
            "'{vurl}' could not be looked for on the server in the terminology ecosystem that provides it: {why}"
        )
    }
}
#[cfg(target_arch = "wasm32")]
mod hgvs {
    pub const HGVS: &str = "http://varnomen.hgvs.org";
    pub enum Service {}
    pub enum Decision {}
    impl Decision {
        pub fn reason(&self) -> Option<&str> {
            None
        }
    }
}
#[cfg(target_arch = "wasm32")]
mod ocl {
    pub enum OclProvider {}
    impl OclProvider {
        pub fn cached_code_systems(&self) -> Vec<std::sync::Arc<crate::Indexed>> {
            match *self {}
        }
    }
    #[derive(Clone)]
    pub struct OclRemoteCs {
        pub system: String,
        pub version: Option<String>,
    }
}
