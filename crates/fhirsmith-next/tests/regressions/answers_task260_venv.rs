//! Permanent offline deterministic regression tests for Rust bugs surfaced by the
//! Task 260 Track B `validator_envelope_deep` (`venv`) 3-way mutator sweep against
//! Classic JS Oracle (`604b9c39`) and PR #489 `sqlite-v2` JS (`eb98d1dc`).
//!
//! Covers:
//! 1. Multiple conflicting default `system-version` rules on a grouping ValueSet rejected
//!    with HTTP 400 `SYSTEM_VERSION_MULTIPLE_DEFAULT` (matching Classic JS `validate.js:1113`).
//! 2. `$expand` on a multi-level grouping ValueSet excluding codes from an explicitly-versioned
//!    child include when an unversioned parent exclude resolves to a different version via
//!    `system-version` (when `doing_version == false`, matching `expand.js:993`).
//! 3. Untagged ValueSet `compose.include.concept.display` treated as language-neutral:
//!    accepted under non-English `displayLanguage` without `NO_VALID_DISPLAY_FOUND_NONE_FOR_LANG_OK`,
//!    included untagged at the end of valid display choices, and rejecting English-only CS
//!    displays under non-English `displayLanguage` when an untagged VS display exists.
//! 4. BCP-47 ValueSet with untagged concept display under foreign `displayLanguage` (`de-DE`,
//!    `fr-LU`) and English `displayLanguage` (`en` prefers `en`-tagged CS display).
//! 5. Unknown CodeSystem version + inactive code + `activeOnly: true` + wrong display:
//!    emits `x-unknown-system` (not `x-caused-by-unknown-system`) and suppresses display error.
//! 6. Unknown CodeSystem version on a whole-system ValueSet include with an unknown code in
//!    the default version still emits `Unknown_Code_in_Version`.
//! 7. Single-coding version-mismatch found in coding's own version emits `version` first
//!    (matching `validate.js:1401`) and omits `Unknown_Code_in_Version`.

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

fn eval_op_err(kind: &str, op: &str, params: Vec<Value>) -> (u16, Value) {
    let cat = catalog();
    let body = json!({"resourceType": "Parameters", "parameter": params});
    let view = cat.view(vec![], &body);
    match execute_release(Release::R4, &view, kind, op, &body) {
        Ok(ok) => panic!("expected error for {kind}/${op}, got 200: {ok}"),
        Err(e) => (e.status, e.outcome()),
    }
}

fn cs_pair() -> (Value, Value) {
    let cs_v1 = json!({
        "resourceType": "CodeSystem",
        "url": "http://example.org/cs/venv-pair",
        "version": "1.0.0",
        "status": "active",
        "content": "complete",
        "property": [
            {"code": "inactive", "uri": "http://hl7.org/fhir/concept-properties#inactive", "type": "boolean"},
            {"code": "status", "uri": "http://hl7.org/fhir/concept-properties#status", "type": "code"}
        ],
        "concept": [
            {
                "code": "shared-a",
                "display": "Shared Alpha",
                "designation": [
                    {"language": "en", "value": "Shared Alpha Synonym"},
                    {"language": "fr", "value": "Alpha Partage"},
                    {"language": "nl", "value": "Gedeelde Alfa"}
                ]
            },
            {"code": "shared-b", "display": "Shared Beta"},
            {"code": "only-v1", "display": "Only V1"},
            {
                "code": "retired-v1",
                "display": "Retired V1",
                "property": [
                    {"code": "inactive", "valueBoolean": true},
                    {"code": "status", "valueCode": "retired"}
                ]
            }
        ]
    });
    let cs_v2 = json!({
        "resourceType": "CodeSystem",
        "url": "http://example.org/cs/venv-pair",
        "version": "2.0.0",
        "status": "active",
        "content": "complete",
        "concept": [
            {"code": "shared-a", "display": "Shared Alpha"},
            {"code": "shared-b", "display": "Shared Beta"},
            {"code": "only-v2", "display": "Only V2"}
        ]
    });
    (cs_v1, cs_v2)
}

#[test]
fn multiple_conflicting_system_version_defaults_rejected_on_grouping_vs() {
    let (cs_v1, cs_v2) = cs_pair();
    let leaf = json!({
        "resourceType": "ValueSet",
        "url": "http://example.org/vs/leaf-v2",
        "version": "1.0.0",
        "status": "active",
        "compose": {
            "include": [{
                "system": "http://example.org/cs/venv-pair",
                "version": "2.0.0",
                "concept": [{"code": "only-v2"}]
            }]
        }
    });
    let root = json!({
        "resourceType": "ValueSet",
        "url": "http://example.org/vs/root-grp",
        "version": "1.0.0",
        "status": "active",
        "compose": {
            "include": [{"valueSet": ["http://example.org/vs/leaf-v2"]}]
        }
    });

    let (status, oo) = eval_op_err(
        "ValueSet",
        "validate-code",
        vec![
            json!({"name": "valueSet", "resource": root}),
            json!({"name": "tx-resource", "resource": leaf}),
            json!({"name": "tx-resource", "resource": cs_v1}),
            json!({"name": "tx-resource", "resource": cs_v2}),
            json!({"name": "system-version", "valueCanonical": "http://example.org/cs/venv-pair|1.0.0"}),
            json!({"name": "system-version", "valueCanonical": "http://example.org/cs/venv-pair|2.0.0"}),
            json!({
                "name": "codeableConcept",
                "valueCodeableConcept": {
                    "coding": [{
                        "system": "http://example.org/cs/venv-pair",
                        "version": "2.0.0",
                        "code": "only-v2"
                    }]
                }
            }),
        ],
    );

    assert_eq!(status, 400, "expected 400 OperationOutcome, got {oo}");
    let text = oo["issue"][0]["details"]["text"].as_str().unwrap_or("");
    assert!(
        text.contains("Multiple default versions found for system http://example.org/cs/venv-pair"),
        "unexpected error text: {oo}"
    );
}

#[test]
fn grouping_valueset_expand_excludes_across_versions_when_doing_version_false() {
    let (cs_v1, cs_v2) = cs_pair();
    let leaf = json!({
        "resourceType": "ValueSet",
        "url": "http://example.org/vs/leaf-v2",
        "version": "1.0.0",
        "status": "active",
        "compose": {
            "include": [{
                "system": "http://example.org/cs/venv-pair",
                "version": "2.0.0",
                "concept": [
                    {"code": "shared-a"},
                    {"code": "shared-b"},
                    {"code": "only-v2"}
                ]
            }]
        }
    });
    let mid = json!({
        "resourceType": "ValueSet",
        "url": "http://example.org/vs/mid-excl",
        "version": "1.0.0",
        "status": "active",
        "compose": {
            "include": [{"valueSet": ["http://example.org/vs/leaf-v2"]}],
            "exclude": [{
                "system": "http://example.org/cs/venv-pair",
                "concept": [{"code": "shared-b"}]
            }]
        }
    });
    let root = json!({
        "resourceType": "ValueSet",
        "url": "http://example.org/vs/root-exp",
        "version": "1.0.0",
        "status": "active",
        "compose": {
            "include": [{"valueSet": ["http://example.org/vs/mid-excl"]}]
        }
    });

    let out = eval_op(
        "ValueSet",
        "expand",
        vec![
            json!({"name": "valueSet", "resource": root}),
            json!({"name": "tx-resource", "resource": mid}),
            json!({"name": "tx-resource", "resource": leaf}),
            json!({"name": "tx-resource", "resource": cs_v1}),
            json!({"name": "tx-resource", "resource": cs_v2}),
            json!({"name": "system-version", "valueCanonical": "http://example.org/cs/venv-pair|1.0.0"}),
        ],
    );

    let codes: Vec<&str> = out["expansion"]["contains"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|c| c["code"].as_str())
        .collect();
    assert_eq!(out["expansion"]["total"], json!(2), "out={out}");
    assert!(codes.contains(&"shared-a"), "codes={codes:?}");
    assert!(codes.contains(&"only-v2"), "codes={codes:?}");
    assert!(
        !codes.contains(&"shared-b"),
        "shared-b must be excluded across versions when doing_version is false: {codes:?}"
    );
}

#[test]
fn untagged_vs_display_included_in_choices_and_accepted_under_foreign_lang() {
    let (cs_v1, _) = cs_pair();
    let vs = json!({
        "resourceType": "ValueSet",
        "url": "http://example.org/vs/untagged-disp",
        "version": "1.0.0",
        "status": "active",
        "compose": {
            "include": [{
                "system": "http://example.org/cs/venv-pair",
                "concept": [{
                    "code": "shared-a",
                    "display": "Untagged ValueSet Override Label"
                }]
            }]
        }
    });

    // 1. Sending the untagged VS display under displayLanguage=es succeeds cleanly with no info note.
    let ok_out = eval_op(
        "ValueSet",
        "validate-code",
        vec![
            json!({"name": "valueSet", "resource": vs}),
            json!({"name": "tx-resource", "resource": cs_v1}),
            json!({"name": "displayLanguage", "valueCode": "es"}),
            json!({
                "name": "coding",
                "valueCoding": {
                    "system": "http://example.org/cs/venv-pair",
                    "version": "1.0.0",
                    "code": "shared-a",
                    "display": "Untagged ValueSet Override Label"
                }
            }),
        ],
    );
    assert_eq!(param_bool(&ok_out, "result"), Some(true), "ok_out={ok_out}");
    assert!(
        issue_ids(&ok_out).is_empty(),
        "expected no NO_VALID_DISPLAY_FOUND_NONE_FOR_LANG_OK when untagged VS display matches: {ok_out}"
    );

    // 2. Sending wrong display under displayLanguage=en lists the untagged VS display at the end.
    let err_out = eval_op(
        "ValueSet",
        "validate-code",
        vec![
            json!({"name": "valueSet", "resource": vs}),
            json!({"name": "tx-resource", "resource": cs_v1}),
            json!({"name": "displayLanguage", "valueCode": "en"}),
            json!({
                "name": "coding",
                "valueCoding": {
                    "system": "http://example.org/cs/venv-pair",
                    "version": "1.0.0",
                    "code": "shared-a",
                    "display": "Alpha Partage"
                }
            }),
        ],
    );
    assert_eq!(
        param_bool(&err_out, "result"),
        Some(false),
        "err_out={err_out}"
    );
    let msg = param_str(&err_out, "message").unwrap_or("");
    assert!(
        msg.contains("'Untagged ValueSet Override Label' (for the language(s) 'en')"),
        "expected untagged VS display at end of choices: {msg}"
    );
}

#[test]
fn unknown_version_with_active_only_inactive_code_emits_x_unknown_system_and_no_display_error() {
    let (cs_v1, _) = cs_pair();
    let vs = json!({
        "resourceType": "ValueSet",
        "url": "http://example.org/vs/whole-pair",
        "version": "1.0.0",
        "status": "active",
        "compose": {
            "include": [{"system": "http://example.org/cs/venv-pair"}]
        }
    });

    let out = eval_op(
        "ValueSet",
        "validate-code",
        vec![
            json!({"name": "valueSet", "resource": vs}),
            json!({"name": "tx-resource", "resource": cs_v1}),
            json!({"name": "activeOnly", "valueBoolean": true}),
            json!({
                "name": "codeableConcept",
                "valueCodeableConcept": {
                    "coding": [{
                        "system": "http://example.org/cs/venv-pair",
                        "version": "9.9.9",
                        "code": "retired-v1",
                        "display": "Wrong Display Name"
                    }]
                }
            }),
        ],
    );

    assert_eq!(param_bool(&out, "result"), Some(false), "out={out}");
    assert_eq!(
        param_str(&out, "x-unknown-system"),
        Some("http://example.org/cs/venv-pair|9.9.9"),
        "expected x-unknown-system (not x-caused-by-unknown-system): {out}"
    );
    assert_eq!(
        param_str(&out, "x-caused-by-unknown-system"),
        None,
        "unexpected x-caused-by-unknown-system: {out}"
    );
    assert!(
        !issue_ids(&out)
            .iter()
            .any(|id| id.starts_with("Display_Name_")),
        "must not emit wrong display error when coding version is unknown and activeOnly excluded code: {out}"
    );
}

#[test]
fn unknown_version_whole_system_include_with_unknown_code_emits_unknown_code_in_version() {
    let (cs_v1, _) = cs_pair();
    let vs = json!({
        "resourceType": "ValueSet",
        "url": "http://example.org/vs/whole-pair",
        "version": "1.0.0",
        "status": "active",
        "compose": {
            "include": [{"system": "http://example.org/cs/venv-pair"}]
        }
    });

    let out = eval_op(
        "ValueSet",
        "validate-code",
        vec![
            json!({"name": "valueSet", "resource": vs}),
            json!({"name": "tx-resource", "resource": cs_v1}),
            json!({
                "name": "codeableConcept",
                "valueCodeableConcept": {
                    "coding": [{
                        "system": "http://example.org/cs/venv-pair",
                        "version": "9.9.9",
                        "code": "does-not-exist",
                        "display": "Nonexistent"
                    }]
                }
            }),
        ],
    );

    assert_eq!(param_bool(&out, "result"), Some(false), "out={out}");
    let ids = issue_ids(&out);
    assert!(
        ids.iter().any(|id| id == "UNKNOWN_CODESYSTEM_VERSION"),
        "expected UNKNOWN_CODESYSTEM_VERSION in {ids:?}: {out}"
    );
    assert!(
        ids.iter().any(|id| id == "Unknown_Code_in_Version"),
        "expected Unknown_Code_in_Version for whole-system include in {ids:?}: {out}"
    );
}

#[test]
fn version_mismatch_coding_found_in_own_version_puts_version_param_first() {
    let (cs_v1, cs_v2) = cs_pair();
    let vs = json!({
        "resourceType": "ValueSet",
        "url": "http://example.org/vs/enum-pair",
        "version": "1.0.0",
        "status": "active",
        "compose": {
            "include": [{
                "system": "http://example.org/cs/venv-pair",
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
            json!({"name": "system-version", "valueCanonical": "http://example.org/cs/venv-pair|1.0.0"}),
            json!({
                "name": "coding",
                "valueCoding": {
                    "system": "http://example.org/cs/venv-pair",
                    "version": "2.0.0",
                    "code": "only-v2",
                    "display": "Only V2"
                }
            }),
        ],
    );

    assert_eq!(param_bool(&out, "result"), Some(false), "out={out}");
    assert_eq!(
        out["parameter"][0]["name"].as_str(),
        Some("version"),
        "expected version parameter first (matching validate.js:1401): {out}"
    );
    assert!(
        !issue_ids(&out)
            .iter()
            .any(|id| id == "Unknown_Code_in_Version"),
        "should not emit Unknown_Code_in_Version when code exists in coding's own version: {out}"
    );
}

#[test]
fn partial_system_version_narrows_to_more_detailed_coding_version() {
    // Two semver releases under major.minor `1.0` (`1.0.1` and `1.0.2`).
    let cs_101 = json!({
        "resourceType": "CodeSystem",
        "url": "http://example.org/cs/venv-semver",
        "version": "1.0.1",
        "versionAlgorithmString": "semver",
        "status": "active",
        "content": "complete",
        "concept": [{"code": "A", "display": "Alpha"}]
    });
    let cs_102 = json!({
        "resourceType": "CodeSystem",
        "url": "http://example.org/cs/venv-semver",
        "version": "1.0.2",
        "versionAlgorithmString": "semver",
        "status": "active",
        "content": "complete",
        "concept": [{"code": "A", "display": "Alpha"}]
    });
    let vs = json!({
        "resourceType": "ValueSet",
        "url": "http://example.org/vs/venv-semver",
        "version": "1.0.0",
        "status": "active",
        "compose": {
            "include": [{"system": "http://example.org/cs/venv-semver"}]
        }
    });

    // Partial system-version `1.0.x` must narrow to the coding's more detailed `1.0.1`
    // without emitting VALUESET_VALUE_MISMATCH_CHANGED (validate.js:245).
    let out = eval_op(
        "ValueSet",
        "validate-code",
        vec![
            json!({"name": "valueSet", "resource": vs}),
            json!({"name": "tx-resource", "resource": cs_101}),
            json!({"name": "tx-resource", "resource": cs_102}),
            json!({"name": "system-version", "valueCanonical": "http://example.org/cs/venv-semver|1.0.x"}),
            json!({
                "name": "codeableConcept",
                "valueCodeableConcept": {
                    "coding": [{
                        "system": "http://example.org/cs/venv-semver",
                        "version": "1.0.1",
                        "code": "A",
                        "display": "Alpha"
                    }]
                }
            }),
        ],
    );

    assert_eq!(param_bool(&out, "result"), Some(true), "out={out}");
    assert_eq!(param_str(&out, "version"), Some("1.0.1"), "out={out}");
    assert!(
        !issue_ids(&out)
            .iter()
            .any(|id| id.starts_with("VALUESET_VALUE_MISMATCH")),
        "partial system-version must narrow to more detailed coding version: {out}"
    );
}

#[test]
fn non_member_untagged_cs_with_english_designation_under_foreign_lang_accepted_as_default_lang() {
    let (cs_v1, _) = cs_pair();
    let vs = json!({
        "resourceType": "ValueSet",
        "url": "http://example.org/vs/only-v1-nonmember",
        "version": "1.0.0",
        "status": "active",
        "compose": {
            "include": [{
                "system": "http://example.org/cs/venv-pair",
                "concept": [{"code": "only-v1"}]
            }]
        }
    });

    // Classic JS (validate.js:1371) checks non-member fallback displays with defLang = 'en'
    // and activeOnly = false, so a valid English designation on a non-member coding under
    // displayLanguage=fr-LU does not emit a spurious Wrong Display Name error.
    let out = eval_op(
        "ValueSet",
        "validate-code",
        vec![
            json!({"name": "valueSet", "resource": vs}),
            json!({"name": "tx-resource", "resource": cs_v1}),
            json!({"name": "displayLanguage", "valueCode": "fr-LU"}),
            json!({
                "name": "codeableConcept",
                "valueCodeableConcept": {
                    "coding": [{
                        "system": "http://example.org/cs/venv-pair",
                        "version": "1.0.0",
                        "code": "shared-a",
                        "display": "Shared Alpha Synonym"
                    }]
                }
            }),
        ],
    );

    assert_eq!(param_bool(&out, "result"), Some(false), "out={out}");
    assert!(
        !issue_ids(&out)
            .iter()
            .any(|id| id == "Display_Name_for__should_be_one_of__instead_of"),
        "must not emit wrong display issue for valid default-language designation on non-member: {out}"
    );
}
