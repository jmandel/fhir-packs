//! Native oracle plus an opt-in round trip through the actual stripped WASM.
//! M1_WASM="$PWD/target/wasm32-unknown-unknown/wasm-small/fhir_wasm_sqlite_runner.wasm" cargo test -p fhir-wasm-sqlite-runner --lib m1 -- --nocapture
use crate::graph;
use pack_compose::*;
use pack_trust::*;
use rusqlite::{Connection, params};
use serde_json::json;
use std::{
    fs,
    io::Write,
    process::{Command, Stdio},
};

fn package(b:&[u8],path:&str,source:&str,edition:bool)->sqz::Info{
    let mut out=std::io::Cursor::new(vec![]);
    let (meta,roots)=pack_builder::projection::prepare(std::path::Path::new(source),edition).unwrap();
    let info=sqz::write_projected(std::io::Cursor::new(b),&mut out,sqz::FRAME,&meta,&roots,sqz::PACKAGE_PAGES).unwrap();
    fs::write(path,out.into_inner()).unwrap();
    info
}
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
    let dir = format!("../../target/m1-test-{}", std::process::id());
    fs::create_dir_all(&dir).unwrap();
    let spike_root = if std::path::Path::new("../fixtures/composable/tiny").is_dir() {
        ".."
    } else if std::path::Path::new("../../../fhir-wasm-spike/fixtures/composable/tiny").is_dir() {
        "../../../fhir-wasm-spike"
    } else {
        eprintln!(
            "skipping signed_registry_and_composition: tiny fixtures not present in checkout"
        );
        let _ = fs::remove_dir_all(&dir);
        return;
    };
    let tiny = format!("{spike_root}/fixtures/composable/tiny");
    let read = |p: &str| fs::read(format!("{tiny}/{p}")).unwrap();
    let wasm = std::env::var("M1_WASM").ok();
    let engine = wasm
        .as_ref()
        .map(|p| sha256_hex(&fs::read(p).unwrap()))
        .unwrap_or_else(|| "0".repeat(64));
    let mut trust: TrustStore = serde_json::from_slice(&read("trust-store.json")).unwrap();
    trust.pinned_engine_sha = Some(engine.clone());
    let signer=HybridSigningKey::from_seed_64(&[0x33;64]);
    let (reg_ed,reg_ml)=signer.verifying_keys();
    trust.registry_signers.push(TrustedComposer {
        key_id: signer.key_id_hex(),
        algorithm: Some(SIG_ALG_HYBRID.into()),
        public_key_hex: hex_encode(&reg_ed),
        ml_dsa_65_public_key_hex: Some(hex_encode(&reg_ml)),
        ..trust.composers[0].clone()
    });
    let lock: serde_json::Value = serde_json::from_slice(&read("composed/pack.lock")).unwrap();
    let mut snap = RegistrySnapshot { artifacts: Default::default(),
        ambient_tx: None,
        schema: SCHEMA_REGISTRY_SNAPSHOT.into(),
        snapshot_revision: 2,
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
    for (idx, slot) in lock["slots"].as_array().unwrap().iter().take(2).enumerate() {
        // The fixture supplies SQLite input only. No legacy proofs enter the engine.
        let mut meta:serde_json::Value=serde_json::from_slice(&read(&format!("cas/descriptors/{}.json",slot["descriptorSha"].as_str().unwrap()))).unwrap();
        meta.as_object_mut().unwrap().remove("merkle");
        let mut desc: LeafDescriptor=serde_json::from_value(meta).unwrap();
        let f=&desc.file_sha;
        let path = format!("{dir}/{idx}.sqlite");
        fs::copy(format!("{tiny}/cas/sha256/{}/{f}", &f[..2]), &path).unwrap();
        let db = Connection::open(&path).unwrap();
        // Convert the archived fixture's original JSON column to the current schema.
        db.execute_batch("ALTER TABLE body RENAME COLUMN raw_deflate TO raw").unwrap();
        let rows=db.prepare("SELECT rid,raw FROM body").unwrap()
            .query_map([],|r|Ok((r.get::<_,i64>(0)?,r.get::<_,Vec<u8>>(1)?)))
            .unwrap().collect::<rusqlite::Result<Vec<_>>>().unwrap();
        for (rid,blob) in rows {
            let mut raw=Vec::new();
            std::io::Read::read_to_end(&mut flate2::read::DeflateDecoder::new(&blob[..]),&mut raw).unwrap();
            db.execute("UPDATE body SET raw=? WHERE rid=?",params![raw,rid]).unwrap();
        }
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
        desc.file_sha=hex_encode(&hash);
        desc.bytes=b.len() as u64;
        desc.sqz=Some(package(&b,&path,&path,false));
        let raw = serde_json::to_vec(&desc).unwrap();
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
            external_systems: vec![],
                edition_families_mask: 0,
            published_at: Some(1750000000),
            failure_reason: None,
            ready: None,
            unresolvable_reason: None,
        });
        snap.artifacts.insert(sha.clone(),desc.clone());
        files.push(json!({"raw":String::from_utf8(raw).unwrap(),"path":path}));
        graphs.push((desc.file_sha.clone(), g));
        descriptors.push((sha, desc));
    }
    let ed_path = format!("{spike_root}/editions/sct-test-20250909.db");
    let ed_bytes = fs::read(&ed_path).unwrap();
    let ed_sha_raw = sha256_bytes(&ed_bytes);
    let ed_sha = hex_encode(&ed_sha_raw);
    let ed_source=ed_path;
    let ed_path=format!("{dir}/edition.sqz");
    let desc = LeafDescriptor {
        schema: SCHEMA_DESCRIPTOR.into(),
        format: FORMAT_TX_EDITION.into(),
        identity: [
            "http://snomed.info/sct".into(),
            "http://snomed.info/xsct/31000003106/version/20250909".into(),
        ],
        release: "R4".into(),
        source_kind: "edition-file-v1".into(),
        source_sha: Some(ed_sha.clone()),
        builder_sha: sha256_hex(b"test"),
        file_sha: ed_sha,
        bytes: ed_bytes.len() as u64,
        page_bytes: 4096,
        capabilities: vec![FORMAT_TX_EDITION.into(), "sqz/2".into()],
        rights: "test-fixture".into(),
        sqz:Some(package(&ed_bytes,&ed_path,&ed_source,true)),
    };
    let raw = serde_json::to_vec(&desc).unwrap();
    let sha = sha256_hex(&raw);
    snap.artifacts.insert(sha.clone(),desc.clone());
    files.push(json!({"raw":String::from_utf8(raw).unwrap(),"path":ed_path}));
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
    let sig = signer
        .sign_detached(ROLE_REGISTRY_SNAPSHOT, &snap_raw)
        .unwrap();
    let head = RegistryHeadPayload {
        schema: SCHEMA_REGISTRY_HEAD.into(),
        channel: "spike".into(),
        sequence: 7,
        issued_at: 1750000000,
        expires_at: 1850000000,
        snapshot_sha: digest.clone(),
        engine_sha: engine.clone(),
        abi: 3,
        composer_revision: 1,
        trust_epoch: "sqz-2".into(),
        minimum_host_revision: 1,
    };
    let raw = sign_registry_head_envelope_hybrid(&head, &signer).unwrap();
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
    let mut bad = sig.clone();
    bad[60] ^= 1;
    assert!(verify_registry_snapshot_bytes(&snap_raw, &bad, &digest, &trust).is_err());
    // Also verify flipping 1 bit in the ML-DSA-65 half of snapshot sig fails!
    let mut bad_pq = sig.clone();
    bad_pq[HYBRID_SIG_LEN - 10] ^= 1;
    assert!(verify_registry_snapshot_bytes(&snap_raw, &bad_pq, &digest, &trust).is_err());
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
    let promoted_sig = signer
        .sign_detached(ROLE_REGISTRY_SNAPSHOT, &promoted_bytes)
        .unwrap();
    let promoted_head = RegistryHeadPayload {
        sequence: 8,
        snapshot_sha: sha256_hex(&promoted_bytes),
        ..head.clone()
    };
    let promoted_envelope = sign_registry_head_envelope_hybrid(&promoted_head, &signer).unwrap();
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
            .provide_descriptor(&sha, desc, signer.key_id_hex())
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
    let signer = HybridSigningKey::from_seed_64(&[0x22; 64]);
    let (ed_pk, ml_pk) = signer.verifying_keys();
    let mut store = TrustStore {
        schema: SCHEMA_TRUST_STORE.into(),
        pinned_engine_sha: Some("0".repeat(64)),
        leaf_signers: vec![],
        composers: vec![TrustedComposer {
            key_id: signer.key_id_hex(),
            algorithm: Some(SIG_ALG_HYBRID.into()),
            public_key_hex: hex_encode(&ed_pk),
            ml_dsa_65_public_key_hex: Some(hex_encode(&ml_pk)),
            allowed_releases: vec!["R4".into()],
            allowed_channels: vec!["spike".into(), "v1".into()],
            not_before: 1_700_000_000,
            not_after: 1_900_000_000,
            revoked: false,
        }],
        registry_signers: vec![],
        revoked_key_ids: vec![],
        sequence_state: std::collections::BTreeMap::new(),
    };
    let payload=serde_json::to_vec(&json!({
        "schema":SCHEMA_REGISTRY_SNAPSHOT,"snapshotRevision":2,"generatedAt":1750000000,
        "composerRevision":COMPOSER_REVISION,"pkgIds":["example.pkg.base"],
        "packages":[{"idIdx":0,"title":"Base","canonical":"urn:base","releases":["R4"],"latestIdx":0,"currentIdx":0}],
        "versions":[{"idIdx":0,"version":"1.0.0","channel":"published","release":"R4","status":"ok",
          "descSha":"1".repeat(64),"fileSha":"2".repeat(64),"fileSize":4096,"composeGraphSpans":[],"deps":[],"editionFamiliesMask":0}],
        "editions":[],"presets":[]
    })).unwrap();
    let digest = sha256_hex(&payload);
    let sig = signer
        .sign_detached(ROLE_REGISTRY_SNAPSHOT, &payload)
        .unwrap();
    assert_eq!(sig.len(), HYBRID_SIG_LEN);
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

#[test]
fn canonical_resolution_is_local_and_respects_versions() {
    use fhir_validator::{context::Context, package::Package, validator::advisor::Fetcher};
    let mut core = Package::default();
    core.info.version = "4.0.1".into();
    let mut context = Context::new(std::sync::Arc::new(core));
    let url = "https://forms.invalid/Questionnaire/intake";
    let fetcher = crate::PackFetcher::default();
    assert!(!fetcher.resolves(&context, url, "canonical").unwrap());
    for kind in ["uri", "url"] {
        assert!(fetcher.resolves(&context, url, kind).unwrap());
        assert!(
            !fetcher
                .resolves(
                    &context,
                    "http://terminology.hl7.org/NamingSystem/missing",
                    kind
                )
                .unwrap()
        );
        assert!(
            fetcher
                .resolves(&context, "http://hl7.org/fhir/w5", kind)
                .unwrap()
        );
        assert!(
            !fetcher
                .resolves(
                    &context,
                    "http://hl7.org/fhir/uv/example/Group/missing",
                    kind
                )
                .unwrap()
        );
    }
    context.add_resource(fhir_validator::json::parse(
        r#"{"resourceType":"Questionnaire","id":"intake","url":"https://forms.invalid/Questionnaire/intake","version":"1.0.0","status":"active"}"#,
    ).unwrap()).unwrap();
    assert!(fetcher.resolves(&context, url, "canonical").unwrap());
    assert!(
        !fetcher
            .resolves(&context, &format!("{url}|2.0.0"), "canonical")
            .unwrap()
    );
    assert!(fetcher.fetch_raw(url).is_err());
}

#[test]
fn partial_page_does_not_replace_a_stored_compose() {
    use fhirsmith_next::package_store::ValueSets;
    use std::collections::{HashMap, HashSet};
    let dir = std::env::temp_dir().join(format!("listed-page-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    let path = dir.join("test.sqlite");
    let db = Connection::open(&path).unwrap();
    db.execute_batch(
        r#"
        CREATE TABLE meta(key,value);
        INSERT INTO meta VALUES('vs_importer',4);
        CREATE TABLE value_set(row,file,defined,costly,contains_at,summary,extra,imports,
          include_systems,id,url,version,name,title,status,description,publisher,date);
        CREATE TABLE value_set_body(row,metadata,definition);
        CREATE TABLE edge(rid,seq,kind,target,path);
    "#,
    )
    .unwrap();
    for (id, defined, total) in [(1, true, 2), (2, false, 2), (3, true, 1)] {
        let meta = json!({"resourceType":"ValueSet","url":"urn:set","expansion":{"total":total}});
        db.execute("INSERT INTO value_set(row,file,defined,costly,contains_at,summary) VALUES(?,'set',?,0,0,0)", (id,defined)).unwrap();
        db.execute("INSERT INTO value_set_body VALUES(?,?,?)", (id,meta.to_string(),r#"{"resourceType":"ValueSet","url":"urn:set","compose":{"include":[{"system":"urn:codes"}]}}"#)).unwrap();
        db.execute(
            "INSERT INTO edge VALUES(?,0,'listedClause',?,'expansion.contains')",
            (id, r#"{"origin":2,"clause":0,"count":1,"skeleton":{}}"#),
        )
        .unwrap();
    }
    drop(db);
    let rows = ValueSets::open_leaf(
        &path,
        &HashSet::from([1, 2, 3]),
        &HashMap::from([(1, 1), (2, 2), (3, 3)]),
        |_| panic!("unexpected expansion read"),
    )
    .unwrap();
    assert_eq!(
        rows.iter()
            .map(|(_, idx)| idx.listed_header().is_some())
            .collect::<Vec<_>>(),
        [false, true, true]
    );
    assert_eq!(
        rows[0].1.resource_with_concepts()["compose"]["include"][0]["system"],
        "urn:codes"
    );
    drop(rows);
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn canonical_kind_matrix() {
    use fhir_validator::{context::Context, package::Package, validator::advisor::Fetcher};
    use std::sync::Arc;
    let mut core = Package::default();
    core.info.version = "4.0.1".into();
    let context = Context::new(Arc::new(core));
    for kind in [
        "ActivityDefinition",
        "CapabilityStatement",
        "ChargeItemDefinition",
        "CodeSystem",
        "CompartmentDefinition",
        "ConceptMap",
        "GraphDefinition",
        "ImplementationGuide",
        "Library",
        "Measure",
        "MessageDefinition",
        "OperationDefinition",
        "PlanDefinition",
        "Questionnaire",
        "SearchParameter",
        "StructureDefinition",
        "StructureMap",
        "TerminologyCapabilities",
        "TestScript",
        "ValueSet",
        "ViewDefinition",
        "NamingSystem",
        "AnyFutureKind",
    ] {
        let url = format!("https://forms.invalid/{kind}/item");
        {
            let mut index = crate::loader::Index::default();
            index.record(
                2,
                &GraphEntryRow {
                    rid: 7,
                    kind: kind.into(),
                    url: Some(url.clone()),
                    version: Some("1".into()),
                    content: None,
                    supplements: None,
                },
            );
            let fetcher = crate::PackFetcher(Arc::new(index));
            let resolves = |v: &str| fetcher.resolves(&context, v, "canonical").unwrap();
            assert!(!resolves(&format!("{url}|2")));
            assert!(!resolves(&format!("{url}-typo")));
            assert_eq!(resolves(&url), true);
            assert_eq!(resolves(&format!("{url}|1")), true);
        }
    }
}
