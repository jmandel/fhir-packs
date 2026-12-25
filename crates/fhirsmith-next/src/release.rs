//! Release-specific FHIR wire representations used by the shared engine.
use serde_json::{Map, Value, json};
use std::collections::HashMap;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Release {
    R3,
    #[default]
    R4,
    R5,
    R6,
}

impl Release {
    /// True for releases before R5 (`R3` and `R4`), which share legacy wire shapes such as
    /// `equivalence`, extension-carried expansion properties, and `$translate`'s `reverse`.
    pub const fn is_legacy(self) -> bool {
        matches!(self, Self::R3 | Self::R4)
    }

    /// `(short_version, full_version, label)` for this release.
    pub const fn version_parts(self) -> (&'static str, &'static str, &'static str) {
        match self {
            Self::R3 => ("3.0", "3.0.2", "R3"),
            Self::R4 => ("4.0", "4.0.1", "R4"),
            Self::R5 => ("5.0", "5.0.0", "R5"),
            Self::R6 => ("6.0", "6.0.0", "R6"),
        }
    }

    /// Canonical path prefix for this release (`/r3`, `/r4`, `/r5`, `/r6`).
    pub const fn endpoint(self) -> &'static str {
        match self {
            Self::R3 => "/r3",
            Self::R4 => "/r4",
            Self::R5 => "/r5",
            Self::R6 => "/r6",
        }
    }
}

pub(crate) const PROPERTY_DECL: &str =
    "http://hl7.org/fhir/5.0/StructureDefinition/extension-ValueSet.expansion.property";
pub(crate) const PROPERTY_VALUE: &str =
    "http://hl7.org/fhir/5.0/StructureDefinition/extension-ValueSet.expansion.contains.property";
const COMPOSE_PROPERTY_EXT: &str =
    "http://hl7.org/fhir/5.0/StructureDefinition/extension-ValueSet.compose.property";
const INCLUDE_COPYRIGHT_EXT: &str =
    "http://hl7.org/fhir/5.0/StructureDefinition/extension-ValueSet.compose.include.copyright";
const FILTER_OP_EXT: &str =
    "http://hl7.org/fhir/5.0/StructureDefinition/extension-ValueSet.compose.include.filter.op";
const CS_ADDITIONAL_USE_EXT: &str = "http://hl7.org/fhir/5.0/StructureDefinition/extension-CodeSystem.concept.designation.additionalUse";
const VS_ADDITIONAL_USE_EXT: &str = "http://hl7.org/fhir/5.0/StructureDefinition/extension-ValueSet.compose.include.concept.designation.additionalUse";
const EXPANSION_NEXT_EXT: &str =
    "http://hl7.org/fhir/5.0/StructureDefinition/extension-ValueSet.expansion.next";
const VERSION_ALGORITHM_EXT: &str =
    "http://hl7.org/fhir/5.0/StructureDefinition/extension-CanonicalResource.versionAlgorithm";

// R3 CodeSystem subsumes modifier extension -> R4/R5 child property (tx/xversion/xv-codesystem.js)
const EXT_R3_SUBSUMES: &str = "http://hl7.org/fhir/StructureDefinition/codesystem-subsumes";
const CHILD_PROPERTY_URI: &str = "http://hl7.org/fhir/concept-properties#child";

// ConceptMap cross-version extension URLs (tx/xversion/xv-conceptmap.js)
const CM_V5_PREFIX: &str = "http://hl7.org/fhir/5.0/StructureDefinition/extension-ConceptMap.";
const EXT_UNMAPPED_VALUESET: &str =
    "http://hl7.org/fhir/5.0/StructureDefinition/extension-ConceptMap.group.unmapped.valueSet";
const EXT_UNMAPPED_RELATIONSHIP: &str =
    "http://hl7.org/fhir/5.0/StructureDefinition/extension-ConceptMap.group.unmapped.relationship";
const EXT_UNMAPPED_COMMENT: &str =
    "http://hl7.org/fhir/6.0/StructureDefinition/extension-ConceptMap.group.unmapped.comment";
const EXT_R4_TARGET_PRODUCT: &str =
    "http://hl7.org/fhir/4.0/StructureDefinition/extension-ConceptMap.group.element.target.product";
const EXT_R4_TARGET_DEPENDSON: &str = "http://hl7.org/fhir/4.0/StructureDefinition/extension-ConceptMap.group.element.target.dependsOn";
const EXT_ELEMENT_COMMENT: &str =
    "http://hl7.org/fhir/6.0/StructureDefinition/extension-ConceptMap.group.element.comment";

// TerminologyCapabilities cross-version extension URLs (tx/xversion/xv-terminologyCapabilities.js)
const TC_IDENTIFIER_EXT: &str =
    "http://hl7.org/fhir/5.0/StructureDefinition/extension-TerminologyCapabilities.identifier";
const TC_CS_CONTENT_EXT: &str = "http://hl7.org/fhir/5.0/StructureDefinition/extension-TerminologyCapabilities.codeSystem.content";

macro_rules! canonical_metadata_specs {
    ($name:ident, $kind:literal) => {
        const $name: &[(&str, &str, &str)] = &[
            ("versionAlgorithmString", VERSION_ALGORITHM_EXT, "String"),
            ("versionAlgorithmCoding", VERSION_ALGORITHM_EXT, "Coding"),
            (
                "copyrightLabel",
                concat!(
                    "http://hl7.org/fhir/5.0/StructureDefinition/extension-",
                    $kind,
                    ".copyrightLabel"
                ),
                "String",
            ),
            (
                "approvalDate",
                "http://hl7.org/fhir/StructureDefinition/resource-approvalDate",
                "Date",
            ),
            (
                "lastReviewDate",
                "http://hl7.org/fhir/StructureDefinition/resource-lastReviewDate",
                "Date",
            ),
            (
                "effectivePeriod",
                "http://hl7.org/fhir/StructureDefinition/resource-effectivePeriod",
                "Period",
            ),
            (
                "topic",
                concat!(
                    "http://hl7.org/fhir/5.0/StructureDefinition/extension-",
                    $kind,
                    ".topic"
                ),
                "CodeableConcept",
            ),
            (
                "author",
                concat!(
                    "http://hl7.org/fhir/5.0/StructureDefinition/extension-",
                    $kind,
                    ".author"
                ),
                "ContactDetail",
            ),
            (
                "editor",
                concat!(
                    "http://hl7.org/fhir/5.0/StructureDefinition/extension-",
                    $kind,
                    ".editor"
                ),
                "ContactDetail",
            ),
            (
                "reviewer",
                concat!(
                    "http://hl7.org/fhir/5.0/StructureDefinition/extension-",
                    $kind,
                    ".reviewer"
                ),
                "ContactDetail",
            ),
            (
                "endorser",
                concat!(
                    "http://hl7.org/fhir/5.0/StructureDefinition/extension-",
                    $kind,
                    ".endorser"
                ),
                "ContactDetail",
            ),
            (
                "relatedArtifact",
                concat!(
                    "http://hl7.org/fhir/5.0/StructureDefinition/extension-",
                    $kind,
                    ".relatedArtifact"
                ),
                "RelatedArtifact",
            ),
        ];
    };
}

canonical_metadata_specs!(VALUESET_METADATA_SPECS, "ValueSet");
canonical_metadata_specs!(CODESYSTEM_METADATA_SPECS, "CodeSystem");
canonical_metadata_specs!(CONCEPTMAP_METADATA_SPECS, "ConceptMap");
canonical_metadata_specs!(TC_METADATA_SPECS, "TerminologyCapabilities");

fn is_r5_only_filter_operator(op: &str) -> bool {
    matches!(op, "child-of" | "descendent-leaf")
}

fn is_r6_only_filter_operator(op: &str) -> bool {
    matches!(op, "property-value-of")
}

fn is_r3_compatible_filter_operator(op: &str) -> bool {
    matches!(
        op,
        "=" | "is-a"
            | "descendent-of"
            | "is-not-a"
            | "regex"
            | "in"
            | "not-in"
            | "generalizes"
            | "exists"
    )
}

fn property_value(key: &str) -> bool {
    matches!(
        key,
        "valueCode"
            | "valueCoding"
            | "valueString"
            | "valueInteger"
            | "valueBoolean"
            | "valueDateTime"
            // (a source's valueDate is carried as FHIRsmith carries it)
            | "valueDate"
            | "valueDecimal"
    )
}

// The semantic representation uses R5 backbone fields. Clinical facts can
// also carry provider-internal keys that must never reach a FHIR response.
pub(crate) fn native_property(fact: &Value) -> Option<Value> {
    let fields = fact.as_object()?;
    if !fields
        .iter()
        .any(|(k, _)| property_value(k.trim_start_matches('_')))
    {
        return None;
    }
    Some(Value::Object(
        fields
            .iter()
            .filter(|(k, _)| {
                matches!(
                    k.as_str(),
                    "id" | "extension" | "modifierExtension" | "code" | "_code" | "subProperty"
                ) || property_value(k.trim_start_matches('_'))
            })
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect(),
    ))
}

const MAX_CONVERT_DEPTH: usize = 128;

pub(crate) fn decode_extension(ext: &Value) -> Value {
    decode_extension_depth(ext, 0)
}

fn decode_extension_depth(ext: &Value, depth: usize) -> Value {
    if depth > MAX_CONVERT_DEPTH {
        return Value::Object(Map::new());
    }
    let mut out = Map::new();
    if let Some(id) = ext.get("id") {
        out.insert("id".into(), id.clone());
    }
    let mut additional = Vec::new();
    let mut sub = Vec::new();
    for part in ext["extension"].as_array().into_iter().flatten() {
        let name = part["url"].as_str().unwrap_or_default();
        if name == "subProperty" {
            sub.push(decode_extension_depth(part, depth + 1));
            continue;
        }
        let field = match name {
            "code" => Some(("code", "valueCode")),
            "uri" => Some(("uri", "valueUri")),
            _ => None,
        };
        if let Some((field, key)) = field {
            if let Some(value) = part.get(key) {
                out.insert(field.into(), value.clone());
            }
            if let Some(meta) = part.get(format!("_{key}")) {
                out.insert(format!("_{field}"), meta.clone());
            }
        } else if name == "value" {
            for (k, v) in part.as_object().into_iter().flatten() {
                if property_value(k.trim_start_matches('_')) {
                    out.insert(k.clone(), v.clone());
                }
            }
        } else {
            additional.push(part.clone());
        }
    }
    if !sub.is_empty() {
        out.insert("subProperty".into(), sub.into());
    }
    if !additional.is_empty() {
        out.insert("extension".into(), additional.into());
    }
    Value::Object(out)
}

fn encode_extension(url: &str, field: &Value) -> Value {
    encode_extension_depth(url, field, 0)
}

fn encode_extension_depth(url: &str, field: &Value, depth: usize) -> Value {
    if depth > MAX_CONVERT_DEPTH {
        return json!({"url": url});
    }
    let mut parts = Vec::new();
    for (name, wire) in [("code", "valueCode"), ("uri", "valueUri")] {
        if field.get(name).is_some() || field.get(format!("_{name}")).is_some() {
            let mut part = json!({"url":name});
            if let Some(value) = field.get(name) {
                part[wire] = value.clone();
            }
            if let Some(meta) = field.get(format!("_{name}")) {
                part[format!("_{wire}")] = meta.clone();
            }
            parts.push(part);
        }
    }
    let mut value = json!({"url":"value"});
    for (k, v) in field.as_object().into_iter().flatten() {
        if property_value(k.trim_start_matches('_')) {
            value[k] = v.clone();
        }
    }
    if value.as_object().is_some_and(|m| m.len() > 1) {
        parts.push(value);
    }
    parts.extend(
        field["subProperty"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|s| encode_extension_depth("subProperty", s, depth + 1)),
    );
    parts.extend(field["extension"].as_array().into_iter().flatten().cloned());
    let mut out = json!({"url":url,"extension":parts});
    if let Some(id) = field.get("id") {
        out["id"] = id.clone();
    }
    out
}

impl Release {
    pub(crate) fn write_properties(
        self,
        target: &mut Value,
        extensions: &mut Vec<Value>,
        properties: Vec<Value>,
        declaration: bool,
    ) {
        if properties.is_empty() {
            return;
        }
        match self {
            Self::R5 | Self::R6 => target["property"] = properties.into(),
            Self::R3 | Self::R4 => {
                let url = if declaration {
                    PROPERTY_DECL
                } else {
                    PROPERTY_VALUE
                };
                extensions.extend(properties.iter().map(|p| encode_extension(url, p)));
            }
        }
    }
}

fn append_extensions(obj: &mut Map<String, Value>, exts: Vec<Value>) {
    if exts.is_empty() {
        return;
    }
    let existing = obj
        .entry("extension".to_owned())
        .or_insert_with(|| Value::Array(Vec::new()));
    if let Some(arr) = existing.as_array_mut() {
        arr.extend(exts);
    }
}

fn rename_element(obj: &mut Map<String, Value>, from: &str, to: &str) -> bool {
    let mut changed = false;
    if let Some(v) = obj.shift_remove(from) {
        obj.insert(to.to_owned(), v);
        changed = true;
    }
    let from_prim = format!("_{from}");
    if let Some(p) = obj.shift_remove(&from_prim) {
        obj.insert(format!("_{to}"), p);
        changed = true;
    }
    changed
}

/// Recursively convert `valueCanonical` (and `_valueCanonical`) to `valueUri` (and `_valueUri`)
/// for FHIR STU3, which did not have the `canonical` datatype.
fn convert_canonical_to_uri(val: &mut Value) -> bool {
    convert_canonical_to_uri_depth(val, 0)
}

fn convert_canonical_to_uri_depth(val: &mut Value, depth: usize) -> bool {
    if depth > MAX_CONVERT_DEPTH {
        return false;
    }
    match val {
        Value::Array(items) => {
            let mut changed = false;
            for item in items.iter_mut() {
                changed |= convert_canonical_to_uri_depth(item, depth + 1);
            }
            changed
        }
        Value::Object(obj) => {
            let mut changed = false;
            if obj.contains_key("valueCanonical") || obj.contains_key("_valueCanonical") {
                changed |= rename_element(obj, "valueCanonical", "valueUri");
            }
            for (_, v) in obj.iter_mut() {
                if v.is_object() || v.is_array() {
                    changed |= convert_canonical_to_uri_depth(v, depth + 1);
                }
            }
            changed
        }
        _ => false,
    }
}

/// Move R5-only elements into their R4/R3 cross-version extensions (tx/xversion/xv-shared.js
/// `elementsToExtensions`), returning whether anything on `obj` was modified.
fn elements_to_extensions(obj: &mut Map<String, Value>, specs: &[(&str, &str, &str)]) -> bool {
    let mut changed = false;
    let mut exts = Vec::new();
    for &(name, url, value_type) in specs {
        let prim_key = format!("_{name}");
        let v = obj.shift_remove(name);
        let prim = obj.shift_remove(&prim_key);
        if v.is_none() && prim.is_none() {
            continue;
        }
        changed = true;
        let values: Vec<Value> = match v {
            Some(Value::Array(arr)) => arr,
            Some(single) => vec![single],
            None => match &prim {
                Some(Value::Array(arr)) => vec![Value::Null; arr.len()],
                _ => vec![Value::Null],
            },
        };
        for (i, value) in values.into_iter().enumerate() {
            let mut ext = Map::new();
            ext.insert("url".into(), Value::String(url.into()));
            if !value.is_null() {
                ext.insert(format!("value{value_type}"), value);
            }
            let p = match &prim {
                Some(Value::Array(arr)) => arr.get(i),
                Some(single) => Some(single),
                None => None,
            };
            if let Some(p) = p
                && !p.is_null()
                && *p != Value::Bool(false)
            {
                ext.insert(format!("_value{value_type}"), p.clone());
            }
            exts.push(Value::Object(ext));
        }
    }
    append_extensions(obj, exts);
    changed
}

fn take_extensions(obj: &mut Map<String, Value>, url: &str) -> Vec<Value> {
    let has = obj
        .get("extension")
        .and_then(Value::as_array)
        .is_some_and(|arr| arr.iter().any(|e| e["url"] == url));
    if !has {
        return Vec::new();
    }
    let Some(Value::Array(exts)) = obj.get_mut("extension") else {
        return Vec::new();
    };
    let mut taken = Vec::new();
    let mut kept = Vec::new();
    for ext in exts.drain(..) {
        if ext["url"] == url {
            taken.push(ext);
        } else {
            kept.push(ext);
        }
    }
    if kept.is_empty() {
        obj.shift_remove("extension");
    } else {
        *exts = kept;
    }
    taken
}

fn first_value_field(obj: &Value) -> Option<(&str, &Value)> {
    obj.as_object()?.iter().find_map(|(k, v)| {
        (k.starts_with("value") && k.as_bytes().get(5).is_some_and(u8::is_ascii_uppercase))
            .then_some((k.as_str(), v))
    })
}

fn designations_from_r5(designations: &mut Value, ext_url: &str) -> bool {
    let Some(arr) = designations.as_array_mut() else {
        return false;
    };
    let mut changed = false;
    for d in arr.iter_mut() {
        let Some(obj) = d.as_object_mut() else {
            continue;
        };
        if !obj.get("additionalUse").is_some_and(Value::is_array) {
            continue;
        }
        if let Some(Value::Array(extra)) = obj.shift_remove("additionalUse") {
            changed = true;
            let exts = extra
                .into_iter()
                .map(|c| json!({"url": ext_url, "valueCoding": c}))
                .collect();
            append_extensions(obj, exts);
        }
    }
    changed
}

// ---------------------------------------------------------------------------
// ValueSet conversions (tx/xversion/xv-valueset.js)
// ---------------------------------------------------------------------------

fn value_set_include_to_r5(inc: &mut Value) -> bool {
    let Some(filters) = inc.get_mut("filter").and_then(Value::as_array_mut) else {
        return false;
    };
    let mut changed = false;
    for filter in filters.iter_mut() {
        let Some(f_obj) = filter.as_object_mut() else {
            continue;
        };
        let code = f_obj
            .get("_op")
            .and_then(|op| op["extension"].as_array())
            .and_then(|exts| {
                exts.iter()
                    .find(|e| e["url"] == FILTER_OP_EXT)
                    .and_then(|e| {
                        e["valueCode"]
                            .as_str()
                            .or_else(|| e["valueString"].as_str())
                    })
                    .map(str::to_owned)
            });
        if let Some(code) = code {
            f_obj.insert("op".into(), Value::String(code));
            f_obj.shift_remove("_op");
            changed = true;
        }
    }
    changed
}

fn expansion_contains_to_r5(contains: &mut Value) -> bool {
    expansion_contains_to_r5_depth(contains, 0)
}

fn expansion_contains_to_r5_depth(contains: &mut Value, depth: usize) -> bool {
    if depth > MAX_CONVERT_DEPTH {
        return false;
    }
    let Some(arr) = contains.as_array_mut() else {
        return false;
    };
    let mut changed = false;
    for item in arr.iter_mut() {
        let Some(obj) = item.as_object_mut() else {
            continue;
        };
        let props = take_extensions(obj, PROPERTY_VALUE);
        if !props.is_empty() {
            let decoded: Vec<Value> = props.iter().map(decode_extension).collect();
            let entry = obj
                .entry("property".to_owned())
                .or_insert_with(|| Value::Array(Vec::new()));
            if let Some(p_arr) = entry.as_array_mut() {
                p_arr.extend(decoded);
            }
            changed = true;
        }
        if let Some(designations) = obj.get_mut("designation").and_then(Value::as_array_mut) {
            for d in designations.iter_mut() {
                if let Some(d_obj) = d.as_object_mut() {
                    let extras = take_extensions(d_obj, VS_ADDITIONAL_USE_EXT);
                    if !extras.is_empty() {
                        let codings: Vec<Value> = extras
                            .into_iter()
                            .filter_map(|mut e| e.as_object_mut()?.shift_remove("valueCoding"))
                            .collect();
                        if !codings.is_empty() {
                            let entry = d_obj
                                .entry("additionalUse".to_owned())
                                .or_insert_with(|| Value::Array(Vec::new()));
                            if let Some(a) = entry.as_array_mut() {
                                a.extend(codings);
                            }
                        }
                        changed = true;
                    }
                }
            }
        }
        if let Some(children) = obj.get_mut("contains") {
            changed |= expansion_contains_to_r5_depth(children, depth + 1);
        }
    }
    changed
}

fn expansion_to_r5(expansion: &mut Value) -> bool {
    let Some(obj) = expansion.as_object_mut() else {
        return false;
    };
    let mut changed = false;
    for ext in take_extensions(obj, EXPANSION_NEXT_EXT) {
        if let Some(uri) = ext.get("valueUri") {
            obj.insert("next".into(), uri.clone());
            changed = true;
        }
    }
    let decls = take_extensions(obj, PROPERTY_DECL);
    if !decls.is_empty() {
        let decoded: Vec<Value> = decls.iter().map(decode_extension).collect();
        let entry = obj
            .entry("property".to_owned())
            .or_insert_with(|| Value::Array(Vec::new()));
        if let Some(arr) = entry.as_array_mut() {
            arr.extend(decoded);
        }
        changed = true;
    }
    if let Some(contains) = obj.get_mut("contains") {
        changed |= expansion_contains_to_r5(contains);
    }
    changed
}

/// Convert an R3/R4 `ValueSet` JSON object in place to internal R5 shape
/// (tx/xversion/xv-valueset.js `valueSetToR5`), returning whether anything was modified.
pub fn valueset_to_r5(vs: &mut Value, source: Release) -> bool {
    if !source.is_legacy() {
        return false;
    }
    let Some(obj) = vs.as_object_mut() else {
        return false;
    };
    let mut changed = false;
    if let Some(compose) = obj.get_mut("compose").and_then(Value::as_object_mut) {
        for side in ["include", "exclude"] {
            if let Some(clauses) = compose.get_mut(side).and_then(Value::as_array_mut) {
                for inc in clauses.iter_mut() {
                    changed |= value_set_include_to_r5(inc);
                }
            }
        }
        let carried = take_extensions(compose, COMPOSE_PROPERTY_EXT);
        if !carried.is_empty() {
            let vals: Vec<Value> = carried
                .iter()
                .filter_map(|e| first_value_field(e).map(|(_, v)| v.clone()))
                .collect();
            if !vals.is_empty() {
                let entry = compose
                    .entry("property".to_owned())
                    .or_insert_with(|| Value::Array(Vec::new()));
                if let Some(arr) = entry.as_array_mut() {
                    arr.extend(vals);
                }
            }
            changed = true;
        }
    }
    if let Some(expansion) = obj.get_mut("expansion") {
        changed |= expansion_to_r5(expansion);
    }
    if source == Release::R3 {
        if obj.shift_remove("extensible").is_some() {
            changed = true;
        }
        if obj.shift_remove("_extensible").is_some() {
            changed = true;
        }
    }
    changed
}

/// Convert `ValueSet.compose` from R5 wire shape to R4 (tx/xversion/xv-valueset.js
/// `composeFromR5`), returning whether anything was modified.
pub fn compose_from_r5(compose: &mut Value) -> bool {
    compose_from_r5_for(compose, Release::R4)
}

/// Convert `ValueSet.compose` from R5 wire shape to `target` (`R3` or `R4`), returning
/// whether anything was modified.
pub fn compose_from_r5_for(compose: &mut Value, target: Release) -> bool {
    if !target.is_legacy() {
        return false;
    }
    let r3 = target == Release::R3;
    let Some(obj) = compose.as_object_mut() else {
        return false;
    };
    let mut changed = false;
    if obj
        .get("property")
        .and_then(Value::as_array)
        .is_some_and(|a| !a.is_empty())
        || obj.contains_key("_property")
    {
        changed |= elements_to_extensions(obj, &[("property", COMPOSE_PROPERTY_EXT, "String")]);
    }
    for side in ["include", "exclude"] {
        let Some(clauses) = obj.get_mut(side).and_then(Value::as_array_mut) else {
            continue;
        };
        for clause in clauses.iter_mut() {
            let Some(inc) = clause.as_object_mut() else {
                continue;
            };
            changed |=
                elements_to_extensions(inc, &[("copyright", INCLUDE_COPYRIGHT_EXT, "String")]);
            if let Some(filters) = inc.get_mut("filter").and_then(Value::as_array_mut) {
                for f in filters.iter_mut() {
                    if let Some(op) = f["op"].as_str().filter(|op| {
                        is_r5_only_filter_operator(op)
                            || is_r6_only_filter_operator(op)
                            || (r3 && !is_r3_compatible_filter_operator(op))
                    }) {
                        let ext_url = if is_r6_only_filter_operator(op) {
                            crate::vcl::OF_EXTENSION
                        } else {
                            FILTER_OP_EXT
                        };
                        let op = op.to_owned();
                        let f_obj = f.as_object_mut().unwrap();
                        f_obj.shift_remove("op");
                        f_obj.insert(
                            "_op".into(),
                            json!({"extension":[{"url": ext_url, "valueCode": op}]}),
                        );
                        changed = true;
                    }
                }
            }
            if let Some(concepts) = inc.get_mut("concept").and_then(Value::as_array_mut) {
                for c in concepts.iter_mut() {
                    if let Some(designations) = c.get_mut("designation") {
                        changed |= designations_from_r5(designations, VS_ADDITIONAL_USE_EXT);
                    }
                }
            }
        }
    }
    changed
}

fn contains_from_r5(item: &mut Value) -> bool {
    contains_from_r5_depth(item, 0)
}

fn contains_from_r5_depth(item: &mut Value, depth: usize) -> bool {
    if depth > MAX_CONVERT_DEPTH {
        return false;
    }
    let Some(obj) = item.as_object_mut() else {
        return false;
    };
    let mut changed = false;
    if let Some(children) = obj.get_mut("contains").and_then(Value::as_array_mut) {
        for child in children.iter_mut() {
            changed |= contains_from_r5_depth(child, depth + 1);
        }
    }
    if let Some(designations) = obj.get_mut("designation") {
        changed |= designations_from_r5(designations, VS_ADDITIONAL_USE_EXT);
    }
    if obj
        .get("property")
        .and_then(Value::as_array)
        .is_some_and(|a| !a.is_empty())
        && let Some(Value::Array(props)) = obj.shift_remove("property")
    {
        changed = true;
        let exts = props
            .iter()
            .map(|p| encode_extension(PROPERTY_VALUE, p))
            .collect();
        append_extensions(obj, exts);
    }
    changed
}

fn expansion_from_r5(expansion: &mut Value) -> bool {
    let Some(obj) = expansion.as_object_mut() else {
        return false;
    };
    let mut changed = elements_to_extensions(obj, &[("next", EXPANSION_NEXT_EXT, "Uri")]);
    if obj
        .get("property")
        .and_then(Value::as_array)
        .is_some_and(|a| !a.is_empty())
        && let Some(Value::Array(props)) = obj.shift_remove("property")
    {
        changed = true;
        let exts = props
            .iter()
            .map(|p| encode_extension(PROPERTY_DECL, p))
            .collect();
        append_extensions(obj, exts);
    }
    if let Some(contains) = obj.get_mut("contains").and_then(Value::as_array_mut) {
        for item in contains.iter_mut() {
            changed |= contains_from_r5(item);
        }
    }
    changed
}

/// Convert an R5 `ValueSet` JSON object in place to R4 wire representation
/// (tx/xversion/xv-valueset.js `valueSetFromR5`), returning whether anything was modified.
pub fn valueset_from_r5(vs: &mut Value) -> bool {
    valueset_from_r5_for(vs, Release::R4)
}

/// Convert an R5 `ValueSet` JSON object in place to `target` wire representation
/// (tx/xversion/xv-valueset.js `valueSetFromR5`), returning whether anything was modified.
pub fn valueset_from_r5_for(vs: &mut Value, target: Release) -> bool {
    if !target.is_legacy() {
        return false;
    }
    let Some(obj) = vs.as_object_mut() else {
        return false;
    };
    let mut changed = elements_to_extensions(obj, VALUESET_METADATA_SPECS);
    if let Some(compose) = obj.get_mut("compose") {
        changed |= compose_from_r5_for(compose, target);
    }
    if let Some(expansion) = obj.get_mut("expansion") {
        changed |= expansion_from_r5(expansion);
    }
    if target == Release::R3 {
        changed |= convert_canonical_to_uri(vs);
    }
    changed
}

// ---------------------------------------------------------------------------
// CodeSystem conversions (tx/xversion/xv-codesystem.js)
// ---------------------------------------------------------------------------

/// Convert each R3 `codesystem-subsumes` modifier extension into a `child` property
/// (tx/xversion/xv-codesystem.js `subsumesToChildProperty`).
fn subsumes_to_child_property(cs: &mut Map<String, Value>) -> bool {
    fn has_subsumes(concepts: &[Value], depth: usize) -> bool {
        if depth > MAX_CONVERT_DEPTH {
            return false;
        }
        concepts.iter().any(|c| {
            c["modifierExtension"].as_array().is_some_and(|exts| {
                exts.iter()
                    .any(|e| e["url"] == EXT_R3_SUBSUMES && e["valueCode"].is_string())
            }) || c["concept"]
                .as_array()
                .is_some_and(|children| has_subsumes(children, depth + 1))
        })
    }

    let Some(concepts) = cs.get("concept").and_then(Value::as_array) else {
        return false;
    };
    if !has_subsumes(concepts, 0) {
        return false;
    }

    let prop_code = {
        let props = cs
            .entry("property".to_owned())
            .or_insert_with(|| Value::Array(Vec::new()));
        let Some(arr) = props.as_array_mut() else {
            return false;
        };
        if let Some(declared) = arr
            .iter()
            .find(|p| p["uri"] == CHILD_PROPERTY_URI)
            .and_then(|p| p["code"].as_str())
        {
            declared.to_owned()
        } else {
            let code = if arr.iter().any(|p| p["code"] == "child") {
                "subsumes"
            } else {
                "child"
            };
            arr.push(json!({
                "code": code,
                "uri": CHILD_PROPERTY_URI,
                "description": "A concept this concept subsumes, other than those nested under it",
                "type": "code"
            }));
            code.to_owned()
        }
    };

    fn walk(concepts: &mut [Value], prop_code: &str, depth: usize) {
        if depth > MAX_CONVERT_DEPTH {
            return;
        }
        for concept in concepts.iter_mut() {
            let Some(obj) = concept.as_object_mut() else {
                continue;
            };
            let mut subsumes_codes = Vec::new();
            if let Some(Value::Array(mods)) = obj.get_mut("modifierExtension") {
                let mut kept = Vec::new();
                for ext in mods.drain(..) {
                    if ext["url"] == EXT_R3_SUBSUMES
                        && let Some(code) = ext["valueCode"].as_str()
                    {
                        subsumes_codes.push(code.to_owned());
                    } else {
                        kept.push(ext);
                    }
                }
                if kept.is_empty() {
                    obj.shift_remove("modifierExtension");
                } else {
                    *mods = kept;
                }
            }
            if !subsumes_codes.is_empty() {
                let entry = obj
                    .entry("property".to_owned())
                    .or_insert_with(|| Value::Array(Vec::new()));
                if let Some(arr) = entry.as_array_mut() {
                    for code in subsumes_codes {
                        arr.push(json!({"code": prop_code, "valueCode": code}));
                    }
                }
            }
            if let Some(children) = obj.get_mut("concept").and_then(Value::as_array_mut) {
                walk(children, prop_code, depth + 1);
            }
        }
    }

    if let Some(concepts) = cs.get_mut("concept").and_then(Value::as_array_mut) {
        walk(concepts, &prop_code, 0);
    }
    true
}

/// Convert an R3/R4 `CodeSystem` JSON object in place to internal R5 shape
/// (tx/xversion/xv-codesystem.js `codeSystemToR5`), returning whether anything was modified.
pub fn codesystem_to_r5(cs: &mut Value, source: Release) -> bool {
    if source != Release::R3 {
        return false;
    }
    let Some(obj) = cs.as_object_mut() else {
        return false;
    };
    let mut changed = false;
    if let Some(id) = obj.get("identifier")
        && !id.is_array()
        && !id.is_null()
    {
        let single = obj.shift_remove("identifier").unwrap();
        obj.insert("identifier".into(), Value::Array(vec![single]));
        changed = true;
    }
    changed |= subsumes_to_child_property(obj);
    changed
}

fn concept_from_r5(concept: &mut Value, r3: bool) -> bool {
    concept_from_r5_depth(concept, r3, 0)
}

fn concept_from_r5_depth(concept: &mut Value, r3: bool, depth: usize) -> bool {
    if depth > MAX_CONVERT_DEPTH {
        return false;
    }
    let Some(obj) = concept.as_object_mut() else {
        return false;
    };
    let mut changed = false;
    if let Some(children) = obj.get_mut("concept").and_then(Value::as_array_mut) {
        for child in children.iter_mut() {
            changed |= concept_from_r5_depth(child, r3, depth + 1);
        }
    }
    if let Some(designations) = obj.get_mut("designation") {
        changed |= designations_from_r5(designations, CS_ADDITIONAL_USE_EXT);
    }
    if r3 && let Some(props) = obj.get_mut("property").and_then(Value::as_array_mut) {
        let before = props.len();
        props.retain(|p| p.get("valueDecimal").is_none());
        if props.len() != before {
            changed = true;
        }
    }
    changed
}

/// Convert an R5 `CodeSystem` JSON object in place to `target` wire shape
/// (tx/xversion/xv-codesystem.js `codeSystemFromR5`), returning whether anything was modified.
pub fn codesystem_from_r5(cs: &mut Value, target: Release) -> bool {
    if !target.is_legacy() {
        return false;
    }
    let r3 = target == Release::R3;
    let Some(obj) = cs.as_object_mut() else {
        return false;
    };
    let mut changed = elements_to_extensions(obj, CODESYSTEM_METADATA_SPECS);
    if let Some(concepts) = obj.get_mut("concept").and_then(Value::as_array_mut) {
        for c in concepts.iter_mut() {
            changed |= concept_from_r5(c, r3);
        }
    }
    if r3 && let Some(props) = obj.get_mut("property").and_then(Value::as_array_mut) {
        let before = props.len();
        props.retain(|p| p["type"] != "decimal");
        if props.len() != before {
            changed = true;
        }
    }
    if let Some(filters) = obj.get_mut("filter").and_then(Value::as_array_mut) {
        let mut filter_changed = false;
        for f in filters.iter_mut() {
            if let Some(ops) = f.get_mut("operator").and_then(Value::as_array_mut) {
                let before = ops.len();
                ops.retain(|op| {
                    let Some(s) = op.as_str() else {
                        return true;
                    };
                    if r3 {
                        !is_r5_only_filter_operator(s)
                            && !is_r6_only_filter_operator(s)
                            && is_r3_compatible_filter_operator(s)
                    } else {
                        !is_r5_only_filter_operator(s) && !is_r6_only_filter_operator(s)
                    }
                });
                if ops.len() != before {
                    filter_changed = true;
                }
            }
        }
        let before = filters.len();
        filters.retain(|f| {
            f.get("operator")
                .and_then(Value::as_array)
                .is_none_or(|ops| !ops.is_empty())
        });
        if filters.len() != before {
            filter_changed = true;
        }
        changed |= filter_changed;
    }
    if r3 {
        if let Some(Value::Array(ids)) = obj.get("identifier") {
            let first = ids.first().cloned();
            obj.shift_remove("identifier");
            if let Some(id) = first {
                obj.insert("identifier".into(), id);
            }
            changed = true;
        }
        if obj.shift_remove("supplements").is_some() {
            changed = true;
        }
        if obj.shift_remove("_supplements").is_some() {
            changed = true;
        }
        changed |= convert_canonical_to_uri(cs);
    }
    changed
}

// ---------------------------------------------------------------------------
// ConceptMap conversions (tx/xversion/xv-conceptmap.js + STU3 schema)
// ---------------------------------------------------------------------------

pub(crate) fn convert_equivalence_to_relationship(equivalence: &str) -> &'static str {
    match equivalence {
        "relatedto" | "inexact" => "related-to",
        "equivalent" | "equal" => "equivalent",
        "wider" | "subsumes" => "source-is-narrower-than-target",
        "narrower" | "specializes" => "source-is-broader-than-target",
        "unmatched" | "disjoint" => "not-related-to",
        _ => "related-to",
    }
}

pub(crate) fn convert_relationship_to_equivalence(relationship: &str) -> &'static str {
    match relationship {
        "related-to" => "relatedto",
        "equivalent" => "equivalent",
        "source-is-narrower-than-target" => "wider",
        "source-is-broader-than-target" => "narrower",
        "not-related-to" => "disjoint",
        _ => "relatedto",
    }
}

fn r4_other_element_to_extension(url: &str, d: &Value) -> Value {
    let mut exts = Vec::new();
    for (name, ty) in [
        ("property", "Uri"),
        ("system", "Canonical"),
        ("value", "String"),
        ("display", "String"),
    ] {
        if let Some(v) = d.get(name)
            && !v.is_null()
        {
            exts.push(json!({"url": name, format!("value{ty}"): v}));
        }
    }
    json!({"url": url, "extension": exts})
}

fn r4_other_element_from_extension(ext: &Value, r3: bool) -> Value {
    let mut out = Map::new();
    for e in ext["extension"].as_array().into_iter().flatten() {
        let Some(url) = e["url"].as_str() else {
            continue;
        };
        let v = e
            .get("valueUri")
            .or_else(|| e.get("valueCanonical"))
            .or_else(|| e.get("valueString"));
        if let Some(v) = v
            && matches!(url, "property" | "system" | "value" | "display")
        {
            let key = if r3 && url == "value" { "code" } else { url };
            out.insert(key.to_owned(), v.clone());
        }
    }
    Value::Object(out)
}

fn unmapped_to_r5(unmapped: &mut Value) -> bool {
    let Some(obj) = unmapped.as_object_mut() else {
        return false;
    };
    let mut changed = false;
    if obj.get("mode").and_then(Value::as_str) == Some("provided") {
        obj.insert("mode".into(), Value::String("use-source-code".into()));
        changed = true;
    }
    if obj.contains_key("url") && !obj.contains_key("otherMap") {
        changed |= rename_element(obj, "url", "otherMap");
    }
    for ext in take_extensions(obj, EXT_UNMAPPED_VALUESET) {
        if !obj.contains_key("valueSet")
            && let Some(v) = ext.get("valueCanonical").or_else(|| ext.get("valueUri"))
        {
            obj.insert("valueSet".into(), v.clone());
            changed = true;
        }
    }
    for ext in take_extensions(obj, EXT_UNMAPPED_RELATIONSHIP) {
        if !obj.contains_key("relationship")
            && let Some(v) = ext.get("valueCode").or_else(|| ext.get("valueString"))
        {
            obj.insert("relationship".into(), v.clone());
            changed = true;
        }
    }
    changed
}

fn unmapped_from_r5(unmapped: &mut Value, r3: bool) -> bool {
    let Some(obj) = unmapped.as_object_mut() else {
        return false;
    };
    let mut changed = false;
    if obj.get("mode").and_then(Value::as_str) == Some("use-source-code") {
        obj.insert("mode".into(), Value::String("provided".into()));
        changed = true;
    }
    changed |= rename_element(obj, "otherMap", "url");
    let vs_type = if r3 { "Uri" } else { "Canonical" };
    changed |= elements_to_extensions(
        obj,
        &[
            ("valueSet", EXT_UNMAPPED_VALUESET, vs_type),
            ("relationship", EXT_UNMAPPED_RELATIONSHIP, "Code"),
            ("comment", EXT_UNMAPPED_COMMENT, "String"),
        ],
    );
    changed
}

/// Convert an R3/R4 `ConceptMap` JSON object in place to internal R5 shape
/// (tx/xversion/xv-conceptmap.js `conceptMapToR5` + STU3 `dependsOn.code`/`product.code`;
/// STU3 `sourceReference`/`targetReference` are preserved untouched as in FHIRsmith),
/// returning whether anything was modified.
pub fn conceptmap_to_r5(cm: &mut Value, source: Release) -> bool {
    if !source.is_legacy() {
        return false;
    }
    let Some(obj) = cm.as_object_mut() else {
        return false;
    };
    let mut changed = false;
    if let Some(id) = obj.get("identifier")
        && !id.is_array()
        && !id.is_null()
    {
        let single = obj.shift_remove("identifier").unwrap();
        obj.insert("identifier".into(), Value::Array(vec![single]));
        changed = true;
    }
    if let Some(src) = obj.shift_remove("source") {
        let combined = match (src.as_str(), obj.shift_remove("sourceVersion")) {
            (Some(s), Some(Value::String(v))) if !v.is_empty() => Value::String(format!("{s}|{v}")),
            _ => src,
        };
        obj.insert("sourceScope".into(), combined);
        changed = true;
    }
    if let Some(tgt) = obj.shift_remove("target") {
        let combined = match (tgt.as_str(), obj.shift_remove("targetVersion")) {
            (Some(s), Some(Value::String(v))) if !v.is_empty() => Value::String(format!("{s}|{v}")),
            _ => tgt,
        };
        obj.insert("targetScope".into(), combined);
        changed = true;
    }
    if let Some(groups) = obj.get_mut("group").and_then(Value::as_array_mut) {
        for group in groups.iter_mut() {
            if let Some(unmapped) = group.get_mut("unmapped") {
                changed |= unmapped_to_r5(unmapped);
            }
            let Some(elements) = group.get_mut("element").and_then(Value::as_array_mut) else {
                continue;
            };
            for element in elements.iter_mut() {
                let Some(el_obj) = element.as_object_mut() else {
                    continue;
                };
                if let Some(Value::Array(targets)) = el_obj.get_mut("target") {
                    let is_no_map = |t: &Value| {
                        t["equivalence"] == "unmatched"
                            && t["code"].as_str().is_none_or(str::is_empty)
                    };
                    if targets.iter().any(is_no_map) {
                        let mut no_map_targets = Vec::new();
                        let mut kept = Vec::new();
                        for t in targets.drain(..) {
                            if is_no_map(&t) {
                                no_map_targets.push(t);
                            } else {
                                kept.push(t);
                            }
                        }
                        if kept.is_empty() {
                            el_obj.shift_remove("target");
                        } else {
                            *targets = kept;
                        }
                        el_obj.insert("noMap".into(), Value::Bool(true));
                        if !el_obj.contains_key("comment")
                            && let Some(comment) = no_map_targets
                                .iter()
                                .find_map(|t| t.get("comment").filter(|c| !c.is_null()))
                        {
                            el_obj.insert("comment".into(), comment.clone());
                        }
                        let mut carried = Vec::new();
                        for t in &no_map_targets {
                            for d in t["dependsOn"].as_array().into_iter().flatten() {
                                carried.push(r4_other_element_to_extension(
                                    EXT_R4_TARGET_DEPENDSON,
                                    d,
                                ));
                            }
                            for p in t["product"].as_array().into_iter().flatten() {
                                carried
                                    .push(r4_other_element_to_extension(EXT_R4_TARGET_PRODUCT, p));
                            }
                        }
                        append_extensions(el_obj, carried);
                        changed = true;
                    }
                }
                if let Some(targets) = el_obj.get_mut("target").and_then(Value::as_array_mut) {
                    for target in targets.iter_mut() {
                        let Some(t_obj) = target.as_object_mut() else {
                            continue;
                        };
                        if let Some(eq) = t_obj.get("equivalence").and_then(Value::as_str)
                            && !t_obj.contains_key("relationship")
                        {
                            let rel = convert_equivalence_to_relationship(eq);
                            t_obj.insert("relationship".into(), Value::String(rel.to_owned()));
                            changed = true;
                        }
                        if source == Release::R3 {
                            for field_name in ["dependsOn", "product"] {
                                if let Some(items) =
                                    t_obj.get_mut(field_name).and_then(Value::as_array_mut)
                                {
                                    for item in items.iter_mut() {
                                        if let Some(item_obj) = item.as_object_mut()
                                            && item_obj.contains_key("code")
                                            && !item_obj.contains_key("value")
                                        {
                                            changed |= rename_element(item_obj, "code", "value");
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
    }
    changed
}

fn other_element_from_r5(
    item: &mut Value,
    kind: &str,
    attributes: &HashMap<String, String>,
    r3: bool,
) -> bool {
    let Some(obj) = item.as_object_mut() else {
        return false;
    };
    let val_field = if r3 { "code" } else { "value" };
    let mut changed = false;
    if let Some(attr) = obj.shift_remove("attribute") {
        let prop = attr
            .as_str()
            .and_then(|code| attributes.get(code).cloned())
            .map(Value::String)
            .unwrap_or(attr);
        obj.insert("property".into(), prop);
        changed = true;
    }
    changed |= rename_element(obj, "_attribute", "_property");
    if let Some(coding) = obj.shift_remove("valueCoding") {
        obj.shift_remove("_valueCoding");
        if let Some(sys) = coding.get("system") {
            obj.insert("system".into(), sys.clone());
        }
        if let Some(code) = coding.get("code") {
            obj.insert(val_field.into(), code.clone());
        }
        if let Some(disp) = coding.get("display") {
            obj.insert("display".into(), disp.clone());
        }
        changed = true;
    }
    changed |= rename_element(obj, "valueCode", val_field);
    changed |= rename_element(obj, "valueString", val_field);
    if r3 && obj.contains_key("value") && !obj.contains_key("code") {
        changed |= rename_element(obj, "value", "code");
    }
    let other_keys: Vec<(String, String)> = obj
        .keys()
        .filter(|k| {
            k.starts_with("value")
                && k.as_bytes().get(5).is_some_and(u8::is_ascii_uppercase)
                && k.as_str() != "valueSet"
        })
        .map(|k| (k.clone(), k[5..].to_owned()))
        .collect();
    let val_ext_url = format!("{CM_V5_PREFIX}group.element.target.{kind}.value");
    let vs_ext_url = format!("{CM_V5_PREFIX}group.element.target.{kind}.valueSet");
    for (key, ty) in other_keys {
        let ty_str = if r3 && ty == "Canonical" {
            "Uri"
        } else {
            ty.as_str()
        };
        changed |= elements_to_extensions(obj, &[(&key, &val_ext_url, ty_str)]);
    }
    let vs_type = if r3 { "Uri" } else { "Canonical" };
    changed |= elements_to_extensions(obj, &[("valueSet", &vs_ext_url, vs_type)]);
    changed
}

fn target_from_r5(target: &mut Value, attributes: &HashMap<String, String>, r3: bool) -> bool {
    let Some(obj) = target.as_object_mut() else {
        return false;
    };
    let mut changed = false;
    if let Some(deps) = obj.get_mut("dependsOn").and_then(Value::as_array_mut) {
        for d in deps.iter_mut() {
            changed |= other_element_from_r5(d, "dependsOn", attributes, r3);
        }
    }
    if let Some(prods) = obj.get_mut("product").and_then(Value::as_array_mut) {
        for p in prods.iter_mut() {
            changed |= other_element_from_r5(p, "product", attributes, r3);
        }
    }
    if let Some(rel) = obj
        .get("relationship")
        .and_then(Value::as_str)
        .map(str::to_owned)
        && !obj.contains_key("equivalence")
    {
        obj.insert(
            "equivalence".into(),
            Value::String(convert_relationship_to_equivalence(&rel).to_owned()),
        );
        changed = true;
    }
    if obj.shift_remove("relationship").is_some() {
        changed = true;
    }
    if obj.shift_remove("_relationship").is_some() {
        changed = true;
    }
    let vs_url = format!("{CM_V5_PREFIX}group.element.target.valueSet");
    let vs_type = if r3 { "Uri" } else { "Canonical" };
    changed |= elements_to_extensions(obj, &[("valueSet", &vs_url, vs_type)]);
    if let Some(Value::Array(props)) = obj.shift_remove("property") {
        let prop_url = format!("{CM_V5_PREFIX}group.element.target.property");
        let exts: Vec<Value> = props
            .iter()
            .map(|p| {
                let mut parts = vec![json!({"url": "code", "valueCode": p["code"]})];
                if let Some((vn, vv)) = first_value_field(p) {
                    let vn = if r3 && vn == "valueCanonical" {
                        "valueUri"
                    } else {
                        vn
                    };
                    parts.push(json!({"url": "value", vn: vv}));
                }
                json!({"url": prop_url, "extension": parts})
            })
            .collect();
        append_extensions(obj, exts);
        changed = true;
    }
    changed
}

fn element_from_r5(element: &mut Value, attributes: &HashMap<String, String>, r3: bool) -> bool {
    let Some(obj) = element.as_object_mut() else {
        return false;
    };
    let vs_url = format!("{CM_V5_PREFIX}group.element.valueSet");
    let vs_type = if r3 { "Uri" } else { "Canonical" };
    if obj.get("noMap") == Some(&Value::Bool(true)) {
        obj.shift_remove("noMap");
        obj.shift_remove("_noMap");
        let comment = obj.shift_remove("comment");
        obj.shift_remove("_comment");
        let mut unmatched = json!({"equivalence": "unmatched"});
        if let Some(c) = comment {
            unmatched["comment"] = c;
        }
        let deps: Vec<Value> = take_extensions(obj, EXT_R4_TARGET_DEPENDSON)
            .iter()
            .map(|e| r4_other_element_from_extension(e, r3))
            .collect();
        let prods: Vec<Value> = take_extensions(obj, EXT_R4_TARGET_PRODUCT)
            .iter()
            .map(|e| r4_other_element_from_extension(e, r3))
            .collect();
        if !deps.is_empty() {
            unmatched["dependsOn"] = Value::Array(deps);
        }
        if !prods.is_empty() {
            unmatched["product"] = Value::Array(prods);
        }
        elements_to_extensions(obj, &[("valueSet", &vs_url, vs_type)]);
        let mut targets = match obj.shift_remove("target") {
            Some(Value::Array(mut arr)) => {
                for t in arr.iter_mut() {
                    target_from_r5(t, attributes, r3);
                }
                arr
            }
            _ => Vec::new(),
        };
        targets.push(unmatched);
        obj.insert("target".into(), Value::Array(targets));
        return true;
    }
    let mut changed = false;
    if let Some(targets) = obj.get_mut("target").and_then(Value::as_array_mut) {
        for t in targets.iter_mut() {
            changed |= target_from_r5(t, attributes, r3);
        }
    }
    if obj.shift_remove("noMap").is_some() {
        changed = true;
    }
    if obj.shift_remove("_noMap").is_some() {
        changed = true;
    }
    changed |= elements_to_extensions(
        obj,
        &[
            ("valueSet", &vs_url, vs_type),
            ("comment", EXT_ELEMENT_COMMENT, "String"),
        ],
    );
    changed
}

/// Convert an R5 `ConceptMap` JSON object in place to `target` wire shape
/// (tx/xversion/xv-conceptmap.js `conceptMapFromR5` + STU3 `sourceUri`/`targetUri`
/// and `dependsOn.code`/`product.code`), returning whether anything was modified.
pub fn conceptmap_from_r5(cm: &mut Value, target: Release) -> bool {
    if !target.is_legacy() {
        return false;
    }
    let r3 = target == Release::R3;
    let Some(obj) = cm.as_object_mut() else {
        return false;
    };
    let mut changed = false;
    let attributes: HashMap<String, String> = obj
        .get("additionalAttribute")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|a| {
            Some((
                a["code"].as_str()?.to_owned(),
                a["uri"].as_str()?.to_owned(),
            ))
        })
        .collect();
    if obj.shift_remove("property").is_some() {
        changed = true;
    }
    if obj.shift_remove("additionalAttribute").is_some() {
        changed = true;
    }
    changed |= elements_to_extensions(obj, CONCEPTMAP_METADATA_SPECS);
    if let Some(Value::Array(ids)) = obj.get("identifier") {
        let ids = ids.clone();
        obj.shift_remove("identifier");
        if let Some((first, rest)) = ids.split_first() {
            obj.insert("identifier".into(), first.clone());
            if !rest.is_empty() {
                let id_ext_url = format!("{CM_V5_PREFIX}identifier");
                let exts = rest
                    .iter()
                    .map(|id| json!({"url": id_ext_url, "valueIdentifier": id}))
                    .collect();
                append_extensions(obj, exts);
            }
        }
        changed = true;
    }
    changed |= rename_element(obj, "sourceScopeUri", "sourceUri");
    changed |= rename_element(obj, "targetScopeUri", "targetUri");
    if r3 {
        changed |= rename_element(obj, "sourceScopeCanonical", "sourceUri");
        changed |= rename_element(obj, "sourceCanonical", "sourceUri");
        changed |= rename_element(obj, "targetScopeCanonical", "targetUri");
        changed |= rename_element(obj, "targetCanonical", "targetUri");
    } else {
        changed |= rename_element(obj, "sourceScopeCanonical", "sourceCanonical");
        changed |= rename_element(obj, "targetScopeCanonical", "targetCanonical");
    }
    if let Some(Value::String(scope)) = obj.shift_remove("sourceScope") {
        if let Some((s, v)) = scope.split_once('|') {
            obj.insert("source".into(), Value::String(s.to_owned()));
            obj.insert("sourceVersion".into(), Value::String(v.to_owned()));
        } else {
            obj.insert("source".into(), Value::String(scope));
        }
        changed = true;
    }
    if let Some(Value::String(scope)) = obj.shift_remove("targetScope") {
        if let Some((t, v)) = scope.split_once('|') {
            obj.insert("target".into(), Value::String(t.to_owned()));
            obj.insert("targetVersion".into(), Value::String(v.to_owned()));
        } else {
            obj.insert("target".into(), Value::String(scope));
        }
        changed = true;
    }
    if let Some(groups) = obj.get_mut("group").and_then(Value::as_array_mut) {
        for g in groups.iter_mut() {
            if let Some(unmapped) = g.get_mut("unmapped") {
                changed |= unmapped_from_r5(unmapped, r3);
            }
            if let Some(elements) = g.get_mut("element").and_then(Value::as_array_mut) {
                for el in elements.iter_mut() {
                    changed |= element_from_r5(el, &attributes, r3);
                }
            }
        }
    }
    if r3 {
        changed |= convert_canonical_to_uri(cm);
    }
    changed
}

// ---------------------------------------------------------------------------
// CapabilityStatement conversions (tx/xversion/xv-capabiliityStatement.js)
// ---------------------------------------------------------------------------

/// Convert an R3/R4 `CapabilityStatement` JSON object in place to internal R5 shape.
pub fn capability_statement_to_r5(cs: &mut Value, source: Release) -> bool {
    if source != Release::R3 {
        return false;
    }
    let Some(obj) = cs.as_object_mut() else {
        return false;
    };
    let mut changed = false;
    if let Some(id) = obj.get("identifier")
        && !id.is_array()
        && !id.is_null()
    {
        let single = obj.shift_remove("identifier").unwrap();
        obj.insert("identifier".into(), Value::Array(vec![single]));
        changed = true;
    }
    if obj.shift_remove("acceptUnknown").is_some() {
        changed = true;
    }
    if let Some(rests) = obj.get_mut("rest").and_then(Value::as_array_mut) {
        for rest in rests.iter_mut() {
            if let Some(ops) = rest.get_mut("operation").and_then(Value::as_array_mut) {
                for op in ops.iter_mut() {
                    if let Some(reference) =
                        op["definition"]["reference"].as_str().map(str::to_owned)
                    {
                        op["definition"] = Value::String(reference);
                        changed = true;
                    }
                }
            }
        }
    }
    changed
}

/// Convert an R5 `CapabilityStatement` JSON object in place to `target` wire shape
/// (tx/xversion/xv-capabiliityStatement.js `capabilityStatementFromR5` + STU3 `acceptUnknown`).
pub fn capability_statement_from_r5(cs: &mut Value, target: Release) -> bool {
    if !target.is_legacy() {
        return false;
    }
    let Some(obj) = cs.as_object_mut() else {
        return false;
    };
    let mut changed = false;
    if obj.shift_remove("versionAlgorithmString").is_some() {
        changed = true;
    }
    if obj.shift_remove("versionAlgorithmCoding").is_some() {
        changed = true;
    }
    if target == Release::R4 {
        return changed;
    }
    // R3-specific conversions
    if let Some(Value::Array(ids)) = obj.get("identifier") {
        let first = ids.first().cloned();
        obj.shift_remove("identifier");
        if let Some(id) = first {
            obj.insert("identifier".into(), id);
        }
        changed = true;
    }
    if !obj.contains_key("acceptUnknown") {
        obj.insert("acceptUnknown".into(), Value::String("no".into()));
        changed = true;
    }
    if let Some(rests) = obj.get_mut("rest").and_then(Value::as_array_mut) {
        for rest in rests.iter_mut() {
            let Some(rest_obj) = rest.as_object_mut() else {
                continue;
            };
            // In STU3, CapabilityStatement.rest.resource has no `operation` element;
            // operations live at `rest.operation` with `definition: Reference`.
            let mut lifted = Vec::new();
            if let Some(resources) = rest_obj.get_mut("resource").and_then(Value::as_array_mut) {
                for res in resources.iter_mut() {
                    if let Some(res_obj) = res.as_object_mut()
                        && let Some(Value::Array(ops)) = res_obj.shift_remove("operation")
                    {
                        lifted.extend(ops);
                        changed = true;
                    }
                }
            }
            if !lifted.is_empty() {
                let existing = rest_obj
                    .entry("operation".to_owned())
                    .or_insert_with(|| Value::Array(Vec::new()));
                if let Some(arr) = existing.as_array_mut() {
                    // Place lifted resource operations before system operations (deduped by name)
                    let mut combined = Vec::with_capacity(lifted.len() + arr.len());
                    for op in lifted.into_iter().chain(arr.drain(..)) {
                        let name = op["name"].as_str().unwrap_or("");
                        if !name.is_empty()
                            && combined
                                .iter()
                                .any(|e: &Value| e["name"].as_str() == Some(name))
                        {
                            continue;
                        }
                        combined.push(op);
                    }
                    *arr = combined;
                }
            }
            if let Some(ops) = rest_obj.get_mut("operation").and_then(Value::as_array_mut) {
                for op in ops.iter_mut() {
                    if let Some(def) = op["definition"].as_str().map(str::to_owned) {
                        op["definition"] = json!({"reference": def});
                        changed = true;
                    }
                }
            }
        }
    }
    changed |= convert_canonical_to_uri(cs);
    changed
}

// ---------------------------------------------------------------------------
// TerminologyCapabilities conversions (tx/xversion/xv-terminologyCapabilities.js)
// ---------------------------------------------------------------------------

/// Convert an R3 (`Parameters`) or R4 `TerminologyCapabilities` JSON object in place to R5 shape.
pub fn terminology_capabilities_to_r5(tc: &mut Value, source: Release) -> bool {
    match source {
        Release::R5 | Release::R6 => false,
        Release::R4 => {
            let mut changed = false;
            if let Some(systems) = tc.get_mut("codeSystem").and_then(Value::as_array_mut) {
                for cs in systems.iter_mut() {
                    if let Some(obj) = cs.as_object_mut() {
                        for ext in take_extensions(obj, TC_CS_CONTENT_EXT) {
                            if let Some(cnt) = ext
                                .get("valueCode")
                                .or_else(|| ext.get("valueString"))
                                .cloned()
                            {
                                obj.insert("content".into(), cnt);
                                changed = true;
                            }
                        }
                    }
                }
            }
            changed
        }
        Release::R3 => {
            if tc["resourceType"] != "Parameters" {
                return false;
            }
            let mut out = json!({
                "resourceType": "TerminologyCapabilities",
                "status": "active",
                "kind": "instance",
                "codeSystem": []
            });
            if let Some(id) = tc.get("id") {
                out["id"] = id.clone();
            }
            let mut current_system_idx: Option<usize> = None;
            for param in tc["parameter"].as_array().into_iter().flatten() {
                match param["name"].as_str() {
                    Some("url") => {
                        if let Some(v) = param.get("valueUri") {
                            out["url"] = v.clone();
                        }
                    }
                    Some("version") => {
                        if let Some(idx) = current_system_idx {
                            if let Some(code) = param.get("valueCode") {
                                let sys = &mut out["codeSystem"][idx];
                                let versions = sys
                                    .as_object_mut()
                                    .unwrap()
                                    .entry("version".to_owned())
                                    .or_insert_with(|| Value::Array(Vec::new()));
                                versions.as_array_mut().unwrap().push(json!({"code": code}));
                            }
                        } else if let Some(v) =
                            param.get("valueCode").or_else(|| param.get("valueString"))
                        {
                            out["version"] = v.clone();
                        }
                    }
                    Some("date") => {
                        if let Some(v) = param.get("valueDateTime") {
                            out["date"] = v.clone();
                        }
                    }
                    Some("system") => {
                        let systems = out["codeSystem"].as_array_mut().unwrap();
                        systems.push(json!({"uri": param["valueUri"]}));
                        current_system_idx = Some(systems.len() - 1);
                    }
                    Some("expansion.parameter") => {
                        let exp = out
                            .as_object_mut()
                            .unwrap()
                            .entry("expansion".to_owned())
                            .or_insert_with(|| json!({"parameter": []}));
                        exp["parameter"]
                            .as_array_mut()
                            .unwrap()
                            .push(json!({"name": param["valueCode"]}));
                    }
                    _ => {}
                }
            }
            *tc = out;
            true
        }
    }
}

/// Convert an R5 `TerminologyCapabilities` JSON object in place to `target` wire shape
/// (tx/xversion/xv-terminologyCapabilities.js `terminologyCapabilitiesFromR5`).
///
/// For `Release::R3`, `TerminologyCapabilities` did not exist in STU3 and is converted to a
/// `Parameters` resource with `url`, `version`, `date`, `system`/`version`, and
/// `expansion.parameter` entries.
pub fn terminology_capabilities_from_r5(tc: &mut Value, target: Release) -> bool {
    match target {
        Release::R5 | Release::R6 => false,
        Release::R4 => {
            let Some(obj) = tc.as_object_mut() else {
                return false;
            };
            let mut changed =
                elements_to_extensions(obj, &[("identifier", TC_IDENTIFIER_EXT, "Identifier")]);
            changed |= elements_to_extensions(obj, TC_METADATA_SPECS);
            if let Some(systems) = obj.get_mut("codeSystem").and_then(Value::as_array_mut) {
                for cs in systems.iter_mut() {
                    if let Some(cs_obj) = cs.as_object_mut() {
                        changed |= elements_to_extensions(
                            cs_obj,
                            &[("content", TC_CS_CONTENT_EXT, "Code")],
                        );
                    }
                }
            }
            changed
        }
        Release::R3 => {
            let mut parameters = Vec::new();
            if let Some(url) = tc.get("url").filter(|v| !v.is_null()) {
                parameters.push(json!({"name": "url", "valueUri": url}));
            }
            if let Some(version) = tc.get("version").filter(|v| !v.is_null()) {
                parameters.push(json!({"name": "version", "valueCode": version}));
            }
            if let Some(date) = tc.get("date").filter(|v| !v.is_null()) {
                parameters.push(json!({"name": "date", "valueDateTime": date}));
            }
            for cs in tc["codeSystem"].as_array().into_iter().flatten() {
                parameters.push(json!({"name": "system", "valueUri": cs["uri"]}));
                let versions = cs["version"].as_array().map(Vec::as_slice).unwrap_or(&[]);
                if versions.is_empty() {
                    parameters.push(json!({"name": "version"}));
                } else {
                    for ver in versions {
                        if let Some(code) = ver.get("code").filter(|v| !v.is_null()) {
                            parameters.push(json!({"name": "version", "valueCode": code}));
                        } else {
                            parameters.push(json!({"name": "version"}));
                        }
                    }
                }
            }
            for exp_param in tc["expansion"]["parameter"]
                .as_array()
                .into_iter()
                .flatten()
            {
                if let Some(name) = exp_param.get("name").filter(|v| !v.is_null()) {
                    parameters.push(json!({"name": "expansion.parameter", "valueCode": name}));
                }
            }
            let mut out = json!({
                "resourceType": "Parameters",
                "parameter": parameters
            });
            if let Some(id) = tc.get("id").filter(|v| !v.is_null()) {
                out.as_object_mut()
                    .unwrap()
                    .shift_insert(1, "id".into(), id.clone());
            }
            *tc = out;
            true
        }
    }
}

// ---------------------------------------------------------------------------
// Parameters, Bundle, OperationOutcome & Dispatcher
// ---------------------------------------------------------------------------

fn product_for_legacy(product: &mut Value) -> bool {
    let Some(parts) = product.get_mut("part").and_then(Value::as_array_mut) else {
        return false;
    };
    let needs = parts
        .iter()
        .any(|pp| matches!(pp["name"].as_str(), Some("attribute" | "value")));
    if !needs {
        return false;
    }
    let mut out = Vec::with_capacity(parts.len());
    for pp in parts.drain(..) {
        match pp["name"].as_str() {
            Some("attribute") => {
                let uri = pp
                    .get("valueUri")
                    .or_else(|| pp.get("valueCanonical"))
                    .or_else(|| pp.get("valueString"))
                    .cloned()
                    .unwrap_or(Value::Null);
                out.push(json!({"name": "element", "valueUri": uri}));
            }
            Some("value") => {
                if let Some(vc) = pp.get("valueCoding").filter(|v| !v.is_null()) {
                    out.push(json!({"name": "concept", "valueCoding": vc}));
                } else if let Some(v) = pp
                    .get("valueCode")
                    .or_else(|| pp.get("valueString"))
                    .or_else(|| pp.get("valueBoolean"))
                    .or_else(|| pp.get("valueInteger"))
                    .filter(|v| !v.is_null())
                {
                    let code = match v {
                        Value::String(s) => s.clone(),
                        other => other.to_string(),
                    };
                    out.push(json!({"name": "concept", "valueCoding": {"code": code}}));
                }
            }
            _ => out.push(pp),
        }
    }
    *parts = out;
    true
}

fn match_parts_for_legacy(parts: &mut Vec<Value>, r3: bool) -> bool {
    let mut changed = false;
    let url_key = if r3 { "valueUri" } else { "valueCanonical" };
    if !parts.iter().any(|pp| pp["name"] == "source")
        && let Some(om) = parts
            .iter()
            .find(|pp| pp["name"] == "originMap")
            .and_then(|pp| pp.get("valueCanonical").or_else(|| pp.get("valueUri")))
            .cloned()
    {
        parts.push(json!({"name": "source", url_key: om}));
        changed = true;
    }
    if !parts.iter().any(|pp| pp["name"] == "equivalence")
        && let Some(rel) = parts
            .iter()
            .find(|pp| pp["name"] == "relationship")
            .and_then(|pp| pp["valueCode"].as_str())
    {
        let eq = match rel {
            "related-to" => Some("relatedto"),
            "equivalent" => Some("equivalent"),
            "source-is-narrower-than-target" => Some("wider"),
            "source-is-broader-than-target" => Some("narrower"),
            "not-related-to" => Some("unmatched"),
            _ => None,
        };
        if let Some(eq) = eq {
            parts.push(json!({"name": "equivalence", "valueCode": eq}));
            changed = true;
        }
    }
    let before = parts.len();
    parts.retain(|pp| pp["name"] != "relationship");
    if parts.len() != before {
        changed = true;
    }
    for pp in parts.iter_mut() {
        if pp["name"] == "product" {
            changed |= product_for_legacy(pp);
        }
    }
    changed
}

fn parameter_from_r5_depth(p: &mut Value, target: Release, top_level: bool, depth: usize) -> bool {
    if depth > MAX_CONVERT_DEPTH {
        return false;
    }
    let Some(obj) = p.as_object_mut() else {
        return false;
    };
    let r3 = target == Release::R3;
    let mut changed = false;
    if top_level && let Some(res) = obj.get_mut("resource") {
        changed |= resource_from_r5_depth(res, target, depth + 1);
    }
    if top_level
        && obj.get("name").and_then(Value::as_str) == Some("match")
        && let Some(parts) = obj.get_mut("part").and_then(Value::as_array_mut)
    {
        changed |= match_parts_for_legacy(parts, r3);
    }
    if r3 && (obj.contains_key("valueCanonical") || obj.contains_key("_valueCanonical")) {
        changed |= rename_element(obj, "valueCanonical", "valueUri");
    }
    if let Some(parts) = obj.get_mut("part").and_then(Value::as_array_mut) {
        for pp in parts.iter_mut() {
            changed |= parameter_from_r5_depth(pp, target, false, depth + 1);
        }
    }
    changed
}

/// Convert an R3/R4 `Parameters` resource in place to internal R5 shape
/// (tx/xversion/xv-parameters.js `parametersToR5`), converting all embedded resources.
pub fn parameters_to_r5(params: &mut Value, source: Release) -> bool {
    parameters_to_r5_depth(params, source, 0)
}

fn parameters_to_r5_depth(params: &mut Value, source: Release, depth: usize) -> bool {
    if !source.is_legacy() || depth > MAX_CONVERT_DEPTH {
        return false;
    }
    let Some(entries) = params.get_mut("parameter").and_then(Value::as_array_mut) else {
        return false;
    };
    let mut changed = false;
    for p in entries.iter_mut() {
        if let Some(res) = p.get_mut("resource") {
            changed |= resource_to_r5_depth(res, source, depth + 1);
        }
    }
    changed
}

/// Convert an R5 `Parameters` resource in place to `target` wire shape
/// (tx/xversion/xv-parameters.js `parametersFromR5`).
pub fn parameters_from_r5(params: &mut Value, target: Release) -> bool {
    parameters_from_r5_depth(params, target, 0)
}

fn parameters_from_r5_depth(params: &mut Value, target: Release, depth: usize) -> bool {
    if !target.is_legacy() || depth > MAX_CONVERT_DEPTH {
        return false;
    }
    let Some(entries) = params.get_mut("parameter").and_then(Value::as_array_mut) else {
        return false;
    };
    let mut changed = false;
    for p in entries.iter_mut() {
        changed |= parameter_from_r5_depth(p, target, true, depth + 1);
    }
    changed
}

/// Convert an R3/R4 `Bundle` in place to internal R5 shape (tx/xversion/xv-bundle.js).
pub fn bundle_to_r5(bundle: &mut Value, source: Release) -> bool {
    bundle_to_r5_depth(bundle, source, 0)
}

fn bundle_to_r5_depth(bundle: &mut Value, source: Release, depth: usize) -> bool {
    if !source.is_legacy() || depth > MAX_CONVERT_DEPTH {
        return false;
    }
    let Some(entries) = bundle.get_mut("entry").and_then(Value::as_array_mut) else {
        return false;
    };
    let mut changed = false;
    for entry in entries.iter_mut() {
        if let Some(res) = entry.get_mut("resource") {
            changed |= resource_to_r5_depth(res, source, depth + 1);
        }
    }
    changed
}

/// Convert an R5 `Bundle` in place to `target` wire shape (tx/xversion/xv-bundle.js).
pub fn bundle_from_r5(bundle: &mut Value, target: Release) -> bool {
    bundle_from_r5_depth(bundle, target, 0)
}

fn bundle_from_r5_depth(bundle: &mut Value, target: Release, depth: usize) -> bool {
    if !target.is_legacy() || depth > MAX_CONVERT_DEPTH {
        return false;
    }
    let Some(obj) = bundle.as_object_mut() else {
        return false;
    };
    let mut changed = false;
    if target == Release::R3 && obj.shift_remove("timestamp").is_some() {
        changed = true;
    }
    if let Some(entries) = obj.get_mut("entry").and_then(Value::as_array_mut) {
        for entry in entries.iter_mut() {
            if let Some(res) = entry.get_mut("resource") {
                changed |= resource_from_r5_depth(res, target, depth + 1);
            }
        }
    }
    changed
}

/// Convert an `OperationOutcome` to internal R5 shape (no-op across R3/R4/R5, matching
/// tx/xversion/xv-operationoutcome.js).
pub fn operation_outcome_to_r5(_oo: &mut Value, _source: Release) -> bool {
    false
}

/// Convert an `OperationOutcome` from internal R5 shape (no-op across R3/R4/R5, matching
/// tx/xversion/xv-operationoutcome.js).
pub fn operation_outcome_from_r5(_oo: &mut Value, _target: Release) -> bool {
    false
}

/// Dispatch conversion of any supported FHIR resource from `source` to internal R5 shape
/// (tx/xversion/xv-resource.js `convertResourceToR5`).
pub fn resource_to_r5(resource: &mut Value, source: Release) -> bool {
    resource_to_r5_depth(resource, source, 0)
}

fn resource_to_r5_depth(resource: &mut Value, source: Release, depth: usize) -> bool {
    if !source.is_legacy() || depth > MAX_CONVERT_DEPTH {
        return false;
    }
    match resource["resourceType"].as_str() {
        Some("CodeSystem") => codesystem_to_r5(resource, source),
        Some("ValueSet") => valueset_to_r5(resource, source),
        Some("ConceptMap") => conceptmap_to_r5(resource, source),
        Some("Parameters") => parameters_to_r5_depth(resource, source, depth + 1),
        Some("CapabilityStatement") => capability_statement_to_r5(resource, source),
        Some("TerminologyCapabilities") => terminology_capabilities_to_r5(resource, source),
        Some("Bundle") => bundle_to_r5_depth(resource, source, depth + 1),
        Some("OperationOutcome") => operation_outcome_to_r5(resource, source),
        _ => false,
    }
}

/// Dispatch conversion of any supported FHIR resource from internal R5 shape to `target`
/// (tx/xversion/xv-resource.js `convertResourceFromR5`).
pub fn resource_from_r5(resource: &mut Value, target: Release) -> bool {
    resource_from_r5_depth(resource, target, 0)
}

fn resource_from_r5_depth(resource: &mut Value, target: Release, depth: usize) -> bool {
    if !target.is_legacy() || depth > MAX_CONVERT_DEPTH {
        return false;
    }
    match resource["resourceType"].as_str() {
        Some("CodeSystem") => codesystem_from_r5(resource, target),
        Some("ValueSet") => valueset_from_r5_for(resource, target),
        Some("ConceptMap") => conceptmap_from_r5(resource, target),
        Some("Parameters") => parameters_from_r5_depth(resource, target, depth + 1),
        Some("CapabilityStatement") => capability_statement_from_r5(resource, target),
        Some("TerminologyCapabilities") => terminology_capabilities_from_r5(resource, target),
        Some("Bundle") => bundle_from_r5_depth(resource, target, depth + 1),
        Some("OperationOutcome") => operation_outcome_from_r5(resource, target),
        _ => false,
    }
}

fn find_bytes(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    if needle.is_empty() || needle.len() > haystack.len() {
        return None;
    }
    haystack.windows(needle.len()).position(|w| w == needle)
}

/// Fast byte pre-check on compact JSON bytes for whether a serialized `ValueSet` could contain
/// any R5-only element that `valueset_from_r5` converts for R4.
pub fn valueset_bytes_may_need_r4_conversion(bytes: &[u8]) -> bool {
    const NEEDLES: &[&[u8]] = &[
        b"\"property\":[",
        b"\"_property\":",
        b"\"child-of\"",
        b"\"descendent-leaf\"",
        b"\"additionalUse\"",
        b"\"next\":",
        b"\"_next\":",
        b"\"versionAlgorithm",
        b"\"_versionAlgorithm",
        b"\"copyrightLabel\"",
        b"\"_copyrightLabel\"",
        b"\"approvalDate\"",
        b"\"_approvalDate\"",
        b"\"lastReviewDate\"",
        b"\"_lastReviewDate\"",
        b"\"effectivePeriod\"",
        b"\"topic\"",
        b"\"author\"",
        b"\"editor\"",
        b"\"reviewer\"",
        b"\"endorser\"",
        b"\"relatedArtifact\"",
    ];
    if NEEDLES.iter().any(|n| find_bytes(bytes, n).is_some()) {
        return true;
    }
    if let Some(compose_at) = find_bytes(bytes, b"\"compose\":") {
        let tail = &bytes[compose_at..];
        if find_bytes(tail, b"\"copyright\":").is_some()
            || find_bytes(tail, b"\"_copyright\":").is_some()
        {
            return true;
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn r3_valueset_round_trip_extensible_filters_properties_and_canonical() {
        // R3 -> R5: removes extensible, unpacks compose.property, filter._op, expansion extensions
        let mut r3 = json!({
            "resourceType": "ValueSet",
            "url": "http://example.org/vs/r3",
            "status": "active",
            "extensible": true,
            "compose": {
                "extension": [{"url": COMPOSE_PROPERTY_EXT, "valueString": "status"}],
                "include": [{
                    "system": "http://example.org/cs",
                    "filter": [{"property": "concept", "_op": {"extension": [{"url": FILTER_OP_EXT, "valueCode": "child-of"}]}, "value": "A"}]
                }]
            },
            "expansion": {
                "timestamp": "2026-01-01T00:00:00Z",
                "extension": [
                    {"url": EXPANSION_NEXT_EXT, "valueUri": "http://example.org/next"},
                    {"url": PROPERTY_DECL, "extension": [{"url": "code", "valueCode": "status"}, {"url": "uri", "valueUri": "urn:status"}]}
                ],
                "contains": [{
                    "system": "http://example.org/cs",
                    "code": "A",
                    "designation": [{
                        "value": "Alpha",
                        "extension": [{"url": VS_ADDITIONAL_USE_EXT, "valueCoding": {"system": "urn:u", "code": "alt"}}]
                    }],
                    "extension": [{
                        "url": PROPERTY_VALUE,
                        "extension": [{"url": "code", "valueCode": "status"}, {"url": "value", "valueCode": "active"}]
                    }]
                }]
            }
        });
        assert!(valueset_to_r5(&mut r3, Release::R3));
        assert!(r3.get("extensible").is_none());
        assert_eq!(r3["compose"]["property"], json!(["status"]));
        assert_eq!(r3["compose"]["include"][0]["filter"][0]["op"], "child-of");
        assert!(
            r3["compose"]["include"][0]["filter"][0]
                .get("_op")
                .is_none()
        );
        assert_eq!(r3["expansion"]["next"], "http://example.org/next");
        assert_eq!(
            r3["expansion"]["property"],
            json!([{"code": "status", "uri": "urn:status"}])
        );
        assert_eq!(
            r3["expansion"]["contains"][0]["property"],
            json!([{"code": "status", "valueCode": "active"}])
        );
        assert_eq!(
            r3["expansion"]["contains"][0]["designation"][0]["additionalUse"],
            json!([{"system": "urn:u", "code": "alt"}])
        );

        // R5 -> R3: moves R5 metadata, filter ops, properties, and converts valueCanonical -> valueUri
        r3["versionAlgorithmString"] = json!("semver");
        r3["expansion"]["parameter"] = json!([
            {"name": "used-supplement", "valueCanonical": "http://example.org/cs/supp|1"}
        ]);
        r3["compose"]["include"][0]["filter"]
            .as_array_mut()
            .unwrap()
            .push(json!({"property": "x", "op": "of", "value": "http://example.org/vs"}));

        assert!(valueset_from_r5_for(&mut r3, Release::R3));
        assert!(r3.get("versionAlgorithmString").is_none());
        assert!(
            r3["extension"]
                .as_array()
                .unwrap()
                .iter()
                .any(|e| e["url"] == VERSION_ALGORITHM_EXT && e["valueString"] == "semver")
        );
        assert!(r3["compose"].get("property").is_none());
        assert!(r3["compose"]["include"][0]["filter"][0].get("op").is_none());
        assert_eq!(
            r3["compose"]["include"][0]["filter"][0]["_op"]["extension"][0]["valueCode"],
            "child-of"
        );
        assert!(r3["compose"]["include"][0]["filter"][1].get("op").is_none());
        assert_eq!(
            r3["compose"]["include"][0]["filter"][1]["_op"]["extension"][0]["valueCode"],
            "of"
        );
        assert_eq!(
            r3["expansion"]["parameter"][0],
            json!({"name": "used-supplement", "valueUri": "http://example.org/cs/supp|1"})
        );
        assert!(r3["expansion"].get("property").is_none());
        assert!(r3["expansion"]["contains"][0].get("property").is_none());
        assert!(
            r3["expansion"]["contains"][0]["designation"][0]
                .get("additionalUse")
                .is_none()
        );
    }

    #[test]
    fn r3_codesystem_identifier_subsumes_decimal_supplements_and_filters() {
        // R3 -> R5: single identifier -> array, codesystem-subsumes modifierExtension -> child property
        let mut cs = json!({
            "resourceType": "CodeSystem",
            "url": "http://example.org/cs/r3",
            "status": "active",
            "content": "complete",
            "identifier": {"system": "urn:ietf:rfc:3986", "value": "urn:oid:1.2.3"},
            "concept": [{
                "code": "parent",
                "modifierExtension": [{"url": EXT_R3_SUBSUMES, "valueCode": "child1"}]
            }, {
                "code": "child1"
            }]
        });
        assert!(codesystem_to_r5(&mut cs, Release::R3));
        assert_eq!(
            cs["identifier"],
            json!([{"system": "urn:ietf:rfc:3986", "value": "urn:oid:1.2.3"}])
        );
        assert!(cs["concept"][0].get("modifierExtension").is_none());
        assert_eq!(
            cs["concept"][0]["property"],
            json!([{"code": "child", "valueCode": "child1"}])
        );
        assert_eq!(cs["property"][0]["uri"], CHILD_PROPERTY_URI);

        // R5 -> R3: array identifier -> single, supplements removed, decimal properties dropped,
        // R5-only filter operators removed, additionalUse -> extension
        let mut r5_cs = json!({
            "resourceType": "CodeSystem",
            "url": "http://example.org/cs/r5",
            "status": "active",
            "content": "complete",
            "supplements": "http://example.org/cs/base",
            "versionAlgorithmString": "semver",
            "identifier": [
                {"system": "urn:a", "value": "1"},
                {"system": "urn:b", "value": "2"}
            ],
            "filter": [
                {"code": "concept", "operator": ["is-a", "child-of", "descendent-leaf"], "value": "code"},
                {"code": "r5only", "operator": ["child-of"], "value": "code"}
            ],
            "property": [
                {"code": "weight", "type": "decimal"},
                {"code": "label", "type": "string"}
            ],
            "concept": [{
                "code": "a",
                "designation": [{"value": "A", "additionalUse": [{"system": "urn:u", "code": "x"}]}],
                "property": [
                    {"code": "weight", "valueDecimal": 1.5},
                    {"code": "label", "valueString": "ok"}
                ]
            }]
        });
        assert!(codesystem_from_r5(&mut r5_cs, Release::R3));
        assert_eq!(
            r5_cs["identifier"],
            json!({"system": "urn:a", "value": "1"})
        );
        assert!(r5_cs.get("supplements").is_none());
        assert!(r5_cs.get("versionAlgorithmString").is_none());
        assert_eq!(
            r5_cs["filter"],
            json!([{"code": "concept", "operator": ["is-a"], "value": "code"}])
        );
        assert_eq!(
            r5_cs["property"],
            json!([{"code": "label", "type": "string"}])
        );
        assert_eq!(
            r5_cs["concept"][0]["property"],
            json!([{"code": "label", "valueString": "ok"}])
        );
        assert!(
            r5_cs["concept"][0]["designation"][0]
                .get("additionalUse")
                .is_none()
        );
        assert_eq!(
            r5_cs["concept"][0]["designation"][0]["extension"][0]["url"],
            CS_ADDITIONAL_USE_EXT
        );
    }

    #[test]
    fn r3_conceptmap_scope_dependson_code_equivalence_and_nomap() {
        // R3 -> R5: sourceReference, targetReference, dependsOn.code -> value, equivalence -> relationship,
        // unmatched -> noMap, unmapped.mode provided -> use-source-code, url -> otherMap
        let mut cm = json!({
            "resourceType": "ConceptMap",
            "url": "http://example.org/cm/r3",
            "status": "active",
            "identifier": {"system": "urn:id", "value": "cm1"},
            "sourceReference": {"reference": "http://example.org/vs/src"},
            "targetReference": {"reference": "http://example.org/vs/tgt"},
            "group": [{
                "source": "http://example.org/cs/a",
                "target": "http://example.org/cs/b",
                "element": [
                    {
                        "code": "a1",
                        "target": [{
                            "code": "b1",
                            "equivalence": "wider",
                            "dependsOn": [{
                                "property": "http://example.org/prop",
                                "system": "http://example.org/cs/dep",
                                "code": "d1",
                                "display": "Dep 1"
                            }],
                            "product": [{
                                "property": "http://example.org/prod",
                                "system": "http://example.org/cs/p",
                                "code": "p1"
                            }]
                        }]
                    },
                    {
                        "code": "a2",
                        "target": [{
                            "equivalence": "unmatched",
                            "comment": "No equivalent"
                        }]
                    }
                ],
                "unmapped": {
                    "mode": "other-map",
                    "url": "http://example.org/cm/other"
                }
            }]
        });
        assert!(conceptmap_to_r5(&mut cm, Release::R3));
        assert_eq!(
            cm["identifier"],
            json!([{"system": "urn:id", "value": "cm1"}])
        );
        assert_eq!(
            cm["sourceReference"],
            json!({"reference": "http://example.org/vs/src"})
        );
        assert_eq!(
            cm["targetReference"],
            json!({"reference": "http://example.org/vs/tgt"})
        );
        assert!(cm.get("sourceScopeUri").is_none());
        assert!(cm.get("targetScopeUri").is_none());
        assert_eq!(
            cm["group"][0]["element"][0]["target"][0]["relationship"],
            "source-is-narrower-than-target"
        );
        assert_eq!(
            cm["group"][0]["element"][0]["target"][0]["dependsOn"][0]["value"],
            "d1"
        );
        assert_eq!(
            cm["group"][0]["element"][0]["target"][0]["product"][0]["value"],
            "p1"
        );
        assert_eq!(cm["group"][0]["element"][1]["noMap"], true);
        assert_eq!(cm["group"][0]["element"][1]["comment"], "No equivalent");
        assert!(cm["group"][0]["element"][1].get("target").is_none());
        assert_eq!(
            cm["group"][0]["unmapped"]["otherMap"],
            "http://example.org/cm/other"
        );

        // R5 -> R3: sourceScopeCanonical -> sourceUri, relationship -> equivalence,
        // additionalAttribute + attribute + valueCoding -> property + system + code + display,
        // noMap -> unmatched target, unmapped.otherMap -> url, zero valueCanonical anywhere
        let mut r5 = json!({
            "resourceType": "ConceptMap",
            "url": "http://example.org/cm/r5",
            "status": "active",
            "identifier": [{"system": "urn:id", "value": "1"}],
            "sourceScopeCanonical": "http://example.org/vs/src",
            "targetScopeCanonical": "http://example.org/vs/tgt",
            "additionalAttribute": [{"code": "ctx", "uri": "http://example.org/prop/ctx", "type": "Coding"}],
            "group": [{
                "source": "http://example.org/cs/a",
                "target": "http://example.org/cs/b",
                "element": [
                    {
                        "code": "a1",
                        "target": [{
                            "code": "b1",
                            "relationship": "source-is-broader-than-target",
                            "dependsOn": [{
                                "attribute": "ctx",
                                "valueCoding": {"system": "http://example.org/cs/ctx", "code": "c1", "display": "Ctx 1"}
                            }],
                            "product": [{
                                "attribute": "ctx",
                                "valueCode": "p1"
                            }]
                        }]
                    },
                    {
                        "code": "a2",
                        "noMap": true,
                        "comment": "Cannot map"
                    }
                ],
                "unmapped": {
                    "mode": "use-source-code",
                    "valueSet": "http://example.org/vs/unmapped"
                }
            }]
        });
        assert!(conceptmap_from_r5(&mut r5, Release::R3));
        assert_eq!(r5["identifier"], json!({"system": "urn:id", "value": "1"}));
        assert_eq!(r5["sourceUri"], "http://example.org/vs/src");
        assert_eq!(r5["targetUri"], "http://example.org/vs/tgt");
        assert!(r5.get("sourceCanonical").is_none());
        assert!(r5.get("additionalAttribute").is_none());
        let t0 = &r5["group"][0]["element"][0]["target"][0];
        assert_eq!(t0["equivalence"], "narrower");
        assert!(t0.get("relationship").is_none());
        assert_eq!(
            t0["dependsOn"][0],
            json!({
                "property": "http://example.org/prop/ctx",
                "system": "http://example.org/cs/ctx",
                "code": "c1",
                "display": "Ctx 1"
            })
        );
        assert_eq!(
            t0["product"][0],
            json!({
                "property": "http://example.org/prop/ctx",
                "code": "p1"
            })
        );
        assert_eq!(
            r5["group"][0]["element"][1]["target"][0],
            json!({"equivalence": "unmatched", "comment": "Cannot map"})
        );
        assert_eq!(r5["group"][0]["unmapped"]["mode"], "provided");
        assert!(!r5.to_string().contains("valueCanonical"));
    }

    #[test]
    fn r3_parameters_converts_value_canonical_recursively_and_translate_matches() {
        let mut params = json!({
            "resourceType": "Parameters",
            "parameter": [
                {"name": "result", "valueBoolean": true},
                {"name": "x-caused-by-unknown-system", "valueCanonical": "http://example.org/cs"},
                {
                    "name": "match",
                    "part": [
                        {"name": "relationship", "valueCode": "source-is-narrower-than-target"},
                        {"name": "concept", "valueCoding": {"system": "urn:b", "code": "b1"}},
                        {"name": "originMap", "valueCanonical": "http://example.org/cm/1"},
                        {
                            "name": "product",
                            "part": [
                                {"name": "attribute", "valueUri": "http://example.org/attr"},
                                {"name": "value", "valueCode": "v1"}
                            ]
                        }
                    ]
                },
                {
                    "name": "validation",
                    "resource": {
                        "resourceType": "Parameters",
                        "parameter": [
                            {"name": "x-caused-by-unknown-system", "valueCanonical": "http://example.org/nested"}
                        ]
                    }
                }
            ]
        });
        assert!(parameters_from_r5(&mut params, Release::R3));
        assert!(!params.to_string().contains("valueCanonical"));
        assert_eq!(params["parameter"][1]["valueUri"], "http://example.org/cs");
        let match_parts = params["parameter"][2]["part"].as_array().unwrap();
        assert!(
            match_parts
                .iter()
                .any(|p| p["name"] == "equivalence" && p["valueCode"] == "wider")
        );
        assert!(!match_parts.iter().any(|p| p["name"] == "relationship"));
        assert!(
            match_parts
                .iter()
                .any(|p| p["name"] == "originMap" && p["valueUri"] == "http://example.org/cm/1")
        );
        assert!(
            match_parts
                .iter()
                .any(|p| p["name"] == "source" && p["valueUri"] == "http://example.org/cm/1")
        );
        let prod = match_parts.iter().find(|p| p["name"] == "product").unwrap();
        assert_eq!(
            prod["part"],
            json!([
                {"name": "element", "valueUri": "http://example.org/attr"},
                {"name": "concept", "valueCoding": {"code": "v1"}}
            ])
        );
        assert_eq!(
            params["parameter"][3]["resource"]["parameter"][0]["valueUri"],
            "http://example.org/nested"
        );
    }

    #[test]
    fn r3_capability_statement_and_terminology_capabilities_conversion() {
        let mut cs = json!({
            "resourceType": "CapabilityStatement",
            "id": "FhirServer",
            "fhirVersion": "3.0.2",
            "extension": [{
                "url": "http://hl7.org/fhir/uv/application-feature/StructureDefinition/feature",
                "extension": [{"url": "definition", "valueCanonical": "http://example.org/feat"}]
            }],
            "rest": [{
                "mode": "server",
                "resource": [{
                    "type": "ValueSet",
                    "operation": [{"name": "expand", "definition": "http://hl7.org/fhir/OperationDefinition/ValueSet-expand"}]
                }],
                "operation": [{"name": "versions", "definition": "http://hl7.org/fhir/OperationDefinition/fhir-versions"}]
            }]
        });
        assert!(capability_statement_from_r5(&mut cs, Release::R3));
        assert_eq!(cs["acceptUnknown"], "no");
        assert!(!cs.to_string().contains("valueCanonical"));
        assert_eq!(
            cs["extension"][0]["extension"][0]["valueUri"],
            "http://example.org/feat"
        );
        assert!(cs["rest"][0]["resource"][0].get("operation").is_none());
        assert_eq!(
            cs["rest"][0]["operation"],
            json!([
                {"name": "expand", "definition": {"reference": "http://hl7.org/fhir/OperationDefinition/ValueSet-expand"}},
                {"name": "versions", "definition": {"reference": "http://hl7.org/fhir/OperationDefinition/fhir-versions"}}
            ])
        );

        let mut tc = json!({
            "resourceType": "TerminologyCapabilities",
            "id": "FhirServer",
            "url": "http://example.org/r3/TerminologyCapabilities/tx",
            "version": "1.0.0",
            "date": "2026-11-17",
            "status": "active",
            "kind": "instance",
            "codeSystem": [
                {"uri": "http://example.org/cs/a", "version": [{"code": "1.0"}, {"code": "2.0"}]},
                {"uri": "http://example.org/cs/b"}
            ],
            "expansion": {
                "parameter": [{"name": "url"}, {"name": "filter"}]
            }
        });
        assert!(terminology_capabilities_from_r5(&mut tc, Release::R3));
        assert_eq!(tc["resourceType"], "Parameters");
        assert_eq!(tc["id"], "FhirServer");
        assert_eq!(
            tc["parameter"],
            json!([
                {"name": "url", "valueUri": "http://example.org/r3/TerminologyCapabilities/tx"},
                {"name": "version", "valueCode": "1.0.0"},
                {"name": "date", "valueDateTime": "2026-11-17"},
                {"name": "system", "valueUri": "http://example.org/cs/a"},
                {"name": "version", "valueCode": "1.0"},
                {"name": "version", "valueCode": "2.0"},
                {"name": "system", "valueUri": "http://example.org/cs/b"},
                {"name": "version"},
                {"name": "expansion.parameter", "valueCode": "url"},
                {"name": "expansion.parameter", "valueCode": "filter"}
            ])
        );
        // Round-trip back to R5 TerminologyCapabilities
        assert!(terminology_capabilities_to_r5(&mut tc, Release::R3));
        assert_eq!(tc["resourceType"], "TerminologyCapabilities");
        assert_eq!(
            tc["url"],
            "http://example.org/r3/TerminologyCapabilities/tx"
        );
        assert_eq!(tc["codeSystem"][0]["uri"], "http://example.org/cs/a");
        assert_eq!(
            tc["codeSystem"][0]["version"],
            json!([{"code": "1.0"}, {"code": "2.0"}])
        );
        assert_eq!(tc["codeSystem"][1]["uri"], "http://example.org/cs/b");
        assert_eq!(
            tc["expansion"]["parameter"],
            json!([{"name": "url"}, {"name": "filter"}])
        );
    }

    #[test]
    fn r3_bundle_strips_timestamp_and_converts_entries() {
        let mut bundle = json!({
            "resourceType": "Bundle",
            "type": "searchset",
            "timestamp": "2026-01-01T00:00:00Z",
            "entry": [{
                "resource": {
                    "resourceType": "CodeSystem",
                    "url": "http://example.org/cs",
                    "status": "active",
                    "content": "complete",
                    "supplements": "http://example.org/base",
                    "identifier": [{"system": "urn:x", "value": "1"}]
                }
            }]
        });
        assert!(bundle_from_r5(&mut bundle, Release::R3));
        assert!(bundle.get("timestamp").is_none());
        assert!(bundle["entry"][0]["resource"].get("supplements").is_none());
        assert_eq!(
            bundle["entry"][0]["resource"]["identifier"],
            json!({"system": "urn:x", "value": "1"})
        );
    }
}
