//! Task 164: what the edition file already holds is read from it, not derived at start.
//!
//! - RxNorm selections listed FHIRsmith's way are in code byte order, the file's stored
//!   `ix_order` rank (no sort of every code at start).
//! - LOINC CLASSTYPE names come from the file's `value_label` table.
//! - A `$lookup` reads a repeated `property` once.
//! - A reverse `$translate` reads the concepts of all its map hits in one statement.
//!
//! On the pinned fixture editions (`fixtures/` in FHIRSMITH_EDITIONS, tests/common/editions.rs):
//! cargo test --release --test file_first_task164 -- --include-ignored
use crate::common::editions as edition_files;
use fhirsmith_next::{Catalog, engine};
use serde_json::{Value, json};
use std::path::PathBuf;
use std::sync::Arc;

const SCT: &str = "http://snomed.info/sct";
const LOINC: &str = "http://loinc.org";
const RXN: &str = "http://www.nlm.nih.gov/research/umls/rxnorm";

fn edition(file: &str) -> PathBuf {
    edition_files::fixtures_dir().join(format!("{file}.db"))
}
fn run(catalog: &Arc<Catalog>, kind: &str, op: &str, parameters: Value) -> Value {
    let p = json!({"resourceType":"Parameters","parameter":parameters});
    engine::execute(&catalog.view(vec![], &p), kind, op, &p).unwrap()
}
fn expand(catalog: &Arc<Catalog>, include: Value, offset: usize, count: usize) -> Vec<String> {
    let answer = run(
        catalog,
        "ValueSet",
        "expand",
        json!([
            {"name":"valueSet","resource":{"resourceType":"ValueSet","status":"active",
                "url":"http://example.org/fhir/ValueSet/t164","compose":{"include":[include]}}},
            {"name":"offset","valueInteger":offset},
            {"name":"count","valueInteger":count}]),
    );
    answer["expansion"]["contains"]
        .as_array()
        .unwrap_or_else(|| panic!("{answer}"))
        .iter()
        .map(|row| row["code"].as_str().unwrap().to_owned())
        .collect()
}

/// With `fhirsmith_expansion_order` RxNorm pages are in code byte order (FHIRsmith's
/// `ORDER BY RXCUI` on a text column), which is the stored rank of the file: the whole system
/// at three offsets equals its codes sorted as bytes, and a filter page is in that order.
#[test]
#[ignore = "requires the pinned RxNorm fixture"]
fn rxnorm_pages_follow_the_stored_code_rank() {
    let path = edition("rxnorm-03022026-disp");
    let catalog = edition_files::shared_catalog_ordered([&path], true);
    let db =
        rusqlite::Connection::open_with_flags(&path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
            .unwrap();
    let sorted: Vec<String> = db
        // (the concepts in RXNCONSO, which carry SUPPRESS: archive-only ones are not listed)
        .prepare("SELECT code FROM concept c WHERE EXISTS(SELECT 1 FROM literal l JOIN property p ON p.id=l.property_id WHERE l.subject_id=c.id AND p.code='SUPPRESS') ORDER BY CAST(code AS BLOB)")
        .unwrap()
        .query_map([], |r| r.get(0))
        .unwrap()
        .collect::<rusqlite::Result<_>>()
        .unwrap();
    let whole = json!({"system":RXN});
    for offset in [0, 100_000, sorted.len() - 20] {
        assert_eq!(
            expand(&catalog, whole.clone(), offset, 50),
            sorted[offset..(offset + 50).min(sorted.len())],
            "whole RxNorm at {offset}"
        );
    }
    let filtered = expand(
        &catalog,
        json!({"system":RXN,"filter":[{"property":"has_ingredient","op":"=","value":"CUI:161"}]}),
        0,
        2000,
    );
    assert!(filtered.len() > 500, "{} codes", filtered.len());
    assert!(
        filtered
            .windows(2)
            .all(|w| w[0].as_bytes() < w[1].as_bytes()),
        "filter page in code byte order"
    );
}

/// LOINC CLASSTYPE: the class names are the file's `value_label` rows. `$lookup` gives the
/// name as the property's description; `=` takes the name or the code alike.
#[test]
#[ignore = "requires the pinned LOINC fixture"]
fn loinc_class_names_are_the_files_value_labels() {
    let path = edition("loinc-2.83-ko");
    let catalog = edition_files::shared_catalog([&path]);
    let db =
        rusqlite::Connection::open_with_flags(&path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
            .unwrap();
    let labels: Vec<(String, String)> = db
        .prepare("SELECT CAST(v.value AS TEXT),v.display FROM value_label v JOIN property p ON p.id=v.property_id WHERE p.code='CLASSTYPE' ORDER BY v.value")
        .unwrap()
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
        .unwrap()
        .collect::<rusqlite::Result<_>>()
        .unwrap();
    assert_eq!(labels.len(), 4, "{labels:?}");
    // 2345-7 Glucose [Mass/volume] in Serum or Plasma: a laboratory class code
    let looked = run(
        &catalog,
        "CodeSystem",
        "lookup",
        json!([{"name":"system","valueUri":LOINC},{"name":"code","valueCode":"2345-7"},
            {"name":"property","valueCode":"CLASSTYPE"}]),
    );
    let class = looked["parameter"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| {
            p["name"] == "property"
                && p["part"]
                    .as_array()
                    .is_some_and(|parts| parts.iter().any(|q| q["valueCode"] == "CLASSTYPE"))
        })
        .unwrap_or_else(|| panic!("{looked}"));
    let part = |name: &str| {
        class["part"]
            .as_array()
            .unwrap()
            .iter()
            .find(|q| q["name"] == name)
            .cloned()
            .unwrap_or(Value::Null)
    };
    assert_eq!(part("value")["valueString"], "1", "{class}");
    assert_eq!(part("description")["valueString"], labels[0].1.as_str());
    let total = |value: &str| {
        run(
            &catalog,
            "ValueSet",
            "expand",
            json!([{"name":"valueSet","resource":{"resourceType":"ValueSet","status":"active",
                "compose":{"include":[{"system":LOINC,"filter":[
                    {"property":"CLASSTYPE","op":"=","value":value}]}]}}},
                {"name":"count","valueInteger":0}]),
        )["expansion"]["total"]
            .as_u64()
            .unwrap()
    };
    for (code, name) in &labels {
        assert_eq!(total(name), total(code), "{code} {name}");
    }
    assert!(total(&labels[0].1) > 0);
}

/// `$lookup` reads a repeated `property` once (FHIRsmith tx/params.js): 10,000 repeats of
/// one property and one other answer as the two named once.
#[test]
#[ignore = "requires the pinned SNOMED CT International fixture"]
fn lookup_reads_a_repeated_property_once() {
    let catalog = edition_files::shared_catalog([edition("sct-intl-20260701-lo")]);
    let base = || {
        vec![
            json!({"name":"system","valueUri":SCT}),
            json!({"name":"code","valueCode":"22298006"}),
        ]
    };
    let mut once = base();
    once.push(json!({"name":"property","valueCode":"parent"}));
    once.push(json!({"name":"property","valueCode":"inactive"}));
    let mut repeated = base();
    for _ in 0..10_000 {
        repeated.push(json!({"name":"property","valueCode":"parent"}));
    }
    repeated.push(json!({"name":"property","valueCode":"inactive"}));
    repeated.push(json!({"name":"property","valueCode":"parent"}));
    assert_eq!(
        run(&catalog, "CodeSystem", "lookup", Value::Array(repeated)),
        run(&catalog, "CodeSystem", "lookup", Value::Array(once))
    );
}

/// A SNOMED CT code that thirteen LOINC parts map to translates back to all thirteen, each
/// with its display, in code order (the hits' concepts read in one statement).
#[test]
#[ignore = "requires the pinned LOINC fixture"]
fn reverse_translation_reads_every_hit() {
    let path = edition("loinc-2.83-ko");
    let catalog = edition_files::shared_catalog([&path]);
    let db =
        rusqlite::Connection::open_with_flags(&path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
            .unwrap();
    let expected: Vec<(String, String)> = db
        .prepare("SELECT c.code,c.display FROM mapping m JOIN concept c ON c.id=m.concept_id WHERE m.system=?1 AND m.code='87612001' ORDER BY c.code")
        .unwrap()
        .query_map([SCT], |r| Ok((r.get(0)?, r.get(1)?)))
        .unwrap()
        .collect::<rusqlite::Result<_>>()
        .unwrap();
    assert_eq!(expected.len(), 13);
    let out = run(
        &catalog,
        "ConceptMap",
        "translate",
        json!([{"name":"url","valueUri":"http://loinc.org/cm/sct"},
            {"name":"sourceCoding","valueCoding":{"system":SCT,"code":"87612001"}}]),
    );
    let got: Vec<(String, String)> = out["parameter"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|p| p["name"] == "match")
        .map(|m| {
            let coding = &m["part"]
                .as_array()
                .unwrap()
                .iter()
                .find(|q| q["name"] == "concept")
                .unwrap()["valueCoding"];
            (
                coding["code"].as_str().unwrap().to_owned(),
                coding["display"].as_str().unwrap_or("").to_owned(),
            )
        })
        .collect();
    assert_eq!(got, expected, "{out}");
}
