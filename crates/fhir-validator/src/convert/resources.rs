//! What becomes another resource when it is converted: a definition that R4 publishes as `Basic`, and the code system in a value set of DSTU2.

use super::{promote, take_extensions, Release};
use crate::json::Node;
use crate::tree;

fn r5(path: &str) -> String {
    format!("http://hl7.org/fhir/5.0/StructureDefinition/extension-{path}")
}

/// Definitions that R4 does not have are published in it as `Basic`, with their elements in extensions.
pub fn basic(node: &mut Node, release: Release) {
    const TYPES: [&str; 4] = ["ActorDefinition", "Requirements", "SubscriptionTopic", "TestPlan"];
    const TYPE_CODES: &str = "http://hl7.org/fhir/fhir-types";
    if release < Release::R4 || release >= Release::R5 {
        return;
    }
    let codings = node.get("code").map_or(&[][..], |c| c.list("coding"));
    let is = |t: &&str| codings.iter().any(|c| c.str_at("system") == Some(TYPE_CODES) && c.str_at("code") == Some(t));
    let Some(found) = TYPES.into_iter().find(is) else { return };
    tree::set_text(node, "resourceType", found);
    tree::remove(node, "code");
    restore(node, &r5(found));
}

/// Turns extensions for elements into these elements. The start of their URLs says of what they are parts.
fn restore(node: &mut Node, of: &str) {
    const REPEATED: [&str; 14] = [
        "identifier", "contact", "useContext", "jurisdiction", "reference", "baseDefinition", "actor", "statement",
        "conformance", "satisfiedBy", "source", "resourceTrigger", "eventTrigger", "scope",
    ];
    let name_of = |e: &Node| {
        let name = e.str_at("url")?.strip_prefix(of)?.strip_prefix('.')?;
        (!name.contains('.')).then(|| name.to_string())
    };
    let mut names: Vec<String> = node.list("extension").iter().filter_map(name_of).collect();
    names.dedup();
    for name in names {
        let url = format!("{of}.{name}");
        // At the top, this is a list; in a statement, there is one.
        let repeats = REPEATED.contains(&&*name) || (name == "derivedFrom" && !of.ends_with(".statement"));
        let is_group = node.list("extension").iter().any(|e| e.str_at("url") == Some(&url) && !e.list("extension").is_empty());
        if !is_group {
            promote(node, &url, &name, repeats);
            continue;
        }
        let parts = take_extensions(node, &url).into_iter().map(|mut e| {
            tree::remove(&mut e, "url");
            restore(&mut e, &url);
            e
        });
        let parts = parts.collect();
        tree::set(node, &name, tree::array(parts));
    }
}

/// The code system defined inside a DSTU2 value set.
pub fn inline_code_system(value_set: &Node) -> Option<Node> {
    let source = value_set.get("codeSystem")?;
    let mut system = tree::with(&[("resourceType", tree::string("CodeSystem"))]);
    for name in ["id", "status", "experimental", "publisher", "date", "description", "copyright"] {
        tree::copy_element(value_set, &mut system, name);
    }
    let name = value_set.str_at("name").unwrap_or("null");
    tree::set_text(&mut system, "name", &format!("{name} Code System"));
    if let Some(url) = source.str_at("system") {
        tree::set_text(&mut system, "url", url);
    }
    tree::copy_element(source, &mut system, "version");
    tree::copy_element(source, &mut system, "caseSensitive");
    tree::set_text(&mut system, "content", "complete");
    if let Some(url) = value_set.str_at("url") {
        tree::set_text(&mut system, "valueSet", url);
    }
    let mut has_abstract = false;
    let concepts: Vec<Node> =
        source.list("concept").iter().map(|c| old_concept(c, &mut has_abstract)).collect();
    if has_abstract {
        let property = tree::with(&[
            ("code", tree::string("notSelectable")),
            ("uri", tree::string("http://hl7.org/fhir/concept-properties#notSelectable")),
            ("type", tree::string("boolean")),
            (
                "description",
                tree::string("Indicates that the code is abstract - only intended to be used as a selector for other concepts"),
            ),
        ]);
        tree::set(&mut system, "property", tree::array(vec![property]));
    }
    tree::set(&mut system, "concept", tree::array(concepts));
    Some(system)
}

fn old_concept(source: &Node, has_abstract: &mut bool) -> Node {
    let mut concept = tree::object();
    // JAVA-BUG(designations-of-dstu2): the designations are lost. Right would be to convert them.
    for name in ["code", "display", "definition"] {
        tree::copy_element(source, &mut concept, name);
    }
    if source.get("abstract").and_then(Node::as_bool) == Some(true) {
        *has_abstract = true;
        let property = tree::with(&[
            ("code", tree::string("notSelectable")),
            ("valueBoolean", tree::boolean(true)),
        ]);
        tree::set(&mut concept, "property", tree::array(vec![property]));
    }
    if source.get("concept").is_some() {
        let children = source.list("concept").iter().map(|c| old_concept(c, has_abstract));
        let children = children.collect();
        tree::set(&mut concept, "concept", tree::array(children));
    }
    concept
}

/// Attributes are named by codes now, made from the last part of the URI.
pub fn attribute_code(uri: &str, known: &mut Vec<(String, String)>) -> String {
    if let Some((code, _)) = known.iter().find(|(_, u)| u == uri) {
        return code.clone();
    }
    let tail = uri.rsplit('/').next().unwrap_or(uri).replace('-', "");
    let stem = if tail.is_empty() { "code" } else { &tail };
    let taken = |c: &str| known.iter().any(|(k, _)| k == c);
    let mut code = stem.to_string();
    let mut n = 0;
    while taken(&code) {
        n += 1;
        code = format!("{stem}{n}");
    }
    known.push((code.clone(), uri.to_string()));
    code
}
#[cfg(test)]
mod tests {
    use crate::convert::to_current;
    use crate::json::{parse, Node};
    use crate::tree;

    #[test]
    fn definitions_that_r4_keeps_in_extensions() {
        let url = |t: &str, n: &str| format!("http://hl7.org/fhir/5.0/StructureDefinition/extension-{t}.{n}");
        let source = format!(
            r#"{{"resourceType":"NamingSystem","extension":[{{"url":"{}","valueUri":"http://x"}}]}}"#,
            url("NamingSystem", "url")
        );
        assert_eq!(to_current(parse(&source).unwrap(), "4.0.1").unwrap().str_at("url"), Some("http://x"));
        let source = format!(
            r#"{{"resourceType":"Basic","code":{{"coding":[{{"system":"http://hl7.org/fhir/fhir-types","code":"Requirements"}}]}},
            "extension":[{{"url":"{}","valueUri":"http://x"}},{{"url":"{}","extension":[{{"url":"{}","valueId":"a"}}]}}]}}"#,
            url("Requirements", "url"),
            url("Requirements", "statement"),
            url("Requirements", "statement.key")
        );
        let n = to_current(parse(&source).unwrap(), "4.0.1").unwrap();
        assert_eq!((n.str_at("resourceType"), n.str_at("url")), (Some("Requirements"), Some("http://x")));
        assert_eq!(n.list("statement")[0].str_at("key"), Some("a"));
    }

    #[test]
    fn answers_of_types_that_the_model_refuses() {
        let with = |answer: &str| {
            let q = format!(r#"{{"resourceType":"Questionnaire","item":[{{"item":[{{"enableWhen":[{{"question":"1",{answer}}}]}}]}}]}}"#);
            to_current(parse(&q).unwrap(), "3.0.2").map(drop)
        };
        let refused = Err("Not the right type for Questionnaire.item.enableWhen.answer[x]: uri".to_string());
        assert_eq!(with(r#""answerUri":"x""#), refused);
        assert_eq!(with(r#""answerCoding":{"code":"x"}"#), Ok(()));
        // The converter does not look at the answer if it is only asked whether there is one.
        assert_eq!(with(r#""hasAnswer":true,"answerUri":"x""#), Ok(()));
    }

    #[test]
    fn stu3_questionnaire_items() {
        let q = r#"{"resourceType":"Questionnaire","item":[{"linkId":"1","type":"open-choice",
            "options":{"reference":"http://vs"},"initialString":"x","definition":"http://d",
            "enableWhen":[{"question":"2","hasAnswer":true}]}]}"#;
        let q = to_current(parse(q).unwrap(), "3.0.2").unwrap();
        let item = &q.list("item")[0];
        assert_eq!(item.str_at("type"), Some("coding"));
        assert_eq!(item.str_at("answerConstraint"), Some("optionsOrString"));
        assert_eq!(item.str_at("answerValueSet"), Some("http://vs"));
        assert_eq!(item.list("initial")[0].str_at("valueString"), Some("x"));
        assert_eq!(item.list("enableWhen")[0].str_at("operator"), Some("exists"));
        assert_eq!(tree::texts(item, "definition"), ["http://d"]);
    }

    #[test]
    fn conditions_of_may_2016_ask_for_any_answer_with_answered() {
        let q = r#"{"resourceType":"Questionnaire","item":[{"item":[{"enableWhen":[{"question":"a","answered":true}]}]}]}"#;
        let condition = |version| to_current(parse(q).unwrap(), version).unwrap().list("item")[0].list("item")[0].list("enableWhen")[0].clone();
        let new = condition("1.4.0");
        assert_eq!((new.str_at("operator"), new.get("answerBoolean").and_then(Node::as_bool)), (Some("exists"), Some(true)));
        assert!(condition("3.0.2").get("answerBoolean").is_none());
    }

    #[test]
    fn parts_of_a_stu3_measure_lose_their_ids() {
        let m = r#"{"resourceType":"Measure","group":[{"id":"g","identifier":{"value":"x"},
            "population":[{"id":"p","criteria":"c"}]}]}"#;
        let m = to_current(parse(m).unwrap(), "3.0.2").unwrap();
        let group = &m.list("group")[0];
        let population = &group.list("population")[0];
        assert_eq!((group.get("id").is_some(), population.get("id").is_some()), (false, false));
        assert_eq!(population.get("criteria").unwrap().str_at("expression"), Some("c"));
    }

    #[test]
    fn r4_concept_maps() {
        let m = r#"{"resourceType":"ConceptMap","sourceUri":"u","group":[{"source":"s","sourceVersion":"1",
            "element":[{"code":"a","target":[{"code":"b","equivalence":"wider",
              "dependsOn":[{"property":"http://x/some-thing","system":"y","value":"c"}]}]},
              {"code":"c","target":[{"equivalence":"unmatched"}]}],"unmapped":{"mode":"provided"}}]}"#;
        let m = to_current(parse(m).unwrap(), "4.0.1").unwrap();
        assert_eq!(m.str_at("sourceScopeUri"), Some("u"));
        let group = &m.list("group")[0];
        assert_eq!(group.str_at("source"), Some("s|1"));
        let target = &group.list("element")[0].list("target")[0];
        assert_eq!(target.str_at("relationship"), Some("source-is-narrower-than-target"));
        let depends = &target.list("dependsOn")[0];
        assert_eq!(depends.str_at("attribute"), Some("something"));
        assert_eq!(depends.get("valueCoding").unwrap().str_at("code"), Some("c"));
        assert!(group.list("element")[1].get("noMap").is_some());
        assert_eq!(group.get("unmapped").unwrap().str_at("mode"), Some("use-source-code"));
    }

    #[test]
    fn stu3_guides_and_capabilities() {
        let ig = r#"{"resourceType":"ImplementationGuide","fhirVersion":"3.0.1","dependency":[{"type":"reference","uri":"http://x"}],
            "package":[{"name":"a","resource":[{"example":true,"name":"n","sourceUri":"p.html"},{"example":false,"sourceReference":{"reference":"Patient/1"},"exampleFor":{"reference":"http://p"}}]}],
            "page":{"source":"i.html","title":"t","kind":"page","page":[{"source":"l.html","title":"l","kind":"list"}]}}"#;
        let ig = to_current(parse(ig).unwrap(), "3.0.2").unwrap();
        // The server gives it as it is.
        assert_eq!(ig.list("fhirVersion")[0].as_str(), Some("3.0.2"));
        let ig = crate::model::arrange(&ig);
        assert_eq!(ig.list("dependsOn")[0].str_at("uri"), Some("http://x"));
        let definition = ig.get("definition").unwrap();
        assert_eq!(definition.list("grouping")[0].str_at("id"), Some("p1"));
        let [a, b] = definition.list("resource") else { panic!() };
        assert_eq!((a.get("isExample").and_then(Node::as_bool), a.str_at("groupingId")), (Some(true), Some("p1")));
        assert_eq!(a.get("reference").unwrap().str_at("reference"), Some("p.html"));
        assert_eq!((b.get("isExample").is_none(), b.list("profile")[0].as_str()), (true, Some("http://p")));
        let page = definition.get("page").unwrap();
        assert_eq!((page.str_at("name"), page.str_at("generation")), (Some("i.html"), Some("html")));
        assert_eq!(page.list("page")[0].str_at("generation"), Some("generated"));

        let c = r#"{"resourceType":"CapabilityStatement","acceptUnknown":"both","profile":[{"reference":"http://p"}],"rest":[{"resource":[{"profile":{"reference":"http://q"}}]}]}"#;
        let c = to_current(parse(c).unwrap(), "3.0.2").unwrap();
        assert_eq!(c.list("extension").len(), 2);
        assert_eq!(c.list("rest")[0].list("resource")[0].str_at("profile"), Some("http://q"));
    }

    #[test]
    fn licenses_that_java_does_not_know() {
        let license = |l: &str| {
            let ig = format!(r#"{{"resourceType":"ImplementationGuide","license":"{l}"}}"#);
            to_current(parse(&ig).unwrap(), "5.0.0").unwrap().str_at("license").map(str::to_string)
        };
        assert_eq!((license("CC0-1.0").as_deref(), license("MIT").as_deref()), (Some("?"), Some("MIT")));
    }
}
