//! The elements of the classes in Java's current model, from `tools/model_elements.py`. Java writes definitions as JSON
//! in their order when it needs them as content, and drops what they do not have when it reads some.

use crate::json::{Kind, Node};
use crate::tree;
use std::collections::HashMap;
use std::sync::OnceLock;

static TABLE: &str = include_str!("../resources/model.txt");

/// An element, or a value that is always written.
pub struct Element {
    pub name: &'static str,
    pub is_list: bool,
    kind: What,
}

#[derive(Clone, Copy)]
enum What {
    Primitive,
    /// One of a type of which two texts can be the same value.
    ByValue(&'static str),
    /// Of a list of codes also the values are written that are not there.
    Codes,
    AnyType,
    Class(&'static str),
    Constant(&'static str),
}

impl Element {
    fn read(text: &'static str) -> Element {
        let (name, kind) = text.split_once(':').unwrap_or((text, ""));
        let kind = match kind {
            "" => What::Primitive,
            "[]" => What::Codes,
            "*" => What::AnyType,
            k => match k.split_at(1) {
                ("=", text) => What::Constant(text),
                ("~", name) => What::ByValue(tree::primitive(name).expect("a primitive type")),
                _ => What::Class(k),
            },
        };
        Element { name: name.trim_end_matches('+'), is_list: name.ends_with('+'), kind }
    }

    pub fn is_choice(&self) -> bool {
        matches!(self.kind, What::AnyType)
    }

    /// The primitive type by which its text is read, where two texts can be the same value.
    pub fn read_as(&self) -> Option<&'static str> {
        match self.kind {
            What::ByValue(name) => Some(name),
            _ => None,
        }
    }

    /// The class of what is in it.
    pub fn class(&self) -> Option<&'static str> {
        match self.kind {
            What::Class(c) => Some(c),
            _ => None,
        }
    }
}

type Classes = HashMap<&'static str, Vec<Element>>;

fn classes() -> &'static Classes {
    static READ: OnceLock<Classes> = OnceLock::new();
    READ.get_or_init(|| {
        let lines = TABLE.lines().filter_map(|l| l.split_once(' '));
        lines.map(|(name, elements)| (name, elements.split(' ').map(Element::read).collect())).collect()
    })
}

/// The class of what is in an element, also if that is one of the types of a choice.
pub fn class_in<'a>(class: &str, name: &'a str) -> Option<&'a str> {
    let elements = classes().get(class)?;
    let choice = |e: &&Element| e.is_choice() && name.strip_prefix(e.name).is_some_and(|t| t.starts_with(char::is_uppercase));
    match elements.iter().find(|e| e.name == name) {
        Some(e) => e.class(),
        None => elements.iter().find(choice).map(|e| &name[e.name.len()..]),
    }
}

/// The elements of a class.
pub fn elements(class: &str) -> Option<&'static [Element]> {
    classes().get(class).map(Vec::as_slice)
}

/// An element of a class.
pub fn element(class: &str, name: &str) -> Option<&'static Element> {
    classes().get(class)?.iter().find(|e| e.name == name)
}

/// Goes through the lists of codes in an object of a class.
pub fn each_code_list(node: &mut Node, class: &str, seen: &mut impl FnMut(&mut Node, &'static str)) {
    if let Kind::Array(a) = &mut node.kind {
        return a.items.iter_mut().for_each(|n| each_code_list(n, class, seen));
    }
    let Some(elements) = classes().get(class).filter(|_| node.as_object().is_some()) else { return };
    elements.iter().filter(|e| matches!(e.kind, What::Codes)).for_each(|e| seen(node, e.name));
    let Kind::Object(o) = &mut node.kind else { return };
    // Java looks at each entry of a list, but at no single element with nothing in it.
    for p in o.props.iter_mut().filter(|p| p.value.as_array().is_some() || !tree::is_empty(&p.value)) {
        if let Some(inner) = class_in(class, &p.name).filter(|c| *c != "Resource").map(str::to_string) {
            each_code_list(&mut p.value, &inner, seen);
        }
    }
}

/// A resource as Java writes it: without what its class does not have, and in the order of its elements.
pub fn arrange(resource: &Node) -> Node {
    let class = resource.str_at("resourceType").unwrap_or_default();
    let mut out = tree::with(&[("resourceType", tree::string(class))]);
    fill(resource, class, &mut out);
    out
}

fn object(node: &Node, class: &str) -> Node {
    match (class, &node.kind) {
        (_, Kind::Array(a)) => tree::array(a.items.iter().map(|n| object(n, class)).collect()),
        // An object with nothing in it, in a list.
        ("" | "Element", Kind::Null) => node.clone(),
        (_, Kind::Null) => tree::object(),
        ("Resource", Kind::Object(_)) => arrange(node),
        (_, Kind::Object(_)) => {
            let mut out = tree::object();
            fill(node, class, &mut out);
            if class == "Narrative" {
                rewrite_html(&mut out);
            }
            out
        }
        _ => node.clone(),
    }
}

/// Java reads the HTML and writes it again, which can change how its tags look.
fn rewrite_html(narrative: &mut Node) {
    let html = narrative.str_at("div").and_then(|d| crate::xhtml::parse(d, Some("div"), true).ok());
    if let Some((mut root, _)) = html {
        if root.children.is_empty() {
            tree::remove(narrative, "div");
        } else {
            if root.attributes.get("xmlns").flatten().is_none() {
                root.attributes.put("xmlns", Some("http://www.w3.org/1999/xhtml".into()));
            }
            tree::set_text(narrative, "div", &root.compose());
        }
    }
}

fn fill(node: &Node, class: &str, out: &mut Node) {
    let Some(elements) = classes().get(class) else {
        *out = node.clone();
        return;
    };
    let add = |name: &str, class: &str, out: &mut Node| {
        for (name, class) in [(name.to_string(), class), (format!("_{name}"), "Element")] {
            if let Some(value) = node.get(&name).filter(|v| !tree::is_empty(v)) {
                let written = object(value, class);
                match &written.kind {
                    Kind::Object(o) if o.props.is_empty() => {}
                    // What was there is nothing that Java writes.
                    _ if !class.is_empty() && tree::is_empty(&written) => {}
                    _ if class.is_empty() => tree::set(out, &name, without_last_null(written)),
                    _ => tree::set(out, &name, written),
                }
            }
        }
    };
    for e in elements {
        match e.kind {
            What::AnyType => {
                if let Some(c) = tree::choice(node, e.name) {
                    add(c.property, c.type_name, out);
                }
            }
            What::Codes => codes(node, e.name, out),
            What::Constant(text) => tree::set_text(out, e.name, text),
            What::Class(class) => add(e.name, class, out),
            What::Primitive | What::ByValue(_) => add(e.name, "", out),
        }
    }
}

/// `{name: value, ...}`, for messages: the elements that have values, in their order, and not those of a primitive one that
/// has a value itself.
pub fn describe(value: Option<&Node>, extra: Option<&Node>, class: &str) -> String {
    if let Some(items) = value.and_then(Node::as_array).or(extra.and_then(Node::as_array)) {
        let at = |list: Option<&Node>, i: usize| list.and_then(Node::as_array).and_then(|l| l.get(i)).cloned();
        let count = items.len().max(extra.and_then(Node::as_array).map_or(0, <[Node]>::len));
        let all: Vec<String> = (0..count).map(|i| describe(at(value, i).as_ref(), at(extra, i).as_ref(), class)).collect();
        return if let [only] = &all[..] { only.clone() } else { format!("[{}]", all.join(", ")) };
    }
    if let Some(text) = value.and_then(|v| v.primitive_text()) {
        return text.to_string();
    }
    let object = value.filter(|v| v.as_object().is_some());
    let (Some(node), class) = (object.or(extra), if object.is_some() { class } else { "Element" }) else { return "(none)".into() };
    let elements = classes().get(class).or(classes().get("Element")).expect("in the table");
    let mut parts = Vec::new();
    for element in elements {
        let name = element.name;
        match element.kind {
            What::Constant(_) => {}
            What::AnyType => {
                if let Some(c) = tree::choice(node, name) {
                    parts.push(format!("{name}[x]: {}", describe(c.value, c.extra, c.type_name)));
                }
            }
            _ => {
                let there = |name: &str| node.get(name).filter(|v| !tree::is_empty(v));
                let (value, extra) = (there(name), there(&format!("_{name}")));
                if value.or(extra).is_some() {
                    parts.push(format!("{name}: {}", describe(value, extra, element.class().unwrap_or_default())));
                }
            }
        }
    }
    format!("{{{}}}", parts.join(", "))
}

/// Java writes a null for a value that has only extensions, but not for the last of a list.
fn without_last_null(mut value: Node) -> Node {
    if let Kind::Array(a) = &mut value.kind {
        if a.items.last().is_some_and(|n| matches!(n.kind, Kind::Null)) {
            a.items.pop();
        }
    }
    value
}

/// Of a list of codes Java writes the values even when it has none, but only extensions.
fn codes(node: &Node, name: &str, out: &mut Node) {
    let (values, extras): (Vec<_>, Vec<_>) = tree::primitives(node, name).into_iter().map(|p| (p.value, p.extra)).unzip();
    if values.iter().chain(&extras).all(Option::is_none) {
        return;
    }
    let listed = |items: Vec<Option<Node>>| tree::array(items.into_iter().map(|i| i.unwrap_or_else(tree::null)).collect());
    let has_extras = extras.iter().any(Option::is_some);
    tree::set(out, name, listed(values));
    if has_extras {
        tree::set(out, &format!("_{name}"), object(&listed(extras), "Element"));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn describes_values() {
        let v = crate::json::parse(r#"{"text":"t","coding":[{"_version":{"id":"v"},"code":"c","system":"s"},{"extension":[{"valueCode":"x","url":"u"}]}]}"#).unwrap();
        let wanted = "{coding: [{system: s, version: {id: v}, code: c}, {extension: {url: u, value[x]: x}}], text: t}";
        assert_eq!(describe(Some(&v), None, "CodeableConcept"), wanted);
        assert_eq!(describe(None, None, "string"), "(none)");
    }

    #[test]
    fn writes_what_the_class_has_in_its_order() {
        let source = r#"{"item":[{"type":"string","_type":{"extension":[{"valueCode":"x","url":"u"}]},"nope":1,"linkId":"a","initial":[{"valueString":"b"}]}],
            "scope":{"x":1},"status":"active","resourceType":"Questionnaire","contained":[{"status":"draft","id":"c","resourceType":"ValueSet","scope":{}}]}"#;
        let wanted = r#"{"resourceType":"Questionnaire","contained":[{"resourceType":"ValueSet","id":"c","status":"draft"}],"status":"active","item":[{"linkId":"a","type":"string","_type":{"extension":[{"url":"u","valueCode":"x"}]},"initial":[{"valueString":"b"}]}]}"#;
        assert_eq!(arrange(&crate::json::parse(source).unwrap()).to_string(), wanted);
    }

    #[test]
    fn html_is_written_anew() {
        let source = r#"{"resourceType":"Questionnaire","text":{"status":"generated","div":"<div xmlns=\"http://www.w3.org/1999/xhtml\"><img src=\"a\"alt=\"b\"/></div>"}}"#;
        let written = source.replace(r#"\"alt"#, r#"\" alt"#);
        assert_eq!(arrange(&crate::json::parse(source).unwrap()).to_string(), written);
        let title = crate::json::parse("{\"title\":\"a\u{a0}b\"}").unwrap();
        assert_eq!(crate::json::Composed(&title).to_string(), r#"{"title":"a\u00a0b"}"#);
    }
}
