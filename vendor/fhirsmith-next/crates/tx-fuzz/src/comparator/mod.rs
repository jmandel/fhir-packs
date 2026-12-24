//! Strict, auditable byte-for-byte & multi-tier differential comparator
//! for `fhirsmith-next` (Rust) vs upstream `FHIRsmith` (JS).
//!
//! Faithfully ported from `tools/upstream_fuzz/comparator.py`.
//!
//! Tolerances are intentionally narrow, path-scoped, and regex-validated so real divergences
//! are NEVER silently masked:
//!   1. `expansion.identifier` matching UUID URN (`urn:uuid:...`) -> `"<UUID_URN>"`
//!   2. `expansion.timestamp`, `Bundle.timestamp`, `meta.lastUpdated`,
//!      `CapabilityStatement.date`, `TerminologyCapabilities.date`, `ConceptMap.date`,
//!      and `ValueSet.date` ONLY on implicit ValueSets (SNOMED/ICD-11 `?fhir_vs`,
//!      LOINC `http://loinc.org/vs`, OMOP `https://fhir-terminology.ohdsi.org/ValueSet/`)
//!      matching ISO-8601 timestamp -> `"<TIMESTAMP>"`
//!      (static `ValueSet.date` and `CodeableConcept.text` are NEVER masked)
//!   3. `Bundle.id` matching bare UUID -> `"<UUID>"`
//!   4. Dynamic loopback port `http://127.0.0.1:<port>/` -> `http://HOST/` in URLs,
//!      `Location` headers, and diagnostics strings.
//!
//! Strict JSON type-aware equality is enforced everywhere (`1 != true`, `0 != false`, `1 != 1.0`).
//! Duplicate JSON object keys, Content-Type mismatches, and protocol header mismatches are
//! explicitly detected and classified as `SEMANTIC_DIFF` (never `BYTE_EXACT` or `CANONICAL_EXACT`).
//! Array order differences are explicitly detected and categorized as `ORDER_ONLY_DIFF`
//! (unless the request is sort-sensitive, in which case ordered lists stay `SEMANTIC_DIFF`).

mod canon;
mod diff;
mod non_semantic;
mod upstream_bugs;

#[cfg(test)]
mod tests;

use std::collections::{BTreeMap, BTreeSet, HashSet};

use serde_json::Value;

use crate::types::{ComparisonResult, DiffItem, FuzzCase, HttpResponse, Tier};

pub use canon::{
    canonicalize_value, detect_duplicate_json_keys, is_text_only_diff, mask_raw_text,
    strict_json_equal, strip_extra_rust_props, strip_text_fields,
};
pub use diff::{cluster_signature, diff_signature, find_diffs};
pub use non_semantic::classify_known_non_semantic_variation;
pub use upstream_bugs::{classify_oracle_issue, classify_oracle_issue_with_context};

use canon::{host_port_any_re, multiset_strict_equal, sort_all_lists};

/// Options controlling differential comparison tolerances.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CompareOptions {
    /// When true, allow non-contradictory extra Rust property additions to classify as
    /// `Tier::ExtraPropsOnlyDiff` instead of `Tier::SemanticDiff`.
    pub allow_extra_properties: bool,
    /// When true, the JS oracle is running the Round-4 `sqlite-v2` backend (`--js-sqlite-v2`).
    /// Used to gate branch-specific upstream JS bug classifiers (classic-only vs sqlite-v2-only).
    pub js_sqlite_v2: bool,
}

impl CompareOptions {
    pub const fn strict() -> Self {
        Self {
            allow_extra_properties: false,
            js_sqlite_v2: false,
        }
    }

    pub const fn with_extra_properties() -> Self {
        Self {
            allow_extra_properties: true,
            js_sqlite_v2: false,
        }
    }

    pub const fn with_js_sqlite_v2(mut self, enabled: bool) -> Self {
        self.js_sqlite_v2 = enabled;
        self
    }
}

/// Borrowed comparison context passed to declarative [`BugRule`] matchers.
pub(crate) struct CompareCtx<'a> {
    pub case: &'a FuzzCase,
    pub opts: &'a CompareOptions,
    pub rust_status: u16,
    pub r_doc: &'a Value,
    pub js_status: u16,
    pub j_doc: &'a Value,
}

/// Declarative descriptor for an auditable upstream JS bug or accepted non-semantic variation rule.
pub(crate) struct BugRule {
    pub id: &'static str,
    pub tier: Tier,
    pub matcher: fn(&CompareCtx<'_>) -> bool,
}

/// Evaluate a declarative slice of [`BugRule`] descriptors in order, returning the first match.
pub(crate) fn evaluate_rules(rules: &[BugRule], ctx: &CompareCtx<'_>) -> Option<(Tier, String)> {
    rules
        .iter()
        .find(|rule| (rule.matcher)(ctx))
        .map(|rule| (rule.tier, rule.id.to_string()))
}

pub(crate) fn lower_headers(headers: &BTreeMap<String, String>) -> BTreeMap<String, String> {
    headers
        .iter()
        .map(|(k, v)| (k.to_ascii_lowercase(), v.clone()))
        .collect()
}

pub(crate) fn normalize_content_type(ct: &str) -> String {
    ct.split(';')
        .next()
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase()
}

fn normalize_method_list(val: Option<&str>) -> Option<String> {
    let v = val?;
    let parts: BTreeSet<String> = v
        .split(',')
        .map(|m| m.trim().to_ascii_uppercase())
        .filter(|m| !m.is_empty())
        .collect();
    Some(parts.into_iter().collect::<Vec<_>>().join(", "))
}

/// Compare `Content-Type` and key protocol headers (`location`, `allow` & CORS on `OPTIONS`, `x-cache-id`).
pub(crate) fn compare_protocol_headers(
    rust_headers: &BTreeMap<String, String>,
    js_headers: &BTreeMap<String, String>,
    method: &str,
) -> (bool, Vec<DiffItem>) {
    let rh = lower_headers(rust_headers);
    let jh = lower_headers(js_headers);

    let r_ct_norm = normalize_content_type(rh.get("content-type").map_or("", String::as_str));
    let j_ct_norm = normalize_content_type(jh.get("content-type").map_or("", String::as_str));
    let ct_exact = r_ct_norm == j_ct_norm;

    let mut diffs = Vec::new();
    if !ct_exact {
        diffs.push(DiffItem {
            path: "header.content-type".to_string(),
            kind: "header".to_string(),
            rust: Some(Value::String(r_ct_norm)),
            js: Some(Value::String(j_ct_norm)),
            detail: None,
        });
    }

    // 1. Location header (critical for 301/302 redirects), normalizing loopback port
    if rh.contains_key("location") || jh.contains_key("location") {
        let r_loc = rh.get("location").map(|v| {
            host_port_any_re()
                .replace_all(v.trim(), "http://HOST$1")
                .into_owned()
        });
        let j_loc = jh.get("location").map(|v| {
            host_port_any_re()
                .replace_all(v.trim(), "http://HOST$1")
                .into_owned()
        });
        if r_loc != j_loc {
            diffs.push(DiffItem {
                path: "header.location".to_string(),
                kind: "header".to_string(),
                rust: r_loc.map(Value::String),
                js: j_loc.map(Value::String),
                detail: None,
            });
        }
    }

    // 2. CORS & Allow headers on OPTIONS
    if method.eq_ignore_ascii_case("OPTIONS") {
        if rh.contains_key("access-control-allow-origin")
            || jh.contains_key("access-control-allow-origin")
        {
            let r_o = rh
                .get("access-control-allow-origin")
                .map(|v| v.trim().to_string());
            let j_o = jh
                .get("access-control-allow-origin")
                .map(|v| v.trim().to_string());
            if r_o != j_o {
                diffs.push(DiffItem {
                    path: "header.access-control-allow-origin".to_string(),
                    kind: "header".to_string(),
                    rust: r_o.map(Value::String),
                    js: j_o.map(Value::String),
                    detail: None,
                });
            }
        }
        if rh.contains_key("access-control-allow-methods")
            || jh.contains_key("access-control-allow-methods")
        {
            let r_m =
                normalize_method_list(rh.get("access-control-allow-methods").map(String::as_str));
            let j_m =
                normalize_method_list(jh.get("access-control-allow-methods").map(String::as_str));
            if r_m != j_m {
                diffs.push(DiffItem {
                    path: "header.access-control-allow-methods".to_string(),
                    kind: "header".to_string(),
                    rust: r_m.map(Value::String),
                    js: j_m.map(Value::String),
                    detail: None,
                });
            }
        }
        if rh.contains_key("allow") || jh.contains_key("allow") {
            let r_a = normalize_method_list(rh.get("allow").map(String::as_str));
            let j_a = normalize_method_list(jh.get("allow").map(String::as_str));
            if r_a != j_a {
                diffs.push(DiffItem {
                    path: "header.allow".to_string(),
                    kind: "header".to_string(),
                    rust: r_a.map(Value::String),
                    js: j_a.map(Value::String),
                    detail: None,
                });
            }
        }
    }

    // 3. X-Cache-Id presence (masking actual UUID value)
    if rh.contains_key("x-cache-id") || jh.contains_key("x-cache-id") {
        let r_has = rh.get("x-cache-id").is_some_and(|v| !v.trim().is_empty());
        let j_has = jh.get("x-cache-id").is_some_and(|v| !v.trim().is_empty());
        if r_has != j_has {
            diffs.push(DiffItem {
                path: "header.x-cache-id".to_string(),
                kind: "header".to_string(),
                rust: r_has.then(|| Value::String("<PRESENT>".to_string())),
                js: j_has.then(|| Value::String("<PRESENT>".to_string())),
                detail: None,
            });
        }
    }

    (ct_exact, diffs)
}

/// Return true if the request specifies explicit ordering (`sort=`, `_sort=`, or `valueset-conceptOrder`).
pub fn is_sort_sensitive(case: &FuzzCase) -> bool {
    if let Some((_, query_part)) = case.path.split_once('?') {
        let query = query_part.split('#').next().unwrap_or(query_part);
        for (k, _) in form_urlencoded::parse(query.as_bytes()) {
            if k == "sort" || k == "_sort" {
                return true;
            }
        }
    }
    if case.path.contains("valueset-conceptOrder") {
        return true;
    }
    if let Some(body) = &case.body {
        if let Some(bm) = body.as_object()
            && bm.get("resourceType").and_then(Value::as_str) == Some("Parameters")
            && let Some(params) = bm.get("parameter").and_then(Value::as_array)
            && params.iter().any(|p| {
                matches!(
                    p.as_object()
                        .and_then(|pm| pm.get("name"))
                        .and_then(Value::as_str),
                    Some("sort" | "_sort")
                )
            })
        {
            return true;
        }
        if serde_json::to_string(body).is_ok_and(|s| s.contains("valueset-conceptOrder")) {
            return true;
        }
    }
    if let Some(raw) = &case.raw_body
        && (raw.contains("sort=")
            || raw.contains("_sort=")
            || raw.contains("valueset-conceptOrder"))
    {
        return true;
    }
    false
}

pub(crate) fn truncate_chars(s: &str, max_chars: usize) -> String {
    s.chars().take(max_chars).collect()
}

fn is_snomed_refset_list_url(url: &str) -> bool {
    let Some((base, query)) = url.split_once('?') else {
        return false;
    };
    if !(base.starts_with("http://snomed.info/sct") || base.starts_with("http://snomed.info/xsct"))
    {
        return false;
    }
    let query = query.split('#').next().unwrap_or(query);
    query.split('&').any(|pair| pair == "fhir_vs=refset")
}

fn is_snomed_refset_list_vs(doc: &Value) -> bool {
    let Some(obj) = doc.as_object() else {
        return false;
    };
    if obj.get("resourceType").and_then(Value::as_str) != Some("ValueSet") {
        return false;
    }
    if obj.get("name").and_then(Value::as_str) != Some("SNOMEDCTReferenceSetList") {
        return false;
    }
    if let Some(url) = obj.get("url").and_then(Value::as_str)
        && !is_snomed_refset_list_url(url)
    {
        return false;
    }
    true
}

fn request_url_conflicts_with_refset_list(case: &FuzzCase) -> bool {
    if let Some((_, query_part)) = case.path.split_once('?') {
        let query = query_part.split('#').next().unwrap_or(query_part);
        for (k, v) in form_urlencoded::parse(query.as_bytes()) {
            if k == "url" && !is_snomed_refset_list_url(&v) {
                return true;
            }
        }
    }
    if let Some(body) = &case.body
        && let Some(bm) = body.as_object()
    {
        if bm.get("resourceType").and_then(Value::as_str) == Some("Parameters")
            && let Some(params) = bm.get("parameter").and_then(Value::as_array)
        {
            for p in params {
                if let Some(pm) = p.as_object()
                    && pm.get("name").and_then(Value::as_str) == Some("url")
                {
                    for vk in ["valueUri", "valueCanonical", "valueString", "valueUrl"] {
                        if let Some(u) = pm.get(vk).and_then(Value::as_str)
                            && !is_snomed_refset_list_url(u)
                        {
                            return true;
                        }
                    }
                }
            }
        } else if bm.get("resourceType").and_then(Value::as_str) == Some("ValueSet")
            && let Some(u) = bm.get("url").and_then(Value::as_str)
            && !is_snomed_refset_list_url(u)
        {
            return true;
        }
    }
    false
}

fn is_snomed_refset_list_case(case: &FuzzCase, r_masked: &Value, j_masked: &Value) -> bool {
    is_snomed_refset_list_vs(r_masked)
        && is_snomed_refset_list_vs(j_masked)
        && !request_url_conflicts_with_refset_list(case)
}

enum RefsetOrderCheck {
    AcceptedSorted,
    RejectedUnsorted,
    NotOrderOnly,
}

fn value_without_expansion_contains(doc: &Value) -> Value {
    let mut cloned = doc.clone();
    if let Some(exp) = cloned
        .as_object_mut()
        .and_then(|m| m.get_mut("expansion"))
        .and_then(Value::as_object_mut)
    {
        exp.shift_remove("contains");
    }
    cloned
}

/// Surgical check for SNOMED `?fhir_vs=refset` (`SNOMEDCTReferenceSetList`) only:
/// - Everything outside `expansion.contains` must match strictly.
/// - `expansion.contains` must have the exact same multiset of entries (every field identical).
/// - Rust's `expansion.contains` must be verified strictly sorted ascending by `code`.
fn check_refset_list_order(r_masked: &Value, j_masked: &Value) -> RefsetOrderCheck {
    if !strict_json_equal(
        &value_without_expansion_contains(r_masked),
        &value_without_expansion_contains(j_masked),
    ) {
        return RefsetOrderCheck::NotOrderOnly;
    }
    let Some(r_contains) = r_masked
        .get("expansion")
        .and_then(Value::as_object)
        .and_then(|e| e.get("contains"))
        .and_then(Value::as_array)
    else {
        return RefsetOrderCheck::NotOrderOnly;
    };
    let Some(j_contains) = j_masked
        .get("expansion")
        .and_then(Value::as_object)
        .and_then(|e| e.get("contains"))
        .and_then(Value::as_array)
    else {
        return RefsetOrderCheck::NotOrderOnly;
    };
    if r_contains.is_empty() || !multiset_strict_equal(r_contains, j_contains) {
        return RefsetOrderCheck::NotOrderOnly;
    }
    let mut prev_code: Option<&str> = None;
    for item in r_contains {
        let Some(code) = item
            .as_object()
            .and_then(|m| m.get("code"))
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
        else {
            return RefsetOrderCheck::RejectedUnsorted;
        };
        if let Some(prev) = prev_code
            && prev >= code
        {
            return RefsetOrderCheck::RejectedUnsorted;
        }
        prev_code = Some(code);
    }
    RefsetOrderCheck::AcceptedSorted
}

/// Compare Rust (`fhirsmith-next`) and JS (`FHIRsmith`) HTTP responses for a single fuzz case.
pub fn compare_responses(
    case: &FuzzCase,
    rust: &HttpResponse,
    js: &HttpResponse,
    opts: &CompareOptions,
) -> ComparisonResult {
    let (ct_exact, header_diffs) =
        compare_protocol_headers(&rust.headers, &js.headers, &case.method);

    // Handle transport-level errors first
    if let Some(err) = &rust.transport_error {
        let sig = format!("RUST_SERVER_ERROR:transport:{}", truncate_chars(err, 60));
        return ComparisonResult {
            tier: Tier::RustServerError,
            signature: sig,
            key_order_exact: false,
            content_type_exact: ct_exact,
            diffs: vec![DiffItem {
                path: "$".to_string(),
                kind: "transport_error".to_string(),
                rust: Some(Value::String(err.clone())),
                js: js.transport_error.clone().map(Value::String),
                detail: None,
            }],
            oracle_issue: None,
        };
    }
    // C3: JS transport errors / timeouts are counted as diffs (ORACLE_TRANSPORT_ERROR),
    // NOT silently excluded as ORACLE_OFFLINE!
    if let Some(err) = &js.transport_error {
        let sig = format!(
            "ORACLE_TRANSPORT_ERROR:transport:{}",
            truncate_chars(err, 60)
        );
        return ComparisonResult {
            tier: Tier::OracleTransportError,
            signature: sig,
            key_order_exact: false,
            content_type_exact: ct_exact,
            diffs: vec![DiffItem {
                path: "$".to_string(),
                kind: "transport_error".to_string(),
                rust: None,
                js: Some(Value::String(err.clone())),
                detail: None,
            }],
            oracle_issue: None,
        };
    }

    // Lossy decoding can turn different byte sequences into the same replacement character.
    if rust.non_utf8 != js.non_utf8 {
        let tier = if rust.status >= 500 {
            Tier::RustServerError
        } else if rust.status != js.status {
            Tier::StatusDiff
        } else {
            Tier::SemanticDiff
        };
        return ComparisonResult {
            tier,
            signature: format!("{}:invalid_utf8", tier.as_str()),
            key_order_exact: false,
            content_type_exact: ct_exact,
            oracle_issue: None,
            diffs: vec![DiffItem {
                path: "$".into(),
                kind: "invalid_utf8".into(),
                rust: None,
                js: None,
                detail: Some("Response bytes differ and at least one body is not UTF-8".into()),
            }],
        };
    }

    // Delegate XML responses (or mixed XML/JSON/HTML mismatches) to the XML-aware comparator.
    if crate::xml_cmp::is_xml_response_pair(rust, js) {
        return crate::xml_cmp::compare_xml_responses(case, rust, js, opts);
    }

    let (r_json, r_dups) = if rust.raw_body.is_empty() {
        (None, Vec::new())
    } else {
        match serde_json::from_str::<Value>(&rust.raw_body) {
            Ok(v) => (Some(v), detect_duplicate_json_keys(&rust.raw_body)),
            Err(_) => (None, Vec::new()),
        }
    };
    let (j_json, j_dups) = if js.raw_body.is_empty() {
        (None, Vec::new())
    } else {
        match serde_json::from_str::<Value>(&js.raw_body) {
            Ok(v) => (Some(v), detect_duplicate_json_keys(&js.raw_body)),
            Err(_) => (None, Vec::new()),
        }
    };

    // Rust 5xx responses:
    // - ONLY when BOTH Rust and JS return the EXACT SAME 5xx status AND their normalized JSON
    //   bodies are canonically equal (with no duplicate JSON keys or protocol header diffs) do we
    //   classify as `BOTH_5XX_EXACT` (transparently separated from Strict Exact AND from unhandled
    //   `RUST_SERVER_ERROR`).
    // - If JS did not return the same 5xx status, or either body is non-JSON, or bodies differ,
    //   it MUST remain `RUST_SERVER_ERROR`!
    if rust.status >= 500 {
        let r_m = r_json.as_ref().map(canonicalize_value);
        let j_m = j_json.as_ref().map(canonicalize_value);
        if js.status >= 500
            && rust.status == js.status
            && r_dups.is_empty()
            && j_dups.is_empty()
            && header_diffs.is_empty()
            && let (Some(rm), Some(jm)) = (&r_m, &j_m)
            && strict_json_equal(rm, jm)
        {
            return ComparisonResult {
                tier: Tier::Both5xxExact,
                signature: format!("BOTH_5XX_EXACT:{}", rust.status),
                key_order_exact: false,
                content_type_exact: ct_exact,
                diffs: Vec::new(),
                oracle_issue: None,
            };
        }
        let mut diffs = match (&r_m, &j_m) {
            (Some(rm), Some(jm)) => find_diffs(rm, jm, "$", 8),
            _ => Vec::new(),
        };
        if diffs.is_empty() {
            diffs.push(DiffItem {
                path: "$".to_string(),
                kind: "rust_5xx".to_string(),
                rust: Some(Value::Number(rust.status.into())),
                js: Some(Value::Number(js.status.into())),
                detail: Some(format!(
                    "rust_status={} js_status={}",
                    rust.status, js.status
                )),
            });
        }
        let sig = if js.status >= 500 {
            format!(
                "RUST_SERVER_ERROR:both_5xx(rust={},js={})",
                rust.status, js.status
            )
        } else {
            format!(
                "RUST_SERVER_ERROR:rust_{}_crash(js={})",
                rust.status, js.status
            )
        };
        return ComparisonResult {
            tier: Tier::RustServerError,
            signature: sig,
            key_order_exact: false,
            content_type_exact: ct_exact,
            diffs,
            oracle_issue: None,
        };
    }

    // Status code mismatch
    if rust.status != js.status {
        let r_m = r_json.as_ref().map(canonicalize_value);
        let j_m = j_json.as_ref().map(canonicalize_value);
        let r_raw_fallback = Value::String(truncate_chars(&rust.raw_body, 300));
        let j_raw_fallback = Value::String(truncate_chars(&js.raw_body, 300));

        let diffs = match (&r_m, &j_m) {
            (Some(rm), Some(jm)) => find_diffs(rm, jm, "$", 8),
            _ => vec![DiffItem {
                path: "$".to_string(),
                kind: "raw".to_string(),
                rust: Some(r_m.clone().unwrap_or_else(|| r_raw_fallback.clone())),
                js: Some(j_m.clone().unwrap_or_else(|| j_raw_fallback.clone())),
                detail: None,
            }],
        };

        // C2: Never excuse a Rust response with duplicate JSON keys or non-JSON Content-Type
        let r_ct = lower_headers(&rust.headers)
            .get("content-type")
            .map(|v| normalize_content_type(v))
            .unwrap_or_default();
        let rust_ct_ok =
            r_json.is_none() || r_ct == "application/fhir+json" || r_ct == "application/json";

        let r_for_oracle = r_m.as_ref().unwrap_or(&r_raw_fallback);
        let j_for_oracle = j_m.as_ref().unwrap_or(&j_raw_fallback);
        if r_dups.is_empty()
            && j_dups.is_empty()
            && header_diffs.is_empty()
            && rust_ct_ok
            && let Some((tier, sig)) = classify_oracle_issue_with_context(
                case,
                opts,
                rust.status,
                Some(r_for_oracle),
                js.status,
                Some(j_for_oracle),
            )
        {
            let oracle_issue =
                matches!(tier, Tier::UpstreamJsBug | Tier::OracleOffline).then(|| sig.clone());
            return ComparisonResult {
                tier,
                signature: sig,
                key_order_exact: false,
                content_type_exact: ct_exact,
                diffs,
                oracle_issue,
            };
        }

        let sig = diff_signature(Tier::StatusDiff, rust.status, js.status, &diffs);
        return ComparisonResult {
            tier: Tier::StatusDiff,
            signature: sig,
            key_order_exact: false,
            content_type_exact: ct_exact,
            diffs,
            oracle_issue: None,
        };
    }

    // Non-JSON or empty body comparison
    let (Some(r_val), Some(j_val)) = (&r_json, &j_json) else {
        let same_raw = mask_raw_text(&rust.raw_body) == mask_raw_text(&js.raw_body);
        let mut diffs = Vec::new();
        if !same_raw {
            diffs.push(DiffItem {
                path: "$".to_string(),
                kind: "non_json".to_string(),
                rust: Some(Value::String(truncate_chars(&rust.raw_body, 200))),
                js: Some(Value::String(truncate_chars(&js.raw_body, 200))),
                detail: None,
            });
        }
        diffs.extend(header_diffs);
        let tier = if same_raw && diffs.is_empty() {
            Tier::ByteExact
        } else {
            Tier::SemanticDiff
        };
        let sig = diff_signature(tier, rust.status, js.status, &diffs);
        return ComparisonResult {
            tier,
            signature: sig,
            key_order_exact: same_raw && diffs.is_empty(),
            content_type_exact: ct_exact,
            diffs,
            oracle_issue: None,
        };
    };

    // Check duplicate JSON object keys
    let mut dup_diffs = Vec::new();
    if r_dups != j_dups {
        let j_dup_set: HashSet<&str> = j_dups.iter().map(String::as_str).collect();
        let r_dup_set: HashSet<&str> = r_dups.iter().map(String::as_str).collect();
        for dp in &r_dups {
            if !j_dup_set.contains(dp.as_str()) {
                dup_diffs.push(DiffItem {
                    path: dp.clone(),
                    kind: "duplicate_json_key".to_string(),
                    rust: Some(Value::String("duplicate_key".to_string())),
                    js: Some(Value::String("unique_key".to_string())),
                    detail: None,
                });
            }
        }
        for dp in &j_dups {
            if !r_dup_set.contains(dp.as_str()) {
                dup_diffs.push(DiffItem {
                    path: dp.clone(),
                    kind: "duplicate_json_key".to_string(),
                    rust: Some(Value::String("unique_key".to_string())),
                    js: Some(Value::String("duplicate_key".to_string())),
                    detail: None,
                });
            }
        }
        if dup_diffs.is_empty() {
            let path = r_dups
                .first()
                .or_else(|| j_dups.first())
                .cloned()
                .unwrap_or_else(|| "$".to_string());
            dup_diffs.push(DiffItem {
                path,
                kind: "duplicate_json_key".to_string(),
                rust: Some(Value::Array(
                    r_dups.iter().cloned().map(Value::String).collect(),
                )),
                js: Some(Value::Array(
                    j_dups.iter().cloned().map(Value::String).collect(),
                )),
                detail: None,
            });
        }
    }

    let r_masked = canonicalize_value(r_val);
    let j_masked = canonicalize_value(j_val);

    // Check exact structural + type + array-order equality (ONLY if no duplicate-key or header diffs)
    if strict_json_equal(&r_masked, &j_masked) {
        if !dup_diffs.is_empty() || !header_diffs.is_empty() {
            let mut all_diffs = dup_diffs;
            all_diffs.extend(header_diffs);
            let sig = diff_signature(Tier::SemanticDiff, rust.status, js.status, &all_diffs);
            return ComparisonResult {
                tier: Tier::SemanticDiff,
                signature: sig,
                key_order_exact: false,
                content_type_exact: ct_exact,
                diffs: all_diffs,
                oracle_issue: None,
            };
        }
        let r_compact = serde_json::to_string(&r_masked).unwrap_or_default();
        let j_compact = serde_json::to_string(&j_masked).unwrap_or_default();
        let no_dups = r_dups.is_empty() && j_dups.is_empty();
        let key_order_exact = (r_compact == j_compact) && no_dups;
        let raw_exact = mask_raw_text(&rust.raw_body) == mask_raw_text(&js.raw_body);
        let tier = if (raw_exact || key_order_exact) && no_dups {
            Tier::ByteExact
        } else {
            Tier::CanonicalExact
        };
        return ComparisonResult {
            tier,
            signature: tier.as_str().to_string(),
            key_order_exact,
            content_type_exact: ct_exact,
            diffs: Vec::new(),
            oracle_issue: None,
        };
    }

    compare_non_equal_json_values(
        case,
        rust.status,
        js.status,
        &r_masked,
        &j_masked,
        dup_diffs,
        header_diffs,
        ct_exact,
        opts,
    )
}

/// Shared semantic comparison pipeline for two canonically masked, non-equal FHIR JSON values
/// with the same HTTP status (used by both JSON and XML-converted response comparison).
#[allow(clippy::too_many_arguments)]
pub(crate) fn compare_non_equal_json_values(
    case: &FuzzCase,
    rust_status: u16,
    js_status: u16,
    r_masked: &Value,
    j_masked: &Value,
    pre_diffs: Vec<DiffItem>,
    header_diffs: Vec<DiffItem>,
    ct_exact: bool,
    opts: &CompareOptions,
) -> ComparisonResult {
    let has_blocking_diffs = !pre_diffs.is_empty() || !header_diffs.is_empty();
    let mut diffs = pre_diffs;
    diffs.extend(find_diffs(r_masked, j_masked, "$", 8));
    diffs.extend(header_diffs);

    // Check objectively broken JS oracle outputs (UPSTREAM_JS_BUG / ORACLE_OFFLINE)
    // Never classify as oracle issue if Rust emitted duplicate JSON keys, XML order bugs, or wrong protocol headers
    if !has_blocking_diffs
        && let Some((tier, sig)) = classify_oracle_issue_with_context(
            case,
            opts,
            rust_status,
            Some(r_masked),
            js_status,
            Some(j_masked),
        )
    {
        let oracle_issue =
            matches!(tier, Tier::UpstreamJsBug | Tier::OracleOffline).then(|| sig.clone());
        return ComparisonResult {
            tier,
            signature: sig,
            key_order_exact: false,
            content_type_exact: ct_exact,
            diffs,
            oracle_issue,
        };
    }

    // Duplicate keys, XML element order diffs, or header diffs ALWAYS stay SEMANTIC_DIFF
    if has_blocking_diffs {
        let sig = diff_signature(Tier::SemanticDiff, rust_status, js_status, &diffs);
        return ComparisonResult {
            tier: Tier::SemanticDiff,
            signature: sig,
            key_order_exact: false,
            content_type_exact: ct_exact,
            diffs,
            oracle_issue: None,
        };
    }

    // Narrow accepted non-semantic variations (transparently itemized separately from Strict Exact
    // AND separately from Remaining Unexplained Diffs)
    if let Some(non_sem_sig) =
        classify_known_non_semantic_variation(case, rust_status, r_masked, js_status, j_masked)
    {
        return ComparisonResult {
            tier: Tier::KnownNonSemanticVariation,
            signature: non_sem_sig,
            key_order_exact: false,
            content_type_exact: ct_exact,
            diffs,
            oracle_issue: None,
        };
    }

    // Check EXTRA_PROPS_ONLY_DIFF when allowed (strictly non-contradictory Rust property additions)
    if opts.allow_extra_properties {
        let (r_no_extra, stripped_props) = strip_extra_rust_props(r_masked, j_masked);
        if !stripped_props.is_empty() && strict_json_equal(&r_no_extra, j_masked) {
            let sig = diff_signature(Tier::ExtraPropsOnlyDiff, rust_status, js_status, &diffs);
            return ComparisonResult {
                tier: Tier::ExtraPropsOnlyDiff,
                signature: sig,
                key_order_exact: false,
                content_type_exact: ct_exact,
                diffs,
                oracle_issue: None,
            };
        }
    }

    // Surgical `?fhir_vs=refset` (SNOMEDCTReferenceSetList) order check ONLY:
    // Upstream JS sqlite-v2 sorts ?fhir_vs=refset alphabetically by code, while legacy JS .cache
    // returns the exact same set in binary .cache insertion order.
    let sort_sensitive = is_sort_sensitive(case);
    if rust_status == 200
        && js_status == 200
        && !sort_sensitive
        && is_snomed_refset_list_case(case, r_masked, j_masked)
    {
        match check_refset_list_order(r_masked, j_masked) {
            RefsetOrderCheck::AcceptedSorted => {
                return ComparisonResult {
                    tier: Tier::RefsetListSortedVsLegacyCache,
                    signature: "REFSET_LIST_SORTED_VS_LEGACY_CACHE:list_order@$.expansion.contains"
                        .to_string(),
                    key_order_exact: false,
                    content_type_exact: ct_exact,
                    diffs,
                    oracle_issue: None,
                };
            }
            RefsetOrderCheck::RejectedUnsorted => {
                let mut unsorted_diffs = diffs;
                unsorted_diffs.push(DiffItem {
                    path: "$.expansion.contains".to_string(),
                    kind: "refset_list_unsorted".to_string(),
                    rust: None,
                    js: None,
                    detail: Some(
                        "SNOMEDCTReferenceSetList expansion.contains in Rust is not strictly sorted by code"
                            .to_string(),
                    ),
                });
                let sig =
                    diff_signature(Tier::SemanticDiff, rust_status, js_status, &unsorted_diffs);
                return ComparisonResult {
                    tier: Tier::SemanticDiff,
                    signature: sig,
                    key_order_exact: false,
                    content_type_exact: ct_exact,
                    diffs: unsorted_diffs,
                    oracle_issue: None,
                };
            }
            RefsetOrderCheck::NotOrderOnly => {}
        }
    }

    // Check ORDER_ONLY_DIFF (respecting sort sensitivity!)
    if strict_json_equal(
        &sort_all_lists(r_masked, sort_sensitive),
        &sort_all_lists(j_masked, sort_sensitive),
    ) {
        let sig = diff_signature(Tier::OrderOnlyDiff, rust_status, js_status, &diffs);
        return ComparisonResult {
            tier: Tier::OrderOnlyDiff,
            signature: sig,
            key_order_exact: false,
            content_type_exact: ct_exact,
            diffs,
            oracle_issue: None,
        };
    }

    let sig = diff_signature(Tier::SemanticDiff, rust_status, js_status, &diffs);
    ComparisonResult {
        tier: Tier::SemanticDiff,
        signature: sig,
        key_order_exact: false,
        content_type_exact: ct_exact,
        diffs,
        oracle_issue: None,
    }
}
