//! Resources in the form of R6, written as Java's composers for its classes do. Requests in terminology caches
//! are found by this text, so element order, indentation and line breaks all matter.
//!
//! [`compose`] and [`compose_dense`] write JSON, and [`xml::compose`] writes XML.

pub mod xml;

use crate::json::{Kind, Node};
use crate::terminology::java::escape_json;
use std::collections::HashMap;
use std::sync::OnceLock;

/// `Type<Parent: name=ChildType ...`, extracted from Java by `tools/json_order.py`.
static ORDER: &str = include_str!("../resources/order.txt");

/// Resources that R6 has outside its core. They say what defines them.
const ADDITIONAL: [(&str, &str); 5] = [
    ("GraphDefinition", "http://hl7.org/fhir/StructureDefinition/GraphDefinition|0.1.0"),
    ("StructureMap", "http://hl7.org/fhir/StructureDefinition/StructureMap|0.1.0"),
    ("TestPlan", "http://hl7.org/fhir/StructureDefinition/TestPlan|0.1.0-snapshot1"),
    ("TestReport", "http://hl7.org/fhir/StructureDefinition/TestReport|0.1.0-snapshot1"),
    ("TestScript", "http://hl7.org/fhir/StructureDefinition/TestScript|0.1.0-snapshot1"),
];

fn definition_of(resource_type: &str) -> Option<&'static str> {
    ADDITIONAL.iter().find(|(name, _)| *name == resource_type).map(|(_, url)| *url)
}

/// An element of constraints that R4 has before `source`, and R6 no longer.
const XPATH: &str = "xpath";

struct Field {
    name: &'static str,
    /// Type of a complex element; choices have none and end in `[x]`.
    child: Option<&'static str>,
}

impl Field {
    /// The type of the value of a property for this element.
    fn type_of<'n>(&self, property: &'n str) -> &'n str
    where
        'static: 'n,
    {
        match (self.child, self.name.strip_suffix("[x]")) {
            (Some(child), _) => child,
            // The suffix of a choice is its type, and `_name` holds extensions.
            (None, Some(prefix)) if !property.starts_with('_') => &property[prefix.len()..],
            _ => "Element",
        }
    }

    /// The name of the property that an object has for this element.
    fn property_in<'n>(&self, node: &'n Node) -> Option<&'n str> {
        let props = &node.as_object()?.props;
        let names = props.iter().map(|p| p.name.strip_prefix('_').unwrap_or(&p.name));
        { names }.find(|n| self.is_named(n))
    }

    /// Whether a property without its underscore belongs to this element.
    fn is_named(&self, name: &str) -> bool {
        match self.name.strip_suffix("[x]") {
            Some(prefix) => name.strip_prefix(prefix).is_some_and(|k| k.starts_with(|c: char| c.is_ascii_uppercase())),
            None => self.name == name,
        }
    }
}

fn fields(type_name: &str) -> Option<&'static [Field]> {
    static TYPES: OnceLock<HashMap<&'static str, Vec<Field>>> = OnceLock::new();
    let types = TYPES.get_or_init(|| {
        let mut own = HashMap::new();
        for line in ORDER.lines() {
            let (head, list) = line.split_once(':').unwrap_or((line, ""));
            let (name, parent) = head.split_once('<').unwrap_or((head, ""));
            own.insert(name, (parent, list));
        }
        let all = |name: &'static str| {
            let mut lists = Vec::new();
            let mut next = Some(name);
            while let Some((parent, list)) = next.and_then(|n| own.get(n)) {
                lists.push(*list);
                next = Some(parent);
            }
            let mut fields: Vec<Field> = lists.iter().rev().flat_map(|l| l.split_whitespace()).map(field).collect();
            if name == "ElementDefinition.ElementDefinitionConstraintComponent" {
                fields.insert(fields.len() - 1, field(XPATH));
            }
            fields
        };
        own.keys().map(|name| (*name, all(name))).collect()
    });
    types.get(type_name).map(Vec::as_slice)
}

/// Whether Java's model of R6 has a type.
pub fn has_type(name: &str) -> bool {
    fields(name).is_some()
}

/// The type that Java's model of R6 has for a property of a type, if it has the property.
pub fn type_within<'n>(type_name: &str, property: &'n str) -> Option<&'n str> {
    fields(type_name)?.iter().find(|f| f.is_named(property)).map(|f| f.type_of(property))
}

fn field(text: &'static str) -> Field {
    match text.split_once('=') {
        Some((name, child)) => Field { name, child: Some(child) },
        None => Field { name: text, child: None },
    }
}

/// Composes an element or resource in Java's `PRETTY` style.
pub fn compose(node: &Node, type_name: &str) -> String {
    let mut composer = Composer { out: String::new(), indent: 0, pretty: true };
    composer.object(node, type_name);
    composer.out
}

/// Composes in the `NORMAL` style, without white space.
pub fn compose_dense(node: &Node, type_name: &str) -> String {
    let mut composer = Composer { out: String::new(), indent: 0, pretty: false };
    composer.object(node, type_name);
    composer.out
}

/// A resource as Java's classes hold it: without properties that R6 does not have, and with its narrative as
/// Java writes it.
pub fn known_content(mut resource: Node) -> Node {
    keep_known(&mut resource, "Element");
    resource
}

fn keep_known(node: &mut Node, type_name: &str) {
    let resource = node.str_at("resourceType").map(str::to_string);
    let type_name = resource.as_deref().unwrap_or(type_name);
    match &mut node.kind {
        Kind::Object(o) => {
            let Some(known) = fields(type_name) else { return };
            let field = |name: &str| known.iter().find(|f| f.name != XPATH && f.is_named(name.strip_prefix('_').unwrap_or(name)));
            o.props.retain(|p| p.name == "resourceType" || field(&p.name).is_some());
            for p in &mut o.props {
                if let ("Narrative", "div", Kind::String(s)) = (type_name, p.name.as_str(), &p.value.kind) {
                    if let Ok((root, _)) = crate::xhtml::parse(s, Some("div"), true) {
                        p.value.kind = Kind::String(root.compose());
                    }
                } else if let Some(f) = field(&p.name) {
                    keep_known(&mut p.value, f.type_of(&p.name));
                }
            }
        }
        Kind::Array(a) => a.items.iter_mut().for_each(|i| keep_known(i, type_name)),
        _ => {}
    }
}

struct Composer {
    out: String,
    indent: usize,
    pretty: bool,
}

impl Composer {
    fn line(&mut self) {
        if !self.pretty {
            return;
        }
        self.out.push_str("\r\n");
        for _ in 0..self.indent {
            self.out.push_str("  ");
        }
    }

    fn object(&mut self, node: &Node, type_name: &str) {
        let resource = node.str_at("resourceType");
        let type_name = resource.unwrap_or(type_name);
        self.out.push('{');
        self.indent += 1;
        self.line();
        let mut first = true;
        let mut named = |c: &mut Composer, name: &str| {
            if !first {
                c.out.push(',');
                c.line();
            }
            first = false;
            c.out.push_str(&format!("\"{name}\"{}", if c.pretty { " : " } else { ":" }));
        };
        if let Some(r) = resource {
            named(self, "resourceType");
            self.string(r);
            if let Some(url) = definition_of(r) {
                named(self, "resourceDefinition");
                self.string(url);
            }
        }
        let props = node.as_object().map_or(&[][..], |o| &o.props);
        let known = fields(type_name).unwrap_or(&[]);
        let position = |name: &str| {
            let plain = name.strip_prefix('_').unwrap_or(name);
            known.iter().position(|f| f.is_named(plain)).unwrap_or(known.len()) * 2 + name.starts_with('_') as usize
        };
        let mut ordered: Vec<_> = props.iter().filter(|p| p.name != "resourceType" && p.name != "resourceDefinition").collect();
        ordered.sort_by_key(|p| position(&p.name));
        for p in ordered {
            if is_empty(&p.value) {
                continue;
            }
            let child = known.get(position(&p.name) / 2).map_or("Element", |f| f.type_of(&p.name));
            named(self, &p.name);
            self.value(&p.value, child);
        }
        self.indent -= 1;
        self.line();
        self.out.push('}');
    }

    fn value(&mut self, node: &Node, type_name: &str) {
        match &node.kind {
            Kind::Object(_) => self.object(node, type_name),
            Kind::Array(a) => {
                self.out.push('[');
                for (i, item) in a.items.iter().enumerate() {
                    if i > 0 {
                        self.out.push(',');
                        self.line();
                    }
                    self.value(item, type_name);
                }
                self.out.push(']');
            }
            Kind::String(s) => self.string(s),
            Kind::Number(n) => self.out.push_str(n),
            Kind::Boolean(b) => self.out.push_str(if *b { "true" } else { "false" }),
            Kind::Null => self.out.push_str("null"),
        }
    }

    fn string(&mut self, s: &str) {
        self.out.push('"');
        self.out.push_str(&escape_json(s));
        self.out.push('"');
    }
}

fn is_empty(node: &Node) -> bool {
    match &node.kind {
        Kind::Object(o) => o.props.iter().all(|p| is_empty(&p.value)),
        Kind::Array(a) => a.items.iter().all(is_empty),
        Kind::String(s) => s.is_empty(),
        Kind::Null => true,
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::json;

    #[test]
    fn orders_and_indents_like_java() {
        let source = r#"{"text":"t","coding":[{"code":"c","system":"s","_display":{"extension":
            [{"valueCode":"x","url":"u"}]}},{"code":"d"}]}"#;
        let expected = r#"{
  "coding" : [{
    "system" : "s",
    "code" : "c",
    "_display" : {
      "extension" : [{
        "url" : "u",
        "valueCode" : "x"
      }]
    }
  },
  {
    "code" : "d"
  }],
  "text" : "t"
}"#;
        let node = json::parse(source).unwrap();
        assert_eq!(compose(&node, "CodeableConcept").replace("\r\n", "\n"), expected);
    }
}
