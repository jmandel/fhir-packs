//! Task 251 Wave 2 fixes — regressions for the 4 bugs uncovered by Wave 1 fuzzing:
//! 1. CPT modified-code display validation (`ed3-r3-00061`, `ed3-r5-00061`): modified CPT
//!    expressions have no display/designations, so `$validate-code` must not reject a
//!    supplied display or fabricate the code string as a valid display.
//! 2. Unsubstituted `{4}` placeholder in Dutch `NO_VALID_DISPLAY_FOUND_NONE_FOR_LANG_OK`
//!    (`ed3-r3-00167`): non-English templates reference `{4}` (the default display), whereas
//!    English references `{0}` (input display).
//! 3. SNOMED ECL `{{ D term = "L-B", language = en }}` (`ed3-r4-00203`): `match:` search
//!    terms split only on whitespace (matching JS `cs-snomed.js` / `sqlite-v2/engine/compile.js`),
//!    so `"L-B"` is one token and does not match `"L..."` and `"B..."` separately.
//! 4. Non-English / dialect SNOMED `$expand` with inline `tx-resource` supplement
//!    (`ed3-r3/r4/r5-00195`, `00200`, `00205`, `00210`): exact-language supplement
//!    designations (`es` over Spanish FSN; `en-GB` on UK drug concepts whose base display
//!    tag is `en-US`) become `contains[0].display`, with the base `preferredForLanguage`
//!    emitted in `contains[0].designation[]`.
use crate::common::synthetic_snomed;

use fhirsmith_next::{Catalog, engine::execute_release, release::Release};
use rusqlite::{Connection, params};
use serde_json::json;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use tempfile::tempdir;

const CPT: &str = "http://www.ama-assn.org/go/cpt";
const SCT: &str = "http://snomed.info/sct";

const DDL: &str = "
PRAGMA journal_mode=OFF; PRAGMA synchronous=OFF; PRAGMA user_version=1;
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
CREATE VIRTUAL TABLE ix_text_item USING fts5(text, tokenize='trigram');
";

fn roaring(ids: impl IntoIterator<Item = u32>) -> Vec<u8> {
    synthetic_snomed::roaring(ids)
}

use crate::common::fhir::param;

fn build_synthetic_cpt(path: &Path) {
    let db = Connection::open(path).unwrap();
    db.execute_batch(DDL).unwrap();
    let res = json!({
        "resourceType": "CodeSystem",
        "id": "x-cpt",
        "url": CPT,
        "version": "2023",
        "name": "CPT",
        "status": "active",
        "content": "complete",
        "compositional": true,
        "copyright": "This material contains content from CPT® Copyright 2022 American Medical Association."
    })
    .to_string();
    db.execute(
        "INSERT INTO code_system VALUES(1,?,'2023','CPT','CPT',NULL,NULL,'complete',1,NULL,'en',1,1,6,5,?)",
        params![CPT, res],
    )
    .unwrap();
    for (k, v) in [
        ("format", "tx-terminology/1"),
        ("complete", "true"),
        ("requires", r#"["identifier-text","fhir-reading"]"#),
        ("grammar", r#""cpt""#),
        ("order", r#"{"literals":["stored"]}"#),
        ("version", r#"{"match":"prefix"}"#),
        ("compatibility", r#"{"lookupListsCopyright":true}"#),
    ] {
        db.execute("INSERT INTO meta VALUES(?,?)", [k, v]).unwrap();
    }
    db.execute(
        "INSERT INTO concept VALUES(1,1,'92523',1,'Speech sound production evaluation')",
        [],
    )
    .unwrap();
    db.execute(
        "INSERT INTO concept VALUES(2,1,'25',1,'Significant, separately identifiable E/M')",
        [],
    )
    .unwrap();
    db.execute(
        "INSERT INTO concept VALUES(3,1,'0001F',1,'Heart failure assessed')",
        [],
    )
    .unwrap();
    db.execute(
        "INSERT INTO concept VALUES(4,1,'LT',1,'Left side')",
        [],
    )
    .unwrap();
    db.execute(
        "INSERT INTO concept VALUES(5,1,'1P',1,'Performance measure exclusion')",
        [],
    )
    .unwrap();
    db.execute(
        "INSERT INTO concept VALUES(6,1,'0042T',0,'Cerebral perfusion analysis')",
        [],
    )
    .unwrap();
    db.execute(
        "INSERT INTO property(id,cs_id,code,shape,fhir_type) VALUES
            (1,1,'kind','literal','code'),
            (2,1,'modifier','literal','string'),
            (3,1,'mod-cat-I-and-III','literal','boolean'),
            (4,1,'mod-cat-II','literal','boolean')",
        [],
    )
    .unwrap();
    db.execute(
        "INSERT INTO literal VALUES
            (1,1,0,'cat-I',1,0),(1,2,0,'false',1,0),
            (2,1,0,'mod',1,0),(2,2,0,'true',1,0),(2,3,0,'true',1,0),
            (3,1,0,'cat-II',1,0),(3,2,0,'false',1,0),
            (4,1,0,'mod-hcpcs',1,0),(4,2,0,'true',1,0),
            (5,1,0,'mod',1,0),(5,2,0,'true',1,0),(5,4,0,'true',1,0),
            (6,1,0,'cat-III',1,0),(6,2,0,'false',1,0)",
        [],
    )
    .unwrap();
    db.execute(
        r#"INSERT INTO filter(code,operators,reads,allowed_values,value_case) VALUES
           ('kind','["=","in","not-in"]','["kind","grammar"]','["cat-I","cat-II","cat-III","pla","amaaa","mod","mod-hcpcs","expression"]','exact'),
           ('mod-cat-I-and-III','["="]','"grammar"','["true","false"]','any'),
           ('mod-cat-II','["="]','"grammar"','["true","false"]','any'),
           ('code','["in"]','"grammar"',NULL,'any'),
           ('modifier','["="]','"modifier"','["true","false"]','any'),
           ('modified','["="]','"grammar"','["true","false"]','exact')"#,
        [],
    )
    .unwrap();
    for kind in [1, 2, 3] {
        let ids: Vec<u32> = if kind == 2 { (1..=5).collect() } else { (1..=6).collect() };
        db.execute(
            "INSERT INTO ix_set VALUES(?,0,0,0,?,?)",
            params![kind, ids.len() as i64, roaring(ids)],
        )
        .unwrap();
    }
    for (prop, val, ids) in [
        (1, "cat-I", vec![1u32]),
        (1, "cat-II", vec![3u32]),
        (1, "cat-III", vec![6u32]),
        (1, "mod", vec![2u32, 5u32]),
        (1, "mod-hcpcs", vec![4u32]),
        (2, "false", vec![1u32, 3u32, 6u32]),
        (2, "true", vec![2u32, 4u32, 5u32]),
        (3, "true", vec![2u32]),
        (4, "true", vec![5u32]),
    ] {
        db.execute(
            "INSERT INTO ix_set VALUES(5,?,2,?,?,?)",
            params![prop, val, ids.len() as i64, roaring(ids)],
        )
        .unwrap();
    }
}

fn build_synthetic_snomed(path: &Path, edition_version: &str, display_refset_code: &str) {
    let db = Connection::open(path).unwrap();
    db.execute_batch(DDL).unwrap();
    let res = json!({
        "resourceType": "CodeSystem",
        "id": "x-sct",
        "url": SCT,
        "version": edition_version,
        "name": "SNOMED_CT",
        "status": "active",
        "content": "complete",
        "hierarchyMeaning": "is-a",
        "compositional": true
    })
    .to_string();
    db.execute(
        "INSERT INTO code_system VALUES(1,?,?,'SNOMED_CT','SNOMED CT',NULL,NULL,'complete',1,'is-a','en',1,1,10,10,?)",
        params![SCT, edition_version, res],
    )
    .unwrap();
    for (k, v) in [
        ("format", "tx-terminology/1"),
        ("complete", "true"),
        ("requires", r#"["identifier-text","fhir-reading"]"#),
        ("grammar", r#""snomed""#),
        ("order", r#"{"expansion":["stored"]}"#),
        ("compatibility", r#"{"displayDesignation":"none"}"#),
        (
            "displayContexts",
            &format!(
                r#"{{"relations":["{display_refset_code}"],"preferred":"900000000000548007"}}"#
            ),
        ),
        ("languages", r#"["en","es"]"#),
    ] {
        db.execute("INSERT INTO meta VALUES(?,?)", [k, v]).unwrap();
    }
    // item uses: 1 = FSN, 2 = Synonym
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

    // Concepts:
    // 1: 73211009 Diabetes mellitus (root)
    // 2: 11530004 Brittle diabetes mellitus (child of 73211009; has synonym "Labile brittle diabetes")
    // 3: 89731009 Postharmastomum suis (ES FSN only, EN FSN + EN preferred synonym in US refset)
    // 4: 41848811000001103 Rat Epithelia ... (preferred in UK drug refset, NOT in GB/US dialect refset)
    // 5: 22222001 UK clinical concept (preferred in GB English refset 900000000000508004)
    // 6: 900000000000548007 Preferred acceptability
    // 7: 900000000000509007 US English refset
    // 8: 900000000000508004 GB English refset
    // 9: 999000691000001104 UK Drug refset (non-dialect refset)
    // 10: 116680003 Is a
    let concepts = [
        (1, "73211009", "Diabetes mellitus"),
        (2, "11530004", "Brittle diabetes mellitus"),
        (3, "89731009", "Postharmastomum suis"),
        (4, "41848811000001103", "Rat Epithelia 50mcg"),
        (5, "22222001", "Paracetamol"),
        (6, "900000000000548007", "Preferred"),
        (7, "900000000000509007", "US English"),
        (8, "900000000000508004", "GB English"),
        (9, "999000691000001104", "UK Drug"),
        (10, "116680003", "Is a"),
    ];
    for (id, code, disp) in concepts {
        db.execute(
            "INSERT INTO concept VALUES(?,1,?,1,?)",
            params![id, code, disp],
        )
        .unwrap();
    }

    // Properties:
    // 1: parent (is-a)
    // 2: refset US (900000000000509007)
    // 3: refset GB (900000000000508004)
    // 4: refset UK Drug (999000691000001104)
    db.execute(
        "INSERT INTO property(id,cs_id,code,uri,shape,subject_kind,subsumption,refinable,by_target,fhir_code,lookup_rank) VALUES(1,1,'116680003','http://snomed.info/sct/116680003','link','concept',1,1,1,'parent',1)",
        [],
    )
    .unwrap();
    db.execute(
        "INSERT INTO property(id,cs_id,code,concept_id,shape,role,subject_kind) VALUES
         (2,1,'900000000000509007',7,'record','language','item'),
         (3,1,'900000000000508004',8,'record','language','item'),
         (4,1,'999000691000001104',9,'record','language','item')",
        [],
    )
    .unwrap();
    db.execute(
        r#"INSERT INTO filter(code,operators,reads) VALUES('constraint','["="]','"grammar"')"#,
        [],
    )
    .unwrap();

    // Hierarchy: 2 -> 1 (11530004 is-a 73211009)
    db.execute("INSERT INTO link VALUES(2,1,0,1,1,0)", [])
        .unwrap();
    db.execute("INSERT INTO ix_in VALUES(1,1,1,0,0,2)", [])
        .unwrap();
    db.execute(
        "INSERT INTO ix_set VALUES(4,0,1,1,1,?)",
        params![roaring([2])],
    )
    .unwrap();
    for kind in [1, 2, 3] {
        db.execute(
            "INSERT INTO ix_set VALUES(?,0,0,0,10,?)",
            params![kind, roaring(1..=10)],
        )
        .unwrap();
    }

    // Items (descriptions)
    let items: &[(i64, i64, &str, i64, &str, i64)] = &[
        (101, 1, "en", 1, "Diabetes mellitus (disorder)", 2),
        (102, 1, "en", 2, "Diabetes mellitus", 0),
        (103, 2, "en", 1, "Brittle diabetes mellitus (disorder)", 2),
        (104, 2, "en", 2, "Brittle diabetes mellitus", 0),
        (105, 2, "en", 2, "Labile brittle diabetes", 2),
        // Concept 3 (89731009): Spanish FSN + English FSN + English Synonym (preferred in US)
        (106, 3, "es", 1, "Postharmastomum suis (organismo)", 2),
        (107, 3, "en", 1, "Postharmastomum suis (organism)", 2),
        (108, 3, "en", 2, "Postharmastomum suis", 0),
        // Concept 4 (41848811000001103): English FSN + English Synonym (preferred in UK Drug refset ONLY, rank 1)
        (
            109,
            4,
            "en",
            1,
            "Rat Epithelia 50mcg (real clinical drug)",
            2,
        ),
        (110, 4, "en", 2, "Rat Epithelia 50mcg", 1),
        // Concept 5 (22222001): English FSN + English Synonym (preferred in GB English refset)
        (111, 5, "en", 1, "Paracetamol (substance)", 2),
        (112, 5, "en", 2, "Paracetamol", 0),
    ];
    for &(id, cid, lang, use_id, text, rank) in items {
        db.execute(
            "INSERT INTO item VALUES(?,?,0,NULL,1,?,?,?,1,0,?)",
            params![id, cid, lang, use_id, text, rank],
        )
        .unwrap();
        db.execute(
            "INSERT INTO ix_text_item(rowid, text) VALUES(?, ?)",
            params![id, text],
        )
        .unwrap();
    }

    // Language refset acceptability records (target_id = 6 = Preferred):
    // 102, 104, 108 preferred in US (relation 2)
    // 110 preferred in UK Drug (relation 4)
    // 112 preferred in GB (relation 3)
    for (rel, item_id) in [(2, 102), (2, 104), (2, 108), (4, 110), (3, 112)] {
        db.execute(
            "INSERT INTO record VALUES(?,?,0,6,1,NULL)",
            params![rel, item_id],
        )
        .unwrap();
    }
}

/// PR #542 (HL7 CPT v2): CPT expression display is parts' displays joined by `" | "`,
/// validated against supplied display; inactive parts mark the expression inactive;
/// HCPCS modifiers work without modifier 59; `kind`, `mod-*`, and `code in` ranges work.
#[test]
fn bug1_cpt_v2_expressions_displays_and_filters() {
    let dir = tempdir().unwrap();
    let path = dir.path().join("cpt.db");
    build_synthetic_cpt(&path);
    let catalog = Arc::new(Catalog::load(vec![path], vec![]).unwrap());

    let validate = |code: &str, display: Option<&str>| {
        let mut ps = vec![
            json!({"name": "url", "valueUri": CPT}),
            json!({"name": "code", "valueCode": code}),
        ];
        if let Some(d) = display {
            ps.push(json!({"name": "display", "valueString": d}));
        }
        let body = json!({"resourceType": "Parameters", "parameter": ps});
        let view = catalog.view(vec![], &body);
        execute_release(Release::R5, &view, "CodeSystem", "validate-code", &body).unwrap()
    };

    // 1. Joined display accepted, wrong display rejected
    let ok = validate(
        "92523:25",
        Some("Speech sound production evaluation | Significant, separately identifiable E/M"),
    );
    assert_eq!(param(&ok, "result").unwrap()["valueBoolean"], true, "{ok}");
    assert_eq!(
        param(&ok, "display").unwrap()["valueString"],
        "Speech sound production evaluation | Significant, separately identifiable E/M"
    );

    let bad_disp = validate("92523:25", Some("Speech sound production evaluation"));
    assert_eq!(param(&bad_disp, "result").unwrap()["valueBoolean"], false);

    // 2. Multi-code + HCPCS modifier without 59 + inactive part propagation
    let multi = validate("92523:0001F:1P:LT", None);
    assert_eq!(param(&multi, "result").unwrap()["valueBoolean"], true, "{multi}");
    assert!(param(&multi, "inactive").is_none());

    let inactive_expr = validate("0042T:25", None);
    assert_eq!(param(&inactive_expr, "result").unwrap()["valueBoolean"], true);
    assert_eq!(param(&inactive_expr, "inactive").unwrap()["valueBoolean"], true);

    // 3. Invalid modifier rule (mod-cat-II after cat-I)
    let bad_mod = validate("92523:1P", None);
    assert_eq!(param(&bad_mod, "result").unwrap()["valueBoolean"], false);
    assert!(bad_mod.to_string().contains("Category II modifier"), "{bad_mod}");

    // 4. Filters: kind = expression (open), mod-cat-II = true, code in range
    let expand_filter = |prop: &str, op: &str, val: &str| {
        let body = json!({
            "resourceType": "Parameters",
            "parameter": [{
                "name": "valueSet",
                "resource": {
                    "resourceType": "ValueSet",
                    "url": "http://example.org/vs/cpt-f",
                    "status": "active",
                    "compose": {"include": [{"system": CPT, "filter": [{"property": prop, "op": op, "value": val}]}]}
                }
            }]
        });
        let view = catalog.view(vec![], &body);
        execute_release(Release::R5, &view, "ValueSet", "expand", &body).unwrap()
    };

    let mod_cat2 = expand_filter("mod-cat-II", "=", "true");
    let codes: Vec<&str> = mod_cat2["expansion"]["contains"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["code"].as_str().unwrap())
        .collect();
    assert_eq!(codes, vec!["1P"]);

    let range = expand_filter("code", "in", "0001F-0099Z, 92523");
    let range_codes: Vec<&str> = range["expansion"]["contains"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["code"].as_str().unwrap())
        .collect();
    assert_eq!(range_codes, vec!["92523", "0001F", "0042T"]);

    let kind_expr = expand_filter("kind", "=", "expression");
    assert!(
        kind_expr["expansion"]["extension"]
            .as_array()
            .unwrap()
            .iter()
            .any(|e| e["url"].as_str().is_some_and(|u| u.ends_with("valueset-unclosed"))
                && e["valueBoolean"] == true),
        "kind = expression must be unclosed: {kind_expr}"
    );

    // 5. $lookup of CPT expression emits copyright once, kind=expression, code/modifier + displays
    let lookup_body = json!({
        "resourceType": "Parameters",
        "parameter": [
            {"name": "system", "valueUri": CPT},
            {"name": "code", "valueCode": "0042T:25:LT"}
        ]
    });
    let lookup_scope = fhirsmith_next::client_statements::Scope::start();
    let view = catalog.view(vec![], &lookup_body);
    let looked = execute_release(Release::R5, &view, "CodeSystem", "lookup", &lookup_body).unwrap();
    assert_eq!(
        lookup_scope.statements(),
        vec![fhirsmith_next::client_statements::CPT_STATEMENT]
    );
    let props: Vec<(&str, &serde_json::Value)> = looked["parameter"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|p| p["name"] == "property")
        .map(|p| {
            let parts = p["part"].as_array().unwrap();
            let k = parts[0]["valueCode"].as_str().unwrap();
            let v = parts[1]
                .as_object()
                .unwrap()
                .iter()
                .find(|(pk, _)| pk.starts_with("value"))
                .unwrap()
                .1;
            (k, v)
        })
        .collect();
    assert_eq!(
        props.iter().filter(|(k, _)| *k == "copyright").count(),
        1,
        "copyright must appear once: {props:?}"
    );
    assert!(props.iter().any(|(k, v)| *k == "kind" && **v == "expression"));
    assert!(props.iter().any(|(k, v)| *k == "inactive" && **v == json!(true)));
    assert!(props.iter().any(|(k, v)| *k == "code" && **v == "0042T"));
    assert!(props.iter().any(|(k, v)| *k == "modifier" && **v == "25"));
    assert!(props.iter().any(|(k, v)| *k == "modifier" && **v == "LT"));

    // 6. Unknown CPT code emits NO copyright statement
    let miss_scope = fhirsmith_next::client_statements::Scope::start();
    let miss = validate("00000", None);
    assert_eq!(param(&miss, "result").unwrap()["valueBoolean"], false);
    assert!(
        miss_scope.statements().is_empty(),
        "unknown CPT code must not emit copyright statement"
    );

    // 7. Cached $expand hit replays the CPT copyright statement
    let expand_body = json!({
        "resourceType": "Parameters",
        "parameter": [{
            "name": "valueSet",
            "resource": {
                "resourceType": "ValueSet",
                "url": "http://example.org/vs/cpt-cached-stmt",
                "version": "1",
                "status": "active",
                "compose": {"include": [{"system": CPT, "filter": [{"property": "kind", "op": "=", "value": "cat-I"}]}]}
            }
        }]
    });
    let s1 = fhirsmith_next::client_statements::Scope::start();
    let v1 = catalog.view(vec![], &expand_body);
    let _ = execute_release(Release::R5, &v1, "ValueSet", "expand", &expand_body).unwrap();
    assert_eq!(
        s1.statements(),
        vec![fhirsmith_next::client_statements::CPT_STATEMENT]
    );
    let hits_before = catalog.reuse().expansions.hits();
    let s2 = fhirsmith_next::client_statements::Scope::start();
    let v2 = catalog.view(vec![], &expand_body);
    let _ = execute_release(Release::R5, &v2, "ValueSet", "expand", &expand_body).unwrap();
    assert!(catalog.reuse().expansions.hits() > hits_before);
    assert_eq!(
        s2.statements(),
        vec![fhirsmith_next::client_statements::CPT_STATEMENT]
    );
}

/// Bug 2: Dutch (`displayLanguage=nl`, `Accept-Language: nl-NL, nl;q=0.9`) validation of a
/// concept that only has an English default display must substitute `{4}` with the default
/// display name — never leak literal `{4}` or any `{N}` placeholder.
#[test]
fn bug2_dutch_no_valid_display_none_for_lang_ok_substitutes_placeholder_4() {
    let dir = tempdir().unwrap();
    let path = dir.path().join("sct.db");
    let ver = "http://snomed.info/sct/11000146104/version/20260930";
    build_synthetic_snomed(&path, ver, "900000000000509007");
    let catalog = Arc::new(Catalog::load(vec![path], vec![]).unwrap());

    let body = json!({
        "resourceType": "Parameters",
        "parameter": [
            {"name": "url", "valueUri": SCT},
            {"name": "code", "valueCode": "11530004"},
            {"name": "version", "valueString": ver},
            {"name": "displayLanguage", "valueCode": "nl"},
            {"name": "display", "valueString": "Brittle diabetes mellitus"},
            {"name": "__Accept-Language", "valueCode": "nl-NL, nl;q=0.9, en;q=0.4"}
        ]
    });
    let view = catalog.view(vec![], &body);
    let res = execute_release(Release::R3, &view, "CodeSystem", "validate-code", &body).unwrap();
    assert_eq!(param(&res, "result").unwrap()["valueBoolean"], true);
    let msg = param(&res, "message").unwrap()["valueString"]
        .as_str()
        .unwrap();
    assert!(
        !msg.contains("{4}") && !msg.contains("{0}"),
        "unsubstituted placeholder in Dutch message: {msg}"
    );
    assert_eq!(
        msg,
        "Er zijn geen geldige weergavenamen gevonden voor de code http://snomed.info/sct#11530004 voor taal/talen 'nl'. De weergavenaam 'Brittle diabetes mellitus' is de standaard weergavenaam"
    );

    // Also test when user supplies a non-preferred default-language synonym:
    // Dutch `{4}` must still emit the preferred default display (`Brittle diabetes mellitus`),
    // matching JS `tx/workers/validate.js` `[c.display, c.system, c.code, langSummary, ds]`.
    let syn_body = json!({
        "resourceType": "Parameters",
        "parameter": [
            {"name": "url", "valueUri": SCT},
            {"name": "code", "valueCode": "11530004"},
            {"name": "version", "valueString": ver},
            {"name": "displayLanguage", "valueCode": "nl"},
            {"name": "display", "valueString": "Labile brittle diabetes"},
            {"name": "__Accept-Language", "valueCode": "nl-NL, nl;q=0.9, en;q=0.4"}
        ]
    });
    let view = catalog.view(vec![], &syn_body);
    let syn_res =
        execute_release(Release::R3, &view, "CodeSystem", "validate-code", &syn_body).unwrap();
    assert_eq!(param(&syn_res, "result").unwrap()["valueBoolean"], true);
    let syn_msg = param(&syn_res, "message").unwrap()["valueString"]
        .as_str()
        .unwrap();
    assert_eq!(
        syn_msg,
        "Er zijn geen geldige weergavenamen gevonden voor de code http://snomed.info/sct#11530004 voor taal/talen 'nl'. De weergavenaam 'Brittle diabetes mellitus' is de standaard weergavenaam"
    );
}

/// Bug 3: SNOMED ECL `{{ D term = "L-B", language = en }}` splits the search term on
/// whitespace only (`["l-b"]`), so it must NOT match a description containing words starting
/// with `l` and `b` ("Labile brittle diabetes"), while `"lab brit"` DOES match.
#[test]
fn bug3_snomed_ecl_hyphenated_term_does_not_split_on_hyphen() {
    let dir = tempdir().unwrap();
    let path = dir.path().join("sct.db");
    let ver = "http://snomed.info/sct/83821000000107/version/20261021";
    build_synthetic_snomed(&path, ver, "900000000000508004");
    let catalog = Arc::new(Catalog::load(vec![path], vec![]).unwrap());

    let expand_ecl = |ecl: &str| {
        let body = json!({
            "resourceType": "Parameters",
            "parameter": [
                {
                    "name": "valueSet",
                    "resource": {
                        "resourceType": "ValueSet",
                        "url": "urn:test:ecl-term",
                        "status": "active",
                        "compose": {
                            "include": [{
                                "system": SCT,
                                "version": ver,
                                "filter": [{
                                    "property": "constraint",
                                    "op": "=",
                                    "value": ecl
                                }]
                            }]
                        }
                    }
                }
            ]
        });
        let view = catalog.view(vec![], &body);
        execute_release(Release::R4, &view, "ValueSet", "expand", &body).unwrap()
    };

    let res_hyphen = expand_ecl(r#"<< 73211009 {{ D term = "L-B", language = en }}"#);
    assert_eq!(
        res_hyphen["expansion"]["total"], 0,
        "L-B must not match Labile/Brittle separately: {res_hyphen}"
    );
    assert!(res_hyphen["expansion"].get("contains").is_none());

    // Positive control: whitespace-separated word prefixes still match
    let res_space = expand_ecl(r#"<< 73211009 {{ D term = "lab brit", language = en }}"#);
    assert_eq!(res_space["expansion"]["total"], 1);
    assert_eq!(res_space["expansion"]["contains"][0]["code"], "11530004");
}

/// Bug 4: SNOMED ES (`displayLanguage=es`) and SNOMED UK (`displayLanguage=en-GB`) `$expand`
/// with an inline `tx-resource` supplement selects the exact-language supplement designation
/// over Spanish FSN (`es`) or `en-US`-tagged base display (UK drug concept), and emits the
/// base `preferredForLanguage` + native FSN/Synonym in `contains[0].designation[]`.
#[test]
fn bug4_snomed_es_and_uk_expand_with_inline_supplement() {
    let dir = tempdir().unwrap();

    // Case A: SNOMED ES concept 89731009 (Spanish FSN, EN FSN, EN Synonym, no Spanish Synonym)
    let es_path = dir.path().join("sct-es.db");
    let es_ver = "http://snomed.info/sct/449081005/version/20250510";
    build_synthetic_snomed(&es_path, es_ver, "900000000000509007");
    let es_cat = Arc::new(Catalog::load(vec![es_path], vec![]).unwrap());

    let es_body = json!({
        "resourceType": "Parameters",
        "parameter": [
            {
                "name": "valueSet",
                "resource": {
                    "resourceType": "ValueSet",
                    "url": "urn:test:vs-es-supp",
                    "status": "active",
                    "compose": {
                        "include": [{
                            "system": SCT,
                            "version": es_ver,
                            "concept": [{"code": "89731009"}]
                        }]
                    },
                    "extension": [{
                        "url": "http://hl7.org/fhir/StructureDefinition/valueset-supplement",
                        "valueUri": "urn:test:supp-es"
                    }]
                }
            },
            {
                "name": "tx-resource",
                "resource": {
                    "resourceType": "CodeSystem",
                    "id": "supp-es",
                    "url": "urn:test:supp-es",
                    "version": "1.0.0",
                    "status": "active",
                    "content": "supplement",
                    "supplements": format!("{SCT}|{es_ver}"),
                    "concept": [{
                        "code": "89731009",
                        "designation": [{
                            "language": "es",
                            "value": "Supp-es 89731009"
                        }]
                    }]
                }
            },
            {"name": "useSupplement", "valueUri": "urn:test:supp-es"},
            {"name": "includeDesignations", "valueBoolean": true},
            {"name": "displayLanguage", "valueCode": "es"}
        ]
    });
    let view = es_cat.view(vec![], &es_body);
    let es_res = execute_release(Release::R3, &view, "ValueSet", "expand", &es_body).unwrap();
    let row = &es_res["expansion"]["contains"][0];
    assert_eq!(row["display"], "Supp-es 89731009", "ES row: {row}");
    let desigs: Vec<_> = row["designation"]
        .as_array()
        .unwrap()
        .iter()
        .map(|d| {
            (
                d["language"].as_str(),
                d["use"]["code"].as_str(),
                d["value"].as_str(),
            )
        })
        .collect();
    assert_eq!(
        desigs,
        vec![
            (
                Some("en-US"),
                Some("preferredForLanguage"),
                Some("Postharmastomum suis")
            ),
            (
                Some("es"),
                Some("900000000000003001"),
                Some("Postharmastomum suis (organismo)")
            ),
            (
                Some("en"),
                Some("900000000000003001"),
                Some("Postharmastomum suis (organism)")
            ),
            (
                Some("en"),
                Some("900000000000013009"),
                Some("Postharmastomum suis")
            ),
        ]
    );

    // Case B: SNOMED UK drug concept 41848811000001103 (base display tag en-US, no GB dialect)
    // vs UK clinical concept 22222001 (base display tag en-GB from GB English refset).
    let uk_path = dir.path().join("sct-uk.db");
    let uk_ver = "http://snomed.info/sct/83821000000107/version/20261021";
    build_synthetic_snomed(&uk_path, uk_ver, "900000000000508004");
    let uk_cat = Arc::new(Catalog::load(vec![uk_path], vec![]).unwrap());

    let uk_body = json!({
        "resourceType": "Parameters",
        "parameter": [
            {
                "name": "valueSet",
                "resource": {
                    "resourceType": "ValueSet",
                    "url": "urn:test:vs-uk-supp",
                    "status": "active",
                    "compose": {
                        "include": [{
                            "system": SCT,
                            "version": uk_ver,
                            "concept": [
                                {"code": "41848811000001103"},
                                {"code": "22222001"}
                            ]
                        }]
                    },
                    "extension": [{
                        "url": "http://hl7.org/fhir/StructureDefinition/valueset-supplement",
                        "valueUri": "urn:test:supp-uk"
                    }]
                }
            },
            {
                "name": "tx-resource",
                "resource": {
                    "resourceType": "CodeSystem",
                    "id": "supp-uk",
                    "url": "urn:test:supp-uk",
                    "version": "1.0.0",
                    "status": "active",
                    "content": "supplement",
                    "supplements": format!("{SCT}|{uk_ver}"),
                    "concept": [
                        {
                            "code": "41848811000001103",
                            "designation": [{
                                "language": "en-GB",
                                "value": "Supp-uk 41848811000001103"
                            }]
                        },
                        {
                            "code": "22222001",
                            "designation": [{
                                "language": "en-GB",
                                "value": "Supp-uk Paracetamol"
                            }]
                        }
                    ]
                }
            },
            {"name": "useSupplement", "valueUri": "urn:test:supp-uk"},
            {"name": "includeDesignations", "valueBoolean": true},
            {"name": "displayLanguage", "valueCode": "en-GB"}
        ]
    });
    let view = uk_cat.view(vec![], &uk_body);
    let uk_res = execute_release(Release::R3, &view, "ValueSet", "expand", &uk_body).unwrap();
    let drug = &uk_res["expansion"]["contains"][0];
    assert_eq!(
        drug["display"], "Supp-uk 41848811000001103",
        "UK drug row: {drug}"
    );
    let drug_desigs: Vec<_> = drug["designation"]
        .as_array()
        .unwrap()
        .iter()
        .map(|d| {
            (
                d["language"].as_str(),
                d["use"]["code"].as_str(),
                d["value"].as_str(),
            )
        })
        .collect();
    assert_eq!(
        drug_desigs,
        vec![
            (
                Some("en-US"),
                Some("preferredForLanguage"),
                Some("Rat Epithelia 50mcg")
            ),
            (
                Some("en"),
                Some("900000000000003001"),
                Some("Rat Epithelia 50mcg (real clinical drug)")
            ),
            (
                Some("en"),
                Some("900000000000013009"),
                Some("Rat Epithelia 50mcg")
            ),
        ]
    );

    // Control: concept 22222001 whose display refset IS GB English keeps its base en-GB display
    // (because Entry 0 preferredForLanguage with en-GB precedes the supplement in JS).
    let clinical = &uk_res["expansion"]["contains"][1];
    assert_eq!(
        clinical["display"], "Paracetamol",
        "UK clinical row: {clinical}"
    );
}

#[test]
#[ignore = "requires FHIRSMITH_EDITIONS real edition DBs"]
fn real_editions_wave1_all_four_bugs() {
    let root = crate::common::editions::edition_dir();
    let paths: Vec<PathBuf> = [
        "cpt-2023-t1.db",
        "sct-nl-20260930.db",
        "sct-uk-20261021.db",
        "sct-es-20250510.db",
    ]
    .into_iter()
    .map(|f| root.join(f))
    .collect();
    for p in &paths {
        assert!(
            p.is_file(),
            "missing required edition DB for real_editions_wave1_all_four_bugs: {}",
            p.display()
        );
    }
    let catalog = crate::common::editions::shared_catalog(&paths);

    // Bug 1: ed3-r3-00061 & ed3-r5-00061
    for (rel, code) in [(Release::R3, "92523:25"), (Release::R5, "77080:25")] {
        let body = json!({
            "resourceType": "Parameters",
            "parameter": [
                {"name": "url", "valueUri": CPT},
                {"name": "code", "valueCode": code},
                {"name": "display", "valueString": "Wrong CPT Display 3eaba5"}
            ]
        });
        let view = catalog.view(vec![], &body);
        let res = execute_release(rel, &view, "CodeSystem", "validate-code", &body).unwrap();
        assert_eq!(param(&res, "result").unwrap()["valueBoolean"], true);
        assert!(param(&res, "message").is_none(), "{res}");
        assert!(param(&res, "issues").is_none(), "{res}");
    }

    // Bug 2: ed3-r3-00167
    let nl_body = json!({
        "resourceType": "Parameters",
        "parameter": [
            {"name": "url", "valueUri": SCT},
            {"name": "code", "valueCode": "1179527004"},
            {"name": "version", "valueString": "http://snomed.info/sct/11000146104/version/20260930"},
            {"name": "displayLanguage", "valueCode": "nl"},
            {"name": "display", "valueString": "Lidocaine hydrochloride 40 mg/g and metronidazole 10 mg/g and sucralfate 70 mg/g cutaneous cream"},
            {"name": "__Accept-Language", "valueCode": "nl-NL, nl;q=0.9, en;q=0.4"}
        ]
    });
    let view = catalog.view(vec![], &nl_body);
    let nl_res =
        execute_release(Release::R3, &view, "CodeSystem", "validate-code", &nl_body).unwrap();
    assert_eq!(param(&nl_res, "result").unwrap()["valueBoolean"], true);
    let nl_msg = param(&nl_res, "message").unwrap()["valueString"]
        .as_str()
        .unwrap();
    assert!(!nl_msg.contains("{4}"), "{nl_msg}");
    assert_eq!(
        nl_msg,
        "Er zijn geen geldige weergavenamen gevonden voor de code http://snomed.info/sct#1179527004 voor taal/talen 'nl'. De weergavenaam 'Lidocaine hydrochloride 40 mg/g and metronidazole 10 mg/g and sucralfate 70 mg/g cutaneous cream' is de standaard weergavenaam"
    );

    // Bug 3: ed3-r4-00203
    let ecl_body = json!({
        "resourceType": "Parameters",
        "parameter": [
            {
                "name": "valueSet",
                "resource": {
                    "resourceType": "ValueSet",
                    "url": "urn:ed3:sct:uk:ecl1-75cb2a:r4:1",
                    "status": "active",
                    "compose": {
                        "include": [{
                            "system": SCT,
                            "version": "http://snomed.info/sct/83821000000107/version/20261021",
                            "filter": [{
                                "property": "constraint",
                                "op": "=",
                                "value": "<< 73211009 {{ D term = \"L-B\", language = en }}"
                            }]
                        }]
                    }
                }
            },
            {"name": "displayLanguage", "valueCode": "en-GB"},
            {"name": "count", "valueInteger": 6}
        ]
    });
    let view = catalog.view(vec![], &ecl_body);
    let ecl_res = execute_release(Release::R4, &view, "ValueSet", "expand", &ecl_body).unwrap();
    assert_eq!(ecl_res["expansion"]["total"], 0);
    assert!(ecl_res["expansion"].get("contains").is_none());

    // Bug 4a: ed3-r3-00195 (SNOMED ES + inline supplement)
    let es_body = json!({
        "resourceType": "Parameters",
        "parameter": [
            {
                "name": "valueSet",
                "resource": {
                    "resourceType": "ValueSet",
                    "url": "urn:ed3:sct:es:vs-supp-c492df:r3:2",
                    "status": "active",
                    "compose": {
                        "include": [{
                            "system": SCT,
                            "version": "http://snomed.info/sct/449081005/version/20250510",
                            "concept": [{"code": "89731009"}]
                        }]
                    },
                    "extension": [{
                        "url": "http://hl7.org/fhir/StructureDefinition/valueset-supplement",
                        "valueUri": "urn:ed3:sct-supp:es:c492df:r3:2"
                    }]
                }
            },
            {
                "name": "tx-resource",
                "resource": {
                    "resourceType": "CodeSystem",
                    "id": "ed3-sct-supp-es-c492df",
                    "url": "urn:ed3:sct-supp:es:c492df:r3:2",
                    "version": "1.0.0",
                    "status": "active",
                    "content": "supplement",
                    "supplements": "http://snomed.info/sct|http://snomed.info/sct/449081005/version/20250510",
                    "concept": [{
                        "code": "89731009",
                        "designation": [{"language": "es", "value": "Supp-es 89731009 c492df"}]
                    }]
                }
            },
            {"name": "useSupplement", "valueUri": "urn:ed3:sct-supp:es:c492df:r3:2"},
            {"name": "includeDesignations", "valueBoolean": true},
            {"name": "displayLanguage", "valueCode": "es"}
        ]
    });
    let view = catalog.view(vec![], &es_body);
    let es_res = execute_release(Release::R3, &view, "ValueSet", "expand", &es_body).unwrap();
    let es_row = &es_res["expansion"]["contains"][0];
    assert_eq!(es_row["display"], "Supp-es 89731009 c492df");
    assert_eq!(es_row["designation"][0]["language"], "en-US");
    assert_eq!(
        es_row["designation"][0]["use"]["code"],
        "preferredForLanguage"
    );
    // Task 268 Bug Q2: within the same SNOMED rank (rank 2 FSNs), descriptions order by
    // ascending numeric description SCTID (`external_id`), matching Classic `cs-snomed.js`
    // and PR #489 `6b858b40` (`832687017` en < `1062357012` es).
    assert_eq!(es_row["designation"][1]["language"], "en");
    assert_eq!(
        es_row["designation"][1]["use"]["code"],
        "900000000000003001"
    );
    assert_eq!(
        es_row["designation"][1]["value"],
        "Postharmastomum suis (organism)"
    );
    assert_eq!(es_row["designation"][2]["language"], "es");
    assert_eq!(
        es_row["designation"][2]["use"]["code"],
        "900000000000003001"
    );
    assert_eq!(
        es_row["designation"][2]["value"],
        "Postharmastomum suis (organismo)"
    );

    // Bug 4b: ed3-r3-00200 (SNOMED UK + inline supplement)
    let uk_body = json!({
        "resourceType": "Parameters",
        "parameter": [
            {
                "name": "valueSet",
                "resource": {
                    "resourceType": "ValueSet",
                    "url": "urn:ed3:sct:uk:vs-supp-b89cf5:r3:0",
                    "status": "active",
                    "compose": {
                        "include": [{
                            "system": SCT,
                            "version": "http://snomed.info/sct/83821000000107/version/20261021",
                            "concept": [{"code": "41848811000001103"}]
                        }]
                    },
                    "extension": [{
                        "url": "http://hl7.org/fhir/StructureDefinition/valueset-supplement",
                        "valueUri": "urn:ed3:sct-supp:uk:b89cf5:r3:0"
                    }]
                }
            },
            {
                "name": "tx-resource",
                "resource": {
                    "resourceType": "CodeSystem",
                    "id": "ed3-sct-supp-uk-b89cf5",
                    "url": "urn:ed3:sct-supp:uk:b89cf5:r3:0",
                    "version": "1.0.0",
                    "status": "active",
                    "content": "supplement",
                    "supplements": "http://snomed.info/sct|http://snomed.info/sct/83821000000107/version/20261021",
                    "concept": [{
                        "code": "41848811000001103",
                        "designation": [{"language": "en-GB", "value": "Supp-uk 41848811000001103 b89cf5"}]
                    }]
                }
            },
            {"name": "useSupplement", "valueUri": "urn:ed3:sct-supp:uk:b89cf5:r3:0"},
            {"name": "includeDesignations", "valueBoolean": true},
            {"name": "displayLanguage", "valueCode": "en-GB"}
        ]
    });
    let view = catalog.view(vec![], &uk_body);
    let uk_res = execute_release(Release::R3, &view, "ValueSet", "expand", &uk_body).unwrap();
    let uk_row = &uk_res["expansion"]["contains"][0];
    assert_eq!(uk_row["display"], "Supp-uk 41848811000001103 b89cf5");
    assert_eq!(uk_row["designation"][0]["language"], "en-US");
    assert_eq!(
        uk_row["designation"][0]["use"]["code"],
        "preferredForLanguage"
    );
    assert_eq!(
        uk_row["designation"][0]["value"],
        "Rat Epithelia 50micrograms/ml solution for skin prick test (Inmunotek)"
    );
    assert_eq!(
        uk_row["designation"][1]["use"]["code"],
        "900000000000003001"
    );
    assert_eq!(
        uk_row["designation"][2]["use"]["code"],
        "900000000000013009"
    );
}
