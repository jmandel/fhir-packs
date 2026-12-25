//! `$validate-code` against a value set whose compose says `inactive = false` and that imports
//! another value set. FHIRsmith checks an imported value set with its own compose
//! (tx/workers/validate.js: `excludeInactives()` is the checker's own value set's; an include
//! naming only value sets passes the code to their checkers), as `$expand` lists it, and
//! reports "valid but is not active" only where an include of the whole code system leaves the
//! inactive code out (checkConceptSet). Each expectation is the answer of FHIRsmith's sqlite-v2
//! build (PR #405 `8357c618`) to the same request on SNOMED CT 20260701 (code 100005, inactive).
use fhirsmith_next::{Catalog, engine::execute};
use serde_json::{Value, json};
use std::sync::Arc;

const CS: &str = "urn:test:inactive-cs";
const NOT_ACTIVE: &str = "The concept 'old' is valid but is not active";

fn code_system() -> Value {
    json!({"resourceType":"CodeSystem","url":CS,"version":"1","status":"active","content":"complete",
        "property":[{"code":"inactive","uri":"http://hl7.org/fhir/concept-properties#inactive","type":"boolean"}],
        "concept":[{"code":"new","display":"New"},
            {"code":"old","display":"Old","property":[{"code":"inactive","valueBoolean":true}]}]})
}

fn value_set(url: &str, compose: Value) -> Value {
    json!({"resourceType":"ValueSet","url":url,"version":"1","status":"active","compose":compose})
}

fn listed(inactive_false: bool) -> Value {
    let mut compose = json!({"include":[{"system":CS,"concept":[{"code":"new"},{"code":"old"}]}]});
    if inactive_false {
        compose["inactive"] = false.into();
    }
    value_set("urn:test:inner", compose)
}

/// (result, whether the "valid but is not active" issue is reported)
fn validate(outer: Value, inner: Value, code: &str) -> (bool, bool) {
    let catalog = Arc::new(Catalog::load(vec![], vec![]).unwrap());
    let p = json!({"resourceType":"Parameters","parameter":[
        {"name":"url","valueUri":"urn:test:outer"},
        {"name":"coding","valueCoding":{"system":CS,"code":code}},
        {"name":"tx-resource","resource":code_system()},
        {"name":"tx-resource","resource":outer},
        {"name":"tx-resource","resource":inner}]});
    let out = execute(&catalog.view(vec![], &p), "ValueSet", "validate-code", &p).unwrap();
    let param = |name: &str| {
        out["parameter"]
            .as_array()
            .unwrap()
            .iter()
            .find(|p| p["name"] == name)
            .cloned()
            .unwrap_or(Value::Null)
    };
    let issues = param("issues");
    let not_active = issues["resource"]["issue"]
        .as_array()
        .is_some_and(|l| l.iter().any(|i| i["details"]["text"] == NOT_ACTIVE));
    (param("result")["valueBoolean"] == true, not_active)
}

#[test]
fn compose_inactive_false_does_not_reach_into_an_imported_value_set_when_validating() {
    let outer = |compose: Value| value_set("urn:test:outer", compose);
    let import_only = json!({"inactive":false,"include":[{"valueSet":["urn:test:inner"]}]});
    // the outer rule does not apply to the import's codes
    assert_eq!(
        validate(outer(import_only.clone()), listed(false), "old"),
        (true, false)
    );
    assert_eq!(
        validate(outer(import_only.clone()), listed(false), "new"),
        (true, false)
    );
    // the import's own rule does, without the issue (it lists the code)
    assert_eq!(
        validate(outer(import_only), listed(true), "old"),
        (false, false)
    );
    assert_eq!(
        validate(
            outer(json!({"include":[{"valueSet":["urn:test:inner"]}]})),
            listed(true),
            "old"
        ),
        (false, false)
    );
    // an include of the code system itself that also names the import: the outer rule applies
    // to its own codes, the whole code system, so the issue is reported
    let with_system =
        json!({"inactive":false,"include":[{"system":CS,"valueSet":["urn:test:inner"]}]});
    assert_eq!(
        validate(outer(with_system), listed(false), "old"),
        (false, true)
    );
    // the outer value set lists the code itself, or takes the whole code system
    let own_list = json!({"inactive":false,"include":[{"system":CS,"concept":[{"code":"old"}]}]});
    assert_eq!(
        validate(outer(own_list), listed(false), "old"),
        (false, false)
    );
    let whole = json!({"inactive":false,"include":[{"system":CS}]});
    assert_eq!(validate(outer(whole), listed(false), "old"), (false, true));
    // an imported value set of the whole code system with its own rule
    let inner_whole = value_set(
        "urn:test:inner",
        json!({"inactive":false,"include":[{"system":CS}]}),
    );
    assert_eq!(
        validate(
            outer(json!({"include":[{"valueSet":["urn:test:inner"]}]})),
            inner_whole,
            "old"
        ),
        (false, true)
    );
}
