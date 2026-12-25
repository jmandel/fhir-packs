//! Task 241 parity regressions for `$validate-code` and SNOMED editions:
//! 1. Stored-expansion-only `$validate-code` checks CodeSystem availability (`v3se-r4-00002`,
//!    `v3se-r4-00003`, `v3se-r4-00025`, `v3se-r4-00056`).
//! 2. Server-loaded `not-present` / `fragment` CodeSystem `$validate-code` returns 200 with
//!    `result: true` and `UNKNOWN_CODE_IN_FRAGMENT` warning (`vcs-r4-00109`, `vcs-r4-00211`).
//! 3. Server-loaded `example` CodeSystem `$validate-code` emits `mode = example` warning and
//!    populates `message` (`vcs-r4-00027`, `vcs-r4-00152`).
//! 4. Missing/unused `valueset-supplement` fails with 422 `VALUESET_SUPPLEMENT_MISSING` even when
//!    the ValueSet's CodeSystem is an unindexed `example` tx-resource or unknown (`vvs-r5-00169`,
//!    `vvs-r4-00049`).
//! 5. `CodeableConcept` with `activeOnly: true` fails with `STATUS_CODE_WARNING_CODE` when a
//!    coding matches an include (even if excluded by `compose.exclude`) and is inactive
//!    (`vcombo-r5-00042`, `vcombo-r4-00037`).
//! 6. SNOMED concrete-domain SCG `$lookup` supports `normalFormTerse` and `normalForm`
//!    (`pdeep-r5-00412`).
//! 7. Non-English SNOMED edition computes per-concept `_displayLanguage` from the description's
//!    actual language/dialect rather than the edition's `default_language` (`v3se-r4-00065`).
use fhirsmith_next::{Catalog, engine::execute};
use rusqlite::{Connection, params};
use serde_json::{Value, json};
use std::sync::Arc;
use tempfile::tempdir;

fn tx(resource: Value) -> Value {
    json!({"name": "tx-resource", "resource": resource})
}

fn run_with(loaded: Vec<Value>, kind: &str, operation: &str, parameter: Vec<Value>) -> Value {
    let catalog = Arc::new(Catalog::load(vec![], loaded).unwrap());
    let p = json!({"resourceType": "Parameters", "parameter": parameter});
    execute(&catalog.view(vec![], &p), kind, operation, &p).unwrap()
}

fn run_err(
    loaded: Vec<Value>,
    kind: &str,
    operation: &str,
    parameter: Vec<Value>,
) -> fhirsmith_next::TxError {
    let catalog = Arc::new(Catalog::load(vec![], loaded).unwrap());
    let p = json!({"resourceType": "Parameters", "parameter": parameter});
    execute(&catalog.view(vec![], &p), kind, operation, &p).unwrap_err()
}

use crate::common::fhir::{issue_triples as issues, params_named as param};

fn param_names(answer: &Value) -> Vec<&str> {
    answer["parameter"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|p| p["name"].as_str())
        .collect()
}

#[test]
fn stored_expansion_only_validate_code_checks_missing_codesystem() {
    let vs = json!({
        "resourceType": "ValueSet",
        "url": "urn:v3:se:no-compose",
        "version": "1.0",
        "status": "active",
        "expansion": {
            "identifier": "urn:uuid:11111111-2222-4333-8444-555555555555",
            "timestamp": "2026-06-01T00:00:00Z",
            "total": 3,
            "parameter": [
                {"name": "used-codesystem", "valueUri": "urn:v3:se:missing-cs|1.2.3"}
            ],
            "contains": [
                {
                    "system": "urn:v3:se:missing-cs",
                    "version": "1.2.3",
                    "code": "ALPHA",
                    "display": "Alpha Concept"
                },
                {
                    "system": "urn:v3:se:missing-cs",
                    "version": "1.2.3",
                    "code": "BETA",
                    "display": "Beta Inactive",
                    "inactive": true
                },
                {
                    "system": "urn:v3:se:missing-cs",
                    "version": "1.2.3",
                    "code": "GAMMA",
                    "display": "Gamma Abstract",
                    "abstract": true
                }
            ]
        }
    });

    // v3se-r4-00002: code IN stored expansion, CodeSystem missing -> x-caused-by-unknown-system
    let found = run_with(
        vec![],
        "ValueSet",
        "validate-code",
        vec![
            json!({"name": "valueSet", "resource": vs}),
            json!({"name": "system", "valueUri": "urn:v3:se:missing-cs"}),
            json!({"name": "code", "valueCode": "ALPHA"}),
        ],
    );
    assert_eq!(
        param_names(&found),
        vec![
            "result",
            "system",
            "x-caused-by-unknown-system",
            "code",
            "message",
            "issues"
        ],
        "{found}"
    );
    assert_eq!(param(&found, "result")[0]["valueBoolean"], false);
    assert_eq!(
        param(&found, "x-caused-by-unknown-system")[0]["valueCanonical"],
        "urn:v3:se:missing-cs"
    );
    assert_eq!(
        param(&found, "message")[0]["valueString"],
        "A definition for CodeSystem 'urn:v3:se:missing-cs' could not be found, so the code cannot be validated; A definition for CodeSystem 'urn:v3:se:missing-cs' version '1.2.3' could not be found, so the code cannot be validated. No versions of this code system are known"
    );
    let found_issues = issues(&found);
    assert_eq!(found_issues.len(), 1, "{found_issues:?}");
    assert_eq!(found_issues[0].0, "error");
    assert_eq!(found_issues[0].1, "UNKNOWN_CODESYSTEM_VERSION_NONE");

    // v3se-r4-00003: code NOT in stored expansion, CodeSystem missing -> x-unknown-system,
    // no `version` before `result`, and both UNKNOWN_CODESYSTEM + not-in-vs issues
    let missing = run_with(
        vec![],
        "ValueSet",
        "validate-code",
        vec![
            json!({"name": "valueSet", "resource": vs}),
            json!({"name": "system", "valueUri": "urn:v3:se:missing-cs"}),
            json!({"name": "code", "valueCode": "NOT_IN_VS"}),
        ],
    );
    assert_eq!(
        param_names(&missing),
        vec![
            "result",
            "system",
            "x-unknown-system",
            "code",
            "message",
            "issues"
        ],
        "{missing}"
    );
    assert_eq!(param(&missing, "result")[0]["valueBoolean"], false);
    assert_eq!(
        param(&missing, "x-unknown-system")[0]["valueCanonical"],
        "urn:v3:se:missing-cs"
    );
    let missing_issues = issues(&missing);
    assert_eq!(missing_issues.len(), 2, "{missing_issues:?}");
    assert_eq!(missing_issues[0].1, "UNKNOWN_CODESYSTEM");
    assert_eq!(
        missing_issues[1].1,
        "None_of_the_provided_codes_are_in_the_value_set_one"
    );

    // v3se-r4-00056: empty stored expansion, CodeSystem missing -> x-unknown-system
    let empty_vs = json!({
        "resourceType": "ValueSet",
        "url": "urn:v3:se:empty",
        "status": "active",
        "expansion": {
            "identifier": "urn:uuid:11111111-2222-4333-8444-555555555555",
            "timestamp": "2026-06-01T00:00:00Z",
            "total": 0
        }
    });
    let empty = run_with(
        vec![],
        "ValueSet",
        "validate-code",
        vec![
            json!({"name": "valueSet", "resource": empty_vs}),
            json!({"name": "system", "valueUri": "urn:v3:se:missing-cs"}),
            json!({"name": "code", "valueCode": "ANY"}),
        ],
    );
    assert_eq!(
        param_names(&empty),
        vec![
            "result",
            "system",
            "x-unknown-system",
            "code",
            "message",
            "issues"
        ],
        "{empty}"
    );
    assert_eq!(issues(&empty)[0].1, "UNKNOWN_CODESYSTEM");
    assert_eq!(
        issues(&empty)[1].1,
        "None_of_the_provided_codes_are_in_the_value_set_one"
    );

    // When the CodeSystem IS available, stored-expansion-only validation succeeds.
    let cs = json!({
        "resourceType": "CodeSystem",
        "url": "urn:v3:se:missing-cs",
        "version": "1.2.3",
        "status": "active",
        "content": "complete",
        "concept": [{"code": "ALPHA", "display": "Alpha Concept"}]
    });
    let ok = run_with(
        vec![cs],
        "ValueSet",
        "validate-code",
        vec![
            json!({"name": "valueSet", "resource": vs}),
            json!({"name": "system", "valueUri": "urn:v3:se:missing-cs"}),
            json!({"name": "code", "valueCode": "ALPHA"}),
        ],
    );
    assert_eq!(param(&ok, "result")[0]["valueBoolean"], true);
    assert_eq!(param(&ok, "version")[0]["valueString"], "1.2.3");
    assert_eq!(param(&ok, "display")[0]["valueString"], "Alpha Concept");
}

#[test]
fn not_present_and_fragment_codesystems_validate_with_fragment_warning() {
    // vcs-r4-00109: server-loaded content=not-present CodeSystem
    let not_present = json!({
        "resourceType": "CodeSystem",
        "url": "http://terminology.hl7.org/CodeSystem/time-period-ranges",
        "version": "1.0.0",
        "status": "active",
        "content": "not-present"
    });
    let res = run_with(
        vec![not_present],
        "CodeSystem",
        "validate-code",
        vec![
            json!({"name": "url", "valueUri": "http://terminology.hl7.org/CodeSystem/time-period-ranges"}),
            json!({"name": "version", "valueString": "1.0.0"}),
            json!({"name": "code", "valueCode": "sample-code"}),
        ],
    );
    assert_eq!(param(&res, "result")[0]["valueBoolean"], true, "{res}");
    assert_eq!(param(&res, "version")[0]["valueString"], "1.0.0");
    assert!(param(&res, "message").is_empty(), "{res}");
    let iss = issues(&res);
    assert_eq!(iss.len(), 1, "{iss:?}");
    assert_eq!(iss[0].0, "warning");
    assert_eq!(iss[0].1, "UNKNOWN_CODE_IN_FRAGMENT");
    assert!(
        iss[0].2.contains("Unknown Code 'sample-code' in the CodeSystem 'http://terminology.hl7.org/CodeSystem/time-period-ranges' version '1.0.0'"),
        "{}",
        iss[0].2
    );

    // vcs-r4-00211: experimental content=not-present CodeSystem preserves MSG_EXPERIMENTAL + warning
    let experimental_np = json!({
        "resourceType": "CodeSystem",
        "url": "http://hl7.org/fhir/CodeSystem/summary",
        "version": "4.0.1",
        "status": "active",
        "experimental": true,
        "content": "not-present"
    });
    let res2 = run_with(
        vec![experimental_np],
        "CodeSystem",
        "validate-code",
        vec![
            json!({"name": "url", "valueUri": "http://hl7.org/fhir/CodeSystem/summary"}),
            json!({"name": "version", "valueString": "4.0.1"}),
            json!({"name": "code", "valueCode": "sample-code"}),
        ],
    );
    assert_eq!(param(&res2, "result")[0]["valueBoolean"], true, "{res2}");
    let iss2 = issues(&res2);
    assert_eq!(iss2.len(), 2, "{iss2:?}");
    assert_eq!(iss2[0].1, "MSG_EXPERIMENTAL");
    assert_eq!(iss2[1].1, "UNKNOWN_CODE_IN_FRAGMENT");
}

#[test]
fn example_codesystem_validate_code_emits_message_and_warning_issue() {
    // vcs-r4-00027 & vcs-r4-00152: server-loaded content=example CodeSystem
    let program = json!({
        "resourceType": "CodeSystem",
        "url": "http://terminology.hl7.org/CodeSystem/program",
        "version": "4.0.1",
        "status": "draft",
        "valueSet": "http://hl7.org/fhir/ValueSet/program",
        "content": "example",
        "concept": [
            {"code": "15", "display": "Closing the Gap (CTG)"}
        ]
    });
    let with_disp = run_with(
        vec![program.clone()],
        "CodeSystem",
        "validate-code",
        vec![
            json!({"name": "url", "valueUri": "http://terminology.hl7.org/CodeSystem/program"}),
            json!({"name": "version", "valueString": "4.0.1"}),
            json!({"name": "code", "valueCode": "15"}),
            json!({"name": "display", "valueString": "CLOSING THE GAP (CTG)"}),
        ],
    );
    assert_eq!(
        param(&with_disp, "result")[0]["valueBoolean"],
        true,
        "{with_disp}"
    );
    assert_eq!(
        param(&with_disp, "display")[0]["valueString"],
        "Closing the Gap (CTG)"
    );
    let expected_msg = "The system http://terminology.hl7.org/CodeSystem/program was found but did not contain enough information to properly validate the code \"15\" (\"CLOSING THE GAP (CTG)\") (mode = example)";
    assert_eq!(param(&with_disp, "message")[0]["valueString"], expected_msg);
    let oo_issues = param(&with_disp, "issues")[0]["resource"]["issue"]
        .as_array()
        .unwrap();
    let example_issue = oo_issues
        .iter()
        .find(|i| i["severity"] == "warning" && i["code"] == "not-found")
        .expect("example warning issue");
    assert_eq!(example_issue["details"]["text"], expected_msg);
    assert_eq!(example_issue["details"]["coding"][0]["code"], "vs-invalid");
    assert!(example_issue.get("extension").is_none());
    assert!(example_issue.get("expression").is_none());

    // vcs-r4-00152: without `display` parameter, JS formats `("undefined") (mode = example)`
    let no_disp = run_with(
        vec![program],
        "CodeSystem",
        "validate-code",
        vec![
            json!({"name": "url", "valueUri": "http://terminology.hl7.org/CodeSystem/program"}),
            json!({"name": "version", "valueString": "4.0.1"}),
            json!({"name": "code", "valueCode": "15"}),
        ],
    );
    assert_eq!(param(&no_disp, "result")[0]["valueBoolean"], true);
    assert_eq!(
        param(&no_disp, "message")[0]["valueString"],
        "The system http://terminology.hl7.org/CodeSystem/program was found but did not contain enough information to properly validate the code \"15\" (\"undefined\") (mode = example)"
    );
}

#[test]
fn missing_valueset_supplement_fails_422_before_example_or_unknown_system_check() {
    // vvs-r5-00169 / vvs-r4-00049: ValueSet references a tx-resource supplement AND a
    // tx-resource CodeSystem with content="example" (which is not indexed for validation).
    // The supplement is never used by any resolved CodeSystem -> 422 VALUESET_SUPPLEMENT_MISSING.
    let vs = json!({
        "resourceType": "ValueSet",
        "url": "urn:fuzz:vvs:r5:168",
        "status": "active",
        "extension": [
            {
                "url": "http://hl7.org/fhir/StructureDefinition/valueset-supplement",
                "valueCanonical": "urn:fuzz:supp:vvs-r5-168"
            }
        ],
        "compose": {
            "include": [
                {
                    "system": "urn:fuzz:cs:vvs-r5-168",
                    "filter": [{"property": "category", "op": "=", "value": "catA"}]
                }
            ]
        }
    });
    let example_cs = json!({
        "resourceType": "CodeSystem",
        "url": "urn:fuzz:cs:vvs-r5-168",
        "status": "active",
        "content": "example",
        "concept": [{"code": "C1", "display": "Concept 1"}]
    });
    let supp = json!({
        "resourceType": "CodeSystem",
        "url": "urn:fuzz:supp:vvs-r5-168",
        "version": "1.0",
        "status": "active",
        "content": "supplement",
        "supplements": "urn:fuzz:cs:vvs-r5-168",
        "concept": [{"code": "C1", "designation": [{"language": "fr", "value": "Un"}]}]
    });
    let err = run_err(
        vec![],
        "ValueSet",
        "validate-code",
        vec![
            json!({"name": "valueSet", "resource": vs}),
            tx(example_cs),
            tx(supp),
            json!({"name": "system", "valueUri": "urn:fuzz:cs:vvs-r5-168"}),
            json!({"name": "code", "valueCode": "NOPE"}),
        ],
    );
    assert_eq!(err.status, 422, "{err:?}");
    let oo = err.outcome();
    assert_eq!(
        oo["issue"][0]["extension"][0]["valueString"], "VALUESET_SUPPLEMENT_MISSING",
        "{oo}"
    );
    assert_eq!(
        err.message,
        "Required supplement not found: urn:fuzz:supp:vvs-r5-168"
    );
}

#[test]
fn codeable_concept_active_only_fails_when_included_then_excluded_coding_is_inactive() {
    // vcombo-r5-00042 / vcombo-r4-00037: ValueSet includes whole system and excludes A2
    // (which is retired/inactive). Under activeOnly=true, validate.js checks includes before
    // excludes and emits STATUS_CODE_WARNING_CODE error on A2, causing result=false even
    // though A1 is valid and active.
    let cs = json!({
        "resourceType": "CodeSystem",
        "url": "urn:fuzz:vc:cs",
        "version": "2.0",
        "status": "active",
        "content": "complete",
        "property": [
            {"code": "status", "uri": "http://hl7.org/fhir/concept-properties#status", "type": "code"},
            {"code": "inactive", "uri": "http://hl7.org/fhir/concept-properties#inactive", "type": "boolean"}
        ],
        "concept": [
            {"code": "A1", "display": "Alpha Aktiv"},
            {
                "code": "A2",
                "display": "Alpha Retired",
                "property": [
                    {"code": "status", "valueCode": "retired"},
                    {"code": "inactive", "valueBoolean": true}
                ]
            }
        ]
    });
    let vs = json!({
        "resourceType": "ValueSet",
        "url": "urn:fuzz:vc:vs-exc",
        "version": "1.0",
        "status": "active",
        "compose": {
            "include": [{"system": "urn:fuzz:vc:cs"}],
            "exclude": [{"system": "urn:fuzz:vc:cs", "concept": [{"code": "A2"}]}]
        }
    });
    let res = run_with(
        vec![],
        "ValueSet",
        "validate-code",
        vec![
            json!({"name": "valueSet", "resource": vs}),
            tx(cs),
            json!({
                "name": "codeableConcept",
                "valueCodeableConcept": {
                    "coding": [
                        {"system": "urn:fuzz:vc:cs", "code": "A1"},
                        {"system": "urn:fuzz:never:exists", "code": "Z9"},
                        {"system": "urn:fuzz:vc:cs", "code": "A2"}
                    ]
                }
            }),
            json!({"name": "activeOnly", "valueBoolean": true}),
        ],
    );
    assert_eq!(param(&res, "result")[0]["valueBoolean"], false, "{res}");
    assert_eq!(
        param(&res, "x-caused-by-unknown-system")[0]["valueCanonical"],
        "urn:fuzz:never:exists",
        "{res}"
    );
    assert_eq!(param(&res, "code")[0]["valueCode"], "A1");
    let iss = issues(&res);
    assert!(
        iss.iter()
            .any(|(sev, id, _)| sev == "error" && id == "STATUS_CODE_WARNING_CODE"),
        "{iss:?}"
    );
    assert!(
        iss.iter()
            .any(|(sev, id, _)| sev == "warning" && id == "INACTIVE_CONCEPT_FOUND"),
        "{iss:?}"
    );
    assert!(
        iss.iter()
            .any(|(sev, id, _)| sev == "warning" && id == "UNKNOWN_CODESYSTEM_CODING_NOT_CHECKED"),
        "{iss:?}"
    );
    let msg = param(&res, "message")[0]["valueString"].as_str().unwrap();
    assert!(
        msg.contains("The concept 'A2' is valid but is not active"),
        "{msg}"
    );
}

/// Build a tiny SNOMED CT `tx-terminology/1` edition for testing concrete SCG `normalFormTerse`
/// and `normalForm`.
fn build_minimal_snomed_edition(path: &std::path::Path, default_language: &str) {
    let db = Connection::open(path).unwrap();
    db.execute_batch(
        "PRAGMA journal_mode=OFF; PRAGMA synchronous=OFF; PRAGMA user_version=1;
         CREATE TABLE code_system(cs_id INTEGER PRIMARY KEY,uri TEXT NOT NULL,version TEXT NOT NULL,
           name,title,description,release_date,content TEXT NOT NULL,case_sensitive,hierarchy_meaning,
           default_language,compositional,served INTEGER NOT NULL,concept_count INTEGER NOT NULL,
           active_count INTEGER NOT NULL,resource);
         CREATE TABLE meta(key TEXT PRIMARY KEY,value TEXT NOT NULL) WITHOUT ROWID;
         CREATE TABLE concept(id INTEGER PRIMARY KEY,cs_id INTEGER NOT NULL,code TEXT NOT NULL,
           active INTEGER NOT NULL,display TEXT);
         CREATE UNIQUE INDEX concept_code ON concept(cs_id,code);
         CREATE TABLE item(id INTEGER PRIMARY KEY,concept_id INTEGER NOT NULL,kind INTEGER NOT NULL,
           external_id,cs_id INTEGER NOT NULL,language,use_id,text TEXT NOT NULL,active INTEGER NOT NULL,
           preferred INTEGER NOT NULL DEFAULT 0,rank INTEGER);
         CREATE INDEX item_concept ON item(concept_id);
         CREATE TABLE item_use(use_id INTEGER PRIMARY KEY,system,code TEXT NOT NULL,display,role,
           as_property,language_display_rank);
         CREATE TABLE property(id INTEGER PRIMARY KEY,cs_id INTEGER NOT NULL,code TEXT NOT NULL,fhir_code,
           also_asked_as,uri,display,concept_id,shape TEXT NOT NULL,role,fhir_type,subject_kind,
           subsumption INTEGER NOT NULL DEFAULT 0,closure_from,refinable INTEGER NOT NULL DEFAULT 0,
           wildcard INTEGER NOT NULL DEFAULT 0,inverse_of,by_target INTEGER NOT NULL DEFAULT 0,
           by_subject INTEGER NOT NULL DEFAULT 0,ordered INTEGER NOT NULL DEFAULT 0,
           lookup TEXT NOT NULL DEFAULT 'default',expansion TEXT NOT NULL DEFAULT 'asked',lookup_rank,
           expansion_rank,true_value,presentation,value_system,internal INTEGER NOT NULL DEFAULT 0,
           alias_parameter,alias_extension,alias_literals,fields,
           UNIQUE(cs_id,code));
         CREATE TABLE filter(id INTEGER PRIMARY KEY,code,code_pattern,code_any_case INTEGER NOT NULL DEFAULT 0,
           description,operators TEXT NOT NULL,reads TEXT NOT NULL,allowed_values,value_prefix,
           value_case TEXT NOT NULL DEFAULT 'any',value_as_display INTEGER NOT NULL DEFAULT 0,where_literal,
           then_link);
         CREATE TABLE property_member(parent_id,child_id,PRIMARY KEY(parent_id,child_id)) WITHOUT ROWID;
         CREATE TABLE link(subject_id,property_id,group_id,target_id,active,seq,
           PRIMARY KEY(subject_id,property_id,group_id,target_id,active)) WITHOUT ROWID;
         CREATE TABLE literal(subject_id,property_id,group_id,value NOT NULL,active,seq,
           PRIMARY KEY(subject_id,property_id,group_id,value,active)) WITHOUT ROWID;
         CREATE TABLE identifier(property_id,value TEXT NOT NULL,subject_id,resolves INTEGER NOT NULL DEFAULT 0,
           PRIMARY KEY(property_id,value,subject_id)) WITHOUT ROWID;
         CREATE TABLE record(relation_id,subject_id,seq,target_id,active,fields,
           PRIMARY KEY(relation_id,subject_id,seq)) WITHOUT ROWID;
         CREATE TABLE value_label(property_id,value,display,PRIMARY KEY(property_id,value)) WITHOUT ROWID;
         CREATE TABLE mapping(concept_id,property_id,system,version,code,display,relationship,
           PRIMARY KEY(concept_id,system,code)) WITHOUT ROWID;
         CREATE TABLE resource(type,id,url,version,json,PRIMARY KEY(type,id)) WITHOUT ROWID;
         CREATE TABLE node_extra(id INTEGER PRIMARY KEY,json TEXT NOT NULL);
         CREATE TABLE ix_set(kind,property_id,value_kind,value,card,data BLOB,
           PRIMARY KEY(kind,property_id,value,value_kind)) WITHOUT ROWID;
         CREATE TABLE ix_in(target_id,property_id,active,group_id,seq,subject_id,
           PRIMARY KEY(target_id,property_id,active,group_id,seq,subject_id)) WITHOUT ROWID;
         CREATE TABLE ix_by_subject(subject_id,property_id,value,
           PRIMARY KEY(subject_id,property_id,value)) WITHOUT ROWID;
         CREATE TABLE ix_order(name,block,data BLOB,PRIMARY KEY(name,block)) WITHOUT ROWID;
         CREATE TABLE ix_key(name,key,id,PRIMARY KEY(name,key,id)) WITHOUT ROWID;
         CREATE INDEX ix_key_id ON ix_key(name,id);
         CREATE TABLE ix_word(lang TEXT NOT NULL,word TEXT NOT NULL,stem TEXT NOT NULL,ids BLOB NOT NULL,
           PRIMARY KEY(lang,word)) WITHOUT ROWID;
         CREATE INDEX ix_word_stem ON ix_word(lang,stem);
         CREATE VIRTUAL TABLE ix_text_display USING fts5(text,tokenize='trigram',content='');
         CREATE VIRTUAL TABLE ix_text_item USING fts5(text,tokenize='trigram',content='');",
    )
    .unwrap();
    let version = if default_language == "es" {
        "http://snomed.info/sct/449081005/version/20250510"
    } else {
        "http://snomed.info/sct/900000000000207008/version/20260701"
    };
    let resource = json!({
        "resourceType": "CodeSystem",
        "id": "sct",
        "url": "http://snomed.info/sct",
        "version": version,
        "name": "SNOMED CT",
        "status": "active",
        "content": "complete",
        "compositional": true,
        "hierarchyMeaning": "is-a"
    })
    .to_string();
    db.execute(
        "INSERT INTO code_system VALUES(1,'http://snomed.info/sct',?,'SNOMED CT','SNOMED CT',NULL,'2026-07-01','complete',1,'is-a',?,1,1,6,6,?)",
        params![version, default_language, resource],
    )
    .unwrap();
    for (k, v) in [
        ("format", "tx-terminology/1"),
        ("grammar", r#""snomed""#),
        ("complete", "true"),
        ("requires", r#"["identifier-text","fhir-reading"]"#),
        (
            "order",
            r#"{"expansion":["stored"],"searchTies":["code-number"],"links":["stored","property-id","group","code"],"literals":["property","value"]}"#,
        ),
        (
            "search",
            r#"{"names":{"items":{"active":true,"designations":true}},"candidates":{"active":true},"codeMatch":"number-prefix","codeHits":"first","nameScore":"as-written","shortlist":200,"supplementsChooseLanguage":false}"#,
        ),
        ("version", r#"{"match":"prefix","partial":"/version/"}"#),
        (
            "displayContexts",
            r#"{"relations":["900000000000509007"],"preferred":"900000000000548007"}"#,
        ),
        ("implicitValueSets", r#"[{"grammar":"fhir_vs"}]"#),
        (
            "compatibility",
            r#"{"generalizesLeavesOutFocus":true,"wholeSystemIncludeActiveOnly":true,"isAListsFocusFirst":true,"lookupOmitsTextDefinitions":true,"expansionDeclaresProperties":false,"expansionNeverNests":true}"#,
        ),
        ("ix.ix_word.format", "text-match/1"),
        ("ix.ix_word.stemmers", r#"{"en":"natural:PorterStemmer"}"#),
        ("languages", r#"["en","es"]"#),
        ("provenance.builtAt", "2026-01-01T00:00:00.000Z"),
    ] {
        db.execute("INSERT INTO meta VALUES(?,?)", params![k, v])
            .unwrap();
    }
    db.execute(
        "INSERT INTO item_use(use_id,system,code,display,role) VALUES(1,'http://snomed.info/sct','900000000000003001','Fully specified name','fsn')",
        [],
    )
    .unwrap();
    db.execute(
        "INSERT INTO item_use(use_id,system,code,display,role) VALUES(2,'http://snomed.info/sct','900000000000013009','Synonym','synonym')",
        [],
    )
    .unwrap();
    // Concepts:
    // 1: 763158003 Medicinal product (primitive)
    // 2: 1142139005 Count of base of active ingredient (concrete attribute)
    // 3: 900000000000074008 Primitive
    // 4: 900000000000509007 US English language refset
    // 5: 900000000000548007 Preferred
    // 6: 784430004 Tuberculin
    for (id, code, display) in [
        (1, "763158003", "Medicinal product"),
        (2, "1142139005", "Count of base of active ingredient"),
        (3, "900000000000074008", "Primitive"),
        (4, "900000000000509007", "US English"),
        (5, "900000000000548007", "Preferred"),
        (
            6,
            "784430004",
            "Tuberculin purified protein derivative 10 unit/mL solution for injection",
        ),
    ] {
        db.execute(
            "INSERT INTO concept VALUES(?,1,?,1,?)",
            params![id, code, display],
        )
        .unwrap();
    }
    // Properties:
    // 1: 116680003 (parent hierarchy)
    // 2: definitionStatusId
    // 3: 1142139005 (concrete decimal/integer attribute, refinable=1)
    // 4: 900000000000509007 (US English language acceptability relation)
    db.execute(
        "INSERT INTO property(id,cs_id,code,fhir_code,uri,display,shape,subject_kind,subsumption,refinable,by_target) VALUES(1,1,'116680003','parent','http://snomed.info/sct/116680003','Is a','link','concept',1,1,1)",
        [],
    )
    .unwrap();
    db.execute(
        "INSERT INTO property(id,cs_id,code,fhir_code,display,shape,subject_kind) VALUES(2,1,'definitionStatusId','definitionStatusId','definitionStatusId','link','concept')",
        [],
    )
    .unwrap();
    db.execute(
        "INSERT INTO property(id,cs_id,code,fhir_code,display,concept_id,shape,fhir_type,subject_kind,refinable) VALUES(3,1,'1142139005','1142139005','Count of base of active ingredient',2,'literal','decimal','concept',1)",
        [],
    )
    .unwrap();
    db.execute(
        "INSERT INTO property(id,cs_id,code,display,concept_id,shape,role,subject_kind) VALUES(4,1,'900000000000509007','US English',4,'record','language','item')",
        [],
    )
    .unwrap();
    // Mark 763158003 as primitive
    db.execute("INSERT INTO link VALUES(1,2,0,3,1,0)", [])
        .unwrap();
    // Designations (item ids > max concept id)
    db.execute(
        "INSERT INTO item VALUES(101,1,0,101,1,'en',2,'Medicinal product',1,1,0)",
        [],
    )
    .unwrap();
    db.execute(
        "INSERT INTO item VALUES(102,2,0,102,1,'en',2,'Count of base of active ingredient',1,1,0)",
        [],
    )
    .unwrap();
    db.execute(
        "INSERT INTO item VALUES(103,6,0,103,1,'en',2,'Tuberculin purified protein derivative 10 unit/mL solution for injection',1,1,0)",
        [],
    )
    .unwrap();
    db.execute(
        "INSERT INTO item VALUES(104,6,0,104,1,'es',2,'derivado proteico purificado de tuberculina 10 unidades/ml, solución inyectable',1,1,1)",
        [],
    )
    .unwrap();
    db.execute("INSERT INTO record VALUES(4,103,0,5,1,NULL)", [])
        .unwrap();
}

#[test]
fn snomed_concrete_scg_lookup_returns_normal_form_terse_and_full() {
    // pdeep-r5-00412: $lookup with concrete attribute `#1` and `property=normalFormTerse`
    let dir = tempdir().unwrap();
    let db_path = dir.path().join("sct-concrete.db");
    build_minimal_snomed_edition(&db_path, "en");
    let catalog = Arc::new(Catalog::load(vec![db_path], vec![]).unwrap());

    let p_terse = json!({
        "resourceType": "Parameters",
        "parameter": [
            {"name": "system", "valueUri": "http://snomed.info/sct"},
            {"name": "code", "valueCode": "763158003 : 1142139005 = #1"},
            {"name": "property", "valueCode": "normalFormTerse"}
        ]
    });
    let res = execute(
        &catalog.view(vec![], &p_terse),
        "CodeSystem",
        "lookup",
        &p_terse,
    )
    .unwrap();
    let props = param(&res, "property");
    assert_eq!(props.len(), 1, "{res}");
    assert_eq!(props[0]["part"][0]["valueCode"], "normalFormTerse");
    assert_eq!(
        props[0]["part"][1]["valueString"],
        "763158003:{1142139005=#1}"
    );

    // Also verify `normalForm` (with terms)
    let p_full = json!({
        "resourceType": "Parameters",
        "parameter": [
            {"name": "system", "valueUri": "http://snomed.info/sct"},
            {"name": "code", "valueCode": "763158003 : 1142139005 = #1"},
            {"name": "property", "valueCode": "normalForm"}
        ]
    });
    let res_full = execute(
        &catalog.view(vec![], &p_full),
        "CodeSystem",
        "lookup",
        &p_full,
    )
    .unwrap();
    let props_full = param(&res_full, "property");
    assert_eq!(props_full.len(), 1, "{res_full}");
    assert_eq!(props_full[0]["part"][0]["valueCode"], "normalForm");
    assert_eq!(
        props_full[0]["part"][1]["valueString"],
        "763158003|Medicinal product|:{1142139005|Count of base of active ingredient|=#1}"
    );

    // Concrete refinement property with property=* emits valueInteger (not valueDecimal) and
    // omits synthetic `description: "#1"`, matching sqlite-v2/snomed.js and stored concrete values.
    let p_all = json!({
        "resourceType": "Parameters",
        "parameter": [
            {"name": "system", "valueUri": "http://snomed.info/sct"},
            {"name": "code", "valueCode": "763158003 : 1142139005 = #1"},
            {"name": "property", "valueCode": "*"}
        ]
    });
    let res_all = execute(
        &catalog.view(vec![], &p_all),
        "CodeSystem",
        "lookup",
        &p_all,
    )
    .unwrap();
    let ref_prop = param(&res_all, "property")
        .into_iter()
        .find(|p| p["part"][0]["valueCode"] == "1142139005")
        .expect("concrete refinement property");
    assert_eq!(
        ref_prop["part"],
        json!([
            {"name": "code", "valueCode": "1142139005"},
            {"name": "value", "valueInteger": 1},
            {"name": "code-display", "valueString": "Count of base of active ingredient"}
        ]),
        "{res_all}"
    );
}
