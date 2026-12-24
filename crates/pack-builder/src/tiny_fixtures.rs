//! Golden tiny composable fixtures generator (positive + all adversarial negative fixtures)
//! for Track 1 (engine ABI-2) and Track 3 (harness verification).

use crate::bundle::bundle_fhirpack;
use crate::compose::{compose_pack, ComposeConfig};
use crate::leaf::{
    build_package_leaf, builder_sha_hex, generate_ephemeral_hybrid_signing_key,
    write_signed_descriptor,
};
use pack_trust::verify::sequence_state_key;
use pack_trust::{
    hex_encode, sha256_hex, LeafDescriptor, SequenceRecord, TrustStore, TrustedComposer,
    TrustedLeafSigner, FORMAT_PKG_LEAF, FORMAT_TX_EDITION, ROLE_DESCRIPTOR, ROLE_LOCK,
    SCHEMA_DESCRIPTOR, SCHEMA_TRUST_STORE, SIG_ALG_HYBRID,
};
use serde_json::json;
use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

pub fn generate_tiny_fixtures(out_root: &Path) -> Result<serde_json::Value, String> {
    if out_root.exists() {
        fs::remove_dir_all(out_root)
            .map_err(|e| format!("clean {}: {e}", out_root.display()))?;
    }
    let src_dir = out_root.join("sources");
    let cas_dir = out_root.join("cas");
    let composed_dir = out_root.join("composed");
    let neg_dir = out_root.join("negative");
    fs::create_dir_all(&src_dir).map_err(|e| format!("mkdir: {e}"))?;
    fs::create_dir_all(&cas_dir).map_err(|e| format!("mkdir: {e}"))?;

    let (leaf_sk, _) = generate_ephemeral_hybrid_signing_key()?;
    let (comp_sk, _) = generate_ephemeral_hybrid_signing_key()?;
    let (leaf_ed_pk, leaf_ml_pk) = leaf_sk.verifying_keys();
    let (comp_ed_pk, comp_ml_pk) = comp_sk.verifying_keys();
    let leaf_kid = leaf_sk.key_id_hex();
    let comp_kid = comp_sk.key_id_hex();
    let engine_sha = "0".repeat(64);

    // -------------------------------------------------------------------------
    // Package 1: `example.pkg.base#1.0.0` (rid=1 is CodeSystem-cs-base.json!)
    // -------------------------------------------------------------------------
    let p1 = src_dir.join("example.pkg.base#1.0.0").join("package");
    fs::create_dir_all(&p1).map_err(|e| format!("mkdir p1: {e}"))?;
    fs::write(
        p1.join("package.json"),
        serde_json::to_string_pretty(&json!({
            "name": "example.pkg.base",
            "version": "1.0.0",
            "fhirVersions": ["4.0.1"],
            "canonical": "http://example.org/base",
            "title": "Tiny Base Package",
            "dependencies": {}
        }))
        .unwrap(),
    )
    .map_err(|e| format!("write p1 package.json: {e}"))?;

    // rid = 1 in base: CodeSystem-cs-base.json
    fs::write(
        p1.join("CodeSystem-cs-base.json"),
        serde_json::to_string(&json!({
            "resourceType": "CodeSystem",
            "id": "cs-base",
            "url": "http://example.org/CodeSystem/cs-base",
            "version": "1.0.0",
            "name": "TinyBaseCS",
            "status": "active",
            "content": "complete",
            "caseSensitive": true,
            "concept": [
                {"code": "alpha", "display": "Alpha Concept"},
                {"code": "beta", "display": "Beta Concept", "concept": [
                    {"code": "beta-1", "display": "Beta Child One"}
                ]}
            ]
        }))
        .unwrap(),
    )
    .map_err(|e| format!("write p1 cs: {e}"))?;

    // rid = 2 in base: StructureDefinition-base-child.json (references shared-profile unversioned -> scoped to base!)
    fs::write(
        p1.join("StructureDefinition-base-child.json"),
        serde_json::to_string(&json!({
            "resourceType": "StructureDefinition",
            "id": "base-child",
            "url": "http://example.org/StructureDefinition/base-child",
            "version": "1.0.0",
            "name": "BaseChild",
            "status": "active",
            "kind": "resource",
            "abstract": false,
            "type": "Patient",
            "baseDefinition": "http://example.org/StructureDefinition/shared-profile",
            "derivation": "constraint",
            "snapshot": {
                "element": [
                    {"id": "Patient", "path": "Patient"},
                    {
                        "id": "Patient.gender",
                        "path": "Patient.gender",
                        "binding": {
                            "strength": "required",
                            "valueSet": "http://example.org/ValueSet/vs-imported"
                        }
                    }
                ]
            }
        }))
        .unwrap(),
    )
    .map_err(|e| format!("write p1 sd child: {e}"))?;

    // rid = 3 in base: StructureDefinition-shared-profile.json (colliding canonical v1.0.0!)
    fs::write(
        p1.join("StructureDefinition-shared-profile.json"),
        serde_json::to_string(&json!({
            "resourceType": "StructureDefinition",
            "id": "shared-profile",
            "url": "http://example.org/StructureDefinition/shared-profile",
            "version": "1.0.0",
            "name": "SharedProfileV1",
            "status": "active",
            "kind": "resource",
            "abstract": false,
            "type": "Patient",
            "derivation": "specialization",
            "snapshot": {
                "element": [
                    {"id": "Patient", "path": "Patient"}
                ]
            }
        }))
        .unwrap(),
    )
    .map_err(|e| format!("write p1 sd shared: {e}"))?;

    // rid = 4 in base: ValueSet-vs-imported.json (cross-leaf imported ValueSet!)
    fs::write(
        p1.join("ValueSet-vs-imported.json"),
        serde_json::to_string(&json!({
            "resourceType": "ValueSet",
            "id": "vs-imported",
            "url": "http://example.org/ValueSet/vs-imported",
            "version": "1.0.0",
            "name": "VsImported",
            "status": "active",
            "compose": {
                "include": [
                    {
                        "system": "http://example.org/CodeSystem/cs-base",
                        "concept": [
                            {"code": "alpha", "display": "Alpha Concept"},
                            {"code": "beta-1", "display": "Beta Child One"}
                        ]
                    }
                ]
            }
        }))
        .unwrap(),
    )
    .map_err(|e| format!("write p1 vs: {e}"))?;

    // -------------------------------------------------------------------------
    // Package 2: `example.pkg.overlay#2.0.0` (colliding rid=1 + scoped collision + supplement + cross-leaf VS import!)
    // -------------------------------------------------------------------------
    let p2 = src_dir.join("example.pkg.overlay#2.0.0").join("package");
    fs::create_dir_all(&p2).map_err(|e| format!("mkdir p2: {e}"))?;
    fs::write(
        p2.join("package.json"),
        serde_json::to_string_pretty(&json!({
            "name": "example.pkg.overlay",
            "version": "2.0.0",
            "fhirVersions": ["4.0.1"],
            "canonical": "http://example.org/overlay",
            "title": "Tiny Overlay Package",
            "dependencies": {
                "example.pkg.base": "1.0.0"
            }
        }))
        .unwrap(),
    )
    .map_err(|e| format!("write p2 package.json: {e}"))?;

    // rid = 1 in overlay (COLLIDING rid=1 with base!): CodeSystem-cs-base-supp.json (supplement!)
    fs::write(
        p2.join("CodeSystem-cs-base-supp.json"),
        serde_json::to_string(&json!({
            "resourceType": "CodeSystem",
            "id": "cs-base-supp",
            "url": "http://example.org/CodeSystem/cs-base-supp",
            "version": "2.0.0",
            "name": "TinyBaseSupplement",
            "status": "active",
            "content": "supplement",
            "supplements": "http://example.org/CodeSystem/cs-base",
            "concept": [
                {
                    "code": "alpha",
                    "designation": [
                        {"language": "fr", "value": "Concept Alpha"}
                    ]
                }
            ]
        }))
        .unwrap(),
    )
    .map_err(|e| format!("write p2 supp: {e}"))?;

    // rid = 2 in overlay: StructureDefinition-overlay-profile.json
    fs::write(
        p2.join("StructureDefinition-overlay-profile.json"),
        serde_json::to_string(&json!({
            "resourceType": "StructureDefinition",
            "id": "overlay-profile",
            "url": "http://example.org/StructureDefinition/overlay-profile",
            "version": "2.0.0",
            "name": "OverlayProfile",
            "status": "active",
            "kind": "resource",
            "abstract": false,
            "type": "Patient",
            "baseDefinition": "http://example.org/StructureDefinition/base-child",
            "derivation": "constraint",
            "snapshot": {
                "element": [
                    {"id": "Patient", "path": "Patient"},
                    {
                        "id": "Patient.communication.language",
                        "path": "Patient.communication.language",
                        "binding": {
                            "strength": "required",
                            "valueSet": "http://example.org/ValueSet/vs-wrapper"
                        }
                    }
                ]
            }
        }))
        .unwrap(),
    )
    .map_err(|e| format!("write p2 sd overlay: {e}"))?;

    // rid = 3 in overlay: StructureDefinition-shared-profile.json (colliding canonical v2.0.0!)
    fs::write(
        p2.join("StructureDefinition-shared-profile.json"),
        serde_json::to_string(&json!({
            "resourceType": "StructureDefinition",
            "id": "shared-profile",
            "url": "http://example.org/StructureDefinition/shared-profile",
            "version": "2.0.0",
            "name": "SharedProfileV2",
            "status": "active",
            "kind": "resource",
            "abstract": false,
            "type": "Patient",
            "derivation": "specialization",
            "snapshot": {
                "element": [
                    {"id": "Patient", "path": "Patient"}
                ]
            }
        }))
        .unwrap(),
    )
    .map_err(|e| format!("write p2 sd shared: {e}"))?;

    // rid = 4 in overlay: ValueSet-vs-wrapper.json (imports cross-leaf vs-imported + references SNOMED!)
    fs::write(
        p2.join("ValueSet-vs-wrapper.json"),
        serde_json::to_string(&json!({
            "resourceType": "ValueSet",
            "id": "vs-wrapper",
            "url": "http://example.org/ValueSet/vs-wrapper",
            "version": "2.0.0",
            "name": "VsWrapper",
            "status": "active",
            "compose": {
                "include": [
                    {"valueSet": ["http://example.org/ValueSet/vs-imported"]},
                    {
                        "system": "http://snomed.info/sct",
                        "filter": [{"property": "concept", "op": "is-a", "value": "404684003"}]
                    }
                ]
            }
        }))
        .unwrap(),
    )
    .map_err(|e| format!("write p2 vs wrapper: {e}"))?;

    // -------------------------------------------------------------------------
    // Compile both tiny leaves with Merkle trees enabled
    // -------------------------------------------------------------------------
    let leaf1 = build_package_leaf(
        &src_dir.join("example.pkg.base#1.0.0"),
        &cas_dir,
        &leaf_sk,
        Some("R4"),
        "test-fixture",
        true,
        true,
    )?;
    let leaf2 = build_package_leaf(
        &src_dir.join("example.pkg.overlay#2.0.0"),
        &cas_dir,
        &leaf_sk,
        Some("R4"),
        "test-fixture",
        true,
        true,
    )?;

    // Emit 1 signed descriptor for an ABSENT optional tx-terminology/1 edition
    let absent_ed_sha = sha256_hex(b"absent-optional-snomed-edition-v1");
    let ed_desc = LeafDescriptor {
        schema: SCHEMA_DESCRIPTOR.into(),
        format: FORMAT_TX_EDITION.into(),
        identity: [
            "http://snomed.info/sct".into(),
            "http://snomed.info/xsct/31000003106/version/20250909".into(),
        ],
        release: "R4".into(),
        source_kind: "edition-file-v1".into(),
        source_sha: absent_ed_sha.clone(),
        builder_sha: builder_sha_hex(),
        file_sha: absent_ed_sha,
        bytes: 4_001_792,
        page_bytes: 4096,
        capabilities: vec![
            FORMAT_TX_EDITION.into(),
            "identifier-text".into(),
            "fhir-reading".into(),
        ],
        rights: "test-fixture".into(),
        merkle: None,
    };
    let (ed_desc_sha, _, _) = write_signed_descriptor(&cas_dir, &ed_desc, &leaf_sk)?;

    // Compose tiny pack (overlay root pulls base dependency + absent optional edition slot 3!)
    let compose_cfg = ComposeConfig {
        roots: vec!["example.pkg.overlay#2.0.0".into()],
        cas_dir: cas_dir.clone(),
        descriptors_dir: None,
        out_dir: composed_dir.clone(),
        edition_descriptors: vec![ed_desc_sha.clone()],
        leaf_overrides: std::collections::HashMap::new(),
        composer_key: comp_sk.clone(),
        leaf_signer_key_for_merged: Some(leaf_sk.clone()),
        engine_sha: engine_sha.clone(),
        release: "R4".into(),
        channel: "spike".into(),
        sequence: 10,
        issued_at: 1_750_000_000,
        expires_at: 1_850_000_000,
        registry_epoch: "2026-12-24".into(),
        emit_merged: Some(out_root.join("tiny-merged.sqlite")),
    };
    let comp_report = compose_pack(&compose_cfg)?;

    // Bundle deterministic `.fhirpack` ZIP
    let zip_path = out_root.join("tiny.fhirpack");
    let bundle_report = bundle_fhirpack(&composed_dir, &cas_dir, &zip_path, false)?;

    // Write `trust-store.json`
    let trust_store = TrustStore {
        schema: SCHEMA_TRUST_STORE.into(),
        pinned_engine_sha: Some(engine_sha),
        leaf_signers: vec![TrustedLeafSigner {
            key_id: leaf_kid.clone(),
            algorithm: Some(SIG_ALG_HYBRID.into()),
            public_key_hex: hex_encode(&leaf_ed_pk),
            ml_dsa_65_public_key_hex: Some(hex_encode(&leaf_ml_pk)),
            allowed_formats: vec![FORMAT_PKG_LEAF.into(), FORMAT_TX_EDITION.into()],
            allowed_ids: vec!["example.*".into(), "merged.*".into()],
            allowed_systems: vec!["http://snomed.info/sct".into()],
            allowed_rights: vec!["test-fixture".into(), "merged-benchmark-control".into()],
            not_before: 1_700_000_000,
            not_after: 1_900_000_000,
            revoked: false,
        }],
        composers: vec![TrustedComposer {
            key_id: comp_kid.clone(),
            algorithm: Some(SIG_ALG_HYBRID.into()),
            public_key_hex: hex_encode(&comp_ed_pk),
            ml_dsa_65_public_key_hex: Some(hex_encode(&comp_ml_pk)),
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
    fs::write(
        out_root.join("trust-store.json"),
        serde_json::to_string_pretty(&trust_store).unwrap(),
    )
    .map_err(|e| format!("write trust-store.json: {e}"))?;

    // -------------------------------------------------------------------------
    // Adversarial negative fixtures in `negative/`
    // -------------------------------------------------------------------------
    let lock_bytes = fs::read(composed_dir.join("pack.lock")).unwrap();
    let lock_sig = fs::read(composed_dir.join("pack.lock.sig")).unwrap();

    // 1. mutated-lock
    let n1 = neg_dir.join("mutated-lock");
    fs::create_dir_all(&n1).unwrap();
    let mut bad_lock = lock_bytes.clone();
    bad_lock[12] ^= 0x01;
    fs::write(n1.join("pack.lock"), &bad_lock).unwrap();
    fs::write(n1.join("pack.lock.sig"), &lock_sig).unwrap();

    // 2. wrong-role (pack.lock signed with ROLE_DESCRIPTOR=1 instead of ROLE_LOCK=2)
    let n2 = neg_dir.join("wrong-role");
    fs::create_dir_all(&n2).unwrap();
    let wrong_role_sig = comp_sk.sign_detached(ROLE_DESCRIPTOR, &lock_bytes).unwrap();
    fs::write(n2.join("pack.lock"), &lock_bytes).unwrap();
    fs::write(n2.join("pack.lock.sig"), wrong_role_sig).unwrap();

    // 3. reordered-json (same semantic JSON, pretty-printed/reordered, original signature)
    let n3 = neg_dir.join("reordered-json");
    fs::create_dir_all(&n3).unwrap();
    let val: serde_json::Value = serde_json::from_slice(&lock_bytes).unwrap();
    fs::write(n3.join("pack.lock"), serde_json::to_vec_pretty(&val).unwrap()).unwrap();
    fs::write(n3.join("pack.lock.sig"), &lock_sig).unwrap();

    // 4. duplicate-key (validly signed lock with duplicate `"channel"` key!)
    let n4 = neg_dir.join("duplicate-key");
    fs::create_dir_all(&n4).unwrap();
    let lock_str = std::str::from_utf8(&lock_bytes).unwrap();
    let dup_str = lock_str.replacen(
        r#""channel":"spike""#,
        r#""channel":"spike","channel":"spike""#,
        1,
    );
    let dup_sig = comp_sk.sign_detached(ROLE_LOCK, dup_str.as_bytes()).unwrap();
    fs::write(n4.join("pack.lock"), dup_str.as_bytes()).unwrap();
    fs::write(n4.join("pack.lock.sig"), dup_sig).unwrap();

    // 5. stale-sequence (trust store watermark set to sequence=11 > lock.sequence=10)
    let n5 = neg_dir.join("stale-sequence");
    fs::create_dir_all(&n5).unwrap();
    let mut stale_ts = trust_store.clone();
    let seq_key = sequence_state_key(
        &comp_kid,
        "spike",
        &[["example.pkg.overlay".into(), "2.0.0".into()]],
    );
    stale_ts.sequence_state.insert(
        seq_key,
        SequenceRecord {
            sequence: 11,
            lock_sha: "f".repeat(64),
        },
    );
    fs::write(
        n5.join("trust-store.json"),
        serde_json::to_string_pretty(&stale_ts).unwrap(),
    )
    .unwrap();

    // 6. unauthorized-scope (trust store restricts leaf signer to `forbidden.*`)
    let n6 = neg_dir.join("unauthorized-scope");
    fs::create_dir_all(&n6).unwrap();
    let mut unauth_ts = trust_store.clone();
    unauth_ts.leaf_signers[0].allowed_ids = vec!["forbidden.*".into()];
    fs::write(
        n6.join("trust-store.json"),
        serde_json::to_string_pretty(&unauth_ts).unwrap(),
    )
    .unwrap();

    // 7. mutated-leaf (isolated CAS with 1 byte flipped in slot 1 sqlite file)
    let n7 = neg_dir.join("mutated-leaf");
    copy_dir_recursive(&cas_dir, &n7.join("cas"))?;
    let mut_leaf_path = n7
        .join("cas")
        .join("sha256")
        .join(&leaf1.file_sha[..2])
        .join(&leaf1.file_sha);
    let mut mut_bytes = fs::read(&mut_leaf_path).unwrap();
    mut_bytes[100] ^= 0xFF;
    fs::write(&mut_leaf_path, &mut_bytes).unwrap();
    fs::write(n7.join("pack.lock"), &lock_bytes).unwrap();
    fs::write(n7.join("pack.lock.sig"), &lock_sig).unwrap();

    // 8. missing-required-slot (isolated CAS missing required slot 1 sqlite file)
    let n8 = neg_dir.join("missing-required-slot");
    copy_dir_recursive(&cas_dir, &n8.join("cas"))?;
    let del_leaf_path = n8
        .join("cas")
        .join("sha256")
        .join(&leaf1.file_sha[..2])
        .join(&leaf1.file_sha);
    fs::remove_file(&del_leaf_path).unwrap();
    fs::write(n8.join("pack.lock"), &lock_bytes).unwrap();
    fs::write(n8.join("pack.lock.sig"), &lock_sig).unwrap();

    let golden = json!({
        "leafSignerKeyId": leaf_kid,
        "composerKeyId": comp_kid,
        "baseLeaf": {
            "identity": leaf1.identity,
            "fileSha": leaf1.file_sha,
            "descriptorSha": leaf1.descriptor_sha,
            "bytes": leaf1.bytes,
            "entries": leaf1.entries,
        },
        "overlayLeaf": {
            "identity": leaf2.identity,
            "fileSha": leaf2.file_sha,
            "descriptorSha": leaf2.descriptor_sha,
            "bytes": leaf2.bytes,
            "entries": leaf2.entries,
        },
        "absentOptionalEdition": {
            "identity": ed_desc.identity,
            "descriptorSha": ed_desc_sha,
            "fileSha": ed_desc.file_sha,
        },
        "composed": {
            "lockSha": comp_report.lock_sha,
            "lockBytes": comp_report.lock_bytes,
            "routesCount": comp_report.routes_count,
            "scopedOverrideRoutes": comp_report.scoped_override_routes,
            "supplementsCount": comp_report.supplements_count,
            "gapsCount": comp_report.gaps_count,
        },
        "bundle": {
            "path": bundle_report.out_path,
            "bytes": bundle_report.bytes,
            "sha256": bundle_report.sha256,
        },
        "negativeFixtures": [
            "mutated-lock",
            "wrong-role",
            "reordered-json",
            "duplicate-key",
            "stale-sequence",
            "unauthorized-scope",
            "mutated-leaf",
            "missing-required-slot"
        ]
    });

    fs::write(
        out_root.join("golden-hashes.json"),
        serde_json::to_string_pretty(&golden).unwrap(),
    )
    .map_err(|e| format!("write golden-hashes.json: {e}"))?;

    Ok(golden)
}

fn copy_dir_recursive(src: &Path, dst: &Path) -> Result<(), String> {
    fs::create_dir_all(dst).map_err(|e| format!("mkdir {}: {e}", dst.display()))?;
    for entry in fs::read_dir(src).map_err(|e| format!("read_dir {}: {e}", src.display()))? {
        let entry = entry.map_err(|e| format!("dir entry: {e}"))?;
        let sp = entry.path();
        let dp = dst.join(entry.file_name());
        if sp.is_dir() {
            copy_dir_recursive(&sp, &dp)?;
        } else {
            fs::copy(&sp, &dp).map_err(|e| format!("copy {}: {e}", sp.display()))?;
        }
    }
    Ok(())
}
