//! Offline deterministic regression tests for Task 268 Stage 2 Track 2 (51-IG QAS Sweep +
//! 9-Language Multilingual Stress Passes).
//!
//! Covers the 3 genuine Rust parity bugs surfaced across 51 brand-new HL7 IGs (60 IG-language
//! runs, 2,001 validated resources, 8,060 TX HTTP calls/server) against Classic JS `1fd53e86`
//! and PR `#489` `sqlite-v2` JS (`2d7451db`):
//!
//! 1. **Bug Q1 (`src/engine/validate/display.rs`)**: Procedural `'en'`-base providers
//!    (`urn:ietf:bcp:47`, `urn:ietf:bcp:13`, `http://unitsofmeasure.org`) omitted the
//!    `NO_VALID_DISPLAY_FOUND_NONE_FOR_LANG_OK` informational issue when validating an English
//!    base display under a non-English `displayLanguage` with no localized designation (surfaced
//!    in `hl7.fhir.cz.order`, 6 OO diffs / 4 TX diffs on `urn:ietf:bcp:47#cs`, `displayLanguage=cs`).
//! 2. **Bug Q2 (`src/edition/facts/mod.rs`)**: SNOMED CT designation ordering sorted within rank
//!    by SQLite insertion `item.id` rather than ascending numeric description SCTID
//!    (`item.external_id`, matching Classic `cs-snomed.js` and PR `#489` `6b858b40`), causing
//!    31 OO diffs and 45 TX diffs across 8 IGs (`pacio-pfe`, `uv.pocd`, `eu.eps`,
//!    `eu.discharge-report`, `csiro.fhir.au.smartforms`, `be.vaccination`, `cl.clips`,
//!    `pt.obs-neonat`).
//! 3. **Bug Q3 (`src/engine/validate/request.rs`)**: `ValueSet/$validate-code` message
//!    localization ignored `ValueSet.language` fallback when no HTTP `Accept-Language` or
//!    `Content-Language` header was supplied (matching `tx/workers/validate.js:315-316`; surfaced
//!    in `hl7.fhir.cl.clips -es` on `VSTiposDocClinico|1.9.4`, 1 OO diff / 1 TX diff).

use fhirsmith_next::{Catalog, engine::execute_release, release::Release};
use rusqlite::{Connection, params};
use serde_json::{Value, json};
use std::path::Path;
use std::sync::Arc;
use tempfile::tempdir;

const SCT: &str = "http://snomed.info/sct";
const SCT_VERSION: &str = "http://snomed.info/sct/900000000000207008/version/20260701";

fn eval_r4(cat: &Arc<Catalog>, kind: &str, op: &str, params: Vec<Value>) -> Value {
    let body = json!({"resourceType": "Parameters", "parameter": params});
    let view = cat.view(vec![], &body);
    execute_release(Release::R4, &view, kind, op, &body)
        .unwrap_or_else(|e| panic!("R4 {kind}/${op} failed ({}): {}", e.status, e.outcome()))
}

fn param_str<'a>(out: &'a Value, name: &str) -> Option<&'a str> {
    out["parameter"]
        .as_array()?
        .iter()
        .find(|p| p["name"] == name)
        .and_then(|p| {
            p["valueString"]
                .as_str()
                .or_else(|| p["valueCode"].as_str())
        })
}

fn param_bool(out: &Value, name: &str) -> Option<bool> {
    out["parameter"]
        .as_array()?
        .iter()
        .find(|p| p["name"] == name)
        .and_then(|p| p["valueBoolean"].as_bool())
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

fn build_sct_edition_with_inverted_sctids(path: &Path) {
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
        "title": "SNOMED CT International Edition",
        "status": "active",
        "content": "complete",
        "compositional": true,
        "hierarchyMeaning": "is-a"
    })
    .to_string();

    db.execute(
        "INSERT INTO code_system VALUES(1,?,?,'SNOMED_CT','SNOMED CT International Edition',NULL,'2026-07-01','complete',1,'is-a','en',1,1,1,1,?)",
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

    // Standard SNOMED CT description uses: Synonym, FSN, Definition
    db.execute(
        "INSERT INTO item_use VALUES(1,?,'900000000000013009','Synonym','synonym',NULL,NULL)",
        params![SCT],
    )
    .unwrap();
    db.execute(
        "INSERT INTO item_use VALUES(2,?,'900000000000003001','Fully specified name','fsn',NULL,NULL)",
        params![SCT],
    )
    .unwrap();
    db.execute(
        "INSERT INTO item_use VALUES(3,?,'900000000000550004','Definition',NULL,NULL,NULL)",
        params![SCT],
    )
    .unwrap();

    db.execute(
        "INSERT INTO concept VALUES(1,1,'31031000119102',1,'Physical deconditioning')",
        [],
    )
    .unwrap();

    // Insert items (item.id > max concept.id = 1) in RF2 file order (sct2_Description rows first,
    // sct2_TextDefinition row last), with realistic >32-bit SCTIDs inverted inside rank=2 so
    // sorting by external_id differs from sorting by storage item.id:
    //   id=10 rank=0 Synonym     external_id=451234567890010 "Physical deconditioning"
    //   id=11 rank=2 FSN         external_id=451234567890920 "Physical deconditioning (finding)"
    //   id=12 rank=2 Synonym     external_id=451234567890515 "Deconditioning"
    //   id=13 rank=2 Definition  external_id=451234567890005 "Reversible changes from inactivity."
    for (id, ext_id, use_id, text, preferred, rank) in [
        (10, "451234567890010", 1, "Physical deconditioning", 1, 0),
        (
            11,
            "451234567890920",
            2,
            "Physical deconditioning (finding)",
            0,
            2,
        ),
        (12, "451234567890515", 1, "Deconditioning", 0, 2),
        (
            13,
            "451234567890005",
            3,
            "Reversible changes from inactivity.",
            0,
            2,
        ),
    ] {
        db.execute(
            "INSERT INTO item VALUES(?,1,0,?,1,'en',?,?,1,?,?)",
            params![id, ext_id, use_id, text, preferred, rank],
        )
        .unwrap();
    }
}

#[test]
fn bcp47_non_english_display_emits_none_for_lang_ok() {
    let dir = tempdir().unwrap();
    let reg_path = dir.path().join("language-subtag-registry.txt");
    std::fs::write(
        &reg_path,
        "File-Date: 2025-01-01\n%%\nType: language\nSubtag: en\nDescription: English\n%%\nType: language\nSubtag: cs\nDescription: Czech\n%%\n",
    )
    .unwrap();
    let cat = Arc::new(
        Catalog::load(vec![], vec![])
            .unwrap()
            .with_registry_files(Some(&reg_path), None, None)
            .unwrap(),
    );

    // Exact hl7.fhir.cz.order scenario: urn:ietf:bcp:47#cs ("Czech") with displayLanguage=cs.
    // cs-lang.js has no Czech translation and tags its base display as 'en', so validate.js
    // emits result=true + information/invalid NO_VALID_DISPLAY_FOUND_NONE_FOR_LANG_OK.
    let out = eval_r4(
        &cat,
        "CodeSystem",
        "validate-code",
        vec![
            json!({
                "name": "coding",
                "valueCoding": {
                    "system": "urn:ietf:bcp:47",
                    "code": "cs",
                    "display": "Czech"
                }
            }),
            json!({"name": "displayLanguage", "valueString": "cs"}),
        ],
    );

    assert_eq!(param_bool(&out, "result"), Some(true));
    let issues = issues_of(&out);
    assert_eq!(issues.len(), 1, "expected 1 informational issue: {out}");
    assert_eq!(issues[0]["severity"], "information");
    assert_eq!(issues[0]["code"], "invalid");
    assert_eq!(
        msg_id(issues[0]),
        Some("NO_VALID_DISPLAY_FOUND_NONE_FOR_LANG_OK")
    );
    assert_eq!(
        param_str(&out, "message"),
        Some(
            "There are no valid display names found for the code urn:ietf:bcp:47#cs for language(s) 'cs'. The display is 'Czech' which is a valid display for the default language"
        )
    );

    // When a requested language IS English, no fallback note is emitted.
    let en_out = eval_r4(
        &cat,
        "CodeSystem",
        "validate-code",
        vec![
            json!({
                "name": "coding",
                "valueCoding": {
                    "system": "urn:ietf:bcp:47",
                    "code": "cs",
                    "display": "Czech"
                }
            }),
            json!({"name": "displayLanguage", "valueString": "en"}),
        ],
    );
    assert_eq!(param_bool(&en_out, "result"), Some(true));
    assert!(
        issues_of(&en_out).is_empty(),
        "unexpected issues for en: {en_out}"
    );

    // Same 'en'-base provider fallback applies to MIME (urn:ietf:bcp:13) under non-English lang.
    let mime_out = eval_r4(
        &cat,
        "CodeSystem",
        "validate-code",
        vec![
            json!({
                "name": "coding",
                "valueCoding": {
                    "system": "urn:ietf:bcp:13",
                    "code": "application/pdf",
                    "display": "application/pdf"
                }
            }),
            json!({"name": "displayLanguage", "valueString": "cs"}),
        ],
    );
    assert_eq!(param_bool(&mime_out, "result"), Some(true));
    let mime_issues = issues_of(&mime_out);
    assert_eq!(
        mime_issues.len(),
        1,
        "expected MIME fallback note: {mime_out}"
    );
    assert_eq!(
        msg_id(mime_issues[0]),
        Some("NO_VALID_DISPLAY_FOUND_NONE_FOR_LANG_OK")
    );
}

#[test]
fn snomed_lookup_and_validate_order_same_rank_designations_by_external_sctid() {
    let dir = tempdir().unwrap();
    let sct_path = dir.path().join("sct-sctid-order.db");
    build_sct_edition_with_inverted_sctids(&sct_path);

    let cat = Arc::new(Catalog::load(vec![sct_path], vec![]).unwrap());

    // 1. $lookup: rank=0 preferred synonym first, then rank=2 sorted by ascending numeric
    // external_id (Definition 300000005 -> Synonym 500000015 -> FSN 900000020), NOT storage id.
    let lookup = eval_r4(
        &cat,
        "CodeSystem",
        "lookup",
        vec![
            json!({"name": "system", "valueUri": SCT}),
            json!({"name": "code", "valueCode": "31031000119102"}),
            json!({"name": "property", "valueCode": "designation"}),
        ],
    );
    let desig_values: Vec<&str> = lookup["parameter"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|p| p["name"] == "designation")
        .filter_map(|p| {
            p["part"]
                .as_array()?
                .iter()
                .find(|q| q["name"] == "value")
                .and_then(|q| q["valueString"].as_str())
        })
        .collect();
    assert_eq!(
        desig_values,
        vec![
            "Physical deconditioning",
            "Reversible changes from inactivity.",
            "Deconditioning",
            "Physical deconditioning (finding)",
        ],
        "expected $lookup designations ordered by (rank, external_id): {lookup}"
    );

    // 2. $validate-code Wrong Display Name choices: rank=0 preferred synonym first, then
    // rank=2 FSN/synonyms ordered by ascending numeric external_id ('Deconditioning' 500000015
    // before 'Physical deconditioning (finding)' 900000020).
    let val = eval_r4(
        &cat,
        "CodeSystem",
        "validate-code",
        vec![
            json!({
                "name": "coding",
                "valueCoding": {
                    "system": SCT,
                    "code": "31031000119102",
                    "display": "Wrong display text"
                }
            }),
            json!({"name": "displayLanguage", "valueString": "en"}),
        ],
    );
    assert_eq!(param_bool(&val, "result"), Some(false));
    let msg = param_str(&val, "message").unwrap_or("");
    let pos_pref = msg.find("'Physical deconditioning' (en)").unwrap();
    let pos_syn = msg.find("'Deconditioning' (en)").unwrap();
    let pos_fsn = msg
        .find("'Physical deconditioning (finding)' (en)")
        .unwrap();
    assert!(
        pos_pref < pos_syn && pos_syn < pos_fsn,
        "expected Wrong Display Name choices in (rank, external_id) order, got: {msg}"
    );
}

#[test]
fn valueset_validate_code_localises_messages_using_valueset_language_fallback() {
    let cs = json!({
        "resourceType": "CodeSystem",
        "url": "http://example.org/fhir/CodeSystem/doc-types",
        "version": "1.0.0",
        "status": "active",
        "content": "complete",
        "language": "en",
        "concept": [
            {
                "code": "60591-5",
                "display": "Patient summary Document",
                "designation": [
                    {"language": "es-MX", "value": "Resumen del paciente"},
                    {"language": "de-DE", "value": "Patientenkurzakte"}
                ]
            }
        ]
    });
    let vs = json!({
        "resourceType": "ValueSet",
        "url": "http://example.org/fhir/ValueSet/VSTiposDocClinico",
        "version": "1.9.4",
        "status": "active",
        "language": "es",
        "compose": {
            "include": [{"system": "http://example.org/fhir/CodeSystem/doc-types"}]
        }
    });
    let cat = Arc::new(Catalog::load(vec![], vec![cs, vs]).unwrap());

    // 1. No HTTP Accept-Language header: falls back to ValueSet.language = "es"
    //    (matching tx/workers/validate.js:315-316).
    let out_es = eval_r4(
        &cat,
        "ValueSet",
        "validate-code",
        vec![
            json!({"name": "url", "valueUri": "http://example.org/fhir/ValueSet/VSTiposDocClinico"}),
            json!({
                "name": "coding",
                "valueCoding": {
                    "system": "http://example.org/fhir/CodeSystem/doc-types",
                    "code": "60591-5",
                    "display": "Wrong English Display"
                }
            }),
            json!({"name": "displayLanguage", "valueString": "es"}),
            json!({"name": "lenient-display-validation", "valueBoolean": true}),
        ],
    );
    assert_eq!(param_bool(&out_es, "result"), Some(true));
    let msg_es = param_str(&out_es, "message").unwrap_or("");
    assert!(
        msg_es.starts_with("El nombre de display para "),
        "expected Spanish localization from ValueSet.language fallback, got: {msg_es}"
    );

    // 2. Explicit HTTP Accept-Language header overrides ValueSet.language.
    let out_de = eval_r4(
        &cat,
        "ValueSet",
        "validate-code",
        vec![
            json!({"name": "__Accept-Language", "valueString": "de"}),
            json!({"name": "url", "valueUri": "http://example.org/fhir/ValueSet/VSTiposDocClinico"}),
            json!({
                "name": "coding",
                "valueCoding": {
                    "system": "http://example.org/fhir/CodeSystem/doc-types",
                    "code": "60591-5",
                    "display": "Wrong English Display"
                }
            }),
            json!({"name": "displayLanguage", "valueString": "de"}),
            json!({"name": "lenient-display-validation", "valueBoolean": true}),
        ],
    );
    assert_eq!(param_bool(&out_de, "result"), Some(true));
    let msg_de = param_str(&out_de, "message").unwrap_or("");
    assert!(
        msg_de.starts_with("Der Displayname für "),
        "expected explicit Accept-Language: de to win over ValueSet.language=es, got: {msg_de}"
    );
}
