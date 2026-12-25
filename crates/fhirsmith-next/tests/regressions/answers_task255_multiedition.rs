//! Task 255 Frontier 3 — permanent deterministic regression tests for every Rust bug uncovered
//! by deep multi-edition (`mev`) differential fuzzing against PR #489 `sqlite-v2` JS:
//!
//! 1. **SCG `$subsumes` with valid concept-model attribute absent from `property` table**
//!    (`src/edition/expression.rs:580,748`): `373873005` vs `373873005:1142139005=#1` on
//!    `sct-intl-20240801.db` (where `1142139005` is a valid descendant of `410662002` but has
//!    no rows in `property`) must return `outcome = "subsumes"` instead of `422 cannot-determine`.
//! 2. **`conceptMap` parameter not indexed as an additional resource**
//!    (`src/catalog.rs`, `src/http/params.rs`, `src/http/uploads.rs`): matching
//!    `tx/workers/worker.js` `collectSuppliedResources`, only `tx-resource`, `valueSet`, and
//!    `codeSystem` are collected as additional resources; an inline `conceptMap` parameter must
//!    not leak into `applicable_concept_maps` discovery.
//! 3. **SNOMED dialect & same-text localized designations on `$expand` (`includeDesignations=true`)**
//!    (`src/catalog/supplements.rs`, `src/engine/expand.rs`):
//!    - 3A: When `fact.dialect_display` switches display (e.g. `en-GB` on `4783006` in
//!      `sct-intl-20260701`), set `localized_designation` so the base `en-US`
//!      `preferredForLanguage` designation is emitted and the chosen `en-GB` designation is omitted.
//!    - 3B: When a requested non-base language designation matches whose text equals the base
//!      display (e.g. `de` `"Diabetes mellitus"` on `73211009` in `sct-ch-20260607`, or `uz`
//!      `"1+"` on `LA11841-6` with `loinc-supplement-uz`), omit the chosen localized designation
//!      (`t !== pref`) and keep the base `preferredForLanguage` designation.
//! 4. **`Shape::Both` literal property sort order in `$lookup`** (`src/edition/facts.rs`):
//!    A `Shape::Both` property read from the `literal` table (e.g. `1142139005` in
//!    `sct-uk-20261021.db`) must sort with `kind = 1` (literals) in `order.literals` order
//!    (`1142135004`, `1142136003`, `1142139005`) rather than `kind = 0` (links).
//! 5. **SNOMED `$lookup` prefers active Synonym over FSN fallback** (`src/engine/lookup.rs`):
//!    When `concept.display` fell back to FSN because a concept lacks language-refset
//!    acceptability rows (e.g. `sct-uk-20230412.db` `1000001000004108`, `1479911000001109`),
//!    `$lookup` must pick the preferred active Synonym matching `tx/workers/lookup.js:308`.
//! 6. **`$translate` scope check uses validation semantics** (`src/engine/translate.rs:299`):
//!    `in_value_set` must compile the scope ValueSet with `self.view.for_validation()` so a
//!    versionless scope (`http://snomed.info/sct?fhir_vs`) binds to the coding's explicit version
//!    (e.g. US `20230301` or Intl `20240201`) instead of rejecting non-default editions.

use fhirsmith_next::{Catalog, engine::execute_release, release::Release};
use serde_json::{Value, json};
use std::path::PathBuf;
use std::sync::Arc;

const SCT: &str = "http://snomed.info/sct";
const LOINC: &str = "http://loinc.org";

fn editions_dir() -> PathBuf {
    crate::common::editions::edition_dir()
}

fn loinc_supp_uz_path() -> PathBuf {
    crate::common::editions::scratch_dir().join("suppdisk/loinc-supplement-uz.json")
}

use crate::common::fhir::param;

fn run_op(catalog: &Arc<Catalog>, release: Release, kind: &str, op: &str, req: &Value) -> Value {
    let view = catalog.view(vec![], req);
    execute_release(release, &view, kind, op, req).unwrap()
}

/// Bug 2: Sending an inline `conceptMap` parameter must NOT populate `extra` /
/// `applicable_concept_maps` (matching JS `worker.js` `collectSuppliedResources`), whereas
/// `tx-resource` + `url` DOES resolve and translate.
#[test]
fn t255_bug2_concept_map_param_not_indexed_as_additional_resource() {
    let cs_src = json!({
        "resourceType": "CodeSystem",
        "url": "http://example.org/cs/src",
        "version": "1.0",
        "status": "active",
        "content": "complete",
        "concept": [{ "code": "A", "display": "Alpha" }]
    });
    let cs_tgt = json!({
        "resourceType": "CodeSystem",
        "url": "http://example.org/cs/tgt",
        "version": "1.0",
        "status": "active",
        "content": "complete",
        "concept": [{ "code": "B", "display": "Beta" }]
    });
    let vs_src = json!({
        "resourceType": "ValueSet",
        "url": "http://example.org/vs/src-empty",
        "status": "active",
        "compose": { "include": [{ "system": "http://example.org/cs/src", "concept": [{ "code": "OTHER" }] }] }
    });
    let vs_tgt = json!({
        "resourceType": "ValueSet",
        "url": "http://example.org/vs/tgt",
        "status": "active",
        "compose": { "include": [{ "system": "http://example.org/cs/tgt" }] }
    });
    let catalog = Arc::new(Catalog::load(vec![], vec![cs_src, cs_tgt, vs_src, vs_tgt]).unwrap());

    let cm = json!({
        "resourceType": "ConceptMap",
        "url": "http://example.org/cm/inline-only",
        "version": "1.0",
        "status": "active",
        "sourceUri": "http://example.org/vs/src-empty",
        "targetUri": "http://example.org/vs/tgt",
        "group": [{
            "source": "http://example.org/cs/src",
            "target": "http://example.org/cs/tgt",
            "element": [{ "code": "A", "target": [{ "code": "B", "equivalence": "equivalent" }] }]
        }]
    });

    // Sent as `conceptMap` (ignored by FHIRsmith): message must say "No ConceptMap is available..."
    let req = json!({
        "resourceType": "Parameters",
        "parameter": [
            { "name": "conceptMap", "resource": cm },
            { "name": "system", "valueUri": "http://example.org/cs/src" },
            { "name": "code", "valueCode": "A" },
            { "name": "target", "valueUri": "http://example.org/vs/tgt" }
        ]
    });
    let res = run_op(&catalog, Release::R4, "ConceptMap", "$translate", &req);
    assert_eq!(param(&res, "result").unwrap()["valueBoolean"], json!(false));
    let msg = param(&res, "message").unwrap()["valueString"]
        .as_str()
        .unwrap();
    assert!(
        msg.starts_with("No ConceptMap is available to translate"),
        "expected no-maps message without leaking `conceptMap` param, got: {msg}"
    );
}

/// Bug 6 (synthetic): `$translate` scope check (`in_value_set`) must use validation semantics
/// so a versionless scope ValueSet accepts a coding carrying a non-default explicit version
/// across R3, R4, and R5.
#[test]
fn t255_bug6_translate_scope_binds_versionless_vs_to_coding_version() {
    let cs_v1 = json!({
        "resourceType": "CodeSystem",
        "url": "http://example.org/cs/mv",
        "version": "1.0",
        "status": "active",
        "content": "complete",
        "concept": [{ "code": "X", "display": "X v1" }]
    });
    let cs_v2 = json!({
        "resourceType": "CodeSystem",
        "url": "http://example.org/cs/mv",
        "version": "2.0",
        "status": "active",
        "content": "complete",
        "concept": [{ "code": "X", "display": "X v2" }]
    });
    let cs_tgt = json!({
        "resourceType": "CodeSystem",
        "url": "http://example.org/cs/tgt",
        "version": "1.0",
        "status": "active",
        "content": "complete",
        "concept": [{ "code": "Y", "display": "Y" }]
    });
    let vs_src = json!({
        "resourceType": "ValueSet",
        "url": "http://example.org/vs/mv-all",
        "status": "active",
        "compose": { "include": [{ "system": "http://example.org/cs/mv" }] }
    });
    let vs_tgt = json!({
        "resourceType": "ValueSet",
        "url": "http://example.org/vs/tgt-all",
        "status": "active",
        "compose": { "include": [{ "system": "http://example.org/cs/tgt" }] }
    });
    let catalog =
        Arc::new(Catalog::load(vec![], vec![cs_v1, cs_v2, cs_tgt, vs_src, vs_tgt]).unwrap());

    for release in [Release::R3, Release::R4, Release::R5] {
        let is_r5 = release == Release::R5;
        let target_entry = if is_r5 {
            json!({ "code": "Y", "relationship": "equivalent" })
        } else {
            json!({ "code": "Y", "equivalence": "equivalent" })
        };
        let mut cm = json!({
            "resourceType": "ConceptMap",
            "url": "http://example.org/cm/mv-v1",
            "version": "1.0",
            "status": "active",
            "group": [{
                "source": "http://example.org/cs/mv",
                "sourceVersion": "1.0",
                "target": "http://example.org/cs/tgt",
                "element": [{ "code": "X", "target": [target_entry] }]
            }]
        });
        if is_r5 {
            cm["sourceScopeCanonical"] = json!("http://example.org/vs/mv-all");
            cm["targetScopeCanonical"] = json!("http://example.org/vs/tgt-all");
        } else {
            cm["sourceUri"] = json!("http://example.org/vs/mv-all");
            cm["targetUri"] = json!("http://example.org/vs/tgt-all");
        }
        let mut p = vec![
            json!({ "name": "tx-resource", "resource": cm }),
            json!({ "name": "url", "valueUri": "http://example.org/cm/mv-v1" }),
            json!({ "name": "system", "valueUri": "http://example.org/cs/mv" }),
            json!({ "name": "version", "valueString": "1.0" }),
            json!({ "name": "code", "valueCode": "X" }),
        ];
        if is_r5 {
            p.push(json!({ "name": "targetsystem", "valueUri": "http://example.org/cs/tgt" }));
        } else {
            p.push(json!({ "name": "target", "valueUri": "http://example.org/vs/tgt-all" }));
        }
        let req = json!({ "resourceType": "Parameters", "parameter": p });
        let res = run_op(&catalog, release, "ConceptMap", "$translate", &req);
        assert_eq!(
            param(&res, "result").unwrap()["valueBoolean"],
            json!(true),
            "release {release:?} should translate v1.0 coding within versionless scope: {res}"
        );
    }
}

/// Bug 1 (real edition): `$subsumes` on `373873005` vs `373873005:1142139005=#1` against
/// `sct-intl-20240801.db` (where `1142139005` is a valid concept-model attribute with 0 rows
/// in `property`) must return `outcome = "subsumes"` instead of 422 `cannot-determine`.
#[test]
fn t255_bug1_scg_concrete_subsumes_when_attr_absent_from_property_table() {
    let db = editions_dir().join("sct-intl-20240801.db");
    if !db.is_file() {
        return;
    }
    let catalog = crate::common::editions::shared_catalog([db]);
    let req = json!({
        "resourceType": "Parameters",
        "parameter": [
            { "name": "system", "valueUri": SCT },
            { "name": "version", "valueString": "http://snomed.info/sct/900000000000207008/version/20240801" },
            { "name": "codeA", "valueCode": "373873005" },
            { "name": "codeB", "valueCode": "373873005:1142139005=#1" }
        ]
    });
    let res = run_op(&catalog, Release::R4, "CodeSystem", "$subsumes", &req);
    assert_eq!(
        param(&res, "outcome").unwrap()["valueCode"],
        json!("subsumes"),
        "expected subsumes for 373873005 vs 373873005:1142139005=#1, got: {res}"
    );
}

/// Bug 3A & 3B (real editions): `$expand` with `includeDesignations=true` on:
/// - `sct-intl-20260701.db` code `4783006` with `displayLanguage=en-GB` (dialect display switch)
/// - `sct-ch-20260607.db` code `73211009` with `displayLanguage=de-CH` (same-text `de` synonym)
/// - `loinc-2.83.db` + `loinc-supplement-uz.json` code `LA11841-6` with `displayLanguage=uz`
///   (same-text `uz` supplement designation `"1+"`).
#[test]
fn t255_bug3_expand_localized_and_same_text_designations() {
    let sct_intl = editions_dir().join("sct-intl-20260701.db");
    let sct_ch = editions_dir().join("sct-ch-20260607.db");
    let loinc = editions_dir().join("loinc-2.83.db");
    let supp_uz = loinc_supp_uz_path();
    if !sct_intl.is_file() || !sct_ch.is_file() || !loinc.is_file() || !supp_uz.is_file() {
        return;
    }
    let uz_val: Value = serde_json::from_str(&std::fs::read_to_string(&supp_uz).unwrap()).unwrap();
    let catalog = Arc::new(Catalog::load(vec![sct_intl, sct_ch, loinc], vec![uz_val]).unwrap());

    // 3A: en-GB dialect on 4783006 in sct-intl-20260701
    let req_gb = json!({
        "resourceType": "Parameters",
        "parameter": [
            {
                "name": "valueSet",
                "resource": {
                    "resourceType": "ValueSet",
                    "url": "http://example.org/vs/t255-gb",
                    "status": "active",
                    "compose": {
                        "include": [{
                            "system": SCT,
                            "version": "http://snomed.info/sct/900000000000207008/version/20260701",
                            "concept": [{ "code": "4783006" }]
                        }]
                    }
                }
            },
            { "name": "includeDesignations", "valueBoolean": true },
            { "name": "displayLanguage", "valueCode": "en-GB" }
        ]
    });
    let res_gb = run_op(&catalog, Release::R4, "ValueSet", "$expand", &req_gb);
    let c_gb = &res_gb["expansion"]["contains"][0];
    assert_eq!(
        c_gb["display"],
        json!("Maternal diabetes mellitus with hypoglycaemia affecting foetus OR newborn")
    );
    let des_gb = c_gb["designation"].as_array().unwrap();
    assert_eq!(des_gb[0]["language"], json!("en-US"));
    assert_eq!(des_gb[0]["use"]["code"], json!("preferredForLanguage"));
    assert!(
        !des_gb.iter().any(|d| d["language"] == "en-GB"),
        "chosen en-GB display must be omitted from designations: {des_gb:?}"
    );

    // 3B (SNOMED): de-CH on 73211009 in sct-ch-20260607 (same text "Diabetes mellitus")
    let req_ch = json!({
        "resourceType": "Parameters",
        "parameter": [
            {
                "name": "valueSet",
                "resource": {
                    "resourceType": "ValueSet",
                    "url": "http://example.org/vs/t255-ch",
                    "status": "active",
                    "compose": {
                        "include": [{
                            "system": SCT,
                            "version": "http://snomed.info/sct/2011000195101/version/20260607",
                            "concept": [{ "code": "73211009" }]
                        }]
                    }
                }
            },
            { "name": "includeDesignations", "valueBoolean": true },
            { "name": "displayLanguage", "valueCode": "de-CH" }
        ]
    });
    let res_ch = run_op(&catalog, Release::R4, "ValueSet", "$expand", &req_ch);
    let c_ch = &res_ch["expansion"]["contains"][0];
    assert_eq!(c_ch["display"], json!("Diabetes mellitus"));
    let des_ch = c_ch["designation"].as_array().unwrap();
    assert_eq!(des_ch[0]["language"], json!("en-US"));
    assert_eq!(des_ch[0]["use"]["code"], json!("preferredForLanguage"));
    assert!(
        !des_ch
            .iter()
            .any(|d| d["language"] == "de" && d["value"] == "Diabetes mellitus"),
        "chosen de designation must be omitted: {des_ch:?}"
    );

    // 3B (LOINC + supplement): uz on LA11841-6 (same text "1+")
    let req_uz = json!({
        "resourceType": "Parameters",
        "parameter": [
            {
                "name": "valueSet",
                "resource": {
                    "resourceType": "ValueSet",
                    "url": "http://example.org/vs/t255-uz",
                    "status": "active",
                    "extension": [{
                        "url": "http://hl7.org/fhir/StructureDefinition/valueset-supplement",
                        "valueCanonical": "https://terminology.dhp.uz/fhir/CodeSystem/loinc-supplement-uz"
                    }],
                    "compose": {
                        "include": [{
                            "system": LOINC,
                            "version": "2.83",
                            "concept": [{ "code": "LA11841-6" }]
                        }]
                    }
                }
            },
            { "name": "includeDesignations", "valueBoolean": true },
            { "name": "displayLanguage", "valueCode": "uz" }
        ]
    });
    let res_uz = run_op(&catalog, Release::R4, "ValueSet", "$expand", &req_uz);
    let c_uz = &res_uz["expansion"]["contains"][0];
    assert_eq!(c_uz["display"], json!("1+"));
    let des_uz = c_uz["designation"].as_array().unwrap();
    assert_eq!(
        des_uz.len(),
        1,
        "expected only en-US preferredForLanguage: {des_uz:?}"
    );
    assert_eq!(des_uz[0]["language"], json!("en-US"));
    assert_eq!(des_uz[0]["use"]["code"], json!("preferredForLanguage"));
    assert_eq!(des_uz[0]["value"], json!("1+"));
}

/// Bug 4 (real edition): `$lookup` on `sct-uk-20261021.db` code `432976002` must sort the
/// `Shape::Both` literal `1142139005` alongside literals (`1142135004`, `1142136003`, `1142139005`)
/// with MRCM `valueInteger: 1`.
#[test]
fn t255_bug4_shape_both_literal_property_order_and_mrcm_integer() {
    let db = editions_dir().join("sct-uk-20261021.db");
    if !db.is_file() {
        return;
    }
    let catalog = crate::common::editions::shared_catalog([db]);
    let req = json!({
        "resourceType": "Parameters",
        "parameter": [
            { "name": "system", "valueUri": SCT },
            { "name": "version", "valueString": "http://snomed.info/sct/83821000000107/version/20261021" },
            { "name": "code", "valueCode": "432976002" },
            { "name": "property", "valueCode": "1142136003" },
            { "name": "property", "valueCode": "1142139005" },
            { "name": "property", "valueCode": "1142135004" }
        ]
    });
    let res = run_op(&catalog, Release::R4, "CodeSystem", "$lookup", &req);
    let props: Vec<(&str, &Value)> = res["parameter"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|p| p["name"] == "property")
        .map(|p| {
            let parts = p["part"].as_array().unwrap();
            let code = parts[0]["valueCode"].as_str().unwrap();
            (code, &parts[1])
        })
        .collect();
    let codes: Vec<&str> = props.iter().map(|(c, _)| *c).collect();
    assert_eq!(codes, vec!["1142135004", "1142136003", "1142139005"]);
    assert_eq!(props[2].1["valueInteger"], json!(1));
}

/// Bug 5 (real edition): `$lookup` on `sct-uk-20230412.db` concepts whose `concept.display`
/// fell back to FSN must pick the preferred active Synonym (skipping inactive synonyms and FSN).
#[test]
fn t255_bug5_snomed_lookup_prefers_active_synonym_over_fsn_fallback() {
    let db = editions_dir().join("sct-uk-20230412.db");
    if !db.is_file() {
        return;
    }
    let catalog = crate::common::editions::shared_catalog([db]);
    let ver = "http://snomed.info/sct/83821000000107/version/20230412";

    // Active concept with no language-refset acceptability rows: active synonym over FSN
    let req1 = json!({
        "resourceType": "Parameters",
        "parameter": [
            { "name": "system", "valueUri": SCT },
            { "name": "version", "valueString": ver },
            { "name": "code", "valueCode": "1000001000004108" },
            { "name": "displayLanguage", "valueCode": "en-GB" },
            { "name": "property", "valueCode": "*" }
        ]
    });
    let res1 = run_op(&catalog, Release::R4, "CodeSystem", "$lookup", &req1);
    assert_eq!(
        param(&res1, "display").unwrap()["valueString"],
        json!("DNA mismatch repair protein PMS2")
    );

    // Concept with inactive synonym before active synonym, even without requesting `designation`
    let req2 = json!({
        "resourceType": "Parameters",
        "parameter": [
            { "name": "system", "valueUri": SCT },
            { "name": "version", "valueString": ver },
            { "name": "code", "valueCode": "1479911000001109" },
            { "name": "property", "valueCode": "normalFormTerse" }
        ]
    });
    let res2 = run_op(&catalog, Release::R4, "CodeSystem", "$lookup", &req2);
    assert_eq!(
        param(&res2, "display").unwrap()["valueString"],
        json!("Co-codamol 8mg/500mg tablets (Actavis UK Ltd) 100 tablet 10 x 10 tablets")
    );
}
