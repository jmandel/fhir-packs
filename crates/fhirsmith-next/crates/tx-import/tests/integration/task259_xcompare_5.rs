//! Task 259 Wave 1 Track 4 — permanent fast offline regression tests for the remaining 5
//! terminologies (**CPT, ICD-11 (MMS/ICF/Foundation), NDC, OMOP, UNII**) cross-importer /
//! PR #489 JS `sqlite-v2` interop fixes:
//!
//! 1. `reading::set_properties` includes `property WHERE subsumption = 1` (e.g. ICD-11 `parent`,
//!    matching PR #489 JS `tx/importers/sqlite-v2/indexes.js:154`) and
//!    `meta['search'].candidates.hasLiteral.property` (matching `indexes.js:157-159`), so Rust
//!    `tx-import` emits identical `ix_set` kind-5 sets and `tx-import verify` accepts PR #489
//!    JS-reindexed ICD-11 MMS/ICF/Foundation files instead of rejecting property 1.
//! 2. `compare::compare_editions` deduplicates chunked `ix_order` names (`SELECT DISTINCT name`)
//!    and treats `provenance.*` meta keys (`provenance.builtAt`, `provenance.rebuild`, etc.) as
//!    provenance rather than non-provenance metadata diffs.
//! 3. End-to-end `convert -> verify -> reindex -> rebuild -> compare_editions` and
//!    `meta['derived-by-importer']` preservation checks across all 5 terminologies (7 DBs: CPT,
//!    ICD-11 MMS/ICF/Foundation, NDC, OMOP, UNII).

use rusqlite::Connection;
use serde_json::{Value, json};
use std::collections::BTreeSet;
use std::path::Path;
use tx_import::compare::compare_editions;
use tx_import::importers::{cpt, icd11, ndc, omop, unii};
use tx_import::reading::set_properties;
use tx_import::upgrade::rebuild;
use tx_import::verify::verify;
use tx_import::writer::{PropertySpec, Writer, build_indexes, finalize_sqlite, open_readonly};

fn assert_derived_orders_declared(path: &Path) {
    let db = open_readonly(path).unwrap();
    let present: BTreeSet<String> = db
        .prepare("SELECT DISTINCT name FROM ix_order WHERE name != 'active' ORDER BY name")
        .unwrap()
        .query_map([], |r| r.get::<_, String>(0))
        .unwrap()
        .map(|r| r.unwrap())
        .collect();
    if present.is_empty() {
        return;
    }
    let raw: String = db
        .query_row(
            "SELECT value FROM meta WHERE key = 'derived-by-importer'",
            [],
            |r| r.get(0),
        )
        .unwrap_or_else(|_| panic!("{}: missing meta derived-by-importer", path.display()));
    let arr: Value = serde_json::from_str(&raw).unwrap();
    let declared: BTreeSet<String> = arr
        .as_array()
        .unwrap()
        .iter()
        .filter(|e| e["table"] == "ix_order")
        .map(|e| e["name"].as_str().unwrap().to_owned())
        .collect();
    assert!(
        present.is_subset(&declared),
        "{}: ix_order names {present:?} not covered by derived-by-importer {declared:?}",
        path.display()
    );
}

fn reindex_copy(src: &Path, dest: &Path) {
    std::fs::copy(src, dest).unwrap();
    let db = Connection::open(dest).unwrap();
    db.execute_batch("PRAGMA journal_mode=OFF; PRAGMA synchronous=OFF;")
        .unwrap();
    build_indexes(&db).unwrap();
    finalize_sqlite(&db, dest).unwrap();
}

fn assert_roundtrip_verify_reindex_rebuild(orig: &Path, dir: &tempfile::TempDir, tag: &str) {
    verify(orig).unwrap_or_else(|e| panic!("{tag} initial verify failed: {e}"));
    assert_derived_orders_declared(orig);

    // 1. Reindex a copy and compare
    let reindexed = dir.path().join(format!("{tag}-reindexed.db"));
    reindex_copy(orig, &reindexed);
    verify(&reindexed).unwrap_or_else(|e| panic!("{tag} reindex verify failed: {e}"));
    let cmp_reidx = compare_editions(orig, &reindexed).unwrap();
    assert!(
        cmp_reidx.content_equivalent,
        "{tag} reindex: {cmp_reidx:#?}"
    );
    assert!(
        cmp_reidx.meta.changed_non_provenance.is_empty(),
        "{tag} reindex changed meta: {:?}",
        cmp_reidx.meta
    );

    // 2. Rebuild a copy and compare (exercises provenance.rebuild + provenance.builtAt filtering)
    let rebuilt = dir.path().join(format!("{tag}-rebuilt.db"));
    rebuild(orig, &rebuilt).unwrap_or_else(|e| panic!("{tag} rebuild failed: {e}"));
    verify(&rebuilt).unwrap_or_else(|e| panic!("{tag} rebuild verify failed: {e}"));
    let cmp_reb = compare_editions(orig, &rebuilt).unwrap();
    assert!(cmp_reb.content_equivalent, "{tag} rebuild: {cmp_reb:#?}");
    assert!(
        cmp_reb.meta.extra_in_new.is_empty(),
        "{tag} rebuild unexpected extra meta (provenance.* must be filtered): {:?}",
        cmp_reb.meta
    );
    assert!(
        cmp_reb.meta.missing_in_new.is_empty(),
        "{tag} rebuild unexpected missing meta: {:?}",
        cmp_reb.meta
    );
    assert!(
        cmp_reb.meta.changed_non_provenance.is_empty(),
        "{tag} rebuild unexpected changed meta: {:?}",
        cmp_reb.meta
    );
    assert_eq!(cmp_reb.ix_orders_old, cmp_reb.ix_orders_new);
    let unique_orders: BTreeSet<&String> = cmp_reb.ix_orders_old.iter().collect();
    assert_eq!(
        unique_orders.len(),
        cmp_reb.ix_orders_old.len(),
        "{tag}: ix_orders must be deduplicated: {:?}",
        cmp_reb.ix_orders_old
    );
}

#[test]
fn icd11_mms_icf_foundation_emit_subsumption_kind5_sets_and_verify() {
    let dir = tempfile::tempdir().unwrap();
    let src = dir.path().join("icd11_src.db");
    let out_dir = dir.path().join("out");
    {
        let db = Connection::open(&src).unwrap();
        db.execute_batch(
            "CREATE TABLE meta(key TEXT PRIMARY KEY, value TEXT);
             CREATE TABLE system(id INTEGER PRIMARY KEY, code TEXT, url TEXT, version TEXT, title TEXT, is_tree INTEGER);
             CREATE TABLE system_title(system INTEGER, lang TEXT, title TEXT);
             CREATE TABLE concept(id INTEGER PRIMARY KEY, system INTEGER, entity_id TEXT, uri TEXT,
               code TEXT, class_kind TEXT, selectable INTEGER, residual TEXT, block_id TEXT,
               code_range TEXT, source_uri TEXT, browser_url TEXT, lft INTEGER);
             CREATE TABLE concept_parent(child INTEGER, parent INTEGER, seq INTEGER);
             CREATE TABLE designation(concept INTEGER, lang TEXT, kind TEXT, value TEXT, seq INTEGER);
             CREATE TABLE pc_scale(id INTEGER PRIMARY KEY, concept INTEGER, seq INTEGER, axis TEXT,
               axis_name TEXT, required INTEGER, allow_multiple TEXT, value_set_uri TEXT);
             CREATE TABLE pc_scale_entity(scale INTEGER, target INTEGER, target_uri TEXT, seq INTEGER);
             INSERT INTO meta VALUES ('release', '2026-01');
             INSERT INTO system VALUES
               (1, 'mms', 'http://id.who.int/icd/release/11/mms', '2026-01', 'ICD-11 MMS', 1),
               (2, 'icf', 'http://id.who.int/icd/release/11/icf', '2026-01', 'ICD-11 ICF', 1),
               (3, 'foundation', 'http://id.who.int/icd/entity', '2026-01', 'ICD-11 Foundation', 0);
             INSERT INTO system_title VALUES
               (1, 'en', 'ICD-11 MMS'), (1, 'es', 'CIE-11 MMS'), (1, 'fr', 'CIM-11 MMS'),
               (2, 'en', 'ICD-11 ICF'),
               (3, 'en', 'ICD-11 Foundation');
             -- MMS
             INSERT INTO concept VALUES
               (1, 1, '100', 'http://id.who.int/icd/release/11/2026-01/mms/100', '01', 'chapter', 0, NULL, NULL, NULL, 'http://id.who.int/icd/entity/100', NULL, 1),
               (2, 1, '200', 'http://id.who.int/icd/release/11/2026-01/mms/200', '1A00', 'category', 1, NULL, NULL, NULL, 'http://id.who.int/icd/entity/200', NULL, 2);
             INSERT INTO concept_parent VALUES (2, 1, 0);
             INSERT INTO designation VALUES
               (1, 'en', 'title', 'Infectious diseases', 0),
               (2, 'en', 'title', 'Cholera', 0),
               (2, 'es', 'title', 'Cólera', 0),
               (2, 'fr', 'title', 'Choléra', 0);
             -- ICF
             INSERT INTO concept VALUES
               (10, 2, '1000', 'http://id.who.int/icd/release/11/2026-01/icf/1000', NULL, 'chapter', 0, NULL, NULL, NULL, 'http://id.who.int/icd/entity/1000', NULL, 1),
               (11, 2, '1001', 'http://id.who.int/icd/release/11/2026-01/icf/1001', 'b110', 'category', 1, NULL, NULL, NULL, 'http://id.who.int/icd/entity/1001', NULL, 2);
             INSERT INTO concept_parent VALUES (11, 10, 0);
             INSERT INTO designation VALUES
               (10, 'en', 'title', 'Body functions', 0),
               (11, 'en', 'title', 'Consciousness functions', 0);
             -- Foundation
             INSERT INTO concept VALUES
               (20, 3, '2000', 'http://id.who.int/icd/entity/2000', NULL, NULL, 0, NULL, NULL, NULL, NULL, NULL, NULL),
               (21, 3, '2001', 'http://id.who.int/icd/entity/2001', NULL, NULL, 0, NULL, NULL, NULL, NULL, NULL, NULL);
             INSERT INTO concept_parent VALUES (21, 20, 0);
             INSERT INTO designation VALUES
               (20, 'en', 'title', 'ICD Entity', 0),
               (21, 'en', 'title', 'Cholera entity', 0);",
        )
        .unwrap();
    }

    let outs =
        icd11::convert_all(&src, &out_dir, &["mms", "icf", "foundation"], "-t1", false).unwrap();
    assert_eq!(outs.len(), 3);

    for sys in ["mms", "icf", "foundation"] {
        let path = out_dir.join(format!("icd11-{sys}-2026-01-t1.db"));
        assert_roundtrip_verify_reindex_rebuild(&path, &dir, &format!("icd11-{sys}"));

        // Regression: `parent` (subsumption = 1) must be in `set_properties` AND have kind-5
        // sets in `ix_set`, matching PR #489 JS `indexes.js` `setPropertyIds`.
        let db = open_readonly(&path).unwrap();
        let parent_id: i64 = db
            .query_row("SELECT id FROM property WHERE subsumption = 1", [], |r| {
                r.get(0)
            })
            .unwrap();
        assert!(
            set_properties(&db).unwrap().contains(&parent_id),
            "{sys}: set_properties must include subsumption=1 property {parent_id}"
        );
        let kind5_rows: i64 = db
            .query_row(
                "SELECT count(*) FROM ix_set WHERE kind = 5 AND property_id = ?1",
                [parent_id],
                |r| r.get(0),
            )
            .unwrap();
        assert!(
            kind5_rows >= 1,
            "{sys}: expected >=1 ix_set kind-5 row for subsumption property {parent_id}, got {kind5_rows}"
        );
    }
}

#[test]
fn search_candidates_has_literal_property_gets_kind5_set_and_verifies() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("search_cand.db");
    let mut w = Writer::create(&path).unwrap();
    w.db.execute(
        "INSERT INTO code_system (cs_id,uri,version,name,content,default_language,served,concept_count,active_count) \
         VALUES (1,'http://example.org/cand','1','Cand','complete','en',1,2,2)",
        [],
    )
    .unwrap();
    // Property `bucket` is NOT in `filter` and NOT in `conceptStatus`, only in `search.candidates.hasLiteral`.
    let bucket = w.add_property(PropertySpec::new("bucket", "literal").fhir_type("code"));
    w.db.execute_batch(&format!(
        "INSERT INTO concept VALUES (1,1,'c1',1,'Alpha'),(2,1,'c2',1,'Beta');
         INSERT INTO item VALUES (3,1,0,NULL,1,'en',NULL,'Alpha',1,1,NULL),(4,2,0,NULL,1,'en',NULL,'Beta',1,1,NULL);
         INSERT INTO literal (subject_id,property_id,group_id,value,active) VALUES (1,{bucket},0,'primary',1),(2,{bucket},0,'synonym',1);"
    ))
    .unwrap();
    w.set_meta(
        "search",
        json!({
            "names": {"items": {"designations": true}},
            "candidates": {"hasLiteral": {"property": "bucket", "except": ["synonym"]}}
        })
        .to_string(),
    );
    w.finish("test", &[], &json!({})).unwrap();

    verify(&path).expect("DB with search.candidates.hasLiteral kind-5 sets must verify");
    let db = open_readonly(&path).unwrap();
    assert!(set_properties(&db).unwrap().contains(&bucket));
    let kind5_rows: i64 = db
        .query_row(
            "SELECT count(*) FROM ix_set WHERE kind = 5 AND property_id = ?1",
            [bucket],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(kind5_rows, 2);
}

#[test]
fn compare_editions_deduplicates_chunked_ix_order_and_ignores_provenance_prefix() {
    let dir = tempfile::tempdir().unwrap();
    let orig = dir.path().join("chunked.db");
    let rebuilt = dir.path().join("chunked-rebuilt.db");

    {
        let mut w = Writer::create(&orig).unwrap();
        let n = 1100_i64; // > 1024 -> spans 2 `ix_order` pages
        w.db.execute(
            "INSERT INTO code_system (cs_id,uri,version,name,content,default_language,served,concept_count,active_count) \
             VALUES (1,'http://example.org/chunked','1','Chunked','complete','en',1,?1,?1)",
            [n],
        )
        .unwrap();
        let mut order_ids = Vec::with_capacity(n as usize);
        for i in 1..=n {
            w.db.execute(
                "INSERT INTO concept VALUES (?1,1,?2,1,?3)",
                rusqlite::params![i, format!("C{i:04}"), format!("Concept {i}")],
            )
            .unwrap();
            w.db.execute(
                "INSERT INTO item VALUES (?1,?2,0,NULL,1,'en',NULL,?3,1,1,NULL)",
                rusqlite::params![n + i, i, format!("Concept {i}")],
            )
            .unwrap();
            order_ids.push(i as u32);
        }
        w.write_order("walk", &order_ids, Some(n as usize)).unwrap();
        w.finish("test", &[], &json!({})).unwrap();
    }

    verify(&orig).unwrap();
    // Confirm raw `ix_order` actually has 2 pages of `walk`
    {
        let db = open_readonly(&orig).unwrap();
        let pages: i64 = db
            .query_row(
                "SELECT count(*) FROM ix_order WHERE name = 'walk'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(pages, 2);
    }

    rebuild(&orig, &rebuilt).unwrap();
    verify(&rebuilt).unwrap();

    let cmp = compare_editions(&orig, &rebuilt).unwrap();
    assert!(cmp.content_equivalent, "{cmp:#?}");
    assert_eq!(cmp.ix_orders_old, vec!["walk"]);
    assert_eq!(cmp.ix_orders_new, vec!["walk"]);
    assert!(cmp.meta.extra_in_new.is_empty(), "{:?}", cmp.meta);
    assert!(cmp.meta.missing_in_new.is_empty(), "{:?}", cmp.meta);
    assert!(cmp.meta.changed_non_provenance.is_empty(), "{:?}", cmp.meta);
}

#[test]
fn cpt_ndc_omop_unii_convert_verify_reindex_rebuild_roundtrip() {
    let dir = tempfile::tempdir().unwrap();

    // 1. CPT
    let cpt_src = dir.path().join("cpt_src.db");
    let cpt_dest = dir.path().join("cpt.db");
    {
        let db = Connection::open(&cpt_src).unwrap();
        db.execute_batch(
            "CREATE TABLE Information(name TEXT PRIMARY KEY, value TEXT);
             CREATE TABLE Concepts(code TEXT PRIMARY KEY, modifier INTEGER);
             CREATE TABLE Designations(code TEXT, type TEXT, sequence INTEGER, value TEXT,
               PRIMARY KEY(code, type, sequence));
             CREATE TABLE Properties(code TEXT, name TEXT, sequence INTEGER, value TEXT,
               PRIMARY KEY(code, name, sequence));
             INSERT INTO Information VALUES('version', '2023');
             INSERT INTO Concepts VALUES ('99213', 0), ('25', 1);
             INSERT INTO Designations VALUES
               ('99213', 'display', 0, 'Office visit'),
               ('99213', 'clinician', 1, 'Established patient'),
               ('25', 'display', 0, 'Significant E/M');
             INSERT INTO Properties VALUES
               ('99213', 'kind', 0, 'code'),
               ('25', 'kind', 0, 'general');",
        )
        .unwrap();
    }
    cpt::convert(&cpt_src, &cpt_dest, None).unwrap();
    assert_roundtrip_verify_reindex_rebuild(&cpt_dest, &dir, "cpt");

    // 2. NDC
    let ndc_src = dir.path().join("ndc_src.db");
    let ndc_dest = dir.path().join("ndc.db");
    {
        let db = Connection::open(&ndc_src).unwrap();
        db.execute_batch(
            "CREATE TABLE NDCProducts (NDCKey INTEGER PRIMARY KEY, Code TEXT, LastSeen TEXT,
               Active INTEGER, Type INTEGER, TradeName TEXT, Suffix TEXT, DoseForm INTEGER,
               Route INTEGER, StartDate TEXT, EndDate TEXT, Category TEXT, Company INTEGER, Generics TEXT);
             CREATE TABLE NDCPackages (NDCKey INTEGER PRIMARY KEY, ProductKey INTEGER, Code TEXT,
               Code11 TEXT, LastSeen TEXT, Active INTEGER, Description TEXT);
             CREATE TABLE NDCProductTypes (NDCKey INTEGER PRIMARY KEY, Name TEXT);
             CREATE TABLE NDCOrganizations (NDCKey INTEGER PRIMARY KEY, Name TEXT);
             CREATE TABLE NDCDoseForms (NDCKey INTEGER PRIMARY KEY, Name TEXT);
             CREATE TABLE NDCRoutes (NDCKey INTEGER PRIMARY KEY, Name TEXT);
             CREATE TABLE NDCVersion (Version TEXT);
             INSERT INTO NDCVersion VALUES ('2021-11-01');
             INSERT INTO NDCProductTypes VALUES (1, 'HUMAN PRESCRIPTION DRUG');
             INSERT INTO NDCOrganizations VALUES (1, 'Acme Labs');
             INSERT INTO NDCDoseForms VALUES (1, 'TABLET');
             INSERT INTO NDCRoutes VALUES (1, 'ORAL');
             INSERT INTO NDCProducts VALUES
               (10, '0002-1200', '2021-11-01', 1, 1, 'Amyvid', '', 1, 1, '20200101', NULL, 'NDA', 1, 'florbetapir');
             INSERT INTO NDCPackages VALUES
               (101, 10, '0002-1200-10', '00002120010', '2021-11-01', 1, '10 mL VIAL');",
        )
        .unwrap();
    }
    ndc::convert(&ndc_src, &ndc_dest, None).unwrap();
    assert_roundtrip_verify_reindex_rebuild(&ndc_dest, &dir, "ndc");

    // 3. OMOP
    let omop_src = dir.path().join("omop_src.db");
    let omop_dest = dir.path().join("omop.db");
    {
        let db = Connection::open(&omop_src).unwrap();
        db.execute_batch(
            "CREATE TABLE Relationships (relationship_concept_id bigint PRIMARY KEY,
               relationship_id TEXT, relationship_name TEXT, is_hierarchical int,
               defines_ancestry int, reverse_relationship_id TEXT);
             CREATE TABLE Vocabularies (vocabulary_concept_id bigint PRIMARY KEY,
               vocabulary_id TEXT, vocabulary_name TEXT, vocabulary_reference TEXT,
               vocabulary_version TEXT);
             CREATE TABLE Domains (domain_concept_id bigint PRIMARY KEY, domain_id TEXT, domain_name TEXT);
             CREATE TABLE ConceptClasses (concept_class_concept_id bigint PRIMARY KEY,
               concept_class_id TEXT, concept_class_name TEXT);
             CREATE TABLE Concepts (concept_id bigint PRIMARY KEY, concept_name TEXT, domain_id bigint,
               vocabulary_id bigint, concept_class_id bigint, standard_concept TEXT,
               concept_code TEXT, valid_start_date TEXT, valid_end_date TEXT, invalid_reason TEXT);
             CREATE TABLE ConceptSynonyms (concept_id bigint, concept_synonym_name TEXT, language_concept_id bigint);
             CREATE TABLE ConceptRelationships (concept_id_1 bigint, concept_id_2 bigint,
               relationship_id bigint, valid_start_date TEXT, valid_end_date TEXT, invalid_reason TEXT);
             INSERT INTO Vocabularies VALUES
               (1, 'OMOP Extension', 'OMOP Extension', '', 'OMOP Extension 20240716'),
               (44819097, 'SNOMED', 'SNOMED', '', '2025');
             INSERT INTO Domains VALUES (21, 'Condition', 'Condition');
             INSERT INTO ConceptClasses VALUES (31, 'Clinical Finding', 'Clinical Finding');
             INSERT INTO Relationships VALUES (44818723, 'Subsumes', 'Subsumes', 1, 1, 'Is a');
             INSERT INTO Concepts VALUES
               (193250, 'Gastric hemorrhage', 21, 44819097, 31, 'S', '61401005', '19700101', '20991231', NULL),
               (3033733, 'Retired finding', 21, 44819097, 31, 'S', '999999', '19700101', '20220101', 'D');",
        )
        .unwrap();
    }
    omop::convert(&omop_src, &omop_dest, None).unwrap();
    assert_roundtrip_verify_reindex_rebuild(&omop_dest, &dir, "omop");

    // 4. UNII
    let unii_src = dir.path().join("unii_src.db");
    let unii_dest = dir.path().join("unii.db");
    {
        let db = Connection::open(&unii_src).unwrap();
        db.execute_batch(
            "CREATE TABLE UniiVersion(Version TEXT);
             CREATE TABLE Unii(UniiKey INTEGER PRIMARY KEY, Code TEXT, Display TEXT);
             CREATE TABLE UniiDesc(UniiDescKey INTEGER PRIMARY KEY, UniiKey INTEGER, Type TEXT, Display TEXT);
             INSERT INTO UniiVersion VALUES('2024-06-22');
             INSERT INTO Unii VALUES (1, '000705ZASD', 'ADECATUMUMAB');
             INSERT INTO UniiDesc VALUES (1, 1, 'cn', 'ADECATUMUMAB'), (2, 1, 'sys', 'MT-201');",
        )
        .unwrap();
    }
    unii::convert(&unii_src, &unii_dest, None).unwrap();
    assert_roundtrip_verify_reindex_rebuild(&unii_dest, &dir, "unii");
}
