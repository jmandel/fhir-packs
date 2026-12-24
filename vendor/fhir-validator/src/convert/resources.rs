//! Definitions other than structures.

use super::elements::value_set_for;
use super::{each, promote, promote_choice, set_primitive, take_extensions, Release};
use crate::json::Node;
use crate::tree::{self, Primitive};

fn r5(path: &str) -> String {
    format!("http://hl7.org/fhir/5.0/StructureDefinition/extension-{path}")
}

fn r6(path: &str) -> String {
    format!("http://hl7.org/fhir/6.0/StructureDefinition/extension-{path}")
}

/// Metadata that DSTU2 and its successor name differently.
fn old_metadata(node: &mut Node, release: Release) {
    if release < Release::R3 {
        tree::rename(node, "requirements", "purpose");
        // These were CodeableConcepts, and do not affect validation.
        tree::remove(node, "useContext");
    }
    if let Some(identifier) = node.get("identifier").filter(|i| i.as_object().is_some()) {
        let identifiers = tree::array(vec![identifier.clone()]);
        tree::set(node, "identifier", identifiers);
    }
}

pub fn naming_system(node: &mut Node, release: Release) {
    if release < Release::R4 || release >= Release::R5 {
        return;
    }
    for name in ["url", "version", "title"] {
        promote(node, &r5(&format!("NamingSystem.{name}")), name, false);
    }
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

pub fn value_set(node: &mut Node, release: Release) {
    old_metadata(node, release);
    if release < Release::R4 {
        if let Some(extensible) = tree::remove(node, "extensible") {
            let url = "http://hl7.org/fhir/1.0/StructureDefinition/extension-ValueSet.extensible";
            tree::add_extension(node, tree::make_extension(url, ("valueBoolean", extensible)));
        }
    }
    if release < Release::R3 {
        old_compose(node);
    }
    if release == Release::R5 {
        // What it says becomes an extension, and what else is in it is dropped.
        let scope = tree::remove(node, "scope");
        let says = |name: &str| scope.as_ref().and_then(|s| s.str_at(name)).filter(|t| !t.is_empty());
        let parts: Vec<Node> = ["inclusionCriteria", "exclusionCriteria"].iter()
            .filter_map(|n| Some(tree::make_extension(n, ("valueString", tree::string(says(n)?)))))
            .collect();
        if !parts.is_empty() {
            let url = ("url", tree::string("http://hl7.org/fhir/StructureDefinition/valueset-scope"));
            tree::add_extension(node, tree::with(&[url, ("extension", tree::array(parts))]));
        }
    }
    if let Some(compose) = tree::get_mut(node, "compose") {
        promote(compose, &r5("ValueSet.compose.property"), "property", true);
        for list in ["include", "exclude"] {
            each(compose, list, |c| concept_set(c, release));
        }
    }
    if let Some(expansion) = tree::get_mut(node, "expansion") {
        promote(expansion, &r5("ValueSet.expansion.next"), "next", false);
        for ext in take_extensions(expansion, &r5("ValueSet.expansion.property")) {
            let property = from_extension(ext, &["code", "uri"], &[]);
            tree::list_mut(expansion, "property").push(property);
        }
        each(expansion, "contains", expansion_contains);
    }
    if release == Release::R5 {
        if let Some(scope) = tree::remove(node, "scope") {
            let criteria = ["inclusionCriteria", "exclusionCriteria"].map(|n| (n, scope.str_at(n)));
            let mut ext = tree::object();
            let url = "http://hl7.org/fhir/StructureDefinition/valueset-scope";
            tree::set_text(&mut ext, "url", url);
            for (name, text) in criteria {
                if let Some(t) = text {
                    let value = ("valueString", tree::string(t));
                    tree::add_extension(&mut ext, tree::make_extension(name, value));
                }
            }
            tree::add_extension(node, ext);
        }
    }
}

/// `import` and an inline `codeSystem` became includes. The code system itself is extracted by
/// `inline_code_system`.
fn old_compose(node: &mut Node) {
    let system = node.get("codeSystem").and_then(|c| c.str_at("system")).map(str::to_string);
    tree::remove(node, "codeSystem");
    let locked = tree::remove(node, "lockedDate");
    if let Some(compose) = tree::get_mut(node, "compose") {
        let imports = tree::primitives(compose, "import");
        tree::remove_element(compose, "import");
        let imports = imports.into_iter().map(|i| {
            let mut include = tree::object();
            tree::set_primitives(&mut include, "valueSet", vec![i]);
            include
        });
        let imports: Vec<Node> = imports.collect();
        if !imports.is_empty() {
            tree::list_mut(compose, "include").splice(0..0, imports);
        }
        if let Some(date) = locked {
            tree::set(compose, "lockedDate", date);
        }
    }
    if let Some(system) = system {
        let include = tree::with(&[("system", tree::string(&system))]);
        tree::list_mut(tree::child_mut(node, "compose"), "include").push(include);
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
    // Java loses the designations.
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

/// A component from an extension with nested extensions named after its elements.
fn from_extension(mut ext: Node, single: &[&str], repeating: &[&str]) -> Node {
    tree::remove(&mut ext, "url");
    single.iter().for_each(|n| promote(&mut ext, n, n, false));
    repeating.iter().for_each(|n| promote(&mut ext, n, n, true));
    ext
}

fn designations(node: &mut Node, path: &str) {
    each(node, "designation", |d| promote(d, &r5(path), "additionalUse", true));
}

fn concept_set(node: &mut Node, release: Release) {
    promote(node, &r5("ValueSet.compose.include.copyright"), "copyright", false);
    let path = "ValueSet.compose.include.concept.designation.additionalUse";
    each(node, "concept", |c| designations(c, path));
    each(node, "filter", |f| {
        if release < Release::R5 {
            filter_operator(f);
        }
        nested_filters(f, &r6("ValueSet.compose.include.filter.filter"));
    });
}

/// Operators that R4 lacks are held in extensions on the operator.
fn filter_operator(filter: &mut Node) {
    let path = "ValueSet.compose.include.filter.op";
    let Some(extra) = tree::get_mut(filter, "_op") else { return };
    let mut found = take_extensions(extra, &r5(path));
    found.extend(take_extensions(extra, &r6(path)));
    if let Some(code) = found.first().and_then(|e| tree::choice(e, "value")?.text()) {
        tree::set_text(filter, "op", code);
    }
}

fn nested_filters(filter: &mut Node, url: &str) {
    for ext in take_extensions(filter, url) {
        let mut nested = from_extension(ext, &["property", "op", "value"], &[]);
        nested_filters(&mut nested, "filter");
        tree::list_mut(filter, "filter").push(nested);
    }
}

fn expansion_contains(node: &mut Node) {
    designations(node, "ValueSet.compose.include.concept.designation.additionalUse");
    for ext in take_extensions(node, &r5("ValueSet.expansion.contains.property")) {
        let mut property = from_extension(ext, &["code"], &[]);
        promote_choice(&mut property, "value", "value");
        promote_choice(&mut property, "value[x]", "value");
        for sub in take_extensions(&mut property, "subProperty") {
            let mut sub = from_extension(sub, &["code"], &[]);
            promote_choice(&mut sub, "value", "value");
            tree::list_mut(&mut property, "subProperty").push(sub);
        }
        tree::list_mut(node, "property").push(property);
    }
    each(node, "contains", expansion_contains);
}

pub fn code_system(node: &mut Node, release: Release) {
    old_metadata(node, release);
    if release == Release::R2B && node.str_at("content") == Some("examplar") {
        tree::set_text(node, "content", "example");
    }
    each(node, "filter", |f| {
        if tree::primitives(f, "operator").is_empty() {
            return;
        }
        let path = "CodeSystem.filter.operator";
        promote(f, &r5(path), "operator", true);
        promote(f, &r6(path), "operator", true);
    });
    each(node, "concept", code_system_concept);
}

fn code_system_concept(node: &mut Node) {
    designations(node, "CodeSystem.concept.designation.additionalUse");
    each(node, "concept", code_system_concept);
}

pub fn concept_map(node: &mut Node, release: Release) {
    if release == Release::R5 {
        promote(node, &r6("ConceptMap.allowedRelationship"), "allowedRelationship", true);
        each(node, "group", |g| {
            let url = r6("ConceptMap.group.element.comment");
            each(g, "element", |e| promote(e, &url, "comment", false));
        });
        return;
    }
    if release == Release::R4B && node.get("identifier").is_some_and(|i| i.as_array().is_none()) {
        // R4B has a single one, but Java's parser for it wants a list, and otherwise reads nothing.
        tree::remove(node, "identifier");
    }
    old_metadata(node, release);
    for (from, to) in [("source", "sourceScope"), ("target", "targetScope")] {
        let Some(value) = tree::choice(node, from) else { continue };
        // Before R4 the choice was between a uri and a Reference.
        let reference = value.value.and_then(|v| v.str_at("reference")).map(tree::string);
        let (suffix, item) = match reference {
            Some(r) => ("Canonical".to_string(), Primitive { value: Some(r), extra: None }),
            None => {
                let suffix = value.property[from.len()..].to_string();
                let item = Primitive { value: value.value.cloned(), extra: value.extra.cloned() };
                (suffix, item)
            }
        };
        tree::remove_choice(node, from);
        set_primitive(node, &format!("{to}{suffix}"), item);
    }
    let mut attributes: Vec<(String, String)> = Vec::new();
    each(node, "group", |g| concept_map_group(g, release, &mut attributes));
    if !attributes.is_empty() {
        let list = attributes.iter().map(|(code, uri)| {
            tree::with(&[("code", tree::string(code)), ("uri", tree::string(uri))])
        });
        let list = list.collect();
        tree::set(node, "additionalAttribute", tree::array(list));
    }
}

fn concept_map_group(node: &mut Node, release: Release, attributes: &mut Vec<(String, String)>) {
    for (name, version) in [("source", "sourceVersion"), ("target", "targetVersion")] {
        let version_text = node.str_at(version).map(str::to_string);
        if let (Some(url), Some(v)) = (node.str_at(name), &version_text) {
            let canonical = format!("{url}|{v}");
            tree::set_text(node, name, &canonical);
        }
        tree::remove_element(node, version);
    }
    each(node, "element", |e| {
        let targets = tree::remove(e, "target");
        let targets = targets.as_ref().and_then(Node::as_array).unwrap_or(&[]);
        let mut kept = Vec::new();
        for target in targets {
            if target.str_at("equivalence") == Some("unmatched") {
                tree::set(e, "noMap", tree::boolean(true));
                if release < Release::R4 {
                    continue;
                }
                if let Some(comment) = target.get("comment") {
                    let url = "http://hl7.org/fhir/4.0/StructureDefinition/extension-ConceptMap.group.element.target.comment";
                    let value = ("valueString", comment.clone());
                    tree::add_extension(e, tree::make_extension(url, value));
                }
                for name in ["dependsOn", "product"] {
                    for other in target.list(name) {
                        let mut extension = tree::with(&[(
                            "url",
                            tree::string(&format!("http://hl7.org/fhir/4.0/StructureDefinition/extension-ConceptMap.group.element.target.{name}")),
                        )]);
                        let parts = [("property", "valueUri"), ("system", "valueCanonical"), ("value", "valueString"), ("display", "valueString")];
                        for (part, kind) in parts {
                            if let Some(v) = other.get(part) {
                                tree::add_extension(&mut extension, tree::make_extension(part, (kind, v.clone())));
                            }
                        }
                        tree::add_extension(e, extension);
                    }
                }
            } else {
                kept.push(concept_map_target(target.clone(), attributes));
            }
        }
        if !kept.is_empty() {
            tree::set(e, "target", tree::array(kept));
        }
    });
    if let Some(unmapped) = tree::get_mut(node, "unmapped") {
        if unmapped.str_at("mode") == Some("provided") {
            tree::set_text(unmapped, "mode", "use-source-code");
        }
        tree::rename(unmapped, "url", "otherMap");
        let path = "ConceptMap.group.unmapped.relationship";
        promote(unmapped, &r5(path), "relationship", false);
        promote(unmapped, &r5("ConceptMap.group.unmapped.valueSet"), "valueSet", false);
    }
}

fn concept_map_target(mut node: Node, attributes: &mut Vec<(String, String)>) -> Node {
    if let Some(old) = node.str_at("equivalence").map(str::to_string) {
        let new = match old.as_str() {
            "equivalent" | "equal" => Some("equivalent"),
            "wider" | "subsumes" => Some("source-is-narrower-than-target"),
            "narrower" | "specializes" => Some("source-is-broader-than-target"),
            "relatedto" | "inexact" => Some("related-to"),
            "disjoint" => Some("not-related-to"),
            _ => None,
        };
        tree::remove_element(&mut node, "equivalence");
        if let Some(new) = new {
            tree::set_text(&mut node, "relationship", new);
        }
        if matches!(old.as_str(), "equal" | "subsumes" | "specializes" | "inexact") {
            let url = "http://hl7.org/fhir/1.0/StructureDefinition/extension-ConceptMap.element.target.equivalence";
            let ext = tree::make_extension(url, ("valueCode", tree::string(&old)));
            tree::list_mut(&mut node, "modifierExtension").push(ext);
        }
    }
    for list in ["dependsOn", "product"] {
        each(&mut node, list, |d| {
            if let Some(property) = d.str_at("property").map(str::to_string) {
                let code = attribute_code(&property, attributes);
                tree::remove_element(d, "property");
                tree::set_text(d, "attribute", &code);
            }
            let Some(value) = d.get("value").or(d.get("code")).cloned() else { return };
            let system = d.get("system").cloned();
            let display = d.get("display").cloned();
            for name in ["value", "code", "system", "display"] {
                tree::remove_element(d, name);
            }
            let Some(system) = system else {
                return tree::set(d, "valueString", value);
            };
            let mut coding = tree::with(&[("system", system), ("code", value)]);
            if let Some(display) = display {
                tree::set(&mut coding, "display", display);
            }
            tree::set(d, "valueCoding", coding);
        });
    }
    node
}

/// Attributes are named by codes now, made from the last part of the URI.
fn attribute_code(uri: &str, known: &mut Vec<(String, String)>) -> String {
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

const EXT_ITEM_TYPE: &str =
    "http://hl7.org/fhir/4.0/StructureDefinition/extension-questionnaire.item.type";

pub fn questionnaire(node: &mut Node, release: Release) {
    if release < Release::R3 {
        old_metadata(node, release);
        if let Some(group) = tree::remove(node, "group") {
            for (from, to) in [("title", "title"), ("concept", "code")] {
                if let Some(v) = group.get(from) {
                    tree::set(node, to, v.clone());
                }
            }
            tree::set(node, "item", tree::array(vec![dstu2_group(group)]));
        }
    }
    each(node, "item", |i| questionnaire_item(i, release));
}

/// Checks the types of answers in conditions, which Java's models refuse with an exception.
pub fn check_answers(node: &Node) -> Result<(), String> {
    for item in node.list("item") {
        for condition in item.list("enableWhen").iter().filter(|c| c.get("hasAnswer").is_none()) {
            let Some(answer) = tree::choice(condition, "answer") else { continue };
            let is_known = matches!(
                answer.type_name,
                "boolean" | "decimal" | "integer" | "positiveInt" | "unsignedInt" | "date" | "dateTime" | "time" | "string"
                    | "code" | "id" | "markdown" | "Coding" | "Quantity" | "SimpleQuantity" | "Age" | "Count" | "Distance"
                    | "Duration" | "Reference"
            );
            if !is_known {
                let place = "Questionnaire.item.enableWhen.answer[x]";
                return Err(format!("Not the right type for {place}: {}", answer.type_name));
            }
        }
        check_answers(item)?;
    }
    Ok(())
}

fn questionnaire_item(node: &mut Node, release: Release) {
    let definition = tree::primitives(node, "definition");
    if !definition.is_empty() {
        tree::set_primitives(node, "definition", definition);
    }
    if release < Release::R4 {
        stu3_item(node);
    }
    if release < Release::R5 {
        if let Some(old) = node.str_at("type").map(str::to_string) {
            let constraint = match (old.as_str(), release) {
                ("open-choice", _) => Some("optionsOrString"),
                ("choice", r) if r != Release::R4 => Some("optionsOnly"),
                _ => None,
            };
            if matches!(old.as_str(), "choice" | "open-choice") {
                tree::set_text(node, "type", "coding");
            } else if old == "question" {
                match release {
                    // Java has no type for it, only the extension below.
                    Release::R3 => drop(tree::remove(node, "type")),
                    _ => tree::set_text(node, "type", "group"),
                }
            }
            // The original type decides some messages.
            if release != Release::R4 || old == "question" {
                let ext = tree::make_extension(EXT_ITEM_TYPE, ("valueCode", tree::string(&old)));
                tree::add_extension(tree::child_mut(node, "_type"), ext);
            }
            if let Some(c) = constraint {
                tree::set_text(node, "answerConstraint", c);
            }
        }
        promote(node, &r5("Questionnaire.item.answerConstraint"), "answerConstraint", false);
        promote(node, &r5("Questionnaire.item.disabledDisplay"), "disabledDisplay", false);
    }
    each(node, "item", |i| questionnaire_item(i, release));
}

fn stu3_item(node: &mut Node) {
    // Elements of later versions, which Java's parser for STU3 does not read.
    for name in ["answerOption", "answerValueSet", "answerConstraint", "enableBehavior", "disabledDisplay", "initial"] {
        tree::remove(node, name);
    }
    if let Some(options) = tree::remove(node, "options") {
        if let Some(url) = options.str_at("reference") {
            tree::set_text(node, "answerValueSet", url);
        }
    }
    tree::rename(node, "option", "answerOption");
    if let Some(value) = tree::choice(node, "initial") {
        let property = format!("value{}", &value.property["initial".len()..]);
        let item = Primitive { value: value.value.cloned(), extra: value.extra.cloned() };
        tree::remove_choice(node, "initial");
        let mut initial = tree::object();
        set_primitive(&mut initial, &property, item);
        tree::set(node, "initial", tree::array(vec![initial]));
    }
    tree::set_text(node, "enableBehavior", "any");
    each(node, "enableWhen", |e| {
        let operator = match tree::remove(e, "hasAnswer") {
            Some(has) => {
                tree::set(e, "answerBoolean", has);
                "exists"
            }
            None => "=",
        };
        tree::set_text(e, "operator", operator);
    });
}

/// DSTU2 questionnaires have groups and questions rather than items.
fn dstu2_group(mut group: Node) -> Node {
    tree::rename(&mut group, "concept", "code");
    tree::remove(&mut group, "title");
    tree::set_text(&mut group, "type", "group");
    let mut items: Vec<Node> = Vec::new();
    if let Some(nested) = tree::remove(&mut group, "group") {
        items.extend(nested.as_array().unwrap_or(&[]).iter().cloned().map(dstu2_group));
    }
    if let Some(questions) = tree::remove(&mut group, "question") {
        items.extend(questions.as_array().unwrap_or(&[]).iter().cloned().map(dstu2_question));
    }
    if !items.is_empty() {
        tree::set(&mut group, "item", tree::array(items));
    }
    group
}

fn dstu2_question(mut question: Node) -> Node {
    tree::rename(&mut question, "concept", "code");
    if question.str_at("type") == Some("instant") {
        tree::set_text(&mut question, "type", "dateTime");
    }
    let options = question.list("option").iter().map(|o| tree::with(&[("valueCoding", o.clone())]));
    let options: Vec<Node> = options.collect();
    if !options.is_empty() {
        tree::set(&mut question, "option", tree::array(options));
    }
    if let Some(nested) = tree::remove(&mut question, "group") {
        let items = nested.as_array().unwrap_or(&[]).iter().cloned().map(dstu2_group);
        let items = items.collect();
        tree::set(&mut question, "item", tree::array(items));
    }
    question
}

/// What R3 has in simpler forms: identifiers instead of codes, and text instead of expressions and concepts.
fn old_measure(node: &mut Node) {
    let code_of = |n: &mut Node| {
        let Some(old) = tree::remove(n, "identifier") else { return };
        let coding = match old.get("value") {
            Some(v) => tree::with(&[("code", v.clone())]),
            None => tree::object(),
        };
        tree::set(n, "code", tree::with(&[("coding", tree::array(vec![coding]))]));
    };
    let expression_of = |n: &mut Node| {
        let (criteria, name) = (tree::remove(n, "criteria"), tree::remove(n, "name"));
        if criteria.is_none() && name.is_none() {
            return;
        }
        let mut expression = tree::object();
        name.into_iter().for_each(|v| tree::set(&mut expression, "name", v));
        criteria.into_iter().for_each(|v| tree::set(&mut expression, "expression", v));
        tree::set(n, "criteria", expression);
    };
    // Java forgets these for the parts of a Measure.
    let bare = |n: &mut Node| {
        for name in ["id", "_id", "extension", "modifierExtension"] {
            tree::remove(n, name);
        }
    };
    each(node, "group", |g| {
        bare(g);
        code_of(g);
        each(g, "population", |p| {
            bare(p);
            tree::remove(p, "identifier");
            expression_of(p);
        });
        each(g, "stratifier", |s| {
            bare(s);
            code_of(s);
            expression_of(s);
        });
    });
    each(node, "supplementalData", |s| {
        bare(s);
        code_of(s);
        expression_of(s);
    });
    let library: Vec<Node> = node.list("library").iter().filter_map(|l| l.get("reference").cloned()).collect();
    if tree::remove(node, "library").is_some() && !library.is_empty() {
        tree::set(node, "library", tree::array(library));
    }
    if let Some(text) = tree::remove(node, "improvementNotation") {
        let words = text.as_str().unwrap_or_default().to_lowercase();
        let code = match () {
            _ if words.contains("increase") || words.contains("higher") => Some("increase"),
            _ if words.contains("decrease") || words.contains("lower") => Some("decrease"),
            _ => None,
        };
        let mut concept = tree::object();
        if let Some(code) = code {
            let system = tree::string("http://terminology.hl7.org/CodeSystem/measure-improvement-notation");
            let coding = tree::with(&[("system", system), ("code", tree::string(code))]);
            tree::set(&mut concept, "coding", tree::array(vec![coding]));
        }
        tree::set(&mut concept, "text", text);
        tree::set(node, "improvementNotation", concept);
    }
}

pub fn measure(node: &mut Node, release: Release) {
    if release < Release::R4 {
        old_measure(node);
    }
    let prefix = match release {
        Release::R5 => "http://hl7.org/fhir/5.0/StructureDefinition/extension-Measure",
        _ => "http://hl7.org/fhir/4.0/StructureDefinition/extension-Measure",
    };
    // R6 has these on groups only.
    let moved = [
        ("scoring", "valueCodeableConcept"),
        ("scoringUnit", "valueCodeableConcept"),
        ("compositeScoring", "valueCodeableConcept"),
        ("type", "valueCodeableConcept"),
        ("improvementNotation", "valueCodeableConcept"),
        ("basis", "valueCode"),
        ("guidance", "valueMarkdown"),
    ];
    for (name, value) in moved {
        if release == Release::R5 && matches!(name, "improvementNotation" | "guidance") {
            continue;
        }
        let Some(old) = tree::remove(node, name) else { continue };
        let items = match old.as_array() {
            Some(items) => items.to_vec(),
            None => vec![old],
        };
        for item in items {
            let ext = tree::make_extension(&format!("{prefix}.{name}"), (value, item));
            tree::add_extension(node, ext);
        }
    }
    if release < Release::R5 {
        let definitions = tree::primitives(node, "definition");
        tree::remove_element(node, "definition");
        let terms = definitions.into_iter().map(|d| {
            let mut term = tree::object();
            set_primitive(&mut term, "definition", d);
            term
        });
        let terms: Vec<Node> = terms.collect();
        if !terms.is_empty() {
            tree::set(node, "term", tree::array(terms));
        }
    }
    each(node, "group", |g| {
        for name in ["linkId", "basis", "scoring", "scoringUnit", "rateAggregation", "improvementNotation"] {
            promote(g, &r5(&format!("Measure.group.{name}")), name, false);
        }
        for name in ["type", "library"] {
            promote(g, &r5(&format!("Measure.group.{name}")), name, true);
        }
        promote_choice(g, &r5("Measure.group.subject"), "subject");
        promote(g, &r6("Measure.group.compositeScoring"), "compositeScoring", false);
        each(g, "population", |p| {
            for name in ["linkId", "groupDefinition", "inputPopulationId", "aggregateMethod"] {
                promote(p, &r5(&format!("Measure.group.population.{name}")), name, false);
            }
        });
        each(g, "stratifier", |s| {
            promote(s, &r5("Measure.group.stratifier.linkId"), "linkId", false);
            each(s, "component", |c| {
                promote(c, &r5("Measure.group.stratifier.component.linkId"), "linkId", false);
                let path = "Measure.group.stratifier.component.valueSet";
                promote(c, &r6(path), "valueSet", false);
            });
        });
    });
    each(node, "supplementalData", |s| {
        promote(s, &r5("Measure.supplementalData.linkId"), "linkId", false);
    });
}

pub fn search_parameter(node: &mut Node, release: Release) {
    old_metadata(node, release);
    let base = tree::primitives(node, "base");
    if !base.is_empty() {
        tree::set_primitives(node, "base", base);
    }
    if release >= Release::R5 {
        return promote(node, &r6("SearchParameter.aliasCode"), "aliasCode", true);
    }
    if release < Release::R4 {
        each(node, "component", |c| {
            if let Some(url) = c.get("definition").and_then(|d| d.str_at("reference")) {
                let url = url.to_string();
                tree::set_text(c, "definition", &url);
            }
        });
    }
    if let Some(xpath) = tree::remove(node, "xpath").filter(|_| release == Release::R4) {
        let url = "http://hl7.org/fhir/4.0/StructureDefinition/extension-SearchParameter.xpath";
        tree::add_extension(node, tree::make_extension(url, ("valueString", xpath)));
    }
    if let Some(usage) = tree::remove(node, "xpathUsage") {
        let old = usage.as_str().unwrap_or_default();
        let new = match old {
            "normal" | "phonetic" => old,
            _ => "other",
        };
        tree::set_text(node, "processingMode", new);
        if release == Release::R4 && matches!(old, "nearby" | "distance") {
            let url = "http://hl7.org/fhir/4.0/StructureDefinition/extension-SearchParameter.xpathUsage";
            let ext = tree::make_extension(url, ("valueCode", usage.clone()));
            tree::add_extension(tree::child_mut(node, "_processingMode"), ext);
        }
    }
}

pub fn operation_definition(node: &mut Node, release: Release) {
    old_metadata(node, release);
    if release < Release::R3 {
        tree::rename(node, "notes", "comment");
    }
    if release < Release::R4 {
        tree::rename(node, "idempotent", "affectsState");
        // The sense is reversed.
        if let Some(b) = node.get("affectsState").and_then(Node::as_bool) {
            tree::set(node, "affectsState", tree::boolean(!b));
        }
        if let Some(base) = node.get("base").and_then(|b| b.str_at("reference")) {
            let base = base.to_string();
            tree::set_text(node, "base", &base);
        }
    }
    each(node, "parameter", |p| operation_parameter(p, release));
}

fn operation_parameter(node: &mut Node, release: Release) {
    if release < Release::R5 && node.str_at("type") == Some("Any") {
        if release >= Release::R4 {
            super::types::replace(node, "type", "Resource");
        } else {
            tree::set_text(node, "type", "Resource");
        }
    }
    if release < Release::R4 {
        if let Some(profile) = tree::remove(node, "profile") {
            if let Some(url) = profile.str_at("reference") {
                tree::set_primitives(node, "targetProfile", vec![Primitive::new(url)]);
            }
        }
        if let Some(binding) = tree::get_mut(node, "binding") {
            let value = tree::choice(binding, "valueSet").and_then(|c| c.value);
            let url = value.and_then(|v| v.primitive_text().or(v.str_at("reference")));
            if let Some(url) = url.map(value_set_for).map(str::to_string) {
                tree::remove_choice(binding, "valueSet");
                tree::set_text(binding, "valueSet", &url);
            }
        }
    } else if release < Release::R5 {
        promote(node, &r5("OperationDefinition.parameter.scope"), "scope", true);
        promote(node, &r5("OperationDefinition.parameter.allowedType"), "allowedType", true);
    }
    each(node, "part", |p| operation_parameter(p, release));
}

pub fn structure_map(node: &mut Node, release: Release) {
    each(node, "group", |g| {
        if release < Release::R5 && g.str_at("typeMode") == Some("none") {
            tree::remove_element(g, "typeMode");
        }
        each(g, "rule", |r| structure_map_rule(r, release));
    });
}

fn structure_map_rule(node: &mut Node, release: Release) {
    let element_list = |n: &mut Node| {
        let elements = tree::primitives(n, "element");
        if !elements.is_empty() {
            tree::set_primitives(n, "element", elements);
        }
    };
    each(node, "source", |s| {
        element_list(s);
        if let Some(value) = tree::choice(s, "defaultValue").and_then(|c| c.text()) {
            let value = value.to_string();
            tree::remove_choice(s, "defaultValue");
            tree::set_text(s, "defaultValue", &value);
        }
    });
    each(node, "target", |t| {
        element_list(t);
        if release >= Release::R5 {
            return;
        }
        let kind = tree::remove(t, "contextType");
        let kind = kind.as_ref().and_then(Node::as_str);
        let has_context = t.get("context").is_some();
        let expected = if has_context { Some("variable") } else { None };
        if kind != expected {
            let url = "http://hl7.org/fhir/4.0/StructureDefinition/extension-StructureMap.group.rule.target.contextType";
            let value = ("valueCode", tree::string(kind.unwrap_or_default()));
            tree::add_extension(t, tree::make_extension(url, value));
        }
        let mut modes = tree::primitives(t, "listMode");
        for mode in &mut modes {
            if mode.text() == Some("collate") {
                mode.value = Some(tree::string("single"));
            }
        }
        if !modes.is_empty() {
            tree::set_primitives(t, "listMode", modes);
        }
    });
    if release < Release::R5 {
        each(node, "dependent", |d| {
            let variables = tree::primitives(d, "variable");
            tree::remove_element(d, "variable");
            let parameters: Vec<Node> = variables.into_iter().map(variable_as_parameter).collect();
            if !parameters.is_empty() {
                tree::set(d, "parameter", tree::array(parameters));
            }
        });
    }
    each(node, "rule", |r| structure_map_rule(r, release));
}

/// Variables are ids unless they look like FHIRPath constants.
fn variable_as_parameter(variable: Primitive) -> Node {
    let text = variable.text().unwrap_or_default();
    let first = text.chars().next().unwrap_or_default();
    let digits = |s: &str| {
        let s = s.strip_prefix(['-', '+']).unwrap_or(s);
        !s.is_empty() && s.chars().all(|c| c.is_ascii_digit())
    };
    let (property, value) = if text == "true" || text == "false" {
        ("valueBoolean", tree::boolean(text == "true"))
    } else if digits(text) {
        ("valueInteger", tree::number(text))
    } else if text.split_once('.').is_some_and(|(a, b)| digits(a) && digits(b) && !b.starts_with(['-', '+'])) {
        ("valueDecimal", tree::number(text))
    } else if first.is_ascii_digit() || matches!(first, '%' | '\'' | '"' | '@') {
        ("valueString", tree::string(text))
    } else {
        ("valueId", tree::string(text))
    };
    tree::with(&[(property, value)])
}

/// A page was named by its address before R5, and has a name of its own since.
fn guide_page(page: &mut Node) {
    let own = take_extensions(page, "http://hl7.org/fhir/tools/StructureDefinition/ig-page-name");
    let own = own.first().and_then(|e| e.get("valueUrl")).cloned();
    let reference = page.get("nameReference").and_then(|r| r.get("reference")).cloned();
    let address = tree::remove(page, "nameUrl").or(reference);
    if let Some(address) = &address {
        tree::set(page, "sourceUrl", address.clone());
    }
    if let Some(name) = own.or(address) {
        tree::set(page, "name", name);
    }
    each(page, "page", guide_page);
}

/// Parameters had plain codes, and those that FHIR did not know were in extensions.
fn guide_parameters(definition: &mut Node) {
    const KNOWN: [&str; 10] = [
        "apply", "path-resource", "path-pages", "path-tx-cache", "expansion-parameter", "rule-broken-links", "generate-xml",
        "generate-json", "generate-turtle", "html-template",
    ];
    let coding = |code: &str| {
        let system = if KNOWN.contains(&code) { "http://hl7.org/fhir/guide-parameter-code" } else { "http://hl7.org/fhir/tools/CodeSystem/ig-parameters" };
        tree::with(&[("system", tree::string(system)), ("code", tree::string(code))])
    };
    each(definition, "parameter", |p| {
        if let Some(code) = p.str_at("code").map(str::to_string) {
            tree::set(p, "code", coding(&code));
        }
    });
    for e in take_extensions(definition, "http://hl7.org/fhir/tools/StructureDefinition/ig-parameter") {
        let part = |name: &str| tree::extension_text(&e, name).map(str::to_string);
        let mut parameter = tree::object();
        if let Some(code) = part("code") {
            tree::set(&mut parameter, "code", coding(&code));
        }
        if let Some(value) = part("value") {
            tree::set_text(&mut parameter, "value", &value);
        }
        tree::list_mut(definition, "parameter").push(parameter);
    }
}

/// The licenses that Java's conversion of R5 guides knows. Instead of others it writes a question mark.
const LICENSES: &str = "\
0BSD AAL Abstyles ADSL Afmparse Aladdin AMDPLPA AML AMPAS APAFML Bahyph Barr Beerware Borceux
Caldera Crossword CrystalStacker Cube curl diffmark DOC Dotseqn DSDP dvipdfm eGenix Entessa Eurosym
Fair FreeImage FSFAP FSFUL FSFULLR FTL Giftware GL2PS Glide Glulxe gnuplot HaskellReport HPND ICU
IJG ImageMagick iMatix Imlib2 Intel IPA ISC JSON Latex2e Leptonica LGPLLR Libpng libtiff MakeIndex
MirOS MIT MITNFA Motosoto mpich2 MTLL Multics Mup NCSA NetCDF Newsletr NGPL NLPL Nokia NOSL Noweb
NRL NTP OGTSL Plexus PostgreSQL psfrag psutils Qhull Rdisc RSCPL Ruby Saxpath SCEA Sendmail SISSL
Sleepycat SMLNJ SMPPL SNIA SWL TCL TMate TOSL Unlicense Vim VOSTROM W3C Wsuipa WTFPL X11 Xerox Zlib";

/// The canonical URL that takes the place of a reference.
fn state_canonical(node: &mut Node, name: &str) {
    if let Some(url) = tree::remove(node, name).and_then(|r| r.get("reference").cloned()) {
        tree::set(node, name, url);
    }
}

/// Packages became groupings, which the resources of the guide name.
fn stu3_guide(node: &mut Node) {
    if let Some(version) = node.str_at("fhirVersion") {
        let current = [("1.0", "1.0.2"), ("1.4", "1.4.0"), ("3.0", "3.0.2"), ("4.0", "4.0.1"), ("4.3", "4.3.0"), ("5.0", "5.0.0")];
        let family = crate::version::maj_min(version);
        let known = current.iter().find(|(f, _)| family.as_deref() == Some(f));
        let version = tree::string(known.map_or(version, |(_, v)| v));
        tree::set(node, "fhirVersion", tree::array(vec![version]));
    }
    each(node, "global", |g| state_canonical(g, "profile"));
    for mut on in tree::remove(node, "dependency").as_ref().and_then(Node::as_array).unwrap_or(&[]).iter().cloned() {
        tree::remove_element(&mut on, "type");
        for name in ["packageId", "version"] {
            let url = format!("http://hl7.org/fhir/4.0/StructureDefinition/extension-ImplementationGuide.dependsOn.{name}");
            if let Some(text) = tree::extension_text(&on, &url).map(str::to_string) {
                tree::set_text(&mut on, name, &text);
            }
        }
        tree::list_mut(node, "dependsOn").push(on);
    }
    let (mut groupings, mut resources) = (Vec::new(), Vec::new());
    for (i, package) in tree::remove(node, "package").as_ref().and_then(Node::as_array).unwrap_or(&[]).iter().enumerate() {
        let mut grouping = package.clone();
        let id = package.str_at("id").map_or_else(|| format!("p{}", i + 1), str::to_string);
        tree::set_text(&mut grouping, "id", &id);
        tree::remove(&mut grouping, "resource");
        groupings.push(grouping);
        for resource in package.list("resource") {
            let mut r = resource.clone();
            let mut profiles = tree::primitives(&r, "profile");
            for e in take_extensions(&mut r, &r5("ImplementationGuide.definition.resource.profile")) {
                profiles.extend(e.get("valueUri").map(|v| Primitive { value: Some(v.clone()), extra: None }));
            }
            let example = tree::remove(&mut r, "example");
            match tree::remove(&mut r, "exampleFor") {
                Some(profile) => profiles.extend(profile.get("reference").map(|v| Primitive { value: Some(v.clone()), extra: None })),
                None => example.into_iter().for_each(|e| tree::set(&mut r, "isExample", e)),
            }
            if !profiles.is_empty() {
                tree::set_primitives(&mut r, "profile", profiles);
            }
            tree::remove_element(&mut r, "acronym");
            if let Some(address) = tree::remove(&mut r, "sourceUri") {
                tree::set(&mut r, "reference", tree::with(&[("reference", address)]));
            } else if let Some(reference) = tree::remove(&mut r, "sourceReference") {
                tree::set(&mut r, "reference", reference);
            }
            tree::set_text(&mut r, "groupingId", &id);
            resources.push(r);
        }
    }
    let page = tree::remove(node, "page").map(|mut page| {
        stu3_guide_page(&mut page);
        page
    });
    let mut definition = tree::object();
    for (name, list) in [("grouping", groupings), ("resource", resources)] {
        if !list.is_empty() {
            tree::set(&mut definition, name, tree::array(list));
        }
    }
    if let Some(page) = page {
        tree::set(&mut definition, "page", page);
    }
    if !tree::is_empty(&definition) {
        tree::set(node, "definition", definition);
    }
    tree::remove(node, "binary");
}

fn stu3_guide_page(page: &mut Node) {
    if let Some(address) = tree::remove(page, "source") {
        tree::set(page, "name", address);
    }
    if let Some(kind) = page.str_at("kind") {
        let generation = if kind == "page" { "html" } else { "generated" };
        tree::set_text(page, "generation", generation);
        tree::remove_element(page, "kind");
    }
    for name in ["type", "package", "format"] {
        tree::remove(page, name);
    }
    each(page, "page", stu3_guide_page);
}

pub fn capability_statement(node: &mut Node, release: Release) {
    if release != Release::R3 {
        return;
    }
    const OLD: &str = "http://hl7.org/fhir/3.0/StructureDefinition/extension-CapabilityStatement.";
    if node.str_at("fhirVersion") == Some("STU3") {
        tree::set_text(node, "fhirVersion", "3.0.2");
    }
    if let Some(code) = tree::remove(node, "acceptUnknown") {
        tree::add_extension(node, tree::make_extension(&format!("{OLD}acceptUnknown"), ("valueCode", code)));
    }
    for profile in tree::remove(node, "profile").as_ref().and_then(Node::as_array).unwrap_or(&[]) {
        tree::add_extension(node, tree::make_extension(&format!("{OLD}profile"), ("valueReference", profile.clone())));
    }
    each(node, "rest", |rest| {
        each(rest, "resource", |r| state_canonical(r, "profile"));
        each(rest, "operation", |o| state_canonical(o, "definition"));
        if let Some(security) = tree::get_mut(rest, "security") {
            tree::remove(security, "certificate");
        }
    });
    each(node, "document", |d| state_canonical(d, "profile"));
    each(node, "messaging", |messaging| {
        each(messaging, "supportedMessage", |m| state_canonical(m, "definition"));
        for event in tree::remove(messaging, "event").as_ref().and_then(Node::as_array).unwrap_or(&[]) {
            let mut extension = tree::with(&[("url", tree::string("http://hl7.org/fhir/1.0/StructureDefinition/extension-Conformance.messaging.event"))]);
            let parts = [
                ("code", "valueCoding"), ("category", "valueCode"), ("mode", "valueCode"), ("focus", "valueString"),
                ("request", "valueReference"), ("response", "valueReference"), ("documentation", "valueString"),
            ];
            for (name, kind) in parts {
                if let Some(value) = event.get(name) {
                    tree::add_extension(&mut extension, tree::make_extension(name, (kind, value.clone())));
                }
            }
            tree::add_extension(messaging, extension);
        }
    });
}

pub fn implementation_guide(node: &mut Node, release: Release) {
    if release < Release::R4 {
        return stu3_guide(node);
    }
    if release == Release::R5 {
        if node.str_at("license").is_some_and(|l| !LICENSES.split_ascii_whitespace().any(|k| k == l)) {
            tree::set_text(node, "license", "?");
        }
        return;
    }
    if let Some(definition) = tree::get_mut(node, "definition") {
        each(definition, "resource", |r| example_flag(r, "ImplementationGuide.definition.resource.profile"));
        if let Some(page) = tree::get_mut(definition, "page") {
            guide_page(page);
        }
        guide_parameters(definition);
    }
    if let Some(manifest) = tree::get_mut(node, "manifest") {
        each(manifest, "resource", |r| example_flag(r, "ImplementationGuide.manifest.resource.profile"));
    }
}

/// `example[x]` was split into a flag and the profiles the example conforms to.
fn example_flag(node: &mut Node, path: &str) {
    if let Some(b) = tree::remove(node, "exampleBoolean") {
        tree::set(node, "isExample", b);
    }
    if let Some(profile) = tree::remove(node, "exampleCanonical") {
        tree::set(node, "isExample", tree::boolean(true));
        tree::set(node, "profile", tree::array(vec![profile]));
    }
    promote(node, &r5(path), "profile", true);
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
        assert_eq!(ig.list("fhirVersion")[0].as_str(), Some("3.0.2"));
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
