//! Regression tests for Task 244 Seed 2 (`seed=20261207`) non-ECL/non-SCG parity fixes.
use fhirsmith_next::{
    Catalog,
    engine::{execute, execute_release},
    release::Release,
};
use serde_json::{Value, json};
use std::io::Write;
use std::sync::Arc;

fn run_release(
    catalog: &Arc<Catalog>,
    release: Release,
    kind: &str,
    operation: &str,
    params: Vec<Value>,
) -> Value {
    let p = json!({"resourceType":"Parameters","parameter":params});
    execute_release(release, &catalog.view(vec![], &p), kind, operation, &p).unwrap()
}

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

fn param<'a>(answer: &'a Value, name: &str) -> Vec<&'a Value> {
    answer["parameter"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|p| p["name"] == name)
        .collect()
}

/// Case `advg-r5-00135`: BCP-47 `script exists maybe` during `$expand` must fail with
/// 422 `invalid` `VALUESET_BAD_FILTER_VALUE_BOOLEAN`, not `FILTER_NOT_UNDERSTOOD`
/// (`tx/cs/cs-lang.js:545-548`).
#[test]
fn bcp47_expand_exists_non_boolean_returns_bad_filter_value_boolean() {
    let mut lang_file = tempfile::NamedTempFile::new().unwrap();
    write!(
        lang_file,
        "Type: language\nSubtag: en\nDescription: English\n%%\n\
         Type: script\nSubtag: Latn\nDescription: Latin\n"
    )
    .unwrap();
    let catalog = Arc::new(
        Catalog::load(vec![], vec![])
            .unwrap()
            .with_registry_files(Some(lang_file.path()), None, None)
            .unwrap(),
    );
    let vs = json!({
        "resourceType": "ValueSet",
        "url": "urn:advg:bcp47:vs:r5:8",
        "status": "active",
        "compose": {
            "include": [{
                "system": "urn:ietf:bcp:47",
                "filter": [{
                    "property": "script",
                    "op": "exists",
                    "value": "maybe"
                }]
            }]
        }
    });
    let err = run_release_err(
        &catalog,
        Release::R5,
        "ValueSet",
        "expand",
        vec![
            json!({"name": "valueSet", "resource": vs}),
            json!({"name": "count", "valueInteger": 10}),
        ],
    );
    assert_eq!(err.status, 422);
    assert_eq!(err.code, "invalid");
    assert_eq!(
        err.message,
        "The value for a filter based on property 'script' must be either 'true' or 'false', not 'maybe'"
    );
    assert_eq!(
        err.outcome()["issue"][0]["extension"][0]["valueString"],
        "VALUESET_BAD_FILTER_VALUE_BOOLEAN"
    );
    assert_eq!(
        err.outcome()["issue"][0]["details"]["coding"][0]["code"],
        "vs-invalid"
    );
}

/// Case `advg-r5-00136`: BCP-47 `$validate-code` filter rejection messages must echo the
/// raw input code (`Nl-jPaN-Us`), not the canonicalized code (`nl-Jpan-US`), matching
/// `tx/cs/cs-lang.js:655` (`set.describe(code, language)`).
#[test]
fn bcp47_validate_filter_rejection_echoes_raw_input_code() {
    let mut lang_file = tempfile::NamedTempFile::new().unwrap();
    write!(
        lang_file,
        "Type: language\nSubtag: nl\nDescription: Dutch\n%%\n\
         Type: script\nSubtag: Jpan\nDescription: Japanese (alias for Han + Hiragana + Katakana)\n%%\n\
         Type: region\nSubtag: US\nDescription: United States\n%%\n\
         Type: region\nSubtag: CN\nDescription: China\n"
    )
    .unwrap();
    let catalog = Arc::new(
        Catalog::load(vec![], vec![])
            .unwrap()
            .with_registry_files(Some(lang_file.path()), None, None)
            .unwrap(),
    );
    let vs = json!({
        "resourceType": "ValueSet",
        "url": "urn:advg:bcp47:vc:r5:9",
        "status": "active",
        "compose": {
            "include": [{
                "system": "urn:ietf:bcp:47",
                "filter": [{
                    "property": "region",
                    "op": "=",
                    "value": "CN"
                }]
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
            json!({"name": "system", "valueUri": "urn:ietf:bcp:47"}),
            json!({"name": "code", "valueCode": "Nl-jPaN-Us"}),
        ],
    );
    assert_eq!(param(&answer, "result")[0]["valueBoolean"], false);
    assert_eq!(
        param(&answer, "message")[0]["valueString"],
        "The language code Nl-jPaN-Us does not have a region of 'CN'; The provided code 'urn:ietf:bcp:47#Nl-jPaN-Us' is not in the value set 'urn:advg:bcp47:vc:r5:9'"
    );

    // Also verify `exists` filter echoes the raw input code.
    let vs_exists = json!({
        "resourceType": "ValueSet",
        "url": "urn:advg:bcp47:vc:r5:exists",
        "status": "active",
        "compose": {
            "include": [{
                "system": "urn:ietf:bcp:47",
                "filter": [{
                    "property": "script",
                    "op": "exists",
                    "value": "false"
                }]
            }]
        }
    });
    let answer_exists = run_release(
        &catalog,
        Release::R5,
        "ValueSet",
        "validate-code",
        vec![
            json!({"name": "valueSet", "resource": vs_exists}),
            json!({"name": "system", "valueUri": "urn:ietf:bcp:47"}),
            json!({"name": "code", "valueCode": "Nl-jPaN-Us"}),
        ],
    );
    assert!(
        param(&answer_exists, "message")[0]["valueString"]
            .as_str()
            .unwrap()
            .starts_with("The language code Nl-jPaN-Us contains a script, and it is not allowed;")
    );
}

/// Case `advg-r5-00151`: BCP-13 MIME `$validate-code` treats `text/*` as a syntactically valid
/// RFC 9110 media type (`*` is a valid `tchar` in `tx/cs/cs-mimetypes.js:140,207-295`), so
/// validating `text/*` against `registered = true` returns `display: "text/*"`,
/// `"The mime type 'text/*' is not registered with IANA; ..."`, and only a `not-in-vs` issue.
#[test]
fn bcp13_wildcard_subtype_is_valid_unregistered_media_type() {
    let mut mime_file = tempfile::NamedTempFile::new().unwrap();
    write!(
        mime_file,
        r#"<?xml version="1.0" encoding="UTF-8"?>
<registry xmlns="http://www.iana.org/assignments" id="media-types">
  <registry id="text">
    <record><name>plain</name><file type="template">text/plain</file></record>
  </registry>
</registry>"#
    )
    .unwrap();
    let catalog = Arc::new(
        Catalog::load(vec![], vec![])
            .unwrap()
            .with_registry_files(None, Some(mime_file.path()), None)
            .unwrap(),
    );
    let vs = json!({
        "resourceType": "ValueSet",
        "url": "urn:advg:mime:vc:r5:9",
        "status": "active",
        "compose": {
            "include": [{
                "system": "urn:ietf:bcp:13",
                "filter": [{
                    "property": "registered",
                    "op": "=",
                    "value": "true"
                }]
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
            json!({"name": "system", "valueUri": "urn:ietf:bcp:13"}),
            json!({"name": "code", "valueCode": "text/*"}),
        ],
    );
    assert_eq!(answer["parameter"].as_array().unwrap().len(), 6);
    assert_eq!(param(&answer, "result")[0]["valueBoolean"], false);
    assert_eq!(param(&answer, "display")[0]["valueString"], "text/*");
    assert_eq!(
        param(&answer, "message")[0]["valueString"],
        "The mime type 'text/*' is not registered with IANA; The provided code 'urn:ietf:bcp:13#text/*' is not in the value set 'urn:advg:mime:vc:r5:9'"
    );
    let issues = param(&answer, "issues")[0]["resource"]["issue"]
        .as_array()
        .unwrap();
    assert_eq!(issues.len(), 1);
    assert_eq!(issues[0]["details"]["coding"][0]["code"], "not-in-vs");
}

/// Cases `advp-r5-00053` & `advp-r5-00061`: `$expand` with empty `displayLanguage: ""` echoes
/// `displayLanguage: "en-US"`, matching `library/i18n/languages.js` `fromAcceptLanguage("")`
/// falling back to `Language.fromSystemDefault()`.
#[test]
fn expand_empty_display_language_echoes_en_us() {
    let catalog = Arc::new(Catalog::load(vec![], vec![]).unwrap());
    let cs = json!({
        "resourceType": "CodeSystem",
        "url": "urn:advp:flt:cs:empty-lang",
        "version": "1.0",
        "status": "active",
        "content": "complete",
        "concept": [{"code": "R0", "display": "Root R0"}]
    });
    let vs = json!({
        "resourceType": "ValueSet",
        "url": "urn:advp:flt:vs:empty-lang",
        "status": "active",
        "compose": {
            "include": [{"system": "urn:advp:flt:cs:empty-lang"}]
        }
    });
    let answer = run_release(
        &catalog,
        Release::R5,
        "ValueSet",
        "expand",
        vec![
            json!({"name": "valueSet", "resource": vs}),
            json!({"name": "tx-resource", "resource": cs}),
            json!({"name": "displayLanguage", "valueCode": ""}),
        ],
    );
    let display_lang = answer["expansion"]["parameter"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["name"] == "displayLanguage")
        .unwrap();
    assert_eq!(display_lang["valueCode"], "en-US");
}

/// Cases `advp-r4-00023`, `advp-r5-00013`, `advp-r5-00031`: `expansion.parameter` reports
/// non-global `used-supplement` entries in `cs.listSupplements(false)` (`tx-resource`) order
/// BEFORE per-concept display/designation supplements (`tx/workers/expand.js:2080,433` before `541-555`).
#[test]
fn expand_used_supplement_order_matches_provider_supplement_order() {
    let catalog = Arc::new(Catalog::load(vec![], vec![]).unwrap());
    let cs = json!({
        "resourceType": "CodeSystem",
        "url": "urn:advp:supp:cs:order",
        "version": "1.0",
        "status": "active",
        "content": "complete",
        "concept": [
            {"code": "R0", "display": "Root R0"},
            {"code": "R1", "display": "Root R1"}
        ]
    });
    // L0 is first in tx-resource, has designations ONLY on R1.
    let l0 = json!({
        "resourceType": "CodeSystem",
        "url": "urn:advp:supp:order:L0",
        "version": "1.0.0",
        "status": "active",
        "content": "supplement",
        "supplements": "urn:advp:supp:cs:order|1.0",
        "extension": [
            {"url": "http://hl7.org/fhir/StructureDefinition/codesystem-supplement-global", "valueBoolean": true},
            {"url": "http://hl7.org/fhir/StructureDefinition/codesystem-supplement-type", "valueCode": "designation"}
        ],
        "concept": [{
            "code": "R1",
            "designation": [{"language": "es", "value": "L0-es-R1"}]
        }]
    });
    // L1 is second in tx-resource, has designations on R0 (the FIRST concept).
    let l1 = json!({
        "resourceType": "CodeSystem",
        "url": "urn:advp:supp:order:L1",
        "version": "1.1.0",
        "status": "active",
        "content": "supplement",
        "supplements": "urn:advp:supp:cs:order|1.0",
        "extension": [
            {"url": "http://hl7.org/fhir/StructureDefinition/codesystem-supplement-global", "valueBoolean": true}
        ],
        "concept": [{
            "code": "R0",
            "designation": [{"language": "de", "value": "L1-de-R0"}]
        }]
    });
    let vs = json!({
        "resourceType": "ValueSet",
        "url": "urn:advp:supp:vs:order",
        "status": "active",
        "compose": {"include": [{"system": "urn:advp:supp:cs:order"}]},
        "extension": [{
            "url": "http://hl7.org/fhir/StructureDefinition/valueset-supplement",
            "valueCanonical": "urn:advp:supp:order:L0"
        }]
    });
    let answer = run_release(
        &catalog,
        Release::R4,
        "ValueSet",
        "expand",
        vec![
            json!({"name": "valueSet", "resource": vs}),
            json!({"name": "useSupplement", "valueCanonical": "urn:advp:supp:order:L0"}),
            json!({"name": "useSupplement", "valueCanonical": "urn:advp:supp:order:L1"}),
            json!({"name": "tx-resource", "resource": l0}),
            json!({"name": "tx-resource", "resource": l1}),
            json!({"name": "tx-resource", "resource": cs}),
            json!({"name": "includeDesignations", "valueBoolean": true}),
            json!({"name": "displayLanguage", "valueCode": "ja"}),
        ],
    );
    let used: Vec<&str> = answer["expansion"]["parameter"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|p| p["name"] == "used-supplement")
        .filter_map(|p| p["valueUri"].as_str())
        .collect();
    assert_eq!(
        used,
        vec![
            "urn:advp:supp:order:L0|1.0.0",
            "urn:advp:supp:order:L1|1.1.0"
        ]
    );
}

/// Case `advp-r4-00011`: when inline `tx-resource` supplies both v1.0.0 (`complete`) and
/// v2.0.0 (`not-present`) and the ValueSet include is unversioned (`check-system-version`
/// does not select a version), `findInAdditionalResources` picks the latest SemVer (v2.0.0,
/// `not-present`), which is unusable -> 422 `UNKNOWN_CODESYSTEM_EXP` (`worker.js:154-166,195-218`).
#[test]
fn expand_newer_not_present_tx_resource_shadows_older_complete_unversioned() {
    let catalog = Arc::new(Catalog::load(vec![], vec![]).unwrap());
    let cs_v1 = json!({
        "resourceType": "CodeSystem",
        "url": "urn:advp:ver:cs:shadow",
        "version": "1.0.0",
        "status": "active",
        "content": "complete",
        "concept": [{"code": "R1_0", "display": "Child R1_0"}]
    });
    let cs_v2 = json!({
        "resourceType": "CodeSystem",
        "url": "urn:advp:ver:cs:shadow",
        "version": "2.0.0",
        "status": "active",
        "content": "not-present"
    });
    let vs = json!({
        "resourceType": "ValueSet",
        "url": "urn:advp:ver:vs:shadow",
        "status": "active",
        "compose": {
            "include": [{
                "system": "urn:advp:ver:cs:shadow",
                "concept": [{"code": "R1_0"}]
            }]
        }
    });
    let err = run_release_err(
        &catalog,
        Release::R4,
        "ValueSet",
        "expand",
        vec![
            json!({"name": "valueSet", "resource": vs.clone()}),
            json!({"name": "tx-resource", "resource": cs_v1.clone()}),
            json!({"name": "tx-resource", "resource": cs_v2.clone()}),
            json!({"name": "check-system-version", "valueCanonical": "urn:advp:ver:cs:shadow|1.0.0"}),
            json!({"name": "offset", "valueInteger": 2}),
        ],
    );
    assert_eq!(err.status, 422);
    assert_eq!(err.code, "not-found");
    assert_eq!(
        err.outcome()["issue"][0]["extension"][0]["valueString"],
        "UNKNOWN_CODESYSTEM_EXP"
    );

    // Explicit `system-version` pinning 1.0.0 still resolves v1.0.0 cleanly.
    let ok = run_release(
        &catalog,
        Release::R4,
        "ValueSet",
        "expand",
        vec![
            json!({"name": "valueSet", "resource": vs}),
            json!({"name": "tx-resource", "resource": cs_v1}),
            json!({"name": "tx-resource", "resource": cs_v2}),
            json!({"name": "system-version", "valueCanonical": "urn:advp:ver:cs:shadow|1.0.0"}),
        ],
    );
    assert_eq!(ok["expansion"]["total"], 1);
}

/// Case `advp-r5-00064`: invalid regex in a `code`/`concept` compose filter (`a|b|c*+?`)
/// must fail with 422 `exception` `vs-invalid` `INVALID_REGEX` even when a text filter
/// narrows the candidate set to empty (`tx/cs/cs-cs.js:1691-1707`), while an invalid regex
/// on a custom property (`group`) silently matches nothing (`cs-cs.js:1850-1857`).
#[test]
fn expand_invalid_concept_regex_returns_422_even_with_empty_text_filter() {
    let catalog = Arc::new(Catalog::load(vec![], vec![]).unwrap());
    let cs = json!({
        "resourceType": "CodeSystem",
        "url": "urn:advp:flt:cs:regex",
        "version": "1.0",
        "status": "active",
        "content": "complete",
        "caseSensitive": false,
        "property": [{"code": "group", "type": "code"}],
        "concept": [{
            "code": "R0",
            "display": "Root R0",
            "property": [{"code": "group", "valueCode": "gB"}]
        }]
    });
    let vs_bad_code_regex = json!({
        "resourceType": "ValueSet",
        "url": "urn:advp:flt:vs:regex-code",
        "status": "active",
        "compose": {
            "include": [{
                "system": "urn:advp:flt:cs:regex",
                "filter": [{
                    "property": "code",
                    "op": "regex",
                    "value": "a|b|c*+?"
                }]
            }]
        }
    });
    // With text filter matching 0 concepts (exact advp-r5-00064 scenario) AND without text filter.
    for extra_params in [
        vec![json!({"name": "filter", "valueString": "\\d+\\w*("})],
        vec![],
    ] {
        let mut params = vec![
            json!({"name": "valueSet", "resource": vs_bad_code_regex}),
            json!({"name": "tx-resource", "resource": cs}),
        ];
        params.extend(extra_params);
        let err = run_release_err(&catalog, Release::R5, "ValueSet", "expand", params);
        assert_eq!(err.status, 422);
        assert_eq!(err.code, "exception");
        assert!(
            err.message
                .starts_with("The regex 'a|b|c*+?' is not valid:")
        );
        assert_eq!(
            err.outcome()["issue"][0]["extension"][0]["valueString"],
            "INVALID_REGEX"
        );
        assert_eq!(
            err.outcome()["issue"][0]["details"]["coding"][0]["code"],
            "vs-invalid"
        );
    }

    // Invalid regex on custom property `group` silently matches nothing (200, total 0).
    let vs_bad_prop_regex = json!({
        "resourceType": "ValueSet",
        "url": "urn:advp:flt:vs:regex-prop",
        "status": "active",
        "compose": {
            "include": [{
                "system": "urn:advp:flt:cs:regex",
                "filter": [{
                    "property": "group",
                    "op": "regex",
                    "value": "\\"
                }]
            }]
        }
    });
    let ok = run_release(
        &catalog,
        Release::R5,
        "ValueSet",
        "expand",
        vec![
            json!({"name": "valueSet", "resource": vs_bad_prop_regex}),
            json!({"name": "tx-resource", "resource": cs}),
        ],
    );
    assert_eq!(ok["expansion"]["total"], 0);
}

/// Case `advp-r4-00003`: verify multi-supplement property filter ordering (already fixed in
/// `t244-fix-engine-proto` commit `31bfdf5`). When L1 precedes L0 and both declare `suppTier`,
/// filtering `suppTier = tier0` orders codes by first appearance across all declaring layers
/// (`R0_0` before `R1`).
#[test]
fn expand_multi_supplement_filter_order_matches_js_advp_r4_00003() {
    let catalog = Arc::new(Catalog::load(vec![], vec![]).unwrap());
    let cs = json!({
        "resourceType": "CodeSystem",
        "url": "urn:advp:supp:cs:mesh2",
        "version": "1.0",
        "status": "active",
        "content": "complete",
        "concept": [
            {"code": "R0", "display": "Root R0", "concept": [
                {"code": "R0_0", "display": "Child R0_0", "concept": [
                    {"code": "R0_0_G", "display": "Grandchild R0_0_G"}
                ]}
            ]},
            {"code": "R1", "display": "Root R1", "concept": [
                {"code": "R1_0", "display": "Child R1_0", "concept": [
                    {"code": "R1_0_G", "display": "Grandchild R1_0_G"}
                ]}
            ]}
        ]
    });
    let l1 = json!({
        "resourceType": "CodeSystem",
        "url": "urn:advp:supp:mesh2:L1",
        "version": "1.1.0",
        "status": "active",
        "content": "supplement",
        "supplements": "urn:advp:supp:cs:mesh2|1.0",
        "property": [{"code": "suppTier", "uri": "urn:advp:prop:suppTier", "type": "code"}],
        "concept": [
            {"code": "R0_0", "property": [{"code": "suppTier", "valueCode": "tier1"}]},
            {"code": "R0", "property": [{"code": "suppTier", "valueCode": "tier1"}]},
            {"code": "R0_0_G", "property": [{"code": "suppTier", "valueCode": "tier1"}]},
            {"code": "R1_0_G", "property": [{"code": "suppTier", "valueCode": "tier1"}]}
        ]
    });
    let l0 = json!({
        "resourceType": "CodeSystem",
        "url": "urn:advp:supp:mesh2:L0",
        "version": "1.0.0",
        "status": "active",
        "content": "supplement",
        "supplements": "urn:advp:supp:cs:mesh2|1.0",
        "property": [{"code": "suppTier", "uri": "urn:advp:prop:suppTier", "type": "code"}],
        "concept": [
            {"code": "R1", "property": [{"code": "suppTier", "valueCode": "tier0"}]},
            {"code": "R0", "property": [{"code": "suppTier", "valueCode": "tier0"}]},
            {"code": "R0_0_G", "property": [{"code": "suppTier", "valueCode": "tier0"}]},
            {"code": "R0_0", "property": [{"code": "suppTier", "valueCode": "tier0"}]},
            {"code": "R1_0", "property": [{"code": "suppTier", "valueCode": "tier0"}]}
        ]
    });
    let vs = json!({
        "resourceType": "ValueSet",
        "url": "urn:advp:supp:vs:mesh2",
        "status": "active",
        "compose": {
            "include": [{
                "system": "urn:advp:supp:cs:mesh2",
                "filter": [{"property": "suppTier", "op": "=", "value": "tier0"}]
            }]
        },
        "extension": [{
            "url": "http://hl7.org/fhir/StructureDefinition/valueset-supplement",
            "valueCanonical": "urn:advp:supp:mesh2:L0"
        }]
    });
    let answer = run_release(
        &catalog,
        Release::R4,
        "ValueSet",
        "expand",
        vec![
            json!({"name": "valueSet", "resource": vs}),
            json!({"name": "useSupplement", "valueCanonical": "urn:advp:supp:mesh2:L0"}),
            json!({"name": "useSupplement", "valueCanonical": "urn:advp:supp:mesh2:L1"}),
            json!({"name": "tx-resource", "resource": l1}),
            json!({"name": "tx-resource", "resource": cs}),
            json!({"name": "tx-resource", "resource": l0}),
        ],
    );
    assert_eq!(answer["expansion"]["total"], 5);
    let contains = answer["expansion"]["contains"].as_array().unwrap();
    // R0_0 appears first in L1, and matches suppTier=tier0 in L0.
    assert_eq!(contains[0]["code"], "R0_0");
}

/// Cases `advp-r4-00044` / `advp-r4-00065` & `advp-r5-00037`: verify Seed-1 fixes merged into
/// HEAD also resolve these Seed-2 cases.
#[test]
fn verify_seed1_merged_fixes_cover_seed2_param_and_issue_order() {
    let catalog = Arc::new(Catalog::load(vec![], vec![]).unwrap());
    let cs = json!({
        "resourceType": "CodeSystem",
        "url": "urn:advp:s2:cs",
        "version": "1.0",
        "status": "active",
        "content": "complete",
        "concept": [{"code": "R0", "display": "Root R0"}]
    });
    let vs = json!({
        "resourceType": "ValueSet",
        "url": "urn:advp:s2:vs",
        "status": "active",
        "compose": {"include": [{"system": "urn:advp:s2:cs"}]}
    });
    // advp-r4-00044: displayLanguage precedes system-version -> INVALID_DISPLAY_NAME first
    let err = run_release_err(
        &catalog,
        Release::R4,
        "ValueSet",
        "expand",
        vec![
            json!({"name": "valueSet", "resource": vs}),
            json!({"name": "tx-resource", "resource": cs}),
            json!({"name": "displayLanguage", "valueCode": "1 UNION SELECT * FROM sqlite_master --"}),
            json!({"name": "system-version", "valueCanonical": "urn:advp:bad:'; DROP TABLE concepts; --"}),
        ],
    );
    assert_eq!(err.status, 400);
    assert_eq!(err.code, "processing");
    assert_eq!(
        err.outcome()["issue"][0]["extension"][0]["valueString"],
        "INVALID_DISPLAY_NAME"
    );

    // advp-r5-00037: CODESYSTEM_VERSION_NEEDED precedes VALUESET_VERSION_CHECK
    let cs1 = json!({
        "resourceType": "CodeSystem",
        "url": "urn:advp:ver:cs:s2",
        "version": "1.0.0",
        "status": "active",
        "content": "complete",
        "versionNeeded": true,
        "concept": [{"code": "R0", "display": "R0 v1"}]
    });
    let cs2 = json!({
        "resourceType": "CodeSystem",
        "url": "urn:advp:ver:cs:s2",
        "version": "2.0.0",
        "status": "active",
        "content": "fragment",
        "versionNeeded": true,
        "concept": [{"code": "R0", "display": "R0 v2"}]
    });
    let vs_ver = json!({
        "resourceType": "ValueSet",
        "url": "urn:advp:ver:vs:s2",
        "status": "active",
        "compose": {"include": [{"system": "urn:advp:ver:cs:s2", "version": "1.0.0"}]}
    });
    let p = json!({
        "resourceType": "Parameters",
        "parameter": [
            {"name": "valueSet", "resource": vs_ver},
            {"name": "tx-resource", "resource": cs1},
            {"name": "tx-resource", "resource": cs2},
            {"name": "system-version", "valueCanonical": "urn:advp:ver:cs:s2|1.0.0"},
            {"name": "force-system-version", "valueCanonical": "urn:advp:ver:cs:s2|2.0.0"},
            {"name": "check-system-version", "valueCanonical": "urn:advp:ver:cs:s2|1.0.0"},
            {"name": "system", "valueUri": "urn:advp:ver:cs:s2"},
            {"name": "code", "valueCode": "R0"}
        ]
    });
    let vc = execute(&catalog.view(vec![], &p), "ValueSet", "validate-code", &p).unwrap();
    let ids: Vec<&str> = param(&vc, "issues")[0]["resource"]["issue"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|i| i["extension"][0]["valueString"].as_str())
        .collect();
    assert_eq!(
        ids,
        vec!["CODESYSTEM_VERSION_NEEDED", "VALUESET_VERSION_CHECK"]
    );
}
