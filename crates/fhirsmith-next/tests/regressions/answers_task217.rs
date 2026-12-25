//! Task 217: SNOMED CT expansion orders as FHIRsmith's provider lists them (upstream
//! tx/cs/cs-snomed.js, tx/workers/expand.js), from the file's facts under
//! `compatibility.isAListsFocusFirst`. `concept generalizes X` (and ECL `> X`, `>> X`) lists X's
//! ancestors level by level from its parents, each concept's parents in the hierarchy links'
//! stored order, a concept where it is first reached (filterGeneralizes; `>>` adds X last). An
//! include of several filters is listed in its first filter's order (expand.js walks `fset[0]`
//! and checks the others), so `is-a X` with `expressions = false` still lists X first. The
//! expected codes are upstream's answers on the same releases. The edition tests run against
//! the pinned editions with cargo test --test answers_task217 -- --ignored
use crate::common::editions as edition_files;
use fhirsmith_next::{Catalog, engine::execute};
use serde_json::{Value, json};
use std::path::PathBuf;
use std::sync::Arc;

const SCT: &str = "http://snomed.info/sct";

fn edition(file: &str) -> PathBuf {
    edition_files::fixtures_dir().join(format!("{file}.db"))
}

fn expand(catalog: &Arc<Catalog>, filters: Value, count: u32) -> Vec<String> {
    let p = json!({"resourceType":"Parameters","parameter":[
        {"name":"valueSet","resource":{"resourceType":"ValueSet","status":"active",
            "compose":{"include":[{"system":SCT,"filter":filters}]}}},
        {"name":"count","valueInteger":count}]});
    let out = execute(&catalog.view(vec![], &p), "ValueSet", "expand", &p).unwrap();
    out["expansion"]["contains"]
        .as_array()
        .map(|a| {
            a.iter()
                .map(|c| c["code"].as_str().unwrap().to_owned())
                .collect()
        })
        .unwrap_or_default()
}

fn filter(property: &str, op: &str, value: &str) -> Value {
    json!({"property":property,"op":op,"value":value})
}

/// 129249002's ancestors: its parent 86273004, then 86273004's parents, and so on (upstream
/// on sct-test-20250909: 86273004, 118292001, 128927009, 71388002, 138875005).
const ANCESTORS: [&str; 5] = [
    "86273004",
    "118292001",
    "128927009",
    "71388002",
    "138875005",
];

#[test]
#[ignore = "requires pinned SNOMED CT test edition"]
fn generalizes_lists_ancestors_level_by_level_in_release_order() {
    let catalog = edition_files::shared_catalog([edition("sct-test-20250909-lo")]);
    let generalizes = filter("concept", "generalizes", "129249002");
    assert_eq!(expand(&catalog, json!([generalizes]), 20), ANCESTORS);
    // (ECL `>` is the same routine; `>>` adds the concept itself last)
    assert_eq!(
        expand(
            &catalog,
            json!([filter("constraint", "=", "> 129249002")]),
            20
        ),
        ANCESTORS
    );
    let mut or_self = ANCESTORS.to_vec();
    or_self.push("129249002");
    assert_eq!(
        expand(
            &catalog,
            json!([filter("constraint", "=", ">> 129249002")]),
            20
        ),
        or_self
    );
    // a second filter that keeps every concept leaves the order as it is
    assert_eq!(
        expand(
            &catalog,
            json!([generalizes, filter("expressions", "=", "false")]),
            20
        ),
        ANCESTORS
    );
}

#[test]
#[ignore = "requires pinned SNOMED CT editions"]
fn is_a_with_expressions_false_lists_the_focus_first() {
    // (upstream on sct-test-20250909 and sct-intl-20260701, count 5)
    for (file, expected) in [
        (
            "sct-test-20250909-lo",
            ["86273004", "8345004", "48635004", "86259008", "129249002"],
        ),
        (
            "sct-intl-20260701-lo",
            ["86273004", "135007", "294002", "647000", "722009"],
        ),
    ] {
        let catalog = edition_files::shared_catalog([edition(file)]);
        let is_a = filter("concept", "is-a", "86273004");
        assert_eq!(expand(&catalog, json!([is_a]), 5), expected, "{file}");
        assert_eq!(
            expand(
                &catalog,
                json!([is_a, filter("expressions", "=", "false")]),
                5
            ),
            expected,
            "{file}"
        );
    }
}
