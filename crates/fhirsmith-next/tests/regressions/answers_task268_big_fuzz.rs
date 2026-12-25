//! Offline deterministic regression tests for Task 268 Track 3
//! (`ValueSet/$compare` matrix + 500+ Expression/Grammar matrix + high-scale multi-seed `tx-fuzz`).
//!
//! Covers all 7 genuine Rust parity & production bugs fixed in Task 268:
//! 1. `src/engine/compare.rs` (`expand_for_compare`): forward caller `TxParameters` (`activeOnly`,
//!    `displayLanguage`, `useSupplement`, `system-version`, etc.) into `$compare` expansion
//!    fallbacks, matching `tx/workers/compare.js` `doExpand`.
//! 2. `src/engine/compare.rs` (`is_synthetic_all_filter` / `slim`): treat the synthetic
//!    `_walkOrder: true` `constraint = *` filter attached by `resolve_grammar_implicit` to
//!    `http://snomed.info/sct?fhir_vs` as a full-system include so `$compare` resolves
//!    `sct?fhir_vs` vs `sct?fhir_vs=isa/...` as `superset` on the quick path (`performed-expansion: false`).
//! 3. `src/edition/typed_bulk.rs` (`sql_posting_window`): bail out to the general path when an
//!    edition has `conceptStatus` `unlisted` readings (e.g. RxNorm `archived`), preventing
//!    unlisted/archived concepts from leaking into single-filter `=` `$expand` in default
//!    production mode (`fhirsmith_expansion_order: false`).
//! 4. `src/engine/translate.rs` (`Rel::negative_equivalence` / `Worker::negative_matches`): R5
//!    `ConceptMap/$translate` on a target with `relationship = "related-to"` and R1/R4
//!    `modifierExtension` `extension-ConceptMap.element.target.equivalence = "disjoint"` (or
//!    `"unmatched"`) must return `result: false` even after R5 strips `equivalence` from the
//!    match parts (`tx/workers/translate.js:1562`), tracking negativity out-of-band so no internal
//!    marker can leak onto the wire on any return path (including `targetScope` filtering and
//!    `check_targets` early-failure returns).
//! 5. `src/engine/validate/request.rs`: stored-expansion-only `ValueSet/$validate-code` must
//!    emit CodeSystem release status diagnostics (`MSG_DRAFT_SRC_STATUS`, `MSG_RETIRED`, etc.)
//!    against the root ValueSet even though `compose.include` is absent.
//! 6. `src/engine/expand/mod.rs`: filtered UCUM (`http://unitsofmeasure.org`) `$expand` with text
//!    `filter=` must return `422 not-supported` `TEXT_SEARCH_NOT_SUPPORTED`.
//! 7. `src/procedural.rs` (`language_designations`): pure private-use BCP-47 tags (e.g. `x-a-b-c`)
//!    with an empty primary display must omit `display` rather than emitting `""`.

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

fn param_val<'a>(out: &'a Value, name: &str) -> Option<&'a Value> {
    out["parameter"]
        .as_array()?
        .iter()
        .find(|p| p["name"] == name)
}

/// Encode a sorted list of small u32 concept IDs as a standard roaring bitmap (1 array container).
fn roaring_bitmap(ids: &[u32]) -> Vec<u8> {
    let mut b = Vec::new();
    // Roaring format: cookie (12346 = no run containers), 1 container
    b.extend_from_slice(&12346u32.to_le_bytes());
    b.extend_from_slice(&1u32.to_le_bytes());
    // Descriptive header: high16 = 0, cardinality - 1
    b.extend_from_slice(&0u16.to_le_bytes());
    b.extend_from_slice(&((ids.len() as u16) - 1).to_le_bytes());
    // Offset header: offset = 4 + 4 + 4 + 4 = 16
    b.extend_from_slice(&16u32.to_le_bytes());
    // Array container entries (low16)
    for &id in ids {
        b.extend_from_slice(&(id as u16).to_le_bytes());
    }
    b
}

fn create_format1_schema(db: &Connection) {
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
         CREATE TABLE filter(id INTEGER, code TEXT, code_pattern TEXT, code_any_case INTEGER DEFAULT 0,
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
         CREATE VIRTUAL TABLE ix_text_item USING fts5(text);
         CREATE VIRTUAL TABLE ix_text_display USING fts5(display);
         CREATE TABLE ix_word(lang TEXT NOT NULL, word TEXT NOT NULL, stem TEXT NOT NULL, ids BLOB NOT NULL, PRIMARY KEY(lang,word)) WITHOUT ROWID;",
    )
    .unwrap();
}

/// Fix 1 (`src/engine/compare.rs`): `$compare` must forward `activeOnly=true` (and other caller
/// `TxParameters`) when falling back to `$expand`, so inactive concepts are excluded from both
/// expansions just like `tx/workers/compare.js` `doExpand`.
#[test]
fn compare_forwards_active_only_into_expansion_fallback() {
    let catalog = Arc::new(Catalog::load(vec![], vec![]).unwrap());
    let cs = json!({
        "resourceType": "CodeSystem",
        "url": "urn:t268:cmp:cs",
        "version": "1.0",
        "status": "active",
        "content": "complete",
        "property": [
            {"code": "inactive", "uri": "http://hl7.org/fhir/concept-properties#inactive", "type": "boolean"}
        ],
        "concept": [
            {"code": "A1", "display": "Active one"},
            {"code": "A2", "display": "Retired two", "property": [{"code": "inactive", "valueBoolean": true}]},
            {"code": "B1", "display": "Excluded one"}
        ]
    });
    // Exclude forces expansion fallback (`performed-expansion: true`).
    let this_vs = json!({
        "resourceType": "ValueSet",
        "url": "urn:t268:cmp:this",
        "version": "1.0",
        "status": "active",
        "compose": {
            "include": [{"system": "urn:t268:cmp:cs", "concept": [{"code": "A1"}, {"code": "A2"}, {"code": "B1"}]}],
            "exclude": [{"system": "urn:t268:cmp:cs", "concept": [{"code": "B1"}]}]
        }
    });
    let other_vs = json!({
        "resourceType": "ValueSet",
        "url": "urn:t268:cmp:other",
        "version": "1.0",
        "status": "active",
        "compose": {
            "include": [{"system": "urn:t268:cmp:cs", "concept": [{"code": "A1"}]}]
        }
    });

    // With activeOnly=true, retired A2 is dropped from `this_vs`, so the two ValueSets are `same`.
    let p_active = params(vec![
        json!({"name": "thisValueSet", "resource": this_vs.clone()}),
        json!({"name": "otherValueSet", "resource": other_vs.clone()}),
        json!({"name": "activeOnly", "valueBoolean": true}),
        json!({"name": "diagnostics", "valueBoolean": true}),
        json!({"name": "tx-resource", "resource": cs.clone()}),
    ]);
    let out_active = execute(
        &catalog.view(vec![], &p_active),
        "ValueSet",
        "compare",
        &p_active,
    )
    .unwrap();
    assert_eq!(
        param_val(&out_active, "result").unwrap()["valueCode"],
        "same",
        "{out_active}"
    );
    assert_eq!(
        param_val(&out_active, "performed-expansion").unwrap()["valueBoolean"],
        true
    );

    // With activeOnly=false, retired A2 remains in `this_vs`, so `this_vs` is a `superset`.
    let p_all = params(vec![
        json!({"name": "thisValueSet", "resource": this_vs}),
        json!({"name": "otherValueSet", "resource": other_vs}),
        json!({"name": "activeOnly", "valueBoolean": false}),
        json!({"name": "diagnostics", "valueBoolean": true}),
        json!({"name": "tx-resource", "resource": cs}),
    ]);
    let out_all = execute(&catalog.view(vec![], &p_all), "ValueSet", "compare", &p_all).unwrap();
    assert_eq!(
        param_val(&out_all, "result").unwrap()["valueCode"],
        "superset",
        "{out_all}"
    );
}

/// Build a tiny offline SNOMED-grammar format-1 DB so `?fhir_vs` and `?fhir_vs=isa/...` resolve.
fn build_mini_snomed_edition(path: &Path) {
    let db = Connection::open(path).unwrap();
    create_format1_schema(&db);
    db.execute_batch(
        "INSERT INTO code_system VALUES(1,'http://snomed.info/sct',
           'http://snomed.info/sct/900000000000207008/version/20260701',
           'SNOMED_CT','SNOMED CT International Edition','', '2026-07-01', 'complete',
           1, 'is-a', 'en', 1, 1, 2, 2, NULL);
         INSERT INTO meta VALUES('format','tx-terminology/1'),
           ('complete','true'),('requires','[\"identifier-text\",\"fhir-reading\"]'),
           ('order','{\"expansion\":[\"id\"]}'),
           ('grammar','\"snomed\"'),
           ('implicitValueSets','[{\"grammar\":\"fhir_vs\"}]'),
           ('languages','[\"en\"]');
         INSERT INTO concept VALUES
           (1,1,'73211009',1,'Diabetes mellitus'),
           (2,1,'44054006',1,'Type 2 diabetes mellitus');
         INSERT INTO property(id,cs_id,code,shape,fhir_type,role,subsumption,lookup,expansion) VALUES
           (1,1,'parent','link','code',NULL,1,'default','never');
         INSERT INTO link VALUES(2,1,0,1,1,0);
         INSERT INTO filter(id,code,operators,reads) VALUES
           (1,'concept','[\"is-a\"]','\"parent\"'),
           (2,'constraint','[\"=\"]','\"parent\"');",
    )
    .unwrap();
    db.execute(
        "INSERT INTO ix_set VALUES(4,0,1,'1',1,?)",
        [roaring_bitmap(&[2])],
    )
    .unwrap();
}

/// Fix 2 (`src/engine/compare.rs`): `http://snomed.info/sct?fhir_vs` (which carries a synthetic
/// `_walkOrder: true` `constraint = *` filter internally) must be recognized as a full-system
/// include by `$compare`, resolving `sct?fhir_vs` vs `sct?fhir_vs=isa/44054006` as `superset`
/// on the quick path (`performed-expansion: false`) without attempting to expand all of SNOMED CT.
#[test]
fn compare_snomed_implicit_all_vs_isa_uses_quick_path_superset() {
    let dir = tempdir().unwrap();
    let db_path = dir.path().join("mini-sct.db");
    build_mini_snomed_edition(&db_path);
    let catalog = Arc::new(Catalog::load(vec![db_path], vec![]).unwrap());

    let p = params(vec![
        json!({"name": "thisUrl", "valueUri": "http://snomed.info/sct?fhir_vs"}),
        json!({"name": "otherUrl", "valueUri": "http://snomed.info/sct?fhir_vs=isa/44054006"}),
        json!({"name": "diagnostics", "valueBoolean": true}),
    ]);
    let out = execute(&catalog.view(vec![], &p), "ValueSet", "compare", &p).unwrap();
    assert_eq!(
        param_val(&out, "result").unwrap()["valueCode"],
        "superset",
        "{out}"
    );
    assert_eq!(
        param_val(&out, "performed-expansion").unwrap()["valueBoolean"],
        false,
        "must resolve on quick path without expanding all of SNOMED CT: {out}"
    );
}

/// Build a tiny offline format-1 edition with `conceptStatus` `archived: ["unlisted"]` (like RxNorm).
fn build_mini_unlisted_edition(path: &Path) {
    let db = Connection::open(path).unwrap();
    create_format1_schema(&db);
    db.execute_batch(
        "INSERT INTO code_system VALUES(1,'http://example.org/t268/rx',
           '2026', 'MiniRx','MiniRx','', '2026-01-01', 'complete',
           1, NULL, 'en', 0, 1, 4, 2, NULL);
         INSERT INTO meta VALUES('format','tx-terminology/1'),
           ('complete','true'),('requires','[\"identifier-text\",\"fhir-reading\"]'),
           ('order','{\"expansion\":[\"id\"]}'),
           ('languages','[\"en\"]'),
           ('conceptStatus','[{\"property\":\"status\",\"values\":{\"obsolete\":[\"inactive\"],\"archived\":[\"inactive\",\"deprecated\",\"unlisted\"]}}]');
         INSERT INTO concept VALUES
           (1,1,'101',1,'Active drug 1'),
           (2,1,'102',1,'Active drug 2'),
           (3,1,'103',0,'Obsolete drug 3'),
           (4,1,'104',0,'Archived unlisted drug 4');
         INSERT INTO property(id,cs_id,code,shape,fhir_type,role,lookup,expansion) VALUES
           (1,1,'status','literal','code','status','never','never'),
           (2,1,'STY','literal','code',NULL,'default','asked');
         INSERT INTO literal VALUES
           (1,1,0,'active',1),(2,1,0,'active',1),(3,1,0,'obsolete',1),(4,1,0,'archived',1),
           (1,2,0,'T125',1),(2,2,0,'T125',1),(3,2,0,'T125',1),(4,2,0,'T125',1);
         INSERT INTO filter(id,code,operators,reads) VALUES
           (1,'STY','[\"=\",\"in\"]','\"STY\"');",
    )
    .unwrap();
    db.execute(
        "INSERT INTO ix_set VALUES(5,1,2,'archived',1,?)",
        [roaring_bitmap(&[4])],
    )
    .unwrap();
    db.execute(
        "INSERT INTO ix_set VALUES(5,2,2,'T125',4,?)",
        [roaring_bitmap(&[1, 2, 3, 4])],
    )
    .unwrap();
}

/// Fix 3 (`src/edition/typed_bulk.rs`): in default production mode
/// (`fhirsmith_expansion_order: false`), `sql_posting_window` must NOT bypass `unlisted`
/// (`conceptStatus`) filtering on single-filter `=` expansions (e.g. RxNorm `STY = T125`).
#[test]
fn expand_single_filter_excludes_unlisted_concepts_in_default_order_mode() {
    let dir = tempdir().unwrap();
    let db_path = dir.path().join("mini-rx.db");
    build_mini_unlisted_edition(&db_path);
    // Explicitly test default production mode (`fhirsmith_expansion_order: false`).
    let catalog = Arc::new(
        Catalog::load(vec![db_path], vec![])
            .unwrap()
            .with_fhirsmith_expansion_order(false),
    );
    let vs = json!({
        "resourceType": "ValueSet",
        "url": "urn:t268:rx:sty",
        "status": "active",
        "compose": {
            "include": [{
                "system": "http://example.org/t268/rx",
                "filter": [{"property": "STY", "op": "=", "value": "T125"}]
            }]
        }
    });

    // count=0 total must be 3 (active 101, 102 + obsolete 103), excluding archived unlisted 104.
    let p0 = params(vec![
        json!({"name": "valueSet", "resource": vs.clone()}),
        json!({"name": "count", "valueInteger": 0}),
    ]);
    let out0 = execute(&catalog.view(vec![], &p0), "ValueSet", "expand", &p0).unwrap();
    assert_eq!(out0["expansion"]["total"], 3, "{out0}");

    // Full page must NOT contain unlisted code "104".
    let p10 = params(vec![
        json!({"name": "valueSet", "resource": vs}),
        json!({"name": "count", "valueInteger": 10}),
    ]);
    let out10 = execute(&catalog.view(vec![], &p10), "ValueSet", "expand", &p10).unwrap();
    assert_eq!(out10["expansion"]["total"], 3, "{out10}");
    let codes: Vec<&str> = out10["expansion"]["contains"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|c| c["code"].as_str())
        .collect();
    assert_eq!(codes, vec!["101", "102", "103"], "{out10}");
}

/// Fix 4 (`src/engine/translate.rs`): on R5 `$translate`, when a target carries `relationship: "related-to"`
/// together with the R1/R4 `modifierExtension` `extension-ConceptMap.element.target.equivalence`
/// set to `"disjoint"` or `"unmatched"`, the match is still reported (without legacy R4 `equivalence`),
/// but `result` must be `false` (`tx/workers/translate.js:1562`).
#[test]
fn translate_r5_modifier_extension_disjoint_returns_result_false() {
    let catalog = Arc::new(Catalog::load(vec![], vec![]).unwrap());
    for eq in ["disjoint", "unmatched"] {
        let cm = json!({
            "resourceType": "ConceptMap",
            "url": format!("urn:t268:cm:{eq}"),
            "version": "1.0",
            "status": "active",
            "group": [{
                "source": "urn:t268:src",
                "target": "urn:t268:tgt",
                "element": [{
                    "code": "S1",
                    "target": [{
                        "code": "T1",
                        "relationship": "related-to",
                        "modifierExtension": [{
                            "url": "http://hl7.org/fhir/1.0/StructureDefinition/extension-ConceptMap.element.target.equivalence",
                            "valueCode": eq
                        }]
                    }]
                }]
            }]
        });
        let p = params(vec![
            json!({"name": "url", "valueUri": format!("urn:t268:cm:{eq}")}),
            json!({"name": "system", "valueUri": "urn:t268:src"}),
            json!({"name": "code", "valueCode": "S1"}),
            json!({"name": "tx-resource", "resource": cm}),
        ]);
        let out = execute_release(
            Release::R5,
            &catalog.view(vec![], &p),
            "ConceptMap",
            "translate",
            &p,
        )
        .unwrap();
        assert_eq!(
            param_val(&out, "result").unwrap()["valueBoolean"],
            false,
            "eq={eq}: expected result=false, got {out}"
        );
        let m = param_val(&out, "match").expect("match entry must still be emitted");
        assert!(
            m.as_object().unwrap().keys().all(|k| !k.starts_with('_')),
            "no internal marker may leak onto wire: {m}"
        );
    }

    // Also verify out-of-band `negative_matches` index remapping across `holdToTargetScope`:
    // when an earlier positive match (`T_DROP`) is filtered out by `targetScope` and a later
    // `disjoint` match (`T_KEEP`) is kept, `result` must still be `false` with zero internal keys.
    let target_cs = json!({
        "resourceType": "CodeSystem",
        "url": "urn:t268:tgt",
        "version": "1.0",
        "status": "active",
        "content": "complete",
        "concept": [{"code": "T_DROP"}, {"code": "T_KEEP"}]
    });
    let target_vs = json!({
        "resourceType": "ValueSet",
        "url": "urn:t268:tgt-scope",
        "status": "active",
        "compose": {"include": [{"system": "urn:t268:tgt", "concept": [{"code": "T_KEEP"}]}]}
    });
    let cm_scoped = json!({
        "resourceType": "ConceptMap",
        "url": "urn:t268:cm:scoped-disjoint",
        "version": "1.0",
        "status": "active",
        "group": [{
            "source": "urn:t268:src",
            "target": "urn:t268:tgt",
            "element": [{
                "code": "S1",
                "target": [
                    {"code": "T_DROP", "relationship": "equivalent"},
                    {
                        "code": "T_KEEP",
                        "relationship": "related-to",
                        "modifierExtension": [{
                            "url": "http://hl7.org/fhir/1.0/StructureDefinition/extension-ConceptMap.element.target.equivalence",
                            "valueCode": "disjoint"
                        }]
                    }
                ]
            }]
        }]
    });
    let p_scoped = params(vec![
        json!({"name": "url", "valueUri": "urn:t268:cm:scoped-disjoint"}),
        json!({"name": "system", "valueUri": "urn:t268:src"}),
        json!({"name": "code", "valueCode": "S1"}),
        json!({"name": "targetScope", "valueUri": "urn:t268:tgt-scope"}),
        json!({"name": "tx-resource", "resource": target_cs}),
        json!({"name": "tx-resource", "resource": target_vs}),
        json!({"name": "tx-resource", "resource": cm_scoped}),
    ]);
    let out_scoped = execute_release(
        Release::R5,
        &catalog.view(vec![], &p_scoped),
        "ConceptMap",
        "translate",
        &p_scoped,
    )
    .unwrap();
    assert_eq!(
        param_val(&out_scoped, "result").unwrap()["valueBoolean"],
        false,
        "targetScope remapping must preserve negative equivalence: {out_scoped}"
    );
    assert!(
        !out_scoped.to_string().contains("_negativeEquivalence"),
        "wire JSON must never contain internal fields: {out_scoped}"
    );
}

/// Fix 5 (`src/engine/validate/request.rs`): validating a code against a stored-expansion-only
/// active `ValueSet` whose `CodeSystem` is `draft` must emit `MSG_DRAFT_SRC_STATUS`.
#[test]
fn validate_stored_expansion_emits_draft_code_system_status_issue() {
    let catalog = Arc::new(Catalog::load(vec![], vec![]).unwrap());
    let draft_cs = json!({
        "resourceType": "CodeSystem",
        "url": "urn:t268:stexp:cs",
        "version": "2.0",
        "status": "draft",
        "content": "complete",
        "concept": [{"code": "C1", "display": "Draft Code"}]
    });
    let stored_vs = json!({
        "resourceType": "ValueSet",
        "url": "urn:t268:stexp:vs",
        "status": "active",
        "expansion": {
            "identifier": "urn:uuid:00000000-0000-0000-0000-000000000268",
            "timestamp": "2026-01-01T00:00:00Z",
            "total": 1,
            "contains": [{
                "system": "urn:t268:stexp:cs",
                "version": "2.0",
                "code": "C1",
                "display": "Draft Code"
            }]
        }
    });
    let p = params(vec![
        json!({"name": "valueSet", "resource": stored_vs}),
        json!({"name": "system", "valueUri": "urn:t268:stexp:cs"}),
        json!({"name": "version", "valueString": "2.0"}),
        json!({"name": "code", "valueCode": "C1"}),
        json!({"name": "tx-resource", "resource": draft_cs}),
    ]);
    let out = execute_release(
        Release::R5,
        &catalog.view(vec![], &p),
        "ValueSet",
        "validate-code",
        &p,
    )
    .unwrap();
    assert_eq!(
        param_val(&out, "result").unwrap()["valueBoolean"],
        true,
        "{out}"
    );
    let issues = param_val(&out, "issues").expect("issues parameter expected");
    let has_draft = issues["resource"]["issue"]
        .as_array()
        .into_iter()
        .flatten()
        .any(|iss| {
            iss["extension"]
                .as_array()
                .into_iter()
                .flatten()
                .any(|e| e["valueString"] == "MSG_DRAFT_SRC_STATUS")
        });
    assert!(has_draft, "expected MSG_DRAFT_SRC_STATUS in {out}");
}

/// Fix 6 (`src/engine/expand/mod.rs`): filtered UCUM `$expand` with a text `filter=` must return
/// `422 not-supported` (`TEXT_SEARCH_NOT_SUPPORTED`), matching FHIRsmith `cs-ucum.js` / `expand.js`
/// (e.g. `http://hl7.org/fhir/ValueSet/all-distance-units?filter=code`).
#[test]
fn expand_filtered_ucum_text_search_returns_422_text_search_not_supported() {
    let catalog = Arc::new(Catalog::load(vec![], vec![]).unwrap());
    let vs = json!({
        "resourceType": "ValueSet",
        "url": "http://example.org/t268/ucum-distance",
        "status": "active",
        "compose": {
            "include": [{
                "system": "http://unitsofmeasure.org",
                "filter": [{"property": "canonical", "op": "=", "value": "m"}]
            }]
        }
    });
    let p = params(vec![
        json!({"name": "valueSet", "resource": vs}),
        json!({"name": "filter", "valueString": "code"}),
        json!({"name": "count", "valueInteger": 0}),
    ]);
    let err = execute_release(
        Release::R5,
        &catalog.view(vec![], &p),
        "ValueSet",
        "expand",
        &p,
    )
    .unwrap_err();
    assert_eq!(err.status, 422, "{err:?}");
    assert_eq!(err.code, "not-supported");
    let oo = err.outcome();
    assert_eq!(
        oo["issue"][0]["details"]["text"],
        "Text search is not supported for the code system 'http://unitsofmeasure.org'"
    );
    assert_eq!(
        oo["issue"][0]["extension"][0]["valueString"],
        "TEXT_SEARCH_NOT_SUPPORTED"
    );
}

/// Fix 7 (`src/procedural.rs`): pure private-use BCP-47 tags (e.g. `x-a-b-c`) have no language
/// name; `$validate-code` must omit `display` rather than emitting an invalid empty string `""`.
#[test]
fn validate_bcp47_private_use_omits_empty_display() {
    let catalog = Arc::new(Catalog::load(vec![], vec![]).unwrap());
    let p = params(vec![
        json!({"name": "url", "valueUri": "urn:ietf:bcp:47"}),
        json!({"name": "code", "valueCode": "x-a-b-c"}),
    ]);
    let out = execute_release(
        Release::R5,
        &catalog.view(vec![], &p),
        "CodeSystem",
        "validate-code",
        &p,
    )
    .unwrap();
    assert_eq!(
        param_val(&out, "result").unwrap()["valueBoolean"],
        true,
        "{out}"
    );
    assert!(
        param_val(&out, "display").is_none(),
        "must not emit empty display parameter for private-use BCP-47 tag: {out}"
    );
}
