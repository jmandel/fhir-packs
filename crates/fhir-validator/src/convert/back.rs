//! Converts a `StructureDefinition` from the R6 shape to that of R4, as Java's `StructureDefinition40_N` does when it
//! writes one. What R4 does not have becomes extensions.

use super::{back_types, each, take_extensions};
use crate::json::Node;
use crate::tree::{self, make_extension, string};

pub(super) const XPATH: &str = "http://hl7.org/fhir/4.0/StructureDefinition/extension-ElementDefinition.constraint.xpath";
const ADDITIONAL: &str = "http://hl7.org/fhir/tools/StructureDefinition/additional-binding";
const R5: &str = "http://hl7.org/fhir/5.0/StructureDefinition/extension-";
/// Who does not know the extension for an absent code must not use the resource.
const OMITTED: &str = "https://hl7.org/fhir/implicit-rules/omitted-mandatory-interversion-code";

/// Converts a structure to the shape of R4.
pub fn to_r4(node: &mut Node) {
    back_types::convert(node, "StructureDefinition");
    to_extension(node, "copyrightLabel", &format!("{R5}StructureDefinition.copyrightLabel"));
    if let Some(value) = tree::choice(node, "versionAlgorithm") {
        let property = format!("value{}", &value.property["versionAlgorithm".len()..]);
        let ext = extension(&format!("{R5}CanonicalResource.versionAlgorithm"), &property, value.value.cloned(), value.extra.cloned());
        tree::remove_choice(node, "versionAlgorithm");
        tree::add_extension(node, ext);
    }
    let mut omitted = false;
    for view in ["snapshot", "differential"] {
        if let Some(view) = tree::get_mut(node, view) {
            each(view, "element", |e| omitted |= element(e));
        }
    }
    if omitted {
        tree::set_text(node, "implicitRules", OMITTED);
    }
}

/// Returns whether a mandatory code had to be left out.
fn element(node: &mut Node) -> bool {
    let mut omitted = false;
    if let Some(slicing) = tree::get_mut(node, "slicing") {
        each(slicing, "discriminator", |d| {
            if d.str_at("type") == Some("position") {
                tree::remove(d, "type");
                let ext = make_extension(&format!("{R5}ElementDefinition.slicing.discriminator.type"), ("valueCode", string("position")));
                tree::add_extension(tree::child_mut(d, "_type"), ext);
                omitted = true;
            }
        });
    }
    each(node, "constraint", |c| {
        if let Some(value) = take_extensions(c, XPATH).first().and_then(|e| tree::choice(e, "value")) {
            put(c, "xpath", value.value.cloned(), value.extra.cloned());
            // It is the last but one.
            for name in ["source", "_source"] {
                if let Some(v) = tree::remove(c, name) {
                    tree::set(c, name, v);
                }
            }
        }
        to_extension(c, "suppress", &format!("{R5}ElementDefinition.constraint.suppress"));
    });
    if let Some(binding) = tree::get_mut(node, "binding") {
        if let Some(additional) = tree::remove(binding, "additional") {
            additional.as_array().unwrap_or_default().iter().for_each(|a| tree::add_extension(binding, additional_binding(a)));
        }
    }
    to_extension(node, "mustHaveValue", &format!("{R5}ElementDefinition.mustHaveValue"));
    for item in tree::primitives(node, "valueAlternatives") {
        let ext = extension(&format!("{R5}ElementDefinition.valueAlternatives"), "valueCanonical", item.value, item.extra);
        tree::add_extension(node, ext);
    }
    tree::remove_element(node, "valueAlternatives");
    omitted
}

fn additional_binding(additional: &Node) -> Node {
    let mut ext = tree::object();
    if let Some(id) = additional.get("id") {
        tree::set(&mut ext, "id", id.clone());
    }
    let parts = [
        ("key", "valueId"), ("purpose", "valueCode"), ("valueSet", "valueCanonical"), ("documentation", "valueMarkdown"),
        ("shortDoco", "valueString"), ("usage", "valueUsageContext"), ("any", "valueBoolean"),
    ];
    let mut inner = additional.list("extension").to_vec();
    for (name, property) in parts {
        if name == "usage" {
            inner.extend(additional.list(name).iter().map(|u| make_extension(name, (property, u.clone()))));
        } else if tree::has(additional, name) {
            inner.push(extension(name, property, additional.get(name).cloned(), tree::extra(additional, name).cloned()));
        }
    }
    if !inner.is_empty() {
        tree::set(&mut ext, "extension", tree::array(inner));
    }
    tree::set(&mut ext, "url", string(ADDITIONAL));
    ext
}

pub(super) fn put(node: &mut Node, name: &str, value: Option<Node>, extra: Option<Node>) {
    if let Some(v) = value {
        tree::set(node, name, v);
    }
    if let Some(e) = extra {
        tree::set(node, &format!("_{name}"), e);
    }
}

pub(super) fn extension(url: &str, property: &str, value: Option<Node>, extra: Option<Node>) -> Node {
    let mut ext = tree::object();
    tree::set(&mut ext, "url", string(url));
    put(&mut ext, property, value, extra);
    ext
}

/// Makes an extension of an element with one primitive value.
fn to_extension(node: &mut Node, name: &str, url: &str) {
    move_to(node, name, if name == "copyrightLabel" { "String" } else { "Boolean" }, url);
}

/// Makes an extension of an element with one value.
pub(super) fn move_to(node: &mut Node, name: &str, kind: &str, url: &str) {
    if !tree::has(node, name) {
        return;
    }
    let ext = extension(url, &format!("value{kind}"), node.get(name).cloned(), tree::extra(node, name).cloned());
    tree::remove_element(node, name);
    tree::add_extension(node, ext);
}

#[cfg(test)]
mod tests {
    #[test]
    fn what_was_converted_comes_back() {
        let old = r#"{"resourceType":"StructureDefinition","url":"http://x.org/s","differential":{"element":[{"extension":[{"url":"http://hl7.org/fhir/5.0/StructureDefinition/extension-ElementDefinition.mustHaveValue","valueBoolean":true}],"path":"Patient","constraint":[{"key":"a-1","severity":"error","human":"x","expression":"true","xpath":"true()","source":"http://x.org/s"}],"binding":{"extension":[{"extension":[{"url":"purpose","valueCode":"maximum"},{"url":"valueSet","valueCanonical":"http://x.org/v"}],"url":"http://hl7.org/fhir/tools/StructureDefinition/additional-binding"}],"strength":"required"}}]}}"#;
        let mut node = crate::convert::to_current(crate::json::parse(old).unwrap(), "4.0.1").unwrap();
        assert!(!node.to_string().contains("\"xpath\""));
        super::to_r4(&mut node);
        assert!(crate::tree::same(&node, &crate::json::parse(old).unwrap()), "{node}");
    }
}
