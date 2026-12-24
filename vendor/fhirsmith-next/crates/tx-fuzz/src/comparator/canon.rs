//! JSON canonicalization, dynamic-field masking, list sorting, and strict type-aware equality.

use std::collections::HashSet;
use std::fmt;
use std::sync::OnceLock;

use regex::Regex;
use serde::de::{DeserializeSeed, Deserializer, MapAccess, SeqAccess, Visitor};
use serde_json::{Map, Value};

pub(super) const EXP_PROP_EXT_URL: &str =
    "http://hl7.org/fhir/5.0/StructureDefinition/extension-ValueSet.expansion.property";
pub(super) const CONTAINS_PROP_EXT_URL: &str =
    "http://hl7.org/fhir/5.0/StructureDefinition/extension-ValueSet.expansion.contains.property";

fn uuid_urn_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(
            r"^urn:uuid:[0-9a-fA-F]{8}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{12}$",
        )
        .expect("valid UUID_URN_RE")
    })
}

fn uuid_bare_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"^[0-9a-fA-F]{8}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{12}$")
            .expect("valid UUID_BARE_RE")
    })
}

fn iso_ts_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"^\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2}(\.\d+)?(Z|[+-]\d{2}:\d{2})$")
            .expect("valid ISO_TS_RE")
    })
}

fn host_port_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"http://127\.0\.0\.1:\d+/").expect("valid HOST_PORT_RE"))
}

pub(super) fn host_port_any_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"http://127\.0\.0\.1:\d+(/|$)").expect("valid HOST_PORT_ANY_RE"))
}

fn invalid_json_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"^Invalid JSON: .+$").expect("valid INVALID_JSON_RE"))
}

fn raw_uuid_urn_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(
            r#""identifier"\s*:\s*"urn:uuid:[0-9a-fA-F]{8}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{12}""#,
        )
        .expect("valid RAW_UUID_URN_RE")
    })
}

fn raw_ts_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(
            r#""timestamp"\s*:\s*"\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2}(?:\.\d+)?(?:Z|[+-]\d{2}:\d{2})""#,
        )
        .expect("valid RAW_TS_RE")
    })
}

fn raw_last_updated_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(
            r#""lastUpdated"\s*:\s*"\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2}(?:\.\d+)?(?:Z|[+-]\d{2}:\d{2})""#,
        )
        .expect("valid RAW_LAST_UPDATED_RE")
    })
}

fn raw_uuid_id_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(
            r#""id"\s*:\s*"[0-9a-fA-F]{8}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{12}""#,
        )
        .expect("valid RAW_UUID_ID_RE")
    })
}

/// Detect duplicate object keys anywhere in a JSON document, returning their exact JSONPath
/// strings (e.g. `$.status`, `$.expansion.contains[0].display`).
///
/// Uses a custom streaming `serde::de::Visitor` + `DeserializeSeed` over `serde_json` so
/// duplicate keys are detected even though standard `Value` deserialization is last-key-wins.
/// Returns an empty `Vec` if `raw` is empty or not valid JSON.
pub fn detect_duplicate_json_keys(raw: &str) -> Vec<String> {
    if raw.trim().is_empty() {
        return Vec::new();
    }

    struct DupKeySeed<'a> {
        path: String,
        dups: &'a mut Vec<String>,
    }

    struct DupKeyVisitor<'a> {
        path: String,
        dups: &'a mut Vec<String>,
    }

    impl<'de> DeserializeSeed<'de> for DupKeySeed<'_> {
        type Value = ();

        fn deserialize<D>(self, deserializer: D) -> Result<Self::Value, D::Error>
        where
            D: Deserializer<'de>,
        {
            deserializer.deserialize_any(DupKeyVisitor {
                path: self.path,
                dups: self.dups,
            })
        }
    }

    impl<'de> Visitor<'de> for DupKeyVisitor<'_> {
        type Value = ();

        fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
            formatter.write_str("any valid JSON value")
        }

        fn visit_bool<E>(self, _v: bool) -> Result<(), E> {
            Ok(())
        }

        fn visit_i64<E>(self, _v: i64) -> Result<(), E> {
            Ok(())
        }

        fn visit_u64<E>(self, _v: u64) -> Result<(), E> {
            Ok(())
        }

        fn visit_i128<E>(self, _v: i128) -> Result<(), E> {
            Ok(())
        }

        fn visit_u128<E>(self, _v: u128) -> Result<(), E> {
            Ok(())
        }

        fn visit_f64<E>(self, _v: f64) -> Result<(), E> {
            Ok(())
        }

        fn visit_str<E>(self, _v: &str) -> Result<(), E> {
            Ok(())
        }

        fn visit_string<E>(self, _v: String) -> Result<(), E> {
            Ok(())
        }

        fn visit_bytes<E>(self, _v: &[u8]) -> Result<(), E> {
            Ok(())
        }

        fn visit_none<E>(self) -> Result<(), E> {
            Ok(())
        }

        fn visit_unit<E>(self) -> Result<(), E> {
            Ok(())
        }

        fn visit_seq<A>(self, mut seq: A) -> Result<(), A::Error>
        where
            A: SeqAccess<'de>,
        {
            let mut idx = 0usize;
            while seq
                .next_element_seed(DupKeySeed {
                    path: format!("{}[{}]", self.path, idx),
                    dups: self.dups,
                })?
                .is_some()
            {
                idx += 1;
            }
            Ok(())
        }

        fn visit_map<A>(self, mut map: A) -> Result<(), A::Error>
        where
            A: MapAccess<'de>,
        {
            let mut seen = HashSet::<String>::new();
            while let Some(key) = map.next_key::<String>()? {
                let child_path = format!("{}.{}", self.path, key);
                if !seen.insert(key) {
                    self.dups.push(child_path.clone());
                }
                map.next_value_seed(DupKeySeed {
                    path: child_path,
                    dups: self.dups,
                })?;
            }
            Ok(())
        }
    }

    let mut dups = Vec::new();
    let mut de = serde_json::Deserializer::from_str(raw);
    de.disable_recursion_limit();
    let seed = DupKeySeed {
        path: "$".to_string(),
        dups: &mut dups,
    };
    if seed.deserialize(&mut de).is_err() || de.end().is_err() {
        return Vec::new();
    }
    dups
}

pub(super) fn json_type_tag(v: &Value) -> &'static str {
    match v {
        Value::Null => "null",
        Value::Bool(_) => "bool",
        Value::Number(n) => {
            if n.is_f64() {
                "float"
            } else {
                "int"
            }
        }
        Value::String(_) => "string",
        Value::Array(_) => "array",
        Value::Object(_) => "object",
    }
}

/// Strict JSON-type-aware deep equality.
///
/// Explicitly distinguishes `bool` vs `int` vs `float` (so `1 != true`, `0 != false`,
/// and `1 != 1.0`), compares arrays in exact order, and compares objects by key/value
/// membership independent of key ordering.
pub fn strict_json_equal(a: &Value, b: &Value) -> bool {
    match (a, b) {
        (Value::Null, Value::Null) => true,
        (Value::Bool(x), Value::Bool(y)) => x == y,
        (Value::Number(x), Value::Number(y)) => match (x.is_f64(), y.is_f64()) {
            (true, true) => x.as_f64() == y.as_f64(),
            (false, false) => {
                if let (Some(xi), Some(yi)) = (x.as_i64(), y.as_i64()) {
                    xi == yi
                } else if let (Some(xu), Some(yu)) = (x.as_u64(), y.as_u64()) {
                    xu == yu
                } else {
                    false
                }
            }
            _ => false,
        },
        (Value::String(x), Value::String(y)) => x == y,
        (Value::Array(x), Value::Array(y)) => {
            x.len() == y.len()
                && x.iter()
                    .zip(y.iter())
                    .all(|(xi, yi)| strict_json_equal(xi, yi))
        }
        (Value::Object(x), Value::Object(y)) => {
            x.len() == y.len()
                && x.iter()
                    .all(|(k, xv)| y.get(k).is_some_and(|yv| strict_json_equal(xv, yv)))
        }
        _ => false,
    }
}

/// Equality helper used ONLY inside `strip_extra_rust_props` to match existing property
/// entries across int/float numeric forms (e.g. `weight: 1.0` vs `1`) while NEVER
/// conflating `bool` with `int`.
fn prop_item_equal(a: &Value, b: &Value) -> bool {
    match (a, b) {
        (Value::Null, Value::Null) => true,
        (Value::Bool(x), Value::Bool(y)) => x == y,
        (Value::Number(x), Value::Number(y)) => {
            if !x.is_f64() && !y.is_f64() {
                if let (Some(xi), Some(yi)) = (x.as_i64(), y.as_i64()) {
                    return xi == yi;
                }
                if let (Some(xu), Some(yu)) = (x.as_u64(), y.as_u64()) {
                    return xu == yu;
                }
            }
            x.as_f64() == y.as_f64()
        }
        (Value::String(x), Value::String(y)) => x == y,
        (Value::Array(x), Value::Array(y)) => {
            x.len() == y.len()
                && x.iter()
                    .zip(y.iter())
                    .all(|(xi, yi)| prop_item_equal(xi, yi))
        }
        (Value::Object(x), Value::Object(y)) => {
            x.len() == y.len()
                && x.iter()
                    .all(|(k, xv)| y.get(k).is_some_and(|yv| prop_item_equal(xv, yv)))
        }
        _ => false,
    }
}

fn is_implicit_valueset_url(url: &str) -> bool {
    url.contains("?fhir_vs")
        || url.starts_with("http://loinc.org/vs")
        || url.starts_with("https://fhir-terminology.ohdsi.org/ValueSet/")
}

/// Apply ONLY narrow, path-scoped, regex-validated dynamic-value masking (UUIDs,
/// dynamic timestamps, loopback `host:port`, and runtime-specific `Invalid JSON:` wording).
///
/// Static `ValueSet.date` and `CodeableConcept.text` are intentionally NEVER masked.
pub fn canonicalize_value(val: &Value) -> Value {
    let root_type = val
        .as_object()
        .and_then(|m| m.get("resourceType"))
        .and_then(Value::as_str);
    let mut path = Vec::new();
    mask_dynamic_inner(val, &mut path, root_type)
}

fn mask_dynamic_inner<'a>(
    val: &'a Value,
    path: &mut Vec<&'a str>,
    root_type: Option<&'a str>,
) -> Value {
    match val {
        Value::Object(map) => {
            let mut out = Map::with_capacity(map.len());
            for (k, v) in map {
                if let Value::String(s) = v {
                    if k == "identifier"
                        && path.last() == Some(&"expansion")
                        && uuid_urn_re().is_match(s)
                    {
                        out.insert(k.clone(), Value::String("<UUID_URN>".to_string()));
                        continue;
                    }
                    if k == "timestamp"
                        && (path.last() == Some(&"expansion")
                            || (path.is_empty() && root_type == Some("Bundle")))
                        && iso_ts_re().is_match(s)
                    {
                        out.insert(k.clone(), Value::String("<TIMESTAMP>".to_string()));
                        continue;
                    }
                    if k == "lastUpdated" && path.last() == Some(&"meta") && iso_ts_re().is_match(s)
                    {
                        out.insert(k.clone(), Value::String("<TIMESTAMP>".to_string()));
                        continue;
                    }
                    if k == "id"
                        && path.is_empty()
                        && root_type == Some("Bundle")
                        && uuid_bare_re().is_match(s)
                    {
                        out.insert(k.clone(), Value::String("<UUID>".to_string()));
                        continue;
                    }
                    if k == "date"
                        && path.is_empty()
                        && iso_ts_re().is_match(s)
                        && (matches!(
                            root_type,
                            Some("CapabilityStatement" | "TerminologyCapabilities" | "ConceptMap")
                        ) || (root_type == Some("ValueSet")
                            && map
                                .get("url")
                                .and_then(Value::as_str)
                                .is_some_and(is_implicit_valueset_url)))
                    {
                        out.insert(k.clone(), Value::String("<TIMESTAMP>".to_string()));
                        continue;
                    }
                    if host_port_re().is_match(s) {
                        let replaced = host_port_re().replace_all(s, "http://HOST/").into_owned();
                        out.insert(k.clone(), Value::String(replaced));
                        continue;
                    }
                    if (k == "text" || k == "diagnostics") && invalid_json_re().is_match(s) {
                        out.insert(
                            k.clone(),
                            Value::String("Invalid JSON: <SYNTAX_ERROR>".to_string()),
                        );
                        continue;
                    }
                    out.insert(k.clone(), Value::String(s.clone()));
                } else {
                    path.push(k.as_str());
                    let masked = mask_dynamic_inner(v, path, root_type);
                    path.pop();
                    out.insert(k.clone(), masked);
                }
            }
            Value::Object(out)
        }
        Value::Array(arr) => {
            let mut out = Vec::with_capacity(arr.len());
            path.push("[]");
            for item in arr {
                out.push(mask_dynamic_inner(item, path, root_type));
            }
            path.pop();
            Value::Array(out)
        }
        _ => val.clone(),
    }
}

/// Apply narrow regex masking on raw response text for byte-level equality check.
pub fn mask_raw_text(raw: &str) -> String {
    let s = raw_uuid_urn_re().replace_all(raw, r#""identifier":"<UUID_URN>""#);
    let s = raw_ts_re().replace_all(&s, r#""timestamp":"<TIMESTAMP>""#);
    let s = raw_last_updated_re().replace_all(&s, r#""lastUpdated":"<TIMESTAMP>""#);
    let s = raw_uuid_id_re().replace_all(&s, r#""id":"<UUID>""#);
    host_port_re().replace_all(&s, "http://HOST/").into_owned()
}

/// Produce a deterministic, object-key-sorted canonical JSON string for multiset/list sorting.
pub(super) fn canonical_sort_key(val: &Value) -> String {
    fn write_canonical(val: &Value, buf: &mut String) {
        match val {
            Value::Null => buf.push_str("null"),
            Value::Bool(b) => buf.push_str(if *b { "true" } else { "false" }),
            Value::Number(n) => buf.push_str(&n.to_string()),
            Value::String(s) => {
                buf.push_str(&serde_json::to_string(s).expect("string serialization"));
            }
            Value::Array(arr) => {
                buf.push('[');
                for (i, item) in arr.iter().enumerate() {
                    if i > 0 {
                        buf.push(',');
                    }
                    write_canonical(item, buf);
                }
                buf.push(']');
            }
            Value::Object(map) => {
                buf.push('{');
                let mut keys: Vec<&str> = map.keys().map(String::as_str).collect();
                keys.sort_unstable();
                for (i, k) in keys.into_iter().enumerate() {
                    if i > 0 {
                        buf.push(',');
                    }
                    buf.push_str(&serde_json::to_string(k).expect("key serialization"));
                    buf.push(':');
                    write_canonical(&map[k], buf);
                }
                buf.push('}');
            }
        }
    }

    let mut buf = String::new();
    write_canonical(val, &mut buf);
    buf
}

/// Strip ONLY human-readable message/diagnostics text (scoped strictly so semantic
/// `CodeableConcept.text` and non-OperationOutcome `text.div` are NEVER stripped):
///   - `Parameters` `message` / `diagnostics` string parameters
///   - `diagnostics` string fields
///   - `issue[].details.text` (in top-level or nested `OperationOutcome`)
///   - `OperationOutcome.text.div`
pub fn strip_text_fields(val: &Value) -> Value {
    let mut path = Vec::new();
    strip_text_fields_inner(val, &mut path, None)
}

fn strip_text_fields_inner<'a>(
    val: &'a Value,
    path: &mut Vec<&'a str>,
    current_rt: Option<&'a str>,
) -> Value {
    match val {
        Value::Object(map) => {
            let rt = map
                .get("resourceType")
                .and_then(Value::as_str)
                .or(current_rt);

            // Parameters entry: {"name": "message"|"diagnostics", "valueString": "..."}
            if map.len() == 2
                && map.contains_key("valueString")
                && let Some(name) = map.get("name").and_then(Value::as_str)
                && (name == "message" || name == "diagnostics")
            {
                let mut out = Map::with_capacity(2);
                out.insert("name".to_string(), Value::String(name.to_string()));
                out.insert(
                    "valueString".to_string(),
                    Value::String("<TEXT>".to_string()),
                );
                return Value::Object(out);
            }

            let in_issue_details =
                path.len() >= 3 && path[path.len() - 3..] == ["issue", "[]", "details"];
            let in_oo_text = rt == Some("OperationOutcome") && path.last() == Some(&"text");

            let mut out = Map::with_capacity(map.len());
            for (k, v) in map {
                if let Value::String(s) = v {
                    if k == "diagnostics"
                        || (k == "text" && in_issue_details)
                        || (k == "div" && in_oo_text)
                    {
                        out.insert(k.clone(), Value::String("<TEXT>".to_string()));
                    } else {
                        out.insert(k.clone(), Value::String(s.clone()));
                    }
                } else {
                    path.push(k.as_str());
                    let stripped = strip_text_fields_inner(v, path, rt);
                    path.pop();
                    out.insert(k.clone(), stripped);
                }
            }
            Value::Object(out)
        }
        Value::Array(arr) => {
            let mut out = Vec::with_capacity(arr.len());
            path.push("[]");
            for item in arr {
                out.push(strip_text_fields_inner(item, path, current_rt));
            }
            path.pop();
            Value::Array(out)
        }
        _ => val.clone(),
    }
}

/// Return true if two masked JSON values differ ONLY in scoped diagnostic/message text
/// (never masking `CodeableConcept.text` or other semantic fields).
pub fn is_text_only_diff(rust_masked: &Value, js_masked: &Value) -> bool {
    !strict_json_equal(rust_masked, js_masked)
        && strict_json_equal(
            &strip_text_fields(rust_masked),
            &strip_text_fields(js_masked),
        )
}

pub(super) fn sort_all_lists(val: &Value, sort_sensitive: bool) -> Value {
    let mut path = Vec::new();
    sort_all_lists_inner(val, &mut path, None, sort_sensitive)
}

fn sort_all_lists_inner<'a>(
    val: &'a Value,
    path: &mut Vec<&'a str>,
    current_rt: Option<&'a str>,
    sort_sensitive: bool,
) -> Value {
    match val {
        Value::Object(map) => {
            let rt = map
                .get("resourceType")
                .and_then(Value::as_str)
                .or(current_rt);
            let mut out = Map::with_capacity(map.len());
            for (k, v) in map {
                path.push(k.as_str());
                let sorted = sort_all_lists_inner(v, path, rt, sort_sensitive);
                path.pop();
                out.insert(k.clone(), sorted);
            }
            Value::Object(out)
        }
        Value::Array(arr) => {
            let preserve_order = sort_sensitive
                && (path.last() == Some(&"contains")
                    || (current_rt == Some("Bundle") && path.last() == Some(&"entry")));
            path.push("[]");
            let mut items: Vec<Value> = arr
                .iter()
                .map(|x| sort_all_lists_inner(x, path, current_rt, sort_sensitive))
                .collect();
            path.pop();
            if !preserve_order {
                items.sort_by_cached_key(canonical_sort_key);
            }
            Value::Array(items)
        }
        _ => val.clone(),
    }
}

fn param_prop_code(item: &Value) -> Option<&str> {
    let map = item.as_object()?;
    if map.get("name").and_then(Value::as_str) != Some("property") {
        return None;
    }
    let parts = map.get("part")?.as_array()?;
    for part in parts {
        let Some(pmap) = part.as_object() else {
            continue;
        };
        if pmap.get("name").and_then(Value::as_str) == Some("code") {
            let code = pmap
                .get("valueCode")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
                .or_else(|| {
                    pmap.get("valueString")
                        .and_then(Value::as_str)
                        .filter(|s| !s.is_empty())
                });
            if code.is_some() {
                return code;
            }
        }
    }
    None
}

fn r4_ext_prop_code(ext: &Value) -> Option<&str> {
    let map = ext.as_object()?;
    let url = map.get("url").and_then(Value::as_str)?;
    if url != EXP_PROP_EXT_URL && url != CONTAINS_PROP_EXT_URL {
        return None;
    }
    let subs = map.get("extension")?.as_array()?;
    for sub in subs {
        let Some(smap) = sub.as_object() else {
            continue;
        };
        if smap.get("url").and_then(Value::as_str) == Some("code") {
            let code = smap
                .get("valueCode")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
                .or_else(|| {
                    smap.get("valueString")
                        .and_then(Value::as_str)
                        .filter(|s| !s.is_empty())
                });
            if code.is_some() {
                return code;
            }
        }
    }
    None
}

fn is_well_formed_r4_prop_ext(ext: &Value) -> bool {
    let Some(map) = ext.as_object() else {
        return false;
    };
    let Some(url) = map.get("url").and_then(Value::as_str) else {
        return false;
    };
    if url != EXP_PROP_EXT_URL && url != CONTAINS_PROP_EXT_URL {
        return false;
    }
    let Some(subs) = map.get("extension").and_then(Value::as_array) else {
        return false;
    };
    if subs.is_empty() || r4_ext_prop_code(ext).is_none() {
        return false;
    }
    if url == CONTAINS_PROP_EXT_URL {
        let has_val = subs.iter().any(|s| {
            s.as_object().is_some_and(|sm| {
                sm.get("url").and_then(Value::as_str) == Some("value")
                    && sm.keys().any(|k| k.starts_with("value"))
            })
        });
        if !has_val {
            return false;
        }
    }
    true
}

/// Return a copy of `rust` with ONLY non-contradictory Rust-superset property additions
/// removed, paired with the list of stripped locations.
///
/// NEVER strips an extra property whose `code` already exists in JS's list with a different
/// value (prevents masking contradictory duplicate properties like `status=retired` next to
/// `status=active`).
pub fn strip_extra_rust_props(rust: &Value, js: &Value) -> (Value, Vec<String>) {
    let mut stripped = Vec::new();
    let cleaned = strip_extra_walk(rust, js, "$", &mut stripped);
    (cleaned, stripped)
}

fn strip_extra_walk(x: &Value, y: &Value, p: &str, stripped: &mut Vec<String>) -> Value {
    if json_type_tag(x) != json_type_tag(y) {
        return x.clone();
    }
    match (x, y) {
        (Value::Object(x_map), Value::Object(y_map)) => {
            let is_r4_exp_prop_ext = x_map.get("url").and_then(Value::as_str)
                == Some(EXP_PROP_EXT_URL)
                && y_map.get("url").and_then(Value::as_str) == Some(EXP_PROP_EXT_URL);

            let mut out = Map::with_capacity(x_map.len());
            for (k, xv) in x_map {
                let kp = format!("{p}.{k}");
                let Some(yv) = y_map.get(k) else {
                    if k == "property"
                        && (p.ends_with(".expansion") || p.contains(".contains["))
                        && xv.as_array().is_some_and(|arr| {
                            arr.iter().all(|e| {
                                e.as_object()
                                    .and_then(|em| em.get("code"))
                                    .and_then(Value::as_str)
                                    .is_some_and(|c| !c.is_empty())
                            })
                        })
                    {
                        let len = xv.as_array().map_or(0, Vec::len);
                        stripped.push(format!("{kp} (+{len})"));
                        continue;
                    }
                    if k == "uri" && xv.is_string() && p.contains(".expansion.property[") {
                        stripped.push(kp);
                        continue;
                    }
                    if k == "product" && p.contains(".target[") {
                        stripped.push(kp);
                        continue;
                    }
                    if k == "extension"
                        && (p.ends_with(".expansion") || p.contains(".contains["))
                        && xv.as_array().is_some_and(|arr| {
                            !arr.is_empty() && arr.iter().all(is_well_formed_r4_prop_ext)
                        })
                    {
                        let len = xv.as_array().map_or(0, Vec::len);
                        stripped.push(format!("{kp} (+{len})"));
                        continue;
                    }
                    out.insert(k.clone(), xv.clone());
                    continue;
                };

                // Extra `uri` sub-extension inside R4 `extension-ValueSet.expansion.property` (supp-00058)
                if is_r4_exp_prop_ext
                    && k == "extension"
                    && let (Some(x_arr), Some(y_arr)) = (xv.as_array(), yv.as_array())
                    && x_arr.len() > y_arr.len()
                {
                    let y_sub_urls: HashSet<&str> = y_arr
                        .iter()
                        .filter_map(|sub| sub.as_object()?.get("url")?.as_str())
                        .collect();
                    if !y_sub_urls.contains("uri") {
                        let mut kept = Vec::with_capacity(x_arr.len());
                        for (idx, sub) in x_arr.iter().enumerate() {
                            let is_extra_uri =
                                sub.as_object().is_some_and(|sm| {
                                    sm.len() == 2
                                        && sm.get("url").and_then(Value::as_str) == Some("uri")
                                        && sm.get("valueUri").is_some_and(Value::is_string)
                                }) && !y_arr.iter().any(|ys| prop_item_equal(sub, ys));
                            if is_extra_uri {
                                stripped.push(format!("{kp}[{idx}](ext-uri)"));
                            } else {
                                kept.push(sub.clone());
                            }
                        }
                        let walked = strip_extra_walk(&Value::Array(kept), yv, &kp, stripped);
                        out.insert(k.clone(), walked);
                        continue;
                    }
                }

                // Filter extra `{"name": "property", ...}` entries from Parameters.parameter
                if k == "parameter"
                    && p == "$"
                    && let (Some(x_arr), Some(y_arr)) = (xv.as_array(), yv.as_array())
                {
                    let y_prop_codes: HashSet<&str> =
                        y_arr.iter().filter_map(param_prop_code).collect();
                    let mut kept = Vec::with_capacity(x_arr.len());
                    for (idx, item) in x_arr.iter().enumerate() {
                        let is_extra_prop = item
                            .as_object()
                            .and_then(|im| im.get("name"))
                            .and_then(Value::as_str)
                            == Some("property")
                            && param_prop_code(item)
                                .is_some_and(|code| !y_prop_codes.contains(code))
                            && !y_arr.iter().any(|yi| prop_item_equal(item, yi));
                        if is_extra_prop {
                            stripped.push(format!("{kp}[{idx}](property)"));
                        } else {
                            kept.push(item.clone());
                        }
                    }
                    let walked = strip_extra_walk(&Value::Array(kept), yv, &kp, stripped);
                    out.insert(k.clone(), walked);
                    continue;
                }

                // Filter extra entries from expansion.property / contains[].property
                if k == "property"
                    && (p.ends_with(".expansion") || p.contains(".contains["))
                    && let (Some(x_arr), Some(y_arr)) = (xv.as_array(), yv.as_array())
                    && x_arr.len() > y_arr.len()
                {
                    let y_codes: HashSet<&str> = y_arr
                        .iter()
                        .filter_map(|item| item.as_object()?.get("code")?.as_str())
                        .collect();
                    let mut kept = Vec::with_capacity(x_arr.len());
                    for (idx, item) in x_arr.iter().enumerate() {
                        let is_extra_prop = item
                            .as_object()
                            .and_then(|im| im.get("code"))
                            .and_then(Value::as_str)
                            .is_some_and(|c| !c.is_empty() && !y_codes.contains(c))
                            && !y_arr.iter().any(|yi| prop_item_equal(item, yi));
                        if is_extra_prop {
                            stripped.push(format!("{kp}[{idx}]"));
                        } else {
                            kept.push(item.clone());
                        }
                    }
                    let walked = strip_extra_walk(&Value::Array(kept), yv, &kp, stripped);
                    out.insert(k.clone(), walked);
                    continue;
                }

                // Filter extra R4 property extensions from expansion.extension / contains[].extension
                if k == "extension"
                    && (p.ends_with(".expansion") || p.contains(".contains["))
                    && let (Some(x_arr), Some(y_arr)) = (xv.as_array(), yv.as_array())
                    && x_arr.len() > y_arr.len()
                {
                    let y_ext_codes: HashSet<&str> =
                        y_arr.iter().filter_map(r4_ext_prop_code).collect();
                    let mut kept = Vec::with_capacity(x_arr.len());
                    for (idx, item) in x_arr.iter().enumerate() {
                        let is_extra_ext = is_well_formed_r4_prop_ext(item)
                            && r4_ext_prop_code(item)
                                .is_some_and(|code| !y_ext_codes.contains(code))
                            && !y_arr.iter().any(|yi| prop_item_equal(item, yi));
                        if is_extra_ext {
                            stripped.push(format!("{kp}[{idx}](ext-property)"));
                        } else {
                            kept.push(item.clone());
                        }
                    }
                    let walked = strip_extra_walk(&Value::Array(kept), yv, &kp, stripped);
                    out.insert(k.clone(), walked);
                    continue;
                }

                out.insert(k.clone(), strip_extra_walk(xv, yv, &kp, stripped));
            }
            Value::Object(out)
        }
        (Value::Array(x_arr), Value::Array(y_arr)) => {
            if x_arr.len() != y_arr.len() {
                return x.clone();
            }
            let out = x_arr
                .iter()
                .zip(y_arr.iter())
                .enumerate()
                .map(|(i, (xi, yi))| strip_extra_walk(xi, yi, &format!("{p}[{i}]"), stripped))
                .collect();
            Value::Array(out)
        }
        _ => x.clone(),
    }
}

pub(super) fn value_without_key(val: &Value, key: &str) -> Value {
    match val {
        Value::Object(map) => {
            let mut out = Map::with_capacity(map.len());
            for (k, v) in map {
                if k != key {
                    out.insert(k.clone(), v.clone());
                }
            }
            Value::Object(out)
        }
        other => other.clone(),
    }
}

pub(super) fn multiset_strict_equal(a: &[Value], b: &[Value]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut a_sorted: Vec<&Value> = a.iter().collect();
    let mut b_sorted: Vec<&Value> = b.iter().collect();
    a_sorted.sort_by_cached_key(|v| canonical_sort_key(v));
    b_sorted.sort_by_cached_key(|v| canonical_sort_key(v));
    a_sorted
        .iter()
        .zip(b_sorted.iter())
        .all(|(x, y)| strict_json_equal(x, y))
}
