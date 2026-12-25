//! Deterministic regression tests for Frontier 2 (Task 255):
//! `tx-import` SNOMED `.cache` binary parser, `roaring.rs`, `verify.rs`, `writer.rs`,
//! and `reading.rs` fuzzing regressions.

use rusqlite::Connection;
use serde_json::{Value, json};
use std::path::Path;
use std::time::{Duration, Instant};
use tx_import::fuzz_hooks::{
    import_roaring_roundtrip, import_snomed_cache, import_verify_and_reading,
};
use tx_import::importers::snomed::{self, SnomedOptions};
use tx_import::roaring::RoaringBitmap;
use tx_import::verify::verify;
use tx_import::writer::{self, PropertySpec, Writer};

fn push_str(out: &mut Vec<u8>, s: &str) {
    let b = s.as_bytes();
    out.push(6);
    out.push(b.len() as u8);
    out.extend_from_slice(b);
}

fn push_int(out: &mut Vec<u8>, v: i32) {
    out.push(4);
    out.extend_from_slice(&v.to_le_bytes());
}

fn push_bytes(out: &mut Vec<u8>, b: &[u8]) {
    push_int(out, b.len() as i32);
    out.extend_from_slice(b);
}

fn build_minimal_db(path: &Path) {
    let mut w = Writer::create(path).unwrap();
    w.db.execute(
        "INSERT INTO code_system (cs_id,uri,version,name,content,default_language,served,concept_count,active_count) \
         VALUES (1,'http://example.org/v','1','V','complete','en',1,2,2)",
        [],
    )
    .unwrap();
    let parent = w.add_property(
        PropertySpec::new("parent", "link")
            .subsumption(true)
            .by_target(true),
    );
    w.db.execute_batch(&format!(
        "INSERT INTO concept VALUES (1,1,'138875005',1,'Root'),(2,1,'404684003',1,'Finding');
         INSERT INTO item VALUES (3,1,0,NULL,1,'en',NULL,'Root',1,1,NULL),(4,2,0,NULL,1,'en',NULL,'Finding',1,1,NULL);
         INSERT INTO link VALUES (2,{parent},0,1,1,0);"
    ))
    .unwrap();
    w.write_order("walk", &[1, 2], Some(2)).unwrap();
    w.finish("test", &[], &json!({})).unwrap();
}

#[test]
fn snomed_cache_non_aligned_concept_section_never_panics_oob() {
    // Previously panicked at `snomed.rs:1888`: `cbuf.len() == 60` (56 + 4 trailing bytes)
    // made `ord(56)` return `Ok(1)` while `n_c == 1`, indexing out of bounds on `id_of[1]`.
    let mut strings = vec![0u8, 0u8];
    strings.extend_from_slice(&3u16.to_le_bytes());
    strings.extend_from_slice(b"foo");
    let refs = vec![0u8; 4];

    let mut desc = [0u8; 40];
    desc[0..4].copy_from_slice(&2u32.to_le_bytes());
    desc[4] = 1;
    desc[5..13].copy_from_slice(&999u64.to_le_bytes());
    desc[13..17].copy_from_slice(&56u32.to_le_bytes()); // trailing offset 56!
    desc[21..25].copy_from_slice(&0u32.to_le_bytes());

    let mut cbuf = vec![0u8; 60]; // 56 + 4 trailing bytes
    cbuf[0..8].copy_from_slice(&138_875_005u64.to_le_bytes());
    cbuf[8] = 0x10;

    let mut cache = Vec::new();
    push_str(&mut cache, "21");
    push_str(
        &mut cache,
        "http://snomed.info/sct/900000000000207008/version/20250201",
    );
    push_str(&mut cache, "20250201");
    push_bytes(&mut cache, b"");
    push_bytes(&mut cache, &strings);
    push_bytes(&mut cache, &refs);
    push_bytes(&mut cache, &desc);
    push_bytes(&mut cache, &cbuf);
    push_bytes(&mut cache, b"");
    push_bytes(&mut cache, b"");
    push_bytes(&mut cache, b"");
    push_bytes(&mut cache, b"");
    push_int(&mut cache, 0);
    push_int(&mut cache, 0);
    push_int(&mut cache, 0);
    push_int(&mut cache, 1);
    push_bytes(&mut cache, b"");
    push_bytes(&mut cache, b"");

    let dir = tempfile::tempdir().unwrap();
    let src = dir.path().join("oob.cache");
    let dest = dir.path().join("oob.db");
    std::fs::write(&src, &cache).unwrap();

    let err = snomed::convert(
        &src,
        &dest,
        None,
        &SnomedOptions {
            normal_forms: true,
            force: true,
        },
    )
    .expect_err("non-aligned trailing concept offset must return Err, not panic");
    assert!(err.contains("bad concept offset"), "{err}");

    import_snomed_cache(&cache);
}

#[test]
fn snomed_cache_refset_amplification_rejected_fast() {
    // Previously caused a >5s hang (250M+ field decodes from a 39KB `.cache` file)
    // when 500 refset index entries aliased the same 500-member list and 2,000-element refs array.
    let mut strings = vec![0u8, 0u8];
    strings.extend_from_slice(&3u16.to_le_bytes());
    strings.extend_from_slice(b"foo");

    let mut refs = vec![0u8; 4];
    refs.extend_from_slice(&2000u32.to_le_bytes());
    for _ in 0..1000 {
        refs.extend_from_slice(&0u32.to_le_bytes());
        refs.extend_from_slice(&4u32.to_le_bytes());
    }

    let mut cbuf = vec![0u8; 112];
    cbuf[0..8].copy_from_slice(&138_875_005u64.to_le_bytes());
    cbuf[8] = 0x10;
    cbuf[56..64].copy_from_slice(&900_000_000_000_534_007u64.to_le_bytes());
    cbuf[56 + 8] = 0x10;

    let mut rsm = Vec::new();
    rsm.extend_from_slice(&500u32.to_le_bytes());
    rsm.push(1);
    let mut mrec = [0u8; 31];
    mrec[27..31].copy_from_slice(&4u32.to_le_bytes());
    for _ in 0..500 {
        rsm.extend_from_slice(&mrec);
    }

    let mut rsi = Vec::new();
    let mut irec = [0u8; 32];
    irec[0..4].copy_from_slice(&56u32.to_le_bytes());
    for _ in 0..500 {
        rsi.extend_from_slice(&irec);
    }

    let mut cache = Vec::new();
    push_str(&mut cache, "21");
    push_str(
        &mut cache,
        "http://snomed.info/sct/900000000000207008/version/20250201",
    );
    push_str(&mut cache, "20250201");
    push_bytes(&mut cache, b"");
    push_bytes(&mut cache, &strings);
    push_bytes(&mut cache, &refs);
    push_bytes(&mut cache, b"");
    push_bytes(&mut cache, &cbuf);
    push_bytes(&mut cache, b"");
    push_bytes(&mut cache, &rsi);
    push_bytes(&mut cache, &rsm);
    push_bytes(&mut cache, b"");
    push_int(&mut cache, 0);
    push_int(&mut cache, 0);
    push_int(&mut cache, 0);
    push_int(&mut cache, 1);
    push_bytes(&mut cache, b"");
    push_bytes(&mut cache, b"");

    let dir = tempfile::tempdir().unwrap();
    let src = dir.path().join("amp.cache");
    let dest = dir.path().join("amp.db");
    std::fs::write(&src, &cache).unwrap();

    let t0 = Instant::now();
    let err = snomed::convert(
        &src,
        &dest,
        None,
        &SnomedOptions {
            normal_forms: true,
            force: true,
        },
    )
    .expect_err("duplicate non-empty refSetMembers offset must be rejected");
    assert!(err.contains("duplicate non-empty refSetMembers"), "{err}");
    assert!(
        t0.elapsed() < Duration::from_secs(1),
        "refset amplification check took {:?}",
        t0.elapsed()
    );
}

#[test]
fn verify_rejects_u64_max_integrity_items_without_overflow() {
    let dir = tempfile::tempdir().unwrap();
    let p = dir.path().join("overflow.db");
    build_minimal_db(&p);
    {
        let db = Connection::open(&p).unwrap();
        let raw: String = db
            .query_row("SELECT value FROM meta WHERE key='integrity'", [], |r| {
                r.get(0)
            })
            .unwrap();
        let mut v: Value = serde_json::from_str(&raw).unwrap();
        v["items"] = json!(u64::MAX);
        db.execute(
            "UPDATE meta SET value=?1 WHERE key='integrity'",
            [v.to_string()],
        )
        .unwrap();
    }
    let err = verify(&p).expect_err("u64::MAX integrity items must return Err, not overflow");
    assert!(
        err.contains("overflow") || err.contains("item ids"),
        "{err}"
    );
}

#[test]
fn writer_build_indexes_rejects_oom_and_oob_tampered_dbs() {
    let dir = tempfile::tempdir().unwrap();

    // 1. Huge concept_count (500M) -> previously 12 GB OOM bomb in `build_sets`
    let huge = dir.path().join("huge_cc.db");
    build_minimal_db(&huge);
    {
        let db = Connection::open(&huge).unwrap();
        db.execute(
            "UPDATE code_system SET concept_count=500000000 WHERE served=1",
            [],
        )
        .unwrap();
        assert!(writer::build_indexes(&db).is_err());
        assert!(writer::check_contracts(&db).is_err());
    }

    // 2. Negative concept_count (-1) -> previously usize::MAX wrap
    let neg = dir.path().join("neg_cc.db");
    build_minimal_db(&neg);
    {
        let db = Connection::open(&neg).unwrap();
        db.execute("UPDATE code_system SET concept_count=-1 WHERE served=1", [])
            .unwrap();
        assert!(writer::build_indexes(&db).is_err());
        assert!(writer::check_contracts(&db).is_err());
    }

    // 3. item.concept_id > concept_count -> previously OOB panic in `build_word_index`
    let word_oob = dir.path().join("word_oob.db");
    build_minimal_db(&word_oob);
    {
        let db = Connection::open(&word_oob).unwrap();
        db.execute("UPDATE item SET concept_id=9999 WHERE id=3", [])
            .unwrap();
        let _ = writer::build_indexes(&db);
    }

    // 4. concept.id > concept_count with SNOMED dialect -> previously OOB panic in `compute_order`
    let order_oob = dir.path().join("order_oob.db");
    build_minimal_db(&order_oob);
    {
        let db = Connection::open(&order_oob).unwrap();
        db.execute_batch(
            "UPDATE code_system SET uri='http://snomed.info/sct' WHERE served=1;
             UPDATE concept SET id=9999 WHERE id=1;",
        )
        .unwrap();
        assert!(writer::build_indexes(&db).is_err());
    }

    // Also run the full fuzz hook over the tampered DB bytes.
    let bytes = std::fs::read(&huge).unwrap();
    import_verify_and_reading(&bytes);
}

#[test]
fn roaring_roundtrip_and_boundary_fuzz_regressions() {
    // Unsorted boundary input `[65535, 0]` to `from_sorted_dedup` must not panic in `maybe_runs`.
    let bm = RoaringBitmap::from_sorted_dedup(&[65535, 0]);
    let _ = bm.serialize_portable();

    // Deterministic corpus exercising all 5 modes of `import_roaring_roundtrip`.
    let mut rng: u64 = 0xdead_beef_2550_9876;
    let mut next_u64 = || {
        rng ^= rng << 13;
        rng ^= rng >> 7;
        rng ^= rng << 17;
        rng
    };
    import_roaring_roundtrip(&[]);
    for mode in 0..5u8 {
        let mut buf = vec![mode];
        for _ in 0..32 {
            buf.extend_from_slice(&next_u64().to_le_bytes());
        }
        import_roaring_roundtrip(&buf);
    }
}
