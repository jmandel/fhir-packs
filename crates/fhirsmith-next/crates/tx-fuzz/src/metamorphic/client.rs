//! HTTP execution (`MetaClient`), response parsing, and expansion extraction helpers.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::fhir_params::find_param;
use crate::stateful::send_request;
use crate::types::{FuzzCase, HttpResponse};

use super::MetamorphicConfig;

#[derive(Clone)]
pub(super) struct MetaClient {
    http: reqwest::Client,
    pub(super) cfg: Arc<MetamorphicConfig>,
}

impl MetaClient {
    pub(super) fn new(cfg: Arc<MetamorphicConfig>) -> Result<Self, String> {
        let http = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(Duration::from_millis(cfg.timeout_ms))
            .pool_max_idle_per_host(cfg.concurrency * 2 + 16)
            .build()
            .map_err(|e| format!("reqwest client build failed: {e}"))?;
        Ok(Self { http, cfg })
    }

    pub(super) async fn send(&self, base_url: &str, case: &FuzzCase) -> HttpResponse {
        send_request(&self.http, base_url, case).await
    }

    pub(super) async fn post_params(
        &self,
        base_url: &str,
        release: &str,
        path: &str,
        params: Vec<Value>,
        headers: BTreeMap<String, String>,
    ) -> HttpResponse {
        let body = crate::fhir_params::params(params);
        let mut case = FuzzCase::post("meta", "metamorphic", "op", release, path, body);
        case.headers = headers;
        self.send(base_url, &case).await
    }

    pub(super) async fn probe_release(&self, base_url: &str, release: &str) -> bool {
        let case = FuzzCase::get("probe", "metamorphic", "probe", release, "/metadata");
        let resp = self.send(base_url, &case).await;
        resp.transport_error.is_none() && resp.status == 200
    }
}

pub(super) fn parse_json_body(resp: &HttpResponse) -> Result<Value, String> {
    if let Some(ref err) = resp.transport_error {
        return Err(format!("transport error: {err}"));
    }
    serde_json::from_str::<Value>(&resp.raw_body)
        .map_err(|e| format!("invalid JSON (status {}): {e}", resp.status))
}

pub(super) fn has_error_issue_in_params(doc: &Value) -> Option<String> {
    let issues = find_param(doc, "issues")
        .and_then(|p| p.get("resource"))
        .and_then(|r| r.get("issue"))
        .and_then(Value::as_array)?;
    for iss in issues {
        let sev = iss.get("severity").and_then(Value::as_str).unwrap_or("");
        if sev == "error" || sev == "fatal" {
            let code = iss.get("code").and_then(Value::as_str).unwrap_or("");
            let text = iss
                .get("details")
                .and_then(|d| d.get("text"))
                .and_then(Value::as_str)
                .or_else(|| iss.get("diagnostics").and_then(Value::as_str))
                .unwrap_or("");
            return Some(format!("{sev}/{code}: {text}"));
        }
    }
    None
}

/// Flattened concept entry extracted from `ValueSet.expansion.contains`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExpandedConcept {
    pub system: String,
    pub version: String,
    pub code: String,
    pub display: Option<String>,
    pub inactive: bool,
    pub is_abstract: bool,
    pub depth: usize,
}

impl ExpandedConcept {
    pub fn key(&self) -> (String, String, String) {
        (self.system.clone(), self.version.clone(), self.code.clone())
    }
}

/// Recursively flatten `ValueSet.expansion.contains` in DFS pre-order.
pub fn flatten_contains(vs: &Value) -> Vec<ExpandedConcept> {
    let mut out = Vec::new();
    if let Some(arr) = vs
        .get("expansion")
        .and_then(|e| e.get("contains"))
        .and_then(Value::as_array)
    {
        collect_contains_rec(arr, 0, &mut out);
    }
    out
}

fn collect_contains_rec(items: &[Value], depth: usize, out: &mut Vec<ExpandedConcept>) {
    for item in items {
        let system = item
            .get("system")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string();
        let version = item
            .get("version")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string();
        let code = item
            .get("code")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string();
        let display = item
            .get("display")
            .and_then(Value::as_str)
            .map(str::to_string);
        let inactive = item
            .get("inactive")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let is_abstract = item
            .get("abstract")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        if !code.is_empty() || !system.is_empty() {
            out.push(ExpandedConcept {
                system,
                version,
                code,
                display,
                inactive,
                is_abstract,
                depth,
            });
        }
        if let Some(children) = item.get("contains").and_then(Value::as_array) {
            collect_contains_rec(children, depth + 1, out);
        }
    }
}

pub(super) fn expansion_total(vs: &Value) -> Option<usize> {
    vs.get("expansion")?
        .get("total")?
        .as_u64()
        .map(|n| n as usize)
}

pub(super) fn expansion_offset(vs: &Value) -> Option<usize> {
    vs.get("expansion")?
        .get("offset")?
        .as_u64()
        .map(|n| n as usize)
}
