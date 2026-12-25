//! Paging a whole code system whose hierarchy is carried by properties (v3-ActCode's
//! `subsumedBy`). With `fhirsmith_expansion_order` on, the pages follow FHIRsmith's walk:
//! concepts without a parent in written order, each followed by its children, every concept
//! once. FHIRsmith (32e35f4d) answers the same request with the codes asserted here. With the
//! setting off the pages follow the order the concepts are written in.
use fhirsmith_next::{Catalog, engine::execute};
use serde_json::{Value, json};
use std::sync::Arc;

fn pages(fhirsmith_order: bool) -> Vec<String> {
    let catalog = Arc::new(
        Catalog::load(vec![], vec![])
            .unwrap()
            .with_fhirsmith_expansion_order(fhirsmith_order),
    );
    let mut codes = vec![];
    for offset in [0, 3, 6] {
        let p = json!({"resourceType":"Parameters","parameter":[
            {"name":"tx-resource","resource":{"resourceType":"CodeSystem","url":"urn:test:walk-cs",
                "version":"1","status":"active","content":"complete","caseSensitive":true,
                "property":[
                    {"code":"subsumedBy","uri":"http://hl7.org/fhir/concept-properties#parent","type":"code"},
                    {"code":"has","uri":"http://hl7.org/fhir/concept-properties#child","type":"code"},
                    {"code":"note","type":"code"}],
                "concept":[
                    {"code":"leaf1","property":[{"code":"subsumedBy","valueCode":"top2"}]},
                    {"code":"top1","property":[{"code":"has","valueCode":"late"}]},
                    {"code":"mid","property":[{"code":"subsumedBy","valueCode":"top1"},
                        {"code":"subsumedBy","valueCode":"top2"}]},
                    {"code":"top2","concept":[{"code":"nested"}]},
                    {"code":"leaf2","property":[{"code":"subsumedBy","valueCode":"mid"},
                        {"code":"note","valueCode":"top1"}]},
                    {"code":"late"},
                    {"code":"leaf3","property":[{"code":"parent","valueCode":"top1"}]},
                    {"code":"alone"}]}},
            {"name":"tx-resource","resource":{"resourceType":"ValueSet","url":"urn:test:walk-vs",
                "version":"1","status":"active",
                "compose":{"include":[{"system":"urn:test:walk-cs"}]}}},
            {"name":"url","valueUri":"urn:test:walk-vs"},
            {"name":"offset","valueInteger":offset},
            {"name":"count","valueInteger":3}]});
        let out: Value = execute(&catalog.view(vec![], &p), "ValueSet", "expand", &p).unwrap();
        assert_eq!(out["expansion"]["total"], 9);
        let page = out["expansion"]["contains"].as_array().unwrap();
        assert_eq!(page.len(), 3);
        codes.extend(page.iter().map(|c| c["code"].as_str().unwrap().to_owned()));
    }
    codes
}

#[test]
fn pages_follow_the_fhirsmith_walk_when_the_setting_is_on() {
    assert_eq!(
        pages(true),
        [
            "top1", "late", "mid", "leaf2", "leaf3", "top2", "leaf1", "nested", "alone"
        ]
    );
}

#[test]
fn pages_follow_written_order_when_the_setting_is_off() {
    assert_eq!(
        pages(false),
        [
            "leaf1", "top1", "mid", "top2", "nested", "leaf2", "late", "leaf3", "alone"
        ]
    );
}
