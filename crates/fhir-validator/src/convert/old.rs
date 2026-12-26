//! What Java's converters do with definitions of DSTU2 (R2) and its successor (R2B) that depends on more than one element. The rest is
//! in `resources/conversions.txt`, as for the later versions.

use super::steps::each_ok;
use super::{each, set_primitive, Release};
use crate::context::Context;
use crate::json::{Kind, Node};
use crate::tree::{self, Primitive};

const EQUIVALENCE: &str = "http://hl7.org/fhir/1.0/StructureDefinition/extension-ConceptMap.element.target.equivalence";
const ITEM_TYPE: &str = "http://hl7.org/fhir/4.0/StructureDefinition/extension-questionnaire.item.type";

/// Before the table is applied.
pub fn prepare(node: &mut Node, release: Release) -> Result<(), String> {
    jurisdictions(node);
    match node.str_at("resourceType") {
        Some("ConceptMap") => return groups_of_map(node, release),
        Some("OperationDefinition") if tree::has(node, "type") => {
            // It is told by a flag, which the table sets, whether these are there.
            let types = tree::primitives(node, "type");
            tree::remove_element(node, "type");
            tree::set_primitives(node, "resource", types);
        }
        Some("Questionnaire") if release == Release::R2 => questionnaire(node),
        Some("StructureMap") => {
            return each_ok(node, "group", |g| each_ok(g, "rule", rule));
        }
        Some("ValueSet") => composition(node, release)?,
        _ => {}
    }
    Ok(())
}

/// Java leaves out what has nothing in it, also in lists, and looks at what was there before it did so: what only has a list of such entries
/// stays.
pub fn drop_void(resource: &mut Node) -> Result<(), String> {
    // Of the simple types only an id has nothing in it if there is no value.
    const IDS: [&str; 3] = ["_id", "_versionId", "_fhirVersion"];
    fn is_void(node: &Node) -> bool {
        match &node.kind {
            Kind::Object(o) => o.props.iter().all(|p| p.name == "resourceType" || IDS.contains(&&*p.name) || is_void(&p.value)),
            Kind::Array(a) => a.items.iter().all(|i| matches!(i.kind, Kind::Null)),
            Kind::Null => true,
            Kind::String(s) => s.is_empty(),
            _ => false,
        }
    }
    fn drop(node: &mut Node) {
        match &mut node.kind {
            Kind::Object(o) => o.props.retain_mut(|p| {
                if p.name.starts_with('_') {
                    return true;
                }
                if let Kind::Array(a) = &mut p.value.kind {
                    a.items.retain(|i| i.as_object().is_none() || !is_void(i));
                    if a.items.is_empty() {
                        return false;
                    }
                }
                let is_kept = p.value.as_object().is_none() || !is_void(&p.value);
                drop(&mut p.value);
                is_kept
            }),
            Kind::Array(a) => a.items.iter_mut().for_each(drop),
            _ => {}
        }
    }
    if is_void(resource) {
        return Err(super::NO_INPUT.to_string());
    }
    drop(resource);
    Ok(())
}

/// Elements can have limits of any type in these releases, but in R5 only of those that have an order.
pub fn check_limits(definition: &Node) -> Result<(), String> {
    const TAKEN: [&str; 15] = [
        "Date", "DateTime", "Instant", "Time", "Decimal", "Integer", "PositiveInt", "UnsignedInt", "Quantity", "Age", "Count", "Distance", "Duration", "Money",
        "SimpleQuantity",
    ];
    let views = ["snapshot", "differential"].into_iter().filter_map(|v| definition.get(v));
    for p in views.flat_map(|v| v.list("element")).filter_map(Node::as_object).flat_map(|e| &e.props) {
        let found = ["minValue", "maxValue"].iter().find_map(|n| Some((n, tree::plain(&p.name).strip_prefix(n)?)));
        if let Some((name, kind)) = found.filter(|(_, k)| !TAKEN.contains(k) && !tree::is_empty(&p.value)) {
            let lower = super::uncapitalize(kind);
            let kind = if Context::has_primitive(&lower) { &lower } else { kind };
            return Err(format!("Not the right type for ElementDefinition.{name}[x]: {kind}"));
        }
    }
    Ok(())
}

/// Java's conversion from DSTU2 does not tell the kinds of quantities apart.
// JAVA-BUG(bounds-of-a-timing-as-a-quantity): so a Timing with bounds that are a Duration is refused. Right would be to keep the kind.
pub fn all_quantities(node: &mut Node, release: Release) {
    if release != Release::R2 {
        return;
    }
    match &mut node.kind {
        Kind::Object(o) => o.props.iter_mut().for_each(|p| {
            let kind = ["Age", "Count", "Distance", "Duration", "Money", "SimpleQuantity"].iter().find_map(|k| p.name.strip_suffix(k));
            if let Some(name) = kind.filter(|n| p.value.as_object().is_some() && ["value", "defaultValue", "fixed", "pattern", "minValue", "maxValue"].contains(n)) {
                p.name = format!("{name}Quantity").into();
            }
            all_quantities(&mut p.value, release);
        }),
        Kind::Array(a) => a.items.iter_mut().for_each(|i| all_quantities(i, release)),
        _ => {}
    }
}

/// After the table was applied.
pub fn finish(node: &mut Node) {
    if node.str_at("resourceType") == Some("OperationDefinition") {
        let has_types = !node.list("resource").is_empty();
        tree::set(node, "type", tree::boolean(has_types));
    }
    if node.str_at("resourceType") == Some("Questionnaire") {
        each(node, "item", compared);
    }
}

/// A condition of R2B with an answer asks for just that one. Java does not say so, and then has no way to compare
/// (`condition-without-a-part`).
fn compared(item: &mut Node) {
    each(item, "enableWhen", |when| {
        if when.get("operator").is_none() && tree::stated_choice(when, "answer").is_some() {
            tree::set_text(when, "operator", "=");
        }
    });
    each(item, "item", compared);
}

/// The contexts whose first system is one for countries are jurisdictions now.
fn jurisdictions(node: &mut Node) {
    const SYSTEMS: [&str; 3] = ["http://unstats.un.org/unsd/methods/m49/m49.htm", "urn:iso:std:iso:3166", "https://www.usps.com/"];
    let is_one = |c: &Node| c.list("coding").first().and_then(|c| c.str_at("system")).is_some_and(|s| SYSTEMS.contains(&s));
    if !node.list("useContext").iter().any(is_one) {
        return;
    }
    let (places, others): (Vec<Node>, Vec<Node>) = node.list("useContext").to_vec().into_iter().partition(is_one);
    tree::set(node, "jurisdiction", tree::array(places));
    match others.is_empty() {
        true => drop(tree::remove(node, "useContext")),
        false => tree::set(node, "useContext", tree::array(others)),
    }
}

/// Each target of a code goes to the group for its two systems, with a copy of what is said about the code. Codes without targets
/// are lost.
fn groups_of_map(node: &mut Node, release: Release) -> Result<(), String> {
    let system = if release == Release::R2 { "codeSystem" } else { "system" };
    let elements = tree::remove(node, "element");
    let mut groups: Vec<(Option<String>, Option<String>, Vec<Node>)> = Vec::new();
    for element in elements.as_ref().and_then(Node::as_array).unwrap_or(&[]) {
        for target in element.list("target") {
            let mut made = tree::object();
            ["id", "extension", "modifierExtension", "code"].iter().for_each(|n| element.get(n).into_iter().for_each(|v| tree::set(&mut made, n, v.clone())));
            if target.str_at("equivalence") == Some("unmatched") {
                tree::set(&mut made, "noMap", tree::boolean(true));
            } else {
                tree::set(&mut made, "target", tree::array(vec![target_of_map(target, system, release)]));
            }
            let [from, to] = [element, target].map(|n| n.str_at(system).map(str::to_string));
            // For R2B Java takes no group without a system of its own for another code, and stops at one that only lacks that of the targets.
            let same = groups.iter().position(|g| g.0 == from && (g.1 == to || release == Release::R2B && g.1.is_none())
                && (release == Release::R2 || from.is_some()));
            if same.is_some_and(|i| release == Release::R2B && groups[i].1.is_none()) {
                let target = "org.hl7.fhir.r5.model.ConceptMap$ConceptMapGroupComponent.getTarget()";
                return Err(format!("Cannot invoke \"String.equals(Object)\" because the return value of \"{target}\" is null"));
            }
            let same = same.filter(|i| groups[*i].1 == to);
            match same.map(|i| &mut groups[i]) {
                Some(group) => group.2.push(made),
                None => groups.push((from, to, vec![made])),
            }
        }
    }
    let made = groups.into_iter().map(|(from, to, elements)| {
        let mut group = tree::object();
        from.into_iter().for_each(|s| tree::set_text(&mut group, "source", &s));
        to.into_iter().for_each(|s| tree::set_text(&mut group, "target", &s));
        tree::set(&mut group, "element", tree::array(elements));
        group
    });
    let made: Vec<Node> = made.collect();
    if !made.is_empty() {
        tree::set(node, "group", tree::array(made));
    }
    Ok(())
}

fn target_of_map(target: &Node, system: &str, release: Release) -> Node {
    let mut target = target.clone();
    tree::remove_element(&mut target, system);
    tree::remove_element(&mut target, "version");
    tree::rename(&mut target, "comments", "comment");
    if let Some(mut equivalence) = tree::primitives(&target, "equivalence").into_iter().next() {
        tree::remove_element(&mut target, "equivalence");
        if let Some(old) = equivalence.text().map(str::to_string) {
            let relationship = match old.as_str() {
                "equivalent" | "equal" => Some("equivalent"),
                "wider" | "subsumes" => Some("source-is-narrower-than-target"),
                "narrower" | "specializes" => Some("source-is-broader-than-target"),
                "inexact" => Some("related-to"),
                "disjoint" => Some("not-related-to"),
                _ => None,
            };
            equivalence.value = relationship.map(tree::string);
            tree::list_mut(&mut target, "modifierExtension").push(tree::make_extension(EQUIVALENCE, ("valueCode", tree::string(&old))));
        }
        set_primitive(&mut target, "relationship", equivalence);
    }
    for name in ["dependsOn", "product"] {
        // The rest is as in STU3, which also names what the codes are for by addresses.
        each(&mut target, name, |other| {
            let property = other.str_at("element").map(str::to_string);
            tree::remove_element(other, "element");
            property.into_iter().for_each(|p| tree::set_text(other, "property", &p));
            if release == Release::R2 {
                // Java does not read it.
                tree::remove_element(other, "codeSystem");
            }
        });
    }
    target
}

/// There were groups and questions, all of them in one group.
fn questionnaire(node: &mut Node) {
    let Some(root) = tree::remove(node, "group") else { return };
    root.str_at("title").into_iter().for_each(|t| tree::set_text(node, "title", t));
    root.get("concept").into_iter().for_each(|c| tree::set(node, "code", c.clone()));
    tree::set(node, "item", tree::array(vec![group(root)]));
}

fn group(mut group: Node) -> Node {
    tree::rename(&mut group, "concept", "code");
    tree::remove_element(&mut group, "title");
    tree::set_text(&mut group, "type", "group");
    let take = |n: &mut Node, name: &str| tree::remove(n, name).and_then(|l| l.as_array().map(<[Node]>::to_vec)).unwrap_or_default();
    let mut items: Vec<Node> = take(&mut group, "group").into_iter().map(self::group).collect();
    items.extend(take(&mut group, "question").into_iter().map(question));
    if !items.is_empty() {
        tree::set(&mut group, "item", tree::array(items));
    }
    group
}

fn question(mut question: Node) -> Node {
    tree::rename(&mut question, "concept", "code");
    if let Some(mut kind) = tree::primitives(&question, "type").into_iter().next() {
        let old = kind.text().map(str::to_string);
        let extension = match &old {
            Some(old) => tree::make_extension(ITEM_TYPE, ("valueCode", tree::string(old))),
            None => tree::with(&[("url", tree::string(ITEM_TYPE))]),
        };
        tree::add_extension(kind.extra.get_or_insert_with(tree::object), extension);
        let (now, constraint) = match old.as_deref() {
            Some("choice") => (Some("coding"), Some("optionsOnly")),
            Some("open-choice") => (Some("coding"), Some("optionsOrString")),
            Some("instant") => (Some("dateTime"), None),
            other => (other, None),
        };
        kind.value = now.map(tree::string);
        set_primitive(&mut question, "type", kind);
        constraint.into_iter().for_each(|c| tree::set_text(&mut question, "answerConstraint", c));
    }
    if let Some(mut options) = tree::remove(&mut question, "options") {
        let address = tree::remove(&mut options, "reference");
        tree::remove_element(&mut options, "display");
        tree::remove_element(&mut options, "reference");
        set_primitive(&mut question, "answerValueSet", Primitive { value: address, extra: Some(options).filter(|o| !tree::is_empty(o)) });
    }
    let options: Vec<Node> = question.list("option").iter().map(|o| tree::with(&[("valueCoding", o.clone())])).collect();
    tree::remove(&mut question, "option");
    if !options.is_empty() {
        tree::set(&mut question, "answerOption", tree::array(options));
    }
    let groups = tree::remove(&mut question, "group").and_then(|l| l.as_array().map(<[Node]>::to_vec)).unwrap_or_default();
    if !groups.is_empty() {
        tree::set(&mut question, "item", tree::array(groups.into_iter().map(group).collect()));
    }
    question
}

/// A context was a variable or a type. Java stops where a source does not say which, and has nothing for a variable in a target.
fn rule(node: &mut Node) -> Result<(), String> {
    const MODEL: &str = "org.hl7.fhir.dstu2016may.model.StructureMap$StructureMap";
    if node.list("target").iter().any(|t| t.str_at("contextType") == Some("variable")) {
        return Err(super::UNSUPPORTED.into());
    }
    each(node, "target", |t| tree::remove_element(t, "contextType"));
    // An id with nothing but extensions is none in that release.
    each(node, "source", |s| {
        for name in ["context", "variable"] {
            if s.get(name).is_none() {
                tree::remove(s, &format!("_{name}"));
            }
        }
    });
    if node.get("source").is_some() {
        tree::list_mut(node, "source").retain(|s| !tree::is_empty(s));
    }
    for source in node.list("source") {
        if source.get("required").is_none() && source.get("_required").is_some() {
            return Err(super::steps::no_flag("dstu2016may"));
        }
        if source.get("contextType").is_some() {
            continue;
        }
        return Err(format!("Cannot invoke \"{MODEL}ContextType.equals(Object)\" because the return value of \"{MODEL}GroupRuleSourceComponent.getContextType()\" is null"));
    }
    each(node, "source", |s| {
        let is_required = s.get("required").and_then(Node::as_bool) == Some(true);
        tree::remove_element(s, "required");
        tree::set(s, "min", tree::number(if is_required { "1" } else { "0" }));
        if !matches!(s.str_at("listMode"), None | Some("first" | "last")) {
            tree::remove(s, "listMode");
        }
        let context = s.str_at("context").filter(|_| s.str_at("contextType") == Some("type")).map(str::to_string);
        ["context", "contextType"].iter().for_each(|n| tree::remove_element(s, n));
        context.into_iter().for_each(|c| tree::set_text(s, "type", &c));
        let elements = tree::primitives(s, "element");
        if !elements.is_empty() {
            tree::set_primitives(s, "element", elements);
        }
    });
    each_ok(node, "rule", rule)
}

/// The date is part of the composition now, and the codes that a value set of DSTU2 defines itself are one of its systems. The code
/// system itself comes from `resources::inline_code_system`.
fn composition(node: &mut Node, release: Release) -> Result<(), String> {
    let date = tree::remove(node, "lockedDate");
    tree::remove_element(node, "lockedDate");
    if let Some(date) = date.filter(|_| release == Release::R2B || node.get("compose").is_some_and(|c| !tree::is_empty(c))) {
        // Java takes it for a day.
        let date = date.as_str().map_or(date.clone(), |d| tree::string(&format!("{d}{}", match d.len() { 4 => "-01-01", 7 => "-01", _ => "" })));
        tree::set(tree::child_mut(node, "compose"), "lockedDate", date);
    }
    if let Some(compose) = tree::get_mut(node, "compose") {
        // Each is an entry of its own, before the others.
        let imported = tree::primitives(compose, "import");
        tree::remove_element(compose, "import");
        if imported.iter().any(|i| i.value.is_some()) {
            let entry = |i: Primitive| i.value.map_or_else(tree::object, |v| tree::with(&[("valueSet", tree::array(vec![v]))]));
            let mut all: Vec<Node> = imported.into_iter().map(entry).collect();
            all.extend(tree::remove(compose, "include").as_ref().and_then(Node::as_array).unwrap_or(&[]).iter().cloned());
            tree::set(compose, "include", tree::array(all));
        }
    }
    if let Some(defined) = tree::remove(node, "codeSystem") {
        // Java stops at a flag without a value, although it makes nothing of it here.
        fn has_no_flag(node: &Node) -> bool {
            let is_missing = |n: &str| node.get(n).is_none() && node.get(&format!("_{n}")).is_some();
            is_missing("caseSensitive") || is_missing("abstract") || node.list("concept").iter().any(has_no_flag)
        }
        if has_no_flag(&defined) {
            return Err(super::steps::no_flag("dstu2"));
        }
        let mut include = tree::object();
        defined.str_at("system").into_iter().for_each(|s| tree::set_text(&mut include, "system", s));
        tree::list_mut(tree::child_mut(node, "compose"), "include").push(include);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use crate::convert::to_current;
    use crate::json::{parse, Node};

    fn current(text: &str, version: &str) -> Node {
        to_current(parse(text).unwrap(), version).unwrap()
    }

    #[test]
    fn codes_of_a_map_are_in_groups_of_two_systems() {
        for (version, system) in [("1.0.2", "codeSystem"), ("1.4.0", "system")] {
            let target = |of: &str, code: &str| format!(r#"{{"{system}":"{of}","code":"{code}","equivalence":"wider"}}"#);
            let map = current(
                &format!(
                    r#"{{"resourceType":"ConceptMap","url":"u","element":[
                    {{"{system}":"a","code":"1","target":[{},{}]}},{{"{system}":"a","code":"2","target":[{}]}},{{"{system}":"a","code":"3"}}]}}"#,
                    target("b", "x"),
                    target("c", "y"),
                    target("b", "z")
                ),
                version,
            );
            let [b, c] = map.list("group") else { panic!("{version}") };
            assert_eq!((b.str_at("source"), b.str_at("target"), c.str_at("target")), (Some("a"), Some("b"), Some("c")));
            let codes: Vec<_> = b.list("element").iter().map(|e| (e.str_at("code"), e.list("target")[0].str_at("code"))).collect();
            assert_eq!(codes, [(Some("1"), Some("x")), (Some("2"), Some("z"))]);
            assert_eq!(b.list("element")[0].list("target")[0].str_at("relationship"), Some("source-is-narrower-than-target"));
        }
    }

    #[test]
    fn operations_and_contexts() {
        let operation = current(
            r#"{"resourceType":"OperationDefinition","system":false,"type":["Patient"],"useContext":[{"coding":[{"system":"urn:iso:std:iso:3166","code":"US"}]},{"text":"x"}]}"#,
            "1.4.0",
        );
        assert_eq!((operation.get("type").and_then(Node::as_bool), operation.list("resource").len()), (Some(true), 1));
        assert_eq!((operation.list("jurisdiction").len(), operation.list("useContext").len()), (1, 1));
        assert_eq!(operation.list("useContext")[0].get("valueCodeableConcept").and_then(|c| c.str_at("text")), Some("x"));
        assert_eq!(current(r#"{"resourceType":"OperationDefinition","system":true}"#, "1.0.2").get("type").and_then(Node::as_bool), Some(false));
    }

    #[test]
    fn of_the_family_names_the_last_is_kept() {
        for version in ["1.0.2", "1.4.0"] {
            let fixed = r#"{"path":"Patient.name","fixedHumanName":{"family":["a","b"]}}"#;
            let sd = current(&format!(r#"{{"resourceType":"StructureDefinition","url":"u","kind":"resource","differential":{{"element":[{fixed}]}}}}"#), version);
            let element = &sd.get("differential").unwrap().list("element")[0];
            assert_eq!(element.get("fixedHumanName").unwrap().str_at("family"), Some("b"), "{version}");
        }
    }

    #[test]
    fn a_questionnaire_of_groups_and_questions() {
        let q = current(
            r#"{"resourceType":"Questionnaire","status":"published","group":{"title":"T","concept":[{"code":"c"}],"question":[
            {"linkId":"1","type":"open-choice","options":{"reference":"http://v"},"group":[{"linkId":"2"}]}]}}"#,
            "1.0.2",
        );
        assert_eq!((q.str_at("status"), q.str_at("title"), q.list("code").len()), (Some("active"), Some("T"), 1));
        let question = &q.list("item")[0].list("item")[0];
        assert_eq!((question.str_at("type"), question.str_at("answerConstraint")), (Some("coding"), Some("optionsOrString")));
        assert_eq!((question.str_at("answerValueSet"), question.list("item")[0].str_at("type")), (Some("http://v"), Some("group")));
    }

    #[test]
    fn a_question_that_has_to_have_an_answer() {
        let q = current(r#"{"resourceType":"Questionnaire","item":[{"linkId":"b","enableWhen":[{"question":"a","answerCoding":{"code":"x"}}]}]}"#, "1.4.0");
        assert_eq!(q.list("item")[0].list("enableWhen")[0].str_at("operator"), Some("="));
    }

    #[test]
    fn a_question_that_has_to_be_answered() {
        let q = current(r#"{"resourceType":"Questionnaire","item":[{"linkId":"b","enableWhen":[{"question":"a","answered":true}]}]}"#, "1.4.0");
        let condition = &q.list("item")[0].list("enableWhen")[0];
        assert_eq!((condition.str_at("operator"), condition.get("answerBoolean").and_then(Node::as_bool)), (Some("exists"), Some(true)));
    }
}
