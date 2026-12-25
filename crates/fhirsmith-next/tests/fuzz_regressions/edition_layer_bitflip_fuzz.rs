//! Deterministic regression tests for Frontier 2 (Task 255):
//! bit-flipped `sqlite-v2` Edition & `LayerStore` overlay fuzzing.
//!
//! Replays every OOM/panic/overflow reproducer discovered by `libFuzzer` + ASAN
//! (`fuzz_edition_open_bitflip` and `fuzz_layer_store`) plus a fast deterministic
//! bit-flip sweep, all completing in < 2s under `cargo test`.

use fhirsmith_next::edition::Edition;
use fhirsmith_next::fuzz_hooks::{edition_bitflip_exercise, layer_store_exercise};
use rusqlite::{Connection, params};
use serde_json::json;
use std::path::Path;
use std::time::{Duration, Instant};

fn build_layer_sqlite(path: &Path) {
    let db = Connection::open(path).expect("create layer sqlite");
    db.execute_batch(
        "PRAGMA page_size=512;
         PRAGMA journal_mode=OFF;
         CREATE TABLE facts(ord INTEGER PRIMARY KEY,code TEXT UNIQUE,body TEXT NOT NULL);
         CREATE TABLE prop(name TEXT,value TEXT,ord INTEGER);
         CREATE TABLE meta(key TEXT PRIMARY KEY,value BLOB NOT NULL);
         CREATE TABLE words(lang TEXT,word TEXT,stem TEXT,ids BLOB NOT NULL,PRIMARY KEY(lang,word)) WITHOUT ROWID;
         CREATE TABLE codes(lc TEXT,ord INTEGER);
         INSERT INTO facts VALUES
           (1,'alpha','{\"code\":\"alpha\",\"display\":\"Alpha\"}'),
           (2,'beta','{\"code\":\"beta\",\"display\":\"Beta\"}');
         INSERT INTO prop VALUES ('status','active',1),('status','inactive',2);
         INSERT INTO codes VALUES ('alpha',1),('beta',2);
         INSERT INTO words VALUES
           ('en','alpha','alpha',X'01000000'),
           ('en','beta','beta',X'02000000');
         INSERT INTO meta VALUES
           ('source',CAST('{\"resourceType\":\"CodeSystem\"}' AS BLOB)),
           ('resource',CAST('{\"resourceType\":\"CodeSystem\"}' AS BLOB)),
           ('languages',CAST('[\"en\"]' AS BLOB));
         CREATE INDEX prop_value ON prop(name,value,ord);
         CREATE TABLE property_names AS SELECT DISTINCT name FROM prop;
         CREATE INDEX word_stem ON words(lang,stem);
         CREATE INDEX code_order ON codes(lc,ord);
         VACUUM;",
    )
    .expect("seed layer sqlite");
}

fn build_compact_edition(path: &Path) {
    let db = Connection::open(path).expect("create compact edition");
    db.execute_batch(
        "PRAGMA page_size=512;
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
         CREATE VIRTUAL TABLE ix_text_item USING fts5(text,tokenize='trigram',content='');",
    )
    .expect("ddl");
    db.execute(
        "INSERT INTO code_system VALUES(1,'http://example.org/t255','1.0','T255',NULL,NULL,NULL,'complete',1,'is-a','en',0,1,2,2,NULL)",
        [],
    )
    .unwrap();
    db.execute_batch(
        "INSERT INTO meta VALUES
           ('format','tx-terminology/1'),
           ('complete','true'),('requires','[\"identifier-text\",\"fhir-reading\"]'),
           ('order','{\"expansion\":[\"id\"]}');
         INSERT INTO item_use VALUES (1,'http://example.org/t255','syn','Synonym','synonym',NULL,NULL);
         INSERT INTO concept VALUES (1,1,'root',1,'Root'),(2,1,'child',1,'Child');
         INSERT INTO item VALUES
           (3,1,0,NULL,1,'en',1,'Root Term',1,1,0),
           (4,2,0,NULL,1,'en',1,'Child Term',1,1,0);
         INSERT INTO property (id,cs_id,code,shape,subsumption,by_target) VALUES (1,1,'parent','link',1,1);
         INSERT INTO link VALUES (2,1,0,1,1,0);
         INSERT INTO filter (id,code,operators,reads) VALUES
           (1,'concept','[\"=\",\"is-a\",\"descendent-of\"]','\"concept\"'),
           (2,'display','[\"regex\"]','\"designations\"');
         VACUUM;",
    )
    .unwrap();
}

#[test]
fn layer_store_rejects_negative_and_sparse_ord_oom_bombs() {
    let dir = tempfile::tempdir().unwrap();
    for (name, sql) in [
        (
            "neg_ord.sqlite",
            "INSERT INTO facts VALUES (-1, 'boom', '{}');",
        ),
        (
            "huge_ord.sqlite",
            "INSERT INTO facts VALUES (500000000, 'boom', '{}');",
        ),
        (
            "codes_at_words_oom.sqlite",
            "INSERT INTO facts VALUES (3, NULL, '{}');
             UPDATE words SET ids=X'FFFFFF7F' WHERE word='alpha';",
        ),
    ] {
        let p = dir.path().join(name);
        build_layer_sqlite(&p);
        Connection::open(&p).unwrap().execute_batch(sql).unwrap();
        let bytes = std::fs::read(&p).unwrap();
        let t0 = Instant::now();
        layer_store_exercise(&bytes);
        assert!(
            t0.elapsed() < Duration::from_secs(2),
            "{name} took too long: {:?}",
            t0.elapsed()
        );
    }
}

#[test]
fn edition_display_regex_ignores_out_of_range_item_concept_id_without_oom() {
    let dir = tempfile::tempdir().unwrap();
    let p = dir.path().join("oob_item_cid.db");
    build_compact_edition(&p);
    // Tamper item.concept_id to u32::MAX (previously triggered a 536 MB `found.resize` OOM).
    Connection::open(&p)
        .unwrap()
        .execute(
            "UPDATE item SET concept_id=?1",
            params![i64::from(u32::MAX)],
        )
        .unwrap();

    let ed = Edition::open(&p).expect("edition opens cleanly");
    let t0 = Instant::now();
    let (total, codes) = ed
        .page(
            &[json!({"property": "display", "op": "regex", "value": ".*"})],
            false,
            None,
            0,
            10,
        )
        .expect("display regex filter must not fail or OOM");
    assert_eq!(total, 0);
    assert!(codes.is_empty());
    assert!(t0.elapsed() < Duration::from_secs(2));

    // Also run the full edition_bitflip_exercise hook over the tampered DB bytes.
    let bytes = std::fs::read(&p).unwrap();
    edition_bitflip_exercise(&bytes);
}

#[test]
fn deterministic_bitflip_sweep_layer_and_edition_zero_panics() {
    let dir = tempfile::tempdir().unwrap();
    let lp = dir.path().join("layer.sqlite");
    build_layer_sqlite(&lp);
    let layer_base = std::fs::read(&lp).unwrap();

    let ep = dir.path().join("edition.db");
    build_compact_edition(&ep);
    let ed_base = std::fs::read(&ep).unwrap();

    // Deterministic xorshift64 bit-flip mutations across SQLite header & data pages.
    let mut rng: u64 = 0x2550_cafe_beef_1234;
    let mut next_u64 = || {
        rng ^= rng << 13;
        rng ^= rng >> 7;
        rng ^= rng << 17;
        rng
    };

    for _ in 0..32 {
        let mut buf = layer_base.clone();
        for _ in 0..4 {
            let idx = (next_u64() as usize) % buf.len();
            buf[idx] ^= 1u8 << ((next_u64() as u8) & 7);
        }
        layer_store_exercise(&buf);
    }

    for _ in 0..16 {
        let mut buf = ed_base.clone();
        for _ in 0..4 {
            let idx = (next_u64() as usize) % buf.len();
            buf[idx] ^= 1u8 << ((next_u64() as u8) & 7);
        }
        edition_bitflip_exercise(&buf);
    }
}
