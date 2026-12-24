//! Pure-Rust, `wasm32-unknown-unknown`-compatible cryptographic verification library
//! for composable FHIR offline validation packs (`COMPOSABLE-PACK-SPEC.md` §4).

pub mod crypto;
pub mod merkle;
pub mod strict_json;
pub mod types;
pub mod verify;

pub use crypto::{
    build_signing_frame, hex_decode_exact, hex_encode, is_lowercase_hex, key_id_from_pubkey,
    sha256_bytes, sha256_hex, sign_payload, sign_payload_raw64, verify_detached_sig,
    verify_raw64_sig,
};
pub use merkle::{
    compute_merkle_tree, decode_and_verify_b3tree, encode_b3tree, verify_chunk_proof, MerkleTree,
    ALLOWED_CHUNK_BYTES, DEFAULT_CHUNK_BYTES, LEAF_CHUNK_BYTES,
};
pub use strict_json::{
    parse_strict_descriptor, parse_strict_lock, parse_strict_registry_head_envelope,
    parse_strict_registry_head_payload, parse_strict_registry_snapshot, validate_strict_json,
};
pub use types::{
    DependencyEdge, GapEntry, LeafDescriptor, LockPolicy, MerkleInfo, PackExportEnvelope, PackLock,
    RegistryEditionRow, RegistryHeadEnvelope, RegistryHeadPayload, RegistryHeadVerifyOptions,
    RegistryPackageRow, RegistryPreset, RegistrySnapshot, RegistryVersionRow,
    ResolvedExportIdentity, RouteRow, SequenceRecord, SlotEntry, SlotVerifyStatus, SupplementEdge,
    TrustError, TrustStore, TrustedComposer, TrustedLeafSigner, VerifyOptions, VerifyReport,
    FORMAT_OVERLAY, FORMAT_PKG_LEAF, FORMAT_TX_EDITION, FRAME_PREFIX, MAX_DESCRIPTOR_BYTES,
    MAX_JS_SAFE_INT, MAX_LOCK_BYTES, MAX_REGISTRY_HEAD_BYTES, MAX_REGISTRY_SNAPSHOT_BYTES,
    MAX_ROUTES, MAX_SLOTS, ROLE_DESCRIPTOR, ROLE_LOCK, ROLE_REGISTRY_HEAD,
    ROLE_REGISTRY_SNAPSHOT, SCHEMA_DESCRIPTOR, SCHEMA_LOCK, SCHEMA_PACK_EXPORT,
    SCHEMA_REGISTRY_HEAD, SCHEMA_REGISTRY_SNAPSHOT, SCHEMA_TRUST_STORE, SIG_LEN,
};
pub use verify::{
    sign_registry_head_envelope, verify_composed_pack, verify_descriptor_bytes, verify_lock_bytes,
    verify_registry_head_bytes, verify_registry_snapshot_bytes, FileCheck,
};
