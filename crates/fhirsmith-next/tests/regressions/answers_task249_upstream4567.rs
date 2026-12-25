//! Port of applicable terminology changes from upstream `HealthIntersections/FHIRsmith`
//! commits `585781b4..456744bf` (PR #491):
//! 1. `ed68bfd5` (`VCL parser fix`): rejects empty regex `""` (`"A regex can't be empty"`).
//! 2. `4be18cdf` (`fix ecosystem for revised terminology capabilities usage`):
//!    - `TerminologyCapabilities` lists only `complete` and `fragment` CodeSystem resources
//!      (omitting `not-present`, `example`, `supplement`, and missing `content`), always lists
//!      native providers/editions, and reports the best `content` (`complete` > `fragment`).
//!    - `CodeSystem/$validate-code` on a multi-coding `CodeableConcept` with no `url`/`codeSystem`
//!      picks the first coding whose system is known (order-independent); if none is known,
//!      reports every coding with a system and every distinct unknown system.
//! 3. `b35799fc` (`revise handling of special value sets (#488)`):
//!    - Unclosed `expansion.total` omitted when combining fragment/other includes with a
//!      special-enumeration grammar system (`urn:ietf:bcp:47`), including paged (`count=3`),
//!      `count=0`, and either include order.
//!    - Multiple distinct `x-caused-by-unknown-system` / `x-unknown-system` parameters are kept
//!      (deduplicated) rather than overwriting previous ones.
//! 4. `04cc3b39` (`UNII and NDC fixes (#484, #485, #487)`):
//!    - NDC combined filters (`category = BLA` + `code-type = 11-digit` in either order, and
//!      contradictory `code-type = 10-digit` + `code-type = 11-digit` -> empty) and whole-system
//!      NDC expansion.
//!    - UNII whole-system expansion (`count=0`, paged, unpaged) without `wholeSystemIncludeEmpty`.
//! 5. `cf552800` (`#486 fix CPT filter interpretation`):
//!    - `modified = true` accepts valid CPT expressions, rejects plain codes, and reports parse
//!      errors for invalid expressions (`99999:25`, `99202:99`).
//!    - Closed filters (`modified = false`, `modifier = true/false`, `kind = code`) reject
//!      expressions and do NOT emit CPT expression parse error messages.
//! 6. `cddc3483` (`omop status fixes`, `#475`):
//!    - OMOP concepts with `invalid_reason` `D` or `U` are inactive in `$expand` (`activeOnly`,
//!      `compose.inactive=false`, default), `$lookup`, `CodeSystem/$validate-code`, and
//!      `ValueSet/$validate-code`.

use fhirsmith_next::{Catalog, vcl};
use rusqlite::{Connection, params};
use serde_json::{Value, json};
use std::path::Path;
use std::sync::Arc;
use tempfile::tempdir;

use crate::common::synthetic_snomed as synthetic;
use synthetic::roaring;

const CPT: &str = "http://www.ama-assn.org/go/cpt";
const NDC: &str = "http://hl7.org/fhir/sid/ndc";
const UNII: &str = "http://fdasis.nlm.nih.gov";
const OMOP: &str = "https://fhir-terminology.ohdsi.org";
const BCP47: &str = "urn:ietf:bcp:47";

const UNCLOSED: &str = "http://hl7.org/fhir/StructureDefinition/valueset-unclosed";
const UNCLOSED_REASON: &str = "http://hl7.org/fhir/StructureDefinition/valueset-unclosed-reason";

const DDL: &str = "PRAGMA journal_mode=OFF; PRAGMA synchronous=OFF; PRAGMA user_version=1;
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
      alias_parameter,alias_extension,alias_literals,fields,UNIQUE(cs_id,code));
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
    CREATE INDEX identifier_code ON identifier(value) WHERE resolves>0;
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
    CREATE TABLE ix_word(lang TEXT NOT NULL,word TEXT NOT NULL,stem TEXT NOT NULL,ids BLOB NOT NULL,
      PRIMARY KEY(lang,word)) WITHOUT ROWID;
    CREATE VIRTUAL TABLE ix_text_display USING fts5(text,tokenize='trigram',content='');
    CREATE VIRTUAL TABLE ix_text_item USING fts5(text,tokenize='trigram',content='');";

use crate::common::fhir::{param, run};

fn canonical_params(body: &Value, name: &str) -> Vec<String> {
    body["parameter"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|p| p["name"] == name)
        .filter_map(|p| p["valueCanonical"].as_str().map(str::to_owned))
        .collect()
}

fn issue_tuples(body: &Value) -> Vec<(String, String, String)> {
    param(body, "issues")
        .and_then(|p| p["resource"]["issue"].as_array())
        .into_iter()
        .flatten()
        .map(|i| {
            let sev = i["severity"].as_str().unwrap_or_default().to_owned();
            let code = i["code"].as_str().unwrap_or_default().to_owned();
            let expr = i["expression"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .collect::<Vec<_>>()
                .join(",");
            (sev, code, expr)
        })
        .collect()
}

// =========================================================================
// 1. ed68bfd5: VCL parser rejects empty regex ""
// =========================================================================

#[test]
fn vcl_rejects_empty_regex() {
    for expr in [r#"(http://example.org/cs)code/"""#, r#"code/"""#] {
        let err = vcl::parse(expr).expect_err(&format!("expected empty regex error for {expr}"));
        assert!(
            err.to_string().contains("A regex can't be empty"),
            "unexpected error for {expr}: {err}"
        );
    }
    // Non-empty regex continues to parse cleanly.
    let vs = vcl::parse(r#"(http://example.org/cs)code/"^a.*""#).unwrap();
    assert_eq!(vs.compose.include[0].filter[0].op, "regex");
    assert_eq!(vs.compose.include[0].filter[0].value, "^a.*");
}

// =========================================================================
// 2. 4be18cdf: TerminologyCapabilities lists only complete/fragment resources
// =========================================================================

#[test]
fn terminology_capabilities_lists_only_complete_and_fragment_resources() {
    let cs = |url: &str, version: &str, content: Option<&str>, extra: Option<(&str, &str)>| {
        let mut obj = json!({
            "resourceType": "CodeSystem",
            "url": url,
            "version": version,
            "status": "active",
        });
        if let Some(c) = content {
            obj["content"] = json!(c);
        }
        if let Some((k, v)) = extra {
            obj[k] = json!(v);
        }
        obj
    };

    let catalog = Arc::new(
        Catalog::load(
            vec![],
            vec![
                cs("http://example.org/complete", "1", Some("complete"), None),
                cs("http://example.org/fragment", "1", Some("fragment"), None),
                cs("http://example.org/stub", "1", Some("not-present"), None),
                cs("http://example.org/example", "1", Some("example"), None),
                cs(
                    "http://example.org/supplement",
                    "1",
                    Some("supplement"),
                    Some(("supplements", "http://example.org/complete")),
                ),
                cs("http://example.org/none", "1", None, None),
                // A stub for a natively supported procedural provider must not list the stub's version.
                cs(BCP47, "stub-version", Some("not-present"), None),
                // Multi-version system with mixed content: only complete/fragment listed, best content wins.
                cs("http://example.org/multi", "1", Some("fragment"), None),
                cs("http://example.org/multi", "2", Some("not-present"), None),
                cs("http://example.org/multi", "3", Some("complete"), None),
                cs("http://example.org/multi", "4", Some("fragment"), None),
            ],
        )
        .unwrap(),
    );

    let view = catalog.view(vec![], &Value::Null);
    let systems = view.systems();
    let find = |uri: &str| systems.iter().find(|s| s["uri"] == uri);

    assert_eq!(
        find("http://example.org/complete").unwrap()["content"],
        "complete"
    );
    assert_eq!(
        find("http://example.org/fragment").unwrap()["content"],
        "fragment"
    );
    assert!(find("http://example.org/stub").is_none());
    assert!(find("http://example.org/example").is_none());
    assert!(find("http://example.org/supplement").is_none());
    assert!(find("http://example.org/none").is_none());

    // Native procedural provider BCP-47 is listed as complete without the stub version.
    let bcp = find(BCP47).unwrap();
    assert_eq!(bcp["content"], "complete");
    let bcp_versions: Vec<&str> = bcp["version"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|v| v["code"].as_str())
        .collect();
    assert!(!bcp_versions.contains(&"stub-version"));

    // Multi-version system lists 1, 3, 4 (not 2) with best content "complete".
    let multi = find("http://example.org/multi").unwrap();
    assert_eq!(multi["content"], "complete");
    let mut multi_versions: Vec<&str> = multi["version"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|v| v["code"].as_str())
        .collect();
    multi_versions.sort();
    assert_eq!(multi_versions, vec!["1", "3", "4"]);
}

// =========================================================================
// 3. 4be18cdf + b35799fc: CodeableConcept validation with unknown systems
// =========================================================================

#[test]
fn validate_codeable_concept_unknown_systems() {
    let known = "http://example.org/fhir/CodeSystem/cc-unknown-known";
    let u1 = "http://hl7.org/fhir/test/CodeSystem/imaginary";
    let u2 = "http://hl7.org/fhir/test/CodeSystem/other";
    let cs = json!({
        "resourceType": "CodeSystem",
        "url": known,
        "version": "1",
        "status": "active",
        "content": "complete",
        "concept": [{"code": "k1", "display": "K1"}]
    });
    let vs = json!({
        "resourceType": "ValueSet",
        "url": "http://example.org/fhir/ValueSet/cc-unknown",
        "version": "1",
        "status": "active",
        "compose": {"include": [{"system": u1}, {"system": u2}]}
    });
    let vs_known_only = json!({
        "resourceType": "ValueSet",
        "url": "http://example.org/fhir/ValueSet/cc-known-only",
        "version": "1",
        "status": "active",
        "compose": {"include": [{"system": known}]}
    });

    let catalog = Arc::new(Catalog::load(vec![], vec![]).unwrap());
    let validate_cs = |coding: Value| {
        run(
            &catalog,
            "CodeSystem",
            "validate-code",
            vec![
                json!({"name": "codeableConcept", "valueCodeableConcept": {"coding": coding}}),
                json!({"name": "tx-resource", "resource": cs}),
            ],
        )
    };

    // 1. CodeSystem: two unknown systems — both are reported
    let res = validate_cs(json!([
        {"system": u1, "code": "code-b"},
        {"system": u2, "code": "other"}
    ]));
    assert_eq!(param(&res, "result").unwrap()["valueBoolean"], false);
    assert_eq!(
        canonical_params(&res, "x-caused-by-unknown-system"),
        vec![u1, u2]
    );
    assert_eq!(
        issue_tuples(&res),
        vec![
            (
                "error".into(),
                "not-found".into(),
                "CodeableConcept.coding[0].system".into()
            ),
            (
                "error".into(),
                "not-found".into(),
                "CodeableConcept.coding[1].system".into()
            ),
        ]
    );
    let msg = param(&res, "message").unwrap()["valueString"]
        .as_str()
        .unwrap();
    assert!(msg.contains(u1) && msg.contains(u2), "message: {msg}");

    // 2. CodeSystem: repeated system + coding with no system — each coding with a system reported, each system once
    let res = validate_cs(json!([
        {"system": u1, "code": "a"},
        {"code": "nosys"},
        {"system": u2, "code": "b"},
        {"system": u1, "code": "c"}
    ]));
    assert_eq!(param(&res, "result").unwrap()["valueBoolean"], false);
    assert_eq!(
        canonical_params(&res, "x-caused-by-unknown-system"),
        vec![u1, u2]
    );
    assert_eq!(
        issue_tuples(&res),
        vec![
            (
                "error".into(),
                "not-found".into(),
                "CodeableConcept.coding[0].system".into()
            ),
            (
                "error".into(),
                "not-found".into(),
                "CodeableConcept.coding[2].system".into()
            ),
            (
                "error".into(),
                "not-found".into(),
                "CodeableConcept.coding[3].system".into()
            ),
        ]
    );

    // 3. CodeSystem: coding order doesn't matter — known code system is used either way
    for (coding, unknown_at) in [
        (
            json!([{"system": known, "code": "k1"}, {"system": u2, "code": "other"}]),
            1,
        ),
        (
            json!([{"system": u2, "code": "other"}, {"system": known, "code": "k1"}]),
            0,
        ),
    ] {
        let res = validate_cs(coding);
        assert_eq!(param(&res, "result").unwrap()["valueBoolean"], true);
        assert!(canonical_params(&res, "x-caused-by-unknown-system").is_empty());
        assert_eq!(
            issue_tuples(&res),
            vec![(
                "warning".into(),
                "not-found".into(),
                format!("CodeableConcept.coding[{unknown_at}].system")
            )]
        );
    }

    // 4. ValueSet: two unknown systems included in VS — both in x-caused-by-unknown-system
    let res = run(
        &catalog,
        "ValueSet",
        "validate-code",
        vec![
            json!({"name": "valueSet", "resource": vs}),
            json!({"name": "codeableConcept", "valueCodeableConcept": {"coding": [
                {"system": u1, "code": "code-b"},
                {"system": u2, "code": "other"}
            ]}}),
        ],
    );
    assert_eq!(param(&res, "result").unwrap()["valueBoolean"], false);
    let mut caused = canonical_params(&res, "x-caused-by-unknown-system");
    caused.sort();
    let mut expected = vec![u1.to_owned(), u2.to_owned()];
    expected.sort();
    assert_eq!(caused, expected);

    // 5. ValueSet: two unknown systems NOT included in VS — both in x-unknown-system
    let res = run(
        &catalog,
        "ValueSet",
        "validate-code",
        vec![
            json!({"name": "valueSet", "resource": vs_known_only}),
            json!({"name": "tx-resource", "resource": cs}),
            json!({"name": "codeableConcept", "valueCodeableConcept": {"coding": [
                {"system": u1, "code": "code-b"},
                {"system": u2, "code": "other"}
            ]}}),
        ],
    );
    assert_eq!(param(&res, "result").unwrap()["valueBoolean"], false);
    let mut unknown = canonical_params(&res, "x-unknown-system");
    unknown.sort();
    assert_eq!(unknown, expected);
}

// =========================================================================
// 4. b35799fc (#488): Unclosed special-enumeration expansion reports no total
// =========================================================================

#[test]
fn expand_unclosed_special_enumeration_reports_no_total() {
    let catalog = Arc::new(Catalog::load(vec![], vec![]).unwrap());
    let frag_cs = json!({
        "resourceType": "CodeSystem",
        "url": "urn:frag1",
        "version": "1",
        "status": "active",
        "content": "fragment",
        "caseSensitive": true,
        "concept": [
            {"code": "a", "display": "Apple"},
            {"code": "d", "display": "Date"}
        ]
    });
    let langs_vs = json!({
        "resourceType": "ValueSet",
        "url": "http://terminology.hl7.org/ValueSet/Languages",
        "version": "1",
        "status": "active",
        "compose": {
            "include": [{
                "system": BCP47,
                "concept": [
                    {"code": "aa"},
                    {"code": "ab"},
                    {"code": "de"},
                    {"code": "en"}
                ]
            }]
        }
    });
    let frag = json!({"system": "urn:frag1", "concept": [{"code": "a"}]});
    let lang = json!({"system": BCP47});

    let expand_case = |includes: Vec<Value>, count: Option<i64>| {
        let mut params = vec![
            json!({"name": "valueSet", "resource": {
                "resourceType": "ValueSet",
                "status": "active",
                "compose": {"include": includes}
            }}),
            json!({"name": "tx-resource", "resource": frag_cs}),
            json!({"name": "tx-resource", "resource": langs_vs}),
        ];
        if let Some(c) = count {
            params.push(json!({"name": "count", "valueInteger": c}));
        }
        run(&catalog, "ValueSet", "expand", params)["expansion"].clone()
    };

    let check_unclosed_no_total = |label: &str, exp: &Value| {
        let exts = exp["extension"].as_array().expect(label);
        assert_eq!(
            exts.iter()
                .find(|e| e["url"] == UNCLOSED)
                .map(|e| &e["valueBoolean"]),
            Some(&json!(true)),
            "{label}: expected valueset-unclosed=true"
        );
        let reason = exts
            .iter()
            .find(|e| e["url"] == UNCLOSED_REASON)
            .and_then(|e| e["valueString"].as_str())
            .expect(label);
        assert!(
            reason.contains("urn:ietf:bcp:47") && reason.contains("infinite members"),
            "{label}: unexpected reason: {reason}"
        );
        assert!(
            exp.get("total").is_none(),
            "{label}: expected expansion.total to be omitted, got {exp}"
        );
    };

    for (label, includes, count) in [
        ("bcp:47 alone", vec![lang.clone()], None),
        (
            "another include first",
            vec![frag.clone(), lang.clone()],
            None,
        ),
        (
            "another include first, count 3",
            vec![frag.clone(), lang.clone()],
            Some(3),
        ),
        (
            "another include first, count 0",
            vec![frag.clone(), lang.clone()],
            Some(0),
        ),
        (
            "another include second",
            vec![lang.clone(), frag.clone()],
            None,
        ),
    ] {
        let exp = expand_case(includes, count);
        check_unclosed_no_total(label, &exp);
        if count == Some(3) {
            assert_eq!(exp["contains"].as_array().unwrap().len(), 3);
        }
    }
}

// =========================================================================
// 5. cf552800 (#486): CPT filter interpretation (open vs closed filters)
// =========================================================================

fn build_cpt_edition(path: &Path) {
    let db = Connection::open(path).unwrap();
    db.execute_batch(DDL).unwrap();
    let res = json!({
        "resourceType": "CodeSystem",
        "id": "x-cpt",
        "url": CPT,
        "version": "synthetic",
        "name": "CPT",
        "status": "active",
        "content": "complete",
        "compositional": true
    })
    .to_string();
    db.execute(
        "INSERT INTO code_system VALUES(1,?,'synthetic','CPT','CPT',NULL,NULL,'complete',1,NULL,'en',1,1,2,2,?)",
        params![CPT, res],
    )
    .unwrap();
    for (k, v) in [
        ("format", "tx-terminology/1"),
        ("complete", "true"),
        ("requires", r#"["identifier-text","fhir-reading"]"#),
        ("grammar", r#""cpt""#),
        ("order", r#"{"expansion":["stored"]}"#),
        ("compatibility", r#"{"designationUse":"none"}"#),
    ] {
        db.execute("INSERT INTO meta VALUES(?,?)", [k, v]).unwrap();
    }
    // Concept 1: base code 99202; Concept 2: modifier 25
    db.execute(
        "INSERT INTO concept VALUES(1,1,'99202',1,'Office visit')",
        [],
    )
    .unwrap();
    db.execute(
        "INSERT INTO concept VALUES(2,1,'25',1,'Significant E/M')",
        [],
    )
    .unwrap();
    db.execute(
        "INSERT INTO item_use VALUES(1,NULL,'display',NULL,NULL,NULL,NULL)",
        [],
    )
    .unwrap();
    db.execute(
        "INSERT INTO item VALUES(3,1,0,NULL,1,'en',1,'Office visit',1,1,NULL)",
        [],
    )
    .unwrap();
    db.execute(
        "INSERT INTO item VALUES(4,2,0,NULL,1,'en',1,'Significant E/M',1,1,NULL)",
        [],
    )
    .unwrap();
    db.execute(
        "INSERT INTO property(id,cs_id,code,shape,fhir_type) VALUES(1,1,'kind','literal','code'),(2,1,'modifier','literal','boolean')",
        [],
    )
    .unwrap();
    db.execute(
        "INSERT INTO literal VALUES(1,1,0,'cat-I',1,0),(2,1,0,'mod',1,0),(1,2,0,'false',1,0),(2,2,0,'true',1,0)",
        [],
    )
    .unwrap();
    db.execute(
        r#"INSERT INTO filter(code,operators,reads,allowed_values,value_case) VALUES
           ('modified','["="]','"grammar"','["true","false"]','exact'),
           ('modifier','["="]','"modifier"','["true","false"]','exact'),
           ('kind','["=","in","not-in"]','["kind","grammar"]','["cat-I","mod","expression"]','exact')"#,
        [],
    )
    .unwrap();
    for kind in [1, 2, 3] {
        db.execute(
            "INSERT INTO ix_set VALUES(?,0,0,0,2,?)",
            params![kind, roaring(1..=2)],
        )
        .unwrap();
    }
    db.execute(
        "INSERT INTO ix_set VALUES(5,1,2,'cat-I',1,?)",
        [roaring([1])],
    )
    .unwrap();
    db.execute(
        "INSERT INTO ix_set VALUES(5,1,2,'mod',1,?)",
        [roaring([2])],
    )
    .unwrap();
    db.execute(
        "INSERT INTO ix_set VALUES(5,2,2,'false',1,?)",
        [roaring([1])],
    )
    .unwrap();
    db.execute(
        "INSERT INTO ix_set VALUES(5,2,2,'true',1,?)",
        [roaring([2])],
    )
    .unwrap();
    let walk: Vec<u8> = [1u32, 2].into_iter().flat_map(u32::to_le_bytes).collect();
    db.execute("INSERT INTO ix_order VALUES('walk',0,?)", [walk])
        .unwrap();
}

#[test]
fn cpt_filter_interpretation_open_vs_closed() {
    let dir = tempdir().unwrap();
    let path = dir.path().join("cpt.db");
    build_cpt_edition(&path);
    let catalog = Arc::new(Catalog::load(vec![path], vec![]).unwrap());

    let validate = |prop: &str, val: &str, code: &str| {
        let res = run(
            &catalog,
            "ValueSet",
            "validate-code",
            vec![
                json!({"name": "valueSet", "resource": {
                    "resourceType": "ValueSet",
                    "status": "active",
                    "compose": {"include": [{
                        "system": CPT,
                        "filter": [{"property": prop, "op": "=", "value": val}]
                    }]}
                }}),
                json!({"name": "system", "valueUri": CPT}),
                json!({"name": "code", "valueCode": code}),
            ],
        );
        let ok = param(&res, "result").unwrap()["valueBoolean"]
            .as_bool()
            .unwrap();
        let msg = param(&res, "message")
            .and_then(|p| p["valueString"].as_str())
            .map(str::to_owned);
        (ok, msg)
    };

    // Open filter (modified = true): valid expression in, plain code out, invalid expressions get parse reason
    assert!(validate("modified", "true", "99202:25").0);
    assert!(!validate("modified", "true", "99202").0);

    let (ok, msg) = validate("modified", "true", "99202:99");
    assert!(!ok);
    assert!(
        msg.as_deref()
            .unwrap_or("")
            .contains("Modifier CPT code '99' not found"),
        "expected modifier parse error, got: {msg:?}"
    );

    let (ok, msg) = validate("modified", "true", "99999:25");
    assert!(!ok);
    assert!(
        msg.as_deref()
            .unwrap_or("")
            .contains("Base CPT Code '99999' not found"),
        "expected base parse error, got: {msg:?}"
    );

    // Closed filters: expressions are NOT in, and invalid expressions do NOT get CPT parse reason
    for (prop, val) in [
        ("modified", "false"),
        ("modifier", "true"),
        ("modifier", "false"),
        ("kind", "cat-I"),
    ] {
        assert!(!validate(prop, val, "99202:25").0, "{prop}={val}");
        for (bad, forbidden) in [
            ("99999:25", "Base CPT Code"),
            ("99202:99", "Modifier CPT code"),
        ] {
            let (ok, msg) = validate(prop, val, bad);
            assert!(!ok, "{prop}={val} {bad}");
            assert!(
                !msg.as_deref().unwrap_or("").contains(forbidden),
                "closed filter {prop}={val} must not report CPT parse error for {bad}, got: {msg:?}"
            );
        }
    }
}

// =========================================================================
// 6. 04cc3b39 (#484, #485, #487): NDC combined filters / whole-system & UNII whole-system
// =========================================================================

fn build_ndc_edition(path: &Path) {
    let db = Connection::open(path).unwrap();
    db.execute_batch(DDL).unwrap();
    let res = json!({
        "resourceType": "CodeSystem",
        "id": "x-ndc",
        "url": NDC,
        "version": "20240101",
        "name": "NDC",
        "status": "active",
        "content": "complete"
    })
    .to_string();
    db.execute(
        "INSERT INTO code_system VALUES(1,?,'20240101','NDC','NDC',NULL,NULL,'complete',1,NULL,'en',0,1,4,4,?)",
        params![NDC, res],
    )
    .unwrap();
    for (k, v) in [
        ("format", "tx-terminology/1"),
        ("complete", "true"),
        ("requires", r#"["identifier-text","fhir-reading"]"#),
        ("order", r#"{"expansion":["stored"]}"#),
        ("version", r#"{"match":"prefix"}"#),
    ] {
        db.execute("INSERT INTO meta VALUES(?,?)", [k, v]).unwrap();
    }
    // 1: product (BLA), 2: package 10-digit (BLA, code11=00002123401), 3: package 10-digit (BLA, code11=00002123402), 4: package 10-digit (NDA, code11=00003999901)
    let concepts = [
        (1, "0002-1234", "Product BLA"),
        (2, "0002-1234-01", "Package BLA 1"),
        (3, "0002-1234-02", "Package BLA 2"),
        (4, "0003-9999-01", "Package NDA 1"),
    ];
    for (id, code, disp) in concepts {
        db.execute(
            "INSERT INTO concept VALUES(?,1,?,1,?)",
            params![id, code, disp],
        )
        .unwrap();
        db.execute(
            "INSERT INTO item VALUES(?,?,0,NULL,1,'en',NULL,?,1,1,NULL)",
            params![10 + id, id, disp],
        )
        .unwrap();
    }
    db.execute(
        r#"INSERT INTO property(id,cs_id,code,shape,fhir_type,lookup,alias_literals) VALUES
           (1,1,'category','literal','code','default',NULL),
           (2,1,'code-type','literal','code','default',NULL),
           (3,1,'code11','identifier','code','never','{"code-type":"11-digit","synonym":"{code}"}')"#,
        [],
    )
    .unwrap();
    db.execute(
        "INSERT INTO literal VALUES
           (1,1,0,'BLA',1,0),(2,1,0,'BLA',1,0),(3,1,0,'BLA',1,0),(4,1,0,'NDA',1,0),
           (1,2,0,'product',1,0),(2,2,0,'10-digit',1,0),(3,2,0,'10-digit',1,0),(4,2,0,'10-digit',1,0)",
        [],
    )
    .unwrap();
    for (subj, c11) in [(2, "00002123401"), (3, "00002123402"), (4, "00003999901")] {
        db.execute("INSERT INTO identifier VALUES(3,?,?,2)", params![c11, subj])
            .unwrap();
        db.execute(
            "INSERT INTO ix_by_subject VALUES(?,3,?)",
            params![subj, c11],
        )
        .unwrap();
    }
    db.execute(
        r#"INSERT INTO filter(code,operators,reads,allowed_values,value_case) VALUES
           ('category','["=","in"]','"category"',NULL,'exact'),
           ('code-type','["="]','"code-type"','["10-digit","11-digit","product"]','exact')"#,
        [],
    )
    .unwrap();
    for kind in [1, 2, 3] {
        db.execute(
            "INSERT INTO ix_set VALUES(?,0,0,0,4,?)",
            params![kind, roaring(1..=4)],
        )
        .unwrap();
    }
    db.execute(
        "INSERT INTO ix_set VALUES(5,1,2,'BLA',3,?)",
        [roaring(1..=3)],
    )
    .unwrap();
    db.execute("INSERT INTO ix_set VALUES(5,1,2,'NDA',1,?)", [roaring([4])])
        .unwrap();
    db.execute(
        "INSERT INTO ix_set VALUES(5,2,2,'product',1,?)",
        [roaring([1])],
    )
    .unwrap();
    db.execute(
        "INSERT INTO ix_set VALUES(5,2,2,'10-digit',3,?)",
        [roaring(2..=4)],
    )
    .unwrap();
    let walk: Vec<u8> = (1u32..=4).flat_map(u32::to_le_bytes).collect();
    db.execute("INSERT INTO ix_order VALUES('walk',0,?)", [walk])
        .unwrap();
}

fn build_unii_edition(path: &Path) {
    let db = Connection::open(path).unwrap();
    db.execute_batch(DDL).unwrap();
    let res = json!({
        "resourceType": "CodeSystem",
        "id": "x-unii",
        "url": UNII,
        "version": "20250702",
        "name": "UNII Codes",
        "status": "active",
        "content": "complete"
    })
    .to_string();
    db.execute(
        "INSERT INTO code_system VALUES(1,?,'20250702','UNII Codes','UNII Codes',NULL,NULL,'complete',1,NULL,'en',0,1,3,3,?)",
        params![UNII, res],
    )
    .unwrap();
    for (k, v) in [
        ("format", "tx-terminology/1"),
        ("complete", "true"),
        ("requires", r#"["identifier-text","fhir-reading"]"#),
        ("version", r#"{"match":"prefix"}"#),
        // No wholeSystemIncludeEmpty (dropped in 11d280c / #487).
        (
            "compatibility",
            r#"{"unknownCodeMessageId":{"id":"UNII_CODE_NOT_FOUND","params":["code"]}}"#,
        ),
    ] {
        db.execute("INSERT INTO meta VALUES(?,?)", [k, v]).unwrap();
    }
    for (id, code, disp) in [
        (1, "A000000001", "ALPHA"),
        (2, "B000000002", "BETA"),
        (3, "C000000003", "GAMMA"),
    ] {
        db.execute(
            "INSERT INTO concept VALUES(?,1,?,1,?)",
            params![id, code, disp],
        )
        .unwrap();
        db.execute(
            "INSERT INTO item VALUES(?,?,0,NULL,1,'en',NULL,?,1,0,NULL)",
            params![10 + id, id, disp],
        )
        .unwrap();
    }
    for kind in [1, 2, 3] {
        db.execute(
            "INSERT INTO ix_set VALUES(?,0,0,0,3,?)",
            params![kind, roaring(1..=3)],
        )
        .unwrap();
    }
    let walk: Vec<u8> = (1u32..=3).flat_map(u32::to_le_bytes).collect();
    db.execute("INSERT INTO ix_order VALUES('walk',0,?)", [walk])
        .unwrap();
}

#[test]
fn ndc_combined_filters_and_whole_system_and_unii_whole_system() {
    let dir = tempdir().unwrap();
    let ndc_path = dir.path().join("ndc.db");
    let unii_path = dir.path().join("unii.db");
    build_ndc_edition(&ndc_path);
    build_unii_edition(&unii_path);
    let catalog = Arc::new(Catalog::load(vec![ndc_path, unii_path], vec![]).unwrap());

    let expand = |include: Value, count: Option<i64>| {
        let mut params = vec![json!({"name": "valueSet", "resource": {
            "resourceType": "ValueSet",
            "status": "active",
            "compose": {"include": [include]}
        }})];
        if let Some(c) = count {
            params.push(json!({"name": "count", "valueInteger": c}));
        }
        run(&catalog, "ValueSet", "expand", params)["expansion"].clone()
    };
    let codes_of = |exp: &Value| -> Vec<String> {
        exp["contains"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|c| c["code"].as_str().map(str::to_owned))
            .collect()
    };

    // #485: Whole-system NDC expansion
    assert_eq!(expand(json!({"system": NDC}), Some(0))["total"], 4);
    let page = expand(json!({"system": NDC}), Some(2));
    assert_eq!(page["total"], 4);
    assert_eq!(codes_of(&page).len(), 2);
    let all = expand(json!({"system": NDC}), None);
    assert_eq!(all["total"], 4);
    assert_eq!(codes_of(&all).len(), 4);

    // #484: category = BLA + code-type = 11-digit in BOTH orders
    let cat = json!({"property": "category", "op": "=", "value": "BLA"});
    let c11 = json!({"property": "code-type", "op": "=", "value": "11-digit"});
    let c10 = json!({"property": "code-type", "op": "=", "value": "10-digit"});
    for filters in [
        vec![cat.clone(), c11.clone()],
        vec![c11.clone(), cat.clone()],
    ] {
        let inc = json!({"system": NDC, "filter": filters});
        let exp = expand(inc.clone(), None);
        assert_eq!(exp["total"], 2);
        assert_eq!(codes_of(&exp), vec!["00002123401", "00002123402"]);
        assert_eq!(expand(inc.clone(), Some(0))["total"], 2);
        let p1 = expand(inc.clone(), Some(1));
        assert_eq!(p1["total"], 2);
        assert_eq!(codes_of(&p1), vec!["00002123401"]);

        // Membership: 11-digit in, 10-digit out
        let vs =
            json!({"resourceType": "ValueSet", "status": "active", "compose": {"include": [inc]}});
        let ok11 = run(
            &catalog,
            "ValueSet",
            "validate-code",
            vec![
                json!({"name": "valueSet", "resource": vs}),
                json!({"name": "system", "valueUri": NDC}),
                json!({"name": "code", "valueCode": "00002123401"}),
            ],
        );
        assert_eq!(param(&ok11, "result").unwrap()["valueBoolean"], true);
        let no10 = run(
            &catalog,
            "ValueSet",
            "validate-code",
            vec![
                json!({"name": "valueSet", "resource": vs}),
                json!({"name": "system", "valueUri": NDC}),
                json!({"name": "code", "valueCode": "0002-1234-01"}),
            ],
        );
        assert_eq!(param(&no10, "result").unwrap()["valueBoolean"], false);
    }

    // #484: 10-digit AND 11-digit together -> empty
    let empty = expand(json!({"system": NDC, "filter": [c10, c11]}), None);
    assert_eq!(empty["total"], 0);
    assert!(codes_of(&empty).is_empty());

    // #487: Whole-system UNII expansion (count=0, paged, unpaged)
    let unii0 = expand(json!({"system": UNII}), Some(0));
    assert_eq!(unii0["total"], 3);
    assert!(unii0.get("contains").is_none());
    let unii_page = expand(json!({"system": UNII}), Some(2));
    assert_eq!(unii_page["total"], 3);
    assert_eq!(codes_of(&unii_page).len(), 2);
    let unii_all = expand(json!({"system": UNII}), None);
    assert_eq!(unii_all["total"], 3);
    assert_eq!(
        codes_of(&unii_all),
        vec!["A000000001", "B000000002", "C000000003"]
    );
}

// =========================================================================
// 7. cddc3483 (#475): OMOP invalid_reason D / U marks concepts inactive
// =========================================================================

fn build_omop_status_edition(path: &Path) {
    let db = Connection::open(path).unwrap();
    db.execute_batch(DDL).unwrap();
    let res = json!({
        "resourceType": "CodeSystem",
        "id": "x-omop",
        "url": OMOP,
        "version": "20240716",
        "name": "OMOP_Concepts",
        "title": "OMOP Unified Vocabularies",
        "status": "active",
        "content": "complete"
    })
    .to_string();
    // 1 active concept (3000483), 2 inactive concepts (40485492 = D, 44790758 = U)
    db.execute(
        "INSERT INTO code_system VALUES(1,?,'20240716','OMOP_Concepts','OMOP Unified Vocabularies',NULL,NULL,'complete',1,NULL,'en',0,1,3,1,?)",
        params![OMOP, res],
    )
    .unwrap();
    for (k, v) in [
        ("format", "tx-terminology/1"),
        ("complete", "true"),
        ("requires", r#"["identifier-text","fhir-reading"]"#),
        (
            "conceptStatus",
            r#"[{"property":"invalid-reason","values":{"D":["inactive"],"U":["inactive"]}}]"#,
        ),
        ("expansionLimits", r#"{"wholeSystem":"refuse"}"#),
        ("order", r#"{"expansion":["stored"]}"#),
        ("version", r#"{"match":"prefix"}"#),
        (
            "compatibility",
            r#"{"lookupNameIsTitle":true,"filterUnknownCodeMessageId":{"id":"FILTER_CODE_NOT_IN_VALUE_SET","params":["code"]},"filterRejectMessageId":{"id":"FILTER_CODE_NOT_IN_VALUE_SET","params":["code"]},"translationDisplayIsSourceDisplay":true}"#,
        ),
    ] {
        db.execute("INSERT INTO meta VALUES(?,?)", [k, v]).unwrap();
    }
    // Active-first numbering as tx-import produces
    for (id, code, active, disp) in [
        (1, "3000483", 1, "Valid OMOP concept"),
        (2, "40485492", 0, "Deleted OMOP concept"),
        (3, "44790758", 0, "Updated OMOP concept"),
    ] {
        db.execute(
            "INSERT INTO concept VALUES(?,1,?,?,?)",
            params![id, code, active, disp],
        )
        .unwrap();
        db.execute(
            "INSERT INTO item VALUES(?,?,0,NULL,1,'en',NULL,?,1,1,NULL)",
            params![10 + id, id, disp],
        )
        .unwrap();
    }
    db.execute(
        "INSERT INTO property(id,cs_id,code,shape,fhir_type) VALUES(1,1,'invalid-reason','literal','code')",
        [],
    )
    .unwrap();
    db.execute(
        "INSERT INTO literal VALUES(2,1,0,'D',1,0),(3,1,0,'U',1,0)",
        [],
    )
    .unwrap();
    db.execute("INSERT INTO ix_set VALUES(1,0,0,0,3,?)", [roaring(1..=3)])
        .unwrap();
    db.execute("INSERT INTO ix_set VALUES(2,0,0,0,1,?)", [roaring([1])])
        .unwrap();
    db.execute("INSERT INTO ix_set VALUES(3,0,0,0,1,?)", [roaring([1])])
        .unwrap();
    let walk: Vec<u8> = (1u32..=3).flat_map(u32::to_le_bytes).collect();
    db.execute("INSERT INTO ix_order VALUES('walk',0,?)", [walk])
        .unwrap();
}

#[test]
fn omop_invalid_reason_d_and_u_are_inactive() {
    let dir = tempdir().unwrap();
    let path = dir.path().join("omop.db");
    build_omop_status_edition(&path);
    let catalog = Arc::new(Catalog::load(vec![path], vec![]).unwrap());

    let valid = "3000483";
    let deleted = "40485492";
    let updated = "44790758";

    let vs = |inactive: Option<bool>| {
        let mut compose = json!({
            "include": [{
                "system": OMOP,
                "concept": [{"code": deleted}, {"code": updated}, {"code": valid}]
            }]
        });
        if let Some(flag) = inactive {
            compose["inactive"] = json!(flag);
        }
        json!({
            "resourceType": "ValueSet",
            "url": "http://example.org/vs/omop-status",
            "status": "active",
            "compose": compose
        })
    };

    // $expand with activeOnly=true and compose.inactive=false: only valid concept
    for (extra, inactive) in [
        (
            vec![json!({"name": "activeOnly", "valueBoolean": true})],
            None,
        ),
        (vec![], Some(false)),
    ] {
        let mut params = vec![json!({"name": "valueSet", "resource": vs(inactive)})];
        params.extend(extra);
        let body = run(&catalog, "ValueSet", "expand", params);
        assert_eq!(body["expansion"]["total"], 1);
        let codes: Vec<&str> = body["expansion"]["contains"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|c| c["code"].as_str())
            .collect();
        assert_eq!(codes, vec![valid]);
    }

    // $expand without activeOnly/compose.inactive=false: deleted and updated marked inactive
    let body = run(
        &catalog,
        "ValueSet",
        "expand",
        vec![json!({"name": "valueSet", "resource": vs(None)})],
    );
    let contains = body["expansion"]["contains"].as_array().unwrap();
    let row = |code: &str| contains.iter().find(|c| c["code"] == code).unwrap();
    assert_eq!(row(deleted)["inactive"], true);
    assert_eq!(row(updated)["inactive"], true);
    assert!(row(valid).get("inactive").is_none());

    // $lookup: inactive property is true for D and U, false for valid
    for (code, expected) in [(deleted, true), (updated, true), (valid, false)] {
        let body = run(
            &catalog,
            "CodeSystem",
            "lookup",
            vec![
                json!({"name": "system", "valueUri": OMOP}),
                json!({"name": "code", "valueCode": code}),
            ],
        );
        let inactive_prop = body["parameter"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|p| p["name"] == "property")
            .find(|p| {
                p["part"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|x| x["name"] == "code" && x["valueCode"] == "inactive")
            })
            .expect("inactive property");
        let val = inactive_prop["part"]
            .as_array()
            .unwrap()
            .iter()
            .find(|x| x["name"] == "value")
            .unwrap()["valueBoolean"]
            .as_bool()
            .unwrap();
        assert_eq!(val, expected, "$lookup inactive for {code}");
    }

    // CodeSystem/$validate-code: valid, and reports inactive=true for D and U
    for code in [deleted, updated] {
        let body = run(
            &catalog,
            "CodeSystem",
            "validate-code",
            vec![
                json!({"name": "url", "valueUri": OMOP}),
                json!({"name": "code", "valueCode": code}),
            ],
        );
        assert_eq!(param(&body, "result").unwrap()["valueBoolean"], true);
        assert_eq!(param(&body, "inactive").unwrap()["valueBoolean"], true);
    }

    // ValueSet/$validate-code with activeOnly=true and compose.inactive=false
    for (extra, inactive) in [
        (
            vec![json!({"name": "activeOnly", "valueBoolean": true})],
            None,
        ),
        (vec![], Some(false)),
    ] {
        for (code, expected) in [(deleted, false), (updated, false), (valid, true)] {
            let mut params = vec![
                json!({"name": "valueSet", "resource": vs(inactive)}),
                json!({"name": "system", "valueUri": OMOP}),
                json!({"name": "code", "valueCode": code}),
            ];
            params.extend(extra.clone());
            let body = run(&catalog, "ValueSet", "validate-code", params);
            assert_eq!(
                param(&body, "result").unwrap()["valueBoolean"],
                expected,
                "VS validate-code {code}"
            );
        }
    }
}
