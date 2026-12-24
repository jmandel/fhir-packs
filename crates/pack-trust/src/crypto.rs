//! Ed25519 (`verify_strict`), SHA-256, hex validation, and §4 signing frame helpers.

use crate::types::{
    TrustError, FRAME_PREFIX, ROLE_DESCRIPTOR, ROLE_LOCK, ROLE_REGISTRY_HEAD,
    ROLE_REGISTRY_SNAPSHOT, SIG_LEN,
};
use ed25519_dalek::{Signature, Signer, SigningKey, VerifyingKey};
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

/// Strictly validates 64-character lowercase hex digest.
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
            format!("Expected {} lowercase hex chars, got '{}'", N * 2, s),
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

fn nibble(b: u8) -> Result<u8, TrustError> {
    match b {
        b'0'..=b'9' => Ok(b - b'0'),
        b'a'..=b'f' => Ok(b - b'a' + 10),
        _ => Err(TrustError::new("INVALID_HEX", "Non-lowercase-hex nibble")),
    }
}

/// `keyID = SHA-256(raw 32-byte Ed25519 public key)`.
pub fn key_id_from_pubkey(pubkey: &[u8; 32]) -> [u8; 32] {
    sha256_bytes(pubkey)
}

/// Exact §4 signed frame:
/// `ASCII("FHIR-PACK/v1") || 0x00 || role:u8 || keyID:32 || payloadLength:u64LE || payloadBytes`
pub fn build_signing_frame(role: u8, key_id: &[u8; 32], payload: &[u8]) -> Result<Vec<u8>, TrustError> {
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

/// Sign raw payload bytes with an Ed25519 `SigningKey`, returning the 96-byte detached `.sig`:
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

/// Extract the 32-byte key ID prefix from a detached 96-byte `.sig`.
pub fn parse_sig_key_id(sig_bytes: &[u8]) -> Result<[u8; 32], TrustError> {
    if sig_bytes.len() != SIG_LEN {
        return Err(TrustError::new(
            "INVALID_SIG_LENGTH",
            format!("Expected {SIG_LEN}-byte .sig, got {} bytes", sig_bytes.len()),
        ));
    }
    let mut key_id = [0u8; 32];
    key_id.copy_from_slice(&sig_bytes[..32]);
    Ok(key_id)
}

/// Sign raw payload bytes returning the raw 64-byte Ed25519 signature over the domain-separated frame.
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
    if sig64.len() != 64 {
        return Err(TrustError::new(
            "INVALID_SIG_LENGTH",
            format!("Expected 64-byte Ed25519 signature, got {} bytes", sig64.len()),
        ));
    }
    let key_id = key_id_from_pubkey(pubkey_bytes);
    let frame = build_signing_frame(role, &key_id, payload)?;
    let vk = VerifyingKey::from_bytes(pubkey_bytes)
        .map_err(|e| TrustError::new("INVALID_PUBKEY", format!("Invalid Ed25519 pubkey: {e}")))?;
    let mut raw_sig = [0u8; 64];
    raw_sig.copy_from_slice(sig64);
    let sig = Signature::from_bytes(&raw_sig);
    vk.verify_strict(&frame, &sig)
        .map_err(|e| TrustError::new("SIGNATURE_INVALID", format!("Ed25519 verify_strict failed: {e}")))?;
    Ok(key_id)
}

/// Strictly verify a detached 96-byte `.sig` over exact raw payload bytes using `verify_strict`.
pub fn verify_detached_sig(
    pubkey_bytes: &[u8; 32],
    role: u8,
    payload: &[u8],
    sig_bytes: &[u8],
) -> Result<[u8; 32], TrustError> {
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
    let frame = build_signing_frame(role, &key_id, payload)?;
    let vk = VerifyingKey::from_bytes(pubkey_bytes)
        .map_err(|e| TrustError::new("INVALID_PUBKEY", format!("Invalid Ed25519 pubkey: {e}")))?;
    let mut raw_sig = [0u8; 64];
    raw_sig.copy_from_slice(&sig_bytes[32..96]);
    let sig = Signature::from_bytes(&raw_sig);
    vk.verify_strict(&frame, &sig)
        .map_err(|e| TrustError::new("SIGNATURE_INVALID", format!("Ed25519 verify_strict failed: {e}")))?;
    Ok(key_id)
}
