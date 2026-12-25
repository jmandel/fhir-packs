//! Pure FHIR normalization, semantic comparison, redaction, and snippet helpers for the shadow proxy.
//!
//! Normalization rules intentionally match `tools/gate/replay_cmp.py`.

use regex::Regex;
use serde::Serialize;
use serde_json::{Map, Value};
use std::collections::BTreeMap;
use std::sync::OnceLock;

/// Diff classification emitted in Prometheus labels and NDJSON logs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum DiffKind {
    Status,
    Body,
    ShadowError,
}

impl DiffKind {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Status => "status",
            Self::Body => "body",
            Self::ShadowError => "shadow-error",
        }
    }
}

// ---------------------------------------------------------------------------
// FHIR Normalization & Semantic Comparison (matching `tools/gate/replay_cmp.py`)
// ---------------------------------------------------------------------------

/// Volatile FHIR object keys stripped before semantic comparison.
const VOLATILE_KEYS: &[&str] = &[
    "timestamp",
    "id",
    "identifier",
    "meta",
    "date",
    "lastUpdated",
    "text",
    "diagnostics",
];

/// Outcome of comparing primary and shadow responses.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ComparisonOutcome {
    Equal,
    Diff { kind: DiffKind, summary: String },
}

/// Compares primary and shadow HTTP responses after FHIR volatile normalization.
pub fn compare_responses(
    primary_status: u16,
    primary_body: &[u8],
    shadow_status: u16,
    shadow_body: &[u8],
) -> ComparisonOutcome {
    let body_diff = compare_bodies(primary_body, shadow_body);

    if primary_status != shadow_status {
        let summary = match body_diff {
            Some(detail) => {
                format!("status differs: primary={primary_status} shadow={shadow_status}; {detail}")
            }
            None => format!("status differs: primary={primary_status} shadow={shadow_status}"),
        };
        return ComparisonOutcome::Diff {
            kind: DiffKind::Status,
            summary,
        };
    }

    match body_diff {
        None => ComparisonOutcome::Equal,
        Some(summary) => ComparisonOutcome::Diff {
            kind: DiffKind::Body,
            summary,
        },
    }
}

fn parse_shadow_json(bytes: &[u8]) -> Option<Value> {
    if crate::json_deep::too_deep(bytes).is_some() {
        return None;
    }
    crate::json_deep::from_slice::<Value>(bytes).ok()
}

fn compare_bodies(primary: &[u8], shadow: &[u8]) -> Option<String> {
    if primary.is_empty() && shadow.is_empty() {
        return None;
    }

    match (parse_shadow_json(primary), parse_shadow_json(shadow)) {
        (Some(pj), Some(sj)) => {
            let pn = normalize_json(&pj);
            let sn = normalize_json(&sj);
            if pn == sn {
                None
            } else {
                let path = first_json_diff_path(&pn, &sn).unwrap_or_else(|| "$".to_owned());
                Some(format!("normalized JSON body differs at {path}"))
            }
        }
        (Some(_), None) => Some("primary returned valid JSON while shadow did not".to_owned()),
        (None, Some(_)) => Some("shadow returned valid JSON while primary did not".to_owned()),
        (None, None) => match (std::str::from_utf8(primary), std::str::from_utf8(shadow)) {
            (Ok(pt), Ok(st)) => compare_text_or_xml(pt, st),
            _ => {
                if primary == shadow {
                    None
                } else {
                    Some(format!(
                        "binary body differs (primary={}B shadow={}B)",
                        primary.len(),
                        shadow.len()
                    ))
                }
            }
        },
    }
}

fn looks_like_xml(s: &str) -> bool {
    s.trim_start().starts_with('<')
}

fn compare_text_or_xml(primary: &str, shadow: &str) -> Option<String> {
    if looks_like_xml(primary)
        && looks_like_xml(shadow)
        && let (Ok(pd), Ok(sd)) = (
            roxmltree::Document::parse(primary),
            roxmltree::Document::parse(shadow),
        )
    {
        let pn = normalize_xml_element(pd.root_element());
        let sn = normalize_xml_element(sd.root_element());
        if pn == sn {
            return None;
        }
        let path = first_xml_diff_path(&pn, &sn).unwrap_or_else(|| "/".to_owned());
        return Some(format!("normalized XML body differs at {path}"));
    }
    if normalize_string(primary) == normalize_string(shadow) {
        None
    } else {
        Some("normalized text body differs".to_owned())
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct NormalizedXmlNode {
    tag: String,
    attrs: BTreeMap<String, String>,
    text: String,
    children: Vec<NormalizedXmlNode>,
}

fn normalize_xml_element(node: roxmltree::Node<'_, '_>) -> NormalizedXmlNode {
    let tag = node.tag_name().name().to_owned();
    let mut attrs = BTreeMap::new();
    for attr in node.attributes() {
        attrs.insert(attr.name().to_owned(), normalize_string(attr.value()));
    }

    let mut text = String::new();
    for child in node.children() {
        if child.is_text()
            && let Some(t) = child.text()
        {
            let trimmed = t.trim();
            if !trimmed.is_empty() {
                if !text.is_empty() {
                    text.push(' ');
                }
                text.push_str(&normalize_string(trimmed));
            }
        }
    }

    let is_parameters = tag == "Parameters";
    let mut children = Vec::new();
    let mut params_by_name: BTreeMap<String, Vec<NormalizedXmlNode>> = BTreeMap::new();

    for child in node.children().filter(|c| c.is_element()) {
        let child_name = child.tag_name().name();
        if VOLATILE_KEYS.contains(&child_name) {
            continue;
        }
        if is_parameters && child_name == "parameter" {
            let param_name = xml_parameter_name(child).unwrap_or_default();
            if param_name == "diagnostics" {
                continue;
            }
            params_by_name
                .entry(param_name)
                .or_default()
                .push(normalize_xml_element(child));
        } else {
            children.push(normalize_xml_element(child));
        }
    }

    if is_parameters {
        for (_, group) in params_by_name {
            children.extend(group);
        }
    }

    NormalizedXmlNode {
        tag,
        attrs,
        text,
        children,
    }
}

fn xml_parameter_name(param_elem: roxmltree::Node<'_, '_>) -> Option<String> {
    param_elem
        .children()
        .find(|c| c.is_element() && c.tag_name().name() == "name")
        .and_then(|n| n.attribute("value"))
        .map(str::to_owned)
}

fn first_xml_diff_path(a: &NormalizedXmlNode, b: &NormalizedXmlNode) -> Option<String> {
    fn walk(a: &NormalizedXmlNode, b: &NormalizedXmlNode, path: &str) -> Option<String> {
        if a == b {
            return None;
        }
        if a.tag != b.tag {
            return Some(format!("{path}/{}", a.tag));
        }
        let here = format!("{path}/{}", a.tag);
        if a.attrs != b.attrs {
            for (k, va) in &a.attrs {
                if b.attrs.get(k) != Some(va) {
                    return Some(format!("{here}/@{k}"));
                }
            }
            for k in b.attrs.keys() {
                if !a.attrs.contains_key(k) {
                    return Some(format!("{here}/@{k}"));
                }
            }
        }
        if a.text != b.text {
            return Some(format!("{here}/text()"));
        }
        let min_len = a.children.len().min(b.children.len());
        for i in 0..min_len {
            if let Some(found) = walk(&a.children[i], &b.children[i], &format!("{here}[{i}]")) {
                return Some(found);
            }
        }
        Some(format!("{here}[{min_len}]"))
    }
    walk(a, b, "")
}

/// Normalizes a FHIR JSON value according to the `replay_cmp.py` discipline:
/// - Drops volatile keys (`timestamp`, `id`, `identifier`, `meta`, `date`, `lastUpdated`, `text`, `diagnostics`).
/// - Scrubs UUIDs, local host:port strings, and `in N microseconds` timings in all string values.
/// - For `Parameters` resources, drops `name == "diagnostics"` entries and orders parameters by
///   `name` while preserving the relative order of repeated names.
/// - Sorts object keys canonically for deterministic equality and rendering.
pub fn normalize_json(value: &Value) -> Value {
    match value {
        Value::Null | Value::Bool(_) | Value::Number(_) => value.clone(),
        Value::String(s) => Value::String(normalize_string(s)),
        Value::Array(arr) => Value::Array(arr.iter().map(normalize_json).collect()),
        Value::Object(map) => {
            let is_parameters = map
                .get("resourceType")
                .and_then(Value::as_str)
                .is_some_and(|rt| rt == "Parameters");

            let mut sorted = BTreeMap::new();
            for (k, v) in map {
                if VOLATILE_KEYS.contains(&k.as_str()) {
                    continue;
                }
                let normalized_val = if is_parameters && k == "parameter" {
                    if let Some(params) = v.as_array() {
                        normalize_parameters_array(params)
                    } else {
                        normalize_json(v)
                    }
                } else {
                    normalize_json(v)
                };
                sorted.insert(k.clone(), normalized_val);
            }

            let mut out = Map::with_capacity(sorted.len());
            for (k, v) in sorted {
                out.insert(k, v);
            }
            Value::Object(out)
        }
    }
}

/// Normalizes a FHIR `Parameters.parameter` array:
/// drops `name == "diagnostics"` entries, groups remaining entries by `name` (in lexicographical
/// key order), and preserves the original order of repeated entries with the same `name`.
fn normalize_parameters_array(params: &[Value]) -> Value {
    let mut by_name: BTreeMap<String, Vec<Value>> = BTreeMap::new();
    for entry in params {
        let name = entry
            .get("name")
            .and_then(Value::as_str)
            .unwrap_or_default();
        if name == "diagnostics" {
            continue;
        }
        by_name
            .entry(name.to_owned())
            .or_default()
            .push(normalize_json(entry));
    }

    let mut flattened = Vec::with_capacity(params.len());
    for (_, group) in by_name {
        flattened.extend(group);
    }
    Value::Array(flattened)
}

/// Normalizes volatile tokens inside string values (UUIDs, local loopback ports, timing strings).
pub fn normalize_string(input: &str) -> String {
    let bytes = input.as_bytes();
    let maybe_uuid = bytes.len() >= 36 && bytes.iter().filter(|&&b| b == b'-').take(4).count() == 4;
    let maybe_local_port = bytes.len() >= 7
        && bytes
            .windows(2)
            .any(|w| w[0] == b':' && w[1].is_ascii_digit());
    let maybe_micros = bytes.len() >= 17 && input.contains("microseconds");
    if !maybe_uuid && !maybe_local_port && !maybe_micros {
        return input.to_owned();
    }

    static UUID_RE: OnceLock<Regex> = OnceLock::new();
    static LOCAL_PORT_RE: OnceLock<Regex> = OnceLock::new();
    static MICROS_RE: OnceLock<Regex> = OnceLock::new();

    let mut cur = std::borrow::Cow::Borrowed(input);
    if maybe_uuid {
        let uuid_re = UUID_RE.get_or_init(|| {
            Regex::new(r"(?i)[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}")
                .expect("valid uuid regex")
        });
        if let std::borrow::Cow::Owned(next) = uuid_re.replace_all(&cur, "<uuid>") {
            cur = std::borrow::Cow::Owned(next);
        }
    }
    if maybe_local_port {
        let local_port_re = LOCAL_PORT_RE.get_or_init(|| {
            Regex::new(r"(?i)(?:127\.0\.0\.1|localhost|\[::1\]):\d+")
                .expect("valid host:port regex")
        });
        if let std::borrow::Cow::Owned(next) = local_port_re.replace_all(&cur, "HOST") {
            cur = std::borrow::Cow::Owned(next);
        }
    }
    if maybe_micros {
        let micros_re = MICROS_RE
            .get_or_init(|| Regex::new(r"in \d+ microseconds").expect("valid micros regex"));
        if let std::borrow::Cow::Owned(next) = micros_re.replace_all(&cur, "in N microseconds") {
            cur = std::borrow::Cow::Owned(next);
        }
    }
    cur.into_owned()
}

/// Finds the first JSONPath-style location where two normalized JSON values differ.
fn first_json_diff_path(a: &Value, b: &Value) -> Option<String> {
    fn walk(a: &Value, b: &Value, path: &str) -> Option<String> {
        if a == b {
            return None;
        }
        match (a, b) {
            (Value::Object(ma), Value::Object(mb)) => {
                for (k, va) in ma {
                    let child = format!("{path}.{k}");
                    match mb.get(k) {
                        None => return Some(child),
                        Some(vb) => {
                            if let Some(found) = walk(va, vb, &child) {
                                return Some(found);
                            }
                        }
                    }
                }
                for k in mb.keys() {
                    if !ma.contains_key(k) {
                        return Some(format!("{path}.{k}"));
                    }
                }
                Some(path.to_owned())
            }
            (Value::Array(aa), Value::Array(ab)) => {
                let min_len = aa.len().min(ab.len());
                for i in 0..min_len {
                    let child = format!("{path}[{i}]");
                    if let Some(found) = walk(&aa[i], &ab[i], &child) {
                        return Some(found);
                    }
                }
                Some(format!("{path}[{min_len}]"))
            }
            _ => Some(path.to_owned()),
        }
    }
    walk(a, b, "$")
}

// ---------------------------------------------------------------------------
// Redaction & Bounded Snippets for NDJSON Diff Logs
// ---------------------------------------------------------------------------

pub(super) fn snippet_from_bytes(bytes: &[u8], max_bytes: usize) -> String {
    if bytes.is_empty() || max_bytes == 0 {
        return String::new();
    }
    // Only decode a bounded prefix to avoid allocating multi-megabyte strings for huge bodies.
    let scan_limit = max_bytes.saturating_mul(4).min(bytes.len());
    let text = String::from_utf8_lossy(&bytes[..scan_limit]);
    redact_and_bound(&text, max_bytes)
}

/// Redacts sensitive credential patterns and truncates cleanly to at most `max_bytes` UTF-8 bytes.
pub fn redact_and_bound(text: &str, max_bytes: usize) -> String {
    if max_bytes == 0 {
        return String::new();
    }
    let redacted = redact_text(text);
    truncate_utf8(&redacted, max_bytes)
}

pub(super) fn redact_text(input: &str) -> String {
    static AUTH_SCHEME_RE: OnceLock<Regex> = OnceLock::new();
    static SENSITIVE_JSON_FIELD_RE: OnceLock<Regex> = OnceLock::new();

    let auth_re = AUTH_SCHEME_RE.get_or_init(|| {
        Regex::new(r"(?i)\b(Bearer|Basic)\s+[A-Za-z0-9\-._~+/]+=*").expect("valid auth regex")
    });
    let json_secret_re = SENSITIVE_JSON_FIELD_RE.get_or_init(|| {
        Regex::new(
            r#"(?i)("(?:authorization|password|secret|token|api_key|apikey|access_token|refresh_token|cookie|set-cookie)"\s*:\s*")([^"\\]*(?:\\.[^"\\]*)*)(")"#,
        )
        .expect("valid secret json regex")
    });

    let step1 = auth_re.replace_all(input, "$1 [REDACTED]");
    json_secret_re
        .replace_all(&step1, "${1}[REDACTED]${3}")
        .into_owned()
}

pub(super) fn redact_query(query: &str) -> String {
    query
        .split('&')
        .map(|pair| {
            if let Some((k, _v)) = pair.split_once('=') {
                let lower = k.to_ascii_lowercase();
                if matches!(
                    lower.as_str(),
                    "api_key"
                        | "apikey"
                        | "token"
                        | "access_token"
                        | "refresh_token"
                        | "secret"
                        | "password"
                        | "auth"
                        | "authorization"
                ) {
                    return format!("{k}=[REDACTED]");
                }
            }
            pair.to_owned()
        })
        .collect::<Vec<_>>()
        .join("&")
}

fn truncate_utf8(s: &str, max_bytes: usize) -> String {
    if s.len() <= max_bytes {
        return s.to_owned();
    }
    const SUFFIX: &str = "...[truncated]";
    if max_bytes <= SUFFIX.len() {
        let mut end = max_bytes;
        while end > 0 && !s.is_char_boundary(end) {
            end -= 1;
        }
        return s[..end].to_owned();
    }
    let mut end = max_bytes - SUFFIX.len();
    while end > 0 && !s.is_char_boundary(end) {
        end -= 1;
    }
    let mut out = String::with_capacity(end + SUFFIX.len());
    out.push_str(&s[..end]);
    out.push_str(SUFFIX);
    out
}
