//! Pure, I/O-free algebraic law verifiers, canonicalizers, and data transforms.
//!
//! Nothing in this module performs network I/O or depends on `MetaClient`.

use std::collections::{BTreeMap, BTreeSet, HashSet};

use fhirsmith_next::release::Release;
use fhirsmith_next::xml::{FHIR_NS, XHTML_NS, from_xml, to_xml};
use serde_json::{Value, json};

use crate::comparator::{canonicalize_value, find_diffs, strict_json_equal, truncate_chars};
use crate::fhir_params::{p_bool, p_code, p_int, p_str, p_uri, params as fhir_params};
use crate::types::{HttpResponse, Rng};

use super::super::client::{ExpandedConcept, flatten_contains, parse_json_body};

// ---------------------------------------------------------------------------
// Invariant 1 (pure): Paging Stitch Verifier
// ---------------------------------------------------------------------------

/// Pure verifier comparing a baseline sequence `[0..N)` against stitched pages.
///
/// When `baseline` is a bounded prefix window of a larger ValueSet (i.e. `baseline_total`
/// is `Some(t)` with `t > baseline.len()`, or `baseline_total.is_none()` on a windowed baseline),
/// the final page starting before `N` may legitimately return items past index `N` up to
/// `min(req_count, total - req_offset)`. We still enforce exact page lengths against `total`,
/// zero duplicates across the stitched stream, and exact prefix equality on `[0..N)`.
pub fn verify_paging_stitch(
    baseline: &[ExpandedConcept],
    baseline_total: Option<usize>,
    pages: &[(usize, usize, Option<usize>, Vec<ExpandedConcept>)], // (req_offset, req_count, page_total, items)
    nested_mode: bool,
    bounded_window: bool,
) -> Result<(), String> {
    let is_bounded_prefix = bounded_window || baseline_total.is_some_and(|t| t > baseline.len());
    let mut stitched: Vec<ExpandedConcept> = Vec::with_capacity(baseline.len());
    let mut seen_keys: HashSet<(String, String, String)> = HashSet::new();

    for (req_offset, req_count, page_total, items) in pages {
        if let Some(bt) = baseline_total {
            match page_total {
                Some(pt) if *pt == bt => {}
                Some(pt) => {
                    return Err(format!(
                        "total mismatch on page offset={req_offset}, count={req_count}: expected total={bt}, got total={pt}"
                    ));
                }
                None => {
                    return Err(format!(
                        "missing expansion.total on page offset={req_offset}, count={req_count} (baseline had total={bt})"
                    ));
                }
            }
        }
        if items.len() > *req_count {
            return Err(format!(
                "page overflow at offset={req_offset}, count={req_count}: returned {} items",
                items.len()
            ));
        }
        let expected_len = if let Some(bt) = baseline_total {
            bt.saturating_sub(*req_offset).min(*req_count)
        } else if !is_bounded_prefix {
            baseline.len().saturating_sub(*req_offset).min(*req_count)
        } else {
            items.len()
        };
        if items.len() != expected_len {
            return Err(format!(
                "page length mismatch at offset={req_offset}, count={req_count}: expected {expected_len}, got {}",
                items.len()
            ));
        }
        for item in items {
            let k = item.key();
            if !seen_keys.insert(k.clone()) {
                return Err(format!(
                    "duplicate concept across stitched pages at offset={req_offset}, count={req_count}: ({}, {}, {})",
                    k.0, k.1, k.2
                ));
            }
            stitched.push(item.clone());
        }
    }

    if is_bounded_prefix {
        if stitched.len() < baseline.len() {
            return Err(format!(
                "stitched prefix count mismatch: baseline window has {}, stitched pages have {}",
                baseline.len(),
                stitched.len()
            ));
        }
        stitched.truncate(baseline.len());
    } else if stitched.len() != baseline.len() {
        return Err(format!(
            "stitched count mismatch: baseline has {}, stitched pages have {}",
            baseline.len(),
            stitched.len()
        ));
    }

    let base_keys: Vec<(String, String, String)> =
        baseline.iter().map(ExpandedConcept::key).collect();
    let stitch_keys: Vec<(String, String, String)> =
        stitched.iter().map(ExpandedConcept::key).collect();

    if base_keys != stitch_keys {
        let base_set: HashSet<_> = base_keys.iter().cloned().collect();
        let stitch_set: HashSet<_> = stitch_keys.iter().cloned().collect();
        let missing: Vec<_> = base_set.difference(&stitch_set).take(5).collect();
        let extra: Vec<_> = stitch_set.difference(&base_set).take(5).collect();
        if !missing.is_empty() || !extra.is_empty() {
            return Err(format!(
                "stitched concept set diverges from baseline (missing={missing:?}, extra={extra:?})"
            ));
        }
        // Same set, different order!
        let first_diff = base_keys
            .iter()
            .zip(stitch_keys.iter())
            .enumerate()
            .find(|(_, (a, b))| a != b)
            .map(|(i, (a, b))| format!("index {i}: baseline={a:?} vs stitched={b:?}"))
            .unwrap_or_default();
        return Err(format!(
            "stitched concept order diverges from baseline (nested_mode={nested_mode}; first diff at {first_diff})"
        ));
    }

    // Also verify displays / inactive / abstract match per concept
    for (idx, (b, s)) in baseline.iter().zip(stitched.iter()).enumerate() {
        if b.display != s.display || b.inactive != s.inactive || b.is_abstract != s.is_abstract {
            return Err(format!(
                "concept metadata mismatch at index {idx} ({}): baseline=(display={:?}, inactive={}, abstract={}) vs stitched=(display={:?}, inactive={}, abstract={})",
                b.code, b.display, b.inactive, b.is_abstract, s.display, s.inactive, s.is_abstract
            ));
        }
    }

    Ok(())
}

// ---------------------------------------------------------------------------
// Invariant 3 (pure): $subsumes Algebraic Laws
// ---------------------------------------------------------------------------

/// Expected antisymmetric dual of a FHIR `$subsumes` outcome.
pub fn subsumes_dual(outcome: &str) -> Option<&'static str> {
    match outcome {
        "equivalent" => Some("equivalent"),
        "subsumes" => Some("subsumed-by"),
        "subsumed-by" => Some("subsumes"),
        "not-subsumed" => Some("not-subsumed"),
        _ => None,
    }
}

/// Pure check for `$subsumes` transitivity: if A subsumes B and B subsumes C, A must subsume C (or be equivalent if A==C).
pub fn check_subsumes_transitivity(
    a: &str,
    b: &str,
    c: &str,
    ab: &str,
    bc: &str,
    ac: &str,
) -> Result<(), String> {
    if ab == "subsumes" && bc == "subsumes" {
        if a == c {
            if ac != "equivalent" {
                return Err(format!(
                    "transitivity cycle ({a} > {b} > {c}): expected equivalent, got {ac}"
                ));
            }
        } else if ac != "subsumes" {
            return Err(format!(
                "transitivity violated: ({a} subsumes {b}) and ({b} subsumes {c}), but $subsumes({a}, {c}) = {ac}"
            ));
        }
    }
    if ab == "equivalent" && bc == "subsumes" && ac != "subsumes" {
        return Err(format!(
            "equivalence-subsumes composition violated: ({a} == {b}) and ({b} subsumes {c}), but $subsumes({a}, {c}) = {ac}"
        ));
    }
    if ab == "subsumes" && bc == "equivalent" && ac != "subsumes" {
        return Err(format!(
            "subsumes-equivalence composition violated: ({a} subsumes {b}) and ({b} == {c}), but $subsumes({a}, {c}) = {ac}"
        ));
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Invariant 4 (pure): JSON <-> XML Normalization & Validation
// ---------------------------------------------------------------------------

/// Lightweight XML DOM tree for checking canonical XSD element order.
#[derive(Clone, Debug, PartialEq, Eq)]
struct XmlElemNode {
    name: String,
    children: Vec<XmlElemNode>,
}

impl XmlElemNode {
    fn from_roxml(node: roxmltree::Node<'_, '_>) -> Self {
        let name = node.tag_name().name().to_string();
        if node.tag_name().namespace() == Some(XHTML_NS) {
            return Self {
                name,
                children: Vec::new(),
            };
        }
        let children = node
            .children()
            .filter(|c| c.is_element())
            .map(Self::from_roxml)
            .collect();
        Self { name, children }
    }
}

/// Normalize dynamic fields and optional closure table names so JSON and XML->JSON responses
/// can be compared for exact semantic equivalence.
pub fn normalize_for_xml_json_cmp(val: &Value, normalize_names: &[&str]) -> Value {
    let mut canon = canonicalize_value(val);
    strip_xml_json_nonsemantic(&mut canon, normalize_names);
    canon
}

fn strip_xml_json_nonsemantic(v: &mut Value, normalize_names: &[&str]) {
    match v {
        Value::Object(map) => {
            // Strip Bundle search self-links `_format` parameter differences if any,
            // and mask CapabilityStatement date / dynamic timestamps.
            if map.get("resourceType").and_then(Value::as_str) == Some("CapabilityStatement") {
                map.remove("date");
            }
            if let Some(Value::Array(links)) = map.get_mut("link") {
                for l in links {
                    if let Some(Value::String(u)) = l.get_mut("url")
                        && let Ok(mut parsed) = url::Url::parse(u)
                    {
                        let pairs: Vec<(String, String)> = parsed
                            .query_pairs()
                            .filter(|(k, _)| k != "_format")
                            .map(|(k, v)| (k.into_owned(), v.into_owned()))
                            .collect();
                        if pairs.is_empty() {
                            parsed.set_query(None);
                        } else {
                            let mut qp = parsed.query_pairs_mut();
                            qp.clear();
                            for (k, v) in pairs {
                                qp.append_pair(&k, &v);
                            }
                        }
                        *u = parsed.to_string();
                    }
                }
            }
            for val in map.values_mut() {
                strip_xml_json_nonsemantic(val, normalize_names);
            }
        }
        Value::Array(arr) => {
            for item in arr {
                strip_xml_json_nonsemantic(item, normalize_names);
            }
        }
        Value::String(s) => {
            for pat in normalize_names {
                if !pat.is_empty() && s.contains(pat) {
                    *s = s.replace(pat, "<CLOSURE_NAME>");
                }
            }
        }
        _ => {}
    }
}

/// Validate a raw FHIR XML response body and convert it to canonical JSON.
pub fn validate_and_convert_fhir_xml(raw_xml: &str, release: Release) -> Result<Value, String> {
    if raw_xml.trim().is_empty() {
        return Err("empty XML response body".to_string());
    }
    let make_opts = || roxmltree::ParsingOptions {
        allow_dtd: false,
        nodes_limit: u32::MAX,
        ..Default::default()
    };
    let doc = roxmltree::Document::parse_with_options(raw_xml, make_opts())
        .map_err(|e| format!("malformed XML: {e}"))?;
    let root = doc.root_element();
    if root.tag_name().namespace() != Some(FHIR_NS) {
        return Err(format!(
            "root element <{}> has namespace {:?}, expected Some({FHIR_NS:?})",
            root.tag_name().name(),
            root.tag_name().namespace()
        ));
    }
    let parsed_tree = XmlElemNode::from_roxml(root);
    let json_val = from_xml(raw_xml, release).map_err(|e| format!("from_xml parse error: {e}"))?;

    // Check XSD child element order against canonical `to_xml` serialization
    if let Ok(canon_xml) = to_xml(&json_val, release)
        && let Ok(canon_doc) = roxmltree::Document::parse_with_options(&canon_xml, make_opts())
    {
        let canon_tree = XmlElemNode::from_roxml(canon_doc.root_element());
        if let Some(order_err) = find_first_xml_order_diff(
            &parsed_tree,
            &canon_tree,
            &format!("$/{}", parsed_tree.name),
        ) {
            return Err(format!("XML XSD element order violation: {order_err}"));
        }
    }

    Ok(json_val)
}

fn find_first_xml_order_diff(lhs: &XmlElemNode, rhs: &XmlElemNode, path: &str) -> Option<String> {
    if lhs.name != rhs.name {
        return None;
    }
    let l_names: Vec<&str> = lhs.children.iter().map(|c| c.name.as_str()).collect();
    let r_names: Vec<&str> = rhs.children.iter().map(|c| c.name.as_str()).collect();
    if l_names != r_names {
        let mut ls = l_names.clone();
        let mut rs = r_names.clone();
        ls.sort_unstable();
        rs.sort_unstable();
        if ls == rs {
            return Some(format!(
                "at {path}: emitted order {l_names:?} != canonical XSD order {r_names:?}"
            ));
        }
    }
    let mut l_groups: BTreeMap<&str, Vec<&XmlElemNode>> = BTreeMap::new();
    let mut r_groups: BTreeMap<&str, Vec<&XmlElemNode>> = BTreeMap::new();
    for c in &lhs.children {
        l_groups.entry(c.name.as_str()).or_default().push(c);
    }
    for c in &rhs.children {
        r_groups.entry(c.name.as_str()).or_default().push(c);
    }
    for (tag, l_list) in l_groups {
        if let Some(r_list) = r_groups.get(tag) {
            for (idx, (lc, rc)) in l_list.iter().zip(r_list.iter()).enumerate() {
                if let Some(err) =
                    find_first_xml_order_diff(lc, rc, &format!("{path}/{tag}[{idx}]"))
                {
                    return Some(err);
                }
            }
        }
    }
    None
}

// ---------------------------------------------------------------------------
// Invariant 5 (pure): ConceptMap Code Extractor
// ---------------------------------------------------------------------------

pub(super) fn collect_conceptmap_codes(cm: &Value) -> BTreeSet<String> {
    let mut codes = BTreeSet::new();
    if let Some(groups) = cm.get("group").and_then(Value::as_array) {
        for g in groups {
            if let Some(elems) = g.get("element").and_then(Value::as_array) {
                for el in elems {
                    if let Some(c) = el.get("code").and_then(Value::as_str) {
                        codes.insert(c.to_string());
                    }
                    if let Some(targets) = el.get("target").and_then(Value::as_array) {
                        for t in targets {
                            if let Some(c) = t.get("code").and_then(Value::as_str) {
                                codes.insert(c.to_string());
                            }
                        }
                    }
                }
            }
        }
    }
    codes
}

// ---------------------------------------------------------------------------
// Invariant 6 (pure): Batch vs Single Validation Helpers
// ---------------------------------------------------------------------------

/// Extract each `validation` entry's embedded resource from a `$batch-validate-code` response.
pub fn extract_batch_validation_entries(batch_doc: &Value) -> Result<Vec<Value>, String> {
    if batch_doc.get("resourceType").and_then(Value::as_str) != Some("Parameters") {
        return Err(format!(
            "expected Parameters from $batch-validate-code, got {:?}",
            batch_doc.get("resourceType")
        ));
    }
    let Some(arr) = batch_doc.get("parameter").and_then(Value::as_array) else {
        return Ok(Vec::new());
    };
    let mut out = Vec::with_capacity(arr.len());
    for (idx, p) in arr.iter().enumerate() {
        let name = p.get("name").and_then(Value::as_str).unwrap_or("");
        if name != "validation" {
            return Err(format!(
                "unexpected batch parameter[{idx}] name `{name}` (expected `validation`)"
            ));
        }
        let Some(res) = p.get("resource") else {
            return Err(format!("batch parameter[{idx}] missing `resource`"));
        };
        out.push(res.clone());
    }
    Ok(out)
}

/// Merge batch-envelope globals with one entry's local parameters to form the exact equivalent
/// standalone `$validate-code` parameter list.
pub fn merge_batch_entry_params(
    resource_type: &str,
    globals: &[Value],
    entry_params: &[Value],
) -> Vec<Value> {
    let inheritable: &[&str] = if resource_type == "ValueSet" {
        &[
            "tx-resource",
            "url",
            "valueSet",
            "lenient-display-validation",
        ]
    } else {
        &[
            "tx-resource",
            "url",
            "version",
            "system",
            "codeSystem",
            "lenient-display-validation",
        ]
    };
    let mut merged = Vec::new();
    for g in globals {
        let gname = g.get("name").and_then(Value::as_str).unwrap_or("");
        if !inheritable.contains(&gname) {
            continue;
        }
        // `tx-resource` is always shared across all entries; scalar globals are inherited unless
        // overridden locally by the entry.
        if gname == "tx-resource"
            || !entry_params
                .iter()
                .any(|p| p.get("name").and_then(Value::as_str) == Some(gname))
        {
            merged.push(g.clone());
        }
    }
    merged.extend(entry_params.iter().cloned());
    merged
}

/// Compare a single `$batch-validate-code` entry resource against the standalone `$validate-code`
/// HTTP response for the identical input.
pub fn compare_batch_entry_to_single(
    entry_idx: usize,
    batch_entry: &Value,
    single_resp: &HttpResponse,
) -> Result<(), (String, Value)> {
    if let Some(ref e) = single_resp.transport_error {
        return Err((
            format!("standalone entry[{entry_idx}] transport error: {e}"),
            json!({ "entry_idx": entry_idx }),
        ));
    }
    if single_resp.status >= 500 {
        return Err((
            format!(
                "standalone entry[{entry_idx}] returned HTTP {}",
                single_resp.status
            ),
            json!({
                "entry_idx": entry_idx,
                "status": single_resp.status,
                "body": truncate_chars(&single_resp.raw_body, 300),
            }),
        ));
    }
    let single_val = parse_json_body(single_resp).map_err(|e| {
        (
            format!("standalone entry[{entry_idx}] JSON error: {e}"),
            json!({ "entry_idx": entry_idx, "status": single_resp.status }),
        )
    })?;

    let b_rt = batch_entry
        .get("resourceType")
        .and_then(Value::as_str)
        .unwrap_or("");
    let s_rt = single_val
        .get("resourceType")
        .and_then(Value::as_str)
        .unwrap_or("");
    if b_rt != s_rt {
        return Err((
            format!(
                "batch vs single resourceType mismatch at entry[{entry_idx}]: batch={b_rt} vs single={s_rt} (single HTTP {})",
                single_resp.status
            ),
            json!({
                "entry_idx": entry_idx,
                "single_status": single_resp.status,
                "batch_entry": batch_entry,
                "single_body": single_val,
            }),
        ));
    }

    let b_norm = normalize_for_xml_json_cmp(batch_entry, &[]);
    let s_norm = normalize_for_xml_json_cmp(&single_val, &[]);
    if !strict_json_equal(&b_norm, &s_norm) {
        let diffs = find_diffs(&b_norm, &s_norm, "$", 8);
        let summary = diffs
            .first()
            .map(|d| {
                format!(
                    "{} ({}): batch={:?} vs single={:?}",
                    d.path, d.kind, d.rust, d.js
                )
            })
            .unwrap_or_else(|| "normalized JSON mismatch".to_string());
        return Err((
            format!(
                "batch vs single semantic diff at entry[{entry_idx}]: {}",
                truncate_chars(&summary, 220)
            ),
            json!({
                "entry_idx": entry_idx,
                "single_status": single_resp.status,
                "diffs": diffs,
                "batch_entry": b_norm,
                "single_body": s_norm,
            }),
        ));
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Invariant 7 (pure): Encoding Builders & Four-Way Comparator
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EncParamKind {
    Uri,
    Code,
    Str,
    Bool,
    Int,
}

#[derive(Clone, Debug)]
pub struct EncParam {
    pub name: String,
    pub kind: EncParamKind,
    pub value: String,
}

impl EncParam {
    pub(in crate::metamorphic) fn uri(name: &str, value: &str) -> Self {
        Self {
            name: name.to_string(),
            kind: EncParamKind::Uri,
            value: value.to_string(),
        }
    }
    pub(in crate::metamorphic) fn code(name: &str, value: &str) -> Self {
        Self {
            name: name.to_string(),
            kind: EncParamKind::Code,
            value: value.to_string(),
        }
    }
    pub(in crate::metamorphic) fn str_(name: &str, value: &str) -> Self {
        Self {
            name: name.to_string(),
            kind: EncParamKind::Str,
            value: value.to_string(),
        }
    }
    pub(in crate::metamorphic) fn bool_(name: &str, value: bool) -> Self {
        Self {
            name: name.to_string(),
            kind: EncParamKind::Bool,
            value: if value { "true" } else { "false" }.to_string(),
        }
    }
    pub(in crate::metamorphic) fn int_(name: &str, value: i64) -> Self {
        Self {
            name: name.to_string(),
            kind: EncParamKind::Int,
            value: value.to_string(),
        }
    }
}

/// Percent-encode `(name, value)` pairs into `application/x-www-form-urlencoded` / URL query form.
pub fn encode_form_query(params: &[EncParam]) -> String {
    let mut ser = url::form_urlencoded::Serializer::new(String::new());
    for p in params {
        ser.append_pair(&p.name, &p.value);
    }
    ser.finish()
}

/// Build the equivalent FHIR `Parameters` JSON document from typed `EncParam` entries.
pub fn enc_params_to_fhir_parameters(params: &[EncParam]) -> Value {
    let arr: Vec<Value> = params
        .iter()
        .map(|p| match p.kind {
            EncParamKind::Uri => p_uri(&p.name, &p.value),
            EncParamKind::Code => p_code(&p.name, &p.value),
            EncParamKind::Str => p_str(&p.name, &p.value),
            EncParamKind::Bool => p_bool(&p.name, p.value == "true"),
            EncParamKind::Int => p_int(&p.name, p.value.parse::<i64>().unwrap_or(0)),
        })
        .collect();
    fhir_params(arr)
}

/// Compare four already-parsed & normalized encoding responses (`get`, `post_json`, `post_form`,
/// `post_xml`) for status and semantic JSON equality.
pub fn compare_four_encodings(
    statuses: [u16; 4],
    docs: [&Value; 4],
) -> Result<(), (String, Value)> {
    const NAMES: [&str; 4] = ["GET", "POST_JSON", "POST_FORM", "POST_XML"];
    let base_status = statuses[0];
    if statuses.iter().any(|&s| s != base_status) {
        return Err((
            format!(
                "encoding HTTP status mismatch: GET={} POST_JSON={} POST_FORM={} POST_XML={}",
                statuses[0], statuses[1], statuses[2], statuses[3]
            ),
            json!({
                "statuses": {
                    "GET": statuses[0],
                    "POST_JSON": statuses[1],
                    "POST_FORM": statuses[2],
                    "POST_XML": statuses[3],
                }
            }),
        ));
    }
    let norms: Vec<Value> = docs
        .iter()
        .map(|d| normalize_for_xml_json_cmp(d, &[]))
        .collect();
    for idx in 1..4 {
        if !strict_json_equal(&norms[0], &norms[idx]) {
            let diffs = find_diffs(&norms[0], &norms[idx], "$", 8);
            let summary = diffs
                .first()
                .map(|d| {
                    format!(
                        "{} ({}): GET={:?} vs {}={:?}",
                        d.path, d.kind, d.rust, NAMES[idx], d.js
                    )
                })
                .unwrap_or_else(|| format!("GET != {}", NAMES[idx]));
            return Err((
                format!(
                    "encoding semantic diff (GET vs {}): {}",
                    NAMES[idx],
                    truncate_chars(&summary, 220)
                ),
                json!({
                    "status": base_status,
                    "encoding": NAMES[idx],
                    "diffs": diffs,
                }),
            ));
        }
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Invariant 8 (pure): ValueSet Compose Set Algebra Laws
// ---------------------------------------------------------------------------

/// Extract the set of `(system, code)` pairs from a ValueSet expansion.
pub fn concept_code_set(vs: &Value) -> BTreeSet<(String, String)> {
    flatten_contains(vs)
        .into_iter()
        .map(|c| (c.system, c.code))
        .collect()
}

/// Verify `expand(A ∪ B) == expand(A) ∪ expand(B)`.
pub fn check_set_union_law(
    a: &BTreeSet<(String, String)>,
    b: &BTreeSet<(String, String)>,
    ab_union: &BTreeSet<(String, String)>,
) -> Result<(), String> {
    let expected: BTreeSet<(String, String)> = a.union(b).cloned().collect();
    if *ab_union == expected {
        return Ok(());
    }
    let missing: Vec<_> = expected.difference(ab_union).take(8).cloned().collect();
    let extra: Vec<_> = ab_union.difference(&expected).take(8).cloned().collect();
    Err(format!(
        "set union law violated: |A|={} |B|={} |A∪B|={} expected={} (missing={missing:?}, extra={extra:?})",
        a.len(),
        b.len(),
        ab_union.len(),
        expected.len()
    ))
}

/// Verify `expand(A \ B) == expand(A) \ expand(B)`.
pub fn check_set_difference_law(
    a: &BTreeSet<(String, String)>,
    b: &BTreeSet<(String, String)>,
    ab_diff: &BTreeSet<(String, String)>,
) -> Result<(), String> {
    let expected: BTreeSet<(String, String)> = a.difference(b).cloned().collect();
    if *ab_diff == expected {
        return Ok(());
    }
    let missing: Vec<_> = expected.difference(ab_diff).take(8).cloned().collect();
    let extra: Vec<_> = ab_diff.difference(&expected).take(8).cloned().collect();
    Err(format!(
        "set difference law violated: |A|={} |B|={} |A\\B|={} expected={} (missing={missing:?}, extra={extra:?})",
        a.len(),
        b.len(),
        ab_diff.len(),
        expected.len()
    ))
}

/// Verify `expand(A ∩ B) == expand(A) ∩ expand(B)`.
pub fn check_set_intersection_expand_law(
    a: &BTreeSet<(String, String)>,
    b: &BTreeSet<(String, String)>,
    ab_inter: &BTreeSet<(String, String)>,
) -> Result<(), String> {
    let expected: BTreeSet<(String, String)> = a.intersection(b).cloned().collect();
    if *ab_inter == expected {
        return Ok(());
    }
    let missing: Vec<_> = expected.difference(ab_inter).take(8).cloned().collect();
    let extra: Vec<_> = ab_inter.difference(&expected).take(8).cloned().collect();
    Err(format!(
        "set intersection expand law violated: |A|={} |B|={} |A∩B|={} expected={} (missing={missing:?}, extra={extra:?})",
        a.len(),
        b.len(),
        ab_inter.len(),
        expected.len()
    ))
}

/// Verify `validate(A ∩ B, x) == validate(A, x) ∧ validate(B, x)`.
pub fn check_set_intersection_validate_law(
    system: &str,
    code: &str,
    in_a: bool,
    in_b: bool,
    in_ab: bool,
) -> Result<(), String> {
    let expected = in_a && in_b;
    if in_ab == expected {
        Ok(())
    } else {
        Err(format!(
            "set intersection validate law violated for ({system}, {code}): validate(A)={in_a}, validate(B)={in_b}, expected validate(A∩B)={expected}, got {in_ab}"
        ))
    }
}

// ---------------------------------------------------------------------------
// Invariant 9 (pure): $closure Graph Normalization & Order Invariance
// ---------------------------------------------------------------------------

/// Normalized closure edge `(source_system, source_code, target_system, target_code, rel)`.
/// For symmetric equivalence edges (`equal` / `equivalent`), endpoints are ordered canonically
/// so submission order does not affect equality.
pub type ClosureEdge = (String, String, String, String, String);

/// Extract normalized closure graph edges from a `$closure` `ConceptMap` response.
pub fn extract_closure_edges(cm: &Value) -> Result<BTreeSet<ClosureEdge>, String> {
    if cm.get("resourceType").and_then(Value::as_str) != Some("ConceptMap") {
        return Err(format!(
            "expected ConceptMap from $closure, got {:?}",
            cm.get("resourceType")
        ));
    }
    let mut edges = BTreeSet::new();
    let Some(groups) = cm.get("group").and_then(Value::as_array) else {
        return Ok(edges);
    };
    for g in groups {
        let src_sys = g
            .get("source")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string();
        let tgt_sys = g
            .get("target")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string();
        let Some(elems) = g.get("element").and_then(Value::as_array) else {
            continue;
        };
        for el in elems {
            let Some(src_code) = el.get("code").and_then(Value::as_str) else {
                continue;
            };
            let Some(targets) = el.get("target").and_then(Value::as_array) else {
                continue;
            };
            for t in targets {
                let Some(tgt_code) = t.get("code").and_then(Value::as_str) else {
                    continue;
                };
                let raw_rel = t
                    .get("relationship")
                    .or_else(|| t.get("equivalence"))
                    .and_then(Value::as_str)
                    .unwrap_or("");
                let norm_rel = match raw_rel {
                    "equal" | "equivalent" => "equivalent",
                    "subsumes" | "source-is-narrower-than-target" | "specializes" => "subsumed-by",
                    other => other,
                };
                if norm_rel == "equivalent" {
                    let lhs = (src_sys.clone(), src_code.to_string());
                    let rhs = (tgt_sys.clone(), tgt_code.to_string());
                    if lhs <= rhs {
                        edges.insert((lhs.0, lhs.1, rhs.0, rhs.1, norm_rel.to_string()));
                    } else {
                        edges.insert((rhs.0, rhs.1, lhs.0, lhs.1, norm_rel.to_string()));
                    }
                } else {
                    edges.insert((
                        src_sys.clone(),
                        src_code.to_string(),
                        tgt_sys.clone(),
                        tgt_code.to_string(),
                        norm_rel.to_string(),
                    ));
                }
            }
        }
    }
    Ok(edges)
}

/// Partition `concepts` into variable-sized shuffled batches using deterministic `rng`.
pub fn make_shuffled_batches<T: Clone>(concepts: &[T], rng: &mut Rng) -> Vec<Vec<T>> {
    let mut shuffled = concepts.to_vec();
    rng.shuffle(&mut shuffled);
    let mut batches = Vec::new();
    let mut pos = 0usize;
    while pos < shuffled.len() {
        let remaining = shuffled.len() - pos;
        let sz = if remaining <= 2 {
            remaining
        } else {
            1 + rng.gen_range(remaining.min(3))
        };
        batches.push(shuffled[pos..pos + sz].to_vec());
        pos += sz;
    }
    batches
}

/// Compare closure graphs across batching strategies (`one_by_one`, `single_batch`, `shuffled`,
/// `reverse`) plus delta-union consistency.
pub fn verify_closure_order_invariance(
    one_by_one_resync: &BTreeSet<ClosureEdge>,
    one_by_one_deltas: &BTreeSet<ClosureEdge>,
    single_batch_resync: &BTreeSet<ClosureEdge>,
    shuffled_resync: &BTreeSet<ClosureEdge>,
    shuffled_deltas: &BTreeSet<ClosureEdge>,
    reverse_resync: &BTreeSet<ClosureEdge>,
) -> Result<(), String> {
    if one_by_one_resync != single_batch_resync {
        let only_1: Vec<_> = one_by_one_resync
            .difference(single_batch_resync)
            .take(6)
            .collect();
        let only_b: Vec<_> = single_batch_resync
            .difference(one_by_one_resync)
            .take(6)
            .collect();
        return Err(format!(
            "closure graph differs between one-by-one ({}) and single-batch ({}): only_1={only_1:?}, only_batch={only_b:?}",
            one_by_one_resync.len(),
            single_batch_resync.len()
        ));
    }
    if one_by_one_resync != shuffled_resync {
        let only_1: Vec<_> = one_by_one_resync
            .difference(shuffled_resync)
            .take(6)
            .collect();
        let only_s: Vec<_> = shuffled_resync
            .difference(one_by_one_resync)
            .take(6)
            .collect();
        return Err(format!(
            "closure graph differs between one-by-one ({}) and shuffled-batches ({}): only_1={only_1:?}, only_shuffled={only_s:?}",
            one_by_one_resync.len(),
            shuffled_resync.len()
        ));
    }
    if one_by_one_resync != reverse_resync {
        let only_1: Vec<_> = one_by_one_resync
            .difference(reverse_resync)
            .take(6)
            .collect();
        let only_r: Vec<_> = reverse_resync
            .difference(one_by_one_resync)
            .take(6)
            .collect();
        return Err(format!(
            "closure graph differs between one-by-one ({}) and reverse ({}): only_1={only_1:?}, only_reverse={only_r:?}",
            one_by_one_resync.len(),
            reverse_resync.len()
        ));
    }
    if one_by_one_resync != one_by_one_deltas {
        let missing: Vec<_> = one_by_one_resync
            .difference(one_by_one_deltas)
            .take(6)
            .collect();
        let extra: Vec<_> = one_by_one_deltas
            .difference(one_by_one_resync)
            .take(6)
            .collect();
        return Err(format!(
            "closure one-by-one incremental delta union ({}) != version=0 resync ({}): missing={missing:?}, extra={extra:?}",
            one_by_one_deltas.len(),
            one_by_one_resync.len()
        ));
    }
    if shuffled_resync != shuffled_deltas {
        let missing: Vec<_> = shuffled_resync
            .difference(shuffled_deltas)
            .take(6)
            .collect();
        let extra: Vec<_> = shuffled_deltas
            .difference(shuffled_resync)
            .take(6)
            .collect();
        return Err(format!(
            "closure shuffled incremental delta union ({}) != version=0 resync ({}): missing={missing:?}, extra={extra:?}",
            shuffled_deltas.len(),
            shuffled_resync.len()
        ));
    }
    Ok(())
}
