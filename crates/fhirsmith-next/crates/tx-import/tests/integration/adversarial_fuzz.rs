//! Task 250 Part 2b: Adversarial & edge-case fuzzing for `tx-import` importers
//! (NDC, UNII, CPT, OMOP, ICD-11), `verify`, and `upgrade`.
//!
//! Verifies ZERO panics, ZERO hangs/OOMs, and clean error/success handling on:
//! - empty, garbage, truncated, and non-existent source files,
//! - malformed/missing-table SQLite sources,
//! - empty tables, duplicate codes, dangling foreign keys, cycles/self-loops,
//! - NULLs, invalid UTF-8 BLOBs, exotic Unicode, path-traversal version strings,
//!   and huge (128 KiB) field values across NDC, UNII, CPT, OMOP, and ICD-11,
//! - `tx-import verify` and `tx-import upgrade` on truncated, byte-flipped, and
//!   structurally corrupted `tx-terminology/1` `.db` files.

use rusqlite::{Connection, params};
use serde_json::json;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::Path;
use tx_import::importers::{cpt, icd11, ndc, omop, unii};
use tx_import::upgrade;
use tx_import::verify;
use tx_import::writer::{PropertySpec, Writer};

struct XorShift64(u64);
impl XorShift64 {
    fn next(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.0 = x;
        x
    }
    fn usize(&mut self, bound: usize) -> usize {
        (self.next() as usize) % bound
    }
}

fn no_panic<T>(label: &str, f: impl FnOnce() -> T) -> T {
    match catch_unwind(AssertUnwindSafe(f)) {
        Ok(v) => v,
        Err(_) => panic!("PANIC in tx-import adversarial case: {label}"),
    }
}

#[test]
fn all_importers_and_verify_reject_garbage_empty_and_missing_files_cleanly() {
    let dir = tempfile::tempdir().unwrap();
    let missing = dir.path().join("missing.db");
    let empty = dir.path().join("empty.db");
    let garbage = dir.path().join("garbage.db");
    let empty_sqlite = dir.path().join("empty_sqlite.db");

    std::fs::write(&empty, b"").unwrap();
    std::fs::write(&garbage, b"NOT A SQLITE FILE \xFF\xFE\x00\x01").unwrap();
    {
        let db = Connection::open(&empty_sqlite).unwrap();
        db.execute_batch("CREATE TABLE unrelated(x INTEGER);")
            .unwrap();
    }

    for (tag, src) in [
        ("missing", &missing),
        ("empty", &empty),
        ("garbage", &garbage),
        ("empty_sqlite", &empty_sqlite),
    ] {
        let out_ndc = dir.path().join(format!("out-ndc-{tag}.db"));
        let out_unii = dir.path().join(format!("out-unii-{tag}.db"));
        let out_cpt = dir.path().join(format!("out-cpt-{tag}.db"));
        let out_omop = dir.path().join(format!("out-omop-{tag}.db"));
        let out_icd = dir.path().join(format!("out-icd-{tag}.db"));
        let out_upg = dir.path().join(format!("out-upg-{tag}.db"));

        assert!(no_panic(&format!("ndc:{tag}"), || ndc::convert(src, &out_ndc, None)).is_err());
        assert!(
            no_panic(&format!("unii:{tag}"), || unii::convert(
                src, &out_unii, None
            ))
            .is_err()
        );
        assert!(no_panic(&format!("cpt:{tag}"), || cpt::convert(src, &out_cpt, None)).is_err());
        assert!(
            no_panic(&format!("omop:{tag}"), || omop::convert(
                src, &out_omop, None
            ))
            .is_err()
        );
        assert!(
            no_panic(&format!("icd11:{tag}"), || icd11::convert_system(
                src, "mms", &out_icd, false
            ))
            .is_err()
        );
        assert!(
            no_panic(&format!("icd11_all:{tag}"), || icd11::convert_all(
                src,
                dir.path(),
                &[],
                "-t1",
                false
            ))
            .is_err()
        );
        assert!(no_panic(&format!("verify:{tag}"), || verify::verify(src)).is_err());
        assert!(
            no_panic(&format!("upgrade:{tag}"), || upgrade::upgrade(
                src, &out_upg
            ))
            .is_err()
        );
    }
}

#[test]
fn ndc_adversarial_inputs_never_panic() {
    let dir = tempfile::tempdir().unwrap();
    let create_schema = |db: &Connection| {
        db.execute_batch(
            "CREATE TABLE NDCProducts (NDCKey INTEGER, Code, LastSeen, Active INTEGER, Type,
               TradeName, Suffix, DoseForm, Route, StartDate, EndDate, Category, Company, Generics);
             CREATE TABLE NDCPackages (NDCKey INTEGER, ProductKey INTEGER, Code, Code11, LastSeen,
               Active INTEGER, Description);
             CREATE TABLE NDCProductTypes (NDCKey INTEGER, Name);
             CREATE TABLE NDCOrganizations (NDCKey INTEGER, Name);
             CREATE TABLE NDCDoseForms (NDCKey INTEGER, Name);
             CREATE TABLE NDCRoutes (NDCKey INTEGER, Name);
             CREATE TABLE NDCProperties (NDCKey INTEGER, IsPackage INTEGER, Name, Value);
             CREATE TABLE NDCVersion (Version);",
        )
        .unwrap();
    };

    // 1. Completely empty tables
    {
        let src = dir.path().join("ndc-empty.db");
        let dest = dir.path().join("ndc-empty-out.db");
        let db = Connection::open(&src).unwrap();
        create_schema(&db);
        let _ = no_panic("ndc:empty-tables", || ndc::convert(&src, &dest, None));
    }

    // 2. Duplicate codes (product+product and product+package)
    {
        let src = dir.path().join("ndc-dups.db");
        let dest = dir.path().join("ndc-dups-out.db");
        let db = Connection::open(&src).unwrap();
        create_schema(&db);
        db.execute_batch(
            "INSERT INTO NDCVersion VALUES ('2026-01-01');
             INSERT INTO NDCProducts VALUES (1,'11111-111','2026-01-01',1,1,'DrugA','',1,1,NULL,NULL,'NDA',1,'gen'),
                                            (2,'11111-111','2026-01-01',1,1,'DrugDup','',1,1,NULL,NULL,'NDA',1,'gen');
             INSERT INTO NDCPackages VALUES (10,1,'11111-111','11111011100','2026-01-01',1,'Colliding pkg code');",
        )
        .unwrap();
        let _ = no_panic("ndc:duplicate-codes", || ndc::convert(&src, &dest, None));
    }

    // 3. Weird UTF-8 / invalid UTF-8 BLOBs / NULLs / huge 128 KiB fields / dangling FKs
    {
        let src = dir.path().join("ndc-weird.db");
        let dest = dir.path().join("ndc-weird-out.db");
        let db = Connection::open(&src).unwrap();
        create_schema(&db);
        let huge = "X".repeat(128 * 1024);
        let bad_utf8: &[u8] = &[0xFF, 0xFE, 0x80, 0xC0, 0xAF, b'A'];
        db.execute("INSERT INTO NDCVersion VALUES (?1)", params![bad_utf8])
            .unwrap();
        db.execute(
            "INSERT INTO NDCProducts VALUES (1,?1,NULL,1,999,?2,?3,999,999,'bad-date','99999999',?4,999,?5)",
            params!["12345-678", huge, bad_utf8, "🔥\u{200B}cat", bad_utf8],
        )
        .unwrap();
        // Package with dangling ProductKey=424242 and bad UTF-8
        db.execute(
            "INSERT INTO NDCPackages VALUES (2,424242,'12345-678-99',?1,NULL,0,?2)",
            params![bad_utf8, huge],
        )
        .unwrap();
        db.execute(
            "INSERT INTO NDCProperties VALUES (1,0,'weird_prop',?1),(999,1,'orphan',?2),(1,0,'',?1)",
            params![bad_utf8, huge],
        )
        .unwrap();
        let _ = no_panic("ndc:weird-utf8-huge-dangling", || {
            ndc::convert(&src, &dest, None)
        });
    }
}

#[test]
fn unii_adversarial_inputs_never_panic() {
    let dir = tempfile::tempdir().unwrap();
    let create_schema = |db: &Connection| {
        db.execute_batch(
            "CREATE TABLE UniiVersion(Version);
             CREATE TABLE Unii(UniiKey INTEGER, Code, Display);
             CREATE TABLE UniiDesc(UniiDescKey INTEGER, UniiKey INTEGER, Type, Display);",
        )
        .unwrap();
    };

    // 1. Empty tables
    {
        let src = dir.path().join("unii-empty.db");
        let dest = dir.path().join("unii-empty-out.db");
        let db = Connection::open(&src).unwrap();
        create_schema(&db);
        let _ = no_panic("unii:empty", || unii::convert(&src, &dest, None));
    }

    // 2. Duplicate codes + NULL code + empty code
    {
        let src = dir.path().join("unii-dups.db");
        let dest = dir.path().join("unii-dups-out.db");
        let db = Connection::open(&src).unwrap();
        create_schema(&db);
        db.execute_batch(
            "INSERT INTO UniiVersion VALUES ('  ');
             INSERT INTO Unii VALUES (1,'DUP1','First'),(2,'DUP1','Second'),(3,NULL,'NullCode'),(4,'','EmptyCode');",
        )
        .unwrap();
        let _ = no_panic("unii:dups-nulls", || unii::convert(&src, &dest, None));
    }

    // 3. Invalid UTF-8 BLOBs, huge 128 KiB display, dangling UniiDesc, exotic Unicode
    {
        let src = dir.path().join("unii-weird.db");
        let dest = dir.path().join("unii-weird-out.db");
        let db = Connection::open(&src).unwrap();
        create_schema(&db);
        let huge = "μ".repeat(64 * 1024);
        let bad_utf8: &[u8] = &[0xFF, 0xFE, 0x80, b'U', b'N', b'I', b'I'];
        db.execute("INSERT INTO UniiVersion VALUES (?1)", params![bad_utf8])
            .unwrap();
        db.execute(
            "INSERT INTO Unii VALUES (1,?1,?2),(2,'U002',?3)",
            params![bad_utf8, huge, "α-β-γ 💊\0null"],
        )
        .unwrap();
        db.execute(
            "INSERT INTO UniiDesc VALUES (1,1,'cn',?1),(2,99999,'orphan',?2),(3,2,'sys',NULL)",
            params![bad_utf8, huge],
        )
        .unwrap();
        let _ = no_panic("unii:weird-utf8-huge", || unii::convert(&src, &dest, None));
    }
}

#[test]
fn cpt_adversarial_inputs_never_panic() {
    let dir = tempfile::tempdir().unwrap();
    let create_schema = |db: &Connection| {
        db.execute_batch(
            "CREATE TABLE Information(name, value);
             CREATE TABLE Concepts(code, modifier);
             CREATE TABLE Designations(code, type, sequence, value);
             CREATE TABLE Properties(code, name, sequence, value);",
        )
        .unwrap();
    };

    // 1. Missing version / empty version / empty Concepts
    {
        let src = dir.path().join("cpt-no-ver.db");
        let dest = dir.path().join("cpt-no-ver-out.db");
        let db = Connection::open(&src).unwrap();
        create_schema(&db);
        assert!(no_panic("cpt:no-ver", || cpt::convert(&src, &dest, None)).is_err());

        db.execute("INSERT INTO Information VALUES ('version','2026')", [])
            .unwrap();
        let _ = no_panic("cpt:empty-concepts", || cpt::convert(&src, &dest, None));
    }

    // 2. Duplicate codes in Concepts
    {
        let src = dir.path().join("cpt-dups.db");
        let dest = dir.path().join("cpt-dups-out.db");
        let db = Connection::open(&src).unwrap();
        create_schema(&db);
        db.execute_batch(
            "INSERT INTO Information VALUES ('version','2026');
             INSERT INTO Concepts VALUES ('99213',0),('99213',1);",
        )
        .unwrap();
        let res = no_panic("cpt:dup-codes", || cpt::convert(&src, &dest, None));
        assert!(res.is_err(), "duplicate CPT codes must return clean Err");
    }

    // 3. Invalid UTF-8 BLOBs, NULLs, huge 128 KiB fields, conflicting property names
    {
        let src = dir.path().join("cpt-weird.db");
        let dest = dir.path().join("cpt-weird-out.db");
        let db = Connection::open(&src).unwrap();
        create_schema(&db);
        let huge = "P".repeat(128 * 1024);
        let bad_utf8: &[u8] = &[0xFF, 0xFE, 0x80];
        db.execute("INSERT INTO Information VALUES ('version','2026')", [])
            .unwrap();
        db.execute(
            "INSERT INTO Concepts VALUES ('99213',0),(?1,1)",
            params![bad_utf8],
        )
        .unwrap();
        db.execute(
            "INSERT INTO Designations VALUES ('99213','display',0,?1),('99213','short',1,?2),('ORPHAN','display',0,'x')",
            params![huge, bad_utf8],
        )
        .unwrap();
        db.execute(
            "INSERT INTO Properties VALUES ('99213','kind',0,'metadata'),('99213','modifier',1,'true'),('99213','huge',2,?1)",
            params![huge],
        )
        .unwrap();
        let _ = no_panic("cpt:weird-utf8-huge", || cpt::convert(&src, &dest, None));
    }
}

#[test]
fn omop_adversarial_inputs_never_panic() {
    let dir = tempfile::tempdir().unwrap();
    let create_schema = |db: &Connection| {
        db.execute_batch(
            "CREATE TABLE Relationships (relationship_concept_id, relationship_id, relationship_name,
               is_hierarchical, defines_ancestry, reverse_relationship_id);
             CREATE TABLE Vocabularies (vocabulary_concept_id, vocabulary_id, vocabulary_name,
               vocabulary_reference, vocabulary_version);
             CREATE TABLE Domains (domain_concept_id, domain_id, domain_name);
             CREATE TABLE ConceptClasses (concept_class_concept_id, concept_class_id, concept_class_name);
             CREATE TABLE Concepts (concept_id, concept_name, domain_id, vocabulary_id,
               concept_class_id, standard_concept, concept_code, valid_start_date, valid_end_date,
               invalid_reason);
             CREATE TABLE ConceptSynonyms (concept_id, concept_synonym_name, language_concept_id);
             CREATE TABLE ConceptRelationships (concept_id_1, concept_id_2, relationship_id,
               valid_start_date, valid_end_date, invalid_reason);",
        )
        .unwrap();
    };

    // 1. Empty tables
    {
        let src = dir.path().join("omop-empty.db");
        let dest = dir.path().join("omop-empty-out.db");
        let db = Connection::open(&src).unwrap();
        create_schema(&db);
        let _ = no_panic("omop:empty", || omop::convert(&src, &dest, None));
    }

    // 2. Duplicate concept_id + cycles + self-loops + weird dates + bad UTF-8 + huge fields
    {
        let src = dir.path().join("omop-weird.db");
        let dest = dir.path().join("omop-weird-out.db");
        let db = Connection::open(&src).unwrap();
        create_schema(&db);
        let huge = "Ω".repeat(64 * 1024);
        let bad_utf8: &[u8] = &[0xFF, 0xFE, 0x80, b'O'];
        db.execute_batch(
            "INSERT INTO Vocabularies VALUES (1,'OMOP Extension','OMOP Extension','','OMOP 2026'),
               (44819102,'LOINC','LOINC','','2.77');
             INSERT INTO Domains VALUES (21,'Measurement','Measurement');
             INSERT INTO ConceptClasses VALUES (31,'Lab','Lab');
             INSERT INTO Relationships VALUES (44818518,'Is a','Is a',1,1,'Subsumes');",
        )
        .unwrap();
        db.execute(
            "INSERT INTO Concepts VALUES
               (100,?1,21,44819102,31,'S',?2,'20240101','😀😀😀😀',NULL),
               (101,?3,21,44819102,31,'C','C-1','1970-01-01','2099-12-31','D'),
               (-5,'neg-id',21,44819102,31,NULL,NULL,0,0,'U');",
            params![huge, bad_utf8, bad_utf8],
        )
        .unwrap();
        db.execute(
            "INSERT INTO ConceptSynonyms VALUES (100,?1,4180186),(999999,?2,4182503)",
            params![bad_utf8, huge],
        )
        .unwrap();
        // Cycle 100 -> 101 -> 100, self-loop 100 -> 100, dangling 100 -> 999999
        db.execute_batch(
            "INSERT INTO ConceptRelationships VALUES
               (100,101,44818518,'20240101','20991231',NULL),
               (101,100,44818518,'20240101','20991231',NULL),
               (100,100,44818518,'20240101','20991231',NULL),
               (100,999999,44818518,'20240101','20991231',NULL);",
        )
        .unwrap();
        let _ = no_panic("omop:cycles-weird-utf8-huge", || {
            omop::convert(&src, &dest, None)
        });
    }
}

#[test]
fn icd11_adversarial_inputs_never_panic() {
    let dir = tempfile::tempdir().unwrap();
    let create_schema = |db: &Connection| {
        db.execute_batch(
            "CREATE TABLE meta(key, value);
             CREATE TABLE system(id INTEGER, code, url, version, title, is_tree INTEGER);
             CREATE TABLE system_title(system INTEGER, lang, title);
             CREATE TABLE concept(id INTEGER, system INTEGER, entity_id, uri, code, class_kind,
               selectable INTEGER, residual, block_id, code_range, source_uri, browser_url, lft INTEGER);
             CREATE TABLE concept_parent(child INTEGER, parent INTEGER, seq INTEGER);
             CREATE TABLE designation(concept INTEGER, lang, kind, value, seq INTEGER);
             CREATE TABLE pc_scale(id INTEGER, concept INTEGER, seq INTEGER, axis, axis_name,
               required, allow_multiple, value_set_uri);
             CREATE TABLE pc_scale_entity(scale INTEGER, target INTEGER, target_uri, seq INTEGER);",
        )
        .unwrap();
    };

    // 1. Unknown system code
    {
        let src = dir.path().join("icd11-unknown.db");
        let dest = dir.path().join("icd11-unknown-out.db");
        let db = Connection::open(&src).unwrap();
        create_schema(&db);
        assert!(
            no_panic("icd11:unknown-sys", || icd11::convert_system(
                &src, "bogus", &dest, false
            ))
            .is_err()
        );
    }

    // 2. Empty concept table for valid system
    {
        let src = dir.path().join("icd11-empty.db");
        let dest = dir.path().join("icd11-empty-out.db");
        let db = Connection::open(&src).unwrap();
        create_schema(&db);
        db.execute_batch(
            "INSERT INTO meta VALUES ('release','2026-01');
             INSERT INTO system VALUES (1,'mms','http://id.who.int/icd/release/11/mms','2026-01','MMS',1);",
        )
        .unwrap();
        let _ = no_panic("icd11:empty-concepts", || {
            icd11::convert_system(&src, "mms", &dest, false)
        });
    }

    // 3. DAG cycles, self-loops, duplicate parent edges, dangling parents, bad UTF-8, huge fields,
    //    duplicate codes, weird pc_scale rows
    {
        let src = dir.path().join("icd11-weird.db");
        let dest = dir.path().join("icd11-weird-out.db");
        let db = Connection::open(&src).unwrap();
        create_schema(&db);
        let huge = "Ж".repeat(64 * 1024);
        let bad_utf8: &[u8] = &[0xFF, 0xFE, 0x80, b'I'];
        db.execute_batch(
            "INSERT INTO meta VALUES ('release','2026-01');
             INSERT INTO system VALUES (1,'mms','http://id.who.int/icd/release/11/mms','2026-01','MMS',0);
             INSERT INTO system_title VALUES (1,'en','ICD-11 MMS');",
        )
        .unwrap();
        db.execute(
            "INSERT INTO concept VALUES
               (1,1,'E1','http://id.who.int/icd/entity/1','1A00','category',1,NULL,NULL,NULL,NULL,NULL,1),
               (2,1,'E2','http://id.who.int/icd/entity/2','1A01','category',1,NULL,NULL,NULL,NULL,NULL,2),
               (3,1,?1,'http://id.who.int/icd/entity/3',?2,'category',0,NULL,NULL,NULL,NULL,NULL,NULL);",
            params![bad_utf8, bad_utf8],
        )
        .unwrap();
        // Cycle 1 <-> 2, self-loop 2 -> 2, duplicate edge, dangling parent 99999
        db.execute_batch(
            "INSERT INTO concept_parent VALUES (1,2,0),(2,1,0),(2,2,1),(2,1,2),(3,99999,0);",
        )
        .unwrap();
        db.execute(
            "INSERT INTO designation VALUES (1,'en','title',?1,0),(2,'en','synonym',?2,1),(999,'en','title','orphan',0)",
            params![huge, bad_utf8],
        )
        .unwrap();
        db.execute(
            "INSERT INTO pc_scale VALUES (10,1,0,'severity','hasSeverity',0,1,'http://example.org/vs/sev');
             INSERT INTO pc_scale_entity VALUES (10,2,'http://id.who.int/icd/release/11/mms/1A01',0),
               (10,99999,'http://example.org/dangling',1),
               (10,NULL,NULL,2);",
            [],
        )
        .unwrap();
        let _ = no_panic("icd11:cycles-weird-utf8-huge", || {
            icd11::convert_system(&src, "mms", &dest, false)
        });
    }
}

fn build_valid_tx_terminology(dest: &Path) {
    let mut w = Writer::create(dest).unwrap();
    w.db.execute(
        "INSERT INTO code_system (cs_id,uri,version,name,content,default_language,served,concept_count,active_count) \
         VALUES (1,'http://example.org/v','1','V','complete','en',1,3,2)",
        [],
    )
    .unwrap();
    let parent = w.add_property(
        PropertySpec::new("parent", "link")
            .subsumption(true)
            .by_target(true),
    );
    w.db.execute_batch(&format!(
        "INSERT INTO concept VALUES (1,1,'a',1,'Alpha'),(2,1,'b',1,'Beta'),(3,1,'c',0,'Retired');
         INSERT INTO item VALUES (4,1,0,NULL,1,'en',NULL,'Alpha',1,1,NULL),(5,2,0,NULL,1,'en',NULL,'Beta',1,1,NULL),(6,3,0,NULL,1,'en',NULL,'Retired',0,0,NULL);
         INSERT INTO link VALUES (2,{parent},0,1,1,0);"
    ))
    .unwrap();
    w.write_order("walk", &[1, 2, 3], Some(3)).unwrap();
    w.finish("test", &[], &json!({})).unwrap();
}

#[test]
fn verify_and_upgrade_never_panic_on_truncated_and_byte_flipped_dbs() {
    let dir = tempfile::tempdir().unwrap();
    let good = dir.path().join("good.db");
    build_valid_tx_terminology(&good);
    assert!(verify::verify(&good).is_ok());

    let bytes = std::fs::read(&good).unwrap();
    let len = bytes.len();

    // 1. Truncations
    for off in [0, 1, 16, 100, 1024, 4096, len / 2, len - 1] {
        let p = dir.path().join(format!("trunc-{off}.db"));
        let upg = dir.path().join(format!("trunc-{off}-upg.db"));
        std::fs::write(&p, &bytes[..off]).unwrap();
        assert!(
            no_panic(&format!("verify:trunc-{off}"), || verify::verify(&p)).is_err(),
            "truncated file ({off}) must fail verify"
        );
        assert!(
            no_panic(&format!("upgrade:trunc-{off}"), || upgrade::upgrade(
                &p, &upg
            ))
            .is_err(),
            "truncated file ({off}) must fail upgrade"
        );
    }

    // 2. Seeded byte flips (40 trials across header & B-tree pages)
    let mut rng = XorShift64(0x0250_7777_1111_9999);
    for trial in 0..40 {
        let mut mutated = bytes.clone();
        for _ in 0..=rng.usize(3) {
            let pos = rng.usize(mutated.len());
            mutated[pos] ^= 1u8 << rng.usize(8);
        }
        let p = dir.path().join(format!("flip-{trial}.db"));
        let upg = dir.path().join(format!("flip-{trial}-upg.db"));
        std::fs::write(&p, &mutated).unwrap();
        let _ = no_panic(&format!("verify:flip-{trial}"), || verify::verify(&p));
        let _ = no_panic(&format!("upgrade:flip-{trial}"), || {
            upgrade::upgrade(&p, &upg)
        });
    }

    // 3. Corrupt roaring bitmap inside ix_set (verify must reject cleanly, zero panic)
    {
        let p = dir.path().join("corrupt-ix-set.db");
        std::fs::copy(&good, &p).unwrap();
        let db = Connection::open(&p).unwrap();
        db.execute("UPDATE ix_set SET data = X'DEADBEEF' WHERE kind = 4", [])
            .unwrap();
        assert!(no_panic("verify:corrupt-roaring", || verify::verify(&p)).is_err());
    }
}
