//! Documented upstream JS oracle bug classifiers active on `origin/main` `1fd53e86`, backed by
//! declarative `BugRule` tables.

use std::collections::BTreeSet;

use serde_json::{Map, Value};

use super::canon::{canonical_sort_key, strict_json_equal, value_without_key};
use super::diff::{is_valid_fhir_response, normalize_endpoint};
use super::{BugRule, CompareCtx, CompareOptions, evaluate_rules, normalize_content_type};
use crate::fhir_params::{
    extract_param_string_value, param_bool as find_param_bool, param_str as find_param_str,
};
use crate::types::{FuzzCase, Tier};

fn same_object_keys(a: &Map<String, Value>, b: &Map<String, Value>) -> bool {
    a.len() == b.len() && a.keys().all(|k| b.contains_key(k))
}

/// Surgical, content-verified oracle/server issue classifier.
///
/// Detects objectively invalid JS oracle outputs (`Tier::UpstreamJsBug`), offline oracle errors
/// (`Tier::OracleOffline`), and unhandled Rust 500 crashes (`Tier::RustServerError`). Every
/// upstream rule verifies Rust's response is valid/matching so real Rust bugs are NEVER masked.
pub fn classify_oracle_issue(
    rust_status: u16,
    r_masked: Option<&Value>,
    js_status: u16,
    j_masked: Option<&Value>,
) -> Option<(Tier, String)> {
    let j_str = j_masked
        .and_then(|v| serde_json::to_string(v).ok())
        .unwrap_or_default();

    // 0. Unhandled Rust HTTP 5xx crash (EVEN IF JS also returned 5xx — C5)
    if rust_status >= 500 {
        let sig = if js_status >= 500 {
            format!("RUST_SERVER_ERROR:both_5xx(rust={rust_status},js={js_status})")
        } else {
            format!("RUST_SERVER_ERROR:rust_{rust_status}_crash(js={js_status})")
        };
        return Some((Tier::RustServerError, sig));
    }

    // 1. Offline JS oracle cannot reach external network (e.g. HGVS validator API)
    //    Only classify when Rust handled the request with a valid non-5xx FHIR response.
    if js_status == 500
        && matches!(rust_status, 200 | 400 | 404 | 422)
        && j_str.contains("Non-loopback access disabled")
        && r_masked.is_some_and(|r| is_valid_fhir_response(rust_status, r))
    {
        return Some((
            Tier::OracleOffline,
            "ORACLE_OFFLINE:js_hgvs_no_network".to_string(),
        ));
    }

    // 2. Unhandled JS HTTP 500 crash when Rust handled the request cleanly with a valid FHIR resource
    if js_status == 500
        && matches!(rust_status, 200 | 400 | 404 | 405 | 415 | 422)
        && r_masked.is_some_and(|r| is_valid_fhir_response(rust_status, r))
    {
        return Some((
            Tier::UpstreamJsBug,
            format!("UPSTREAM_JS_BUG:js_500_crash(rust={rust_status})"),
        ));
    }

    None
}

// ---------------------------------------------------------------------------
// Narrow, surgical request-aware UPSTREAM_JS_BUG classifiers (045-062)
// and KNOWN_NON_SEMANTIC_VARIATION classifiers
// ---------------------------------------------------------------------------

pub(super) const TX_ISSUE_TYPE_SYSTEM: &str = "http://hl7.org/fhir/tools/CodeSystem/tx-issue-type";
pub(super) const OO_MSG_ID_EXT_URL: &str =
    "http://hl7.org/fhir/StructureDefinition/operationoutcome-message-id";

pub(super) fn extract_request_param_values(case: &FuzzCase, target_name: &str) -> Vec<String> {
    let mut vals = Vec::new();
    if let Some((_, query_part)) = case.path.split_once('?') {
        let query = query_part.split('#').next().unwrap_or(query_part);
        for (k, v) in form_urlencoded::parse(query.as_bytes()) {
            if k == target_name {
                vals.push(v.into_owned());
            }
        }
    }
    if let Some(body) = &case.body
        && let Some(bm) = body.as_object()
        && bm.get("resourceType").and_then(Value::as_str) == Some("Parameters")
        && let Some(params) = bm.get("parameter").and_then(Value::as_array)
    {
        for p in params {
            if let Some(pm) = p.as_object()
                && pm.get("name").and_then(Value::as_str) == Some(target_name)
            {
                if let Some(s) = extract_param_string_value(pm) {
                    vals.push(s.to_string());
                } else if let Some(b) = pm.get("valueBoolean").and_then(Value::as_bool) {
                    vals.push(if b { "true" } else { "false" }.to_string());
                }
            }
        }
    }
    if let Some(raw) = &case.raw_body {
        for (k, v) in form_urlencoded::parse(raw.as_bytes()) {
            if k == target_name {
                vals.push(v.into_owned());
            }
        }
    }
    vals
}

pub(super) fn issue_tx_type_code(issue: &Map<String, Value>) -> Option<&str> {
    issue
        .get("details")
        .and_then(Value::as_object)
        .and_then(|d| d.get("coding"))
        .and_then(Value::as_array)?
        .iter()
        .find_map(|c| {
            let cm = c.as_object()?;
            if cm.get("system").and_then(Value::as_str) == Some(TX_ISSUE_TYPE_SYSTEM) {
                cm.get("code").and_then(Value::as_str)
            } else {
                None
            }
        })
}

pub(super) fn issue_message_id(issue: &Map<String, Value>) -> Option<&str> {
    issue
        .get("extension")
        .and_then(Value::as_array)?
        .iter()
        .find_map(|e| {
            let em = e.as_object()?;
            if em.get("url").and_then(Value::as_str) == Some(OO_MSG_ID_EXT_URL) {
                em.get("valueString")
                    .or_else(|| em.get("valueCode"))
                    .and_then(Value::as_str)
            } else {
                None
            }
        })
}

pub(super) fn issue_details_text(issue: &Map<String, Value>) -> Option<&str> {
    issue
        .get("details")
        .and_then(Value::as_object)
        .and_then(|d| d.get("text"))
        .and_then(Value::as_str)
}

fn find_part_str<'a>(parts: &'a [Value], name: &str) -> Option<&'a str> {
    parts.iter().find_map(|p| {
        let pm = p.as_object()?;
        if pm.get("name").and_then(Value::as_str) == Some(name) {
            extract_param_string_value(pm)
        } else {
            None
        }
    })
}

fn iter_request_valuesets(case: &FuzzCase) -> Vec<&Value> {
    let mut out = Vec::new();
    let Some(body) = &case.body else {
        return out;
    };
    let Some(bm) = body.as_object() else {
        return out;
    };
    match bm.get("resourceType").and_then(Value::as_str) {
        Some("ValueSet") => out.push(body),
        Some("Parameters") => {
            if let Some(params) = bm.get("parameter").and_then(Value::as_array) {
                for p in params {
                    if let Some(res) = p.get("resource")
                        && res.get("resourceType").and_then(Value::as_str) == Some("ValueSet")
                    {
                        out.push(res);
                    }
                }
            }
        }
        _ => {}
    }
    out
}

fn iter_request_codesystems(case: &FuzzCase) -> Vec<&Value> {
    let mut out = Vec::new();
    let Some(body) = &case.body else {
        return out;
    };
    let Some(bm) = body.as_object() else {
        return out;
    };
    match bm.get("resourceType").and_then(Value::as_str) {
        Some("CodeSystem") => out.push(body),
        Some("Parameters") => {
            if let Some(params) = bm.get("parameter").and_then(Value::as_array) {
                for p in params {
                    if let Some(res) = p.get("resource")
                        && res.get("resourceType").and_then(Value::as_str) == Some("CodeSystem")
                    {
                        out.push(res);
                    }
                }
            }
        }
        _ => {}
    }
    out
}

// A membership exception permits a single result flip and a rejection explanation.
// Everything else, including parameter multiplicity, must still agree.
fn membership_only(negative: &Value, positive: &Value) -> bool {
    fn rest(doc: &Value, rejected: bool) -> Option<Value> {
        let mut copy = doc.clone();
        let params = copy.get_mut("parameter")?.as_array_mut()?;
        let mut names = BTreeSet::new();
        for p in params.iter() {
            let name = p.get("name")?.as_str()?;
            if matches!(name, "result" | "code" | "system" | "message" | "issues")
                && !names.insert(name)
            {
                return None;
            }
            match name {
                "result"
                    if p.as_object()?.len() != 2
                        || p.get("valueBoolean")?.as_bool()? == rejected =>
                {
                    return None;
                }
                "message"
                    if !rejected
                        || !p
                            .get("valueString")?
                            .as_str()?
                            .contains("not in the value set") =>
                {
                    return None;
                }
                "issues"
                    if !rejected
                        || p.pointer("/resource/issue")?.as_array()?.len() != 1
                        || p.pointer("/resource/issue/0/details/coding/0/code")?
                            .as_str()?
                            != "not-in-vs" =>
                {
                    return None;
                }
                _ => {}
            }
        }
        if !["result", "code", "system"]
            .iter()
            .all(|n| names.contains(n))
        {
            return None;
        }
        params.retain(|p| !matches!(p["name"].as_str(), Some("result" | "message" | "issues")));
        Some(copy)
    }
    matches!((rest(negative,true),rest(positive,false)),(Some(a),Some(b)) if strict_json_equal(&a,&b))
}

/// UPSTREAM-BUG-045: Implicit VCL URL (`http://fhir.org/VCL?v1=...`) containing `,` conjunction
/// where JS treats `concept` + `filter` on the same include as a union instead of intersection.
fn matches_045_vcl_and_code_filter_union(ctx: &CompareCtx<'_>) -> bool {
    let &CompareCtx {
        case,
        rust_status,
        r_doc,
        js_status,
        j_doc,
        ..
    } = ctx;
    if rust_status != 200 || js_status != 200 || !is_valid_fhir_response(200, r_doc) {
        return false;
    }
    let has_vcl_conjunction = extract_request_param_values(case, "url")
        .into_iter()
        .any(|u| {
            let Some((_, q)) = u.split_once("http://fhir.org/VCL?") else {
                return false;
            };
            form_urlencoded::parse(q.as_bytes()).any(|(k, v)| {
                k == "v1"
                    && v.contains(',')
                    && (v.contains("<<")
                        || v.contains(">>")
                        || v.contains('=')
                        || v.contains('<')
                        || v.contains('>')
                        || v.contains('~')
                        || v.contains('^'))
            })
        });
    if !has_vcl_conjunction {
        return false;
    }

    let r_rt = r_doc.get("resourceType").and_then(Value::as_str);
    let j_rt = j_doc.get("resourceType").and_then(Value::as_str);
    match (r_rt, j_rt) {
        (Some("ValueSet"), Some("ValueSet")) => {
            if !strict_json_equal(
                &value_without_key(r_doc, "expansion"),
                &value_without_key(j_doc, "expansion"),
            ) {
                return false;
            }
            let (Some(re), Some(je)) = (
                r_doc.get("expansion").and_then(Value::as_object),
                j_doc.get("expansion").and_then(Value::as_object),
            ) else {
                return false;
            };
            if !normalize_endpoint(&case.path).ends_with("/$expand")
                || !strict_json_equal(&expansion_metadata(re), &expansion_metadata(je))
            {
                return false;
            }
            let (Some(rt), Some(jt)) = (
                re.get("total").and_then(Value::as_u64),
                je.get("total").and_then(Value::as_u64),
            ) else {
                return false;
            };
            if rt >= jt {
                return false;
            }
            let r_contains = re
                .get("contains")
                .and_then(Value::as_array)
                .map(Vec::as_slice)
                .unwrap_or(&[]);
            let j_contains = je
                .get("contains")
                .and_then(Value::as_array)
                .map(Vec::as_slice)
                .unwrap_or(&[]);
            if r_contains.len() >= j_contains.len() {
                return false;
            }
            // Each Rust row must match a distinct JS row. A duplicate must
            // never be evidence for two members of the intersection.
            let mut available: BTreeSet<_> = j_contains.iter().map(canonical_sort_key).collect();
            r_contains.iter().all(|row| {
                row.get("code").is_some_and(Value::is_string)
                    && available.remove(&canonical_sort_key(row))
            })
        }
        (Some("Parameters"), Some("Parameters")) => {
            normalize_endpoint(&case.path).ends_with("/$validate-code")
                && membership_only(r_doc, j_doc)
                && find_param_bool(r_doc, "result") == Some(false)
                && find_param_bool(j_doc, "result") == Some(true)
                && find_param_str(r_doc, "code") == find_param_str(j_doc, "code")
                && find_param_str(r_doc, "system") == find_param_str(j_doc, "system")
                && find_param_str(r_doc, "message")
                    .is_some_and(|m| m.contains("is not in the value set"))
        }
        _ => false,
    }
}

/// Helper: check a `$lookup` `Parameters` response where EVERY diff is solely in
/// `property(parent|child).description`, validating each `(code, rust_desc, js_desc)` pair
/// with `check_desc`.
fn check_lookup_parent_child_desc_only(
    case: &FuzzCase,
    rust_status: u16,
    r_doc: &Value,
    js_status: u16,
    j_doc: &Value,
    mut check_desc: impl FnMut(&str, &str, &str) -> bool,
) -> bool {
    if rust_status != 200 || js_status != 200 {
        return false;
    }
    if !normalize_endpoint(&case.path).contains("$lookup") {
        return false;
    }
    let (Some(rm), Some(jm)) = (r_doc.as_object(), j_doc.as_object()) else {
        return false;
    };
    if rm.get("resourceType").and_then(Value::as_str) != Some("Parameters")
        || jm.get("resourceType").and_then(Value::as_str) != Some("Parameters")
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
        rm.get("parameter").and_then(Value::as_array),
        jm.get("parameter").and_then(Value::as_array),
    ) else {
        return false;
    };
    if r_params.len() != j_params.len() {
        return false;
    }

    let mut saw_match = false;
    for (rp, jp) in r_params.iter().zip(j_params.iter()) {
        if strict_json_equal(rp, jp) {
            continue;
        }
        let (Some(rpm), Some(jpm)) = (rp.as_object(), jp.as_object()) else {
            return false;
        };
        if rpm.get("name").and_then(Value::as_str) != Some("property")
            || jpm.get("name").and_then(Value::as_str) != Some("property")
            || !same_object_keys(rpm, jpm)
        {
            return false;
        }
        let (Some(r_parts), Some(j_parts)) = (
            rpm.get("part").and_then(Value::as_array),
            jpm.get("part").and_then(Value::as_array),
        ) else {
            return false;
        };
        if r_parts.len() != j_parts.len() {
            return false;
        }
        let r_pcode = find_part_str(r_parts, "code");
        let j_pcode = find_part_str(j_parts, "code");
        if !matches!(r_pcode, Some("parent" | "child")) || r_pcode != j_pcode {
            return false;
        }
        let Some(target_code) = find_part_str(r_parts, "value") else {
            return false;
        };
        if find_part_str(j_parts, "value") != Some(target_code) {
            return false;
        }

        let mut saw_desc_diff = false;
        for (rpart, jpart) in r_parts.iter().zip(j_parts.iter()) {
            if strict_json_equal(rpart, jpart) {
                continue;
            }
            let (Some(r_pm), Some(j_pm)) = (rpart.as_object(), jpart.as_object()) else {
                return false;
            };
            if r_pm.len() != 2
                || j_pm.len() != 2
                || r_pm.get("name").and_then(Value::as_str) != Some("description")
                || j_pm.get("name").and_then(Value::as_str) != Some("description")
            {
                return false;
            }
            let (Some(r_desc), Some(j_desc)) = (
                r_pm.get("valueString").and_then(Value::as_str),
                j_pm.get("valueString").and_then(Value::as_str),
            ) else {
                return false;
            };
            if !check_desc(target_code, r_desc, j_desc) {
                return false;
            }
            saw_desc_diff = true;
        }
        if !saw_desc_diff {
            return false;
        }
        saw_match = true;
    }
    saw_match
}

fn collect_concepts_in_cs<'a>(
    concepts: &'a [Value],
    target: &str,
    out: &mut Vec<&'a Map<String, Value>>,
) {
    for c in concepts {
        let Some(cm) = c.as_object() else {
            continue;
        };
        if cm.get("code").and_then(Value::as_str) == Some(target) {
            out.push(cm);
        }
        if let Some(sub) = cm.get("concept").and_then(Value::as_array) {
            collect_concepts_in_cs(sub, target, out);
        }
    }
}

fn extract_regional_display_language(case: &FuzzCase) -> Option<String> {
    for v in extract_request_param_values(case, "displayLanguage") {
        if let Some((base, region)) = v.split_once('-')
            && !base.is_empty()
            && !region.is_empty()
        {
            return Some(base.to_ascii_lowercase());
        }
    }
    for (k, v) in &case.headers {
        if k.eq_ignore_ascii_case("accept-language") {
            for part in v.split(',') {
                let tag = part.split(';').next().unwrap_or("").trim();
                if let Some((base, region)) = tag.split_once('-')
                    && !base.is_empty()
                    && !region.is_empty()
                {
                    return Some(base.to_ascii_lowercase());
                }
            }
        }
    }
    None
}

/// UPSTREAM-BUG-055: `$lookup` with regional `displayLanguage` (e.g. `de-DE`, `fr-FR`, `es-AR`)
/// where the ONLY diff is `parent`/`child` `description` falling back to default display in JS
/// while Rust matches the base-language designation.
fn matches_055_matches_for_display_reversed_lang(ctx: &CompareCtx<'_>) -> bool {
    let &CompareCtx {
        case,
        rust_status,
        r_doc,
        js_status,
        j_doc,
        ..
    } = ctx;
    let Some(base_lang) = extract_regional_display_language(case) else {
        return false;
    };
    let inline_cs = iter_request_codesystems(case);
    check_lookup_parent_child_desc_only(
        case,
        rust_status,
        r_doc,
        js_status,
        j_doc,
        |target_code, r_desc, j_desc| {
            if r_desc.is_empty() || r_desc == j_desc {
                return false;
            }
            if inline_cs.is_empty() {
                return false;
            }
            let mut rust_matches_base_desig = false;
            let mut js_matches_base_desig = false;
            let mut target_has_no_display = false;
            for cs in &inline_cs {
                let Some(concepts) = cs.get("concept").and_then(Value::as_array) else {
                    continue;
                };
                let mut matched = Vec::new();
                collect_concepts_in_cs(concepts, target_code, &mut matched);
                for cm in matched {
                    let default_disp = cm.get("display").and_then(Value::as_str).unwrap_or("");
                    if default_disp.is_empty() {
                        target_has_no_display = true;
                    }
                    if let Some(desigs) = cm.get("designation").and_then(Value::as_array) {
                        for d in desigs {
                            let Some(dm) = d.as_object() else {
                                continue;
                            };
                            let lang_eq_base = dm
                                .get("language")
                                .and_then(Value::as_str)
                                .is_some_and(|l| l.eq_ignore_ascii_case(&base_lang));
                            if lang_eq_base {
                                let val = dm.get("value").and_then(Value::as_str);
                                if val == Some(r_desc) {
                                    rust_matches_base_desig = true;
                                }
                                if val == Some(j_desc) {
                                    js_matches_base_desig = true;
                                }
                            }
                        }
                    }
                }
            }
            if j_desc.is_empty() && !target_has_no_display {
                return false;
            }
            rust_matches_base_desig && !js_matches_base_desig
        },
    )
}

/// UPSTREAM-BUG-067: Classic `cs-snomed.js:2844-2854` (`_refinementToRel`) drops concrete-domain
/// SCG refinements (`#num` / `"str"`) because `target === NO_REFERENCE`, so `ValueSet/$validate-code`
/// on a valid concrete SNOMED SCG against a concrete ECL constraint falsely returns `result: false`
/// (`not-in-vs`) while Rust (and PR #489 `0304a0c1` sqlite-v2) return `result: true`.
fn matches_067_scg_concrete_ecl_dropped(ctx: &CompareCtx<'_>) -> bool {
    let &CompareCtx {
        case,
        opts,
        rust_status,
        r_doc,
        js_status,
        j_doc,
    } = ctx;
    if opts.js_sqlite_v2 || rust_status != 200 || js_status != 200 {
        return false;
    }
    if !normalize_endpoint(&case.path).contains("ValueSet/$validate-code") {
        return false;
    }
    if r_doc.get("resourceType").and_then(Value::as_str) != Some("Parameters")
        || j_doc.get("resourceType").and_then(Value::as_str) != Some("Parameters")
    {
        return false;
    }
    let param_str = |doc: &Value, name: &str| -> Option<String> {
        doc.get("parameter")?
            .as_array()?
            .iter()
            .find(|p| p.get("name").and_then(Value::as_str) == Some(name))
            .and_then(|p| {
                p.get("valueString")
                    .or_else(|| p.get("valueCode"))
                    .or_else(|| p.get("valueUri"))
                    .and_then(Value::as_str)
                    .map(str::to_owned)
            })
    };
    let param_bool = |doc: &Value, name: &str| -> Option<bool> {
        doc.get("parameter")?
            .as_array()?
            .iter()
            .find(|p| p.get("name").and_then(Value::as_str) == Some(name))
            .and_then(|p| p.get("valueBoolean").and_then(Value::as_bool))
    };
    if param_bool(r_doc, "result") != Some(true) || param_bool(j_doc, "result") != Some(false) {
        return false;
    }
    if param_str(r_doc, "system").as_deref() != Some("http://snomed.info/sct")
        || param_str(j_doc, "system").as_deref() != Some("http://snomed.info/sct")
    {
        return false;
    }
    let Some(code) = param_str(r_doc, "code") else {
        return false;
    };
    if param_str(j_doc, "code").as_deref() != Some(code.as_str()) {
        return false;
    }
    if !(code.contains(':')
        && (code.contains("= #")
            || code.contains("=#")
            || code.contains("= \"")
            || code.contains("=\"")))
    {
        return false;
    }
    if param_str(r_doc, "version") != param_str(j_doc, "version")
        || param_str(r_doc, "display") != param_str(j_doc, "display")
    {
        return false;
    }
    let has_concrete_ecl = case.body.as_ref().is_some_and(|b| {
        b.get("parameter")
            .and_then(Value::as_array)
            .is_some_and(|ps| {
                ps.iter().any(|p| {
                    p.get("name").and_then(Value::as_str) == Some("valueSet")
                        && p.pointer("/resource/compose/include")
                            .and_then(Value::as_array)
                            .is_some_and(|incs| {
                                incs.iter().any(|inc| {
                                    inc.get("system").and_then(Value::as_str)
                                        == Some("http://snomed.info/sct")
                                        && inc.get("filter").and_then(Value::as_array).is_some_and(
                                            |fs| {
                                                fs.iter().any(|f| {
                                                    f.get("property").and_then(Value::as_str)
                                                        == Some("constraint")
                                                        && f.get("op").and_then(Value::as_str)
                                                            == Some("=")
                                                        && f.get("value")
                                                            .and_then(Value::as_str)
                                                            .is_some_and(|v| {
                                                                v.contains('#') || v.contains('"')
                                                            })
                                                })
                                            },
                                        )
                                })
                            })
                })
            })
    });
    if !has_concrete_ecl || !membership_only(j_doc, r_doc) {
        return false;
    }
    j_doc
        .get("parameter")
        .and_then(Value::as_array)
        .and_then(|ps| {
            ps.iter()
                .find(|p| p.get("name").and_then(Value::as_str) == Some("issues"))
        })
        .and_then(|p| p.pointer("/resource/issue"))
        .and_then(Value::as_array)
        .is_some_and(|issues| {
            issues.len() == 1
                && issues[0]
                    .pointer("/details/coding/0/code")
                    .and_then(Value::as_str)
                    == Some("not-in-vs")
        })
}

const R6_FILTER_OP_EXT_URL: &str =
    "http://hl7.org/fhir/6.0/StructureDefinition/extension-ValueSet.compose.include.filter.op";

fn has_vcl_of_syntax(vcl: &str) -> bool {
    let bytes = vcl.as_bytes();
    for i in 1..bytes.len().saturating_sub(1) {
        if bytes[i] == b'.'
            && matches!(bytes[i - 1], b'}' | b')' | b'*')
            && bytes[i + 1].is_ascii_alphabetic()
        {
            return true;
        }
    }
    false
}

fn request_uses_vcl_or_r6_of_filter(case: &FuzzCase) -> bool {
    let via_vcl_url = extract_request_param_values(case, "url")
        .into_iter()
        .any(|u| {
            let Some((_, q)) = u.split_once("http://fhir.org/VCL?") else {
                return false;
            };
            form_urlencoded::parse(q.as_bytes()).any(|(k, v)| k == "v1" && has_vcl_of_syntax(&v))
        });
    if via_vcl_url {
        return true;
    }
    iter_request_valuesets(case).into_iter().any(|vs| {
        vs.pointer("/compose/include")
            .and_then(Value::as_array)
            .is_some_and(|incs| {
                incs.iter().any(|inc| {
                    inc.get("filter")
                        .and_then(Value::as_array)
                        .is_some_and(|fs| {
                            fs.iter().any(|f| {
                                f.pointer("/_op/extension")
                                    .and_then(Value::as_array)
                                    .is_some_and(|exts| {
                                        exts.iter().any(|ext| {
                                            ext.get("url").and_then(Value::as_str)
                                                == Some(R6_FILTER_OP_EXT_URL)
                                                && ext.get("valueCode").and_then(Value::as_str)
                                                    == Some("of")
                                        })
                                    })
                            })
                        })
                })
            })
    })
}

fn expansion_metadata(exp: &Map<String, Value>) -> Value {
    Value::Object(
        exp.iter()
            .filter(|(key, _)| !matches!(key.as_str(), "total" | "contains"))
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect(),
    )
}

// The of-operator bug changes parentage. Compare all other fields on every
// shared concept and decline the exception for ambiguous repeated rows.
fn flatten_contains_codes(contains: &[Value], out: &mut BTreeSet<String>) -> bool {
    for item in contains {
        if !item.get("code").is_some_and(Value::is_string)
            || !out.insert(canonical_sort_key(&value_without_key(item, "contains")))
        {
            return false;
        }
        if let Some(children) = item.get("contains")
            && !children
                .as_array()
                .is_some_and(|rows| flatten_contains_codes(rows, out))
        {
            return false;
        }
    }
    true
}

/// UPSTREAM-BUG-069: `expand.js:1712` passes `(fc.property, fc.op, fc.value)` and ignores the R6
/// `extension-ValueSet.compose.include.filter.op` (`of`) emitted by `vcl/vcl-parser.js:105,783-796`,
/// so VCL `.property` (`of`) clauses silently expand to empty in JS while Rust includes their codes.
fn matches_069_expand_ignores_vcl_of_op_extension(ctx: &CompareCtx<'_>) -> bool {
    let &CompareCtx {
        case,
        rust_status,
        r_doc,
        js_status,
        j_doc,
        ..
    } = ctx;
    if rust_status != 200 || js_status != 200 || !is_valid_fhir_response(200, r_doc) {
        return false;
    }
    if !normalize_endpoint(&case.path).contains("$expand") {
        return false;
    }
    if r_doc.get("resourceType").and_then(Value::as_str) != Some("ValueSet")
        || j_doc.get("resourceType").and_then(Value::as_str) != Some("ValueSet")
    {
        return false;
    }
    if !request_uses_vcl_or_r6_of_filter(case) {
        return false;
    }
    if !strict_json_equal(
        &value_without_key(r_doc, "expansion"),
        &value_without_key(j_doc, "expansion"),
    ) {
        return false;
    }
    let (Some(re), Some(je)) = (
        r_doc.get("expansion").and_then(Value::as_object),
        j_doc.get("expansion").and_then(Value::as_object),
    ) else {
        return false;
    };
    if !strict_json_equal(&expansion_metadata(re), &expansion_metadata(je)) {
        return false;
    }
    let (Some(rt), Some(jt)) = (
        re.get("total").and_then(Value::as_u64),
        je.get("total").and_then(Value::as_u64),
    ) else {
        return false;
    };
    if rt <= jt {
        return false;
    }
    let r_contains = re
        .get("contains")
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or(&[]);
    let j_contains = je
        .get("contains")
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or(&[]);
    let mut r_codes = BTreeSet::new();
    let mut j_codes = BTreeSet::new();
    if !flatten_contains_codes(r_contains, &mut r_codes)
        || !flatten_contains_codes(j_contains, &mut j_codes)
    {
        return false;
    }
    r_codes.len() > j_codes.len() && j_codes.is_subset(&r_codes)
}

fn gb_term_normalizes_to_us(js_gb: &str, rust_us: &str) -> bool {
    if js_gb == rust_us {
        return false;
    }
    const GB_TO_US: &[(&str, &str)] = &[
        ("oesophag", "esophag"),
        ("Oesophag", "Esophag"),
        ("oedema", "edema"),
        ("Oedema", "Edema"),
        ("haem", "hem"),
        ("Haem", "Hem"),
        ("anaem", "anem"),
        ("Anaem", "Anem"),
        ("leukaem", "leukem"),
        ("Leukaem", "Leukem"),
        ("diarrhoe", "diarrhe"),
        ("Diarrhoe", "Diarrhe"),
        ("gynaecol", "gynecol"),
        ("Gynaecol", "Gynecol"),
        ("paediatr", "pediatr"),
        ("Paediatr", "Pediatr"),
        ("foet", "fet"),
        ("Foet", "Fet"),
        ("faec", "fec"),
        ("Faec", "Fec"),
        ("tumour", "tumor"),
        ("Tumour", "Tumor"),
        ("colour", "color"),
        ("Colour", "Color"),
        ("fibre", "fiber"),
        ("Fibre", "Fiber"),
        ("centre", "center"),
        ("Centre", "Center"),
        ("sulphur", "sulfur"),
        ("Sulphur", "Sulfur"),
        ("aluminium", "aluminum"),
        ("Aluminium", "Aluminum"),
        ("anaesthes", "anesthes"),
        ("Anaesthes", "Anesthes"),
        ("orthopaed", "orthoped"),
        ("Orthopaed", "Orthoped"),
        ("caesarean", "cesarean"),
        ("Caesarean", "Cesarean"),
        ("amoeb", "ameb"),
        ("Amoeb", "Ameb"),
        ("oestrogen", "estrogen"),
        ("Oestrogen", "Estrogen"),
        ("ischaem", "ischem"),
        ("Ischaem", "Ischem"),
        ("septicaem", "septicem"),
        ("uraem", "urem"),
        ("glycaem", "glycem"),
        ("hypoxaem", "hypoxem"),
        ("bacteraem", "bacterem"),
        ("viraem", "virem"),
        ("lipidaem", "lipidem"),
        ("calcaem", "calcem"),
        ("kalaem", "kalem"),
        ("natraem", "natrem"),
        ("apnoea", "apnea"),
        ("dyspnoea", "dyspnea"),
        ("rrhoea", "rrhea"),
        ("manoeuvre", "maneuver"),
        ("ageing", "aging"),
    ];
    let mut normalized = js_gb.to_string();
    let mut changed = false;
    for (gb, us) in GB_TO_US {
        if normalized.contains(gb) {
            normalized = normalized.replace(gb, us);
            changed = true;
        }
    }
    changed && normalized == rust_us
}

fn scg_display_differs_only_by_gb_vs_us(rust_disp: &str, js_disp: &str) -> bool {
    if rust_disp == js_disp || !rust_disp.contains('|') || !js_disp.contains('|') {
        return false;
    }
    let r_parts: Vec<&str> = rust_disp.split('|').collect();
    let j_parts: Vec<&str> = js_disp.split('|').collect();
    if r_parts.len() != j_parts.len() || r_parts.len() < 3 || r_parts.len().is_multiple_of(2) {
        return false;
    }
    let mut saw_gb_diff = false;
    for (idx, (rp, jp)) in r_parts.iter().zip(j_parts.iter()).enumerate() {
        if idx % 2 == 0 {
            if rp != jp {
                return false;
            }
        } else if rp != jp {
            if !gb_term_normalizes_to_us(jp, rp) {
                return false;
            }
            saw_gb_diff = true;
        }
    }
    saw_gb_diff
}

fn request_explicitly_requests_non_us_lang(case: &FuzzCase) -> bool {
    let is_non_us = |lang: &str| {
        let t = lang.trim();
        !t.is_empty()
            && !t.eq_ignore_ascii_case("en")
            && !t.eq_ignore_ascii_case("en-US")
            && t != "*"
    };
    if extract_request_param_values(case, "displayLanguage")
        .iter()
        .any(|l| is_non_us(l))
    {
        return true;
    }
    case.headers
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case("accept-language"))
        .is_some_and(|(_, v)| is_non_us(v))
}

/// UPSTREAM-BUG-073: Classic `tx/sct/expressions.js:2415-2434` (`_isPreferredSynonym`) computes
/// `K.usRefset` but forgets to check it, picking en-GB spelling (`oesophagogastric`) over en-US
/// (`esophagogastric`) in SCG `normalForm` display. Classic `origin/main` only (already fixed in
/// PR #489 `tx/sqlite-v2/sct-native.js:172`).
fn matches_073_classic_scg_gb_vs_us_preferred_display(ctx: &CompareCtx<'_>) -> bool {
    let &CompareCtx {
        case,
        opts,
        rust_status,
        r_doc,
        js_status,
        j_doc,
    } = ctx;
    if opts.js_sqlite_v2 || rust_status != 200 || js_status != 200 {
        return false;
    }
    if request_explicitly_requests_non_us_lang(case) {
        return false;
    }
    if r_doc.get("resourceType").and_then(Value::as_str) != Some("Parameters")
        || j_doc.get("resourceType").and_then(Value::as_str) != Some("Parameters")
    {
        return false;
    }
    let has_sct_system = extract_request_param_values(case, "url")
        .into_iter()
        .chain(extract_request_param_values(case, "system"))
        .any(|s| s == "http://snomed.info/sct" || s.starts_with("http://snomed.info/sct|"))
        || find_param_str(r_doc, "system") == Some("http://snomed.info/sct");
    if !has_sct_system {
        return false;
    }
    let has_scg_code = extract_request_param_values(case, "code")
        .into_iter()
        .any(|c| c.contains('+') || c.contains(':') || c.contains('='))
        || find_param_str(r_doc, "code")
            .is_some_and(|c| c.contains('+') || c.contains(':') || c.contains('='));
    if !has_scg_code {
        return false;
    }

    let mut j_fixed = j_doc.clone();
    let (Some(r_params), Some(j_params)) = (
        r_doc.get("parameter").and_then(Value::as_array),
        j_fixed
            .as_object_mut()
            .and_then(|m| m.get_mut("parameter"))
            .and_then(Value::as_array_mut),
    ) else {
        return false;
    };
    if r_params.len() != j_params.len() {
        return false;
    }
    let mut fixed = 0usize;
    for (rp, jp) in r_params.iter().zip(j_params.iter_mut()) {
        if strict_json_equal(rp, jp) {
            continue;
        }
        let (Some(rm), Some(jm)) = (rp.as_object(), jp.as_object_mut()) else {
            return false;
        };
        let p_name = rm.get("name").and_then(Value::as_str);
        if p_name == Some("display") && jm.get("name").and_then(Value::as_str) == Some("display") {
            let (Some(rs), Some(js_s)) = (
                rm.get("valueString").and_then(Value::as_str),
                jm.get("valueString").and_then(Value::as_str),
            ) else {
                return false;
            };
            if scg_display_differs_only_by_gb_vs_us(rs, js_s) {
                jm.insert("valueString".to_string(), Value::String(rs.to_string()));
                fixed += 1;
            } else {
                return false;
            }
        } else if p_name == Some("property")
            && jm.get("name").and_then(Value::as_str) == Some("property")
            && rm
                .get("part")
                .and_then(Value::as_array)
                .is_some_and(|parts| find_part_str(parts, "code") == Some("normalForm"))
            && let (Some(r_parts), Some(j_parts)) = (
                rm.get("part").and_then(Value::as_array),
                jm.get_mut("part").and_then(Value::as_array_mut),
            )
            && r_parts.len() == j_parts.len()
        {
            for (rpart, jpart) in r_parts.iter().zip(j_parts.iter_mut()) {
                if strict_json_equal(rpart, jpart) {
                    continue;
                }
                let (Some(rpm), Some(jpm)) = (rpart.as_object(), jpart.as_object_mut()) else {
                    return false;
                };
                if rpm.get("name").and_then(Value::as_str) == Some("value")
                    && jpm.get("name").and_then(Value::as_str) == Some("value")
                    && let (Some(rs), Some(js_s)) = (
                        rpm.get("valueString").and_then(Value::as_str),
                        jpm.get("valueString").and_then(Value::as_str),
                    )
                    && scg_display_differs_only_by_gb_vs_us(rs, js_s)
                {
                    jpm.insert("valueString".to_string(), Value::String(rs.to_string()));
                    fixed += 1;
                } else {
                    return false;
                }
            }
        } else {
            return false;
        }
    }
    fixed > 0 && strict_json_equal(&j_fixed, r_doc)
}

pub(crate) fn request_header<'a>(case: &'a FuzzCase, name: &str) -> Option<&'a str> {
    case.headers
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case(name))
        .map(|(_, v)| v.as_str())
}

pub(crate) fn request_content_type_norm(case: &FuzzCase) -> Option<String> {
    request_header(case, "content-type").map(normalize_content_type)
}

pub(crate) fn request_raw_body(case: &FuzzCase) -> Option<&str> {
    case.raw_body
        .as_deref()
        .or_else(|| case.body.as_ref().and_then(Value::as_str))
}

pub(super) fn request_is_xml_content_type(case: &FuzzCase) -> bool {
    request_content_type_norm(case).is_some_and(|ct| {
        matches!(
            ct.as_str(),
            "application/fhir+xml" | "application/xml" | "application/xml+fhir" | "text/xml"
        )
    })
}

/// Parse a 4-hex-digit `\uXXXX` escape starting at `b[pos]` (pointing to `\\`).
fn parse_json_u16_escape(b: &[u8], pos: usize) -> Option<u16> {
    if pos + 6 > b.len() || b[pos] != b'\\' || b[pos + 1] != b'u' {
        return None;
    }
    let hex = std::str::from_utf8(&b[pos + 2..pos + 6]).ok()?;
    if !hex.bytes().all(|c| c.is_ascii_hexdigit()) {
        return None;
    }
    u16::from_str_radix(hex, 16).ok()
}

/// True when `raw` contains an RFC 8259-invalid unpaired UTF-16 surrogate escape (`\uD800`..`\uDFFF`)
/// inside a JSON string literal. Valid surrogate pairs (`\uD800..\uDBFF` immediately followed by
/// `\uDC00..\uDFFF`) and escaped backslashes (`\\uD800`) return `false`.
fn raw_json_has_lone_surrogate_escape(raw: &str) -> bool {
    let b = raw.as_bytes();
    let mut i = 0usize;
    let mut in_string = false;
    while i < b.len() {
        if !in_string {
            if b[i] == b'"' {
                in_string = true;
            }
            i += 1;
            continue;
        }
        match b[i] {
            b'"' => {
                in_string = false;
                i += 1;
            }
            b'\\' => {
                if let Some(u) = parse_json_u16_escape(b, i) {
                    if (0xD800..=0xDBFF).contains(&u) {
                        if let Some(low) = parse_json_u16_escape(b, i + 6)
                            && (0xDC00..=0xDFFF).contains(&low)
                        {
                            i += 12;
                            continue;
                        }
                        return true;
                    }
                    if (0xDC00..=0xDFFF).contains(&u) {
                        return true;
                    }
                    i += 6;
                } else {
                    i += 2;
                }
            }
            _ => i += 1,
        }
    }
    false
}

/// Scan a JSON number token starting at `b[start]`, returning `(slice, end_index)` if valid.
fn scan_json_number_token(b: &[u8], start: usize) -> Option<(&str, usize)> {
    let mut i = start;
    if i < b.len() && b[i] == b'-' {
        i += 1;
    }
    let int_start = i;
    while i < b.len() && b[i].is_ascii_digit() {
        i += 1;
    }
    if i == int_start {
        return None;
    }
    if i < b.len() && b[i] == b'.' {
        i += 1;
        let frac_start = i;
        while i < b.len() && b[i].is_ascii_digit() {
            i += 1;
        }
        if i == frac_start {
            return None;
        }
    }
    if i < b.len() && matches!(b[i], b'e' | b'E') {
        i += 1;
        if i < b.len() && matches!(b[i], b'+' | b'-') {
            i += 1;
        }
        let exp_start = i;
        while i < b.len() && b[i].is_ascii_digit() {
            i += 1;
        }
        if i == exp_start {
            return None;
        }
    }
    let s = std::str::from_utf8(&b[start..i]).ok()?;
    Some((s, i))
}

/// True when `raw` assigns a float/scientific JSON number literal (containing `.`, `e`, or `E`)
/// whose IEEE-754 value is an exact finite 32-bit integer (e.g. `1.00`, `1e0`, `1.5e1`) to a
/// FHIR integer parameter key (`valueInteger`, `valuePositiveInt`, `valueUnsignedInt`).
fn raw_json_has_float_syntax_for_integer_param(raw: &str) -> bool {
    let b = raw.as_bytes();
    let mut i = 0usize;
    while i < b.len() {
        if b[i] != b'"' {
            i += 1;
            continue;
        }
        let str_start = i + 1;
        i += 1;
        while i < b.len() {
            if b[i] == b'\\' {
                i += 2;
                continue;
            }
            if b[i] == b'"' {
                break;
            }
            i += 1;
        }
        if i >= b.len() {
            break;
        }
        let key = std::str::from_utf8(&b[str_start..i]).unwrap_or("");
        i += 1; // skip closing quote
        if !matches!(
            key,
            "valueInteger" | "valuePositiveInt" | "valueUnsignedInt"
        ) {
            continue;
        }
        let mut j = i;
        while j < b.len() && b[j].is_ascii_whitespace() {
            j += 1;
        }
        if j >= b.len() || b[j] != b':' {
            continue;
        }
        j += 1;
        while j < b.len() && b[j].is_ascii_whitespace() {
            j += 1;
        }
        if let Some((tok, _)) = scan_json_number_token(b, j)
            && tok.bytes().any(|c| matches!(c, b'.' | b'e' | b'E'))
            && let Ok(v) = tok.parse::<f64>()
            && v.is_finite()
            && v.fract() == 0.0
            && (i32::MIN as f64..=i32::MAX as f64).contains(&v)
        {
            return true;
        }
    }
    false
}

/// True when `raw` contains a JSON number literal (outside string literals) that overflows
/// IEEE-754 `f64` to infinity (e.g. `1e309`, `-1e500`).
pub(super) fn raw_json_has_f64_overflow_number(raw: &str) -> bool {
    let b = raw.as_bytes();
    let mut i = 0usize;
    let mut in_string = false;
    while i < b.len() {
        if in_string {
            if b[i] == b'\\' {
                i += 2;
            } else {
                if b[i] == b'"' {
                    in_string = false;
                }
                i += 1;
            }
            continue;
        }
        if b[i] == b'"' {
            in_string = true;
            i += 1;
            continue;
        }
        if matches!(b[i], b'-' | b'0'..=b'9')
            && (i == 0
                || matches!(
                    b[i - 1],
                    b':' | b',' | b'[' | b'{' | b' ' | b'\t' | b'\n' | b'\r'
                ))
            && let Some((tok, end)) = scan_json_number_token(b, i)
        {
            if tok.parse::<f64>().is_ok_and(|v| !v.is_finite()) {
                return true;
            }
            i = end;
            continue;
        }
        i += 1;
    }
    false
}

pub(super) fn is_rust_invalid_json_400_oo(doc: &Value) -> bool {
    let Some(om) = doc.as_object() else {
        return false;
    };
    if om.get("resourceType").and_then(Value::as_str) != Some("OperationOutcome") {
        return false;
    }
    let Some(issues) = om.get("issue").and_then(Value::as_array) else {
        return false;
    };
    if issues.len() != 1 {
        return false;
    }
    let Some(first) = issues.first().and_then(Value::as_object) else {
        return false;
    };
    first.get("severity").and_then(Value::as_str) == Some("error")
        && first.get("code").and_then(Value::as_str) == Some("invalid")
        && issue_details_text(first).is_some_and(|t| t.starts_with("Invalid JSON: "))
}

/// `UPSTREAM_JS_BUG:js_json_lone_surrogate_accepted`:
/// Raw JSON request contains an RFC 8259-invalid lone UTF-16 surrogate (`\uD800`..`\uDFFF`).
/// Rust strictly rejects with HTTP 400 `OperationOutcome` (`Invalid JSON: ...`); JS `JSON.parse`
/// accepts lone surrogates and echoes broken UTF-16 surrogates in HTTP 200 JSON.
fn matches_js_json_lone_surrogate_accepted(ctx: &CompareCtx<'_>) -> bool {
    let &CompareCtx {
        case,
        rust_status,
        r_doc,
        js_status,
        j_doc,
        ..
    } = ctx;
    if rust_status != 400 || js_status != 200 {
        return false;
    }
    let Some(raw) = case.raw_body.as_deref() else {
        return false;
    };
    if !raw_json_has_lone_surrogate_escape(raw) {
        return false;
    }
    if !is_rust_invalid_json_400_oo(r_doc) {
        return false;
    }
    j_doc
        .as_str()
        .is_some_and(|s| s.trim_start().starts_with('{') && raw_json_has_lone_surrogate_escape(s))
}

/// `NON_SEMANTIC:js_json_float_integer_syntax`:
/// Raw JSON request encodes a FHIR integer parameter (`valueInteger`, `valuePositiveInt`,
/// `valueUnsignedInt`) using float/scientific syntax for an exact integer value (`1.00`, `1e0`,
/// `1.5e1`). Rust enforces strict FHIR JSON integer syntax (HTTP 400 `Invalid FHIR type for
/// parameter '...'`); JS `JSON.parse` converts all JSON numbers to IEEE-754 floats so
/// `Number.isInteger(1.00) === true` and returns HTTP 200.
fn matches_js_json_float_integer_syntax(ctx: &CompareCtx<'_>) -> bool {
    let &CompareCtx {
        case,
        rust_status,
        r_doc,
        js_status,
        j_doc,
        ..
    } = ctx;
    if rust_status != 400 || js_status != 200 {
        return false;
    }
    let Some(raw) = case.raw_body.as_deref() else {
        return false;
    };
    if !raw_json_has_float_syntax_for_integer_param(raw) {
        return false;
    }
    let Some(om) = r_doc.as_object() else {
        return false;
    };
    if om.get("resourceType").and_then(Value::as_str) != Some("OperationOutcome") {
        return false;
    }
    let Some(first) = om
        .get("issue")
        .and_then(Value::as_array)
        .filter(|arr| arr.len() == 1)
        .and_then(|arr| arr.first())
        .and_then(Value::as_object)
    else {
        return false;
    };
    let rust_rejected_int_type = first.get("severity").and_then(Value::as_str) == Some("error")
        && first.get("code").and_then(Value::as_str) == Some("invalid")
        && (issue_details_text(first)
            .is_some_and(|t| t.starts_with("Invalid FHIR type for parameter '"))
            || matches!(
                issue_message_id(first),
                Some("TX_PARAM_WRONG_TYPE" | "TX_PARAM_INVALID_VALUE")
            ));
    if !rust_rejected_int_type {
        return false;
    }
    is_valid_fhir_response(js_status, j_doc)
}

// ---------------------------------------------------------------------------
// Declarative documented upstream JS bug rule tables (active on origin/main 1fd53e86)
// ---------------------------------------------------------------------------

/// Status-mismatch documented upstream JS bugs (never broad 400 vs 422).
pub(super) const STATUS_MISMATCH_RULES: &[BugRule] = &[
    BugRule {
        id: "UPSTREAM_JS_BUG:js_json_lone_surrogate_accepted",
        tier: Tier::UpstreamJsBug,
        matcher: matches_js_json_lone_surrogate_accepted,
    },
    BugRule {
        id: "NON_SEMANTIC:js_json_float_integer_syntax",
        tier: Tier::KnownNonSemanticVariation,
        matcher: matches_js_json_float_integer_syntax,
    },
];

/// Same-status documented upstream JS bugs.
pub(super) const SAME_STATUS_RULES: &[BugRule] = &[
    BugRule {
        id: "UPSTREAM_JS_BUG:045_vcl_and_code_filter_union",
        tier: Tier::UpstreamJsBug,
        matcher: matches_045_vcl_and_code_filter_union,
    },
    BugRule {
        id: "UPSTREAM_JS_BUG:055_matchesForDisplay_reversed_lang",
        tier: Tier::UpstreamJsBug,
        matcher: matches_055_matches_for_display_reversed_lang,
    },
    BugRule {
        id: "UPSTREAM_JS_BUG:067_scg_concrete_ecl_dropped",
        tier: Tier::UpstreamJsBug,
        matcher: matches_067_scg_concrete_ecl_dropped,
    },
    BugRule {
        id: "UPSTREAM_JS_BUG:069_expand_ignores_vcl_of_op_extension",
        tier: Tier::UpstreamJsBug,
        matcher: matches_069_expand_ignores_vcl_of_op_extension,
    },
    BugRule {
        id: "UPSTREAM_JS_BUG:073_classic_scg_gb_vs_us_preferred_display",
        tier: Tier::UpstreamJsBug,
        matcher: matches_073_classic_scg_gb_vs_us_preferred_display,
    },
];

/// Request- and mode-aware wrapper over `classify_oracle_issue` that also evaluates narrow,
/// auditable documented upstream JS bug classifiers (`045`-`073`).
pub fn classify_oracle_issue_with_context(
    case: &FuzzCase,
    opts: &CompareOptions,
    rust_status: u16,
    r_masked: Option<&Value>,
    js_status: u16,
    j_masked: Option<&Value>,
) -> Option<(Tier, String)> {
    if let Some(hit) = classify_oracle_issue(rust_status, r_masked, js_status, j_masked) {
        return Some(hit);
    }

    let (Some(r_doc), Some(j_doc)) = (r_masked, j_masked) else {
        return None;
    };
    let ctx = CompareCtx {
        case,
        opts,
        rust_status,
        r_doc,
        js_status,
        j_doc,
    };

    let status_rules = if rust_status != js_status {
        STATUS_MISMATCH_RULES
    } else {
        SAME_STATUS_RULES
    };
    evaluate_rules(status_rules, &ctx)
}
