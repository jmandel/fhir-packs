//! Regression tests for Task 244 Seed 1 VCL, BCP-47, Compose/Supplement, Validation-Order,
//! and Parameter-Order parity fixes.
use crate::common::fhir::{params_named as param, run};
use fhirsmith_next::{Catalog, engine::execute_release, release::Release};
use serde_json::{Value, json};
use std::sync::Arc;

fn run_release_err(
    catalog: &Arc<Catalog>,
    release: Release,
    kind: &str,
    operation: &str,
    params: Vec<Value>,
) -> fhirsmith_next::TxError {
    let p = json!({"resourceType":"Parameters","parameter":params});
    execute_release(release, &catalog.view(vec![], &p), kind, operation, &p).unwrap_err()
}

fn issue_list(answer: &Value) -> Vec<(String, String)> {
    param(answer, "issues")
        .first()
        .map(|p| {
            p["resource"]["issue"]
                .as_array()
                .unwrap()
                .iter()
                .map(|i| {
                    let id = i["extension"][0]["valueString"]
                        .as_str()
                        .unwrap_or("")
                        .to_owned();
                    let text = i["details"]["text"].as_str().unwrap_or("").to_owned();
                    (id, text)
                })
                .collect()
        })
        .unwrap_or_default()
}

/// Case `advg-r4-00130`: BCP-47 `$expand` only enumerates the three filter combinations without
/// `script = ...` (`language`, `region`, `language + region`), matching `tx/cs/cs-lang.js:576-586`.
/// Any filter combination containing `script = ...` returns 422 `CODESYSTEM_NOT_ENUMERABLE`.
#[test]
fn bcp47_expand_rejects_script_equality_filters() {
    use std::io::Write;
    let mut lang_file = tempfile::NamedTempFile::new().unwrap();
    write!(
        lang_file,
        "Type: language\nSubtag: en\nDescription: English\n%%\n\
         Type: script\nSubtag: Latn\nDescription: Latin\n%%\n\
         Type: region\nSubtag: US\nDescription: United States\n"
    )
    .unwrap();
    let catalog = Arc::new(
        Catalog::load(vec![], vec![])
            .unwrap()
            .with_registry_files(Some(lang_file.path()), None, None)
            .unwrap(),
    );

    let expand_filters = |filters: Value| {
        let vs = json!({
            "resourceType": "ValueSet",
            "url": "urn:t244:bcp47:vs",
            "status": "active",
            "compose": {
                "include": [{
                    "system": "urn:ietf:bcp:47",
                    "filter": filters
                }]
            }
        });
        let p = json!({
            "resourceType": "Parameters",
            "parameter": [
                {"name": "valueSet", "resource": vs},
                {"name": "count", "valueInteger": 5}
            ]
        });
        execute_release(
            Release::R4,
            &catalog.view(vec![], &p),
            "ValueSet",
            "expand",
            &p,
        )
    };

    // language=en + script=Latn (exact advg-r4-00130 filter): 422 CODESYSTEM_NOT_ENUMERABLE
    let err = expand_filters(json!([
        {"property": "language", "op": "=", "value": "en"},
        {"property": "script", "op": "=", "value": "Latn"}
    ]))
    .unwrap_err();
    assert_eq!(err.status, 422);
    assert_eq!(err.code, "not-supported");
    assert_eq!(
        err.outcome()["issue"][0]["extension"][0]["valueString"],
        "CODESYSTEM_NOT_ENUMERABLE"
    );
    assert_eq!(
        err.message,
        "This filter on urn:ietf:bcp:47 cannot be expanded"
    );

    // script=Latn alone and language+region+script: also 422 CODESYSTEM_NOT_ENUMERABLE
    for filters in [
        json!([{"property": "script", "op": "=", "value": "Latn"}]),
        json!([
            {"property": "language", "op": "=", "value": "en"},
            {"property": "region", "op": "=", "value": "US"},
            {"property": "script", "op": "=", "value": "Latn"}
        ]),
    ] {
        let err = expand_filters(filters).unwrap_err();
        assert_eq!(err.status, 422);
        assert_eq!(
            err.outcome()["issue"][0]["extension"][0]["valueString"],
            "CODESYSTEM_NOT_ENUMERABLE"
        );
    }

    // language=en alone and language=en + region=US remain enumerable (200)
    let ok_lang = expand_filters(json!([
        {"property": "language", "op": "=", "value": "en"}
    ]))
    .unwrap();
    let codes: Vec<&str> = ok_lang["expansion"]["contains"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["code"].as_str().unwrap())
        .collect();
    assert_eq!(codes, vec!["en", "en-US"]);

    let ok_both = expand_filters(json!([
        {"property": "language", "op": "=", "value": "en"},
        {"property": "region", "op": "=", "value": "US"}
    ]))
    .unwrap();
    let codes: Vec<&str> = ok_both["expansion"]["contains"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["code"].as_str().unwrap())
        .collect();
    assert_eq!(codes, vec!["en-US", "en-Latn-US"]);
}

/// Case `advp-r4-00008`: `$validate-code` emits `CODESYSTEM_VERSION_NEEDED` before
/// `VALUESET_VERSION_CHECK`, matching `tx/workers/validate.js:1146-1155`.
#[test]
fn validate_code_emits_version_needed_before_version_check() {
    let cs_v1 = json!({
        "resourceType": "CodeSystem",
        "url": "urn:t244:ver:cs",
        "version": "1.0.0",
        "status": "active",
        "content": "fragment",
        "concept": [{"code": "R0", "display": "Root R0 v1"}]
    });
    let cs_v2 = json!({
        "resourceType": "CodeSystem",
        "url": "urn:t244:ver:cs",
        "version": "2.0.0",
        "status": "active",
        "versionNeeded": true,
        "content": "fragment",
        "concept": [{"code": "R0", "display": "Root R0 v2"}]
    });
    let vs = json!({
        "resourceType": "ValueSet",
        "url": "urn:t244:ver:vs",
        "status": "active",
        "compose": {
            "include": [{"system": "urn:t244:ver:cs", "version": "9.9.9"}]
        }
    });
    let catalog = Arc::new(Catalog::load(vec![], vec![]).unwrap());
    let answer = run(
        &catalog,
        "ValueSet",
        "validate-code",
        vec![
            json!({"name": "valueSet", "resource": vs}),
            json!({"name": "tx-resource", "resource": cs_v1}),
            json!({"name": "tx-resource", "resource": cs_v2}),
            json!({"name": "system-version", "valueCanonical": "urn:t244:ver:cs|1.0.0"}),
            json!({"name": "force-system-version", "valueCanonical": "urn:t244:ver:cs|2.0.0"}),
            json!({"name": "check-system-version", "valueCanonical": "urn:t244:ver:cs|1.0.0"}),
            json!({"name": "default-to-latest-version", "valueBoolean": false}),
            json!({"name": "system", "valueUri": "urn:t244:ver:cs"}),
            json!({"name": "code", "valueCode": "R0"}),
        ],
    );
    let ids: Vec<String> = issue_list(&answer).into_iter().map(|(id, _)| id).collect();
    assert_eq!(
        ids,
        vec![
            "CODESYSTEM_VERSION_NEEDED".to_owned(),
            "VALUESET_VERSION_CHECK".to_owned()
        ]
    );
}

/// Case `advp-r5-00017`: In `$validate-code`, when a `compose.include` has both a local `system`
/// filter and `valueSet` imports, failing the local filter short-circuits before descending into
/// the imported ValueSet chain (`tx/workers/validate.js:875-900`), so draft CodeSystem status
/// warnings from deeper ValueSets (`d3`) are not emitted.
#[test]
fn validate_code_skips_import_chain_status_when_local_filter_rejects() {
    let cs = json!({
        "resourceType": "CodeSystem",
        "url": "urn:t244:chain:cs",
        "version": "1.0",
        "status": "draft",
        "versionNeeded": true,
        "content": "complete",
        "property": [{"code": "group", "uri": "urn:t244:prop:group", "type": "code"}],
        "concept": [
            {
                "code": "R0",
                "display": "Root R0",
                "property": [{"code": "group", "valueCode": "gC"}]
            },
            {
                "code": "R1",
                "display": "Root R1",
                "property": [{"code": "group", "valueCode": "gB"}]
            }
        ]
    });
    let vs_d3 = json!({
        "resourceType": "ValueSet",
        "url": "urn:t244:chain:vs:d3",
        "version": "1.0",
        "status": "active",
        "compose": {
            "inactive": false,
            "include": [{
                "system": "urn:t244:chain:cs",
                "filter": [{"property": "group", "op": "=", "value": "gA"}]
            }]
        }
    });
    let vs_d2 = json!({
        "resourceType": "ValueSet",
        "url": "urn:t244:chain:vs:d2",
        "version": "1.0",
        "status": "active",
        "compose": {"include": [{"valueSet": ["urn:t244:chain:vs:d3"]}]}
    });
    let vs_d1 = json!({
        "resourceType": "ValueSet",
        "url": "urn:t244:chain:vs:d1",
        "version": "1.0",
        "status": "active",
        "compose": {"include": [{"valueSet": ["urn:t244:chain:vs:d2"]}]}
    });
    let vs_d0 = json!({
        "resourceType": "ValueSet",
        "url": "urn:t244:chain:vs:d0",
        "version": "1.0",
        "status": "active",
        "compose": {
            "include": [{
                "system": "urn:t244:chain:cs",
                "filter": [{"property": "group", "op": "in", "value": "gA,gB"}],
                "valueSet": ["urn:t244:chain:vs:d1"]
            }]
        }
    });
    let catalog = Arc::new(Catalog::load(vec![], vec![]).unwrap());
    let base_params = |code: &str| {
        vec![
            json!({"name": "url", "valueUri": "urn:t244:chain:vs:d0"}),
            json!({"name": "tx-resource", "resource": vs_d2}),
            json!({"name": "tx-resource", "resource": vs_d3}),
            json!({"name": "tx-resource", "resource": vs_d1}),
            json!({"name": "tx-resource", "resource": cs}),
            json!({"name": "tx-resource", "resource": vs_d0}),
            json!({"name": "system", "valueUri": "urn:t244:chain:cs"}),
            json!({"name": "code", "valueCode": code}),
        ]
    };

    // R0 fails d0's local filter (gC not in gA,gB) -> never visits d1..d3 -> only 1 draft status issue.
    let ans_r0 = run(&catalog, "ValueSet", "validate-code", base_params("R0"));
    let issues_r0 = issue_list(&ans_r0);
    let ids_r0: Vec<&str> = issues_r0.iter().map(|(id, _)| id.as_str()).collect();
    assert_eq!(
        ids_r0,
        vec![
            "CODESYSTEM_VERSION_NEEDED",
            "MSG_DRAFT_SRC_STATUS",
            "None_of_the_provided_codes_are_in_the_value_set_one",
        ]
    );
    assert!(issues_r0[1].1.contains("urn:t244:chain:vs:d0|1.0"));

    // R1 passes d0's local filter (gB in gA,gB) -> visits d1..d3 -> emits draft status for both d0 and d3.
    let ans_r1 = run(&catalog, "ValueSet", "validate-code", base_params("R1"));
    let draft_texts: Vec<String> = issue_list(&ans_r1)
        .into_iter()
        .filter(|(id, _)| id == "MSG_DRAFT_SRC_STATUS")
        .map(|(_, t)| t)
        .collect();
    assert_eq!(draft_texts.len(), 2);
    assert!(draft_texts[0].contains("urn:t244:chain:vs:d0|1.0"));
    assert!(draft_texts[1].contains("urn:t244:chain:vs:d3|1.0"));
}

/// Cases `advp-r5-00021` and `advp-r5-00025`: Stacked supplements declaring the same filter
/// property order `$expand` `contains` (and consequently `expansion.property`) by first appearance
/// across all declaring supplements having ANY value for that property, matching JS
/// `SupplementPropertyFilter` Map key insertion order (`tx/workers/supplement-filters.js:25-51,95-97`).
#[test]
fn expand_stacked_supplement_filter_preserves_map_key_order() {
    let cs = json!({
        "resourceType": "CodeSystem",
        "url": "urn:t244:supp:cs",
        "version": "1.0",
        "status": "active",
        "content": "complete",
        "property": [
            {"code": "group", "uri": "urn:t244:prop:group", "type": "code"},
            {"code": "status", "uri": "http://hl7.org/fhir/concept-properties#status", "type": "code"}
        ],
        "concept": [
            {
                "code": "R0",
                "display": "Root R0",
                "property": [
                    {"code": "group", "valueCode": "gA"},
                    {"code": "status", "valueCode": "active"}
                ],
                "concept": [{
                    "code": "R0_0",
                    "display": "Child R0_0",
                    "concept": [{
                        "code": "R0_0_G",
                        "display": "Grandchild R0_0_G"
                    }]
                }]
            },
            {
                "code": "R1",
                "display": "Root R1",
                "concept": [
                    {"code": "R1_0", "display": "Child R1_0"},
                    {
                        "code": "R1_1",
                        "display": "Child R1_1",
                        "property": [
                            {"code": "status", "valueCode": "retired"},
                            {"code": "group", "valueCode": "gB"}
                        ]
                    }
                ]
            }
        ]
    });
    let supp_l1 = json!({
        "resourceType": "CodeSystem",
        "url": "urn:t244:supp:L1",
        "version": "1.1.0",
        "status": "active",
        "content": "supplement",
        "supplements": "urn:t244:supp:cs|1.0",
        "property": [
            {"code": "suppProp1", "uri": "urn:t244:prop:suppProp1", "type": "string"},
            {"code": "suppTier", "uri": "urn:t244:prop:suppTier", "type": "code"}
        ],
        "concept": [
            {"code": "R0_0", "property": [{"code": "suppTier", "valueCode": "tier1"}]},
            {"code": "R0", "property": [{"code": "suppTier", "valueCode": "tier1"}]},
            {"code": "R1", "property": [{"code": "suppTier", "valueCode": "tier1"}]},
            {"code": "R1_0", "property": [{"code": "suppTier", "valueCode": "tier1"}]}
        ]
    });
    let supp_l0 = json!({
        "resourceType": "CodeSystem",
        "url": "urn:t244:supp:L0",
        "version": "1.0.0",
        "status": "active",
        "content": "supplement",
        "supplements": "urn:t244:supp:cs|1.0",
        "property": [
            {"code": "suppProp0", "uri": "urn:t244:prop:suppProp0", "type": "string"},
            {"code": "suppTier", "uri": "urn:t244:prop:suppTier", "type": "code"}
        ],
        "concept": [
            {"code": "R1_1", "property": [{"code": "suppTier", "valueCode": "tier0"}]},
            {"code": "R1_0", "property": [{"code": "suppTier", "valueCode": "tier0"}]},
            {"code": "R0_0_G", "property": [{"code": "suppTier", "valueCode": "tier0"}]},
            {"code": "R0", "property": [{"code": "suppTier", "valueCode": "tier0"}]}
        ]
    });
    let vs = json!({
        "resourceType": "ValueSet",
        "url": "urn:t244:supp:vs",
        "status": "active",
        "extension": [
            {
                "url": "http://hl7.org/fhir/StructureDefinition/valueset-supplement",
                "valueCanonical": "urn:t244:supp:L0"
            },
            {
                "url": "http://hl7.org/fhir/StructureDefinition/valueset-supplement",
                "valueCanonical": "urn:t244:supp:L1"
            }
        ],
        "compose": {
            "include": [{
                "system": "urn:t244:supp:cs",
                "filter": [{"property": "suppTier", "op": "=", "value": "tier0"}]
            }]
        }
    });
    let catalog = Arc::new(Catalog::load(vec![], vec![]).unwrap());
    let params = json!({
        "resourceType": "Parameters",
        "parameter": [
            {"name": "valueSet", "resource": vs},
            {"name": "useSupplement", "valueCanonical": "urn:t244:supp:L0"},
            {"name": "useSupplement", "valueCanonical": "urn:t244:supp:L1"},
            {"name": "tx-resource", "resource": supp_l1},
            {"name": "tx-resource", "resource": supp_l0},
            {"name": "tx-resource", "resource": cs},
            {"name": "property", "valueCode": "*"},
        ]
    });
    let expanded = execute_release(
        Release::R5,
        &catalog.view(vec![], &params),
        "ValueSet",
        "expand",
        &params,
    )
    .unwrap();
    let codes: Vec<&str> = expanded["expansion"]["contains"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["code"].as_str().unwrap())
        .collect();
    assert_eq!(codes, vec!["R0", "R1_0", "R1_1", "R0_0_G"]);

    // Because R0 comes first, `group` is recorded before `status` in `expansion.property`.
    let first_prop = expanded["expansion"]["property"][0]["code"]
        .as_str()
        .unwrap();
    assert_eq!(first_prop, "group");
}

/// Cases `advp-r5-00042` and `advp-r5-00050`: `displayLanguage` and `system-version` are
/// validated in request parameter order (`tx/params.js:329-388`), so whichever invalid parameter
/// appears first determines the 400 OperationOutcome.
#[test]
fn expand_validates_display_language_and_version_rules_in_request_order() {
    let cs = json!({
        "resourceType": "CodeSystem",
        "url": "urn:t244:order:cs",
        "version": "1.0",
        "status": "active",
        "content": "complete",
        "concept": [{"code": "A", "display": "Alpha"}]
    });
    let vs = json!({
        "resourceType": "ValueSet",
        "url": "urn:t244:order:vs",
        "status": "active",
        "compose": {"include": [{"system": "urn:t244:order:cs"}]}
    });
    let catalog = Arc::new(Catalog::load(vec![], vec![]).unwrap());

    for release in [Release::R4, Release::R5] {
        // displayLanguage before system-version -> INVALID_DISPLAY_NAME (processing / invalid-display)
        let err = run_release_err(
            &catalog,
            release,
            "ValueSet",
            "expand",
            vec![
                json!({"name": "valueSet", "resource": vs}),
                json!({"name": "tx-resource", "resource": cs}),
                json!({"name": "displayLanguage", "valueCode": "السكري"}),
                json!({"name": "system-version", "valueCanonical": "urn:t244:bad:no-pipe"}),
            ],
        );
        assert_eq!(err.status, 400);
        assert_eq!(err.code, "processing");
        let oo = err.outcome();
        assert_eq!(
            oo["issue"][0]["details"]["coding"][0]["code"],
            "invalid-display"
        );
        assert_eq!(
            oo["issue"][0]["extension"][0]["valueString"],
            "INVALID_DISPLAY_NAME"
        );

        // system-version before displayLanguage -> TX_PARAM_VERSION_RULE_INVALID (invalid / invalid-data)
        let err = run_release_err(
            &catalog,
            release,
            "ValueSet",
            "expand",
            vec![
                json!({"name": "valueSet", "resource": vs}),
                json!({"name": "tx-resource", "resource": cs}),
                json!({"name": "system-version", "valueCanonical": "urn:t244:bad:no-pipe"}),
                json!({"name": "displayLanguage", "valueCode": "السكري"}),
            ],
        );
        assert_eq!(err.status, 400);
        assert_eq!(err.code, "invalid");
        let oo = err.outcome();
        assert_eq!(
            oo["issue"][0]["details"]["coding"][0]["code"],
            "invalid-data"
        );
        assert_eq!(
            oo["issue"][0]["extension"][0]["valueString"],
            "TX_PARAM_VERSION_RULE_INVALID"
        );
    }
}

/// Case `advg-r4-00068`: VCL `of` filter (`{alpha1,alpha1}.parent;(concept<<alpha1)`) resolves
/// the `parent` property of `alpha1` (`alpha`) unioned with `alpha1` (`total: 2`), per VCL spec
/// (upstream JS `tx/workers/expand.js:1712` currently ignores `fc._op` for the R6 `of` extension).
#[test]
fn vcl_of_filter_expands_property_values_of_codes() {
    let cs = json!({
        "resourceType": "CodeSystem",
        "url": "urn:t244:vcl:cs",
        "version": "1.0",
        "status": "active",
        "content": "complete",
        "hierarchyMeaning": "is-a",
        "property": [{
            "code": "parent",
            "uri": "http://hl7.org/fhir/concept-properties#parent",
            "type": "code"
        }],
        "concept": [{
            "code": "root",
            "display": "Root",
            "concept": [{
                "code": "alpha",
                "display": "Alpha",
                "concept": [{"code": "alpha1", "display": "Alpha One"}]
            }]
        }]
    });
    let catalog = Arc::new(Catalog::load(vec![], vec![]).unwrap());
    let expanded = run(
        &catalog,
        "ValueSet",
        "expand",
        vec![
            json!({
                "name": "url",
                "valueUri": "http://fhir.org/VCL?v1=%28urn%3At244%3Avcl%3Acs%29%28%7Balpha1%2Calpha1%7D.parent%3B%28concept%3C%3Calpha1%29%29"
            }),
            json!({"name": "tx-resource", "resource": cs}),
        ],
    );
    assert_eq!(expanded["expansion"]["total"], 2);
    assert_eq!(expanded["expansion"]["contains"][0]["code"], "alpha");
    assert_eq!(
        expanded["expansion"]["contains"][0]["contains"][0]["code"],
        "alpha1"
    );
}
