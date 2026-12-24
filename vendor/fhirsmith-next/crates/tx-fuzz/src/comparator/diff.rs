//! Structural JSON diffing, FHIR response validity checks, and root-cause clustering signatures.

use std::collections::HashSet;
use std::sync::OnceLock;

use regex::Regex;
use serde_json::{Map, Value};

use super::canon::{canonical_sort_key, json_type_tag, strict_json_equal};
use super::truncate_chars;
use crate::types::{ComparisonResult, DiffItem, FuzzCase, Tier};

fn array_idx_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"\[\d+\]").expect("valid ARRAY_IDX_RE"))
}

/// Return structured list of concrete diffs between two masked JSON values (`rust`, `js`).
pub fn find_diffs(rust: &Value, js: &Value, path: &str, max_diffs: usize) -> Vec<DiffItem> {
    let mut diffs = Vec::new();
    find_diffs_walk(rust, js, path, max_diffs, &mut diffs);
    diffs
}

fn find_diffs_walk(x: &Value, y: &Value, p: &str, max_diffs: usize, diffs: &mut Vec<DiffItem>) {
    if diffs.len() >= max_diffs {
        return;
    }
    let tx = json_type_tag(x);
    let ty = json_type_tag(y);
    if tx != ty {
        diffs.push(DiffItem {
            path: p.to_string(),
            kind: "type".to_string(),
            rust: Some(x.clone()),
            js: Some(y.clone()),
            detail: Some(format!("{tx} vs {ty}")),
        });
        return;
    }
    match (x, y) {
        (Value::Object(x_map), Value::Object(y_map)) => {
            let mut extra_keys: Vec<&str> = x_map
                .keys()
                .filter(|k| !y_map.contains_key(k.as_str()))
                .map(String::as_str)
                .collect();
            extra_keys.sort_unstable();
            for k in extra_keys {
                if diffs.len() >= max_diffs {
                    return;
                }
                diffs.push(DiffItem {
                    path: format!("{p}.{k}"),
                    kind: "extra_in_rust".to_string(),
                    rust: Some(x_map[k].clone()),
                    js: None,
                    detail: None,
                });
            }

            let mut missing_keys: Vec<&str> = y_map
                .keys()
                .filter(|k| !x_map.contains_key(k.as_str()))
                .map(String::as_str)
                .collect();
            missing_keys.sort_unstable();
            for k in missing_keys {
                if diffs.len() >= max_diffs {
                    return;
                }
                diffs.push(DiffItem {
                    path: format!("{p}.{k}"),
                    kind: "missing_in_rust".to_string(),
                    rust: None,
                    js: Some(y_map[k].clone()),
                    detail: None,
                });
            }

            let mut common_keys: Vec<&str> = x_map
                .keys()
                .filter(|k| y_map.contains_key(k.as_str()))
                .map(String::as_str)
                .collect();
            common_keys.sort_unstable();
            for k in common_keys {
                if diffs.len() >= max_diffs {
                    return;
                }
                find_diffs_walk(&x_map[k], &y_map[k], &format!("{p}.{k}"), max_diffs, diffs);
            }
        }
        (Value::Array(x_arr), Value::Array(y_arr)) => {
            if x_arr.len() != y_arr.len() {
                diffs.push(DiffItem {
                    path: p.to_string(),
                    kind: "list_len".to_string(),
                    rust: Some(Value::Array(x_arr.iter().take(2).cloned().collect())),
                    js: Some(Value::Array(y_arr.iter().take(2).cloned().collect())),
                    detail: Some(format!(
                        "rust_len={} vs js_len={}",
                        x_arr.len(),
                        y_arr.len()
                    )),
                });
                return;
            }
            for (i, (xi, yi)) in x_arr.iter().zip(y_arr.iter()).enumerate() {
                if diffs.len() >= max_diffs {
                    return;
                }
                if !strict_json_equal(xi, yi) {
                    // Check if the whole list is strictly a permutation (using strict equality!)
                    let mut x_sorted: Vec<&Value> = x_arr.iter().collect();
                    let mut y_sorted: Vec<&Value> = y_arr.iter().collect();
                    x_sorted.sort_by_cached_key(|v| canonical_sort_key(v));
                    y_sorted.sort_by_cached_key(|v| canonical_sort_key(v));
                    let is_perm = x_sorted
                        .iter()
                        .zip(y_sorted.iter())
                        .all(|(a, b)| strict_json_equal(a, b));
                    if is_perm {
                        diffs.push(DiffItem {
                            path: p.to_string(),
                            kind: "list_order".to_string(),
                            rust: Some(xi.clone()),
                            js: Some(yi.clone()),
                            detail: Some(format!("len={} first_diff_idx={i}", x_arr.len())),
                        });
                        return;
                    }
                    find_diffs_walk(xi, yi, &format!("{p}[{i}]"), max_diffs, diffs);
                }
            }
        }
        _ => {
            if !strict_json_equal(x, y) {
                diffs.push(DiffItem {
                    path: p.to_string(),
                    kind: "value".to_string(),
                    rust: Some(x.clone()),
                    js: Some(y.clone()),
                    detail: None,
                });
            }
        }
    }
}

/// Compute a concise grouping signature for root-cause clustering (matching `comparator.py`).
pub fn diff_signature(tier: Tier, rust_status: u16, js_status: u16, diffs: &[DiffItem]) -> String {
    if matches!(tier, Tier::ByteExact | Tier::CanonicalExact) {
        return tier.as_str().to_string();
    }
    if rust_status != js_status {
        return format!("STATUS:{rust_status}_vs_{js_status}");
    }
    let Some(first) = diffs.first() else {
        return format!("{}:no_struct_diff", tier.as_str());
    };
    let norm_path = array_idx_re().replace_all(&first.path, "[]");
    let kind = &first.kind;
    let mut extra = String::new();
    if kind == "value"
        && let (Some(rv), Some(jv)) = (&first.rust, &first.js)
    {
        let r_str = match rv {
            Value::Bool(b) => Some(b.to_string()),
            Value::String(s) => Some(truncate_chars(s, 40)),
            _ => None,
        };
        let j_str = match jv {
            Value::Bool(b) => Some(b.to_string()),
            Value::String(s) => Some(truncate_chars(s, 40)),
            _ => None,
        };
        if let (Some(rs), Some(js_s)) = (r_str, j_str)
            && rs.chars().count() <= 25
            && js_s.chars().count() <= 25
        {
            extra = format!("({rs}!={js_s})");
        }
    }
    let mut seen_pairs = HashSet::new();
    for item in diffs {
        let np = array_idx_re().replace_all(&item.path, "[]").into_owned();
        seen_pairs.insert((item.kind.as_str(), np));
    }
    let more = if seen_pairs.len() > 1 {
        format!("+{}more", seen_pairs.len() - 1)
    } else {
        String::new()
    };
    format!("{}:{kind}@{norm_path}{extra}{more}", tier.as_str())
}

pub(super) fn is_valid_operation_outcome(map: &Map<String, Value>) -> bool {
    if map.get("resourceType").and_then(Value::as_str) != Some("OperationOutcome") {
        return false;
    }
    let Some(issues) = map.get("issue").and_then(Value::as_array) else {
        return false;
    };
    if issues.is_empty() {
        return false;
    }
    issues.iter().all(|issue| {
        issue.as_object().is_some_and(|im| {
            im.get("severity")
                .and_then(Value::as_str)
                .is_some_and(|s| !s.is_empty())
                && im
                    .get("code")
                    .and_then(Value::as_str)
                    .is_some_and(|c| !c.is_empty())
        })
    })
}

pub(super) fn is_valid_fhir_response(status: u16, doc: &Value) -> bool {
    if !(200..500).contains(&status) {
        return false;
    }
    let Some(map) = doc.as_object() else {
        return false;
    };
    let Some(rt) = map.get("resourceType").and_then(Value::as_str) else {
        return false;
    };
    if status >= 400 {
        return is_valid_operation_outcome(map);
    }
    match rt {
        "Parameters" => map
            .get("parameter")
            .and_then(Value::as_array)
            .is_some_and(|params| {
                !params.is_empty()
                    && params.iter().all(|p| {
                        p.get("name")
                            .and_then(Value::as_str)
                            .is_some_and(|n| !n.is_empty())
                    })
            }),
        "ValueSet" => {
            map.get("expansion").is_some_and(Value::is_object)
                || map.get("compose").is_some_and(Value::is_object)
                || map
                    .get("url")
                    .and_then(Value::as_str)
                    .is_some_and(|s| !s.is_empty())
        }
        "CodeSystem" => {
            map.get("url")
                .and_then(Value::as_str)
                .is_some_and(|s| !s.is_empty())
                || map
                    .get("content")
                    .and_then(Value::as_str)
                    .is_some_and(|s| !s.is_empty())
        }
        "ConceptMap" => {
            map.get("url")
                .and_then(Value::as_str)
                .is_some_and(|s| !s.is_empty())
                || map.get("group").is_some_and(Value::is_array)
                || map
                    .get("name")
                    .and_then(Value::as_str)
                    .is_some_and(|s| !s.is_empty())
        }
        "Bundle" => map
            .get("type")
            .and_then(Value::as_str)
            .is_some_and(|s| !s.is_empty()),
        "CapabilityStatement" | "TerminologyCapabilities" => map
            .get("status")
            .and_then(Value::as_str)
            .is_some_and(|s| !s.is_empty()),
        "OperationOutcome" => {
            // A 200 OK OperationOutcome must have valid non-error issues
            is_valid_operation_outcome(map)
                && map
                    .get("issue")
                    .and_then(Value::as_array)
                    .is_some_and(|issues| {
                        issues.iter().all(|i| {
                            !matches!(
                                i.as_object()
                                    .and_then(|im| im.get("severity"))
                                    .and_then(Value::as_str),
                                Some("error" | "fatal")
                            )
                        })
                    })
        }
        _ => false,
    }
}

pub(super) fn normalize_endpoint(path: &str) -> String {
    let raw_path = path.split('?').next().unwrap_or(path);
    let raw_path = raw_path.split('#').next().unwrap_or(raw_path);
    let mut segs: Vec<&str> = raw_path.split('/').filter(|s| !s.is_empty()).collect();
    if segs.is_empty() {
        return "/".to_string();
    }
    if segs.len() >= 2
        && matches!(segs[0], "CodeSystem" | "ValueSet" | "ConceptMap")
        && !segs[1].starts_with('$')
        && segs[1] != "_search"
    {
        segs[1] = ":id";
    }
    format!("/{}", segs.join("/"))
}

/// Group diffs into clean root-cause clusters combining normalized endpoint and structural signature.
pub fn cluster_signature(case: &FuzzCase, res: &ComparisonResult) -> String {
    match res.tier {
        Tier::ByteExact | Tier::CanonicalExact => res.tier.as_str().to_string(),
        Tier::UpstreamJsBug
        | Tier::OracleOffline
        | Tier::OracleTransportError
        | Tier::RustServerError
        | Tier::Both5xxExact
        | Tier::KnownNonSemanticVariation
        | Tier::RefsetListSortedVsLegacyCache => res
            .oracle_issue
            .clone()
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| res.signature.clone()),
        Tier::StatusDiff | Tier::SemanticDiff | Tier::OrderOnlyDiff | Tier::ExtraPropsOnlyDiff => {
            let endpoint = normalize_endpoint(&case.path);
            let method = case.method.to_ascii_uppercase();
            let sig = if res.signature.is_empty() {
                diff_signature(res.tier, 0, 0, &res.diffs)
            } else {
                res.signature.clone()
            };
            format!("{method} {endpoint} | {sig}")
        }
    }
}
