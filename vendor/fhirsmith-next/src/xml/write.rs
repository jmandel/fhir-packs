use super::schema::{
    EXTENSION_SPEC, GENERIC_DOMAIN_RESOURCE_SPEC, GENERIC_ELEMENT_SPEC, TypeKind, TypeSpec,
    choice_suffix_kind, lookup_type, matches_choice,
};
use super::{FHIR_NS, MAX_DEPTH, XHTML_NS, XmlError};
use crate::release::Release;
use serde_json::{Map, Value};

/// Serialize a FHIR JSON resource `Value` into a FHIR XML document.
pub fn to_xml(value: &Value, release: Release) -> Result<String, XmlError> {
    let obj = value
        .as_object()
        .ok_or_else(|| XmlError::new("FHIR resource must be a JSON object"))?;
    let resource_type = obj
        .get("resourceType")
        .and_then(Value::as_str)
        .ok_or_else(|| XmlError::new("FHIR resource is missing a string 'resourceType'"))?;
    check_element_name(resource_type)?;

    let mut out = String::with_capacity(512);
    out.push_str("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n");
    write_resource(&mut out, resource_type, obj, release, 0, true)?;
    Ok(out)
}

fn check_element_name(name: &str) -> Result<(), XmlError> {
    let mut bytes = name.bytes();
    let valid = bytes
        .next()
        .is_some_and(|b| b.is_ascii_alphabetic() || b == b'_')
        && bytes.all(|b| b.is_ascii_alphanumeric() || b == b'_');
    if !valid {
        return Err(XmlError::new(format!(
            "Cannot serialize '{name}' as an XML element name"
        )));
    }
    Ok(())
}

fn push_indent(out: &mut String, level: usize) {
    for _ in 0..level {
        out.push_str("  ");
    }
}

fn push_escaped_attr(out: &mut String, s: &str) -> Result<(), XmlError> {
    for (idx, ch) in s.char_indices() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\t' => out.push_str("&#9;"),
            '\n' => out.push_str("&#10;"),
            '\r' => out.push_str("&#13;"),
            c if (c as u32) < 0x20 || c == '\u{FFFE}' || c == '\u{FFFF}' => {
                return Err(XmlError::new(format!(
                    "Cannot serialize control character U+{:04X} at offset {idx} in XML",
                    c as u32
                )));
            }
            c => out.push(c),
        }
    }
    Ok(())
}

fn push_primitive_attr_value(out: &mut String, v: &Value) -> Result<(), XmlError> {
    match v {
        Value::String(s) => push_escaped_attr(out, s),
        Value::Bool(b) => {
            out.push_str(if *b { "true" } else { "false" });
            Ok(())
        }
        Value::Number(n) => {
            out.push_str(&n.to_string());
            Ok(())
        }
        _ => Err(XmlError::new(
            "Expected a primitive JSON value for XML attribute",
        )),
    }
}

fn write_resource(
    out: &mut String,
    resource_type: &str,
    obj: &Map<String, Value>,
    release: Release,
    level: usize,
    is_root: bool,
) -> Result<(), XmlError> {
    if level > MAX_DEPTH {
        return Err(XmlError::new("Resource exceeds maximum XML nesting depth"));
    }
    let spec = lookup_type(resource_type, release).unwrap_or(&GENERIC_DOMAIN_RESOURCE_SPEC);
    write_object(out, resource_type, obj, spec, release, level, is_root)
}

fn spec_handles_base(spec: &TypeSpec, base: &str) -> bool {
    spec.fields.iter().any(|f| match f.kind {
        TypeKind::Choice(prefix) => matches_choice(base, prefix, spec),
        _ => f.name == base,
    })
}

fn lookup_ext<'a>(
    obj: &'a Map<String, Value>,
    has_ext: bool,
    buf: &mut String,
    name: &str,
) -> Option<&'a Value> {
    if !has_ext {
        return None;
    }
    buf.clear();
    buf.push('_');
    buf.push_str(name);
    obj.get(buf.as_str())
}

fn write_object(
    out: &mut String,
    tag_name: &str,
    obj: &Map<String, Value>,
    spec: &TypeSpec,
    release: Release,
    level: usize,
    is_root: bool,
) -> Result<(), XmlError> {
    if level > MAX_DEPTH {
        return Err(XmlError::new("Resource exceeds maximum XML nesting depth"));
    }
    check_element_name(tag_name)?;
    push_indent(out, level);
    out.push('<');
    out.push_str(tag_name);
    if is_root {
        out.push_str(" xmlns=\"");
        out.push_str(FHIR_NS);
        out.push('"');
    }

    // Emit XML attributes defined on this element (Element.id, Extension.url).
    let mut accounted = usize::from(obj.contains_key("resourceType"))
        + usize::from(obj.contains_key("fhir_comments"));
    for field in spec.fields.iter().filter(|f| f.is_attr) {
        if let Some(val) = obj.get(field.name) {
            accounted += 1;
            if !val.is_null() {
                out.push(' ');
                out.push_str(field.name);
                out.push_str("=\"");
                push_primitive_attr_value(out, val)?;
                out.push('"');
            }
        }
    }

    let start_pos = out.len();
    out.push_str(">\n");
    let body_start = out.len();

    let has_ext = obj.keys().any(|k| k.starts_with('_'));
    let mut ext_buf = String::new();

    for field in spec.fields.iter().filter(|f| !f.is_attr) {
        match field.kind {
            TypeKind::Choice(prefix) => {
                // Find any keys matching this choice prefix (or _choiceKey).
                let mut choice_bases: Vec<&str> = Vec::new();
                for key in obj.keys() {
                    let base = key.strip_prefix('_').unwrap_or(key.as_str());
                    if matches_choice(base, prefix, spec) && !choice_bases.contains(&base) {
                        choice_bases.push(base);
                    }
                }
                for base in choice_bases {
                    let suffix = &base[prefix.len()..];
                    let kind = choice_suffix_kind(suffix);
                    let val = obj.get(base);
                    let ext = lookup_ext(obj, has_ext, &mut ext_buf, base);
                    accounted += usize::from(val.is_some()) + usize::from(ext.is_some());
                    write_field(out, base, kind, val, ext, release, level + 1)?;
                }
            }
            kind => {
                let val = obj.get(field.name);
                let ext = lookup_ext(obj, has_ext, &mut ext_buf, field.name);
                if val.is_some() || ext.is_some() {
                    accounted += usize::from(val.is_some()) + usize::from(ext.is_some());
                    write_field(out, field.name, kind, val, ext, release, level + 1)?;
                }
            }
        }
    }

    // Emit any remaining keys not listed in `spec.fields` (e.g. generic/unknown resources).
    if accounted < obj.len() {
        for key in obj.keys() {
            if key == "resourceType" || key == "fhir_comments" {
                continue;
            }
            let base = key.strip_prefix('_').unwrap_or(key.as_str());
            if base != key && obj.contains_key(base) {
                continue;
            }
            if spec_handles_base(spec, base) {
                continue;
            }
            let val = obj.get(base);
            let ext = lookup_ext(obj, has_ext, &mut ext_buf, base);
            write_generic_field(out, base, val, ext, release, level + 1)?;
        }
    }

    if out.len() == body_start {
        // No child elements were written -> self-closing tag.
        out.truncate(start_pos);
        out.push_str("/>\n");
    } else {
        push_indent(out, level);
        out.push_str("</");
        out.push_str(tag_name);
        out.push_str(">\n");
    }
    Ok(())
}

fn write_field(
    out: &mut String,
    name: &str,
    kind: TypeKind,
    val: Option<&Value>,
    ext: Option<&Value>,
    release: Release,
    level: usize,
) -> Result<(), XmlError> {
    if level > MAX_DEPTH {
        return Err(XmlError::new("Resource exceeds maximum XML nesting depth"));
    }
    if val.is_none_or(Value::is_null) && ext.is_none_or(Value::is_null) {
        return Ok(());
    }
    check_element_name(name)?;

    // Array pairing: handles both primitive arrays (with optional parallel _field array)
    // and arrays of complex elements / resources.
    if val.is_some_and(Value::is_array) || ext.is_some_and(Value::is_array) {
        let vals: &[Value] = val.and_then(Value::as_array).map_or(&[], Vec::as_slice);
        let exts: &[Value] = ext.and_then(Value::as_array).map_or(&[], Vec::as_slice);
        let len = vals.len().max(exts.len());
        for i in 0..len {
            let v = vals.get(i).filter(|v| !v.is_null());
            let e = exts.get(i).filter(|e| !e.is_null());
            write_single_value(out, name, kind, v, e, release, level)?;
        }
        return Ok(());
    }

    write_single_value(
        out,
        name,
        kind,
        val.filter(|v| !v.is_null()),
        ext.filter(|e| !e.is_null()),
        release,
        level,
    )
}

fn write_single_value(
    out: &mut String,
    name: &str,
    kind: TypeKind,
    val: Option<&Value>,
    ext: Option<&Value>,
    release: Release,
    level: usize,
) -> Result<(), XmlError> {
    if val.is_none() && ext.is_none() {
        return Ok(());
    }
    match kind {
        TypeKind::String
        | TypeKind::Boolean
        | TypeKind::Integer
        | TypeKind::PositiveInt
        | TypeKind::UnsignedInt
        | TypeKind::Decimal => write_primitive_element(out, name, val, ext, release, level),
        TypeKind::Xhtml => {
            let Some(Value::String(div)) = val else {
                return Err(XmlError::new("Narrative.div must be an XHTML string"));
            };
            write_narrative_div(out, div, level)
        }
        TypeKind::Resource => {
            let Some(Value::Object(res_obj)) = val else {
                return Err(XmlError::new(format!(
                    "Resource field '{name}' must be a JSON object"
                )));
            };
            let rt = res_obj
                .get("resourceType")
                .and_then(Value::as_str)
                .ok_or_else(|| {
                    XmlError::new(format!("Nested resource in '{name}' missing resourceType"))
                })?;
            push_indent(out, level);
            out.push('<');
            out.push_str(name);
            out.push_str(">\n");
            write_resource(out, rt, res_obj, release, level + 1, false)?;
            push_indent(out, level);
            out.push_str("</");
            out.push_str(name);
            out.push_str(">\n");
            Ok(())
        }
        TypeKind::Complex(ty) => {
            let Some(Value::Object(child_obj)) = val else {
                // Defensive fallback if an unexpected primitive appears in a complex slot.
                if val.is_some() || ext.is_some() {
                    return write_primitive_element(out, name, val, ext, release, level);
                }
                return Ok(());
            };
            let child_spec = lookup_type(ty, release).unwrap_or(&GENERIC_ELEMENT_SPEC);
            write_object(out, name, child_obj, child_spec, release, level, false)
        }
        TypeKind::Choice(_) => unreachable!("choice resolved before write_field"),
    }
}

fn write_primitive_element(
    out: &mut String,
    name: &str,
    val: Option<&Value>,
    ext: Option<&Value>,
    release: Release,
    level: usize,
) -> Result<(), XmlError> {
    if level > MAX_DEPTH {
        return Err(XmlError::new("Resource exceeds maximum XML nesting depth"));
    }
    if val.is_none() && ext.is_none() {
        return Ok(());
    }
    push_indent(out, level);
    out.push('<');
    out.push_str(name);

    let ext_obj = ext.and_then(Value::as_object);
    if let Some(id_val) = ext_obj.and_then(|e| e.get("id")).filter(|v| !v.is_null()) {
        out.push_str(" id=\"");
        push_primitive_attr_value(out, id_val)?;
        out.push('"');
    }
    if let Some(v) = val {
        out.push_str(" value=\"");
        push_primitive_attr_value(out, v)?;
        out.push('"');
    }

    let extensions = ext_obj
        .and_then(|e| e.get("extension"))
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or(&[]);

    if extensions.is_empty() {
        out.push_str("/>\n");
    } else {
        out.push_str(">\n");
        for item in extensions {
            if let Some(item_obj) = item.as_object() {
                write_object(
                    out,
                    "extension",
                    item_obj,
                    &EXTENSION_SPEC,
                    release,
                    level + 1,
                    false,
                )?;
            }
        }
        push_indent(out, level);
        out.push_str("</");
        out.push_str(name);
        out.push_str(">\n");
    }
    Ok(())
}

fn write_narrative_div(out: &mut String, div: &str, level: usize) -> Result<(), XmlError> {
    for (idx, ch) in div.char_indices() {
        if ((ch as u32) < 0x20 && !matches!(ch, '\t' | '\n' | '\r'))
            || ch == '\u{FFFE}'
            || ch == '\u{FFFF}'
        {
            return Err(XmlError::new(format!(
                "Narrative XHTML contains illegal XML character U+{:04X} at offset {idx}",
                ch as u32
            )));
        }
    }
    let trimmed = div.trim();
    if trimmed.starts_with("<?xml") {
        return Err(XmlError::new(
            "Narrative XHTML must not include an XML declaration",
        ));
    }
    let opts = roxmltree::ParsingOptions {
        allow_dtd: false,
        nodes_limit: u32::MAX,
        ..Default::default()
    };
    let doc = roxmltree::Document::parse_with_options(trimmed, opts)
        .map_err(|e| XmlError::new(format!("Narrative div is not well-formed XHTML: {e}")))?;
    let root = doc.root_element();
    if root.tag_name().name() != "div" {
        return Err(XmlError::new("Narrative XHTML root element must be <div>"));
    }
    push_indent(out, level);
    if root.tag_name().namespace().is_none() {
        let start = root.range().start;
        if let Some(rest) = trimmed.get(start..).and_then(|s| s.strip_prefix("<div")) {
            out.push_str(&trimmed[..start]);
            out.push_str("<div xmlns=\"");
            out.push_str(XHTML_NS);
            out.push('"');
            out.push_str(rest);
        } else {
            out.push_str(trimmed);
        }
    } else {
        out.push_str(trimmed);
    }
    out.push('\n');
    Ok(())
}

fn write_generic_field(
    out: &mut String,
    name: &str,
    val: Option<&Value>,
    ext: Option<&Value>,
    release: Release,
    level: usize,
) -> Result<(), XmlError> {
    if level > MAX_DEPTH {
        return Err(XmlError::new("Resource exceeds maximum XML nesting depth"));
    }
    if val.is_none_or(Value::is_null) && ext.is_none_or(Value::is_null) {
        return Ok(());
    }
    check_element_name(name)?;
    if val.is_some_and(Value::is_array) || ext.is_some_and(Value::is_array) {
        let vals: &[Value] = val.and_then(Value::as_array).map_or(&[], Vec::as_slice);
        let exts: &[Value] = ext.and_then(Value::as_array).map_or(&[], Vec::as_slice);
        let len = vals.len().max(exts.len());
        for i in 0..len {
            write_generic_single(
                out,
                name,
                vals.get(i).filter(|v| !v.is_null()),
                exts.get(i).filter(|e| !e.is_null()),
                release,
                level,
            )?;
        }
        return Ok(());
    }
    write_generic_single(
        out,
        name,
        val.filter(|v| !v.is_null()),
        ext.filter(|e| !e.is_null()),
        release,
        level,
    )
}

fn write_generic_single(
    out: &mut String,
    name: &str,
    val: Option<&Value>,
    ext: Option<&Value>,
    release: Release,
    level: usize,
) -> Result<(), XmlError> {
    if level > MAX_DEPTH {
        return Err(XmlError::new("Resource exceeds maximum XML nesting depth"));
    }
    if val.is_none() && ext.is_none() {
        return Ok(());
    }
    match val {
        Some(Value::Array(_)) => Err(XmlError::new(format!(
            "Cannot serialize nested JSON array in '{name}' as FHIR XML"
        ))),
        Some(Value::String(div)) if name == "div" => write_narrative_div(out, div, level),
        Some(Value::Object(map)) => {
            if let Some(rt) = map.get("resourceType").and_then(Value::as_str) {
                push_indent(out, level);
                out.push('<');
                out.push_str(name);
                out.push_str(">\n");
                write_resource(out, rt, map, release, level + 1, false)?;
                push_indent(out, level);
                out.push_str("</");
                out.push_str(name);
                out.push_str(">\n");
                Ok(())
            } else {
                let spec = if name == "extension" || name == "modifierExtension" {
                    &EXTENSION_SPEC
                } else {
                    &GENERIC_ELEMENT_SPEC
                };
                write_object(out, name, map, spec, release, level, false)
            }
        }
        _ => write_primitive_element(out, name, val, ext, release, level),
    }
}
