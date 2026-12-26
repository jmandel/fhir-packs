//! What content says it is: the profiles that its resources claim, and the extensions that it uses. This looks at
//! the text alone, because the definitions to read it with are chosen by the answer.

use crate::element::Format;
use crate::json::{self, Kind, Node};
use crate::xml;
use std::collections::BTreeSet;

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Claims {
    /// Canonical URLs in `meta.profile`, perhaps with a version.
    pub profiles: BTreeSet<String>,
    /// Absolute URLs of extensions. Others name a part of a complex extension.
    pub extensions: BTreeSet<String>,
}

const EXTENSIONS: [&str; 2] = ["extension", "modifierExtension"];

fn is_absolute(url: &str) -> bool {
    ["http://", "https://", "urn:"].iter().any(|p| url.starts_with(p))
}

/// What content claims. Nothing, if it cannot be read: that is for the validation to say.
pub fn of(content: &[u8], format: Format) -> Claims {
    let mut claims = Claims::default();
    match format {
        Format::Json => {
            if let Ok(node) = json::parse_lenient(&crate::utf8::decode(content), 0) {
                claims.add_json(&node);
            }
        }
        Format::NdJson => {
            for line in crate::utf8::decode(content).lines() {
                crate::budget::look();
                if let Ok(node) = json::parse_lenient(line, 0) {
                    claims.add_json(&node);
                }
            }
        }
        Format::Xml => {
            if let Ok(doc) = xml::parse(content) {
                claims.add_xml(&doc, doc.root());
            }
        }
        _ => {}
    }
    claims
}

/// What a StructureDefinition needs for its snapshot: the profile that it is based on, those that its elements have for
/// their types, and those whose obligations it inherits.
pub fn of_definition(content: &[u8], format: Format) -> Vec<String> {
    let mut found = Vec::new();
    match format {
        Format::Xml => {
            if let Ok(doc) = xml::parse(content) {
                for path in DEFINITION {
                    values_of_xml(&doc, doc.root(), path, &mut found);
                }
            }
        }
        _ => {
            if let Ok(node) = json::parse_lenient(&crate::utf8::decode(content), 0) {
                for path in DEFINITION {
                    values_of_json(&node, path, &mut found);
                }
            }
        }
    }
    found.retain(|u| is_absolute(u));
    found
}

/// Where a StructureDefinition names others. Of extensions, only this one matters.
const DEFINITION: [&[&str]; 4] =
    [&["baseDefinition"], &["differential", "element", "type", "profile"], &["extension", "valueCanonical"], &["extension", "valueUri"]];

fn inherits_obligations(url: Option<&str>) -> bool {
    url.is_some_and(|u| u.ends_with("/inherit-obligations"))
}

fn values_of_json(node: &Node, path: &[&str], found: &mut Vec<String>) {
    let Some((name, rest)) = path.split_first() else {
        found.extend(node.as_str().map(|v| v.trim().to_string()));
        return;
    };
    let Some(child) = node.get(name) else { return };
    let items = child.as_array().map_or(std::slice::from_ref(child), |a| a);
    let some = items.iter().filter(|i| *name != "extension" || inherits_obligations(i.str_at("url")));
    some.for_each(|i| values_of_json(i, rest, found));
}

fn values_of_xml(doc: &xml::Document, id: xml::Id, path: &[&str], found: &mut Vec<String>) {
    let Some((name, rest)) = path.split_first() else { return };
    for (child, e) in doc.child_elements(id).filter(|(_, e)| e.local() == *name) {
        if *name == "extension" && !inherits_obligations(e.attr("url")) {
            continue;
        }
        if rest.is_empty() {
            found.extend(e.attr("value").map(|v| v.trim().to_string()));
        }
        values_of_xml(doc, child, rest, found);
    }
}

impl Claims {
    fn add_profile(&mut self, url: &str) {
        let url = url.trim();
        if is_absolute(url) {
            self.profiles.insert(url.into());
        }
    }

    fn add_extension(&mut self, url: &str) {
        if is_absolute(url) {
            self.extensions.insert(url.into());
        }
    }

    fn add_json(&mut self, node: &Node) {
        match &node.kind {
            Kind::Object(o) => {
                if node.get("resourceType").is_some() {
                    let profiles = node.get("meta").map_or(&[][..], |m| m.list("profile"));
                    profiles.iter().filter_map(|p| p.as_str()).for_each(|p| self.add_profile(p));
                }
                for p in &o.props {
                    if EXTENSIONS.contains(&p.name.as_str()) {
                        let items = p.value.as_array().into_iter().flatten();
                        items.filter_map(|e| e.str_at("url")).for_each(|u| self.add_extension(u));
                    }
                    self.add_json(&p.value);
                }
            }
            Kind::Array(a) => a.items.iter().for_each(|i| self.add_json(i)),
            _ => {}
        }
    }

    fn add_xml(&mut self, doc: &xml::Document, id: xml::Id) {
        for (child, e) in doc.child_elements(id) {
            if EXTENSIONS.contains(&e.local()) {
                e.attr("url").into_iter().for_each(|u| self.add_extension(u));
            }
            // Only resources have `meta`, but for a data type that contains one, whose profiles do no harm.
            if e.local() == "meta" {
                let all = doc.child_elements(child).filter(|(_, p)| p.local() == "profile");
                all.filter_map(|(_, p)| p.attr("value")).for_each(|v| self.add_profile(v));
            }
            self.add_xml(doc, child);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_what_a_definition_builds_on() {
        let json = r#"{"resourceType":"StructureDefinition","extension":[{"url":"http://x/inherit-obligations","valueCanonical":"http://a/o"},
            {"url":"http://x/imposeProfile","valueCanonical":"http://a/no"}],"baseDefinition":"http://a/base","differential":{"element":[{"path":"Basic"},
            {"path":"Basic.code","type":[{"code":"CodeableConcept","profile":["http://a/t|1.0","relative"]}]}]}}"#;
        let expected = ["http://a/base", "http://a/t|1.0", "http://a/o"];
        assert_eq!(of_definition(json.as_bytes(), Format::Json), expected);
        let xml = r#"<StructureDefinition xmlns="http://hl7.org/fhir"><extension url="http://x/inherit-obligations"><valueCanonical value="http://a/o"/></extension>
            <extension url="http://x/imposeProfile"><valueCanonical value="http://a/no"/></extension><baseDefinition value="http://a/base"/><differential>
            <element><path value="Basic.code"/><type><code value="CodeableConcept"/><profile value="http://a/t|1.0"/></type></element></differential></StructureDefinition>"#;
        assert_eq!(of_definition(xml.as_bytes(), Format::Xml), expected);
    }

    #[test]
    fn finds_claims_at_any_depth() {
        let json = r#"{"resourceType":"Bundle","meta":{"profile":["http://a/b|1.0"]},"entry":[{"resource":{"resourceType":"Patient",
            "contained":[{"resourceType":"Basic","meta":{"profile":["http://a/c", "relative"]}}],
            "_birthDate":{"extension":[{"url":"http://e/1","extension":[{"url":"part"},{"url":"http://e/2"}]}]},
            "modifierExtension":[{"url":"http://e/3"}]}}]}"#;
        let set = |all: &[&str]| all.iter().map(|s| s.to_string()).collect::<BTreeSet<_>>();
        let expected = Claims { profiles: set(&["http://a/b|1.0", "http://a/c"]), extensions: set(&["http://e/1", "http://e/2", "http://e/3"]) };
        assert_eq!(of(json.as_bytes(), Format::Json), expected);
        let xml = r#"<Bundle xmlns="http://hl7.org/fhir"><meta><profile value="http://a/b|1.0"/></meta><entry><resource><Patient>
            <contained><Basic><meta><profile value="http://a/c"/></meta></Basic></contained>
            <modifierExtension url="http://e/3"/><birthDate><extension url="http://e/1"><extension url="part"/><extension url="http://e/2"/></extension></birthDate>
            </Patient></resource></entry></Bundle>"#;
        assert_eq!(of(xml.as_bytes(), Format::Xml), expected);
        assert_eq!(of(b"{", Format::Json), Claims::default());
    }
}
