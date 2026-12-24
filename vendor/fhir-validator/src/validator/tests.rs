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
