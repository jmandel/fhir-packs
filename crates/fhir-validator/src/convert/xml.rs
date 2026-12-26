//! Reads definitions written in XML into the JSON form.
//!
//! JSON distinguishes lists and value types where XML does not, so this needs the definitions of the
//! resource and its types. It is for definitions only; content being validated has its own parser.
//!
//! Own texts: definitions in XML have a parser of their own here, and Java's says other things.

use crate::context::Context;
use crate::definitions::{SdKind, StructureDefinition};
use crate::json::Node;
use crate::tree::{self, Primitive};
use std::sync::Arc;

/// A parsed XML element. Namespaces are dropped.
struct Xml {
    name: String,
    attributes: Vec<(String, String)>,
    children: Vec<Xml>,
    /// Source text, kept for XHTML.
    source: std::ops::Range<usize>,
}

pub fn read(text: &str, context: &Context) -> Result<Node, String> {
    let mut parser = Parser { text, at: 0 };
    parser.skip_prolog()?;
    let root = parser.element()?;
    resource(&root, text, context)
}

/// The type of a resource, and its URL if it has one, without knowing what else it can have.
pub fn outline(text: &str) -> Result<(String, Option<String>), String> {
    let mut parser = Parser { text, at: 0 };
    parser.skip_prolog()?;
    let root = parser.element()?;
    let url = root.children.iter().find(|c| c.name == "url").and_then(|c| c.attributes.iter().find(|(n, _)| n == "value"));
    let url = url.map(|(_, v)| v.clone());
    Ok((root.name, url))
}

fn resource(xml: &Xml, text: &str, context: &Context) -> Result<Node, String> {
    let sd = context
        .fetch_type(&xml.name)
        .ok_or_else(|| format!("No definition for {} in this version", xml.name))?;
    let mut node = tree::with(&[("resourceType", tree::string(&xml.name))]);
    fill(&mut node, xml, text, &sd, 0, context)?;
    Ok(node)
}

/// Adds the content of `xml` to `node`, which the element at `index` of `sd` describes.
fn fill(
    node: &mut Node,
    xml: &Xml,
    text: &str,
    sd: &Arc<StructureDefinition>,
    index: usize,
    context: &Context,
) -> Result<(), String> {
    for (name, value) in &xml.attributes {
        if name == "id" || name == "url" {
            tree::set_text(node, name, value);
        }
    }
    let children = sd.children(index);
    for child in &xml.children {
        if child.name == "div" {
            tree::set_text(node, "div", &text[child.source.clone()]);
            continue;
        }
        let definition = children.iter().find_map(|d| {
            let tail = d.tail();
            match tail.strip_suffix("[x]") {
                _ if tail == child.name => Some((d, None)),
                Some(stem) => Some((d, Some(child.name.strip_prefix(stem)?))),
                None => None,
            }
        });
        // Elements of a later version, met when reading its definitions, are typed by appearance.
        let Some((definition, suffix)) = definition else {
            add_unknown(node, child, xml, text, context)?;
            continue;
        };
        if child.children.len() == 1 && definition.types.iter().any(|t| t.code == "Resource") {
            let inner = resource(&child.children[0], text, context)?;
            add(node, &child.name, inner, definition.repeats());
            continue;
        }
        let type_name = match suffix {
            Some(s) => {
                let named = definition.types.iter().find(|t| t.code.eq_ignore_ascii_case(s));
                named.map_or(s, |t| &t.code).to_string()
            }
            None => definition.types.first().map(|t| t.code.clone()).unwrap_or_default(),
        };
        let at = sd.index_of(definition).expect("a child of this structure");
        let inline = !sd.children(at).is_empty();
        if inline {
            let mut value = tree::object();
            fill(&mut value, child, text, sd, at, context)?;
            add(node, &child.name, value, definition.repeats());
        } else if let Some(reference) = &definition.content_reference {
            let id = reference.rsplit('#').next().unwrap_or_default();
            let target = sd.elements_or_none().iter().position(|e| e.id == id || e.path == id);
            let target = target.ok_or_else(|| format!("No element {reference}"))?;
            let mut value = tree::object();
            fill(&mut value, child, text, sd, target, context)?;
            add(node, &child.name, value, definition.repeats());
        } else {
            let known = context.fetch_type(&type_name);
            let type_sd = known.ok_or_else(|| format!("Unknown type {type_name}"))?;
            if type_sd.kind == SdKind::Primitive {
                let item = primitive(child, text, &type_name, context)?;
                add_primitive(node, &child.name, item, definition.repeats());
            } else {
                let mut value = tree::object();
                fill(&mut value, child, text, &type_sd, 0, context)?;
                add(node, &child.name, value, definition.repeats());
            }
        }
    }
    Ok(())
}

fn primitive(xml: &Xml, text: &str, type_name: &str, context: &Context) -> Result<Primitive, String> {
    let value = xml.attributes.iter().find(|(n, _)| n == "value").map(|(_, v)| match type_name {
        "boolean" => tree::boolean(v == "true"),
        "integer" | "decimal" | "unsignedInt" | "positiveInt" => tree::number(v),
        _ => tree::string(v),
    });
    let mut extra = tree::object();
    for (name, v) in xml.attributes.iter().filter(|(n, _)| n == "id") {
        tree::set_text(&mut extra, name, v);
    }
    let element = context.fetch_type("Element").ok_or("No definition for Element")?;
    let extensions = Xml { attributes: Vec::new(), ..copy_shallow(xml) };
    fill(&mut extra, &extensions, text, &element, 0, context)?;
    Ok(Primitive { value, extra: Some(extra).filter(|e| !tree::is_empty(e)) })
}

fn copy_shallow(xml: &Xml) -> Xml {
    Xml {
        name: xml.name.clone(),
        attributes: xml.attributes.clone(),
        children: xml.children.iter().map(copy_shallow).collect(),
        source: xml.source.clone(),
    }
}

/// An element with no definition here: a list if it is repeated or known to be one.
fn add_unknown(node: &mut Node, xml: &Xml, parent: &Xml, text: &str, context: &Context) -> Result<(), String> {
    const LISTS: [&str; 4] = ["additional", "valueAlternatives", "usage", "additionalAttribute"];
    let count = parent.children.iter().filter(|c| c.name == xml.name).count();
    let repeats = count > 1 || LISTS.contains(&xml.name.as_str());
    let value = xml.attributes.iter().find(|(n, _)| n == "value").map(|(_, v)| v.as_str());
    let type_name = match value {
        Some("true" | "false") => "boolean",
        Some(_) => "string",
        None => {
            let mut value = tree::object();
            for (name, v) in &xml.attributes {
                tree::set_text(&mut value, name, v);
            }
            for child in &xml.children {
                add_unknown(&mut value, child, xml, text, context)?;
            }
            add(node, &xml.name, value, repeats);
            return Ok(());
        }
    };
    let item = primitive(xml, text, type_name, context)?;
    add_primitive(node, &xml.name, item, repeats);
    Ok(())
}

fn add(node: &mut Node, name: &str, value: Node, repeats: bool) {
    match repeats {
        true => tree::list_mut(node, name).push(value),
        false => tree::set(node, name, value),
    }
}

fn add_primitive(node: &mut Node, name: &str, item: Primitive, repeats: bool) {
    if repeats {
        let mut items = tree::primitives(node, name);
        items.push(item);
        return tree::set_primitives(node, name, items);
    }
    if let Some(v) = item.value {
        tree::set(node, name, v);
    }
    if let Some(e) = item.extra {
        tree::set(node, &format!("_{name}"), e);
    }
}

struct Parser<'a> {
    text: &'a str,
    at: usize,
}

impl Parser<'_> {
    fn rest(&self) -> &str {
        &self.text[self.at..]
    }

    fn fail<T>(&self, what: &str) -> Result<T, String> {
        let line = self.text[..self.at].matches('\n').count() + 1;
        Err(format!("XML error at line {line}: {what}"))
    }

    fn skip_past(&mut self, end: &str) -> Result<(), String> {
        match self.rest().find(end) {
            Some(i) => {
                self.at += i + end.len();
                Ok(())
            }
            None => self.fail(&format!("expected {end}")),
        }
    }

    fn skip_space(&mut self) {
        self.at += self.rest().len() - self.rest().trim_start().len();
    }

    /// Skips a comment or processing instruction, if one is next.
    fn skip_markup(&mut self) -> Result<bool, String> {
        for (start, end) in [("<!--", "-->"), ("<?", "?>"), ("<!DOCTYPE", ">")] {
            if self.rest().starts_with(start) {
                self.skip_past(end)?;
                return Ok(true);
            }
        }
        Ok(false)
    }

    fn skip_prolog(&mut self) -> Result<(), String> {
        if self.rest().starts_with('\u{feff}') {
            self.at += '\u{feff}'.len_utf8();
        }
        self.skip_space();
        while self.skip_markup()? {
            self.skip_space();
        }
        Ok(())
    }

    fn name(&mut self) -> String {
        let end = self.rest().find(|c: char| c.is_whitespace() || "=/>".contains(c));
        let name = self.rest()[..end.unwrap_or(self.rest().len())].to_string();
        self.at += name.len();
        name
    }

    fn element(&mut self) -> Result<Xml, String> {
        let start = self.at;
        if !self.rest().starts_with('<') {
            return self.fail("expected an element");
        }
        self.at += 1;
        let full = self.name();
        let mut attributes = Vec::new();
        loop {
            self.skip_space();
            if self.rest().starts_with("/>") {
                self.at += 2;
                let (name, source) = (local(&full), start..self.at);
                return Ok(Xml { name, attributes, children: Vec::new(), source });
            }
            if self.rest().starts_with('>') {
                self.at += 1;
                break;
            }
            let name = self.name();
            self.skip_space();
            if name.is_empty() || !self.rest().starts_with('=') {
                return self.fail("expected an attribute");
            }
            self.at += 1;
            self.skip_space();
            let Some(quote) = self.rest().chars().next().filter(|c| "\"'".contains(*c)) else {
                return self.fail("expected a quoted value");
            };
            self.at += 1;
            let from = self.at;
            self.skip_past(&quote.to_string())?;
            attributes.push((name, unescape(&self.text[from..self.at - 1])));
        }
        let mut children = Vec::new();
        loop {
            match self.rest().find('<') {
                Some(i) => self.at += i,
                None => return self.fail(&format!("no end for {full}")),
            }
            if self.rest().starts_with("<![CDATA[") {
                self.skip_past("]]>")?;
            } else if self.rest().starts_with("</") {
                self.skip_past(">")?;
                break;
            } else if !self.skip_markup()? {
                children.push(self.element()?);
            }
        }
        Ok(Xml { name: local(&full), attributes, children, source: start..self.at })
    }
}

fn local(name: &str) -> String {
    name.rsplit(':').next().unwrap_or(name).to_string()
}

/// Resolves entities and normalises white space, as for any attribute value.
fn unescape(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    let mut rest = value;
    while let Some(i) = rest.find(['&', '\n', '\t', '\r']) {
        out += &rest[..i];
        rest = &rest[i..];
        if let Some(tail) = rest.strip_prefix("\r\n") {
            out.push(' ');
            rest = tail;
            continue;
        }
        if !rest.starts_with('&') {
            out.push(' ');
            rest = &rest[1..];
            continue;
        }
        let Some(end) = rest.find(';') else { break };
        let entity = &rest[1..end];
        let number = entity.strip_prefix('#').and_then(|n| match n.strip_prefix(['x', 'X']) {
            Some(hex) => u32::from_str_radix(hex, 16).ok(),
            None => n.parse().ok(),
        });
        match entity {
            "lt" => out.push('<'),
            "gt" => out.push('>'),
            "amp" => out.push('&'),
            "quot" => out.push('"'),
            "apos" => out.push('\''),
            _ => out.extend(number.and_then(char::from_u32)),
        }
        rest = &rest[end + 1..];
    }
    out + rest
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_xml() {
        let text = "<?xml version=\"1.0\"?><!-- c --><a:b xmlns=\"x\" id='1'><c value=\"p &amp;&#10;q\nr\"/> <d><e/></d></a:b>";
        let mut p = Parser { text, at: 0 };
        p.skip_prolog().unwrap();
        let x = p.element().unwrap();
        assert_eq!((x.name.as_str(), x.children.len()), ("b", 2));
        assert_eq!(x.children[0].attributes[0].1, "p &\nq r");
        assert_eq!(&text[x.children[1].source.clone()], "<d><e/></d>");
    }
}
