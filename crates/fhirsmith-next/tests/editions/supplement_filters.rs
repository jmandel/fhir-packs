//! A filter on a property a supplement declares, over a native edition: the supplement's
//! codes with a matching value, or (when the edition has the property) the edition's own
//! codes with the supplement's values ignored, as FHIRsmith (supplement-filters.js
//! `supplementFilter`); a negative filter complements its positive selection, and the
//! answer is the same whether the supplement is installed on disk, installed in memory or
//! supplied with the request.
//!
//! The expected pages are built from the edition's own pages without the supplement, so
//! the test states the meaning, not the implementation.
use crate::common::synthetic_snomed as synthetic;
use fhirsmith_next::{Catalog, View};
use serde_json::{Value, json};
use std::collections::HashSet;
use std::sync::Arc;
use synthetic::{ACTIVE, ATTRIBUTE, SCT, TARGETS, TOTAL, build, code};

const URL: &str = "urn:test:review";
/// A code the edition does not have.
const UNKNOWN: &str = "1000000000";

/// Every 40th concept, active and inactive (1,531 concepts, so the installed copy is kept on
/// disk), and one unknown code. Every fourth is `draft`, the rest `approved`; those in
/// 30,001-30,400 (outside every attribute range) also get the attribute value 201.
fn supplement() -> Value {
    let mut concepts: Vec<Value> = (1..=TOTAL)
        .step_by(40)
        .enumerate()
        .map(|(i, id)| {
            let mut props = vec![
                json!({"code":"review","valueCode":if i % 4 == 0 {"draft"} else {"approved"}}),
            ];
            if (30_001..=30_400).contains(&id) {
                props.push(json!({"code":ATTRIBUTE,"valueCode":code(TARGETS[0].0)}));
            }
            json!({"code":code(id),"property":props})
        })
        .collect();
    concepts.push(json!({"code":UNKNOWN,"property":[{"code":"review","valueCode":"draft"}]}));
    json!({"resourceType":"CodeSystem","url":URL,"version":"1","status":"active",
        "content":"supplement","supplements":SCT,
        "property":[{"code":"review","type":"code"},{"code":ATTRIBUTE,"type":"code"}],
        "concept":concepts})
}

fn f(k: &str, op: &str, v: &str) -> Value {
    json!({"property":k,"op":op,"value":v})
}

fn all(view: &View, filters: &[Value]) -> Vec<String> {
    let p = view
        .page(SCT, None, filters, false, None, 0, usize::MAX)
        .unwrap();
    assert_eq!(p.total, p.codes.len());
    p.codes
}

#[test]
fn supplement_property_filters_over_an_edition_agree_in_every_supply_mode() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("invented-sct.db");
    build(&path);
    let supp = supplement();
    let params = json!({"resourceType":"Parameters","parameter":[{"name":"useSupplement","valueCanonical":URL}]});
    let index = dir.path().join("index");
    let on_disk = Arc::new(
        Catalog::load_with_indexes(vec![path.clone()], vec![supp.clone()], Some(&index)).unwrap(),
    );
    assert!(
        std::fs::read_dir(&index).unwrap().count() > 0,
        "no on-disk index"
    );
    let in_memory = Arc::new(Catalog::load(vec![path.clone()], vec![supp.clone()]).unwrap());
    let plain = Arc::new(Catalog::load(vec![path], vec![]).unwrap());
    let views = [
        ("installed on disk", on_disk.view(vec![], &params)),
        ("installed in memory", in_memory.view(vec![], &params)),
        ("with the request", plain.view(vec![supp.clone()], &params)),
    ];
    let base = plain.view(vec![], &json!({"resourceType":"Parameters"}));

    // Expected answers from the edition alone. A whole SNOMED CT edition lists its active
    // concepts; a filter that selects the supplement's codes lists them active or not, as
    // FHIRsmith (tx/workers/expand.js #supplementFilterConcepts), but not its unknown code.
    let whole = all(&base, &[]);
    assert_eq!(whole.len(), ACTIVE as usize);
    let ids: Vec<u32> = (1..=TOTAL).step_by(40).collect();
    assert!(ids.iter().any(|id| *id > ACTIVE));
    let tagged = |pick: &dyn Fn(usize, u32) -> bool| -> Vec<String> {
        ids.iter()
            .enumerate()
            .filter(|(i, id)| pick(*i, **id))
            .map(|(_, id)| code(*id))
            .collect()
    };
    let draft = tagged(&|i, _| i % 4 == 0);
    let reviewed = tagged(&|_, _| true);
    let without = |gone: &[String]| -> Vec<String> {
        let gone: HashSet<&String> = gone.iter().collect();
        whole
            .iter()
            .filter(|c| !gone.contains(c))
            .cloned()
            .collect()
    };
    let attribute = f(ATTRIBUTE, "=", &code(TARGETS[0].0));
    let own = all(&base, std::slice::from_ref(&attribute));
    assert_eq!(own.len(), TARGETS[0].1.clone().count());
    let added = tagged(&|_, id| (30_001..=30_400).contains(&id));
    assert_eq!(added.len(), 10);
    assert!(added.iter().all(|c| !own.contains(c)));
    // (an attribute filter takes `=` only: spec section 11 row 8, as FHIRsmith)
    assert!(
        base.page(
            SCT,
            None,
            &[f(ATTRIBUTE, "not-in", &code(TARGETS[0].0))],
            false,
            None,
            0,
            1
        )
        .is_err()
    );

    let cases: Vec<(Value, Vec<String>)> = vec![
        (f("review", "=", "draft"), draft.clone()),
        (f("review", "in", "draft,retired"), draft.clone()),
        (f("review", "regex", "dr.*"), draft.clone()),
        (f("review", "exists", "true"), reviewed.clone()),
        (
            f("review", "not-in", "approved"),
            without(&tagged(&|i, _| i % 4 != 0)),
        ),
        (f("review", "exists", "false"), without(&reviewed)),
        (attribute.clone(), own.clone()),
    ];
    for (filter, expected) in &cases {
        for (mode, view) in &views {
            assert_eq!(
                &all(view, std::slice::from_ref(filter)),
                expected,
                "{mode}: {filter}"
            );
            // A page out of the middle has the whole selection's total.
            let p = view
                .page(SCT, None, std::slice::from_ref(filter), false, None, 7, 5)
                .unwrap();
            assert_eq!(p.total, expected.len(), "{mode}: {filter}");
            assert_eq!(
                p.codes,
                expected.iter().skip(7).take(5).cloned().collect::<Vec<_>>()
            );
        }
    }
    // A filter of the code system's own and a supplement filter: the code system's filter
    // gives the order and the supplement filter is checked (FHIRsmith tx/workers/expand.js
    // includeCodes walks `baseFilters`, #passesSupplementFilters tests each code).
    let both = [attribute, f("review", "=", "draft")];
    let draft_set: HashSet<&String> = draft.iter().collect();
    let expected: Vec<String> = own
        .iter()
        .filter(|c| draft_set.contains(c))
        .cloned()
        .collect();
    assert!(!expected.is_empty());
    for (mode, view) in &views {
        assert_eq!(all(view, &both), expected, "{mode}: both");
    }
}

#[test]
fn a_lookup_of_an_edition_code_lists_the_supplement_property() {
    // FHIRsmith's lookup lists the properties the supplements in use give the code after the
    // provider's own, whatever the provider (lookup.js supplementProperties, A12).
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("invented-sct.db");
    build(&path);
    let catalog = Arc::new(Catalog::load(vec![path], vec![supplement()]).unwrap());
    let p = json!({"resourceType":"Parameters","parameter":[
        {"name":"useSupplement","valueCanonical":URL},
        {"name":"system","valueUri":SCT},{"name":"code","valueCode":code(1)},
        {"name":"property","valueCode":"review"}]});
    let r = fhirsmith_next::engine::execute(&catalog.view(vec![], &p), "CodeSystem", "lookup", &p)
        .unwrap();
    let names: Vec<&Value> = r["parameter"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|x| x["name"] == "property")
        .flat_map(|x| x["part"].as_array().unwrap())
        .filter(|x| x["name"] == "code")
        .collect();
    assert!(names.iter().any(|x| x["valueCode"] == "review"), "{r}");
    assert_eq!(
        catalog
            .view(vec![], &p)
            .lookup(SCT, None, &code(1))
            .unwrap()
            .unwrap()["property"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|x| x["code"] == "review")
            .count(),
        1
    );
}
