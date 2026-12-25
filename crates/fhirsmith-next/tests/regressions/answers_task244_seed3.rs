//! Regression tests for Task 244 Seed 3 non-ECL protocol, R4 ValueSet cross-version
//! serialization, stored-expansion `$validate-code`, and parameter boundary checks.
use fhirsmith_next::{
    Catalog,
    engine::{execute, execute_release, read_as_fhirsmith},
    release::{Release, valueset_bytes_may_need_r4_conversion, valueset_from_r5},
};
use serde_json::{Value, json};
use std::sync::Arc;

fn empty_catalog() -> Arc<Catalog> {
    Arc::new(Catalog::load(vec![], vec![]).unwrap())
}

fn run_release(
    catalog: &Arc<Catalog>,
    release: Release,
    kind: &str,
    operation: &str,
    params: Vec<Value>,
) -> Value {
    let mut p = json!({"resourceType": "Parameters", "parameter": params});
    read_as_fhirsmith(&mut p).unwrap();
    execute_release(release, &catalog.view(vec![], &p), kind, operation, &p).unwrap()
}

fn run_release_err(
    catalog: &Arc<Catalog>,
    release: Release,
    kind: &str,
    operation: &str,
    params: Vec<Value>,
) -> fhirsmith_next::TxError {
    let mut p = json!({"resourceType": "Parameters", "parameter": params});
    read_as_fhirsmith(&mut p).unwrap();
    execute_release(release, &catalog.view(vec![], &p), kind, operation, &p).unwrap_err()
}

fn param<'a>(answer: &'a Value, name: &str) -> Vec<&'a Value> {
    answer["parameter"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|p| p["name"] == name)
        .collect()
}

fn param_names(answer: &Value) -> Vec<&str> {
    answer["parameter"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| p["name"].as_str().unwrap())
        .collect()
}

fn issue_ids(answer: &Value) -> Vec<(String, String)> {
    param(answer, "issues")
        .first()
        .map(|p| {
            p["resource"]["issue"]
                .as_array()
                .unwrap()
                .iter()
                .map(|i| {
                    let sev = i["severity"].as_str().unwrap_or("").to_owned();
                    let id = i["extension"][0]["valueString"]
                        .as_str()
                        .unwrap_or("")
                        .to_owned();
                    (sev, id)
                })
                .collect()
        })
        .unwrap_or_default()
}

/// Case `advp-r4-00144`: R4 ValueSet serialization converts R5 `compose.property` (as well as
/// R5-only filter operators, `include.copyright`, `designation.additionalUse`, and canonical
/// metadata) into standard R4 cross-version extensions and never leaks `compose.property`.
#[test]
fn r4_valueset_from_r5_converts_compose_property_and_include_definition() {
    let mut vs = json!({
        "resourceType": "ValueSet",
        "id": "tho-hl7-affiliate",
        "url": "http://terminology.hl7.org/ValueSet/hl7-affiliate",
        "status": "active",
        "compose": {
            "include": [{
                "system": "http://terminology.hl7.org/CodeSystem/hl7-affiliate",
                "filter": [{"property": "concept", "op": "child-of", "value": "A"}]
            }],
            "property": ["status", "type", "entityStatus", "affiliate"]
        }
    });
    let compact = serde_json::to_vec(&vs).unwrap();
    assert!(valueset_bytes_may_need_r4_conversion(&compact));
    assert!(valueset_from_r5(&mut vs));
    assert!(vs["compose"].get("property").is_none(), "{vs}");
    assert_eq!(
        vs["compose"]["extension"],
        json!([
            {"url": "http://hl7.org/fhir/5.0/StructureDefinition/extension-ValueSet.compose.property", "valueString": "status"},
            {"url": "http://hl7.org/fhir/5.0/StructureDefinition/extension-ValueSet.compose.property", "valueString": "type"},
            {"url": "http://hl7.org/fhir/5.0/StructureDefinition/extension-ValueSet.compose.property", "valueString": "entityStatus"},
            {"url": "http://hl7.org/fhir/5.0/StructureDefinition/extension-ValueSet.compose.property", "valueString": "affiliate"}
        ])
    );
    assert!(vs["compose"]["include"][0]["filter"][0].get("op").is_none());
    assert_eq!(
        vs["compose"]["include"][0]["filter"][0]["_op"]["extension"][0]["valueCode"],
        "child-of"
    );

    // Pure R4 ValueSet without R5-only fields skips JSON re-parsing on the fast byte scan.
    let plain_r4 = json!({
        "resourceType": "ValueSet",
        "id": "plain",
        "url": "urn:example:vs:plain",
        "status": "active",
        "copyright": "Top-level copyright is valid in R4",
        "compose": {
            "include": [{
                "system": "urn:example:cs:plain",
                "filter": [{"property": "code", "op": "=", "value": "A"}]
            }]
        }
    });
    assert!(!valueset_bytes_may_need_r4_conversion(
        &serde_json::to_vec(&plain_r4).unwrap()
    ));

    // `$expand` with `includeDefinition=true` also converts `compose.property` on R4 while
    // keeping native `compose.property` on R5.
    let catalog = empty_catalog();
    let cs = json!({
        "resourceType": "CodeSystem",
        "url": "urn:t244:s3:prop-cs",
        "version": "1.0",
        "status": "active",
        "content": "complete",
        "property": [{"code": "status", "type": "code"}],
        "concept": [{"code": "A", "display": "Alpha", "property": [{"code": "status", "valueCode": "active"}]}]
    });
    let vs_def = json!({
        "resourceType": "ValueSet",
        "url": "urn:t244:s3:prop-vs",
        "status": "active",
        "compose": {
            "include": [{"system": "urn:t244:s3:prop-cs"}],
            "property": ["status"]
        }
    });
    let expand_params = || {
        vec![
            json!({"name": "valueSet", "resource": vs_def}),
            json!({"name": "tx-resource", "resource": cs}),
            json!({"name": "includeDefinition", "valueBoolean": true}),
        ]
    };
    let r4_exp = run_release(&catalog, Release::R4, "ValueSet", "expand", expand_params());
    assert!(r4_exp["compose"].get("property").is_none(), "{r4_exp}");
    assert_eq!(
        r4_exp["compose"]["extension"],
        json!([{"url": "http://hl7.org/fhir/5.0/StructureDefinition/extension-ValueSet.compose.property", "valueString": "status"}])
    );
    let r5_exp = run_release(&catalog, Release::R5, "ValueSet", "expand", expand_params());
    assert_eq!(r5_exp["compose"]["property"], json!(["status"]));
    assert!(r5_exp["compose"].get("extension").is_none(), "{r5_exp}");
}

/// Case `advp-r4-00039`: stored-expansion-only ValueSet pins version `9.9-mismatch` (not installed)
/// while the CodeSystem is installed at version `2.0` and the coding has no version.
/// Fallback CodeSystem lookup must still resolve version `2.0` and emit `version` (first) and
/// `display` from CodeSystem v2.0 alongside `x-caused-by-unknown-system: ...|9.9-mismatch`.
#[test]
fn stored_expansion_unknown_row_version_falls_back_to_installed_codesystem_r4() {
    let catalog = empty_catalog();
    let cs = json!({
        "resourceType": "CodeSystem",
        "id": "advp-cs-r4-38",
        "url": "urn:advp:stexp:cs:r4-38",
        "version": "2.0",
        "status": "active",
        "content": "complete",
        "caseSensitive": true,
        "concept": [{
            "code": "R0",
            "display": "Root R0",
            "concept": [{
                "code": "R0_1",
                "display": "Child R0_1 (r4-38)"
            }]
        }]
    });
    let vs = json!({
        "resourceType": "ValueSet",
        "url": "urn:advp:stexp:vs:r4-38",
        "status": "active",
        "expansion": {
            "identifier": "urn:uuid:34cfa8-0000",
            "timestamp": "2026-01-01T00:00:00Z",
            "total": 0,
            "contains": [{
                "system": "urn:advp:stexp:cs:r4-38",
                "version": "9.9-mismatch",
                "code": "R0",
                "abstract": true,
                "display": "Stored Abstract Parent",
                "contains": [{
                    "system": "urn:advp:stexp:cs:r4-38",
                    "version": "9.9-mismatch",
                    "code": "R0_1",
                    "inactive": true,
                    "display": "Stored Inactive Leaf"
                }]
            }]
        }
    });

    let answer = run_release(
        &catalog,
        Release::R4,
        "ValueSet",
        "validate-code",
        vec![
            json!({"name": "valueSet", "resource": vs}),
            json!({"name": "tx-resource", "resource": cs}),
            json!({"name": "system", "valueUri": "urn:advp:stexp:cs:r4-38"}),
            json!({"name": "code", "valueCode": "R0_1"}),
        ],
    );
    assert_eq!(
        param_names(&answer),
        vec![
            "version",
            "result",
            "system",
            "x-caused-by-unknown-system",
            "code",
            "display",
            "message",
            "issues",
        ],
        "{answer}"
    );
    assert_eq!(param(&answer, "result")[0]["valueBoolean"], false);
    assert_eq!(param(&answer, "version")[0]["valueString"], "2.0");
    assert_eq!(
        param(&answer, "display")[0]["valueString"],
        "Child R0_1 (r4-38)"
    );
    assert_eq!(
        param(&answer, "x-caused-by-unknown-system")[0]["valueCanonical"],
        "urn:advp:stexp:cs:r4-38|9.9-mismatch"
    );
    assert_eq!(
        issue_ids(&answer),
        vec![("error".into(), "UNKNOWN_CODESYSTEM_VERSION".into())]
    );

    // Under `valueset-membership-only=true`, no fallback CodeSystem lookup occurs.
    let mem_only = run_release(
        &catalog,
        Release::R4,
        "ValueSet",
        "validate-code",
        vec![
            json!({"name": "valueSet", "resource": vs}),
            json!({"name": "tx-resource", "resource": cs}),
            json!({"name": "system", "valueUri": "urn:advp:stexp:cs:r4-38"}),
            json!({"name": "code", "valueCode": "R0_1"}),
            json!({"name": "valueset-membership-only", "valueBoolean": true}),
        ],
    );
    assert_eq!(param(&mem_only, "result")[0]["valueBoolean"], false);
    assert!(param(&mem_only, "version").is_empty(), "{mem_only}");
    assert!(param(&mem_only, "display").is_empty(), "{mem_only}");
}

/// Case `advp-r5-00026`: stored-expansion-only ValueSet pins version `1.0` while installed
/// CodeSystem v2.0 has `status: "draft"` and `versionNeeded: true`.
/// Fallback lookup emits `version: "2.0"` (first), `display`, `CODESYSTEM_VERSION_NEEDED`,
/// `UNKNOWN_CODESYSTEM_VERSION`, and `MSG_DRAFT_SRC_STATUS` in exact JS order.
#[test]
fn stored_expansion_unknown_row_version_emits_version_needed_and_draft_status_r5() {
    let catalog = empty_catalog();
    let cs = json!({
        "resourceType": "CodeSystem",
        "id": "advp-cs-r5-25",
        "url": "urn:advp:stexp:cs:r5-25",
        "version": "2.0",
        "status": "draft",
        "content": "complete",
        "caseSensitive": true,
        "versionNeeded": true,
        "concept": [{
            "code": "R0",
            "display": "Root R0 (r5-25)"
        }]
    });
    let vs = json!({
        "resourceType": "ValueSet",
        "url": "urn:advp:stexp:vs:r5-25",
        "status": "active",
        "expansion": {
            "identifier": "urn:uuid:d95ec9-0000",
            "timestamp": "2026-01-01T00:00:00Z",
            "total": 0,
            "extension": [{
                "url": "http://hl7.org/fhir/StructureDefinition/valueset-unclosed",
                "valueBoolean": true
            }],
            "contains": [{
                "system": "urn:advp:stexp:cs:r5-25",
                "version": "1.0",
                "code": "R0",
                "abstract": true,
                "display": "Stored Abstract Parent"
            }]
        }
    });

    let answer = run_release(
        &catalog,
        Release::R5,
        "ValueSet",
        "validate-code",
        vec![
            json!({"name": "valueSet", "resource": vs}),
            json!({"name": "tx-resource", "resource": cs}),
            json!({"name": "system", "valueUri": "urn:advp:stexp:cs:r5-25"}),
            json!({"name": "code", "valueCode": "R0"}),
            json!({"name": "activeOnly", "valueBoolean": false}),
        ],
    );
    assert_eq!(
        param_names(&answer),
        vec![
            "version",
            "result",
            "system",
            "x-caused-by-unknown-system",
            "code",
            "display",
            "message",
            "issues",
        ],
        "{answer}"
    );
    assert_eq!(param(&answer, "result")[0]["valueBoolean"], false);
    assert_eq!(param(&answer, "version")[0]["valueString"], "2.0");
    assert_eq!(
        param(&answer, "display")[0]["valueString"],
        "Root R0 (r5-25)"
    );
    assert_eq!(
        param(&answer, "x-caused-by-unknown-system")[0]["valueCanonical"],
        "urn:advp:stexp:cs:r5-25|1.0"
    );
    assert_eq!(
        issue_ids(&answer),
        vec![
            ("warning".into(), "CODESYSTEM_VERSION_NEEDED".into()),
            ("error".into(), "UNKNOWN_CODESYSTEM_VERSION".into()),
            ("information".into(), "MSG_DRAFT_SRC_STATUS".into()),
        ],
        "{answer}"
    );
    assert_eq!(
        param(&answer, "message")[0]["valueString"],
        "A definition for CodeSystem 'urn:advp:stexp:cs:r5-25' version '1.0' could not be found, so the code cannot be validated. Valid versions: 2.0; The code system 'urn:advp:stexp:cs:r5-25' says that a version must be specified when it is referenced (versionNeeded = true), but this coding has no version"
    );
}

/// Case `advp-r4-00027` (upstream JS bug verification): when `force-system-version` resolves
/// v2.0.0 against `check-system-version=1.0.0` for a code outside the ValueSet, Rust emits
/// `VALUESET_VERSION_CHECK` exactly once alongside `None_of_the_provided_codes_are_in_the_value_set_one`
/// (upstream JS `tx/workers/worker.js:1305` calls `op.addIssue(issue)` without deduplication,
/// duplicating `VALUESET_VERSION_CHECK` on the second `findCodeSystem` lookup).
#[test]
fn version_check_conflict_emits_single_valueset_version_check_issue() {
    let catalog = empty_catalog();
    let cs_v1 = json!({
        "resourceType": "CodeSystem",
        "id": "advp-cs-v1",
        "url": "urn:advp:ver:cs:r4-26",
        "version": "1.0.0",
        "status": "draft",
        "content": "fragment",
        "versionNeeded": true,
        "concept": [{"code": "R0", "display": "Root R0 v1"}, {"code": "R0_0_G", "display": "Leaf v1"}]
    });
    let cs_v2 = json!({
        "resourceType": "CodeSystem",
        "id": "advp-cs-v2",
        "url": "urn:advp:ver:cs:r4-26",
        "version": "2.0.0",
        "status": "active",
        "content": "fragment",
        "concept": [{"code": "R0", "display": "Root R0 v2"}]
    });
    let vs = json!({
        "resourceType": "ValueSet",
        "url": "urn:advp:ver:vs:r4-26",
        "status": "active",
        "compose": {
            "include": [{
                "system": "urn:advp:ver:cs:r4-26",
                "version": "1.0.0",
                "concept": [{"code": "R0_0_G"}]
            }]
        }
    });
    let p = json!({
        "resourceType": "Parameters",
        "parameter": [
            {"name": "valueSet", "resource": vs},
            {"name": "tx-resource", "resource": cs_v1},
            {"name": "tx-resource", "resource": cs_v2},
            {"name": "system-version", "valueCanonical": "urn:advp:ver:cs:r4-26|1.0.0"},
            {"name": "force-system-version", "valueCanonical": "urn:advp:ver:cs:r4-26|2.0.0"},
            {"name": "check-system-version", "valueCanonical": "urn:advp:ver:cs:r4-26|1.0.0"},
            {"name": "default-to-latest-version", "valueBoolean": true},
            {"name": "system", "valueUri": "urn:advp:ver:cs:r4-26"},
            {"name": "code", "valueCode": "R0"}
        ]
    });
    let answer = execute(&catalog.view(vec![], &p), "ValueSet", "validate-code", &p).unwrap();
    assert_eq!(param(&answer, "result")[0]["valueBoolean"], false);
    assert_eq!(param(&answer, "version")[0]["valueString"], "2.0.0");
    assert_eq!(param(&answer, "display")[0]["valueString"], "Root R0 v2");
    assert_eq!(
        issue_ids(&answer),
        vec![
            ("error".into(), "VALUESET_VERSION_CHECK".into()),
            (
                "error".into(),
                "None_of_the_provided_codes_are_in_the_value_set_one".into()
            ),
        ],
        "{answer}"
    );
}

/// Case `advp-r5-00090` (upstream JS bug verification): FHIR `integer` is 32-bit signed
/// (`-2147483648..2147483647`). R5 `$expand` rejects `offset = "2147483648"` (i32 overflow)
/// with 400 while accepting in-range string integers like `"0"`.
#[test]
fn r5_expand_rejects_int32_overflow_offset_and_accepts_valid_int32_string() {
    let catalog = empty_catalog();
    let cs = json!({
        "resourceType": "CodeSystem",
        "url": "urn:t244:s3:int-cs",
        "version": "1.0",
        "status": "active",
        "content": "complete",
        "concept": [{"code": "A", "display": "Alpha"}]
    });
    let vs = json!({
        "resourceType": "ValueSet",
        "url": "urn:t244:s3:int-vs",
        "status": "active",
        "compose": {"include": [{"system": "urn:t244:s3:int-cs"}]}
    });

    let err = run_release_err(
        &catalog,
        Release::R5,
        "ValueSet",
        "expand",
        vec![
            json!({"name": "valueSet", "resource": vs}),
            json!({"name": "tx-resource", "resource": cs}),
            json!({"name": "count", "valueInteger": -1}),
            json!({"name": "offset", "valueString": "2147483648"}),
        ],
    );
    assert_eq!(err.status, 400);
    assert_eq!(err.message, "Invalid FHIR type for parameter 'offset'");

    let ok = run_release(
        &catalog,
        Release::R5,
        "ValueSet",
        "expand",
        vec![
            json!({"name": "valueSet", "resource": vs}),
            json!({"name": "tx-resource", "resource": cs}),
            json!({"name": "offset", "valueString": "0"}),
        ],
    );
    assert_eq!(ok["expansion"]["total"], 1);
    assert_eq!(ok["expansion"]["offset"], 0);
}

#[test]
fn paged_expand_exceeding_walk_limit_returns_422_valueset_too_costly_page() {
    let catalog = empty_catalog();
    let cs = json!({
        "resourceType": "CodeSystem",
        "url": "urn:t244:s5:page-cs",
        "version": "1.0",
        "status": "active",
        "content": "complete",
        "concept": [
            {"code": "A", "display": "Alpha"},
            {"code": "B", "display": "Beta"}
        ]
    });
    let vs = json!({
        "resourceType": "ValueSet",
        "url": "urn:t244:s5:page-vs",
        "version": "1.0.0",
        "status": "active",
        "compose": {"include": [{"system": "urn:t244:s5:page-cs"}]}
    });

    let err = run_release_err(
        &catalog,
        Release::R4,
        "ValueSet",
        "expand",
        vec![
            json!({"name": "valueSet", "resource": vs}),
            json!({"name": "tx-resource", "resource": cs}),
            json!({"name": "count", "valueInteger": 2_000_000}),
            json!({"name": "offset", "valueInteger": 1}),
        ],
    );
    assert_eq!(err.status, 422);
    assert_eq!(err.code, "too-costly");
    assert_eq!(
        err.outcome()["issue"][0]["extension"][0]["valueString"],
        "VALUESET_TOO_COSTLY_PAGE"
    );
    assert_eq!(
        err.message,
        "The value set 'urn:t244:s5:page-vs|1.0.0' can't be paged to offset 1 with count 2000000: the server walks at most 1000000 codes to reach a page"
    );

    // offset=0 does not walk before the page, so small ValueSet still expands cleanly.
    let ok = run_release(
        &catalog,
        Release::R4,
        "ValueSet",
        "expand",
        vec![
            json!({"name": "valueSet", "resource": vs}),
            json!({"name": "tx-resource", "resource": cs}),
            json!({"name": "count", "valueInteger": 2_000_000}),
            json!({"name": "offset", "valueInteger": 0}),
        ],
    );
    assert_eq!(ok["expansion"]["total"], 2);
}

#[test]
fn unclosed_stored_expansion_omits_total_on_expand() {
    let catalog = empty_catalog();
    let vs = json!({
        "resourceType": "ValueSet",
        "url": "urn:t244:s8:unclosed-stored",
        "status": "active",
        "expansion": {
            "timestamp": "2026-01-01T00:00:00Z",
            "extension": [{
                "url": "http://hl7.org/fhir/StructureDefinition/valueset-unclosed",
                "valueBoolean": true
            }],
            "contains": [
                {"system": "urn:t244:s8:cs", "code": "A", "display": "Alpha"},
                {"system": "urn:t244:s8:cs", "code": "B", "display": "Beta"}
            ]
        }
    });
    let out = run_release(
        &catalog,
        Release::R4,
        "ValueSet",
        "expand",
        vec![
            json!({"name": "valueSet", "resource": vs}),
            json!({"name": "offset", "valueInteger": 1}),
            json!({"name": "count", "valueInteger": 1}),
        ],
    );
    assert!(
        out["expansion"].get("total").is_none(),
        "unclosed stored expansion must omit total: {out}"
    );
    assert_eq!(out["expansion"]["contains"].as_array().unwrap().len(), 1);
    assert_eq!(out["expansion"]["contains"][0]["code"], "B");
}
