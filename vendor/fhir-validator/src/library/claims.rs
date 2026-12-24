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
                if let Ok(node) = json::parse_lenient(line, 0) {
                    claims.add_json(&node);
                }
            }
        }
        Format::Xml => {
            if let Ok(Ok(doc)) = xml::parse(content) {
                claims.add_xml(&doc, doc.root());
            }
        }
        _ => {}
    }
    claims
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
