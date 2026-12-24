use super::answer::{Param, Val};
use serde_json::{Value, json};
use std::borrow::Cow;

pub(super) fn list<'a>(v: &'a Value, key: &str) -> &'a [Value] {
    crate::get(v, key)
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or_default()
}

pub(super) fn field<'a>(v: &'a Value, key: &str) -> Option<&'a str> {
    crate::get(v, key).and_then(Value::as_str)
}

/// A parameter's value[x]. With more than one (not valid FHIR), the one FHIRsmith reads: the
/// first of its list of types (tx/workers/worker.js getParameterValue).
pub(super) fn typed(v: &Value) -> Option<(&str, &Value)> {
    let object = v.as_object()?;
    let mut typed = object.iter().filter(|(k, _)| {
        k.starts_with("value") && k.chars().nth(5).is_some_and(|c| c.is_ascii_uppercase())
    });
    let first = typed.next()?;
    if typed.next().is_none() {
        return Some((first.0.as_str(), first.1));
    }
    VALUE_PRIORITY
        .iter()
        .find_map(|k| object.get_key_value(*k))
        .or(Some(first))
        .map(|(k, v)| (k.as_str(), v))
}

/// FHIRsmith's order of value types (tx/workers/worker.js getParameterValue).
const VALUE_PRIORITY: &[&str] = &[
    "valueString",
    "valueCode",
    "valueUri",
    "valueCanonical",
    "valueUrl",
    "valueBoolean",
    "valueInteger",
    "valueDecimal",
    "valueId",
    "valueDateTime",
    "valueDate",
    "valueTime",
    "valueCoding",
    "valueCodeableConcept",
    "valueIdentifier",
    "valueQuantity",
];

/// The names of the request's parameters, while an operation reads them (`NamesRead`): a
/// parameter the request does not have is known absent without a scan of its parameters.
/// (Made from the request alone, for the request; nothing outlives it.)
struct Present {
    /// the address of the Parameters resource the names are of
    params: usize,
    /// each name's `name_hash`, sorted (two names with one hash only cost a scan)
    names: Vec<u64>,
}
/// FNV-1a of a name.
fn name_hash(name: &str) -> u64 {
    name.bytes().fold(0xcbf2_9ce4_8422_2325, |h, b| {
        (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3)
    })
}
thread_local! {
    static PRESENT: std::cell::RefCell<Vec<Present>> = const { std::cell::RefCell::new(Vec::new()) };
}
/// A request with this many parameters or more has its names read once (`names_read`).
const NAMES_READ_FROM: usize = 64;

/// While this lives, a read of `params` (by its address) for a name it has no parameter of
/// does not scan its parameters. `params` must outlive it, and is not changed meanwhile: it
/// is borrowed for the guard's life.
pub(super) struct NamesRead<'a> {
    held: bool,
    _params: std::marker::PhantomData<&'a Value>,
}
pub(super) fn names_read(params: &Value) -> NamesRead<'_> {
    let entries = list(params, "parameter");
    let held = entries.len() >= NAMES_READ_FROM;
    if held {
        let mut names: Vec<u64> = entries
            .iter()
            .filter_map(|p| field(p, "name"))
            .map(name_hash)
            .collect();
        names.sort_unstable();
        names.dedup();
        PRESENT.with(|present| {
            present.borrow_mut().push(Present {
                params: params as *const Value as usize,
                names,
            })
        });
    }
    NamesRead {
        held,
        _params: std::marker::PhantomData,
    }
}
impl Drop for NamesRead<'_> {
    fn drop(&mut self) {
        if self.held {
            PRESENT.with(|present| present.borrow_mut().pop());
        }
    }
}
/// Whether `params` is known to have no parameter `name` (`names_read`).
fn absent(params: &Value, name: &str) -> bool {
    PRESENT.with(|present| {
        present.borrow().iter().rev().any(|p| {
            p.params == params as *const Value as usize
                && p.names.binary_search(&name_hash(name)).is_err()
        })
    })
}

pub(super) fn values<'a>(params: &'a Value, name: &'a str) -> impl Iterator<Item = &'a Value> {
    let entries = if absent(params, name) {
        &[]
    } else {
        list(params, "parameter")
    };
    entries
        .iter()
        .filter(move |p| field(p, "name") == Some(name))
        .filter_map(|p| p.get("resource").or_else(|| typed(p).map(|(_, v)| v)))
}

/// A parameter's `resource`, as FHIRsmith reads a resource parameter (worker.js
/// getResourceParam: a value of another type is no resource)
pub(super) fn resource<'a>(params: &'a Value, name: &str) -> Option<&'a Value> {
    if absent(params, name) {
        return None;
    }
    list(params, "parameter")
        .iter()
        .find(|p| field(p, "name") == Some(name))
        .and_then(|p| p.get("resource"))
}

pub(super) fn arg<'a>(params: &'a Value, name: &str) -> Option<&'a Value> {
    if absent(params, name) {
        return None;
    }
    list(params, "parameter")
        .iter()
        .find(|p| field(p, "name") == Some(name))
        .and_then(|p| p.get("resource").or_else(|| typed(p).map(|(_, v)| v)))
}

pub(super) fn string<'a>(params: &'a Value, name: &str) -> Option<&'a str> {
    arg(params, name).and_then(Value::as_str)
}

pub(super) fn flag(params: &Value, name: &str) -> bool {
    arg(params, name).is_some_and(|v| v == true || v == "true")
}

pub(super) fn parameters(parts: Vec<Value>) -> Value {
    let mut out = json!({"resourceType":"Parameters"});
    if !parts.is_empty() {
        out["parameter"] = parts.into();
    }
    out
}

pub(super) fn part(name: &str, kind: &str, value: impl Into<Value>) -> Value {
    // (built by hand: `json!` would copy the value)
    let mut part = serde_json::Map::with_capacity(2);
    part.insert("name".to_owned(), name.into());
    part.insert(kind.to_owned(), value.into());
    Value::Object(part)
}

impl crate::release::Release {
    // A Parameters part carries primitive metadata beside its value[x] (R5).
    fn lookup_part<'a>(
        self,
        name: &'static str,
        kind: &'a str,
        fact: &'a Value,
        field: &str,
        value: impl Into<Val<'a>>,
    ) -> Param<'a> {
        let output = Param::value(name, kind, value);
        if self == Self::R5
            && let Some(meta) = fact.get(format!("_{field}"))
        {
            return output.with_meta(Cow::Borrowed(meta));
        }
        output
    }

    /// A designation's parts (tx/workers/lookup.js: language, use, status, value); `status`
    /// stands for the designation's when it has none.
    pub(super) fn lookup_designation_parts<'a>(
        self,
        designation: &'a crate::fact::Designation,
        status: Option<&'a str>,
        out: &mut Vec<Param<'a>>,
    ) {
        for (name, kind) in [
            ("language", "valueCode"),
            ("use", "valueCoding"),
            ("status", "valueCode"),
            ("value", "valueString"),
        ] {
            let value = match designation.member(name) {
                Some(value) => Some(Val::from(value)),
                None if name == "status" => status.map(Val::from),
                None => None,
            };
            if let Some(value) = value {
                let mut part = Param::value(name, kind, value);
                if self == Self::R5
                    && let Some(meta) = designation.extra(&format!("_{name}"))
                {
                    part = part.with_meta(Cow::Borrowed(meta));
                }
                out.push(part);
            }
        }
    }

    pub(super) fn lookup_property_parts<'a>(
        self,
        prop: &'a crate::fact::Property,
        code: &'a str,
        value: &'a crate::fact::PropValue,
    ) -> Vec<Param<'a>> {
        let kind = value.key();
        let mut value_part = Param::value("value", kind, Val::from(value));
        if self == Self::R5
            && let Some(meta) = prop.extra(&format!("_{kind}"))
        {
            value_part = value_part.with_meta(Cow::Borrowed(meta));
        }
        let mut out = vec![Param::value("code", "valueCode", code), value_part];
        // (a supplement's property names no source: cs-cs.js extendLookup)
        if self == Self::R5 {
            for sub in prop.extra("subProperty").map_or(&[][..], |v| list_of(v)) {
                if let Some((kind, value)) = typed(sub) {
                    let value_part = self.lookup_part("value", kind, sub, kind, value);
                    out.push(Param::parts(
                        "subproperty",
                        vec![Param::value("code", "valueCode", &sub["code"]), value_part],
                    ));
                }
            }
        }
        out
    }
}

pub(super) use crate::release::{PROPERTY_DECL, PROPERTY_VALUE};

pub(super) fn abstract_code(f: &Value) -> bool {
    f["abstract"].as_bool().unwrap_or_else(|| {
        list(f, "property")
            .iter()
            .any(|p| p["code"] == "notSelectable" && p["valueBoolean"] == true)
    })
}

/// The items of a JSON array (none of anything else).
fn list_of(v: &Value) -> &[Value] {
    v.as_array().map(Vec::as_slice).unwrap_or_default()
}

pub(super) fn standards_status(resource: &impl crate::fact::Extensions) -> Option<&str> {
    resource
        .extensions()
        .iter()
        .find(|ext| {
            ext["url"]
                == "http://hl7.org/fhir/StructureDefinition/structuredefinition-standards-status"
        })
        .and_then(|ext| field(ext, "valueCode"))
}
