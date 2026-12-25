//! Regression tests for live IG dual-run differential findings (Task 259 Track 2).
//!
//! Covers the 4 Rust validation bugs discovered by running HL7 validator_cli.jar across
//! US Core 8.0.0, IPS 2.0.1, mCODE 4.0.0, Genomics Reporting 3.0.0, and FHIR R5:
//!   1. Grouping ValueSet (`compose.include[].valueSet`) preserving nested CodeSystem version
//!      against a conflicting default `system-version` parameter.
//!   2. Multi-coding `CodeableConcept` where a non-member coding uses a system NOT included
//!      anywhere in the ValueSet: must not emit `VALUESET_VALUE_MISMATCH_CHANGED` or flip
//!      an otherwise valid `CodeableConcept` to `result = false`.
//!   3. Version-mismatched ValueSet validation where the code exists in the coding's own
//!      stated version: must not emit `Unknown_Code_in_Version` for the mismatched version.
//!   4. `CodeSystem/$validate-code` with a `Coding` missing `code` on an unknown CodeSystem:
//!      must resolve the CodeSystem first and report `UNKNOWN_CODESYSTEM` /
//!      `UNKNOWN_CODESYSTEM_VERSION_NONE` with `x-caused-by-unknown-system`.
//!   5. Non-member coding with a retired/inactive display: must not emit
//!      `INACTIVE_DISPLAY_FOUND` (matching JS `validate.js:1371` `activeOnly = false`).

use crate::common::fhir::{empty_catalog as catalog, issue_ids, param_bool, param_str};
use fhirsmith_next::{engine::execute_release, release::Release};
use serde_json::{Value, json};

fn eval_op(kind: &str, op: &str, params: Vec<Value>) -> Value {
    let cat = catalog();
    let body = json!({"resourceType": "Parameters", "parameter": params});
    let view = cat.view(vec![], &body);
    execute_release(Release::R4, &view, kind, op, &body)
        .unwrap_or_else(|e| panic!("{kind}/${op} failed ({}): {}", e.status, e.outcome()))
}

fn cs_v1_and_v2() -> (Value, Value) {
    let cs_v1 = json!({
        "resourceType": "CodeSystem",
        "url": "http://example.org/cs/multi",
        "version": "1.0.0",
        "status": "active",
        "content": "complete",
        "concept": [
            {"code": "shared", "display": "Shared Concept"},
            {"code": "only-v1", "display": "Only V1"}
        ]
    });
    let cs_v2 = json!({
        "resourceType": "CodeSystem",
        "url": "http://example.org/cs/multi",
        "version": "2.0.0",
        "status": "active",
        "content": "complete",
        "concept": [
            {"code": "shared", "display": "Shared Concept"},
            {"code": "only-v2", "display": "Only V2"}
        ]
    });
    (cs_v1, cs_v2)
}

#[test]
fn grouping_valueset_preserves_nested_declared_version_over_system_version() {
    let (cs_v1, cs_v2) = cs_v1_and_v2();
    let child_vs = json!({
        "resourceType": "ValueSet",
        "url": "http://example.org/vs/child-v2",
        "version": "1.0.0",
        "status": "active",
        "compose": {
            "include": [{
                "system": "http://example.org/cs/multi",
                "version": "2.0.0",
                "concept": [
                    {"code": "shared"},
                    {"code": "only-v2"}
                ]
            }]
        }
    });
    let grouping_vs = json!({
        "resourceType": "ValueSet",
        "url": "http://example.org/vs/grouping",
        "version": "1.0.0",
        "status": "active",
        "compose": {
            "include": [
                {"valueSet": ["http://example.org/vs/child-v2"]}
            ]
        }
    });

    // Coding states version 2.0.0 (matching child VS), while default system-version asks for 1.0.0
    let out = eval_op(
        "ValueSet",
        "validate-code",
        vec![
            json!({"name": "valueSet", "resource": grouping_vs}),
            json!({"name": "tx-resource", "resource": cs_v1}),
            json!({"name": "tx-resource", "resource": cs_v2}),
            json!({"name": "tx-resource", "resource": child_vs}),
            json!({"name": "system-version", "valueCanonical": "http://example.org/cs/multi|1.0.0"}),
            json!({
                "name": "codeableConcept",
                "valueCodeableConcept": {
                    "coding": [{
                        "system": "http://example.org/cs/multi",
                        "version": "2.0.0",
                        "code": "only-v2",
                        "display": "Only V2"
                    }]
                }
            }),
        ],
    );

    assert_eq!(param_bool(&out, "result"), Some(true), "out={out}");
    assert_eq!(param_str(&out, "version"), Some("2.0.0"), "out={out}");
    assert!(
        !issue_ids(&out)
            .iter()
            .any(|id| id == "VALUESET_VALUE_MISMATCH_CHANGED"),
        "unexpected mismatch issue: {out}"
    );
}

#[test]
fn non_included_system_coding_does_not_emit_version_mismatch_or_fail_codeable_concept() {
    let (cs_v1, cs_v2) = cs_v1_and_v2();
    let cs_other = json!({
        "resourceType": "CodeSystem",
        "url": "http://example.org/cs/other",
        "version": "1.0.0",
        "status": "active",
        "content": "complete",
        "concept": [{"code": "HOSP", "display": "Hospital"}]
    });
    // ValueSet ONLY includes cs/other — does NOT include cs/multi at all.
    let vs = json!({
        "resourceType": "ValueSet",
        "url": "http://example.org/vs/only-other",
        "version": "1.0.0",
        "status": "active",
        "compose": {
            "include": [{
                "system": "http://example.org/cs/other"
            }]
        }
    });

    let out = eval_op(
        "ValueSet",
        "validate-code",
        vec![
            json!({"name": "valueSet", "resource": vs}),
            json!({"name": "tx-resource", "resource": cs_v1}),
            json!({"name": "tx-resource", "resource": cs_v2}),
            json!({"name": "tx-resource", "resource": cs_other}),
            json!({"name": "system-version", "valueCanonical": "http://example.org/cs/multi|1.0.0"}),
            json!({
                "name": "codeableConcept",
                "valueCodeableConcept": {
                    "coding": [
                        {
                            "system": "http://example.org/cs/other",
                            "code": "HOSP",
                            "display": "Hospital"
                        },
                        {
                            "system": "http://example.org/cs/multi",
                            "version": "2.0.0",
                            "code": "only-v2",
                            "display": "Only V2"
                        }
                    ]
                }
            }),
        ],
    );

    assert_eq!(param_bool(&out, "result"), Some(true), "out={out}");
    assert_eq!(param_str(&out, "code"), Some("HOSP"), "out={out}");
    assert!(
        !issue_ids(&out)
            .iter()
            .any(|id| id.starts_with("VALUESET_VALUE_MISMATCH")),
        "unexpected mismatch issue for non-included system: {out}"
    );
}

#[test]
fn version_mismatch_code_valid_in_own_version_omits_unknown_code_in_version() {
    let (cs_v1, cs_v2) = cs_v1_and_v2();
    // Unversioned include overridden to 1.0.0 by system-version, while coding is from 2.0.0.
    let vs = json!({
        "resourceType": "ValueSet",
        "url": "http://example.org/vs/unversioned",
        "version": "1.0.0",
        "status": "active",
        "compose": {
            "include": [{
                "system": "http://example.org/cs/multi",
                "concept": [{"code": "only-v2"}]
            }]
        }
    });

    let out = eval_op(
        "ValueSet",
        "validate-code",
        vec![
            json!({"name": "valueSet", "resource": vs}),
            json!({"name": "tx-resource", "resource": cs_v1}),
            json!({"name": "tx-resource", "resource": cs_v2}),
            json!({"name": "system-version", "valueCanonical": "http://example.org/cs/multi|1.0.0"}),
            json!({
                "name": "codeableConcept",
                "valueCodeableConcept": {
                    "coding": [{
                        "system": "http://example.org/cs/multi",
                        "version": "2.0.0",
                        "code": "only-v2",
                        "display": "Only V2"
                    }]
                }
            }),
        ],
    );

    assert_eq!(param_bool(&out, "result"), Some(false), "out={out}");
    let ids = issue_ids(&out);
    assert!(
        ids.iter().any(|id| id == "VALUESET_VALUE_MISMATCH_CHANGED"),
        "expected VALUESET_VALUE_MISMATCH_CHANGED in {ids:?}: {out}"
    );
    assert!(
        !ids.iter().any(|id| id == "Unknown_Code_in_Version"),
        "should not emit Unknown_Code_in_Version when code exists in coding's own version: {out}"
    );
}

#[test]
fn codesystem_validate_code_missing_code_checks_unknown_system_first() {
    // Unknown system without version
    let out = eval_op(
        "CodeSystem",
        "validate-code",
        vec![json!({
            "name": "coding",
            "valueCoding": {
                "system": "http://www.genenames.org",
                "display": "JAK2"
            }
        })],
    );
    assert_eq!(param_bool(&out, "result"), Some(false), "out={out}");
    assert_eq!(
        param_str(&out, "x-caused-by-unknown-system"),
        Some("http://www.genenames.org"),
        "out={out}"
    );
    assert_eq!(
        param_str(&out, "system"),
        Some("http://www.genenames.org"),
        "out={out}"
    );
    assert!(
        issue_ids(&out).iter().any(|id| id == "UNKNOWN_CODESYSTEM"),
        "expected UNKNOWN_CODESYSTEM: {out}"
    );

    // Unknown system with version
    let out_ver = eval_op(
        "CodeSystem",
        "validate-code",
        vec![json!({
            "name": "coding",
            "valueCoding": {
                "system": "http://www.ebi.ac.uk/ipd/imgt/hla",
                "version": "3.23"
            }
        })],
    );
    assert_eq!(param_bool(&out_ver, "result"), Some(false), "out={out_ver}");
    assert_eq!(
        param_str(&out_ver, "x-caused-by-unknown-system"),
        Some("http://www.ebi.ac.uk/ipd/imgt/hla"),
        "out={out_ver}"
    );
    assert_eq!(
        param_str(&out_ver, "version"),
        Some("3.23"),
        "out={out_ver}"
    );
    assert!(
        issue_ids(&out_ver)
            .iter()
            .any(|id| id == "UNKNOWN_CODESYSTEM_VERSION_NONE"),
        "expected UNKNOWN_CODESYSTEM_VERSION_NONE: {out_ver}"
    );

    // Known system with missing code still reports "Coding has no code for system ..."
    let (cs_v1, _) = cs_v1_and_v2();
    let out_known = eval_op(
        "CodeSystem",
        "validate-code",
        vec![
            json!({"name": "tx-resource", "resource": cs_v1}),
            json!({
                "name": "coding",
                "valueCoding": {
                    "system": "http://example.org/cs/multi",
                    "display": "No Code Here"
                }
            }),
        ],
    );
    assert_eq!(
        param_bool(&out_known, "result"),
        Some(false),
        "out={out_known}"
    );
    assert_eq!(
        param_str(&out_known, "x-caused-by-unknown-system"),
        None,
        "out={out_known}"
    );
    assert!(
        param_str(&out_known, "message")
            .unwrap_or("")
            .contains("Coding has no code for system http://example.org/cs/multi"),
        "out={out_known}"
    );
}

#[test]
fn non_member_coding_with_inactive_designation_omits_inactive_display_error() {
    let cs = json!({
        "resourceType": "CodeSystem",
        "url": "http://example.org/cs/desig",
        "version": "1.0.0",
        "status": "active",
        "content": "complete",
        "concept": [
            {"code": "in-vs", "display": "In ValueSet"},
            {
                "code": "out-vs",
                "display": "Current Name",
                "designation": [{
                    "language": "en",
                    "value": "Retired Old Name",
                    "extension": [{
                        "url": "http://hl7.org/fhir/StructureDefinition/structuredefinition-standards-status",
                        "valueCode": "deprecated"
                    }]
                }]
            }
        ]
    });
    let vs = json!({
        "resourceType": "ValueSet",
        "url": "http://example.org/vs/only-in-vs",
        "version": "1.0.0",
        "status": "active",
        "compose": {
            "include": [{
                "system": "http://example.org/cs/desig",
                "concept": [{"code": "in-vs"}]
            }]
        }
    });

    let out = eval_op(
        "ValueSet",
        "validate-code",
        vec![
            json!({"name": "valueSet", "resource": vs}),
            json!({"name": "tx-resource", "resource": cs}),
            json!({
                "name": "codeableConcept",
                "valueCodeableConcept": {
                    "coding": [{
                        "system": "http://example.org/cs/desig",
                        "code": "out-vs",
                        "display": "Retired Old Name"
                    }]
                }
            }),
        ],
    );

    assert_eq!(param_bool(&out, "result"), Some(false), "out={out}");
    assert!(
        !issue_ids(&out)
            .iter()
            .any(|id| id == "INACTIVE_DISPLAY_FOUND"),
        "should not emit INACTIVE_DISPLAY_FOUND for non-member code: {out}"
    );
}
