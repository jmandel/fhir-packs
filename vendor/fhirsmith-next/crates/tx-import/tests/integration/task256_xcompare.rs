//! Task 256 Track #3 — permanent deterministic regression tests for PR #489 JS vs Rust
//! `tx-import` cross-importer compatibility fixes:
//!
//! 1. `meta['codeLink']` emitted by LOINC (`https://loinc.org/{code}/`) and RxNorm
//!    (`https://mor.nlm.nih.gov/RxNav/search?searchBy=RXCUI&searchTerm={code}`), accepted by
//!    `tx-import verify` (including on PR #489 JS-built DBs), and rejected when malformed.
//! 2. `meta['derived-by-importer']` records `ix_order` `rank` and `ids` for RxNorm (and
//!    SNOMED) so PR #489 JS `indexes.js` reindex preserves them instead of dropping them.
//! 3. Catalog `presentation` parity: LOINC `ancestor` has `presentation = NULL`; SNOMED
//!    `definitionStatusId` has `{"parts":["description","code-display"]}`.
//! 4. `compare-editions` treats SQLite `REAL` `0.0`/`1.0` literals (emitted by Node
//!    `node:sqlite` for JS booleans/integers) as equivalent to SQLite `INTEGER` `0`/`1`.

use rusqlite::Connection;
use serde_json::Value;
use std::path::Path;
use tx_import::compare::compare_editions;
use tx_import::importers::{loinc, rxnorm, snomed};
use tx_import::verify::verify;
use tx_import::writer::{PropertySpec, Writer, open_readonly};

fn make_mini_loinc(path: &Path) {
    let db = Connection::open(path).unwrap();
    db.execute_batch(
        "CREATE TABLE Codes(CodeKey INTEGER PRIMARY KEY, Code TEXT, Type INTEGER, RelationshipKey INTEGER, StatusKey INTEGER, Description TEXT);
         CREATE TABLE Relationships(RelationshipKey INTEGER PRIMARY KEY, RelationshipTypeKey INTEGER, SourceKey INTEGER, TargetKey INTEGER);
         CREATE TABLE RelationshipTypes(RelationshipTypeKey INTEGER PRIMARY KEY, Description TEXT);
         CREATE TABLE Properties(PropertyKey INTEGER PRIMARY KEY, CodeKey INTEGER, PropertyTypeKey INTEGER, PropertyValueKey INTEGER);
         CREATE TABLE PropertyTypes(PropertyTypeKey INTEGER PRIMARY KEY, Description TEXT);
         CREATE TABLE PropertyValues(PropertyValueKey INTEGER PRIMARY KEY, Value TEXT);
         CREATE TABLE Descriptions(DescriptionKey INTEGER PRIMARY KEY, CodeKey INTEGER, LanguageKey INTEGER, DescriptionTypeKey INTEGER, Value TEXT);
         CREATE TABLE DescriptionTypes(DescriptionTypeKey INTEGER PRIMARY KEY, Description TEXT);
         CREATE TABLE Languages(LanguageKey INTEGER PRIMARY KEY, Code TEXT);
         CREATE TABLE StatusCodes(StatusKey INTEGER PRIMARY KEY, Description TEXT);
         CREATE TABLE Closure(AncestorKey INTEGER, DescendentKey INTEGER);
         CREATE TABLE Config(ConfigKey INTEGER PRIMARY KEY, Value TEXT);
         INSERT INTO Config VALUES (2, '2.83');
         INSERT INTO StatusCodes VALUES (1, 'ACTIVE');
         INSERT INTO Codes VALUES (1, '1000-1', 1, 0, 1, 'Demo Term');",
    )
    .unwrap();
}

fn make_mini_rxnorm(path: &Path) {
    let db = Connection::open(path).unwrap();
    db.execute_batch(
        "CREATE TABLE RXNCONSO(RXCUI TEXT, RXAUI TEXT, SAB TEXT, TTY TEXT, CODE TEXT, STR TEXT, SUPPRESS TEXT);
         CREATE TABLE RXNREL(RXCUI1 TEXT, RXAUI1 TEXT, REL TEXT, RXCUI2 TEXT, RXAUI2 TEXT, RELA TEXT, SAB TEXT);
         CREATE TABLE RXNSTY(RXCUI TEXT, TUI TEXT);
         CREATE TABLE RXNSAB(VCUI TEXT, RSAB TEXT, SVER TEXT, SCIT TEXT);
         INSERT INTO RXNSAB VALUES ('1', 'RXNORM', '20AA_260302F', '2026_03_02');
         INSERT INTO RXNCONSO VALUES ('1001', '10001', 'RXNORM', 'IN', '1001', 'antipyrine', 'N');
         INSERT INTO RXNCONSO VALUES ('1002', '10002', 'RXNORM', 'BN', '1002', 'BrandX', 'N');
         INSERT INTO RXNREL VALUES ('1001', '', 'RN', '1002', '', 'tradename_of', 'RXNORM');
         INSERT INTO RXNSTY VALUES ('1001', 'T109');",
    )
    .unwrap();
}

#[test]
fn loinc_emits_code_link_and_null_ancestor_presentation() {
    let dir = tempfile::tempdir().unwrap();
    let src = dir.path().join("Loinc_2.83.db");
    let dest = dir.path().join("loinc-2.83.db");
    make_mini_loinc(&src);

    loinc::convert(&src, &dest, None, None, false).unwrap();
    verify(&dest).expect("LOINC edition must verify");

    let db = open_readonly(&dest).unwrap();
    let code_link: String = db
        .query_row("SELECT value FROM meta WHERE key='codeLink'", [], |r| {
            r.get(0)
        })
        .unwrap();
    assert_eq!(code_link, r#""https://loinc.org/{code}/""#);

    let ancestor_pres: Option<String> = db
        .query_row(
            "SELECT presentation FROM property WHERE code='ancestor'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(ancestor_pres, None);
}

#[test]
fn rxnorm_emits_code_link_and_records_rank_ids_in_derived_by_importer() {
    let dir = tempfile::tempdir().unwrap();
    let src = dir.path().join("rxnorm_03022026.db");
    let dest = dir.path().join("rxnorm-03022026.db");
    make_mini_rxnorm(&src);

    rxnorm::convert(&src, &dest, Some("03022026"), None, true).unwrap();
    verify(&dest).expect("RxNorm edition must verify");

    let db = open_readonly(&dest).unwrap();
    let code_link: String = db
        .query_row("SELECT value FROM meta WHERE key='codeLink'", [], |r| {
            r.get(0)
        })
        .unwrap();
    assert_eq!(
        code_link,
        r#""https://mor.nlm.nih.gov/RxNav/search?searchBy=RXCUI&searchTerm={code}""#
    );

    let derived_raw: String = db
        .query_row(
            "SELECT value FROM meta WHERE key='derived-by-importer'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    let derived: Value = serde_json::from_str(&derived_raw).unwrap();
    let names: Vec<(&str, &str)> = derived
        .as_array()
        .unwrap()
        .iter()
        .map(|d| (d["table"].as_str().unwrap(), d["name"].as_str().unwrap()))
        .collect();
    assert!(names.contains(&("ix_order", "rank")), "{names:?}");
    assert!(names.contains(&("ix_order", "ids")), "{names:?}");
}

#[test]
fn snomed_definition_status_id_presentation_matches_js() {
    let rule = snomed::catalog_rule("definitionStatusId", "link");
    assert_eq!(
        rule.presentation,
        Some(r#"{"parts":["description","code-display"]}"#)
    );
}

#[test]
fn compare_editions_normalizes_real_vs_integer_boolean_literals() {
    let dir = tempfile::tempdir().unwrap();
    let js_like = dir.path().join("js_like.db");
    let rust_like = dir.path().join("rust_like.db");

    for (path, real_bool) in [(&js_like, true), (&rust_like, false)] {
        let mut w = Writer::create(path).unwrap();
        w.db.execute(
            "INSERT INTO code_system (cs_id,uri,version,name,content,default_language,served,concept_count,active_count) \
             VALUES (1,'http://example.org/bool','1','Bool','complete','en',1,2,2)",
            [],
        )
        .unwrap();
        let flag = w.add_property(PropertySpec::new("flag", "literal").fhir_type("boolean"));
        w.db.execute_batch(
            "INSERT INTO concept VALUES (1,1,'a',1,'Alpha'),(2,1,'b',1,'Beta');
             INSERT INTO item VALUES (3,1,0,NULL,1,'en',NULL,'Alpha',1,1,NULL),(4,2,0,NULL,1,'en',NULL,'Beta',1,1,NULL);",
        )
        .unwrap();
        if real_bool {
            // Simulates Node `node:sqlite` writing JS numbers 0/1 as SQLite REAL 0.0/1.0
            w.db.execute(
                "INSERT INTO literal VALUES (1,?1,0,1.0,1,NULL),(2,?1,0,0.0,1,NULL)",
                [flag],
            )
            .unwrap();
        } else {
            w.db.execute(
                "INSERT INTO literal VALUES (1,?1,0,1,1,NULL),(2,?1,0,0,1,NULL)",
                [flag],
            )
            .unwrap();
        }
        w.set_meta("codeLink", r#""https://example.org/code/{code}""#);
        w.finish("test", &[], &serde_json::json!({})).unwrap();
        verify(path).expect("edition with codeLink and boolean literal must verify");
    }

    let cmp = compare_editions(&js_like, &rust_like).unwrap();
    assert!(cmp.literal_shared_props.multiset_equal, "{cmp:?}");
    assert!(cmp.content_equivalent, "{cmp:?}");
}
