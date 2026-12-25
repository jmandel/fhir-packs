//! Task 250 Part 2a: Adversarial / corrupt `sqlite-v2` (`tx-terminology/1`) `.db` fuzzing.
//!
//! Verifies that `Edition::open`, `Catalog::load`, `engine::execute_release`, and
//! `edition::bitmap` NEVER panic, NEVER OOM, and NEVER infinite-loop on:
//! - empty, non-SQLite, truncated, and byte-flipped `.db` files (deterministic seeded PRNG),
//! - wrong `user_version`, wrong/missing tables, removed columns, bad column types,
//! - malformed JSON or invalid values in `meta`, `property`, `filter`, `code_system`, `item_use`,
//! - oversized/sparse `concept_count` OOM bombs,
//! - dangling/out-of-bounds/cyclic ordinals in `link`, `ix_set`, `ix_order`, `ix_word`,
//! - corrupt and adversarial roaring bitmaps in `ix_set`, `ix_word`, and direct `bitmap::*` calls.

use fhirsmith_next::edition::{Edition, bitmap};
use fhirsmith_next::release::Release;
use fhirsmith_next::{Catalog, engine};
use rusqlite::{Connection, params};
use serde_json::json;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::time::{Duration, Instant};

const TEST_URI: &str = "http://example.org/cs/fuzz";
const TEST_VERSION: &str = "1.0.0";

const DDL: &str = "PRAGMA user_version=1;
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

/// Encode a sorted list of `u32` IDs as a valid portable CRoaring bitmap (no-run format).
fn roaring_array(ids: &[u32]) -> Vec<u8> {
    let mut by_key: std::collections::BTreeMap<u16, Vec<u16>> = std::collections::BTreeMap::new();
    for &id in ids {
        by_key.entry((id >> 16) as u16).or_default().push(id as u16);
    }
    let n = by_key.len();
    let mut out = Vec::new();
    out.extend_from_slice(&12346u32.to_le_bytes());
    out.extend_from_slice(&(n as u32).to_le_bytes());
    for (&k, vals) in &by_key {
        out.extend_from_slice(&k.to_le_bytes());
        out.extend_from_slice(&((vals.len() - 1) as u16).to_le_bytes());
    }
    let mut off = 8 + 8 * n;
    for vals in by_key.values() {
        out.extend_from_slice(&(off as u32).to_le_bytes());
        off += 2 * vals.len();
    }
    for vals in by_key.values() {
        for &v in vals {
            out.extend_from_slice(&v.to_le_bytes());
        }
    }
    out
}

/// Encode a single container run `[lo..=hi]` at high key `key` as portable CRoaring (run format).
fn roaring_single_run(key: u16, lo: u16, hi: u16) -> Vec<u8> {
    let card_minus_1 = hi - lo;
    let mut out = Vec::new();
    // cookie = 12347 | ((n - 1) << 16) with n = 1
    out.extend_from_slice(&12347u32.to_le_bytes());
    out.push(1u8); // run bitset: container 0 is run-encoded
    out.extend_from_slice(&key.to_le_bytes());
    out.extend_from_slice(&card_minus_1.to_le_bytes());
    // n < 4 -> no offset table
    out.extend_from_slice(&1u16.to_le_bytes()); // 1 run
    out.extend_from_slice(&lo.to_le_bytes());
    out.extend_from_slice(&card_minus_1.to_le_bytes());
    out
}

/// Encode a valid portable CRoaring bitmap containing ALL 2^32 integers (a ~786 KB run bomb).
fn roaring_full_u32_bomb() -> Vec<u8> {
    let n = 65536usize;
    let mut out = Vec::with_capacity(4 + 8192 + 4 * n + 4 * n + 6 * n);
    let cookie = 12347u32 | (((n - 1) as u32) << 16);
    out.extend_from_slice(&cookie.to_le_bytes());
    out.extend(std::iter::repeat_n(0xFFu8, n / 8));
    for k in 0..n {
        out.extend_from_slice(&(k as u16).to_le_bytes());
        out.extend_from_slice(&65535u16.to_le_bytes());
    }
    let header = 4 + n / 8;
    let mut off = header + 8 * n;
    for _ in 0..n {
        out.extend_from_slice(&(off as u32).to_le_bytes());
        off += 6;
    }
    for _ in 0..n {
        out.extend_from_slice(&1u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&65535u16.to_le_bytes());
    }
    out
}

/// Build a complete, valid `tx-terminology/1` fixture database with hierarchy,
/// literals, items, filters, roaring `ix_set`, `ix_order`, and `ix_word`.
fn build_valid_fixture(path: &Path) {
    let db = Connection::open(path).expect("create fixture db");
    db.execute_batch(DDL).expect("ddl");
    db.execute(
        "INSERT INTO code_system VALUES(1,?1,?2,'FuzzCS','Fuzz Title',NULL,NULL,'complete',1,'is-a','en',0,1,5,4,?3)",
        params![
            TEST_URI,
            TEST_VERSION,
            json!({
                "resourceType": "CodeSystem",
                "id": "x-fuzz",
                "url": TEST_URI,
                "version": TEST_VERSION,
                "name": "FuzzCS",
                "status": "active",
                "content": "complete"
            })
            .to_string()
        ],
    )
    .unwrap();
    for (k, v) in [
        ("format", "tx-terminology/1"),
        ("complete", "true"),
        ("requires", r#"["identifier-text","fhir-reading"]"#),
        ("languages", r#"["en","fr"]"#),
        ("ix.ix_word.format", "text-match/1"),
        ("ix.ix_word.stemmers", r#"{"en":"english"}"#),
        (
            "search",
            r#"{"names":{"display":"en","items":{"active":true,"designations":true}}}"#,
        ),
        ("ix.ix_order.walk.reached", "5"),
    ] {
        db.execute("INSERT INTO meta VALUES(?1,?2)", [k, v])
            .unwrap();
    }
    db.execute_batch(
        "INSERT INTO concept VALUES
            (1,1,'root',1,'Root Concept'),
            (2,1,'alpha',1,'Alpha Fruit'),
            (3,1,'beta',1,'Beta Vegetable'),
            (4,1,'gamma',1,'Gamma Apple'),
            (5,1,'retired',0,'Retired Term');
         INSERT INTO item VALUES
            (6,1,0,NULL,1,'en',NULL,'Root Concept',1,1,NULL),
            (7,2,0,NULL,1,'en',NULL,'Alpha Fruit',1,1,NULL),
            (8,2,0,NULL,1,'fr',NULL,'Fruit Alpha',1,0,NULL),
            (9,3,0,NULL,1,'en',NULL,'Beta Vegetable',1,1,NULL),
            (10,4,0,NULL,1,'en',NULL,'Gamma Apple',1,1,NULL),
            (11,5,0,NULL,1,'en',NULL,'Retired Term',0,0,NULL);
         INSERT INTO property (id,cs_id,code,shape,subsumption,by_target,lookup,expansion) VALUES
            (1,1,'parent','link',1,1,'default','asked'),
            (2,1,'category','literal',0,0,'default','asked');
         INSERT INTO filter (id,code,operators,reads) VALUES
            (1,'concept','[\"=\",\"is-a\",\"descendent-of\",\"child-of\",\"generalizes\",\"in\",\"is-not-a\"]','\"concept\"'),
            (2,'code','[\"=\",\"is-a\",\"descendent-of\",\"in\"]','\"concept\"'),
            (3,'inactive','[\"=\"]','\"inactive\"'),
            (4,'category','[\"=\",\"in\",\"exists\"]','\"category\"');
         INSERT INTO link VALUES
            (2,1,0,1,1,0),
            (3,1,0,1,1,0),
            (4,1,0,2,1,0);
         INSERT INTO literal VALUES
            (2,2,0,'fruit',1,0),
            (3,2,0,'veg',1,0),
            (4,2,0,'fruit',1,0);",
    )
    .unwrap();

    // ix_set rows: all, active, descendants (kind=4), property values (kind=5), has-prop (kind=6)
    let sets: Vec<(i64, i64, i64, rusqlite::types::Value, Vec<u32>)> = vec![
        (1, 0, 0, 0.into(), vec![1, 2, 3, 4, 5]),
        (2, 0, 0, 0.into(), vec![1, 2, 3, 4]),
        (4, 0, 1, 1.into(), vec![2, 3, 4]),
        (4, 0, 1, 2.into(), vec![4]),
        (5, 1, 1, 1.into(), vec![2, 3]),
        (5, 1, 1, 2.into(), vec![4]),
        (5, 2, 2, "fruit".to_owned().into(), vec![2, 4]),
        (5, 2, 2, "veg".to_owned().into(), vec![3]),
        (6, 2, 0, 0.into(), vec![2, 3, 4]),
    ];
    for (kind, pid, vk, val, ids) in sets {
        let blob = roaring_array(&ids);
        db.execute(
            "INSERT INTO ix_set VALUES(?1,?2,?3,?4,?5,?6)",
            params![kind, pid, vk, val, ids.len() as i64, blob],
        )
        .unwrap();
    }

    // ix_order: walk and rank
    let walk_bytes: Vec<u8> = [1u32, 2, 4, 3, 5]
        .iter()
        .flat_map(|id| id.to_le_bytes())
        .collect();
    let rank_bytes: Vec<u8> = [0u32, 0, 1, 3, 2, 4]
        .iter()
        .flat_map(|id| id.to_le_bytes())
        .collect();
    db.execute(
        "INSERT INTO ix_order VALUES('walk',0,?1),('rank',0,?2)",
        params![walk_bytes, rank_bytes],
    )
    .unwrap();

    // ix_word
    for (word, stem, ids) in [
        ("alpha", "alpha", vec![2u32]),
        ("fruit", "fruit", vec![2u32]),
        ("apple", "appl", vec![4u32]),
        ("root", "root", vec![1u32]),
    ] {
        db.execute(
            "INSERT INTO ix_word VALUES('en',?1,?2,?3)",
            params![word, stem, roaring_array(&ids)],
        )
        .unwrap();
    }
}

/// Exercise an opened `Edition` and `Catalog` with a broad set of read/query operations,
/// asserting ZERO panics and bounded execution time (errors are completely fine on corrupt DBs!).
fn exercise_db_no_panic(path: &Path, label: &str) {
    let outcome = catch_unwind(AssertUnwindSafe(|| {
        let ed_res = Edition::open(path);
        if let Ok(ed) = ed_res {
            let cancel = Arc::new(AtomicBool::new(false));
            ed.set_control(Instant::now() + Duration::from_secs(2), cancel);
            let _ = ed.probe_codes(&["root".into(), "alpha".into(), "missing".into()]);
            let _ = ed.stored_displays(&["root".into(), "alpha".into(), "retired".into()]);
            let _ = ed.subsumption("root", "gamma");
            let _ = ed.subsumption("alpha", "beta");
            let _ = ed.usual_whole_page(false, 0, 10);
            let _ = ed.usual_whole_page(true, 0, 10);
            let _ = ed.page(
                &[json!({"property": "concept", "op": "is-a", "value": "root"})],
                false,
                None,
                0,
                20,
            );
            let _ = ed.page(
                &[json!({"property": "category", "op": "=", "value": "fruit"})],
                false,
                None,
                0,
                20,
            );
            let _ = ed.page(&[], false, Some("fruit"), 0, 20);
            let _ = ed.matches(
                "gamma",
                &[json!({"property": "concept", "op": "is-a", "value": "root"})],
            );
            let _ = ed.matches(
                "alpha",
                &[json!({"property": "category", "op": "=", "value": "fruit"})],
            );
            let _ = ed.stored_value_set("http://example.org/vs/missing", None);
        }

        if let Ok(cat) = Catalog::load(vec![path.to_path_buf()], vec![]) {
            let cat = Arc::new(cat);
            let empty_params = json!({"resourceType": "Parameters"});
            let view = cat.view(vec![], &empty_params);
            let _ = engine::execute_release(
                Release::R4,
                &view,
                "CodeSystem",
                "lookup",
                &json!({
                    "resourceType": "Parameters",
                    "parameter": [
                        {"name": "system", "valueUri": TEST_URI},
                        {"name": "code", "valueCode": "alpha"}
                    ]
                }),
            );
            let _ = engine::execute_release(
                Release::R4,
                &view,
                "CodeSystem",
                "validate-code",
                &json!({
                    "resourceType": "Parameters",
                    "parameter": [
                        {"name": "url", "valueUri": TEST_URI},
                        {"name": "code", "valueCode": "gamma"}
                    ]
                }),
            );
            let _ = engine::execute_release(
                Release::R4,
                &view,
                "ValueSet",
                "expand",
                &json!({
                    "resourceType": "Parameters",
                    "parameter": [
                        {"name": "valueSet", "resource": {
                            "resourceType": "ValueSet",
                            "url": "http://example.org/vs/fuzz-all",
                            "status": "active",
                            "compose": {
                                "include": [{
                                    "system": TEST_URI,
                                    "filter": [{"property": "concept", "op": "is-a", "value": "root"}]
                                }],
                                "exclude": [{
                                    "system": TEST_URI,
                                    "filter": [{"property": "category", "op": "=", "value": "veg"}]
                                }]
                            }
                        }},
                        {"name": "filter", "valueString": "fruit"}
                    ]
                }),
            );
            let _ = engine::execute_release(
                Release::R4,
                &view,
                "CodeSystem",
                "subsumes",
                &json!({
                    "resourceType": "Parameters",
                    "parameter": [
                        {"name": "system", "valueUri": TEST_URI},
                        {"name": "codeA", "valueCode": "root"},
                        {"name": "codeB", "valueCode": "gamma"}
                    ]
                }),
            );
        }
    }));
    assert!(outcome.is_ok(), "PANIC on corrupt edition ({label})!");
}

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

#[test]
fn valid_fixture_opens_and_queries_cleanly() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("valid.db");
    build_valid_fixture(&path);
    let ed = Edition::open(&path).expect("valid fixture opens");
    assert_eq!(ed.subsumption("root", "gamma").unwrap(), "subsumes");
    let (total, codes) = ed
        .page(
            &[json!({"property": "category", "op": "=", "value": "fruit"})],
            false,
            None,
            0,
            10,
        )
        .unwrap();
    assert_eq!(total, 2);
    assert_eq!(codes, vec!["alpha", "gamma"]);
}

#[test]
fn empty_garbage_and_truncated_db_files_return_clean_errors() {
    let dir = tempfile::tempdir().unwrap();
    let good = dir.path().join("good.db");
    build_valid_fixture(&good);
    let good_bytes = std::fs::read(&good).unwrap();
    assert!(good_bytes.len() >= 8192);

    // 1. Non-existent, empty, garbage, fake SQLite magic
    let missing = dir.path().join("does-not-exist.db");
    assert!(Edition::open(&missing).is_err());

    let cases: Vec<(&str, Vec<u8>)> = vec![
        ("empty", vec![]),
        ("1byte", vec![0x42]),
        ("ascii-garbage", b"not a sqlite database at all!!!".to_vec()),
        ("zero-page", vec![0u8; 4096]),
        ("ff-page", vec![0xFFu8; 4096]),
        ("magic-only", b"SQLite format 3\0".to_vec()),
        ("magic-plus-zeros", {
            let mut b = b"SQLite format 3\0".to_vec();
            b.resize(4096, 0);
            b
        }),
        ("magic-plus-ff", {
            let mut b = b"SQLite format 3\0".to_vec();
            b.resize(4096, 0xFF);
            b
        }),
        ("appended-garbage", {
            let mut b = good_bytes.clone();
            b.extend_from_slice(&[0xDE, 0xAD, 0xBE, 0xEF].repeat(64));
            b
        }),
    ];
    for (name, bytes) in cases {
        let p = dir.path().join(format!("{name}.db"));
        std::fs::write(&p, &bytes).unwrap();
        if name != "appended-garbage" {
            assert!(
                Edition::open(&p).is_err(),
                "{name} must be rejected by Edition::open"
            );
            assert!(
                Catalog::load(vec![p.clone()], vec![]).is_err(),
                "{name} must be rejected by Catalog::load"
            );
        }
        exercise_db_no_panic(&p, name);
    }

    // 2. Truncated valid fixture at many offsets
    let len = good_bytes.len();
    let offsets = [
        0,
        1,
        15,
        16,
        50,
        99,
        100,
        256,
        512,
        1024,
        4095,
        4096,
        4097,
        8191,
        8192,
        len / 4,
        len / 2,
        (len * 3) / 4,
        len.saturating_sub(100),
        len.saturating_sub(1),
    ];
    for off in offsets {
        if off >= len {
            continue;
        }
        let p = dir.path().join(format!("trunc-{off}.db"));
        std::fs::write(&p, &good_bytes[..off]).unwrap();
        exercise_db_no_panic(&p, &format!("trunc-{off}"));
    }
}

#[test]
fn seeded_byte_flips_in_header_and_btree_pages_never_panic() {
    let dir = tempfile::tempdir().unwrap();
    let good = dir.path().join("good.db");
    build_valid_fixture(&good);
    let good_bytes = std::fs::read(&good).unwrap();
    let mut rng = XorShift64(0x0250_BEEF_CAFE_1234);

    // 40 header mutations + 60 B-tree page mutations
    for trial in 0..100 {
        let mut mutated = good_bytes.clone();
        let flips = 1 + rng.usize(4);
        for _ in 0..flips {
            let pos = if trial < 40 {
                rng.usize(100.min(mutated.len()))
            } else {
                100 + rng.usize(mutated.len() - 100)
            };
            let mask = 1u8 << rng.usize(8);
            mutated[pos] ^= mask;
        }
        let p = dir.path().join(format!("flip-{trial}.db"));
        std::fs::write(&p, &mutated).unwrap();
        exercise_db_no_panic(&p, &format!("byte-flip-{trial}"));
    }
}

#[test]
fn wrong_schema_missing_tables_and_bad_metadata_return_clean_errors() {
    let dir = tempfile::tempdir().unwrap();
    let good = dir.path().join("good.db");
    build_valid_fixture(&good);

    let clone_and_sql = |name: &str, sql: &str| -> PathBuf {
        let p = dir.path().join(format!("{name}.db"));
        std::fs::copy(&good, &p).unwrap();
        let db = Connection::open(&p).unwrap();
        db.execute_batch(sql).unwrap();
        p
    };

    // Empty SQLite DB (valid SQLite, zero tables)
    let empty_sqlite = dir.path().join("empty_sqlite.db");
    {
        let db = Connection::open(&empty_sqlite).unwrap();
        db.execute_batch("CREATE TABLE dummy(x INTEGER);").unwrap();
    }
    assert!(Edition::open(&empty_sqlite).is_err());

    // Legacy user_version=5 schema
    let legacy = dir.path().join("legacy.db");
    {
        let db = Connection::open(&legacy).unwrap();
        db.execute_batch("PRAGMA user_version=5; CREATE TABLE cs_config(k,v);")
            .unwrap();
    }
    let e = Edition::open(&legacy).err().expect("legacy rejected");
    assert!(e.contains("earlier sqlite-v2"), "{e}");

    // Bad user_version / format
    for (name, sql) in [
        ("uv0", "PRAGMA user_version=0;"),
        ("uv2", "PRAGMA user_version=2;"),
        ("uv_neg", "PRAGMA user_version=-1;"),
        (
            "fmt_v2",
            "UPDATE meta SET value='tx-terminology/2' WHERE key='format';",
        ),
        ("fmt_empty", "UPDATE meta SET value='' WHERE key='format';"),
        ("fmt_missing", "DELETE FROM meta WHERE key='format';"),
    ] {
        let p = clone_and_sql(name, sql);
        assert!(Edition::open(&p).is_err(), "{name} must error");
    }

    // Missing core tables (must fail at open OR cleanly on queries with zero panics)
    for table in [
        "meta",
        "code_system",
        "concept",
        "item",
        "item_use",
        "property",
        "property_member",
        "filter",
        "identifier",
        "value_label",
        "mapping",
        "ix_order",
    ] {
        let p = clone_and_sql(&format!("drop_{table}"), &format!("DROP TABLE {table};"));
        assert!(
            Edition::open(&p).is_err(),
            "missing table {table} must be rejected at open"
        );
    }
    // Tables probed lazily during queries: must never panic
    for table in ["link", "literal", "record", "resource", "ix_set", "ix_word"] {
        let p = clone_and_sql(&format!("drop_{table}"), &format!("DROP TABLE {table};"));
        exercise_db_no_panic(&p, &format!("drop_{table}"));
    }

    // Removed legacy column on property
    let removed_col = clone_and_sql(
        "removed_col",
        "ALTER TABLE property ADD COLUMN filterable INTEGER;",
    );
    assert!(Edition::open(&removed_col).is_err());

    // Bad code_system served count & bad types
    for (name, sql) in [
        ("no_served", "UPDATE code_system SET served=0;"),
        (
            "two_served",
            "INSERT INTO code_system VALUES(2,'http://x','1','X',NULL,NULL,NULL,'complete',1,NULL,'en',0,1,0,0,NULL);",
        ),
        (
            "bad_resource_json",
            "UPDATE code_system SET resource='{bad json';",
        ),
        (
            "bad_concept_count_type",
            "UPDATE code_system SET concept_count='abc';",
        ),
        ("negative_active", "UPDATE code_system SET active_count=-1;"),
        ("active_gt_total", "UPDATE code_system SET active_count=10;"),
        ("total_mismatch", "UPDATE code_system SET concept_count=99;"),
    ] {
        let p = clone_and_sql(name, sql);
        assert!(Edition::open(&p).is_err(), "{name} must error at open");
    }

    // Malformed meta JSON / invalid values
    for (name, key, val) in [
        ("req_bad_json", "requires", "[not json"),
        ("req_obj", "requires", "{}"),
        ("req_empty", "requires", "[]"),
        ("req_no_reading", "requires", r#"["identifier-text"]"#),
        ("req_no_ident", "requires", r#"["fhir-reading"]"#),
        (
            "req_dup",
            "requires",
            r#"["fhir-reading","fhir-reading","identifier-text"]"#,
        ),
        (
            "req_unknown",
            "requires",
            r#"["identifier-text","fhir-reading","warp-drive"]"#,
        ),
        ("compat_bad_json", "compatibility", "{broken"),
        (
            "compat_unknown_field",
            "compatibility",
            r#"{"nonexistentFlag":true}"#,
        ),
        ("order_bad_json", "order", "123"),
        ("order_unsupported", "order", r#"{"expansion":["code"]}"#),
        ("search_bad_json", "search", "{bad"),
        ("search_unknown_field", "search", r#"{"bogus":1}"#),
        ("status_bad_json", "conceptStatus", "not-json"),
        (
            "status_missing_prop",
            "conceptStatus",
            r#"[{"property":"no_such_prop","values":{"X":["deprecated"]}}]"#,
        ),
        (
            "limits_bad",
            "expansionLimits",
            r#"{"wholeSystem":"explode"}"#,
        ),
        ("grammar_bad", "grammar", r#""klingon""#),
        (
            "display_ctx_bad",
            "displayContexts",
            r#"{"relations":"not-array"}"#,
        ),
        ("titles_bad", "titles", r#"["not-object"]"#),
        ("langs_bad", "languages", r#"[""]"#),
        (
            "integrity_bad",
            "integrity",
            r#"{"items":1,"schema":"short","catalog":"short"}"#,
        ),
        ("stemmers_bad", "ix.ix_word.stemmers", r#"[1,2,3]"#),
        (
            "walk_reached_bad",
            "ix.ix_order.walk.reached",
            "not-a-number",
        ),
        ("ix_key_stats_bad", "ix.ix_key.foo.stats", "[]"),
        ("edition_empty", "edition", ""),
        ("removed_meta_key", "linkOrder", r#"["code"]"#),
    ] {
        let p = dir.path().join(format!("meta_{name}.db"));
        std::fs::copy(&good, &p).unwrap();
        let db = Connection::open(&p).unwrap();
        db.execute("INSERT OR REPLACE INTO meta VALUES(?1,?2)", [key, val])
            .unwrap();
        assert!(
            Edition::open(&p).is_err(),
            "meta {name} ({key}={val}) must be rejected at open"
        );
    }

    // Bad property / filter / item_use rows
    for (name, sql) in [
        (
            "bad_prop_shape",
            "UPDATE property SET shape='teleport' WHERE id=1;",
        ),
        (
            "bad_prop_lookup",
            "UPDATE property SET lookup='maybe' WHERE id=1;",
        ),
        (
            "bad_prop_expansion",
            "UPDATE property SET expansion='sometimes' WHERE id=1;",
        ),
        (
            "bad_prop_role",
            "UPDATE property SET role='unknown' WHERE id=1;",
        ),
        (
            "bad_prop_internal",
            "UPDATE property SET internal=42 WHERE id=1;",
        ),
        (
            "bad_prop_fields",
            "UPDATE property SET fields='{bad' WHERE id=1;",
        ),
        (
            "bad_prop_presentation",
            "UPDATE property SET presentation='{\"unknown\":1}' WHERE id=1;",
        ),
        (
            "bad_filter_both",
            "UPDATE filter SET code_pattern='^x$' WHERE id=1;",
        ),
        (
            "bad_filter_neither",
            "UPDATE filter SET code=NULL, code_pattern=NULL WHERE id=1;",
        ),
        (
            "bad_filter_regex",
            "UPDATE filter SET code=NULL, code_pattern='[unclosed' WHERE id=1;",
        ),
        (
            "bad_filter_ops",
            "UPDATE filter SET operators='[\"bogus-op\"]' WHERE id=1;",
        ),
        (
            "bad_filter_reads",
            "UPDATE filter SET reads='\"no-such-prop\"' WHERE id=1;",
        ),
        (
            "bad_filter_case",
            "UPDATE filter SET value_case='weird' WHERE id=1;",
        ),
        (
            "bad_item_use_role",
            "INSERT INTO item_use VALUES(1,NULL,'u','U','bogus',NULL,NULL);",
        ),
    ] {
        let p = clone_and_sql(name, sql);
        assert!(
            Edition::open(&p).is_err(),
            "{name} must be rejected at open"
        );
    }
}

#[test]
fn oversized_sparse_concept_count_oom_bombs_are_rejected_at_open() {
    let dir = tempfile::tempdir().unwrap();
    let good = dir.path().join("good.db");
    build_valid_fixture(&good);

    for (name, fake_max) in [
        ("billion", 1_000_000_000i64),
        ("over_u32_max", (u32::MAX as i64) + 100),
        ("i64_max", i64::MAX),
    ] {
        let p = dir.path().join(format!("oom_{name}.db"));
        std::fs::copy(&good, &p).unwrap();
        let db = Connection::open(&p).unwrap();
        // Keep id=1 active, id=2 inactive, and insert a single sparse row at fake_max
        // so min(id)=1, max(id)=fake_max, active(1)=1, active(2)=0!
        db.execute_batch(&format!(
            "DELETE FROM concept;
             DELETE FROM item;
             INSERT INTO concept VALUES (1,1,'a',1,'A'),(2,1,'b',0,'B'),({fake_max},1,'z',0,'Z');
             UPDATE code_system SET concept_count={fake_max}, active_count=1 WHERE cs_id=1;"
        ))
        .unwrap();
        let err = Edition::open(&p)
            .err()
            .unwrap_or_else(|| panic!("oversized sparse DB ({name}) MUST be rejected at open"));
        assert!(!err.is_empty());
    }
}

#[test]
fn dangling_ordinals_cycles_and_corrupt_roaring_blobs_never_panic_or_oom() {
    let dir = tempfile::tempdir().unwrap();
    let good = dir.path().join("good.db");
    build_valid_fixture(&good);

    let clone_db = |name: &str| -> PathBuf {
        let p = dir.path().join(format!("{name}.db"));
        std::fs::copy(&good, &p).unwrap();
        p
    };

    // 1. Cyclic links & dangling/out-of-bounds link/literal/record ordinals
    {
        let p = clone_db("dangling_and_cycles");
        let db = Connection::open(&p).unwrap();
        db.execute_batch(
            "INSERT OR REPLACE INTO link VALUES
                (1,1,0,2,1,0),
                (2,1,0,1,1,0),
                (999999,1,0,888888,1,0),
                (4,999999,0,4294967295,1,0);
             INSERT OR REPLACE INTO literal VALUES
                (999999,2,0,'ghost',1,0);",
        )
        .unwrap();
        exercise_db_no_panic(&p, "dangling_and_cycles");
    }

    // 2. Out-of-bounds single ordinal (u32::MAX) in ix_set & ix_word
    {
        let p = clone_db("oob_roaring_max_u32");
        let db = Connection::open(&p).unwrap();
        let oob_blob = roaring_array(&[1, 2, u32::MAX]);
        db.execute(
            "UPDATE ix_set SET data=?1, card=3 WHERE kind=4 OR kind=5",
            params![oob_blob],
        )
        .unwrap();
        db.execute("UPDATE ix_word SET ids=?1", params![oob_blob])
            .unwrap();
        exercise_db_no_panic(&p, "oob_roaring_max_u32");
    }

    // 3. 4-billion-element roaring run-bomb in ix_set & ix_word (must reject cleanly, ZERO OOM!)
    {
        let p = clone_db("roaring_4b_bomb");
        let db = Connection::open(&p).unwrap();
        let bomb = roaring_full_u32_bomb();
        db.execute("UPDATE ix_set SET data=?1 WHERE kind=5", params![bomb])
            .unwrap();
        db.execute(
            "UPDATE ix_word SET ids=?1 WHERE word='fruit'",
            params![bomb],
        )
        .unwrap();
        let ed = Edition::open(&p).unwrap();
        let res = ed.page(
            &[json!({"property": "category", "op": "=", "value": "fruit"})],
            false,
            None,
            0,
            10,
        );
        assert!(
            res.is_err(),
            "4B roaring bomb in ix_set must return Err, not OOM"
        );
        exercise_db_no_panic(&p, "roaring_4b_bomb");
    }

    // 4. Corrupt roaring blobs in ix_set & ix_word (wrong cookie, truncated, unsorted, SQL TEXT)
    let corrupt_blobs: Vec<(&str, Vec<u8>)> = vec![
        ("empty_blob", vec![]),
        ("short_blob", vec![1, 2, 3]),
        ("bad_cookie", vec![0xDE, 0xAD, 0xBE, 0xEF, 0, 0, 0, 0]),
        ("too_many_containers", {
            let mut b = 12346u32.to_le_bytes().to_vec();
            b.extend_from_slice(&65537u32.to_le_bytes());
            b
        }),
        ("bad_run_overflow", {
            // start=65530, len_minus_1=20 -> end=65550 > 65535
            let mut b = 12347u32.to_le_bytes().to_vec();
            b.push(1);
            b.extend_from_slice(&0u16.to_le_bytes());
            b.extend_from_slice(&20u16.to_le_bytes());
            b.extend_from_slice(&1u16.to_le_bytes());
            b.extend_from_slice(&65530u16.to_le_bytes());
            b.extend_from_slice(&20u16.to_le_bytes());
            b
        }),
        ("card_mismatch", {
            let mut b = roaring_array(&[1, 2, 3]);
            b[10] = 99; // lie about cardinality
            b
        }),
        ("trailing_bytes", {
            let mut b = roaring_array(&[1, 2]);
            b.extend_from_slice(&[0, 0, 0, 0]);
            b
        }),
        ("unsorted_array", {
            let mut b = roaring_array(&[1, 2]);
            // swap the two u16 values at the end
            let n = b.len();
            b.swap(n - 4, n - 2);
            b.swap(n - 3, n - 1);
            b
        }),
    ];
    for (name, blob) in corrupt_blobs {
        let p = clone_db(&format!("corrupt_roaring_{name}"));
        let db = Connection::open(&p).unwrap();
        db.execute("UPDATE ix_set SET data=?1", params![blob])
            .unwrap();
        db.execute("UPDATE ix_word SET ids=?1", params![blob])
            .unwrap();
        exercise_db_no_panic(&p, &format!("corrupt_roaring_{name}"));
    }

    // 5. SQL type corruption in ix_set.data / ix_order.block / ix_order.data
    {
        let p = clone_db("corrupt_ix_order_and_types");
        let db = Connection::open(&p).unwrap();
        db.execute_batch(
            "UPDATE ix_set SET data='not-a-blob' WHERE kind=5;
             DELETE FROM ix_order;
             INSERT INTO ix_order VALUES('walk', 9223372036854775807, X'010203');
             INSERT INTO ix_order VALUES('rank', -5, X'FFFFFFFFFFFFFFFF');",
        )
        .unwrap();
        exercise_db_no_panic(&p, "corrupt_ix_order_and_types");
    }
}

#[test]
fn direct_roaring_bitmap_fuzzer_never_panics() {
    let seeds = [
        roaring_array(&[1, 2, 3, 4, 65536, 65537]),
        roaring_single_run(0, 10, 5000),
        roaring_single_run(65535, 65500, 65535),
        // Bitset container (>4096 elements)
        {
            let mut b = 12346u32.to_le_bytes().to_vec();
            b.extend_from_slice(&1u32.to_le_bytes());
            b.extend_from_slice(&0u16.to_le_bytes());
            b.extend_from_slice(&4096u16.to_le_bytes()); // card = 4097
            b.extend_from_slice(&16u32.to_le_bytes());
            let mut bits = vec![0u8; 8192];
            bits[..512].fill(0xFF);
            bits[512] = 1;
            b.extend_from_slice(&bits);
            b
        },
    ];
    let mut rng = XorShift64(0xDEAD_BEEF_0250_0001);

    // 1. Mutate valid roaring blobs
    for trial in 0..300 {
        let mut blob = seeds[trial % seeds.len()].clone();
        match rng.usize(4) {
            0 => {
                // Flip 1..=5 random bytes
                for _ in 0..=rng.usize(5) {
                    if !blob.is_empty() {
                        let idx = rng.usize(blob.len());
                        blob[idx] ^= (rng.next() & 0xFF) as u8;
                    }
                }
            }
            1 => {
                // Truncate
                let cut = rng.usize(blob.len() + 1);
                blob.truncate(cut);
            }
            2 => {
                // Append garbage
                for _ in 0..=rng.usize(16) {
                    blob.push((rng.next() & 0xFF) as u8);
                }
            }
            _ => {
                // Overwrite header bytes with edge values (0, 0xFF, cookie bytes)
                for b in blob.iter_mut().take(16) {
                    if rng.usize(2) == 0 {
                        *b = if rng.usize(2) == 0 { 0xFF } else { 0x00 };
                    }
                }
            }
        }
        let res = catch_unwind(AssertUnwindSafe(|| {
            let mut count = 0usize;
            let _ = bitmap::ranges(&blob, |lo, hi| {
                count = count.saturating_add((hi - lo) as usize + 1);
            });
            // Only visit if small so test stays fast
            if count <= 100_000 {
                let _ = bitmap::visit(&blob, |_| {});
            }
        }));
        assert!(res.is_ok(), "bitmap panic on mutated seed trial {trial}");
    }

    // 2. Pure random blobs
    for trial in 0..200 {
        let len = rng.usize(256);
        let mut blob = vec![0u8; len];
        for b in &mut blob {
            *b = (rng.next() & 0xFF) as u8;
        }
        let res = catch_unwind(AssertUnwindSafe(|| {
            let _ = bitmap::ranges(&blob, |_, _| {});
        }));
        assert!(res.is_ok(), "bitmap panic on random blob trial {trial}");
    }
}
