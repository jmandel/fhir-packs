//! Offline deterministic regression tests for Task 260 Track A (14-IG 3-Way Sweep).
//!
//! Covers the 3 genuine Rust validation bugs discovered by running HL7 `validator_cli.jar`
//! 3-way (Classic JS `604b9c39` Oracle vs PR `#489` `sqlite-v2` JS vs Rust) across 14 real-world
//! `build.fhir.org/ig/qas.json` IGs spanning FHIR R3, R4, and R5 (specifically surfaced in
//! R3 `hl7.fhir.nl.zorgviewer`):
//!   1. `ValueSet/$validate-code` with `inferSystem=true` failed with `result=false`
//!      (`UNABLE_TO_INFER_CODESYSTEM`) when the ValueSet includes an incomplete CodeSystem
//!      (`content = "fragment" | "example" | "not-present"`, e.g. `https://www.iana.org/time-zones`
//!      in `hl7.terminology.r3#6.2.0`), whereas Classic JS infers the system and returns
//!      `result=true` with `UNKNOWN_CODE_IN_FRAGMENT` warning (`validate.js` `systemsForCode`).
//!   2. `CodeSystem/$validate-code` with a multi-coding `CodeableConcept` where coding[0] is valid,
//!      other codings reference unknown CodeSystems, and another coding fails (e.g. wrong display,
//!      making overall `result=false`): Rust downgraded the unknown-system issues to warnings but
//!      omitted `x-caused-by-unknown-system` (`validate.js:1522`).
//!   3. Echoed `codeableConcept` in `$validate-code` spuriously mutated `coding[i].version` onto
//!      an unversioned coding whose code was NOT found in a `fragment` / `not-present` CodeSystem
//!      (`UNKNOWN_CODE_IN_FRAGMENT`), whereas Classic JS (`validate.js:1328-1337`) only populates
//!      `c.version = prov.version()` when `ctxt.context !== null` (code found).

use crate::common::fhir::{issue_ids, param, param_all_strs, param_bool, param_str};
use fhirsmith_next::{Catalog, engine::execute_release, release::Release};
use serde_json::{Value, json};
use std::sync::Arc;

fn catalog_with(resources: Vec<Value>) -> Arc<Catalog> {
    Arc::new(Catalog::load(vec![], resources).unwrap())
}

fn eval_release(
    release: Release,
    cat: &Arc<Catalog>,
    kind: &str,
    op: &str,
    params: Vec<Value>,
) -> Value {
    let body = json!({"resourceType": "Parameters", "parameter": params});
    let view = cat.view(vec![], &body);
    execute_release(release, &view, kind, op, &body).unwrap_or_else(|e| {
        panic!(
            "{release:?} {kind}/${op} failed ({}): {}",
            e.status,
            e.outcome()
        )
    })
}

#[test]
fn infer_system_succeeds_for_incomplete_fragment_and_not_present_code_system() {
    let tz_not_present = json!({
        "resourceType": "CodeSystem",
        "url": "https://www.iana.org/time-zones",
        "version": "1.0.0",
        "status": "active",
        "content": "not-present"
    });
    let frag_cs = json!({
        "resourceType": "CodeSystem",
        "url": "http://example.org/cs/frag",
        "version": "2.0.0",
        "status": "active",
        "content": "fragment",
        "concept": [{"code": "known", "display": "Known"}]
    });
    let cat = catalog_with(vec![tz_not_present, frag_cs]);

    // R3 zorgviewer reproducer: ValueSet includes whole not-present CodeSystem https://www.iana.org/time-zones
    let vs_tz = json!({
        "resourceType": "ValueSet",
        "url": "http://example.org/vs/timezones",
        "version": "1",
        "status": "active",
        "compose": {
            "include": [{"system": "https://www.iana.org/time-zones"}]
        }
    });
    let out = eval_release(
        Release::R3,
        &cat,
        "ValueSet",
        "validate-code",
        vec![
            json!({"name": "inferSystem", "valueBoolean": true}),
            json!({"name": "code", "valueCode": "Europe/Amsterdam"}),
            json!({"name": "valueSet", "resource": vs_tz}),
        ],
    );
    assert_eq!(param_bool(&out, "result"), Some(true), "response: {out}");
    assert_eq!(
        param_str(&out, "system"),
        Some("https://www.iana.org/time-zones")
    );
    assert_eq!(param_str(&out, "version"), Some("1.0.0"));
    assert_eq!(param_str(&out, "code"), Some("Europe/Amsterdam"));
    assert!(
        issue_ids(&out).contains(&"UNKNOWN_CODE_IN_FRAGMENT".to_owned()),
        "expected UNKNOWN_CODE_IN_FRAGMENT warning, got: {out}"
    );

    // Same for content = "fragment" with an unenumerated code
    let vs_frag = json!({
        "resourceType": "ValueSet",
        "url": "http://example.org/vs/frag",
        "version": "1",
        "status": "active",
        "compose": {
            "include": [{"system": "http://example.org/cs/frag"}]
        }
    });
    let out_frag = eval_release(
        Release::R4,
        &cat,
        "ValueSet",
        "validate-code",
        vec![
            json!({"name": "inferSystem", "valueBoolean": true}),
            json!({"name": "code", "valueCode": "unlisted-code"}),
            json!({"name": "valueSet", "resource": vs_frag}),
        ],
    );
    assert_eq!(
        param_bool(&out_frag, "result"),
        Some(true),
        "response: {out_frag}"
    );
    assert_eq!(
        param_str(&out_frag, "system"),
        Some("http://example.org/cs/frag")
    );
    assert!(
        issue_ids(&out_frag).contains(&"UNKNOWN_CODE_IN_FRAGMENT".to_owned()),
        "expected UNKNOWN_CODE_IN_FRAGMENT warning, got: {out_frag}"
    );
}

#[test]
fn infer_system_respects_enumerated_fragment_and_flags_ambiguous_fragments() {
    let frag_a = json!({
        "resourceType": "CodeSystem",
        "url": "http://example.org/cs/frag-a",
        "version": "1.0.0",
        "status": "active",
        "content": "fragment",
        "concept": [{"code": "A1", "display": "Alpha 1"}]
    });
    let frag_b = json!({
        "resourceType": "CodeSystem",
        "url": "http://example.org/cs/frag-b",
        "version": "1.0.0",
        "status": "active",
        "content": "not-present"
    });
    let cat = catalog_with(vec![frag_a, frag_b]);

    // Enumerated include on a fragment CS: a code NOT in the enumerated list must NOT infer the system
    let vs_enum = json!({
        "resourceType": "ValueSet",
        "url": "http://example.org/vs/frag-enum",
        "status": "active",
        "compose": {
            "include": [{
                "system": "http://example.org/cs/frag-a",
                "concept": [{"code": "A1"}]
            }]
        }
    });
    let out_enum = eval_release(
        Release::R4,
        &cat,
        "ValueSet",
        "validate-code",
        vec![
            json!({"name": "inferSystem", "valueBoolean": true}),
            json!({"name": "code", "valueCode": "NOT_IN_ENUM"}),
            json!({"name": "valueSet", "resource": vs_enum}),
        ],
    );
    assert_eq!(
        param_bool(&out_enum, "result"),
        Some(false),
        "response: {out_enum}"
    );
    assert!(
        issue_ids(&out_enum).contains(&"UNABLE_TO_INFER_CODESYSTEM".to_owned()),
        "expected UNABLE_TO_INFER_CODESYSTEM, got: {out_enum}"
    );

    // Two whole-system incomplete includes: code could be in either -> ambiguous
    let vs_both = json!({
        "resourceType": "ValueSet",
        "url": "http://example.org/vs/frag-both",
        "status": "active",
        "compose": {
            "include": [
                {"system": "http://example.org/cs/frag-a"},
                {"system": "http://example.org/cs/frag-b"}
            ]
        }
    });
    let out_both = eval_release(
        Release::R4,
        &cat,
        "ValueSet",
        "validate-code",
        vec![
            json!({"name": "inferSystem", "valueBoolean": true}),
            json!({"name": "code", "valueCode": "SOME_CODE"}),
            json!({"name": "valueSet", "resource": vs_both}),
        ],
    );
    assert_eq!(
        param_bool(&out_both, "result"),
        Some(false),
        "response: {out_both}"
    );
    assert!(
        issue_ids(&out_both)
            .contains(&"Unable_to_resolve_system__value_set_has_multiple_matches".to_owned()),
        "expected multiple-match inference error, got: {out_both}"
    );
}

#[test]
fn codesystem_validate_code_multicoding_emits_x_caused_by_unknown_system_when_invalid() {
    let cs = json!({
        "resourceType": "CodeSystem",
        "url": "http://example.org/cs/obs",
        "version": "1.0.0",
        "status": "active",
        "content": "complete",
        "concept": [
            {"code": "8310-5", "display": "Body temperature"},
            {"code": "8716-3", "display": "Vital signs note"}
        ]
    });
    let cat = catalog_with(vec![cs]);

    let cc = json!({
        "coding": [
            {"system": "http://example.org/cs/obs", "code": "8310-5", "display": "Body temperature"},
            {"system": "urn:oid:1.2.840.114350.1.13.485.2.7.2.707679", "code": "6", "display": "Temperatuur"},
            {"system": "http://open.epic.com/FHIR/STU3/StructureDefinition/observation-flowsheet-id", "code": "abc", "display": "Temperatuur"},
            {"system": "http://example.org/cs/obs", "code": "8716-3", "display": "Vital signs"}
        ],
        "text": "Temperatuur"
    });

    // R3: x-caused-by-unknown-system is serialized as valueUri
    let out_r3 = eval_release(
        Release::R3,
        &cat,
        "CodeSystem",
        "validate-code",
        vec![json!({"name": "codeableConcept", "valueCodeableConcept": cc})],
    );
    assert_eq!(
        param_bool(&out_r3, "result"),
        Some(false),
        "response: {out_r3}"
    );
    let unknown_r3 = param_all_strs(&out_r3, "x-caused-by-unknown-system");
    assert_eq!(
        unknown_r3,
        vec![
            "urn:oid:1.2.840.114350.1.13.485.2.7.2.707679".to_owned(),
            "http://open.epic.com/FHIR/STU3/StructureDefinition/observation-flowsheet-id"
                .to_owned(),
        ],
        "R3 response: {out_r3}"
    );

    // R4: same behavior with valueCanonical
    let out_r4 = eval_release(
        Release::R4,
        &cat,
        "CodeSystem",
        "validate-code",
        vec![json!({"name": "codeableConcept", "valueCodeableConcept": cc})],
    );
    assert_eq!(
        param_bool(&out_r4, "result"),
        Some(false),
        "response: {out_r4}"
    );
    let unknown_r4 = param_all_strs(&out_r4, "x-caused-by-unknown-system");
    assert_eq!(unknown_r4, unknown_r3, "R4 response: {out_r4}");
}

#[test]
fn codesystem_validate_code_multicoding_suppresses_x_caused_by_unknown_system_when_valid() {
    let cs = json!({
        "resourceType": "CodeSystem",
        "url": "http://example.org/cs/obs",
        "version": "1.0.0",
        "status": "active",
        "content": "complete",
        "concept": [
            {"code": "8310-5", "display": "Body temperature"}
        ]
    });
    let cat = catalog_with(vec![cs]);

    let cc = json!({
        "coding": [
            {"system": "http://example.org/cs/obs", "code": "8310-5", "display": "Body temperature"},
            {"system": "urn:oid:1.2.840.114350.1.13.485.2.7.2.707679", "code": "6", "display": "Temperatuur"}
        ]
    });
    let out = eval_release(
        Release::R4,
        &cat,
        "CodeSystem",
        "validate-code",
        vec![json!({"name": "codeableConcept", "valueCodeableConcept": cc})],
    );
    assert_eq!(param_bool(&out, "result"), Some(true), "response: {out}");
    assert!(
        param_all_strs(&out, "x-caused-by-unknown-system").is_empty(),
        "valid CodeableConcept must not emit x-caused-by-unknown-system: {out}"
    );
    assert!(
        param_all_strs(&out, "x-unknown-system").is_empty(),
        "valid CodeableConcept must not emit x-unknown-system: {out}"
    );
}

#[test]
fn codeable_concept_does_not_mutate_version_for_code_missing_in_fragment_or_not_present_cs() {
    let main_cs = json!({
        "resourceType": "CodeSystem",
        "url": "http://example.org/cs/main",
        "version": "1.0.0",
        "status": "active",
        "content": "complete",
        "concept": [{"code": "46866001", "display": "Fracture of lower limb"}]
    });
    let icd_not_present = json!({
        "resourceType": "CodeSystem",
        "url": "http://hl7.org/fhir/sid/icd-10-nl",
        "version": "2.1.1",
        "status": "retired",
        "content": "not-present"
    });
    let frag_cs = json!({
        "resourceType": "CodeSystem",
        "url": "http://example.org/cs/partial",
        "version": "3.0.0",
        "status": "active",
        "content": "fragment",
        "concept": [{"code": "PRESENT", "display": "Present code"}]
    });
    let vs = json!({
        "resourceType": "ValueSet",
        "url": "http://example.org/vs/main",
        "version": "1.0.0",
        "status": "active",
        "compose": {
            "include": [{"system": "http://example.org/cs/main"}]
        }
    });
    let cat = catalog_with(vec![main_cs, icd_not_present, frag_cs, vs]);

    // 1. ValueSet/$validate-code: coding[0] in not-present CS (code not found), coding[1] valid in VS
    let cc_vs = json!({
        "coding": [
            {"system": "http://hl7.org/fhir/sid/icd-10-nl", "code": "T12.0"},
            {"system": "http://example.org/cs/main", "code": "46866001"}
        ]
    });
    let out_vs = eval_release(
        Release::R3,
        &cat,
        "ValueSet",
        "validate-code",
        vec![
            json!({"name": "url", "valueUri": "http://example.org/vs/main"}),
            json!({"name": "codeableConcept", "valueCodeableConcept": cc_vs}),
        ],
    );
    assert_eq!(
        param_bool(&out_vs, "result"),
        Some(true),
        "response: {out_vs}"
    );
    assert!(issue_ids(&out_vs).contains(&"UNKNOWN_CODE_IN_FRAGMENT".to_owned()));
    let echoed_vs = &param(&out_vs, "codeableConcept").unwrap()["valueCodeableConcept"];
    assert!(
        echoed_vs["coding"][0].get("version").is_none(),
        "must not inject version on coding not found in not-present CS: {echoed_vs}"
    );

    // 2. CodeSystem/$validate-code: coding[0] valid, coding[1] missing in fragment CS,
    //    coding[2] FOUND in fragment CS (so coding[2] SHOULD get version "3.0.0", coding[1] must NOT!)
    let cc_cs = json!({
        "coding": [
            {"system": "http://example.org/cs/main", "code": "46866001", "display": "Fracture of lower limb"},
            {"system": "http://example.org/cs/partial", "code": "MISSING"},
            {"system": "http://example.org/cs/partial", "code": "PRESENT", "display": "Present code"}
        ]
    });
    let out_cs = eval_release(
        Release::R4,
        &cat,
        "CodeSystem",
        "validate-code",
        vec![json!({"name": "codeableConcept", "valueCodeableConcept": cc_cs})],
    );
    assert_eq!(
        param_bool(&out_cs, "result"),
        Some(true),
        "response: {out_cs}"
    );
    let echoed_cs = &param(&out_cs, "codeableConcept").unwrap()["valueCodeableConcept"];
    assert!(
        echoed_cs["coding"][1].get("version").is_none(),
        "must not inject version when code is missing in fragment CS: {echoed_cs}"
    );
    assert_eq!(
        echoed_cs["coding"][2]["version"].as_str(),
        Some("3.0.0"),
        "should still inject version when code IS found in fragment CS: {echoed_cs}"
    );
}
