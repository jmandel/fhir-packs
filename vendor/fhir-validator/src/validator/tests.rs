//! What Java's lists of messages have in common.

use super::advisor::Standard;
use super::report::Place;
use super::*;
use crate::definitions::StructureDefinition;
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
}

#[test]
fn independent_reports_keep_expressions_but_repeat_deprecation_notices() {
    use crate::element::Format;
    let mut context = crate::parse_xml::tests::context();
    crate::parse_xml::tests::add_type(&mut context, "resource", "Other", &[("Other.name", "string", "")]);
    let context = Arc::new(context);
    let tx = Terminology::new(context.clone(), Arc::new(NoServer), Arc::default(), Parameters::default());
    let v = Validator::new(context, tx, Settings::default(), Rc::new(Standard::default()), None);
    let deprecated = Arc::new(StructureDefinition::read(crate::json::parse(r#"{
        "resourceType":"StructureDefinition","url":"http://example.org/old",
        "extension":[{"url":"http://hl7.org/fhir/StructureDefinition/structuredefinition-standards-status","valueCode":"deprecated"}]
    }"#).unwrap(), None));
    let expression = v.parse("name.exists()").unwrap();
    for name in ["Thing", "Other", "Thing"] {
        v.reset_report();
        let profile = v.find_profile(name, None).unwrap();
        let input = format!(r#"{{"resourceType":"{name}"}}"#);
        let tree = v.parse_source(&input, Format::Json, None).unwrap().0.unwrap();
        v.validate_source(&input, Format::Json, &[profile]).unwrap();
        let root = El::root(tree);
        let mut messages = v.messages();
        for _ in 0..2 {
            v.check_definition_status(&mut messages, &root, name, &deprecated, "extension").unwrap();
        }
        assert_eq!(messages.list.len(), 1);
        assert!(Rc::ptr_eq(&expression, &v.parse("name.exists()").unwrap()));
    }
}
