//! Turns value sets, code systems and parameters back into the version of FHIR that a server speaks: the
//! reverse of what [`convert`](crate::convert) did when they were loaded, as Java's `ValueSet40_N`,
//! `ValueSet50_N` and others have it. What an older version lacks goes into extensions.

use crate::convert::Release;
use crate::json::Node;
use crate::tree::{self, make_extension};

fn url(version: &str, path: &str) -> String {
    format!("http://hl7.org/fhir/{version}/StructureDefinition/extension-{path}")
}

fn each(node: &mut Node, list: &str, mut change: impl FnMut(&mut Node)) {
    if node.get(list).is_some_and(|l| l.as_array().is_some()) {
        tree::list_mut(node, list).iter_mut().for_each(&mut change);
    }
}

/// Moves an element, or each item of a list, into extensions.
fn demote(node: &mut Node, name: &str, kind: &str, url: &str) {
    let Some(value) = tree::remove(node, name) else { return };
    let values = value.as_array().map_or_else(|| vec![value.clone()], <[Node]>::to_vec);
    for v in values {
        tree::add_extension(node, make_extension(url, (kind, v)));
    }
}

/// An extension with one for each element of a component.
fn component(url: &str, mut parts: Node, names: &[(&str, &str)]) -> Node {
    let mut ext = tree::with(&[("url", tree::string(url))]);
    for (name, kind) in names {
        if let Some(v) = tree::remove(&mut parts, name) {
            tree::add_extension(&mut ext, make_extension(name, (kind, v)));
        }
    }
    ext
}

pub fn to_release(mut node: Node, release: Release) -> Node {
    if release != Release::R6 {
        resource(&mut node, release);
    }
    drop_narratives(&mut node);
    node
}

/// Java's clients send this in place of narratives, which servers for terminology do not need.
fn drop_narratives(resource: &mut Node) {
    if let Some(text) = tree::get_mut(resource, "text").filter(|t| t.str_at("div").is_some()) {
        // Java's text: ByteUtils, with its mistake.
        tree::set(text, "div", tree::string("<div>!-- Narrative removed --></div>"));
    }
    each(resource, "contained", drop_narratives);
    each(resource, "parameter", |p| {
        if let Some(r) = tree::get_mut(p, "resource") {
            drop_narratives(r);
        }
    });
}

fn resource(node: &mut Node, release: Release) {
    each(node, "contained", |r| resource(r, release));
    if release < Release::R4 {
        drop_later_elements(node);
    }
    if release < Release::R5 {
        if let Some(kind @ ("ValueSet" | "CodeSystem")) = node.str_at("resourceType") {
            let kind = kind.to_string();
            metadata_last(node, &kind);
        }
        demote_choice(node, "versionAlgorithm", &url("5.0", "CanonicalResource.versionAlgorithm"));
    }
    match node.str_at("resourceType") {
        Some("Parameters") => each(node, "parameter", |p| parameter(p, release)),
        Some("ValueSet") => value_set(node, release),
        Some("CodeSystem") => code_system(node, release),
        _ => {}
    }
}

/// What Java's `ValueSet30_50` and `CodeSystem30_50` lose or have in another form. They make no extensions
/// for the elements that R3 does not have.
fn drop_later_elements(node: &mut Node) {
    const EXTENSIBLE: &str = "http://hl7.org/fhir/1.0/StructureDefinition/extension-ValueSet.extensible";
    fn plain(node: &mut Node) {
        each(node, "designation", |d| drop(tree::remove(d, "additionalUse")));
        for name in ["concept", "contains"] {
            each(node, name, plain);
        }
    }
    match node.str_at("resourceType") {
        Some("ValueSet") => {
            tree::remove_choice(node, "versionAlgorithm");
            let extension = node.list("extension").iter().find(|e| e.str_at("url") == Some(EXTENSIBLE));
            if let Some(value) = extension.and_then(|e| e.get("valueBoolean")).cloned() {
                tree::remove_extensions(node, |u| u == EXTENSIBLE);
                tree::set(node, "extensible", value);
            }
            if let Some(compose) = tree::get_mut(node, "compose") {
                tree::remove(compose, "property");
                for list in ["include", "exclude"] {
                    each(compose, list, |c| {
                        tree::remove(c, "copyright");
                        plain(c);
                    });
                }
            }
            if let Some(expansion) = tree::get_mut(node, "expansion") {
                tree::remove(expansion, "next");
                tree::remove(expansion, "property");
                each(expansion, "contains", |c| {
                    fn drop_properties(c: &mut Node) {
                        tree::remove(c, "property");
                        each(c, "contains", drop_properties);
                    }
                    drop_properties(c);
                    plain(c);
                });
            }
        }
        Some("CodeSystem") => {
            tree::remove(node, "supplements");
            if let Some(first) = node.list("identifier").first().cloned() {
                tree::set(node, "identifier", first);
            }
            each(node, "concept", plain);
        }
        _ => {}
    }
}

/// Metadata that R4 has as extensions. Java turns them into elements and back, which puts them at the end.
fn metadata_last(node: &mut Node, resource_type: &str) {
    const CORE: [&str; 3] = ["approvalDate", "lastReviewDate", "effectivePeriod"];
    const OTHERS: [&str; 7] =
        ["topic", "author", "editor", "reviewer", "endorser", "relatedArtifact", "copyrightLabel"];
    if node.get("extension").is_none() {
        return;
    }
    let core = CORE.map(|n| format!("http://hl7.org/fhir/StructureDefinition/resource-{n}"));
    let others = OTHERS.map(|n| url("5.0", &format!("{resource_type}.{n}")));
    let place = |e: &Node| core.iter().chain(&others).position(|u| e.str_at("url") == Some(u)).map_or(0, |i| i + 1);
    tree::list_mut(node, "extension").sort_by_key(place);
}

fn parameter(node: &mut Node, release: Release) {
    if let Some(r) = tree::get_mut(node, "resource") {
        resource(r, release);
    }
    if release < Release::R4 {
        tree::rename(node, "valueCanonical", "valueUri");
        tree::rename(node, "valueUrl", "valueUri");
    }
    each(node, "part", |p| parameter(p, release));
}

fn demote_choice(node: &mut Node, name: &str, url: &str) {
    let Some(choice) = tree::choice(node, name) else { return };
    let kind = format!("value{}", &choice.property[name.len()..]);
    let value = choice.value.cloned();
    tree::remove_choice(node, name);
    if let Some(v) = value {
        tree::add_extension(node, make_extension(url, (&kind, v)));
    }
}

fn value_set(node: &mut Node, release: Release) {
    if let Some(compose) = tree::get_mut(node, "compose") {
        if release < Release::R5 {
            demote(compose, "property", "valueString", &url("5.0", "ValueSet.compose.property"));
        }
        for list in ["include", "exclude"] {
            each(compose, list, |c| concept_set(c, release));
        }
    }
    if release == Release::R5 {
        scope(node);
        return;
    }
    if let Some(expansion) = tree::get_mut(node, "expansion") {
        demote(expansion, "next", "valueUri", &url("5.0", "ValueSet.expansion.next"));
        for p in take_list(expansion, "property") {
            let names = [("code", "valueCode"), ("uri", "valueUri")];
            let ext = component(&url("5.0", "ValueSet.expansion.property"), p, &names);
            tree::add_extension(expansion, ext);
        }
        each(expansion, "contains", contains);
    }
}

fn take_list(node: &mut Node, name: &str) -> Vec<Node> {
    tree::remove(node, name).and_then(|l| l.as_array().map(<[Node]>::to_vec)).unwrap_or_default()
}

/// R5 has an element for the scope, which R6 replaced with an extension.
fn scope(node: &mut Node) {
    const SCOPE: &str = "http://hl7.org/fhir/StructureDefinition/valueset-scope";
    let Some(ext) = node.list("extension").iter().find(|e| e.str_at("url") == Some(SCOPE)).cloned() else { return };
    let mut scope = tree::object();
    for name in ["inclusionCriteria", "exclusionCriteria"] {
        let part = ext.list("extension").iter().find(|e| e.str_at("url") == Some(name));
        if let Some(text) = part.and_then(|p| tree::choice(p, "value")?.text().map(str::to_string)) {
            tree::set_text(&mut scope, name, &text);
        }
    }
    tree::list_mut(node, "extension").retain(|e| e.str_at("url") != Some(SCOPE));
    tree::set(node, "scope", scope);
}

fn concept_set(node: &mut Node, release: Release) {
    if release < Release::R5 {
        demote(node, "copyright", "valueString", &url("5.0", "ValueSet.compose.include.copyright"));
        each(node, "concept", |c| designations(c, "ValueSet"));
    }
    each(node, "filter", |f| {
        if release < Release::R5 {
            operator(f, release);
        }
        for nested in take_list(f, "filter") {
            tree::add_extension(f, nested_filter(nested, &url("6.0", "ValueSet.compose.include.filter.filter")));
        }
    });
}

fn designations(node: &mut Node, resource: &str) {
    let path = match resource {
        "ValueSet" => "ValueSet.compose.include.concept.designation.additionalUse",
        _ => "CodeSystem.concept.designation.additionalUse",
    };
    each(node, "designation", |d| demote(d, "additionalUse", "valueCoding", &url("5.0", path)));
}

/// The version that added an operator, if R4 does not have it.
fn operator_version(op: &str) -> Option<&'static str> {
    match op {
        "child-of" | "descendent-leaf" => Some("5.0"),
        "property-value-of" => Some("6.0"),
        _ => None,
    }
}

fn operator(filter: &mut Node, release: Release) {
    let op = filter.str_at("op").map(str::to_string);
    let Some((op, version)) = op.and_then(|o| Some((o.clone(), operator_version(&o)?))) else { return };
    if release < Release::R4 {
        // Java's `ValueSet30_50` gives it an operator without a code, and writes that as `null`.
        return tree::set(filter, "op", tree::null());
    }
    tree::remove(filter, "op");
    let ext = make_extension(&url(version, "ValueSet.compose.include.filter.op"), ("valueCode", tree::string(&op)));
    tree::add_extension(tree::child_mut(filter, "_op"), ext);
}

fn nested_filter(mut filter: Node, url: &str) -> Node {
    let nested = take_list(&mut filter, "filter");
    let names = [("property", "valueCode"), ("op", "valueCode"), ("value", "valueString")];
    let mut ext = component(url, filter, &names);
    for n in nested {
        tree::add_extension(&mut ext, nested_filter(n, "filter"));
    }
    ext
}

fn contains(node: &mut Node) {
    designations(node, "ValueSet");
    for mut p in take_list(node, "property") {
        let subs = take_list(&mut p, "subProperty");
        let mut ext = property(&url("5.0", "ValueSet.expansion.contains.property"), p);
        for s in subs {
            tree::add_extension(&mut ext, property("subProperty", s));
        }
        tree::add_extension(node, ext);
    }
    each(node, "contains", contains);
}

fn property(url: &str, p: Node) -> Node {
    let value = tree::choice(&p, "value").and_then(|c| Some((c.property.to_string(), c.value?.clone())));
    let mut ext = component(url, p, &[("code", "valueCode")]);
    if let Some((kind, v)) = value {
        tree::add_extension(&mut ext, make_extension("value", (&kind, v)));
    }
    ext
}

fn code_system(node: &mut Node, release: Release) {
    if release >= Release::R5 {
        return;
    }
    each(node, "filter", |f| {
        let operators = take_list(f, "operator");
        let mut kept = Vec::new();
        for op in operators {
            match op.as_str().and_then(operator_version) {
                // As in a value set.
                Some(_) if release < Release::R4 => kept.push(tree::null()),
                Some(v) => {
                    let ext = make_extension(&url(v, "CodeSystem.filter.operator"), ("valueCode", op));
                    tree::add_extension(f, ext);
                }
                None => kept.push(op),
            }
        }
        if !kept.is_empty() {
            tree::set(f, "operator", tree::array(kept));
        }
    });
    each(node, "concept", concept);
}

fn concept(node: &mut Node) {
    designations(node, "CodeSystem");
    each(node, "concept", concept);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::convert::to_current;
    use crate::json::parse;

    #[test]
    fn reverses_the_conversion() {
        let source = r#"{"resourceType":"Parameters","parameter":[{"name":"valueSet","resource":
            {"resourceType":"ValueSet","url":"u","compose":{"include":[{"system":"s",
              "concept":[{"code":"c","designation":[{"value":"v","extension":[{"url":
                "http://hl7.org/fhir/5.0/StructureDefinition/extension-ValueSet.compose.include.concept.designation.additionalUse",
                "valueCoding":{"code":"x"}}]}]}],
              "filter":[{"property":"p","value":"v","_op":{"extension":[{"url":
                "http://hl7.org/fhir/5.0/StructureDefinition/extension-ValueSet.compose.include.filter.op",
                "valueCode":"child-of"}]}}]}],
              "extension":[{"url":"http://hl7.org/fhir/5.0/StructureDefinition/extension-ValueSet.compose.property","valueString":"q"}]},
             "expansion":{"contains":[{"code":"c","extension":[{"url":
                "http://hl7.org/fhir/5.0/StructureDefinition/extension-ValueSet.expansion.contains.property",
                "extension":[{"url":"code","valueCode":"k"},{"url":"value","valueBoolean":true}]}]}]}}}]}"#;
        let old = parse(source).unwrap();
        let set = old.list("parameter")[0].get("resource").unwrap().clone();
        let new = to_current(set.clone(), "4.0.1").unwrap();
        let include = &new.get("compose").unwrap().list("include")[0];
        assert_eq!(include.list("filter")[0].str_at("op"), Some("child-of"));
        let mut wrapped = old.clone();
        tree::set(&mut tree::list_mut(&mut wrapped, "parameter")[0], "resource", new);
        let back = to_release(wrapped, Release::R4);
        let back = back.list("parameter")[0].get("resource").unwrap().clone();
        let text = |n: &Node| crate::compose::compose_dense(n, "ValueSet");
        assert_eq!(text(&back), text(&set));
    }

    #[test]
    fn stu3_gets_null_for_an_operator_that_it_lacks() {
        let sent = |text: &str| to_release(parse(text).unwrap(), Release::R3);
        let set = sent(r#"{"resourceType":"ValueSet","compose":{"include":[{"filter":[{"property":"p","op":"child-of","value":"v"}]}]}}"#);
        let filter = &set.get("compose").unwrap().list("include")[0].list("filter")[0];
        assert!(matches!(filter.get("op").unwrap().kind, crate::json::Kind::Null) && filter.get("_op").is_none());
        let system = sent(r#"{"resourceType":"CodeSystem","filter":[{"code":"p","operator":["=","child-of"],"value":"v"}]}"#);
        let operators = system.list("filter")[0].list("operator");
        assert!(operators.len() == 2 && matches!(operators[1].kind, crate::json::Kind::Null));
    }

    #[test]
    fn sends_no_narratives() {
        let set = r#"{"resourceType":"ValueSet","text":{"status":"generated","div":"<div>long</div>"}}"#;
        let sent = to_release(parse(&format!(r#"{{"parameter":[{{"resource":{set}}}]}}"#)).unwrap(), Release::R5);
        let text = sent.list("parameter")[0].get("resource").unwrap().get("text").unwrap();
        assert_eq!((text.str_at("status"), text.str_at("div")), (Some("generated"), Some("<div>!-- Narrative removed --></div>")));
    }

    #[test]
    fn leaves_out_what_r3_does_not_have() {
        let old = |source: &str| {
            let back = to_release(parse(source).unwrap(), Release::R3);
            crate::compose::compose_dense(&back, back.str_at("resourceType").unwrap())
        };
        let set = r#"{"resourceType":"ValueSet","extension":[{"url":"http://hl7.org/fhir/1.0/StructureDefinition/extension-ValueSet.extensible",
            "valueBoolean":true}],"compose":{"include":[{"system":"s","copyright":"c"}],"property":["q"]}}"#;
        let set = old(set);
        assert!(set.contains(r#""extensible":true"#) && !set.contains("extension\"") && !set.contains("copyright"), "{set}");
        let system = old(r#"{"resourceType":"CodeSystem","identifier":[{"value":"1"},{"value":"2"}],"supplements":"u"}"#);
        assert_eq!(system, r#"{"resourceType":"CodeSystem","identifier":{"value":"1"}}"#);
    }
}
