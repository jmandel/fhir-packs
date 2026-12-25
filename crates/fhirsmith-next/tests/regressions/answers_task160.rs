//! Answers of FHIRsmith 5ae37b26 (sqlite-v2 with upstream 092fc309) that task 160 checked:
//! a code listed in an exclude is left out of an expansion whatever the text filter (#448,
//! tx/workers/expand.js: it was only left out when the code itself matched the filter text).
//! The ISO 4217 and HTTP language changes are tested in tests/finite_providers.rs and
//! src/http.rs.
use fhirsmith_next::{Catalog, engine::execute};
use serde_json::{Value, json};
use std::sync::Arc;

const FRUIT: &str = "urn:test:fruit-160";

fn expand(compose: Value, filter: &str) -> Vec<String> {
    let cs = json!({"resourceType":"CodeSystem","url":FRUIT,"version":"1","status":"active",
        "content":"complete","caseSensitive":true,"concept":[
            {"code":"k1","display":"Red apple"},{"code":"k2","display":"Green apple"},
            {"code":"apple","display":"Apple"},
            {"code":"k3","display":"Pear","designation":[{"language":"de","value":"Birne apple"}]}]});
    let p = json!({"resourceType":"Parameters","parameter":[
        {"name":"valueSet","resource":{"resourceType":"ValueSet","status":"active","compose":compose}},
        {"name":"tx-resource","resource":cs},
        {"name":"filter","valueString":filter}]});
    let catalog = Arc::new(Catalog::load(vec![], vec![]).unwrap());
    let answer = execute(&catalog.view(vec![], &p), "ValueSet", "expand", &p).unwrap();
    answer["expansion"]["contains"]
        .as_array()
        .map(|a| {
            a.iter()
                .map(|c| c["code"].as_str().unwrap().to_owned())
                .collect()
        })
        .unwrap_or_default()
}

#[test]
fn a_listed_exclude_applies_under_a_text_filter() {
    let compose = json!({"include":[{"system":FRUIT}],
        "exclude":[{"system":FRUIT,"concept":[{"code":"k1"},{"code":"k3"}]}]});
    // k1 is found by its display: it is excluded (k3, a designation match, is not searched
    // without a display language)
    assert_eq!(expand(compose.clone(), "apple"), ["apple", "k2"]);
    assert_eq!(expand(compose.clone(), "red"), Vec::<String>::new());
    // found by the code
    assert_eq!(expand(compose, "k"), ["k2"]);
}
