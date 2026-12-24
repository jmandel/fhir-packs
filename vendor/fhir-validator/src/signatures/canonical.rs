//! Resources in the canonical forms that signatures cover: JSON by RFC 8785, as Java writes it, and
//! XML by Canonical XML 1.0 or its exclusive variant, without comments.

use crate::context::Context;
use crate::definitions::{ext, extension};
use crate::element::{Id, Tree};
use crate::msg;
use crate::xml::{self, Document, Kind, XMLNS_NS, XML_NS};
use std::collections::{BTreeMap, BTreeSet};

type Result<T> = std::result::Result<T, String>;

/// What to leave out.
#[derive(Default)]
pub struct Filter<'a> {
    /// Elements, by their paths.
    pub paths: &'a [String],
    pub elements: &'a [Id],
}

impl Filter<'_> {
    fn omits(&self, tree: &Tree, id: Id) -> bool {
        self.elements.contains(&id) || self.paths.contains(&tree[id].path)
    }
}

fn is_additional(tree: &Tree, id: Id) -> bool {
    let flag = extension(&tree[id].property.structure.source, ext::ADDITIONAL_RESOURCE);
    flag.is_some_and(|e| crate::tree::choice(e, "value").is_some_and(|v| v.text() == Some("true")))
}

// ---- JSON

enum Value {
    /// JSON text.
    Plain(String),
    Array(Vec<Value>),
    Object(Vec<(String, Value)>),
}

impl Value {
    fn write(&self, out: &mut String) {
        match self {
            Value::Plain(text) => *out += text,
            Value::Array(items) => {
                out.push('[');
                for (i, item) in items.iter().enumerate() {
                    *out += if i > 0 { "," } else { "" };
                    item.write(out);
                }
                out.push(']');
            }
            Value::Object(props) => {
                let mut props: Vec<_> = props.iter().collect();
                props.sort_by(|a, b| a.0.cmp(&b.0));
                out.push('{');
                for (i, (name, value)) in props.into_iter().enumerate() {
                    *out += &format!("{}\"{}\":", if i > 0 { "," } else { "" }, escape(name));
                    value.write(out);
                }
                out.push('}');
            }
        }
    }
}

fn escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '"' => out += "\\\"",
            '\\' => out += "\\\\",
            '\u{8}' => out += "\\b",
            '\u{c}' => out += "\\f",
            '\n' => out += "\\n",
            '\r' => out += "\\r",
            '\t' => out += "\\t",
            c if c < ' ' => out += &format!("\\u{:04x}", c as u32),
            c => out.push(c),
        }
    }
    out
}

struct JsonWriter<'a> {
    context: &'a Context,
    tree: &'a Tree,
    filter: Filter<'a>,
}

/// A resource in canonical JSON.
pub fn to_json(context: &Context, tree: &Tree, id: Id, filter: Filter) -> Result<String> {
    let writer = JsonWriter { context, tree, filter };
    let mut props = Vec::new();
    writer.add_type(id, &mut props)?;
    if is_additional(tree, id) {
        let url = tree[id].property.structure.versioned_url();
        props.push(("resourceDefinition".into(), Value::Plain(format!("\"{}\"", escape(&url)))));
    }
    writer.children(id, &mut props)?;
    let mut out = String::new();
    Value::Object(props).write(&mut out);
    Ok(out)
}

impl JsonWriter<'_> {
    fn add_type(&self, id: Id, props: &mut Vec<(String, Value)>) -> Result<()> {
        let name = self.tree[id].fhir_type(self.context)?.unwrap_or_default();
        props.push(("resourceType".into(), Value::Plain(format!("\"{}\"", escape(&name)))));
        Ok(())
    }

    fn children(&self, id: Id, props: &mut Vec<(String, Value)>) -> Result<()> {
        let mut done: Vec<&str> = Vec::new();
        let children = &self.tree[id].children;
        for child in children.iter().copied().filter(|c| !self.filter.omits(self.tree, *c)) {
            let element = &self.tree[child];
            let definition = &element.property.definition;
            if definition.json_key.is_some() || definition.json_name.is_some() {
                return Err(format!("Not implemented: signing {}", definition.path));
            }
            if !element.is_in_list() {
                self.single(child, props)?;
            } else if !done.contains(&element.name.as_str()) {
                done.push(&element.name);
                let same = |c: &Id| self.tree[*c].name == element.name && !self.filter.elements.contains(c);
                self.list(children.iter().copied().filter(same).collect(), props)?;
            }
        }
        Ok(())
    }

    fn has_value(&self, id: Id) -> bool {
        let e = &self.tree[id];
        e.value.is_some() || e.xhtml.is_some()
    }

    fn is_xhtml(&self, id: Id) -> Result<bool> {
        Ok(self.tree[id].fhir_type(self.context)?.as_deref() == Some("xhtml"))
    }

    fn single(&self, id: Id, props: &mut Vec<(String, Value)>) -> Result<()> {
        let element = &self.tree[id];
        let mut name = element.name.clone();
        if element.is_primitive(self.context)? {
            if self.is_xhtml(id)? || self.has_value(id) {
                props.push((name.clone(), self.primitive(id)?));
            }
            name.insert(0, '_');
        }
        if !element.children.is_empty() {
            props.push((name, self.object(id)?));
        }
        Ok(())
    }

    fn object(&self, id: Id) -> Result<Value> {
        let mut props = Vec::new();
        if self.tree[id].property.is_resource(self.context) {
            self.add_type(id, &mut props)?;
        }
        self.children(id, &mut props)?;
        Ok(Value::Object(props))
    }

    fn list(&self, items: Vec<Id>, props: &mut Vec<(String, Value)>) -> Result<()> {
        let Some(first) = items.first() else { return Ok(()) };
        let null = || Value::Plain("null".into());
        let mut name = self.tree[*first].name.clone();
        let mut complex = true;
        if self.tree[*first].is_primitive(self.context)? {
            complex = items.iter().any(|i| !self.tree[*i].children.is_empty());
            if items.iter().any(|i| self.has_value(*i)) {
                let value = |i: &Id| if self.has_value(*i) { self.primitive(*i) } else { Ok(null()) };
                props.push((name.clone(), Value::Array(items.iter().map(value).collect::<Result<_>>()?)));
            }
            name.insert(0, '_');
        }
        if complex {
            let value = |i: &Id| if self.tree[*i].children.is_empty() { Ok(null()) } else { self.object(*i) };
            props.push((name, Value::Array(items.iter().map(value).collect::<Result<_>>()?)));
        }
        Ok(())
    }

    fn primitive(&self, id: Id) -> Result<Value> {
        let element = &self.tree[id];
        let text = |t: &str| Value::Plain(format!("\"{}\"", escape(t)));
        if self.is_xhtml(id)? {
            // Narrative that was read as text stays as it was.
            return Ok(text(&match (&element.rare.xhtml_source, &element.xhtml) {
                (Some(source), _) => source.clone(),
                (None, Some(x)) => x.compose_canonical(),
                (None, None) => String::new(),
            }));
        }
        let value = element.value.as_deref().unwrap_or_default();
        Ok(match element.fhir_type(self.context)?.as_deref() {
            Some("boolean") => {
                Value::Plain((value.trim_matches(|c| c <= ' ') == "true").to_string())
            }
            Some("integer" | "unsignedInt" | "positiveInt") => {
                let number: i32 = value.parse().map_err(|_| format!("For input string: \"{value}\""))?;
                Value::Plain(number.to_string())
            }
            Some("decimal") => Value::Plain(
                decimal(value).ok_or_else(|| msg!("error_writing_number__to_JSON", value))?,
            ),
            _ => text(value),
        })
    }
}

/// A number as ECMAScript writes it, as far as Java's version of that is right.
fn decimal(text: &str) -> Option<String> {
    let is_number = |c: char| c.is_ascii_digit() || "+-.eE".contains(c);
    let value: f64 = text.parse().ok().filter(|v: &f64| v.is_finite() && text.chars().all(is_number))?;
    if value == 0.0 {
        return Some("0".into());
    }
    let sign = if value < 0.0 { "-" } else { "" };
    let value = value.abs();
    let size = value.log10().floor() as i32;
    let number = if size <= -7 || size >= 21 {
        let (digits, exponent) = rounded(value, |_| 16);
        let digits = digits.trim_end_matches('0');
        let point = if digits.len() > 1 { "." } else { "" };
        let plus = if exponent < 0 { "" } else { "+" };
        format!("{}{point}{}e{plus}{exponent}", &digits[..1], &digits[1..])
    } else {
        let places = if size >= 0 { 15 } else { 15 - size };
        let (digits, exponent) = rounded(value, |exponent| exponent + 1 + places);
        let point = exponent + 1;
        let padded = match point {
            ..=0 => format!("0.{}{digits}", "0".repeat(point.unsigned_abs() as usize)),
            _ => {
                let digits = format!("{digits:0<width$}", width = point as usize + 1);
                format!("{}.{}", &digits[..point as usize], &digits[point as usize..])
            }
        };
        padded.trim_end_matches('0').trim_end_matches('.').to_string()
    };
    Some(sign.to_string() + &number)
}

/// The shortest digits that identify a number, rounded to a count that depends on the exponent of the
/// first of them. Java's formatter works from these digits too, not from the exact value.
fn rounded(value: f64, count: impl Fn(i32) -> i32) -> (String, i32) {
    let shortest = format!("{value:e}");
    let (mantissa, exponent) = shortest.split_once('e').unwrap_or((&shortest, "0"));
    let mut digits: Vec<u8> = mantissa.bytes().filter(u8::is_ascii_digit).collect();
    let mut exponent: i32 = exponent.parse().unwrap_or(0);
    let count = count(exponent).max(1) as usize;
    if digits.len() > count {
        let up = digits[count] >= b'5';
        digits.truncate(count);
        if up {
            match digits.iter().rposition(|d| *d != b'9') {
                Some(i) => {
                    digits[i] += 1;
                    digits[i + 1..].fill(b'0');
                }
                None => {
                    digits = vec![b'1'];
                    exponent += 1;
                }
            }
        }
    }
    (crate::utf8::decode(&digits).into_owned(), exponent)
}

// ---- XML

/// A resource in canonical XML.
pub fn to_xml(context: &Context, tree: &Tree, id: Id, filter: Filter) -> Result<String> {
    let writer = XmlWriter { context, tree, filter };
    let mut attributes = vec![("xmlns".to_string(), tree[id].property.xml_namespace.clone())];
    if is_additional(tree, id) {
        attributes.push(("resourceDefinition".into(), tree[id].property.structure.versioned_url()));
    }
    let name = tree[id].fhir_type(context)?.unwrap_or_default();
    let mut out = String::new();
    writer.complex(id, &name, attributes, true, &mut out)?;
    canonical_xml(&out)
}

struct XmlWriter<'a> {
    context: &'a Context,
    tree: &'a Tree,
    filter: Filter<'a>,
}

fn escape_xml(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '&' => out += "&amp;",
            '"' => out += "&quot;",
            '<' => out += "&lt;",
            '>' => out += "&gt;",
            c if c < ' ' => out += &format!("&#x{:X};", c as u32),
            c => out.push(c),
        }
    }
    out
}

fn open(name: &str, attributes: &[(String, String)], out: &mut String) {
    *out += &format!("<{name}");
    for (name, value) in attributes {
        *out += &format!(" {name}=\"{}\"", escape_xml(value));
    }
}

impl XmlWriter<'_> {
    fn element(&self, id: Id, out: &mut String) -> Result<()> {
        if self.filter.omits(self.tree, id) {
            return Ok(());
        }
        let element = &self.tree[id];
        let property = &element.property;
        let shape = property.representation;
        if shape.text || shape.type_attribute || shape.cda_text || property.is_choice_group
            || (property.xml_namespace != crate::element::FHIR_NS)
        {
            return Err(format!("Not implemented: signing {} in XML", property.definition.path));
        }
        let is_xhtml = element.fhir_type(self.context)?.as_deref() == Some("xhtml");
        if element.children.is_empty() && element.value.is_none() && !is_xhtml {
            *out += &format!("<{}/>", element.name);
        } else if is_xhtml {
            match (&element.xhtml, &element.rare.xhtml_source) {
                (Some(x), _) => *out += &x.compose(),
                (None, Some(source)) => *out += source,
                (None, None) => {}
            }
        } else if element.is_primitive(self.context)? {
            let value = element.value.clone().map(|v| ("value".to_string(), v));
            open(&element.name, &value.into_iter().collect::<Vec<_>>(), out);
            if element.children.is_empty() {
                *out += "/>";
                return Ok(());
            }
            out.push('>');
            element.children.iter().try_for_each(|c| self.element(*c, out))?;
            *out += &format!("</{}>", element.name);
        } else {
            self.complex(id, &element.name, Vec::new(), false, out)?;
        }
        Ok(())
    }

    fn complex(
        &self,
        id: Id,
        name: &str,
        mut attributes: Vec<(String, String)>,
        is_root: bool,
        out: &mut String,
    ) -> Result<()> {
        let element = &self.tree[id];
        let is_attribute = |c: &Id| self.tree[*c].property.representation.attribute;
        for child in element.children.iter().filter(|c| is_attribute(c)) {
            let property = &self.tree[*child].property;
            if self.filter.elements.contains(child) || attributes.iter().any(|(n, _)| *n == property.xml_name) {
                continue;
            }
            attributes.push((property.xml_name.clone(), self.tree[*child].value.clone().unwrap_or_default()));
        }
        open(name, &attributes, out);
        out.push('>');
        let inner = match element.special.filter(|_| !is_root) {
            Some(_) => element.fhir_type(self.context)?,
            None => None,
        };
        if let Some(inner) = &inner {
            *out += &format!("<{inner}>");
        }
        element.children.iter().filter(|c| !is_attribute(c)).try_for_each(|c| self.element(*c, out))?;
        if let Some(inner) = &inner {
            *out += &format!("</{inner}>");
        }
        *out += &format!("</{name}>");
        Ok(())
    }
}

/// Canonical XML of a document.
pub fn canonical_xml(source: &str) -> Result<String> {
    let doc = xml::parse_as(source.as_bytes(), xml::Reading::Whole)?.map_err(|e| e.text)?;
    canonicalize(&doc, doc.root(), false)
}

type Namespaces = BTreeMap<String, String>;

/// An element of a document, with all its declarations, in canonical form. The exclusive variant only declares namespaces that
/// are used, where they are used. Fails if a namespace is not absolute, as the standard wants it.
pub fn canonicalize(doc: &Document, id: xml::Id, exclusive: bool) -> Result<String> {
    let mut scope = Namespaces::new();
    let mut above = Vec::new();
    let mut parent = doc[id].parent;
    while let Some(p) = parent {
        above.push(p);
        parent = doc[p].parent;
    }
    for p in above.into_iter().rev() {
        declare(doc, p, &mut scope);
    }
    let mut out = String::new();
    write_node(doc, id, exclusive, &scope, &Namespaces::new(), &mut out)?;
    Ok(out)
}

fn declare(doc: &Document, id: xml::Id, scope: &mut Namespaces) {
    for a in doc.element(id).into_iter().flat_map(|e| &e.attrs).filter(|a| a.is_namespace()) {
        let prefix = if a.name == "xmlns" { "" } else { a.local() };
        scope.insert(prefix.to_string(), a.value.clone());
    }
}

fn write_node(
    doc: &Document,
    id: xml::Id,
    exclusive: bool,
    scope: &Namespaces,
    rendered: &Namespaces,
    out: &mut String,
) -> Result<()> {
    let element = match &doc[id].kind {
        Kind::Text(text) => {
            for c in text.chars() {
                match c {
                    '&' => *out += "&amp;",
                    '<' => *out += "&lt;",
                    '>' => *out += "&gt;",
                    '\r' => *out += "&#xD;",
                    c => out.push(c),
                }
            }
            return Ok(());
        }
        Kind::Comment(_) => return Ok(()),
        Kind::Instruction { target, data } => {
            let space = if data.is_empty() { "" } else { " " };
            *out += &format!("<?{target}{space}{data}?>");
            return Ok(());
        }
        Kind::Element(e) => e,
    };
    let above = scope;
    let mut scope = scope.clone();
    declare(doc, id, &mut scope);
    let declared = element.attrs.iter().filter(|a| a.is_namespace()).map(|a| if a.name == "xmlns" { "" } else { a.local() });
    let declared: BTreeSet<&str> = declared.collect();
    let before = if exclusive { above } else { rendered };
    for name in declared.into_iter().filter(|n| *n != "xml") {
        let uri = scope.get(name).map_or("", String::as_str);
        let is_absolute = uri.is_empty() || uri.find(':').is_some_and(|at| at > 0);
        if !is_absolute && before.get(name).map(String::as_str) != Some(uri) {
            let shown = if name.is_empty() { "xmlns" } else { name };
            return Err(format!("Element {} has a relative namespace: {shown}=\"{uri}\"", element.name));
        }
    }
    let prefix = |name: &str| name.split_once(':').map_or(String::new(), |(p, _)| p.to_string());
    let mut attributes: Vec<_> = element.attrs.iter().filter(|a| a.ns.as_deref() != Some(XMLNS_NS)).collect();
    let used: Vec<String> = std::iter::once(prefix(&element.name))
        .chain(attributes.iter().filter(|a| a.name.contains(':')).map(|a| prefix(&a.name)))
        .collect();
    let mut rendered = rendered.clone();
    *out += &format!("<{}", element.name);
    for (name, uri) in &scope {
        let is_new = rendered.get(name) != Some(uri) && !(name.is_empty() && uri.is_empty() && !rendered.contains_key(name));
        if name == "xml" || !is_new || (exclusive && !used.contains(name)) {
            continue;
        }
        let colon = if name.is_empty() { "" } else { ":" };
        *out += &format!(" xmlns{colon}{name}=\"{}\"", escape_attribute(uri));
        rendered.insert(name.clone(), uri.clone());
    }
    attributes.sort_by_cached_key(|a| (a.ns.clone(), a.local().encode_utf16().collect::<Vec<u16>>()));
    for a in attributes {
        debug_assert!(a.ns.as_deref() != Some(XML_NS) || a.name.starts_with("xml:"));
        *out += &format!(" {}=\"{}\"", a.name, escape_attribute(&a.value));
    }
    out.push('>');
    for child in &doc[id].children {
        write_node(doc, *child, exclusive, &scope, &rendered, out)?;
    }
    *out += &format!("</{}>", element.name);
    Ok(())
}

fn escape_attribute(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '&' => out += "&amp;",
            '<' => out += "&lt;",
            '"' => out += "&quot;",
            '\t' => out += "&#x9;",
            '\n' => out += "&#xA;",
            '\r' => out += "&#xD;",
            c => out.push(c),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn writes_numbers() {
        for (text, expected) in [
            ("1.50", "1.5"),
            ("100", "100"),
            ("-0.0", "0"),
            ("0.1", "0.1"),
            ("1234567.891", "1234567.891"),
            ("0.000001", "0.000001"),
            ("0.0000001", "1e-7"),
            ("1e21", "1e+21"),
            ("123456789012345678901", "123456789012345680000"),
            ("0.30000000000000004", "0.3"),
            ("-12.5e2", "-1250"),
        ] {
            assert_eq!(decimal(text).as_deref(), Some(expected), "{text}");
        }
        assert_eq!((decimal("inf"), decimal("1e999"), decimal("x")), (None, None, None));
    }

    #[test]
    fn canonicalizes_xml() {
        let source = "<a xmlns='u:a' xmlns:p='v:a' c='1' b='x&#10;&quot;'><!-- c --><p:b d=''/>&gt;\u{e9}<c xmlns=''/></a>";
        let expected = "<a xmlns=\"u:a\" xmlns:p=\"v:a\" b=\"x&#xA;&quot;\" c=\"1\"><p:b d=\"\"></p:b>&gt;\u{e9}<c xmlns=\"\"></c></a>";
        assert_eq!(canonical_xml(source).unwrap(), expected);
        let doc = xml::parse_as(source.as_bytes(), xml::Reading::Whole).unwrap().unwrap();
        let inner = doc.child_elements(doc.root()).next().unwrap().0;
        assert_eq!(canonicalize(&doc, inner, true).unwrap(), "<p:b xmlns:p=\"v:a\" d=\"\"></p:b>");
        assert_eq!(canonicalize(&doc, inner, false).unwrap(), "<p:b xmlns=\"u:a\" xmlns:p=\"v:a\" d=\"\"></p:b>");
        let relative = |text: &str| canonical_xml(text).unwrap_err();
        assert_eq!(relative("<a xmlns:q='b' xmlns:p=' v '/>"), "Element a has a relative namespace: p=\" v \"");
    }
}
