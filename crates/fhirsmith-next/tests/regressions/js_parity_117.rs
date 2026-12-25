//! Task 117: answers that differed from FHIRsmith's sqlite-v2 build (PR #405 `8357c618`) on the
//! same edition files, each expectation FHIRsmith's answer to the same request (catalog sweep
//! and probes on the replay manifest). Run against the pinned editions with
//! cargo test --test js_parity_117 -- --ignored
use crate::common::editions as edition_files;
use crate::common::fhir::{codes, run};
use fhirsmith_next::Catalog;
use serde_json::{Value, json};
use std::path::PathBuf;
use std::sync::Arc;

const RXNORM: &str = "http://www.nlm.nih.gov/research/umls/rxnorm";
const SCT: &str = "http://snomed.info/sct";
const LOINC: &str = "http://loinc.org";

fn edition_path(file: &str) -> PathBuf {
    let dir = edition_files::fixtures_dir();
    dir.join(format!("{file}.db"))
}

/// An RxNorm filter never selects an archived concept (sqlite-v2 compile.js `domain`): of
/// `concept in 848103,848105,861034` (848103 and 848105 archived) only 861034. (Measured for
/// `$expand`; `$validate-code` of an archived code against such a value set was not compared.)
#[test]
#[ignore = "requires pinned RxNorm edition"]
fn rxnorm_filters_leave_out_archived_concepts() {
    let catalog = edition_files::shared_catalog([edition_path("rxnorm-03022026-disp")]);
    let vs = json!({"resourceType":"ValueSet","status":"active","compose":{"include":[{"system":RXNORM,
        "filter":[{"property":"concept","op":"in","value":"848103,848105,861034"}]}]}});
    let out = run(
        &catalog,
        "ValueSet",
        "expand",
        vec![json!({"name":"valueSet","resource":vs})],
    );
    assert_eq!(codes(&out), ["861034"], "{out}");
}

/// ECL `A MINUS B` is listed in A's order, so `<< X MINUS ...` starts with X (sqlite-v2
/// engine.js _eclOrdered).
#[test]
#[ignore = "requires pinned SNOMED International edition"]
fn ecl_minus_lists_the_left_concept_first() {
    let catalog =
        edition_files::shared_catalog_ordered([edition_path("sct-intl-20260701-lo")], true);
    let vs = json!({"resourceType":"ValueSet","status":"active","compose":{"include":[{"system":SCT,
        "filter":[{"property":"constraint","op":"=","value":"<< 404684003 |Clinical finding| MINUS << 64572001 |Disease|"}]}]}});
    let out = run(
        &catalog,
        "ValueSet",
        "expand",
        vec![
            json!({"name":"valueSet","resource":vs}),
            json!({"name":"count","valueInteger":3}),
        ],
    );
    assert_eq!(codes(&out)[0], "404684003", "{out}");
}

fn lookup(catalog: &Arc<Catalog>, system: &str, code: &str) -> Vec<Value> {
    let out = run(
        catalog,
        "CodeSystem",
        "lookup",
        vec![
            json!({"name":"system","valueUri":system}),
            json!({"name":"code","valueCode":code}),
        ],
    );
    out["parameter"].as_array().unwrap().clone()
}

/// $lookup designation parts in FHIRsmith's order: source, language, use, status, value
/// (tx/workers/lookup.js doLookup).
#[test]
#[ignore = "requires pinned SNOMED International edition"]
fn lookup_designation_parts_in_fhirsmith_order() {
    let catalog = edition_files::shared_catalog([edition_path("sct-intl-20260701-lo")]);
    let params = lookup(&catalog, SCT, "22298006");
    let inactive = params
        .iter()
        .filter(|p| p["name"] == "designation")
        .find(|p| {
            p["part"]
                .as_array()
                .unwrap()
                .iter()
                .any(|x| x["name"] == "status")
        })
        .expect("an inactive designation");
    let names: Vec<&str> = inactive["part"]
        .as_array()
        .unwrap()
        .iter()
        .map(|x| x["name"].as_str().unwrap())
        .collect();
    assert_eq!(names, ["language", "use", "status", "value"]);
}

/// LOINC parent and child properties in the order of their link rows, as FHIRsmith lists them
/// (sqlite-v2 provider.js _loincLookup, orders.js hierarchyOrder): LP14635-4 Glucose.
#[test]
#[ignore = "requires pinned LOINC 2.83 edition"]
fn loinc_lookup_lists_parents_and_children_in_link_order() {
    let catalog = edition_files::shared_catalog([edition_path("loinc-2.83-ko")]);
    let params = lookup(&catalog, LOINC, "LP14635-4");
    let hierarchy: Vec<(String, String)> = params
        .iter()
        .filter(|p| p["name"] == "property")
        .filter_map(|p| {
            let parts = p["part"].as_array().unwrap();
            let code = parts[0]["valueCode"].as_str()?;
            matches!(code, "parent" | "child").then(|| {
                (
                    code.to_owned(),
                    parts[1]["valueCode"].as_str().unwrap().to_owned(),
                )
            })
        })
        .collect();
    let at = |code: &str, value: &str| {
        hierarchy
            .iter()
            .position(|(c, v)| c == code && v == value)
            .unwrap()
    };
    assert_eq!(
        hierarchy[..3],
        [
            ("parent".to_owned(), "LP31399-6".to_owned()),
            ("child".to_owned(), "LP212201-0".to_owned()),
            ("child".to_owned(), "LP385525-3".to_owned())
        ]
    );
    assert_eq!(at("parent", "LP234174-3"), 44);
    assert_eq!(at("parent", "LP65098-3"), 59);
    assert_eq!(at("parent", "LP40317-7"), 62);
    assert_eq!(hierarchy.len(), 64);
}
