//! Task 244 Seed 1 SNOMED ECL & SCG adversarial parity regressions:
//! 1. ECL `{{ + HISTORY-* }}` ordering preserves base focus-first + stored-rank order before
//!    added inactive historical concepts even when `fhirsmith_expansion_order` is off and
//!    above the 4,096 concept threshold (`advg-r4-00027`, stress `(<< 73211009 {{ + HISTORY-MIN }})
//!    MINUS (<< 44054006 {{ + HISTORY-MIN }})`).
//! 2. SCG `|term|` validation runs inside `check_concept` before MRCM domain/range/cardinality
//!    checks, reporting the exact `SnomedExpressionParser` UTF-16 `start` offset and ordered
//!    active FSN/synonym term list (`advg-r4-00037/00039/00040/00050/00059/00063/00064`,
//!    `advg-r5-00037/00039/00042/00049/00062`).
//! 3. `$subsumes` validates `codeA` completely (grammar + `|term|` + MRCM) before `codeB`
//!    (`advg-r4-00055`, `advg-r5-00065`).
//! 4. Guardrail: ECL cardinality `[5..2]` (`max < min`) remains rejected as HTTP 400
//!    `INVALID_ECL` per SNOMED CT ECL 2.2 spec (`advg-r5-00034` is an upstream JS bug in
//!    `tx/sct/ecl.js` `parseCardinality`).
use crate::common::synthetic_snomed;
use fhirsmith_next::{Catalog, engine::execute};
use rusqlite::{Connection, params};
use serde_json::{Value, json};
use std::sync::Arc;
use tempfile::tempdir;

const SCT: &str = "http://snomed.info/sct";

fn params_of(parts: Vec<Value>) -> Value {
    json!({"resourceType": "Parameters", "parameter": parts})
}

fn p(name: &str, kind: &str, value: impl Into<Value>) -> Value {
    json!({"name": name, kind: value.into()})
}

fn run_ok(catalog: &Arc<Catalog>, resource: &str, op: &str, parts: Vec<Value>) -> Value {
    let body = params_of(parts);
    let view = catalog.view(vec![], &body);
    execute(&view, resource, op, &body).unwrap()
}

fn run_err(catalog: &Arc<Catalog>, resource: &str, op: &str, parts: Vec<Value>) -> (u16, Value) {
    let body = params_of(parts);
    let view = catalog.view(vec![], &body);
    let err = execute(&view, resource, op, &body).unwrap_err();
    let status = err.status;
    let oo = err.outcome();
    (status, oo)
}

fn build_snomed_scg_ecl_fixture(path: &std::path::Path) {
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

    let version = "http://snomed.info/sct/900000000000207008/version/20260701";
    let resource = json!({
        "resourceType": "CodeSystem",
        "id": "sct",
        "url": SCT,
        "version": version,
        "name": "SNOMED_CT",
        "title": "SNOMED CT",
        "status": "active",
        "content": "complete",
        "compositional": true,
        "hierarchyMeaning": "is-a"
    })
    .to_string();

    // Concepts (active ids 1..=15, inactive id 16):
    // 1: 138875005 SNOMED CT Concept
    // 2: 404684003 Clinical finding
    // 3: 73211009  Diabetes mellitus (child of 404684003)
    // 4: 44054006  Type 2 diabetes mellitus (child of 73211009)
    // 5: 190330002 Type 1 diabetes mellitus (child of 73211009, high SCTID)
    // 6: 2751001   Fibrocalculous pancreatic diabetes (child of 73211009, low SCTID!)
    // 7: 123037004 Body structure
    // 8: 410662002 Concept model attribute
    // 9: 363698007 Finding site (attribute)
    // 10: 1142142004 Has pack size (attribute)
    // 11: 723561005 MRCM attribute domain refset
    // 12: 723562003 MRCM attribute range refset
    // 13: 900000000000522004 Historical association refset root
    // 14: 900000000000527005 SAME AS association refset (child of 900000000000522004)
    // 15: 781405001 Medicinal product package
    // 16: 1000000   Retired diabetes concept (INACTIVE, lowest SCTID! associated via SAME AS -> 73211009)
    let concepts: Vec<(u32, &str, i32, &str)> = vec![
        (1, "138875005", 1, "SNOMED CT Concept"),
        (2, "404684003", 1, "Clinical finding"),
        (3, "73211009", 1, "Diabetes mellitus"),
        (4, "44054006", 1, "Type 2 diabetes mellitus"),
        (5, "190330002", 1, "Type 1 diabetes mellitus"),
        (6, "2751001", 1, "Fibrocalculous pancreatic diabetes"),
        (7, "123037004", 1, "Body structure"),
        (8, "410662002", 1, "Concept model attribute"),
        (9, "363698007", 1, "Finding site"),
        (10, "1142142004", 1, "Has pack size"),
        (11, "723561005", 1, "MRCM attribute domain reference set"),
        (12, "723562003", 1, "MRCM attribute range reference set"),
        (
            13,
            "900000000000522004",
            1,
            "Historical association reference set",
        ),
        (
            14,
            "900000000000527005",
            1,
            "SAME AS association reference set",
        ),
        (15, "781405001", 1, "Medicinal product package"),
        (16, "1000000", 0, "Retired diabetes concept"),
    ];
    let total = concepts.len() as i64;
    let active = concepts.iter().filter(|c| c.2 == 1).count() as i64;

    db.execute(
        "INSERT INTO code_system VALUES(1,?,?,'SNOMED_CT','SNOMED CT',NULL,'2026-07-01','complete',1,'is-a','en',1,1,?,?,?)",
        params![SCT, version, total, active, resource],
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
        (
            "compatibility",
            r#"{"generalizesLeavesOutFocus":true,"wholeSystemIncludeActiveOnly":true,"isAListsFocusFirst":true,"lookupOmitsTextDefinitions":true,"expansionDeclaresProperties":false,"expansionNeverNests":true}"#,
        ),
    ] {
        db.execute("INSERT INTO meta VALUES(?,?)", params![k, v])
            .unwrap();
    }

    for &(id, code, act, disp) in &concepts {
        db.execute(
            "INSERT INTO concept VALUES(?,1,?,?,?)",
            params![id, code, act, disp],
        )
        .unwrap();
    }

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
    db.execute(
        "INSERT INTO item_use VALUES(3,'http://snomed.info/sct','900000000000550004','Definition',NULL,NULL,NULL)",
        [],
    )
    .unwrap();

    // Descriptions in explicit item.id order (note: text definitions must NOT be listed as valid terms).
    for (id, cid, use_id, text, act) in [
        (101, 2, 2, "Clinical finding", 1),
        (102, 2, 1, "Clinical finding (finding)", 1),
        (103, 3, 2, "Diabetes mellitus", 1),
        (104, 3, 2, "DM - Diabetes mellitus", 1),
        (105, 3, 1, "Diabetes mellitus (disorder)", 1),
        (106, 3, 3, "A text definition not valid in SCG", 1),
        (107, 3, 2, "Inactive synonym", 0),
        (108, 4, 2, "Type 2 diabetes mellitus", 1),
        (109, 4, 1, "Diabetes mellitus type 2 (disorder)", 1),
        (110, 7, 2, "Body structure", 1),
        (111, 7, 1, "Body structure (body structure)", 1),
        (112, 8, 2, "Concept model attribute", 1),
        (113, 9, 2, "Finding site", 1),
        (114, 9, 1, "Finding site (attribute)", 1),
        (115, 10, 2, "Has pack size", 1),
        (116, 10, 1, "Has pack size (attribute)", 1),
        (117, 15, 1, "Medicinal product package (product)", 1),
    ] {
        db.execute(
            "INSERT INTO item VALUES(?,?,0,?,1,'en',?,?,?,0,0)",
            params![id, cid, id * 10, use_id, text, act],
        )
        .unwrap();
    }

    // Properties: 1=116680003 (is-a), 2=363698007 (Finding site), 3=1142142004 (Has pack size),
    // 4=723561005 (MRCM domain record), 5=723562003 (MRCM range record), 6=900000000000527005 (SAME AS record)
    db.execute(
        "INSERT INTO property(id,cs_id,code,shape,subsumption,refinable,by_target) VALUES(1,1,'116680003','link',1,1,1)",
        [],
    )
    .unwrap();
    db.execute(
        "INSERT INTO property(id,cs_id,code,shape,subsumption,refinable,by_target) VALUES(2,1,'363698007','link',0,1,1)",
        [],
    )
    .unwrap();
    db.execute(
        "INSERT INTO property(id,cs_id,code,shape,subsumption,refinable,by_target) VALUES(3,1,'1142142004','literal',0,1,0)",
        [],
    )
    .unwrap();
    let domain_fields = r#"[{"name":"domainId","type":"c"},{"name":"grouped","type":"s"},{"name":"attributeCardinality","type":"s"},{"name":"attributeInGroupCardinality","type":"s"},{"name":"ruleStrengthId","type":"c"},{"name":"contentTypeId","type":"c"}]"#;
    db.execute(
        "INSERT INTO property(id,cs_id,code,concept_id,shape,fields) VALUES(4,1,'723561005',11,'record',?)",
        params![domain_fields],
    )
    .unwrap();
    let range_fields = r#"[{"name":"rangeConstraint","type":"s"},{"name":"attributeRule","type":"s"},{"name":"ruleStrengthId","type":"c"},{"name":"contentTypeId","type":"c"}]"#;
    db.execute(
        "INSERT INTO property(id,cs_id,code,concept_id,shape,fields) VALUES(5,1,'723562003',12,'record',?)",
        params![range_fields],
    )
    .unwrap();
    let assoc_fields = r#"[{"name":"targetComponentId","type":"c","target":true}]"#;
    db.execute(
        "INSERT INTO property(id,cs_id,code,concept_id,shape,fields) VALUES(6,1,'900000000000527005',14,'record',?)",
        params![assoc_fields],
    )
    .unwrap();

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

    // is-a hierarchy links
    let isa = [
        (2u32, 1u32),
        (3, 2),
        (4, 3),
        (5, 3),
        (6, 3),
        (7, 1),
        (8, 1),
        (9, 8),
        (10, 8),
        (14, 13),
        (15, 1),
    ];
    for (seq, &(s, t)) in isa.iter().enumerate() {
        db.execute(
            "INSERT INTO link VALUES(?,1,0,?,1,?)",
            params![s, t, seq as i64],
        )
        .unwrap();
        db.execute(
            "INSERT INTO ix_in VALUES(?,1,1,0,?,?)",
            params![t, seq as i64, s],
        )
        .unwrap();
    }

    // Descendant closure bitmaps (kind=4, property_id=0)
    let mut children: std::collections::HashMap<u32, Vec<u32>> = Default::default();
    for &(s, t) in &isa {
        children.entry(t).or_default().push(s);
    }
    let encode_list = |ids: &[u32]| -> Vec<u8> {
        let mut buf = Vec::new();
        buf.push(1u8); // array container format? Wait: use roaring via simple run/array format?
        // Actually check bitmap format — let's insert via raw roaring or just skip ix_set if hierarchy falls back?
        // Wait: ecl::hierarchy uses ed.posting(4, 0, &id) for `<<`. Let's encode roaring array container!
        buf.clear();
        // Roaring serial format: cookie 12346 (u32 LE), container count 1 (u32 LE),
        // key=0 (u16 LE), card-1 (u16 LE), offset=16 (u32 LE), then u16 LE values.
        buf.extend_from_slice(&12346u32.to_le_bytes());
        buf.extend_from_slice(&1u32.to_le_bytes());
        buf.extend_from_slice(&0u16.to_le_bytes());
        buf.extend_from_slice(&((ids.len() - 1) as u16).to_le_bytes());
        buf.extend_from_slice(&16u32.to_le_bytes());
        for &id in ids {
            buf.extend_from_slice(&(id as u16).to_le_bytes());
        }
        buf
    };
    for &(root, _, _, _) in &concepts {
        let mut desc = vec![];
        let mut stack = children.get(&root).cloned().unwrap_or_default();
        while let Some(x) = stack.pop() {
            if !desc.contains(&x) {
                desc.push(x);
                if let Some(ch) = children.get(&x) {
                    stack.extend(ch);
                }
            }
        }
        desc.sort_unstable();
        if !desc.is_empty() {
            db.execute(
                "INSERT INTO ix_set VALUES(4,0,1,?,?,?)",
                params![root as i64, desc.len() as i64, encode_list(&desc)],
            )
            .unwrap();
        }
    }

    // MRCM rules:
    // Finding site (9): domain = Clinical finding (2), grouped = 1, card = 0..*, inGroup = 0..1, range = << 123037004
    db.execute(
        "INSERT INTO record VALUES(4,9,1,NULL,1,?)",
        params![r#"["404684003","1","0..*","0..1","723597001","723596005"]"#],
    )
    .unwrap();
    db.execute(
        "INSERT INTO record VALUES(5,9,1,NULL,1,?)",
        params![r#"["<< 123037004 |Body structure (body structure)|","","723597001","723596005"]"#],
    )
    .unwrap();
    // Has pack size (10): domain = Medicinal product package (15), grouped = 0, card = 0..1, inGroup = 0..0, range = str
    db.execute(
        "INSERT INTO record VALUES(4,10,1,NULL,1,?)",
        params![r#"["781405001","0","0..1","0..0","723597001","723596005"]"#],
    )
    .unwrap();
    db.execute(
        "INSERT INTO record VALUES(5,10,1,NULL,1,?)",
        params![r#"["str()","","723597001","723596005"]"#],
    )
    .unwrap();
    // Mark MRCM refset members in ix_set (kind=3, property_id=0, value_kind=1)
    db.execute(
        "INSERT INTO ix_set VALUES(3,0,1,11,2,?)",
        params![encode_list(&[9, 10])],
    )
    .unwrap();
    db.execute(
        "INSERT INTO ix_set VALUES(3,0,1,12,2,?)",
        params![encode_list(&[9, 10])],
    )
    .unwrap();

    // SAME AS association record: inactive concept 16 (code 1000000) -> active target 3 (73211009)
    db.execute("INSERT INTO record VALUES(6,16,1,3,1,NULL)", [])
        .unwrap();
    db.execute(
        "INSERT INTO ix_set VALUES(3,0,1,14,1,?)",
        params![encode_list(&[16])],
    )
    .unwrap();

    // Stored rank order: ascending numeric SCTID!
    // Notice id=16 (1000000) has the LOWEST SCTID, then id=6 (2751001), then id=4 (44054006),
    // then id=3 (73211009), then id=5 (190330002).
    let mut by_sctid: Vec<(u32, u64)> = concepts
        .iter()
        .map(|&(id, code, _, _)| (id, code.parse::<u64>().unwrap()))
        .collect();
    by_sctid.sort_by_key(|&(_, sctid)| sctid);
    let mut rank_vec = vec![0u32; concepts.len() + 1];
    for (r, &(id, _)) in by_sctid.iter().enumerate() {
        rank_vec[id as usize] = r as u32;
    }
    let rank_bytes: Vec<u8> = rank_vec.iter().flat_map(|v| v.to_le_bytes()).collect();
    db.execute(
        "INSERT INTO ix_order VALUES('rank',0,?)",
        params![rank_bytes],
    )
    .unwrap();
    let walk_bytes: Vec<u8> = (1..=concepts.len() as u32)
        .flat_map(|v| v.to_le_bytes())
        .collect();
    db.execute(
        "INSERT INTO ix_order VALUES('walk',0,?)",
        params![walk_bytes],
    )
    .unwrap();
}

#[test]
fn ecl_history_minus_preserves_focus_first_and_base_before_history_without_expansion_order() {
    let dir = tempdir().unwrap();
    let path = dir.path().join("sct-t244.db");
    build_snomed_scg_ecl_fixture(&path);
    // Explicitly test with fhirsmith_expansion_order = false (as tx-fuzz runs).
    let catalog = Arc::new(
        Catalog::load(vec![path], vec![])
            .unwrap()
            .with_fhirsmith_expansion_order(false),
    );
    let expanded = run_ok(
        &catalog,
        "ValueSet",
        "expand",
        vec![p(
            "valueSet",
            "resource",
            json!({
                "resourceType": "ValueSet",
                "url": "urn:t244:history-minus",
                "status": "active",
                "compose": {
                    "include": [{
                        "system": SCT,
                        "filter": [{
                            "property": "constraint",
                            "op": "=",
                            "value": "(<< 73211009 {{ + HISTORY-MIN }}) MINUS (<< 44054006 {{ + HISTORY-MIN }})"
                        }]
                    }]
                }
            }),
        )],
    );
    let codes: Vec<&str> = expanded["expansion"]["contains"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["code"].as_str().unwrap())
        .collect();
    // 73211009 (focus) MUST be first; then active descendants in numeric SCTID order
    // (2751001, 190330002), then added inactive historical concept (1000000) LAST!
    // (44054006 is excluded by MINUS.)
    assert_eq!(codes, vec!["73211009", "2751001", "190330002", "1000000"]);
}

#[test]
fn scg_term_validation_runs_before_mrcm_and_reports_exact_position_and_terms() {
    let dir = tempdir().unwrap();
    let path = dir.path().join("sct-t244.db");
    build_snomed_scg_ecl_fixture(&path);
    let catalog = Arc::new(Catalog::load(vec![path], vec![]).unwrap());

    // 1. Focus concept has wrong |term| AND nested refinement violates MRCM domain:
    //    |term| error on focus concept MUST win, with UTF-16 start=4 after `<<< `.
    let (status, oo) = run_err(
        &catalog,
        "CodeSystem",
        "lookup",
        vec![
            p("system", "valueUri", SCT),
            p(
                "code",
                "valueCode",
                r#"<<< 73211009 |Café-au-lait spot| : { 363698007 = (123037004 : 1142142004 = "café") }"#,
            ),
        ],
    );
    assert_eq!(status, 404);
    let text = oo["issue"][0]["details"]["text"].as_str().unwrap();
    assert!(
        text.contains(
            r#"Not a valid expression: Term "Café-au-lait spot" doesn't match a defined term at position 4 (valid terms would be from this list: "Diabetes mellitus", "DM - Diabetes mellitus", "Diabetes mellitus (disorder)")"#
        ),
        "unexpected lookup text: {text}"
    );
    // Text definition and inactive synonym MUST NOT appear in the valid terms list.
    assert!(!text.contains("A text definition"));
    assert!(!text.contains("Inactive synonym"));

    // 2. Nested sub-expression focus concept has wrong |term| AND violates MRCM domain:
    //    position is right after `(`.
    let code_nested = r#"73211009 : { 363698007 = (123037004 |Wrong term| : 1142142004 = "x") }"#;
    let expected_pos = code_nested.find('(').unwrap() + 1;
    let (status, oo) = run_err(
        &catalog,
        "CodeSystem",
        "lookup",
        vec![
            p("system", "valueUri", SCT),
            p("code", "valueCode", code_nested),
        ],
    );
    assert_eq!(status, 404);
    let text = oo["issue"][0]["details"]["text"].as_str().unwrap();
    assert!(
        text.contains(&format!(
            r#"Not a valid expression: Term "Wrong term" doesn't match a defined term at position {expected_pos} (valid terms would be from this list: "Body structure", "Body structure (body structure)")"#
        )),
        "unexpected nested lookup text: {text}"
    );

    // 3. Multi-focus SCG with wrong |term| on second focus concept in ValueSet/$validate-code
    //    (?fhir_vs): must emit 3 issues including informational `Not a valid expression: Term ...`
    //    with start right after `+` (before the space after `+`).
    let code_focus = "73211009 |Diabetes mellitus| + 123037004 |Wrong|";
    let expected_pos = code_focus.find('+').unwrap() + 1;
    let out = run_ok(
        &catalog,
        "ValueSet",
        "validate-code",
        vec![
            p(
                "valueSet",
                "resource",
                json!({
                    "resourceType": "ValueSet",
                    "url": format!("{SCT}?fhir_vs"),
                    "status": "active",
                    "compose": { "include": [{ "system": SCT }] }
                }),
            ),
            p("system", "valueUri", SCT),
            p("code", "valueCode", code_focus),
        ],
    );
    let issues = out["parameter"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["name"] == "issues")
        .unwrap()["resource"]["issue"]
        .as_array()
        .unwrap();
    assert_eq!(issues.len(), 3, "expected 3 issues, got: {issues:?}");
    assert_eq!(issues[1]["severity"], "information");
    assert_eq!(
        issues[1]["details"]["text"],
        format!(
            r#"Not a valid expression: Term "Wrong" doesn't match a defined term at position {expected_pos} (valid terms would be from this list: "Body structure", "Body structure (body structure)")"#
        )
    );

    // 4. Valid |term| with extra whitespace / different case AND concrete string literal
    //    containing `73211009 |not a term|` must NOT be falsely rejected!
    let valid_expr = r#"781405001 |  medicinal   product package (product) | : 1142142004 = "73211009 |not a term|""#;
    let lookup_ok = run_ok(
        &catalog,
        "CodeSystem",
        "lookup",
        vec![
            p("system", "valueUri", SCT),
            p("code", "valueCode", valid_expr),
        ],
    );
    assert!(lookup_ok["parameter"].is_array());
}

#[test]
fn subsumes_validates_code_a_completely_before_code_b() {
    let dir = tempdir().unwrap();
    let path = dir.path().join("sct-t244.db");
    build_snomed_scg_ecl_fixture(&path);
    let catalog = Arc::new(Catalog::load(vec![path], vec![]).unwrap());

    // codeA has a valid SCG syntax but MRCM range violation; codeB has a syntax error (`73211009 :`).
    // JS locates codeA completely (parse + checkExpression) before codeB, so codeA MUST be reported.
    let (status, oo) = run_err(
        &catalog,
        "CodeSystem",
        "subsumes",
        vec![
            p("system", "valueUri", SCT),
            p("codeA", "valueCode", "73211009 : 363698007 = 44054006"),
            p("codeB", "valueCode", "73211009 :"),
        ],
    );
    assert_eq!(status, 404);
    assert_eq!(oo["issue"][0]["expression"][0], "codeA");
    assert!(
        oo["issue"][0]["diagnostics"]
            .as_str()
            .unwrap()
            .contains("does not allow 44054006"),
        "unexpected diagnostics: {oo}"
    );

    // codeA is an unknown plain concept; codeB has an SCG syntax error -> codeA MUST be reported.
    let (status, oo) = run_err(
        &catalog,
        "CodeSystem",
        "subsumes",
        vec![
            p("system", "valueUri", SCT),
            p("codeA", "valueCode", "999999999"),
            p("codeB", "valueCode", "73211009 :"),
        ],
    );
    assert_eq!(status, 404);
    assert_eq!(oo["issue"][0]["expression"][0], "codeA");
}

#[test]
fn ecl_reversed_cardinality_remains_rejected_per_spec() {
    let dir = tempdir().unwrap();
    let path = dir.path().join("sct-t244.db");
    build_snomed_scg_ecl_fixture(&path);
    let catalog = Arc::new(Catalog::load(vec![path], vec![]).unwrap());

    let (status, oo) = run_err(
        &catalog,
        "ValueSet",
        "expand",
        vec![p(
            "valueSet",
            "resource",
            json!({
                "resourceType": "ValueSet",
                "url": "urn:t244:bad-card",
                "status": "active",
                "compose": {
                    "include": [{
                        "system": SCT,
                        "filter": [{
                            "property": "constraint",
                            "op": "=",
                            "value": "<< 73211009 : [5..2] 363698007 = << 123037004"
                        }]
                    }]
                }
            }),
        )],
    );
    assert_eq!(status, 400);
    assert!(
        oo["issue"][0]["details"]["text"]
            .as_str()
            .unwrap()
            .contains("maximum is less than its minimum 5"),
        "unexpected error: {oo}"
    );
}

#[test]
#[ignore = "requires SNOMED International 20260701 edition"]
fn replays_all_task244_seed1_scg_and_ecl_cases_against_sct_20260701() {
    let db_path = crate::common::editions::edition_dir().join("sct-intl-20260701.db");
    let catalog = crate::common::editions::shared_catalog_ordered([&db_path], false);

    // 1. advg-r4-00027 (>4,096 concepts, HISTORY-MAX MINUS HISTORY-MIN)
    let exp = run_ok(
        &catalog,
        "ValueSet",
        "expand",
        vec![
            p(
                "url",
                "valueUri",
                format!(
                    "{SCT}?fhir_vs=ecl/(<< 123037004 {{{{ + HISTORY-MAX }}}}) MINUS (<< 698065002 {{{{ + HISTORY-MIN }}}})"
                ),
            ),
            p("count", "valueInteger", 5),
        ],
    );
    let codes: Vec<&str> = exp["expansion"]["contains"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["code"].as_str().unwrap())
        .collect();
    assert_eq!(
        codes,
        vec!["123037004", "107008", "108003", "110001", "111002"]
    );

    // 1b. Stress run: (<< 73211009 {{ + HISTORY-MIN }}) MINUS (<< 44054006 {{ + HISTORY-MIN }})
    let exp_dm = run_ok(
        &catalog,
        "ValueSet",
        "expand",
        vec![
            p(
                "url",
                "valueUri",
                format!(
                    "{SCT}?fhir_vs=ecl/(<< 73211009 {{{{ + HISTORY-MIN }}}}) MINUS (<< 44054006 {{{{ + HISTORY-MIN }}}})"
                ),
            ),
            p("count", "valueInteger", 5),
        ],
    );
    assert_eq!(exp_dm["expansion"]["contains"][0]["code"], "73211009");

    // 2. advg-r4-00037 ($lookup with wrong focus |term| and nested MRCM error)
    let (status, oo) = run_err(
        &catalog,
        "CodeSystem",
        "lookup",
        vec![
            p("system", "valueUri", SCT),
            p(
                "code",
                "valueCode",
                r#"<<< 49755003 |Café-au-lait spot| : { 272741003 = (272885005 |BL8| : 1142142004 = "café"), 363698007 = 22298006 }, { 370135005 = 273038005 |GB31| }"#,
            ),
        ],
    );
    assert_eq!(status, 404);
    assert!(
        oo["issue"][0]["details"]["text"].as_str().unwrap().contains(
            r#"(Not a valid expression: Term "Café-au-lait spot" doesn't match a defined term at position 4 (valid terms would be from this list: "Abnormal tissue appearance", "Morphologically abnormal structure", "Morphologically abnormal structure (morphologic abnormality)", "Structural abnormality"))"#
        )
    );

    // 3. advg-r4-00039 & advg-r4-00059 (ValueSet/$validate-code multi-focus bad |term|)
    for (code, expected_info) in [
        (
            "158825000 |Standards engineer| + 373873005 |Type 2 / non-insulin-dependent| + 763158003",
            r#"Not a valid expression: Term "Type 2 / non-insulin-dependent" doesn't match a defined term at position 32 (valid terms would be from this list: "Pharmaceutical / biologic product (product)", "Pharmaceutical / biologic product")"#,
        ),
        (
            "=== 49755003 + 105981003 |Diabetes mellitus (disorder)| + 123037004 |Body structure|",
            r#"Not a valid expression: Term "Diabetes mellitus (disorder)" doesn't match a defined term at position 14 (valid terms would be from this list: "Functional cardiac disorder", "Disorder of cardiac function", "Disorder of cardiac function (disorder)")"#,
        ),
    ] {
        let out = run_ok(
            &catalog,
            "ValueSet",
            "validate-code",
            vec![
                p("url", "valueUri", format!("{SCT}?fhir_vs")),
                p("system", "valueUri", SCT),
                p("code", "valueCode", code),
            ],
        );
        let issues = out["parameter"]
            .as_array()
            .unwrap()
            .iter()
            .find(|p| p["name"] == "issues")
            .unwrap()["resource"]["issue"]
            .as_array()
            .unwrap();
        assert_eq!(issues.len(), 3, "{code}");
        assert_eq!(issues[1]["severity"], "information", "{code}");
        assert_eq!(issues[1]["details"]["text"], expected_info, "{code}");
    }

    // 4. advg-r4-00055 & advg-r5-00065 ($subsumes: codeA MRCM error vs codeB syntax error)
    for (code_a, code_b, expected_diag) in [
        (
            "168621009 + 123037004 : 263502005 = 153941000119100",
            "73211009 :",
            r#"Not a valid expression: The SNOMED CT concept model does not allow 153941000119100 |Chronic combined systolic and diastolic heart failure| as the value of the attribute 263502005 |Clinical course| (the value must satisfy "<< 288524001 |Courses (qualifier value)|")"#,
        ),
        (
            r#"38341003 : { 363698007 = 49755003, 1142142004 = "a\"b" }, { 263502005 = 39057004 }"#,
            "763158003 : { 363698007 = 113331007, { 116676008 = 49755003 } }",
            r#"Not a valid expression: The SNOMED CT concept model does not allow 49755003 |Abnormal tissue appearance| as the value of the attribute 363698007 |Finding site| (the value must satisfy "<< 442083009 |Anatomical or acquired body structure (body structure)|")"#,
        ),
    ] {
        let (status, oo) = run_err(
            &catalog,
            "CodeSystem",
            "subsumes",
            vec![
                p("system", "valueUri", SCT),
                p("codeA", "valueCode", code_a),
                p("codeB", "valueCode", code_b),
            ],
        );
        assert_eq!(status, 404);
        assert_eq!(oo["issue"][0]["expression"][0], "codeA");
        assert_eq!(oo["issue"][0]["diagnostics"], expected_diag);
    }

    // 5. Remaining SCG |term| vs MRCM order cases (advg-r4-00040/00050/00063/00064, advg-r5-00037/00039/00042/00049/00062)
    for (code, expected_pos, expected_term) in [
        (
            r#"233604007 |Pneumonia| + 123037004 |Type 2 / non-insulin-dependent| : { 246075003 = 38341003 |Crohn's disease, acute|, 1142135004 = "oral" }"#,
            23,
            "Type 2 / non-insulin-dependent",
        ),
        (
            "123037004 |Body structure| + 113331007 |Crohn's disease, acute| : 116676008 = 73211009 |Crohn's disease, acute|",
            28,
            "Crohn's disease, acute",
        ),
        (
            "123037004 : { 116676008 = (39057004 |Diabetes mellitus (disorder)| : 370135005 = 49755003) }",
            27,
            "Diabetes mellitus (disorder)",
        ),
        (
            "<<< 73211009 + 763158003 + 38341003 |Diabetes mellitus (disorder)| : { 363698007 = 233604007, 246075003 = 298815004 |Finding site [body structure]| }",
            26,
            "Diabetes mellitus (disorder)",
        ),
        (
            r#"158817002 + 233604007 + 39057004 : { 263502005 = (113331007 |Diabetes mellitus (disorder)| : 1142142004 = "oral"), 1142135004 = "café" }, { 1142142004 = "500mg" }"#,
            50,
            "Diabetes mellitus (disorder)",
        ),
        (
            "233604007 |Café-au-lait spot| + 44054006 : { 263502005 = (22298006 : 246075003 = 469843009 |Magnetoencephalography system application software|) }",
            0,
            "Café-au-lait spot",
        ),
        (
            "21375003 |Open reduction of chronic closed acromioclavicular dislocation| + 331997004 |Clorquinaldol 30 mg/g and hydrocortisone butyrate 1 mg/g cutaneous cream| : { 246075003 = (395472003 |Café-au-lait spot| : 272741003 = 158843001) }",
            178,
            "Café-au-lait spot",
        ),
        (
            "782700009 |Type 2 / non-insulin-dependent| + 73211009 + 459177003 : { 263502005 = (44054006 : 1142136003 = #81) }",
            0,
            "Type 2 / non-insulin-dependent",
        ),
        (
            r#"22298006 + 38341003 + 347928005 : { 363698007 = 22298006 |Crohn's disease, acute|, 1142135004 = "a\"b" }"#,
            48,
            "Crohn's disease, acute",
        ),
    ] {
        let (status, oo) = run_err(
            &catalog,
            "CodeSystem",
            "lookup",
            vec![p("system", "valueUri", SCT), p("code", "valueCode", code)],
        );
        assert_eq!(status, 404, "{code}");
        let text = oo["issue"][0]["details"]["text"].as_str().unwrap();
        let needle = format!(
            r#"Not a valid expression: Term "{expected_term}" doesn't match a defined term at position {expected_pos} (valid terms would be from this list:"#
        );
        assert!(text.contains(&needle), "case={code}\ngot={text}");
    }
}

#[test]
fn ecl_concrete_empty_string_and_duplicate_history_rules() {
    let dir = tempdir().unwrap();
    let path = dir.path().join("sct-t244-concrete.db");
    build_snomed_scg_ecl_fixture(&path);

    // Add concrete string values on property 3 (`1142142004`, fhir_type NULL -> string).
    {
        let db = Connection::open(&path).unwrap();
        // Concepts under 73211009 (id 3): 4 (44054006), 5 (190330002), 6 (2751001).
        // Give id 4 -> "", id 5 -> "oral", id 6 -> "  ", id 3 -> no string value.
        db.execute(
            "INSERT INTO literal(subject_id,property_id,group_id,value,active,seq) VALUES(4,3,0,'',1,0)",
            [],
        )
        .unwrap();
        db.execute(
            "INSERT INTO literal(subject_id,property_id,group_id,value,active,seq) VALUES(5,3,0,'oral',1,0)",
            [],
        )
        .unwrap();
        db.execute(
            "INSERT INTO literal(subject_id,property_id,group_id,value,active,seq) VALUES(6,3,0,'  ',1,0)",
            [],
        )
        .unwrap();
    }

    let catalog = Arc::new(Catalog::load(vec![path], vec![]).unwrap());
    let expand_ecl = |ecl: &str| -> Vec<String> {
        let exp = run_ok(
            &catalog,
            "ValueSet",
            "expand",
            vec![p(
                "valueSet",
                "resource",
                json!({
                    "resourceType": "ValueSet",
                    "url": "urn:t244:concrete-str",
                    "status": "active",
                    "compose": {
                        "include": [{
                            "system": SCT,
                            "filter": [{
                                "property": "constraint",
                                "op": "=",
                                "value": ecl
                            }]
                        }]
                    }
                }),
            )],
        );
        exp["expansion"]["contains"]
            .as_array()
            .map(|a| {
                a.iter()
                    .map(|c| c["code"].as_str().unwrap().to_owned())
                    .collect()
            })
            .unwrap_or_default()
    };

    // Concrete string `= ""` selects only the concept whose string value is "".
    assert_eq!(
        expand_ecl(r#"<< 73211009 : 1142142004 = """#),
        vec!["44054006"]
    );
    // Concrete string `!= ""` selects concepts with non-empty string values (not "" and not missing).
    assert_eq!(
        expand_ecl(r#"<< 73211009 : 1142142004 != """#),
        vec!["2751001", "190330002"]
    );
    // Whitespace-only concrete string value is preserved verbatim, distinct from "".
    assert_eq!(
        expand_ecl(r#"<< 73211009 : 1142142004 = "  ""#),
        vec!["2751001"]
    );
    // Concrete `wild:""` matches only "".
    assert_eq!(
        expand_ecl(r#"<< 73211009 : 1142142004 = wild:"""#),
        vec!["44054006"]
    );
    assert_eq!(
        expand_ecl(r#"<< 73211009 : 1142142004 != wild:"""#),
        vec!["2751001", "190330002"]
    );
    // String comparison against a decimal concrete property returns 200 with 0 results (advg-r5-00011).
    let dec_path = dir.path().join("sct-t244-decimal.db");
    build_snomed_scg_ecl_fixture(&dec_path);
    {
        let db = Connection::open(&dec_path).unwrap();
        db.execute("UPDATE property SET fhir_type='decimal' WHERE id=3", [])
            .unwrap();
        db.execute(
            "INSERT INTO literal(subject_id,property_id,group_id,value,active,seq) VALUES(4,3,0,'500',1,0)",
            [],
        )
        .unwrap();
    }
    let dec_catalog = Arc::new(Catalog::load(vec![dec_path], vec![]).unwrap());
    let dec_exp = run_ok(
        &dec_catalog,
        "ValueSet",
        "expand",
        vec![p(
            "valueSet",
            "resource",
            json!({
                "resourceType": "ValueSet",
                "url": "urn:t244:concrete-dec",
                "status": "active",
                "compose": {
                    "include": [{
                        "system": SCT,
                        "filter": [{
                            "property": "constraint",
                            "op": "=",
                            "value": r#"<< 73211009 : 1142142004 != """#
                        }]
                    }]
                }
            }),
        )],
    );
    assert_eq!(dec_exp["expansion"]["total"], 0);
    assert!(dec_exp["expansion"].get("contains").is_none());

    // Description `term` filters STILL reject empty search terms (advg-r4-00004).
    for bad in [
        r#"<< 73211009 {{ D term = "" }}"#,
        r#"<< 73211009 {{ D term = "   " }}"#,
        r#"<< 73211009 {{ D term = wild:"" }}"#,
    ] {
        let (status, oo) = run_err(
            &catalog,
            "ValueSet",
            "expand",
            vec![p(
                "valueSet",
                "resource",
                json!({
                    "resourceType": "ValueSet",
                    "url": "urn:t244:empty-term",
                    "status": "active",
                    "compose": {
                        "include": [{
                            "system": SCT,
                            "filter": [{
                                "property": "constraint",
                                "op": "=",
                                "value": bad
                            }]
                        }]
                    }
                }),
            )],
        );
        assert_eq!(status, 400, "{bad}: {oo}");
    }

    // Duplicate `{{ + HISTORY-* }}` blocks remain rejected per ECL 2.2 ABNF `[ws historySupplement]`
    // (`advg-r4-00005` is an upstream JS parser leniency bug in `tx/sct/ecl.js`).
    let (status, oo) = run_err(
        &catalog,
        "ValueSet",
        "expand",
        vec![p(
            "valueSet",
            "resource",
            json!({
                "resourceType": "ValueSet",
                "url": "urn:t244:dup-history",
                "status": "active",
                "compose": {
                    "include": [{
                        "system": SCT,
                        "filter": [{
                            "property": "constraint",
                            "op": "=",
                            "value": "<< 73211009 {{ + HISTORY-MIN }} {{ + HISTORY-MAX }}"
                        }]
                    }]
                }
            }),
        )],
    );
    assert_eq!(status, 400, "{oo}");
}

#[test]
#[ignore = "requires SNOMED International 20260701 edition"]
fn replays_all_task244_seed2_ecl_cases_against_sct_20260701() {
    let db_path = crate::common::editions::edition_dir().join("sct-intl-20260701.db");
    for expansion_order in [false, true] {
        let catalog = crate::common::editions::shared_catalog_ordered([&db_path], expansion_order);

        let expand_constraint = |ecl: &str, count: i64| -> Value {
            run_ok(
                &catalog,
                "ValueSet",
                "expand",
                vec![
                    p(
                        "valueSet",
                        "resource",
                        json!({
                            "resourceType": "ValueSet",
                            "url": "urn:t244:seed2:test",
                            "status": "active",
                            "compose": {
                                "include": [{
                                    "system": SCT,
                                    "filter": [{
                                        "property": "constraint",
                                        "op": "=",
                                        "value": ecl
                                    }]
                                }]
                            }
                        }),
                    ),
                    p("count", "valueInteger", count),
                ],
            )
        };

        let expand_implicit = |ecl: &str, count: i64| -> Value {
            run_ok(
                &catalog,
                "ValueSet",
                "expand",
                vec![
                    p("url", "valueUri", format!("{SCT}?fhir_vs=ecl/{ecl}")),
                    p("count", "valueInteger", count),
                ],
            )
        };

        let codes_of = |vs: &Value| -> Vec<String> {
            vs["expansion"]["contains"]
                .as_array()
                .map(|arr| {
                    arr.iter()
                        .map(|c| c["code"].as_str().unwrap().to_owned())
                        .collect()
                })
                .unwrap_or_default()
        };

        // 1. advg-r4-00003 (>4,096 concepts, implicit ?fhir_vs=ecl/...: HISTORY-MIN OR C effectiveTime)
        let ecl_r4_00003 = r#"(<< 38341003 {{ + HISTORY-MIN }}) OR (<< 763158003 {{ C effectiveTime >= "20200101" }})"#;
        for exp in [
            expand_implicit(ecl_r4_00003, 10),
            expand_constraint(ecl_r4_00003, 10),
        ] {
            assert_eq!(exp["expansion"]["total"], 5611, "order={expansion_order}");
            assert_eq!(
                codes_of(&exp),
                vec![
                    "38341003", "1201005", "8218002", "8762007", "10562009", "10725009",
                    "18416000", "19769006", "23130000", "23717007"
                ],
                "advg-r4-00003 order={expansion_order}"
            );
        }

        // 2. advg-r4-00007 (implicit ?fhir_vs=ecl/...: HISTORY-MOD OR HISTORY-MOD)
        let exp = expand_implicit(
            "(<< 195967001 {{ + HISTORY-MOD }}) OR (<< 300324004 {{ + HISTORY-MOD }})",
            5,
        );
        assert_eq!(exp["expansion"]["total"], 194, "order={expansion_order}");
        assert_eq!(
            codes_of(&exp),
            vec!["195967001", "11641008", "12428000", "18041002", "19849005"],
            "advg-r4-00007 order={expansion_order}"
        );

        // 3. advg-r5-00002 ((>! 195967001) OR (<< 233604007 {{ + HISTORY-MIN }}))
        let exp = expand_constraint("(>! 195967001) OR (<< 233604007 {{ + HISTORY-MIN }})", 10);
        assert_eq!(exp["expansion"]["total"], 228, "order={expansion_order}");
        assert_eq!(
            codes_of(&exp),
            vec![
                "50043002",
                "233604007",
                "181007",
                "2523007",
                "3487004",
                "7063008",
                "7678002",
                "22754005",
                "31561003",
                "31920006"
            ],
            "advg-r5-00002 order={expansion_order}"
        );

        // 4. advg-r5-00006 ((<< 373873005 {{ + HISTORY-MAX }}) OR (<< 298939005 {{ + HISTORY-MAX }}))
        let exp = expand_constraint(
            "(<< 373873005 {{ + HISTORY-MAX }}) OR (<< 298939005 {{ + HISTORY-MAX }})",
            5,
        );
        assert!(
            exp["expansion"].get("total").is_none(),
            "advg-r5-00006 exceeds total cap"
        );
        assert_eq!(
            codes_of(&exp),
            vec!["373873005", "169008", "211009", "302007", "449005"],
            "advg-r5-00006 order={expansion_order}"
        );

        // 5. advg-r5-00013 ((<< 113331007 {{ + HISTORY-MOD }}) MINUS (<< 49755003 {{ + HISTORY-MAX }}))
        let exp = expand_constraint(
            "(<< 113331007 {{ + HISTORY-MOD }}) MINUS (<< 49755003 {{ + HISTORY-MAX }})",
            10,
        );
        assert_eq!(exp["expansion"]["total"], 617, "order={expansion_order}");
        assert_eq!(
            codes_of(&exp),
            vec![
                "113331007",
                "111002",
                "1099005",
                "1706004",
                "2389009",
                "2639009",
                "3553006",
                "6371005",
                "6472004",
                "7755000"
            ],
            "advg-r5-00013 order={expansion_order}"
        );

        // 6. advg-r5-00031 ((<< 22298006 {{ + HISTORY-MIN }}) OR (<< 38341003 {{ + HISTORY-MIN }}))
        let exp = expand_implicit(
            "(<< 22298006 {{ + HISTORY-MIN }}) OR (<< 38341003 {{ + HISTORY-MIN }})",
            5,
        );
        assert_eq!(exp["expansion"]["total"], 311, "order={expansion_order}");
        assert_eq!(
            codes_of(&exp),
            vec!["22298006", "1755008", "15990001", "32574007", "42531007"],
            "advg-r5-00031 order={expansion_order}"
        );
        assert!(
            exp["expansion"].get("property").is_none(),
            "advg-r5-00031 should not emit inactive status property on first 5 active codes: {exp}"
        );

        // 7. advg-r5-00011 (empty concrete string value: `<< 373873005 : 1142139005 != ""`)
        for exp in [
            expand_implicit(r#"<< 373873005 : 1142139005 != """#, 5),
            expand_constraint(r#"<< 373873005 : 1142139005 != """#, 5),
        ] {
            assert_eq!(
                exp["expansion"]["total"], 0,
                "advg-r5-00011 order={expansion_order}"
            );
            assert!(
                codes_of(&exp).is_empty(),
                "advg-r5-00011 order={expansion_order}"
            );
        }

        // 8. Guardrails: advg-r4-00005 (duplicate {{ + HISTORY }}) & advg-r4-00034 ([5..2])
        for ecl in [
            "<< 763158003 {{ + HISTORY-MIN }} {{ + HISTORY-MAX }}",
            "<< 38341003 : [5..2] 363698007 = << 123037004",
        ] {
            let (status, oo) = run_err(
                &catalog,
                "ValueSet",
                "expand",
                vec![
                    p(
                        "valueSet",
                        "resource",
                        json!({
                            "resourceType": "ValueSet",
                            "url": "urn:t244:seed2:invalid",
                            "status": "active",
                            "compose": {
                                "include": [{
                                    "system": SCT,
                                    "filter": [{
                                        "property": "constraint",
                                        "op": "=",
                                        "value": ecl
                                    }]
                                }]
                            }
                        }),
                    ),
                    p("count", "valueInteger", 10),
                ],
            );
            assert_eq!(status, 400, "{ecl} order={expansion_order}: {oo}");
        }
    }

    // 9. Spot-check Seed-2 SCG cases to confirm t244-fix-scg-ecl resolved all of them.
    let catalog = crate::common::editions::shared_catalog_ordered([&db_path], false);
    // advg-r4-00050 & advg-r4-00065 ($subsumes codeA before codeB)
    for (code_a, code_b, expected_term, expected_pos) in [
        (
            "<<< 129377008 + 113331007 + 71650008 |Finding site [body structure]|",
            "<<< 763158003 + 713540004 |Antiretroviral| + 732943007 : 263502005 = 38341003 |Hypertensive disorder|",
            "Finding site [body structure]",
            27usize,
        ),
        (
            "329238006 |Pain (sensation) - severe| + 38341003 |Pain (sensation) - severe| : { 370135005 = (39057004 : 272741003 = 252416005) }",
            "370049004 + ",
            "Pain (sensation) - severe",
            0usize,
        ),
    ] {
        let (status, oo) = run_err(
            &catalog,
            "CodeSystem",
            "subsumes",
            vec![
                p("system", "valueUri", SCT),
                p("codeA", "valueCode", code_a),
                p("codeB", "valueCode", code_b),
            ],
        );
        assert_eq!(status, 404);
        assert_eq!(oo["issue"][0]["expression"][0], "codeA");
        let diag = oo["issue"][0]["diagnostics"].as_str().unwrap();
        let needle = format!(
            r#"Not a valid expression: Term "{expected_term}" doesn't match a defined term at position {expected_pos} (valid terms would be from this list:"#
        );
        assert!(diag.contains(&needle), "got={diag}");
    }
    // advg-r5-00060 ($subsumes codeB |term| before MRCM)
    let (status, oo) = run_err(
        &catalog,
        "CodeSystem",
        "subsumes",
        vec![
            p("system", "valueUri", SCT),
            p("codeA", "valueCode", "123037004"),
            p(
                "codeB",
                "valueCode",
                "<<< 123037004 + 447763006 + 22298006 |Café-au-lait spot| : 272741003 = 102425009",
            ),
        ],
    );
    assert_eq!(status, 404);
    assert_eq!(oo["issue"][0]["expression"][0], "codeB");
    assert!(
        oo["issue"][0]["diagnostics"]
            .as_str()
            .unwrap()
            .contains(r#"Term "Café-au-lait spot" doesn't match a defined term at position 27"#),
        "got={oo}"
    );
    // advg-r4-00048 & advg-r5-00038 ($validate-code |term| issue)
    for (code, expected_term, expected_pos) in [
        (
            "<<< 109820009 |Diabetes mellitus (disorder)| + 49755003",
            "Diabetes mellitus (disorder)",
            4usize,
        ),
        (
            "44054006 + 44054006 |Diabetes mellitus type 2| : 370135005 = 28925002 |Pain (sensation) - severe|",
            "Pain (sensation) - severe",
            61usize,
        ),
    ] {
        let out = run_ok(
            &catalog,
            "CodeSystem",
            "validate-code",
            vec![p("url", "valueUri", SCT), p("code", "valueCode", code)],
        );
        let issues = out["parameter"]
            .as_array()
            .unwrap()
            .iter()
            .find(|p| p["name"] == "issues")
            .unwrap()["resource"]["issue"]
            .as_array()
            .unwrap();
        assert_eq!(issues.len(), 2, "{code}: {out}");
        let info = issues[1]["details"]["text"].as_str().unwrap();
        let needle = format!(
            r#"Not a valid expression: Term "{expected_term}" doesn't match a defined term at position {expected_pos}"#
        );
        assert!(info.contains(&needle), "{code}: {info}");
    }
}

#[test]
fn ecl_above_4096_preserves_stored_rank_order_without_expansion_order() {
    let dir = tempdir().unwrap();
    let db_path = dir.path().join("synthetic-sct.db");
    synthetic_snomed::build(&db_path);
    let catalog = Arc::new(
        Catalog::load(vec![db_path], vec![])
            .unwrap()
            .with_fhirsmith_expansion_order(false),
    );
    let rank = synthetic_snomed::rank();
    let (root, range) = &synthetic_snomed::ROOTS[2]; // 4,097 concepts (above 4,096)
    let root_code = synthetic_snomed::code(*root);
    let mut ranked_descendants: Vec<u32> = range.clone().collect();
    ranked_descendants.sort_by_key(|id| rank[*id as usize]);
    let mut expected_top10 = vec![root_code.clone()];
    expected_top10.extend(
        ranked_descendants
            .iter()
            .take(9)
            .map(|id| synthetic_snomed::code(*id)),
    );
    let raw_id_first = synthetic_snomed::code(*range.start());
    assert_ne!(
        expected_top10[1], raw_id_first,
        "rank order and raw id order must differ on synthetic edition"
    );

    let expand_ecl = |ecl: &str| -> Value {
        run_ok(
            &catalog,
            "ValueSet",
            "expand",
            vec![
                p(
                    "valueSet",
                    "resource",
                    json!({
                        "resourceType": "ValueSet",
                        "url": "urn:t244:seed3:synth",
                        "status": "active",
                        "compose": {
                            "include": [{
                                "system": SCT,
                                "filter": [{
                                    "property": "constraint",
                                    "op": "=",
                                    "value": ecl
                                }]
                            }]
                        }
                    }),
                ),
                p("count", "valueInteger", 10),
            ],
        )
    };
    let codes_of = |vs: &Value| -> Vec<String> {
        vs["expansion"]["contains"]
            .as_array()
            .unwrap()
            .iter()
            .map(|c| c["code"].as_str().unwrap().to_owned())
            .collect()
    };

    for ecl in [
        format!("<< {root_code}"),
        format!("(((((* AND << {root_code})))))"),
        format!("((((((((<< {root_code} {{{{ C active = true }}}}))))))))"),
    ] {
        let exp = expand_ecl(&ecl);
        assert_eq!(exp["expansion"]["total"], 4097, "{ecl}");
        assert_eq!(codes_of(&exp), expected_top10, "{ecl}");
    }

    // Empty |term| remains rejected per SNOMED CT ECL 2.2 ABNF (`term = 1*nonPipeCharacter`).
    let (status, oo) = run_err(
        &catalog,
        "ValueSet",
        "validate-code",
        vec![
            p(
                "valueSet",
                "resource",
                json!({
                    "resourceType": "ValueSet",
                    "url": "urn:t244:seed3:empty-term",
                    "status": "active",
                    "compose": {
                        "include": [{
                            "system": SCT,
                            "filter": [{
                                "property": "constraint",
                                "op": "=",
                                "value": format!("<< {root_code} ||")
                            }]
                        }]
                    }
                }),
            ),
            p("system", "valueUri", SCT),
            p("code", "valueCode", root_code.as_str()),
        ],
    );
    assert_eq!(status, 400, "{oo}");
    assert!(
        oo["issue"][0]["details"]["text"]
            .as_str()
            .unwrap_or("")
            .contains("must not be empty"),
        "{oo}"
    );
}

#[test]
#[ignore = "requires SNOMED International 20260701 edition"]
fn replays_all_task244_seed3_ecl_cases_against_sct_20260701() {
    let db_path = crate::common::editions::edition_dir().join("sct-intl-20260701.db");
    for expansion_order in [false, true] {
        let catalog = crate::common::editions::shared_catalog_ordered([&db_path], expansion_order);

        let expand_constraint = |ecl: &str, count: i64| -> Value {
            run_ok(
                &catalog,
                "ValueSet",
                "expand",
                vec![
                    p(
                        "valueSet",
                        "resource",
                        json!({
                            "resourceType": "ValueSet",
                            "url": "urn:t244:seed3:test",
                            "status": "active",
                            "compose": {
                                "include": [{
                                    "system": SCT,
                                    "filter": [{
                                        "property": "constraint",
                                        "op": "=",
                                        "value": ecl
                                    }]
                                }]
                            }
                        }),
                    ),
                    p("count", "valueInteger", count),
                ],
            )
        };

        let expand_implicit = |ecl: &str, count: i64| -> Value {
            run_ok(
                &catalog,
                "ValueSet",
                "expand",
                vec![
                    p("url", "valueUri", format!("{SCT}?fhir_vs=ecl/{ecl}")),
                    p("count", "valueInteger", count),
                ],
            )
        };

        let codes_of = |vs: &Value| -> Vec<String> {
            vs["expansion"]["contains"]
                .as_array()
                .map(|arr| {
                    arr.iter()
                        .map(|c| c["code"].as_str().unwrap().to_owned())
                        .collect()
                })
                .unwrap_or_default()
        };

        // 1. advg-r4-00031: `^ 447562003` (>10,000 members; implicit & constraint)
        for exp in [
            expand_implicit("^ 447562003", 10),
            expand_constraint("^ 447562003", 10),
        ] {
            assert!(
                exp["expansion"].get("total").is_none(),
                "advg-r4-00031 exceeds total cap order={expansion_order}"
            );
            assert_eq!(
                codes_of(&exp),
                vec![
                    "122003", "127009", "129007", "134006", "140004", "144008", "150003", "151004",
                    "162004", "165002"
                ],
                "advg-r4-00031 order={expansion_order}"
            );
        }

        // 2a. advg-r4-00041: `(((((* AND << 49755003)))))` (5,279 concepts)
        let exp = expand_constraint("(((((* AND << 49755003)))))", 5);
        assert_eq!(exp["expansion"]["total"], 5279, "order={expansion_order}");
        assert_eq!(
            codes_of(&exp),
            vec!["49755003", "145009", "161006", "182000", "232001"],
            "advg-r4-00041 order={expansion_order}"
        );

        // Plain broad single-hierarchy ECL `<< 49755003` (exercises broad_hierarchy_page)
        let exp = expand_constraint("<< 49755003", 5);
        assert_eq!(exp["expansion"]["total"], 5279, "order={expansion_order}");
        assert_eq!(
            codes_of(&exp),
            vec!["49755003", "145009", "161006", "182000", "232001"],
            "broad single-hierarchy << 49755003 order={expansion_order}"
        );

        // 2b. advg-r5-00033: `((((((((<< 49755003 {{ C active = true, definitionStatus = primitive }}))))))))`
        let exp = expand_constraint(
            "((((((((<< 49755003 {{ C active = true, definitionStatus = primitive }}))))))))",
            10,
        );
        assert_eq!(exp["expansion"]["total"], 5277, "order={expansion_order}");
        assert_eq!(
            codes_of(&exp),
            vec![
                "49755003", "145009", "161006", "182000", "232001", "255003", "259009", "328005",
                "339008", "354002"
            ],
            "advg-r5-00033 order={expansion_order}"
        );

        // 3. advg-r5-00037: `<< 373873005 : 1142136003 != #0.88` (5,614 concepts)
        let exp = expand_constraint("<< 373873005 : 1142136003 != #0.88", 10);
        assert_eq!(exp["expansion"]["total"], 5614, "order={expansion_order}");
        assert_eq!(
            codes_of(&exp),
            vec![
                "134460003",
                "134461004",
                "134463001",
                "134491009",
                "134508009",
                "134510006",
                "134517009",
                "134537008",
                "134538003",
                "134561001"
            ],
            "advg-r5-00037 order={expansion_order}"
        );

        // 4. advg-r4-00021: `(<< 233604007).363698007.272741003` preserves PR #489 numeric-SCTID order
        let exp = expand_constraint("(<< 233604007).363698007.272741003", 10);
        assert_eq!(exp["expansion"]["total"], 3, "order={expansion_order}");
        assert_eq!(
            codes_of(&exp),
            vec!["7771000", "24028007", "182353008"],
            "advg-r4-00021 PR #489 parity order={expansion_order}"
        );

        // 5. advg-r5-00024: guardrail — `<< 123037004 ||` remains rejected as 400 INVALID_ECL
        let (status, oo) = run_err(
            &catalog,
            "ValueSet",
            "validate-code",
            vec![
                p(
                    "valueSet",
                    "resource",
                    json!({
                        "resourceType": "ValueSet",
                        "url": "urn:advg:eclvc:r5:23",
                        "status": "active",
                        "compose": {
                            "include": [{
                                "system": SCT,
                                "filter": [{
                                    "property": "constraint",
                                    "op": "=",
                                    "value": "<< 123037004 ||"
                                }]
                            }]
                        }
                    }),
                ),
                p("system", "valueUri", SCT),
                p("code", "valueCode", "44054006 : 363698007 = 113331007"),
            ],
        );
        assert_eq!(status, 400, "advg-r5-00024 order={expansion_order}: {oo}");
        assert!(
            oo["issue"][0]["details"]["text"]
                .as_str()
                .unwrap_or("")
                .contains("a term between '|' must not be empty"),
            "advg-r5-00024 order={expansion_order}: {oo}"
        );

        // 6. advg-r5-00012: dotted ECL + SCG validate-code returns 200 result=false (no 500 crash)
        let out = run_ok(
            &catalog,
            "ValueSet",
            "validate-code",
            vec![
                p(
                    "valueSet",
                    "resource",
                    json!({
                        "resourceType": "ValueSet",
                        "url": "urn:advg:eclvc:r5:11",
                        "status": "active",
                        "compose": {
                            "include": [{
                                "system": SCT,
                                "filter": [{
                                    "property": "constraint",
                                    "op": "=",
                                    "value": "(<< 113331007).363698007.272741003"
                                }]
                            }]
                        }
                    }),
                ),
                p("system", "valueUri", SCT),
                p("code", "valueCode", "204933003 : 363698007 = 113331007"),
            ],
        );
        let result = out["parameter"]
            .as_array()
            .unwrap()
            .iter()
            .find(|p| p["name"] == "result")
            .unwrap()["valueBoolean"]
            .as_bool()
            .unwrap();
        assert!(!result, "advg-r5-00012 order={expansion_order}: {out}");
    }
}

/// Task 244 Seed 6 (`advg-r4-00054`): MRCM attribute range validation MUST check refined
/// sub-expression attribute values against compound ECL ranges (e.g. `<< A OR << B`) as well
/// as strict `<` and bare-concept ranges (`tx/sqlite-v2/sct-native.js` `rangeSatisfied`).
#[test]
fn mrcm_range_checks_refined_subexpression_focus_against_compound_ecl() {
    let dir = tempdir().unwrap();
    let db_path = dir.path().join("sct-mrcm-subexpr.db");
    build_snomed_scg_ecl_fixture(&db_path);

    // Move inactive concept 16 to id 19 so active concepts remain contiguous 1..=18.
    let db = Connection::open(&db_path).unwrap();
    db.execute("UPDATE concept SET id=19 WHERE id=16", [])
        .unwrap();
    db.execute("UPDATE record SET subject_id=19 WHERE subject_id=16", [])
        .unwrap();
    db.execute(
        "DELETE FROM ix_set WHERE kind=3 AND property_id=0 AND value=14",
        [],
    )
    .unwrap();

    // Add three synthetic test attributes on Clinical finding (404684003):
    // - id 16 (code 370135005): compound OR range `<< 123037004 |...| OR << 73211009 |...|`
    // - id 17 (code 999000018): strict descendant range `< 73211009 |Diabetes mellitus (disorder)|`
    // - id 18 (code 999000019): bare concept range `73211009 |Diabetes mellitus (disorder)|`
    for (id, code, disp, fsn) in [
        (
            16u32,
            "370135005",
            "Pathological process",
            "Pathological process (attribute)",
        ),
        (
            17u32,
            "999000018",
            "Strict child attr",
            "Strict child attr (attribute)",
        ),
        (
            18u32,
            "999000019",
            "Exact concept attr",
            "Exact concept attr (attribute)",
        ),
    ] {
        db.execute(
            "INSERT INTO concept VALUES(?,1,?,1,?)",
            params![id, code, disp],
        )
        .unwrap();
        db.execute(
            "INSERT INTO item VALUES(?,?,0,?,1,'en',1,?,1,0,0)",
            params![200 + id, id, (200 + id) * 10, fsn],
        )
        .unwrap();
        db.execute(
            "INSERT INTO item VALUES(?,?,0,?,1,'en',2,?,1,0,0)",
            params![300 + id, id, (300 + id) * 10, disp],
        )
        .unwrap();
        db.execute(
            "INSERT INTO link VALUES(?,1,0,8,1,?)",
            params![id, 100 + id],
        )
        .unwrap();
        db.execute(
            "INSERT INTO ix_in VALUES(8,1,1,0,?,?)",
            params![100 + id, id],
        )
        .unwrap();
        db.execute(
            "INSERT INTO property(id,cs_id,code,shape,subsumption,refinable,by_target) VALUES(?,1,?,'link',0,1,1)",
            params![10 + id, code],
        )
        .unwrap();
        db.execute(
            "INSERT INTO record VALUES(4,?,1,NULL,1,?)",
            params![
                id,
                r#"["404684003","1","0..*","0..1","723597001","723596005"]"#
            ],
        )
        .unwrap();
    }
    let compound_range = "<< 123037004 |Body structure (body structure)| OR << 73211009 |Diabetes mellitus (disorder)|";
    db.execute(
        "INSERT INTO record VALUES(5,16,1,NULL,1,?)",
        params![json!([compound_range, "", "723597001", "723596005"]).to_string()],
    )
    .unwrap();
    db.execute(
        "INSERT INTO record VALUES(5,17,1,NULL,1,?)",
        params![r#"["< 73211009 |Diabetes mellitus (disorder)|","","723597001","723596005"]"#],
    )
    .unwrap();
    db.execute(
        "INSERT INTO record VALUES(5,18,1,NULL,1,?)",
        params![r#"["73211009 |Diabetes mellitus (disorder)|","","723597001","723596005"]"#],
    )
    .unwrap();

    // Update descendant closure for root (1) and Concept model attribute (8), and MRCM refset
    // memberships (11, 12) so attribute checks and `<<` lookups see 16, 17, 18.
    let encode_list = |ids: &[u32]| -> Vec<u8> {
        let mut buf = Vec::new();
        buf.extend_from_slice(&12346u32.to_le_bytes());
        buf.extend_from_slice(&1u32.to_le_bytes());
        buf.extend_from_slice(&0u16.to_le_bytes());
        buf.extend_from_slice(&((ids.len() - 1) as u16).to_le_bytes());
        buf.extend_from_slice(&16u32.to_le_bytes());
        for &id in ids {
            buf.extend_from_slice(&(id as u16).to_le_bytes());
        }
        buf
    };
    let root_desc = [2u32, 3, 4, 5, 6, 7, 8, 9, 10, 15, 16, 17, 18];
    db.execute(
        "UPDATE ix_set SET card=?, data=? WHERE kind=4 AND property_id=0 AND value=1",
        params![root_desc.len() as i64, encode_list(&root_desc)],
    )
    .unwrap();
    let attr_desc = [9u32, 10, 16, 17, 18];
    db.execute(
        "UPDATE ix_set SET card=?, data=? WHERE kind=4 AND property_id=0 AND value=8",
        params![attr_desc.len() as i64, encode_list(&attr_desc)],
    )
    .unwrap();
    let mrcm_members = [9u32, 10, 16, 17, 18];
    for rs in [11i64, 12] {
        db.execute(
            "UPDATE ix_set SET card=?, data=? WHERE kind=3 AND property_id=0 AND value=?",
            params![mrcm_members.len() as i64, encode_list(&mrcm_members), rs],
        )
        .unwrap();
    }
    db.execute(
        "INSERT INTO ix_set VALUES(3,0,1,14,1,?)",
        params![encode_list(&[19])],
    )
    .unwrap();
    db.execute(
        "UPDATE code_system SET concept_count = concept_count + 3, active_count = active_count + 3 WHERE cs_id = 1",
        [],
    )
    .unwrap();
    drop(db);

    let catalog = Arc::new(Catalog::load(vec![db_path], vec![]).unwrap());

    // 1. Disallowed focus concept inside refined sub-expression against compound OR range -> 404
    let bad_expr = r#"44054006 : { 370135005 = (781405001 : 1142142004 = "10") }"#;
    let (status, oo) = run_err(
        &catalog,
        "CodeSystem",
        "lookup",
        vec![
            p("system", "valueUri", SCT),
            p("code", "valueCode", bad_expr),
        ],
    );
    assert_eq!(
        status, 404,
        "disallowed sub-expression must fail MRCM: {oo}"
    );
    let text = oo["issue"][0]["details"]["text"].as_str().unwrap_or("");
    assert!(
        text.contains(
            "Not a valid expression: The SNOMED CT concept model does not allow 781405001 |Medicinal product package (product)| as the value of the attribute 370135005 |Pathological process (attribute)|"
        ),
        "unexpected error text: {text}"
    );
    assert!(
        text.contains(&format!("(the value must satisfy \"{compound_range}\")")),
        "missing range constraint in text: {text}"
    );

    // 2. Allowed focus concept inside refined sub-expression against compound OR range -> 200
    let ok_expr = "44054006 : { 370135005 = (44054006 : 363698007 = 123037004) }";
    let ok = run_ok(
        &catalog,
        "CodeSystem",
        "lookup",
        vec![
            p("system", "valueUri", SCT),
            p("code", "valueCode", ok_expr),
        ],
    );
    assert_eq!(ok["resourceType"], "Parameters");

    // 3. Refined sub-expression with focus == bound satisfies strict `< bound` (strictly below focus) -> 200
    let strict_ok = "44054006 : { 999000018 = (73211009 : 363698007 = 123037004) }";
    let ok = run_ok(
        &catalog,
        "CodeSystem",
        "lookup",
        vec![
            p("system", "valueUri", SCT),
            p("code", "valueCode", strict_ok),
        ],
    );
    assert_eq!(ok["resourceType"], "Parameters");

    // 4. Refined sub-expression with focus == bound fails bare concept range `bound` -> 404
    let exact_bad = "44054006 : { 999000019 = (73211009 : 363698007 = 123037004) }";
    let (status, oo) = run_err(
        &catalog,
        "CodeSystem",
        "lookup",
        vec![
            p("system", "valueUri", SCT),
            p("code", "valueCode", exact_bad),
        ],
    );
    assert_eq!(
        status, 404,
        "refined sub-expression must not match bare concept range: {oo}"
    );
}

#[test]
#[ignore = "requires SNOMED International 20260701 edition"]
fn replays_task244_seed6_advg_r4_00054_against_sct_20260701() {
    let db_path = crate::common::editions::edition_dir().join("sct-intl-20260701.db");
    let catalog = crate::common::editions::shared_catalog([&db_path]);

    // Exact advg-r4-00054 repro: nested refined sub-expression value violating 370135005 OR range
    let expr = "44054006 + 38341003 : { 370135005 = (373873005 : 1142136003 = #342) }";
    let (status, oo) = run_err(
        &catalog,
        "CodeSystem",
        "lookup",
        vec![p("system", "valueUri", SCT), p("code", "valueCode", expr)],
    );
    assert_eq!(status, 404, "advg-r4-00054 must return 404: {oo}");
    let issue = &oo["issue"][0];
    assert_eq!(issue["code"], "not-found", "{oo}");
    assert_eq!(
        issue["details"]["coding"][0]["code"], "invalid-code",
        "{oo}"
    );
    assert_eq!(
        issue["extension"][0]["valueString"], "Unknown_Code_in_Version_SCT",
        "{oo}"
    );
    assert_eq!(
        issue["details"]["text"],
        "Unknown code '44054006 + 38341003 : { 370135005 = (373873005 : 1142136003 = #342) }' in the CodeSystem 'http://snomed.info/sct' version 'http://snomed.info/sct/900000000000207008/version/20260701' (International Edition) (Not a valid expression: The SNOMED CT concept model does not allow 373873005 |Pharmaceutical / biologic product (product)| as the value of the attribute 370135005 |Pathological process (attribute)| (the value must satisfy \"<< 1495041000004108 |Proliferation of neoplasm (qualifier value)| OR << 308490002 |Pathological developmental process (qualifier value)| OR << 441862004 |Infectious process (qualifier value)| OR << 472963003 |Hypersensitivity process (qualifier value)| OR << 769247005 |Abnormal immune process (qualifier value)|\"))",
        "{oo}"
    );
}
