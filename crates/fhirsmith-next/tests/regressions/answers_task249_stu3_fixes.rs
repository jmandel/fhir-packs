//! Regression tests for Task 249 Seed-1 STU3 (`/r3`) and R4/R5 core engine parity fixes:
//! 1. R3 `ValueSet/ucum-common` loaded via `r3_resources` preserves `compose`, `listed_displays`,
//!    and `extensible: true`, fixing both `/r3/ValueSet` search, `/r3/ValueSet/$expand`, and
//!    R3 UCUM `/r3/CodeSystem/$lookup` 3rd designation (`stu3-r3-expand-get-core-0112`,
//!    `xmlw-r3-00002`, `advg-r3-00113`, `stu3-r3-lookup-registry-0219`, `xmlw-r3-00075`).
//! 2. R3 `ConceptMap` preserves `sourceReference`/`targetReference` instead of rewriting to
//!    `sourceUri`/`targetUri`, drops STU3 `code` from `unmatched` `product`/`dependsOn`
//!    extensions as in `xv-conceptmap.js`, and `$translate` does not 404 on unloaded
//!    `sourceReference` (`stu3-r3-cm-post-search-0012`, `advp-r3-00110`,
//!    `stu3-r3-translate-cc-0060`).
//! 3. `$validate-code` / `$batch-validate-code` emits BOTH versioned (`urn:...|9.9`) and
//!    unversioned (`urn:...`) `x-caused-by-unknown-system` entries in order when both
//!    `UNKNOWN_CODESYSTEM_VERSION` and `UNKNOWN_CODESYSTEM` occur (`advp-r3-00078`,
//!    `advp-r5-00027`).
//! 4. Unsupported `contained` resources (e.g. a `CodeSystem` contained in a `ValueSet`, or
//!    nested `contained` in a contained `ValueSet`, or anything contained in a `CodeSystem` /
//!    `ConceptMap`) are rejected with HTTP 400 `not-supported`
//!    (`CONTAINED_RESOURCE_NOT_SUPPORTED`, `xmlw-r4-00103`, `xmlw-r3-00110`).

use crate::common::fhir::params_named as param_values;
use crate::common::server::TestServer as Server;
use fhirsmith_next::{
    Catalog,
    engine::{execute, execute_release},
    release::Release,
};
use serde_json::json;
use std::sync::Arc;

/// Bugs 1, 2, and 4 end-to-end on `/r3`:
/// - R3 `ValueSet/ucum-common` keeps `compose` and `extensible: true` on search & expands with 200.
/// - R3 UCUM `$lookup` emits all 3 designations (including the `ucum-common` SNOMED synonym).
/// - R3 `ConceptMap` search preserves `sourceReference`/`targetReference` and omits `code` from
///   `unmatched` target `product` extensions (matching `xv-conceptmap.js`).
/// - R3 `ConceptMap/$translate` succeeds (200) when `sourceReference` points to an unloaded VS.
#[test]
fn r3_ucum_common_and_conceptmap_source_reference_end_to_end() {
    let dir = tempfile::tempdir().unwrap();

    let ucum_common = json!({
        "resourceType": "ValueSet",
        "id": "ucum-common",
        "url": "http://hl7.org/fhir/ValueSet/ucum-common",
        "name": "Common UCUM units",
        "status": "draft",
        "extensible": true,
        "compose": {
            "include": [{
                "system": "http://unitsofmeasure.org",
                "concept": [
                    {"code": "/kg", "display": "per kilogram"},
                    {"code": "mL/min", "display": "milliliter per minute"},
                    {"code": "mm[Hg]", "display": "millimeter of mercury"}
                ]
            }]
        }
    });

    let r3_cm = json!({
        "resourceType": "ConceptMap",
        "id": "cm-contact-point-system-v2",
        "url": "http://hl7.org/fhir/ConceptMap/cm-contact-point-system-v2",
        "status": "draft",
        "sourceReference": {"reference": "http://hl7.org/fhir/ValueSet/contact-point-system"},
        "targetReference": {"reference": "http://hl7.org/fhir/ValueSet/v2-0202"},
        "group": [{
            "source": "http://hl7.org/fhir/contact-point-system",
            "target": "http://hl7.org/fhir/v2/0202",
            "element": [
                {
                    "code": "phone",
                    "target": [{"code": "PH", "equivalence": "equivalent"}]
                },
                {
                    "code": "other",
                    "target": [{
                        "equivalence": "unmatched",
                        "product": [{
                            "property": "http://snomed.info/id/3006873018",
                            "system": "http://snomed.info/sct",
                            "code": "32361000"
                        }]
                    }]
                }
            ]
        }]
    });

    let ucum_file = dir.path().join("ValueSet-ucum-common.json");
    let cm_file = dir
        .path()
        .join("ConceptMap-cm-contact-point-system-v2.json");
    std::fs::write(&ucum_file, serde_json::to_vec(&ucum_common).unwrap()).unwrap();
    std::fs::write(&cm_file, serde_json::to_vec(&r3_cm).unwrap()).unwrap();

    let manifest_path = dir.path().join("manifest.json");
    std::fs::write(
        &manifest_path,
        serde_json::to_vec(&json!({
            "listen": "127.0.0.1:0",
            "r3_resources": [ucum_file, cm_file],
        }))
        .unwrap(),
    )
    .unwrap();

    let server = Server::start(&manifest_path);

    // 1. /r3/ValueSet search keeps compose & extensible on ucum-common
    let (status, vs_bundle) = server.json(
        "GET",
        "/r3/ValueSet?url=http%3A%2F%2Fhl7.org%2Ffhir%2FValueSet%2Fucum-common",
        None,
    );
    assert_eq!(status, 200, "{vs_bundle}");
    assert_eq!(vs_bundle["total"], 1);
    let vs = &vs_bundle["entry"][0]["resource"];
    assert_eq!(vs["extensible"], true, "{vs}");
    assert_eq!(
        vs["compose"]["include"][0]["concept"]
            .as_array()
            .unwrap()
            .len(),
        3,
        "{vs}"
    );

    // 2. /r3/ValueSet/$expand on ucum-common returns 200 (not 422 VALUESET_NO_COMPOSE)
    let (status, exp) = server.json(
        "GET",
        "/r3/ValueSet/$expand?url=http%3A%2F%2Fhl7.org%2Ffhir%2FValueSet%2Fucum-common&count=10&offset=0",
        None,
    );
    assert_eq!(status, 200, "{exp}");
    let codes: Vec<&str> = exp["expansion"]["contains"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|c| c["code"].as_str())
        .collect();
    assert!(codes.contains(&"/kg"), "{codes:?}");
    assert!(codes.contains(&"mL/min"), "{codes:?}");

    // 3. /r3/CodeSystem/$lookup for UCUM emits 3 designations including ucum-common display
    for (code, expected_common) in [("/kg", "per kilogram"), ("mL/min", "milliliter per minute")] {
        let (status, lookup) = server.json(
            "POST",
            "/r3/CodeSystem/$lookup",
            Some(&json!({
                "resourceType": "Parameters",
                "parameter": [
                    {"name": "system", "valueUri": "http://unitsofmeasure.org"},
                    {"name": "code", "valueCode": code}
                ]
            })),
        );
        assert_eq!(status, 200, "{lookup}");
        let designations = param_values(&lookup, "designation");
        assert_eq!(
            designations.len(),
            3,
            "expected 3 designations for UCUM {code}: {lookup}"
        );
        let values: Vec<&str> = designations
            .iter()
            .filter_map(|d| {
                d["part"]
                    .as_array()?
                    .iter()
                    .find(|p| p["name"] == "value")?["valueString"]
                    .as_str()
            })
            .collect();
        assert!(
            values.contains(&expected_common),
            "missing '{expected_common}' in {values:?}"
        );
    }

    // 4. /r3/ConceptMap/_search preserves sourceReference/targetReference and drops code on unmatched product
    let (status, cm_bundle) = server.form(
        "/r3/ConceptMap/_search",
        "url=http%3A%2F%2Fhl7.org%2Ffhir%2FConceptMap%2Fcm-contact-point-system-v2",
    );
    assert_eq!(status, 200, "{cm_bundle}");
    assert_eq!(cm_bundle["total"], 1);
    let cm_res = &cm_bundle["entry"][0]["resource"];
    assert_eq!(
        cm_res["sourceReference"],
        json!({"reference": "http://hl7.org/fhir/ValueSet/contact-point-system"})
    );
    assert_eq!(
        cm_res["targetReference"],
        json!({"reference": "http://hl7.org/fhir/ValueSet/v2-0202"})
    );
    assert!(cm_res.get("sourceUri").is_none(), "{cm_res}");
    assert!(cm_res.get("targetUri").is_none(), "{cm_res}");
    let unmatched_prod = &cm_res["group"][0]["element"][1]["target"][0]["product"][0];
    assert_eq!(
        unmatched_prod,
        &json!({
            "property": "http://snomed.info/id/3006873018",
            "system": "http://snomed.info/sct"
        }),
        "{unmatched_prod}"
    );

    // 5. /r3/ConceptMap/$translate succeeds (200) when sourceReference VS is not loaded
    let (status, tr) = server.json(
        "POST",
        "/r3/ConceptMap/$translate",
        Some(&json!({
            "resourceType": "Parameters",
            "parameter": [
                {"name": "url", "valueUri": "http://example.org/fhir/r3/ConceptMap/unloaded-ref"},
                {
                    "name": "codeableConcept",
                    "valueCodeableConcept": {
                        "coding": [{
                            "system": "http://example.org/fhir/r3/CodeSystem/src",
                            "code": "dog"
                        }]
                    }
                },
                {
                    "name": "tx-resource",
                    "resource": {
                        "resourceType": "ConceptMap",
                        "id": "unloaded-ref",
                        "url": "http://example.org/fhir/r3/ConceptMap/unloaded-ref",
                        "version": "1.0.0",
                        "status": "active",
                        "sourceReference": {"reference": "http://example.org/fhir/r3/ValueSet/missing-src"},
                        "targetReference": {"reference": "http://example.org/fhir/r3/ValueSet/missing-dst"},
                        "group": [{
                            "source": "http://example.org/fhir/r3/CodeSystem/src",
                            "target": "http://example.org/fhir/r3/CodeSystem/dst",
                            "element": [{
                                "code": "dog",
                                "target": [{
                                    "code": "canine",
                                    "equivalence": "wider"
                                }]
                            }]
                        }]
                    }
                }
            ]
        })),
    );
    assert_eq!(status, 200, "{tr}");
    assert_eq!(param_values(&tr, "result")[0]["valueBoolean"], true);
    let m_parts = param_values(&tr, "match")[0]["part"].as_array().unwrap();
    assert!(
        m_parts
            .iter()
            .any(|p| p["name"] == "concept" && p["valueCoding"]["code"] == "canine"),
        "{tr}"
    );
}

/// Bug 3 (`advp-r3-00078` & `advp-r5-00027`): when validation hits BOTH an unknown version
/// (`UNKNOWN_CODESYSTEM_VERSION`) and an unknown unversioned system (`UNKNOWN_CODESYSTEM`),
/// BOTH `x-caused-by-unknown-system` entries are emitted in order (`url|version`, then `url`).
#[test]
fn validate_emits_both_versioned_and_unversioned_x_caused_by_unknown_system() {
    let catalog = Arc::new(Catalog::load(vec![], vec![]).unwrap());

    // Case A: advp-r3-00078 ($batch-validate-code with force-system-version 9.9 on R3)
    let cs_1 = json!({
        "resourceType": "CodeSystem",
        "id": "bver-1",
        "url": "urn:advp:bver:cs",
        "version": "1.0",
        "status": "active",
        "content": "complete",
        "concept": [{"code": "R0", "display": "Root 1.0"}]
    });
    let cs_2 = json!({
        "resourceType": "CodeSystem",
        "id": "bver-2",
        "url": "urn:advp:bver:cs",
        "version": "2.0",
        "status": "active",
        "content": "complete",
        "concept": [{"code": "R0", "display": "Root 2.0"}]
    });
    let vs = json!({
        "resourceType": "ValueSet",
        "url": "urn:advp:bver:vs",
        "status": "active",
        "compose": {"include": [{"system": "urn:advp:bver:cs"}]}
    });
    let batch_params = json!({
        "resourceType": "Parameters",
        "parameter": [
            {"name": "url", "valueUri": "urn:advp:bver:vs"},
            {"name": "system-version", "valueUri": "urn:advp:bver:cs|1.0"},
            {"name": "tx-resource", "resource": cs_1},
            {"name": "tx-resource", "resource": cs_2},
            {"name": "tx-resource", "resource": vs},
            {
                "name": "validation",
                "resource": {
                    "resourceType": "Parameters",
                    "parameter": [
                        {"name": "system", "valueUri": "urn:advp:bver:cs"},
                        {"name": "code", "valueCode": "R0"},
                        {"name": "force-system-version", "valueUri": "urn:advp:bver:cs|9.9"}
                    ]
                }
            }
        ]
    });
    let batch_view = catalog.view(vec![], &batch_params);
    let batch_res = execute_release(
        Release::R3,
        &batch_view,
        "ValueSet",
        "batch-validate-code",
        &batch_params,
    )
    .unwrap();
    let item = &batch_res["parameter"][0]["resource"];
    let unknown_r3: Vec<&str> = param_values(item, "x-caused-by-unknown-system")
        .iter()
        .filter_map(|p| p["valueUri"].as_str())
        .collect();
    assert_eq!(
        unknown_r3,
        vec!["urn:advp:bver:cs|9.9", "urn:advp:bver:cs"],
        "{item}"
    );

    // Case B: advp-r5-00027 ($validate-code on R5 with force-system-version pointing to not-present 2.0.0)
    let cs_r5_1 = json!({
        "resourceType": "CodeSystem",
        "id": "r5-v1",
        "url": "urn:advp:ver:cs",
        "version": "1.0.0",
        "status": "active",
        "content": "complete",
        "concept": [{"code": "R0", "display": "Root v1"}]
    });
    let cs_r5_2 = json!({
        "resourceType": "CodeSystem",
        "id": "r5-v2",
        "url": "urn:advp:ver:cs",
        "version": "2.0.0",
        "status": "active",
        "content": "not-present"
    });
    let vs_r5 = json!({
        "resourceType": "ValueSet",
        "url": "urn:advp:ver:vs",
        "status": "active",
        "compose": {"include": [{"system": "urn:advp:ver:cs"}]}
    });
    let r5_params = json!({
        "resourceType": "Parameters",
        "parameter": [
            {"name": "valueSet", "resource": vs_r5},
            {"name": "tx-resource", "resource": cs_r5_1},
            {"name": "tx-resource", "resource": cs_r5_2},
            {"name": "system-version", "valueCanonical": "urn:advp:ver:cs|1.0.0"},
            {"name": "force-system-version", "valueCanonical": "urn:advp:ver:cs|2.0.0"},
            {"name": "check-system-version", "valueCanonical": "urn:advp:ver:cs|1.0.0"},
            {"name": "default-to-latest-version", "valueBoolean": false},
            {"name": "system", "valueUri": "urn:advp:ver:cs"},
            {"name": "code", "valueCode": "R0"}
        ]
    });
    let r5_view = catalog.view(vec![], &r5_params);
    let r5_res = execute_release(
        Release::R5,
        &r5_view,
        "ValueSet",
        "validate-code",
        &r5_params,
    )
    .unwrap();
    let unknown_r5: Vec<&str> = param_values(&r5_res, "x-caused-by-unknown-system")
        .iter()
        .filter_map(|p| p["valueCanonical"].as_str())
        .collect();
    assert_eq!(
        unknown_r5,
        vec!["urn:advp:ver:cs|2.0.0", "urn:advp:ver:cs"],
        "{r5_res}"
    );
}

/// Bug 8 (`xmlw-r4-00103`, `xmlw-r3-00110`): `ValueSet` containing a `CodeSystem` (or any
/// unsupported `contained` resource) is rejected with HTTP 400 `not-supported`
/// (`CONTAINED_RESOURCE_NOT_SUPPORTED`, `expression: ["ValueSet.contained[0]"]`).
#[test]
fn contained_codesystem_rejected_with_400_not_supported() {
    let catalog = Arc::new(Catalog::load(vec![], vec![]).unwrap());

    // 1. ValueSet with contained CodeSystem -> 400 not-supported
    let vs_with_cs = json!({
        "resourceType": "ValueSet",
        "id": "vs-contained-rich-r4-12-5247f4",
        "contained": [{
            "resourceType": "CodeSystem",
            "id": "cs-inner-fc7ccb",
            "url": "urn:xmlfuzz:contained-cs:rich-r4-12-5247f4",
            "status": "active",
            "content": "complete",
            "concept": [{"code": "CT1", "display": "Contained One"}]
        }],
        "url": "urn:xmlfuzz:vs-contained:rich-r4-12-5247f4",
        "status": "active",
        "compose": {"include": [{"system": "urn:xmlfuzz:contained-cs:rich-r4-12-5247f4"}]}
    });
    let params = json!({
        "resourceType": "Parameters",
        "parameter": [{"name": "valueSet", "resource": vs_with_cs}]
    });
    let view = catalog.view(vec![], &params);
    let err = execute(&view, "ValueSet", "expand", &params).unwrap_err();
    assert_eq!(err.status, 400);
    assert_eq!(err.code, "not-supported");
    let oo = err.outcome();
    assert_eq!(oo["issue"][0]["severity"], "error");
    assert_eq!(oo["issue"][0]["code"], "not-supported");
    assert_eq!(
        oo["issue"][0]["details"]["coding"][0]["code"],
        "not-supported"
    );
    assert_eq!(
        oo["issue"][0]["details"]["text"],
        "ValueSet/vs-contained-rich-r4-12-5247f4 (urn:xmlfuzz:vs-contained:rich-r4-12-5247f4) contains a CodeSystem: this server only supports ValueSets contained in a ValueSet"
    );
    assert_eq!(
        oo["issue"][0]["expression"],
        json!(["ValueSet.contained[0]"])
    );
    assert_eq!(
        oo["issue"][0]["extension"][0]["valueString"],
        "CONTAINED_RESOURCE_NOT_SUPPORTED"
    );
    assert!(oo["issue"][0].get("diagnostics").is_none(), "{oo}");

    // 2. CodeSystem with contained ValueSet -> 400 not-supported
    let cs_with_vs = json!({
        "resourceType": "CodeSystem",
        "id": "cs-bad",
        "url": "urn:test:cs-bad",
        "status": "active",
        "content": "complete",
        "contained": [{"resourceType": "ValueSet", "id": "inner", "status": "active"}],
        "concept": [{"code": "A"}]
    });
    let cs_params = json!({
        "resourceType": "Parameters",
        "parameter": [
            {"name": "codeSystem", "resource": cs_with_vs},
            {"name": "code", "valueCode": "A"}
        ]
    });
    let cs_view = catalog.view(vec![], &cs_params);
    let cs_err = execute(&cs_view, "CodeSystem", "validate-code", &cs_params).unwrap_err();
    assert_eq!(cs_err.status, 400);
    let cs_oo = cs_err.outcome();
    assert_eq!(
        cs_oo["issue"][0]["expression"],
        json!(["CodeSystem.contained[0]"])
    );
    assert_eq!(
        cs_oo["issue"][0]["extension"][0]["valueString"],
        "CONTAINED_RESOURCE_NOT_SUPPORTED"
    );

    // 3. ValueSet with contained ValueSet that itself contains resources -> 400 not-supported
    let nested_vs = json!({
        "resourceType": "ValueSet",
        "id": "outer",
        "url": "urn:test:outer",
        "status": "active",
        "contained": [{
            "resourceType": "ValueSet",
            "id": "inner",
            "status": "active",
            "contained": [{"resourceType": "ValueSet", "id": "deep", "status": "active"}]
        }],
        "compose": {"include": [{"valueSet": ["#inner"]}]}
    });
    let nested_params = json!({
        "resourceType": "Parameters",
        "parameter": [{"name": "valueSet", "resource": nested_vs}]
    });
    let nested_view = catalog.view(vec![], &nested_params);
    let nested_err = execute(&nested_view, "ValueSet", "expand", &nested_params).unwrap_err();
    assert_eq!(nested_err.status, 400);
    assert_eq!(
        nested_err.outcome()["issue"][0]["details"]["text"],
        "ValueSet/outer (urn:test:outer): the contained ValueSet #inner itself contains resources, which is not allowed"
    );

    // 4. ValueSet with a valid contained ValueSet still expands cleanly
    let cs_ok = json!({
        "resourceType": "CodeSystem",
        "url": "urn:test:ok-cs",
        "status": "active",
        "content": "complete",
        "concept": [{"code": "A", "display": "Alpha"}]
    });
    let valid_contained_vs = json!({
        "resourceType": "ValueSet",
        "id": "outer-ok",
        "url": "urn:test:outer-ok",
        "status": "active",
        "contained": [{
            "resourceType": "ValueSet",
            "id": "inner-ok",
            "status": "active",
            "compose": {"include": [{"system": "urn:test:ok-cs"}]}
        }],
        "compose": {"include": [{"valueSet": ["#inner-ok"]}]}
    });
    let ok_params = json!({
        "resourceType": "Parameters",
        "parameter": [
            {"name": "valueSet", "resource": valid_contained_vs},
            {"name": "tx-resource", "resource": cs_ok}
        ]
    });
    let ok_view = catalog.view(vec![], &ok_params);
    let expanded = execute(&ok_view, "ValueSet", "expand", &ok_params).unwrap();
    assert_eq!(expanded["expansion"]["contains"][0]["code"], "A");
}

#[test]
fn r3_expand_include_concept_display_clears_provider_designations() {
    // tx/workers/expand.js:302-309: on STU3 (!isR4Plus), an explicit compose.include.concept.display
    // clears prior provider displays/designations (e.g. ucum-common "%" -> display "percent" with
    // no extra UCUM designations even when includeDesignations=true).
    let vs = json!({
        "resourceType": "ValueSet",
        "url": "http://example.org/vs/r3-ucum-override",
        "status": "active",
        "compose": {
            "include": [{
                "system": "http://unitsofmeasure.org",
                "concept": [
                    {"code": "%", "display": "percent"}
                ]
            }]
        }
    });
    let catalog = Arc::new(Catalog::load(vec![], vec![]).unwrap());
    let params = json!({
        "resourceType": "Parameters",
        "parameter": [
            {"name": "valueSet", "resource": vs},
            {"name": "includeDesignations", "valueBoolean": true}
        ]
    });
    let view = catalog.view(vec![], &params);
    let r3 = execute_release(Release::R3, &view, "ValueSet", "expand", &params).unwrap();
    let row = &r3["expansion"]["contains"][0];
    assert_eq!(row["code"], "%");
    assert_eq!(row["display"], "percent");
    assert!(
        row.get("designation").is_none(),
        "STU3 include.concept.display must clear UCUM provider designations: {row}"
    );
}
