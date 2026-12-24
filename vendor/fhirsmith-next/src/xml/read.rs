use super::schema::{
    EXTENSION_SPEC, TypeKind, TypeSpec, choice_suffix_kind, is_known_fhir_resource,
    is_primitive_kind, lookup_type,
};
use super::{FHIR_NS, MAX_DEPTH, XHTML_NS, XmlError};
use crate::release::Release;
use serde_json::{Map, Number, Value};
use std::collections::HashMap;
use std::fmt;

const XSI_NS: &str = "http://www.w3.org/2001/XMLSchema-instance";
const XML_NS: &str = "http://www.w3.org/XML/1998/namespace";

/// Parse a FHIR XML document into a canonical FHIR JSON `Value`.
pub fn from_xml(xml: &str, release: Release) -> Result<Value, XmlError> {
    let opts = roxmltree::ParsingOptions {
        allow_dtd: false,
        nodes_limit: u32::MAX,
        ..Default::default()
    };
    let doc = roxmltree::Document::parse_with_options(xml, opts).map_err(|e| match e {
        roxmltree::Error::DtdDetected => XmlError::new("XML with a DOCTYPE is not accepted"),
        other => XmlError::new(format!("Malformed XML: {other}")),
    })?;
    let root = doc.root_element();
    if root.tag_name().namespace() != Some(FHIR_NS) {
        return Err(XmlError::new(format!(
            "The resource should be in the FHIR namespace ({FHIR_NS})"
        )));
    }
    let root_name = root.tag_name().name();
    parse_resource_node(xml, root, release, 0, XmlPath::Root(root_name))
}

/// Stack-allocated linked XML element path formatted lazily only when constructing an error.
#[derive(Clone, Copy)]
enum XmlPath<'a> {
    Root(&'a str),
    Child(&'a XmlPath<'a>, &'a str),
}

impl fmt::Display for XmlPath<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Root(s) => f.write_str(s),
            Self::Child(parent, seg) => {
                parent.fmt(f)?;
                f.write_str("/")?;
                f.write_str(seg)
            }
        }
    }
}

fn parse_resource_node(
    xml: &str,
    node: roxmltree::Node<'_, '_>,
    release: Release,
    depth: usize,
    where_path: XmlPath<'_>,
) -> Result<Value, XmlError> {
    if depth > MAX_DEPTH {
        return Err(XmlError::new("XML exceeds maximum nesting depth"));
    }
    let resource_type = node.tag_name().name();
    if !is_known_fhir_resource(resource_type, release) {
        return Err(XmlError::new(format!(
            "{where_path}: '{resource_type}' is not a resource type"
        )));
    }
    if node.tag_name().namespace() != Some(FHIR_NS) {
        return Err(XmlError::new(format!(
            "{where_path}: the resource should be in the FHIR namespace"
        )));
    }

    let mut out = Map::new();
    out.insert(
        "resourceType".to_owned(),
        Value::String(resource_type.to_owned()),
    );

    if let Some(spec) = lookup_type(resource_type, release).filter(|s| s.is_resource) {
        parse_object_into(xml, node, spec, release, depth, where_path, &mut out)?;
    } else {
        parse_generic_object_into(xml, node, true, release, depth, where_path, &mut out)?;
    }

    Ok(Value::Object(out))
}

fn is_ignored_xml_attr(attr: &roxmltree::Attribute<'_, '_>) -> bool {
    matches!(attr.namespace(), Some(XSI_NS | XML_NS))
}

fn find_field(spec: &TypeSpec, name: &str) -> Option<(TypeKind, bool, bool, Option<&'static str>)> {
    // Explicit fields take priority over choice prefixes (e.g. `valueSet` vs `value[x]`).
    for f in spec.fields {
        if !matches!(f.kind, TypeKind::Choice(_)) && f.name == name {
            return Some((f.kind, f.is_array, f.is_attr, None));
        }
    }
    for f in spec.fields {
        if let TypeKind::Choice(prefix) = f.kind
            && let Some(suffix) = name.strip_prefix(prefix)
            && suffix
                .bytes()
                .next()
                .is_some_and(|b| b.is_ascii_uppercase())
        {
            return Some((choice_suffix_kind(suffix), f.is_array, false, Some(prefix)));
        }
    }
    None
}

struct ArrayCollector {
    values: Vec<Value>,
    exts: Vec<Value>,
}

fn parse_object_into(
    xml: &str,
    node: roxmltree::Node<'_, '_>,
    spec: &TypeSpec,
    release: Release,
    depth: usize,
    where_path: XmlPath<'_>,
    out: &mut Map<String, Value>,
) -> Result<(), XmlError> {
    if depth > MAX_DEPTH {
        return Err(XmlError::new("XML exceeds maximum nesting depth"));
    }

    // Parse XML attributes (Element.id, Extension.url).
    for attr in node.attributes() {
        if is_ignored_xml_attr(&attr) {
            continue;
        }
        if attr.namespace().is_some() {
            return Err(XmlError::new(format!(
                "{where_path}: unknown attribute '{}'",
                attr.name()
            )));
        }
        let attr_name = attr.name();
        match find_field(spec, attr_name) {
            Some((kind, false, true, None)) => {
                let parsed = parse_primitive_value(attr.value(), kind, where_path, attr_name)?;
                out.insert(attr_name.to_owned(), parsed);
            }
            _ => {
                return Err(XmlError::new(format!(
                    "{where_path}: unknown attribute '{attr_name}'"
                )));
            }
        }
    }

    let mut arrays: Vec<String> = Vec::new();
    let mut array_map: HashMap<String, ArrayCollector> = HashMap::new();
    let mut seen_choices: Vec<&'static str> = Vec::new();
    let mut has_ext_keys = false;

    for child in node.children() {
        if child.is_text() {
            if let Some(text) = child.text()
                && !text.trim().is_empty()
            {
                return Err(XmlError::new(format!(
                    "{where_path}: text where elements were expected"
                )));
            }
            continue;
        }
        if !child.is_element() {
            continue;
        }
        let cn = child.tag_name().name();
        let (kind, is_array, is_attr, choice_prefix) = find_field(spec, cn)
            .ok_or_else(|| XmlError::new(format!("{where_path}: unknown element '{cn}'")))?;
        if is_attr {
            return Err(XmlError::new(format!(
                "{where_path}: unknown element '{cn}'"
            )));
        }
        let child_path = XmlPath::Child(&where_path, cn);
        if kind != TypeKind::Xhtml && child.tag_name().namespace() != Some(FHIR_NS) {
            return Err(XmlError::new(format!(
                "{child_path}: element should be in the FHIR namespace ({FHIR_NS})"
            )));
        }

        let (val, ext) = parse_child_value(xml, child, kind, release, depth + 1, child_path)?;

        if is_array {
            if !array_map.contains_key(cn) {
                arrays.push(cn.to_owned());
                array_map.insert(
                    cn.to_owned(),
                    ArrayCollector {
                        values: Vec::new(),
                        exts: Vec::new(),
                    },
                );
            }
            let coll = array_map.get_mut(cn).expect("inserted above");
            coll.values.push(val.unwrap_or(Value::Null));
            coll.exts.push(ext.unwrap_or(Value::Null));
        } else {
            if let Some(prefix) = choice_prefix {
                if seen_choices.contains(&prefix) {
                    return Err(XmlError::new(format!(
                        "{child_path}: is there more than once, and can only be there once"
                    )));
                }
                seen_choices.push(prefix);
            }
            let dup = out.contains_key(cn) || (has_ext_keys && out.contains_key(&format!("_{cn}")));
            if dup {
                return Err(XmlError::new(format!(
                    "{child_path}: is there more than once, and can only be there once"
                )));
            }
            if let Some(v) = val {
                out.insert(cn.to_owned(), v);
            }
            if let Some(e) = ext {
                has_ext_keys = true;
                out.insert(format!("_{cn}"), e);
            }
        }
    }

    for key in arrays {
        let coll = array_map.remove(&key).expect("present");
        let has_val = coll.values.iter().any(|v| !v.is_null());
        let has_ext = coll.exts.iter().any(|e| !e.is_null());
        if has_val {
            out.insert(key.clone(), Value::Array(coll.values));
        }
        if has_ext {
            out.insert(format!("_{key}"), Value::Array(coll.exts));
        }
    }

    Ok(())
}

fn parse_child_value(
    xml: &str,
    child: roxmltree::Node<'_, '_>,
    kind: TypeKind,
    release: Release,
    depth: usize,
    where_path: XmlPath<'_>,
) -> Result<(Option<Value>, Option<Value>), XmlError> {
    if depth > MAX_DEPTH {
        return Err(XmlError::new("XML exceeds maximum nesting depth"));
    }
    match kind {
        TypeKind::String
        | TypeKind::Boolean
        | TypeKind::Integer
        | TypeKind::PositiveInt
        | TypeKind::UnsignedInt
        | TypeKind::Decimal => {
            parse_primitive_element(xml, child, kind, release, depth, where_path)
        }
        TypeKind::Xhtml => {
            if child.tag_name().name() != "div" || child.tag_name().namespace() != Some(XHTML_NS) {
                return Err(XmlError::new(format!(
                    "{where_path}: the narrative's div should be in the XHTML namespace ({XHTML_NS})"
                )));
            }
            let raw = &xml[child.range()];
            Ok((Some(Value::String(raw.to_owned())), None))
        }
        TypeKind::Resource => {
            for attr in child.attributes() {
                if !is_ignored_xml_attr(&attr) {
                    return Err(XmlError::new(format!(
                        "{where_path}: unknown attribute '{}'",
                        attr.name()
                    )));
                }
            }
            let mut inner_elements = Vec::new();
            for gc in child.children() {
                if gc.is_text() {
                    if gc.text().is_some_and(|t| !t.trim().is_empty()) {
                        return Err(XmlError::new(format!(
                            "{where_path}: text where elements were expected"
                        )));
                    }
                } else if gc.is_element() {
                    inner_elements.push(gc);
                }
            }
            if inner_elements.len() != 1 {
                return Err(XmlError::new(format!(
                    "{where_path}: should hold one resource"
                )));
            }
            let res = parse_resource_node(xml, inner_elements[0], release, depth + 1, where_path)?;
            Ok((Some(res), None))
        }
        TypeKind::Complex(ty) => {
            let mut map = Map::new();
            if let Some(spec) = lookup_type(ty, release) {
                parse_object_into(xml, child, spec, release, depth, where_path, &mut map)?;
            } else {
                parse_generic_object_into(xml, child, false, release, depth, where_path, &mut map)?;
            }
            if map.is_empty() {
                return Err(XmlError::new(format!(
                    "{where_path}: complex element is empty"
                )));
            }
            Ok((Some(Value::Object(map)), None))
        }
        TypeKind::Choice(_) => unreachable!("choice resolved in find_field"),
    }
}

fn parse_primitive_element(
    xml: &str,
    node: roxmltree::Node<'_, '_>,
    kind: TypeKind,
    release: Release,
    depth: usize,
    where_path: XmlPath<'_>,
) -> Result<(Option<Value>, Option<Value>), XmlError> {
    if depth > MAX_DEPTH {
        return Err(XmlError::new("XML exceeds maximum nesting depth"));
    }
    let mut raw_value: Option<&str> = None;
    let mut id_value: Option<&str> = None;

    for attr in node.attributes() {
        if is_ignored_xml_attr(&attr) {
            continue;
        }
        if attr.namespace().is_some() {
            return Err(XmlError::new(format!(
                "{where_path}: unknown attribute '{}'",
                attr.name()
            )));
        }
        match attr.name() {
            "value" => raw_value = Some(attr.value()),
            "id" => id_value = Some(attr.value()),
            other => {
                return Err(XmlError::new(format!(
                    "{where_path}: unknown attribute '{other}'"
                )));
            }
        }
    }

    let mut exts = Vec::new();
    for child in node.children() {
        if child.is_text() {
            if child.text().is_some_and(|t| !t.trim().is_empty()) {
                return Err(XmlError::new(format!(
                    "{where_path}: a primitive's value goes in its value attribute"
                )));
            }
            continue;
        }
        if !child.is_element() {
            continue;
        }
        if child.tag_name().name() != "extension" || child.tag_name().namespace() != Some(FHIR_NS) {
            return Err(XmlError::new(format!(
                "{where_path}: unknown element '{}'",
                child.tag_name().name()
            )));
        }
        let mut ext_map = Map::new();
        let ext_path = XmlPath::Child(&where_path, "extension");
        parse_object_into(
            xml,
            child,
            &EXTENSION_SPEC,
            release,
            depth + 1,
            ext_path,
            &mut ext_map,
        )?;
        exts.push(Value::Object(ext_map));
    }

    let ext_obj = if id_value.is_some() || !exts.is_empty() {
        let mut map = Map::new();
        if let Some(id) = id_value {
            map.insert("id".to_owned(), Value::String(id.to_owned()));
        }
        if !exts.is_empty() {
            map.insert("extension".to_owned(), Value::Array(exts));
        }
        Some(Value::Object(map))
    } else {
        None
    };

    if raw_value.is_none() && ext_obj.is_none() {
        return Err(XmlError::new(format!(
            "{where_path}: has no value, id or extensions"
        )));
    }

    let val = match raw_value {
        Some(raw) => Some(parse_primitive_value(raw, kind, where_path, "value")?),
        None => None,
    };

    Ok((val, ext_obj))
}

fn parse_primitive_value(
    raw: &str,
    kind: TypeKind,
    where_path: XmlPath<'_>,
    attr: &str,
) -> Result<Value, XmlError> {
    match kind {
        TypeKind::String => Ok(Value::String(raw.to_owned())),
        TypeKind::Boolean => match raw {
            "true" => Ok(Value::Bool(true)),
            "false" => Ok(Value::Bool(false)),
            _ => Err(XmlError::new(format!(
                "{where_path}/@{attr}: '{raw}' is not a boolean"
            ))),
        },
        TypeKind::Integer | TypeKind::PositiveInt | TypeKind::UnsignedInt => {
            if !is_valid_fhir_decimal(raw) {
                return Err(XmlError::new(format!(
                    "{where_path}/@{attr}: '{raw}' is not a number"
                )));
            }
            if !is_valid_fhir_integer(raw) {
                return Err(XmlError::new(format!(
                    "{where_path}/@{attr}: '{raw}' is not a valid 32-bit signed integer"
                )));
            }
            let n: i32 = raw.parse().map_err(|_| {
                XmlError::new(format!(
                    "{where_path}/@{attr}: '{raw}' is not a valid 32-bit signed integer"
                ))
            })?;
            if kind == TypeKind::PositiveInt && n < 1 {
                return Err(XmlError::new(format!(
                    "{where_path}/@{attr}: '{raw}' is not a valid positiveInt"
                )));
            }
            if kind == TypeKind::UnsignedInt && n < 0 {
                return Err(XmlError::new(format!(
                    "{where_path}/@{attr}: '{raw}' is not a valid unsignedInt"
                )));
            }
            Ok(Value::Number(Number::from(n)))
        }
        TypeKind::Decimal => {
            if !is_valid_fhir_decimal(raw) {
                return Err(XmlError::new(format!(
                    "{where_path}/@{attr}: '{raw}' is not a number"
                )));
            }
            let n: Number = serde_json::from_str(raw).map_err(|_| {
                XmlError::new(format!("{where_path}/@{attr}: '{raw}' is not a number"))
            })?;
            Ok(Value::Number(n))
        }
        _ => Ok(Value::String(raw.to_owned())),
    }
}

fn is_valid_fhir_integer(s: &str) -> bool {
    if s == "0" {
        return true;
    }
    let digits = s.strip_prefix('-').unwrap_or(s);
    !digits.is_empty() && !digits.starts_with('0') && digits.bytes().all(|b| b.is_ascii_digit())
}

fn is_valid_fhir_decimal(s: &str) -> bool {
    let rest = s.strip_prefix('-').unwrap_or(s);
    let (mantissa, exp) = match rest.find(['e', 'E']) {
        Some(idx) => (&rest[..idx], Some(&rest[idx + 1..])),
        None => (rest, None),
    };
    let (int_part, frac_part) = match mantissa.split_once('.') {
        Some((i, f)) => (i, Some(f)),
        None => (mantissa, None),
    };
    if int_part.is_empty() || !int_part.bytes().all(|b| b.is_ascii_digit()) {
        return false;
    }
    if int_part.len() > 1 && int_part.starts_with('0') {
        return false;
    }
    if let Some(f) = frac_part
        && (f.is_empty() || !f.bytes().all(|b| b.is_ascii_digit()))
    {
        return false;
    }
    if let Some(e) = exp {
        let e = e.strip_prefix(['+', '-']).unwrap_or(e);
        if e.is_empty() || !e.bytes().all(|b| b.is_ascii_digit()) {
            return false;
        }
    }
    true
}

/// Generic fallback parser for valid non-terminology FHIR resource types (e.g. `<Patient>` sent
/// to a terminology operation) or unknown complex datatypes.
fn parse_generic_object_into(
    xml: &str,
    node: roxmltree::Node<'_, '_>,
    is_resource: bool,
    release: Release,
    depth: usize,
    where_path: XmlPath<'_>,
    out: &mut Map<String, Value>,
) -> Result<(), XmlError> {
    if depth > MAX_DEPTH {
        return Err(XmlError::new("XML exceeds maximum nesting depth"));
    }
    for attr in node.attributes() {
        if is_ignored_xml_attr(&attr) {
            continue;
        }
        if is_resource {
            return Err(XmlError::new(format!(
                "{where_path}: unknown attribute '{}'",
                attr.name()
            )));
        }
        out.insert(
            attr.name().to_owned(),
            Value::String(attr.value().to_owned()),
        );
    }

    for child in node.children() {
        if child.is_text() {
            if child.text().is_some_and(|t| !t.trim().is_empty()) {
                return Err(XmlError::new(format!(
                    "{where_path}: text where elements were expected"
                )));
            }
            continue;
        }
        if !child.is_element() {
            continue;
        }
        let cn = child.tag_name().name();
        if cn == "div" && child.tag_name().namespace() == Some(XHTML_NS) {
            out.insert(
                "div".to_owned(),
                Value::String(xml[child.range()].to_owned()),
            );
            continue;
        }
        let child_path = XmlPath::Child(&where_path, cn);
        if child.tag_name().namespace() != Some(FHIR_NS) {
            return Err(XmlError::new(format!(
                "{child_path}: element should be in the FHIR namespace ({FHIR_NS})"
            )));
        }
        let (val, ext) = if cn == "contained" {
            parse_child_value(
                xml,
                child,
                TypeKind::Resource,
                release,
                depth + 1,
                child_path,
            )?
        } else if cn == "extension" || cn == "modifierExtension" {
            parse_child_value(
                xml,
                child,
                TypeKind::Complex("Extension"),
                release,
                depth + 1,
                child_path,
            )?
        } else if cn == "meta" {
            parse_child_value(
                xml,
                child,
                TypeKind::Complex("Meta"),
                release,
                depth + 1,
                child_path,
            )?
        } else if cn == "text" {
            parse_child_value(
                xml,
                child,
                TypeKind::Complex("Narrative"),
                release,
                depth + 1,
                child_path,
            )?
        } else {
            let has_non_ext_child = child
                .children()
                .any(|c| c.is_element() && c.tag_name().name() != "extension");
            if !has_non_ext_child
                && (child.attribute("value").is_some() || child.children().any(|c| c.is_element()))
            {
                let kind = if let Some(suffix) = cn.strip_prefix("value") {
                    if suffix
                        .bytes()
                        .next()
                        .is_some_and(|b| b.is_ascii_uppercase())
                    {
                        let k = choice_suffix_kind(suffix);
                        if is_primitive_kind(k) {
                            k
                        } else {
                            TypeKind::String
                        }
                    } else {
                        TypeKind::String
                    }
                } else {
                    TypeKind::String
                };
                parse_primitive_element(xml, child, kind, release, depth + 1, child_path)?
            } else {
                let mut child_map = Map::new();
                parse_generic_object_into(
                    xml,
                    child,
                    false,
                    release,
                    depth + 1,
                    child_path,
                    &mut child_map,
                )?;
                (Some(Value::Object(child_map)), None)
            }
        };

        let always_array = matches!(cn, "contained" | "extension" | "modifierExtension");
        if always_array {
            let arr = out
                .entry(cn.to_owned())
                .or_insert_with(|| Value::Array(Vec::new()));
            if let Value::Array(vec) = arr {
                vec.push(val.unwrap_or(Value::Null));
            }
        } else {
            if let Some(v) = val {
                if let Some(existing) = out.get_mut(cn) {
                    if let Value::Array(vec) = existing {
                        vec.push(v);
                    } else {
                        let prev = existing.take();
                        *existing = Value::Array(vec![prev, v]);
                    }
                } else {
                    out.insert(cn.to_owned(), v);
                }
            }
            if let Some(e) = ext {
                out.insert(format!("_{cn}"), e);
            }
        }
    }
    Ok(())
}
