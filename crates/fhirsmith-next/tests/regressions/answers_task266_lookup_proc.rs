//! Offline deterministic regression tests for Task 266 Track 2A
//! (Deep 3-way `$lookup`, `$subsumes`, and procedural code systems adversarial fuzz).
//!
//! Covers all 8 genuine Rust parity fixes verified against Classic JS `origin/main` (`280b0906`)
//! and PR `#489` `sqlite-v2` JS (`2d7451db`):
//!
//! 1. `$lookup` PR `#492` `91019b30` (`src/engine/lookup.rs`): omit empty `description` part on
//!    derived `child` / hierarchy `parent` when the relative concept has no `display`.
//! 2. `$lookup` with `coding` parameter on unknown system/version (`src/engine/lookup.rs`):
//!    return `422 not-found` `"CodeSystem not found: ..."` matching `tx/workers/lookup.js:111-138`
//!    instead of `UNKNOWN_CODESYSTEM_EXP`.
//! 3. `$lookup` `<prop>.details` (`src/engine/lookup.rs`): restrict `.details` expansion to native
//!    editions (ICD-11 `source.details`), never expanding Coding properties on CodeSystem resources
//!    (`tx/cs/cs-cs.js` / `tx/sqlite-v2/properties.js:50`).
//! 4. `$subsumes` on built-in procedural systems when package carries a `not-present` stub
//!    (`src/engine/subsumes.rs`): never reject `urn:ietf:bcp:47` (or other built-in procedural
//!    systems) via `SubsumesNeedsComplete` (fixes R3 BCP-47 `$subsumes` 422 -> 200).
//! 5. `$subsumes` on invalid ICD-11 post-coordinated expressions (`src/engine/subsumes.rs`):
//!    propagate typed `400 code-invalid` `ICD11_PC_*` errors in `codeA`-then-`codeB` order instead
//!    of falling through to `404 Unknown_Code_in_Version`.
//! 6. `$subsumes` with `check-system-version` (`src/engine/subsumes.rs`): apply
//!    `without_version_checks()` matching `tx/workers/subsumes.js:123,131` (`checkVer = false`).
//! 7. Whole-system BCP-47 `$expand` without THO `Languages` ValueSet (`src/procedural.rs`):
//!    return `422 not-found` (`unknown`, `VS_EXP_IMPORT_UNK`) matching `tx/cs/cs-lang.js:690`
//!    on R3.
//! 8. Filtered BCP-47 `$expand` with text `filter=...` (`src/engine/expand/mod.rs`):
//!    return `422 not-supported` (`TEXT_SEARCH_NOT_SUPPORTED`) matching `tx/cs/cs-api.js:1015`.

use fhirsmith_next::{
    Catalog,
    engine::{execute, execute_release},
    release::Release,
};
use rusqlite::Connection;
use serde_json::{Value, json};
use std::path::Path;
use std::sync::Arc;
use tempfile::tempdir;

fn params(items: Vec<Value>) -> Value {
    json!({"resourceType": "Parameters", "parameter": items})
}

fn props_by_code<'a>(out: &'a Value, code: &str) -> Vec<&'a Value> {
    out["parameter"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|p| {
            p["name"] == "property"
                && p["part"].as_array().is_some_and(|parts| {
                    parts
                        .iter()
                        .any(|x| x["name"] == "code" && x["valueCode"] == code)
                })
        })
        .collect()
}

/// Fix R1 (PR #492 `91019b30` / ISS-11): `$lookup` omits empty `description` when a CodeSystem
/// resource's parent or child concept has no `display`.
#[test]
fn lookup_omits_empty_description_on_displayless_parent_and_child() {
    let catalog = Arc::new(Catalog::load(vec![], vec![]).unwrap());
    let cs = json!({
        "resourceType": "CodeSystem",
        "url": "http://example.org/t266/cs-displayless",
        "version": "1.0",
        "status": "active",
        "content": "complete",
        "hierarchyMeaning": "is-a",
        "concept": [{
            "code": "P_NODISP",
            "concept": [{
                "code": "MID_DISP",
                "display": "Middle Has Display",
                "concept": [{"code": "C_NODISP"}]
            }]
        }]
    });

    // Looking up MID_DISP: both its parent (P_NODISP) and child (C_NODISP) have no display,
    // so neither property carries a `description` part.
    let p_mid = params(vec![
        json!({"name": "system", "valueUri": "http://example.org/t266/cs-displayless"}),
        json!({"name": "code", "valueCode": "MID_DISP"}),
        json!({"name": "tx-resource", "resource": cs.clone()}),
    ]);
    let out_mid = execute(
        &catalog.view(vec![], &p_mid),
        "CodeSystem",
        "lookup",
        &p_mid,
    )
    .unwrap();
    let parents = props_by_code(&out_mid, "parent");
    assert_eq!(parents.len(), 1, "{out_mid}");
    assert_eq!(
        parents[0]["part"],
        json!([
            {"name": "code", "valueCode": "parent"},
            {"name": "value", "valueCode": "P_NODISP"}
        ])
    );
    let children = props_by_code(&out_mid, "child");
    assert_eq!(children.len(), 1, "{out_mid}");
    assert_eq!(
        children[0]["part"],
        json!([
            {"name": "code", "valueCode": "child"},
            {"name": "value", "valueCode": "C_NODISP"}
        ])
    );

    // Looking up P_NODISP: its child MID_DISP DOES have a display, so `description` IS emitted.
    let p_top = params(vec![
        json!({"name": "system", "valueUri": "http://example.org/t266/cs-displayless"}),
        json!({"name": "code", "valueCode": "P_NODISP"}),
        json!({"name": "tx-resource", "resource": cs}),
    ]);
    let out_top = execute(
        &catalog.view(vec![], &p_top),
        "CodeSystem",
        "lookup",
        &p_top,
    )
    .unwrap();
    let top_children = props_by_code(&out_top, "child");
    assert_eq!(top_children.len(), 1, "{out_top}");
    assert_eq!(
        top_children[0]["part"],
        json!([
            {"name": "code", "valueCode": "child"},
            {"name": "value", "valueCode": "MID_DISP"},
            {"name": "description", "valueString": "Middle Has Display"}
        ])
    );
}

/// Fix R2: `$lookup` with `coding` on an unknown system (or unknown version) returns
/// `422 not-found` `"CodeSystem not found: ..."` matching `tx/workers/lookup.js:111-138`.
#[test]
fn lookup_coding_unknown_system_matches_system_code_error() {
    let catalog = Arc::new(Catalog::load(vec![], vec![]).unwrap());
    let p = params(vec![json!({
        "name": "coding",
        "valueCoding": {
            "system": "http://example.org/no-such-cs",
            "code": "x"
        }
    })]);
    let err = execute(&catalog.view(vec![], &p), "CodeSystem", "lookup", &p).unwrap_err();
    assert_eq!(err.status, 422);
    assert_eq!(err.code, "not-found");
    assert_eq!(
        err.message,
        "CodeSystem not found: http://example.org/no-such-cs"
    );
    let oo = err.outcome();
    assert!(
        oo["issue"][0].get("extension").is_none(),
        "must not emit UNKNOWN_CODESYSTEM_EXP: {oo}"
    );

    // With version stated in coding
    let p_ver = params(vec![json!({
        "name": "coding",
        "valueCoding": {
            "system": "http://example.org/no-such-cs",
            "version": "9.9.9",
            "code": "x"
        }
    })]);
    let err_ver = execute(
        &catalog.view(vec![], &p_ver),
        "CodeSystem",
        "lookup",
        &p_ver,
    )
    .unwrap_err();
    assert_eq!(err_ver.status, 422);
    assert_eq!(
        err_ver.message,
        "CodeSystem not found: http://example.org/no-such-cs version 9.9.9"
    );
}

/// Fix R3: `$lookup` `<prop>.details` only applies to native edition mapping properties
/// (e.g. ICD-11 `source.details`), never expanding Coding properties on CodeSystem resources.
#[test]
fn lookup_dot_details_ignored_on_codesystem_resources() {
    let catalog = Arc::new(Catalog::load(vec![], vec![]).unwrap());
    let target_cs = json!({
        "resourceType": "CodeSystem",
        "url": "http://example.org/t266/target",
        "version": "1.0",
        "status": "active",
        "content": "complete",
        "concept": [{"code": "t1", "display": "Target One", "definition": "Target definition."}]
    });
    let main_cs = json!({
        "resourceType": "CodeSystem",
        "url": "http://example.org/t266/main",
        "version": "1.0",
        "status": "active",
        "content": "complete",
        "property": [{"code": "ref", "type": "Coding"}],
        "concept": [{
            "code": "m1",
            "display": "Main One",
            "property": [{
                "code": "ref",
                "valueCoding": {"system": "http://example.org/t266/target", "code": "t1"}
            }]
        }]
    });
    let p = params(vec![
        json!({"name": "system", "valueUri": "http://example.org/t266/main"}),
        json!({"name": "code", "valueCode": "m1"}),
        json!({"name": "property", "valueCode": "ref.details"}),
        json!({"name": "tx-resource", "resource": target_cs}),
        json!({"name": "tx-resource", "resource": main_cs}),
    ]);
    let out = execute(&catalog.view(vec![], &p), "CodeSystem", "lookup", &p).unwrap();
    assert!(
        props_by_code(&out, "ref").is_empty(),
        "CodeSystem resource must not expand ref.details: {out}"
    );
}

/// Fix R4: `$subsumes` on built-in procedural systems (like `urn:ietf:bcp:47`) must succeed even
/// when the FHIR release package ships a `not-present` CodeSystem stub (as in STU3).
#[test]
fn subsumes_bcp47_not_blocked_by_not_present_codesystem_stub() {
    let bcp_stub = json!({
        "resourceType": "CodeSystem",
        "url": "urn:ietf:bcp:47",
        "version": "3.0.2",
        "status": "active",
        "content": "not-present"
    });
    let catalog = Arc::new(Catalog::load(vec![], vec![bcp_stub]).unwrap());
    let p = params(vec![
        json!({"name": "system", "valueUri": "urn:ietf:bcp:47"}),
        json!({"name": "codeA", "valueCode": "en"}),
        json!({"name": "codeB", "valueCode": "en-US"}),
    ]);
    let out = execute_release(
        Release::R3,
        &catalog.view(vec![], &p),
        "CodeSystem",
        "subsumes",
        &p,
    )
    .unwrap();
    assert_eq!(out["parameter"][0]["name"], "outcome");
    assert_eq!(out["parameter"][0]["valueCode"], "subsumes");
}

/// Build a tiny offline sqlite-v2 ICD-11 postcoordination edition to test Fix R5.
fn build_mini_icd11_edition(path: &Path) {
    let db = Connection::open(path).unwrap();
    db.execute_batch(
        "PRAGMA user_version = 1;
         CREATE TABLE code_system(cs_id INTEGER PRIMARY KEY, uri TEXT, version TEXT,
           name TEXT, title TEXT, description TEXT, release_date TEXT, content TEXT,
           case_sensitive INTEGER, hierarchy_meaning TEXT, default_language TEXT,
           compositional INTEGER, served INTEGER, concept_count INTEGER, active_count INTEGER,
           resource TEXT);
         CREATE TABLE meta(key TEXT PRIMARY KEY, value TEXT) WITHOUT ROWID;
         CREATE TABLE concept(id INTEGER PRIMARY KEY, cs_id INTEGER, code TEXT, active INTEGER, display TEXT);
         CREATE TABLE item(id INTEGER PRIMARY KEY, concept_id INTEGER, kind INTEGER, external_id TEXT,
           cs_id INTEGER, language TEXT, use_id INTEGER, text TEXT, active INTEGER,
           preferred INTEGER DEFAULT 0, rank INTEGER);
         CREATE TABLE item_use(use_id INTEGER PRIMARY KEY, system TEXT, code TEXT, display TEXT,
           role TEXT, as_property TEXT, language_display_rank INTEGER);
         CREATE TABLE property(id INTEGER PRIMARY KEY, cs_id INTEGER, code TEXT, fhir_code TEXT,
           also_asked_as TEXT, uri TEXT, display TEXT, concept_id INTEGER, shape TEXT, role TEXT,
           fhir_type TEXT, subject_kind TEXT, subsumption INTEGER DEFAULT 0, closure_from INTEGER,
           refinable INTEGER DEFAULT 0, wildcard INTEGER DEFAULT 0, inverse_of INTEGER,
           by_target INTEGER DEFAULT 0, by_subject INTEGER DEFAULT 0, ordered INTEGER DEFAULT 0,
           lookup TEXT DEFAULT 'default', expansion TEXT DEFAULT 'asked', lookup_rank INTEGER,
           expansion_rank INTEGER, true_value TEXT, presentation TEXT, value_system TEXT,
           internal INTEGER DEFAULT 0, alias_parameter TEXT, alias_extension TEXT,
           alias_literals TEXT, fields TEXT);
         CREATE TABLE property_member(parent_id INTEGER, child_id INTEGER, PRIMARY KEY(parent_id,child_id)) WITHOUT ROWID;
         CREATE TABLE identifier(property_id INTEGER, value TEXT, subject_id INTEGER, resolves INTEGER DEFAULT 0,
           PRIMARY KEY(property_id,value,subject_id)) WITHOUT ROWID;
         CREATE TABLE link(subject_id INTEGER, property_id INTEGER, group_id INTEGER, target_id INTEGER,
           active INTEGER, seq INTEGER, PRIMARY KEY(subject_id,property_id,group_id,target_id,active)) WITHOUT ROWID;
         CREATE TABLE literal(subject_id INTEGER, property_id INTEGER, group_id INTEGER, value TEXT,
           active INTEGER, PRIMARY KEY(subject_id,property_id,group_id,value,active)) WITHOUT ROWID;
         CREATE TABLE record(relation_id INTEGER, subject_id INTEGER, seq INTEGER, target_id INTEGER,
           active INTEGER, fields TEXT, PRIMARY KEY(relation_id,subject_id,seq)) WITHOUT ROWID;
         CREATE TABLE value_label(property_id INTEGER, value TEXT, display TEXT, PRIMARY KEY(property_id,value)) WITHOUT ROWID;
         CREATE TABLE mapping(concept_id INTEGER, property_id INTEGER, system TEXT, version TEXT,
           code TEXT, display TEXT, relationship TEXT, PRIMARY KEY(concept_id,system,code)) WITHOUT ROWID;
         CREATE TABLE resource(type TEXT, id TEXT, url TEXT, version TEXT, json TEXT, PRIMARY KEY(type,id)) WITHOUT ROWID;
         CREATE TABLE node_extra(id INTEGER PRIMARY KEY, json TEXT);
         CREATE TABLE filter(id INTEGER PRIMARY KEY, code TEXT, code_pattern TEXT, code_any_case INTEGER DEFAULT 0,
           description TEXT, operators TEXT, reads TEXT, allowed_values TEXT, value_prefix TEXT,
           value_case TEXT DEFAULT 'any', value_as_display INTEGER DEFAULT 0, where_literal TEXT, then_link TEXT);
         CREATE TABLE ix_set(kind INTEGER, property_id INTEGER, value_kind INTEGER, value TEXT, card INTEGER, data BLOB,
           PRIMARY KEY(kind,property_id,value,value_kind)) WITHOUT ROWID;
         CREATE TABLE ix_in(target_id INTEGER, property_id INTEGER, active INTEGER, group_id INTEGER, seq INTEGER,
           subject_id INTEGER, PRIMARY KEY(target_id,property_id,active,group_id,seq,subject_id)) WITHOUT ROWID;
         CREATE TABLE ix_order(name TEXT, block INTEGER, data BLOB, PRIMARY KEY(name,block)) WITHOUT ROWID;
         CREATE TABLE ix_key(name TEXT, key TEXT, id INTEGER, PRIMARY KEY(name,key,id)) WITHOUT ROWID;
         CREATE TABLE ix_by_subject(subject_id INTEGER, property_id INTEGER, value TEXT,
           PRIMARY KEY(subject_id,property_id,value)) WITHOUT ROWID;
         CREATE TABLE ix_word(lang TEXT NOT NULL, word TEXT NOT NULL, stem TEXT NOT NULL, ids BLOB NOT NULL,
           PRIMARY KEY(lang,word)) WITHOUT ROWID;
         CREATE VIRTUAL TABLE ix_text_display USING fts5(display, tokenize='trigram');
         CREATE VIRTUAL TABLE ix_text_item USING fts5(text, tokenize='trigram');

         INSERT INTO code_system VALUES(1,'http://id.who.int/icd/release/11/mms','2026-01','ICD11','ICD11','ICD11','2026-01','complete',1,'is-a','en',1,1,3,3,NULL);
         INSERT INTO meta VALUES
           ('format','tx-terminology/1'),
           ('complete','true'),('requires','[\"identifier-text\",\"fhir-reading\"]'),
           ('order','{\"expansion\":[\"id\"]}'),
           ('grammar','\"icd11\"'),
           ('languages','[\"en\"]');
         INSERT INTO property(id,cs_id,code,shape,subsumption) VALUES
           (1,1,'parent','link',1),
           (2,1,'postcoordinationAxis','record',0),
           (3,1,'postcoordinationRoot','record',0),
           (4,1,'classificationCode','literal',0);
         INSERT INTO filter(id,code,operators,reads) VALUES
           (1,'concept','[\"is-a\",\"descendent-of\"]','\"concept\"');
         INSERT INTO concept VALUES
           (1,1,'257068234',1,'Cholera'),
           (2,1,'802386629',1,'Vibrio cholerae O1'),
           (3,1,'1292092042',1,'Escherichia coli');
         INSERT INTO identifier VALUES
           (4,'1A00',1,1),
           (4,'XN62R',2,1),
           (4,'XN6P4',3,1);
         INSERT INTO ix_text_display(rowid,display) VALUES
           (1,'Cholera'),(2,'Vibrio cholerae O1'),(3,'Escherichia coli');
         INSERT INTO record VALUES
           (2,1,0,NULL,1,'[\"http://id.who.int/icd/schema/infectiousAgent\",\"infectiousAgent\",0,\"Allowed\",null]'),
           (3,1,0,2,1,'[0]');",
    )
    .unwrap();
}

/// Fix R5: `$subsumes` on an invalid ICD-11 post-coordinated expression propagates the typed
/// `400 code-invalid` `ICD11_PC_VALUE_NOT_ON_AXIS` error instead of `404 Unknown_Code_in_Version`.
#[test]
fn subsumes_icd11_invalid_postcoordination_propagates_400_pc_error() {
    let dir = tempdir().unwrap();
    let path = dir.path().join("icd11-mini.db");
    build_mini_icd11_edition(&path);
    let catalog = Arc::new(Catalog::load(vec![path], vec![]).unwrap());

    // Invalid expression in codeB -> 400 ICD11_PC_VALUE_NOT_ON_AXIS
    let p_b = params(vec![
        json!({"name": "system", "valueUri": "http://id.who.int/icd/release/11/mms"}),
        json!({"name": "codeA", "valueCode": "1A00"}),
        json!({"name": "codeB", "valueCode": "1A00&XN6P4"}),
    ]);
    let err_b = execute(&catalog.view(vec![], &p_b), "CodeSystem", "subsumes", &p_b).unwrap_err();
    assert_eq!(err_b.status, 400, "{err_b:?}");
    assert_eq!(err_b.code, "code-invalid");
    assert_eq!(
        err_b.outcome()["issue"][0]["extension"][0]["valueString"],
        "ICD11_PC_VALUE_NOT_ON_AXIS"
    );

    // Invalid expression in codeA -> 400 ICD11_PC_VALUE_NOT_ON_AXIS
    let p_a = params(vec![
        json!({"name": "system", "valueUri": "http://id.who.int/icd/release/11/mms"}),
        json!({"name": "codeA", "valueCode": "1A00&XN6P4"}),
        json!({"name": "codeB", "valueCode": "1A00"}),
    ]);
    let err_a = execute(&catalog.view(vec![], &p_a), "CodeSystem", "subsumes", &p_a).unwrap_err();
    assert_eq!(err_a.status, 400, "{err_a:?}");
    assert_eq!(
        err_a.outcome()["issue"][0]["extension"][0]["valueString"],
        "ICD11_PC_VALUE_NOT_ON_AXIS"
    );

    // Truly unknown code still returns 404 Unknown_Code_in_Version
    let p_unk = params(vec![
        json!({"name": "system", "valueUri": "http://id.who.int/icd/release/11/mms"}),
        json!({"name": "codeA", "valueCode": "1A00"}),
        json!({"name": "codeB", "valueCode": "NO_SUCH_CODE"}),
    ]);
    let err_unk = execute(
        &catalog.view(vec![], &p_unk),
        "CodeSystem",
        "subsumes",
        &p_unk,
    )
    .unwrap_err();
    assert_eq!(err_unk.status, 404, "{err_unk:?}");
}

/// Fix R6: `$subsumes` ignores `check-system-version` (matching `tx/workers/subsumes.js:123,131`
/// `checkVer = false`), returning 200 instead of 422 conflict.
#[test]
fn subsumes_ignores_check_system_version_like_js_subsumes_worker() {
    let cs_v1 = json!({
        "resourceType": "CodeSystem",
        "url": "http://example.org/t266/ver-cs",
        "version": "1.0",
        "status": "active",
        "content": "complete",
        "hierarchyMeaning": "is-a",
        "concept": [{"code": "P", "concept": [{"code": "C"}]}]
    });
    let cs_v2 = json!({
        "resourceType": "CodeSystem",
        "url": "http://example.org/t266/ver-cs",
        "version": "2.0",
        "status": "active",
        "content": "complete",
        "hierarchyMeaning": "is-a",
        "concept": [{"code": "P", "concept": [{"code": "C"}]}]
    });
    let catalog = Arc::new(Catalog::load(vec![], vec![cs_v1, cs_v2]).unwrap());
    let p = params(vec![
        json!({"name": "system", "valueUri": "http://example.org/t266/ver-cs"}),
        json!({"name": "version", "valueString": "2.0"}),
        json!({"name": "codeA", "valueCode": "P"}),
        json!({"name": "codeB", "valueCode": "C"}),
        json!({"name": "check-system-version", "valueCanonical": "http://example.org/t266/ver-cs|1.0"}),
    ]);
    let out = execute(&catalog.view(vec![], &p), "CodeSystem", "subsumes", &p).unwrap();
    assert_eq!(out["parameter"][0]["valueCode"], "subsumes");
}

/// Fix R7: Whole-system BCP-47 `$expand` when THO `Languages` ValueSet is absent (as in R3)
/// returns `422 not-found` (`unknown`, `VS_EXP_IMPORT_UNK`) matching `tx/cs/cs-lang.js:690`.
#[test]
fn expand_bcp47_whole_system_missing_languages_vs_matches_js_import_error() {
    let catalog = Arc::new(Catalog::load(vec![], vec![]).unwrap());
    let vs = json!({
        "resourceType": "ValueSet",
        "url": "http://hl7.org/fhir/ValueSet/all-languages",
        "status": "active",
        "compose": {"include": [{"system": "urn:ietf:bcp:47"}]}
    });
    let p = params(vec![json!({"name": "valueSet", "resource": vs})]);
    let err = execute_release(
        Release::R3,
        &catalog.view(vec![], &p),
        "ValueSet",
        "expand",
        &p,
    )
    .unwrap_err();
    assert_eq!(err.status, 422);
    assert_eq!(err.code, "not-found");
    assert_eq!(
        err.message,
        "Unable to find included value set 'http://terminology.hl7.org/ValueSet/Languages'"
    );
    let oo = err.outcome();
    assert_eq!(oo["issue"][0]["details"]["coding"][0]["code"], "unknown");
    assert_eq!(
        oo["issue"][0]["extension"][0]["valueString"],
        "VS_EXP_IMPORT_UNK"
    );
}

/// Fix R8: Filtered BCP-47 `$expand` with a text `filter=...` returns `422 not-supported`
/// (`TEXT_SEARCH_NOT_SUPPORTED`) matching `tx/cs/cs-api.js:1015` (since `cs-lang.js` does not
/// implement `searchFilter`), while filtered BCP-47 `$expand` without a text filter still succeeds.
#[test]
fn expand_bcp47_filtered_with_text_filter_returns_text_search_not_supported() {
    use std::io::Write;
    let mut lang_file = tempfile::NamedTempFile::new().unwrap();
    write!(
        lang_file,
        "Type: language\nSubtag: en\nDescription: English\n%%\n\
         Type: region\nSubtag: US\nDescription: United States\n%%\n\
         Type: region\nSubtag: GB\nDescription: United Kingdom\n"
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
        "url": "http://example.org/t266/w2-bcp-en",
        "status": "active",
        "compose": {
            "include": [{
                "system": "urn:ietf:bcp:47",
                "filter": [{"property": "language", "op": "=", "value": "en"}]
            }]
        }
    });

    // With text filter -> 422 not-supported TEXT_SEARCH_NOT_SUPPORTED
    let p_text = params(vec![
        json!({"name": "valueSet", "resource": vs.clone()}),
        json!({"name": "filter", "valueString": "United"}),
        json!({"name": "count", "valueInteger": 10}),
    ]);
    let err = execute(
        &catalog.view(vec![], &p_text),
        "ValueSet",
        "expand",
        &p_text,
    )
    .unwrap_err();
    assert_eq!(err.status, 422, "{err:?}");
    assert_eq!(err.code, "not-supported");
    assert_eq!(
        err.message,
        "Text search is not supported for the code system 'urn:ietf:bcp:47'"
    );
    let oo = err.outcome();
    assert_eq!(
        oo["issue"][0]["details"]["coding"][0]["code"],
        "not-supported"
    );
    assert_eq!(
        oo["issue"][0]["extension"][0]["valueString"],
        "TEXT_SEARCH_NOT_SUPPORTED"
    );

    // Without text filter -> 200 OK expanding en, en-US, en-GB
    let p_no_text = params(vec![
        json!({"name": "valueSet", "resource": vs}),
        json!({"name": "count", "valueInteger": 10}),
    ]);
    let out = execute(
        &catalog.view(vec![], &p_no_text),
        "ValueSet",
        "expand",
        &p_no_text,
    )
    .unwrap();
    let codes: Vec<&str> = out["expansion"]["contains"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|c| c["code"].as_str())
        .collect();
    assert_eq!(codes, vec!["en", "en-US", "en-GB"]);
}
