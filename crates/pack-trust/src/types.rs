//! Frozen §4 wire-format types, trust store structures, and verification error/report types.
//!
//! Producer field order is preserved verbatim on every struct so `serde_json::to_vec`
//! emits compact, canonical field order with no trailing newline.

use serde::{Deserialize, Deserializer, Serialize, Serializer};
use std::collections::BTreeMap;
use std::fmt;

pub const FRAME_PREFIX: &[u8] = b"FHIR-PACK/v1";
pub const ROLE_DESCRIPTOR: u8 = 1;
pub const ROLE_LOCK: u8 = 2;
pub const ROLE_REGISTRY_HEAD: u8 = 3;
pub const ROLE_REGISTRY_SNAPSHOT: u8 = 4;
/// Legacy classical Ed25519-only detached `.sig` length (`keyId:32 || ed25519_sig:64`).
pub const SIG_LEN: usize = 96;

/// NIST Post-Quantum Hybrid Ed25519 + ML-DSA-65 (FIPS 204 final) constants.
pub const SIG_ALG_HYBRID: &str = "ed25519+ml-dsa-65";
pub const ED25519_PK_LEN: usize = 32;
pub const ED25519_SIG_LEN: usize = 64;
pub const MLDSA65_PK_LEN: usize = 1952;
pub const MLDSA65_SIG_LEN: usize = 3309;
/// Hybrid raw signature length (`ed25519_sig:64 || mldsa65_sig:3309`), used in `RegistryHeadEnvelope.sigB64`.
pub const HYBRID_RAW_SIG_LEN: usize = ED25519_SIG_LEN + MLDSA65_SIG_LEN;
/// Hybrid detached `.sig` length (`keyId:32 || ed25519_sig:64 || mldsa65_sig:3309`).
pub const HYBRID_SIG_LEN: usize = 32 + HYBRID_RAW_SIG_LEN;
/// Hybrid seed length (`ed25519_seed:32 || mldsa65_xi_seed:32` = 128 lowercase hex chars).
pub const HYBRID_SEED_LEN: usize = 64;
/// FIPS 204 ML-DSA-65 domain separation context string.
pub const MLDSA65_CONTEXT: &[u8] = b"FHIR-PACK/v1";
/// Domain prefix for binding both Ed25519 and ML-DSA-65 public keys into a 32-byte hybrid keyId.
pub const HYBRID_KEY_ID_DOMAIN: &[u8] = b"fhir-pack-hybrid-ed25519-mldsa65-v1\0";

pub const SCHEMA_DESCRIPTOR: &str = "fhir-leaf-descriptor/1";
pub const SCHEMA_LOCK: &str = "fhir-composite/1";
pub const SCHEMA_TRUST_STORE: &str = "fhir-trust-store/1";
pub const SCHEMA_REGISTRY_HEAD: &str = "fhir-registry-head/1";
pub const SCHEMA_REGISTRY_SNAPSHOT: &str = "fhir-registry/2";
pub const SCHEMA_PACK_EXPORT: &str = "fhir-pack-export/1";

pub const FORMAT_PKG_LEAF: &str = "fhir-pkg-leaf/v1";
pub const FORMAT_TX_EDITION: &str = "tx-terminology/1";
pub const FORMAT_OVERLAY: &str = "fhir-vs-overlay/v1";

pub const MAX_SLOTS: usize = 64;
pub const MAX_LOCK_BYTES: usize = 16 * 1024 * 1024;
pub const MAX_DESCRIPTOR_BYTES: usize = 64 * 1024;
pub const MAX_REGISTRY_HEAD_BYTES: usize = 64 * 1024;
pub const MAX_REGISTRY_SNAPSHOT_BYTES: usize = 32 * 1024 * 1024;
pub const MAX_ROUTES: usize = 100_000;
pub const MAX_JS_SAFE_INT: u64 = (1u64 << 53) - 1;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TrustError {
    pub code: String,
    pub message: String,
}

impl TrustError {
    pub fn new(code: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            code: code.into(),
            message: message.into(),
        }
    }
}

impl fmt::Display for TrustError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "[{}] {}", self.code, self.message)
    }
}

impl std::error::Error for TrustError {}

/// Artifact metadata authenticated by the registry snapshot.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct LeafDescriptor {
    pub schema: String,
    pub format: String,
    pub identity: [String; 2],
    pub release: String,
    #[serde(default="pkg_source",skip_serializing_if="is_pkg_source")]
    pub source_kind: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_sha: Option<String>,
    pub builder_sha: String,
    pub file_sha: String,
    pub bytes: u64,
    pub page_bytes: u32,
    #[serde(default="pkg_caps",skip_serializing_if="is_pkg_caps")]
    pub capabilities: Vec<String>,
    pub rights: String,
    pub sqz: Option<crate::sqz::Info>,
}

/// Exact §4 `fhir-composite/1` (`abi = 3`) in required producer field order.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PackLock {
    pub schema: String,
    pub abi: u32,
    pub engine_sha: String,
    pub release: String,
    pub channel: String,
    pub sequence: u64,
    pub issued_at: u64,
    pub expires_at: u64,
    pub roots: Vec<u32>,
    pub slots: Vec<SlotEntry>,
    pub dependencies: Vec<DependencyEdge>,
    pub routes: Vec<RouteRow>,
    pub supplements: Vec<SupplementEdge>,
    pub policy: LockPolicy,
    pub gaps: Vec<GapEntry>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SlotEntry {
    pub slot: u32,
    pub descriptor_sha: String,
    pub signer_key_id: String,
    pub required: bool,
    pub master: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct DependencyEdge {
    pub from_slot: u32,
    pub requested: String,
    pub to_slot: u32,
}

/// Compact 6-tuple route row: `[scope, kind, url, version, slot, rid]`.
/// `scope == 0` is default scope; `version == None` (`null`) is unversioned winner;
/// `slot == 0 && rid == 0` is an explicit tombstone blocking default fallback.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct RouteRow {
    pub scope: u32,
    pub kind: String,
    pub url: String,
    pub version: Option<String>,
    pub slot: u32,
    pub rid: u32,
}

impl Serialize for RouteRow {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        (
            self.scope,
            &self.kind,
            &self.url,
            &self.version,
            self.slot,
            self.rid,
        )
            .serialize(serializer)
    }
}

impl<'de> Deserialize<'de> for RouteRow {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let (scope, kind, url, version, slot, rid) =
            <(u32, String, String, Option<String>, u32, u32)>::deserialize(deserializer)?;
        Ok(Self {
            scope,
            kind,
            url,
            version,
            slot,
            rid,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SupplementEdge {
    pub base_slot: u32,
    pub base_rid: u32,
    pub layer_slot: u32,
    pub layer_rid: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct LockPolicy {
    pub language: String,
    pub timezone: String,
    pub strict: bool,
    pub registry_epoch: String,
    pub system_defaults: Vec<(String, String, u32)>,
    pub parameters: Vec<(String, String)>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct GapEntry {
    pub scope: u32,
    pub rid: u32,
    pub path: String,
    pub target: String,
    pub reason: String,
}

// --- Trust Store Configuration ---

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct TrustStore {
    pub schema: String,
    #[serde(default)]
    pub pinned_engine_sha: Option<String>,
    pub leaf_signers: Vec<TrustedLeafSigner>,
    pub composers: Vec<TrustedComposer>,
    /// Dedicated registry signers (for `ROLE_REGISTRY_HEAD` & `ROLE_REGISTRY_SNAPSHOT`).
    /// When empty, falls back to `composers` for backwards compatibility during transition.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub registry_signers: Vec<TrustedComposer>,
    #[serde(default)]
    pub revoked_key_ids: Vec<String>,
    /// Monotone sequence watermark keyed by `"<composerKeyId>|<channel>|<rootsKey>"`.
    #[serde(default)]
    pub sequence_state: BTreeMap<String, SequenceRecord>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct TrustedLeafSigner {
    pub key_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub algorithm: Option<String>,
    pub public_key_hex: String,
    #[serde(default, skip_serializing_if = "Option::is_none", rename = "mlDsa65PublicKeyHex")]
    pub ml_dsa_65_public_key_hex: Option<String>,
    pub allowed_formats: Vec<String>,
    /// Package IDs or exact prefixes ending in `*`, or `"*"` for any.
    #[serde(default)]
    pub allowed_ids: Vec<String>,
    /// Terminology system URIs or `"*"` for any.
    #[serde(default)]
    pub allowed_systems: Vec<String>,
    /// Allowed rights policy IDs or `"*"` for any.
    #[serde(default)]
    pub allowed_rights: Vec<String>,
    pub not_before: u64,
    pub not_after: u64,
    #[serde(default)]
    pub revoked: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct TrustedComposer {
    pub key_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub algorithm: Option<String>,
    pub public_key_hex: String,
    #[serde(default, skip_serializing_if = "Option::is_none", rename = "mlDsa65PublicKeyHex")]
    pub ml_dsa_65_public_key_hex: Option<String>,
    pub allowed_releases: Vec<String>,
    pub allowed_channels: Vec<String>,
    pub not_before: u64,
    pub not_after: u64,
    #[serde(default)]
    pub revoked: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SequenceRecord {
    pub sequence: u64,
    pub lock_sha: String,
}

#[derive(Debug, Clone, Copy)]
pub struct VerifyOptions {
    /// Current UTC epoch seconds for lock & key time window checks.
    /// If `None`, time window checks are skipped (for deterministic offline test fixtures).
    pub now_epoch: Option<u64>,
    /// Whether to require the lock's `engineSha` to match `trust_store.pinned_engine_sha` if present.
    pub check_engine_sha: bool,
}

impl Default for VerifyOptions {
    fn default() -> Self {
        Self {
            now_epoch: None,
            check_engine_sha: true,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SlotVerifyStatus {
    pub slot: u32,
    pub format: String,
    pub identity: [String; 2],
    pub descriptor_sha: String,
    pub file_sha: String,
    pub bytes: u64,
    pub required: bool,
    pub present: bool,
    pub signer_key_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VerifyReport {
    pub ok: bool,
    pub lock_sha: String,
    pub composer_key_id: String,
    pub release: String,
    pub channel: String,
    pub sequence: u64,
    pub engine_sha: String,
    pub roots: Vec<u32>,
    pub routes_count: usize,
    pub supplements_count: usize,
    pub gaps_count: usize,
    pub slots: Vec<SlotVerifyStatus>,
    pub missing_optional_slots: Vec<u32>,
}

// --- Unified Static Registry & Export Envelope Types (M1) ---

/// Self-contained signed envelope stored at `releases/v1/registry.json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RegistryHeadEnvelope {
    pub schema: String,
    pub payload_b64: String,
    pub sig_b64: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub signer_key_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub delegation: Option<serde_json::Value>,
}

/// Exact decoded payload bytes covered by `RegistryHeadEnvelope.sig_b64` (`ROLE_REGISTRY_HEAD`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RegistryHeadPayload {
    pub schema: String,
    pub channel: String,
    pub sequence: u64,
    pub issued_at: u64,
    pub expires_at: u64,
    pub snapshot_sha: String,
    pub engine_sha: String,
    pub abi: u32,
    pub composer_revision: u32,
    pub trust_epoch: String,
    pub minimum_host_revision: u32,
}

/// Options for verifying `releases/v1/registry.json`.
#[derive(Debug, Clone, Default)]
pub struct RegistryHeadVerifyOptions {
    /// If set, require `payload.channel == expected_channel`.
    pub expected_channel: Option<String>,
    /// If set, require `payload.sequence >= min_sequence` (rollback defense).
    pub min_sequence: Option<u64>,
    /// Current UTC epoch seconds for key and head validity windows. `None` skips clock checks.
    pub now_epoch: Option<u64>,
    /// Whether to require `payload.engine_sha` to match `trust_store.pinned_engine_sha` if present.
    pub check_engine_sha: bool,
}

/// Immutable signed registry snapshot stored at `registry/{snapshotSha}.json{,.sig}` (`fhir-registry/2`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RegistrySnapshot {
    #[serde(default,skip_serializing_if="std::collections::BTreeMap::is_empty")]
    pub artifacts: std::collections::BTreeMap<String, LeafDescriptor>,
    #[serde(default,skip_serializing_if="Option::is_none")]
    pub ambient_tx: Option<AmbientTx>,
    pub schema: String,
    pub snapshot_revision: u32,
    pub generated_at: u64,
    pub composer_revision: u32,
    pub pkg_ids: Vec<String>,
    pub packages: Vec<RegistryPackageRow>,
    pub versions: Vec<RegistryVersionRow>,
    pub editions: Vec<RegistryEditionRow>,
    pub presets: Vec<RegistryPreset>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RegistryPackageRow {
    pub id_idx: u32,
    #[serde(default,skip_serializing_if="String::is_empty")]
    pub title: String,
    pub canonical: String,
    pub releases: Vec<String>,
    pub latest_idx: Option<u32>,
    pub current_idx: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RegistryVersionRow {
    pub id_idx: u32,
    pub version: String,
    pub channel: String,
    #[serde(default,skip_serializing_if="Option::is_none")]
    pub build_id: Option<String>,
    pub release: String,
    pub status: String,
    pub desc_sha: Option<String>,
    pub file_sha: Option<String>,
    pub file_size: Option<u64>,
    #[serde(default,skip_serializing_if="Vec::is_empty")]
    pub compose_graph_spans: Vec<[u64; 2]>,
    #[serde(default,skip_serializing_if="Vec::is_empty")]
    pub deps: Vec<[String; 2]>,
    #[serde(skip)]
    pub external_systems: Vec<String>,
    pub edition_families_mask: u32,
    #[serde(default,skip_serializing_if="Option::is_none")]
    pub published_at: Option<u64>,
    #[serde(default,skip_serializing_if="Option::is_none")]
    pub failure_reason: Option<String>,
    /// Exact published-root dependency preflight, independent of terminology coverage.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ready: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unresolvable_reason: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RegistryEditionRow {
    pub key: String,
    pub system: String,
    pub version: String,
    pub edition_id: String,
    pub release: String,
    pub desc_sha: String,
    pub file_sha: String,
    pub file_size: u64,
    pub chunk_bytes: u32,
    pub availability: String,
    pub default_rank: Option<u32>,
    pub aliases: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RegistryPreset {
    pub id: String,
    pub label: String,
    pub roots: Vec<String>,
    pub release: String,
    pub default_editions: Vec<String>,
    pub description: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ResolvedExportIdentity {
    pub slot: u32,
    pub format: String,
    pub identity: [String; 2],
    pub descriptor_sha: String,
    pub file_sha: String,
    pub required: bool,
}

/// Versioned export envelope (`fhir-pack-export/1`) wrapping a locally composed ABI-2 lock.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PackExportEnvelope {
    pub schema: String,
    pub request: serde_json::Value,
    pub resolved: Vec<ResolvedExportIdentity>,
    pub registry_sha: String,
    pub engine_sha: String,
    pub composer_revision: u32,
    pub policy: LockPolicy,
    pub lock: PackLock,
}

#[derive(Debug,Clone,PartialEq,Eq,Serialize,Deserialize,Default)]
#[serde(rename_all="camelCase",deny_unknown_fields)]
pub struct AmbientTx {
    pub default_code_system_versions: std::collections::BTreeMap<String, String>,
    pub leaves: Vec<AmbientLeaf>,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AmbientLeaf {
    pub desc_sha: String,
    pub identity: [String; 2],
    // Tiny signed locator index. No graph or body reads until first use.
    pub entries: Vec<(u32, String, String, Option<String>, Option<String>)>,
}

const PKG_CAPS:[&str;4]=["fhir-pkg-leaf/v1","cs-importer/11","vs-importer/4","compose-graph/1"];
fn pkg_caps()->Vec<String>{PKG_CAPS.map(String::from).into()}
fn is_pkg_caps(v:&[String])->bool{v==PKG_CAPS}
fn pkg_source()->String{"tree-v1".into()}
fn is_pkg_source(v:&str)->bool{v=="tree-v1"}
