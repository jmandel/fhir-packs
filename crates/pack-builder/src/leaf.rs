//! Deterministic `fhir-pkg-leaf/v1` package leaf compiler and `tx-terminology/1` edition descriptor signer.
//!
//! Strictly implements `COMPOSABLE-PACK-SPEC.md` §2 & §4:
//! - Exact 21-table DDL (`manifest`, `entry`, `body`, `edge`, `route`, `listed` + frozen `tx-wt`
//!   `PACKAGE_SCHEMA` importer 11 + `VALUE_SET_SCHEMA` v4 omitting duplicate `meta`).
//! - `PRAGMA page_size=4096; PRAGMA encoding='UTF-8'; PRAGMA user_version=1; PRAGMA journal_mode=DELETE; VACUUM; PRAGMA integrity_check;`
//! - Exact original JSON bytes in `body.raw_deflate` (no narrative stripping, no cross-package pins).
//! - Deterministic `tree-v1` source hashing and deterministic insertion order.
//! - Streaming one-file-at-a-time processing for bounded RSS even on 883 MB VSAC packages.

use crate::metrics;
use flate2::write::{DeflateEncoder, GzEncoder};
use flate2::Compression;
use pack_compose::{
    decode_compose_graph_parts, encode_compose_graph_parts, GraphEdgeRow, GraphEntryRow,
    LeafGraphInput,
};
use pack_trust::merkle::{
    build_tree_from_leaves, compute_b3top, encode_b3tree, hash_leaf, B3TOP_MIN_LEAVES,
    DEFAULT_CHUNK_BYTES, LEAF_CHUNK_BYTES,
};
use pack_trust::{
    hex_encode, sha256_bytes, sha256_hex, HybridSigningKey, LeafDescriptor, MerkleInfo,
    FORMAT_PKG_LEAF, FORMAT_TX_EDITION, HYBRID_SEED_LEN, ROLE_DESCRIPTOR, SCHEMA_DESCRIPTOR,
};
use regex::Regex;
use rusqlite::{params, Connection, OpenFlags};
use rust_stemmers::{Algorithm, Stemmer};
use serde::Serialize;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::{LazyLock, OnceLock};
use std::time::Instant;
use unicode_normalization::UnicodeNormalization;

pub const LEAF_PAGE_SIZE: u32 = 4096;
pub const CS_IMPORTER_REV: u32 = 11;
pub const VS_IMPORTER_REV: u32 = 4;
pub const LARGE_LISTED_THRESHOLD: usize = 200;

const FHIR_SD_PREFIX: &str = "http://hl7.org/fhir/StructureDefinition/";
const ADDITIONAL_BINDING_EXT: &str =
    "http://hl7.org/fhir/tools/StructureDefinition/additional-binding";
const IMPOSE_PROFILE_EXT: &str =
    "http://hl7.org/fhir/StructureDefinition/structuredefinition-imposeProfile";
const DEFAULT_TYPE_EXT: &str =
    "http://hl7.org/fhir/StructureDefinition/elementdefinition-defaulttype";
const FHIR_TYPE_EXT: &str =
    "http://hl7.org/fhir/StructureDefinition/structuredefinition-fhir-type";

/// Exact §2 21-table `fhir-pkg-leaf/v1` DDL ordered HOT-BEFORE-COLD so `VACUUM` packs
/// hot mount/dispatch/terminology-header tables contiguously at the very front of the file,
/// followed by hot-clustered `body`, followed by cold concept/word/listed tables!
pub const LEAF_HOT_COLD_SCHEMA: &str = "
-- Tier 1: Hottest mount, dispatch, and graph metadata
CREATE TABLE manifest(
 singleton INTEGER PRIMARY KEY CHECK(singleton=1), format TEXT NOT NULL,
 vid TEXT NOT NULL, fhir TEXT NOT NULL, source_sha BLOB NOT NULL CHECK(length(source_sha)=32),
 package_json TEXT NOT NULL, entry_count INTEGER NOT NULL, cs_rev INTEGER NOT NULL,
 vs_rev INTEGER NOT NULL, complete INTEGER NOT NULL CHECK(complete=1));
CREATE TABLE compose_graph(
 part INTEGER PRIMARY KEY, plain_len INTEGER NOT NULL, raw_deflate BLOB NOT NULL);
CREATE TABLE meta (key TEXT PRIMARY KEY,value TEXT NOT NULL) WITHOUT ROWID;
CREATE TABLE route(
 rid INTEGER PRIMARY KEY, kind TEXT NOT NULL, url TEXT NOT NULL, version TEXT,
 cs_idx INTEGER, vs_row INTEGER);
CREATE TABLE entry(
 rid INTEGER PRIMARY KEY, file TEXT NOT NULL UNIQUE, kind TEXT NOT NULL, id TEXT,
 url TEXT, version TEXT, supplements TEXT, content TEXT, derivation TEXT,
 identifiers TEXT, other INTEGER NOT NULL, plain_len INTEGER NOT NULL,
 source_sha BLOB NOT NULL CHECK(length(source_sha)=32), cs_idx INTEGER, vs_row INTEGER);
CREATE TABLE edge(
 rid INTEGER NOT NULL, seq INTEGER NOT NULL, kind TEXT NOT NULL, target TEXT NOT NULL,
 path TEXT NOT NULL, flags INTEGER NOT NULL, PRIMARY KEY(rid,seq)) WITHOUT ROWID;

-- Tier 2: Hot terminology startup headers
CREATE TABLE p_header (cs_idx INTEGER PRIMARY KEY,file TEXT NOT NULL,slot INTEGER NOT NULL,
  count INTEGER NOT NULL,resource TEXT NOT NULL,languages TEXT NOT NULL,declared TEXT NOT NULL,word_languages TEXT NOT NULL,
  dynamic_known INTEGER NOT NULL);
CREATE TABLE p_complete (file TEXT PRIMARY KEY) WITHOUT ROWID;
CREATE TABLE value_set(row INTEGER PRIMARY KEY, file TEXT NOT NULL,
  id TEXT,url TEXT,version TEXT,name TEXT,title TEXT,status TEXT,description TEXT,publisher TEXT,date TEXT,
  defined INTEGER NOT NULL,costly INTEGER NOT NULL,contains_at INTEGER,summary INTEGER NOT NULL,
  extra TEXT,imports TEXT,include_systems TEXT);

-- Tier 3: Deflated original JSON bodies (clustered with ubiquitous FHIR core SDs at front rids)
CREATE TABLE body(rid INTEGER PRIMARY KEY, raw_deflate BLOB NOT NULL);

-- Tier 4: Cold terminology bodies, enumerations, and concept/word indices
CREATE TABLE value_set_body(row INTEGER PRIMARY KEY, metadata TEXT NOT NULL, definition TEXT);
CREATE TABLE listed(
 vs_row INTEGER NOT NULL, origin INTEGER NOT NULL, clause INTEGER NOT NULL,
 system TEXT NOT NULL, version TEXT NOT NULL, code TEXT NOT NULL, ordinal INTEGER NOT NULL,
 display TEXT, flags INTEGER NOT NULL, detail TEXT,
 PRIMARY KEY(vs_row,origin,clause,system,version,code,ordinal)) WITHOUT ROWID;
CREATE TABLE p_source (cs_idx INTEGER PRIMARY KEY,json TEXT NOT NULL);
CREATE TABLE p_concept (cs_idx INTEGER NOT NULL,ord INTEGER NOT NULL,nest INTEGER,code TEXT NOT NULL,
  active INTEGER NOT NULL,PRIMARY KEY (cs_idx,ord)) WITHOUT ROWID;
CREATE TABLE p_node (cs_idx INTEGER NOT NULL,ord INTEGER NOT NULL,json TEXT NOT NULL,
  PRIMARY KEY (cs_idx,ord)) WITHOUT ROWID;
CREATE TABLE p_parent (cs_idx INTEGER NOT NULL,ord INTEGER NOT NULL,seq INTEGER NOT NULL,code TEXT NOT NULL,
  PRIMARY KEY (cs_idx,ord,seq)) WITHOUT ROWID;
CREATE TABLE p_child (cs_idx INTEGER NOT NULL,ord INTEGER NOT NULL,seq INTEGER NOT NULL,code TEXT NOT NULL,
  PRIMARY KEY (cs_idx,ord,seq)) WITHOUT ROWID;
CREATE TABLE p_value (cs_idx INTEGER NOT NULL,name TEXT NOT NULL,value TEXT NOT NULL,ord INTEGER NOT NULL,derived INTEGER NOT NULL);
CREATE TABLE p_word (cs_idx INTEGER NOT NULL,lang TEXT NOT NULL,word TEXT NOT NULL,stem TEXT NOT NULL,ids BLOB NOT NULL,
  PRIMARY KEY (cs_idx,lang,word)) WITHOUT ROWID;
CREATE TABLE p_code (cs_idx INTEGER NOT NULL,lc TEXT NOT NULL,ord INTEGER NOT NULL,
  PRIMARY KEY (cs_idx,lc,ord)) WITHOUT ROWID;
CREATE TABLE p_known (cs_idx INTEGER NOT NULL,ord INTEGER NOT NULL,not_selectable TEXT,status TEXT,inactive INTEGER NOT NULL,
  deprecated INTEGER NOT NULL,PRIMARY KEY (cs_idx,ord)) WITHOUT ROWID;
CREATE TABLE p_walk (cs_idx INTEGER PRIMARY KEY,value TEXT NOT NULL);
";

/// All 4 secondary indexes placed at the tail of sqlite_schema so hot primary tables stay contiguous at the front.
pub const LEAF_COLD_INDEXES: &str = "
CREATE INDEX entry_url ON entry(kind,url,version,rid);
CREATE INDEX listed_order ON listed(vs_row,origin,clause,ordinal);
CREATE INDEX p_value_name ON p_value(cs_idx,name,value,derived,ord);
CREATE INDEX p_word_stem ON p_word(cs_idx,lang,stem);
";

/// Ubiquitous core FHIR StructureDefinitions clustered at the very front of `body` (rid = 1..).
const HOT_CORE_SD_ORDER: &[&str] = &[
    "StructureDefinition-Resource.json",
    "StructureDefinition-DomainResource.json",
    "StructureDefinition-Element.json",
    "StructureDefinition-BackboneElement.json",
    "StructureDefinition-DataType.json",
    "StructureDefinition-PrimitiveType.json",
    "StructureDefinition-Patient.json",
    "StructureDefinition-Observation.json",
    "StructureDefinition-Condition.json",
    "StructureDefinition-MedicationRequest.json",
    "StructureDefinition-Identifier.json",
    "StructureDefinition-HumanName.json",
    "StructureDefinition-Address.json",
    "StructureDefinition-ContactPoint.json",
    "StructureDefinition-CodeableConcept.json",
    "StructureDefinition-Coding.json",
    "StructureDefinition-Reference.json",
    "StructureDefinition-Period.json",
    "StructureDefinition-Quantity.json",
    "StructureDefinition-SimpleQuantity.json",
    "StructureDefinition-Meta.json",
    "StructureDefinition-Narrative.json",
    "StructureDefinition-Extension.json",
    "StructureDefinition-string.json",
    "StructureDefinition-code.json",
    "StructureDefinition-uri.json",
    "StructureDefinition-url.json",
    "StructureDefinition-canonical.json",
    "StructureDefinition-id.json",
    "StructureDefinition-boolean.json",
    "StructureDefinition-date.json",
    "StructureDefinition-dateTime.json",
    "StructureDefinition-instant.json",
    "StructureDefinition-time.json",
    "StructureDefinition-decimal.json",
    "StructureDefinition-integer.json",
    "StructureDefinition-positiveInt.json",
    "StructureDefinition-unsignedInt.json",
    "StructureDefinition-markdown.json",
    "StructureDefinition-oid.json",
    "StructureDefinition-uuid.json",
    "StructureDefinition-base64Binary.json",
    "StructureDefinition-xhtml.json",
];

fn hot_file_rank(rel_file: &str) -> (u8, usize, &str) {
    if let Some(pos) = HOT_CORE_SD_ORDER.iter().position(|&f| f == rel_file) {
        return (0, pos, rel_file);
    }
    if rel_file.starts_with("StructureDefinition-") {
        (1, 0, rel_file)
    } else if rel_file.starts_with("ValueSet-") {
        (2, 0, rel_file)
    } else if rel_file.starts_with("CodeSystem-") {
        (3, 0, rel_file)
    } else {
        (4, 0, rel_file)
    }
}

const REST_COLUMNS: [&str; 9] = [
    "id",
    "url",
    "version",
    "name",
    "title",
    "status",
    "description",
    "publisher",
    "date",
];

/// Pinned deterministic builder digest for reproducible builds (v4: include canonical example Questionnaires).
pub fn builder_sha_hex() -> String {
    sha256_hex(b"pack-builder/fhir-pkg-leaf-v1/cs11/vs4/sqlite-page4096/hotcold-v4-composegraph-questionnaires")
}

/// Resolve a NIST Post-Quantum Hybrid `Ed25519 + ML-DSA-65` signing key (128-hex 64-byte seed)
/// from `--key-env` or `--key`.
pub fn resolve_signing_key(
    key_arg: Option<&str>,
    key_env: Option<&str>,
    default_seed: Option<&str>,
) -> Result<HybridSigningKey, String> {
    if let Some(env_name) = key_env {
        let val = std::env::var(env_name).map_err(|_| {
            format!("Environment variable '{env_name}' not set (required by --key-env)")
        })?;
        return parse_signing_key(val.trim());
    }
    if let Some(seed) = key_arg {
        return parse_signing_key(seed.trim());
    }
    if let Some(def) = default_seed {
        return parse_signing_key(def);
    }
    Err("Hybrid signing key required: provide --key-env <ENV_VAR> or --key <128-hex-seed>".into())
}

/// Parse a 64-byte (128-hex) hybrid `Ed25519 + ML-DSA-65` signing seed.
pub fn parse_signing_key(seed_hex: &str) -> Result<HybridSigningKey, String> {
    HybridSigningKey::from_seed_hex(seed_hex)
        .map_err(|e| format!("Invalid 128-hex hybrid ed25519+ml-dsa-65 seed: {e}"))
}

/// Generate a fresh ephemeral 64-byte hybrid `Ed25519 + ML-DSA-65` key pair from OS randomness (`/dev/urandom`).
pub fn generate_ephemeral_hybrid_signing_key() -> Result<(HybridSigningKey, [u8; HYBRID_SEED_LEN]), String> {
    use std::io::Read;
    let mut seed = [0u8; HYBRID_SEED_LEN];
    let mut f = fs::File::open("/dev/urandom")
        .map_err(|e| format!("open /dev/urandom for ephemeral key: {e}"))?;
    f.read_exact(&mut seed)
        .map_err(|e| format!("read /dev/urandom for ephemeral key: {e}"))?;
    let hk = HybridSigningKey::from_seed_64(&seed);
    Ok((hk, seed))
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LeafBuildReport {
    pub format: String,
    pub identity: [String; 2],
    pub descriptor_sha: String,
    pub signer_key_id: String,
    pub source_sha: String,
    pub file_sha: String,
    pub cas_path: String,
    pub descriptor_path: String,
    pub merkle_root: Option<String>,
    pub b3tree_path: Option<String>,
    pub b3tree_bytes: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub b3top_path: Option<String>,
    pub b3top_bytes: u64,
    pub bytes: u64,
    pub gzip_bytes: u64,
    pub entries: usize,
    pub routes: usize,
    pub edges: usize,
    pub code_systems: usize,
    pub cs_concepts: usize,
    pub value_sets: usize,
    pub listed_rows: usize,
    pub compose_graph_parts: usize,
    pub compose_graph_plain_bytes: u64,
    pub compose_graph_deflated_bytes: u64,
    pub compose_graph_spans: Vec<[u64; 2]>,
    pub resources: metrics::ResourceUsage,
}

/// Read `entry`, `edge`, and `manifest.package_json` from a leaf SQLite DB, encode into
/// `compose_graph(part, plain_len, raw_deflate)` parts (<= 1 MiB decoded per part), insert them,
/// and assert exact round-trip equality with the SQL tables before sealing the leaf!
pub fn populate_and_verify_compose_graph(tx: &rusqlite::Transaction<'_>) -> Result<(usize, u64, u64), String> {
    let pkg_json_str: String = tx
        .query_row("SELECT package_json FROM manifest WHERE singleton=1", [], |r| r.get(0))
        .map_err(|e| format!("compose_graph read manifest.package_json: {e}"))?;
    let val: Value = serde_json::from_str(&pkg_json_str)
        .map_err(|e| format!("compose_graph parse package_json: {e}"))?;
    let is_examples = val.get("type").and_then(Value::as_str) == Some("fhir.examples");
    let mut deps: Vec<[String; 2]> = Vec::new();
    if let Some(obj) = val.get("dependencies").and_then(Value::as_object) {
        for (k, v) in obj {
            let ver = match v {
                Value::String(s) => s.clone(),
                other => other.to_string(),
            };
            deps.push([k.clone(), ver]);
        }
    }
    deps.sort();

    let mut entries: Vec<GraphEntryRow> = Vec::new();
    {
        let mut stmt = tx
            .prepare("SELECT rid, kind, url, version, supplements, content FROM entry ORDER BY rid")
            .map_err(|e| format!("compose_graph prepare entry: {e}"))?;
        let mut rows = stmt.query([]).map_err(|e| format!("compose_graph query entry: {e}"))?;
        while let Some(r) = rows.next().map_err(|e| format!("compose_graph next entry: {e}"))? {
            entries.push(GraphEntryRow {
                rid: r.get::<_, i64>(0).map_err(|e| format!("rid: {e}"))? as u32,
                kind: r.get(1).map_err(|e| format!("kind: {e}"))?,
                url: r.get(2).map_err(|e| format!("url: {e}"))?,
                version: r.get(3).map_err(|e| format!("version: {e}"))?,
                supplements: r.get(4).map_err(|e| format!("supplements: {e}"))?,
                content: r.get(5).map_err(|e| format!("content: {e}"))?,
            });
        }
    }

    let mut edges: Vec<GraphEdgeRow> = Vec::new();
    {
        let mut stmt = tx
            .prepare("SELECT rid, seq, kind, target, path, flags FROM edge ORDER BY rid, seq")
            .map_err(|e| format!("compose_graph prepare edge: {e}"))?;
        let mut rows = stmt.query([]).map_err(|e| format!("compose_graph query edge: {e}"))?;
        while let Some(r) = rows.next().map_err(|e| format!("compose_graph next edge: {e}"))? {
            edges.push(GraphEdgeRow {
                rid: r.get::<_, i64>(0).map_err(|e| format!("edge rid: {e}"))? as u32,
                seq: r.get::<_, i64>(1).map_err(|e| format!("edge seq: {e}"))? as u32,
                kind: r.get(2).map_err(|e| format!("edge kind: {e}"))?,
                target: r.get(3).map_err(|e| format!("edge target: {e}"))?,
                path: r.get(4).map_err(|e| format!("edge path: {e}"))?,
                flags: r.get::<_, i64>(5).map_err(|e| format!("edge flags: {e}"))? as u32,
            });
        }
    }

    let sql_graph = LeafGraphInput {
        entries,
        edges,
        deps: Some(deps),
        is_examples,
    };

    let parts = encode_compose_graph_parts(&sql_graph)
        .map_err(|e| format!("encode_compose_graph_parts: {e}"))?;

    let mut total_plain = 0u64;
    let mut total_deflated = 0u64;
    {
        let mut ins = tx
            .prepare("INSERT INTO compose_graph(part, plain_len, raw_deflate) VALUES(?1,?2,?3)")
            .map_err(|e| format!("prepare compose_graph insert: {e}"))?;
        for (part, plain_len, deflated) in &parts {
            total_plain += *plain_len as u64;
            total_deflated += deflated.len() as u64;
            ins.execute(params![*part as i64, *plain_len as i64, deflated])
                .map_err(|e| format!("insert compose_graph part {part}: {e}"))?;
        }
    }

    // Strict self-verification: read back from SQLite and verify exact equality with SQL entry/edge!
    let mut readback: Vec<(u32, Vec<u8>)> = Vec::new();
    {
        let mut stmt = tx
            .prepare("SELECT part, raw_deflate FROM compose_graph ORDER BY part")
            .map_err(|e| format!("verify compose_graph select: {e}"))?;
        let mut rows = stmt.query([]).map_err(|e| format!("verify compose_graph query: {e}"))?;
        while let Some(r) = rows.next().map_err(|e| format!("verify compose_graph next: {e}"))? {
            let p = r.get::<_, i64>(0).map_err(|e| format!("part: {e}"))? as u32;
            let blob: Vec<u8> = r.get(1).map_err(|e| format!("blob: {e}"))?;
            readback.push((p, blob));
        }
    }
    let slices: Vec<(u32, &[u8])> = readback
        .iter()
        .map(|(p, b)| (*p, b.as_slice()))
        .collect();
    let decoded = decode_compose_graph_parts(&slices)
        .map_err(|e| format!("verify compose_graph decode failed: {e}"))?;
    if decoded != sql_graph {
        return Err("compose_graph self-verification FAILED: decoded graph != SQL entry/edge".into());
    }

    Ok((parts.len(), total_plain, total_deflated))
}

/// Compute aligned byte spans covering `sqlite_schema`, `manifest`, and `compose_graph` pages
/// using SQLite's `dbstat` virtual table, rounded to `chunk_bytes` (e.g. 32768) boundaries and merged.
pub fn compute_compose_graph_spans(db_path: &Path, chunk_bytes: u32) -> Result<Vec<[u64; 2]>, String> {
    let file_len = fs::metadata(db_path)
        .map_err(|e| format!("stat {}: {e}", db_path.display()))?
        .len();
    if file_len == 0 {
        return Ok(vec![]);
    }
    let db = Connection::open_with_flags(
        db_path,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
    .map_err(|e| format!("open {} for dbstat: {e}", db_path.display()))?;
    let page_size: u64 = db
        .query_row("PRAGMA page_size;", [], |r| r.get::<_, i64>(0))
        .map_err(|e| format!("pragma page_size: {e}"))? as u64;
    let chunk = (chunk_bytes.max(1)) as u64;

    let mut stmt = db
        .prepare("SELECT pageno FROM dbstat WHERE name IN ('sqlite_schema', 'manifest', 'compose_graph') ORDER BY pageno")
        .map_err(|e| format!("prepare dbstat: {e}"))?;
    let mut rows = stmt.query([]).map_err(|e| format!("query dbstat: {e}"))?;
    let mut spans: Vec<[u64; 2]> = Vec::new();
    while let Some(r) = rows.next().map_err(|e| format!("next dbstat: {e}"))? {
        let pageno = r.get::<_, i64>(0).map_err(|e| format!("pageno: {e}"))? as u64;
        if pageno == 0 {
            continue;
        }
        let byte_start = (pageno - 1) * page_size;
        let byte_end = (pageno * page_size).min(file_len);
        let aligned_start = (byte_start / chunk) * chunk;
        let aligned_end = byte_end.div_ceil(chunk).saturating_mul(chunk).min(file_len);
        if let Some(last) = spans.last_mut() {
            if aligned_start <= last[1] {
                if aligned_end > last[1] {
                    last[1] = aligned_end;
                }
                continue;
            }
        }
        spans.push([aligned_start, aligned_end]);
    }
    Ok(spans)
}

/// Write an unsigned descriptor draft `<descSha>.unsigned.json` for isolated untrusted build jobs.
pub fn write_unsigned_descriptor_to(
    descriptors_dir: &Path,
    desc: &LeafDescriptor,
) -> Result<(String, PathBuf), String> {
    let desc_bytes =
        serde_json::to_vec(desc).map_err(|e| format!("serialize descriptor: {e}"))?;
    let desc_sha = sha256_hex(&desc_bytes);
    fs::create_dir_all(descriptors_dir)
        .map_err(|e| format!("mkdir {}: {e}", descriptors_dir.display()))?;
    let dest = descriptors_dir.join(format!("{desc_sha}.unsigned.json"));
    let tmp = descriptors_dir.join(format!(".{desc_sha}.unsigned.json.tmp"));
    fs::write(&tmp, &desc_bytes).map_err(|e| format!("write {}: {e}", tmp.display()))?;
    fs::rename(&tmp, &dest).map_err(|e| format!("rename {}: {e}", dest.display()))?;
    Ok((desc_sha, dest))
}

fn member_of_regex() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r#"memberOf\s*\(\s*['"]([^'"]+)['"]\s*\)"#).unwrap())
}

// Preserve TEXT affinity for small values. FPZ1 blobs carry the original byte
// count followed by raw DEFLATE. The prefix and length count towards savings.
fn cold(text: String) -> Result<rusqlite::types::Value, String> {
    if (1024..=256*1024*1024).contains(&text.len()) {
        let data = deflate_raw(text.as_bytes())?;
        if data.len()+8 < text.len() {
            let mut blob = b"FPZ1".to_vec();
            blob.extend_from_slice(&(text.len() as u32).to_le_bytes());
            blob.extend_from_slice(&data);
            return Ok(blob.into());
        }
    }
    Ok(text.into())
}

#[test]
fn fpz1_threshold_and_roundtrip() {
    use rusqlite::types::Value as Sql;
    use std::io::Read;
    assert_eq!(cold("x".repeat(1023)).unwrap(), Sql::Text("x".repeat(1023)));
    let text = "ä".repeat(512);
    let Sql::Blob(blob) = cold(text.clone()).unwrap() else { panic!("missing FPZ1") };
    assert_eq!(&blob[..4], b"FPZ1");
    assert_eq!(u32::from_le_bytes(blob[4..8].try_into().unwrap()), 1024);
    assert!(blob.len() < text.len());
    let mut decoded = String::new();
    flate2::read::DeflateDecoder::new(&blob[8..]).read_to_string(&mut decoded).unwrap();
    assert_eq!(decoded, text);
}

pub fn deflate_raw(data: &[u8]) -> Result<Vec<u8>, String> {
    let mut enc = DeflateEncoder::new(Vec::with_capacity(data.len() / 4 + 64), Compression::new(6));
    enc.write_all(data)
        .map_err(|e| format!("deflate write failed: {e}"))?;
    enc.finish()
        .map_err(|e| format!("deflate finish failed: {e}"))
}

/// Streaming `tree-v1` directory hash (§2):
/// sorted relative UTF-8 paths and raw files, each prefixed by its u64 LE byte length.
/// Rejects symlinks, duplicates, and path traversal.
pub fn hash_directory_tree_v1(root: &Path) -> Result<[u8; 32], String> {
    let mut rel_paths: Vec<(String, PathBuf)> = Vec::new();
    collect_tree_files(root, root, &mut rel_paths)?;
    rel_paths.sort_by(|a, b| a.0.as_bytes().cmp(b.0.as_bytes()));
    for w in rel_paths.windows(2) {
        if w[0].0 == w[1].0 {
            return Err(format!("Duplicate relative path in tree-v1: {}", w[0].0));
        }
    }
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; 64 * 1024];
    for (rel, full) in &rel_paths {
        let meta = fs::symlink_metadata(full)
            .map_err(|e| format!("stat {}: {e}", full.display()))?;
        if meta.file_type().is_symlink() {
            return Err(format!("Symlink forbidden in tree-v1: {}", full.display()));
        }
        let len = meta.len();
        hasher.update((rel.len() as u64).to_le_bytes());
        hasher.update(rel.as_bytes());
        hasher.update(len.to_le_bytes());
        let mut f = File::open(full).map_err(|e| format!("open {}: {e}", full.display()))?;
        let mut read_total = 0u64;
        loop {
            let n = f
                .read(&mut buf)
                .map_err(|e| format!("read {}: {e}", full.display()))?;
            if n == 0 {
                break;
            }
            hasher.update(&buf[..n]);
            read_total += n as u64;
        }
        if read_total != len {
            return Err(format!(
                "File length changed during tree-v1 hash: {}",
                full.display()
            ));
        }
    }
    Ok(hasher.finalize().into())
}

fn collect_tree_files(
    root: &Path,
    cur: &Path,
    out: &mut Vec<(String, PathBuf)>,
) -> Result<(), String> {
    let mut entries: Vec<PathBuf> = fs::read_dir(cur)
        .map_err(|e| format!("read_dir {}: {e}", cur.display()))?
        .map(|r| r.map(|e| e.path()))
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| format!("read_dir entry {}: {e}", cur.display()))?;
    entries.sort();
    for path in entries {
        let meta = fs::symlink_metadata(&path)
            .map_err(|e| format!("symlink_metadata {}: {e}", path.display()))?;
        if meta.file_type().is_symlink() {
            return Err(format!("Symlink forbidden in tree-v1: {}", path.display()));
        }
        if meta.is_dir() {
            // Skip example/ directory from package tree hashing? No, hash entire package/ dir cleanly.
            collect_tree_files(root, &path, out)?;
        } else if meta.is_file() {
            let rel = path
                .strip_prefix(root)
                .map_err(|e| format!("strip_prefix: {e}"))?;
            let mut comps = Vec::new();
            for c in rel.components() {
                match c {
                    std::path::Component::Normal(s) => {
                        let s_str = s
                            .to_str()
                            .ok_or_else(|| format!("Non-UTF8 path: {}", path.display()))?;
                        if s_str.contains("..") {
                            return Err(format!("Path traversal segment: {s_str}"));
                        }
                        comps.push(s_str);
                    }
                    _ => {
                        return Err(format!(
                            "Disallowed path component in tree-v1: {}",
                            path.display()
                        ));
                    }
                }
            }
            out.push((comps.join("/"), path));
        }
    }
    Ok(())
}

/// Stream SHA-256, optional BLAKE3 chunked Merkle tree (+ flat `.b3tree` leaf bytes),
/// and optional gzipped size of a file on disk using the specified `chunk_bytes`.
pub fn hash_file_streaming_chunked(
    path: &Path,
    compute_merkle: bool,
    chunk_bytes: u32,
    compute_gzip_size: bool,
) -> Result<([u8; 32], u64, Option<MerkleInfo>, Option<Vec<u8>>, u64), String> {
    let mut f = File::open(path).map_err(|e| format!("open {}: {e}", path.display()))?;
    let mut sha = Sha256::new();
    let mut buf = vec![0u8; 256 * 1024];
    let mut total = 0u64;
    struct CountingWriter(u64);
    impl Write for CountingWriter {
        fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
            self.0 += buf.len() as u64;
            Ok(buf.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    let mut gz = if compute_gzip_size {
        Some(GzEncoder::new(CountingWriter(0), Compression::default()))
    } else {
        None
    };

    loop {
        let n = f
            .read(&mut buf)
            .map_err(|e| format!("read {}: {e}", path.display()))?;
        if n == 0 {
            break;
        }
        sha.update(&buf[..n]);
        if let Some(ref mut enc) = gz {
            enc.write_all(&buf[..n])
                .map_err(|e| format!("gzip count failed: {e}"))?;
        }
        total += n as u64;
    }
    let sha_raw: [u8; 32] = sha.finalize().into();
    let gzip_bytes = if let Some(enc) = gz {
        enc.finish()
            .map_err(|e| format!("gzip finish failed: {e}"))?
            .0
    } else {
        0
    };

    let (merkle, b3tree_bytes) = if compute_merkle && total > 0 {
        let chunk_size = chunk_bytes as usize;
        let mut f2 = File::open(path).map_err(|e| format!("reopen {}: {e}", path.display()))?;
        let mut cbuf = vec![0u8; chunk_size];
        let mut leaves = Vec::new();
        let mut idx = 0u64;
        loop {
            let mut filled = 0usize;
            while filled < chunk_size {
                let n = f2
                    .read(&mut cbuf[filled..])
                    .map_err(|e| format!("read merkle: {e}"))?;
                if n == 0 {
                    break;
                }
                filled += n;
            }
            if filled == 0 {
                break;
            }
            let h = hash_leaf(&sha_raw, idx, &cbuf[..filled]).map_err(|e| e.to_string())?;
            leaves.push(h);
            idx += 1;
        }
        let b3 = encode_b3tree(&leaves);
        let tree =
            build_tree_from_leaves(leaves, total, chunk_bytes).map_err(|e| e.to_string())?;
        (
            Some(MerkleInfo {
                algorithm: "blake3-tree-v1".into(),
                chunk_bytes,
                root: hex_encode(&tree.root()),
            }),
            Some(b3),
        )
    } else {
        (None, None)
    };

    Ok((sha_raw, total, merkle, b3tree_bytes, gzip_bytes))
}

pub fn hash_file_streaming(
    path: &Path,
    compute_merkle: bool,
    compute_gzip_size: bool,
) -> Result<([u8; 32], u64, Option<MerkleInfo>, Option<Vec<u8>>, u64), String> {
    hash_file_streaming_chunked(path, compute_merkle, DEFAULT_CHUNK_BYTES, compute_gzip_size)
}

/// Atomically publish geometry-versioned `<merkle_dir>/<file_sha>.<chunk_bytes>.b3tree`
/// (plus legacy `<merkle_dir>/<file_sha>.b3tree`), and when `leaf_count > B3TOP_MIN_LEAVES` (512),
/// also emit the depth-7 upper-level Merkle proof index `<merkle_dir>/<file_sha>.<chunk_bytes>.b3top`
/// (plus legacy `<merkle_dir>/<file_sha>.b3top`) right beside it.
pub fn publish_b3tree_and_top(
    merkle_dir: &Path,
    file_sha_hex: &str,
    b3_bytes: &[u8],
    file_bytes: u64,
    chunk_bytes: u32,
) -> Result<(PathBuf, Option<(PathBuf, u64)>), String> {
    let b3tree_path = publish_b3tree_chunked(merkle_dir, file_sha_hex, chunk_bytes, b3_bytes)?;
    let leaf_count = b3_bytes.len() / 32;
    if leaf_count > B3TOP_MIN_LEAVES && b3_bytes.len() % 32 == 0 {
        let mut leaves = Vec::with_capacity(leaf_count);
        for chunk in b3_bytes.chunks_exact(32) {
            let mut h = [0u8; 32];
            h.copy_from_slice(chunk);
            leaves.push(h);
        }
        let tree = build_tree_from_leaves(leaves, file_bytes, chunk_bytes)
            .map_err(|e| format!("rebuild merkle tree for b3top: {e}"))?;
        let b3top = compute_b3top(&tree);
        let top_ver_dest = merkle_dir.join(format!("{file_sha_hex}.{chunk_bytes}.b3top"));
        let top_ver_tmp = merkle_dir.join(format!(".{file_sha_hex}.{chunk_bytes}.b3top.tmp"));
        fs::write(&top_ver_tmp, &b3top)
            .map_err(|e| format!("write {}: {e}", top_ver_tmp.display()))?;
        fs::rename(&top_ver_tmp, &top_ver_dest)
            .map_err(|e| format!("rename {}: {e}", top_ver_dest.display()))?;

        let top_dest = merkle_dir.join(format!("{file_sha_hex}.b3top"));
        let top_tmp = merkle_dir.join(format!(".{file_sha_hex}.b3top.tmp"));
        fs::write(&top_tmp, &b3top).map_err(|e| format!("write {}: {e}", top_tmp.display()))?;
        fs::rename(&top_tmp, &top_dest)
            .map_err(|e| format!("rename {}: {e}", top_dest.display()))?;
        Ok((b3tree_path, Some((top_ver_dest, b3top.len() as u64))))
    } else {
        Ok((b3tree_path, None))
    }
}

/// Atomically publish geometry-versioned `<merkle_dir>/<file_sha>.<chunk_bytes>.b3tree`
/// and legacy `<merkle_dir>/<file_sha>.b3tree`.
pub fn publish_b3tree_chunked(
    merkle_dir: &Path,
    file_sha_hex: &str,
    chunk_bytes: u32,
    b3_bytes: &[u8],
) -> Result<PathBuf, String> {
    fs::create_dir_all(merkle_dir)
        .map_err(|e| format!("mkdir {}: {e}", merkle_dir.display()))?;
    let ver_dest = merkle_dir.join(format!("{file_sha_hex}.{chunk_bytes}.b3tree"));
    let ver_tmp = merkle_dir.join(format!(".{file_sha_hex}.{chunk_bytes}.b3tree.tmp"));
    fs::write(&ver_tmp, b3_bytes).map_err(|e| format!("write {}: {e}", ver_tmp.display()))?;
    fs::rename(&ver_tmp, &ver_dest).map_err(|e| format!("rename {}: {e}", ver_dest.display()))?;

    let legacy_dest = merkle_dir.join(format!("{file_sha_hex}.b3tree"));
    let legacy_tmp = merkle_dir.join(format!(".{file_sha_hex}.b3tree.tmp"));
    fs::write(&legacy_tmp, b3_bytes).map_err(|e| format!("write {}: {e}", legacy_tmp.display()))?;
    fs::rename(&legacy_tmp, &legacy_dest)
        .map_err(|e| format!("rename {}: {e}", legacy_dest.display()))?;
    Ok(ver_dest)
}

/// Atomically publish `<merkle_dir>/<file_sha>.b3tree`.
pub fn publish_b3tree(
    merkle_dir: &Path,
    file_sha_hex: &str,
    b3_bytes: &[u8],
) -> Result<PathBuf, String> {
    fs::create_dir_all(merkle_dir)
        .map_err(|e| format!("mkdir {}: {e}", merkle_dir.display()))?;
    let dest = merkle_dir.join(format!("{file_sha_hex}.b3tree"));
    let tmp = merkle_dir.join(format!(".{file_sha_hex}.b3tree.tmp"));
    fs::write(&tmp, b3_bytes).map_err(|e| format!("write {}: {e}", tmp.display()))?;
    fs::rename(&tmp, &dest).map_err(|e| format!("rename {}: {e}", dest.display()))?;
    Ok(dest)
}

/// Atomically publish file `src_tmp` to `<cas>/sha256/<aa>/<sha_hex>` without overwriting.
pub fn publish_cas_file(cas_dir: &Path, src_tmp: &Path, file_sha_hex: &str) -> Result<PathBuf, String> {
    let dir = cas_dir.join("sha256").join(&file_sha_hex[..2]);
    fs::create_dir_all(&dir).map_err(|e| format!("mkdir {}: {e}", dir.display()))?;
    let dest = dir.join(file_sha_hex);
    if dest.is_file() {
        // Verify existing CAS file matches exact hash, never overwrite blindly.
        let (existing_sha, _, _, _, _) = hash_file_streaming(&dest, false, false)?;
        if hex_encode(&existing_sha) != file_sha_hex {
            return Err(format!(
                "CAS integrity violation: existing {} has wrong SHA-256",
                dest.display()
            ));
        }
        let _ = fs::remove_file(src_tmp);
        return Ok(dest);
    }
    fs::rename(src_tmp, &dest).or_else(|_| {
        fs::copy(src_tmp, &dest).map_err(|e| format!("copy to CAS {}: {e}", dest.display()))?;
        let _ = fs::remove_file(src_tmp);
        Ok::<(), String>(())
    })?;
    Ok(dest)
}

/// Write signed descriptor JSON + 3,405-byte hybrid detached `.sig` into `descriptors_dir`.
pub fn write_signed_descriptor_to(
    descriptors_dir: &Path,
    desc: &LeafDescriptor,
    signing_key: &HybridSigningKey,
) -> Result<(String, String, PathBuf), String> {
    let desc_bytes =
        serde_json::to_vec(desc).map_err(|e| format!("serialize descriptor: {e}"))?;
    let desc_sha = sha256_hex(&desc_bytes);
    let sig = signing_key
        .sign_detached(ROLE_DESCRIPTOR, &desc_bytes)
        .map_err(|e| format!("sign descriptor: {e}"))?;
    let signer_key_id = signing_key.key_id_hex();

    fs::create_dir_all(descriptors_dir)
        .map_err(|e| format!("mkdir {}: {e}", descriptors_dir.display()))?;
    let desc_path = descriptors_dir.join(format!("{desc_sha}.json"));
    let sig_path = descriptors_dir.join(format!("{desc_sha}.json.sig"));

    let tmp_d = descriptors_dir.join(format!(".{desc_sha}.json.tmp"));
    let tmp_s = descriptors_dir.join(format!(".{desc_sha}.json.sig.tmp"));
    fs::write(&tmp_d, &desc_bytes).map_err(|e| format!("write {}: {e}", tmp_d.display()))?;
    fs::write(&tmp_s, sig).map_err(|e| format!("write {}: {e}", tmp_s.display()))?;
    fs::rename(&tmp_d, &desc_path).map_err(|e| format!("rename {}: {e}", desc_path.display()))?;
    fs::rename(&tmp_s, &sig_path).map_err(|e| format!("rename {}: {e}", sig_path.display()))?;

    Ok((desc_sha, signer_key_id, desc_path))
}

/// Write signed descriptor JSON + 3,405-byte hybrid detached `.sig` into `<cas>/descriptors/`.
pub fn write_signed_descriptor(
    cas_dir: &Path,
    desc: &LeafDescriptor,
    signing_key: &HybridSigningKey,
) -> Result<(String, String, PathBuf), String> {
    write_signed_descriptor_to(&cas_dir.join("descriptors"), desc, signing_key)
}

fn is_conformance_resource(rt: &str, has_url: bool) -> bool {
    if matches!(
        rt,
        "StructureDefinition"
            | "ValueSet"
            | "CodeSystem"
            | "SearchParameter"
            | "CapabilityStatement"
            | "OperationDefinition"
            | "CompartmentDefinition"
            | "ImplementationGuide"
            | "ConceptMap"
            | "NamingSystem"
            | "StructureMap"
            | "GraphDefinition"
            | "MessageDefinition"
            | "Questionnaire"
            | "ActorDefinition"
            | "Requirements"
            | "SubscriptionTopic"
    ) {
        return true;
    }
    has_url && !matches!(rt, "Bundle" | "ExampleScenario" | "Patient" | "Observation")
}

/// Compile one exact FHIR package directory into a deterministic `fhir-pkg-leaf/v1` `.sqlite`
/// stored in CAS + signed `fhir-leaf-descriptor/1`.
#[allow(clippy::too_many_arguments)]
pub fn build_package_leaf(
    pkg_dir_root: &Path,
    cas_dir: &Path,
    signing_key: &HybridSigningKey,
    release_override: Option<&str>,
    rights: &str,
    compute_merkle: bool,
    compute_gzip_size: bool,
) -> Result<LeafBuildReport, String> {
    build_package_leaf_into(
        pkg_dir_root,
        cas_dir,
        &cas_dir.join("descriptors"),
        &cas_dir.join("merkle"),
        signing_key,
        release_override,
        rights,
        compute_merkle,
        LEAF_CHUNK_BYTES,
        compute_gzip_size,
    )
}

#[allow(clippy::too_many_arguments)]
pub fn build_package_leaf_into(
    pkg_dir_root: &Path,
    cas_dir: &Path,
    descriptors_dir: &Path,
    merkle_dir: &Path,
    signing_key: &HybridSigningKey,
    release_override: Option<&str>,
    rights: &str,
    compute_merkle: bool,
    chunk_bytes: u32,
    compute_gzip_size: bool,
) -> Result<LeafBuildReport, String> {
    build_package_leaf_into_opt(
        pkg_dir_root,
        cas_dir,
        descriptors_dir,
        merkle_dir,
        Some(signing_key),
        release_override,
        rights,
        compute_merkle,
        chunk_bytes,
        compute_gzip_size,
    )
}

#[allow(clippy::too_many_arguments)]
pub fn build_package_leaf_into_opt(
    pkg_dir_root: &Path,
    cas_dir: &Path,
    descriptors_dir: &Path,
    merkle_dir: &Path,
    signing_key: Option<&HybridSigningKey>,
    release_override: Option<&str>,
    rights: &str,
    compute_merkle: bool,
    chunk_bytes: u32,
    compute_gzip_size: bool,
) -> Result<LeafBuildReport, String> {
    let t_start = Instant::now();
    let cpu_start = metrics::cpu_snapshot();

    let pkg_sub = pkg_dir_root.join("package");
    let manifest_path = pkg_sub.join("package.json");
    if !manifest_path.is_file() {
        return Err(format!(
            "Package directory missing package/package.json: {}",
            pkg_dir_root.display()
        ));
    }

    // 1. Compute deterministic tree-v1 source digest over `package/`
    let source_sha_raw = hash_directory_tree_v1(&pkg_sub)?;
    let source_sha_hex = hex_encode(&source_sha_raw);

    // 2. Parse package.json
    let manifest_raw = fs::read(&manifest_path)
        .map_err(|e| format!("read {}: {e}", manifest_path.display()))?;
    let manifest_val: Value = serde_json::from_slice(&manifest_raw)
        .map_err(|e| format!("parse {}: {e}", manifest_path.display()))?;
    let pkg_id = manifest_val
        .get("name")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| format!("package.json missing 'name' in {}", manifest_path.display()))?
        .to_string();
    let pkg_ver = manifest_val
        .get("version")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| format!("package.json missing 'version' in {}", manifest_path.display()))?
        .to_string();
    let vid = format!("{pkg_id}#{pkg_ver}");
    let fhir_version = manifest_val
        .get("fhirVersions")
        .and_then(Value::as_array)
        .and_then(|a| a.first())
        .and_then(Value::as_str)
        .unwrap_or("4.0.1")
        .to_string();
    let release = release_override
        .map(str::to_owned)
        .unwrap_or_else(|| fhir_release_label(&fhir_version));
    let package_json_compact = serde_json::to_string(&manifest_val)
        .map_err(|e| format!("serialize package.json: {e}"))?;

    // 3. Collect all `.json` resource files in `package/` (other=0) and `package/other/` (other=1)
    //    Sort in deterministic hot-first order so ubiquitous core SDs occupy the lowest rids
    //    at the very front of the `body` B-tree!
    let mut files: Vec<(String, PathBuf, i64)> = Vec::new();
    collect_package_json_files(&pkg_sub, "", 0, &mut files)?;
    let other_dir = pkg_sub.join("other");
    if other_dir.is_dir() {
        collect_package_json_files(&other_dir, "other/", 1, &mut files)?;
    }
    files.sort_by(|a, b| hot_file_rank(&a.0).cmp(&hot_file_rank(&b.0)));
    // Referenced example Questionnaires are executable definitions. Never
    // let them shadow the main package or feed clinical examples into TX.
    let example = pkg_sub.join("example");
    if example.is_dir() {
        let start = files.len();
        collect_package_json_files(&example, "example/", 1, &mut files)?;
        files[start..].sort_by(|a, b| a.0.cmp(&b.0));
    }
    let mut questionnaires = std::collections::HashSet::new();

    // 4. Create temp SQLite DB in `<cas>/.tmp/`
    let tmp_dir = cas_dir.join(".tmp");
    fs::create_dir_all(&tmp_dir).map_err(|e| format!("mkdir {}: {e}", tmp_dir.display()))?;
    let tmp_path = tmp_dir.join(format!(
        "leaf-{}-{}.sqlite.tmp",
        vid.replace(['/', '#', ':'], "_"),
        std::process::id()
    ));
    if tmp_path.exists() {
        let _ = fs::remove_file(&tmp_path);
    }

    let mut entry_count = 0usize;
    let mut route_count = 0usize;
    let mut edge_count = 0usize;
    let mut cs_count = 0usize;
    let mut cs_concepts_total = 0usize;
    let mut vs_count = 0usize;
    let mut listed_total = 0usize;
    let (cg_parts, cg_plain_bytes, cg_deflated_bytes): (usize, u64, u64);

    {
        let mut db = Connection::open(&tmp_path)
            .map_err(|e| format!("open tmp sqlite {}: {e}", tmp_path.display()))?;
        db.execute_batch(&format!(
            "PRAGMA page_size = {LEAF_PAGE_SIZE};
             PRAGMA encoding = 'UTF-8';
             PRAGMA journal_mode = OFF;
             PRAGMA synchronous = OFF;
             PRAGMA temp_store = MEMORY;
             PRAGMA cache_size = -16384;"
        ))
        .map_err(|e| format!("pragmas: {e}"))?;

        db.execute_batch(LEAF_HOT_COLD_SCHEMA)
            .map_err(|e| format!("LEAF_HOT_COLD_SCHEMA: {e}"))?;

        let tx = db
            .transaction()
            .map_err(|e| format!("begin transaction: {e}"))?;

        tx.execute(
            "INSERT INTO meta(key,value) VALUES('importer',?1),('vs_importer',?2)",
            params![CS_IMPORTER_REV.to_string(), VS_IMPORTER_REV.to_string()],
        )
        .map_err(|e| format!("insert meta: {e}"))?;

        {
            let mut stmt_entry = tx
                .prepare(
                    "INSERT INTO entry(rid,file,kind,id,url,version,supplements,content,derivation,identifiers,other,plain_len,source_sha,cs_idx,vs_row)
                     VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15)",
                )
                .map_err(|e| format!("prepare entry: {e}"))?;
            let mut stmt_body = tx
                .prepare("INSERT INTO body(rid,raw_deflate) VALUES(?1,?2)")
                .map_err(|e| format!("prepare body: {e}"))?;
            let mut stmt_route = tx
                .prepare(
                    "INSERT INTO route(rid,kind,url,version,cs_idx,vs_row) VALUES(?1,?2,?3,?4,?5,?6)",
                )
                .map_err(|e| format!("prepare route: {e}"))?;
            let mut stmt_edge = tx
                .prepare(
                    "INSERT INTO edge(rid,seq,kind,target,path,flags) VALUES(?1,?2,?3,?4,?5,?6)",
                )
                .map_err(|e| format!("prepare edge: {e}"))?;
            let mut stmt_listed = tx
                .prepare(
                    "INSERT INTO listed(vs_row,origin,clause,system,version,code,ordinal,display,flags,detail)
                     VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10)",
                )
                .map_err(|e| format!("prepare listed: {e}"))?;
            let mut stmt_vs = tx
                .prepare(
                    "INSERT INTO value_set VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16,?17,?18)",
                )
                .map_err(|e| format!("prepare value_set: {e}"))?;
            let mut stmt_vs_body = tx
                .prepare("INSERT INTO value_set_body VALUES(?1,?2,?3)")
                .map_err(|e| format!("prepare value_set_body: {e}"))?;

            let mut next_rid: i64 = 0;
            let mut next_cs_idx: i64 = 0;
            let mut next_vs_row: i64 = 0;

            for (rel_file, full_path, is_other) in &files {
                let raw_bytes = fs::read(full_path)
                    .map_err(|e| format!("read {}: {e}", full_path.display()))?;
                let val: Value = match serde_json::from_slice(&raw_bytes) {
                    Ok(v) => v,
                    Err(_) => continue,
                };
                let Some(rt) = val
                    .get("resourceType")
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty())
                    .map(str::to_owned)
                else {
                    continue;
                };
                let url = non_empty_str(val.get("url"));
                if !is_conformance_resource(&rt, url.is_some()) {
                    continue;
                }

                let example = rel_file.starts_with("example/");
                if rt == "Questionnaire" && url.is_some() {
                    let key = (url.clone(), non_empty_str(val.get("version")));
                    if !questionnaires.insert(key) && example {
                        continue;
                    }
                } else if example {
                    continue;
                }
                next_rid += 1;
                let rid = next_rid;
                entry_count += 1;

                let id = non_empty_str(val.get("id"));
                let version = non_empty_str(val.get("version"));
                let supplements = non_empty_str(val.get("supplements"));
                let content = non_empty_str(val.get("content"));
                let derivation = non_empty_str(val.get("derivation"));
                let identifiers = match rt.as_str() {
                    "NamingSystem" => val.get("uniqueId").map(|v| v.to_string()),
                    "CodeSystem" => val.get("identifier").map(|v| v.to_string()),
                    _ => None,
                };

                let entry_sha = sha256_bytes(&raw_bytes);
                let compressed = deflate_raw(&raw_bytes)?;

                let mut cs_idx_opt: Option<i64> = None;
                let mut vs_row_opt: Option<i64> = None;

                // Populate edges (before mutating/moving `val`)
                let mut edges_buf: Vec<EdgeRec> = Vec::new();
                extract_edges(&rt, &val, &mut edges_buf);

                // Populate frozen package_store tables for CodeSystem (non-supplement) & ValueSet
                if rt == "CodeSystem" && supplements.is_none() {
                    next_cs_idx += 1;
                    let cs_idx = next_cs_idx;
                    cs_idx_opt = Some(cs_idx);
                    cs_count += 1;
                    let added = insert_package_code_system(&tx, cs_idx, rel_file, 0, &val)?;
                    cs_concepts_total += added;
                } else if rt == "ValueSet" {
                    next_vs_row += 1;
                    let vs_row = next_vs_row;
                    vs_row_opt = Some(vs_row);
                    vs_count += 1;
                    let (listed_n, clause_edges) = insert_package_value_set(
                        &mut stmt_vs,
                        &mut stmt_vs_body,
                        &mut stmt_listed,
                        vs_row,
                        rel_file,
                        &val,
                    )?;
                    listed_total += listed_n;
                    edges_buf.extend(clause_edges);
                }

                // Insert entry + body + route + edges
                stmt_entry
                    .execute(params![
                        rid,
                        rel_file,
                        rt,
                        id,
                        url,
                        version,
                        supplements,
                        content,
                        derivation,
                        identifiers,
                        is_other,
                        raw_bytes.len() as i64,
                        &entry_sha[..],
                        cs_idx_opt,
                        vs_row_opt,
                    ])
                    .map_err(|e| format!("insert entry {rel_file}: {e}"))?;

                stmt_body
                    .execute(params![rid, compressed])
                    .map_err(|e| format!("insert body {rel_file}: {e}"))?;

                if let Some(ref u) = url {
                    stmt_route
                        .execute(params![rid, rt, u, version, cs_idx_opt, vs_row_opt])
                        .map_err(|e| format!("insert route {rel_file}: {e}"))?;
                    route_count += 1;
                }

                for (seq, ed) in edges_buf.into_iter().enumerate() {
                    stmt_edge
                        .execute(params![
                            rid,
                            seq as i64,
                            ed.kind,
                            ed.target,
                            ed.path,
                            ed.flags as i64
                        ])
                        .map_err(|e| format!("insert edge {rel_file}: {e}"))?;
                    edge_count += 1;
                }
            }
        }

        // Write singleton manifest row
        tx.execute(
            "INSERT INTO manifest(singleton,format,vid,fhir,source_sha,package_json,entry_count,cs_rev,vs_rev,complete)
             VALUES(1,?1,?2,?3,?4,?5,?6,?7,?8,1)",
            params![
                FORMAT_PKG_LEAF,
                vid,
                fhir_version,
                &source_sha_raw[..],
                package_json_compact,
                entry_count as i64,
                CS_IMPORTER_REV as i64,
                VS_IMPORTER_REV as i64,
            ],
        )
        .map_err(|e| format!("insert manifest: {e}"))?;

        // Populate front-of-file compose_graph table and verify exact equality with SQL entry/edge!
        let (p_cnt, p_plain, p_defl) = populate_and_verify_compose_graph(&tx)?;
        cg_parts = p_cnt;
        cg_plain_bytes = p_plain;
        cg_deflated_bytes = p_defl;

        tx.execute_batch(LEAF_COLD_INDEXES)
            .map_err(|e| format!("LEAF_COLD_INDEXES: {e}"))?;

        tx.commit().map_err(|e| format!("commit leaf tx: {e}"))?;

        // Finalize deterministic read-only SQLite image (§2)
        db.execute_batch(
            "PRAGMA user_version = 1;
             PRAGMA journal_mode = DELETE;
             VACUUM;",
        )
        .map_err(|e| format!("finalize leaf DB: {e}"))?;

        let check: String = db
            .query_row("PRAGMA integrity_check;", [], |r| r.get(0))
            .map_err(|e| format!("integrity_check: {e}"))?;
        if check != "ok" {
            return Err(format!("SQLite integrity_check failed: {check}"));
        }
    }

    // 5. Hash finalized bytes, atomically publish into CAS (+ optional .b3tree), and emit signed/unsigned descriptor
    let cg_spans = compute_compose_graph_spans(&tmp_path, chunk_bytes)?;
    let (file_sha_raw, bytes, merkle, b3_opt, gzip_bytes) =
        hash_file_streaming_chunked(&tmp_path, compute_merkle, chunk_bytes, compute_gzip_size)?;
    let file_sha_hex = hex_encode(&file_sha_raw);
    let cas_path = publish_cas_file(cas_dir, &tmp_path, &file_sha_hex)?;

    let (b3tree_path, b3tree_bytes, b3top_path, b3top_bytes) = if let Some(ref b3) = b3_opt {
        let (p, top_opt) =
            publish_b3tree_and_top(merkle_dir, &file_sha_hex, b3, bytes, chunk_bytes)?;
        let (tp, tb) = match top_opt {
            Some((tp, tb)) => (Some(tp.display().to_string()), tb),
            None => (None, 0),
        };
        (Some(p.display().to_string()), b3.len() as u64, tp, tb)
    } else {
        (None, 0, None, 0)
    };
    let merkle_root = merkle.as_ref().map(|m| m.root.clone());

    let mut capabilities = vec![
        FORMAT_PKG_LEAF.to_string(),
        format!("cs-importer/{CS_IMPORTER_REV}"),
        format!("vs-importer/{VS_IMPORTER_REV}"),
        "compose-graph/1".to_string(),
        "cold-fpz1/1".to_string(),
    ];
    if merkle.is_some() {
        capabilities.push("blake3-tree-v1".to_string());
    }

    let desc = LeafDescriptor {
        schema: SCHEMA_DESCRIPTOR.into(),
        format: FORMAT_PKG_LEAF.into(),
        identity: [pkg_id.clone(), pkg_ver.clone()],
        release,
        source_kind: "tree-v1".into(),
        source_sha: source_sha_hex.clone(),
        builder_sha: sha256_hex(b"pack-builder/fhir-pkg-leaf-v1/cs11/vs4/sqlite-page4096/hotcold-v4-fpz1"),
        file_sha: file_sha_hex.clone(),
        bytes,
        page_bytes: LEAF_PAGE_SIZE,
        capabilities,
        rights: rights.to_string(),
        merkle,
    };

    let (descriptor_sha, signer_key_id, descriptor_path) = if let Some(sk) = signing_key {
        write_signed_descriptor_to(descriptors_dir, &desc, sk)?
    } else {
        let (dsha, dpath) = write_unsigned_descriptor_to(descriptors_dir, &desc)?;
        (dsha, "unsigned".to_string(), dpath)
    };

    let usage = metrics::summarize_usage(t_start.elapsed().as_secs_f64() * 1000.0, cpu_start);

    Ok(LeafBuildReport {
        format: FORMAT_PKG_LEAF.into(),
        identity: [pkg_id, pkg_ver],
        descriptor_sha,
        signer_key_id,
        source_sha: source_sha_hex,
        file_sha: file_sha_hex,
        cas_path: cas_path.display().to_string(),
        descriptor_path: descriptor_path.display().to_string(),
        merkle_root,
        b3tree_path,
        b3tree_bytes,
        b3top_path,
        b3top_bytes,
        bytes,
        gzip_bytes,
        entries: entry_count,
        routes: route_count,
        edges: edge_count,
        code_systems: cs_count,
        cs_concepts: cs_concepts_total,
        value_sets: vs_count,
        listed_rows: listed_total,
        compose_graph_parts: cg_parts,
        compose_graph_plain_bytes: cg_plain_bytes,
        compose_graph_deflated_bytes: cg_deflated_bytes,
        compose_graph_spans: cg_spans,
        resources: usage,
    })
}

/// Inspect an unmodified `tx-terminology/1` companion `.db` read-only, hash it,
/// emit `.b3tree` when `compute_merkle = true`, and emit a signed `fhir-leaf-descriptor/1`.
#[allow(clippy::too_many_arguments)]
pub fn build_edition_descriptor(
    edition_path: &Path,
    cas_dir: &Path,
    descriptors_dir: &Path,
    merkle_dir: &Path,
    signing_key: Option<&HybridSigningKey>,
    stage_tx: bool,
    release: &str,
    rights: &str,
    compute_merkle: bool,
    chunk_bytes: u32,
    copy_to_cas: bool,
) -> Result<LeafBuildReport, String> {
    let t_start = Instant::now();
    let cpu_start = metrics::cpu_snapshot();

    let db = Connection::open_with_flags(
        edition_path,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
    .map_err(|e| format!("open edition {}: {e}", edition_path.display()))?;

    let fmt: String = db
        .query_row("SELECT value FROM meta WHERE key='format'", [], |r| r.get(0))
        .map_err(|e| format!("read edition meta.format: {e}"))?;
    if fmt != FORMAT_TX_EDITION {
        return Err(format!(
            "Expected meta.format='{FORMAT_TX_EDITION}', got '{fmt}'"
        ));
    }
    let complete: String = db
        .query_row("SELECT value FROM meta WHERE key='complete'", [], |r| r.get(0))
        .map_err(|e| format!("read edition meta.complete: {e}"))?;
    if complete != "true" {
        return Err(format!(
            "Edition {} is not complete (meta.complete='{complete}')",
            edition_path.display()
        ));
    }
    let page_bytes: u32 = db
        .query_row("PRAGMA page_size;", [], |r| r.get(0))
        .map_err(|e| format!("read page_size: {e}"))?;
    let (system_uri, system_ver, concept_count): (String, String, i64) = db
        .query_row(
            "SELECT uri, version, concept_count FROM code_system WHERE served=1 LIMIT 1",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .map_err(|e| format!("read served code_system: {e}"))?;

    let requires_json: Option<String> = db
        .query_row("SELECT value FROM meta WHERE key='requires'", [], |r| r.get(0))
        .ok();
    let mut capabilities = vec![FORMAT_TX_EDITION.to_string()];
    if let Some(req_str) = requires_json {
        if let Ok(reqs) = serde_json::from_str::<Vec<String>>(&req_str) {
            capabilities.extend(reqs);
        }
    }
    drop(db);

    let (file_sha_raw, bytes, merkle, b3_opt, _) =
        hash_file_streaming_chunked(edition_path, compute_merkle, chunk_bytes, false)?;
    let file_sha_hex = hex_encode(&file_sha_raw);
    if merkle.is_some() {
        capabilities.push("blake3-tree-v1".to_string());
    }
    let (b3tree_path, b3tree_bytes, b3top_path, b3top_bytes) = if let Some(ref b3) = b3_opt {
        let (p, top_opt) =
            publish_b3tree_and_top(merkle_dir, &file_sha_hex, b3, bytes, chunk_bytes)?;
        let (tp, tb) = match top_opt {
            Some((tp, tb)) => (Some(tp.display().to_string()), tb),
            None => (None, 0),
        };
        (Some(p.display().to_string()), b3.len() as u64, tp, tb)
    } else {
        (None, 0, None, 0)
    };
    let merkle_root = merkle.as_ref().map(|m| m.root.clone());

    let cas_path_str = if copy_to_cas {
        let dir = cas_dir.join("sha256").join(&file_sha_hex[..2]);
        fs::create_dir_all(&dir).map_err(|e| format!("mkdir {}: {e}", dir.display()))?;
        let dest = dir.join(&file_sha_hex);
        if !dest.is_file() {
            fs::copy(edition_path, &dest)
                .map_err(|e| format!("copy edition to CAS {}: {e}", dest.display()))?;
        }
        dest.display().to_string()
    } else {
        edition_path.display().to_string()
    };

    let desc = LeafDescriptor {
        schema: SCHEMA_DESCRIPTOR.into(),
        format: FORMAT_TX_EDITION.into(),
        identity: [system_uri.clone(), system_ver.clone()],
        release: release.to_string(),
        source_kind: "edition-file-v1".into(),
        source_sha: file_sha_hex.clone(),
        builder_sha: builder_sha_hex(),
        file_sha: file_sha_hex.clone(),
        bytes,
        page_bytes,
        capabilities,
        rights: rights.to_string(),
        merkle,
    };

    let (descriptor_sha, signer_key_id, descriptor_path) = if let Some(sk) = signing_key {
        write_signed_descriptor_to(descriptors_dir, &desc, sk)?
    } else {
        let (sha, mut path) = write_unsigned_descriptor_to(descriptors_dir, &desc)?;
        if stage_tx {
            let staged = descriptors_dir.join(format!("{sha}.json"));
            fs::rename(&path, &staged).map_err(|e| format!("stage TX descriptor: {e}"))?;
            path = staged;
        }
        (sha, "unsigned".to_string(), path)
    };

    let usage = metrics::summarize_usage(t_start.elapsed().as_secs_f64() * 1000.0, cpu_start);

    Ok(LeafBuildReport {
        format: FORMAT_TX_EDITION.into(),
        identity: [system_uri, system_ver],
        descriptor_sha,
        signer_key_id,
        source_sha: file_sha_hex.clone(),
        file_sha: file_sha_hex,
        cas_path: cas_path_str,
        descriptor_path: descriptor_path.display().to_string(),
        merkle_root,
        b3tree_path,
        b3tree_bytes,
        b3top_path,
        b3top_bytes,
        bytes,
        gzip_bytes: 0,
        entries: 0,
        routes: 0,
        edges: 0,
        code_systems: 1,
        cs_concepts: concept_count as usize,
        value_sets: 0,
        listed_rows: 0,
        compose_graph_parts: 0,
        compose_graph_plain_bytes: 0,
        compose_graph_deflated_bytes: 0,
        compose_graph_spans: vec![],
        resources: usage,
    })
}

/// Build a reusable reduced compact derivative leaf (`sourceKind: "compact-subset-v1"`)
/// from an existing full `fhir-pkg-leaf/v1` CAS object, keeping ONLY `keep_rids` (sorted positive rids)
/// with the exact same 21-table `fhir-pkg-leaf/v1` schema + `listed` + `p_*` + `value_set*` tables!
#[allow(clippy::too_many_arguments)]
pub fn build_compact_derivative_leaf(
    full_leaf_path: &Path,
    full_desc: &LeafDescriptor,
    keep_rids: &BTreeSet<u32>,
    cas_dir: &Path,
    descriptors_dir: &Path,
    merkle_dir: &Path,
    signing_key: &HybridSigningKey,
    compute_merkle: bool,
    chunk_bytes: u32,
    compute_gzip_size: bool,
) -> Result<LeafBuildReport, String> {
    let t_start = Instant::now();
    let cpu_start = metrics::cpu_snapshot();

    let src = Connection::open_with_flags(
        full_leaf_path,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
    .map_err(|e| format!("open full leaf {}: {e}", full_leaf_path.display()))?;

    let (vid, fhir, orig_pkg_json): (String, String, String) = src
        .query_row(
            "SELECT vid, fhir, package_json FROM manifest WHERE singleton=1",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .map_err(|e| format!("read manifest: {e}"))?;

    let tmp_dir = cas_dir.join(".tmp");
    fs::create_dir_all(&tmp_dir).map_err(|e| format!("mkdir {}: {e}", tmp_dir.display()))?;
    let tmp_path = tmp_dir.join(format!(
        "compact-{}-{}.sqlite.tmp",
        vid.replace(['/', '#', ':'], "_"),
        std::process::id()
    ));
    if tmp_path.exists() {
        let _ = fs::remove_file(&tmp_path);
    }

    // Derive deterministic sourceSha from (full fileSha + sorted kept rids)
    let mut src_hasher = Sha256::new();
    src_hasher.update(b"compact-subset-v1\0");
    src_hasher.update(full_desc.file_sha.as_bytes());
    src_hasher.update((keep_rids.len() as u64).to_le_bytes());
    for &r in keep_rids {
        src_hasher.update(r.to_le_bytes());
    }
    let subset_source_sha_raw: [u8; 32] = src_hasher.finalize().into();
    let subset_source_sha_hex = hex_encode(&subset_source_sha_raw);

    let mut new_rid = 0i64;
    let mut new_cs_idx = 0i64;
    let mut new_vs_row = 0i64;
    let mut route_count = 0usize;
    let mut edge_count = 0usize;
    let mut cs_concepts_total = 0usize;
    let mut listed_total = 0usize;
    let (cg_parts, cg_plain_bytes, cg_deflated_bytes): (usize, u64, u64);

    {
        let mut dst = Connection::open(&tmp_path)
            .map_err(|e| format!("open compact tmp {}: {e}", tmp_path.display()))?;
        dst.execute_batch(&format!(
            "PRAGMA page_size = {LEAF_PAGE_SIZE};
             PRAGMA encoding = 'UTF-8';
             PRAGMA journal_mode = OFF;
             PRAGMA synchronous = OFF;
             PRAGMA temp_store = MEMORY;
             PRAGMA cache_size = -16384;"
        ))
        .map_err(|e| format!("compact pragmas: {e}"))?;
        dst.execute_batch(LEAF_HOT_COLD_SCHEMA)
            .map_err(|e| format!("compact LEAF_HOT_COLD_SCHEMA: {e}"))?;

        let tx = dst
            .transaction()
            .map_err(|e| format!("compact begin tx: {e}"))?;
        tx.execute(
            "INSERT INTO meta(key,value) VALUES('importer',?1),('vs_importer',?2)",
            params![CS_IMPORTER_REV.to_string(), VS_IMPORTER_REV.to_string()],
        )
        .map_err(|e| format!("compact meta: {e}"))?;

        (|| -> rusqlite::Result<()> {
            let mut ins_entry = tx
                .prepare("INSERT INTO entry VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15)")?;
            let mut ins_body = tx.prepare("INSERT INTO body VALUES(?1,?2)")?;
            let mut ins_route = tx.prepare("INSERT INTO route VALUES(?1,?2,?3,?4,?5,?6)")?;
            let mut ins_edge = tx.prepare("INSERT INTO edge VALUES(?1,?2,?3,?4,?5,?6)")?;
            let mut ins_listed =
                tx.prepare("INSERT INTO listed VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10)")?;

            let mut ins_p_header =
                tx.prepare("INSERT INTO p_header VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9)")?;
            let mut ins_p_complete = tx.prepare("INSERT OR IGNORE INTO p_complete VALUES(?1)")?;
            let mut ins_p_source = tx.prepare("INSERT INTO p_source VALUES(?1,?2)")?;
            let mut ins_p_concept = tx.prepare("INSERT INTO p_concept VALUES(?1,?2,?3,?4,?5)")?;
            let mut ins_p_node = tx.prepare("INSERT INTO p_node VALUES(?1,?2,?3)")?;
            let mut ins_p_parent = tx.prepare("INSERT INTO p_parent VALUES(?1,?2,?3,?4)")?;
            let mut ins_p_child = tx.prepare("INSERT INTO p_child VALUES(?1,?2,?3,?4)")?;
            let mut ins_p_value = tx.prepare("INSERT INTO p_value VALUES(?1,?2,?3,?4,?5)")?;
            let mut ins_p_word = tx.prepare("INSERT INTO p_word VALUES(?1,?2,?3,?4,?5)")?;
            let mut ins_p_code = tx.prepare("INSERT INTO p_code VALUES(?1,?2,?3)")?;
            let mut ins_p_known = tx.prepare("INSERT INTO p_known VALUES(?1,?2,?3,?4,?5,?6)")?;
            let mut ins_p_walk = tx.prepare("INSERT INTO p_walk VALUES(?1,?2)")?;

            let mut ins_vs = tx.prepare(
                "INSERT INTO value_set VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16,?17,?18)",
            )?;
            let mut ins_vs_body = tx.prepare("INSERT INTO value_set_body VALUES(?1,?2,?3)")?;

            let mut q_entry = src.prepare(
                "SELECT file,kind,id,url,version,supplements,content,derivation,identifiers,other,plain_len,source_sha,cs_idx,vs_row FROM entry WHERE rid=?1",
            )?;
            let mut q_body = src.prepare("SELECT raw_deflate FROM body WHERE rid=?1")?;
            let mut q_edges =
                src.prepare("SELECT seq,kind,target,path,flags FROM edge WHERE rid=?1 ORDER BY seq")?;
            let mut q_listed = src.prepare(
                "SELECT origin,clause,system,version,code,ordinal,display,flags,detail FROM listed WHERE vs_row=?1 ORDER BY origin,clause,ordinal",
            )?;

            for &old_rid in keep_rids {
                new_rid += 1;
                let (
                    file,
                    kind,
                    id,
                    url,
                    version,
                    supplements,
                    content,
                    derivation,
                    identifiers,
                    other,
                    plain_len,
                    entry_sha,
                    old_cs_idx,
                    old_vs_row,
                ): (
                    String,
                    String,
                    Option<String>,
                    Option<String>,
                    Option<String>,
                    Option<String>,
                    Option<String>,
                    Option<String>,
                    Option<String>,
                    i64,
                    i64,
                    Vec<u8>,
                    Option<i64>,
                    Option<i64>,
                ) = q_entry.query_row([old_rid as i64], |r| {
                    Ok((
                        r.get(0)?,
                        r.get(1)?,
                        r.get(2)?,
                        r.get(3)?,
                        r.get(4)?,
                        r.get(5)?,
                        r.get(6)?,
                        r.get(7)?,
                        r.get(8)?,
                        r.get(9)?,
                        r.get(10)?,
                        r.get(11)?,
                        r.get(12)?,
                        r.get(13)?,
                    ))
                })?;

                let mapped_cs = if let Some(oci) = old_cs_idx {
                    new_cs_idx += 1;
                    let nci = new_cs_idx;
                    src.query_row(
                        "SELECT file,slot,count,resource,languages,declared,word_languages,dynamic_known FROM p_header WHERE cs_idx=?1",
                        [oci],
                        |r| {
                            let ccount = r.get::<_, i64>(2)?;
                            cs_concepts_total += ccount as usize;
                            ins_p_header.execute(params![
                                nci,
                                r.get::<_, String>(0)?,
                                r.get::<_, i64>(1)?,
                                ccount,
                                r.get::<_, String>(3)?,
                                r.get::<_, String>(4)?,
                                r.get::<_, String>(5)?,
                                r.get::<_, String>(6)?,
                                r.get::<_, i64>(7)?,
                            ])?;
                            Ok(())
                        },
                    )?;
                    ins_p_complete.execute(params![&file])?;
                    let sj: rusqlite::types::Value = src
                        .query_row("SELECT json FROM p_source WHERE cs_idx=?1", [oci], |r| r.get(0))?;
                    ins_p_source.execute(params![nci, sj])?;
                    {
                        let mut s = src.prepare_cached("SELECT ord,nest,code,active FROM p_concept WHERE cs_idx=?1 ORDER BY ord")?;
                        let mut rows = s.query([oci])?;
                        while let Some(r) = rows.next()? {
                            ins_p_concept.execute(params![nci, r.get::<_, i64>(0)?, r.get::<_, Option<i64>>(1)?, r.get::<_, String>(2)?, r.get::<_, i64>(3)?])?;
                        }
                    }
                    {
                        let mut s = src.prepare_cached("SELECT ord,json FROM p_node WHERE cs_idx=?1 ORDER BY ord")?;
                        let mut rows = s.query([oci])?;
                        while let Some(r) = rows.next()? {
                            ins_p_node.execute(params![nci, r.get::<_, i64>(0)?, r.get::<_, String>(1)?])?;
                        }
                    }
                    {
                        let mut s = src.prepare_cached("SELECT ord,seq,code FROM p_parent WHERE cs_idx=?1 ORDER BY ord,seq")?;
                        let mut rows = s.query([oci])?;
                        while let Some(r) = rows.next()? {
                            ins_p_parent.execute(params![nci, r.get::<_, i64>(0)?, r.get::<_, i64>(1)?, r.get::<_, String>(2)?])?;
                        }
                    }
                    {
                        let mut s = src.prepare_cached("SELECT ord,seq,code FROM p_child WHERE cs_idx=?1 ORDER BY ord,seq")?;
                        let mut rows = s.query([oci])?;
                        while let Some(r) = rows.next()? {
                            ins_p_child.execute(params![nci, r.get::<_, i64>(0)?, r.get::<_, i64>(1)?, r.get::<_, String>(2)?])?;
                        }
                    }
                    {
                        let mut s = src.prepare_cached("SELECT name,value,ord,derived FROM p_value WHERE cs_idx=?1")?;
                        let mut rows = s.query([oci])?;
                        while let Some(r) = rows.next()? {
                            ins_p_value.execute(params![nci, r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, i64>(2)?, r.get::<_, i64>(3)?])?;
                        }
                    }
                    {
                        let mut s = src.prepare_cached("SELECT lang,word,stem,ids FROM p_word WHERE cs_idx=?1 ORDER BY lang,word")?;
                        let mut rows = s.query([oci])?;
                        while let Some(r) = rows.next()? {
                            ins_p_word.execute(params![nci, r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, String>(2)?, r.get::<_, Vec<u8>>(3)?])?;
                        }
                    }
                    {
                        let mut s = src.prepare_cached("SELECT lc,ord FROM p_code WHERE cs_idx=?1 ORDER BY lc,ord")?;
                        let mut rows = s.query([oci])?;
                        while let Some(r) = rows.next()? {
                            ins_p_code.execute(params![nci, r.get::<_, String>(0)?, r.get::<_, i64>(1)?])?;
                        }
                    }
                    {
                        let mut s = src.prepare_cached("SELECT ord,not_selectable,status,inactive,deprecated FROM p_known WHERE cs_idx=?1 ORDER BY ord")?;
                        let mut rows = s.query([oci])?;
                        while let Some(r) = rows.next()? {
                            ins_p_known.execute(params![nci, r.get::<_, i64>(0)?, r.get::<_, Option<String>>(1)?, r.get::<_, Option<String>>(2)?, r.get::<_, i64>(3)?, r.get::<_, i64>(4)?])?;
                        }
                    }
                    let wv: String = src.query_row("SELECT value FROM p_walk WHERE cs_idx=?1", [oci], |r| r.get(0))?;
                    ins_p_walk.execute(params![nci, wv])?;
                    Some(nci)
                } else {
                    None
                };

                let mapped_vs = if let Some(ovr) = old_vs_row {
                    new_vs_row += 1;
                    let nvr = new_vs_row;
                    src.query_row(
                        "SELECT file,id,url,version,name,title,status,description,publisher,date,defined,costly,contains_at,summary,extra,imports,include_systems FROM value_set WHERE row=?1",
                        [ovr],
                        |r| {
                            ins_vs.execute(params![
                                nvr,
                                r.get::<_, String>(0)?,
                                r.get::<_, Option<String>>(1)?,
                                r.get::<_, Option<String>>(2)?,
                                r.get::<_, Option<String>>(3)?,
                                r.get::<_, Option<String>>(4)?,
                                r.get::<_, Option<String>>(5)?,
                                r.get::<_, Option<String>>(6)?,
                                r.get::<_, Option<String>>(7)?,
                                r.get::<_, Option<String>>(8)?,
                                r.get::<_, Option<String>>(9)?,
                                r.get::<_, i64>(10)?,
                                r.get::<_, i64>(11)?,
                                r.get::<_, Option<i64>>(12)?,
                                r.get::<_, i64>(13)?,
                                r.get::<_, Option<String>>(14)?,
                                r.get::<_, Option<String>>(15)?,
                                r.get::<_, Option<String>>(16)?,
                            ])?;
                            Ok(())
                        },
                    )?;
                    let (vm, vd): (rusqlite::types::Value, rusqlite::types::Value) = src.query_row(
                        "SELECT metadata, definition FROM value_set_body WHERE row=?1",
                        [ovr],
                        |r| Ok((r.get(0)?, r.get(1)?)),
                    )?;
                    ins_vs_body.execute(params![nvr, vm, vd])?;

                    let mut lrows = q_listed.query([ovr])?;
                    while let Some(r) = lrows.next()? {
                        ins_listed.execute(params![
                            nvr,
                            r.get::<_, i64>(0)?,
                            r.get::<_, i64>(1)?,
                            r.get::<_, String>(2)?,
                            r.get::<_, String>(3)?,
                            r.get::<_, String>(4)?,
                            r.get::<_, i64>(5)?,
                            r.get::<_, Option<String>>(6)?,
                            r.get::<_, i64>(7)?,
                            r.get::<_, Option<String>>(8)?,
                        ])?;
                        listed_total += 1;
                    }
                    Some(nvr)
                } else {
                    None
                };

                let raw_deflate: Vec<u8> = q_body.query_row([old_rid as i64], |r| r.get(0))?;
                ins_entry.execute(params![
                    new_rid,
                    &file,
                    &kind,
                    &id,
                    &url,
                    &version,
                    &supplements,
                    &content,
                    &derivation,
                    &identifiers,
                    other,
                    plain_len,
                    &entry_sha,
                    mapped_cs,
                    mapped_vs,
                ])?;
                ins_body.execute(params![new_rid, raw_deflate])?;
                if let Some(ref u) = url {
                    ins_route.execute(params![new_rid, &kind, u, &version, mapped_cs, mapped_vs])?;
                    route_count += 1;
                }
                let mut erows = q_edges.query([old_rid as i64])?;
                while let Some(r) = erows.next()? {
                    ins_edge.execute(params![
                        new_rid,
                        r.get::<_, i64>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, String>(2)?,
                        r.get::<_, String>(3)?,
                        r.get::<_, i64>(4)?,
                    ])?;
                    edge_count += 1;
                }
            }
            Ok(())
        })()
        .map_err(|e| format!("compact subset copy: {e}"))?;

        tx.execute(
            "INSERT INTO manifest VALUES(1,?1,?2,?3,?4,?5,?6,?7,?8,1)",
            params![
                FORMAT_PKG_LEAF,
                &vid,
                &fhir,
                &subset_source_sha_raw[..],
                &orig_pkg_json,
                new_rid,
                CS_IMPORTER_REV as i64,
                VS_IMPORTER_REV as i64,
            ],
        )
        .map_err(|e| format!("compact manifest: {e}"))?;
        let (p_cnt, p_plain, p_defl) = populate_and_verify_compose_graph(&tx)?;
        cg_parts = p_cnt;
        cg_plain_bytes = p_plain;
        cg_deflated_bytes = p_defl;
        tx.execute_batch(LEAF_COLD_INDEXES)
            .map_err(|e| format!("compact LEAF_COLD_INDEXES: {e}"))?;
        tx.commit().map_err(|e| format!("compact commit: {e}"))?;

        dst.execute_batch(
            "PRAGMA user_version = 1;
             PRAGMA journal_mode = DELETE;
             VACUUM;",
        )
        .map_err(|e| format!("compact finalize: {e}"))?;
        let check: String = dst
            .query_row("PRAGMA integrity_check;", [], |r| r.get(0))
            .map_err(|e| format!("compact integrity_check: {e}"))?;
        if check != "ok" {
            return Err(format!("compact integrity_check failed: {check}"));
        }
    }

    let cg_spans = compute_compose_graph_spans(&tmp_path, chunk_bytes)?;
    let (file_sha_raw, bytes, merkle, b3_opt, gzip_bytes) =
        hash_file_streaming_chunked(&tmp_path, compute_merkle, chunk_bytes, compute_gzip_size)?;
    let file_sha_hex = hex_encode(&file_sha_raw);
    let cas_path = publish_cas_file(cas_dir, &tmp_path, &file_sha_hex)?;

    let (b3tree_path, b3tree_bytes, b3top_path, b3top_bytes) = if let Some(ref b3) = b3_opt {
        let (p, top_opt) =
            publish_b3tree_and_top(merkle_dir, &file_sha_hex, b3, bytes, chunk_bytes)?;
        let (tp, tb) = match top_opt {
            Some((tp, tb)) => (Some(tp.display().to_string()), tb),
            None => (None, 0),
        };
        (Some(p.display().to_string()), b3.len() as u64, tp, tb)
    } else {
        (None, 0, None, 0)
    };
    let merkle_root = merkle.as_ref().map(|m| m.root.clone());

    let mut capabilities = vec![
        FORMAT_PKG_LEAF.to_string(),
        format!("cs-importer/{CS_IMPORTER_REV}"),
        format!("vs-importer/{VS_IMPORTER_REV}"),
        "compose-graph/1".to_string(),
        "compact-subset".to_string(),
    ];
    if merkle.is_some() {
        capabilities.push("blake3-tree-v1".to_string());
    }

    let desc = LeafDescriptor {
        schema: SCHEMA_DESCRIPTOR.into(),
        format: FORMAT_PKG_LEAF.into(),
        identity: full_desc.identity.clone(),
        release: full_desc.release.clone(),
        source_kind: "compact-subset-v1".into(),
        source_sha: subset_source_sha_hex.clone(),
        builder_sha: builder_sha_hex(),
        file_sha: file_sha_hex.clone(),
        bytes,
        page_bytes: LEAF_PAGE_SIZE,
        capabilities,
        rights: full_desc.rights.clone(),
        merkle,
    };

    let (descriptor_sha, signer_key_id, descriptor_path) =
        write_signed_descriptor_to(descriptors_dir, &desc, signing_key)?;

    let usage = metrics::summarize_usage(t_start.elapsed().as_secs_f64() * 1000.0, cpu_start);

    Ok(LeafBuildReport {
        format: FORMAT_PKG_LEAF.into(),
        identity: full_desc.identity.clone(),
        descriptor_sha,
        signer_key_id,
        source_sha: subset_source_sha_hex,
        file_sha: file_sha_hex,
        cas_path: cas_path.display().to_string(),
        descriptor_path: descriptor_path.display().to_string(),
        merkle_root,
        b3tree_path,
        b3tree_bytes,
        b3top_path,
        b3top_bytes,
        bytes,
        gzip_bytes,
        entries: new_rid as usize,
        routes: route_count,
        edges: edge_count,
        code_systems: new_cs_idx as usize,
        cs_concepts: cs_concepts_total,
        value_sets: new_vs_row as usize,
        listed_rows: listed_total,
        compose_graph_parts: cg_parts,
        compose_graph_plain_bytes: cg_plain_bytes,
        compose_graph_deflated_bytes: cg_deflated_bytes,
        compose_graph_spans: cg_spans,
        resources: usage,
    })
}

fn fhir_release_label(fhir_ver: &str) -> String {
    if fhir_ver.starts_with("4.0") {
        "R4".into()
    } else if fhir_ver.starts_with("4.3") {
        "R4B".into()
    } else if fhir_ver.starts_with("5.") {
        "R5".into()
    } else if fhir_ver.starts_with("3.") {
        "R3".into()
    } else {
        fhir_ver.to_string()
    }
}

fn collect_package_json_files(
    dir: &Path,
    prefix: &str,
    is_other: i64,
    out: &mut Vec<(String, PathBuf, i64)>,
) -> Result<(), String> {
    let entries = fs::read_dir(dir).map_err(|e| format!("read_dir {}: {e}", dir.display()))?;
    for entry in entries.flatten() {
        let path = entry.path();
        if !path.is_file() {
            continue;
        }
        if path.extension().and_then(|s| s.to_str()) != Some("json") {
            continue;
        }
        let Some(fname) = path.file_name().and_then(|s| s.to_str()) else {
            continue;
        };
        if matches!(fname, "package.json" | ".index.json") {
            continue;
        }
        out.push((format!("{prefix}{fname}"), path, is_other));
    }
    Ok(())
}

fn non_empty_str(v: Option<&Value>) -> Option<String> {
    v.and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
}

// =============================================================================
// Edge extraction (§2: preserves original targets including |version & #fragment)
// =============================================================================

struct EdgeRec {
    kind: &'static str,
    target: String,
    path: String,
    flags: u32,
}

fn extract_edges(rt: &str, val: &Value, out: &mut Vec<EdgeRec>) {
    match rt {
        "StructureDefinition" => extract_sd_edges(val, out),
        "ValueSet" => extract_vs_edges(val, out),
        "CodeSystem" => {
            if let Some(sup) = non_empty_str(val.get("supplements")) {
                out.push(EdgeRec {
                    kind: "supplement",
                    target: sup,
                    path: "supplements".into(),
                    flags: 1,
                });
            }
        }
        "ImplementationGuide" => {
            if let Some(globals) = val.get("global").and_then(Value::as_array) {
                for (i, g) in globals.iter().enumerate() {
                    if let Some(p) = non_empty_str(g.get("profile")) {
                        out.push(EdgeRec {
                            kind: "global",
                            target: p,
                            path: format!("global[{i}].profile"),
                            flags: 1,
                        });
                    }
                }
            }
        }
        _ => {}
    }
}

fn extract_sd_edges(sd: &Value, out: &mut Vec<EdgeRec>) {
    let re = member_of_regex();
    if let Some(base) = non_empty_str(sd.get("baseDefinition")) {
        out.push(EdgeRec {
            kind: "base",
            target: base,
            path: "baseDefinition".into(),
            flags: 1,
        });
    }
    if let Some(exts) = sd.get("extension").and_then(Value::as_array) {
        for (i, ext) in exts.iter().enumerate() {
            if ext.get("url").and_then(Value::as_str) == Some(IMPOSE_PROFILE_EXT) {
                if let Some(v) = ext
                    .get("valueCanonical")
                    .or_else(|| ext.get("valueUri"))
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty())
                {
                    out.push(EdgeRec {
                        kind: "extension",
                        target: v.to_string(),
                        path: format!("extension[{i}]"),
                        flags: 1,
                    });
                }
            }
        }
    }

    for section in ["snapshot", "differential"] {
        let Some(elems) = sd
            .get(section)
            .and_then(|s| s.get("element"))
            .and_then(Value::as_array)
        else {
            continue;
        };
        for el in elems {
            let eid = el
                .get("id")
                .or_else(|| el.get("path"))
                .and_then(Value::as_str)
                .unwrap_or(section);

            if let Some(types) = el.get("type").and_then(Value::as_array) {
                for t in types {
                    if let Some(code) = non_empty_str(t.get("code")) {
                        let target = if code.contains("://") {
                            code
                        } else {
                            format!("{FHIR_SD_PREFIX}{code}")
                        };
                        out.push(EdgeRec {
                            kind: "type",
                            target,
                            path: format!("{eid}.type.code"),
                            flags: 1,
                        });
                    }
                    if let Some(profiles) = t.get("profile").and_then(Value::as_array) {
                        for p in profiles.iter().filter_map(Value::as_str).filter(|s| !s.is_empty())
                        {
                            out.push(EdgeRec {
                                kind: "type",
                                target: p.to_string(),
                                path: format!("{eid}.type.profile"),
                                flags: 1,
                            });
                        }
                    }
                    if let Some(tprofiles) = t.get("targetProfile").and_then(Value::as_array) {
                        for tp in tprofiles
                            .iter()
                            .filter_map(Value::as_str)
                            .filter(|s| !s.is_empty())
                        {
                            out.push(EdgeRec {
                                kind: "target",
                                target: tp.to_string(),
                                path: format!("{eid}.type.targetProfile"),
                                flags: 1,
                            });
                        }
                    }
                    if let Some(exts) = t.get("extension").and_then(Value::as_array) {
                        for ext in exts {
                            if ext.get("url").and_then(Value::as_str) == Some(FHIR_TYPE_EXT) {
                                if let Some(v) = ext
                                    .get("valueUrl")
                                    .or_else(|| ext.get("valueUri"))
                                    .or_else(|| ext.get("valueCode"))
                                    .and_then(Value::as_str)
                                    .filter(|s| !s.is_empty())
                                {
                                    let target = if v.contains("://") {
                                        v.to_string()
                                    } else {
                                        format!("{FHIR_SD_PREFIX}{v}")
                                    };
                                    out.push(EdgeRec {
                                        kind: "type",
                                        target,
                                        path: format!("{eid}.type.extension[fhir-type]"),
                                        flags: 1,
                                    });
                                }
                            }
                        }
                    }
                }
            }
            if let Some(exts) = el.get("extension").and_then(Value::as_array) {
                for ext in exts {
                    if ext.get("url").and_then(Value::as_str) == Some(DEFAULT_TYPE_EXT) {
                        if let Some(v) = ext
                            .get("valueCanonical")
                            .or_else(|| ext.get("valueUri"))
                            .and_then(Value::as_str)
                            .filter(|s| !s.is_empty())
                        {
                            out.push(EdgeRec {
                                kind: "extension",
                                target: v.to_string(),
                                path: format!("{eid}.extension[defaulttype]"),
                                flags: 1,
                            });
                        }
                    }
                }
            }
            if let Some(cref) = non_empty_str(el.get("contentReference")) {
                if cref.contains("://") {
                    out.push(EdgeRec {
                        kind: "contentRef",
                        target: cref,
                        path: format!("{eid}.contentReference"),
                        flags: 1,
                    });
                }
            }
            if let Some(b) = el.get("binding").and_then(Value::as_object) {
                let is_req = b.get("strength").and_then(Value::as_str) == Some("required");
                if let Some(vs_raw) = non_empty_str(b.get("valueSet")) {
                    out.push(EdgeRec {
                        kind: "binding",
                        target: vs_raw,
                        path: format!("{eid}.binding.valueSet"),
                        flags: u32::from(is_req),
                    });
                }
                if let Some(adds) = b.get("additional").and_then(Value::as_array) {
                    for add in adds {
                        if let Some(avs) = non_empty_str(add.get("valueSet")) {
                            out.push(EdgeRec {
                                kind: "additional",
                                target: avs,
                                path: format!("{eid}.binding.additional"),
                                flags: 0,
                            });
                        }
                    }
                }
                if let Some(exts) = b.get("extension").and_then(Value::as_array) {
                    for ext in exts {
                        if ext.get("url").and_then(Value::as_str) == Some(ADDITIONAL_BINDING_EXT) {
                            if let Some(subs) = ext.get("extension").and_then(Value::as_array) {
                                for sub in subs {
                                    if sub.get("url").and_then(Value::as_str) == Some("valueSet") {
                                        if let Some(svs) = sub
                                            .get("valueCanonical")
                                            .or_else(|| sub.get("valueUri"))
                                            .and_then(Value::as_str)
                                            .filter(|s| !s.is_empty())
                                        {
                                            out.push(EdgeRec {
                                                kind: "additional",
                                                target: svs.to_string(),
                                                path: format!("{eid}.binding.extension[additional]"),
                                                flags: 0,
                                            });
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }
            if let Some(obj) = el.as_object() {
                for (k, v) in obj {
                    if k.starts_with("fixed") || k.starts_with("pattern") {
                        let edge_kind = if k.starts_with("fixed") {
                            "fixed"
                        } else {
                            "pattern"
                        };
                        let mut sys = BTreeSet::new();
                        if matches!(
                            k.as_str(),
                            "fixedCoding"
                                | "patternCoding"
                                | "fixedCodeableConcept"
                                | "patternCodeableConcept"
                                | "fixedQuantity"
                                | "patternQuantity"
                        ) || v.is_object()
                        {
                            collect_coding_systems(v, &mut sys);
                        } else if matches!(k.as_str(), "fixedUri" | "patternUri")
                            && eid.ends_with(".system")
                        {
                            if let Some(s) = v.as_str().filter(|s| !s.is_empty()) {
                                sys.insert(s.to_string());
                            }
                        }
                        for s in sys {
                            out.push(EdgeRec {
                                kind: edge_kind,
                                target: s,
                                path: format!("{eid}.{k}"),
                                flags: 0,
                            });
                        }
                    }
                }
            }
            if let Some(cons) = el.get("constraint").and_then(Value::as_array) {
                for con in cons {
                    if let Some(expr) = con.get("expression").and_then(Value::as_str) {
                        if expr.contains("memberOf") {
                            let mut matched_any = false;
                            for cap in re.captures_iter(expr) {
                                if let Some(m) = cap.get(1) {
                                    matched_any = true;
                                    out.push(EdgeRec {
                                        kind: "memberOf",
                                        target: m.as_str().to_string(),
                                        path: format!("{eid}.constraint"),
                                        flags: 1,
                                    });
                                }
                            }
                            if !matched_any {
                                out.push(EdgeRec {
                                    kind: "dynamic",
                                    target: expr.to_string(),
                                    path: format!("{eid}.constraint"),
                                    flags: 4,
                                });
                            }
                        }
                    }
                }
            }
        }
    }
}

fn collect_coding_systems(val: &Value, out: &mut BTreeSet<String>) {
    match val {
        Value::Object(map) => {
            if let Some(Value::Array(codings)) = map.get("coding") {
                for c in codings {
                    if let Some(s) = non_empty_str(c.get("system")) {
                        out.insert(s);
                    }
                }
            }
            if let Some(s) = non_empty_str(map.get("system")) {
                out.insert(s);
            }
            for v in map.values() {
                if v.is_object() || v.is_array() {
                    collect_coding_systems(v, out);
                }
            }
        }
        Value::Array(items) => {
            for item in items {
                collect_coding_systems(item, out);
            }
        }
        _ => {}
    }
}

fn extract_vs_edges(vs: &Value, out: &mut Vec<EdgeRec>) {
    if let Some(comp) = vs.get("compose") {
        for (part, kind) in [("include", "include"), ("exclude", "exclude")] {
            if let Some(clauses) = comp.get(part).and_then(Value::as_array) {
                for (i, clause) in clauses.iter().enumerate() {
                    if let Some(vss) = clause.get("valueSet").and_then(Value::as_array) {
                        for child in vss.iter().filter_map(Value::as_str).filter(|s| !s.is_empty())
                        {
                            out.push(EdgeRec {
                                kind,
                                target: child.to_string(),
                                path: format!("compose.{part}[{i}].valueSet"),
                                flags: 1,
                            });
                        }
                    }
                    if let Some(sys) = non_empty_str(clause.get("system")) {
                        let target = match non_empty_str(clause.get("version")) {
                            Some(ver) => format!("{sys}|{ver}"),
                            None => sys,
                        };
                        out.push(EdgeRec {
                            kind: "system",
                            target,
                            path: format!("compose.{part}[{i}].system"),
                            flags: 1,
                        });
                    }
                }
            }
        }
    }
    if let Some(contains) = vs
        .get("expansion")
        .and_then(|e| e.get("contains"))
        .and_then(Value::as_array)
    {
        let mut systems = BTreeSet::new();
        collect_expansion_systems(contains, &mut systems);
        for s in systems {
            out.push(EdgeRec {
                kind: "system",
                target: s,
                path: "expansion.contains".into(),
                flags: 0,
            });
        }
    }
}

fn collect_expansion_systems(items: &[Value], systems: &mut BTreeSet<String>) {
    let mut stack: Vec<&Value> = items.iter().collect();
    while let Some(c) = stack.pop() {
        if let Some(s) = non_empty_str(c.get("system")) {
            let target = match non_empty_str(c.get("version")) {
                Some(v) => format!("{s}|{v}"),
                None => s,
            };
            systems.insert(target);
        }
        if let Some(ch) = c.get("contains").and_then(Value::as_array) {
            stack.extend(ch.iter());
        }
    }
}

// =============================================================================
// Frozen tx-wt `package_store` ValueSet population (vs_importer = 4) + `listed`
// =============================================================================

fn value_set_summary(metadata: &Value) -> Option<serde_json::Map<String, Value>> {
    let fields = metadata.as_object()?;
    if fields.contains_key("contained") {
        return None;
    }
    let kept = fields
        .iter()
        .filter(|(name, value)| match name.as_str() {
            "purpose" | "copyright" => false,
            "identifier" | "jurisdiction" | "versionAlgorithmCoding" => true,
            _ => !(value.is_object() || value.is_array()),
        })
        .map(|(name, value)| (name.clone(), value.clone()))
        .collect();
    Some(kept)
}

fn costly_filter(filter: &Value) -> bool {
    let value = filter
        .get("value")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim();
    match filter.get("op").and_then(Value::as_str).unwrap_or("") {
        "regex" => true,
        "=" if filter.get("property").and_then(Value::as_str) == Some("constraint") => {
            let concept = value
                .strip_prefix("<<")
                .or_else(|| value.strip_prefix('<'))
                .unwrap_or(value)
                .trim();
            value != "*" && (concept.is_empty() || !concept.bytes().all(|b| b.is_ascii_digit()))
        }
        _ => false,
    }
}

fn costly_compose(vs: &Value) -> bool {
    ["include", "exclude"].iter().any(|part| {
        vs.get("compose")
            .and_then(|c| c.get(*part))
            .and_then(Value::as_array)
            .is_some_and(|clauses| {
                clauses.iter().any(|clause| {
                    clause
                        .get("filter")
                        .and_then(Value::as_array)
                        .is_some_and(|fs| fs.iter().any(costly_filter))
                })
            })
    })
}

fn insert_package_value_set(
    stmt_vs: &mut rusqlite::Statement<'_>,
    stmt_vs_body: &mut rusqlite::Statement<'_>,
    stmt_listed: &mut rusqlite::Statement<'_>,
    vs_row: i64,
    file: &str,
    source: &Value,
) -> Result<(usize, Vec<EdgeRec>), String> {
    let mut listed_count = 0usize;
    let mut clause_edges = Vec::new();

    // 1. Populate `listed` rows + `listedClause` edges for large enumerations (>200)
    if let Some(comp) = source.get("compose") {
        for (origin, part) in [(0i64, "include"), (1i64, "exclude")] {
            if let Some(clauses) = comp.get(part).and_then(Value::as_array) {
                for (clause_idx, clause) in clauses.iter().enumerate() {
                    let sys = clause.get("system").and_then(Value::as_str).unwrap_or("");
                    let ver = clause.get("version").and_then(Value::as_str).unwrap_or("");
                    if let Some(concepts) = clause.get("concept").and_then(Value::as_array) {
                        let mut ord = 0i64;
                        for c in concepts {
                            let Some(code) = c.get("code").and_then(Value::as_str) else {
                                continue;
                            };
                            let display = c.get("display").and_then(Value::as_str);
                            let detail = remaining_fields_json(c, &["code", "display"]);
                            stmt_listed
                                .execute(params![
                                    vs_row,
                                    origin,
                                    clause_idx as i64,
                                    sys,
                                    ver,
                                    code,
                                    ord,
                                    display,
                                    0i64,
                                    detail
                                ])
                                .map_err(|e| format!("insert listed {file}: {e}"))?;
                            ord += 1;
                            listed_count += 1;
                        }
                        if concepts.len() > LARGE_LISTED_THRESHOLD {
                            let skeleton = without_key(clause, "concept");
                            let target = json!({
                                "origin": origin,
                                "clause": clause_idx,
                                "count": concepts.len(),
                                "skeleton": skeleton,
                            })
                            .to_string();
                            clause_edges.push(EdgeRec {
                                kind: "listedClause",
                                target,
                                path: format!("compose.{part}[{clause_idx}]"),
                                flags: 0,
                            });
                        }
                    }
                }
            }
        }
    }

    if let Some(contains) = source
        .get("expansion")
        .and_then(|e| e.get("contains"))
        .and_then(Value::as_array)
    {
        let mut ord = 0i64;
        insert_expansion_listed(stmt_listed, vs_row, contains, &mut ord)?;
        listed_count += ord as usize;
        if (ord as usize) > LARGE_LISTED_THRESHOLD {
            let target = json!({
                "origin": 2,
                "clause": 0,
                "count": ord,
                "skeleton": {},
            })
            .to_string();
            clause_edges.push(EdgeRec {
                kind: "listedClause",
                target,
                path: "expansion.contains".into(),
                flags: 0,
            });
        }
    }

    // 2. Populate frozen `value_set` and `value_set_body` verbatim matching `tx-wt/src/package_store/value_sets.rs`
    let has_compose = source.get("compose").is_some_and(Value::is_object);
    let imports: Vec<String> = ["include", "exclude"]
        .iter()
        .flat_map(|part| {
            source
                .get("compose")
                .and_then(|c| c.get(*part))
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
        })
        .flat_map(|clause| {
            clause
                .get("valueSet")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
        })
        .filter_map(Value::as_str)
        .map(|s| s.split('|').next().unwrap_or(s).to_owned())
        .collect();

    let include_systems: Vec<(String, Option<String>)> = source
        .get("compose")
        .and_then(|c| c.get("include"))
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|inc| {
            let sys = inc.get("system").and_then(Value::as_str).filter(|s| !s.is_empty())?;
            Some((
                sys.to_owned(),
                inc.get("version").and_then(Value::as_str).map(str::to_owned),
            ))
        })
        .collect();

    let costly = costly_compose(source);

    // Match `detach_stored_contains` + `defer_compose` semantics in tx-wt:
    // If compose is an object, detach `expansion.contains` (recording `contains_at`),
    // then `definition` = resource with compose (without expansion.contains),
    // and `metadata` = resource without compose (and without expansion.contains).
    let mut working = source.clone();
    let mut contains_at: Option<i64> = None;
    if has_compose {
        if let Some(exp) = working.get_mut("expansion").and_then(Value::as_object_mut) {
            if let Some(pos) = exp.keys().position(|k| k == "contains") {
                exp.shift_remove("contains");
                contains_at = Some(pos as i64);
            }
        }
    }
    let definition: Option<String> = if has_compose {
        Some(working.to_string())
    } else {
        None
    };
    if has_compose {
        if let Some(obj) = working.as_object_mut() {
            obj.shift_remove("compose");
        }
    }
    // Strip HTML narrative (`text`) from `value_set_body.metadata` ONLY — exact original JSON stays in `body.raw_deflate`!
    if let Some(obj) = working.as_object_mut() {
        obj.shift_remove("text");
    }
    let metadata = working;

    let mut extra = definition
        .as_ref()
        .and_then(|_| value_set_summary(&metadata));
    let columns = REST_COLUMNS.map(|name| metadata.get(name).and_then(Value::as_str));
    let extra_json = if let Some(fields) = &mut extra {
        fields.shift_remove("resourceType");
        for (name, text) in REST_COLUMNS.into_iter().zip(columns) {
            if text.is_some() {
                fields.shift_remove(name);
            }
        }
        (!fields.is_empty())
            .then(|| serde_json::to_string(fields))
            .transpose()
            .map_err(|e| format!("serialize vs extra: {e}"))?
    } else {
        None
    };
    let imports_json = (!imports.is_empty())
        .then(|| serde_json::to_string(&imports))
        .transpose()
        .map_err(|e| format!("serialize vs imports: {e}"))?;
    let systems_json = (!include_systems.is_empty())
        .then(|| serde_json::to_string(&include_systems))
        .transpose()
        .map_err(|e| format!("serialize vs include_systems: {e}"))?;

    let defined = definition.is_some();
    stmt_vs_body
        .execute(params![vs_row, cold(metadata.to_string())?, definition.map(cold).transpose()?])
        .map_err(|e| format!("insert value_set_body {file}: {e}"))?;

    stmt_vs
        .execute(params![
            vs_row,
            file,
            columns[0],
            columns[1],
            columns[2],
            columns[3],
            columns[4],
            columns[5],
            columns[6],
            columns[7],
            columns[8],
            defined,
            costly,
            contains_at,
            extra.is_some(),
            extra_json,
            imports_json,
            systems_json,
        ])
        .map_err(|e| format!("insert value_set {file}: {e}"))?;

    Ok((listed_count, clause_edges))
}

fn insert_expansion_listed(
    stmt_listed: &mut rusqlite::Statement<'_>,
    vs_row: i64,
    items: &[Value],
    ord: &mut i64,
) -> Result<(), String> {
    for item in items {
        if let Some(code) = item.get("code").and_then(Value::as_str).filter(|s| !s.is_empty()) {
            let sys = item.get("system").and_then(Value::as_str).unwrap_or("");
            let ver = item.get("version").and_then(Value::as_str).unwrap_or("");
            let display = item.get("display").and_then(Value::as_str);
            let mut flags = 0i64;
            if item.get("inactive").and_then(Value::as_bool) == Some(true) {
                flags |= 1;
            }
            if item.get("abstract").and_then(Value::as_bool) == Some(true) {
                flags |= 2;
            }
            let detail = remaining_fields_json(
                item,
                &[
                    "system", "version", "code", "display", "inactive", "abstract", "contains",
                ],
            );
            stmt_listed
                .execute(params![
                    vs_row, 2i64, 0i64, sys, ver, code, *ord, display, flags, detail
                ])
                .map_err(|e| format!("insert expansion listed: {e}"))?;
            *ord += 1;
        }
        if let Some(children) = item.get("contains").and_then(Value::as_array) {
            insert_expansion_listed(stmt_listed, vs_row, children, ord)?;
        }
    }
    Ok(())
}

fn remaining_fields_json(val: &Value, skip: &[&str]) -> Option<String> {
    let obj = val.as_object()?;
    let mut rem = serde_json::Map::new();
    for (k, v) in obj {
        if !skip.contains(&k.as_str()) {
            rem.insert(k.clone(), v.clone());
        }
    }
    if rem.is_empty() {
        None
    } else {
        Some(Value::Object(rem).to_string())
    }
}

fn without_key(val: &Value, key: &str) -> Value {
    without_keys(val, &[key])
}

fn without_keys(val: &Value, keys: &[&str]) -> Value {
    Value::Object(
        val.as_object()
            .into_iter()
            .flatten()
            .filter(|(k, _)| !keys.contains(&k.as_str()))
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect(),
    )
}

// =============================================================================
// Frozen tx-wt `package_store` CodeSystem population (importer = 11)
// =============================================================================

fn cs_field<'a>(v: &'a Value, key: &str) -> &'a str {
    v.get(key).and_then(Value::as_str).unwrap_or("")
}

fn cs_list<'a>(v: &'a Value, key: &str) -> &'a [Value] {
    v.get(key)
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or(&[])
}

fn primary_lang(lang: &str) -> String {
    lang.split('-')
        .next()
        .filter(|s| !s.is_empty())
        .unwrap_or("en")
        .to_ascii_lowercase()
}

fn extract_words(text: &str) -> Vec<String> {
    if text.is_ascii() {
        return text
            .split(|c: char| !c.is_ascii_alphanumeric())
            .filter(|s| !s.is_empty())
            .map(str::to_ascii_lowercase)
            .collect();
    }
    static ACCENTS: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"([\p{Script=Latin}\p{Script=Greek}\p{Script=Cyrillic}])\p{M}+").unwrap()
    });
    static WORDS: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"[\p{L}\p{M}\p{N}]+").unwrap());
    let lowered = text.to_lowercase();
    let normalized: String = lowered.nfd().collect();
    let folded: String = ACCENTS.replace_all(&normalized, "$1").nfc().collect();
    WORDS
        .find_iter(&folded)
        .map(|m| m.as_str().to_owned())
        .collect()
}

fn stem_word(word: &str, lang: &str) -> String {
    let alg = match primary_lang(lang).as_str() {
        "en" => Some(Algorithm::English),
        "de" => Some(Algorithm::German),
        "es" => Some(Algorithm::Spanish),
        "fr" => Some(Algorithm::French),
        "it" => Some(Algorithm::Italian),
        "nl" => Some(Algorithm::Dutch),
        "nb" | "nn" | "no" => Some(Algorithm::Norwegian),
        "pt" => Some(Algorithm::Portuguese),
        "ru" => Some(Algorithm::Russian),
        "sv" => Some(Algorithm::Swedish),
        _ => None,
    };
    match alg {
        Some(a) => Stemmer::create(a).stem(word).into_owned(),
        None => word.to_owned(),
    }
}

fn ids_blob(ids: &[usize]) -> Vec<u8> {
    ids.iter().flat_map(|&i| (i as u32).to_le_bytes()).collect()
}

fn js_primitive(p: &Value) -> Option<String> {
    const TYPES: [&str; 20] = [
        "valueString",
        "valueCode",
        "valueUri",
        "valueUrl",
        "valueCanonical",
        "valueBoolean",
        "valueInteger",
        "valueDecimal",
        "valueDate",
        "valueDateTime",
        "valueTime",
        "valueInstant",
        "valueId",
        "valueOid",
        "valueUuid",
        "valueMarkdown",
        "valueBase64Binary",
        "valuePositiveInt",
        "valueUnsignedInt",
        "valueInteger64",
    ];
    TYPES.iter().find_map(|t| match p.get(*t)? {
        Value::Null => None,
        Value::String(s) => Some(s.clone()),
        v => Some(v.to_string()),
    })
}

fn concept_is_inactive(node: &Value) -> bool {
    if let Some(inact) = node.get("inactive").and_then(Value::as_bool) {
        return inact;
    }
    cs_list(node, "property").iter().any(|p| match cs_field(p, "code") {
        "inactive" => p["valueBoolean"] == true || p["valueCode"] == "true",
        "status" => matches!(
            p["valueCode"]
                .as_str()
                .or_else(|| p["valueString"].as_str()),
            Some("inactive" | "retired")
        ),
        _ => false,
    }) || cs_list(node, "extension").iter().any(|ext| {
        ext["url"] == "http://hl7.org/fhir/StructureDefinition/structuredefinition-standards-status"
            && ext["valueCode"] == "withdrawn"
    })
}

struct FlatConcept<'a> {
    ord: usize,
    nest: Option<u32>,
    code: &'a str,
    node: &'a Value,
}

fn flatten_cs_concepts<'a>(
    concepts: &'a [Value],
    nest: Option<u32>,
    out: &mut Vec<FlatConcept<'a>>,
    seen: &mut HashMap<&'a str, usize>,
) {
    for c in concepts {
        let code = cs_field(c, "code");
        if code.is_empty() {
            continue;
        }
        let my_ord = if let Some(&existing) = seen.get(code) {
            existing
        } else {
            let ord = out.len();
            seen.insert(code, ord);
            out.push(FlatConcept {
                ord,
                nest,
                code,
                node: c,
            });
            ord
        };
        let children = cs_list(c, "concept");
        if !children.is_empty() {
            flatten_cs_concepts(children, Some(my_ord as u32), out, seen);
        }
    }
}

fn insert_package_code_system(
    tx: &rusqlite::Transaction<'_>,
    cs_idx: i64,
    file: &str,
    slot: i64,
    source: &Value,
) -> Result<usize, String> {
    tx.prepare_cached("INSERT INTO p_source VALUES(?1,?2)")
        .map_err(|e| format!("prepare p_source: {e}"))?
        .execute(params![cs_idx, cold(source.to_string())?])
        .map_err(|e| format!("insert p_source: {e}"))?;

    let mut flat: Vec<FlatConcept<'_>> = Vec::new();
    let mut code_to_ord: HashMap<&str, usize> = HashMap::new();
    flatten_cs_concepts(cs_list(source, "concept"), None, &mut flat, &mut code_to_ord);

    let default_lang = source["language"].as_str().unwrap_or("en");
    let prop_defs = cs_list(source, "property");
    let mut declared: BTreeSet<String> = prop_defs
        .iter()
        .map(|p| cs_field(p, "code"))
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .collect();
    let mut text_languages: BTreeSet<String> = BTreeSet::new();

    // Build parent/child links from both nesting and parent/child properties
    let parent_prop_codes: Vec<&str> = prop_defs
        .iter()
        .filter(|p| cs_field(p, "uri") == "http://hl7.org/fhir/concept-properties#parent")
        .map(|p| cs_field(p, "code"))
        .collect();
    let child_prop_codes: Vec<&str> = prop_defs
        .iter()
        .filter(|p| cs_field(p, "uri") == "http://hl7.org/fhir/concept-properties#child")
        .map(|p| cs_field(p, "code"))
        .collect();

    let mut parents_map: BTreeMap<usize, Vec<String>> = BTreeMap::new();
    let mut children_map: BTreeMap<usize, Vec<String>> = BTreeMap::new();
    let mut has_prop_hierarchy = false;

    for fc in &flat {
        if let Some(nest_ord) = fc.nest {
            let p_code = flat[nest_ord as usize].code.to_string();
            let p_list = parents_map.entry(fc.ord).or_default();
            if !p_list.contains(&p_code) {
                p_list.push(p_code);
            }
            let c_list = children_map.entry(nest_ord as usize).or_default();
            let c_code = fc.code.to_string();
            if !c_list.contains(&c_code) {
                c_list.push(c_code);
            }
        }
        for p in cs_list(fc.node, "property") {
            let pcode = cs_field(p, "code");
            if !pcode.is_empty() {
                declared.insert(pcode.to_string());
            }
            if let Some(target) = p["valueCode"].as_str().filter(|s| !s.is_empty()) {
                if pcode == "parent" || parent_prop_codes.contains(&pcode) {
                    has_prop_hierarchy = true;
                    let p_list = parents_map.entry(fc.ord).or_default();
                    if !p_list.iter().any(|x| x == target) {
                        p_list.push(target.to_string());
                    }
                    if let Some(&p_ord) = code_to_ord.get(target) {
                        let c_list = children_map.entry(p_ord).or_default();
                        if !c_list.iter().any(|x| x == fc.code) {
                            c_list.push(fc.code.to_string());
                        }
                    }
                } else if pcode == "child" || child_prop_codes.contains(&pcode) {
                    has_prop_hierarchy = true;
                    let c_list = children_map.entry(fc.ord).or_default();
                    if !c_list.iter().any(|x| x == target) {
                        c_list.push(target.to_string());
                    }
                    if let Some(&c_ord) = code_to_ord.get(target) {
                        let p_list = parents_map.entry(c_ord).or_default();
                        if !p_list.iter().any(|x| x == fc.code) {
                            p_list.push(fc.code.to_string());
                        }
                    }
                }
            }
        }
    }

    let mut stmt_concept = tx
        .prepare_cached("INSERT INTO p_concept VALUES(?1,?2,?3,?4,?5)")
        .map_err(|e| format!("prepare p_concept: {e}"))?;
    let mut stmt_node = tx
        .prepare_cached("INSERT INTO p_node VALUES(?1,?2,?3)")
        .map_err(|e| format!("prepare p_node: {e}"))?;
    let mut stmt_parent = tx
        .prepare_cached("INSERT INTO p_parent VALUES(?1,?2,?3,?4)")
        .map_err(|e| format!("prepare p_parent: {e}"))?;
    let mut stmt_child = tx
        .prepare_cached("INSERT INTO p_child VALUES(?1,?2,?3,?4)")
        .map_err(|e| format!("prepare p_child: {e}"))?;
    let mut stmt_value = tx
        .prepare_cached("INSERT INTO p_value VALUES(?1,?2,?3,?4,?5)")
        .map_err(|e| format!("prepare p_value: {e}"))?;
    let mut stmt_code = tx
        .prepare_cached("INSERT INTO p_code VALUES(?1,?2,?3)")
        .map_err(|e| format!("prepare p_code: {e}"))?;
    let mut stmt_known = tx
        .prepare_cached("INSERT INTO p_known VALUES(?1,?2,?3,?4,?5,?6)")
        .map_err(|e| format!("prepare p_known: {e}"))?;

    // lang -> word -> Vec<ord>
    let mut word_postings: BTreeMap<String, BTreeMap<String, Vec<usize>>> = BTreeMap::new();
    let mut dynamic_known = false;

    for fc in &flat {
        let ord = fc.ord;
        let is_inact = concept_is_inactive(fc.node);
        stmt_concept
            .execute(params![
                cs_idx,
                ord as i64,
                fc.nest.map(|n| n as i64),
                fc.code,
                !is_inact
            ])
            .map_err(|e| format!("insert p_concept: {e}"))?;

        let own_json = without_key(fc.node, "concept").to_string();
        stmt_node
            .execute(params![cs_idx, ord as i64, own_json])
            .map_err(|e| format!("insert p_node: {e}"))?;

        stmt_code
            .execute(params![cs_idx, fc.code.to_lowercase(), ord as i64])
            .map_err(|e| format!("insert p_code: {e}"))?;

        // Known properties
        let mut not_selectable: Option<String> = None;
        let mut status: Option<String> = None;
        let mut deprecated = false;
        for p in cs_list(fc.node, "property") {
            let pcode = cs_field(p, "code");
            if p["valueDateTime"].is_string() {
                dynamic_known = true;
            }
            if let Some(val_str) = js_primitive(p) {
                stmt_value
                    .execute(params![cs_idx, pcode, val_str, ord as i64, 0i64])
                    .map_err(|e| format!("insert p_value: {e}"))?;
                if matches!(pcode, "notSelectable" | "abstract" | "not-selectable") {
                    not_selectable = Some(val_str);
                } else if pcode == "status" {
                    if val_str == "deprecated" {
                        deprecated = true;
                    }
                    status = Some(val_str);
                } else if matches!(pcode, "deprecated" | "deprecationDate")
                    && (p["valueBoolean"] == true)
                {
                    deprecated = true;
                }
            }
        }
        if let Some(nest_ord) = fc.nest {
            let p_code = flat[nest_ord as usize].code;
            stmt_value
                .execute(params![cs_idx, "parent", p_code, ord as i64, 0i64])
                .map_err(|e| format!("insert p_value parent: {e}"))?;
        }

        if not_selectable.is_some() || status.is_some() || is_inact || deprecated {
            stmt_known
                .execute(params![
                    cs_idx,
                    ord as i64,
                    not_selectable,
                    status,
                    is_inact,
                    deprecated
                ])
                .map_err(|e| format!("insert p_known: {e}"))?;
        }

        if let Some(ps) = parents_map.get(&ord) {
            for (seq, pcode) in ps.iter().enumerate() {
                stmt_parent
                    .execute(params![cs_idx, ord as i64, seq as i64, pcode])
                    .map_err(|e| format!("insert p_parent: {e}"))?;
            }
        }
        if let Some(cs) = children_map.get(&ord) {
            for (seq, ccode) in cs.iter().enumerate() {
                stmt_child
                    .execute(params![cs_idx, ord as i64, seq as i64, ccode])
                    .map_err(|e| format!("insert p_child: {e}"))?;
                stmt_value
                    .execute(params![cs_idx, "child", ccode, ord as i64, 1i64])
                    .map_err(|e| format!("insert p_value child: {e}"))?;
            }
        }

        // Words & text languages
        let disp = cs_field(fc.node, "display");
        if !disp.is_empty() {
            let pl = primary_lang(default_lang);
            text_languages.insert(pl.clone());
            let map = word_postings.entry(pl).or_default();
            for w in extract_words(disp) {
                let ids = map.entry(w).or_default();
                if ids.last() != Some(&ord) {
                    ids.push(ord);
                }
            }
        }
        for d in cs_list(fc.node, "designation") {
            let val = cs_field(d, "value");
            if !val.is_empty() {
                let dlang = d["language"]
                    .as_str()
                    .filter(|s| !s.is_empty())
                    .unwrap_or(default_lang);
                let pl = primary_lang(dlang);
                text_languages.insert(pl.clone());
                let map = word_postings.entry(pl).or_default();
                for w in extract_words(val) {
                    let ids = map.entry(w).or_default();
                    if ids.last() != Some(&ord) {
                        ids.push(ord);
                    }
                }
            }
        }
    }

    let mut stmt_word = tx
        .prepare_cached("INSERT INTO p_word VALUES(?1,?2,?3,?4,?5)")
        .map_err(|e| format!("prepare p_word: {e}"))?;
    let mut word_languages: Vec<String> = Vec::new();
    for (lang, words_map) in &word_postings {
        if !words_map.is_empty() {
            word_languages.push(lang.clone());
        }
        for (word, ids) in words_map {
            let stem = stem_word(word, lang);
            stmt_word
                .execute(params![cs_idx, lang, word, stem, ids_blob(ids)])
                .map_err(|e| format!("insert p_word: {e}"))?;
        }
    }

    // p_walk: null when no property-based hierarchy exists (matching tx-wt compute_walk)
    let walk_json = if !has_prop_hierarchy {
        "null".to_string()
    } else {
        let mut ch_obj = serde_json::Map::new();
        for (&ord, cs) in &children_map {
            ch_obj.insert(flat[ord].code.to_string(), json!(cs));
        }
        let order: Vec<&str> = flat.iter().map(|f| f.code).collect();
        json!({
            "order": order,
            "children": ch_obj,
            "reached": {}
        })
        .to_string()
    };
    tx.prepare_cached("INSERT INTO p_walk VALUES(?1,?2)")
        .map_err(|e| format!("prepare p_walk: {e}"))?
        .execute(params![cs_idx, walk_json])
        .map_err(|e| format!("insert p_walk: {e}"))?;

    let languages_vec: Vec<&String> = text_languages.iter().collect();
    let declared_vec: Vec<&String> = declared.iter().collect();
    tx.prepare_cached("INSERT INTO p_header VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9)")
        .map_err(|e| format!("prepare p_header: {e}"))?
        .execute(params![
            cs_idx,
            file,
            slot,
            flat.len() as i64,
            // Strip BOTH `concept` AND HTML narrative `text` from `p_header.resource` ONLY
            // (cuts THO v3-ActCode header from 725 KiB -> ~11 KiB while exact original JSON stays in `body.raw_deflate`!)
            without_keys(source, &["concept", "text"]).to_string(),
            serde_json::to_string(&languages_vec).map_err(|e| format!("languages: {e}"))?,
            serde_json::to_string(&declared_vec).map_err(|e| format!("declared: {e}"))?,
            serde_json::to_string(&word_languages).map_err(|e| format!("word_languages: {e}"))?,
            dynamic_known,
        ])
        .map_err(|e| format!("insert p_header: {e}"))?;

    tx.prepare_cached("INSERT OR IGNORE INTO p_complete VALUES(?1)")
        .map_err(|e| format!("prepare p_complete: {e}"))?
        .execute(params![file])
        .map_err(|e| format!("insert p_complete: {e}"))?;

    Ok(flat.len())
}

#[test]
fn questionnaire_example_is_addressable_without_shadowing_the_package() {
    let root = std::env::temp_dir().join(format!("questionnaire-test-{}", std::process::id()));
    let dir = root.join("package");
    fs::create_dir_all(dir.join("example")).unwrap();
    fs::write(
        dir.join("package.json"),
        r#"{"name":"example.form","version":"1.0.0","fhirVersions":["4.0.1"]}"#,
    )
    .unwrap();
    for (name, kind, url) in [
        ("main", "Questionnaire", "urn:main"),
        ("example/duplicate", "Questionnaire", "urn:main"),
        ("example/form", "Questionnaire", "urn:form"),
        ("example/patient", "Patient", "urn:patient"),
    ] {
        fs::write(
            dir.join(format!("{name}.json")),
            format!(r#"{{"resourceType":"{kind}","url":"{url}","status":"active"}}"#),
        )
        .unwrap();
    }
    let (key, _) = generate_ephemeral_hybrid_signing_key().unwrap();
    let report =
        build_package_leaf(&root, &root.join("cas"), &key, None, "test", false, false).unwrap();
    let db = rusqlite::Connection::open(report.cas_path).unwrap();
    let entries: String = db
        .query_row(
            "SELECT group_concat(file,',') FROM (SELECT file FROM entry ORDER BY rid)",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(entries, "main.json,example/form.json");
    fs::remove_dir_all(root).unwrap();
}
