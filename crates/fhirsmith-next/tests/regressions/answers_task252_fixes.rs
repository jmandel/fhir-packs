//! Task 252 Wave 2 fixes — regressions for the real Rust parity bugs uncovered by Wave 1:
//! 1. Localize `Err(TxError)` `OperationOutcome` responses via `Accept-Language` (`i18np-r3-00031`,
//!    `00037`, `00043`, `00044`, `00052`, `00058`, `00065`, `i18np-r5-00031`, `00037`, `00044`),
//!    plus SNOMED `Unknown_Code_in_Version_SCT` localization (`i18np-r4-00049`).
//! 2. Localize `"retired and inactive"` via `INACTIVE_CONCEPT_FOUND_ADD` (`i18np-r3-00018`,
//!    `i18np-r4-00018`).
//! 3. `MSG_EXPERIMENTAL` status warning on non-experimental ValueSet referencing `experimental: true`
//!    CodeSystem (with localization), while preserving spec-correct suppression when the referring
//!    ValueSet is itself `experimental: true` (`i18np-r3-00020`, `i18np-r5-00020` -> upstream JS
//!    bug 056).
//! 4. STU3 `ucum-common` `$expand` with `filter=` (`i18np-r3-00075`, `00086`): on STU3
//!    (`!VersionUtilities.isR4Plus`), an explicit `compose.include.concept.display` clears prior
//!    provider designations (`displays.clear()`) before applying the text filter.
//! 5. ICD-11 post-coordination `$validate-code` (`jtp-r5-00129`, `jtp-r3-00125`, `jtp-r4-00106`):
//!    - Omit stale `"Code '...' is not valid in ..."` filterLocate reason for unknown ICD-11 codes.
//!    - Emit `checkDisplays` errors BEFORE `checkCodingExtensions` / `checkCodeIssues` (`ICD11_PC_*`).

use crate::common::fhir::param;
use fhirsmith_next::{Catalog, engine::execute_release, release::Release};
use serde_json::{Value, json};
use std::path::PathBuf;
use std::sync::Arc;

const GENDER_CS_URL: &str = "http://hl7.org/fhir/administrative-gender";
const ICD11_MMS: &str = "http://id.who.int/icd/release/11/mms";
const SCT: &str = "http://snomed.info/sct";
const UCUM: &str = "http://unitsofmeasure.org";

fn gender_cs(version: &str) -> Value {
    json!({
        "resourceType": "CodeSystem",
        "id": "administrative-gender",
        "url": GENDER_CS_URL,
        "version": version,
        "name": "AdministrativeGender",
        "status": "active",
        "content": "complete",
        "caseSensitive": true,
        "concept": [
            {"code": "male", "display": "Male"},
            {"code": "female", "display": "Female"},
            {"code": "other", "display": "Other"},
            {"code": "unknown", "display": "Unknown"}
        ]
    })
}

fn i18n_test_cs(url: &str, experimental: bool) -> Value {
    json!({
        "resourceType": "CodeSystem",
        "id": "t252-cs",
        "url": url,
        "version": "1.0.0",
        "status": "active",
        "experimental": experimental,
        "content": "complete",
        "caseSensitive": true,
        "language": "en",
        "property": [
            {"code": "inactive", "uri": "http://hl7.org/fhir/concept-properties#inactive", "type": "boolean"},
            {"code": "status", "uri": "http://hl7.org/fhir/concept-properties#status", "type": "code"}
        ],
        "concept": [
            {"code": "ONE", "display": "Single Display"},
            {
                "code": "INACT",
                "display": "Retired Concept",
                "property": [
                    {"code": "inactive", "valueBoolean": true},
                    {"code": "status", "valueCode": "retired"}
                ]
            },
            {
                "code": "PLAIN_INACT",
                "display": "Plain Inactive Concept",
                "property": [
                    {"code": "inactive", "valueBoolean": true}
                ]
            }
        ]
    })
}

/// Bug 1: `Err(TxError)` responses from `$expand`, `$lookup`, and `$subsumes` are localized via
/// `__Accept-Language`, while English / absent `Accept-Language` stays English.
#[test]
fn bug1_tx_error_outcomes_are_localized_by_accept_language() {
    let catalog = Arc::new(Catalog::load(vec![], vec![gender_cs("3.0.2")]).unwrap());

    // 1a. $expand bad boolean filter on urn:ietf:bcp:47 (i18np-r3-00031: de-AT misses, nl hits)
    let expand_bad_filter = json!({
        "resourceType": "Parameters",
        "parameter": [
            {
                "name": "valueSet",
                "resource": {
                    "resourceType": "ValueSet",
                    "url": "urn:t252:exp-badf",
                    "version": "1.0.0",
                    "status": "active",
                    "compose": {
                        "include": [{
                            "system": "urn:ietf:bcp:47",
                            "filter": [{"property": "region", "op": "exists", "value": "not-a-bool"}]
                        }]
                    }
                }
            },
            {"name": "__Accept-Language", "valueCode": "de-AT;q=0.9, nl;q=0.6, en;q=0.2"}
        ]
    });
    let view = catalog.view(vec![], &expand_bad_filter);
    let err = execute_release(Release::R3, &view, "ValueSet", "expand", &expand_bad_filter)
        .expect_err("bad boolean filter must error");
    assert_eq!(err.status, 422);
    let oo = err.outcome();
    assert_eq!(
        oo["issue"][0]["details"]["text"],
        "De waarde voor een filter gebaseerd op eigenschap 'region' moet 'true' of 'false' zijn, niet 'not-a-bool'"
    );
    assert!(oo["issue"][0].get("diagnostics").is_none());

    // 1b. $lookup unknown code in Dutch, Portuguese, Japanese, and English fast path
    for (al, expected) in [
        (
            Some("fr-CA;q=0.5, nl;q=0.9, de;q=0.7"),
            "Onbekende code 'no-gender' in codesysteem 'http://hl7.org/fhir/administrative-gender' versie '3.0.2'",
        ),
        (
            Some("pt"),
            "Código desconhecido 'no-gender' no CodeSystem 'http://hl7.org/fhir/administrative-gender' versão '3.0.2'",
        ),
        (
            Some("ja"),
            "system'http://hl7.org/fhir/administrative-gender'で未知のコード'no-gender'",
        ),
        (
            None,
            "Unknown code 'no-gender' in the CodeSystem 'http://hl7.org/fhir/administrative-gender' version '3.0.2'",
        ),
        (
            Some("en-US"),
            "Unknown code 'no-gender' in the CodeSystem 'http://hl7.org/fhir/administrative-gender' version '3.0.2'",
        ),
    ] {
        let mut params = vec![
            json!({"name": "system", "valueUri": GENDER_CS_URL}),
            json!({"name": "code", "valueCode": "no-gender"}),
        ];
        if let Some(header) = al {
            params.push(json!({"name": "__Accept-Language", "valueCode": header}));
        }
        let body = json!({"resourceType": "Parameters", "parameter": params});
        let view = catalog.view(vec![], &body);
        let err = execute_release(Release::R3, &view, "CodeSystem", "lookup", &body)
            .expect_err("unknown code must error");
        assert_eq!(err.status, 404);
        assert_eq!(err.outcome()["issue"][0]["details"]["text"], expected);
    }

    // 1c. $subsumes missing system in Tagalog (`tl`, i18np-r3-00043)
    let sub_missing = json!({
        "resourceType": "Parameters",
        "parameter": [
            {"name": "codeA", "valueCode": "male"},
            {"name": "codeB", "valueCode": "female"},
            {"name": "__Accept-Language", "valueCode": "tl"}
        ]
    });
    let view = catalog.view(vec![], &sub_missing);
    let err = execute_release(Release::R3, &view, "CodeSystem", "subsumes", &sub_missing)
        .expect_err("missing system must error");
    assert_eq!(err.status, 400);
    assert_eq!(
        err.outcome()["issue"][0]["details"]["text"],
        "Walang ibinigay na code system para sa codeA, kaya hindi masusubok ang subsumption"
    );

    // 1d. $subsumes unknown code in Portuguese (`pt`, i18np-r3-00044)
    let sub_unknown = json!({
        "resourceType": "Parameters",
        "parameter": [
            {"name": "system", "valueUri": GENDER_CS_URL},
            {"name": "codeA", "valueCode": "male"},
            {"name": "codeB", "valueCode": "no-code"},
            {"name": "__Accept-Language", "valueCode": "pt"}
        ]
    });
    let view = catalog.view(vec![], &sub_unknown);
    let err = execute_release(Release::R3, &view, "CodeSystem", "subsumes", &sub_unknown)
        .expect_err("unknown codeB must error");
    assert_eq!(err.status, 404);
    assert_eq!(
        err.outcome()["issue"][0]["details"]["text"],
        "Código desconhecido 'no-code' no CodeSystem 'http://hl7.org/fhir/administrative-gender' versão '3.0.2'"
    );
}

/// Bug 2: `"retired and inactive"` uses `INACTIVE_CONCEPT_FOUND_ADD` in Tagalog (`i18np-r3-00018`,
/// `i18np-r4-00018`), while plain inactive still uses `INACTIVE_CONCEPT_FOUND`.
#[test]
fn bug2_inactive_retired_status_localises_and_conjunction() {
    let cs_url = "urn:t252:cs:inactive";
    let catalog = Arc::new(Catalog::load(vec![], vec![]).unwrap());

    // Case A: retired + inactive -> INACTIVE_CONCEPT_FOUND_ADD ("retired at inactive")
    let body = json!({
        "resourceType": "Parameters",
        "parameter": [
            {"name": "url", "valueUri": cs_url},
            {"name": "code", "valueCode": "INACT"},
            {"name": "tx-resource", "resource": i18n_test_cs(cs_url, false)},
            {"name": "__Accept-Language", "valueCode": "ja-JP, zh-CN;q=0.8, tl;q=0.4"}
        ]
    });
    let view = catalog.view(vec![], &body);
    let res = execute_release(Release::R4, &view, "CodeSystem", "validate-code", &body).unwrap();
    let expected = "May status na retired at inactive ang concept na 'INACT' at dapat suriin ang paggamit nito";
    assert_eq!(param(&res, "message").unwrap()["valueString"], expected);
    let issue = &param(&res, "issues").unwrap()["resource"]["issue"][0];
    assert_eq!(issue["details"]["text"], expected);
    assert_eq!(
        issue["extension"][0]["valueString"],
        "INACTIVE_CONCEPT_FOUND"
    );

    // Case B: plain inactive -> INACTIVE_CONCEPT_FOUND ("inactive")
    let body_plain = json!({
        "resourceType": "Parameters",
        "parameter": [
            {"name": "url", "valueUri": cs_url},
            {"name": "code", "valueCode": "PLAIN_INACT"},
            {"name": "tx-resource", "resource": i18n_test_cs(cs_url, false)},
            {"name": "__Accept-Language", "valueCode": "tl"}
        ]
    });
    let view = catalog.view(vec![], &body_plain);
    let res_plain = execute_release(
        Release::R4,
        &view,
        "CodeSystem",
        "validate-code",
        &body_plain,
    )
    .unwrap();
    let expected_plain =
        "May status na inactive ang concept na 'PLAIN_INACT' at dapat suriin ang paggamit nito";
    assert_eq!(
        param(&res_plain, "message").unwrap()["valueString"],
        expected_plain
    );
}

/// Bug 3 check: non-experimental ValueSet referencing `experimental: true` CodeSystem emits
/// localized `MSG_EXPERIMENTAL`, whereas an `experimental: true` ValueSet referencing an
/// `experimental: true` CodeSystem suppresses it (spec-correct; upstream JS bug 056).
#[test]
fn bug3_experimental_cs_status_warning_behaviour() {
    let cs_url = "urn:t252:cs:exp";
    let vs_non_exp_url = "urn:t252:vs:non-exp";
    let vs_exp_url = "urn:t252:vs:exp";
    let catalog = Arc::new(Catalog::load(vec![], vec![]).unwrap());

    // Non-experimental VS -> experimental CS: emits localized Dutch MSG_EXPERIMENTAL
    let vs_non_exp = json!({
        "resourceType": "ValueSet",
        "url": vs_non_exp_url,
        "version": "1.0.0",
        "status": "active",
        "experimental": false,
        "compose": {"include": [{"system": cs_url}]}
    });
    let body_warn = json!({
        "resourceType": "Parameters",
        "parameter": [
            {"name": "url", "valueUri": vs_non_exp_url},
            {"name": "system", "valueUri": cs_url},
            {"name": "code", "valueCode": "ONE"},
            {"name": "tx-resource", "resource": i18n_test_cs(cs_url, true)},
            {"name": "tx-resource", "resource": vs_non_exp},
            {"name": "__Accept-Language", "valueCode": "en-GB;q=0.2, nl;q=0.9"}
        ]
    });
    let view = catalog.view(vec![], &body_warn);
    let res_warn =
        execute_release(Release::R5, &view, "ValueSet", "validate-code", &body_warn).unwrap();
    assert_eq!(param(&res_warn, "result").unwrap()["valueBoolean"], true);
    let iss = &param(&res_warn, "issues").unwrap()["resource"]["issue"][0];
    assert_eq!(iss["extension"][0]["valueString"], "MSG_EXPERIMENTAL");
    assert_eq!(
        iss["details"]["text"],
        "Referentie naar experimentele CodeSystem urn:t252:cs:exp|1.0.0"
    );

    // Experimental VS -> experimental CS: no spurious MSG_EXPERIMENTAL
    let vs_exp = json!({
        "resourceType": "ValueSet",
        "url": vs_exp_url,
        "version": "1.0.0",
        "status": "active",
        "experimental": true,
        "compose": {"include": [{"system": cs_url}]}
    });
    let body_suppressed = json!({
        "resourceType": "Parameters",
        "parameter": [
            {"name": "url", "valueUri": vs_exp_url},
            {"name": "system", "valueUri": cs_url},
            {"name": "code", "valueCode": "ONE"},
            {"name": "tx-resource", "resource": i18n_test_cs(cs_url, true)},
            {"name": "tx-resource", "resource": vs_exp},
            {"name": "__Accept-Language", "valueCode": "en-GB;q=0.2, nl;q=0.9"}
        ]
    });
    let view = catalog.view(vec![], &body_suppressed);
    let res_suppressed = execute_release(
        Release::R5,
        &view,
        "ValueSet",
        "validate-code",
        &body_suppressed,
    )
    .unwrap();
    assert_eq!(
        param(&res_suppressed, "result").unwrap()["valueBoolean"],
        true
    );
    assert!(
        param(&res_suppressed, "issues").is_none(),
        "experimental VS should not emit spurious MSG_EXPERIMENTAL: {res_suppressed}"
    );
}

/// Bug 4: STU3 `ucum-common` `$expand` with `filter=per` / `filter=liter` (`i18np-r3-00075`,
/// `i18np-r3-00086`): on STU3, explicit `compose.include.concept.display` clears provider
/// designations before filtering, so `%{vol}` (`VolumePercent`, analysis `(percent) * 1`) does
/// not match `filter=per` and `[iU]/L` (`InternationalUnitsPerLiter`, analysis
/// `(international unit) / (liter)`) does not match `filter=liter`, whereas on R4 both match via
/// UCUM's analysis designation.
#[test]
fn bug4_stu3_listed_display_clears_provider_designations_during_text_filter() {
    let vs = json!({
        "resourceType": "ValueSet",
        "url": "http://hl7.org/fhir/ValueSet/ucum-common",
        "name": "Common UCUM units",
        "status": "draft",
        "compose": {
            "include": [{
                "system": UCUM,
                "concept": [
                    {"code": "%", "display": "percent"},
                    {"code": "%{vol}", "display": "VolumePercent"},
                    {"code": "/L", "display": "per liter"},
                    {"code": "[iU]/L", "display": "InternationalUnitsPerLiter"}
                ]
            }]
        }
    });
    let catalog = Arc::new(Catalog::load(vec![], vec![vs]).unwrap());

    // filter=per: STU3 matches % and /L (2); R4 also matches %{vol} via analysis "(percent) * 1" (3)
    let per_params = json!({
        "resourceType": "Parameters",
        "parameter": [
            {"name": "url", "valueUri": "http://hl7.org/fhir/ValueSet/ucum-common"},
            {"name": "filter", "valueString": "per"}
        ]
    });
    let view = catalog.view(vec![], &per_params);
    let r3_per = execute_release(Release::R3, &view, "ValueSet", "expand", &per_params).unwrap();
    assert_eq!(r3_per["expansion"]["total"], 2, "{r3_per}");
    let r4_per = execute_release(Release::R4, &view, "ValueSet", "expand", &per_params).unwrap();
    assert_eq!(r4_per["expansion"]["total"], 3, "{r4_per}");

    // filter=liter: STU3 matches /L (1); R4 also matches [iU]/L via analysis "(international unit) / (liter)" (2)
    let liter_params = json!({
        "resourceType": "Parameters",
        "parameter": [
            {"name": "url", "valueUri": "http://hl7.org/fhir/ValueSet/ucum-common"},
            {"name": "filter", "valueString": "liter"}
        ]
    });
    let view = catalog.view(vec![], &liter_params);
    let r3_liter =
        execute_release(Release::R3, &view, "ValueSet", "expand", &liter_params).unwrap();
    assert_eq!(r3_liter["expansion"]["total"], 1, "{r3_liter}");
    let r4_liter =
        execute_release(Release::R4, &view, "ValueSet", "expand", &liter_params).unwrap();
    assert_eq!(r4_liter["expansion"]["total"], 2, "{r4_liter}");
}

/// Real-edition regressions for Bug 1/2 (`i18np-r4-00049` SNOMED Tagalog unknown code) and
/// Bug 5 (`jtp-r5-00129`, `jtp-r3-00125`, `jtp-r4-00106` ICD-11 post-coordination).
#[test]
#[ignore = "requires FHIRSMITH_EDITIONS real edition DBs"]
fn real_editions_task252_sct_i18n_and_icd11_postcoord() {
    let root = crate::common::editions::edition_dir();
    let paths: Vec<PathBuf> = ["sct-intl-20260701.db", "icd11-mms-2026-01-t1.db"]
        .into_iter()
        .map(|f| root.join(f))
        .collect();
    for p in &paths {
        assert!(
            p.is_file(),
            "missing required edition DB for real_editions_task252_sct_i18n_and_icd11_postcoord: {}",
            p.display()
        );
    }
    let catalog = crate::common::editions::shared_catalog(&paths);

    // i18np-r4-00049: SNOMED unknown code localized in Tagalog via Unknown_Code_in_Version_SCT
    let sct_body = json!({
        "resourceType": "Parameters",
        "parameter": [
            {"name": "url", "valueUri": SCT},
            {"name": "code", "valueCode": "999999993250"},
            {"name": "__Accept-Language", "valueCode": "tl"}
        ]
    });
    let view = catalog.view(vec![], &sct_body);
    let sct_res =
        execute_release(Release::R4, &view, "CodeSystem", "validate-code", &sct_body).unwrap();
    let expected_sct = "Hindi kilalang code na '999999993250' sa CodeSystem na 'http://snomed.info/sct' version 'http://snomed.info/sct/900000000000207008/version/20260701' (International Edition)";
    assert_eq!(
        param(&sct_res, "message").unwrap()["valueString"],
        expected_sct
    );
    let sct_iss = &param(&sct_res, "issues").unwrap()["resource"]["issue"][0];
    assert_eq!(sct_iss["details"]["text"], expected_sct);
    assert_eq!(
        sct_iss["extension"][0]["valueString"],
        "Unknown_Code_in_Version"
    );

    // Bug 5a: jtp-r5-00129 — ValueSet/$validate-code with ICD-11 is-a filter & invalid ext
    let icd_vs_body = json!({
        "resourceType": "Parameters",
        "parameter": [
            {"name": "url", "valueUri": "urn:t252:icd11:isa"},
            {"name": "system", "valueUri": ICD11_MMS},
            {"name": "code", "valueCode": "NA00.2&NOTANEXT"},
            {
                "name": "tx-resource",
                "resource": {
                    "resourceType": "ValueSet",
                    "url": "urn:t252:icd11:isa",
                    "status": "active",
                    "compose": {
                        "include": [{
                            "system": ICD11_MMS,
                            "version": "2026-01",
                            "filter": [{"property": "concept", "op": "is-a", "value": "NA00.2"}]
                        }]
                    }
                }
            }
        ]
    });
    let view = catalog.view(vec![], &icd_vs_body);
    let icd_vs_res = execute_release(
        Release::R5,
        &view,
        "ValueSet",
        "validate-code",
        &icd_vs_body,
    )
    .unwrap();
    assert_eq!(param(&icd_vs_res, "result").unwrap()["valueBoolean"], false);
    assert_eq!(
        param(&icd_vs_res, "message").unwrap()["valueString"],
        "The provided code 'http://id.who.int/icd/release/11/mms#NA00.2&NOTANEXT' is not in the value set 'urn:t252:icd11:isa'; Unknown code 'NA00.2&NOTANEXT' in the CodeSystem 'http://id.who.int/icd/release/11/mms' version '2026-01'"
    );

    // Bug 5b: jtp-r3-00125 — display error precedes ICD11_PC_REQUIRED_AXIS_EMPTY
    let icd_r3_body = json!({
        "resourceType": "Parameters",
        "parameter": [
            {"name": "url", "valueUri": ICD11_MMS},
            {"name": "code", "valueCode": "5A11/9B71.0Z"},
            {"name": "displayLanguage", "valueCode": "es"},
            {"name": "display", "valueString": "Wrong PC Display 898731"}
        ]
    });
    let view = catalog.view(vec![], &icd_r3_body);
    let icd_r3_res = execute_release(
        Release::R3,
        &view,
        "CodeSystem",
        "validate-code",
        &icd_r3_body,
    )
    .unwrap();
    let r3_ids: Vec<&str> = param(&icd_r3_res, "issues").unwrap()["resource"]["issue"]
        .as_array()
        .unwrap()
        .iter()
        .map(|i| i["extension"][0]["valueString"].as_str().unwrap())
        .collect();
    assert_eq!(
        r3_ids,
        vec![
            "CODE_NOT_IN_NORMAL_FORM",
            "NO_VALID_DISPLAY_FOUND_NONE_FOR_LANG_ERR",
            "ICD11_PC_REQUIRED_AXIS_EMPTY"
        ]
    );

    // Bug 5b: jtp-r4-00106 — display error precedes ICD11_PC_AXIS_NOT_MULTIPLE
    let icd_r4_body = json!({
        "resourceType": "Parameters",
        "parameter": [
            {"name": "url", "valueUri": ICD11_MMS},
            {"name": "code", "valueCode": "NA00.2&XK8G&XK9K"},
            {"name": "displayLanguage", "valueCode": "en"},
            {"name": "display", "valueString": "Wrong PC Display 30e0ce"}
        ]
    });
    let view = catalog.view(vec![], &icd_r4_body);
    let icd_r4_res = execute_release(
        Release::R4,
        &view,
        "CodeSystem",
        "validate-code",
        &icd_r4_body,
    )
    .unwrap();
    let r4_ids: Vec<&str> = param(&icd_r4_res, "issues").unwrap()["resource"]["issue"]
        .as_array()
        .unwrap()
        .iter()
        .map(|i| i["extension"][0]["valueString"].as_str().unwrap())
        .collect();
    assert_eq!(
        r4_ids,
        vec![
            "CODE_NOT_IN_NORMAL_FORM",
            "Display_Name_for__should_be_one_of__instead_of",
            "ICD11_PC_AXIS_NOT_MULTIPLE"
        ]
    );
}
