//! Native oracle plus an opt-in round trip through the actual stripped WASM.
//! M1_WASM=target/wasm32-unknown-unknown/wasm-small/fhir-validator.wasm cargo test --lib m1 -- --nocapture
use crate::graph;
use ed25519_dalek::SigningKey;
use pack_compose::*;
use pack_trust::*;
use rusqlite::{Connection, params};
use serde_json::{Value, json};
use std::{
    fs,
    io::Write,
    process::{Command, Stdio},
};

fn projection(db: &Connection, g: &LeafGraphInput) {
    db.execute_batch(
        "CREATE TABLE compose_graph(part INTEGER PRIMARY KEY,plain_len INTEGER,raw_deflate BLOB)",
    )
    .unwrap();
    for (part, n, b) in encode_compose_graph_parts(g).unwrap() {
        db.execute(
            "INSERT INTO compose_graph VALUES(?,?,?)",
            params![part, n, b],
        )
        .unwrap();
    }
}

#[test]
fn projection_or_legacy_only() {
    let db = Connection::open_in_memory().unwrap();
    db.execute_batch(
        r#"CREATE TABLE manifest(singleton,package_json);
        INSERT INTO manifest VALUES(1,'{"dependencies":{"x":"1.0.0"}}');
        CREATE TABLE entry(rid,kind,url,version,supplements,content);
        INSERT INTO entry VALUES(1,'ValueSet','urn:test',null,null,null);
        CREATE TABLE edge(rid,seq,kind,target,path,flags);
        INSERT INTO edge VALUES(1,0,'system','urn:system','compose',0);"#,
    )
    .unwrap();
    let g = graph::read(&db).unwrap();
    assert_eq!(g.deps.as_ref().unwrap()[0][0], "x");
    projection(&db, &g);
    db.execute_batch("DROP TABLE entry;DROP TABLE edge;DROP TABLE manifest;")
        .unwrap();
    assert_eq!(graph::read(&db).unwrap(), g);
    db.execute_batch("UPDATE compose_graph SET raw_deflate=x'ff';")
        .unwrap();
    assert!(graph::read(&db).is_err());
}

#[test]
fn signed_registry_and_composition() {
    let dir = format!("target/m1-test-{}", std::process::id());
    fs::create_dir_all(&dir).unwrap();
    let tiny = "../fixtures/composable/tiny";
    let read = |p: &str| fs::read(format!("{tiny}/{p}")).unwrap();
    let wasm = std::env::var("M1_WASM").ok();
    let engine = wasm
        .as_ref()
        .map(|p| sha256_hex(&fs::read(p).unwrap()))
        .unwrap_or_else(|| "0".repeat(64));
    let mut trust: TrustStore = serde_json::from_slice(&read("trust-store.json")).unwrap();
    trust.pinned_engine_sha = Some(engine.clone());
    let leaf = SigningKey::from_bytes(&[0x11; 32]);
    let signer = SigningKey::from_bytes(&[0x33; 32]);
    let pk = signer.verifying_key().to_bytes();
    trust.registry_signers.push(TrustedComposer {
        key_id: hex_encode(&key_id_from_pubkey(&pk)),
        public_key_hex: hex_encode(&pk),
        ..trust.composers[0].clone()
    });
    let lock: PackLock = serde_json::from_slice(&read("composed/pack.lock")).unwrap();
    let mut snap = RegistrySnapshot {
        schema: SCHEMA_REGISTRY_SNAPSHOT.into(),
        snapshot_revision: 1,
        generated_at: 1750000000,
        composer_revision: COMPOSER_REVISION,
        pkg_ids: vec![],
        packages: vec![],
        versions: vec![],
        editions: vec![],
        presets: vec![],
    };
    let mut files = Vec::new();
    let mut graphs = Vec::new();
    let mut descriptors = Vec::new();
    for (idx, slot) in lock.slots.iter().take(2).enumerate() {
        let mut desc = parse_strict_descriptor(&read(&format!(
            "cas/descriptors/{}.json",
            slot.descriptor_sha
        )))
        .unwrap();
        let f = &desc.file_sha;
        let path = format!("{dir}/{idx}.sqlite");
        fs::copy(format!("{tiny}/cas/sha256/{}/{f}", &f[..2]), &path).unwrap();
        let db = Connection::open(&path).unwrap();
        let g = graph::read(&db).unwrap();
        if idx == 1 {
            projection(&db, &g);
            assert_eq!(graph::read(&db).unwrap(), g);
            db.execute_batch("UPDATE compose_graph SET raw_deflate=x'ff'")
                .unwrap();
            assert!(
                graph::read(&db).is_err(),
                "must not silently scan legacy tables"
            );
            db.execute_batch("DROP TABLE compose_graph").unwrap();
            projection(&db, &g);
        }
        drop(db);
        let b = fs::read(&path).unwrap();
        let hash = sha256_bytes(&b);
        let tree = compute_merkle_tree(&b, &hash, 32768).unwrap();
        desc.file_sha = hex_encode(&hash);
        desc.bytes = b.len() as u64;
        desc.merkle = Some(MerkleInfo {
            algorithm: "blake3-tree-v1".into(),
            chunk_bytes: 32768,
            root: hex_encode(&tree.root()),
        });
        let raw = serde_json::to_vec(&desc).unwrap();
        let sig = sign_payload(&leaf, ROLE_DESCRIPTOR, &raw).unwrap();
        let sha = sha256_hex(&raw);
        let id = idx as u32;
        snap.pkg_ids.push(desc.identity[0].clone());
        snap.packages.push(RegistryPackageRow {
            id_idx: id,
            title: desc.identity[0].clone(),
            canonical: "urn:test".into(),
            releases: vec!["R4".into()],
            latest_idx: Some(id),
            current_idx: None,
        });
        snap.versions.push(RegistryVersionRow {
            id_idx: id,
            version: desc.identity[1].clone(),
            channel: "stable".into(),
            build_id: None,
            release: "R4".into(),
            status: "ok".into(),
            desc_sha: Some(sha.clone()),
            file_sha: Some(desc.file_sha.clone()),
            file_size: Some(desc.bytes),
            compose_graph_spans: vec![],
            deps: g.deps.clone().unwrap(),
            published_at: Some(1750000000),
            failure_reason: None,
        });
        files.push(json!({"raw":String::from_utf8(raw).unwrap(),"sig":hex_encode(&sig),"tree":hex_encode(&encode_b3tree(&tree.levels[0])),"path":path}));
        graphs.push((desc.file_sha.clone(), g));
        descriptors.push((sha, desc));
    }
    let cat: Value =
        serde_json::from_slice(&fs::read("../catalog-v2/releases/v1/catalog.json").unwrap())
            .unwrap();
    let ed = cat["editions"]
        .as_array()
        .unwrap()
        .iter()
        .find(|v| v["id"] == "sct-test")
        .unwrap();
    let mut desc = parse_strict_descriptor(
        &fs::read(format!(
            "../catalog-v2/descriptors/{}.json",
            ed["descriptorSha"].as_str().unwrap()
        ))
        .unwrap(),
    )
    .unwrap();
    desc.rights = "test-fixture".into();
    let raw = serde_json::to_vec(&desc).unwrap();
    let sha = sha256_hex(&raw);
    let sig = sign_payload(&leaf, ROLE_DESCRIPTOR, &raw).unwrap();
    let tree = fs::read(format!("../catalog-v2/merkle/{}.b3tree", desc.file_sha)).unwrap();
    files.push(json!({"raw":String::from_utf8(raw).unwrap(),"sig":hex_encode(&sig),"tree":hex_encode(&tree),"path":"../editions/sct-test-20250909.db"}));
    snap.editions.push(RegistryEditionRow {
        key: "sct-test".into(),
        system: desc.identity[0].clone(),
        version: desc.identity[1].clone(),
        edition_id: "sct-test".into(),
        release: "R4".into(),
        desc_sha: sha.clone(),
        file_sha: desc.file_sha.clone(),
        file_size: desc.bytes,
        chunk_bytes: 131072,
        availability: "available".into(),
        default_rank: Some(1),
        aliases: vec![],
    });
    descriptors.push((sha, desc));
    let snap_raw = serde_json::to_vec(&snap).unwrap();
    let digest = sha256_hex(&snap_raw);
    let sig = sign_payload(&signer, ROLE_REGISTRY_SNAPSHOT, &snap_raw).unwrap();
    let head = RegistryHeadPayload {
        schema: SCHEMA_REGISTRY_HEAD.into(),
        channel: "spike".into(),
        sequence: 7,
        issued_at: 1750000000,
        expires_at: 1850000000,
        snapshot_sha: digest.clone(),
        engine_sha: engine.clone(),
        abi: 2,
        composer_revision: 1,
        trust_epoch: "test".into(),
        minimum_host_revision: 1,
    };
    let raw = sign_registry_head_envelope(&head, &signer).unwrap();
    let opts = RegistryHeadVerifyOptions {
        expected_channel: Some("spike".into()),
        min_sequence: Some(7),
        now_epoch: Some(1800000000),
        check_engine_sha: true,
    };
    assert_eq!(
        verify_registry_head_bytes(&raw, &trust, &opts).unwrap(),
        head
    );
    let mut bad = raw.clone();
    bad[1] ^= 1;
    assert!(verify_registry_head_bytes(&bad, &trust, &opts).is_err());
    let mut bad = sig;
    bad[60] ^= 1;
    assert!(verify_registry_snapshot_bytes(&snap_raw, &bad, &digest, &trust).is_err());
    let verified = verify_registry_snapshot_bytes(&snap_raw, &sig, &digest, &trust).unwrap();
    // Exercise the runner policy against a signature-checked snapshot on native too.
    let replay = |registry: RegistrySnapshot, version: &str, ci: bool| {
        let req = serde_json::from_value(
            json!({"roots":[format!("example.pkg.overlay#{version}")],"release":"R4","allowCI":ci}),
        )
        .unwrap();
        crate::archive::begin(registry, digest.clone(), engine.clone(), req)
    };
    assert!(replay(verified.clone(), "2.0.0", false).is_ok());
    for version in ["latest", "current", "2.0.x", "2.0.X", "*"] {
        assert!(replay(verified.clone(), version, false).is_err());
    }
    assert!(replay(verified.clone(), "2.0.0", true).is_err());
    for idx in [0, 1] {
        let mut draft = verified.clone();
        draft.versions[idx].channel = "draft".into();
        assert!(replay(draft, "2.0.0", false).is_err());
    }
    let mut promoted = verified.clone();
    promoted.generated_at += 86400;
    let promoted_bytes = serde_json::to_vec(&promoted).unwrap();
    let promoted_sig = sign_payload(&signer, ROLE_REGISTRY_SNAPSHOT, &promoted_bytes).unwrap();
    let promoted_head = RegistryHeadPayload {
        sequence: 8,
        snapshot_sha: sha256_hex(&promoted_bytes),
        ..head.clone()
    };
    let promoted_envelope = sign_registry_head_envelope(&promoted_head, &signer).unwrap();
    let req = json!({"roots":["example.pkg.overlay#latest"],"release":"R4","language":"fr","editions":{"mode":"explicit","use":["sct-test"]}});
    let (mut session, _) = ComposerSession::begin(
        verified,
        digest,
        engine,
        serde_json::from_value(req.clone()).unwrap(),
    )
    .unwrap();
    for (sha, desc) in descriptors {
        session
            .provide_descriptor(&sha, desc, trust.leaf_signers[0].key_id.clone())
            .unwrap();
    }
    for (file, g) in graphs {
        session.provide_graph(&file, g).unwrap();
    }
    let out = session.finish().unwrap();
    assert_eq!(out.lock.slots.len(), 3);
    assert!(!out.lock.routes.is_empty());
    if let Some(binary) = wasm {
        let data = json!({
            "promotedHead":String::from_utf8(promoted_envelope).unwrap(),
            "promotedSnap":String::from_utf8(promoted_bytes).unwrap(),
            "promotedSig":hex_encode(&promoted_sig),
            "trust":trust,"head":String::from_utf8(raw).unwrap(),"snap":String::from_utf8(snap_raw).unwrap(),"sig":hex_encode(&sig),"req":req,"files":files,"expected":out.lock_json,"export":out.export_envelope_json});
        let mut child = Command::new("node")
            .args(["src/m1.mjs", &binary])
            .stdin(Stdio::piped())
            .spawn()
            .unwrap();
        child
            .stdin
            .take()
            .unwrap()
            .write_all(&serde_json::to_vec(&data).unwrap())
            .unwrap();
        assert!(child.wait().unwrap().success());
    }
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn archival_snapshot_requires_authentic_pinned_bytes_and_exact_roots() {
    let signer = SigningKey::from_bytes(&[0x22; 32]);
    let mut store: TrustStore = serde_json::from_slice(include_bytes!(
        "../../fixtures/composable/tiny/trust-store.json"
    ))
    .unwrap();
    let payload=serde_json::to_vec(&json!({
        "schema":SCHEMA_REGISTRY_SNAPSHOT,"snapshotRevision":1,"generatedAt":1750000000,
        "composerRevision":COMPOSER_REVISION,"pkgIds":["example.pkg.base"],
        "packages":[{"idIdx":0,"title":"Base","canonical":"urn:base","releases":["R4"],"latestIdx":0,"currentIdx":0}],
        "versions":[{"idIdx":0,"version":"1.0.0","channel":"published","release":"R4","status":"ok",
          "descSha":"1".repeat(64),"fileSha":"2".repeat(64),"fileSize":4096,"composeGraphSpans":[],"deps":[]}],
        "editions":[],"presets":[]
    })).unwrap();
    let digest = sha256_hex(&payload);
    let sig = sign_payload(&signer, ROLE_REGISTRY_SNAPSHOT, &payload).unwrap();
    let snap = verify_registry_snapshot_bytes(&payload, &sig, &digest, &store).unwrap();
    for version in ["latest", "current", "1.0.x", "1.0.0"] {
        let req = serde_json::from_value(
            json!({"roots":[format!("example.pkg.base#{version}")],"release":"R4"}),
        )
        .unwrap();
        assert_eq!(
            crate::archive::begin(snap.clone(), digest.clone(), "0".repeat(64), req).is_ok(),
            version == "1.0.0"
        );
    }
    let mut modified = payload.clone();
    modified.push(b' ');
    for pin in [&digest, &sha256_hex(&modified)] {
        assert!(verify_registry_snapshot_bytes(&modified, &sig, pin, &store).is_err());
    }
    store
        .revoked_key_ids
        .push(store.composers[0].key_id.clone());
    assert!(verify_registry_snapshot_bytes(&payload, &sig, &digest, &store).is_err());
}
