//! Regression tests for Task 243 core Rust engine parity fixes (Campaign 1 v6 & Campaign 2 v4).
use crate::common::fhir::{params_named as param, run};
use fhirsmith_next::{
    Catalog,
    engine::{execute, execute_release},
    release::Release,
};
use serde_json::{Value, json};
use std::sync::Arc;

fn issue_ids(answer: &Value) -> Vec<(String, Option<Vec<String>>)> {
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
                    let expr = i.get("expression").and_then(|e| {
                        e.as_array().map(|a| {
                            a.iter()
                                .filter_map(|v| v.as_str().map(str::to_owned))
                                .collect()
                        })
                    });
                    (id, expr)
                })
                .collect()
        })
        .unwrap_or_default()
}

/// Cases `lk-r4-00140`, `lk-r5-00021`, `lk-r5-00144`, `lk-r5-00152`:
/// `$lookup` `parent`/`child` `description` on CodeSystem resources follows `FhirCodeSystemProvider.display()`:
/// - checks supplements first (`_displayFromSupplements`), even for synonym designations matching the working language;
/// - falls back to `concept.display?.trim() || ''` (empty string when base concept has no `display`, not a non-matching designation).
#[test]
fn lookup_parent_and_child_description_uses_supplement_and_base_display() {
    let cs = json!({
        "resourceType": "CodeSystem",
        "url": "urn:t243:cs:rel",
        "version": "1.0",
        "status": "active",
        "content": "complete",
        "hierarchyMeaning": "is-a",
        "property": [
            {"code": "parent", "uri": "http://hl7.org/fhir/concept-properties#parent", "type": "code"}
        ],
        "concept": [
            {
                "code": "C1",
                "designation": [{
                    "language": "de",
                    "use": {"system": "http://snomed.info/sct", "code": "900000000000013009"},
                    "value": "Deutsch beta C1"
                }],
                "concept": [
                    {"code": "D1", "display": "Child D1"}
                ]
            },
            {
                "code": "DAG_SHARED",
                "display": "Shared DAG Child",
                "property": [
                    {"code": "parent", "valueCode": "C1"},
                    {"code": "parent", "valueCode": "D1"}
                ]
            }
        ]
    });
    let supp = json!({
        "resourceType": "CodeSystem",
        "url": "urn:t243:supp:rel",
        "status": "active",
        "content": "supplement",
        "supplements": "urn:t243:cs:rel",
        "concept": [{
            "code": "DAG_SHARED",
            "designation": [
                {"language": "es", "value": "Espanol DAG_SHARED"},
                {"language": "en", "use": {"system": "http://snomed.info/sct", "code": "900000000000013009"}, "value": "SuppSyn DAG_SHARED"}
            ]
        }]
    });
    let catalog = Arc::new(Catalog::load(vec![], vec![]).unwrap());
    let answer = run(
        &catalog,
        "CodeSystem",
        "lookup",
        vec![
            json!({"name": "system", "valueUri": "urn:t243:cs:rel"}),
            json!({"name": "code", "valueCode": "D1"}),
            json!({"name": "useSupplement", "valueCanonical": "urn:t243:supp:rel"}),
            json!({"name": "tx-resource", "resource": cs}),
            json!({"name": "tx-resource", "resource": supp}),
        ],
    );
    // Updated for PR #492 `91019b30` / ISS-11: displayless relative (`C1`) omits empty
    // `description`, while supplemented relative (`DAG_SHARED`) still emits its display.
    let rel_desc = |prop_code: &str, target: &str| -> Option<String> {
        param(&answer, "property").into_iter().find_map(|p| {
            let parts = p["part"].as_array()?;
            if parts.first()?["valueCode"] == prop_code && parts.get(1)?["valueCode"] == target {
                parts
                    .get(2)
                    .and_then(|v| v["valueString"].as_str())
                    .map(str::to_owned)
            } else {
                None
            }
        })
    };
    assert_eq!(rel_desc("parent", "C1"), None);
    assert_eq!(
        rel_desc("child", "DAG_SHARED").as_deref(),
        Some("SuppSyn DAG_SHARED")
    );
}

/// Case `lk-r4-00093`:
/// `http://terminology.hl7.org/CodeSystem/designation-usage#display` counts as a display
/// designation for `displayLanguage` coverage, so no fallback warning is emitted.
#[test]
fn lookup_display_language_counts_designation_usage_display() {
    let cs = json!({
        "resourceType": "CodeSystem",
        "url": "urn:t243:cs:desig-display",
        "version": "1.0",
        "status": "active",
        "content": "complete",
        "concept": [{
            "code": "C1",
            "designation": [
                {
                    "language": "de",
                    "use": {"system": "http://snomed.info/sct", "code": "900000000000013009"},
                    "value": "Deutsch C1"
                },
                {
                    "language": "en",
                    "use": {
                        "system": "http://terminology.hl7.org/CodeSystem/designation-usage",
                        "code": "display"
                    },
                    "value": "Alt serum C1"
                }
            ]
        }]
    });
    let catalog = Arc::new(Catalog::load(vec![], vec![cs]).unwrap());
    let answer = run(
        &catalog,
        "CodeSystem",
        "lookup",
        vec![
            json!({"name": "system", "valueUri": "urn:t243:cs:desig-display"}),
            json!({"name": "code", "valueCode": "C1"}),
            json!({"name": "displayLanguage", "valueCode": "en-US"}),
        ],
    );
    assert_eq!(param(&answer, "display")[0]["valueString"], "Alt serum C1");
    assert!(
        param(&answer, "warning").is_empty(),
        "unexpected fallback warning: {answer}"
    );
}

/// Cases `v2mut-r4-00004`, `v2mut-r5-00018`:
/// `ValueSet/$validate-code` with a relative/non-absolute `system` parameter emits
/// `Terminology_TX_System_Relative` (with no `expression` for plain `system`+`code` mode),
/// then `UNKNOWN_CODESYSTEM`, then `None_of_the_provided_codes_are_in_the_value_set_one`.
#[test]
fn validate_value_set_relative_system_issue_order_and_expression() {
    let cs = json!({
        "resourceType": "CodeSystem",
        "url": "http://hl7.org/fhir/administrative-gender",
        "version": "4.0.1",
        "status": "active",
        "content": "complete",
        "concept": [{"code": "male", "display": "Male"}]
    });
    let vs = json!({
        "resourceType": "ValueSet",
        "url": "http://hl7.org/fhir/ValueSet/administrative-gender",
        "version": "4.0.1",
        "status": "active",
        "compose": {"include": [{"system": "http://hl7.org/fhir/administrative-gender"}]}
    });
    let catalog = Arc::new(Catalog::load(vec![], vec![cs, vs]).unwrap());
    let answer = run(
        &catalog,
        "ValueSet",
        "validate-code",
        vec![
            json!({"name": "url", "valueUri": "http://hl7.org/fhir/ValueSet/administrative-gender"}),
            json!({"name": "system", "valueString": "\"http://hl7.org/fhir/administrative-gender\""}),
            json!({"name": "code", "valueCode": "male"}),
        ],
    );
    assert_eq!(param(&answer, "result")[0]["valueBoolean"], false);
    assert_eq!(
        issue_ids(&answer),
        vec![
            ("Terminology_TX_System_Relative".to_owned(), None),
            (
                "UNKNOWN_CODESYSTEM".to_owned(),
                Some(vec!["system".to_owned()])
            ),
            (
                "None_of_the_provided_codes_are_in_the_value_set_one".to_owned(),
                Some(vec!["code".to_owned()])
            ),
        ]
    );
}

/// Cases `expand_compose-r4-00023`, `00096`, `00099`, `expand_compose-r5-00033`:
/// Each imported ValueSet's unknown-code warnings remain in its own contained OperationOutcome
/// (`oo1`, `oo2`, ...) and `exclude` imports are collected before `include` imports.
#[test]
fn expand_imported_unknown_codes_emit_separate_outcomes_exclude_first() {
    let cs = json!({
        "resourceType": "CodeSystem",
        "url": "urn:t243:cs:imp",
        "version": "1.0",
        "status": "active",
        "content": "complete",
        "concept": [{"code": "A", "display": "Alpha"}, {"code": "B", "display": "Beta"}]
    });
    let vs_inc = json!({
        "resourceType": "ValueSet",
        "url": "urn:t243:vs:inc",
        "status": "active",
        "compose": {"include": [{"system": "urn:t243:cs:imp", "concept": [{"code": "A"}, {"code": "BAD_INC"}]}]}
    });
    let vs_exc = json!({
        "resourceType": "ValueSet",
        "url": "urn:t243:vs:exc",
        "status": "active",
        "compose": {"include": [{"system": "urn:t243:cs:imp", "concept": [{"code": "B"}, {"code": "BAD_EXC"}]}]}
    });
    let vs_root = json!({
        "resourceType": "ValueSet",
        "url": "urn:t243:vs:root",
        "status": "active",
        "compose": {
            "include": [{"valueSet": ["urn:t243:vs:inc"]}],
            "exclude": [{"valueSet": ["urn:t243:vs:exc"]}]
        }
    });
    let catalog = Arc::new(Catalog::load(vec![], vec![cs, vs_inc, vs_exc, vs_root]).unwrap());
    let answer = run(
        &catalog,
        "ValueSet",
        "expand",
        vec![json!({"name": "url", "valueUri": "urn:t243:vs:root"})],
    );
    let contained = answer["contained"].as_array().unwrap();
    assert_eq!(contained.len(), 2, "expected oo1 and oo2: {answer}");
    assert_eq!(contained[0]["id"], "oo1");
    assert!(
        contained[0]["issue"][0]["details"]["text"]
            .as_str()
            .unwrap()
            .contains("BAD_EXC"),
        "expected exclude import warning in oo1: {contained:?}"
    );
    assert_eq!(contained[1]["id"], "oo2");
    assert!(
        contained[1]["issue"][0]["details"]["text"]
            .as_str()
            .unwrap()
            .contains("BAD_INC"),
        "expected include import warning in oo2: {contained:?}"
    );
    let ext_refs: Vec<&str> = answer["expansion"]["extension"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|e| e["url"] == "http://hl7.org/fhir/StructureDefinition/expansion-issue")
        .filter_map(|e| e["valueReference"]["reference"].as_str())
        .collect();
    assert_eq!(ext_refs, vec!["#oo1", "#oo2"]);
}

/// Case `expand_compose-r4-00009`:
/// Distinct versions of a CodeSystem referenced across different imported ValueSets do not
/// set `doingVersion` on the outer ValueSet or force `contains[].version` onto included codes.
#[test]
fn expand_imported_distinct_versions_do_not_force_version_on_contains() {
    let cs_a = json!({
        "resourceType": "CodeSystem",
        "url": "urn:t243:cs:main",
        "version": "1.0",
        "status": "active",
        "content": "complete",
        "concept": [{"code": "M1", "display": "Main 1"}]
    });
    let cs_v1 = json!({
        "resourceType": "CodeSystem",
        "url": "urn:t243:cs:multi",
        "version": "1.0",
        "status": "active",
        "content": "complete",
        "concept": [{"code": "X1", "display": "X1"}]
    });
    let cs_v2 = json!({
        "resourceType": "CodeSystem",
        "url": "urn:t243:cs:multi",
        "version": "2.0",
        "status": "active",
        "content": "complete",
        "concept": [{"code": "X2", "display": "X2"}]
    });
    let vs1 = json!({
        "resourceType": "ValueSet",
        "url": "urn:t243:vs:v1",
        "status": "active",
        "compose": {"include": [
            {"system": "urn:t243:cs:main", "concept": [{"code": "M1"}]},
            {"system": "urn:t243:cs:multi", "version": "1.0", "concept": [{"code": "MISSING"}]}
        ]}
    });
    let vs2 = json!({
        "resourceType": "ValueSet",
        "url": "urn:t243:vs:v2",
        "status": "active",
        "compose": {"include": [
            {"system": "urn:t243:cs:multi", "version": "2.0", "concept": [{"code": "X2"}]}
        ]}
    });
    let vs_root = json!({
        "resourceType": "ValueSet",
        "url": "urn:t243:vs:outer",
        "status": "active",
        "compose": {"include": [
            {"valueSet": ["urn:t243:vs:v1"]},
            {"valueSet": ["urn:t243:vs:v2"]}
        ]}
    });
    let catalog =
        Arc::new(Catalog::load(vec![], vec![cs_a, cs_v1, cs_v2, vs1, vs2, vs_root]).unwrap());
    let answer = run(
        &catalog,
        "ValueSet",
        "expand",
        vec![json!({"name": "url", "valueUri": "urn:t243:vs:outer"})],
    );
    let contains = answer["expansion"]["contains"].as_array().unwrap();
    assert_eq!(contains.len(), 2);
    for row in contains {
        assert!(
            row.get("version").is_none(),
            "unexpected version on imported contains row: {row}"
        );
    }
}

/// Cases `gf-expand_grammar_finite-r4-00038`, `00084`:
/// Whole-system UCUM `$expand` with `includeDesignations=true` expands via `ucum-common`,
/// whose display is the expansion's display.
#[test]
fn expand_ucum_whole_system_include_designations_carries_ucum_common_display() {
    let ucum_common = json!({
        "resourceType": "ValueSet",
        "url": "http://hl7.org/fhir/ValueSet/ucum-common",
        "status": "active",
        "compose": {
            "include": [{
                "system": "http://unitsofmeasure.org",
                "concept": [
                    {"code": "%", "display": "percent"},
                    {"code": "mg", "display": "milligram"}
                ]
            }]
        }
    });
    let vs = json!({
        "resourceType": "ValueSet",
        "url": "urn:t243:vs:ucum-whole",
        "status": "active",
        "compose": {"include": [{"system": "http://unitsofmeasure.org"}]}
    });
    let catalog = Arc::new(Catalog::load(vec![], vec![ucum_common, vs]).unwrap());
    let answer = run(
        &catalog,
        "ValueSet",
        "expand",
        vec![
            json!({"name": "url", "valueUri": "urn:t243:vs:ucum-whole"}),
            json!({"name": "includeDesignations", "valueBoolean": true}),
        ],
    );
    let first = &answer["expansion"]["contains"][0];
    assert_eq!(first["code"], "%");
    // (FHIRsmith d7681bf9/fd98355a: the value set's display in place of UCUM's, which is only
    // advisory, so UCUM's designations are all listed: replay R4 1379)
    assert_eq!(first["display"], "percent");
    let pfl = json!({"system":"http://terminology.hl7.org/CodeSystem/hl7TermMaintInfra",
        "code":"preferredForLanguage","display":"Preferred For Language"});
    assert_eq!(
        first["designation"],
        json!([
            {"language":"en","use":pfl,"value":"%"},
            {"language":"en","use":pfl,"value":"(percent)"},
            {"language":"en","use":{"system":"http://snomed.info/sct","code":"900000000000013009"},"value":"percent"}
        ]),
        "{answer}"
    );
}

/// Cases `vcombo-r4-00032`, `vcombo-r5-00030`, `vcombo-r4-00036`:
/// Localized `$validate-code` summary `message` segments are re-sorted in JS UTF-16 order
/// even when `information` issues are absent from `message` or when a message contains `"; "`.
#[test]
fn validate_localized_messages_resort_in_js_utf16_order() {
    let cs = json!({
        "resourceType": "CodeSystem",
        "url": "urn:t243:cs:loc",
        "version": "1.0",
        "status": "active",
        "content": "complete",
        "property": [
            {"code": "status", "uri": "http://hl7.org/fhir/concept-properties#status", "type": "code"}
        ],
        "concept": [
            {
                "code": "A1",
                "display": "Alpha Active Leaf",
                "designation": [{"language": "de", "value": "Alpha Aktiv"}]
            },
            {
                "code": "A2",
                "display": "Alpha Retired Leaf",
                "designation": [{"language": "de", "value": "Alpha Inaktiv"}],
                "property": [{"code": "status", "valueCode": "retired"}]
            }
        ]
    });
    let vs = json!({
        "resourceType": "ValueSet",
        "url": "urn:t243:vs:loc",
        "version": "1.0",
        "status": "active",
        "compose": {"include": [{"system": "urn:t243:cs:loc"}]}
    });
    let catalog = Arc::new(Catalog::load(vec![], vec![cs, vs]).unwrap());
    let answer = run(
        &catalog,
        "ValueSet",
        "validate-code",
        vec![
            json!({"name": "url", "valueUri": "urn:t243:vs:loc"}),
            json!({
                "name": "codeableConcept",
                "valueCodeableConcept": {
                    "coding": [
                        {"system": "urn:t243:cs:loc", "code": "A2", "display": "Alpha Retired Leaf"},
                        {"system": "urn:t243:cs:loc", "code": "A2", "display": "Mismatched Display"}
                    ]
                }
            }),
            json!({"name": "__Accept-Language", "valueCode": "fr; q=0.8, de; q=0.5"}),
        ],
    );
    let msg = param(&answer, "message")[0]["valueString"]
        .as_str()
        .unwrap();
    assert!(
        msg.starts_with("Der Displayname für urn:t243:cs:loc#A2"),
        "expected German display message sorted before 'The concept': {msg}"
    );
    assert!(
        msg.contains("; The concept 'A2' has a status of retired and inactive"),
        "expected retired message after German display message: {msg}"
    );
}

/// Case `vcs-r5-00073`:
/// `CodeSystem/$validate-code` with a `not-present` CodeSystem supplied in `tx-resource`
/// and explicit `url`+`version`+`coding` resolves through `checkCodeableConcept` order
/// (`result`, `system`, `x-caused-by-unknown-system`, `code`, `message`, `issues`).
#[test]
fn validate_code_system_not_present_tx_resource_uses_check_order() {
    let cs = json!({
        "resourceType": "CodeSystem",
        "url": "urn:t243:cs:np",
        "version": "2026-01",
        "status": "draft",
        "content": "not-present"
    });
    let catalog = Arc::new(Catalog::load(vec![], vec![]).unwrap());
    let answer = run(
        &catalog,
        "CodeSystem",
        "validate-code",
        vec![
            json!({"name": "url", "valueUri": "urn:t243:cs:np"}),
            json!({"name": "version", "valueString": "2026-01"}),
            json!({"name": "tx-resource", "resource": cs}),
            json!({"name": "coding", "valueCoding": {"system": "urn:t243:cs:np", "code": "C1"}}),
        ],
    );
    let names: Vec<&str> = answer["parameter"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|p| p["name"].as_str())
        .collect();
    assert_eq!(
        names,
        vec![
            "result",
            "system",
            "x-caused-by-unknown-system",
            "code",
            "message",
            "issues"
        ]
    );
}

/// Case `vvs-r4-00029`:
/// Canonical status (`MSG_RETIRED`) of the root ValueSet precedes version/code-system issues
/// such as `UNKNOWN_CODESYSTEM_VERSION`.
#[test]
fn validate_retired_root_valueset_status_precedes_unknown_version() {
    let cs = json!({
        "resourceType": "CodeSystem",
        "url": "urn:t243:cs:act",
        "version": "1.0.0",
        "status": "active",
        "content": "complete",
        "concept": [{"code": "CASH", "display": "Cash"}]
    });
    let vs = json!({
        "resourceType": "ValueSet",
        "url": "urn:t243:vs:retired",
        "version": "3.0.0",
        "status": "retired",
        "compose": {"include": [{"system": "urn:t243:cs:act", "version": "9.9.9"}]}
    });
    let catalog = Arc::new(Catalog::load(vec![], vec![cs, vs]).unwrap());
    let answer = run(
        &catalog,
        "ValueSet",
        "validate-code",
        vec![
            json!({"name": "url", "valueUri": "urn:t243:vs:retired"}),
            json!({"name": "valueSetVersion", "valueString": "3.0.0"}),
            json!({"name": "system", "valueUri": "urn:t243:cs:act"}),
            json!({"name": "code", "valueCode": "CASH"}),
        ],
    );
    let ids: Vec<String> = issue_ids(&answer).into_iter().map(|(id, _)| id).collect();
    assert_eq!(ids, vec!["MSG_RETIRED", "UNKNOWN_CODESYSTEM_VERSION"]);
}

/// Case `expand_inline_cs-r5-00117`:
/// `concept child-of <anchor>` filter on a CodeSystem resource emits property-based (`parent`)
/// children before nested `concept.concept` children, matching `tx/library/codesystem.js`
/// Pass 2 before Pass 3.
#[test]
fn expand_child_of_filter_orders_property_parents_before_nested() {
    let cs = json!({
        "resourceType": "CodeSystem",
        "url": "urn:t243:cs:dag",
        "version": "1.0",
        "status": "active",
        "content": "complete",
        "hierarchyMeaning": "is-a",
        "property": [
            {"code": "parent", "uri": "http://hl7.org/fhir/concept-properties#parent", "type": "code"}
        ],
        "concept": [
            {
                "code": "P",
                "display": "Parent",
                "concept": [
                    {"code": "N1", "display": "Nested 1"},
                    {"code": "N2", "display": "Nested 2"}
                ]
            },
            {
                "code": "DAG_SHARED",
                "display": "Shared DAG Child",
                "property": [{"code": "parent", "valueCode": "P"}]
            }
        ]
    });
    let vs = json!({
        "resourceType": "ValueSet",
        "url": "urn:t243:vs:dag-children",
        "status": "active",
        "compose": {
            "include": [{
                "system": "urn:t243:cs:dag",
                "version": "1.0",
                "filter": [{"property": "concept", "op": "child-of", "value": "P"}]
            }]
        }
    });
    let catalog = Arc::new(Catalog::load(vec![], vec![cs, vs]).unwrap());
    let answer = run(
        &catalog,
        "ValueSet",
        "expand",
        vec![json!({"name": "url", "valueUri": "urn:t243:vs:dag-children"})],
    );
    let codes: Vec<&str> = answer["expansion"]["contains"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|c| c["code"].as_str())
        .collect();
    assert_eq!(codes, vec!["DAG_SHARED", "N1", "N2"]);
}

#[test]
fn r5_translate_ignores_r4_unmapped_url_and_relationship_extension() {
    let cm_b = json!({
        "resourceType": "ConceptMap",
        "url": "urn:t243:cm:r5-target",
        "version": "1.0",
        "status": "active",
        "group": [{
            "source": "urn:t243:src",
            "target": "urn:t243:tgt",
            "element": [{"code": "X", "target": [{"code": "Y", "relationship": "equivalent"}]}]
        }]
    });
    let cm_r4_url = json!({
        "resourceType": "ConceptMap",
        "url": "urn:t243:cm:r5-uses-r4-url",
        "version": "1.0",
        "status": "active",
        "group": [{
            "source": "urn:t243:src",
            "target": "urn:t243:tgt",
            "element": [{"code": "A", "target": [{"code": "B", "relationship": "equivalent"}]}],
            "unmapped": {"mode": "other-map", "url": "urn:t243:cm:r5-target|1.0"}
        }]
    });
    let cm_r4_ext = json!({
        "resourceType": "ConceptMap",
        "url": "urn:t243:cm:r5-uses-r4-ext",
        "version": "1.0",
        "status": "active",
        "group": [{
            "source": "urn:t243:src",
            "target": "urn:t243:tgt",
            "element": [{"code": "A", "target": [{"code": "B", "relationship": "equivalent"}]}],
            "unmapped": {
                "mode": "fixed",
                "code": "FALLBACK",
                "extension": [{
                    "url": "http://hl7.org/fhir/5.0/StructureDefinition/extension-ConceptMap.group.unmapped.relationship",
                    "valueCode": "related-to"
                }]
            }
        }]
    });
    let catalog = Arc::new(Catalog::load(vec![], vec![cm_b, cm_r4_url, cm_r4_ext]).unwrap());

    // On R5, group.unmapped.url (R4 element) is ignored; only otherMap is followed.
    let p_url = json!({
        "resourceType": "Parameters",
        "parameter": [
            {"name": "url", "valueUri": "urn:t243:cm:r5-uses-r4-url"},
            {"name": "system", "valueUri": "urn:t243:src"},
            {"name": "code", "valueCode": "X"}
        ]
    });
    let ans_url = execute_release(
        Release::R5,
        &catalog.view(vec![], &p_url),
        "ConceptMap",
        "translate",
        &p_url,
    )
    .unwrap();
    assert_eq!(
        param(&ans_url, "result")[0]["valueBoolean"],
        false,
        "R5 must not follow R4 group.unmapped.url: {ans_url}"
    );

    // On R5, R5->R4 cross-version extension-ConceptMap.group.unmapped.relationship is ignored.
    let p_ext = json!({
        "resourceType": "Parameters",
        "parameter": [
            {"name": "url", "valueUri": "urn:t243:cm:r5-uses-r4-ext"},
            {"name": "system", "valueUri": "urn:t243:src"},
            {"name": "code", "valueCode": "UNMAPPED"}
        ]
    });
    let ans_ext = execute_release(
        Release::R5,
        &catalog.view(vec![], &p_ext),
        "ConceptMap",
        "translate",
        &p_ext,
    )
    .unwrap();
    let match_parts: Vec<&str> = param(&ans_ext, "match")[0]["part"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|p| p["name"].as_str())
        .collect();
    assert!(
        !match_parts.contains(&"relationship"),
        "R5 must ignore R4 cross-version unmapped.relationship extension: {ans_ext}"
    );
}

/// Cases `ecl-r4-00021` and `v5pse-r4-00069`:
/// Implicit SNOMED `?fhir_vs=ecl/` with empty/whitespace ECL or percent-encoded slash (`ecl%2F`)
/// is not a known implicit ValueSet (422 `not-found`, matching cs-snomed.js and sqlite-v2/snomed.js).
#[test]
fn implicit_snomed_ecl_requires_literal_slash_and_nonempty_expr() {
    let catalog = Arc::new(Catalog::load(vec![], vec![]).unwrap());
    for url in [
        "http://snomed.info/sct?fhir_vs=ecl/",
        "http://snomed.info/sct?fhir_vs=ecl/%20%20",
        "http://snomed.info/sct?fhir_vs=ecl%2F%3C%3C%2073211009",
    ] {
        let p = json!({
            "resourceType": "Parameters",
            "parameter": [{"name": "url", "valueUri": url}]
        });
        let err = execute(&catalog.view(vec![], &p), "ValueSet", "expand", &p).unwrap_err();
        assert_eq!(err.status, 422, "expected 422 not-found for {url}: {err:?}");
        assert!(
            err.outcome().to_string().contains("not-found"),
            "expected not-found for {url}: {}",
            err.outcome()
        );
    }
}

/// Cases `vcs-r5-00006`, `vcs-r5-00096`, `vcs-r5-00147`:
/// `CodeSystem/$validate-code` rejecting a supplement CodeSystem (`CODESYSTEM_CS_NO_SUPPLEMENT`)
/// echoes the resolved supplement's `version` parameter (matching validate.js `resolveCodeSystem`).
#[test]
fn validate_cs_rejecting_supplement_echoes_supplement_version() {
    let supp = json!({
        "resourceType": "CodeSystem",
        "url": "urn:t243:cs:supp-only",
        "version": "5.0.0",
        "status": "active",
        "content": "supplement",
        "supplements": "urn:t243:cs:base",
        "concept": [{"code": "a", "designation": [{"language": "de", "value": "A-DE"}]}]
    });
    let catalog = Arc::new(Catalog::load(vec![], vec![supp.clone()]).unwrap());
    let answer = run(
        &catalog,
        "CodeSystem",
        "validate-code",
        vec![
            json!({"name": "url", "valueUri": "urn:t243:cs:supp-only"}),
            json!({"name": "code", "valueCode": "a"}),
        ],
    );
    assert_eq!(param(&answer, "result")[0]["valueBoolean"], false);
    assert_eq!(
        param(&answer, "version")[0]["valueString"],
        "5.0.0",
        "installed supplement rejection must echo supplement version: {answer}"
    );
    // Request-supplied tx-resource supplement does not echo version (validate.js:3006).
    let empty_catalog = Arc::new(Catalog::load(vec![], vec![]).unwrap());
    let answer_tx = run(
        &empty_catalog,
        "CodeSystem",
        "validate-code",
        vec![
            json!({"name": "url", "valueUri": "urn:t243:cs:supp-only"}),
            json!({"name": "code", "valueCode": "a"}),
            json!({"name": "tx-resource", "resource": supp}),
        ],
    );
    assert_eq!(param(&answer_tx, "result")[0]["valueBoolean"], false);
    assert!(
        param(&answer_tx, "version").is_empty(),
        "tx-resource supplement rejection must not echo version: {answer_tx}"
    );
}
