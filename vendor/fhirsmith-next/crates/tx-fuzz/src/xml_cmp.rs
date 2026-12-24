//! FHIR XML-aware differential response comparator for `tx-fuzz`.
//!
//! Invoked by [`crate::comparator::compare_responses`] whenever either the Rust
//! (`fhirsmith-next`) or JS (`FHIRsmith`) response carries an XML `Content-Type`
//! (`application/fhir+xml`, `application/xml`, `text/xml`, `application/xml+fhir`)
//! or has an XML-like response body (excluding HTML responses such as Express's
//! `<!DOCTYPE html>` 400 page handled by `UPSTREAM-BUG-070`).
//!
//! Guarantees:
//! 1. Verifies both servers agree on the `Content-Type` wire-format family
//!    (XML vs JSON vs HTML), flagging `CONTENT_TYPE_MISMATCH` on any divergence.
//! 2. Parses both XML bodies with `roxmltree` (DTDs disabled) AND
//!    `fhirsmith_next::xml::from_xml(body, release)`:
//!    - Invalid/unparseable Rust XML is ALWAYS a hard failure (`RUST_INVALID_XML` /
//!      `Tier::SemanticDiff`, or `Tier::RustServerError` on 5xx) and is NEVER masked.
//!    - Invalid/unparseable JS XML while Rust emitted valid FHIR XML is explicitly
//!      flagged as `JS_INVALID_XML` for inspection.
//! 3. Verifies root element name, `xmlns="http://hl7.org/fhir"`, Rust FHIR XSD
//!    element order, and Rust-vs-JS XML child element order.
//! 4. Converts both valid FHIR XML responses to canonical JSON via `from_xml` and
//!    runs the exact same semantic JSON comparison, dynamic-value masking, and
//!    diff-tier classification as JSON responses — automatically absorbing harmless
//!    XML serialization formatting differences (indentation/whitespace, self-closing
//!    tags, attribute quote style, XML declaration casing) as `CANONICAL_EXACT`.

use std::collections::BTreeMap;
use std::sync::OnceLock;

use fhirsmith_next::release::Release;
use fhirsmith_next::xml::{FHIR_NS, XHTML_NS, from_xml, to_xml};
use regex::Regex;
use serde_json::{Value, json};

use crate::comparator::{
    CompareOptions, canonicalize_value, classify_oracle_issue_with_context,
    compare_non_equal_json_values, compare_protocol_headers, diff_signature, find_diffs,
    lower_headers, normalize_content_type, strict_json_equal, truncate_chars,
};
use crate::types::{ComparisonResult, DiffItem, FuzzCase, HttpResponse, Tier};

/// High-level wire-format family derived from an HTTP `Content-Type` header.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ContentTypeFamily {
    Xml,
    Json,
    Html,
    Empty,
    Other,
}

impl ContentTypeFamily {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Xml => "xml",
            Self::Json => "json",
            Self::Html => "html",
            Self::Empty => "empty",
            Self::Other => "other",
        }
    }
}

/// Map a `tx-fuzz` release string (`"r3"`, `"r4"`, `"r5"`, `"r6"`) to [`Release`].
pub fn release_from_str(release: &str) -> Release {
    match release.trim().to_ascii_lowercase().as_str() {
        "r3" | "stu3" | "3" | "3.0" | "3.0.2" => Release::R3,
        "r5" | "5" | "5.0" | "5.0.0" => Release::R5,
        "r6" | "6" | "6.0" | "6.0.0" => Release::R6,
        _ => Release::R4,
    }
}

/// Classify a normalized or raw `Content-Type` header value into its wire-format family.
pub fn content_type_family(ct: &str) -> ContentTypeFamily {
    match normalize_content_type(ct).as_str() {
        "" => ContentTypeFamily::Empty,
        "application/fhir+xml" | "application/xml" | "text/xml" | "application/xml+fhir" => {
            ContentTypeFamily::Xml
        }
        "application/fhir+json" | "application/json" | "application/json+fhir" => {
            ContentTypeFamily::Json
        }
        "text/html" | "application/xhtml+xml" => ContentTypeFamily::Html,
        _ => ContentTypeFamily::Other,
    }
}

/// Return true if `raw` begins with an XML declaration or XML element tag,
/// explicitly excluding HTML documents (`<!DOCTYPE html>`, `<html>`, `<head>`,
/// `<body>`, `<pre>`).
pub fn body_looks_like_xml(raw: &str) -> bool {
    let trimmed = raw.trim_start_matches('\u{feff}').trim_start();
    if trimmed.is_empty() || !trimmed.starts_with('<') {
        return false;
    }
    let prefix: String = trimmed.chars().take(16).collect();
    let lower = prefix.to_ascii_lowercase();
    if lower.starts_with("<?xml") {
        return true;
    }
    if lower.starts_with("<!doctype html")
        || lower.starts_with("<html")
        || lower.starts_with("<head")
        || lower.starts_with("<body")
        || lower.starts_with("<pre")
    {
        return false;
    }
    // XML element tag (`<ResourceType...`), comment (`<!--`), or processing instruction (`<?`)
    let rest = &trimmed[1..];
    rest.starts_with('?')
        || rest.starts_with("!--")
        || rest
            .chars()
            .next()
            .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
}

fn response_content_type(resp: &HttpResponse) -> String {
    let h = lower_headers(&resp.headers);
    normalize_content_type(h.get("content-type").map_or("", String::as_str))
}

/// Return true when [`compare_xml_responses`] should handle this `(rust, js)` response pair.
pub fn is_xml_response_pair(rust: &HttpResponse, js: &HttpResponse) -> bool {
    let r_ct = response_content_type(rust);
    let j_ct = response_content_type(js);
    let r_fam = content_type_family(&r_ct);
    let j_fam = content_type_family(&j_ct);

    if r_fam == ContentTypeFamily::Xml || j_fam == ContentTypeFamily::Xml {
        return true;
    }
    if r_fam != ContentTypeFamily::Html && body_looks_like_xml(&rust.raw_body) {
        return true;
    }
    if j_fam != ContentTypeFamily::Html && body_looks_like_xml(&js.raw_body) {
        return true;
    }
    false
}

fn xml_uuid_urn_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(
            r#"<identifier\b[^>]*\bvalue=(?:"urn:uuid:[0-9a-fA-F]{8}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{12}"|'urn:uuid:[0-9a-fA-F]{8}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{12}')"#,
        )
        .expect("valid XML_UUID_URN_RE")
    })
}

fn xml_ts_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(
            r#"<(timestamp|lastUpdated)\b[^>]*\bvalue=(?:"\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2}(?:\.\d+)?(?:Z|[+-]\d{2}:\d{2})"|'\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2}(?:\.\d+)?(?:Z|[+-]\d{2}:\d{2})')"#,
        )
        .expect("valid XML_TS_RE")
    })
}

fn xml_uuid_id_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(
            r#"<id\b[^>]*\bvalue=(?:"[0-9a-fA-F]{8}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{12}"|'[0-9a-fA-F]{8}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{12}')"#,
        )
        .expect("valid XML_UUID_ID_RE")
    })
}

fn xml_host_port_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"http://127\.0\.0\.1:\d+/").expect("valid XML_HOST_PORT_RE"))
}

/// Apply narrow dynamic-value masking to raw XML text for byte-exact equality checks.
pub fn mask_raw_xml(raw: &str) -> String {
    let s = xml_uuid_urn_re().replace_all(raw, r#"<identifier value="<UUID_URN>""#);
    let s = xml_ts_re().replace_all(&s, r#"<$1 value="<TIMESTAMP>""#);
    let s = xml_uuid_id_re().replace_all(&s, r#"<id value="<UUID>""#);
    xml_host_port_re()
        .replace_all(&s, "http://HOST/")
        .into_owned()
}

/// Lightweight DOM element tree for comparing FHIR XML element order.
#[derive(Clone, Debug, PartialEq, Eq)]
struct XmlElemNode {
    name: String,
    children: Vec<XmlElemNode>,
}

impl XmlElemNode {
    fn from_roxml(node: roxmltree::Node<'_, '_>) -> Self {
        let name = node.tag_name().name().to_string();
        if node.tag_name().namespace() == Some(XHTML_NS) {
            // Stop at XHTML narrative `<div xmlns="http://www.w3.org/1999/xhtml">`:
            // XHTML inner markup is compared via `text.div` string equality.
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

    fn child_names(&self) -> Vec<&str> {
        self.children.iter().map(|c| c.name.as_str()).collect()
    }
}

/// Parsed and validated FHIR XML response.
#[derive(Clone, Debug)]
struct ParsedFhirXml {
    root_name: String,
    tree: XmlElemNode,
    json: Value,
}

/// Failure details when parsing or validating a FHIR XML response.
#[derive(Clone, Debug)]
struct XmlParseFailure {
    code: &'static str,
    detail: String,
}

fn parse_fhir_xml(raw: &str, release: Release) -> Result<ParsedFhirXml, XmlParseFailure> {
    if raw.trim().is_empty() {
        return Err(XmlParseFailure {
            code: "empty_xml_body",
            detail: "Empty body for XML response".to_string(),
        });
    }
    let opts = roxmltree::ParsingOptions {
        allow_dtd: false,
        nodes_limit: u32::MAX,
        ..Default::default()
    };
    let doc = roxmltree::Document::parse_with_options(raw, opts).map_err(|e| XmlParseFailure {
        code: "malformed_xml",
        detail: format!("Malformed XML: {e}"),
    })?;
    let root = doc.root_element();
    let root_name = root.tag_name().name().to_string();
    if root.tag_name().namespace() != Some(FHIR_NS) {
        return Err(XmlParseFailure {
            code: "wrong_namespace",
            detail: format!(
                "Root element <{root_name}> has namespace {:?}, expected Some({FHIR_NS:?})",
                root.tag_name().namespace()
            ),
        });
    }
    let tree = XmlElemNode::from_roxml(root);
    let json = from_xml(raw, release).map_err(|e| XmlParseFailure {
        code: "invalid_fhir_xml",
        detail: format!("FHIR XML schema parse error: {e}"),
    })?;
    Ok(ParsedFhirXml {
        root_name,
        tree,
        json,
    })
}

/// Compare child element ordering between `lhs` and `rhs`, reporting only genuine
/// element-order divergences (where both elements contain the same multiset of child
/// element names in a different document order).
fn collect_xml_order_diffs(
    lhs: &XmlElemNode,
    rhs: &XmlElemNode,
    path: &str,
    kind: &str,
    detail_msg: &str,
    max_diffs: usize,
    diffs: &mut Vec<DiffItem>,
) {
    if diffs.len() >= max_diffs {
        return;
    }
    if lhs.name != rhs.name {
        return;
    }

    let l_names = lhs.child_names();
    let r_names = rhs.child_names();

    if l_names != r_names {
        let mut l_sorted = l_names.clone();
        let mut r_sorted = r_names.clone();
        l_sorted.sort_unstable();
        r_sorted.sort_unstable();
        if l_sorted == r_sorted {
            diffs.push(DiffItem {
                path: path.to_string(),
                kind: kind.to_string(),
                rust: Some(json!(l_names)),
                js: Some(json!(r_names)),
                detail: Some(detail_msg.to_string()),
            });
            return;
        }
    }

    // Group children by tag name in document order to recurse even if optional fields differ.
    let mut l_groups: BTreeMap<&str, Vec<&XmlElemNode>> = BTreeMap::new();
    let mut r_groups: BTreeMap<&str, Vec<&XmlElemNode>> = BTreeMap::new();
    for c in &lhs.children {
        l_groups.entry(c.name.as_str()).or_default().push(c);
    }
    for c in &rhs.children {
        r_groups.entry(c.name.as_str()).or_default().push(c);
    }

    for (tag, l_list) in l_groups {
        let Some(r_list) = r_groups.get(tag) else {
            continue;
        };
        let multi = l_list.len() > 1 || r_list.len() > 1;
        for (idx, (lc, rc)) in l_list.iter().zip(r_list.iter()).enumerate() {
            if diffs.len() >= max_diffs {
                return;
            }
            let child_path = if multi {
                format!("{path}/{tag}[{idx}]")
            } else {
                format!("{path}/{tag}")
            };
            collect_xml_order_diffs(lc, rc, &child_path, kind, detail_msg, max_diffs, diffs);
        }
    }
}

/// Verify that a parsed Rust FHIR XML document (`from_xml(raw)`) round-trips losslessly
/// through `to_xml(&json, release)` -> `from_xml(&re_xml, release)` with ZERO semantic drift.
fn verify_rust_xml_roundtrip_with<E1, E2>(
    json_in: &Value,
    release: Release,
    to_xml_fn: impl FnOnce(&Value, Release) -> Result<String, E1>,
    from_xml_fn: impl FnOnce(&str, Release) -> Result<Value, E2>,
) -> Result<(), (XmlParseFailure, Vec<DiffItem>)>
where
    E1: std::fmt::Display,
    E2: std::fmt::Display,
{
    let re_xml = to_xml_fn(json_in, release).map_err(|e| {
        let detail = format!("Rust XML round-trip to_xml failed: {e}");
        (
            XmlParseFailure {
                code: "roundtrip_to_xml",
                detail: detail.clone(),
            },
            vec![DiffItem {
                path: "$".to_string(),
                kind: "rust_xml_roundtrip".to_string(),
                rust: Some(json_in.clone()),
                js: None,
                detail: Some(detail),
            }],
        )
    })?;
    let re_json = from_xml_fn(&re_xml, release).map_err(|e| {
        let detail = format!("Rust XML round-trip from_xml failed: {e}");
        (
            XmlParseFailure {
                code: "roundtrip_from_xml",
                detail: detail.clone(),
            },
            vec![DiffItem {
                path: "$".to_string(),
                kind: "rust_xml_roundtrip".to_string(),
                rust: Some(Value::String(truncate_chars(&re_xml, 300))),
                js: None,
                detail: Some(detail),
            }],
        )
    })?;
    if !strict_json_equal(json_in, &re_json) {
        let mut diffs = find_diffs(json_in, &re_json, "$", 8);
        for d in &mut diffs {
            d.detail = Some(format!(
                "Rust XML round-trip drift ({})",
                d.detail
                    .as_deref()
                    .unwrap_or("from_xml -> to_xml -> from_xml")
            ));
        }
        if diffs.is_empty() {
            diffs.push(DiffItem {
                path: "$".to_string(),
                kind: "rust_xml_roundtrip".to_string(),
                rust: Some(json_in.clone()),
                js: Some(re_json),
                detail: Some(
                    "Rust XML round-trip (from_xml -> to_xml -> from_xml) drifted semantically"
                        .to_string(),
                ),
            });
        }
        return Err((
            XmlParseFailure {
                code: "roundtrip_drift",
                detail: "Rust XML round-trip (from_xml -> to_xml -> from_xml) drifted semantically"
                    .to_string(),
            },
            diffs,
        ));
    }
    Ok(())
}

/// Verify lossless `from_xml` -> `to_xml` -> `from_xml` round-trip using `fhirsmith_next::xml`.
fn verify_rust_xml_roundtrip(
    parsed: &ParsedFhirXml,
    release: Release,
) -> Result<(), (XmlParseFailure, Vec<DiffItem>)> {
    verify_rust_xml_roundtrip_with(&parsed.json, release, to_xml, from_xml)
}

/// Verify Rust's XML child element order matches canonical FHIR XSD element order
/// produced by [`fhirsmith_next::xml::to_xml`].
fn check_rust_xsd_element_order(parsed: &ParsedFhirXml, release: Release) -> Vec<DiffItem> {
    let Ok(canonical_xml) = to_xml(&parsed.json, release) else {
        return Vec::new();
    };
    let opts = roxmltree::ParsingOptions {
        allow_dtd: false,
        nodes_limit: u32::MAX,
        ..Default::default()
    };
    let Ok(doc) = roxmltree::Document::parse_with_options(&canonical_xml, opts) else {
        return Vec::new();
    };
    let canonical_tree = XmlElemNode::from_roxml(doc.root_element());
    let mut diffs = Vec::new();
    collect_xml_order_diffs(
        &parsed.tree,
        &canonical_tree,
        &format!("$/{}", parsed.root_name),
        "rust_xml_xsd_order",
        "Rust XML child element order violates canonical FHIR XSD element order",
        8,
        &mut diffs,
    );
    diffs
}

fn ct_label(norm_ct: &str, fam: ContentTypeFamily) -> String {
    if norm_ct.is_empty() {
        fam.as_str().to_string()
    } else {
        norm_ct.to_string()
    }
}

/// Compare a response pair where at least one side returned XML (by `Content-Type` or body).
pub fn compare_xml_responses(
    case: &FuzzCase,
    rust: &HttpResponse,
    js: &HttpResponse,
    opts: &CompareOptions,
) -> ComparisonResult {
    let release = release_from_str(&case.release);
    let (ct_exact, header_diffs) =
        compare_protocol_headers(&rust.headers, &js.headers, &case.method);

    let r_ct_norm = response_content_type(rust);
    let j_ct_norm = response_content_type(js);
    let r_ct_fam = content_type_family(&r_ct_norm);
    let j_ct_fam = content_type_family(&j_ct_norm);

    // Effective family: honor declared Content-Type when present; infer XML/JSON if empty.
    let infer_fam = |fam: ContentTypeFamily, raw: &str| -> ContentTypeFamily {
        if fam != ContentTypeFamily::Empty {
            return fam;
        }
        if raw.trim().is_empty() {
            ContentTypeFamily::Empty
        } else if body_looks_like_xml(raw) {
            ContentTypeFamily::Xml
        } else if serde_json::from_str::<Value>(raw).is_ok() {
            ContentTypeFamily::Json
        } else {
            ContentTypeFamily::Other
        }
    };
    let r_eff_fam = infer_fam(r_ct_fam, &rust.raw_body);
    let j_eff_fam = infer_fam(j_ct_fam, &js.raw_body);

    // Empty bodies on both sides (e.g. HEAD / 204 / OPTIONS with XML Content-Type)
    if rust.raw_body.trim().is_empty() && js.raw_body.trim().is_empty() {
        if rust.status >= 500 {
            return ComparisonResult {
                tier: Tier::RustServerError,
                signature: format!(
                    "RUST_SERVER_ERROR:rust_{}_empty_xml(js={})",
                    rust.status, js.status
                ),
                key_order_exact: false,
                content_type_exact: ct_exact,
                diffs: header_diffs,
                oracle_issue: None,
            };
        }
        if rust.status != js.status {
            let sig = diff_signature(Tier::StatusDiff, rust.status, js.status, &header_diffs);
            return ComparisonResult {
                tier: Tier::StatusDiff,
                signature: sig,
                key_order_exact: false,
                content_type_exact: ct_exact,
                diffs: header_diffs,
                oracle_issue: None,
            };
        }
        if r_ct_fam != j_ct_fam {
            let mut diffs = vec![DiffItem {
                path: "header.content-type".to_string(),
                kind: "content_type_mismatch".to_string(),
                rust: Some(Value::String(ct_label(&r_ct_norm, r_ct_fam))),
                js: Some(Value::String(ct_label(&j_ct_norm, j_ct_fam))),
                detail: Some(format!(
                    "Content-Type family mismatch: Rust={} vs JS={}",
                    r_ct_fam.as_str(),
                    j_ct_fam.as_str()
                )),
            }];
            diffs.extend(
                header_diffs
                    .into_iter()
                    .filter(|d| d.path != "header.content-type"),
            );
            return ComparisonResult {
                tier: Tier::SemanticDiff,
                signature: format!(
                    "CONTENT_TYPE_MISMATCH:rust={},js={}",
                    ct_label(&r_ct_norm, r_ct_fam),
                    ct_label(&j_ct_norm, j_ct_fam)
                ),
                key_order_exact: false,
                content_type_exact: ct_exact,
                diffs,
                oracle_issue: None,
            };
        }
        let tier = if header_diffs.is_empty() {
            Tier::ByteExact
        } else {
            Tier::SemanticDiff
        };
        let sig = if tier == Tier::ByteExact {
            tier.as_str().to_string()
        } else {
            diff_signature(tier, rust.status, js.status, &header_diffs)
        };
        return ComparisonResult {
            tier,
            signature: sig,
            key_order_exact: header_diffs.is_empty(),
            content_type_exact: ct_exact,
            diffs: header_diffs,
            oracle_issue: None,
        };
    }

    // 1. Validate Rust XML FIRST whenever Rust claims XML or emits an XML-like body.
    //    Invalid Rust XML or asymmetric Rust XML codec round-trip drift is ALWAYS a hard failure
    //    (never hidden by CT mismatch or upstream JS oracle rules).
    let rust_parsed_xml: Option<ParsedFhirXml> = if r_eff_fam == ContentTypeFamily::Xml {
        match parse_fhir_xml(&rust.raw_body, release) {
            Ok(parsed) => {
                if (rust.status == 200 || (400..500).contains(&rust.status))
                    && let Err((err, mut rt_diffs)) = verify_rust_xml_roundtrip(&parsed, release)
                {
                    rt_diffs.extend(header_diffs);
                    return ComparisonResult {
                        tier: Tier::SemanticDiff,
                        signature: format!("RUST_INVALID_XML:{}", err.code),
                        key_order_exact: false,
                        content_type_exact: ct_exact,
                        diffs: rt_diffs,
                        oracle_issue: None,
                    };
                }
                Some(parsed)
            }
            Err(err) => {
                let mut diffs = vec![DiffItem {
                    path: "$".to_string(),
                    kind: "rust_invalid_xml".to_string(),
                    rust: Some(Value::String(truncate_chars(&rust.raw_body, 300))),
                    js: Some(Value::String(truncate_chars(&js.raw_body, 300))),
                    detail: Some(err.detail.clone()),
                }];
                diffs.extend(header_diffs);
                let (tier, sig) = if rust.status >= 500 {
                    (
                        Tier::RustServerError,
                        format!(
                            "RUST_SERVER_ERROR:RUST_INVALID_XML:{}:rust_{}_js_{}",
                            err.code, rust.status, js.status
                        ),
                    )
                } else {
                    (Tier::SemanticDiff, format!("RUST_INVALID_XML:{}", err.code))
                };
                return ComparisonResult {
                    tier,
                    signature: sig,
                    key_order_exact: false,
                    content_type_exact: ct_exact,
                    diffs,
                    oracle_issue: None,
                };
            }
        }
    } else {
        None
    };

    // 2. Check Content-Type family agreement (XML vs JSON vs HTML).
    if r_eff_fam != j_eff_fam || r_ct_fam != j_ct_fam {
        let mut diffs = vec![DiffItem {
            path: "header.content-type".to_string(),
            kind: "content_type_mismatch".to_string(),
            rust: Some(Value::String(ct_label(&r_ct_norm, r_eff_fam))),
            js: Some(Value::String(ct_label(&j_ct_norm, j_eff_fam))),
            detail: Some(format!(
                "Wire format mismatch: Rust={} ({}) vs JS={} ({})",
                r_eff_fam.as_str(),
                r_ct_norm,
                j_eff_fam.as_str(),
                j_ct_norm
            )),
        }];
        diffs.extend(
            header_diffs
                .into_iter()
                .filter(|d| d.path != "header.content-type"),
        );

        if rust.status >= 500 {
            return ComparisonResult {
                tier: Tier::RustServerError,
                signature: format!(
                    "RUST_SERVER_ERROR:CONTENT_TYPE_MISMATCH:rust={},js={}",
                    ct_label(&r_ct_norm, r_eff_fam),
                    ct_label(&j_ct_norm, j_eff_fam)
                ),
                key_order_exact: false,
                content_type_exact: ct_exact,
                diffs,
                oracle_issue: None,
            };
        }

        if rust.status != js.status {
            return ComparisonResult {
                tier: Tier::StatusDiff,
                signature: format!(
                    "STATUS_DIFF:r{}_j{}:CONTENT_TYPE_MISMATCH:rust={},js={}",
                    rust.status,
                    js.status,
                    ct_label(&r_ct_norm, r_eff_fam),
                    ct_label(&j_ct_norm, j_eff_fam)
                ),
                key_order_exact: false,
                content_type_exact: ct_exact,
                diffs,
                oracle_issue: None,
            };
        }
        return ComparisonResult {
            tier: Tier::SemanticDiff,
            signature: format!(
                "CONTENT_TYPE_MISMATCH:rust={},js={}",
                ct_label(&r_ct_norm, r_eff_fam),
                ct_label(&j_ct_norm, j_eff_fam)
            ),
            key_order_exact: false,
            content_type_exact: ct_exact,
            diffs,
            oracle_issue: None,
        };
    }

    // Both sides are XML from here onward.
    let r_parsed = rust_parsed_xml.expect("r_eff_fam == Xml checked above");

    // 3. Parse JS XML with roxmltree + from_xml.
    let j_parsed = match parse_fhir_xml(&js.raw_body, release) {
        Ok(parsed) => parsed,
        Err(err) => {
            let mut diffs = vec![DiffItem {
                path: "$".to_string(),
                kind: "js_invalid_xml".to_string(),
                rust: Some(Value::String(truncate_chars(&rust.raw_body, 300))),
                js: Some(Value::String(truncate_chars(&js.raw_body, 300))),
                detail: Some(err.detail.clone()),
            }];
            diffs.extend(header_diffs);
            if rust.status >= 500 {
                return ComparisonResult {
                    tier: Tier::RustServerError,
                    signature: format!(
                        "RUST_SERVER_ERROR:JS_INVALID_XML:{}:rust_{}_js_{}",
                        err.code, rust.status, js.status
                    ),
                    key_order_exact: false,
                    content_type_exact: ct_exact,
                    diffs,
                    oracle_issue: None,
                };
            }
            if rust.status != js.status {
                return ComparisonResult {
                    tier: Tier::StatusDiff,
                    signature: format!(
                        "STATUS_DIFF:r{}_j{}:JS_INVALID_XML:{}",
                        rust.status, js.status, err.code
                    ),
                    key_order_exact: false,
                    content_type_exact: ct_exact,
                    diffs,
                    oracle_issue: None,
                };
            }
            return ComparisonResult {
                tier: Tier::SemanticDiff,
                signature: format!("JS_INVALID_XML:{}", err.code),
                key_order_exact: false,
                content_type_exact: ct_exact,
                diffs,
                oracle_issue: None,
            };
        }
    };

    // 4. Check FHIR XML element ordering:
    //    (a) Rust XML vs canonical FHIR XSD order (to_xml)
    //    (b) Rust XML vs JS XML DOM child element order
    let mut xml_order_diffs = check_rust_xsd_element_order(&r_parsed, release);
    if xml_order_diffs.is_empty() && r_parsed.root_name == j_parsed.root_name {
        collect_xml_order_diffs(
            &r_parsed.tree,
            &j_parsed.tree,
            &format!("$/{}", r_parsed.root_name),
            "xml_element_order",
            "XML child element order differs between Rust and JS",
            8,
            &mut xml_order_diffs,
        );
    }

    let r_masked = canonicalize_value(&r_parsed.json);
    let j_masked = canonicalize_value(&j_parsed.json);

    // 5. Handle Rust 5xx responses (same rules as JSON comparator).
    if rust.status >= 500 {
        if js.status >= 500
            && rust.status == js.status
            && header_diffs.is_empty()
            && xml_order_diffs.is_empty()
            && strict_json_equal(&r_masked, &j_masked)
        {
            return ComparisonResult {
                tier: Tier::Both5xxExact,
                signature: format!("BOTH_5XX_EXACT:{}", rust.status),
                key_order_exact: true,
                content_type_exact: ct_exact,
                diffs: Vec::new(),
                oracle_issue: None,
            };
        }
        let mut diffs = xml_order_diffs;
        diffs.extend(find_diffs(&r_masked, &j_masked, "$", 8));
        diffs.extend(header_diffs);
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

    // 6. Handle HTTP status code mismatch.
    if rust.status != js.status {
        let rust_xsd_ok = xml_order_diffs
            .iter()
            .all(|d| d.kind != "rust_xml_xsd_order");
        let mut diffs = xml_order_diffs;
        diffs.extend(find_diffs(&r_masked, &j_masked, "$", 8));
        diffs.extend(header_diffs);

        if r_ct_fam == ContentTypeFamily::Xml
            && rust_xsd_ok
            && let Some((tier, sig)) = classify_oracle_issue_with_context(
                case,
                opts,
                rust.status,
                Some(&r_masked),
                js.status,
                Some(&j_masked),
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

    // 7. Same status & both valid FHIR XML: check exact semantic equality first.
    if strict_json_equal(&r_masked, &j_masked) {
        if !xml_order_diffs.is_empty() || !header_diffs.is_empty() {
            let mut all_diffs = xml_order_diffs;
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
        let raw_exact = mask_raw_xml(&rust.raw_body) == mask_raw_xml(&js.raw_body);
        let tier = if raw_exact {
            Tier::ByteExact
        } else {
            Tier::CanonicalExact
        };
        return ComparisonResult {
            tier,
            signature: tier.as_str().to_string(),
            key_order_exact: true,
            content_type_exact: ct_exact,
            diffs: Vec::new(),
            oracle_issue: None,
        };
    }

    // 8. Semantic differences: delegate to the shared JSON comparison tier pipeline.
    compare_non_equal_json_values(
        case,
        rust.status,
        js.status,
        &r_masked,
        &j_masked,
        xml_order_diffs,
        header_diffs,
        ct_exact,
        opts,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::comparator::compare_responses;

    fn xml_resp(status: u16, body: &str, ct: &str) -> HttpResponse {
        let mut headers = BTreeMap::new();
        if !ct.is_empty() {
            headers.insert("content-type".to_string(), ct.to_string());
        }
        HttpResponse {
            status,
            headers,
            raw_body: body.to_string(),
            elapsed_ms: 1.0,
            non_utf8: None,
            transport_error: None,
        }
    }

    fn sample_case(release: &str) -> FuzzCase {
        FuzzCase::get(
            "xml-test-1",
            "xml_wire_deep",
            "unit",
            release,
            "/ValueSet/$expand?url=http://hl7.org/fhir/ValueSet/administrative-gender",
        )
        .with_header("Accept", "application/fhir+xml")
    }

    #[test]
    fn test_xml_detection_excludes_express_html() {
        let r_json = xml_resp(
            400,
            r#"{"resourceType":"OperationOutcome","issue":[{"severity":"error","code":"invalid"}]}"#,
            "application/fhir+json",
        );
        let j_html = xml_resp(
            400,
            "<!DOCTYPE html>\n<html lang=\"en\"><body><pre>Bad Request</pre></body></html>",
            "text/html; charset=utf-8",
        );
        assert!(!is_xml_response_pair(&r_json, &j_html));
        assert!(!body_looks_like_xml(
            "<!DOCTYPE html><html><body>Hi</body></html>"
        ));
        assert!(!body_looks_like_xml("<pre>Bad Request</pre>"));
        assert!(body_looks_like_xml(
            "<?xml version=\"1.0\" encoding=\"UTF-8\"?><Parameters xmlns=\"http://hl7.org/fhir\"/>"
        ));
        assert!(body_looks_like_xml(
            "<OperationOutcome xmlns=\"http://hl7.org/fhir\"/>"
        ));
    }

    #[test]
    fn test_byte_exact_and_canonical_exact_xml_formatting() {
        let case = sample_case("r4");
        let opts = CompareOptions::strict();

        let rust_xml = concat!(
            "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n",
            "<ValueSet xmlns=\"http://hl7.org/fhir\">",
            "<url value=\"http://hl7.org/fhir/ValueSet/administrative-gender\"/>",
            "<status value=\"active\"/>",
            "<expansion>",
            "<identifier value=\"urn:uuid:11111111-2222-3333-4444-555555555555\"/>",
            "<timestamp value=\"2026-12-06T12:00:00Z\"/>",
            "<total value=\"1\"/>",
            "<contains><system value=\"http://hl7.org/fhir/administrative-gender\"/><code value=\"male\"/><display value=\"Male\"/></contains>",
            "</expansion>",
            "</ValueSet>",
        );
        // Same bytes except UUID and timestamp -> BYTE_EXACT
        let js_same_bytes = rust_xml
            .replace(
                "11111111-2222-3333-4444-555555555555",
                "aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee",
            )
            .replace("2026-12-06T12:00:00Z", "2026-12-06T12:00:05.123Z");

        let res_byte = compare_responses(
            &case,
            &xml_resp(200, rust_xml, "application/fhir+xml; charset=utf-8"),
            &xml_resp(200, &js_same_bytes, "application/fhir+xml; charset=utf-8"),
            &opts,
        );
        assert_eq!(res_byte.tier, Tier::ByteExact);
        assert!(res_byte.key_order_exact);
        assert!(res_byte.content_type_exact);

        // Indented, single-quoted, expanded closing tags, lowercase utf-8 -> CANONICAL_EXACT
        let js_reformatted = concat!(
            "<?xml version='1.0' encoding='utf-8'?>\n",
            "<ValueSet xmlns='http://hl7.org/fhir'>\n",
            "  <url value='http://hl7.org/fhir/ValueSet/administrative-gender'></url>\n",
            "  <status value='active'></status>\n",
            "  <expansion>\n",
            "    <identifier value='urn:uuid:aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee'/>\n",
            "    <timestamp value='2026-12-06T12:00:05Z'/>\n",
            "    <total value='1'></total>\n",
            "    <contains>\n",
            "      <system value='http://hl7.org/fhir/administrative-gender'/>\n",
            "      <code value='male'></code>\n",
            "      <display value='Male'/>\n",
            "    </contains>\n",
            "  </expansion>\n",
            "</ValueSet>\n",
        );
        let res_canon = compare_responses(
            &case,
            &xml_resp(200, rust_xml, "application/fhir+xml; charset=utf-8"),
            &xml_resp(200, js_reformatted, "application/fhir+xml"),
            &opts,
        );
        assert_eq!(res_canon.tier, Tier::CanonicalExact);
        assert!(res_canon.key_order_exact);
        assert!(res_canon.content_type_exact);
        assert!(res_canon.diffs.is_empty());
    }

    #[test]
    fn test_xml_semantic_diff_detected() {
        let case = sample_case("r4");
        let opts = CompareOptions::strict();

        let r_xml = "<Parameters xmlns=\"http://hl7.org/fhir\"><parameter><name value=\"result\"/><valueBoolean value=\"true\"/></parameter></Parameters>";
        let j_xml = "<Parameters xmlns=\"http://hl7.org/fhir\"><parameter><name value=\"result\"/><valueBoolean value=\"false\"/></parameter></Parameters>";

        let res = compare_responses(
            &case,
            &xml_resp(200, r_xml, "application/fhir+xml"),
            &xml_resp(200, j_xml, "application/fhir+xml"),
            &opts,
        );
        assert_eq!(res.tier, Tier::SemanticDiff);
        assert!(res.diffs.iter().any(|d| d.path.contains("valueBoolean")));
    }

    #[test]
    fn test_content_type_mismatch_xml_vs_json_and_html() {
        let case = sample_case("r4");
        let opts = CompareOptions::strict();

        let r_xml = "<Parameters xmlns=\"http://hl7.org/fhir\"><parameter><name value=\"result\"/><valueBoolean value=\"true\"/></parameter></Parameters>";
        let j_json =
            r#"{"resourceType":"Parameters","parameter":[{"name":"result","valueBoolean":true}]}"#;

        let res = compare_responses(
            &case,
            &xml_resp(200, r_xml, "application/fhir+xml"),
            &xml_resp(200, j_json, "application/fhir+json"),
            &opts,
        );
        assert_eq!(res.tier, Tier::SemanticDiff);
        assert!(!res.content_type_exact);
        assert!(
            res.signature.starts_with("CONTENT_TYPE_MISMATCH:"),
            "got {}",
            res.signature
        );
        assert!(res.diffs.iter().any(|d| d.kind == "content_type_mismatch"));

        // Reverse: Rust returns JSON while JS returns XML
        let res_rev = compare_responses(
            &case,
            &xml_resp(200, j_json, "application/fhir+json"),
            &xml_resp(200, r_xml, "application/fhir+xml"),
            &opts,
        );
        assert_eq!(res_rev.tier, Tier::SemanticDiff);
        assert!(res_rev.signature.starts_with("CONTENT_TYPE_MISMATCH:"));

        // Rust returns XML while JS returns HTML
        let res_html = compare_responses(
            &case,
            &xml_resp(
                400,
                "<OperationOutcome xmlns=\"http://hl7.org/fhir\"><issue><severity value=\"error\"/><code value=\"invalid\"/></issue></OperationOutcome>",
                "application/fhir+xml",
            ),
            &xml_resp(
                400,
                "<!DOCTYPE html><html><body>Bad Request</body></html>",
                "text/html",
            ),
            &opts,
        );
        assert_eq!(res_html.tier, Tier::SemanticDiff);
        assert!(res_html.signature.starts_with("CONTENT_TYPE_MISMATCH:"));
    }

    #[test]
    fn test_rust_invalid_xml_is_hard_failure() {
        let case = sample_case("r4");
        let opts = CompareOptions::strict();

        let valid_js = "<Parameters xmlns=\"http://hl7.org/fhir\"><parameter><name value=\"a\"/><valueString value=\"b\"/></parameter></Parameters>";

        // Malformed XML from Rust
        let res1 = compare_responses(
            &case,
            &xml_resp(
                200,
                "<Parameters xmlns=\"http://hl7.org/fhir\"><unclosed></Parameters>",
                "application/fhir+xml",
            ),
            &xml_resp(200, valid_js, "application/fhir+xml"),
            &opts,
        );
        assert_eq!(res1.tier, Tier::SemanticDiff);
        assert_eq!(res1.signature, "RUST_INVALID_XML:malformed_xml");

        // Wrong namespace from Rust
        let res2 = compare_responses(
            &case,
            &xml_resp(
                200,
                "<Parameters xmlns=\"http://example.org/wrong\"/>",
                "application/fhir+xml",
            ),
            &xml_resp(200, valid_js, "application/fhir+xml"),
            &opts,
        );
        assert_eq!(res2.tier, Tier::SemanticDiff);
        assert_eq!(res2.signature, "RUST_INVALID_XML:wrong_namespace");

        // Invalid boolean lexical from Rust
        let res3 = compare_responses(
            &case,
            &xml_resp(
                200,
                "<Parameters xmlns=\"http://hl7.org/fhir\"><parameter><name value=\"x\"/><valueBoolean value=\"yes\"/></parameter></Parameters>",
                "application/fhir+xml",
            ),
            &xml_resp(200, valid_js, "application/fhir+xml"),
            &opts,
        );
        assert_eq!(res3.tier, Tier::SemanticDiff);
        assert_eq!(res3.signature, "RUST_INVALID_XML:invalid_fhir_xml");
    }

    #[test]
    fn test_js_invalid_xml_is_flagged_clearly() {
        let case = sample_case("r4");
        let opts = CompareOptions::strict();

        let valid_rust = "<Parameters xmlns=\"http://hl7.org/fhir\"><parameter><name value=\"a\"/><valueString value=\"b\"/></parameter></Parameters>";
        let broken_js =
            "<Parameters xmlns=\"http://hl7.org/fhir\"><parameter><unclosed></Parameters>";

        let res = compare_responses(
            &case,
            &xml_resp(200, valid_rust, "application/fhir+xml"),
            &xml_resp(200, broken_js, "application/fhir+xml"),
            &opts,
        );
        assert_eq!(res.tier, Tier::SemanticDiff);
        assert_eq!(res.signature, "JS_INVALID_XML:malformed_xml");
        assert!(res.diffs.iter().any(|d| d.kind == "js_invalid_xml"));
    }

    #[test]
    fn test_xml_element_order_bug_detected() {
        let case = sample_case("r4");
        let opts = CompareOptions::strict();

        // Valid XSD order: <url> precedes <status>
        let valid_order = "<ValueSet xmlns=\"http://hl7.org/fhir\"><url value=\"urn:a\"/><status value=\"active\"/></ValueSet>";
        // Out-of-order XSD: <status> precedes <url>
        let bad_order = "<ValueSet xmlns=\"http://hl7.org/fhir\"><status value=\"active\"/><url value=\"urn:a\"/></ValueSet>";

        // Rust out-of-order caught even if JS is valid
        let res_rust_bad = compare_responses(
            &case,
            &xml_resp(200, bad_order, "application/fhir+xml"),
            &xml_resp(200, valid_order, "application/fhir+xml"),
            &opts,
        );
        assert_eq!(res_rust_bad.tier, Tier::SemanticDiff);
        assert!(
            res_rust_bad
                .diffs
                .iter()
                .any(|d| d.kind == "rust_xml_xsd_order")
        );

        // JS out-of-order caught against valid Rust
        let res_js_bad = compare_responses(
            &case,
            &xml_resp(200, valid_order, "application/fhir+xml"),
            &xml_resp(200, bad_order, "application/fhir+xml"),
            &opts,
        );
        assert_eq!(res_js_bad.tier, Tier::SemanticDiff);
        assert!(
            res_js_bad
                .diffs
                .iter()
                .any(|d| d.kind == "xml_element_order")
        );
    }

    #[test]
    fn test_xml_r5_and_r3_releases_supported() {
        let opts = CompareOptions::strict();

        // R5 ConceptMap with `relationship`
        let cm_r5 = "<ConceptMap xmlns=\"http://hl7.org/fhir\"><url value=\"urn:cm:r5\"/><status value=\"active\"/><group><source value=\"urn:a\"/><target value=\"urn:b\"/><element><code value=\"c1\"/><target><code value=\"t1\"/><relationship value=\"equivalent\"/></target></element></group></ConceptMap>";
        let res_r5 = compare_responses(
            &sample_case("r5"),
            &xml_resp(200, cm_r5, "application/fhir+xml"),
            &xml_resp(200, cm_r5, "application/fhir+xml"),
            &opts,
        );
        assert_eq!(res_r5.tier, Tier::ByteExact);

        // R3 ValueSet with `extensible`
        let vs_r3 = "<ValueSet xmlns=\"http://hl7.org/fhir\"><url value=\"urn:vs:r3\"/><status value=\"active\"/><extensible value=\"true\"/></ValueSet>";
        let res_r3 = compare_responses(
            &sample_case("r3"),
            &xml_resp(200, vs_r3, "application/fhir+xml"),
            &xml_resp(200, vs_r3, "application/fhir+xml"),
            &opts,
        );
        assert_eq!(res_r3.tier, Tier::ByteExact);
    }

    #[test]
    fn test_xml_5xx_status_diff_and_order_only_diff() {
        let case = sample_case("r4");
        let opts = CompareOptions::strict();

        let oo_500 = "<OperationOutcome xmlns=\"http://hl7.org/fhir\"><issue><severity value=\"error\"/><code value=\"exception\"/></issue></OperationOutcome>";
        let res_both_500 = compare_responses(
            &case,
            &xml_resp(500, oo_500, "application/fhir+xml"),
            &xml_resp(500, oo_500, "application/fhir+xml"),
            &opts,
        );
        assert_eq!(res_both_500.tier, Tier::Both5xxExact);

        let ok_params = "<Parameters xmlns=\"http://hl7.org/fhir\"/>";
        let res_rust_500 = compare_responses(
            &case,
            &xml_resp(500, oo_500, "application/fhir+xml"),
            &xml_resp(200, ok_params, "application/fhir+xml"),
            &opts,
        );
        assert_eq!(res_rust_500.tier, Tier::RustServerError);

        // Status mismatch (400 vs 200)
        let res_status = compare_responses(
            &case,
            &xml_resp(400, oo_500, "application/fhir+xml"),
            &xml_resp(200, ok_params, "application/fhir+xml"),
            &opts,
        );
        assert_eq!(res_status.tier, Tier::StatusDiff);

        // Reordered expansion.contains array -> ORDER_ONLY_DIFF
        let vs_ab = concat!(
            "<ValueSet xmlns=\"http://hl7.org/fhir\"><status value=\"active\"/><expansion>",
            "<timestamp value=\"2026-12-06T12:00:00Z\"/>",
            "<contains><system value=\"urn:s\"/><code value=\"a\"/></contains>",
            "<contains><system value=\"urn:s\"/><code value=\"b\"/></contains>",
            "</expansion></ValueSet>",
        );
        let vs_ba = concat!(
            "<ValueSet xmlns=\"http://hl7.org/fhir\"><status value=\"active\"/><expansion>",
            "<timestamp value=\"2026-12-06T12:00:00Z\"/>",
            "<contains><system value=\"urn:s\"/><code value=\"b\"/></contains>",
            "<contains><system value=\"urn:s\"/><code value=\"a\"/></contains>",
            "</expansion></ValueSet>",
        );
        let res_order = compare_responses(
            &case,
            &xml_resp(200, vs_ab, "application/fhir+xml"),
            &xml_resp(200, vs_ba, "application/fhir+xml"),
            &opts,
        );
        assert_eq!(res_order.tier, Tier::OrderOnlyDiff);
    }

    #[test]
    fn test_xml_non_semantic_metadata_and_parser_wording() {
        let opts = CompareOptions::strict();

        // 1. R3 XML /metadata?mode=terminology&_format=xml -> NON_SEMANTIC:metadata_server_identity
        let case_r3_xml = FuzzCase::get(
            "stu3-r3-xml-metadata-term-format-0071",
            "stu3_r3_deep",
            "stu3/xml/metadata-terminology-format-xml",
            "r3",
            "/metadata?mode=terminology&_format=xml",
        );
        let r_r3_xml = concat!(
            "<Parameters xmlns=\"http://hl7.org/fhir\"><id value=\"FhirServer\"/>",
            "<parameter><name value=\"url\"/><valueUri value=\"http://127.0.0.1:45235/r3/TerminologyCapabilities/tx\"/></parameter>",
            "<parameter><name value=\"version\"/><valueCode value=\"0.1.0\"/></parameter>",
            "<parameter><name value=\"date\"/><valueDateTime value=\"2026-11-17\"/></parameter>",
            "<parameter><name value=\"system\"/><valueUri value=\"http://hl7.org/fhir/concept-property-type\"/></parameter>",
            "<parameter><name value=\"version\"/><valueCode value=\"6.0.1\"/></parameter>",
            "<parameter><name value=\"version\"/><valueCode value=\"3.0.2\"/></parameter>",
            "</Parameters>"
        );
        let j_r3_xml = concat!(
            "<Parameters xmlns=\"http://hl7.org/fhir\"><id value=\"FhirServer\"/>",
            "<parameter><name value=\"url\"/><valueUri value=\"http://127.0.0.1:38759/r3/TerminologyCapabilities/tx\"/></parameter>",
            "<parameter><name value=\"version\"/><valueCode value=\"1.1.2-snapshot\"/></parameter>",
            "<parameter><name value=\"date\"/><valueDateTime value=\"2026-12-06T19:45:32.525Z\"/></parameter>",
            "<parameter><name value=\"system\"/><valueUri value=\"http://hl7.org/fhir/concept-property-type\"/></parameter>",
            "<parameter><name value=\"version\"/><valueCode value=\"3.0.2\"/></parameter>",
            "<parameter><name value=\"version\"/><valueCode value=\"6.0.1\"/></parameter>",
            "</Parameters>"
        );
        let res_meta = compare_responses(
            &case_r3_xml,
            &xml_resp(200, r_r3_xml, "application/fhir+xml"),
            &xml_resp(200, j_r3_xml, "application/fhir+xml"),
            &opts,
        );
        assert_eq!(res_meta.tier, Tier::KnownNonSemanticVariation);
        assert_eq!(res_meta.signature, "NON_SEMANTIC:metadata_server_identity");

        // 2. XML 400 Invalid XML wording diff -> NON_SEMANTIC:xml_parser_error_wording
        let mut case_bad_xml = FuzzCase::get(
            "stu3-r3-adv-malformed-xml-0167",
            "stu3_r3_deep",
            "stu3/adversarial/malformed-xml",
            "r3",
            "/CodeSystem/$lookup",
        )
        .with_header("Content-Type", "application/fhir+xml")
        .with_header("Accept", "application/fhir+xml");
        case_bad_xml.method = "POST".into();
        case_bad_xml.raw_body = Some(
            "<Parameters xmlns=\"http://hl7.org/fhir\"><parameter><name value=\"code\"/>".into(),
        );
        let r_err_xml = concat!(
            "<OperationOutcome xmlns=\"http://hl7.org/fhir\"><issue>",
            "<severity value=\"error\"/><code value=\"invalid\"/>",
            "<details><coding><system value=\"http://hl7.org/fhir/tools/CodeSystem/tx-issue-type\"/><code value=\"invalid-data\"/></coding>",
            "<text value=\"Invalid XML: Malformed XML: the root node was opened but never closed\"/></details>",
            "<diagnostics value=\"Invalid XML: Malformed XML: the root node was opened but never closed\"/>",
            "</issue></OperationOutcome>"
        );
        let j_err_xml = concat!(
            "<OperationOutcome xmlns=\"http://hl7.org/fhir\"><issue>",
            "<severity value=\"error\"/><code value=\"invalid\"/>",
            "<details><coding><system value=\"http://hl7.org/fhir/tools/CodeSystem/tx-issue-type\"/><code value=\"invalid-data\"/></coding>",
            "<text value=\"Invalid XML: The XML isn't well-formed: unclosed tags (line 1)\"/></details>",
            "<diagnostics value=\"Invalid XML: The XML isn't well-formed: unclosed tags (line 1)\"/>",
            "</issue></OperationOutcome>"
        );
        let res_xml_err = compare_responses(
            &case_bad_xml,
            &xml_resp(400, r_err_xml, "application/fhir+xml"),
            &xml_resp(400, j_err_xml, "application/fhir+xml"),
            &opts,
        );
        assert_eq!(res_xml_err.tier, Tier::KnownNonSemanticVariation);
        assert_eq!(
            res_xml_err.signature,
            "NON_SEMANTIC:xml_parser_error_wording"
        );

        // Negative: header.content-type mismatch MUST stay SemanticDiff (never masked)
        assert_eq!(
            compare_responses(
                &case_bad_xml,
                &xml_resp(400, r_err_xml, "application/fhir+xml"),
                &xml_resp(400, j_err_xml, "application/xml"),
                &opts,
            )
            .tier,
            Tier::SemanticDiff
        );
    }

    #[test]
    fn test_rust_xml_lossless_roundtrip_positive_and_negative() {
        // Positive: 200 ValueSet + 400 OperationOutcome round-trip losslessly across R3, R4, R5
        for rel in [Release::R3, Release::R4, Release::R5] {
            let vs_xml = concat!(
                "<ValueSet xmlns=\"http://hl7.org/fhir\">",
                "<text><status value=\"generated\"/><div xmlns=\"http://www.w3.org/1999/xhtml\"><p>Hi &amp; ok</p></div></text>",
                "<url value=\"http://example.org/vs\"/>",
                "<status value=\"active\"/>",
                "<expansion><timestamp value=\"2026-12-06T12:00:00Z\"/><total value=\"1\"/>",
                "<contains><system value=\"http://hl7.org/fhir/administrative-gender\"/><code value=\"male\"/><display value=\"Male\"><extension url=\"http://example.org/ext\"><valueString value=\"note\"/></extension></display></contains>",
                "</expansion></ValueSet>"
            );
            let parsed = parse_fhir_xml(vs_xml, rel).expect("valid FHIR XML");
            assert!(
                verify_rust_xml_roundtrip(&parsed, rel).is_ok(),
                "ValueSet XML must round-trip losslessly on {rel:?}"
            );

            let oo_xml = concat!(
                "<OperationOutcome xmlns=\"http://hl7.org/fhir\"><issue>",
                "<severity value=\"error\"/><code value=\"invalid\"/>",
                "<details><text value=\"Bad input &lt;x&gt;\"/></details>",
                "</issue></OperationOutcome>"
            );
            let parsed_oo = parse_fhir_xml(oo_xml, rel).expect("valid OperationOutcome XML");
            assert!(
                verify_rust_xml_roundtrip(&parsed_oo, rel).is_ok(),
                "OperationOutcome XML must round-trip losslessly on {rel:?}"
            );
        }

        // Negative 1: semantic drift between initial JSON and round-tripped JSON is flagged
        let orig = json!({
            "resourceType": "Parameters",
            "parameter": [{"name": "result", "valueBoolean": true}]
        });
        let drifted = json!({
            "resourceType": "Parameters",
            "parameter": [{"name": "result", "valueBoolean": false}]
        });
        let err_drift = verify_rust_xml_roundtrip_with(
            &orig,
            Release::R4,
            |_v, _r| Ok::<String, &str>("<Parameters xmlns=\"http://hl7.org/fhir\"/>".into()),
            |_x, _r| Ok::<Value, &str>(drifted.clone()),
        )
        .expect_err("drifted round-trip must fail");
        assert_eq!(err_drift.0.code, "roundtrip_drift");
        assert!(!err_drift.1.is_empty());

        // Negative 2: to_xml failure is flagged as roundtrip_to_xml
        let err_to = verify_rust_xml_roundtrip_with(
            &orig,
            Release::R4,
            |_v, _r| Err::<String, &str>("cannot serialize"),
            |_x, _r| Ok::<Value, &str>(orig.clone()),
        )
        .expect_err("to_xml failure must fail");
        assert_eq!(err_to.0.code, "roundtrip_to_xml");

        // Negative 3: second from_xml failure is flagged as roundtrip_from_xml
        let err_from = verify_rust_xml_roundtrip_with(
            &orig,
            Release::R4,
            |_v, _r| Ok::<String, &str>("<broken".into()),
            |_x, _r| Err::<Value, &str>("cannot re-parse"),
        )
        .expect_err("from_xml failure must fail");
        assert_eq!(err_from.0.code, "roundtrip_from_xml");
    }
}
