//! `$expand` status warnings for the value set being expanded. FHIRsmith (32e35f4d) reports an
//! experimental value set itself, and an experimental code system it uses, as
//! `warning-experimental`; the value set's own warning comes after the boolean echoes and
//! before `offset` and `count`. The same request sent to FHIRsmith answers with the parameter
//! names asserted here; `ValueSet/languages` (experimental in R4 core) is the packaged case.
use fhirsmith_next::{Catalog, engine::execute};
use serde_json::{Value, json};
use std::sync::Arc;

fn parameters(vs_experimental: bool, cs_experimental: bool) -> Vec<(String, Value)> {
    let catalog = Arc::new(Catalog::load(vec![], vec![]).unwrap());
    let p = json!({"resourceType":"Parameters","parameter":[
        {"name":"tx-resource","resource":{"resourceType":"CodeSystem","url":"urn:test:status-cs",
            "version":"1","status":"active","experimental":cs_experimental,"content":"complete",
            "concept":[{"code":"a"},{"code":"b"},{"code":"c"}]}},
        {"name":"tx-resource","resource":{"resourceType":"ValueSet","url":"urn:test:status-vs",
            "version":"2","status":"active","experimental":vs_experimental,
            "compose":{"include":[{"system":"urn:test:status-cs"}]}}},
        {"name":"url","valueUri":"urn:test:status-vs"},
        {"name":"activeOnly","valueBoolean":true},
        {"name":"count","valueInteger":2}]});
    let out = execute(&catalog.view(vec![], &p), "ValueSet", "expand", &p).unwrap();
    out["expansion"]["parameter"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| {
            let value = e
                .as_object()
                .unwrap()
                .iter()
                .find(|(k, _)| k.starts_with("value"))
                .unwrap()
                .1
                .clone();
            (e["name"].as_str().unwrap().to_owned(), value)
        })
        .collect()
}

fn named(name: &str, value: Value) -> (String, Value) {
    (name.to_owned(), value)
}

#[test]
fn an_experimental_value_set_is_reported_before_offset_and_count() {
    assert_eq!(
        parameters(true, false),
        vec![
            named("activeOnly", json!(true)),
            named("warning-experimental", json!("urn:test:status-vs|2")),
            named("count", json!(2)),
            named("used-codesystem", json!("urn:test:status-cs|1")),
        ]
    );
}

#[test]
fn an_experimental_code_system_is_reported_even_under_an_experimental_value_set() {
    let both = parameters(true, true);
    assert!(both.contains(&named(
        "warning-experimental",
        json!("urn:test:status-vs|2")
    )));
    assert!(both.contains(&named(
        "warning-experimental",
        json!("urn:test:status-cs|1")
    )));
    let neither = parameters(false, false);
    assert!(neither.iter().all(|(name, _)| !name.starts_with("warning")));
}
