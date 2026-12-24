//! Hierarchical trust verifier for descriptors, locks, and composed packs (§4).

use crate::crypto::{
    hex_decode_exact, hex_decode_exact_boxed, hex_encode, is_lowercase_hex,
    key_id_from_hybrid_pubkeys, key_id_from_pubkey, parse_sig_key_id, sha256_hex,
    sign_payload_raw64, verify_detached_sig, verify_hybrid_detached_sig, verify_hybrid_raw_sig,
    verify_raw64_sig, HybridSigningKey,
};
use crate::merkle::validate_chunk_bytes;
use crate::strict_json::{
    parse_strict_descriptor, parse_strict_lock, parse_strict_registry_head_envelope,
    parse_strict_registry_head_payload, parse_strict_registry_snapshot,
};
use crate::types::{
    LeafDescriptor, PackLock, RegistryHeadEnvelope, RegistryHeadPayload, RegistryHeadVerifyOptions,
    RegistrySnapshot, SlotVerifyStatus, TrustError, TrustStore, TrustedComposer, TrustedLeafSigner,
    VerifyOptions, VerifyReport, ED25519_SIG_LEN, FORMAT_OVERLAY, FORMAT_PKG_LEAF,
    FORMAT_TX_EDITION, HYBRID_RAW_SIG_LEN, MAX_JS_SAFE_INT, MAX_ROUTES, MAX_SLOTS, MLDSA65_PK_LEN,
    ROLE_DESCRIPTOR, ROLE_LOCK, ROLE_REGISTRY_HEAD, ROLE_REGISTRY_SNAPSHOT, SCHEMA_DESCRIPTOR,
    SCHEMA_LOCK, SCHEMA_REGISTRY_HEAD, SCHEMA_REGISTRY_SNAPSHOT, SCHEMA_TRUST_STORE,
    SIG_ALG_HYBRID,
};
use base64::{engine::general_purpose::STANDARD as BASE64_STD, Engine as _};
use ed25519_dalek::SigningKey;
use std::collections::{BTreeMap, BTreeSet};

/// Result of looking up a CAS file for a slot.
#[derive(Debug, Clone)]
pub enum FileCheck {
    /// File is absent (permitted ONLY for optional slots `required == false`).
    Absent,
    /// File is present with exact verified byte length and SHA-256 hex digest.
    Present { bytes: u64, sha256_hex: String },
}

fn pattern_matches(allowed: &[String], value: &str) -> bool {
    allowed.iter().any(|pat| {
        if pat == "*" {
            true
        } else if let Some(prefix) = pat.strip_suffix('*') {
            value.starts_with(prefix)
        } else {
            pat == value
        }
    })
}

fn check_time_window(
    label: &str,
    not_before: u64,
    not_after: u64,
    now: Option<u64>,
) -> Result<(), TrustError> {
    if not_before > not_after {
        return Err(TrustError::new(
            "INVALID_TIME_WINDOW",
            format!("{label}: notBefore {not_before} > notAfter {not_after}"),
        ));
    }
    if let Some(t) = now {
        if t < not_before {
            return Err(TrustError::new(
                "NOT_YET_VALID",
                format!("{label}: current time {t} < notBefore {not_before}"),
            ));
        }
        if t > not_after {
            return Err(TrustError::new(
                "EXPIRED",
                format!("{label}: current time {t} > notAfter {not_after}"),
            ));
        }
    }
    Ok(())
}

fn validate_trust_store(store: &TrustStore) -> Result<(), TrustError> {
    if store.schema != SCHEMA_TRUST_STORE {
        return Err(TrustError::new(
            "TRUST_STORE_SCHEMA",
            format!(
                "Expected trust store schema '{SCHEMA_TRUST_STORE}', got '{}'",
                store.schema
            ),
        ));
    }
    if let Some(eng) = &store.pinned_engine_sha {
        if !is_lowercase_hex(eng, 32) {
            return Err(TrustError::new(
                "TRUST_STORE_SCHEMA",
                "Invalid pinnedEngineSha digest",
            ));
        }
    }
    Ok(())
}

enum SignerKeyMaterial {
    Ed25519([u8; 32]),
    HybridEd25519MlDsa65 {
        ed25519_pk: [u8; 32],
        mldsa65_pk: Box<[u8; MLDSA65_PK_LEN]>,
    },
}

impl SignerKeyMaterial {
    fn verify_detached(&self, role: u8, payload: &[u8], sig: &[u8]) -> Result<[u8; 32], TrustError> {
        match self {
            SignerKeyMaterial::Ed25519(pk) => verify_detached_sig(pk, role, payload, sig),
            SignerKeyMaterial::HybridEd25519MlDsa65 {
                ed25519_pk,
                mldsa65_pk,
            } => verify_hybrid_detached_sig(ed25519_pk, mldsa65_pk, role, payload, sig),
        }
    }

    fn verify_raw(&self, role: u8, payload: &[u8], raw_sig: &[u8]) -> Result<[u8; 32], TrustError> {
        match self {
            SignerKeyMaterial::Ed25519(pk) => verify_raw64_sig(pk, role, payload, raw_sig),
            SignerKeyMaterial::HybridEd25519MlDsa65 {
                ed25519_pk,
                mldsa65_pk,
            } => verify_hybrid_raw_sig(ed25519_pk, mldsa65_pk, role, payload, raw_sig),
        }
    }
}

fn extract_signer_key_material(
    label: &str,
    declared_key_id: &str,
    algorithm: Option<&str>,
    ed25519_hex: &str,
    mldsa65_hex: Option<&str>,
) -> Result<SignerKeyMaterial, TrustError> {
    let ed_pk = hex_decode_exact::<32>(ed25519_hex)?;
    let is_hybrid = mldsa65_hex.is_some() || algorithm == Some(SIG_ALG_HYBRID);
    if is_hybrid {
        if let Some(alg) = algorithm {
            if alg != SIG_ALG_HYBRID {
                return Err(TrustError::new(
                    "UNSUPPORTED_ALGORITHM",
                    format!("Unsupported {label} algorithm '{alg}'"),
                ));
            }
        }
        let ml_hex = mldsa65_hex.ok_or_else(|| {
            TrustError::new(
                "TRUST_STORE_CORRUPT",
                format!("{label} {declared_key_id} declares '{SIG_ALG_HYBRID}' but omits mlDsa65PublicKeyHex"),
            )
        })?;
        let ml_pk = hex_decode_exact_boxed::<MLDSA65_PK_LEN>(ml_hex)?;
        let derived = hex_encode(&key_id_from_hybrid_pubkeys(&ed_pk, &ml_pk));
        if derived != declared_key_id {
            return Err(TrustError::new(
                "TRUST_STORE_CORRUPT",
                format!(
                    "Trust store {label} keyId {declared_key_id} != hybrid keyId {derived}"
                ),
            ));
        }
        Ok(SignerKeyMaterial::HybridEd25519MlDsa65 {
            ed25519_pk: ed_pk,
            mldsa65_pk: ml_pk,
        })
    } else {
        if let Some(alg) = algorithm {
            if alg != "ed25519" {
                return Err(TrustError::new(
                    "UNSUPPORTED_ALGORITHM",
                    format!("Unsupported {label} algorithm '{alg}'"),
                ));
            }
        }
        let derived = hex_encode(&key_id_from_pubkey(&ed_pk));
        if derived != declared_key_id {
            return Err(TrustError::new(
                "TRUST_STORE_CORRUPT",
                format!(
                    "Trust store {label} keyId {declared_key_id} != SHA-256(pubkey) {derived}"
                ),
            ));
        }
        Ok(SignerKeyMaterial::Ed25519(ed_pk))
    }
}

fn find_composer<'a>(
    store: &'a TrustStore,
    key_id_hex: &str,
) -> Result<(&'a TrustedComposer, SignerKeyMaterial), TrustError> {
    if store.revoked_key_ids.iter().any(|k| k == key_id_hex) {
        return Err(TrustError::new(
            "KEY_REVOKED",
            format!("Composer key {key_id_hex} is revoked"),
        ));
    }
    let composer = store
        .composers
        .iter()
        .find(|c| c.key_id == key_id_hex)
        .ok_or_else(|| {
            TrustError::new(
                "UNTRUSTED_COMPOSER",
                format!("Composer keyID {key_id_hex} not in trust store"),
            )
        })?;
    if composer.revoked {
        return Err(TrustError::new(
            "KEY_REVOKED",
            format!("Composer key {key_id_hex} is marked revoked"),
        ));
    }
    let key_mat = extract_signer_key_material(
        "composer",
        &composer.key_id,
        composer.algorithm.as_deref(),
        &composer.public_key_hex,
        composer.ml_dsa_65_public_key_hex.as_deref(),
    )?;
    Ok((composer, key_mat))
}

fn find_leaf_signer<'a>(
    store: &'a TrustStore,
    key_id_hex: &str,
) -> Result<(&'a TrustedLeafSigner, SignerKeyMaterial), TrustError> {
    if store.revoked_key_ids.iter().any(|k| k == key_id_hex) {
        return Err(TrustError::new(
            "KEY_REVOKED",
            format!("Leaf signer key {key_id_hex} is revoked"),
        ));
    }
    let signer = store
        .leaf_signers
        .iter()
        .find(|s| s.key_id == key_id_hex)
        .ok_or_else(|| {
            TrustError::new(
                "UNTRUSTED_LEAF_SIGNER",
                format!("Leaf signer keyID {key_id_hex} not in trust store"),
            )
        })?;
    if signer.revoked {
        return Err(TrustError::new(
            "KEY_REVOKED",
            format!("Leaf signer key {key_id_hex} is marked revoked"),
        ));
    }
    let key_mat = extract_signer_key_material(
        "leaf signer",
        &signer.key_id,
        signer.algorithm.as_deref(),
        &signer.public_key_hex,
        signer.ml_dsa_65_public_key_hex.as_deref(),
    )?;
    Ok((signer, key_mat))
}

/// Verify a single signed descriptor payload + detached `.sig` (hybrid 3,405 B or legacy 96 B).
pub fn verify_descriptor_bytes(
    payload: &[u8],
    sig: &[u8],
    expected_descriptor_sha: Option<&str>,
    expected_signer_key_id: Option<&str>,
    trust_store: &TrustStore,
    opts: VerifyOptions,
) -> Result<(LeafDescriptor, String, String), TrustError> {
    validate_trust_store(trust_store)?;
    let actual_sha = sha256_hex(payload);
    if let Some(exp) = expected_descriptor_sha {
        if !is_lowercase_hex(exp, 32) {
            return Err(TrustError::new(
                "INVALID_DIGEST",
                format!("Invalid expected descriptorSha '{exp}'"),
            ));
        }
        if actual_sha != exp {
            return Err(TrustError::new(
                "DESCRIPTOR_SHA_MISMATCH",
                format!("Descriptor SHA-256 {actual_sha} != expected {exp}"),
            ));
        }
    }

    let sig_key_id_hex = hex_encode(&parse_sig_key_id(sig)?);
    if let Some(exp_signer) = expected_signer_key_id {
        if sig_key_id_hex != exp_signer {
            return Err(TrustError::new(
                "SIGNER_KEY_MISMATCH",
                format!(
                    "Descriptor signature keyID {sig_key_id_hex} != lock signerKeyId {exp_signer}"
                ),
            ));
        }
    }

    let (signer, key_mat) = find_leaf_signer(trust_store, &sig_key_id_hex)?;
    check_time_window(
        "leaf_signer",
        signer.not_before,
        signer.not_after,
        opts.now_epoch,
    )?;

    // Verify signature over EXACT received bytes before trusting any JSON fields.
    key_mat.verify_detached(ROLE_DESCRIPTOR, payload, sig)?;

    let desc = parse_strict_descriptor(payload)?;
    if desc.schema != SCHEMA_DESCRIPTOR {
        return Err(TrustError::new(
            "DESCRIPTOR_SCHEMA",
            format!(
                "Expected descriptor schema '{SCHEMA_DESCRIPTOR}', got '{}'",
                desc.schema
            ),
        ));
    }
    if !matches!(
        desc.format.as_str(),
        FORMAT_PKG_LEAF | FORMAT_TX_EDITION | FORMAT_OVERLAY
    ) {
        return Err(TrustError::new(
            "UNSUPPORTED_FORMAT",
            format!("Unsupported leaf format '{}'", desc.format),
        ));
    }
    if desc.identity[0].is_empty() || desc.identity[1].is_empty() {
        return Err(TrustError::new(
            "INVALID_IDENTITY",
            "Descriptor identity elements must be non-empty",
        ));
    }
    for (name, hex_val) in [
        ("sourceSha", &desc.source_sha),
        ("builderSha", &desc.builder_sha),
        ("fileSha", &desc.file_sha),
    ] {
        if !is_lowercase_hex(hex_val, 32) {
            return Err(TrustError::new(
                "INVALID_DIGEST",
                format!("Descriptor {name} is not 64 lowercase hex: '{hex_val}'"),
            ));
        }
    }
    if desc.bytes == 0 || desc.bytes > MAX_JS_SAFE_INT {
        return Err(TrustError::new(
            "INVALID_BYTES",
            format!("Descriptor bytes {} out of valid range", desc.bytes),
        ));
    }
    if desc.page_bytes == 0 {
        return Err(TrustError::new(
            "INVALID_PAGE_BYTES",
            "Descriptor pageBytes must be > 0",
        ));
    }
    if let Some(m) = &desc.merkle {
        if m.algorithm != "blake3-tree-v1" {
            return Err(TrustError::new(
                "UNSUPPORTED_MERKLE",
                format!("Unsupported merkle algorithm '{}'", m.algorithm),
            ));
        }
        validate_chunk_bytes(m.chunk_bytes)?;
        if !is_lowercase_hex(&m.root, 32) {
            return Err(TrustError::new(
                "INVALID_MERKLE_ROOT",
                format!("Invalid merkle root hex '{}'", m.root),
            ));
        }
    }

    // Scope checks against leaf signer authority.
    if !pattern_matches(&signer.allowed_formats, &desc.format) {
        return Err(TrustError::new(
            "UNAUTHORIZED_SCOPE",
            format!(
                "Leaf signer {} not authorized for format '{}'",
                signer.key_id, desc.format
            ),
        ));
    }
    if !pattern_matches(&signer.allowed_rights, &desc.rights) {
        return Err(TrustError::new(
            "UNAUTHORIZED_SCOPE",
            format!(
                "Leaf signer {} not authorized for rights '{}'",
                signer.key_id, desc.rights
            ),
        ));
    }
    match desc.format.as_str() {
        FORMAT_PKG_LEAF => {
            if !pattern_matches(&signer.allowed_ids, &desc.identity[0]) {
                return Err(TrustError::new(
                    "UNAUTHORIZED_SCOPE",
                    format!(
                        "Leaf signer {} not authorized for package ID '{}'",
                        signer.key_id, desc.identity[0]
                    ),
                ));
            }
        }
        FORMAT_TX_EDITION => {
            if !pattern_matches(&signer.allowed_systems, &desc.identity[0]) {
                return Err(TrustError::new(
                    "UNAUTHORIZED_SCOPE",
                    format!(
                        "Leaf signer {} not authorized for system '{}'",
                        signer.key_id, desc.identity[0]
                    ),
                ));
            }
        }
        FORMAT_OVERLAY => {
            if !pattern_matches(&signer.allowed_ids, &desc.identity[0])
                && !pattern_matches(&signer.allowed_systems, &desc.identity[0])
            {
                return Err(TrustError::new(
                    "UNAUTHORIZED_SCOPE",
                    format!(
                        "Leaf signer {} not authorized for overlay '{}'",
                        signer.key_id, desc.identity[0]
                    ),
                ));
            }
        }
        _ => unreachable!(),
    }

    Ok((desc, actual_sha, sig_key_id_hex))
}

/// Build the sequence watermark key for a lock: `"<composerKeyId>|<channel>|<rootsKey>"`.
pub fn sequence_state_key(
    composer_key_id: &str,
    channel: &str,
    root_identities: &[[String; 2]],
) -> String {
    let roots_str: Vec<String> = root_identities
        .iter()
        .map(|id| format!("{}#{}", id[0], id[1]))
        .collect();
    format!("{composer_key_id}|{channel}|{}", roots_str.join(","))
}

/// Verify `pack.lock` + `pack.lock.sig` (signature, strict schema, composer authority, time window).
pub fn verify_lock_bytes(
    payload: &[u8],
    sig: &[u8],
    trust_store: &TrustStore,
    opts: VerifyOptions,
) -> Result<(PackLock, String, String), TrustError> {
    validate_trust_store(trust_store)?;
    let sig_key_id_hex = hex_encode(&parse_sig_key_id(sig)?);
    let (composer, key_mat) = find_composer(trust_store, &sig_key_id_hex)?;
    check_time_window(
        "composer_key",
        composer.not_before,
        composer.not_after,
        opts.now_epoch,
    )?;

    // Verify signature over exact raw payload bytes BEFORE parsing JSON.
    key_mat.verify_detached(ROLE_LOCK, payload, sig)?;
    let lock_sha = sha256_hex(payload);

    let lock = parse_strict_lock(payload)?;
    if lock.schema != SCHEMA_LOCK {
        return Err(TrustError::new(
            "LOCK_SCHEMA",
            format!("Expected lock schema '{SCHEMA_LOCK}', got '{}'", lock.schema),
        ));
    }
    if lock.abi != 2 {
        return Err(TrustError::new(
            "UNSUPPORTED_ABI",
            format!("Expected lock abi=2, got {}", lock.abi),
        ));
    }
    if !is_lowercase_hex(&lock.engine_sha, 32) {
        return Err(TrustError::new(
            "INVALID_DIGEST",
            format!("Invalid lock engineSha '{}'", lock.engine_sha),
        ));
    }
    if opts.check_engine_sha {
        if let Some(pinned) = &trust_store.pinned_engine_sha {
            if pinned != &lock.engine_sha {
                return Err(TrustError::new(
                    "ENGINE_SHA_MISMATCH",
                    format!(
                        "Lock engineSha {} != pinned trust store engineSha {}",
                        lock.engine_sha, pinned
                    ),
                ));
            }
        }
    }
    if !pattern_matches(&composer.allowed_releases, &lock.release) {
        return Err(TrustError::new(
            "UNAUTHORIZED_SCOPE",
            format!(
                "Composer {} not authorized for release '{}'",
                composer.key_id, lock.release
            ),
        ));
    }
    if !pattern_matches(&composer.allowed_channels, &lock.channel) {
        return Err(TrustError::new(
            "UNAUTHORIZED_SCOPE",
            format!(
                "Composer {} not authorized for channel '{}'",
                composer.key_id, lock.channel
            ),
        ));
    }
    check_time_window("pack_lock", lock.issued_at, lock.expires_at, opts.now_epoch)?;

    if lock.slots.is_empty() || lock.slots.len() > MAX_SLOTS {
        return Err(TrustError::new(
            "INVALID_SLOTS",
            format!("Lock slots count {} must be in 1..={MAX_SLOTS}", lock.slots.len()),
        ));
    }
    if lock.routes.len() > MAX_ROUTES {
        return Err(TrustError::new(
            "TOO_MANY_ROUTES",
            format!("Lock routes count {} exceeds max {MAX_ROUTES}", lock.routes.len()),
        ));
    }

    Ok((lock, lock_sha, sig_key_id_hex))
}

/// Full end-to-end hierarchical verification of a composed pack (`pack.lock`, all descriptors,
/// sequence monotonicity, cross-slot invariants, and CAS file digests/lengths).
///
/// Completely I/O-agnostic so native CLI and `wasm32` runtime share the exact same verifier.
pub fn verify_composed_pack<FD, FF>(
    lock_bytes: &[u8],
    lock_sig: &[u8],
    mut get_descriptor: FD,
    mut check_file: FF,
    trust_store: &TrustStore,
    opts: VerifyOptions,
) -> Result<VerifyReport, TrustError>
where
    FD: FnMut(&str) -> Result<(Vec<u8>, Vec<u8>), TrustError>,
    FF: FnMut(&LeafDescriptor) -> Result<FileCheck, TrustError>,
{
    let (lock, lock_sha, composer_key_id) =
        verify_lock_bytes(lock_bytes, lock_sig, trust_store, opts)?;

    // 1. Verify every slot's descriptor, signature, and CAS file presence/digest.
    let mut slot_descs: BTreeMap<u32, LeafDescriptor> = BTreeMap::new();
    let mut slot_selected: BTreeMap<u32, BTreeSet<u32>> = BTreeMap::new();
    let mut slot_reports: Vec<SlotVerifyStatus> = Vec::with_capacity(lock.slots.len());
    let mut missing_optional_slots: Vec<u32> = Vec::new();
    let mut seen_pkg_coords: BTreeMap<(String, String), String> = BTreeMap::new();

    for (idx, slot) in lock.slots.iter().enumerate() {
        let expected_slot_num = (idx + 1) as u32;
        if slot.slot != expected_slot_num {
            return Err(TrustError::new(
                "INVALID_SLOT_NUMBER",
                format!(
                    "Slot at index {idx} has slot={}, expected {expected_slot_num}",
                    slot.slot
                ),
            ));
        }
        if !is_lowercase_hex(&slot.descriptor_sha, 32) {
            return Err(TrustError::new(
                "INVALID_DIGEST",
                format!("Slot {} has invalid descriptorSha", slot.slot),
            ));
        }
        if !is_lowercase_hex(&slot.signer_key_id, 32) {
            return Err(TrustError::new(
                "INVALID_DIGEST",
                format!("Slot {} has invalid signerKeyId", slot.slot),
            ));
        }

        // Verify sorted strictly-unique positive selectedRids.
        let mut prev_rid = 0u32;
        let mut rids_set = BTreeSet::new();
        for &rid in &slot.selected_rids {
            if rid == 0 || rid <= prev_rid {
                return Err(TrustError::new(
                    "INVALID_SELECTED_RIDS",
                    format!(
                        "Slot {} selectedRids must be strictly ascending positive integers (saw {rid} after {prev_rid})",
                        slot.slot
                    ),
                ));
            }
            prev_rid = rid;
            rids_set.insert(rid);
        }

        // Always verify descriptor even for absent optional slots (§4).
        let (desc_bytes, desc_sig) = get_descriptor(&slot.descriptor_sha)?;
        let (desc, _, _) = verify_descriptor_bytes(
            &desc_bytes,
            &desc_sig,
            Some(&slot.descriptor_sha),
            Some(&slot.signer_key_id),
            trust_store,
            opts,
        )?;

        // Check release compatibility for package leaves.
        if desc.format == FORMAT_PKG_LEAF && desc.release != lock.release {
            return Err(TrustError::new(
                "RELEASE_MISMATCH",
                format!(
                    "Slot {} descriptor release '{}' != lock release '{}'",
                    slot.slot, desc.release, lock.release
                ),
            ));
        }

        // Non-package slots must have empty selectedRids.
        if desc.format != FORMAT_PKG_LEAF && !slot.selected_rids.is_empty() {
            return Err(TrustError::new(
                "INVALID_SELECTED_RIDS",
                format!(
                    "Non-package slot {} ({}) must have empty selectedRids",
                    slot.slot, desc.format
                ),
            ));
        }

        // Reject two different digests claiming the same exact (id, version) coordinate in one lock (§3.1).
        if desc.format == FORMAT_PKG_LEAF {
            let coord = (desc.identity[0].clone(), desc.identity[1].clone());
            if let Some(existing_sha) = seen_pkg_coords.get(&coord) {
                if existing_sha != &desc.file_sha {
                    return Err(TrustError::new(
                        "CONFLICTING_COORDINATE",
                        format!(
                            "Package {}#{} claimed by two different file digests in one lock",
                            coord.0, coord.1
                        ),
                    ));
                }
            } else {
                seen_pkg_coords.insert(coord, desc.file_sha.clone());
            }
        }

        // Check CAS file bytes + SHA-256.
        let present = match check_file(&desc)? {
            FileCheck::Absent => {
                if slot.required {
                    return Err(TrustError::new(
                        "MISSING_REQUIRED_SLOT",
                        format!(
                            "Required slot {} ({}#{}, sha={}) is absent",
                            slot.slot, desc.identity[0], desc.identity[1], desc.file_sha
                        ),
                    ));
                }
                missing_optional_slots.push(slot.slot);
                false
            }
            FileCheck::Present { bytes, sha256_hex } => {
                if bytes != desc.bytes {
                    return Err(TrustError::new(
                        "FILE_LENGTH_MISMATCH",
                        format!(
                            "Slot {} file length {} != descriptor bytes {}",
                            slot.slot, bytes, desc.bytes
                        ),
                    ));
                }
                if sha256_hex != desc.file_sha {
                    return Err(TrustError::new(
                        "FILE_SHA_MISMATCH",
                        format!(
                            "Slot {} file SHA-256 {} != descriptor fileSha {}",
                            slot.slot, sha256_hex, desc.file_sha
                        ),
                    ));
                }
                true
            }
        };

        slot_reports.push(SlotVerifyStatus {
            slot: slot.slot,
            format: desc.format.clone(),
            identity: desc.identity.clone(),
            descriptor_sha: slot.descriptor_sha.clone(),
            file_sha: desc.file_sha.clone(),
            bytes: desc.bytes,
            required: slot.required,
            present,
            signer_key_id: slot.signer_key_id.clone(),
            selected_rids_count: slot.selected_rids.len(),
        });
        slot_descs.insert(slot.slot, desc);
        slot_selected.insert(slot.slot, rids_set);
    }

    // 2. Verify roots reference valid package slots and enforce sequence monotonicity.
    if lock.roots.is_empty() {
        return Err(TrustError::new("EMPTY_ROOTS", "Lock roots cannot be empty"));
    }
    let mut root_identities = Vec::with_capacity(lock.roots.len());
    let mut seen_roots = BTreeSet::new();
    for &rslot in &lock.roots {
        if !seen_roots.insert(rslot) {
            return Err(TrustError::new(
                "DUPLICATE_ROOT",
                format!("Duplicate root slot {rslot}"),
            ));
        }
        let desc = slot_descs.get(&rslot).ok_or_else(|| {
            TrustError::new("INVALID_ROOT", format!("Root slot {rslot} does not exist"))
        })?;
        if desc.format != FORMAT_PKG_LEAF {
            return Err(TrustError::new(
                "INVALID_ROOT",
                format!("Root slot {rslot} has non-package format '{}'", desc.format),
            ));
        }
        root_identities.push(desc.identity.clone());
    }

    // Enforce monotone sequence per (composer, channel, root selection).
    let seq_key = sequence_state_key(&composer_key_id, &lock.channel, &root_identities);
    if let Some(prev) = trust_store.sequence_state.get(&seq_key) {
        if lock.sequence < prev.sequence {
            return Err(TrustError::new(
                "STALE_SEQUENCE",
                format!(
                    "Lock sequence {} < stored watermark {} for '{}'",
                    lock.sequence, prev.sequence, seq_key
                ),
            ));
        }
        if lock.sequence == prev.sequence && lock_sha != prev.lock_sha {
            return Err(TrustError::new(
                "CONFLICTING_SEQUENCE",
                format!(
                    "Lock sequence {} matches watermark but digest {} != {}",
                    lock.sequence, lock_sha, prev.lock_sha
                ),
            ));
        }
    }

    // 3. Verify dependencies.
    for dep in &lock.dependencies {
        if !slot_descs.contains_key(&dep.from_slot) || !slot_descs.contains_key(&dep.to_slot) {
            return Err(TrustError::new(
                "INVALID_DEPENDENCY",
                format!(
                    "Dependency edge {} -> {} references unknown slot",
                    dep.from_slot, dep.to_slot
                ),
            ));
        }
    }

    // 4. Verify routes: valid scope, valid target slot/rid (or tombstone 0/0), no duplicate winners.
    let mut seen_route_keys: BTreeSet<(u32, &str, &str, Option<&str>)> = BTreeSet::new();
    for route in &lock.routes {
        if route.scope != 0 {
            let sdesc = slot_descs.get(&route.scope).ok_or_else(|| {
                TrustError::new(
                    "INVALID_ROUTE_SCOPE",
                    format!("Route scope {} does not exist", route.scope),
                )
            })?;
            if sdesc.format != FORMAT_PKG_LEAF {
                return Err(TrustError::new(
                    "INVALID_ROUTE_SCOPE",
                    format!("Route scope {} is not a package leaf", route.scope),
                ));
            }
        }
        if route.version.as_deref() == Some("") {
            return Err(TrustError::new(
                "EMPTY_ROUTE_VERSION",
                format!("Route for {} has empty string version (use null)", route.url),
            ));
        }
        let key = (
            route.scope,
            route.kind.as_str(),
            route.url.as_str(),
            route.version.as_deref(),
        );
        if !seen_route_keys.insert(key) {
            return Err(TrustError::new(
                "DUPLICATE_ROUTE_WINNER",
                format!(
                    "Duplicate route winner for scope={} kind={} url={} version={:?}",
                    route.scope, route.kind, route.url, route.version
                ),
            ));
        }
        if route.slot == 0 && route.rid == 0 {
            // Valid tombstone
            if route.scope == 0 {
                return Err(TrustError::new(
                    "INVALID_TOMBSTONE",
                    "Tombstone route cannot have scope=0",
                ));
            }
        } else {
            let tdesc = slot_descs.get(&route.slot).ok_or_else(|| {
                TrustError::new(
                    "INVALID_ROUTE_TARGET",
                    format!("Route target slot {} does not exist", route.slot),
                )
            })?;
            if tdesc.format != FORMAT_PKG_LEAF {
                return Err(TrustError::new(
                    "INVALID_ROUTE_TARGET",
                    format!("Route target slot {} is not a package leaf", route.slot),
                ));
            }
            if !slot_selected[&route.slot].contains(&route.rid) {
                return Err(TrustError::new(
                    "ROUTE_RID_UNSELECTED",
                    format!(
                        "Route target (slot={}, rid={}) is not in slot's selectedRids",
                        route.slot, route.rid
                    ),
                ));
            }
        }
    }

    // 5. Verify supplements.
    for sup in &lock.supplements {
        for (label, s, r) in [
            ("base", sup.base_slot, sup.base_rid),
            ("layer", sup.layer_slot, sup.layer_rid),
        ] {
            let desc = slot_descs.get(&s).ok_or_else(|| {
                TrustError::new(
                    "INVALID_SUPPLEMENT",
                    format!("Supplement {label}Slot {s} does not exist"),
                )
            })?;
            if desc.format != FORMAT_PKG_LEAF {
                return Err(TrustError::new(
                    "INVALID_SUPPLEMENT",
                    format!("Supplement {label}Slot {s} is not a package leaf"),
                ));
            }
            if !slot_selected[&s].contains(&r) {
                return Err(TrustError::new(
                    "INVALID_SUPPLEMENT",
                    format!("Supplement {label} (slot={s}, rid={r}) not in selectedRids"),
                ));
            }
        }
    }

    // 6. Verify policy.systemDefaults reference valid slots.
    for (sys, ver, dslot) in &lock.policy.system_defaults {
        if sys.is_empty() || ver.is_empty() {
            return Err(TrustError::new(
                "INVALID_SYSTEM_DEFAULT",
                "systemDefaults system and version must be non-empty",
            ));
        }
        let desc = slot_descs.get(dslot).ok_or_else(|| {
            TrustError::new(
                "INVALID_SYSTEM_DEFAULT",
                format!("systemDefaults slot {dslot} does not exist"),
            )
        })?;
        if desc.format != FORMAT_TX_EDITION && desc.format != FORMAT_PKG_LEAF {
            return Err(TrustError::new(
                "INVALID_SYSTEM_DEFAULT",
                format!("systemDefaults slot {dslot} has invalid format '{}'", desc.format),
            ));
        }
    }

    Ok(VerifyReport {
        ok: true,
        lock_sha,
        composer_key_id,
        release: lock.release,
        channel: lock.channel,
        sequence: lock.sequence,
        engine_sha: lock.engine_sha,
        roots: lock.roots,
        routes_count: lock.routes.len(),
        supplements_count: lock.supplements.len(),
        gaps_count: lock.gaps.len(),
        slots: slot_reports,
        missing_optional_slots,
    })
}

/// A signed snapshot may catalogue several releases. Restrict composition to
/// the scope of the key that authenticated this particular snapshot.
pub fn snapshot_release_scope(store: &TrustStore, signature: &[u8]) -> Result<Vec<String>, TrustError> {
    let id = hex_encode(&parse_sig_key_id(signature)?);
    Ok(find_registry_signer(store, &id)?.0.allowed_releases.clone())
}

pub fn check_release_scope(scope: &[String], release: &str) -> Result<(), TrustError> {
    if !pattern_matches(scope, release) {
        return Err(TrustError::new("REGISTRY_RELEASE", format!("Registry signer does not authorize {release}")));
    }
    Ok(())
}

fn registry_signer_pool(store: &TrustStore) -> &[TrustedComposer] {
    if !store.registry_signers.is_empty() {
        &store.registry_signers
    } else {
        &store.composers
    }
}

fn find_registry_signer<'a>(
    store: &'a TrustStore,
    key_id_hex: &str,
) -> Result<(&'a TrustedComposer, SignerKeyMaterial), TrustError> {
    if store.revoked_key_ids.iter().any(|k| k == key_id_hex) {
        return Err(TrustError::new(
            "KEY_REVOKED",
            format!("Registry signer key {key_id_hex} is revoked"),
        ));
    }
    let pool = registry_signer_pool(store);
    let signer = pool
        .iter()
        .find(|c| c.key_id == key_id_hex)
        .ok_or_else(|| {
            TrustError::new(
                "UNTRUSTED_REGISTRY_SIGNER",
                format!("Registry signer keyID {key_id_hex} not in trust store"),
            )
        })?;
    if signer.revoked {
        return Err(TrustError::new(
            "KEY_REVOKED",
            format!("Registry signer key {key_id_hex} is marked revoked"),
        ));
    }
    let key_mat = extract_signer_key_material(
        "registry signer",
        &signer.key_id,
        signer.algorithm.as_deref(),
        &signer.public_key_hex,
        signer.ml_dsa_65_public_key_hex.as_deref(),
    )?;
    Ok((signer, key_mat))
}

/// Sign a `RegistryHeadPayload` with a classical Ed25519 key (legacy tests).
pub fn sign_registry_head_envelope(
    payload: &RegistryHeadPayload,
    signing_key: &SigningKey,
) -> Result<Vec<u8>, TrustError> {
    let payload_bytes = serde_json::to_vec(payload)
        .map_err(|e| TrustError::new("REGISTRY_HEAD_ENCODE", format!("{e}")))?;
    let (key_id, sig64) = sign_payload_raw64(signing_key, ROLE_REGISTRY_HEAD, &payload_bytes)?;
    let env = RegistryHeadEnvelope {
        schema: SCHEMA_REGISTRY_HEAD.into(),
        payload_b64: BASE64_STD.encode(&payload_bytes),
        sig_b64: BASE64_STD.encode(sig64),
        signer_key_id: Some(hex_encode(&key_id)),
        delegation: None,
    };
    serde_json::to_vec(&env)
        .map_err(|e| TrustError::new("REGISTRY_HEAD_ENCODE", format!("{e}")))
}

/// Sign a `RegistryHeadPayload` into a self-contained `RegistryHeadEnvelope` using
/// NIST Post-Quantum Hybrid `Ed25519 + ML-DSA-65` (FIPS 204; 3,373-byte `sigB64`).
pub fn sign_registry_head_envelope_hybrid(
    payload: &RegistryHeadPayload,
    signing_key: &HybridSigningKey,
) -> Result<Vec<u8>, TrustError> {
    let payload_bytes = serde_json::to_vec(payload)
        .map_err(|e| TrustError::new("REGISTRY_HEAD_ENCODE", format!("{e}")))?;
    let raw_sig = signing_key.sign_raw(ROLE_REGISTRY_HEAD, &payload_bytes)?;
    let env = RegistryHeadEnvelope {
        schema: SCHEMA_REGISTRY_HEAD.into(),
        payload_b64: BASE64_STD.encode(&payload_bytes),
        sig_b64: BASE64_STD.encode(raw_sig),
        signer_key_id: Some(signing_key.key_id_hex()),
        delegation: None,
    };
    serde_json::to_vec(&env)
        .map_err(|e| TrustError::new("REGISTRY_HEAD_ENCODE", format!("{e}")))
}

/// Verify `releases/v1/registry.json` (`fhir-registry-head/1`):
/// - Strict JSON (no duplicate keys, no unknown fields, no trailing bytes)
/// - Decodes exact base64 payload bytes and signature (3,373 B hybrid or 64 B legacy Ed25519)
/// - Verifies signature over `ROLE_REGISTRY_HEAD` frame against trusted registry signer
/// - Checks channel match, `sequence >= min_sequence`, key & head expiry windows, digests, and optional `pinnedEngineSha`
pub fn verify_registry_head_bytes(
    envelope_bytes: &[u8],
    trust_store: &TrustStore,
    opts: &RegistryHeadVerifyOptions,
) -> Result<RegistryHeadPayload, TrustError> {
    validate_trust_store(trust_store)?;
    let env = parse_strict_registry_head_envelope(envelope_bytes)?;
    if env.schema != SCHEMA_REGISTRY_HEAD {
        return Err(TrustError::new(
            "REGISTRY_HEAD_SCHEMA",
            format!(
                "Expected registry head schema '{SCHEMA_REGISTRY_HEAD}', got '{}'",
                env.schema
            ),
        ));
    }
    let payload_bytes = BASE64_STD
        .decode(env.payload_b64.as_bytes())
        .map_err(|e| TrustError::new("INVALID_BASE64", format!("Invalid payloadB64: {e}")))?;
    let sig_bytes = BASE64_STD
        .decode(env.sig_b64.as_bytes())
        .map_err(|e| TrustError::new("INVALID_BASE64", format!("Invalid sigB64: {e}")))?;
    if sig_bytes.len() != HYBRID_RAW_SIG_LEN && sig_bytes.len() != ED25519_SIG_LEN {
        return Err(TrustError::new(
            "SIGNATURE_INVALID",
            format!(
                "Expected {HYBRID_RAW_SIG_LEN}-byte hybrid or {ED25519_SIG_LEN}-byte legacy signature in sigB64, got {} bytes",
                sig_bytes.len()
            ),
        ));
    }

    // Verify signature against exact decoded payload bytes BEFORE trusting payload fields.
    let signer = if let Some(ref kid) = env.signer_key_id {
        if !is_lowercase_hex(kid, 32) {
            return Err(TrustError::new(
                "INVALID_DIGEST",
                format!("Invalid signerKeyId '{kid}'"),
            ));
        }
        let (signer, key_mat) = find_registry_signer(trust_store, kid)?;
        key_mat.verify_raw(ROLE_REGISTRY_HEAD, &payload_bytes, &sig_bytes)?;
        signer
    } else {
        let pool = registry_signer_pool(trust_store);
        let mut matched: Option<&TrustedComposer> = None;
        for cand in pool {
            if cand.revoked || trust_store.revoked_key_ids.iter().any(|k| k == &cand.key_id) {
                continue;
            }
            let Ok(key_mat) = extract_signer_key_material(
                "registry signer",
                &cand.key_id,
                cand.algorithm.as_deref(),
                &cand.public_key_hex,
                cand.ml_dsa_65_public_key_hex.as_deref(),
            ) else {
                continue;
            };
            if key_mat
                .verify_raw(ROLE_REGISTRY_HEAD, &payload_bytes, &sig_bytes)
                .is_ok()
            {
                matched = Some(cand);
                break;
            }
        }
        matched.ok_or_else(|| {
            TrustError::new(
                "SIGNATURE_INVALID",
                "Registry head signature did not verify against any trusted registry signer key",
            )
        })?
    };

    check_time_window(
        "registry_signer",
        signer.not_before,
        signer.not_after,
        opts.now_epoch,
    )?;

    let payload = parse_strict_registry_head_payload(&payload_bytes)?;
    if payload.schema != SCHEMA_REGISTRY_HEAD {
        return Err(TrustError::new(
            "REGISTRY_HEAD_SCHEMA",
            format!(
                "Expected payload schema '{SCHEMA_REGISTRY_HEAD}', got '{}'",
                payload.schema
            ),
        ));
    }
    if payload.abi != 2 {
        return Err(TrustError::new(
            "UNSUPPORTED_ABI",
            format!("Expected abi=2 in registry head, got {}", payload.abi),
        ));
    }
    if !is_lowercase_hex(&payload.snapshot_sha, 32) {
        return Err(TrustError::new(
            "INVALID_DIGEST",
            format!("Invalid snapshotSha '{}'", payload.snapshot_sha),
        ));
    }
    if !is_lowercase_hex(&payload.engine_sha, 32) {
        return Err(TrustError::new(
            "INVALID_DIGEST",
            format!("Invalid engineSha '{}'", payload.engine_sha),
        ));
    }
    if opts.check_engine_sha {
        if let Some(pinned) = &trust_store.pinned_engine_sha {
            if pinned != &payload.engine_sha {
                return Err(TrustError::new(
                    "ENGINE_SHA_MISMATCH",
                    format!(
                        "Registry head engineSha {} != pinned trust store engineSha {}",
                        payload.engine_sha, pinned
                    ),
                ));
            }
        }
    }
    if !pattern_matches(&signer.allowed_channels, &payload.channel) {
        return Err(TrustError::new(
            "UNAUTHORIZED_SCOPE",
            format!(
                "Registry signer {} not authorized for channel '{}'",
                signer.key_id, payload.channel
            ),
        ));
    }
    if let Some(ref exp_ch) = opts.expected_channel {
        if &payload.channel != exp_ch {
            return Err(TrustError::new(
                "CHANNEL_MISMATCH",
                format!(
                    "Registry head channel '{}' != expected '{}'",
                    payload.channel, exp_ch
                ),
            ));
        }
    }
    if let Some(min_seq) = opts.min_sequence {
        if payload.sequence < min_seq {
            return Err(TrustError::new(
                "STALE_SEQUENCE",
                format!(
                    "Registry head sequence {} < minimum sequence {min_seq}",
                    payload.sequence
                ),
            ));
        }
    }
    check_time_window(
        "registry_head",
        payload.issued_at,
        payload.expires_at,
        opts.now_epoch,
    )?;

    Ok(payload)
}

/// Verify immutable `registry/{snapshotSha}.json` + detached 96-byte `.sig` (`ROLE_REGISTRY_SNAPSHOT`).
pub fn verify_registry_snapshot_bytes(
    snap_bytes: &[u8],
    sig_bytes: &[u8],
    expected_sha: &str,
    trust_store: &TrustStore,
) -> Result<RegistrySnapshot, TrustError> {
    validate_trust_store(trust_store)?;
    if !is_lowercase_hex(expected_sha, 32) {
        return Err(TrustError::new(
            "INVALID_DIGEST",
            format!("Invalid expected snapshotSha '{expected_sha}'"),
        ));
    }
    let actual_sha = sha256_hex(snap_bytes);
    if actual_sha != expected_sha {
        return Err(TrustError::new(
            "SNAPSHOT_SHA_MISMATCH",
            format!("Registry snapshot SHA-256 {actual_sha} != expected {expected_sha}"),
        ));
    }
    let sig_key_id_hex = hex_encode(&parse_sig_key_id(sig_bytes)?);
    let (_signer, key_mat) = find_registry_signer(trust_store, &sig_key_id_hex)?;
    key_mat.verify_detached(ROLE_REGISTRY_SNAPSHOT, snap_bytes, sig_bytes)?;

    let snap = parse_strict_registry_snapshot(snap_bytes)?;
    if snap.schema != SCHEMA_REGISTRY_SNAPSHOT {
        return Err(TrustError::new(
            "REGISTRY_SNAPSHOT_SCHEMA",
            format!(
                "Expected registry snapshot schema '{SCHEMA_REGISTRY_SNAPSHOT}', got '{}'",
                snap.schema
            ),
        ));
    }
    // Validate pkg_ids index integrity across packages & versions.
    let pkg_ids_len = snap.pkg_ids.len() as u32;
    let versions_len = snap.versions.len() as u32;
    for p in &snap.packages {
        if p.id_idx >= pkg_ids_len {
            return Err(TrustError::new(
                "REGISTRY_SNAPSHOT_SCHEMA",
                format!("Package row idIdx {} out of bounds (pkgIds={pkg_ids_len})", p.id_idx),
            ));
        }
        if let Some(li) = p.latest_idx {
            if li >= versions_len {
                return Err(TrustError::new(
                    "REGISTRY_SNAPSHOT_SCHEMA",
                    format!("Package row latestIdx {li} out of bounds (versions={versions_len})"),
                ));
            }
        }
        if let Some(ci) = p.current_idx {
            if ci >= versions_len {
                return Err(TrustError::new(
                    "REGISTRY_SNAPSHOT_SCHEMA",
                    format!("Package row currentIdx {ci} out of bounds (versions={versions_len})"),
                ));
            }
        }
    }
    for v in &snap.versions {
        if v.id_idx >= pkg_ids_len {
            return Err(TrustError::new(
                "REGISTRY_SNAPSHOT_SCHEMA",
                format!("Version row idIdx {} out of bounds (pkgIds={pkg_ids_len})", v.id_idx),
            ));
        }
        if let Some(ref d) = v.desc_sha {
            if !is_lowercase_hex(d, 32) {
                return Err(TrustError::new(
                    "INVALID_DIGEST",
                    format!("Invalid version descSha '{d}'"),
                ));
            }
        }
        if let Some(ref f) = v.file_sha {
            if !is_lowercase_hex(f, 32) {
                return Err(TrustError::new(
                    "INVALID_DIGEST",
                    format!("Invalid version fileSha '{f}'"),
                ));
            }
        }
    }
    for e in &snap.editions {
        if !is_lowercase_hex(&e.desc_sha, 32) || !is_lowercase_hex(&e.file_sha, 32) {
            return Err(TrustError::new(
                "INVALID_DIGEST",
                format!("Invalid digest in edition row '{}'", e.key),
            ));
        }
    }

    Ok(snap)
}

/// Compact descriptors use the same leaf signer and exact byte frame as SQLite leaves.
pub fn verify_compact(
    payload: &[u8],
    sig: &[u8],
    store: &TrustStore,
    now: u64,
) -> Result<crate::compact::Descriptor, TrustError> {
    validate_trust_store(store)?;
    let (signer, key) = find_leaf_signer(store, &hex_encode(&parse_sig_key_id(sig)?))?;
    check_time_window(
        "leaf_signer",
        signer.not_before,
        signer.not_after,
        Some(now),
    )?;
    if !matches!(key, SignerKeyMaterial::HybridEd25519MlDsa65 { .. }) {
        return Err(TrustError::new("COMPACT_KEY", "hybrid key required"));
    }
    key.verify_detached(ROLE_DESCRIPTOR, payload, sig)?;
    crate::validate_strict_json(payload, crate::MAX_DESCRIPTOR_BYTES, true)?;
    let desc: crate::compact::Descriptor = serde_json::from_slice(payload)
        .map_err(|e| TrustError::new("COMPACT_DESCRIPTOR", e.to_string()))?;
    if !pattern_matches(&signer.allowed_formats, FORMAT_TX_EDITION)
        || !pattern_matches(&signer.allowed_systems, &desc.system)
        || desc.schema != "compact-edition/v1"
        || !is_lowercase_hex(&desc.source_file_sha, 32)
    {
        return Err(TrustError::new(
            "COMPACT_SCOPE",
            "Invalid compact source or signer scope",
        ));
    }
    Ok(desc)
}
