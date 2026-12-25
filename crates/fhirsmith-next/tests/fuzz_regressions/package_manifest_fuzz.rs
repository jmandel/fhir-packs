//! Task 254 Track #1: Regression & adversarial fuzz tests for `manifest.rs`,
//! `indexed.rs`, and `package_store.rs`.
//!
//! Fast (< 5s), deterministic integration suite covering:
//! - Hostile/malformed manifests, numeric limits, duplicate keys, deep Bundles,
//!   path traversal, and symlink escapes/loops inside FHIR packages.
//! - Deep concept nesting (250+ levels), cyclic hierarchies, diamond DAGs,
//!   duplicate codes, malformed JSON shapes, and O(N) scaling guards for star
//!   hierarchies, supplements, and ghost-parent chains in `indexed.rs`.
//! - Tampered/corrupted `package_store` SQLite stores (OOM `count` bombs,
//!   out-of-bounds `ord`/`nest`, corrupt JSON definitions, missing tables,
//!   garbage `p_word.ids` blobs, digest path traversal, deterministic PRNG
//!   bit-flips/truncations, and SIGHUP-style reload recovery).

use fhirsmith_next::fuzz_hooks;
use fhirsmith_next::manifest::Manifest;
use fhirsmith_next::package_store::{CodeSystems, Marker, ValueSets, prune};
use fhirsmith_next::{Indexed, SourceFile};
use rusqlite::Connection;
use serde_json::{Value, json};
use std::fs;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::Path;
use std::time::{Duration, Instant};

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
}

fn assert_no_panic(label: &str, f: impl FnOnce()) {
    if let Err(payload) = catch_unwind(AssertUnwindSafe(f)) {
        let msg = payload
            .downcast_ref::<&str>()
            .copied()
            .or_else(|| payload.downcast_ref::<String>().map(String::as_str))
            .unwrap_or("(non-string panic)");
        panic!("{label} panicked unexpectedly: {msg}");
    }
}

#[test]
fn hostile_manifest_inputs_and_limits_rejected_cleanly() {
    let dir = tempfile::tempdir().unwrap();
    let manifest_path = dir.path().join("manifest.json");

    let bad_payloads: Vec<Vec<u8>> = vec![
        b"".to_vec(),
        b"not json at all".to_vec(),
        b"listen: 127.0.0.1:19730\nresources:\n  - &a [*a, *a]\n".to_vec(),
        vec![0xff, 0xfe, 0x00, 0x80, b'{', b'}'],
        format!("{}{}", "[".repeat(200), "]".repeat(200)).into_bytes(),
        json!({"session_db": ":memory:", "unknown_field": 1}).to_string().into_bytes(),
        json!({"session_db": ":memory:", "workers": 0}).to_string().into_bytes(),
        json!({"session_db": ":memory:", "workers": 1}).to_string().into_bytes(),
        json!({"session_db": ":memory:", "workers": 100_000}).to_string().into_bytes(),
        json!({"session_db": ":memory:", "queue": 0}).to_string().into_bytes(),
        json!({"session_db": ":memory:", "timeout_seconds": 0}).to_string().into_bytes(),
        json!({"session_db": ":memory:", "timeout_seconds": u64::MAX}).to_string().into_bytes(),
        json!({"session_db": ":memory:", "session_idle_seconds": -5}).to_string().into_bytes(),
        json!({"session_db": ":memory:", "public_base_url": "ftp://example.org"}).to_string().into_bytes(),
        json!({"session_db": ":memory:", "public_base_url": "https://user:pass@example.org"}).to_string().into_bytes(),
        json!({"session_db": ":memory:", "public_base_url": "https://example.org/r4?a=1"}).to_string().into_bytes(),
        json!({"session_db": ":memory:", "public_base_url": "https://example.org/r4#frag"}).to_string().into_bytes(),
        json!({"session_db": ":memory:", "trace": "verbose"}).to_string().into_bytes(),
        json!({"session_db": ":memory:", "parity": "invalid-preset"}).to_string().into_bytes(),
        json!({"session_db": ":memory:", "resources": [{"source": "a.json", "id": "../evil"}]}).to_string().into_bytes(),
        json!({"session_db": ":memory:", "resources": [{"source": "a.json", "space": "core"}]}).to_string().into_bytes(),
        json!({"session_db": ":memory:", "resources": [{"source": "a.json", "space": "bad/space"}]}).to_string().into_bytes(),
        json!({"session_db": ":memory:", "editions": [{"path": "missing.db", "sha256": "00", "name": "   "}]}).to_string().into_bytes(),
        json!({"session_db": ":memory:", "resources": ["../../../../nonexistent-dir"]}).to_string().into_bytes(),
    ];

    for (i, payload) in bad_payloads.iter().enumerate() {
        fs::write(&manifest_path, payload).unwrap();
        assert_no_panic(&format!("Manifest::load case {i}"), || {
            assert!(
                Manifest::load(&manifest_path).is_err(),
                "expected Manifest::load to reject case {i}"
            );
        });
        assert_no_panic(&format!("exercise_manifest case {i}"), || {
            fuzz_hooks::exercise_manifest(payload);
        });
    }

    // Large duplicate-key ValueSet and large id_spaces manifest must stay linear (O(N)).
    let mut wide_vs =
        String::from(r#"{"resourceType":"ValueSet","compose":{},"expansion":{"contains":[]}"#);
    for i in 0..2000 {
        wide_vs.push_str(&format!(r#","k{}":{i}"#, i % 500));
    }
    wide_vs.push('}');
    let t0 = Instant::now();
    fuzz_hooks::exercise_manifest(wide_vs.as_bytes());
    assert!(
        t0.elapsed() < Duration::from_secs(2),
        "parse_without_stored_rows on 2000-key ValueSet took {:?}",
        t0.elapsed()
    );

    let many_resources: Vec<Value> = (0..1000)
        .map(|i| {
            if i % 2 == 0 {
                json!({"source": format!("f{i}.json"), "space": format!("{}", i / 2 + 1)})
            } else {
                json!(format!("f{i}.json"))
            }
        })
        .collect();
    let big_manifest = json!({"session_db": ":memory:", "resources": many_resources}).to_string();
    let t1 = Instant::now();
    fuzz_hooks::exercise_manifest(big_manifest.as_bytes());
    assert!(
        t1.elapsed() < Duration::from_secs(2),
        "id_spaces on 1000 resources took {:?}",
        t1.elapsed()
    );
}

#[cfg(unix)]
#[test]
fn hostile_package_symlinks_and_corrupt_files_rejected() {
    use std::os::unix::fs::symlink;

    let dir = tempfile::tempdir().unwrap();
    let outside = dir.path().join("outside-secret.json");
    fs::write(
        &outside,
        json!({"resourceType": "CodeSystem", "url": "urn:secret", "content": "complete", "concept": [{"code": "s"}]}).to_string(),
    )
    .unwrap();

    // 1. Symlink inside package/ pointing outside package root must be refused.
    let pkg_escape = dir.path().join("pkg-escape/package");
    fs::create_dir_all(&pkg_escape).unwrap();
    symlink(&outside, pkg_escape.join("CodeSystem-escape.json")).unwrap();
    let manifest_path = dir.path().join("m-escape.json");
    fs::write(
        &manifest_path,
        json!({"session_db": ":memory:", "resources": ["pkg-escape"]}).to_string(),
    )
    .unwrap();
    let err = Manifest::load(&manifest_path)
        .err()
        .expect("symlink escape must fail")
        .to_string();
    assert!(
        err.contains("symlink escapes"),
        "unexpected error for symlink escape: {err}"
    );

    // 2. Symlink loop inside package/ must be refused cleanly.
    let pkg_loop = dir.path().join("pkg-loop/package");
    fs::create_dir_all(&pkg_loop).unwrap();
    symlink(
        "CodeSystem-loop.json",
        pkg_loop.join("CodeSystem-loop.json"),
    )
    .unwrap();
    let manifest_loop = dir.path().join("m-loop.json");
    fs::write(
        &manifest_loop,
        json!({"session_db": ":memory:", "resources": ["pkg-loop"]}).to_string(),
    )
    .unwrap();
    let err = Manifest::load(&manifest_loop)
        .err()
        .expect("symlink loop must fail")
        .to_string();
    assert!(
        err.contains("symlink"),
        "unexpected error for symlink loop: {err}"
    );

    // 3. `package` subdirectory itself being a symlink escaping package root must be refused.
    let pkg_sub_escape = dir.path().join("pkg-sub-escape");
    fs::create_dir_all(&pkg_sub_escape).unwrap();
    let outside_dir = dir.path().join("outside-dir");
    fs::create_dir_all(&outside_dir).unwrap();
    symlink(&outside_dir, pkg_sub_escape.join("package")).unwrap();
    let manifest_sub = dir.path().join("m-sub.json");
    fs::write(
        &manifest_sub,
        json!({"session_db": ":memory:", "resources": ["pkg-sub-escape"]}).to_string(),
    )
    .unwrap();
    let err = Manifest::load(&manifest_sub)
        .err()
        .expect("package subdir symlink escape must fail")
        .to_string();
    assert!(
        err.contains("escapes package root"),
        "unexpected error for package subdir escape: {err}"
    );

    // 4. Corrupt package.json + corrupt resource JSON must fail cleanly without panicking.
    let pkg_corrupt = dir.path().join("pkg-corrupt/package");
    fs::create_dir_all(&pkg_corrupt).unwrap();
    fs::write(pkg_corrupt.join("package.json"), b"\xff\xfe{not json").unwrap();
    fs::write(pkg_corrupt.join("CodeSystem-bad.json"), b"{truncated").unwrap();
    let manifest_corrupt = dir.path().join("m-corrupt.json");
    fs::write(
        &manifest_corrupt,
        json!({"session_db": ":memory:", "resources": ["pkg-corrupt"]}).to_string(),
    )
    .unwrap();
    assert_no_panic("corrupt package load", || {
        assert!(Manifest::load(&manifest_corrupt).is_err());
    });
}

#[test]
fn indexed_deep_nesting_cycles_and_adversarial_shapes_never_panic_or_overflow() {
    // 1. 250-level deeply nested concept hierarchy (valid under json_deep::MAX_DEPTH=512).
    // Iterative `node_in`, `concept_in`, and `compact` must handle this without stack overflow.
    let mut node = json!({"code": "L250", "display": "Leaf concept"});
    for depth in (0..250).rev() {
        node = json!({
            "code": format!("L{depth}"),
            "display": format!("Level {depth}"),
            "concept": [node]
        });
    }
    let deep_cs = json!({
        "resourceType": "CodeSystem",
        "url": "urn:fuzz:deep",
        "content": "complete",
        "concept": [node]
    });
    assert_no_panic("deep 250-level CodeSystem", || {
        let idx = Indexed::new(deep_cs.clone()).with_facts();
        assert_eq!(idx.order().len(), 251);
        assert!(idx.descendants_test("L250", "L0"));
        assert_eq!(idx.fact("L250").unwrap()["display"], "Leaf concept");
        assert!(!idx.search("Leaf").is_empty());

        let uploaded = Indexed::upload(deep_cs.clone());
        assert_eq!(uploaded.order().len(), 251);
        assert_eq!(uploaded.fact("L250").unwrap()["display"], "Leaf concept");
        assert_eq!(*uploaded.resource_with_concepts(), deep_cs);
    });

    // 2. Cyclic hierarchies (self-loop, 2-cycle, 500-node ring) + diamond DAGs + duplicate codes.
    let mut ring: Vec<Value> = (0..500)
        .map(|i| {
            json!({
                "code": format!("R{i}"),
                "display": format!("Ring {i}"),
                "property": [
                    {"code": "parent", "valueCode": format!("R{}", (i + 1) % 500)},
                    {"code": "child", "valueCode": format!("R{}", (i + 499) % 500)}
                ]
            })
        })
        .collect();
    ring.push(json!({"code": "SELF", "property": [{"code": "parent", "valueCode": "SELF"}]}));
    ring.push(json!({"code": "R0", "display": "Duplicate R0"}));
    ring.push(json!({"code": "GHOSTCHILD", "property": [{"code": "parent", "valueCode": "NO_SUCH_PARENT"}]}));

    let cyclic_cs = json!({
        "resourceType": "CodeSystem",
        "url": "urn:fuzz:cycle",
        "content": "complete",
        "caseSensitive": false,
        "concept": ring
    });
    assert_no_panic("cyclic 500-node CodeSystem", || {
        let bytes = cyclic_cs.to_string();
        fuzz_hooks::exercise_indexed(bytes.as_bytes());
        let idx = Indexed::new(cyclic_cs).with_facts();
        assert!(idx.descendants_test("R0", "R499"));
        assert!(idx.descendants_test("SELF", "SELF"));
        assert!(idx.descendants_test("GHOSTCHILD", "NO_SUCH_PARENT"));
        assert!(!idx.descendants_test("R0", "SELF"));
    });

    // 3. Adversarial malformed/weird JSON & regex/language inputs.
    let weird_inputs: &[&[u8]] = &[
        b"null",
        b"[]",
        b"12345",
        br#"{"resourceType":"CodeSystem","concept":[null,123,"str",{"code":"","concept":[{"code":"hidden"}]},{"code":"ok","designation":[null,42,{"value":"v"}],"property":[null,"bad",{"code":"p","valueBoolean":true}]}]}"#,
        br#"{"resourceType":"ValueSet","compose":"not-an-object","expansion":"not-an-object"}"#,
        br#"{"resourceType":"ValueSet","compose":{"include":[{"system":"urn:s"}]},"expansion":{"contains":[1,2,3]}}"#,
        br#"{"resourceType":"ConceptMap","group":[null,{"element":[null]}]}"#,
        b"\\Q\xc3\xa9",
        b"[[:alpha:]\\Q\xe2\x82\xac",
        b"a*+?",
        b"a{1,2}+",
        b"(?P<x>a){1,3}?",
        b"de-AT;q=Infinity, *;q=-0.0",
    ];
    for (i, input) in weird_inputs.iter().enumerate() {
        assert_no_panic(&format!("exercise_indexed weird {i}"), || {
            fuzz_hooks::exercise_indexed(input);
        });
    }
}

#[test]
fn indexed_linear_scaling_guards_against_quadratic_blowups() {
    // 1. 5,000-child star under 1 root: Indexed::new + fact("ROOT") must stay O(N).
    let children: Vec<Value> = (0..5000)
        .map(|i| json!({"code": format!("C{i}"), "display": format!("Child {i}")}))
        .collect();
    let star = json!({
        "resourceType": "CodeSystem",
        "url": "urn:fuzz:star",
        "content": "complete",
        "concept": [{"code": "ROOT", "display": "Root", "concept": children}]
    });
    let t0 = Instant::now();
    let idx = Indexed::new(star);
    let root_fact = idx.fact("ROOT").unwrap();
    assert_eq!(idx.order().len(), 5001);
    assert!(root_fact["property"].as_array().unwrap().len() >= 5000);
    assert!(
        t0.elapsed() < Duration::from_secs(2),
        "5000-child star regressed to quadratic: {:?}",
        t0.elapsed()
    );

    // 2. 5,000-concept supplement with shared property value + duplicates.
    let mut supp_concepts: Vec<Value> = (0..5000)
        .map(|i| {
            json!({
                "code": format!("S{i}"),
                "property": [{"code": "status", "valueCode": "active"}]
            })
        })
        .collect();
    for i in 0..100 {
        supp_concepts.push(json!({
            "code": format!("S{i}"),
            "property": [{"code": "status", "valueCode": "active"}]
        }));
    }
    let supp = json!({
        "resourceType": "CodeSystem",
        "url": "urn:fuzz:supp",
        "content": "supplement",
        "supplements": "urn:fuzz:star",
        "concept": supp_concepts
    });
    let t1 = Instant::now();
    let supp_idx = Indexed::new(supp);
    let active = supp_idx
        .property_candidates("status", "=", "active")
        .unwrap();
    assert_eq!(active.len(), 5000);
    assert!(
        t1.elapsed() < Duration::from_secs(2),
        "5000-concept supplement regressed to quadratic: {:?}",
        t1.elapsed()
    );

    // 3. 2,000-node chain with a ghost parent: hierarchy selection must stay O(V + E).
    let chain_concepts: Vec<Value> = (0..2000)
        .map(|i| {
            let parent = if i == 0 {
                "GHOST".to_owned()
            } else {
                format!("N{}", i - 1)
            };
            json!({"code": format!("N{i}"), "property": [{"code": "parent", "valueCode": parent}]})
        })
        .collect();
    let chain = json!({
        "resourceType": "CodeSystem",
        "url": "urn:fuzz:chain",
        "content": "complete",
        "concept": chain_concepts
    });
    let t2 = Instant::now();
    let chain_idx = Indexed::new(chain);
    assert!(chain_idx.descendants_test("N1999", "GHOST"));
    assert!(
        t2.elapsed() < Duration::from_secs(2),
        "2000-node ghost chain took {:?}",
        t2.elapsed()
    );
}

#[test]
fn package_store_tampered_sqlite_never_panics_or_ooms() {
    let dir = tempfile::tempdir().unwrap();

    // 1. Path traversal in digest must be rejected before touching the filesystem.
    for bad_digest in ["", "../escape", "a/b", "a\\b", "foo..bar", "bad\0id"] {
        assert!(
            CodeSystems::open_or_build(dir.path(), bad_digest, |_| Ok(())).is_err(),
            "CodeSystems::open_or_build accepted bad digest {bad_digest:?}"
        );
        assert!(
            ValueSets::open_or_build(dir.path(), bad_digest, || Ok(None)).is_err(),
            "ValueSets::open_or_build accepted bad digest {bad_digest:?}"
        );
    }

    // 2. Tampered ValueSets store: corrupt JSON definition + deeply nested JSON definition + dropped table.
    let vs = json!({
        "resourceType": "ValueSet",
        "id": "vs1",
        "url": "urn:fuzz:vs",
        "version": "1",
        "status": "active",
        "compose": {"include": [{"system": "urn:fuzz:cs", "concept": [{"code": "a"}]}]}
    });
    let vs_idx = Indexed::installed(vs, None).unwrap();
    let vs_row = vs_idx.value_set_row().unwrap();
    let digest_vs = "1".repeat(64);
    let mut once = Some(vec![("ValueSet-1.json".to_owned(), vs_row.clone())]);
    let _ = ValueSets::open_or_build(dir.path(), &digest_vs, || Ok(once.take())).unwrap();
    let vs_db = dir.path().join(format!("vs4-{digest_vs}.db"));

    for bad_def in [
        "NOT VALID JSON{{{".to_owned(),
        format!("{}{}", "[".repeat(600), "]".repeat(600)),
    ] {
        let conn = Connection::open(&vs_db).unwrap();
        conn.execute("UPDATE value_set_body SET definition = ?", [&bad_def])
            .unwrap();
        drop(conn);
        assert_no_panic("tampered value_set_body.definition", || {
            let (store, rows) =
                ValueSets::open_or_build(dir.path(), &digest_vs, || Ok(None)).unwrap();
            let (id, _, row) = rows.into_iter().next().unwrap();
            let loaded = Indexed::stored_value_set_row(row, &store, id, &vs_db, None).unwrap();
            let _ = loaded.resource_with_concepts();
        });
    }

    // Dropping value_set_body triggers clean rejection + rebuild via open_or_build.
    {
        let conn = Connection::open(&vs_db).unwrap();
        conn.execute("DROP TABLE value_set_body", []).unwrap();
    }
    let mut rebuilt = Some(vec![("ValueSet-1.json".to_owned(), vs_row)]);
    let (store, rows) =
        ValueSets::open_or_build(dir.path(), &digest_vs, || Ok(rebuilt.take())).unwrap();
    assert_eq!(rows.len(), 1);
    assert!(
        store
            .try_definition(rows[0].0)
            .unwrap()
            .contains("urn:fuzz:cs")
    );

    // 3. Tampered CodeSystems store (`csp10-*.db`): OOM count bomb, negative count,
    //    out-of-bounds p_parent / p_child / p_concept.nest / p_value.ord, garbage p_word.ids,
    //    dropped required table.
    let cs = json!({
        "resourceType": "CodeSystem",
        "id": "cs1",
        "url": "urn:fuzz:cs",
        "version": "1",
        "content": "complete",
        "property": [{"code": "p", "type": "code"}],
        "concept": [{"code": "a", "display": "Alpha", "property": [{"code": "p", "valueCode": "v"}]}]
    });
    let build_csp = |tag: char| -> (String, std::path::PathBuf) {
        let d = std::iter::repeat_n(tag, 64).collect::<String>();
        let _ = CodeSystems::open_or_build(dir.path(), &d, |w| {
            w.add("CodeSystem-1.json", 0, cs.clone())?;
            w.complete_file("CodeSystem-1.json")?;
            Ok(())
        })
        .unwrap();
        let p = dir.path().join(format!(
            "csp{}-{d}.db",
            fhirsmith_next::package_store::IMPORTER_VERSION
        ));
        (d, p)
    };

    let tamper_cases: &[(&str, char, &str)] = &[
        (
            "OOM count bomb",
            '2',
            "UPDATE p_header SET count = 10000000000",
        ),
        ("negative count", '3', "UPDATE p_header SET count = -5"),
        (
            "p_parent.ord OOB",
            '4',
            "INSERT INTO p_parent VALUES(1, 9999, 0, 'x')",
        ),
        (
            "p_parent.ord negative",
            '5',
            "INSERT INTO p_parent VALUES(1, -1, 0, 'x')",
        ),
        (
            "p_child.ord OOB",
            '6',
            "INSERT INTO p_child VALUES(1, 9999, 0, 'x')",
        ),
        (
            "p_concept.nest OOB",
            '7',
            "UPDATE p_concept SET nest = 9999 WHERE ord = 0",
        ),
        (
            "p_concept.nest negative",
            '8',
            "UPDATE p_concept SET nest = -1 WHERE ord = 0",
        ),
        ("p_value.ord OOB", '9', "UPDATE p_value SET ord = 9999"),
        ("p_value.ord negative", 'a', "UPDATE p_value SET ord = -1"),
        (
            "p_word.ids garbage + OOB",
            'b',
            "UPDATE p_word SET ids = X'FFFFFFFFFFFFFF'",
        ),
        ("dropped p_node", 'c', "DROP TABLE p_node"),
        ("dropped p_known", 'd', "DROP TABLE p_known"),
    ];

    for &(label, tag, sql) in tamper_cases {
        let (_, path) = build_csp(tag);
        {
            let conn = Connection::open(&path).unwrap();
            conn.execute_batch(sql).unwrap();
        }
        let bytes = fs::read(&path).unwrap();
        assert_no_panic(label, || {
            fuzz_hooks::exercise_package_store(&bytes);
        });
    }
}

#[test]
fn package_store_bitflips_truncations_and_reload_recovery() {
    let dir = tempfile::tempdir().unwrap();
    let pkg = dir.path().join("pkg/package");
    fs::create_dir_all(&pkg).unwrap();

    let cs = json!({
        "resourceType": "CodeSystem",
        "id": "cs-reload",
        "url": "urn:fuzz:reload:cs",
        "version": "1",
        "content": "complete",
        "property": [{"code": "kind", "type": "code"}],
        "concept": [
            {"code": "root", "display": "Root concept", "property": [{"code": "kind", "valueCode": "top"}],
             "concept": [{"code": "leaf", "display": "Leaf concept"}]}
        ]
    });
    let vs = json!({
        "resourceType": "ValueSet",
        "id": "vs-reload",
        "url": "urn:fuzz:reload:vs",
        "version": "1",
        "status": "active",
        "compose": {"include": [{"system": "urn:fuzz:reload:cs", "concept": [{"code": "leaf"}]}]}
    });
    let vs_file = pkg.join("ValueSet-reload.json");
    fs::write(pkg.join("CodeSystem-reload.json"), cs.to_string()).unwrap();
    fs::write(&vs_file, vs.to_string()).unwrap();

    // Build both a consolidated CodeSystems store and a ValueSets store.
    let store_dir = dir.path().join("store");
    let digest = "e".repeat(64);
    let initial = CodeSystems::open_or_build(&store_dir, &digest, |w| {
        w.add("CodeSystem-reload.json", 0, cs.clone())?;
        w.complete_file("CodeSystem-reload.json")?;
        Ok(())
    })
    .unwrap();
    let csp_path = store_dir.join(format!(
        "csp{}-{digest}.db",
        fhirsmith_next::package_store::IMPORTER_VERSION
    ));
    let csp_bytes = fs::read(&csp_path).unwrap();

    let src = SourceFile::of(&vs_file).unwrap();
    let vs_idx = Indexed::installed_from_file(vs.clone(), None, None, Some(&src)).unwrap();
    let vs_row = vs_idx.value_set_row().unwrap();
    let mut batch = Some(vec![("ValueSet-reload.json".to_owned(), vs_row.clone())]);
    let _ = ValueSets::open_or_build(&store_dir, &digest, || Ok(batch.take())).unwrap();
    let vs_path = store_dir.join(format!("vs4-{digest}.db"));
    let vs_bytes = fs::read(&vs_path).unwrap();

    // Deterministic bit-flip & truncation fuzz across both store formats.
    let mut rng = XorShift64(0x2540_cafe_beef_1234);
    for (name, orig) in [("csp10", &csp_bytes), ("vs4", &vs_bytes)] {
        for cut in [0usize, 16, 100, 512, 4096, orig.len() / 2] {
            let truncated = &orig[..cut.min(orig.len())];
            assert_no_panic(&format!("{name} truncate {cut}"), || {
                fuzz_hooks::exercise_package_store(truncated);
            });
        }
        for trial in 0..24 {
            let mut mutated = orig.clone();
            let flips = (rng.next() as usize % 8) + 1;
            for _ in 0..flips {
                let pos = (rng.next() as usize) % mutated.len();
                mutated[pos] ^= 1u8 << ((rng.next() as u8) & 7);
            }
            assert_no_panic(&format!("{name} bitflip trial {trial}"), || {
                fuzz_hooks::exercise_package_store(&mutated);
            });
        }
    }

    // SIGHUP-style reload recovery: corrupt both store files on disk while the initial
    // store handles are STILL alive in memory (`initial`), then reopen via `open_or_build`.
    // Because `ReaderPool::shared` keys by `(path, dev, ino)`, replacing the corrupt files
    // atomically rebuilds fresh valid stores instead of returning stale or corrupt handles!
    fs::write(&csp_path, b"corrupted sqlite bytes").unwrap();
    fs::write(&vs_path, b"corrupted sqlite bytes").unwrap();

    let reloaded_cs = CodeSystems::open_or_build(&store_dir, &digest, |w| {
        w.add("CodeSystem-reload.json", 0, cs.clone())?;
        w.complete_file("CodeSystem-reload.json")?;
        Ok(())
    })
    .unwrap();
    let reloaded_idx = &reloaded_cs["CodeSystem-reload.json"].indexes[0].1;
    assert_eq!(reloaded_idx.order(), &["root", "leaf"]);
    assert_eq!(
        reloaded_idx.fact("leaf").unwrap()["display"],
        "Leaf concept"
    );

    // Keep `initial` alive across the corruption + rebuild to prove stale pool wasn't reused.
    drop(initial);

    let mut batch2 = Some(vec![("ValueSet-reload.json".to_owned(), vs_row)]);
    let (reloaded_vs_store, reloaded_vs_rows) =
        ValueSets::open_or_build(&store_dir, &digest, || Ok(batch2.take())).unwrap();
    assert_eq!(reloaded_vs_rows.len(), 1);
    assert!(
        reloaded_vs_store
            .try_definition(reloaded_vs_rows[0].0)
            .unwrap()
            .contains("urn:fuzz:reload:cs")
    );

    // Verify pruning survives corrupt marker files gracefully (returns Err without deleting).
    let marker = store_dir.join("complete-current");
    fs::write(&marker, Marker::text("/m.json", Some(&[]))).unwrap();
    fs::write(store_dir.join("complete-corrupt"), [0xff, 0xfe, 0x00]).unwrap();
    assert!(prune(&store_dir, &marker, "/m.json", Duration::ZERO).is_err());
    assert!(Path::new(&csp_path).is_file());
}
