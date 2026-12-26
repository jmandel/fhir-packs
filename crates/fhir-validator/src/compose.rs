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

/// Elements that R4 or STU3 has and R6 no longer: the type, the element that comes after it ("" for the end), and it.
/// In R4 the place of a dose is a CodeableConcept, so that a CodeableReference has the elements of both.
const OLD: [(&str, &str, &str); 26] = [
    ("ElementDefinition.ElementDefinitionConstraintComponent", "source", XPATH),
    ("SampledData", "interval", "period"),
    ("Dosage", "condition", "sequence"),
    ("Dosage", "site", "asNeededBoolean"),
    ("Dosage", "site", "asNeededCodeableConcept=CodeableConcept"),
    ("Dosage", "", "maxDosePerPeriod=Ratio"),
    ("Dosage", "", "maxDosePerAdministration=Quantity"),
    ("Dosage", "", "maxDosePerLifetime=Quantity"),
    ("CodeableReference", "", "coding=Coding"),
    ("CodeableReference", "", "text"),
    ("StructureDefinition", "context", "contextType"),
    ("ElementDefinition.ElementDefinitionBindingComponent", "additional", "valueSet[x]"),
    ("Dosage", "", "dose[x]"),
    ("Dosage", "", "rate[x]"),
    ("Signature", "who", "who[x]"),
    ("Signature", "onBehalfOf", "onBehalfOf[x]"),
    ("Signature", "", "contentType"),
    ("Signature", "", "blob"),
    ("TriggerDefinition", "code", "eventName"),
    ("TriggerDefinition", "data", "eventTiming[x]"),
    ("TriggerDefinition", "data", "eventData=DataRequirement"),
    ("DataRequirement.DataRequirementCodeFilterComponent", "code", "valueSet[x]"),
    ("DataRequirement.DataRequirementCodeFilterComponent", "", "valueCoding=Coding"),
    ("Money", "", "code"),
    ("RelatedArtifact", "resource", "resource=Reference"),
    ("ParameterDefinition", "profile", "profile=Reference"),
];
const XPATH: &str = "xpath";

struct Field {
    name: &'static str,
    /// Type of a complex element; choices have none and end in `[x]`.
    child: Option<&'static str>,
    is_old: bool,
    /// An old one has the same name. That one is for objects, and this one for texts.
    has_twin: bool,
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
            for (_, next, old) in OLD.iter().filter(|o| o.0 == name) {
                let place = fields.iter().position(|f| f.name == *next).unwrap_or(fields.len());
                let old = Field { is_old: true, ..field(old) };
                let is_same = fields.get(place).is_some_and(|f| f.name == old.name);
                fields.insert(place, Field { has_twin: is_same, ..old });
                if is_same {
                    fields[place + 1].has_twin = true;
                }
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
    fields(type_name)?.iter().filter(|f| !f.is_old || f.name == XPATH).find(|f| f.is_named(property)).map(|f| f.type_of(property))
}

fn field(text: &'static str) -> Field {
    match text.split_once('=') {
        Some((name, child)) => Field { name, child: Some(child), is_old: false, has_twin: false },
        None => Field { name: text, child: None, is_old: false, has_twin: false },
    }
}

/// Composes an element or resource in Java's `PRETTY` style.
pub fn compose(node: &Node, type_name: &str) -> String {
    let mut composer = Composer { out: String::new(), indent: 0, pretty: true, is_r4: false, is_gson: false };
    composer.object(node, type_name);
    composer.out
}

/// The same for a resource in the form of R4, as Java's writer for that does it.
pub fn compose_r4(node: &Node) -> String {
    let mut composer = Composer { out: String::new(), indent: 0, pretty: true, is_r4: true, is_gson: false };
    composer.object(node, "");
    composer.out
}

/// The same for a resource in the form of STU3, whose writer is that of Gson.
pub fn compose_r3(node: &Node) -> String {
    let mut composer = Composer { out: String::new(), indent: 0, pretty: true, is_r4: true, is_gson: true };
    composer.object(node, "");
    composer.out
}

/// Composes in the `NORMAL` style, without white space.
pub fn compose_dense(node: &Node, type_name: &str) -> String {
    let mut composer = Composer { out: String::new(), indent: 0, pretty: false, is_r4: false, is_gson: false };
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
            let field = |name: &str| known.iter().find(|f| !f.is_old && f.is_named(name.strip_prefix('_').unwrap_or(name)));
            o.props.retain(|p| p.name == "resourceType" || field(&p.name).is_some());
            let mut has_empty_div = false;
            for p in &mut o.props {
                if let ("Narrative", "div", Kind::String(s)) = (type_name, p.name.as_str(), &p.value.kind) {
                    if let Ok((root, _)) = crate::xhtml::parse(s, Some("div"), true) {
                        has_empty_div = root.children.is_empty();
                        p.value.kind = Kind::String(root.compose());
                    }
                } else if let Some(f) = field(&p.name) {
                    if let (Some(_), Kind::Array(a)) = (f.child, &mut p.value.kind) {
                        // Java makes an object for each entry that is not a primitive.
                        a.items.iter_mut().filter(|i| matches!(i.kind, Kind::Null)).for_each(|i| *i = crate::tree::object());
                    }
                    keep_known(&mut p.value, f.type_of(&p.name));
                }
            }
            // `hasDiv()` is false for it.
            if has_empty_div {
                o.props.retain(|p| p.name != "div");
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
    is_r4: bool,
    /// Lines, colons and escapes are those of Gson's writer.
    is_gson: bool,
}

/// Lists of codes from an enumeration, which Java writes differently from others.
const LISTS_OF_CODES: [&str; 18] = [
    "aggregation", "allowedRelationship", "allowedType", "comparator", "conformance", "dayOfWeek", "daysOfWeek", "fhirVersion", "modifier", "operator",
    "patchFormat", "permittedDataType", "purpose", "referencePolicy", "representation", "scope", "supportedInteraction", "when",
];

impl Composer {
    fn put(&mut self, text: &str) {
        crate::budget::grow(&mut self.out, text.len());
        self.out.push_str(text);
    }

    fn line(&mut self) {
        if !self.pretty {
            return;
        }
        self.put(if self.is_gson { "\n" } else { "\r\n" });
        for _ in 0..self.indent {
            self.put("  ");
        }
    }

    fn object(&mut self, node: &Node, type_name: &str) {
        let resource = node.str_at("resourceType");
        let type_name = resource.unwrap_or(type_name);
        if is_empty(node) {
            self.put("{");
            if !self.is_gson {
                self.line();
            }
            self.put("}");
            return;
        }
        self.put("{");
        self.indent += 1;
        self.line();
        let mut first = true;
        let mut named = |c: &mut Composer, name: &str| {
            if !first {
                c.put(",");
                c.line();
            }
            first = false;
            let colon = match (c.pretty, c.is_gson) {
                (false, _) => ":",
                (true, true) => ": ",
                (true, false) => " : ",
            };
            c.put(&format!("\"{name}\"{colon}"));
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
        // A list in which some values are only ids or extensions.
        let keeps_all = |name: &str| self.is_r4 || LISTS_OF_CODES.contains(&name);
        let has_extras = |name: &str| node.get(&format!("_{name}")).is_some_and(|e| matches!(e.kind, Kind::Array(_)) && !is_empty(e));
        let is_written = |p: &&crate::json::Property| {
            !is_empty(&p.value) || matches!(&p.value.kind, Kind::Array(a) if !a.items.is_empty()) && keeps_all(&p.name) && has_extras(&p.name)
        };
        let is_plain = |p: &&crate::json::Property| p.name != "resourceType" && p.name != "resourceDefinition";
        let mut ordered: Vec<_> = props.iter().filter(is_plain).filter(is_written).collect();
        ordered.sort_by_key(|p| position(&p.name));
        let whole: Vec<bool> = ordered.iter().map(|p| keeps_all(&p.name)).collect();
        for (p, whole) in ordered.into_iter().zip(whole) {
            let child = known.get(position(&p.name) / 2).map_or("Element", |f| f.type_of(&p.name));
            named(self, &p.name);
            match &p.value.kind {
                Kind::Array(a) => {
                    let has_values = p.name.starts_with('_') || has_extras(&p.name) || a.items.iter().any(|i| !matches!(i.kind, Kind::Object(_) | Kind::Null));
                    // Java leaves out the last one if it has no value, unless the list is written whole.
                    let cut = has_values && !p.name.starts_with('_') && !whole && a.items.last().is_some_and(is_empty);
                    self.list(&a.items[..a.items.len() - cut as usize], child, has_values);
                }
                _ => self.value(&p.value, child),
            }
        }
        self.indent -= 1;
        self.line();
        self.put("}");
    }

    /// `has_values` if these are primitives, or their ids and extensions. An empty one is `null` then, and otherwise an object.
    fn list(&mut self, items: &[Node], type_name: &str, has_values: bool) {
        self.put("[");
        self.indent += self.is_gson as usize;
        for (i, item) in items.iter().enumerate() {
            if i > 0 {
                self.put(",");
            }
            if i > 0 || self.is_gson {
                self.line();
            }
            match (is_empty(item), has_values) {
                (true, true) => self.put("null"),
                (true, false) => self.object(item, type_name),
                _ => self.value(item, type_name),
            }
        }
        if self.is_gson {
            self.indent -= 1;
            self.line();
        }
        self.put("]");
    }

    fn value(&mut self, node: &Node, type_name: &str) {
        match &node.kind {
            Kind::Object(_) => self.object(node, type_name),
            Kind::Array(a) => self.list(&a.items, type_name, false),
            Kind::String(s) => self.string(s),
            Kind::Number(n) => self.put(n),
            Kind::Boolean(b) => self.put(if *b { "true" } else { "false" }),
            Kind::Null => self.put("null"),
        }
    }

    fn string(&mut self, s: &str) {
        self.put("\"");
        if self.is_gson {
            let mut text = String::new();
            escape_gson(s, &mut text);
            self.put(&text);
        } else {
            self.put(&escape_json(s));
        }
        self.put("\"");
    }
}

/// As Gson's `JsonWriter` escapes a text that is not for HTML.
fn escape_gson(s: &str, out: &mut String) {
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\t' => out.push_str("\\t"),
            '\u{8}' => out.push_str("\\b"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\u{c}' => out.push_str("\\f"),
            '\u{2028}' | '\u{2029}' | '\0'..='\u{1f}' => out.push_str(&format!("\\u{:04x}", c as u32)),
            _ => out.push(c),
        }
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
    fn makes_objects_of_nulls() {
        let source = r#"{"resourceType":"StructureDefinition","contextInvariant":["a",null],"differential":{"element":[{"alias":["a",null],"mapping":[null]}]}}"#;
        let known = known_content(json::parse(source).unwrap()).to_string();
        assert_eq!(known, source.replace("[null]", "[{}]"));
    }

    #[test]
    fn writes_the_elements_that_only_r4_has_in_their_places() {
        let source = r#"{"resourceType":"StructureDefinition","differential":{"element":[{"patternDosage":{"maxDosePerPeriod":{"denominator":{"value":1},"numerator":{"value":2}},"site":{"text":"t","coding":[{"code":"c"}]},"asNeededBoolean":true,"asNeededFor":[{"text":"n"}],"text":"x","sequence":1}},{"patternSampledData":{"data":"1","period":5,"origin":{"value":0}}}]}}"#;
        let node = json::parse(source).unwrap();
        let written = xml::compose(&node, false);
        let places = |names: &[&str]| names.iter().map(|n| written.find(&format!("<{n}")).unwrap_or_else(|| panic!("{n} in {written}"))).collect::<Vec<_>>();
        assert!(places(&["sequence", "text", "asNeededFor", "asNeededBoolean", "site", "coding", "maxDosePerPeriod", "numerator", "denominator", "origin", "period", "data"]).is_sorted(), "{written}");
        assert_eq!(written.matches("<asNeededFor>").count(), 1, "{written}");
        let known = known_content(node).to_string();
        assert!(!known.contains("sequence") && !known.contains("period") && !known.contains("coding"), "{known}");
    }

    #[test]
    fn writes_what_has_no_value_in_lists() {
        let written = |source: &str, is_r4: bool| {
            let mut c = Composer { out: String::new(), indent: 0, pretty: false, is_r4, is_gson: false };
            c.object(&json::parse(source).unwrap(), "ElementDefinition");
            c.out
        };
        let both = |source: &str| [written(source, false), written(source, true)];
        assert_eq!(both(r#"{"mapping":[null,{"map":"a"},{}]}"#), [r#"{"mapping":[{},{"map":"a"},{}]}"#; 2]);
        let extras = r#""_alias":[null,{"id":"x"}]"#;
        let last = format!(r#"{{"alias":["a",null],{extras}}}"#);
        assert_eq!(both(&last), [format!(r#"{{"alias":["a"],{extras}}}"#), last.clone()]);
        let none = r#"{"alias":[null],"_alias":[{"id":"x"}]}"#;
        assert_eq!(both(none), [r#"{"_alias":[{"id":"x"}]}"#, none]);
        let codes = r#"{"representation":[null],"_representation":[{"id":"x"}]}"#;
        assert_eq!(both(codes), [codes; 2]);
    }

    #[test]
    fn leaves_out_an_empty_narrative() {
        let kept = |div: &str| {
            let source = format!(r#"{{"resourceType":"Basic","text":{{"status":"empty","div":"{div}"}}}}"#);
            known_content(json::parse(&source).unwrap()).get("text").unwrap().get("div").is_some()
        };
        assert!(!kept("<div/>"));
        assert!(!kept("<div xmlns='http://www.w3.org/1999/xhtml' class='a'></div>"));
        assert!(kept("<div> </div>"));
    }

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
