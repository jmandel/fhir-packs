//! Shared FHIR terminology execution and JSON response inspection helpers for integration tests.
#![allow(dead_code)]

use fhirsmith_next::{
    Catalog, TxError,
    engine::{execute, execute_release},
    release::Release,
};
use serde_json::{Value, json};
use std::collections::BTreeSet;
use std::sync::Arc;

/// Build an empty in-memory catalog with no editions or resources.
pub fn empty_catalog() -> Arc<Catalog> {
    Arc::new(Catalog::load(vec![], vec![]).unwrap())
}

/// Execute an R4 FHIR terminology operation with `parameter` entries and unwrap the response.
pub fn run(catalog: &Arc<Catalog>, kind: &str, operation: &str, parameter: Vec<Value>) -> Value {
    try_run(catalog, kind, operation, parameter).unwrap()
}

/// Fallibly execute an R4 FHIR terminology operation with `parameter` entries.
pub fn try_run(
    catalog: &Arc<Catalog>,
    kind: &str,
    operation: &str,
    parameter: Vec<Value>,
) -> Result<Value, TxError> {
    let p = json!({"resourceType": "Parameters", "parameter": parameter});
    execute(&catalog.view(vec![], &p), kind, operation, &p)
}

/// Execute a FHIR terminology operation on a specific `Release` and unwrap the response.
pub fn run_release(
    catalog: &Arc<Catalog>,
    release: Release,
    kind: &str,
    operation: &str,
    parameter: Vec<Value>,
) -> Value {
    let p = json!({"resourceType": "Parameters", "parameter": parameter});
    execute_release(release, &catalog.view(vec![], &p), kind, operation, &p).unwrap()
}

/// Execute `ValueSet/$expand` with `parameter` entries and unwrap the response.
pub fn expand(catalog: &Arc<Catalog>, parameter: Vec<Value>) -> Value {
    run(catalog, "ValueSet", "expand", parameter)
}

/// Collect top-level `expansion.contains[].code` values as owned `String`s.
pub fn codes(expansion: &Value) -> Vec<String> {
    expansion["expansion"]["contains"]
        .as_array()
        .map(|rows| {
            rows.iter()
                .map(|c| c["code"].as_str().unwrap().to_owned())
                .collect()
        })
        .unwrap_or_default()
}

/// Collect top-level `expansion.contains[].code` values as borrowed `&str`s.
pub fn code_strs(expansion: &Value) -> Vec<&str> {
    expansion["expansion"]["contains"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|c| c["code"].as_str())
        .collect()
}

/// Recursively collect all `code` values in `expansion.contains` (including nested `contains`).
pub fn expanded_codes(vs: &Value) -> BTreeSet<String> {
    fn walk(items: &Value, out: &mut BTreeSet<String>) {
        if let Some(arr) = items.as_array() {
            for item in arr {
                if let Some(code) = item["code"].as_str() {
                    out.insert(code.to_owned());
                }
                walk(&item["contains"], out);
            }
        }
    }
    let mut out = BTreeSet::new();
    walk(&vs["expansion"]["contains"], &mut out);
    out
}

/// Find the first parameter named `name` in a FHIR `Parameters` resource.
pub fn param<'a>(out: &'a Value, name: &str) -> Option<&'a Value> {
    out["parameter"]
        .as_array()?
        .iter()
        .find(|p| p["name"] == name)
}

/// Collect all parameters named `name` in a FHIR `Parameters` resource.
pub fn params_named<'a>(out: &'a Value, name: &str) -> Vec<&'a Value> {
    out["parameter"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|p| p["name"] == name)
        .collect()
}

/// Read `valueBoolean` of the first parameter named `name`.
pub fn param_bool(out: &Value, name: &str) -> Option<bool> {
    param(out, name)?.get("valueBoolean")?.as_bool()
}

/// Read a string-like value (`valueString`, `valueCode`, `valueUri`, `valueCanonical`) of the first
/// parameter named `name`.
pub fn param_str<'a>(out: &'a Value, name: &str) -> Option<&'a str> {
    let p = param(out, name)?;
    p["valueString"]
        .as_str()
        .or_else(|| p["valueCode"].as_str())
        .or_else(|| p["valueUri"].as_str())
        .or_else(|| p["valueCanonical"].as_str())
}

/// Collect string-like values across all parameters named `name`.
pub fn param_all_strs(out: &Value, name: &str) -> Vec<String> {
    params_named(out, name)
        .into_iter()
        .filter_map(|p| {
            p["valueString"]
                .as_str()
                .or_else(|| p["valueCode"].as_str())
                .or_else(|| p["valueUri"].as_str())
                .or_else(|| p["valueCanonical"].as_str())
                .map(str::to_owned)
        })
        .collect()
}

/// Return the slice of `OperationOutcome.issue` entries from either a `Parameters` response
/// (via its `"issues"` parameter) or a direct `OperationOutcome`.
pub fn issues_slice(out: &Value) -> &[Value] {
    if out["resourceType"] == "OperationOutcome" {
        return out["issue"].as_array().map(Vec::as_slice).unwrap_or(&[]);
    }
    param(out, "issues")
        .and_then(|p| p["resource"]["issue"].as_array())
        .map(Vec::as_slice)
        .unwrap_or(&[])
}

/// Extract `(severity, first_extension_valueString)` for each issue in `answer`.
pub fn issues(answer: &Value) -> Vec<(String, String)> {
    issues_slice(answer)
        .iter()
        .map(|i| {
            (
                i["severity"].as_str().unwrap_or_default().to_owned(),
                i["extension"][0]["valueString"]
                    .as_str()
                    .unwrap_or("")
                    .to_owned(),
            )
        })
        .collect()
}

/// Extract `(severity, message_id, details_text)` for each issue in `answer`.
pub fn issue_triples(answer: &Value) -> Vec<(String, String, String)> {
    params_named(answer, "issues")
        .into_iter()
        .flat_map(|p| {
            p["resource"]["issue"]
                .as_array()
                .into_iter()
                .flatten()
                .map(|i| {
                    let msg_id = i["extension"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .find(|e| {
                            e["url"]
                                .as_str()
                                .is_some_and(|u| u.ends_with("operationoutcome-message-id"))
                        })
                        .and_then(|e| e["valueString"].as_str())
                        .unwrap_or_default()
                        .to_owned();
                    (
                        i["severity"].as_str().unwrap_or_default().to_owned(),
                        msg_id,
                        i["details"]["text"].as_str().unwrap_or_default().to_owned(),
                    )
                })
        })
        .collect()
}

/// Extract `operationoutcome-message-id` extension values across all issues in `out`.
pub fn issue_ids(out: &Value) -> Vec<String> {
    issues_slice(out)
        .iter()
        .filter_map(|iss| {
            iss["extension"]
                .as_array()?
                .iter()
                .find(|e| {
                    e["url"]
                        .as_str()
                        .is_some_and(|u| u.ends_with("operationoutcome-message-id"))
                })
                .and_then(|e| e["valueString"].as_str())
                .map(str::to_owned)
        })
        .collect()
}

/// Extract `severity` strings across all issues in `out`.
pub fn issue_severities(out: &Value) -> Vec<String> {
    issues_slice(out)
        .iter()
        .filter_map(|iss| iss["severity"].as_str().map(str::to_owned))
        .collect()
}
