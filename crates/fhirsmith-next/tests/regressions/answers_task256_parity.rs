//! Task 256 Track #3 — permanent deterministic regression tests for Rust reader,
//! engine, and parameter-policy parity fixes uncovered by JS-vs-Rust importer
//! cross-comparison and post-fix PR #489 (`f072bd4b` + `604b9c39`) `tx-fuzz` sweeps:
//!
//! 1. **Meta `codeLink` validation in `Reading::read` & `file_facts::KNOWN_KEYS`**
//!    (`src/edition/file_facts.rs`, `src/edition/reading.rs`): PR #489 JS emits
//!    `codeLink` (URL template containing `{code}`) in LOINC and RxNorm editions;
//!    accept valid templates, reject missing `{code}` or non-string values.
//! 2. **R3/R4 `$translate` `match.part` order on implicit SNOMED association maps**
//!    (`src/engine/translate.rs`): emit `equivalence` BEFORE `originMap`/`source`
//!    on R3 and R4 (matching PR #489 `f072bd4b`), and emit `relationship` only on R5.
//! 3. **SNOMED primitive `normalForm` defining-attribute order** (`src/edition/expression.rs`):
//!    order primitive defining links by `(property_id, group_id, target_id)` and preserve
//!    first-seen group insertion order (matching JS `store.js:linksFrom` +
//!    `expressions.js:addDefiningAttributes`).
//! 4. **SNOMED `$validate-code` prefers active Synonym over FSN fallback when no
//!    language refset marks a preferred synonym** (`src/engine/validate.rs`): matches
//!    `tx/sqlite-v2/snomed.js` `_designations(..., significantOnly=false)` +
//!    `tx/library/designations.js` `preferredDesignation`.
//! 5. **R5 `$expand` accepts JSON `-0` for `count` and `offset` `valueInteger`**
//!    (`src/http/params.rs`, `src/parameter_policy.rs`): normalizes JSON `-0` to `0`
//!    while still rejecting non-integer JSON floats (`1.5e1`, `1.5`).
//! 6. **Whole-system UCUM `$expand` emits `contained` `OperationOutcome` warnings**
//!    (`src/engine/expand.rs`): when `ucum-common` lists invalid UCUM codes (as in FHIR
//!    STU3 `ValueSet-ucum-common.json`), emits `VALUESET_EXPANSION_INCLUDE_UNKNOWN_CODE`
//!    warnings matching `tx/workers/expand.js:1442-1448`.

use fhirsmith_next::{
    Catalog,
    edition::{file_facts, reading::Reading},
    engine::execute_release,
    release::Release,
};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;

const SCT: &str = "http://snomed.info/sct";
const UCUM: &str = "http://unitsofmeasure.org";
const UCUM_COMMON: &str = "http://hl7.org/fhir/ValueSet/ucum-common";

fn editions_dir() -> PathBuf {
    crate::common::editions::edition_dir()
}

use crate::common::fhir::param;

#[test]
fn t256_code_link_meta_known_and_validated() {
    assert!(file_facts::is_known_key("codeLink"));

    let mut meta = HashMap::new();
    meta.insert(
        "codeLink".to_string(),
        json!("https://loinc.org/{code}/").to_string(),
    );
    let r = Reading::read(&meta).expect("valid codeLink accepted");
    assert_eq!(r.code_link.as_deref(), Some("https://loinc.org/{code}/"));

    // Missing `{code}` placeholder must be rejected
    meta.insert(
        "codeLink".to_string(),
        json!("https://loinc.org/static").to_string(),
    );
    let err = Reading::read(&meta).unwrap_err();
    assert!(err.contains("codeLink") && err.contains("{code}"), "{err}");

    // Non-string value must be rejected
    meta.insert("codeLink".to_string(), "42".to_string());
    let err = Reading::read(&meta).unwrap_err();
    assert!(err.contains("codeLink"), "{err}");
}

#[test]
fn t256_r5_expand_accepts_negative_zero_rejects_floats() {
    let cs = json!({
        "resourceType": "CodeSystem",
        "url": "http://example.org/cs/g",
        "version": "1.0",
        "status": "active",
        "content": "complete",
        "concept": [{"code": "a", "display": "Alpha"}, {"code": "b", "display": "Beta"}]
    });
    let vs = json!({
        "resourceType": "ValueSet",
        "url": "http://example.org/vs/g",
        "status": "active",
        "compose": {"include": [{"system": "http://example.org/cs/g"}]}
    });
    let catalog = Arc::new(Catalog::load(vec![], vec![cs, vs]).unwrap());

    // Parse raw JSON with `-0` directly so serde_json stores `f64(-0.0)`
    let raw_neg_zero: Value = serde_json::from_str(
        r#"{"resourceType":"Parameters","parameter":[{"name":"url","valueUri":"http://example.org/vs/g"},{"name":"count","valueInteger":-0},{"name":"offset","valueInteger":-0}]}"#,
    )
    .unwrap();
    let view = catalog.view(vec![], &raw_neg_zero);
    let out = execute_release(Release::R5, &view, "ValueSet", "expand", &raw_neg_zero)
        .expect("R5 expand must accept JSON -0 for count/offset valueInteger");
    assert_eq!(out["expansion"]["total"], 2);

    // Non-integer floats 1.5 / 1.5e1 / 0.0 must still be rejected on R5
    for bad in ["1.5", "1.5e1", "0.0"] {
        let raw_bad: Value = serde_json::from_str(&format!(
            r#"{{"resourceType":"Parameters","parameter":[{{"name":"url","valueUri":"http://example.org/vs/g"}},{{"name":"count","valueInteger":{bad}}}]}}"#
        ))
        .unwrap();
        let view = catalog.view(vec![], &raw_bad);
        let err = execute_release(Release::R5, &view, "ValueSet", "expand", &raw_bad)
            .expect_err(&format!("R5 expand must reject {bad}"));
        assert_eq!(err.status, 400);
    }
}

#[test]
fn t256_ucum_whole_system_expand_reports_invalid_common_codes() {
    // Synthetic ucum-common modeled on FHIR STU3's ValueSet-ucum-common.json
    // containing both valid UCUM units and invalid codes (`[M'U]`, `[ppt]`).
    let common = json!({
        "resourceType": "ValueSet",
        "url": UCUM_COMMON,
        "status": "draft",
        "compose": {
            "include": [{
                "system": UCUM,
                "concept": [
                    {"code": "mg", "display": "milligram"},
                    {"code": "[M'U]", "display": "bad unit 1"},
                    {"code": "mL", "display": "milliliter"},
                    {"code": "[ppt]", "display": "bad unit 2"}
                ]
            }]
        }
    });
    let catalog = Arc::new(Catalog::load(vec![], vec![common]).unwrap());
    let req = json!({
        "resourceType": "Parameters",
        "parameter": [
            {
                "name": "valueSet",
                "resource": {
                    "resourceType": "ValueSet",
                    "url": "urn:test:ucum-whole",
                    "status": "active",
                    "compose": {
                        "include": [{"system": UCUM}]
                    }
                }
            },
            {"name": "count", "valueInteger": 15}
        ]
    });
    let view = catalog.view(vec![], &req);
    let out = execute_release(Release::R3, &view, "ValueSet", "expand", &req).unwrap();

    // Valid codes expanded, invalid codes omitted
    let codes: Vec<&str> = out["expansion"]["contains"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|c| c["code"].as_str())
        .collect();
    assert_eq!(codes, vec!["mg", "mL"]);

    // Contained OperationOutcome warns about `[M'U]` and `[ppt]`
    let contained = out["contained"]
        .as_array()
        .expect("contained OperationOutcome expected for invalid ucum-common codes");
    assert_eq!(contained.len(), 1);
    assert_eq!(contained[0]["resourceType"], "OperationOutcome");
    let issues = contained[0]["issue"].as_array().unwrap();
    assert_eq!(issues.len(), 2);
    let texts: Vec<&str> = issues
        .iter()
        .filter_map(|i| i["details"]["text"].as_str())
        .collect();
    assert!(texts[0].contains("[M'U]"), "{texts:?}");
    assert!(texts[1].contains("[ppt]"), "{texts:?}");
    for issue in issues {
        assert_eq!(
            issue["extension"][0]["valueString"],
            "VALUESET_EXPANSION_INCLUDE_UNKNOWN_CODE"
        );
    }
    // expansion.extension includes expansion-issue reference to #oo1
    let exts = out["expansion"]["extension"].as_array().unwrap();
    assert!(
        exts.iter().any(|e| {
            e["url"] == "http://hl7.org/fhir/StructureDefinition/valueset-expansion-issue"
                || e["valueReference"]["reference"] == "#oo1"
        }),
        "expected expansion-issue extension referencing #oo1: {exts:?}"
    );
}

#[test]
fn t256_snomed_implicit_translate_part_order_r3_r4_r5() {
    let intl = editions_dir().join("sct-intl-20260701-t1.db");
    if !intl.is_file() {
        return;
    }
    let catalog = crate::common::editions::shared_catalog([intl]);
    let req = json!({
        "resourceType": "Parameters",
        "parameter": [
            {"name": "url", "valueUri": "http://snomed.info/sct?fhir_cm=900000000000527005"},
            {"name": "system", "valueUri": SCT},
            {"name": "version", "valueString": "http://snomed.info/sct/900000000000207008/version/20260701"},
            {"name": "code", "valueCode": "1224003"},
            {"name": "target", "valueUri": "http://snomed.info/sct?fhir_vs"}
        ]
    });

    for release in [Release::R3, Release::R4] {
        let view = catalog.view(vec![], &req);
        let out = execute_release(release, &view, "ConceptMap", "translate", &req).unwrap();
        let m = param(&out, "match").expect("match expected");
        let names: Vec<&str> = m["part"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|p| p["name"].as_str())
            .collect();
        assert_eq!(
            names,
            vec![
                "concept",
                "sourceConcept",
                "equivalence",
                "originMap",
                "source"
            ],
            "{release:?}: equivalence must precede originMap/source"
        );
    }

    let view = catalog.view(vec![], &req);
    let out_r5 = execute_release(Release::R5, &view, "ConceptMap", "translate", &req).unwrap();
    let m5 = param(&out_r5, "match").expect("match expected on R5");
    let names_r5: Vec<&str> = m5["part"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|p| p["name"].as_str())
        .collect();
    assert_eq!(
        names_r5,
        vec!["concept", "sourceConcept", "relationship", "originMap"]
    );
}

#[test]
fn t256_snomed_uk_normal_form_order_and_validate_code_synonym_fallback() {
    let uk = editions_dir().join("sct-uk-20230412-t1.db");
    if !uk.is_file() {
        return;
    }
    let catalog = crate::common::editions::shared_catalog([uk]);

    // 1. Primitive normalForm defining-attribute ordering (1479911000001109 -> 165011000001101):
    // Paracetamol (387517004, target_id 89949) precedes Codeine phosphate (261000, target_id 99262).
    let lk_req = json!({
        "resourceType": "Parameters",
        "parameter": [
            {"name": "system", "valueUri": SCT},
            {"name": "version", "valueString": "http://snomed.info/sct/83821000000107/version/20230412"},
            {"name": "code", "valueCode": "1479911000001109"},
            {"name": "property", "valueCode": "normalForm"}
        ]
    });
    let view = catalog.view(vec![], &lk_req);
    let lk_out = execute_release(Release::R4, &view, "CodeSystem", "lookup", &lk_req).unwrap();
    let nf = lk_out["parameter"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["name"] == "property" && p["part"][0]["valueCode"] == "normalForm")
        .and_then(|p| p["part"][1]["valueString"].as_str())
        .expect("normalForm property");
    let pos_para = nf
        .find("10362801000001104|Has specific active ingredient (attribute)|=387517004|Paracetamol (substance)|")
        .expect("Paracetamol refinement in normalForm");
    let pos_cod = nf
        .find("10362801000001104|Has specific active ingredient (attribute)|=(261000|Codeine phosphate (substance)|")
        .expect("Codeine phosphate refinement in normalForm");
    assert!(
        pos_para < pos_cod,
        "Paracetamol (lower target_id) must precede Codeine phosphate in normalForm: {nf}"
    );

    // 2. $validate-code on 248169000 (no preferred language refset -> concept.display is FSN):
    // must return active synonym "Facial profile normal", not FSN "Facial profile normal (finding)".
    let val_req = json!({
        "resourceType": "Parameters",
        "parameter": [
            {"name": "url", "valueUri": SCT},
            {"name": "version", "valueString": "http://snomed.info/sct/83821000000107/version/20230412"},
            {"name": "code", "valueCode": "248169000"},
            {"name": "displayLanguage", "valueCode": "en-GB"},
            {"name": "display", "valueString": "Facial profile normal (finding)"}
        ]
    });
    let view = catalog.view(vec![], &val_req);
    let val_out =
        execute_release(Release::R4, &view, "CodeSystem", "validate-code", &val_req).unwrap();
    assert_eq!(param(&val_out, "result").unwrap()["valueBoolean"], true);
    assert_eq!(
        param(&val_out, "display").unwrap()["valueString"],
        "Facial profile normal"
    );
}
