//! Task 243 edition / ECL / selection parity regressions:
//! 1. SNOMED `$lookup` designation ordering uses `(fine_rank, item.id)` (not `item.external_id`),
//!    matching `tx-terminology/1`, `sqlite-v2` `store.js`/`snomed.js`, and classic `cs-snomed.js`
//!    on cache-imported editions such as Spanish SNOMED `sct-es-20250510`
//!    (`v3se-r4-00064`, `v3se-r5-00064`, `lk-r4-00159`, `lk-r5-00104`).
//! 2. Guardrails for Rust edition/ECL parity verified against classic `cs-snomed.js`:
//!    - ECL `>>!` (`ParentOrSelfOf`) lists focus first, then direct parents in `link.seq` order
//!      (including paged `offset=1`, `ecl-r4-00097`, `ecl-r5-00012`, `ecl-r5-00077`).
//!    - SNOMED `$lookup` deduplicates links appearing in multiple role groups by earliest
//!      `order.links` (`link.seq`) appearance (`lk-r4-00038`).
//!    - SNOMED `concept in` with comma-separated plain concept IDs preserves written order
//!      (`v2ed-r4-00013`, `v2ed-r5-00013`).
use fhirsmith_next::{Catalog, engine::execute};
use rusqlite::{Connection, params};
use serde_json::json;
use std::sync::Arc;
use tempfile::tempdir;

fn build_snomed_es_fixture(path: &std::path::Path) {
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

    let version = "http://snomed.info/sct/449081005/version/20250510";
    let resource = json!({
        "resourceType": "CodeSystem",
        "id": "sct-es",
        "url": "http://snomed.info/sct",
        "version": version,
        "name": "SNOMED CT International Spanish Edition",
        "title": "SNOMED CT International Spanish Edition",
        "status": "active",
        "content": "complete",
        "compositional": true,
        "hierarchyMeaning": "is-a"
    })
    .to_string();
    db.execute(
        "INSERT INTO code_system VALUES(1,'http://snomed.info/sct',?,'SNOMED CT International Spanish Edition','SNOMED CT International Spanish Edition',NULL,'2025-05-10','complete',1,'is-a','es',1,1,10,10,?)",
        params![version, resource],
    )
    .unwrap();

    for (k, v) in [
        ("format", "tx-terminology/1"),
        ("complete", "true"),
        ("requires", r#"["identifier-text","fhir-reading"]"#),
        ("grammar", r#""snomed""#),
        ("languages", r#"["es","en"]"#),
        ("version", r#"{"match":"prefix","partial":"/version/"}"#),
        (
            "displayContexts",
            r#"{"relations":["900000000000509007","900000000000508004"],"preferred":"900000000000548007","use":{"system":"http://snomed.info/sct","code":"900000000000013009"}}"#,
        ),
        (
            "order",
            r#"{"expansion":["stored"],"searchTies":["code-number"],"links":["stored","property-id","group","code"],"literals":["property","value"]}"#,
        ),
        (
            "compatibility",
            r#"{"generalizesLeavesOutFocus":true,"wholeSystemIncludeActiveOnly":true,"isAListsFocusFirst":true,"lookupOmitsTextDefinitions":true,"expansionDeclaresProperties":false,"expansionNeverNests":true}"#,
        ),
    ] {
        db.execute("INSERT INTO meta VALUES(?,?)", params![k, v])
            .unwrap();
    }

    // Concepts:
    // 1: 138875005 SNOMED CT root
    // 2: 703272007 parent A (for >>! test)
    // 3: 703273002 child of 703272007 and 404684003 (for >>! test)
    // 4: 404684003 parent B (for >>! and concept in tests)
    // 5: 73211009  Diabetes mellitus (for concept in test)
    // 6: 64572001  Disease (for concept in test)
    // 7: 784430004 Spanish lookup test concept (high external_id on es, low external_id on en)
    // 8: 723583009 Multi-group duplicate link test concept (lk-r4-00038)
    // 9: 255399007 Congenital (target of 246454002)
    // 10: 38199008 Tooth structure (target of 363698007)
    for (id, code, display) in [
        (1, "138875005", "SNOMED CT Concept"),
        (
            2,
            "703272007",
            "Heart failure with reduced ejection fraction",
        ),
        (
            3,
            "703273002",
            "Heart failure with reduced ejection fraction due to coronary artery disease",
        ),
        (4, "404684003", "Clinical finding"),
        (5, "73211009", "Diabetes mellitus"),
        (6, "64572001", "Disease"),
        (
            7,
            "784430004",
            "derivado proteico purificado de tuberculina",
        ),
        (
            8,
            "723583009",
            "Steroid dehydrogenase deficiency and dental anomaly syndrome",
        ),
        (9, "255399007", "Congenital"),
        (10, "38199008", "Tooth structure"),
    ] {
        db.execute(
            "INSERT INTO concept VALUES(?,1,?,1,?)",
            params![id, code, display],
        )
        .unwrap();
    }

    // Item uses: FSN and Synonym
    db.execute(
        "INSERT INTO item_use VALUES(1,'http://snomed.info/sct','900000000000003001','Fully specified name','fsn',NULL,NULL)",
        [],
    )
    .unwrap();
    db.execute(
        "INSERT INTO item_use VALUES(2,'http://snomed.info/sct','900000000000013009','Synonym','synonym',NULL,NULL)",
        [],
    )
    .unwrap();

    // Concept 7 (784430004): mimics sct-es-20250510.db where Spanish items have LOWER item.id
    // but MUCH HIGHER RF2 external_id than English items.
    // Expected $lookup designation order (matching Classic cs-snomed.js + PR #489 6b858b40):
    //   1. rank 0: en Synonym (id=104, external_id=3764593018)
    //   2. rank 1: es Synonym (id=103, external_id=1648571000209114)
    //   3. rank 2: en FSN (id=105, external_id=3764592011)  <-- smaller numeric SCTID comes first!
    //   4. rank 2: es FSN (id=101, external_id=1648561000209115)
    //   5. rank 2: es Synonym inactive (id=102, external_id=1648581000209112)
    for (id, ext, lang, use_id, text, active, preferred, rank) in [
        (
            101,
            1648561000209115i64,
            "es",
            1,
            "producto tuberculina (fármaco)",
            1,
            0,
            2,
        ),
        (
            102,
            1648581000209112i64,
            "es",
            2,
            "producto tuberculina inactivo",
            0,
            0,
            2,
        ),
        (
            103,
            1648571000209114i64,
            "es",
            2,
            "derivado proteico purificado de tuberculina",
            1,
            0,
            1,
        ),
        (
            104,
            3764593018i64,
            "en",
            2,
            "Tuberculin purified protein derivative",
            1,
            1,
            0,
        ),
        (
            105,
            3764592011i64,
            "en",
            1,
            "Product containing tuberculin (clinical drug)",
            1,
            1,
            2,
        ),
    ] {
        db.execute(
            "INSERT INTO item VALUES(?,7,0,?,1,?,?,?,?,?,?)",
            params![id, ext, lang, use_id, text, active, preferred, rank],
        )
        .unwrap();
    }

    // Properties:
    // 1: 116680003 (hierarchy -> reported as parent)
    // 2: 246454002 Occurrence (property_id=2, higher code than none, lower property_id than 363698007)
    // 3: 363698007 Finding site (property_id=3)
    db.execute(
        "INSERT INTO property(id,cs_id,code,fhir_code,uri,display,shape,fhir_type,subject_kind,subsumption,refinable,by_target,lookup,expansion,lookup_rank) \
         VALUES(1,1,'116680003','parent','http://snomed.info/id/116680003','Is a','link','code','concept',1,0,1,'default','asked',10)",
        [],
    )
    .unwrap();
    db.execute(
        "INSERT INTO property(id,cs_id,code,uri,display,shape,fhir_type,subject_kind,refinable,lookup,expansion,lookup_rank) \
         VALUES(15,1,'246454002','http://snomed.info/id/246454002','Occurrence','link','code','concept',1,'default','asked',80)",
        [],
    )
    .unwrap();
    db.execute(
        "INSERT INTO property(id,cs_id,code,uri,display,shape,fhir_type,subject_kind,refinable,lookup,expansion,lookup_rank) \
         VALUES(5,1,'363698007','http://snomed.info/id/363698007','Finding site','link','code','concept',1,'default','asked',80)",
        [],
    )
    .unwrap();

    // Filter rows for concept in and constraint (ECL)
    db.execute(
        "INSERT INTO filter(id,code,operators,reads) VALUES(1,'concept','[\"=\",\"in\",\"is-a\",\"descendent-of\",\"child-of\",\"generalizes\"]','[\"concept\"]')",
        [],
    )
    .unwrap();
    db.execute(
        "INSERT INTO filter(id,code,operators,reads) VALUES(2,'constraint','[\"=\"]','[\"grammar\"]')",
        [],
    )
    .unwrap();

    // Hierarchy links for concept 3 (703273002): parents 404684003 (seq=10) then 703272007 (seq=20)
    db.execute("INSERT INTO link VALUES(3,1,0,4,1,10)", [])
        .unwrap();
    db.execute("INSERT INTO link VALUES(3,1,0,2,1,20)", [])
        .unwrap();
    db.execute("INSERT INTO link VALUES(2,1,0,1,1,30)", [])
        .unwrap();
    db.execute("INSERT INTO link VALUES(4,1,0,1,1,40)", [])
        .unwrap();

    // Multi-group links for concept 8 (723583009), mimicking lk-r4-00038:
    //   group 2, seq=100: 246454002 -> 255399007 (Congenital)
    //   group 2, seq=101: 363698007 -> 38199008  (Tooth structure)
    //   group 1, seq=200: 246454002 -> 255399007 (Congenital, duplicate in earlier group_id=1!)
    // Earliest seq for 246454002 is 100 < 101, so 246454002 MUST appear before 363698007.
    db.execute("INSERT INTO link VALUES(8,15,2,9,1,100)", [])
        .unwrap();
    db.execute("INSERT INTO link VALUES(8,5,2,10,1,101)", [])
        .unwrap();
    db.execute("INSERT INTO link VALUES(8,15,1,9,1,200)", [])
        .unwrap();

    // Stored walk order (enables SNOMED filter ordering branch in Edition)
    let walk_bytes: Vec<u8> = (1u32..=10).flat_map(u32::to_le_bytes).collect();
    db.execute(
        "INSERT INTO ix_order VALUES('walk',0,?)",
        params![walk_bytes],
    )
    .unwrap();
}

#[test]
fn snomed_lookup_designations_order_by_external_sctid_within_rank() {
    let dir = tempdir().unwrap();
    let db_path = dir.path().join("sct-es.db");
    build_snomed_es_fixture(&db_path);

    let catalog = Arc::new(
        Catalog::load(vec![db_path], vec![])
            .unwrap()
            .with_fhirsmith_expansion_order(true),
    );
    let params = json!({
        "resourceType": "Parameters",
        "parameter": [
            {"name": "system", "valueUri": "http://snomed.info/sct"},
            {"name": "version", "valueString": "http://snomed.info/sct/449081005/version/20250510"},
            {"name": "code", "valueCode": "784430004"},
            {"name": "displayLanguage", "valueCode": "es"}
        ]
    });
    let answer = execute(
        &catalog.view(vec![], &params),
        "CodeSystem",
        "lookup",
        &params,
    )
    .unwrap();
    let desigs: Vec<(String, String, Option<String>)> = answer["parameter"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|p| p["name"] == "designation")
        .map(|p| {
            let parts = p["part"].as_array().unwrap();
            let lang = parts
                .iter()
                .find(|pt| pt["name"] == "language")
                .and_then(|pt| pt["valueCode"].as_str())
                .unwrap_or("")
                .to_owned();
            let val = parts
                .iter()
                .find(|pt| pt["name"] == "value")
                .and_then(|pt| pt["valueString"].as_str())
                .unwrap_or("")
                .to_owned();
            let status = parts
                .iter()
                .find(|pt| pt["name"] == "status")
                .and_then(|pt| pt["valueCode"].as_str())
                .map(str::to_owned);
            (lang, val, status)
        })
        .collect();
    assert_eq!(
        desigs,
        vec![
            (
                "en".into(),
                "Tuberculin purified protein derivative".into(),
                None
            ),
            (
                "es".into(),
                "derivado proteico purificado de tuberculina".into(),
                None
            ),
            (
                "en".into(),
                "Product containing tuberculin (clinical drug)".into(),
                None
            ),
            ("es".into(), "producto tuberculina (fármaco)".into(), None),
            (
                "es".into(),
                "producto tuberculina inactivo".into(),
                Some("inactive".into())
            ),
        ]
    );
}

#[test]
fn snomed_ecl_parent_or_self_of_lists_focus_first_then_parents_in_seq_order() {
    let dir = tempdir().unwrap();
    let db_path = dir.path().join("sct-es.db");
    build_snomed_es_fixture(&db_path);

    let catalog = Arc::new(
        Catalog::load(vec![db_path], vec![])
            .unwrap()
            .with_fhirsmith_expansion_order(true),
    );

    let expand = |offset: i64| {
        let params = json!({
            "resourceType": "Parameters",
            "parameter": [
                {
                    "name": "valueSet",
                    "resource": {
                        "resourceType": "ValueSet",
                        "url": "urn:test:ecl:parent-or-self",
                        "status": "active",
                        "compose": {
                            "include": [{
                                "system": "http://snomed.info/sct",
                                "filter": [{"property": "constraint", "op": "=", "value": ">>!703273002"}]
                            }]
                        }
                    }
                },
                {"name": "offset", "valueInteger": offset},
                {"name": "count", "valueInteger": 10}
            ]
        });
        let ans = execute(
            &catalog.view(vec![], &params),
            "ValueSet",
            "expand",
            &params,
        )
        .unwrap();
        ans["expansion"]["contains"]
            .as_array()
            .unwrap()
            .iter()
            .map(|c| c["code"].as_str().unwrap().to_owned())
            .collect::<Vec<_>>()
    };

    // Focus 703273002 first, then direct parents in link.seq order (404684003 seq=10, 703272007 seq=20)
    assert_eq!(expand(0), vec!["703273002", "404684003", "703272007"]);
    // Offset 1 skips focus and returns parents
    assert_eq!(expand(1), vec!["404684003", "703272007"]);
}

#[test]
fn snomed_lookup_deduplicates_multigroup_links_by_earliest_seq() {
    let dir = tempdir().unwrap();
    let db_path = dir.path().join("sct-es.db");
    build_snomed_es_fixture(&db_path);

    let catalog = Arc::new(
        Catalog::load(vec![db_path], vec![])
            .unwrap()
            .with_fhirsmith_expansion_order(true),
    );
    let params = json!({
        "resourceType": "Parameters",
        "parameter": [
            {"name": "system", "valueUri": "http://snomed.info/sct"},
            {"name": "code", "valueCode": "723583009"},
            {"name": "property", "valueCode": "*"}
        ]
    });
    let answer = execute(
        &catalog.view(vec![], &params),
        "CodeSystem",
        "lookup",
        &params,
    )
    .unwrap();
    let rel_props: Vec<(String, String)> = answer["parameter"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|p| p["name"] == "property")
        .filter_map(|p| {
            let parts = p["part"].as_array()?;
            let code = parts
                .iter()
                .find(|pt| pt["name"] == "code")
                .and_then(|pt| pt["valueCode"].as_str())?;
            if code != "246454002" && code != "363698007" {
                return None;
            }
            let val = parts
                .iter()
                .find(|pt| pt["name"] == "value")
                .and_then(|pt| pt["valueCode"].as_str())?;
            Some((code.to_owned(), val.to_owned()))
        })
        .collect();
    assert_eq!(
        rel_props,
        vec![
            ("246454002".into(), "255399007".into()),
            ("363698007".into(), "38199008".into()),
        ]
    );
}

#[test]
fn snomed_concept_in_preserves_written_order() {
    let dir = tempdir().unwrap();
    let db_path = dir.path().join("sct-es.db");
    build_snomed_es_fixture(&db_path);

    let catalog = Arc::new(
        Catalog::load(vec![db_path], vec![])
            .unwrap()
            .with_fhirsmith_expansion_order(true),
    );
    let params = json!({
        "resourceType": "Parameters",
        "parameter": [
            {
                "name": "valueSet",
                "resource": {
                    "resourceType": "ValueSet",
                    "url": "urn:test:sct:concept-in",
                    "status": "active",
                    "compose": {
                        "include": [{
                            "system": "http://snomed.info/sct",
                            "filter": [{"property": "concept", "op": "in", "value": "73211009,64572001,404684003"}]
                        }]
                    }
                }
            },
            {"name": "count", "valueInteger": 5}
        ]
    });
    let answer = execute(
        &catalog.view(vec![], &params),
        "ValueSet",
        "expand",
        &params,
    )
    .unwrap();
    let codes: Vec<&str> = answer["expansion"]["contains"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["code"].as_str().unwrap())
        .collect();
    assert_eq!(codes, vec!["73211009", "64572001", "404684003"]);
}
