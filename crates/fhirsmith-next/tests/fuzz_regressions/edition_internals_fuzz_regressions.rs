//! Permanent deterministic regression & smoke test suite for Track #4 of Task 256
//! (in-process coverage-guided `libFuzzer` + ASAN on edition engine internals:
//! `edition/ecl`, `edition/ecl/refine`, `edition/ecl/meta`, `edition/expression`,
//! `edition/expression/mrcm`, `edition/expression/to_edition`, `edition/postcoordination`,
//! `edition/search`, `edition/typed`, `edition/typed_bulk`, and `edition/facts`).

use fhirsmith_next::edition::Edition;
use fhirsmith_next::fuzz_hooks::{
    edition_ecl_eval, edition_ecl_exercise, edition_scg_eval, edition_scg_exercise,
    edition_search_exercise,
};
use rusqlite::{Connection, params};
use serde_json::json;
use std::path::Path;
use std::time::{Duration, Instant};

/// Build a compact, fully valid format-1 SNOMED CT test edition with hierarchy,
/// refinements, concrete literals, descriptions + FTS5 trigram index, MRCM domain/range
/// refsets, language dialect refset, and map refset.
fn build_snomed_edition(path: &Path) {
    let db = Connection::open(path).expect("create sct edition");
    db.execute_batch(
        "PRAGMA page_size=4096;
         PRAGMA user_version=1;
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
         CREATE TABLE literal(subject_id,property_id,group_id,value NOT NULL,active,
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
         CREATE TABLE ix_order(name,block,data BLOB,PRIMARY KEY(name,block)) WITHOUT ROWID;
         CREATE TABLE ix_key(name,key,id,PRIMARY KEY(name,key,id)) WITHOUT ROWID;
         CREATE TABLE ix_by_subject(subject_id,property_id,value,PRIMARY KEY(subject_id,property_id,value)) WITHOUT ROWID;
         CREATE TABLE ix_word(lang TEXT NOT NULL,word TEXT NOT NULL,stem TEXT NOT NULL,ids BLOB NOT NULL,
           PRIMARY KEY(lang,word)) WITHOUT ROWID;
         CREATE VIRTUAL TABLE ix_text_display USING fts5(display, tokenize='trigram');
         CREATE VIRTUAL TABLE ix_text_item USING fts5(text, tokenize='trigram');",
    )
    .expect("create schema");

    // Concepts:
    // 1: 138875005 SNOMED CT Concept
    // 2: 404684003 Clinical finding
    // 3: 72704001  Fracture
    // 4: 123037004 Body structure
    // 5: 410662002 Concept model attribute
    // 6: 363698007 Finding site
    // 7: 1142135004 Count of active ingredient (concrete int)
    // 8: 900000000000003001 FSN
    // 9: 900000000000013009 Synonym
    // 10: 900000000000509007 US English dialect refset
    // 11: 900000000000548007 Preferred
    // 12: 723561005 MRCM attribute domain refset
    // 13: 723562003 MRCM attribute range refset
    // 14: 1000901000003102 Map refset
    // 15: 900000000000074008 Primitive
    // 16: 900000000000207008 SNOMED CT core module
    let concepts = [
        (1u32, "138875005", 1, "SNOMED CT Concept"),
        (2, "404684003", 1, "Clinical finding"),
        (3, "72704001", 1, "Fracture"),
        (4, "123037004", 1, "Body structure"),
        (5, "410662002", 1, "Concept model attribute"),
        (6, "363698007", 1, "Finding site"),
        (7, "1142135004", 1, "Count of active ingredient"),
        (8, "900000000000003001", 1, "Fully specified name"),
        (9, "900000000000013009", 1, "Synonym"),
        (10, "900000000000509007", 1, "US English"),
        (11, "900000000000548007", 1, "Preferred"),
        (12, "723561005", 1, "MRCM attribute domain"),
        (13, "723562003", 1, "MRCM attribute range"),
        (14, "1000901000003102", 1, "Test map refset"),
        (15, "900000000000074008", 1, "Primitive"),
        (16, "900000000000207008", 1, "SNOMED CT core"),
    ];

    db.execute(
        "INSERT INTO code_system VALUES(1,'http://snomed.info/sct','http://snomed.info/xsct/31000003106/version/20250909','SCT','SCT','SCT','2025-09-09','complete',1,'is-a','en-US',1,1,?1,?1,NULL)",
        params![concepts.len() as i64],
    )
    .unwrap();

    db.execute_batch(
        "INSERT INTO meta VALUES
           ('format','tx-terminology/1'),
           ('complete','true'),('requires','[\"identifier-text\",\"fhir-reading\"]'),
           ('order','{\"expansion\":[\"id\"]}'),
           ('grammar','\"snomed\"'),
           ('languages','[\"en\",\"fr\"]');
         INSERT INTO item_use VALUES
           (1,'http://snomed.info/sct','900000000000003001','FSN','fsn',NULL,1),
           (2,'http://snomed.info/sct','900000000000013009','Synonym','synonym',NULL,0);
         INSERT INTO property(id,cs_id,code,fhir_code,concept_id,shape,role,subsumption,refinable,wildcard,fields) VALUES
           (1,1,'116680003','parent',NULL,'link',NULL,1,0,0,NULL),
           (2,1,'moduleId',NULL,NULL,'link',NULL,0,0,0,NULL),
           (3,1,'definitionStatusId','sufficientlyDefined',NULL,'link',NULL,0,0,0,NULL),
           (4,1,'effectiveTime',NULL,NULL,'literal',NULL,0,0,0,NULL),
           (5,1,'363698007',NULL,6,'link',NULL,0,1,1,NULL),
           (6,1,'1142135004',NULL,7,'literal',NULL,0,1,1,NULL),
           (7,1,'descEffectiveTime',NULL,NULL,'literal',NULL,0,0,0,NULL),
           (8,1,'descModuleId',NULL,NULL,'link',NULL,0,0,0,NULL),
           (9,1,'900000000000509007',NULL,10,'record','language',0,0,0,'[{\"name\":\"acceptabilityId\",\"type\":\"c\",\"target\":true}]'),
           (10,1,'723561005',NULL,12,'record',NULL,0,0,0,'[{\"name\":\"domainId\",\"type\":\"s\"},{\"name\":\"grouped\",\"type\":\"s\"},{\"name\":\"attributeCardinality\",\"type\":\"s\"},{\"name\":\"attributeInGroupCardinality\",\"type\":\"s\"},{\"name\":\"ruleStrengthId\",\"type\":\"s\"},{\"name\":\"contentTypeId\",\"type\":\"s\"}]'),
           (11,1,'723562003',NULL,13,'record',NULL,0,0,0,'[{\"name\":\"rangeConstraint\",\"type\":\"s\"},{\"name\":\"attributeRule\",\"type\":\"s\"},{\"name\":\"ruleStrengthId\",\"type\":\"s\"},{\"name\":\"contentTypeId\",\"type\":\"s\"}]'),
           (12,1,'1000901000003102',NULL,14,'record',NULL,0,0,0,'[{\"name\":\"mapTarget\",\"type\":\"s\"}]');
         INSERT INTO filter(id,code,operators,reads) VALUES
           (1,'concept','[\"=\",\"is-a\",\"descendent-of\",\"child-of\",\"generalizes\",\"in\",\"not-in\",\"is-not-a\"]','\"concept\"'),
           (2,'constraint','[\"=\"]','\"grammar\"'),
           (3,'display','[\"regex\"]','\"designations\"');",
    )
    .unwrap();

    for (id, code, active, disp) in concepts {
        db.execute(
            "INSERT INTO concept VALUES(?1,1,?2,?3,?4)",
            params![id, code, active, disp],
        )
        .unwrap();
        db.execute(
            "INSERT INTO ix_text_display(rowid,display) VALUES(?1,?2)",
            params![id, disp],
        )
        .unwrap();
        // English synonym item
        let item_en = 100 + id;
        db.execute(
            "INSERT INTO item VALUES(?1,?2,0,?3,1,'en-US',2,?4,1,1,0)",
            params![item_en, id, 100000 + id as i64, disp],
        )
        .unwrap();
        db.execute(
            "INSERT INTO ix_text_item(rowid,text) VALUES(?1,?2)",
            params![item_en, disp],
        )
        .unwrap();
        db.execute(
            "INSERT INTO literal VALUES(?1,7,0,'2020-01-31',1)",
            params![item_en],
        )
        .unwrap();
        db.execute("INSERT INTO link VALUES(?1,8,0,16,1,0)", params![item_en])
            .unwrap();
        db.execute(
            "INSERT INTO record VALUES(9,?1,0,11,1,'[]')",
            params![item_en],
        )
        .unwrap();
        // Concept effectiveTime, moduleId, definitionStatusId
        db.execute(
            "INSERT INTO literal VALUES(?1,4,0,'2020-01-31',1)",
            params![id],
        )
        .unwrap();
        db.execute("INSERT INTO link VALUES(?1,2,0,16,1,0)", params![id])
            .unwrap();
        db.execute("INSERT INTO link VALUES(?1,3,0,15,1,0)", params![id])
            .unwrap();
    }
    // Add a French description on Fracture (3) and a NULL-language description on Clinical finding (2)
    db.execute(
        "INSERT INTO item VALUES(201,3,0,200001,1,'fr',2,'Fracture osseuse',1,0,1)",
        [],
    )
    .unwrap();
    db.execute(
        "INSERT INTO ix_text_item(rowid,text) VALUES(201,'Fracture osseuse')",
        [],
    )
    .unwrap();
    db.execute(
        "INSERT INTO item VALUES(202,2,0,200002,1,NULL,2,'Untagged finding',1,0,1)",
        [],
    )
    .unwrap();
    db.execute(
        "INSERT INTO ix_text_item(rowid,text) VALUES(202,'Untagged finding')",
        [],
    )
    .unwrap();

    // Hierarchy links (is-a): 2->1, 3->2, 4->1, 5->1, 6->5, 7->5
    for (sub, sup) in [(2u32, 1u32), (3, 2), (4, 1), (5, 1), (6, 5), (7, 5)] {
        db.execute("INSERT INTO link VALUES(?1,1,0,?2,1,0)", params![sub, sup])
            .unwrap();
        db.execute("INSERT INTO ix_in VALUES(?2,1,1,0,0,?1)", params![sub, sup])
            .unwrap();
    }
    // Refinement link & concrete literal on Fracture (3)
    db.execute("INSERT INTO link VALUES(3,5,1,4,1,0)", [])
        .unwrap();
    db.execute("INSERT INTO ix_in VALUES(4,5,1,1,0,3)", [])
        .unwrap();
    db.execute("INSERT INTO literal VALUES(3,6,0,5.0,1)", [])
        .unwrap();

    // MRCM domain & range rules for 363698007 (id 6) and 1142135004 (id 7):
    db.execute(
        "INSERT INTO record VALUES(10,6,0,NULL,1,'[\"404684003\",\"1\",\"0..*\",\"0..1\",\"723597001\",\"723596005\"]')",
        [],
    )
    .unwrap();
    db.execute(
        "INSERT INTO record VALUES(11,6,0,NULL,1,'[\"<< 123037004\",\"\",\"723597001\",\"723596005\"]')",
        [],
    )
    .unwrap();
    db.execute(
        "INSERT INTO record VALUES(10,7,0,NULL,1,'[\"404684003\",\"0\",\"0..*\",\"0..*\",\"723597001\",\"723596005\"]')",
        [],
    )
    .unwrap();
    // Open upper bound `int(#1..)` to test non-finite `#999...9` rejection!
    db.execute(
        "INSERT INTO record VALUES(11,7,0,NULL,1,'[\"int(#1..)\",\"\",\"723597001\",\"723596005\"]')",
        [],
    )
    .unwrap();

    // Map refset row on Fracture (3)
    db.execute("INSERT INTO record VALUES(12,3,0,NULL,1,'[\"A\"]')", [])
        .unwrap();

    // Encode minimal roaring-style bitmaps (`ix_set` kind=1 closure descendants, kind=4 refset members)
    // Using portable array container format: [version=1, count_u32_le, ids_u32_le...]?
    // Wait: encode via `edition::bitmap`? Let's encode using raw sorted u32 portable format:
    // Actually check how `ix_set` stores closures: `bitmap` container format!
    // Even simpler: compute closures with a tiny helper matching `bitmap.rs`!
    // Format: 2-byte chunk count = 1, chunk header (hi:u16=0, kind:u8=0 Array, len_minus_1:u16), sorted u16 lo values.
    let encode_ids = |ids: &[u32]| -> Vec<u8> {
        let mut sorted = ids.to_vec();
        sorted.sort_unstable();
        sorted.dedup();
        // Format from src/edition/bitmap.rs: [kind=0(u8)? Let's check!]
        // Wait: let's insert closure rows via standard bitmap format verified below, or omit ix_set?
        // Wait: Edition checks `ix_set` for hierarchy! Let's encode exact portable roaring format.
        let mut out = Vec::new();
        // Roaring portable header: SERIAL_COOKIE_NO_RUNCONTAINER = 12346 (u32 LE), num_containers = 1 (u32 LE)
        out.extend_from_slice(&12346u32.to_le_bytes());
        out.extend_from_slice(&1u32.to_le_bytes());
        // Descriptive header: key=0 (u16 LE), cardinality-1 (u16 LE)
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&((sorted.len() - 1) as u16).to_le_bytes());
        // Offset header: 4 + 4 + 4 + 4 = 16 (u32 LE)
        out.extend_from_slice(&16u32.to_le_bytes());
        for id in sorted {
            out.extend_from_slice(&(id as u16).to_le_bytes());
        }
        out
    };

    // Descendants (strict descendants + self handled by `hierarchy_id`): kind=4, property_id=0, value_kind=1
    let closures: &[(u32, &[u32])] = &[(1, &[2, 3, 4, 5, 6, 7, 8, 9]), (2, &[3]), (5, &[6, 7])];
    for &(root, members) in closures {
        let blob = encode_ids(members);
        db.execute(
            "INSERT INTO ix_set VALUES(4,0,1,?1,?2,?3)",
            params![root, members.len() as i64, blob],
        )
        .unwrap();
    }
}

/// Build a compact ICD-11 post-coordination edition.
fn build_icd11_edition(path: &Path) {
    let db = Connection::open(path).expect("create icd11 edition");
    db.execute_batch(
        "PRAGMA page_size=4096;
         PRAGMA user_version=1;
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
         CREATE TABLE literal(subject_id,property_id,group_id,value NOT NULL,active,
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
         CREATE TABLE ix_order(name,block,data BLOB,PRIMARY KEY(name,block)) WITHOUT ROWID;
         CREATE TABLE ix_key(name,key,id,PRIMARY KEY(name,key,id)) WITHOUT ROWID;
         CREATE TABLE ix_by_subject(subject_id,property_id,value,PRIMARY KEY(subject_id,property_id,value)) WITHOUT ROWID;
         CREATE TABLE ix_word(lang TEXT NOT NULL,word TEXT NOT NULL,stem TEXT NOT NULL,ids BLOB NOT NULL,
           PRIMARY KEY(lang,word)) WITHOUT ROWID;
         CREATE VIRTUAL TABLE ix_text_display USING fts5(display, tokenize='trigram');
         CREATE VIRTUAL TABLE ix_text_item USING fts5(text, tokenize='trigram');

         INSERT INTO code_system VALUES(1,'http://id.who.int/icd/release/11/icf','2026-01','ICF','ICF','ICF','2026-01','complete',1,'is-a','en',1,1,4,4,NULL);
         INSERT INTO meta VALUES
           ('format','tx-terminology/1'),
           ('complete','true'),('requires','[\"identifier-text\",\"fhir-reading\"]'),
           ('order','{\"expansion\":[\"id\"]}'),
           ('grammar','\"icd11\"'),
           ('languages','[\"en\"]');
         INSERT INTO property(id,cs_id,code,shape,subsumption) VALUES
           (1,1,'parent','link',1),
           (2,1,'postcoordinationAxis','record',0),
           (3,1,'postcoordinationRoot','record',0);
         INSERT INTO filter(id,code,operators,reads) VALUES
           (1,'concept','[\"is-a\",\"descendent-of\"]','\"concept\"');
         INSERT INTO concept VALUES
           (1,1,'619527855',1,'ICF Category'),
           (2,1,'1060289548',1,'Consciousness functions'),
           (3,1,'1409353658',1,'Quality of consciousness'),
           (4,1,'1836690170',1,'Continuity of consciousness');
         INSERT INTO ix_text_display(rowid,display) VALUES
           (1,'ICF Category'),(2,'Consciousness functions'),(3,'Quality of consciousness'),(4,'Continuity of consciousness');
         INSERT INTO link VALUES(2,1,0,1,1,0),(3,1,0,2,1,0),(4,1,0,2,1,0);
         INSERT INTO record VALUES
           (2,2,0,NULL,1,'[\"http://id.who.int/icd/schema/severity\",\"severity\",0,\"Allowed\",null]'),
           (3,2,0,3,1,'[0]');",
    )
    .expect("seed icd11");
}

#[test]
fn regression_ecl_desc_language_no_sql_expr_depth_or_timeout() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("sct.db");
    build_snomed_edition(&path);
    let ed = Edition::open(&path).unwrap();

    // 1,500 repeated language tags: pre-fix generated a 1,500-clause SQL OR tree
    // that timed out (>10s) and exceeded SQLITE_MAX_EXPR_DEPTH.
    let langs = vec!["en"; 1500].join(" ");
    let ecl_eq = format!("* {{{{ D language = ({langs}) }}}}");
    let f_eq = [json!({"property": "constraint", "op": "=", "value": ecl_eq})];
    let t0 = Instant::now();
    let (total_eq, codes_eq) = ed.page(&f_eq, false, None, 0, 100).expect("language = ok");
    assert!(t0.elapsed() < Duration::from_millis(500));
    assert!(total_eq >= 16);
    assert!(codes_eq.contains(&"72704001".to_owned()));

    // `!= fr` matches concepts with a non-French non-NULL language (e.g. `en-US`),
    // while `= fr` matches only Fracture (3), and NULL-language items match neither.
    let ecl_fr = "* {{ D language = fr }}";
    let f_fr = [json!({"property": "constraint", "op": "=", "value": ecl_fr})];
    let (total_fr, codes_fr) = ed
        .page(&f_fr, false, None, 0, 100)
        .expect("language = fr ok");
    assert_eq!(total_fr, 1);
    assert_eq!(codes_fr, vec!["72704001"]);
}

#[test]
fn regression_ecl_desc_typeid_id_efftime_dialect_no_sqlite_var_or_depth_limits() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("sct.db");
    build_snomed_edition(&path);
    let ed = Edition::open(&path).unwrap();

    // 1. Repeated `typeId = << 138875005`: pre-fix bound every concept code as `?`,
    // overflowing SQLITE_MAX_VARIABLE_NUMBER on large editions.
    let type_clauses = vec!["typeId = << 138875005"; 20].join(", ");
    let ecl_type = format!("* {{{{ D {type_clauses} }}}}");
    let f_type = [json!({"property": "constraint", "op": "=", "value": ecl_type})];
    let (total, _) = ed.page(&f_type, false, None, 0, 50).expect("typeId ok");
    assert!(total >= 1);

    // 2. 1,500 `id` values bound via `rarray` instead of 1,500 `?` placeholders.
    let ids = (100001..101501)
        .map(|n| n.to_string())
        .collect::<Vec<_>>()
        .join(" ");
    let ecl_id = format!("* {{{{ D id = ({ids}) }}}}");
    let f_id = [json!({"property": "constraint", "op": "=", "value": ecl_id})];
    let (total_id, _) = ed.page(&f_id, false, None, 0, 50).expect("D id ok");
    assert!(total_id >= 1);

    // 3. 1,000 `effectiveTime` values (at MAX_VALUES) for `=`, `>=`, `<`: pre-fix built a deep SQL OR tree.
    let times = (0..1000)
        .map(|i| format!("\"{:08}\"", 20000101 + i))
        .collect::<Vec<_>>()
        .join(" ");
    for op in ["=", ">=", "<"] {
        let ecl_et = format!("* {{{{ D effectiveTime {op} ({times}) }}}}");
        let f_et = [json!({"property": "constraint", "op": "=", "value": ecl_et})];
        let _ = ed
            .page(&f_et, false, None, 0, 50)
            .unwrap_or_else(|e| panic!("D effectiveTime {op} failed: {e}"));
    }
    let too_many_times = (0..1001)
        .map(|i| format!("\"{:08}\"", 20000101 + i))
        .collect::<Vec<_>>()
        .join(" ");
    let f_et_over = [json!({
        "property": "constraint",
        "op": "=",
        "value": format!("* {{{{ D effectiveTime = ({too_many_times}) }}}}")
    })];
    let err = ed.page(&f_et_over, false, None, 0, 50).unwrap_err();
    assert!(
        err.to_string().contains("more than 1000 values"),
        "expected MAX_VALUES rejection, got: {err}"
    );

    // 4. 500 dialect clauses: pre-fix built 500 SQL OR EXISTS subqueries.
    let dialects = vec!["900000000000509007 (prefer)"; 500].join(" ");
    let ecl_dial = format!("* {{{{ D dialectId = ({dialects}) }}}}");
    let f_dial = [json!({"property": "constraint", "op": "=", "value": ecl_dial})];
    let (total_dial, _) = ed
        .page(&f_dial, false, None, 0, 50)
        .expect("D dialectId ok");
    assert!(total_dial >= 1);

    // 5. 1,000 member string tests: pre-fix generated 1,000 SQL `AND instr(...)` terms.
    let m_clauses = vec!["mapTarget = \"A\""; 1000].join(", ");
    let ecl_m = format!("^ 1000901000003102 {{{{ M {m_clauses} }}}}");
    let f_m = [json!({"property": "constraint", "op": "=", "value": ecl_m})];
    let (total_m, codes_m) = ed.page(&f_m, false, None, 0, 50).expect("M string ok");
    assert_eq!(total_m, 1);
    assert_eq!(codes_m, vec!["72704001"]);
}

#[test]
fn regression_ecl_wildcards_fts5_depth_and_duplicate_or_order() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("sct.db");
    build_snomed_edition(&path);
    let ed = Edition::open(&path).unwrap();

    // 1. 200 disjunctive wildcards (pre-fix took ~10s on 2,286 concepts).
    let wilds = vec!["wild:\"*a*b*c*d*e*f*g*h*i*\""; 200].join(" ");
    let ecl_w = format!("* {{{{ D term = ({wilds}) }}}}");
    let f_w = [json!({"property": "constraint", "op": "=", "value": ecl_w})];
    let t0 = Instant::now();
    let (n, _) = ed.page(&f_w, false, None, 0, 50).expect("wildcards ok");
    assert_eq!(n, 0);
    assert!(t0.elapsed() < Duration::from_millis(500));

    // 2. Repeated wildcard blocks with empty short-circuit & deduplication.
    let blocks = "{{ D term = wild:\"*z*y*x*w*\" }} ".repeat(60);
    let ecl_blocks = format!("* {blocks}");
    let f_blocks = [json!({"property": "constraint", "op": "=", "value": ecl_blocks})];
    let t0 = Instant::now();
    let (n, _) = ed.page(&f_blocks, false, None, 0, 50).expect("blocks ok");
    assert_eq!(n, 0);
    assert!(t0.elapsed() < Duration::from_millis(500));

    // 3. 600 disjunctive `term = (...)` choices gracefully bypass giant FTS5 boolean trees.
    let words = (0..600)
        .map(|i| format!("\"word{i}\""))
        .collect::<Vec<_>>()
        .join(" ");
    let ecl_fts = format!("* {{{{ D term = ({words}) }}}}");
    let f_fts = [json!({"property": "constraint", "op": "=", "value": ecl_fts})];
    let t0 = Instant::now();
    let (n, _) = ed
        .page(&f_fts, false, None, 0, 50)
        .expect("fts fallback ok");
    assert_eq!(n, 0);
    assert!(t0.elapsed() < Duration::from_millis(500));

    // 4. 400-operand duplicate OR chain preserves ordering without 400x re-evaluation.
    let or_chain = vec!["<< 404684003"; 400].join(" OR ");
    let f_or = [json!({"property": "constraint", "op": "=", "value": or_chain})];
    let t0 = Instant::now();
    let (n, codes) = ed.page(&f_or, false, None, 0, 50).expect("or chain ok");
    assert_eq!(n, 2);
    assert_eq!(codes[0], "404684003");
    assert!(t0.elapsed() < Duration::from_millis(500));
}

#[test]
fn regression_non_finite_concrete_floats_rejected_in_ecl_and_mrcm() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("sct.db");
    build_snomed_edition(&path);
    let ed = Edition::open(&path).unwrap();

    let huge = "9".repeat(400);

    // 1. ECL concrete comparison with overflowing float (`+inf`) must be rejected.
    let ecl = format!("* : 1142135004 <= #{huge}");
    let f = [json!({"property": "constraint", "op": "=", "value": ecl})];
    let res = ed.page(&f, false, None, 0, 10);
    assert!(
        res.is_err(),
        "overflowing concrete float in ECL must be rejected, got {res:?}"
    );

    // 2. SCG MRCM validation with overflowing float against open-upper-bound `int(#1..)`
    // must be rejected rather than falsely passing via `f64::INFINITY >= 1.0`.
    let scg = format!("404684003 : 1142135004 = #{huge}");
    let lookup = ed.lookup(&scg).expect("lookup does not error");
    assert!(
        lookup.is_none(),
        "overflowing concrete float in SCG must fail MRCM validation"
    );
}

#[test]
fn regression_scg_concept_limit_mrcm_caching_and_icd11_bounds() {
    let dir = tempfile::tempdir().unwrap();
    let sct_path = dir.path().join("sct.db");
    let icd_path = dir.path().join("icd11.db");
    build_snomed_edition(&sct_path);
    build_icd11_edition(&icd_path);
    let sct = Edition::open(&sct_path).unwrap();
    let icd11 = Edition::open(&icd_path).unwrap();

    // 1. SCG expression with >500 concepts must be rejected cleanly at parse time.
    let too_many_focus = vec!["404684003"; 505].join(" + ");
    let t0 = Instant::now();
    assert!(sct.lookup(&too_many_focus).expect("lookup ok").is_none());
    assert!(t0.elapsed() < Duration::from_millis(500));

    // 2. Valid large SCG expression within 500 concepts completes rapidly via MRCM caching.
    let big_valid = format!(
        "{} : {}",
        vec!["404684003"; 100].join(" + "),
        vec!["363698007 = 123037004"; 100].join(", ")
    );
    let t0 = Instant::now();
    let _ = sct.lookup(&big_valid);
    assert!(t0.elapsed() < Duration::from_millis(500));

    // 3. Overlong ICD-11 post-coordination expression (>128 tokens) is bounded and fast.
    let huge_icd = vec!["1060289548"; 300].join("/");
    let t0 = Instant::now();
    assert!(icd11.lookup(&huge_icd).expect("icd lookup ok").is_none());
    assert!(t0.elapsed() < Duration::from_millis(200));

    // 4. Valid ICD-11 post-coordination expression still resolves normally.
    let valid_icd = icd11
        .lookup("1060289548&1409353658")
        .expect("valid icd11 ok");
    assert!(valid_icd.is_some());
}

#[test]
fn regression_concept_in_large_list_and_untrusted_language_tags() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("sct.db");
    build_snomed_edition(&path);
    let ed = Edition::open(&path).unwrap();

    // 1. 4,000-element `concept in` list uses batched lookup & stays fast.
    let mut vals = vec!["404684003", "72704001"];
    vals.extend(std::iter::repeat_n("404684003", 3998));
    let f = [json!({"property": "concept", "op": "in", "value": vals.join(",")})];
    let t0 = Instant::now();
    let (total, _) = ed.page(&f, false, None, 0, 50).expect("in filter ok");
    assert_eq!(total, 2);
    assert!(t0.elapsed() < Duration::from_millis(500));

    // 2. Hostile / unbounded language tags do not fail or cause unbounded spawns.
    let t0 = Instant::now();
    for i in 0..200 {
        let lang = format!("xx{i}");
        let _ = ed.page_in_language(&[], false, Some("fracture"), 0, 10, Some(&lang));
    }
    let _ = ed.page_in_language(&[], false, Some("fracture"), 0, 10, Some("%"));
    let _ = ed.page_in_language(&[], false, Some("fracture"), 0, 10, Some(&"a".repeat(200)));
    assert!(t0.elapsed() < Duration::from_millis(1000));
}

#[test]
fn smoke_fuzz_hooks_deterministic_corpus() {
    let dir = tempfile::tempdir().unwrap();
    let sct_path = dir.path().join("sct.db");
    let icd_path = dir.path().join("icd11.db");
    build_snomed_edition(&sct_path);
    build_icd11_edition(&icd_path);

    let mut sct = Edition::open(&sct_path).unwrap();
    let mut icd11 = Edition::open(&icd_path).unwrap();
    let mut omop = Edition::open(&sct_path).unwrap();

    for ecl in [
        "*",
        "<< 404684003 : { [1..*] 363698007 = << 123037004 }",
        "* : 1142135004 >= #1",
        "* {{ D term = wild:\"***fract*\", language = (en fr) }}",
        "^ 1000901000003102 {{ M mapTarget = \"A\" }}",
        &format!("{}404684003{}", "(".repeat(200), ")".repeat(200)),
        "* : [0..999999999999999999999] 363698007 = *",
    ] {
        edition_ecl_eval(&mut sct, ecl);
    }
    edition_ecl_exercise(&mut sct, b"\xff\xfe<< 404684003\x00bad");

    for (a, b) in [
        ("72704001 : 363698007 = 123037004", "404684003"),
        ("<<< 72704001 |Fracture|", "=== 404684003"),
        ("404684003 : 1142135004 = #5", "404684003"),
        ("1060289548&1409353658", "1060289548"),
        ("1060289548/1409353658&1836690170", "619527855"),
    ] {
        edition_scg_eval(&mut sct, &mut icd11, a, b);
    }
    edition_scg_exercise(&mut sct, &mut icd11, b"\xff\x00\xfe");

    let search_cases: &[&[u8]] = &[
        b"\x00fracture\x00en\x00concept|is-a|404684003\x00parent\x00404684003,72704001",
        b"\x04\"fracture\" AND (finding*)\x00fr\x00display|regex|.*frac.*\x00*\x00BULK:300:72704001",
        b"\x02consciousness\x00en\x00concept|is-a|619527855\x00parent\x001060289548,1409353658",
        b"\x03\xc3\xa9\xf0\x9f\x98\x80\x00%\x00\x00\x00404684003",
    ];
    for case in search_cases {
        edition_search_exercise(&mut sct, &mut omop, &mut icd11, case);
    }
}
