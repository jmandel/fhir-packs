//! Shared FHIR `Parameters` JSON builders and accessors used across `tx-fuzz`.

use serde_json::{Map, Value, json};

/// Build a FHIR `Parameters` resource with the given parameter items.
pub fn params(items: Vec<Value>) -> Value {
    json!({
        "resourceType": "Parameters",
        "parameter": items,
    })
}

/// Build a `valueString` parameter item.
pub fn p_str(name: &str, val: impl AsRef<str>) -> Value {
    json!({ "name": name, "valueString": val.as_ref() })
}

/// Build a `valueUri` parameter item.
pub fn p_uri(name: &str, val: impl AsRef<str>) -> Value {
    json!({ "name": name, "valueUri": val.as_ref() })
}

/// Build a `valueCode` parameter item.
pub fn p_code(name: &str, val: impl AsRef<str>) -> Value {
    json!({ "name": name, "valueCode": val.as_ref() })
}

/// Build a `valueBoolean` parameter item.
pub fn p_bool(name: &str, val: bool) -> Value {
    json!({ "name": name, "valueBoolean": val })
}

/// Build a `valueInteger` parameter item.
pub fn p_int(name: &str, val: i64) -> Value {
    json!({ "name": name, "valueInteger": val })
}

/// Returns `true` when `rel` identifies FHIR STU3 (`"r3"`, case-insensitive).
pub fn is_r3(rel: &str) -> bool {
    rel.eq_ignore_ascii_case("r3")
}

/// Returns `true` when `rel` identifies FHIR R5 (`"r5"`, case-insensitive).
pub fn is_r5(rel: &str) -> bool {
    rel.eq_ignore_ascii_case("r5")
}

/// Build a `valueCanonical` parameter item.
pub fn p_canon(name: &str, val: impl AsRef<str>) -> Value {
    json!({ "name": name, "valueCanonical": val.as_ref() })
}

/// Build a canonical parameter item that emits `valueUri` on STU3 (R3 has no `canonical` type)
/// and `valueCanonical` on R4/R5.
pub fn p_canon_rel(rel: &str, name: &str, val: impl AsRef<str>) -> Value {
    if is_r3(rel) {
        p_uri(name, val)
    } else {
        p_canon(name, val)
    }
}

/// Build a `valueCoding` parameter item from an existing `Coding` JSON object.
pub fn p_coding(name: &str, coding: Value) -> Value {
    json!({ "name": name, "valueCoding": coding })
}

/// Build a `valueCoding` parameter item from `(system, code)`.
pub fn p_coding_pair(name: &str, system: impl AsRef<str>, code: impl AsRef<str>) -> Value {
    json!({ "name": name, "valueCoding": { "system": system.as_ref(), "code": code.as_ref() } })
}

/// Build a `valueCodeableConcept` parameter item.
pub fn p_cc(name: &str, cc: Value) -> Value {
    json!({ "name": name, "valueCodeableConcept": cc })
}

/// Build an inline `resource` parameter item.
pub fn p_res(name: &str, resource: Value) -> Value {
    json!({ "name": name, "resource": resource })
}

/// Extract the first string-like `value*` field from a FHIR `Parameters.parameter` object.
pub fn extract_param_string_value(pm: &Map<String, Value>) -> Option<&str> {
    for vk in [
        "valueString",
        "valueCode",
        "valueUri",
        "valueCanonical",
        "valueUrl",
        "valueId",
    ] {
        if let Some(s) = pm.get(vk).and_then(Value::as_str) {
            return Some(s);
        }
    }
    None
}

/// Find the first parameter entry by `name` in a FHIR `Parameters` JSON document.
pub fn find_param<'a>(doc: &'a Value, name: &str) -> Option<&'a Value> {
    doc.get("parameter")?
        .as_array()?
        .iter()
        .find(|p| p.get("name").and_then(Value::as_str) == Some(name))
}

/// Find the first parameter entry object by `name` in a FHIR `Parameters` JSON document.
pub fn find_param_obj<'a>(doc: &'a Value, name: &str) -> Option<&'a Map<String, Value>> {
    find_param(doc, name).and_then(Value::as_object)
}

/// Extract a string-like value (`valueString`/`valueCode`/`valueUri`/`valueCanonical`/`valueUrl`/`valueId`)
/// for the first parameter with the given `name`.
pub fn param_str<'a>(doc: &'a Value, name: &str) -> Option<&'a str> {
    find_param_obj(doc, name).and_then(extract_param_string_value)
}

/// Extract a `valueBoolean` for the first parameter with the given `name`.
pub fn param_bool(doc: &Value, name: &str) -> Option<bool> {
    find_param_obj(doc, name)?
        .get("valueBoolean")
        .and_then(Value::as_bool)
}
