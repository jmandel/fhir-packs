use ed25519_dalek::{Signature, Signer, SigningKey, VerifyingKey};
use pack_trust::verify::sequence_state_key;
use pack_trust::{
    compute_merkle_tree, hex_decode_exact, hex_encode, key_id_from_pubkey, parse_strict_descriptor,
    sha256_bytes, sha256_hex, sign_payload, validate_strict_json, verify_chunk_proof,
    verify_composed_pack, verify_descriptor_bytes, DependencyEdge, FileCheck, GapEntry,
    LeafDescriptor, LockPolicy, MerkleInfo, PackLock, RouteRow, SequenceRecord, SlotEntry,
    SupplementEdge, TrustStore, TrustedComposer, TrustedLeafSigner, VerifyOptions,
    DEFAULT_CHUNK_BYTES, FORMAT_PKG_LEAF, FORMAT_TX_EDITION, MAX_DESCRIPTOR_BYTES, ROLE_DESCRIPTOR,
    ROLE_LOCK, SCHEMA_DESCRIPTOR, SCHEMA_LOCK, SCHEMA_TRUST_STORE,
};
use std::collections::BTreeMap;

fn test_keys() -> (SigningKey, SigningKey, TrustStore) {
    let leaf_seed = [0x11u8; 32];
    let comp_seed = [0x22u8; 32];
    let leaf_sk = SigningKey::from_bytes(&leaf_seed);
    let comp_sk = SigningKey::from_bytes(&comp_seed);

    let leaf_pk = leaf_sk.verifying_key().to_bytes();
    let comp_pk = comp_sk.verifying_key().to_bytes();
    let leaf_kid = hex_encode(&key_id_from_pubkey(&leaf_pk));
    let comp_kid = hex_encode(&key_id_from_pubkey(&comp_pk));

    let store = TrustStore {
        schema: SCHEMA_TRUST_STORE.into(),
        pinned_engine_sha: Some("0".repeat(64)),
        leaf_signers: vec![TrustedLeafSigner {
            key_id: leaf_kid,
            algorithm: None,
            public_key_hex: hex_encode(&leaf_pk),
            ml_dsa_65_public_key_hex: None,
            allowed_formats: vec![FORMAT_PKG_LEAF.into(), FORMAT_TX_EDITION.into()],
            allowed_ids: vec!["example.*".into()],
            allowed_systems: vec!["http://snomed.info/sct".into()],
            allowed_rights: vec!["test-fixture".into()],
            not_before: 1_700_000_000,
            not_after: 1_900_000_000,
            revoked: false,
        }],
        composers: vec![TrustedComposer {
            key_id: comp_kid,
            algorithm: None,
            public_key_hex: hex_encode(&comp_pk),
            ml_dsa_65_public_key_hex: None,
            allowed_releases: vec!["R4".into()],
            allowed_channels: vec!["spike".into()],
            not_before: 1_700_000_000,
            not_after: 1_900_000_000,
            revoked: false,
        }],
        registry_signers: vec![],
        revoked_key_ids: vec![],
        sequence_state: BTreeMap::new(),
    };
    (leaf_sk, comp_sk, store)
}

fn make_signed_fixture() -> (
    SigningKey,
    SigningKey,
    TrustStore,
    Vec<u8>,
    Vec<u8>,
    BTreeMap<String, (Vec<u8>, Vec<u8>)>,
    BTreeMap<String, Vec<u8>>,
) {
    let (leaf_sk, comp_sk, store) = test_keys();
    let leaf_kid = store.leaf_signers[0].key_id.clone();

    let file1 = b"SQLite format 3\0fake-leaf-1-payload".to_vec();
    let file1_sha = sha256_hex(&file1);
    let desc1 = LeafDescriptor {
        schema: SCHEMA_DESCRIPTOR.into(),
        format: FORMAT_PKG_LEAF.into(),
        identity: ["example.pkg.a".into(), "1.0.0".into()],
        release: "R4".into(),
        source_kind: "tree-v1".into(),
        source_sha: sha256_hex(b"src-a"),
        builder_sha: sha256_hex(b"builder-v1"),
        file_sha: file1_sha.clone(),
        bytes: file1.len() as u64,
        page_bytes: 4096,
        capabilities: vec!["fhir-pkg-leaf/v1".into()],
        rights: "test-fixture".into(),
        merkle: None,
    };
    let desc1_bytes = serde_json::to_vec(&desc1).unwrap();
    let desc1_sha = sha256_hex(&desc1_bytes);
    let desc1_sig = sign_payload(&leaf_sk, ROLE_DESCRIPTOR, &desc1_bytes)
        .unwrap()
        .to_vec();

    let ed_file = b"SQLite format 3\0fake-edition".to_vec();
    let ed_sha = sha256_hex(&ed_file);
    let desc2 = LeafDescriptor {
        schema: SCHEMA_DESCRIPTOR.into(),
        format: FORMAT_TX_EDITION.into(),
        identity: [
            "http://snomed.info/sct".into(),
            "http://snomed.info/sct/731000124108/version/20250901".into(),
        ],
        release: "R4".into(),
        source_kind: "edition-file-v1".into(),
        source_sha: ed_sha.clone(),
        builder_sha: sha256_hex(b"builder-v1"),
        file_sha: ed_sha,
        bytes: ed_file.len() as u64,
        page_bytes: 4096,
        capabilities: vec!["tx-terminology/1".into()],
        rights: "test-fixture".into(),
        merkle: None,
    };
    let desc2_bytes = serde_json::to_vec(&desc2).unwrap();
    let desc2_sha = sha256_hex(&desc2_bytes);
    let desc2_sig = sign_payload(&leaf_sk, ROLE_DESCRIPTOR, &desc2_bytes)
        .unwrap()
        .to_vec();

    let lock = PackLock {
        schema: SCHEMA_LOCK.into(),
        abi: 2,
        engine_sha: "0".repeat(64),
        release: "R4".into(),
        channel: "spike".into(),
        sequence: 5,
        issued_at: 1_750_000_000,
        expires_at: 1_850_000_000,
        roots: vec![1],
        slots: vec![
            SlotEntry {
                slot: 1,
                descriptor_sha: desc1_sha.clone(),
                signer_key_id: leaf_kid.clone(),
                required: true,
                master: true,
                selected_rids: vec![1, 2],
            },
            SlotEntry {
                slot: 2,
                descriptor_sha: desc2_sha.clone(),
                signer_key_id: leaf_kid,
                required: false,
                master: false,
                selected_rids: vec![],
            },
        ],
        dependencies: vec![DependencyEdge {
            from_slot: 1,
            requested: "http://snomed.info/sct".into(),
            to_slot: 2,
        }],
        routes: vec![RouteRow {
            scope: 0,
            kind: "StructureDefinition".into(),
            url: "http://example.org/StructureDefinition/a".into(),
            version: None,
            slot: 1,
            rid: 1,
        }],
        supplements: vec![SupplementEdge {
            base_slot: 1,
            base_rid: 1,
            layer_slot: 1,
            layer_rid: 2,
        }],
        policy: LockPolicy {
            language: "en".into(),
            timezone: "UTC".into(),
            strict: true,
            registry_epoch: "2026-12-24".into(),
            system_defaults: vec![(
                "http://snomed.info/sct".into(),
                "http://snomed.info/sct/731000124108/version/20250901".into(),
                2,
            )],
            parameters: vec![("displayLanguage".into(), "en".into())],
        },
        gaps: vec![GapEntry {
            scope: 1,
            rid: 1,
            path: "Patient.code".into(),
            target: "http://example.org/ValueSet/missing".into(),
            reason: "unresolved".into(),
        }],
    };
    let lock_bytes = serde_json::to_vec(&lock).unwrap();
    let lock_sig = sign_payload(&comp_sk, ROLE_LOCK, &lock_bytes)
        .unwrap()
        .to_vec();

    let mut descs = BTreeMap::new();
    descs.insert(desc1_sha, (desc1_bytes, desc1_sig));
    descs.insert(desc2_sha, (desc2_bytes, desc2_sig));

    let mut files = BTreeMap::new();
    files.insert(file1_sha, file1);
    // Intentionally omit optional edition file2 to test absent-optional handling!

    (leaf_sk, comp_sk, store, lock_bytes, lock_sig, descs, files)
}

/// Official RFC 8032 §7.1 Ed25519 Test Vectors (TEST 1, TEST 2, TEST 3).
#[test]
fn rfc8032_test_vectors() {
    struct VecCase {
        sk_hex: &'static str,
        pk_hex: &'static str,
        msg_hex: &'static str,
        sig_hex: &'static str,
    }
    let cases = [
        // RFC 8032 §7.1 TEST 1 (empty message)
        VecCase {
            sk_hex: "9d61b19deffd5a60ba844af492ec2cc44449c5697b326919703bac031cae7f60",
            pk_hex: "d75a980182b10ab7d54bfed3c964073a0ee172f3daa62325af021a68f707511a",
            msg_hex: "",
            sig_hex: "e5564300c360ac729086e2cc806e828a84877f1eb8e5d974d873e065224901555fb8821590a33bacc61e39701cf9b46bd25bf5f0595bbe24655141438e7a100b",
        },
        // RFC 8032 §7.1 TEST 2 (1-byte message 0x72)
        VecCase {
            sk_hex: "4ccd089b28ff96da9db6c346ec114e0f5b8a319f35aba624da8cf6ed4fb8a6fb",
            pk_hex: "3d4017c3e843895a92b70aa74d1b7ebc9c982ccf2ec4968cc0cd55f12af4660c",
            msg_hex: "72",
            sig_hex: "92a009a9f0d4cab8720e820b5f642540a2b27b5416503f8fb3762223ebdb69da085ac1e43e15996e458f3613d0f11d8c387b2eaeb4302aeeb00d291612bb0c00",
        },
        // RFC 8032 §7.1 TEST 3 (2-byte message 0xaf82)
        VecCase {
            sk_hex: "c5aa8df43f9f837bedb7442f31dcb7b166d38535076f094b85ce3a2e0b4458f7",
            pk_hex: "fc51cd8e6218a1a38da47ed00230f0580816ed13ba3303ac5deb911548908025",
            msg_hex: "af82",
            sig_hex: "6291d657deec24024827e69c3abe01a30ce548a284743a445e3680d7db5ac3ac18ff9b538d16f290ae67f760984dc6594a7c15e9716ed28dc027beceea1ec40a",
        },
    ];
    for c in cases {
        let sk_bytes = hex_decode_exact::<32>(c.sk_hex).unwrap();
        let pk_expected = hex_decode_exact::<32>(c.pk_hex).unwrap();
        let sig_expected = hex_decode_exact::<64>(c.sig_hex).unwrap();
        let msg: Vec<u8> = (0..c.msg_hex.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(&c.msg_hex[i..i + 2], 16).unwrap())
            .collect();

        let sk = SigningKey::from_bytes(&sk_bytes);
        assert_eq!(sk.verifying_key().to_bytes(), pk_expected);
        let sig: Signature = sk.sign(&msg);
        assert_eq!(sig.to_bytes(), sig_expected);

        let vk = VerifyingKey::from_bytes(&pk_expected).unwrap();
        vk.verify_strict(&msg, &sig).unwrap();
    }
}

#[test]
fn roundtrip_composed_pack_with_absent_optional_edition() {
    let (_lsk, _csk, store, lock_bytes, lock_sig, descs, files) = make_signed_fixture();
    let opts = VerifyOptions {
        now_epoch: Some(1_800_000_000),
        check_engine_sha: true,
    };
    let report = verify_composed_pack(
        &lock_bytes,
        &lock_sig,
        |sha| Ok(descs[sha].clone()),
        |desc| {
            Ok(match files.get(&desc.file_sha) {
                Some(b) => FileCheck::Present {
                    bytes: b.len() as u64,
                    sha256_hex: sha256_hex(b),
                },
                None => FileCheck::Absent,
            })
        },
        &store,
        opts,
    )
    .expect("valid composed pack must verify");

    assert!(report.ok);
    assert_eq!(report.missing_optional_slots, vec![2]);
    assert_eq!(report.slots.len(), 2);
    assert!(report.slots[0].present);
    assert!(!report.slots[1].present);
}

#[test]
fn rejects_mutated_byte_and_wrong_role_and_reordered_json() {
    let (lsk, csk, store, lock_bytes, lock_sig, descs, files) = make_signed_fixture();
    let opts = VerifyOptions {
        now_epoch: Some(1_800_000_000),
        check_engine_sha: true,
    };

    // 1. Mutated byte in lock
    let mut bad_lock = lock_bytes.clone();
    bad_lock[10] ^= 0x01;
    let err = verify_composed_pack(
        &bad_lock,
        &lock_sig,
        |sha| Ok(descs[sha].clone()),
        |_| Ok(FileCheck::Absent),
        &store,
        opts,
    )
    .unwrap_err();
    assert_eq!(err.code, "SIGNATURE_INVALID");

    // 2. Wrong role: lock signed with ROLE_DESCRIPTOR (1) instead of ROLE_LOCK (2)
    let wrong_role_sig = sign_payload(&csk, ROLE_DESCRIPTOR, &lock_bytes)
        .unwrap()
        .to_vec();
    let err = verify_composed_pack(
        &lock_bytes,
        &wrong_role_sig,
        |sha| Ok(descs[sha].clone()),
        |_| Ok(FileCheck::Absent),
        &store,
        opts,
    )
    .unwrap_err();
    assert_eq!(err.code, "SIGNATURE_INVALID");

    // 3. Reordered unsigned JSON (same logical content, pretty-printed/reordered -> must fail signature)
    let val: serde_json::Value = serde_json::from_slice(&lock_bytes).unwrap();
    let reordered = serde_json::to_vec_pretty(&val).unwrap();
    assert_ne!(reordered, lock_bytes);
    let err = verify_composed_pack(
        &reordered,
        &lock_sig,
        |sha| Ok(descs[sha].clone()),
        |_| Ok(FileCheck::Absent),
        &store,
        opts,
    )
    .unwrap_err();
    assert_eq!(err.code, "SIGNATURE_INVALID");

    // 4. Mutated CAS file byte
    let err = verify_composed_pack(
        &lock_bytes,
        &lock_sig,
        |sha| Ok(descs[sha].clone()),
        |desc| {
            Ok(match files.get(&desc.file_sha) {
                Some(b) => {
                    let mut m = b.clone();
                    m[0] ^= 0xFF;
                    FileCheck::Present {
                        bytes: m.len() as u64,
                        sha256_hex: sha256_hex(&m),
                    }
                }
                None => FileCheck::Absent,
            })
        },
        &store,
        opts,
    )
    .unwrap_err();
    assert_eq!(err.code, "FILE_SHA_MISMATCH");

    // 5. Missing required slot
    let err = verify_composed_pack(
        &lock_bytes,
        &lock_sig,
        |sha| Ok(descs[sha].clone()),
        |_| Ok(FileCheck::Absent),
        &store,
        opts,
    )
    .unwrap_err();
    assert_eq!(err.code, "MISSING_REQUIRED_SLOT");

    // 6. Descriptor signed with wrong role (ROLE_LOCK)
    let (d_bytes, _) = descs.values().next().unwrap();
    let bad_d_sig = sign_payload(&lsk, ROLE_LOCK, d_bytes).unwrap();
    let err = verify_descriptor_bytes(d_bytes, &bad_d_sig, None, None, &store, opts).unwrap_err();
    assert_eq!(err.code, "SIGNATURE_INVALID");
}

#[test]
fn rejects_stale_sequence_and_unauthorized_scope() {
    let (_lsk, _csk, mut store, lock_bytes, lock_sig, descs, files) = make_signed_fixture();
    let opts = VerifyOptions {
        now_epoch: Some(1_800_000_000),
        check_engine_sha: true,
    };

    let key = sequence_state_key(
        &store.composers[0].key_id,
        "spike",
        &[["example.pkg.a".into(), "1.0.0".into()]],
    );

    // 1. Stale sequence (stored watermark = 6 > lock.sequence = 5)
    store.sequence_state.insert(
        key.clone(),
        SequenceRecord {
            sequence: 6,
            lock_sha: "a".repeat(64),
        },
    );
    let err = verify_composed_pack(
        &lock_bytes,
        &lock_sig,
        |sha| Ok(descs[sha].clone()),
        |desc| {
            Ok(match files.get(&desc.file_sha) {
                Some(b) => FileCheck::Present {
                    bytes: b.len() as u64,
                    sha256_hex: sha256_hex(b),
                },
                None => FileCheck::Absent,
            })
        },
        &store,
        opts,
    )
    .unwrap_err();
    assert_eq!(err.code, "STALE_SEQUENCE");

    // 2. Same sequence with different digest -> CONFLICTING_SEQUENCE
    store.sequence_state.insert(
        key,
        SequenceRecord {
            sequence: 5,
            lock_sha: "b".repeat(64),
        },
    );
    let err = verify_composed_pack(
        &lock_bytes,
        &lock_sig,
        |sha| Ok(descs[sha].clone()),
        |desc| {
            Ok(match files.get(&desc.file_sha) {
                Some(b) => FileCheck::Present {
                    bytes: b.len() as u64,
                    sha256_hex: sha256_hex(b),
                },
                None => FileCheck::Absent,
            })
        },
        &store,
        opts,
    )
    .unwrap_err();
    assert_eq!(err.code, "CONFLICTING_SEQUENCE");

    // 3. Unauthorized key scope (leaf signer restricted to `other.*`)
    store.sequence_state.clear();
    store.leaf_signers[0].allowed_ids = vec!["other.*".into()];
    let err = verify_composed_pack(
        &lock_bytes,
        &lock_sig,
        |sha| Ok(descs[sha].clone()),
        |_| Ok(FileCheck::Absent),
        &store,
        opts,
    )
    .unwrap_err();
    assert_eq!(err.code, "UNAUTHORIZED_SCOPE");
}

#[test]
fn strict_json_rejects_duplicate_keys_floats_negatives_bom_trailing() {
    // Duplicate top-level key
    let dup1 = br#"{"a":1,"a":2}"#;
    assert_eq!(
        validate_strict_json(dup1, MAX_DESCRIPTOR_BYTES, true)
            .unwrap_err()
            .code,
        "DUPLICATE_KEY"
    );
    // Duplicate nested key
    let dup2 = br#"{"outer":{"x":1,"y":[{"k":1,"k":2}]}}"#;
    assert_eq!(
        validate_strict_json(dup2, MAX_DESCRIPTOR_BYTES, true)
            .unwrap_err()
            .code,
        "DUPLICATE_KEY"
    );
    // Float forbidden
    let flt = br#"{"bytes":12.5}"#;
    assert_eq!(
        validate_strict_json(flt, MAX_DESCRIPTOR_BYTES, true)
            .unwrap_err()
            .code,
        "FLOAT_FORBIDDEN"
    );
    // Negative forbidden
    let neg = br#"{"bytes":-1}"#;
    assert_eq!(
        validate_strict_json(neg, MAX_DESCRIPTOR_BYTES, true)
            .unwrap_err()
            .code,
        "NEGATIVE_NUMBER"
    );
    // UTF-8 BOM forbidden
    let bom = b"\xEF\xBB\xBF{\"a\":1}";
    assert_eq!(
        validate_strict_json(bom, MAX_DESCRIPTOR_BYTES, true)
            .unwrap_err()
            .code,
        "BOM_FORBIDDEN"
    );
    // Trailing data forbidden
    let trail = br#"{"a":1} extra"#;
    assert_eq!(
        validate_strict_json(trail, MAX_DESCRIPTOR_BYTES, true)
            .unwrap_err()
            .code,
        "TRAILING_DATA"
    );
    // Unknown field rejected by serde deny_unknown_fields
    let unknown = format!(
        r#"{{"schema":"fhir-leaf-descriptor/1","format":"fhir-pkg-leaf/v1","identity":["a","1"],"release":"R4","sourceKind":"tree-v1","sourceSha":"{}","builderSha":"{}","fileSha":"{}","bytes":10,"pageBytes":4096,"capabilities":[],"rights":"x","merkle":null,"evil":1}}"#,
        "a".repeat(64),
        "b".repeat(64),
        "c".repeat(64),
    );
    assert_eq!(
        parse_strict_descriptor(unknown.as_bytes())
            .unwrap_err()
            .code,
        "DESCRIPTOR_SCHEMA"
    );
}

#[test]
fn blake3_tree_v1_single_even_odd_and_tamper() {
    for &(size, chunk_bytes) in &[
        (100usize, DEFAULT_CHUNK_BYTES),
        (32_768 * 5 + 1234, pack_trust::LEAF_CHUNK_BYTES),
        (65_536 * 4, 65_536u32),
        (131_072 * 5 + 777, DEFAULT_CHUNK_BYTES),
    ] {
        let data: Vec<u8> = (0..size).map(|i| ((i * 31 + 7) & 0xFF) as u8).collect();
        let file_sha = sha256_bytes(&data);
        let tree = compute_merkle_tree(&data, &file_sha, chunk_bytes).unwrap();
        let root = tree.root();

        for idx in 0..tree.leaf_count() as u64 {
            let start = (idx as usize) * (chunk_bytes as usize);
            let end = (start + chunk_bytes as usize).min(data.len());
            let proof = tree.proof(idx).unwrap();
            verify_chunk_proof(
                &file_sha,
                data.len() as u64,
                chunk_bytes,
                &root,
                idx,
                &data[start..end],
                &proof,
            )
            .unwrap();

            // Tampering 1 byte of chunk must fail
            let mut bad = data[start..end].to_vec();
            bad[0] ^= 0x01;
            let err = verify_chunk_proof(
                &file_sha,
                data.len() as u64,
                chunk_bytes,
                &root,
                idx,
                &bad,
                &proof,
            )
            .unwrap_err();
            assert!(
                matches!(
                    err.code.as_str(),
                    "MERKLE_ROOT_MISMATCH" | "ODD_SIBLING_MISMATCH"
                ),
                "unexpected error code: {}",
                err.code
            );
        }

        // Verify `.b3tree` flat leaf-hash table encode + decode + root verification + tamper rejection
        let b3 = pack_trust::encode_b3tree(&tree.levels[0]);
        assert_eq!(b3.len(), tree.leaf_count() * 32);
        let decoded =
            pack_trust::decode_and_verify_b3tree(&b3, data.len() as u64, chunk_bytes, &root)
                .unwrap();
        assert_eq!(decoded, tree.levels[0]);

        let mut bad_b3 = b3.clone();
        bad_b3[0] ^= 0x80;
        assert_eq!(
            pack_trust::decode_and_verify_b3tree(&bad_b3, data.len() as u64, chunk_bytes, &root)
                .unwrap_err()
                .code,
            "B3TREE_ROOT_MISMATCH"
        );
        assert_eq!(
            pack_trust::decode_and_verify_b3tree(
                &b3[..b3.len() - 1],
                data.len() as u64,
                chunk_bytes,
                &root
            )
            .unwrap_err()
            .code,
            "B3TREE_LENGTH_MISMATCH"
        );

        // Verify MerkleInfo serializes properly
        let info = MerkleInfo {
            algorithm: "blake3-tree-v1".into(),
            chunk_bytes,
            root: hex_encode(&root),
        };
        let _ = serde_json::to_vec(&info).unwrap();
    }
}

#[test]
fn registry_head_and_snapshot_verification_and_negatives() {
    use pack_trust::{
        sign_registry_head_envelope, verify_registry_head_bytes, verify_registry_snapshot_bytes,
        RegistryEditionRow, RegistryHeadEnvelope, RegistryHeadPayload, RegistryHeadVerifyOptions,
        RegistryPackageRow, RegistryPreset, RegistrySnapshot, RegistryVersionRow,
        ROLE_REGISTRY_HEAD, ROLE_REGISTRY_SNAPSHOT, SCHEMA_REGISTRY_HEAD, SCHEMA_REGISTRY_SNAPSHOT,
    };

    let (_leaf_sk, comp_sk, mut store) = test_keys();

    let snap = RegistrySnapshot {
        schema: SCHEMA_REGISTRY_SNAPSHOT.into(),
        snapshot_revision: 1,
        generated_at: 1_750_000_000,
        composer_revision: 1,
        pkg_ids: vec!["hl7.fhir.r4.core".into(), "hl7.fhir.us.core".into()],
        packages: vec![
            RegistryPackageRow {
                id_idx: 0,
                title: "FHIR R4 Core".into(),
                canonical: "http://hl7.org/fhir".into(),
                releases: vec!["R4".into()],
                latest_idx: Some(0),
                current_idx: None,
            },
            RegistryPackageRow {
                id_idx: 1,
                title: "US Core".into(),
                canonical: "http://hl7.org/fhir/us/core".into(),
                releases: vec!["R4".into()],
                latest_idx: Some(1),
                current_idx: None,
            },
        ],
        versions: vec![
            RegistryVersionRow {
                id_idx: 0,
                version: "4.0.1".into(),
                channel: "stable".into(),
                build_id: None,
                release: "R4".into(),
                status: "ok".into(),
                desc_sha: Some("a".repeat(64)),
                file_sha: Some("b".repeat(64)),
                file_size: Some(12345),
                compose_graph_spans: vec![[0, 32768]],
                deps: vec![],
                external_systems: vec![],
                published_at: Some(1_700_000_000),
                failure_reason: None,
                ready: None,
                unresolvable_reason: None,
            },
            RegistryVersionRow {
                id_idx: 1,
                version: "8.0.1".into(),
                channel: "stable".into(),
                build_id: None,
                release: "R4".into(),
                status: "ok".into(),
                desc_sha: Some("c".repeat(64)),
                file_sha: Some("d".repeat(64)),
                file_size: Some(67890),
                compose_graph_spans: vec![[0, 32768]],
                deps: vec![["hl7.fhir.r4.core".into(), "4.0.1".into()]],
                external_systems: vec![],
                published_at: Some(1_750_000_000),
                failure_reason: None,
                ready: None,
                unresolvable_reason: None,
            },
        ],
        editions: vec![RegistryEditionRow {
            compact: None,
            key: "sct-us".into(),
            system: "http://snomed.info/sct".into(),
            version: "http://snomed.info/sct/731000124108/version/20250901".into(),
            edition_id: "731000124108".into(),
            release: "R4".into(),
            desc_sha: "e".repeat(64),
            file_sha: "f".repeat(64),
            file_size: 948_609_024,
            chunk_bytes: 131_072,
            availability: "available".into(),
            default_rank: Some(1),
            aliases: vec!["sct".into(), "snomed-us".into()],
        }],
        presets: vec![RegistryPreset {
            id: "us-core".into(),
            label: "US Core 8.0.1".into(),
            roots: vec!["hl7.fhir.us.core#8.0.1".into()],
            release: "R4".into(),
            default_editions: vec!["sct-us".into()],
            description: "US Core Implementation Guide".into(),
        }],
    };
    let snap_bytes = serde_json::to_vec(&snap).unwrap();
    let snap_sha = sha256_hex(&snap_bytes);
    let snap_sig = sign_payload(&comp_sk, ROLE_REGISTRY_SNAPSHOT, &snap_bytes).unwrap();

    // 1. Happy path snapshot verification (via composers fallback)
    let parsed_snap =
        verify_registry_snapshot_bytes(&snap_bytes, &snap_sig, &snap_sha, &store).unwrap();
    assert_eq!(parsed_snap, snap);

    // 2. Wrong role on snapshot sig -> rejected
    let wrong_role_sig = sign_payload(&comp_sk, ROLE_LOCK, &snap_bytes).unwrap();
    assert_eq!(
        verify_registry_snapshot_bytes(&snap_bytes, &wrong_role_sig, &snap_sha, &store)
            .unwrap_err()
            .code,
        "SIGNATURE_INVALID"
    );

    // 3. Wrong expected SHA on snapshot -> rejected
    assert_eq!(
        verify_registry_snapshot_bytes(&snap_bytes, &snap_sig, &"0".repeat(64), &store)
            .unwrap_err()
            .code,
        "SNAPSHOT_SHA_MISMATCH"
    );

    // 4. Registry head envelope happy path
    let head = RegistryHeadPayload {
        schema: SCHEMA_REGISTRY_HEAD.into(),
        channel: "spike".into(),
        sequence: 5,
        issued_at: 1_750_000_000,
        expires_at: 1_850_000_000,
        snapshot_sha: snap_sha.clone(),
        engine_sha: "0".repeat(64),
        abi: 2,
        composer_revision: 1,
        trust_epoch: "2026-12-24".into(),
        minimum_host_revision: 1,
    };
    let head_env_bytes = sign_registry_head_envelope(&head, &comp_sk).unwrap();
    let opts = RegistryHeadVerifyOptions {
        expected_channel: Some("spike".into()),
        min_sequence: Some(5),
        now_epoch: Some(1_760_000_000),
        check_engine_sha: true,
    };
    let verified = verify_registry_head_bytes(&head_env_bytes, &store, &opts).unwrap();
    assert_eq!(verified, head);

    // 5. Also verifies when signerKeyId is omitted from envelope (auto-scans trusted pool)
    let mut env_no_kid: RegistryHeadEnvelope = serde_json::from_slice(&head_env_bytes).unwrap();
    env_no_kid.signer_key_id = None;
    let env_no_kid_bytes = serde_json::to_vec(&env_no_kid).unwrap();
    let verified_no_kid = verify_registry_head_bytes(&env_no_kid_bytes, &store, &opts).unwrap();
    assert_eq!(verified_no_kid, head);

    // 6. Negative: stale sequence
    let mut stale_opts = opts.clone();
    stale_opts.min_sequence = Some(6);
    assert_eq!(
        verify_registry_head_bytes(&head_env_bytes, &store, &stale_opts)
            .unwrap_err()
            .code,
        "STALE_SEQUENCE"
    );

    // 7. Negative: expired head
    let mut exp_opts = opts.clone();
    exp_opts.now_epoch = Some(1_860_000_000);
    assert_eq!(
        verify_registry_head_bytes(&head_env_bytes, &store, &exp_opts)
            .unwrap_err()
            .code,
        "EXPIRED"
    );

    // 8. Negative: wrong channel
    let mut ch_opts = opts.clone();
    ch_opts.expected_channel = Some("stable".into());
    assert_eq!(
        verify_registry_head_bytes(&head_env_bytes, &store, &ch_opts)
            .unwrap_err()
            .code,
        "CHANNEL_MISMATCH"
    );

    // 9. Negative: duplicate JSON key in envelope
    let dup_env = format!(
        r#"{{"schema":"{SCHEMA_REGISTRY_HEAD}","schema":"{SCHEMA_REGISTRY_HEAD}","payloadB64":"e30=","sigB64":"{}"}}"#,
        "A".repeat(86)
    );
    assert_eq!(
        verify_registry_head_bytes(dup_env.as_bytes(), &store, &opts)
            .unwrap_err()
            .code,
        "DUPLICATE_KEY"
    );

    // 10. Dedicated registrySigners key overrides composers fallback
    let reg_sk = SigningKey::from_bytes(&[0x33u8; 32]);
    let reg_pk = reg_sk.verifying_key().to_bytes();
    let reg_kid = hex_encode(&key_id_from_pubkey(&reg_pk));
    store.registry_signers = vec![TrustedComposer {
        key_id: reg_kid,
        algorithm: None,
        public_key_hex: hex_encode(&reg_pk),
        ml_dsa_65_public_key_hex: None,
        allowed_releases: vec!["R4".into()],
        allowed_channels: vec!["spike".into()],
        not_before: 1_700_000_000,
        not_after: 1_900_000_000,
        revoked: false,
    }];
    // Old composer-signed head is now rejected when dedicated registry_signers is configured
    assert_eq!(
        verify_registry_head_bytes(&head_env_bytes, &store, &opts)
            .unwrap_err()
            .code,
        "UNTRUSTED_REGISTRY_SIGNER"
    );
    // Dedicated registry-signer-signed head succeeds!
    let reg_head_bytes = sign_registry_head_envelope(&head, &reg_sk).unwrap();
    assert_eq!(
        verify_registry_head_bytes(&reg_head_bytes, &store, &opts).unwrap(),
        head
    );
    let _ = ROLE_REGISTRY_HEAD;
}

#[test]
fn hybrid_ed25519_mldsa65_roundtrip_and_adversarial_tests() {
    use pack_trust::{
        key_id_from_hybrid_pubkeys, sign_registry_head_envelope_hybrid, verify_lock_bytes,
        verify_registry_head_bytes, verify_registry_snapshot_bytes, HybridSigningKey,
        RegistryHeadEnvelope, RegistryHeadPayload, RegistryHeadVerifyOptions, RegistryPackageRow,
        RegistrySnapshot, RegistryVersionRow, ED25519_PK_LEN, ED25519_SIG_LEN, HYBRID_RAW_SIG_LEN,
        HYBRID_SIG_LEN, MLDSA65_PK_LEN, ROLE_REGISTRY_SNAPSHOT, SCHEMA_REGISTRY_HEAD,
        SCHEMA_REGISTRY_SNAPSHOT, SIG_ALG_HYBRID, SIG_LEN,
    };

    let leaf_seed = [0x41u8; 64];
    let comp_seed = [0x42u8; 64];
    let leaf_hk = HybridSigningKey::from_seed_64(&leaf_seed);
    let comp_hk = HybridSigningKey::from_seed_64(&comp_seed);

    let (leaf_ed_pk, leaf_ml_pk) = leaf_hk.verifying_keys();
    let (comp_ed_pk, comp_ml_pk) = comp_hk.verifying_keys();
    assert_eq!(leaf_ed_pk.len(), ED25519_PK_LEN);
    assert_eq!(leaf_ml_pk.len(), MLDSA65_PK_LEN);
    assert_eq!(
        leaf_hk.key_id(),
        key_id_from_hybrid_pubkeys(&leaf_ed_pk, &leaf_ml_pk)
    );

    let store = TrustStore {
        schema: SCHEMA_TRUST_STORE.into(),
        pinned_engine_sha: Some("0".repeat(64)),
        leaf_signers: vec![TrustedLeafSigner {
            key_id: leaf_hk.key_id_hex(),
            algorithm: Some(SIG_ALG_HYBRID.into()),
            public_key_hex: hex_encode(&leaf_ed_pk),
            ml_dsa_65_public_key_hex: Some(hex_encode(&leaf_ml_pk)),
            allowed_formats: vec![FORMAT_PKG_LEAF.into(), FORMAT_TX_EDITION.into()],
            allowed_ids: vec!["example.*".into()],
            allowed_systems: vec!["*".into()],
            allowed_rights: vec!["test-fixture".into()],
            not_before: 1_700_000_000,
            not_after: 1_900_000_000,
            revoked: false,
        }],
        composers: vec![TrustedComposer {
            key_id: comp_hk.key_id_hex(),
            algorithm: Some(SIG_ALG_HYBRID.into()),
            public_key_hex: hex_encode(&comp_ed_pk),
            ml_dsa_65_public_key_hex: Some(hex_encode(&comp_ml_pk)),
            allowed_releases: vec!["R4".into()],
            allowed_channels: vec!["v1".into()],
            not_before: 1_700_000_000,
            not_after: 1_900_000_000,
            revoked: false,
        }],
        registry_signers: vec![],
        revoked_key_ids: vec![],
        sequence_state: BTreeMap::new(),
    };

    // Verify JSON serialization uses exact field names `algorithm` and `mlDsa65PublicKeyHex`
    let ts_json = serde_json::to_string(&store).unwrap();
    assert!(ts_json.contains("\"algorithm\":\"ed25519+ml-dsa-65\""));
    assert!(ts_json.contains("\"mlDsa65PublicKeyHex\":\""));

    // 1. Descriptor (ROLE_DESCRIPTOR = 1)
    let file_bytes = b"SQLite format 3\0hybrid-leaf-payload".to_vec();
    let desc = LeafDescriptor {
        schema: SCHEMA_DESCRIPTOR.into(),
        format: FORMAT_PKG_LEAF.into(),
        identity: ["example.pq.pkg".into(), "1.0.0".into()],
        release: "R4".into(),
        source_kind: "tree-v1".into(),
        source_sha: sha256_hex(b"pq-src"),
        builder_sha: sha256_hex(b"builder-v3"),
        file_sha: sha256_hex(&file_bytes),
        bytes: file_bytes.len() as u64,
        page_bytes: 4096,
        capabilities: vec![FORMAT_PKG_LEAF.into()],
        rights: "test-fixture".into(),
        merkle: None,
    };
    let desc_bytes = serde_json::to_vec(&desc).unwrap();
    let desc_sha = sha256_hex(&desc_bytes);
    let desc_sig = leaf_hk.sign_detached(ROLE_DESCRIPTOR, &desc_bytes).unwrap();
    assert_eq!(desc_sig.len(), HYBRID_SIG_LEN);
    // Deterministic signing check
    assert_eq!(
        desc_sig,
        leaf_hk.sign_detached(ROLE_DESCRIPTOR, &desc_bytes).unwrap()
    );

    let (parsed_desc, got_sha, got_kid) = verify_descriptor_bytes(
        &desc_bytes,
        &desc_sig,
        Some(&desc_sha),
        Some(&leaf_hk.key_id_hex()),
        &store,
        VerifyOptions::default(),
    )
    .unwrap();
    assert_eq!(parsed_desc, desc);
    assert_eq!(got_sha, desc_sha);
    assert_eq!(got_kid, leaf_hk.key_id_hex());

    // Adversarial A: Flip 1 bit in Ed25519 half -> MUST FAIL even though ML-DSA-65 is valid!
    let mut bad_ed = desc_sig.clone();
    bad_ed[32] ^= 0x01;
    assert_eq!(
        verify_descriptor_bytes(
            &desc_bytes,
            &bad_ed,
            Some(&desc_sha),
            None,
            &store,
            VerifyOptions::default(),
        )
        .unwrap_err()
        .code,
        "SIGNATURE_INVALID"
    );

    // Adversarial B: Flip 1 bit in ML-DSA-65 half -> MUST FAIL even though Ed25519 is valid!
    let mut bad_ml = desc_sig.clone();
    bad_ml[32 + ED25519_SIG_LEN + 100] ^= 0x01;
    assert_eq!(
        verify_descriptor_bytes(
            &desc_bytes,
            &bad_ml,
            Some(&desc_sha),
            None,
            &store,
            VerifyOptions::default(),
        )
        .unwrap_err()
        .code,
        "SIGNATURE_INVALID"
    );

    // Adversarial C: Present a 96-byte classical-only .sig with the hybrid keyId prefix -> MUST FAIL!
    let mut classical_downgrade = Vec::with_capacity(SIG_LEN);
    classical_downgrade.extend_from_slice(&desc_sig[..32]);
    classical_downgrade.extend_from_slice(&desc_sig[32..32 + ED25519_SIG_LEN]);
    assert_eq!(classical_downgrade.len(), SIG_LEN);
    assert_eq!(
        verify_descriptor_bytes(
            &desc_bytes,
            &classical_downgrade,
            Some(&desc_sha),
            None,
            &store,
            VerifyOptions::default(),
        )
        .unwrap_err()
        .code,
        "SIGNATURE_INVALID"
    );

    // 2. Lock (ROLE_LOCK = 2)
    let lock = PackLock {
        schema: SCHEMA_LOCK.into(),
        abi: 2,
        engine_sha: "0".repeat(64),
        release: "R4".into(),
        channel: "v1".into(),
        sequence: 1,
        issued_at: 1_750_000_000,
        expires_at: 1_850_000_000,
        roots: vec![1],
        slots: vec![SlotEntry {
            slot: 1,
            descriptor_sha: desc_sha.clone(),
            signer_key_id: leaf_hk.key_id_hex(),
            required: true,
            master: false,
            selected_rids: vec![1],
        }],
        dependencies: vec![],
        routes: vec![],
        supplements: vec![],
        policy: LockPolicy {
            language: "en".into(),
            timezone: "UTC".into(),
            strict: true,
            registry_epoch: "2026-12-24".into(),
            system_defaults: vec![],
            parameters: vec![],
        },
        gaps: vec![],
    };
    let lock_bytes = serde_json::to_vec(&lock).unwrap();
    let lock_sig = comp_hk.sign_detached(ROLE_LOCK, &lock_bytes).unwrap();
    assert_eq!(lock_sig.len(), HYBRID_SIG_LEN);
    let (vlock, _, vkid) =
        verify_lock_bytes(&lock_bytes, &lock_sig, &store, VerifyOptions::default()).unwrap();
    assert_eq!(vlock, lock);
    assert_eq!(vkid, comp_hk.key_id_hex());

    // 3. Registry Snapshot (ROLE_REGISTRY_SNAPSHOT = 4)
    let snap = RegistrySnapshot {
        schema: SCHEMA_REGISTRY_SNAPSHOT.into(),
        snapshot_revision: 1,
        generated_at: 1_750_000_000,
        composer_revision: 1,
        pkg_ids: vec!["example.pq.pkg".into()],
        packages: vec![RegistryPackageRow {
            id_idx: 0,
            title: "PQ Test".into(),
            canonical: "http://example.org/pq".into(),
            releases: vec!["R4".into()],
            latest_idx: Some(0),
            current_idx: None,
        }],
        versions: vec![RegistryVersionRow {
            id_idx: 0,
            version: "1.0.0".into(),
            channel: "stable".into(),
            build_id: None,
            release: "R4".into(),
            status: "ok".into(),
            desc_sha: Some(desc_sha.clone()),
            file_sha: Some(desc.file_sha.clone()),
            file_size: Some(desc.bytes),
            compose_graph_spans: vec![[0, 32768]],
            deps: vec![],
            external_systems: vec![],
            published_at: Some(1_750_000_000),
            failure_reason: None,
            ready: None,
            unresolvable_reason: None,
        }],
        editions: vec![],
        presets: vec![],
    };
    let snap_bytes = serde_json::to_vec(&snap).unwrap();
    let snap_sha = sha256_hex(&snap_bytes);
    let snap_sig = comp_hk
        .sign_detached(ROLE_REGISTRY_SNAPSHOT, &snap_bytes)
        .unwrap();
    assert_eq!(snap_sig.len(), HYBRID_SIG_LEN);
    let vsnap =
        verify_registry_snapshot_bytes(&snap_bytes, &snap_sig, &snap_sha, &store).unwrap();
    assert_eq!(vsnap, snap);

    // Flip 1 bit in ML-DSA-65 half of snapshot sig -> MUST FAIL
    let mut bad_snap_sig = snap_sig.clone();
    bad_snap_sig[HYBRID_SIG_LEN - 1] ^= 0x80;
    assert_eq!(
        verify_registry_snapshot_bytes(&snap_bytes, &bad_snap_sig, &snap_sha, &store)
            .unwrap_err()
            .code,
        "SIGNATURE_INVALID"
    );

    // 4. Registry Head Envelope (ROLE_REGISTRY_HEAD = 3)
    let head = RegistryHeadPayload {
        schema: SCHEMA_REGISTRY_HEAD.into(),
        channel: "v1".into(),
        sequence: 1,
        issued_at: 1_750_000_000,
        expires_at: 1_850_000_000,
        snapshot_sha: snap_sha,
        engine_sha: "0".repeat(64),
        abi: 2,
        composer_revision: 1,
        trust_epoch: "2026-12-24".into(),
        minimum_host_revision: 1,
    };
    let head_env_bytes = sign_registry_head_envelope_hybrid(&head, &comp_hk).unwrap();
    let env_parsed: RegistryHeadEnvelope = serde_json::from_slice(&head_env_bytes).unwrap();
    use base64::{engine::general_purpose::STANDARD as BASE64_STD, Engine as _};
    let raw_sig_decoded = BASE64_STD.decode(env_parsed.sig_b64.as_bytes()).unwrap();
    assert_eq!(raw_sig_decoded.len(), HYBRID_RAW_SIG_LEN);

    let head_opts = RegistryHeadVerifyOptions {
        expected_channel: Some("v1".into()),
        min_sequence: Some(1),
        now_epoch: Some(1_760_000_000),
        check_engine_sha: true,
    };
    assert_eq!(
        verify_registry_head_bytes(&head_env_bytes, &store, &head_opts).unwrap(),
        head
    );

    // Also verifies when signerKeyId is omitted (auto-scan trusted hybrid pool)
    let mut env_no_kid = env_parsed.clone();
    env_no_kid.signer_key_id = None;
    let env_no_kid_bytes = serde_json::to_vec(&env_no_kid).unwrap();
    assert_eq!(
        verify_registry_head_bytes(&env_no_kid_bytes, &store, &head_opts).unwrap(),
        head
    );

    // Adversarial D: 64-byte classical-only sigB64 against hybrid trust anchor -> MUST FAIL
    let mut env_downgrade = env_parsed.clone();
    env_downgrade.sig_b64 = BASE64_STD.encode(&raw_sig_decoded[..ED25519_SIG_LEN]);
    let env_downgrade_bytes = serde_json::to_vec(&env_downgrade).unwrap();
    assert_eq!(
        verify_registry_head_bytes(&env_downgrade_bytes, &store, &head_opts)
            .unwrap_err()
            .code,
        "SIGNATURE_INVALID"
    );

    // Adversarial E: Flip 1 bit in ML-DSA-65 half of head sigB64 -> MUST FAIL
    let mut tampered_raw = raw_sig_decoded.clone();
    tampered_raw[ED25519_SIG_LEN + 50] ^= 0x04;
    let mut env_tampered = env_parsed;
    env_tampered.sig_b64 = BASE64_STD.encode(&tampered_raw);
    let env_tampered_bytes = serde_json::to_vec(&env_tampered).unwrap();
    assert_eq!(
        verify_registry_head_bytes(&env_tampered_bytes, &store, &head_opts)
            .unwrap_err()
            .code,
        "SIGNATURE_INVALID"
    );
}

#[test]
fn b3top_two_level_paged_merkle_proofs_and_negatives() {
    use pack_trust::{
        compute_b3top, encode_b3tree, verify_b3leaf_page, verify_b3top, B3TOP_GROUP_LEAVES,
        B3TOP_HEADER_LEN, B3TOP_PAGE_BYTES, LEAF_CHUNK_BYTES,
    };

    let chunk_bytes = LEAF_CHUNK_BYTES; // 32 KiB
    for leaf_count in [1usize, 127, 128, 129, 513, 1000] {
        // Build synthetic leaf hashes directly for exact `leaf_count` (with short tail chunk!)
        let file_bytes = ((leaf_count - 1) as u64) * u64::from(chunk_bytes) + 12345;
        let file_sha = sha256_bytes(format!("b3top-test-{leaf_count}").as_bytes());
        let leaves: Vec<[u8; 32]> = (0..leaf_count)
            .map(|i| {
                let mut h = blake3::Hasher::new();
                h.update(&file_sha);
                h.update(&(i as u64).to_le_bytes());
                *h.finalize().as_bytes()
            })
            .collect();

        let tree =
            pack_trust::merkle::build_tree_from_leaves(leaves.clone(), file_bytes, chunk_bytes)
                .unwrap();
        let flat_b3tree = encode_b3tree(&tree.levels[0]);
        let root = tree.root();

        let b3top = compute_b3top(&tree);
        let expected_groups = leaf_count.div_ceil(B3TOP_GROUP_LEAVES);
        assert_eq!(b3top.len(), B3TOP_HEADER_LEN + expected_groups * 32);

        let parsed =
            verify_b3top(&b3top, &file_sha, file_bytes, chunk_bytes, &root).unwrap();
        assert_eq!(parsed.group_count as usize, expected_groups);
        assert_eq!(parsed.leaf_count as usize, leaf_count);
        assert_eq!(parsed.root, root);

        // Verify EVERY 4 KiB (or short tail) leaf page sliced directly from flat `.b3tree`
        for g in 0..parsed.group_count {
            let n_in_g = parsed.leaves_in_group(g).unwrap();
            let start = (g as usize) * B3TOP_PAGE_BYTES;
            let end = start + n_in_g * 32;
            let page = &flat_b3tree[start..end];
            let decoded_leaves =
                verify_b3leaf_page(g, page, &parsed.group_roots[g as usize], n_in_g).unwrap();
            let leaf_start = (g as usize) * B3TOP_GROUP_LEAVES;
            assert_eq!(decoded_leaves, leaves[leaf_start..leaf_start + n_in_g]);

            // Negative 1: 1-bit flip in leaf page -> MUST FAIL
            let mut bad_page = page.to_vec();
            let mid = bad_page.len() / 2;
            bad_page[mid] ^= 0x01;
            assert_eq!(
                verify_b3leaf_page(g, &bad_page, &parsed.group_roots[g as usize], n_in_g)
                    .unwrap_err()
                    .code,
                "B3PAGE_ROOT_MISMATCH"
            );

            // Negative 2: truncated tail page -> MUST FAIL
            assert_eq!(
                verify_b3leaf_page(g, &page[..page.len() - 1], &parsed.group_roots[g as usize], n_in_g)
                    .unwrap_err()
                    .code,
                "B3PAGE_LENGTH_MISMATCH"
            );

            // Negative 3: wrong group index against another group's root -> MUST FAIL
            if parsed.group_count > 1 {
                let other = (g + 1) % parsed.group_count;
                assert_eq!(
                    verify_b3leaf_page(g, page, &parsed.group_roots[other as usize], n_in_g)
                        .unwrap_err()
                        .code,
                    "B3PAGE_ROOT_MISMATCH"
                );
            }
        }

        // Negative 4: 1-bit flip in `.b3top` group root -> MUST FAIL
        let mut bad_b3top = b3top.clone();
        bad_b3top[B3TOP_HEADER_LEN] ^= 0x80;
        assert_eq!(
            verify_b3top(&bad_b3top, &file_sha, file_bytes, chunk_bytes, &root)
                .unwrap_err()
                .code,
            "B3TOP_ROOT_MISMATCH"
        );
    }
}
