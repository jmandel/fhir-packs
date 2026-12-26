//! Narrow accepted non-semantic variation classifiers, backed by declarative `BugRule` descriptors.

use serde_json::{Map, Value};

use super::canon::{canonical_sort_key, strict_json_equal, value_without_key};
use super::diff::normalize_endpoint;
use super::upstream_bugs::{
    extract_request_param_values, is_rust_invalid_json_400_oo, issue_details_text,
    issue_message_id, issue_tx_type_code, raw_json_has_f64_overflow_number,
    request_is_xml_content_type, request_raw_body,
};
use super::{BugRule, CompareCtx, CompareOptions, evaluate_rules};
use crate::types::{FuzzCase, Tier};

/// `NON_SEMANTIC:json_huge_number_400_wording`:
/// Raw JSON request contains a number literal overflowing IEEE-754 `f64` (e.g. `1e309`).
/// BOTH Rust and JS reject with HTTP 400 `OperationOutcome`, differing only in error wording:
/// Rust rejects at JSON parsing (`Invalid JSON: number out of range`), whereas JS `JSON.parse`
/// evaluates `1e309` to `Infinity` (serialized/coerced to `null` or missing param) and rejects
/// downstream during FHIR parameter validation.
fn matches_non_semantic_json_huge_number_400_wording(ctx: &CompareCtx<'_>) -> bool {
    let &CompareCtx {
        case,
        rust_status,
        r_doc,
        js_status,
        j_doc,
        ..
    } = ctx;
    if rust_status != 400 || js_status != 400 {
        return false;
    }
    let Some(raw) = case.raw_body.as_deref() else {
        return false;
    };
    if !raw_json_has_f64_overflow_number(raw) {
        return false;
    }
    if !is_rust_invalid_json_400_oo(r_doc) {
        return false;
    }
    let Some(jm) = j_doc.as_object() else {
        return false;
    };
    if jm.get("resourceType").and_then(Value::as_str) != Some("OperationOutcome") {
        return false;
    }
    let Some(j_first) = jm
        .get("issue")
        .and_then(Value::as_array)
        .and_then(|arr| arr.first())
        .and_then(Value::as_object)
    else {
        return false;
    };
    let Some(message) = issue_details_text(j_first) else {
        return false;
    };
    let expected = (message.starts_with("The parameter '")
        && message.contains("has the value null as a value"))
        || (normalize_endpoint(&case.path).ends_with("/$lookup")
            && message == "Must provide either coding parameter, or system and code parameters");
    expected
        && jm["issue"]
            .as_array()
            .is_some_and(|issues| issues.len() == 1)
        && strict_json_equal(
            &value_without_key(r_doc, "issue"),
            &value_without_key(j_doc, "issue"),
        )
        && j_first.get("severity").and_then(Value::as_str) == Some("error")
        && j_first.get("code").and_then(Value::as_str) == Some("invalid")
}

pub(super) fn set_issue_details_text(issue: &Value, replacement: &str) -> Value {
    let mut cloned = issue.clone();
    if let Some(details) = cloned
        .as_object_mut()
        .and_then(|m| m.get_mut("details"))
        .and_then(Value::as_object_mut)
        && details.get("text").is_some_and(Value::is_string)
    {
        details.insert("text".to_string(), Value::String(replacement.to_string()));
    }
    cloned
}

/// `NON_SEMANTIC:ecl_parser_wording`:
/// Fires ONLY when BOTH return HTTP 400 `OperationOutcome` with the same issue count, and EVERY
/// differing field is `$.issue[i].details.text` where BOTH Rust and JS have `code == "invalid"`,
/// `tx-issue-type == "vs-invalid"`, matching `operationoutcome-message-id` in
/// `{"INVALID_ECL", "VALUESET_CONTAINS_ECL_INVALID"}`, AND both texts share the exact prefix
/// `"Invalid ECL expression: '<expr>': ("`.
fn matches_non_semantic_ecl_parser_wording(ctx: &CompareCtx<'_>) -> bool {
    let &CompareCtx {
        rust_status,
        r_doc,
        js_status,
        j_doc,
        ..
    } = ctx;
    if rust_status != 400 || js_status != 400 {
        return false;
    }
    let (Some(rm), Some(jm)) = (r_doc.as_object(), j_doc.as_object()) else {
        return false;
    };
    if rm.get("resourceType").and_then(Value::as_str) != Some("OperationOutcome")
        || jm.get("resourceType").and_then(Value::as_str) != Some("OperationOutcome")
    {
        return false;
    }
    if !strict_json_equal(
        &value_without_key(r_doc, "issue"),
        &value_without_key(j_doc, "issue"),
    ) {
        return false;
    }
    let (Some(r_issues), Some(j_issues)) = (
        rm.get("issue").and_then(Value::as_array),
        jm.get("issue").and_then(Value::as_array),
    ) else {
        return false;
    };
    if r_issues.is_empty() || r_issues.len() != j_issues.len() {
        return false;
    }

    let mut saw_ecl_diff = false;
    for (ri, ji) in r_issues.iter().zip(j_issues.iter()) {
        if strict_json_equal(ri, ji) {
            continue;
        }
        let (Some(rim), Some(jim)) = (ri.as_object(), ji.as_object()) else {
            return false;
        };
        if rim.get("code").and_then(Value::as_str) != Some("invalid")
            || jim.get("code").and_then(Value::as_str) != Some("invalid")
            || issue_tx_type_code(rim) != Some("vs-invalid")
            || issue_tx_type_code(jim) != Some("vs-invalid")
        {
            return false;
        }
        let r_mid = issue_message_id(rim);
        let j_mid = issue_message_id(jim);
        if r_mid != j_mid || !matches!(r_mid, Some("INVALID_ECL" | "VALUESET_CONTAINS_ECL_INVALID"))
        {
            return false;
        }
        let (Some(r_txt), Some(j_txt)) = (issue_details_text(rim), issue_details_text(jim)) else {
            return false;
        };
        let (Some((r_pre, _)), Some((j_pre, _))) =
            (r_txt.split_once("': ("), j_txt.split_once("': ("))
        else {
            return false;
        };
        if !r_pre.starts_with("Invalid ECL expression: '") || r_pre != j_pre {
            return false;
        }
        if !strict_json_equal(
            &set_issue_details_text(ri, "<ECL_SYNTAX_ERROR>"),
            &set_issue_details_text(ji, "<ECL_SYNTAX_ERROR>"),
        ) {
            return false;
        }
        saw_ecl_diff = true;
    }
    saw_ecl_diff
}

/// `NON_SEMANTIC:invalid_regex_engine_wording`:
/// Fires ONLY when BOTH return HTTP 422 single-issue `OperationOutcome` with `code == "exception"`,
/// `tx-issue-type == "vs-invalid"`, `operationoutcome-message-id == "INVALID_REGEX"`, the ONLY
/// differing field is `$.issue[0].details.text`, AND both texts share the exact same
/// `"The regex '<pat>' is not valid: "` prefix (differing only in regex engine diagnostic prose:
/// Rust `regex` crate vs JS `re2js`).
fn matches_non_semantic_invalid_regex_engine_wording(ctx: &CompareCtx<'_>) -> bool {
    let &CompareCtx {
        rust_status,
        r_doc,
        js_status,
        j_doc,
        ..
    } = ctx;
    if rust_status != 422 || js_status != 422 {
        return false;
    }
    let (Some(rm), Some(jm)) = (r_doc.as_object(), j_doc.as_object()) else {
        return false;
    };
    if rm.get("resourceType").and_then(Value::as_str) != Some("OperationOutcome")
        || jm.get("resourceType").and_then(Value::as_str) != Some("OperationOutcome")
    {
        return false;
    }
    if !strict_json_equal(
        &value_without_key(r_doc, "issue"),
        &value_without_key(j_doc, "issue"),
    ) {
        return false;
    }
    let (Some(r_issues), Some(j_issues)) = (
        rm.get("issue").and_then(Value::as_array),
        jm.get("issue").and_then(Value::as_array),
    ) else {
        return false;
    };
    if r_issues.len() != 1 || j_issues.len() != 1 {
        return false;
    }
    let (ri, ji) = (&r_issues[0], &j_issues[0]);
    if strict_json_equal(ri, ji) {
        return false;
    }
    let (Some(rim), Some(jim)) = (ri.as_object(), ji.as_object()) else {
        return false;
    };
    if rim.get("code").and_then(Value::as_str) != Some("exception")
        || jim.get("code").and_then(Value::as_str) != Some("exception")
        || issue_tx_type_code(rim) != Some("vs-invalid")
        || issue_tx_type_code(jim) != Some("vs-invalid")
        || issue_message_id(rim) != Some("INVALID_REGEX")
        || issue_message_id(jim) != Some("INVALID_REGEX")
    {
        return false;
    }
    let (Some(r_txt), Some(j_txt)) = (issue_details_text(rim), issue_details_text(jim)) else {
        return false;
    };
    let (Some((r_pre, r_rest)), Some((j_pre, j_rest))) = (
        r_txt.split_once("' is not valid: "),
        j_txt.split_once("' is not valid: "),
    ) else {
        return false;
    };
    if !r_pre.starts_with("The regex '")
        || r_pre != j_pre
        || r_rest.is_empty()
        || j_rest.is_empty()
        || r_txt == j_txt
    {
        return false;
    }
    strict_json_equal(
        &set_issue_details_text(ri, "<INVALID_REGEX_ERROR>"),
        &set_issue_details_text(ji, "<INVALID_REGEX_ERROR>"),
    )
}

fn mask_diagnostics_param_only(val: &Value) -> Option<Value> {
    let mut out = val.clone();
    let params = out.get_mut("parameter")?.as_array_mut()?;
    let mut masked = false;
    for p in params {
        if p.get("name").and_then(Value::as_str) == Some("diagnostics")
            && p.get("valueString").is_some_and(Value::is_string)
        {
            p["valueString"] = Value::String("<DIAGNOSTICS_TRACE>".into());
            masked = true;
        }
    }
    masked.then_some(out)
}

/// `NON_SEMANTIC:diagnostics_trace_param`:
/// Fires ONLY when the request explicitly requested `diagnostics=true`, BOTH return HTTP 200
/// `Parameters`, and the ONLY differing field(s) are `Parameters.parameter[name="diagnostics"].valueString`.
fn matches_non_semantic_diagnostics_trace_param(ctx: &CompareCtx<'_>) -> bool {
    let &CompareCtx {
        case,
        rust_status,
        r_doc,
        js_status,
        j_doc,
        ..
    } = ctx;
    if rust_status != 200 || js_status != 200 {
        return false;
    }
    let requested_diagnostics = extract_request_param_values(case, "diagnostics")
        .iter()
        .any(|v| v.eq_ignore_ascii_case("true"));
    if !requested_diagnostics {
        return false;
    }
    if r_doc.get("resourceType").and_then(Value::as_str) != Some("Parameters")
        || j_doc.get("resourceType").and_then(Value::as_str) != Some("Parameters")
    {
        return false;
    }
    matches!((mask_diagnostics_param_only(r_doc),mask_diagnostics_param_only(j_doc)),
        (Some(r),Some(j)) if strict_json_equal(&r,&j))
}

const METADATA_IDENTITY_KEYS: &[&str] = &[
    "date",
    "version",
    "name",
    "title",
    "description",
    "publisher",
    "contact",
    "software",
    "implementation",
    "url",
];

fn strip_top_level_keys(doc: &Value, keys: &[&str]) -> Value {
    let Some(map) = doc.as_object() else {
        return doc.clone();
    };
    let mut out = Map::with_capacity(map.len());
    for (k, v) in map {
        if !keys.contains(&k.as_str()) {
            out.insert(k.clone(), v.clone());
        }
    }
    Value::Object(out)
}

const R3_METADATA_IDENTITY_PARAM_NAMES: &[&str] = &[
    "url",
    "version",
    "date",
    "name",
    "title",
    "description",
    "publisher",
];

fn path_has_terminology_mode(path: &str) -> bool {
    let Some((_, query_part)) = path.split_once('?') else {
        return false;
    };
    let query = query_part.split('#').next().unwrap_or(query_part);
    form_urlencoded::parse(query.as_bytes())
        .any(|(k, v)| k == "mode" && v.eq_ignore_ascii_case("terminology"))
}

fn param_value_keys(param: &Value) -> Vec<&str> {
    let Some(m) = param.as_object() else {
        return Vec::new();
    };
    m.keys()
        .map(String::as_str)
        .filter(|k| *k != "name")
        .collect()
}

type R3MetadataIdentitySig = Vec<(String, Vec<String>)>;

/// Normalize R3 `/metadata?mode=terminology` `Parameters`:
/// returns `(leading_identity_signature, canonical_body_params)` where leading server-identity
/// parameters (`url`, `version`, `date`, ...) retain only `(name, value_key_shape)` and each
/// `system` entry's immediately-following `version` entries are sorted canonically so version
/// order differences for identical sets are absorbed while missing/extra systems or versions
/// still fail equality.
fn normalize_r3_terminology_metadata_params(
    params: &[Value],
) -> Option<(R3MetadataIdentitySig, Vec<Value>)> {
    let mut idx = 0usize;
    let mut header_sig = Vec::new();
    while idx < params.len() {
        let name = params[idx].get("name").and_then(Value::as_str)?;
        if !R3_METADATA_IDENTITY_PARAM_NAMES.contains(&name) {
            break;
        }
        let mut keys: Vec<String> = param_value_keys(&params[idx])
            .into_iter()
            .map(ToString::to_string)
            .collect();
        keys.sort_unstable();
        header_sig.push((name.to_string(), keys));
        idx += 1;
    }

    let mut body = Vec::with_capacity(params.len().saturating_sub(idx));
    while idx < params.len() {
        let p = &params[idx];
        let name = p.get("name").and_then(Value::as_str)?;
        body.push(p.clone());
        idx += 1;
        if name == "system" {
            let start = idx;
            while idx < params.len()
                && params[idx].get("name").and_then(Value::as_str) == Some("version")
            {
                idx += 1;
            }
            let mut versions: Vec<Value> = params[start..idx].to_vec();
            versions.sort_by_key(canonical_sort_key);
            body.extend(versions);
        }
    }
    Some((header_sig, body))
}

/// `NON_SEMANTIC:metadata_server_identity`:
/// Fires ONLY on `GET /metadata` or `GET /metadata?mode=terminology` (HTTP 200, JSON or XML) when
/// the ONLY diffs are server identity fields:
/// - `CapabilityStatement` / `TerminologyCapabilities`: top-level server identity fields (`date`,
///   `version`, `name`, `title`, `description`, `publisher`, `contact`, `software`,
///   `implementation`, `url`).
/// - R3 `GET /metadata?mode=terminology` (`Parameters`): leading server-identity parameters
///   (`url`, `version`, `date`, ...) and per-system `version` ordering when identical sets.
///
/// Any semantic capability/format/extension/terminology diff stays `SEMANTIC_DIFF`!
fn matches_non_semantic_metadata_server_identity(ctx: &CompareCtx<'_>) -> bool {
    let &CompareCtx {
        case,
        rust_status,
        r_doc,
        js_status,
        j_doc,
        ..
    } = ctx;
    if rust_status != 200 || js_status != 200 {
        return false;
    }
    if !case.method.eq_ignore_ascii_case("GET") || normalize_endpoint(&case.path) != "/metadata" {
        return false;
    }
    let r_rt = r_doc.get("resourceType").and_then(Value::as_str);
    let j_rt = j_doc.get("resourceType").and_then(Value::as_str);
    if r_rt != j_rt {
        return false;
    }
    match r_rt {
        Some("CapabilityStatement" | "TerminologyCapabilities") => strict_json_equal(
            &strip_top_level_keys(r_doc, METADATA_IDENTITY_KEYS),
            &strip_top_level_keys(j_doc, METADATA_IDENTITY_KEYS),
        ),
        Some("Parameters") if case.release == "r3" && path_has_terminology_mode(&case.path) => {
            if !strict_json_equal(
                &value_without_key(r_doc, "parameter"),
                &value_without_key(j_doc, "parameter"),
            ) {
                return false;
            }
            let (Some(r_params), Some(j_params)) = (
                r_doc.get("parameter").and_then(Value::as_array),
                j_doc.get("parameter").and_then(Value::as_array),
            ) else {
                return false;
            };
            let (Some((r_hdr, r_body)), Some((j_hdr, j_body))) = (
                normalize_r3_terminology_metadata_params(r_params),
                normalize_r3_terminology_metadata_params(j_params),
            ) else {
                return false;
            };
            r_hdr == j_hdr
                && r_body.len() == j_body.len()
                && r_body
                    .iter()
                    .zip(j_body.iter())
                    .all(|(a, b)| strict_json_equal(a, b))
        }
        _ => false,
    }
}

/// `NON_SEMANTIC:xml_parser_error_wording`:
/// Fires ONLY when BOTH Rust and JS return HTTP 400 single-issue `OperationOutcome` with
/// `severity == "error"`, `code == "invalid"`, `tx-issue-type == "invalid-data"` on an XML
/// request, AND either:
/// - (A) Both `details.text` start with `"Invalid XML: "` (differing only in XML parser wording /
///   `diagnostics` mirroring `details.text`), OR
/// - (B) The XML request carries `<valueInteger>` / `<valueUnsignedInt>` / `<valuePositiveInt>`
///   with a non-whole numeric value (e.g. `12.5`, `xmlw-r3-00129`) where Rust rejects during XML
///   parsing (`Invalid XML: Invalid integer ...`) and JS rejects immediately in `parameter-types.js`
///   (`TX_PARAM_INVALID_VALUE`, `is a JSON whole number`).
fn matches_non_semantic_xml_parser_error_wording(ctx: &CompareCtx<'_>) -> bool {
    let &CompareCtx {
        case,
        rust_status,
        r_doc,
        js_status,
        j_doc,
        ..
    } = ctx;
    if rust_status != 400 || js_status != 400 {
        return false;
    }
    if !request_is_xml_content_type(case) {
        return false;
    }
    let (Some(rm), Some(jm)) = (r_doc.as_object(), j_doc.as_object()) else {
        return false;
    };
    if rm.get("resourceType").and_then(Value::as_str) != Some("OperationOutcome")
        || jm.get("resourceType").and_then(Value::as_str) != Some("OperationOutcome")
    {
        return false;
    }
    if !strict_json_equal(
        &value_without_key(r_doc, "issue"),
        &value_without_key(j_doc, "issue"),
    ) {
        return false;
    }
    let (Some(r_issues), Some(j_issues)) = (
        rm.get("issue").and_then(Value::as_array),
        jm.get("issue").and_then(Value::as_array),
    ) else {
        return false;
    };
    if r_issues.len() != 1 || j_issues.len() != 1 {
        return false;
    }
    let (ri, ji) = (&r_issues[0], &j_issues[0]);
    if strict_json_equal(ri, ji) {
        return false;
    }
    let (Some(rim), Some(jim)) = (ri.as_object(), ji.as_object()) else {
        return false;
    };
    if rim.get("severity").and_then(Value::as_str) != Some("error")
        || jim.get("severity").and_then(Value::as_str) != Some("error")
        || rim.get("code").and_then(Value::as_str) != Some("invalid")
        || jim.get("code").and_then(Value::as_str) != Some("invalid")
        || issue_tx_type_code(rim) != Some("invalid-data")
        || issue_tx_type_code(jim) != Some("invalid-data")
    {
        return false;
    }
    let (Some(r_txt), Some(j_txt)) = (issue_details_text(rim), issue_details_text(jim)) else {
        return false;
    };
    if r_txt == j_txt {
        return false;
    }

    // Branch A: both sides returned XML parser error wording (`Invalid XML: ...`)
    if r_txt.starts_with("Invalid XML: ") && j_txt.starts_with("Invalid XML: ") {
        let normalize_xml_err = |issue: &Value, orig_txt: &str| -> Value {
            let mut out = set_issue_details_text(issue, "<XML_PARSER_ERROR>");
            if let Some(m) = out.as_object_mut()
                && m.get("diagnostics").and_then(Value::as_str) == Some(orig_txt)
            {
                m.insert(
                    "diagnostics".to_string(),
                    Value::String("<XML_PARSER_ERROR>".to_string()),
                );
            }
            out
        };
        return strict_json_equal(&normalize_xml_err(ri, r_txt), &normalize_xml_err(ji, j_txt));
    }

    // Branch B: non-whole numeric value in XML `<valueInteger|UnsignedInt|PositiveInt>` (e.g. `12.5`),
    // rejected at XML parse time by Rust and at `parameter-types.js` (`TX_PARAM_INVALID_VALUE`) by JS.
    let rust_xml_int_err = r_txt.starts_with("Invalid XML: Invalid integer '")
        || r_txt.starts_with("Invalid XML: Invalid unsignedInt '")
        || r_txt.starts_with("Invalid XML: Invalid positiveInt '")
        || (r_txt.starts_with("Invalid XML: ")
            && (r_txt.contains("/valueInteger/@value: '")
                || r_txt.contains("/valueUnsignedInt/@value: '")
                || r_txt.contains("/valuePositiveInt/@value: '"))
            && (r_txt.ends_with("' is not an integer")
                || r_txt.ends_with("' is not an unsignedInt")
                || r_txt.ends_with("' is not a positiveInt")));
    let js_whole_num_err = issue_message_id(jim) == Some("TX_PARAM_INVALID_VALUE")
        && j_txt.contains("which isn't valid: a value")
        && j_txt.contains("is a JSON whole number");
    let req_has_xml_int_elem = request_raw_body(case).is_some_and(|raw| {
        raw.contains("<valueInteger")
            || raw.contains("<valueUnsignedInt")
            || raw.contains("<valuePositiveInt")
    });
    if rust_xml_int_err && js_whole_num_err && req_has_xml_int_elem {
        let mut r_norm = set_issue_details_text(ri, "<XML_INT_PARSE_ERROR>");
        if let Some(m) = r_norm.as_object_mut()
            && m.get("diagnostics").and_then(Value::as_str) == Some(r_txt)
        {
            m.shift_remove("diagnostics");
        }
        let mut j_norm = set_issue_details_text(ji, "<XML_INT_PARSE_ERROR>");
        if let Some(m) = j_norm.as_object_mut() {
            if m.get("expression")
                .and_then(Value::as_array)
                .is_some_and(|arr| {
                    !arr.is_empty()
                        && arr.iter().all(|v| {
                            v.as_str()
                                .is_some_and(|s| s.starts_with("Parameters.parameter["))
                        })
                })
            {
                m.shift_remove("expression");
            }
            if m.get("extension")
                .and_then(Value::as_array)
                .is_some_and(|arr| {
                    arr.len() == 1
                        && arr[0].as_object().is_some_and(|e| {
                            e.get("url").and_then(Value::as_str)
                                == Some(
                                    "http://hl7.org/fhir/StructureDefinition/operationoutcome-message-id",
                                )
                                && e.get("valueString").and_then(Value::as_str)
                                    == Some("TX_PARAM_INVALID_VALUE")
                        })
                })
            {
                m.shift_remove("extension");
            }
        }
        return strict_json_equal(&r_norm, &j_norm);
    }

    false
}

fn is_closed_cache_oo_prose_only_diff(r_oo: &Value, j_oo: &Value) -> bool {
    let (Some(rm), Some(jm)) = (r_oo.as_object(), j_oo.as_object()) else {
        return false;
    };
    if rm.get("resourceType").and_then(Value::as_str) != Some("OperationOutcome")
        || jm.get("resourceType").and_then(Value::as_str) != Some("OperationOutcome")
    {
        return false;
    }
    if !strict_json_equal(
        &value_without_key(r_oo, "issue"),
        &value_without_key(j_oo, "issue"),
    ) {
        return false;
    }
    let (Some(r_issues), Some(j_issues)) = (
        rm.get("issue").and_then(Value::as_array),
        jm.get("issue").and_then(Value::as_array),
    ) else {
        return false;
    };
    if r_issues.is_empty() || r_issues.len() != j_issues.len() {
        return false;
    }

    let mut saw_closed_diff = false;
    for (ri, ji) in r_issues.iter().zip(j_issues.iter()) {
        if strict_json_equal(ri, ji) {
            continue;
        }
        let (Some(rim), Some(jim)) = (ri.as_object(), ji.as_object()) else {
            return false;
        };
        if rim.get("code").and_then(Value::as_str) != Some("not-found")
            || jim.get("code").and_then(Value::as_str) != Some("not-found")
            || issue_message_id(rim) != Some("CACHE_ID_CLOSED")
            || issue_message_id(jim) != Some("CACHE_ID_CLOSED")
        {
            return false;
        }
        let (Some(r_txt), Some(j_txt)) = (issue_details_text(rim), issue_details_text(jim)) else {
            return false;
        };
        let r_low = r_txt.to_ascii_lowercase();
        let j_low = j_txt.to_ascii_lowercase();
        if !(r_low.contains("was closed")
            && r_low.contains("by the client")
            && j_low.contains("was closed")
            && j_low.contains("by the client"))
        {
            return false;
        }
        if !strict_json_equal(
            &set_issue_details_text(ri, "<CACHE_CLOSED_PROSE>"),
            &set_issue_details_text(ji, "<CACHE_CLOSED_PROSE>"),
        ) {
            return false;
        }
        saw_closed_diff = true;
    }
    saw_closed_diff
}

/// `NON_SEMANTIC:cache_closed_prose`:
/// Fires ONLY when BOTH return the same status (200 on `/$cache-control` or 404 on closed cache
/// use), and the ONLY diff is the closed-cache `details.text` prose where BOTH have
/// `CACHE_ID_CLOSED` and say `"was closed"` `"by the client"`.
fn matches_non_semantic_cache_closed_prose(ctx: &CompareCtx<'_>) -> bool {
    let &CompareCtx {
        case,
        rust_status,
        r_doc,
        js_status,
        j_doc,
        ..
    } = ctx;
    if rust_status != js_status {
        return false;
    }
    if rust_status == 404 {
        return is_closed_cache_oo_prose_only_diff(r_doc, j_doc);
    }
    if rust_status == 200
        && normalize_endpoint(&case.path) == "/$cache-control"
        && r_doc.get("resourceType").and_then(Value::as_str) == Some("Parameters")
        && j_doc.get("resourceType").and_then(Value::as_str) == Some("Parameters")
        && strict_json_equal(
            &value_without_key(r_doc, "parameter"),
            &value_without_key(j_doc, "parameter"),
        )
        && let (Some(r_params), Some(j_params)) = (
            r_doc.get("parameter").and_then(Value::as_array),
            j_doc.get("parameter").and_then(Value::as_array),
        )
        && r_params.len() == j_params.len()
    {
        let mut saw_closed_outcome = false;
        for (rp, jp) in r_params.iter().zip(j_params.iter()) {
            if strict_json_equal(rp, jp) {
                continue;
            }
            if rp.get("name").and_then(Value::as_str) != Some("outcome")
                || jp.get("name").and_then(Value::as_str) != Some("outcome")
                || !strict_json_equal(
                    &value_without_key(rp, "resource"),
                    &value_without_key(jp, "resource"),
                )
            {
                return false;
            }
            let (Some(r_res), Some(j_res)) = (rp.get("resource"), jp.get("resource")) else {
                return false;
            };
            if !is_closed_cache_oo_prose_only_diff(r_res, j_res) {
                return false;
            }
            saw_closed_outcome = true;
        }
        return saw_closed_outcome;
    }
    false
}

/// `NON_SEMANTIC:validate_issues_order`:
/// Fires ONLY when BOTH Rust and JS return HTTP 200 `Parameters` whose non-`issues` parameters
/// are strictly equal, and whose `issues` (`OperationOutcome`) parameter(s) contain the exact same
/// multiset of `issue` objects differing only in array order.
fn matches_non_semantic_validate_issues_order(ctx: &CompareCtx<'_>) -> bool {
    let &CompareCtx {
        rust_status,
        r_doc,
        js_status,
        j_doc,
        ..
    } = ctx;
    if rust_status != 200 || js_status != 200 {
        return false;
    }
    if r_doc.get("resourceType").and_then(Value::as_str) != Some("Parameters")
        || j_doc.get("resourceType").and_then(Value::as_str) != Some("Parameters")
    {
        return false;
    }
    if !strict_json_equal(
        &value_without_key(r_doc, "parameter"),
        &value_without_key(j_doc, "parameter"),
    ) {
        return false;
    }
    let (Some(r_params), Some(j_params)) = (
        r_doc.get("parameter").and_then(Value::as_array),
        j_doc.get("parameter").and_then(Value::as_array),
    ) else {
        return false;
    };
    if r_params.len() != j_params.len() {
        return false;
    }
    let mut saw_reordered_issues = false;
    for (rp, jp) in r_params.iter().zip(j_params.iter()) {
        if strict_json_equal(rp, jp) {
            continue;
        }
        if rp.get("name").and_then(Value::as_str) != Some("issues")
            || jp.get("name").and_then(Value::as_str) != Some("issues")
        {
            return false;
        }
        if !strict_json_equal(
            &value_without_key(rp, "resource"),
            &value_without_key(jp, "resource"),
        ) {
            return false;
        }
        let (Some(r_res), Some(j_res)) = (rp.get("resource"), jp.get("resource")) else {
            return false;
        };
        if r_res.get("resourceType").and_then(Value::as_str) != Some("OperationOutcome")
            || j_res.get("resourceType").and_then(Value::as_str) != Some("OperationOutcome")
        {
            return false;
        }
        if !strict_json_equal(
            &value_without_key(r_res, "issue"),
            &value_without_key(j_res, "issue"),
        ) {
            return false;
        }
        let (Some(r_issues), Some(j_issues)) = (
            r_res.get("issue").and_then(Value::as_array),
            j_res.get("issue").and_then(Value::as_array),
        ) else {
            return false;
        };
        if r_issues.len() != j_issues.len() || r_issues.len() < 2 {
            return false;
        }
        let mut r_sorted: Vec<String> = r_issues
            .iter()
            .map(|v| serde_json::to_string(v).unwrap_or_default())
            .collect();
        let mut j_sorted: Vec<String> = j_issues
            .iter()
            .map(|v| serde_json::to_string(v).unwrap_or_default())
            .collect();
        r_sorted.sort();
        j_sorted.sort();
        if r_sorted != j_sorted {
            return false;
        }
        saw_reordered_issues = true;
    }
    saw_reordered_issues
}

// ---------------------------------------------------------------------------
// Declarative accepted non-semantic variation rule table
// ---------------------------------------------------------------------------

pub(super) const NON_SEMANTIC_RULES: &[BugRule] = &[
    BugRule {
        id: "NON_SEMANTIC:validate_issues_order",
        tier: Tier::KnownNonSemanticVariation,
        matcher: matches_non_semantic_validate_issues_order,
    },
    BugRule {
        id: "NON_SEMANTIC:ecl_parser_wording",
        tier: Tier::KnownNonSemanticVariation,
        matcher: matches_non_semantic_ecl_parser_wording,
    },
    BugRule {
        id: "NON_SEMANTIC:invalid_regex_engine_wording",
        tier: Tier::KnownNonSemanticVariation,
        matcher: matches_non_semantic_invalid_regex_engine_wording,
    },
    BugRule {
        id: "NON_SEMANTIC:diagnostics_trace_param",
        tier: Tier::KnownNonSemanticVariation,
        matcher: matches_non_semantic_diagnostics_trace_param,
    },
    BugRule {
        id: "NON_SEMANTIC:metadata_server_identity",
        tier: Tier::KnownNonSemanticVariation,
        matcher: matches_non_semantic_metadata_server_identity,
    },
    BugRule {
        id: "NON_SEMANTIC:xml_parser_error_wording",
        tier: Tier::KnownNonSemanticVariation,
        matcher: matches_non_semantic_xml_parser_error_wording,
    },
    BugRule {
        id: "NON_SEMANTIC:cache_closed_prose",
        tier: Tier::KnownNonSemanticVariation,
        matcher: matches_non_semantic_cache_closed_prose,
    },
    BugRule {
        id: "NON_SEMANTIC:json_huge_number_400_wording",
        tier: Tier::KnownNonSemanticVariation,
        matcher: matches_non_semantic_json_huge_number_400_wording,
    },
];

/// Narrow accepted non-semantic variation classifier (separate from Strict Exact AND separate
/// from Remaining Unexplained Diffs).
pub fn classify_known_non_semantic_variation(
    case: &FuzzCase,
    rust_status: u16,
    r_masked: &Value,
    js_status: u16,
    j_masked: &Value,
) -> Option<String> {
    if rust_status != js_status {
        return None;
    }
    let opts = CompareOptions::strict();
    let ctx = CompareCtx {
        case,
        opts: &opts,
        rust_status,
        r_doc: r_masked,
        js_status,
        j_doc: j_masked,
    };
    evaluate_rules(NON_SEMANTIC_RULES, &ctx).map(|(_, id)| id)
}
