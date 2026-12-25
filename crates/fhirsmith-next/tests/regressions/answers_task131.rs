//! Answers that differed from FHIRsmith (task126/js-merged: #405 with upstream 4c4faac0) in
//! task 131's probe: `$validate-code` messages in the request's language, CodeableConcepts
//! with several codings, CodeSystem `$validate-code` version forms, version rules naming a
//! version the code system lacks, `$expand` echoes and nesting, supplied code systems with
//! the url of installed ones.
use crate::common::fhir::{issues, params_named as param, run};
use fhirsmith_next::{Catalog, engine::execute};
use serde_json::{Value, json};
use std::sync::Arc;

fn result(answer: &Value) -> bool {
    param(answer, "result")[0]["valueBoolean"]
        .as_bool()
        .unwrap()
}

fn message(answer: &Value) -> String {
    param(answer, "message")[0]["valueString"]
        .as_str()
        .unwrap()
        .to_owned()
}

/// Two versions of one code system, a hierarchy with an abstract root, an inactive code.
fn code_systems() -> Vec<Value> {
    let concepts = |extra: &str| {
        json!([
            {"code":"top","display":"Top","property":[{"code":"notSelectable","valueBoolean":true}],
             "concept":[{"code":"a","display":format!("Alpha{extra}")},{"code":"b","display":"Beta"}]},
            {"code":"old","display":"Old","property":[{"code":"inactive","valueBoolean":true}]}])
    };
    let cs = |version: &str, extra: &str| {
        json!({"resourceType":"CodeSystem","url":"urn:test:h","version":version,"status":"active",
            "content":"complete","hierarchyMeaning":"is-a",
            "property":[{"code":"notSelectable","uri":"http://hl7.org/fhir/concept-properties#notSelectable","type":"boolean"},
                        {"code":"inactive","uri":"http://hl7.org/fhir/concept-properties#inactive","type":"boolean"}],
            "concept":concepts(extra)})
    };
    vec![cs("1", ""), cs("2", " 2")]
}

fn catalog() -> Arc<Catalog> {
    Arc::new(Catalog::load(vec![], code_systems()).unwrap())
}

fn coding(code: &str, version: Option<&str>) -> Value {
    let mut c = json!({"system":"urn:test:h","code":code});
    if let Some(v) = version {
        c["version"] = v.into();
    }
    c
}

/// FHIRsmith renders a validation's messages in the request's languages (`__Accept-Language`,
/// translations/Messages_<lang>.properties); the CodeSystem route's own code system not being
/// found stays in English (resolveCodeSystem renders it with no languages).
#[test]
fn validation_messages_are_in_the_language_asked() {
    let catalog = catalog();
    let answer = run(
        &catalog,
        "CodeSystem",
        "validate-code",
        vec![
            json!({"name":"url","valueUri":"urn:test:h"}),
            json!({"name":"version","valueString":"1"}),
            json!({"name":"code","valueCode":"nope"}),
            json!({"name":"__Accept-Language","valueCode":"de"}),
        ],
    );
    assert_eq!(
        message(&answer),
        "Unbekannter Code nope in urn:test:h Version 1"
    );
    // nl after a language with no bundle; English for a language FHIRsmith has no messages in
    let in_dutch = run(
        &catalog,
        "CodeSystem",
        "validate-code",
        vec![
            json!({"name":"url","valueUri":"urn:test:h"}),
            json!({"name":"version","valueString":"1"}),
            json!({"name":"code","valueCode":"nope"}),
            json!({"name":"__Accept-Language","valueCode":"fr;q=0.9, nl;q=0.8"}),
        ],
    );
    assert!(
        message(&in_dutch).starts_with("Onbekende code"),
        "{}",
        message(&in_dutch)
    );
    let unknown = run(
        &catalog,
        "CodeSystem",
        "validate-code",
        vec![
            json!({"name":"url","valueUri":"urn:test:nope"}),
            json!({"name":"code","valueCode":"x"}),
            json!({"name":"__Accept-Language","valueCode":"de"}),
        ],
    );
    assert!(message(&unknown).starts_with("A definition for CodeSystem"));
}

/// A coding in another version than the one CodeSystem `$validate-code` resolves from `url`:
/// checked in the resolved version, the mismatch reported (validate.js makeVsForCS); a
/// `version` that is not there ends the request whatever the coding says.
#[test]
fn code_system_route_checks_a_coding_in_the_version_it_resolved() {
    let catalog = catalog();
    let answer = run(
        &catalog,
        "CodeSystem",
        "validate-code",
        vec![
            json!({"name":"url","valueUri":"urn:test:h"}),
            json!({"name":"version","valueString":"2"}),
            json!({"name":"coding","valueCoding":coding("a", Some("1"))}),
        ],
    );
    assert!(!result(&answer));
    assert_eq!(param(&answer, "version")[0]["valueString"], "2");
    assert_eq!(
        issues(&answer),
        [("error".into(), "VALUESET_VALUE_MISMATCH".into())]
    );
    let unknown = run(
        &catalog,
        "CodeSystem",
        "validate-code",
        vec![
            json!({"name":"url","valueUri":"urn:test:h"}),
            json!({"name":"version","valueString":"9"}),
            json!({"name":"coding","valueCoding":coding("a", Some("1"))}),
        ],
    );
    assert!(!result(&unknown));
    assert_eq!(
        param(&unknown, "x-caused-by-unknown-system")[0]["valueCanonical"],
        "urn:test:h|9"
    );
    // the prepare-error shape: issues first
    assert_eq!(unknown["parameter"][0]["name"], "issues");
}

/// A version rule naming a version the code system lacks: reported while the value set is
/// prepared, then the coding looked up again with no version of its own reported unknown
/// as FHIRsmith's checkCodeableConcept does, emitting both unknown-system markers in order
/// (`urn:test:h|9`, then `urn:test:h`, per upstream FHIRsmith PR #491 / `b35799fc`).
#[test]
fn a_version_rule_to_a_missing_version_is_looked_up_again() {
    let catalog = catalog();
    let answer = run(
        &catalog,
        "ValueSet",
        "validate-code",
        vec![
            json!({"name":"valueSet","resource":{"resourceType":"ValueSet","status":"active",
                "compose":{"include":[{"system":"urn:test:h"}]}}}),
            json!({"name":"system","valueUri":"urn:test:h"}),
            json!({"name":"code","valueCode":"a"}),
            json!({"name":"system-version","valueCanonical":"urn:test:h|9"}),
        ],
    );
    let ids: Vec<String> = issues(&answer).into_iter().map(|(_, id)| id).collect();
    assert_eq!(ids, ["UNKNOWN_CODESYSTEM_VERSION", "UNKNOWN_CODESYSTEM"]);
    let markers: Vec<&str> = answer["parameter"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|p| p["name"].as_str().unwrap().starts_with("x-"))
        .filter_map(|p| p["valueCanonical"].as_str())
        .collect();
    assert_eq!(markers, vec!["urn:test:h|9", "urn:test:h"]);
}

/// CodeableConcepts as checkCodeableConcept checks them: a coding with no code ends the
/// check; an inactive code activeOnly leaves out is information among the codings, and the
/// result is false when anything is an error; one unknown-system marker, named for the result.
#[test]
fn codeable_concepts_are_checked_as_fhirsmith_checks_them() {
    let catalog = catalog();
    let vs = json!({"name":"valueSet","resource":{"resourceType":"ValueSet","url":"urn:test:vs",
        "status":"active","compose":{"include":[{"system":"urn:test:h"}]}}});
    let cc = |codings: Vec<Value>| json!({"name":"codeableConcept","valueCodeableConcept":{"coding":codings}});
    let no_code = run(
        &catalog,
        "ValueSet",
        "validate-code",
        vec![
            vs.clone(),
            cc(vec![json!({"system":"urn:test:h"}), coding("a", None)]),
        ],
    );
    assert!(!result(&no_code));
    assert!(param(&no_code, "code").is_empty());
    let inactive = run(
        &catalog,
        "ValueSet",
        "validate-code",
        vec![
            vs.clone(),
            cc(vec![coding("old", None), coding("a", None)]),
            json!({"name":"activeOnly","valueBoolean":true}),
        ],
    );
    assert!(!result(&inactive));
    assert!(issues(&inactive).contains(&(
        "information".into(),
        "None_of_the_provided_codes_are_in_the_value_set_one".into()
    )));
    let unknown = run(
        &catalog,
        "ValueSet",
        "validate-code",
        vec![
            vs,
            cc(vec![
                coding("a", None),
                coding("nope", None),
                json!({"system":"urn:test:nope","code":"x"}),
            ]),
        ],
    );
    assert!(param(&unknown, "x-unknown-system").is_empty());
    assert_eq!(
        param(&unknown, "x-caused-by-unknown-system")[0]["valueCanonical"],
        "urn:test:nope"
    );
}

/// excludeNotForUI leaves out abstract codes however they are included: in the walk of a
/// whole code system and when listed (expand.js `#passesStatus`).
#[test]
fn exclude_not_for_ui_applies_to_a_whole_code_system() {
    let catalog = catalog();
    let expand = |include: Value| {
        run(
            &catalog,
            "ValueSet",
            "expand",
            vec![
                json!({"name":"valueSet","resource":{"resourceType":"ValueSet","status":"active",
                    "compose":{"include":[include]}}}),
                json!({"name":"excludeNotForUI","valueBoolean":true}),
            ],
        )["expansion"]["total"]
            .clone()
    };
    assert_eq!(expand(json!({"system":"urn:test:h","version":"1"})), 3);
    assert_eq!(
        expand(
            json!({"system":"urn:test:h","version":"1","concept":[{"code":"top"},{"code":"a"}]})
        ),
        1
    );
}

/// Two includes of one code system with versions: reported newest first, as processed; the
/// same version included twice adds codes twice, which FHIRsmith lists flat.
#[test]
fn includes_of_two_versions_are_reported_newest_first() {
    let catalog = catalog();
    let expand = |v1: &str, v2: &str| {
        run(
            &catalog,
            "ValueSet",
            "expand",
            vec![
                json!({"name":"valueSet","resource":{"resourceType":"ValueSet","status":"active",
                "compose":{"include":[{"system":"urn:test:h","version":v1},{"system":"urn:test:h","version":v2}]}}}),
            ],
        )
    };
    let both = expand("1", "2");
    let used: Vec<_> = both["expansion"]["parameter"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|p| p["name"] == "used-codesystem")
        .map(|p| p["valueUri"].as_str().unwrap().to_owned())
        .collect();
    assert_eq!(used, ["urn:test:h|2", "urn:test:h|1"]);
    let twice = expand("1", "1");
    assert!(
        twice["expansion"]["contains"]
            .as_array()
            .unwrap()
            .iter()
            .all(|row| row.get("contains").is_none())
    );
}

/// The display language an expansion echoes is read as FHIRsmith reads it: sorted by quality.
#[test]
fn display_language_is_echoed_sorted_by_quality() {
    let catalog = catalog();
    let answer = run(
        &catalog,
        "ValueSet",
        "expand",
        vec![
            json!({"name":"valueSet","resource":{"resourceType":"ValueSet","status":"active",
                "compose":{"include":[{"system":"urn:test:h","version":"1"}]}}}),
            json!({"name":"displayLanguage","valueCode":"fr;q=0.4,de;q=0.9"}),
        ],
    );
    let echoed = answer["expansion"]["parameter"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["name"] == "displayLanguage")
        .unwrap()["valueCode"]
        .clone();
    assert_eq!(echoed, "de;q=0.9,fr;q=0.4");
}

/// A supplied code system that is not complete, with the url and version of an installed
/// one, does not stand in for it (worker.js findCodeSystem); a complete one does.
#[test]
fn a_supplied_fragment_does_not_shadow_an_installed_code_system() {
    let catalog = catalog();
    let supplied = |content: &str| {
        json!({"name":"tx-resource","resource":{"resourceType":"CodeSystem","url":"urn:test:h",
            "version":"1","status":"active","content":content,
            "concept":[{"code":"x","display":"Supplied"}]}})
    };
    let check = |content: &str| {
        result(&run(
            &catalog,
            "CodeSystem",
            "validate-code",
            vec![
                json!({"name":"url","valueUri":"urn:test:h"}),
                json!({"name":"version","valueString":"1"}),
                json!({"name":"code","valueCode":"x"}),
                supplied(content),
            ],
        ))
    };
    assert!(!check("fragment"));
    assert!(check("complete"));
}

/// A `valueSet` parameter that is not a resource is none (expand.js reads `.resource` only).
#[test]
fn a_value_set_parameter_of_another_type_is_no_value_set() {
    let catalog = catalog();
    let p = json!({"resourceType":"Parameters","parameter":[
        {"name":"valueSet","valueString":"urn:test:vs"}]});
    let error = execute(&catalog.view(vec![], &p), "ValueSet", "expand", &p).unwrap_err();
    assert_eq!(
        error.outcome()["issue"][0]["diagnostics"],
        "Must provide either a ValueSet resource or a url parameter"
    );
}
