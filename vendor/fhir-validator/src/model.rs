//! The elements of the classes in Java's current model, from `tools/model_elements.py`. Java writes definitions as JSON
//! in their order when it needs them as content, and drops what they do not have when it reads some.

use crate::json::{Kind, Node};
use crate::tree;
use std::collections::HashMap;
use std::sync::OnceLock;

static TABLE: &str = include_str!("../resources/model.txt");

type Classes = HashMap<&'static str, Vec<(&'static str, Option<&'static str>)>>;

fn classes() -> &'static Classes {
    static READ: OnceLock<Classes> = OnceLock::new();
    let read = |e: &'static str| e.split_once(':').map_or((e, None), |(name, class)| (name, Some(class)));
    READ.get_or_init(|| {
        let lines = TABLE.lines().filter_map(|l| l.split_once(' '));
        lines.map(|(name, elements)| (name, elements.split(' ').map(read).collect())).collect()
    })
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
    if let Some((root, _)) = html {
        tree::set_text(narrative, "div", &root.compose());
    }
}

fn fill(node: &Node, class: &str, out: &mut Node) {
    let Some(elements) = classes().get(class) else {
        *out = node.clone();
        return;
    };
    let mut add = |name: &str, class: &str| {
        for (name, class) in [(name.to_string(), class), (format!("_{name}"), "Element")] {
            if let Some(value) = node.get(&name).filter(|v| !tree::is_empty(v)) {
                tree::set(out, &name, object(value, class));
            }
        }
    };
    for (name, kind) in elements {
        match kind {
            Some("*") => {
                if let Some(c) = tree::choice(node, name) {
                    add(c.property, c.type_name);
                }
            }
            kind => add(name, kind.unwrap_or_default()),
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
    for (name, kind) in elements {
        match kind {
            Some("*") => {
                if let Some(c) = tree::choice(node, name) {
                    parts.push(format!("{name}[x]: {}", describe(c.value, c.extra, c.type_name)));
                }
            }
            kind => {
                let there = |name: &str| node.get(name).filter(|v| !tree::is_empty(v));
                let (value, extra) = (there(name), there(&format!("_{name}")));
                if value.or(extra).is_some() {
                    parts.push(format!("{name}: {}", describe(value, extra, kind.unwrap_or_default())));
                }
            }
        }
    }
    format!("{{{}}}", parts.join(", "))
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
