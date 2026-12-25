//! Task 242 parity regressions for ECL, SNOMED multi-focus SCG `$lookup`, `$validate-code`,
//! and CodeSystem resource `$lookup` hierarchy/supplement ordering:
//! 1. ECL dialect acceptability accepts `preferred` and `acceptable` (case-insensitive)
//!    alongside `prefer` and `accept` (`ecl-r4-00018`, `ecl-r5-00001`, `ecl-r5-00119`, `ecl-r5-00128`).
//! 2. ECL `((<<X) OR (*)) MINUS ...` collapses disjunction with `*` (including parenthesised `(*)`)
//!    to wildcard system order (`ecl-r5-00137`).
//! 3. Multi-focus SNOMED SCG `$lookup` (`A + B : { attr = val }`, `property=*`) omits focus-concept
//!    properties and emits only the expression's refinements (plus `inactive`/`notSelectable`)
//!    (`pdeep-r5-00430`).
//! 4. `$validate-code` abstract + inactive concept under `abstract=false` & `activeOnly=true`
//!    omits `STATUS_CODE_WARNING_CODE` (`vvs-r5-00198`).
//! 5. `$validate-code` `CodeableConcept` against a whole-system include ValueSet emits
//!    `Unknown_Code_in_Version` per coding (`vcombo-r4-00030`, `vcombo-r4-00036`,
//!    `vcombo-r4-00039`), and with `activeOnly=true` overwrites `INACTIVE_CONCEPT_FOUND`
//!    expression to the last `activeOnly`-excluded coding (`vcombo-r5-00036`).
//! 6. `$lookup` on CodeSystem resources emits `description: ""` for hierarchy `parent` / derived
//!    `child` when the relative has no display (`lk-r5-00114`), and orders supplement properties
//!    after derived `child` and hierarchy `parent` properties (`lk-r5-00144`).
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

fn param<'a>(answer: &'a Value, name: &str) -> Vec<&'a Value> {
    answer["parameter"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|p| p["name"] == name)
        .collect()
}

fn issues_with_expr(answer: &Value) -> Vec<(String, String, Vec<String>, String)> {
    param(answer, "issues")
        .into_iter()
        .flat_map(|p| {
            p["resource"]["issue"]
                .as_array()
                .into_iter()
                .flatten()
                .map(|i| {
                    let msg_id = i["extension"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .find(|e| {
                            e["url"]
                                == "http://hl7.org/fhir/StructureDefinition/operationoutcome-message-id"
                        })
                        .and_then(|e| e["valueString"].as_str())
                        .unwrap_or_default()
                        .to_owned();
                    let expr = i["expression"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter_map(|e| e.as_str().map(str::to_owned))
                        .collect();
                    (
                        i["severity"].as_str().unwrap_or_default().to_owned(),
                        msg_id,
                        expr,
                        i["details"]["text"].as_str().unwrap_or_default().to_owned(),
                    )
                })
        })
        .collect()
}

fn build_snomed_fixture(path: &std::path::Path) {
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
        "url": "http://snomed.info/sct",
        "version": version,
        "name": "SNOMED CT International Edition",
        "title": "SNOMED CT International Edition",
        "status": "active",
        "content": "complete",
        "compositional": true,
        "hierarchyMeaning": "is-a"
    })
    .to_string();
    db.execute(
        "INSERT INTO code_system VALUES(1,'http://snomed.info/sct',?,'SNOMED CT International Edition','SNOMED CT International Edition',NULL,'2026-07-01','complete',1,'is-a','en',1,1,12,11,?)",
        params![version, resource],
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
            r#"{"relations":["900000000000509007","900000000000508004"],"preferred":"900000000000548007"}"#,
        ),
        ("implicitValueSets", r#"[{"grammar":"fhir_vs"}]"#),
        (
            "compatibility",
            r#"{"generalizesLeavesOutFocus":true,"wholeSystemIncludeActiveOnly":true,"isAListsFocusFirst":true,"lookupOmitsTextDefinitions":true,"expansionDeclaresProperties":false,"expansionNeverNests":true}"#,
        ),
        ("ix.ix_word.format", "text-match/1"),
        ("ix.ix_word.stemmers", r#"{"en":"natural:PorterStemmer"}"#),
        ("languages", r#"["en"]"#),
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
    // Active concepts are ids 1..=11, inactive concepts follow (tx-terminology/1 invariant):
    //  1: 101009 (active)   Quilonia ethiopica
    //  2: 102002 (active)   Hemoglobin Okaloosa
    //  3: 103007 (active)   Squirrel fibroma virus
    //  4: 138875005         SNOMED CT Concept
    //  5: 404684003         Clinical finding
    //  6: 73211009          Diabetes mellitus
    //  7: 363698007         Finding site
    //  8: 39607008          Lung structure
    //  9: 900000000000508004 GB English
    // 10: 900000000000509007 US English
    // 11: 900000000000548007 Preferred
    // 12: 900000000000549004 Acceptable
    // 13: 100005 (inactive) SNOMED RT Concept
    db.execute(
        "UPDATE code_system SET concept_count=13, active_count=12 WHERE cs_id=1",
        [],
    )
    .unwrap();
    for (id, code, active, display) in [
        (1, "101009", 1, "Quilonia ethiopica"),
        (2, "102002", 1, "Hemoglobin Okaloosa"),
        (3, "103007", 1, "Squirrel fibroma virus"),
        (4, "138875005", 1, "SNOMED CT Concept"),
        (5, "404684003", 1, "Clinical finding"),
        (6, "73211009", 1, "Diabetes mellitus"),
        (7, "363698007", 1, "Finding site"),
        (8, "39607008", 1, "Lung structure"),
        (9, "900000000000508004", 1, "GB English"),
        (10, "900000000000509007", 1, "US English"),
        (11, "900000000000548007", 1, "Preferred"),
        (12, "900000000000549004", 1, "Acceptable"),
        (13, "100005", 0, "SNOMED RT Concept"),
    ] {
        db.execute(
            "INSERT INTO concept VALUES(?,1,?,?,?)",
            params![id, code, active, display],
        )
        .unwrap();
    }
    db.execute(
        "INSERT INTO property(id,cs_id,code,fhir_code,uri,display,shape,subject_kind,subsumption,refinable,by_target) VALUES(1,1,'116680003','parent','http://snomed.info/sct/116680003','Is a','link','concept',1,1,1)",
        [],
    )
    .unwrap();
    db.execute(
        "INSERT INTO property(id,cs_id,code,fhir_code,display,concept_id,shape,subject_kind,refinable,by_target) VALUES(2,1,'363698007','363698007','Finding site',7,'link','concept',1,1)",
        [],
    )
    .unwrap();
    db.execute(
        "INSERT INTO property(id,cs_id,code,fhir_code,display,shape,fhir_type,subject_kind) VALUES(3,1,'effectiveTime','effectiveTime','effectiveTime','literal','dateTime','concept')",
        [],
    )
    .unwrap();
    db.execute(
        "INSERT INTO property(id,cs_id,code,display,concept_id,shape,role,subject_kind) VALUES(4,1,'900000000000508004','GB English',9,'record','language','item')",
        [],
    )
    .unwrap();
    db.execute(
        "INSERT INTO property(id,cs_id,code,display,concept_id,shape,role,subject_kind) VALUES(5,1,'900000000000509007','US English',10,'record','language','item')",
        [],
    )
    .unwrap();
    db.execute(
        r#"INSERT INTO filter(code,operators,reads) VALUES('constraint','["="]','"grammar"')"#,
        [],
    )
    .unwrap();
    // Hierarchy: 404684003 -> 138875005, 73211009 -> 404684003
    db.execute("INSERT INTO link VALUES(5,1,0,4,1,0)", [])
        .unwrap();
    db.execute("INSERT INTO link VALUES(6,1,0,5,1,0)", [])
        .unwrap();
    // effectiveTime on focus concepts so we can verify multi-focus omits them
    db.execute("INSERT INTO literal VALUES(5,3,0,'2004-01-31',1,0)", [])
        .unwrap();
    db.execute("INSERT INTO literal VALUES(6,3,0,'2002-01-31',1,0)", [])
        .unwrap();
    // Designations
    for (item_id, cid, text, pref) in [
        (101, 1, "Quilonia ethiopica", 1),
        (102, 2, "Hemoglobin Okaloosa", 1),
        (103, 3, "Squirrel fibroma virus", 1),
        (104, 4, "SNOMED CT Concept", 1),
        (105, 5, "Clinical finding", 1),
        (106, 6, "Diabetes mellitus", 1),
        (107, 7, "Finding site", 1),
        (108, 8, "Lung structure", 1),
        (109, 13, "SNOMED RT Concept", 1),
    ] {
        db.execute(
            "INSERT INTO item VALUES(?,?,0,?,1,'en',2,?,1,?,0)",
            params![item_id, cid, item_id.to_string(), text, pref],
        )
        .unwrap();
    }
    // Language acceptability records:
    // item 105 (Clinical finding): GB acceptable (12), US preferred (11)
    // item 106 (Diabetes mellitus): GB preferred (11), US acceptable (12)
    db.execute("INSERT INTO record VALUES(4,105,0,12,1,NULL)", [])
        .unwrap();
    db.execute("INSERT INTO record VALUES(5,105,0,11,1,NULL)", [])
        .unwrap();
    db.execute("INSERT INTO record VALUES(4,106,0,11,1,NULL)", [])
        .unwrap();
    db.execute("INSERT INTO record VALUES(5,106,0,12,1,NULL)", [])
        .unwrap();
}

#[test]
fn ecl_dialect_accepts_preferred_and_acceptable_synonyms() {
    // ecl-r4-00018, ecl-r5-00001, ecl-r5-00119, ecl-r5-00128:
    // Both `preferred`/`acceptable` and `prefer`/`accept` compile identically and evaluate
    // cleanly in $expand.
    assert_eq!(
        ecl_compile::compile("* {{ D dialect = en-GB (acceptable) }}").unwrap(),
        ecl_compile::compile("* {{ D dialect = en-GB (accept) }}").unwrap()
    );
    assert_eq!(
        ecl_compile::compile("* {{ D dialect = en-US (preferred) }}").unwrap(),
        ecl_compile::compile("* {{ D dialect = en-US (prefer) }}").unwrap()
    );
    assert_eq!(
        ecl_compile::compile("* {{ D dialect = (en-GB (ACCEPTABLE) en-US (PREFERRED)) }}").unwrap(),
        ecl_compile::compile("* {{ D dialect = (en-GB (accept) en-US (prefer)) }}").unwrap()
    );

    let dir = tempdir().unwrap();
    let db_path = dir.path().join("sct-ecl.db");
    build_snomed_fixture(&db_path);
    let catalog = Arc::new(Catalog::load(vec![db_path], vec![]).unwrap());

    let p_gb_acc = json!({
        "resourceType": "Parameters",
        "parameter": [{
            "name": "url",
            "valueUri": "http://snomed.info/sct?fhir_vs=ecl/* {{ D dialect = en-GB (acceptable) }}"
        }]
    });
    let res = execute(
        &catalog.view(vec![], &p_gb_acc),
        "ValueSet",
        "expand",
        &p_gb_acc,
    )
    .unwrap();
    let codes: Vec<&str> = res["expansion"]["contains"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|c| c["code"].as_str())
        .collect();
    assert_eq!(codes, vec!["404684003"], "{res}");

    let p_us_pref = json!({
        "resourceType": "Parameters",
        "parameter": [{
            "name": "url",
            "valueUri": "http://snomed.info/sct?fhir_vs=ecl/* {{ D dialect = en-US (preferred) }}"
        }]
    });
    let res = execute(
        &catalog.view(vec![], &p_us_pref),
        "ValueSet",
        "expand",
        &p_us_pref,
    )
    .unwrap();
    let codes: Vec<&str> = res["expansion"]["contains"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|c| c["code"].as_str())
        .collect();
    assert_eq!(codes, vec!["404684003"], "{res}");
}

#[test]
fn ecl_or_with_parenthesised_wildcard_uses_system_order() {
    // ecl-r5-00137: `((<<73211009) OR (*)) MINUS (>!73211009)` must collapse `OR (*)` to
    // wildcard system order, so concept 101009 (id 1) is at index 0 and offset=1 starts at 102002.
    let dir = tempdir().unwrap();
    let db_path = dir.path().join("sct-wildcard.db");
    build_snomed_fixture(&db_path);
    let catalog = Arc::new(Catalog::load(vec![db_path], vec![]).unwrap());

    let p = json!({
        "resourceType": "Parameters",
        "parameter": [
            {
                "name": "valueSet",
                "resource": {
                    "resourceType": "ValueSet",
                    "url": "urn:test:ecl:wildcard-or",
                    "status": "active",
                    "compose": {
                        "include": [{
                            "system": "http://snomed.info/sct",
                            "filter": [{
                                "property": "constraint",
                                "op": "=",
                                "value": "((<<73211009) OR (*)) MINUS (>!73211009)"
                            }]
                        }]
                    }
                }
            },
            {"name": "offset", "valueInteger": 1},
            {"name": "count", "valueInteger": 2}
        ]
    });
    let res = execute(&catalog.view(vec![], &p), "ValueSet", "expand", &p).unwrap();
    let codes: Vec<&str> = res["expansion"]["contains"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|c| c["code"].as_str())
        .collect();
    assert_eq!(codes, vec!["102002", "103007"], "{res}");
}

#[test]
fn snomed_multi_focus_scg_lookup_omits_focus_concept_properties() {
    // pdeep-r5-00430: `404684003 + 73211009 : { 363698007 = 39607008 }` with `property=*`
    // emits only inactive, refinement 363698007, and notSelectable (not effectiveTime/parent/child).
    let dir = tempdir().unwrap();
    let db_path = dir.path().join("sct-multifocus.db");
    build_snomed_fixture(&db_path);
    let catalog = Arc::new(Catalog::load(vec![db_path], vec![]).unwrap());

    let p = json!({
        "resourceType": "Parameters",
        "parameter": [
            {"name": "system", "valueUri": "http://snomed.info/sct"},
            {"name": "code", "valueCode": "404684003 + 73211009 : { 363698007 = 39607008 }"},
            {"name": "property", "valueCode": "*"}
        ]
    });
    let res = execute(&catalog.view(vec![], &p), "CodeSystem", "lookup", &p).unwrap();
    let prop_codes: Vec<&str> = param(&res, "property")
        .into_iter()
        .filter_map(|prop| {
            prop["part"]
                .as_array()?
                .iter()
                .find(|part| part["name"] == "code")?
                .get("valueCode")?
                .as_str()
        })
        .collect();
    assert_eq!(
        prop_codes,
        vec!["inactive", "363698007", "notSelectable"],
        "{res}"
    );

    // Single-focus SCG expression still inherits focus concept properties (effectiveTime, parent).
    let p_single = json!({
        "resourceType": "Parameters",
        "parameter": [
            {"name": "system", "valueUri": "http://snomed.info/sct"},
            {"name": "code", "valueCode": "73211009 : { 363698007 = 39607008 }"},
            {"name": "property", "valueCode": "*"}
        ]
    });
    let res_single = execute(
        &catalog.view(vec![], &p_single),
        "CodeSystem",
        "lookup",
        &p_single,
    )
    .unwrap();
    let single_codes: Vec<&str> = param(&res_single, "property")
        .into_iter()
        .filter_map(|prop| {
            prop["part"]
                .as_array()?
                .iter()
                .find(|part| part["name"] == "code")?
                .get("valueCode")?
                .as_str()
        })
        .collect();
    assert!(
        single_codes.contains(&"effectiveTime")
            && single_codes.contains(&"parent")
            && single_codes.contains(&"363698007"),
        "{res_single}"
    );
}

#[test]
fn validate_abstract_and_inactive_omits_status_code_warning_code() {
    // vvs-r5-00198: concept that is BOTH abstract (notSelectable) AND inactive under
    // `abstract=false` & `activeOnly=true` emits ABSTRACT_CODE_NOT_ALLOWED and
    // INACTIVE_CONCEPT_FOUND, but omits STATUS_CODE_WARNING_CODE.
    let cs = json!({
        "resourceType": "CodeSystem",
        "url": "urn:test:cs:abs-inact",
        "version": "1.0",
        "status": "active",
        "content": "complete",
        "property": [
            {"code": "inactive", "uri": "http://hl7.org/fhir/concept-properties#inactive", "type": "boolean"},
            {"code": "notSelectable", "uri": "http://hl7.org/fhir/concept-properties#notSelectable", "type": "boolean"}
        ],
        "concept": [{
            "code": "D1_2_C1",
            "display": "Abstract Inactive",
            "property": [
                {"code": "inactive", "valueBoolean": true},
                {"code": "notSelectable", "valueBoolean": true}
            ]
        }]
    });
    let vs = json!({
        "resourceType": "ValueSet",
        "url": "urn:test:vs:abs-inact",
        "status": "active",
        "compose": {"include": [{"system": "urn:test:cs:abs-inact"}]}
    });
    let res = run_with(
        vec![],
        "ValueSet",
        "validate-code",
        vec![
            json!({"name": "url", "valueUri": "urn:test:vs:abs-inact"}),
            json!({"name": "system", "valueUri": "urn:test:cs:abs-inact"}),
            json!({"name": "code", "valueCode": "D1_2_C1"}),
            json!({"name": "abstract", "valueBoolean": false}),
            json!({"name": "activeOnly", "valueBoolean": true}),
            tx(cs),
            tx(vs),
        ],
    );
    assert_eq!(param(&res, "result")[0]["valueBoolean"], false, "{res}");
    assert_eq!(param(&res, "inactive")[0]["valueBoolean"], true, "{res}");
    let iss = issues_with_expr(&res);
    let ids: Vec<&str> = iss.iter().map(|(_, id, _, _)| id.as_str()).collect();
    assert!(ids.contains(&"ABSTRACT_CODE_NOT_ALLOWED"), "{iss:?}");
    assert!(ids.contains(&"INACTIVE_CONCEPT_FOUND"), "{iss:?}");
    assert!(
        !ids.contains(&"STATUS_CODE_WARNING_CODE"),
        "abstract refusal must not also emit STATUS_CODE_WARNING_CODE: {iss:?}"
    );
}

#[test]
fn validate_codeable_concept_unknown_code_and_active_only_inactive_path() {
    let cs = json!({
        "resourceType": "CodeSystem",
        "url": "urn:test:vc:cs",
        "version": "1.0",
        "status": "active",
        "content": "complete",
        "property": [
            {"code": "inactive", "uri": "http://hl7.org/fhir/concept-properties#inactive", "type": "boolean"},
            {"code": "status", "uri": "http://hl7.org/fhir/concept-properties#status", "type": "code"}
        ],
        "concept": [
            {
                "code": "A2",
                "display": "Alpha Retired",
                "property": [
                    {"code": "inactive", "valueBoolean": true},
                    {"code": "status", "valueCode": "retired"}
                ]
            },
            {"code": "B2", "display": "Beta Active"}
        ]
    });
    let vs_all = json!({
        "resourceType": "ValueSet",
        "url": "urn:test:vc:vs-all",
        "version": "1.0",
        "status": "active",
        "compose": {"include": [{"system": "urn:test:vc:cs"}]}
    });

    // vcombo-r4-00030 / vcombo-r4-00036 / vcombo-r4-00039: two unknown BAD_CODE codings in a
    // whole-system include ValueSet both emit Unknown_Code_in_Version at their own indices.
    let res_unknown = run_with(
        vec![],
        "ValueSet",
        "validate-code",
        vec![
            json!({"name": "url", "valueUri": "urn:test:vc:vs-all"}),
            json!({
                "name": "codeableConcept",
                "valueCodeableConcept": {
                    "coding": [
                        {"system": "urn:test:vc:cs", "code": "BAD_CODE"},
                        {"system": "urn:test:vc:cs", "code": "BAD_CODE", "version": "1.0"},
                        {"system": "urn:test:vc:cs", "code": "B2", "version": "1.0"}
                    ]
                }
            }),
            tx(cs.clone()),
            tx(vs_all.clone()),
        ],
    );
    let unknown_exprs: Vec<Vec<String>> = issues_with_expr(&res_unknown)
        .into_iter()
        .filter(|(_, id, _, _)| id == "Unknown_Code_in_Version")
        .map(|(_, _, expr, _)| expr)
        .collect();
    assert_eq!(
        unknown_exprs,
        vec![
            vec!["CodeableConcept.coding[0].code".to_owned()],
            vec!["CodeableConcept.coding[1].code".to_owned()],
        ],
        "{res_unknown}"
    );

    // vcombo-r5-00036: two codings excluded by activeOnly=true overwrite INACTIVE_CONCEPT_FOUND
    // path to the last activeOnly-excluded coding (`CodeableConcept.coding[2]`).
    let res_inact = run_with(
        vec![],
        "ValueSet",
        "validate-code",
        vec![
            json!({"name": "url", "valueUri": "urn:test:vc:vs-all"}),
            json!({"name": "activeOnly", "valueBoolean": true}),
            json!({
                "name": "codeableConcept",
                "valueCodeableConcept": {
                    "coding": [
                        {"system": "urn:test:vc:cs", "code": "A2"},
                        {"system": "urn:test:vc:cs", "code": "B2"},
                        {"system": "urn:test:vc:cs", "code": "A2", "version": "1.0"}
                    ]
                }
            }),
            tx(cs),
            tx(vs_all),
        ],
    );
    let inact_exprs: Vec<Vec<String>> = issues_with_expr(&res_inact)
        .into_iter()
        .filter(|(_, id, _, _)| id == "INACTIVE_CONCEPT_FOUND")
        .map(|(_, _, expr, _)| expr)
        .collect();
    assert_eq!(
        inact_exprs,
        vec![vec!["CodeableConcept.coding[2]".to_owned()]],
        "{res_inact}"
    );
}

#[test]
fn lookup_resource_parent_empty_description_and_supplement_property_order() {
    // lk-r5-00114: hierarchy parent whose concept has no display still emits description: "".
    let cs = json!({
        "resourceType": "CodeSystem",
        "url": "urn:test:cs:dag",
        "version": "1.0",
        "status": "active",
        "content": "complete",
        "property": [
            {"code": "parent", "uri": "http://hl7.org/fhir/concept-properties#parent", "type": "code"},
            {"code": "category", "uri": "urn:test:prop:category", "type": "code"}
        ],
        "concept": [
            {
                "code": "C1",
                "property": [{"code": "category", "valueCode": "catB"}],
                "concept": [
                    {"code": "D1", "display": "Child D1"}
                ]
            },
            {
                "code": "DAG_SHARED",
                "display": "Shared DAG Child",
                "property": [
                    {"code": "parent", "valueCode": "C1"},
                    {"code": "category", "valueCode": "catA"}
                ]
            }
        ]
    });
    let res_dag = run_with(
        vec![],
        "CodeSystem",
        "lookup",
        vec![
            json!({"name": "system", "valueUri": "urn:test:cs:dag"}),
            json!({"name": "code", "valueCode": "DAG_SHARED"}),
            tx(cs.clone()),
        ],
    );
    // lk-r5-00114 (updated for PR #492 `91019b30` / ISS-11): hierarchy parent whose concept has
    // no display omits empty `description` (matching tx/cs/cs-cs.js `91019b30`).
    let last_prop = param(&res_dag, "property").last().copied().unwrap();
    assert_eq!(
        last_prop["part"],
        json!([
            {"name": "code", "valueCode": "parent"},
            {"name": "value", "valueCode": "C1"}
        ]),
        "{res_dag}"
    );

    // lk-r5-00144: supplement properties follow derived child properties.
    let supp = json!({
        "resourceType": "CodeSystem",
        "url": "urn:test:supp:dag",
        "version": "1.0",
        "status": "active",
        "content": "supplement",
        "supplements": "urn:test:cs:dag|1.0",
        "property": [{"code": "suppTag", "uri": "urn:test:prop:suppTag", "type": "string"}],
        "concept": [{
            "code": "C1",
            "property": [{"code": "suppTag", "valueString": "tag-C1"}]
        }]
    });
    let res_c1 = run_with(
        vec![],
        "CodeSystem",
        "lookup",
        vec![
            json!({"name": "system", "valueUri": "urn:test:cs:dag"}),
            json!({"name": "code", "valueCode": "C1"}),
            json!({"name": "useSupplement", "valueCanonical": "urn:test:supp:dag"}),
            tx(cs),
            tx(supp),
        ],
    );
    let prop_codes: Vec<&str> = param(&res_c1, "property")
        .into_iter()
        .filter_map(|prop| {
            prop["part"]
                .as_array()?
                .iter()
                .find(|part| part["name"] == "code")?
                .get("valueCode")?
                .as_str()
        })
        .collect();
    assert_eq!(
        prop_codes,
        vec!["inactive", "category", "child", "child", "suppTag"],
        "{res_c1}"
    );
}
