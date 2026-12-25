//! Offline deterministic regression tests for Task 263 Track 3 (Batch 2 QAS 3-Way Sweep).
//!
//! Covers the genuine Rust validation bug discovered by sweeping 21 new real-world HL7 IGs
//! (`build.fhir.org/ig/qas.json`, R4 + R5, 1,531 resources / 2,842 live TX calls per server
//! plus 6 multilingual `de`/`fr`/`sv` stress passes) against Classic JS `origin/main`
//! (`280b0906`) and PR `#489` `sqlite-v2` JS:
//!
//! - **Surfaced in**: `#1 smart.who.int.anc` (`Immunization-flu-immunization-example.json`,
//!   `POST /r4/CodeSystem/$validate-code` on a multi-coding `CodeableConcept` where `coding[0]`
//!   is valid in `http://smart.who.int/anc/CodeSystem/anc-custom-codes` and `coding[3]` is
//!   `http://snomed.info/sct` `#1.181E+12`).
//! - **Bug**: In `src/engine/validate/inspect.rs`, `node.is_none_or(|n| all_snomed(n) || whole(n))`
//!   did not exclude `other_system` secondary codings on `CodeSystem/$validate-code`. Because
//!   `tx/workers/validate.js` wraps only the primary named CodeSystem in `makeVsForCS`, secondary
//!   codings fall into `checkCodeableConcept`'s secondary lookup (`validate.js:1305-1335`), which
//!   suppresses `ctxt.message` (`provider_reason`) and unconditionally emits
//!   `Unknown_Code_in_Version`. Rust spuriously emitted an extra `information/code-invalid` issue
//!   (`"Not a valid expression: Found content (\".\") after end of expression at character 2"`).

use fhirsmith_next::{Catalog, engine::execute_release, release::Release};
use rusqlite::{Connection, params};
use serde_json::{Value, json};
use std::path::Path;
use std::sync::Arc;
use tempfile::tempdir;

const SCT: &str = "http://snomed.info/sct";
const SCT_VERSION: &str = "http://snomed.info/sct/900000000000207008/version/20250201";

fn build_minimal_snomed_edition(path: &Path) {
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

    let resource = json!({
        "resourceType": "CodeSystem",
        "id": "sct",
        "url": SCT,
        "version": SCT_VERSION,
        "name": "SNOMED_CT",
        "title": "SNOMED CT",
        "status": "active",
        "content": "complete",
        "compositional": true,
        "hierarchyMeaning": "is-a"
    })
    .to_string();

    db.execute(
        "INSERT INTO code_system VALUES(1,?,?,'SNOMED_CT','SNOMED CT',NULL,'2025-02-01','complete',1,'is-a','en',1,1,1,1,?)",
        params![SCT, SCT_VERSION, resource],
    )
    .unwrap();

    for (k, v) in [
        ("format", "tx-terminology/1"),
        ("complete", "true"),
        ("requires", r#"["identifier-text","fhir-reading"]"#),
        ("grammar", r#""snomed""#),
        ("languages", r#"["en"]"#),
        ("version", r#"{"match":"prefix","partial":"/version/"}"#),
        (
            "order",
            r#"{"expansion":["stored"],"searchTies":["code-number"],"links":["stored","property-id","group","code"],"literals":["property","value"]}"#,
        ),
    ] {
        db.execute("INSERT INTO meta VALUES(?,?)", params![k, v])
            .unwrap();
    }

    db.execute(
        "INSERT INTO concept VALUES(1,1,'138875005',1,'SNOMED CT Concept')",
        [],
    )
    .unwrap();
}

fn eval_r4(cat: &Arc<Catalog>, kind: &str, op: &str, params: Vec<Value>) -> Value {
    let body = json!({"resourceType": "Parameters", "parameter": params});
    let view = cat.view(vec![], &body);
    execute_release(Release::R4, &view, kind, op, &body)
        .unwrap_or_else(|e| panic!("R4 {kind}/${op} failed ({}): {}", e.status, e.outcome()))
}

fn issues_of(out: &Value) -> Vec<&Value> {
    out["parameter"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|p| p["name"] == "issues")
        .and_then(|p| p["resource"]["issue"].as_array())
        .map(|arr| arr.iter().collect())
        .unwrap_or_default()
}

fn msg_id(issue: &Value) -> Option<&str> {
    issue["extension"]
        .as_array()?
        .iter()
        .find(|e| {
            e["url"]
                .as_str()
                .is_some_and(|u| u.ends_with("operationoutcome-message-id"))
        })
        .and_then(|e| e["valueString"].as_str())
}

#[test]
fn cs_validate_code_other_system_suppresses_snomed_provider_reason() {
    let dir = tempdir().unwrap();
    let sct_path = dir.path().join("sct-min.db");
    build_minimal_snomed_edition(&sct_path);

    let anc_cs = json!({
        "resourceType": "CodeSystem",
        "url": "http://smart.who.int/anc/CodeSystem/anc-custom-codes",
        "version": "0.3.0",
        "status": "draft",
        "content": "complete",
        "concept": [
            {"code": "ANC.B10.DE195", "display": "Flu immunization provided"}
        ]
    });

    let cat = Arc::new(Catalog::load(vec![sct_path], vec![anc_cs]).unwrap());

    // Exact WHO SMART ANC scenario: coding[0] resolves primary CodeSystem (anc-custom-codes),
    // coding[1] is a secondary coding in http://snomed.info/sct with malformed code "1.181E+12".
    // Secondary (`other_system`) codings must emit ONLY Unknown_Code_in_Version (error) and NOT
    // an extra informational "Not a valid expression: ..." issue (matching validate.js:1305-1335).
    let out = eval_r4(
        &cat,
        "CodeSystem",
        "validate-code",
        vec![json!({
            "name": "codeableConcept",
            "valueCodeableConcept": {
                "coding": [
                    {
                        "system": "http://smart.who.int/anc/CodeSystem/anc-custom-codes",
                        "code": "ANC.B10.DE195",
                        "display": "Flu immunization provided"
                    },
                    {
                        "system": SCT,
                        "code": "1.181E+12",
                        "display": "Vaccine product containing only influenza virus antigen"
                    }
                ]
            }
        })],
    );

    let result = out["parameter"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["name"] == "result")
        .and_then(|p| p["valueBoolean"].as_bool());
    assert_eq!(result, Some(false));

    let issues = issues_of(&out);
    assert!(
        issues.iter().any(|i| {
            i["severity"] == "error"
                && i["code"] == "code-invalid"
                && msg_id(i) == Some("Unknown_Code_in_Version")
        }),
        "expected Unknown_Code_in_Version error, got: {issues:?}"
    );
    assert!(
        !issues.iter().any(|i| {
            i["details"]["text"]
                .as_str()
                .is_some_and(|t| t.contains("Not a valid expression"))
        }),
        "secondary other_system coding must not emit informational 'Not a valid expression', got: {issues:?}"
    );

    // Guardrail: direct CodeSystem/$validate-code on SNOMED CT itself (!other_system)
    // STILL emits the informational 'Not a valid expression: ...' provider_reason issue.
    let direct = eval_r4(
        &cat,
        "CodeSystem",
        "validate-code",
        vec![
            json!({"name": "url", "valueUri": SCT}),
            json!({"name": "code", "valueCode": "1.181E+12"}),
        ],
    );
    let direct_issues = issues_of(&direct);
    assert!(
        direct_issues.iter().any(|i| {
            i["severity"] == "information"
                && i["code"] == "code-invalid"
                && i["details"]["text"]
                    .as_str()
                    .is_some_and(|t| t.starts_with("Not a valid expression:"))
        }),
        "direct CodeSystem/$validate-code on primary SNOMED CT must retain provider_reason, got: {direct_issues:?}"
    );
}

#[test]
fn cs_validate_code_other_system_versionless_uses_unknown_code_in_version() {
    let primary_cs = json!({
        "resourceType": "CodeSystem",
        "url": "http://example.org/cs/primary",
        "version": "1.0.0",
        "status": "active",
        "content": "complete",
        "concept": [{"code": "P1", "display": "Primary 1"}]
    });
    let secondary_versionless = json!({
        "resourceType": "CodeSystem",
        "url": "http://example.org/cs/secondary-no-ver",
        "status": "active",
        "content": "complete",
        "concept": [{"code": "S1", "display": "Secondary 1"}]
    });

    let cat = Arc::new(Catalog::load(vec![], vec![primary_cs, secondary_versionless]).unwrap());

    let out = eval_r4(
        &cat,
        "CodeSystem",
        "validate-code",
        vec![json!({
            "name": "codeableConcept",
            "valueCodeableConcept": {
                "coding": [
                    {"system": "http://example.org/cs/primary", "code": "P1", "display": "Primary 1"},
                    {"system": "http://example.org/cs/secondary-no-ver", "code": "NO_SUCH_CODE"}
                ]
            }
        })],
    );

    let issues = issues_of(&out);
    assert!(
        issues.iter().any(|i| {
            i["severity"] == "error"
                && i["code"] == "code-invalid"
                && msg_id(i) == Some("Unknown_Code_in_Version")
        }),
        "secondary other_system coding on versionless CodeSystem must emit Unknown_Code_in_Version (validate.js:1327), got: {issues:?}"
    );
}
