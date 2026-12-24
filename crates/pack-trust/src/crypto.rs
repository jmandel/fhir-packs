//! Ed25519 (`verify_strict`), NIST Post-Quantum Hybrid `Ed25519 + ML-DSA-65` (FIPS 204),
//! SHA-256, hex validation, and §4 signing frame helpers.

use crate::types::{
    TrustError, ED25519_PK_LEN, ED25519_SIG_LEN, FRAME_PREFIX, HYBRID_KEY_ID_DOMAIN,
    HYBRID_RAW_SIG_LEN, HYBRID_SEED_LEN, HYBRID_SIG_LEN, MLDSA65_CONTEXT, MLDSA65_PK_LEN,
    MLDSA65_SIG_LEN, ROLE_DESCRIPTOR, ROLE_LOCK, ROLE_REGISTRY_HEAD, ROLE_REGISTRY_SNAPSHOT,
    SIG_LEN,
};
use ed25519_dalek::{Signature, Signer as _, SigningKey, VerifyingKey};
use fips204::ml_dsa_65;
use fips204::traits::{KeyGen as _, SerDes as _, Signer as _, Verifier as _};
use sha2::{Digest, Sha256};

pub fn sha256_bytes(data: &[u8]) -> [u8; 32] {
    let mut hasher = Sha256::new();
    hasher.update(data);
    hasher.finalize().into()
}

pub fn sha256_hex(data: &[u8]) -> String {
    hex_encode(&sha256_bytes(data))
}

pub fn hex_encode(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        out.push(HEX[(b >> 4) as usize] as char);
        out.push(HEX[(b & 0x0f) as usize] as char);
    }
    out
}

/// Strictly validates `expected_bytes * 2` lowercase hex characters.
pub fn is_lowercase_hex(s: &str, expected_bytes: usize) -> bool {
    s.len() == expected_bytes * 2
        && s.bytes()
            .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

/// Strictly decodes lowercase hex into a fixed-size byte array.
pub fn hex_decode_exact<const N: usize>(s: &str) -> Result<[u8; N], TrustError> {
    if !is_lowercase_hex(s, N) {
        return Err(TrustError::new(
            "INVALID_HEX",
            format!("Expected {} lowercase hex chars, got len {}", N * 2, s.len()),
        ));
    }
    let mut out = [0u8; N];
    let raw = s.as_bytes();
    for i in 0..N {
        let hi = nibble(raw[2 * i])?;
        let lo = nibble(raw[2 * i + 1])?;
        out[i] = (hi << 4) | lo;
    }
    Ok(out)
}

/// Strictly decodes lowercase hex into a boxed fixed-size byte array (keeps large PQ keys off stack).
pub fn hex_decode_exact_boxed<const N: usize>(s: &str) -> Result<Box<[u8; N]>, TrustError> {
    if !is_lowercase_hex(s, N) {
        return Err(TrustError::new(
            "INVALID_HEX",
            format!("Expected {} lowercase hex chars, got len {}", N * 2, s.len()),
        ));
    }
    let mut out = vec![0u8; N];
    let raw = s.as_bytes();
    for i in 0..N {
        let hi = nibble(raw[2 * i])?;
        let lo = nibble(raw[2 * i + 1])?;
        out[i] = (hi << 4) | lo;
    }
    let boxed: Box<[u8; N]> = out
        .into_boxed_slice()
        .try_into()
        .map_err(|_| TrustError::new("INVALID_HEX", "Internal length mismatch"))?;
    Ok(boxed)
}

fn nibble(b: u8) -> Result<u8, TrustError> {
    match b {
        b'0'..=b'9' => Ok(b - b'0'),
        b'a'..=b'f' => Ok(b - b'a' + 10),
        _ => Err(TrustError::new("INVALID_HEX", "Non-lowercase-hex nibble")),
    }
}

/// Legacy classical key ID: `keyID = SHA-256(raw 32-byte Ed25519 public key)`.
pub fn key_id_from_pubkey(pubkey: &[u8; ED25519_PK_LEN]) -> [u8; 32] {
    sha256_bytes(pubkey)
}

/// Domain-separated hybrid key ID binding BOTH Ed25519 (32 B) and ML-DSA-65 (1952 B) public keys:
/// `SHA-256(b"fhir-pack-hybrid-ed25519-mldsa65-v1\0" || ed25519_pk || mldsa65_pk)`.
pub fn key_id_from_hybrid_pubkeys(
    ed25519_pk: &[u8; ED25519_PK_LEN],
    mldsa65_pk: &[u8; MLDSA65_PK_LEN],
) -> [u8; 32] {
    let mut hasher = Sha256::new();
    hasher.update(HYBRID_KEY_ID_DOMAIN);
    hasher.update(ed25519_pk);
    hasher.update(mldsa65_pk);
    hasher.finalize().into()
}

/// Exact §4 signed frame:
/// `ASCII("FHIR-PACK/v1") || 0x00 || role:u8 || keyID:32 || payloadLength:u64LE || payloadBytes`
pub fn build_signing_frame(
    role: u8,
    key_id: &[u8; 32],
    payload: &[u8],
) -> Result<Vec<u8>, TrustError> {
    if !matches!(
        role,
        ROLE_DESCRIPTOR | ROLE_LOCK | ROLE_REGISTRY_HEAD | ROLE_REGISTRY_SNAPSHOT
    ) {
        return Err(TrustError::new(
            "UNSUPPORTED_ROLE",
            format!("Unsupported signing role {role} (expected 1, 2, 3, or 4)"),
        ));
    }
    let mut frame = Vec::with_capacity(FRAME_PREFIX.len() + 1 + 1 + 32 + 8 + payload.len());
    frame.extend_from_slice(FRAME_PREFIX);
    frame.push(0x00);
    frame.push(role);
    frame.extend_from_slice(key_id);
    frame.extend_from_slice(&(payload.len() as u64).to_le_bytes());
    frame.extend_from_slice(payload);
    Ok(frame)
}

/// Deterministic NIST Post-Quantum Hybrid `Ed25519 + ML-DSA-65` (FIPS 204) signing key.
/// Derived from a 64-byte seed (`ed25519_seed(32) || mldsa65_xi_seed(32)` = 128 lowercase hex chars).
pub struct HybridSigningKey {
    ed25519: SigningKey,
    mldsa65_sk: ml_dsa_65::PrivateKey,
    ed25519_pk: [u8; ED25519_PK_LEN],
    mldsa65_pk: Box<[u8; MLDSA65_PK_LEN]>,
    key_id: [u8; 32],
}

impl std::fmt::Debug for HybridSigningKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("HybridSigningKey")
            .field("algorithm", &"ed25519+ml-dsa-65")
            .field("key_id", &self.key_id_hex())
            .finish_non_exhaustive()
    }
}

impl Clone for HybridSigningKey {
    fn clone(&self) -> Self {
        let sk_bytes = self.mldsa65_sk.clone().into_bytes();
        let mldsa65_sk = ml_dsa_65::PrivateKey::try_from_bytes(sk_bytes)
            .expect("valid ML-DSA-65 private key");
        Self {
            ed25519: self.ed25519.clone(),
            mldsa65_sk,
            ed25519_pk: self.ed25519_pk,
            mldsa65_pk: self.mldsa65_pk.clone(),
            key_id: self.key_id,
        }
    }
}

impl HybridSigningKey {
    /// Construct a hybrid `Ed25519 + ML-DSA-65` key pair deterministically from a 64-byte seed.
    pub fn from_seed_64(seed: &[u8; HYBRID_SEED_LEN]) -> Self {
        let mut ed_seed = [0u8; 32];
        let mut ml_seed = [0u8; 32];
        ed_seed.copy_from_slice(&seed[..32]);
        ml_seed.copy_from_slice(&seed[32..64]);

        let ed25519 = SigningKey::from_bytes(&ed_seed);
        let ed25519_pk = ed25519.verifying_key().to_bytes();

        let (ml_pk, mldsa65_sk) = ml_dsa_65::KG::keygen_from_seed(&ml_seed);
        let mldsa65_pk = Box::new(ml_pk.into_bytes());
        let key_id = key_id_from_hybrid_pubkeys(&ed25519_pk, &mldsa65_pk);

        Self {
            ed25519,
            mldsa65_sk,
            ed25519_pk,
            mldsa65_pk,
            key_id,
        }
    }

    /// Construct from a 128-character lowercase hex seed (64 bytes).
    pub fn from_seed_hex(seed_hex: &str) -> Result<Self, TrustError> {
        let seed = hex_decode_exact::<HYBRID_SEED_LEN>(seed_hex)?;
        Ok(Self::from_seed_64(&seed))
    }

    /// Return both raw verifying public keys: `(ed25519_pk[32], mldsa65_pk[1952])`.
    pub fn verifying_keys(&self) -> ([u8; ED25519_PK_LEN], [u8; MLDSA65_PK_LEN]) {
        (self.ed25519_pk, *self.mldsa65_pk)
    }

    pub fn ed25519_public_key_bytes(&self) -> [u8; ED25519_PK_LEN] {
        self.ed25519_pk
    }

    pub fn mldsa65_public_key_bytes(&self) -> &[u8; MLDSA65_PK_LEN] {
        &self.mldsa65_pk
    }

    pub fn key_id(&self) -> [u8; 32] {
        self.key_id
    }

    pub fn key_id_hex(&self) -> String {
        hex_encode(&self.key_id)
    }

    /// Sign `payload` under `role` deterministically, returning the raw 3,373-byte hybrid signature:
    /// `ed25519_sig(64) || mldsa65_sig(3309)` (used in `RegistryHeadEnvelope.sigB64`).
    pub fn sign_raw(&self, role: u8, payload: &[u8]) -> Result<Vec<u8>, TrustError> {
        let frame = build_signing_frame(role, &self.key_id, payload)?;
        let ed_sig: Signature = self.ed25519.sign(&frame);
        let ml_sig = self
            .mldsa65_sk
            .try_sign_with_seed(&[0u8; 32], &frame, MLDSA65_CONTEXT)
            .map_err(|e| TrustError::new("SIGN_ERROR", format!("ML-DSA-65 signing failed: {e}")))?;
        let mut out = Vec::with_capacity(HYBRID_RAW_SIG_LEN);
        out.extend_from_slice(&ed_sig.to_bytes());
        out.extend_from_slice(&ml_sig);
        debug_assert_eq!(out.len(), HYBRID_RAW_SIG_LEN);
        Ok(out)
    }

    /// Sign `payload` under `role` deterministically, returning the 3,405-byte detached `.sig`:
    /// `keyId(32) || ed25519_sig(64) || mldsa65_sig(3309)`.
    pub fn sign_detached(&self, role: u8, payload: &[u8]) -> Result<Vec<u8>, TrustError> {
        let raw = self.sign_raw(role, payload)?;
        let mut out = Vec::with_capacity(HYBRID_SIG_LEN);
        out.extend_from_slice(&self.key_id);
        out.extend_from_slice(&raw);
        debug_assert_eq!(out.len(), HYBRID_SIG_LEN);
        Ok(out)
    }
}

/// Legacy classical Ed25519-only sign helper returning the 96-byte detached `.sig`:
/// `keyID:32 || signature:64`.
pub fn sign_payload(
    signing_key: &SigningKey,
    role: u8,
    payload: &[u8],
) -> Result<[u8; SIG_LEN], TrustError> {
    let pubkey = signing_key.verifying_key().to_bytes();
    let key_id = key_id_from_pubkey(&pubkey);
    let frame = build_signing_frame(role, &key_id, payload)?;
    let sig: Signature = signing_key.sign(&frame);
    let mut out = [0u8; SIG_LEN];
    out[..32].copy_from_slice(&key_id);
    out[32..96].copy_from_slice(&sig.to_bytes());
    Ok(out)
}

/// Extract the 32-byte key ID prefix from a detached `.sig` (either 96-byte legacy Ed25519
/// or 3,405-byte hybrid `Ed25519 + ML-DSA-65`).
pub fn parse_sig_key_id(sig_bytes: &[u8]) -> Result<[u8; 32], TrustError> {
    if sig_bytes.len() != SIG_LEN && sig_bytes.len() != HYBRID_SIG_LEN {
        return Err(TrustError::new(
            "INVALID_SIG_LENGTH",
            format!(
                "Expected {HYBRID_SIG_LEN}-byte hybrid or {SIG_LEN}-byte legacy .sig, got {} bytes",
                sig_bytes.len()
            ),
        ));
    }
    let mut key_id = [0u8; 32];
    key_id.copy_from_slice(&sig_bytes[..32]);
    Ok(key_id)
}

/// Legacy classical Ed25519-only raw 64-byte sign helper.
pub fn sign_payload_raw64(
    signing_key: &SigningKey,
    role: u8,
    payload: &[u8],
) -> Result<([u8; 32], [u8; 64]), TrustError> {
    let pubkey = signing_key.verifying_key().to_bytes();
    let key_id = key_id_from_pubkey(&pubkey);
    let frame = build_signing_frame(role, &key_id, payload)?;
    let sig: Signature = signing_key.sign(&frame);
    Ok((key_id, sig.to_bytes()))
}

/// Verify a raw 64-byte Ed25519 signature over the domain-separated frame for `(pubkey_bytes, role, payload)`.
pub fn verify_raw64_sig(
    pubkey_bytes: &[u8; 32],
    role: u8,
    payload: &[u8],
    sig64: &[u8],
) -> Result<[u8; 32], TrustError> {
    if sig64.len() != ED25519_SIG_LEN {
        return Err(TrustError::new(
            "SIGNATURE_INVALID",
            format!(
                "Expected {ED25519_SIG_LEN}-byte Ed25519 signature, got {} bytes",
                sig64.len()
            ),
        ));
    }
    let key_id = key_id_from_pubkey(pubkey_bytes);
    let frame = build_signing_frame(role, &key_id, payload)?;
    let vk = VerifyingKey::from_bytes(pubkey_bytes)
        .map_err(|e| TrustError::new("INVALID_PUBKEY", format!("Invalid Ed25519 pubkey: {e}")))?;
    let mut raw_sig = [0u8; ED25519_SIG_LEN];
    raw_sig.copy_from_slice(sig64);
    let sig = Signature::from_bytes(&raw_sig);
    vk.verify_strict(&frame, &sig).map_err(|e| {
        TrustError::new(
            "SIGNATURE_INVALID",
            format!("Ed25519 verify_strict failed: {e}"),
        )
    })?;
    Ok(key_id)
}

/// Strictly verify a raw 3,373-byte hybrid `Ed25519 + ML-DSA-65` signature over the domain-separated frame.
/// BOTH Ed25519 (`verify_strict`) AND FIPS 204 ML-DSA-65 (context `b"FHIR-PACK/v1"`) MUST succeed!
pub fn verify_hybrid_raw_sig(
    ed25519_pk: &[u8; ED25519_PK_LEN],
    mldsa65_pk: &[u8; MLDSA65_PK_LEN],
    role: u8,
    payload: &[u8],
    raw_sig: &[u8],
) -> Result<[u8; 32], TrustError> {
    if raw_sig.len() != HYBRID_RAW_SIG_LEN {
        return Err(TrustError::new(
            "SIGNATURE_INVALID",
            format!(
                "Expected {HYBRID_RAW_SIG_LEN}-byte hybrid ed25519+ml-dsa-65 raw signature, got {} bytes",
                raw_sig.len()
            ),
        ));
    }
    let key_id = key_id_from_hybrid_pubkeys(ed25519_pk, mldsa65_pk);
    let frame = build_signing_frame(role, &key_id, payload)?;

    // 1. Verify Ed25519 half strictly
    let ed_vk = VerifyingKey::from_bytes(ed25519_pk)
        .map_err(|e| TrustError::new("INVALID_PUBKEY", format!("Invalid Ed25519 pubkey: {e}")))?;
    let mut ed_sig_bytes = [0u8; ED25519_SIG_LEN];
    ed_sig_bytes.copy_from_slice(&raw_sig[..ED25519_SIG_LEN]);
    let ed_sig = Signature::from_bytes(&ed_sig_bytes);
    ed_vk.verify_strict(&frame, &ed_sig).map_err(|e| {
        TrustError::new(
            "SIGNATURE_INVALID",
            format!("Hybrid Ed25519 verify_strict failed: {e}"),
        )
    })?;

    // 2. Verify ML-DSA-65 (FIPS 204) half with context b"FHIR-PACK/v1"
    let ml_vk = ml_dsa_65::PublicKey::try_from_bytes(*mldsa65_pk).map_err(|e| {
        TrustError::new("INVALID_PUBKEY", format!("Invalid ML-DSA-65 pubkey: {e}"))
    })?;
    let mut ml_sig_bytes = Box::new([0u8; MLDSA65_SIG_LEN]);
    ml_sig_bytes.copy_from_slice(&raw_sig[ED25519_SIG_LEN..HYBRID_RAW_SIG_LEN]);
    if !ml_vk.verify(&frame, &ml_sig_bytes, MLDSA65_CONTEXT) {
        return Err(TrustError::new(
            "SIGNATURE_INVALID",
            "Hybrid ML-DSA-65 (FIPS 204) signature verification failed",
        ));
    }

    Ok(key_id)
}

/// Strictly verify a detached 96-byte classical Ed25519 `.sig` over exact raw payload bytes.
pub fn verify_detached_sig(
    pubkey_bytes: &[u8; 32],
    role: u8,
    payload: &[u8],
    sig_bytes: &[u8],
) -> Result<[u8; 32], TrustError> {
    if sig_bytes.len() != SIG_LEN {
        return Err(TrustError::new(
            "SIGNATURE_INVALID",
            format!("Expected {SIG_LEN}-byte Ed25519 .sig, got {} bytes", sig_bytes.len()),
        ));
    }
    let key_id = parse_sig_key_id(sig_bytes)?;
    let expected_key_id = key_id_from_pubkey(pubkey_bytes);
    if key_id != expected_key_id {
        return Err(TrustError::new(
            "KEY_ID_MISMATCH",
            format!(
                "Signature keyID {} does not match SHA-256(pubkey) {}",
                hex_encode(&key_id),
                hex_encode(&expected_key_id)
            ),
        ));
    }
    verify_raw64_sig(pubkey_bytes, role, payload, &sig_bytes[32..SIG_LEN])
}

/// Strictly verify a detached 3,405-byte hybrid `Ed25519 + ML-DSA-65` `.sig` over exact raw payload bytes.
/// Rejects classical 96-byte signatures immediately!
pub fn verify_hybrid_detached_sig(
    ed25519_pk: &[u8; ED25519_PK_LEN],
    mldsa65_pk: &[u8; MLDSA65_PK_LEN],
    role: u8,
    payload: &[u8],
    sig_bytes: &[u8],
) -> Result<[u8; 32], TrustError> {
    if sig_bytes.len() != HYBRID_SIG_LEN {
        return Err(TrustError::new(
            "SIGNATURE_INVALID",
            format!(
                "Expected {HYBRID_SIG_LEN}-byte hybrid ed25519+ml-dsa-65 .sig, got {} bytes",
                sig_bytes.len()
            ),
        ));
    }
    let key_id = parse_sig_key_id(sig_bytes)?;
    let expected_key_id = key_id_from_hybrid_pubkeys(ed25519_pk, mldsa65_pk);
    if key_id != expected_key_id {
        return Err(TrustError::new(
            "KEY_ID_MISMATCH",
            format!(
                "Signature keyID {} does not match hybrid keyID {}",
                hex_encode(&key_id),
                hex_encode(&expected_key_id)
            ),
        ));
    }
    verify_hybrid_raw_sig(
        ed25519_pk,
        mldsa65_pk,
        role,
        payload,
        &sig_bytes[32..HYBRID_SIG_LEN],
    )
}
