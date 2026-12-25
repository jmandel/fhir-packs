//! Task 241 parity regressions:
//! - Imported ValueSet inside `compose.exclude` preserves `#oo1` unknown-code warnings
//! - Stored-only ValueSet without `total` expanded with `count` does not emit `valueset-unclosed`
//! - Duplicate-code supplement display tie-breaking picks the last occurrence
//! - `ABSTRACT_CODE_NOT_ALLOWED` alongside wrong display on `CodeSystem/$validate-code`,
//!   and on whole-system include + exclude
//! - `CodeableConcept` duplicate unknown coding deduplicates `Unknown_Code_in_Version`
//! - `CodeSystem/$validate-code` on `content: "example"` without explicit version reports
//!   `UNKNOWN_CODESYSTEM_VERSION` with `url|version`
//! - `CodeSystem/$validate-code` on a supplement reports `CODESYSTEM_CS_NO_SUPPLEMENT` without
//!   synthesizing an unrequested `version` output parameter
//! - Outside-ValueSet wrong display with no known displays in the requested language emits
//!   `NO_VALID_DISPLAY_AT_ALL` warning
//! - `ConceptMap.group.unmapped` fixed coding omits empty `display`
//! - Whole-system expansion with `excludeNested=false` and `activeOnly=true` promotes active
//!   descendants under the nearest active ancestor
//! - BCP-47 multi-filter rejection reports every failing filter in the clause
//! - BCP-47 `x-custom` `$lookup` with `displayLanguage=en` emits fallback warning
use crate::common::fhir::{
    empty_catalog, issue_triples as issues, params_named as param, run as run_on,
};
use serde_json::{Value, json};

fn tx(resource: Value) -> Value {
    json!({"name": "tx-resource", "resource": resource})
}

fn run(kind: &str, operation: &str, parameter: Vec<Value>) -> Value {
    run_on(&empty_catalog(), kind, operation, parameter)
}

#[test]
fn exclude_imported_valueset_preserves_unknown_code_warning() {
    let cs = json!({
        "resourceType": "CodeSystem",
        "url": "urn:test:cs",
        "version": "1.0",
        "status": "active",
        "content": "complete",
        "concept": [{"code": "a", "display": "Alpha"}, {"code": "b", "display": "Beta"}]
    });
    let excluded_vs = json!({
        "resourceType": "ValueSet",
        "url": "urn:test:excluded-vs",
        "version": "1.0",
        "status": "active",
        "compose": {
            "include": [{"system": "urn:test:cs", "concept": [{"code": "b"}, {"code": "missing"}]}]
        }
    });
    let vs = json!({
        "resourceType": "ValueSet",
        "url": "urn:test:main-vs",
        "version": "1.0",
        "status": "active",
        "compose": {
            "include": [{"system": "urn:test:cs"}],
            "exclude": [{"valueSet": ["urn:test:excluded-vs"]}]
        }
    });
    let expanded = run(
        "ValueSet",
        "expand",
        vec![
            json!({"name": "valueSet", "resource": vs}),
            tx(cs),
            tx(excluded_vs),
        ],
    );
    let contains = expanded["expansion"]["contains"].as_array().unwrap();
    assert_eq!(contains.len(), 1);
    assert_eq!(contains[0]["code"], "a");
    let oo = expanded["contained"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["resourceType"] == "OperationOutcome")
        .expect("contained #oo1 OperationOutcome");
    let has_warning = oo["issue"].as_array().unwrap().iter().any(|i| {
        i["severity"] == "warning"
            && i["extension"]
                .as_array()
                .into_iter()
                .flatten()
                .any(|e| e["valueString"] == "VALUESET_EXPANSION_INCLUDE_UNKNOWN_CODE")
    });
    assert!(has_warning, "expected unknown-code warning in {oo}");
}

#[test]
fn stored_only_valueset_without_total_is_not_marked_unclosed_when_paged() {
    let contains: Vec<Value> = (1..=6)
        .map(|i| json!({"system": "urn:test:cs", "code": format!("c{i}"), "display": format!("Code {i}")}))
        .collect();
    let stored = json!({
        "resourceType": "ValueSet",
        "url": "urn:test:stored-only",
        "version": "1.0",
        "status": "active",
        "expansion": {
            "identifier": "urn:uuid:11111111-1111-1111-1111-111111111111",
            "timestamp": "2026-01-01T00:00:00Z",
            "contains": contains
        }
    });
    let expanded = run(
        "ValueSet",
        "expand",
        vec![
            json!({"name": "valueSet", "resource": stored}),
            json!({"name": "count", "valueInteger": 5}),
        ],
    );
    assert_eq!(
        expanded["expansion"]["contains"].as_array().unwrap().len(),
        5
    );
    assert!(
        !expanded["expansion"]["extension"]
            .as_array()
            .into_iter()
            .flatten()
            .any(|e| e["url"] == "http://hl7.org/fhir/StructureDefinition/valueset-unclosed"),
        "unexpected valueset-unclosed in {expanded}"
    );

    // Explicit valueset-unclosed extension on the stored expansion is still preserved.
    let unclosed = json!({
        "resourceType": "ValueSet",
        "url": "urn:test:stored-unclosed",
        "version": "1.0",
        "status": "active",
        "expansion": {
            "extension": [{
                "url": "http://hl7.org/fhir/StructureDefinition/valueset-unclosed",
                "valueBoolean": true
            }],
            "identifier": "urn:uuid:22222222-2222-2222-2222-222222222222",
            "timestamp": "2026-01-01T00:00:00Z",
            "contains": [{"system": "urn:test:cs", "code": "c1", "display": "Code 1"}]
        }
    });
    let expanded_unclosed = run(
        "ValueSet",
        "expand",
        vec![json!({"name": "valueSet", "resource": unclosed})],
    );
    assert!(
        expanded_unclosed["expansion"]["extension"]
            .as_array()
            .into_iter()
            .flatten()
            .any(|e| {
                e["url"] == "http://hl7.org/fhir/StructureDefinition/valueset-unclosed"
                    && e["valueBoolean"] == true
            }),
        "expected valueset-unclosed in {expanded_unclosed}"
    );
}

#[test]
fn duplicate_code_in_supplement_uses_last_occurrence_display() {
    let cs = json!({
        "resourceType": "CodeSystem",
        "url": "urn:test:base-dup",
        "version": "1.0",
        "status": "active",
        "content": "complete",
        "concept": [{"code": "p1", "display": "Parent One"}]
    });
    let supp = json!({
        "resourceType": "CodeSystem",
        "url": "urn:test:supp-dup",
        "version": "1.0",
        "status": "active",
        "content": "supplement",
        "supplements": "urn:test:base-dup|1.0",
        "concept": [
            {"code": "p1", "designation": [{"language": "fr", "value": "Pere Un A"}]},
            {"code": "p1", "designation": [{"language": "fr", "value": "Pere Un B"}]}
        ]
    });
    let vs = json!({
        "resourceType": "ValueSet",
        "url": "urn:test:vs-dup",
        "status": "active",
        "compose": {"include": [{"system": "urn:test:base-dup"}]}
    });
    let expanded = run(
        "ValueSet",
        "expand",
        vec![
            json!({"name": "valueSet", "resource": vs}),
            json!({"name": "useSupplement", "valueCanonical": "urn:test:supp-dup|1.0"}),
            json!({"name": "displayLanguage", "valueCode": "fr"}),
            tx(cs),
            tx(supp),
        ],
    );
    assert_eq!(expanded["expansion"]["contains"][0]["display"], "Pere Un B");
}

#[test]
fn abstract_code_not_allowed_reported_alongside_wrong_display_and_on_excluded_whole_system() {
    let cs = json!({
        "resourceType": "CodeSystem",
        "url": "urn:test:abs",
        "version": "1.0",
        "status": "active",
        "content": "complete",
        "property": [{"code": "notSelectable", "uri": "http://hl7.org/fhir/concept-properties#notSelectable", "type": "boolean"}],
        "concept": [{
            "code": "abs1",
            "display": "Abstract Root",
            "property": [{"code": "notSelectable", "valueBoolean": true}]
        }]
    });
    let cs_val = run(
        "CodeSystem",
        "validate-code",
        vec![
            json!({"name": "url", "valueUri": "urn:test:abs"}),
            json!({"name": "code", "valueCode": "abs1"}),
            json!({"name": "display", "valueString": "Wrong Display"}),
            json!({"name": "abstract", "valueBoolean": false}),
            tx(cs.clone()),
        ],
    );
    assert_eq!(param(&cs_val, "result")[0]["valueBoolean"], false);
    let ids: Vec<String> = issues(&cs_val).into_iter().map(|(_, id, _)| id).collect();
    assert!(
        ids.iter().any(|id| id == "ABSTRACT_CODE_NOT_ALLOWED"),
        "missing ABSTRACT_CODE_NOT_ALLOWED in {cs_val}"
    );
    assert!(
        ids.iter()
            .any(|id| id == "Display_Name_for__should_be_one_of__instead_of"),
        "missing display error in {cs_val}"
    );

    let vs = json!({
        "resourceType": "ValueSet",
        "url": "urn:test:abs-vs",
        "status": "active",
        "compose": {
            "include": [{"system": "urn:test:abs"}],
            "exclude": [{"system": "urn:test:abs", "concept": [{"code": "abs1"}]}]
        }
    });
    let vs_val = run(
        "ValueSet",
        "validate-code",
        vec![
            json!({"name": "valueSet", "resource": vs}),
            json!({"name": "system", "valueUri": "urn:test:abs"}),
            json!({"name": "code", "valueCode": "abs1"}),
            json!({"name": "abstract", "valueBoolean": false}),
            tx(cs),
        ],
    );
    assert_eq!(param(&vs_val, "result")[0]["valueBoolean"], false);
    assert!(
        issues(&vs_val)
            .iter()
            .any(|(_, id, _)| id == "ABSTRACT_CODE_NOT_ALLOWED"),
        "missing ABSTRACT_CODE_NOT_ALLOWED on excluded whole-system code in {vs_val}"
    );
}

#[test]
fn codeable_concept_deduplicates_unknown_code_in_version() {
    let cs = json!({
        "resourceType": "CodeSystem",
        "url": "urn:test:cc-cs",
        "version": "1.0",
        "status": "active",
        "content": "complete",
        "concept": [{"code": "a", "display": "Alpha"}]
    });
    // Listed-concept include (not whole-system): unknown codes are reported via the fallback
    // CodeSystem lookup (validate.js:1318), which deduplicates Unknown_Code_in_Version across
    // repeated codings (whereas whole-system includes emit per-coding issues at validate.js:1921).
    let vs = json!({
        "resourceType": "ValueSet",
        "url": "urn:test:cc-vs",
        "status": "active",
        "compose": {"include": [{"system": "urn:test:cc-cs", "concept": [{"code": "a"}]}]}
    });
    let answer = run(
        "ValueSet",
        "validate-code",
        vec![
            json!({"name": "valueSet", "resource": vs}),
            json!({"name": "codeableConcept", "valueCodeableConcept": {
                "coding": [
                    {"system": "urn:test:cc-cs", "code": "nope"},
                    {"system": "urn:test:cc-cs", "code": "nope"}
                ]
            }}),
            tx(cs),
        ],
    );
    assert_eq!(param(&answer, "result")[0]["valueBoolean"], false);
    let unknown_count = issues(&answer)
        .iter()
        .filter(|(_, id, _)| id == "Unknown_Code_in_Version")
        .count();
    assert_eq!(
        unknown_count, 1,
        "expected 1 Unknown_Code_in_Version in {answer}"
    );
}

#[test]
fn validate_code_on_example_codesystem_without_version_reports_known_unusable_version() {
    let cs = json!({
        "resourceType": "CodeSystem",
        "url": "urn:test:example-cs",
        "version": "2.0.0",
        "status": "active",
        "content": "example",
        "concept": [{"code": "e1", "display": "Example 1"}]
    });
    let answer = run(
        "CodeSystem",
        "validate-code",
        vec![
            json!({"name": "url", "valueUri": "urn:test:example-cs"}),
            json!({"name": "code", "valueCode": "e1"}),
            tx(cs),
        ],
    );
    assert_eq!(param(&answer, "result")[0]["valueBoolean"], false);
    assert_eq!(
        param(&answer, "x-caused-by-unknown-system")[0]["valueCanonical"],
        "urn:test:example-cs|2.0.0"
    );
    let iss = issues(&answer);
    assert!(
        iss.iter().any(|(_, id, text)| {
            id == "UNKNOWN_CODESYSTEM_VERSION"
                && text.contains("2.0.0 (known, but its content is example, so it can't be used)")
        }),
        "expected UNKNOWN_CODESYSTEM_VERSION in {answer}"
    );
}

#[test]
fn validate_code_on_supplement_omits_unrequested_version_parameter() {
    let supp = json!({
        "resourceType": "CodeSystem",
        "url": "urn:test:supp-only",
        "version": "3.1.4",
        "status": "active",
        "content": "supplement",
        "supplements": "urn:test:base",
        "concept": [{"code": "a", "display": "Alpha"}]
    });
    let answer = run(
        "CodeSystem",
        "validate-code",
        vec![
            json!({"name": "url", "valueUri": "urn:test:supp-only"}),
            json!({"name": "code", "valueCode": "a"}),
            tx(supp),
        ],
    );
    assert_eq!(param(&answer, "result")[0]["valueBoolean"], false);
    assert!(
        param(&answer, "version").is_empty(),
        "CODESYSTEM_CS_NO_SUPPLEMENT should not synthesize version when unrequested: {answer}"
    );
    assert!(
        issues(&answer).iter().any(|(_, id, text)| {
            id == "CODESYSTEM_CS_NO_SUPPLEMENT" && text.contains("urn:test:supp-only|3.1.4")
        }),
        "expected CODESYSTEM_CS_NO_SUPPLEMENT in {answer}"
    );
}

#[test]
fn outside_vs_wrong_display_with_no_displays_for_language_emits_warning() {
    let cs = json!({
        "resourceType": "CodeSystem",
        "url": "urn:test:lang-cs",
        "version": "1.0",
        "status": "active",
        "content": "complete",
        "language": "en",
        "concept": [
            {"code": "in1", "display": "Inside"},
            {"code": "out1", "display": "Outside"}
        ]
    });
    let vs = json!({
        "resourceType": "ValueSet",
        "url": "urn:test:lang-vs",
        "status": "active",
        "compose": {"include": [{"system": "urn:test:lang-cs", "concept": [{"code": "in1"}]}]}
    });
    let answer = run(
        "ValueSet",
        "validate-code",
        vec![
            json!({"name": "valueSet", "resource": vs}),
            json!({"name": "system", "valueUri": "urn:test:lang-cs"}),
            json!({"name": "code", "valueCode": "out1"}),
            json!({"name": "display", "valueString": "Wrong"}),
            json!({"name": "displayLanguage", "valueCode": "fr"}),
            tx(cs),
        ],
    );
    assert_eq!(param(&answer, "result")[0]["valueBoolean"], false);
    assert!(
        issues(&answer).iter().any(|(sev, id, text)| {
            sev == "warning"
                && id == "NO_VALID_DISPLAY_AT_ALL"
                && text.contains("No displays are known")
        }),
        "expected NO_VALID_DISPLAY_AT_ALL warning in {answer}"
    );
}

#[test]
fn translate_unmapped_fixed_omits_empty_display() {
    let cm = json!({
        "resourceType": "ConceptMap",
        "url": "urn:test:cm-empty-display",
        "version": "1.0",
        "status": "active",
        "group": [{
            "source": "urn:test:src",
            "target": "urn:test:dst",
            "element": [{"code": "mapped", "target": [{"code": "t1", "equivalence": "equivalent"}]}],
            "unmapped": {"mode": "fixed", "code": "fallback", "display": ""}
        }]
    });
    let answer = run(
        "ConceptMap",
        "translate",
        vec![
            json!({"name": "url", "valueUri": "urn:test:cm-empty-display"}),
            json!({"name": "system", "valueUri": "urn:test:src"}),
            json!({"name": "code", "valueCode": "other"}),
            tx(cm),
        ],
    );
    assert_eq!(param(&answer, "result")[0]["valueBoolean"], true);
    let concept = param(&answer, "match")[0]["part"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["name"] == "concept")
        .unwrap();
    assert_eq!(concept["valueCoding"]["code"], "fallback");
    assert!(
        concept["valueCoding"].get("display").is_none(),
        "empty display should be omitted: {answer}"
    );
}

#[test]
fn active_only_nested_expansion_promotes_active_children_under_nearest_active_ancestor() {
    let cs = json!({
        "resourceType": "CodeSystem",
        "url": "urn:test:hier",
        "version": "1.0",
        "status": "active",
        "content": "complete",
        "property": [{"code": "status", "uri": "http://hl7.org/fhir/concept-properties#status", "type": "code"}],
        "concept": [{
            "code": "root",
            "display": "Root",
            "concept": [{
                "code": "mid",
                "display": "Middle Inactive",
                "property": [{"code": "status", "valueCode": "retired"}],
                "concept": [{
                    "code": "leaf",
                    "display": "Active Leaf"
                }]
            }]
        }]
    });
    let vs = json!({
        "resourceType": "ValueSet",
        "url": "urn:test:hier-vs",
        "status": "active",
        "compose": {"include": [{"system": "urn:test:hier"}]}
    });
    let expanded = run(
        "ValueSet",
        "expand",
        vec![
            json!({"name": "valueSet", "resource": vs}),
            json!({"name": "activeOnly", "valueBoolean": true}),
            json!({"name": "excludeNested", "valueBoolean": false}),
            tx(cs),
        ],
    );
    let root = &expanded["expansion"]["contains"];
    assert_eq!(root.as_array().unwrap().len(), 1, "{expanded}");
    assert_eq!(root[0]["code"], "root");
    assert_eq!(root[0]["contains"][0]["code"], "leaf", "{expanded}");
}

#[test]
fn bcp47_multi_filter_rejection_reports_all_failing_filters() {
    let vs = json!({
        "resourceType": "ValueSet",
        "url": "urn:test:bcp47-multi",
        "status": "active",
        "compose": {
            "include": [{
                "system": "urn:ietf:bcp:47",
                "filter": [
                    {"property": "language", "op": "=", "value": "fr"},
                    {"property": "region", "op": "=", "value": "US"}
                ]
            }]
        }
    });
    let answer = run(
        "ValueSet",
        "validate-code",
        vec![
            json!({"name": "valueSet", "resource": vs}),
            json!({"name": "system", "valueUri": "urn:ietf:bcp:47"}),
            json!({"name": "code", "valueCode": "en-GB"}),
        ],
    );
    assert_eq!(param(&answer, "result")[0]["valueBoolean"], false);
    let message = param(&answer, "message")[0]["valueString"]
        .as_str()
        .unwrap_or_default();
    assert!(
        message.contains("language") && message.contains("region"),
        "expected both filter rejections in message: {answer}"
    );
}

#[test]
fn bcp47_private_use_lookup_with_display_language_emits_fallback_warning() {
    let answer = run(
        "CodeSystem",
        "lookup",
        vec![
            json!({"name": "system", "valueUri": "urn:ietf:bcp:47"}),
            json!({"name": "code", "valueCode": "x-custom"}),
            json!({"name": "displayLanguage", "valueCode": "en"}),
        ],
    );
    let warning = param(&answer, "warning");
    assert_eq!(warning.len(), 1, "expected fallback warning in {answer}");
    assert!(
        warning[0]["valueString"]
            .as_str()
            .unwrap_or_default()
            .contains("There is no display in the language 'en' for the code 'x-custom'"),
        "unexpected warning text in {answer}"
    );
}
