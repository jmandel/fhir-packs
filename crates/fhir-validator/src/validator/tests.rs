//! What Java's lists of messages have in common.

use super::advisor::Standard;
use super::report::Place;
use super::*;
use crate::definitions::StructureDefinition;
use crate::element::Format;
use crate::message::Severity;
use crate::package::Package;
use crate::terminology::parameters::Parameters;
use crate::terminology::NoServer;

fn validator() -> Validator {
    let context = Arc::new(Context::new(Arc::new(Package::default())));
    let terminology = Terminology::new(context.clone(), Arc::new(NoServer), Arc::default(), Parameters::default());
    Validator::new(context, terminology, Settings::default(), Rc::new(Standard::default()), None)
}

fn structure(name: &str) -> Structure {
    let text = format!(r#"{{"resourceType":"StructureDefinition","url":"http://x/{name}","name":"{name}","version":"1"}}"#);
    Arc::new(StructureDefinition::read(crate::json::parse(&text).unwrap(), None))
}

/// `docs/java-bugs/noted-twice`: messages of a resource that a reference leads to are taken again for each
/// of two profiles, and change at their first place too.
#[test]
fn what_is_added_to_a_kept_message_appears_wherever_it_is() {
    let v = validator();
    let mut given = v.messages();
    given.report(Severity::Error, "invalid", Place::from("Organization"), "VALUESET_NO_SYSTEM_WARNING", &[]);
    v.share(&mut given.list);
    let text = given.list[0].text.clone();
    let tried = ["one", "two"].map(|n| (format!("http://x/{n}"), structure(n), given.list.to_vec()));
    let again = v.explained(tried.to_vec());
    v.add_notes_to(&mut given.list);
    let notes = [" (validating against http://x/one|1 [one])", " (validating against http://x/two|1 [two])"];
    assert!(notes.iter().all(|n| given.list[0].text.contains(n)), "{}", given.list[0].text);
    assert_eq!(given.list[0].text.len(), text.len() + notes.concat().len());
    assert_eq!(again.iter().map(|m| &m.text).collect::<Vec<_>>(), [&given.list[0].text; 2]);
    // What was brought up to date already does not get it twice.
    let before = given.list[0].text.clone();
    v.add_notes_to(&mut given.list);
    assert_eq!(given.list[0].text, before);
    // What is added later comes to messages that had been brought up to date before.
    v.explained(vec![("http://x/two".into(), structure("two"), given.list.to_vec())]);
    v.add_notes_to(&mut given.list);
    assert_eq!(given.list[0].text, before + notes[1]);
}

/// Definitions for a test of all places that catch what fails.
fn with_definitions() -> Validator {
    let sd = |name: &str| format!("http://hl7.org/fhir/StructureDefinition/{name}");
    let element = |path: &str, code: &str, more: &str| {
        format!(r#"{{"id":"{path}","path":"{path}","min":0,"max":"1","base":{{"path":"{path}","min":0,"max":"1"}},"type":[{{"code":"{code}"}}]{more}}}"#)
    };
    let structure = |name: &str, kind: &str, elements: &[String]| {
        format!(
            r#"{{"resourceType":"StructureDefinition","url":"{}","name":"{name}","type":"{name}","kind":"{kind}","derivation":"specialization",
            "snapshot":{{"element":[{{"id":"{name}","path":"{name}"}}{}]}}}}"#,
            sd(name),
            elements.iter().map(|e| format!(",{e}")).collect::<String>()
        )
    };
    let attribute = r#","representation":["xmlAttr"]"#;
    let primitive = |name: &str| structure(name, "primitive-type", &[element(&format!("{name}.value"), "http://hl7.org/fhirpath/System.String", attribute)]);
    let coding = |parent: &str| element(&format!("{parent}.code"), "CodeableConcept", "");
    let list = r#""max":"*""#;
    let contained = element("Observation.contained", "Resource", "").replace(r#""max":"1""#, list);
    let targets = format!(r#""code":"Reference","targetProfile":["{}","{}"]"#, sd("vitalspanel"), sd("Observation"));
    let subject = element("Observation.subject", "Reference", "").replace(r#""code":"Reference""#, &targets);
    let text = element("Observation.text", "Narrative", "");
    let observation = structure("Observation", "resource", &[element("Observation.id", "id", ""), text, contained, element("Observation.status", "code", ""), coding("Observation"), subject]);
    let of_profile = |name: &str| format!(r#""url":"{}","name":"{name}""#, sd(name));
    let vital = observation.replace(&of_profile("Observation"), &of_profile("vitalspanel")).replace("specialization", "constraint");
    let string = |path: &str| element(path, "string", "");
    let backbone = |path: &str| element(path, "BackboneElement", "").replace(r#""max":"1""#, list);
    let named = |t: &str, parts: &[&str], names: &[&str]| -> Vec<String> {
        let path = |n: &&str| format!("{t}.{n}");
        parts.iter().map(|p| backbone(&path(p))).chain(names.iter().map(|n| string(&path(n)))).collect()
    };
    let response = [
        named("QuestionnaireResponse", &[], &["questionnaire", "status", "authored"]),
        vec![backbone("QuestionnaireResponse.item")],
        named("QuestionnaireResponse.item", &[], &["linkId", "text"]),
        named("QuestionnaireResponse.item", &["answer"], &["answer.value[x]"]),
    ];
    let report = [named("MeasureReport", &[], &["measure", "status"]), named("MeasureReport", &["group"], &[]), vec![coding("MeasureReport.group")]];
    let map = [named("StructureMap", &["group"], &["group.name"]), named("StructureMap.group", &["rule"], &["rule.name"])];
    let definition = [
        named("StructureDefinition", &[], &["url", "name", "kind", "type", "baseDefinition", "derivation"]),
        vec![backbone("StructureDefinition.differential").replace(list, r#""max":"1""#), backbone("StructureDefinition.differential.element")],
        named("StructureDefinition.differential.element", &[], &["path"]),
    ];
    let all = [
        structure("QuestionnaireResponse", "resource", &response.concat()),
        structure("MeasureReport", "resource", &report.concat()),
        structure("StructureMap", "resource", &map.concat()),
        structure("StructureDefinition", "resource", &definition.concat()),
        structure("BackboneElement", "complex-type", &[]),
        QUESTIONNAIRE.into(),
        MEASURE.into(),
        MEASURE.replace("/m", "/n").replace(r#""group":["#, r#""group":[{"id":"b","code":{"coding":[{"system":"http://x","code":"b"}]}},"#),
        structure("Resource", "resource", &[]),
        structure("Element", "complex-type", &[]),
        structure("Narrative", "complex-type", &[element("Narrative.status", "code", ""), element("Narrative.div", "xhtml", "")]),
        structure("CodeableConcept", "complex-type", &[element("CodeableConcept.coding", "Coding", "").replace(r#""max":"1""#, list)]),
        structure("Coding", "complex-type", &[element("Coding.system", "uri", ""), element("Coding.code", "code", "")]),
        observation,
        structure("Reference", "complex-type", &[element("Reference.reference", "string", "")]),
        vital,
        primitive("code"),
        primitive("id"),
        primitive("string"),
        primitive("uri"),
        primitive("xhtml"),
    ];
    let mut core = Package::default();
    (core.info.id, core.info.version) = ("hl7.fhir.r4.core".into(), "4.0.1".into());
    let mut context = Context::new(Arc::new(core));
    all.iter().for_each(|text| context.add_resource(crate::json::parse(text).unwrap()).unwrap());
    let context = Arc::new(context);
    let terminology = Terminology::new(context.clone(), Arc::new(NoServer), Arc::default(), Parameters::default());
    Validator::new(context, terminology, Settings::default(), Rc::new(Standard::default()), None)
}

const DIV: &str = r#"<div xmlns="http://www.w3.org/1999/xhtml">a</div>"#;

const QUESTIONNAIRE: &str = r#"{"resourceType":"Questionnaire","url":"http://x/q","effectivePeriod":{"start":"2020"},
    "extension":[{"url":"http://hl7.org/fhir/StructureDefinition/targetConstraint","extension":[{"url":"key","valueCode":"a"}]}],
    "item":[{"linkId":"1","type":"string"}]}"#;
const MEASURE: &str = r#"{"resourceType":"Measure","url":"http://x/m","group":[{"id":"a","code":{"coding":[{"system":"http://x","code":"a"}]}}]}"#;

/// Resources with rules of their own, for the parts of which there are places that go on.
const WITH_PARTS: [&str; 5] = [
    r#"{"resourceType":"QuestionnaireResponse","questionnaire":"http://x/q","status":"completed","authored":"2021","item":[{"linkId":"1","answer":[{"valueString":"a"}]}]}"#,
    r#"{"resourceType":"MeasureReport","measure":"http://x/m","group":[{"code":{"coding":[{"system":"http://x","code":"a"}]}}]}"#,
    r#"{"resourceType":"MeasureReport","measure":"http://x/n","group":[{"code":{"coding":[{"system":"http://x","code":"a"}]}}]}"#,
    r#"{"resourceType":"StructureMap","group":[{"name":"g","rule":[{"name":"r"}]}]}"#,
    r#"{"resourceType":"StructureDefinition","url":"http://x/s","name":"S","kind":"resource","type":"Observation","derivation":"constraint",
        "baseDefinition":"http://hl7.org/fhir/StructureDefinition/Observation","differential":{"element":[{"path":"Observation"}]}}"#,
];

/// The same resource in each format whose parser catches what fails, and others in JSON.
fn contents() -> Vec<(String, Format)> {
    let quoted = DIV.replace('"', "\\\"");
    let coding = r#""coding":[{"system":"http://loinc.org","code":"85353-1"}]"#;
    let json = format!(r##"{{"resourceType":"Observation","text":{{"status":"generated","div":"{quoted}"}},"status":"final","code":{{{coding}}},
        "contained":[{{"resourceType":"Observation","id":"a"}}],"subject":{{"reference":"#a"}}}}"##);
    let xml = format!(
        r#"<Observation xmlns="http://hl7.org/fhir"><text><status value="generated"/>{DIV}</text><status value="final"/>
        <code><coding><system value="http://loinc.org"/><code value="85353-1"/></coding></code></Observation>"#
    );
    let turtle = format!(
        r#"@prefix fhir: <http://hl7.org/fhir/> .
        @prefix rdfs: <http://www.w3.org/2000/01/rdf-schema#> .
        <http://x/1> a fhir:Observation ; fhir:nodeRole fhir:treeRoot ; fhir:Observation.text [ fhir:Narrative.div [ fhir:value "{quoted}" ] ] ; fhir:Observation.status [ fhir:value "final" ] ."#
    );
    let line = json.replace('\n', " ");
    let lines = format!("{line}\n{line}\n");
    let others = WITH_PARTS.iter().map(|text| (text.to_string(), Format::Json));
    [(json, Format::Json), (xml, Format::Xml), (turtle, Format::Turtle), (lines, Format::NdJson)].into_iter().chain(others).collect()
}

/// Whatever fails at a place that goes on after it, there is an error that says so: no file passes because a part of it was not checked.
/// Each such place in the source is passed.
#[test]
fn whatever_fails_there_is_an_error_that_says_so() {
    let mut passed = std::collections::BTreeSet::new();
    for (content, format) in contents() {
        let run = |fault| crate::faults::with(fault, || with_definitions().validate_source(&content, format, &[]));
        let (sound, places, _) = run(None);
        let texts = |all: &[ValidationMessage]| all.iter().map(|m| (m.severity, m.text.clone())).collect::<Vec<_>>();
        let sound = format!("{:#?}", texts(&sound.unwrap()));
        assert!(!sound.contains(" to the end: ") && !sound.contains("Fatal"), "{sound}");
        for (i, place) in places.iter().enumerate() {
            let file = place.file().find("src/").map_or(place.file(), |at| &place.file()[at..]);
            passed.insert((file.to_string(), place.line() as usize));
            for late in [false, true] {
                let (result, _, made) = run(Some((i, late)));
                assert!(made);
                let told = texts(&result.unwrap_or_else(|e| panic!("{place} ended {format:?}: {e}")));
                let is_told = told.iter().any(|(severity, text)| severity.is_error() && text.contains(crate::faults::TEXT));
                assert!(is_told, "{place}, late: {late}, {format:?}: {told:#?}");
            }
        }
    }
    let mut there = std::collections::BTreeSet::new();
    let mut folders = vec![std::path::PathBuf::from("src")];
    while let Some(folder) = folders.pop() {
        for path in std::fs::read_dir(folder).unwrap().map(|e| e.unwrap().path()) {
            if path.is_dir() {
                folders.push(path);
                continue;
            }
            let (text, file) = (std::fs::read_to_string(&path).unwrap_or_default(), path.to_str().unwrap());
            let is_call = |line: &str| line.contains("catching(") || line.contains(".go_on_after(");
            // The parsers' own `catching` passes on where it was called.
            let is_other = |line: &str| line.contains("fn ") || line.contains("self.catches(), || read(self)") || line.contains("line.contains(");
            let calls = text.lines().enumerate().filter(|(_, line)| is_call(line) && !is_other(line));
            there.extend(calls.map(|(i, _)| (file.to_string(), i + 1)));
        }
    }
    assert!(there.len() >= 31, "{there:?}");
    assert_eq!(there.difference(&passed).collect::<Vec<_>>(), Vec::<&(String, usize)>::new());
}
