//! Streaming single-file read-only SQLite IG pack builder (`fhir-sqlite-pack/v1`).
//!
//! Writes ONE immutable SQLite database (`PRAGMA page_size=4096; journal_mode=DELETE; VACUUM`)
//! holding both:
//!   (a) Pruned closed-hull FHIR packages & deflated resources (`packages`, `entries`), AND
//!   (b) Normalized B-tree indexed CodeSystems & ValueSets (`tx_system`, `tx_code_system`,
//!       `tx_cs_concept`, `tx_value_set`, `tx_vs_member`, `tx_vs_exclude`, `tx_external_system`)
//! so `validator-wt` + SQLite-in-WASM do O(log N) point lookups with ZERO eager JSON parsing.

use crate::catalog::{PackageCatalog, PackageMeta};
use crate::hull::{strip_version, HullResult};
use crate::lockfile::{
    IgInfo, LockedPackage, PackLock, PackageResourceCounts, SqlitePackInfo, TerminologySummary,
};
use flate2::write::DeflateEncoder;
use flate2::Compression;
use rusqlite::{params, Connection};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, HashMap};
use std::fs::{self, File};
use std::io::{BufReader, Read, Write};
use std::path::Path;

pub const PACK_SCHEMA_VERSION: &str = "fhir-sqlite-pack/v1";
pub const PACK_PAGE_SIZE: u32 = 4096;
/// Aligned with `tx-wt`'s `DEFAULT_MIN_CONCEPTS = 200`: CodeSystems/ValueSets with more than
/// this many concepts/members store a tiny metadata stub in `entries.compressed_json` while
/// all concepts/members are served from the indexed `tx_*` B-tree tables.
pub const LARGE_TX_THRESHOLD: usize = 200;

const SCHEMA_TABLES: &str = "
CREATE TABLE pack_meta (
  key TEXT PRIMARY KEY,
  value TEXT NOT NULL
) WITHOUT ROWID;

CREATE TABLE packages (
  pkg_id INTEGER PRIMARY KEY,
  id TEXT NOT NULL,
  version TEXT NOT NULL,
  vid TEXT NOT NULL UNIQUE,
  fhir_version TEXT NOT NULL,
  is_core INTEGER NOT NULL,
  is_root INTEGER NOT NULL,
  package_json TEXT NOT NULL,
  load_order INTEGER NOT NULL
);

CREATE TABLE entries (
  pkg_id INTEGER NOT NULL,
  file TEXT NOT NULL,
  resource_type TEXT NOT NULL,
  id TEXT,
  url TEXT,
  version TEXT,
  supplements TEXT,
  content TEXT,
  derivation TEXT,
  identifiers TEXT,
  is_other INTEGER NOT NULL DEFAULT 0,
  indexed_in_tx INTEGER NOT NULL DEFAULT 0,
  plain_len INTEGER NOT NULL,
  compressed_json BLOB,
  PRIMARY KEY (pkg_id, file)
) WITHOUT ROWID;

CREATE TABLE tx_system (
  sys_id INTEGER PRIMARY KEY,
  url TEXT NOT NULL UNIQUE
);

CREATE TABLE tx_code_system (
  cs_id INTEGER PRIMARY KEY,
  sys_id INTEGER NOT NULL,
  pkg_id INTEGER NOT NULL,
  file TEXT NOT NULL,
  url TEXT NOT NULL,
  version TEXT,
  name TEXT,
  title TEXT,
  status TEXT,
  content TEXT NOT NULL,
  case_sensitive INTEGER NOT NULL,
  concept_count INTEGER NOT NULL,
  metadata_json TEXT NOT NULL
);

CREATE TABLE tx_cs_concept (
  cs_id INTEGER NOT NULL,
  code TEXT NOT NULL,
  code_lc TEXT NOT NULL,
  display TEXT,
  active INTEGER NOT NULL,
  parent_code TEXT,
  designations_json TEXT,
  properties_json TEXT,
  PRIMARY KEY (cs_id, code)
) WITHOUT ROWID;

CREATE TABLE tx_value_set (
  vs_id INTEGER PRIMARY KEY,
  pkg_id INTEGER NOT NULL,
  file TEXT NOT NULL,
  id TEXT,
  url TEXT NOT NULL,
  version TEXT,
  name TEXT,
  title TEXT,
  status TEXT,
  description TEXT,
  publisher TEXT,
  date TEXT,
  has_expansion INTEGER NOT NULL,
  has_compose INTEGER NOT NULL,
  member_count INTEGER NOT NULL,
  category TEXT NOT NULL,
  compose_json TEXT,
  imports_json TEXT,
  include_systems_json TEXT
);

CREATE TABLE tx_vs_member (
  vs_id INTEGER NOT NULL,
  sys_id INTEGER NOT NULL,
  code TEXT NOT NULL,
  version TEXT,
  display TEXT,
  inactive INTEGER NOT NULL DEFAULT 0,
  source INTEGER NOT NULL DEFAULT 0,
  PRIMARY KEY (vs_id, sys_id, code)
) WITHOUT ROWID;

CREATE TABLE tx_vs_exclude (
  vs_id INTEGER NOT NULL,
  sys_id INTEGER NOT NULL,
  code TEXT NOT NULL,
  PRIMARY KEY (vs_id, sys_id, code)
) WITHOUT ROWID;

CREATE TABLE tx_external_system (
  system_url TEXT PRIMARY KEY,
  label TEXT NOT NULL,
  reasons TEXT NOT NULL,
  bounded_slice_count INTEGER NOT NULL,
  open_world_vs_count INTEGER NOT NULL
) WITHOUT ROWID;
";

const SCHEMA_INDEXES: &str = "
CREATE INDEX idx_entries_url ON entries(resource_type, url, version);
CREATE INDEX idx_tx_cs_url ON tx_code_system(url, version);
CREATE INDEX idx_tx_cs_concept_lc ON tx_cs_concept(cs_id, code_lc);
CREATE INDEX idx_tx_cs_concept_parent ON tx_cs_concept(cs_id, parent_code) WHERE parent_code IS NOT NULL;
CREATE INDEX idx_tx_vs_url ON tx_value_set(url, version);
";

// --- Compact typed deserializers for streaming CodeSystem & ValueSet ingestion ---

#[derive(Debug, Deserialize)]
struct FullCsDoc {
    id: Option<String>,
    url: Option<String>,
    version: Option<String>,
    name: Option<String>,
    title: Option<String>,
    status: Option<String>,
    supplements: Option<String>,
    content: Option<String>,
    #[serde(rename = "caseSensitive")]
    case_sensitive: Option<bool>,
    identifier: Option<Value>,
    concept: Option<Vec<FullCsConcept>>,
}

#[derive(Debug, Deserialize)]
struct FullCsConcept {
    code: String,
    display: Option<String>,
    designation: Option<Vec<FullDesignation>>,
    property: Option<Vec<Value>>,
    concept: Option<Vec<FullCsConcept>>,
}

#[derive(Debug, Deserialize, Serialize)]
struct FullDesignation {
    language: Option<String>,
    #[serde(rename = "use")]
    use_coding: Option<Value>,
    value: Option<String>,
}

#[derive(Debug, Deserialize)]
struct FullVsDoc {
    id: Option<String>,
    url: Option<String>,
    version: Option<String>,
    name: Option<String>,
    title: Option<String>,
    status: Option<String>,
    description: Option<String>,
    publisher: Option<String>,
    date: Option<String>,
    identifier: Option<Value>,
    compose: Option<FullVsCompose>,
    expansion: Option<FullVsExpansion>,
}

#[derive(Debug, Deserialize)]
struct FullVsCompose {
    inactive: Option<bool>,
    include: Option<Vec<FullVsClause>>,
    exclude: Option<Vec<FullVsClause>>,
}

#[derive(Debug, Deserialize)]
struct FullVsClause {
    system: Option<String>,
    version: Option<String>,
    #[serde(rename = "valueSet")]
    value_set: Option<Vec<String>>,
    concept: Option<Vec<FullVsConcept>>,
    filter: Option<Vec<FullVsFilter>>,
}

#[derive(Debug, Deserialize)]
struct FullVsConcept {
    code: String,
    display: Option<String>,
}

#[derive(Debug, Deserialize, Serialize)]
struct FullVsFilter {
    property: Option<String>,
    op: Option<String>,
    value: Option<String>,
}

#[derive(Debug, Deserialize)]
struct FullVsExpansion {
    contains: Option<Vec<FullVsContains>>,
}

#[derive(Debug, Deserialize)]
struct FullVsContains {
    system: Option<String>,
    version: Option<String>,
    code: Option<String>,
    display: Option<String>,
    inactive: Option<bool>,
    contains: Option<Vec<FullVsContains>>,
}

fn deflate_raw(data: &[u8]) -> Result<Vec<u8>, String> {
    let mut enc = DeflateEncoder::new(Vec::with_capacity(data.len() / 4 + 64), Compression::new(6));
    enc.write_all(data)
        .map_err(|e| format!("deflate write failed: {e}"))?;
    enc.finish()
        .map_err(|e| format!("deflate finish failed: {e}"))
}

fn count_cs_concepts_typed(concepts: &[FullCsConcept]) -> usize {
    let mut total = 0usize;
    let mut stack: Vec<&FullCsConcept> = concepts.iter().collect();
    while let Some(c) = stack.pop() {
        total += 1;
        if let Some(ch) = &c.concept {
            stack.extend(ch.iter());
        }
    }
    total
}

fn count_vs_contains_typed(items: &[FullVsContains]) -> usize {
    let mut total = 0usize;
    let mut stack: Vec<&FullVsContains> = items.iter().collect();
    while let Some(c) = stack.pop() {
        if c.code.is_some() {
            total += 1;
        }
        if let Some(ch) = &c.contains {
            stack.extend(ch.iter());
        }
    }
    total
}

fn is_concept_inactive(props: Option<&[Value]>) -> bool {
    let Some(props) = props else { return false };
    for p in props {
        let code = p.get("code").and_then(Value::as_str).unwrap_or("");
        if code == "inactive" && p.get("valueBoolean").and_then(Value::as_bool) == Some(true) {
            return true;
        }
        if code == "status"
            && matches!(
                p.get("valueCode").or_else(|| p.get("valueString")).and_then(Value::as_str),
                Some("retired" | "inactive" | "deprecated")
            )
        {
            return true;
        }
    }
    false
}

fn minify_file_json(path: &Path, strip_narrative: bool) -> Result<Vec<u8>, String> {
    let file =
        File::open(path).map_err(|e| format!("Failed opening {}: {e}", path.display()))?;
    let mut val: Value = serde_json::from_reader(BufReader::new(file))
        .map_err(|e| format!("Failed parsing {}: {e}", path.display()))?;
    if strip_narrative {
        if let Some(obj) = val.as_object_mut() {
            obj.remove("text");
        }
    }
    serde_json::to_vec(&val).map_err(|e| format!("Failed serializing JSON: {e}"))
}

fn streaming_file_sha256(path: &Path) -> Result<(String, u64), String> {
    let mut file =
        File::open(path).map_err(|e| format!("Failed opening {} for sha256: {e}", path.display()))?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    let mut total = 0u64;
    loop {
        let n = file
            .read(&mut buf)
            .map_err(|e| format!("Failed reading {}: {e}", path.display()))?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
        total += n as u64;
    }
    Ok((format!("{:x}", hasher.finalize()), total))
}

struct SystemInterner {
    map: HashMap<String, i64>,
    next_id: i64,
}

impl SystemInterner {
    fn new() -> Self {
        Self {
            map: HashMap::new(),
            next_id: 1,
        }
    }

    fn intern(&mut self, stmt: &mut rusqlite::Statement<'_>, url: &str) -> Result<i64, String> {
        if let Some(&id) = self.map.get(url) {
            return Ok(id);
        }
        let id = self.next_id;
        self.next_id += 1;
        stmt.execute(params![id, url])
            .map_err(|e| format!("tx_system insert failed: {e}"))?;
        self.map.insert(url.to_string(), id);
        Ok(id)
    }
}

pub fn write_sqlite_pack(
    catalog: &PackageCatalog,
    hull: &HullResult,
    out_sqlite_path: &Path,
    strip_narrative: bool,
) -> Result<PackLock, String> {
    if let Some(parent) = out_sqlite_path.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent)
                .map_err(|e| format!("Failed creating {}: {e}", parent.display()))?;
        }
    }

    // Write to a sibling temp file then atomically rename so partial builds never linger.
    let tmp_path = out_sqlite_path.with_extension("sqlite.tmp");
    if tmp_path.exists() {
        let _ = fs::remove_file(&tmp_path);
    }

    // Determine which packages actually contribute at least one hull resource,
    // ordered: core FIRST, then intermediate dependencies (deepest first), then root IG LAST.
    let mut pkg_counts: BTreeMap<usize, PackageResourceCounts> = BTreeMap::new();
    for u in &hull.hull_sd_urls {
        let pkg_idx = catalog.sds[u].pkg_idx;
        pkg_counts.entry(pkg_idx).or_default().sd += 1;
    }
    for u in &hull.all_vs_urls {
        let pkg_idx = catalog.vss[u].pkg_idx;
        pkg_counts.entry(pkg_idx).or_default().vs += 1;
    }
    for u in &hull.hull_cs_urls {
        let pkg_idx = catalog.css[u].pkg_idx;
        pkg_counts.entry(pkg_idx).or_default().cs += 1;
    }

    let mut active_pkgs: Vec<&PackageMeta> = catalog
        .packages
        .iter()
        .filter(|p| pkg_counts.contains_key(&p.pkg_idx))
        .collect();

    fn pkg_rank(p: &PackageMeta) -> (u8, isize, &str) {
        if p.is_core {
            (0, 0, p.resolved.as_str())
        } else if p.is_root {
            (2, 0, p.resolved.as_str())
        } else {
            (1, -(p.depth as isize), p.resolved.as_str())
        }
    }

    active_pkgs.sort_by(|a, b| pkg_rank(a).cmp(&pkg_rank(b)));

    // Map catalog pkg_idx -> SQLite pkg_id (0..N in load_order)
    let mut pkg_id_map: HashMap<usize, i64> = HashMap::new();
    let mut pkg_hashers: Vec<Sha256> = Vec::with_capacity(active_pkgs.len());
    for (load_order, p) in active_pkgs.iter().enumerate() {
        pkg_id_map.insert(p.pkg_idx, load_order as i64);
        let mut h = Sha256::new();
        h.update(p.manifest_minified.as_bytes());
        pkg_hashers.push(h);
    }

    let mut total_cs = 0usize;
    let mut total_cs_concepts = 0usize;
    let mut total_vs = 0usize;
    let mut total_vs_members = 0usize;
    let mut total_vs_excludes = 0usize;
    let mut stubbed_large_resources = 0usize;

    {
        let mut db = Connection::open(&tmp_path)
            .map_err(|e| format!("Failed opening SQLite {}: {e}", tmp_path.display()))?;

        // Set immutable page size BEFORE creating any tables; cap cache at 16 MiB to bound RSS!
        db.execute_batch(&format!(
            "PRAGMA page_size = {PACK_PAGE_SIZE};
             PRAGMA journal_mode = OFF;
             PRAGMA synchronous = OFF;
             PRAGMA temp_store = MEMORY;
             PRAGMA locking_mode = EXCLUSIVE;
             PRAGMA cache_size = -16384;"
        ))
        .map_err(|e| format!("SQLite pragmas failed: {e}"))?;

        db.execute_batch(SCHEMA_TABLES)
            .map_err(|e| format!("SQLite schema creation failed: {e}"))?;

        let tx = db
            .transaction()
            .map_err(|e| format!("Failed starting transaction: {e}"))?;

        // 1. Insert packages
        {
            let mut stmt_pkg = tx
                .prepare(
                    "INSERT INTO packages
                     (pkg_id, id, version, vid, fhir_version, is_core, is_root, package_json, load_order)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
                )
                .map_err(|e| format!("prepare packages: {e}"))?;
            for (load_order, p) in active_pkgs.iter().enumerate() {
                let vid = format!("{}#{}", p.id, p.version);
                stmt_pkg
                    .execute(params![
                        load_order as i64,
                        p.id,
                        p.version,
                        vid,
                        p.fhir_version,
                        i64::from(p.is_core),
                        i64::from(p.is_root),
                        p.manifest_minified,
                        load_order as i64,
                    ])
                    .map_err(|e| format!("insert package {}: {e}", p.resolved))?;
            }
        }

        // Prepare reusable statements for streaming resource inserts
        {
            let mut stmt_entry = tx
                .prepare(
                    "INSERT OR REPLACE INTO entries
                     (pkg_id, file, resource_type, id, url, version, supplements, content,
                      derivation, identifiers, is_other, indexed_in_tx, plain_len, compressed_json)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, 0, ?11, ?12, ?13)",
                )
                .map_err(|e| format!("prepare entries: {e}"))?;

            let mut stmt_sys = tx
                .prepare("INSERT INTO tx_system (sys_id, url) VALUES (?1, ?2)")
                .map_err(|e| format!("prepare tx_system: {e}"))?;
            let mut interner = SystemInterner::new();

            // 2. Stream closed-hull StructureDefinitions (one file at a time)
            for sd_url in &hull.hull_sd_urls {
                let rec = &catalog.sds[sd_url];
                let pkg_id = pkg_id_map[&rec.pkg_idx];
                let file = File::open(&rec.path)
                    .map_err(|e| format!("open SD {}: {e}", rec.path.display()))?;
                let mut val: Value = serde_json::from_reader(BufReader::new(file))
                    .map_err(|e| format!("parse SD {}: {e}", rec.path.display()))?;
                if strip_narrative {
                    if let Some(obj) = val.as_object_mut() {
                        obj.remove("text");
                    }
                }
                let id = val.get("id").and_then(Value::as_str).map(str::to_owned);
                let url = val.get("url").and_then(Value::as_str).map(str::to_owned);
                let version = val
                    .get("version")
                    .and_then(Value::as_str)
                    .map(str::to_owned);
                let derivation = val
                    .get("derivation")
                    .and_then(Value::as_str)
                    .map(str::to_owned);
                let identifiers = val.get("identifier").map(|v| v.to_string());

                let mini = serde_json::to_vec(&val)
                    .map_err(|e| format!("serialize SD {}: {e}", rec.filename))?;
                drop(val);
                pkg_hashers[pkg_id as usize].update(&mini);
                let compressed = deflate_raw(&mini)?;

                stmt_entry
                    .execute(params![
                        pkg_id,
                        rec.filename,
                        "StructureDefinition",
                        id,
                        url,
                        version,
                        Option::<String>::None,
                        Option::<String>::None,
                        derivation,
                        identifiers,
                        0i64,
                        mini.len() as i64,
                        compressed,
                    ])
                    .map_err(|e| format!("insert SD entry {}: {e}", rec.filename))?;
            }

            // 3. Stream closed-hull CodeSystems (one file at a time)
            let mut stmt_cs = tx
                .prepare(
                    "INSERT INTO tx_code_system
                     (cs_id, sys_id, pkg_id, file, url, version, name, title, status,
                      content, case_sensitive, concept_count, metadata_json)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)",
                )
                .map_err(|e| format!("prepare tx_code_system: {e}"))?;

            let mut stmt_cs_concept = tx
                .prepare(
                    "INSERT OR IGNORE INTO tx_cs_concept
                     (cs_id, code, code_lc, display, active, parent_code, designations_json, properties_json)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
                )
                .map_err(|e| format!("prepare tx_cs_concept: {e}"))?;

            for (idx, cs_url) in hull.hull_cs_urls.iter().enumerate() {
                let cs_id = (idx + 1) as i64;
                let rec = &catalog.css[cs_url];
                let pkg_id = pkg_id_map[&rec.pkg_idx];
                let file = File::open(&rec.path)
                    .map_err(|e| format!("open CS {}: {e}", rec.path.display()))?;
                let cs: FullCsDoc = serde_json::from_reader(BufReader::new(file))
                    .map_err(|e| format!("parse CS {}: {e}", rec.path.display()))?;

                let url = cs.url.as_deref().unwrap_or(cs_url);
                let sys_id = interner.intern(&mut stmt_sys, url)?;
                let content = cs.content.as_deref().unwrap_or("complete");
                let case_sensitive = cs.case_sensitive.unwrap_or(true);
                let concept_count = cs
                    .concept
                    .as_deref()
                    .map(count_cs_concepts_typed)
                    .unwrap_or(0);

                let stub_json = build_cs_stub(&cs, url, content, case_sensitive);
                let stub_str = serde_json::to_string(&stub_json)
                    .map_err(|e| format!("serialize CS stub: {e}"))?;

                stmt_cs
                    .execute(params![
                        cs_id,
                        sys_id,
                        pkg_id,
                        rec.filename,
                        url,
                        cs.version,
                        cs.name,
                        cs.title,
                        cs.status,
                        content,
                        i64::from(case_sensitive),
                        concept_count as i64,
                        stub_str,
                    ])
                    .map_err(|e| format!("insert tx_code_system {url}: {e}"))?;

                // Flatten & insert concepts into tx_cs_concept
                if let Some(concepts) = &cs.concept {
                    let mut inserted = 0usize;
                    insert_cs_concepts_recursive(
                        cs_id,
                        concepts,
                        None,
                        &mut stmt_cs_concept,
                        &mut inserted,
                    )?;
                    total_cs_concepts += inserted;
                }
                total_cs += 1;

                // Write entry blob: full minified JSON if small (<= 200), tiny metadata stub if large!
                let identifiers = cs.identifier.as_ref().map(|v| v.to_string());
                let entry_bytes = if concept_count > LARGE_TX_THRESHOLD {
                    stubbed_large_resources += 1;
                    stub_str.into_bytes()
                } else {
                    minify_file_json(&rec.path, strip_narrative)?
                };
                pkg_hashers[pkg_id as usize].update(&entry_bytes);
                let compressed = deflate_raw(&entry_bytes)?;

                stmt_entry
                    .execute(params![
                        pkg_id,
                        rec.filename,
                        "CodeSystem",
                        cs.id,
                        url,
                        cs.version,
                        cs.supplements,
                        content,
                        Option::<String>::None,
                        identifiers,
                        1i64,
                        entry_bytes.len() as i64,
                        compressed,
                    ])
                    .map_err(|e| format!("insert CS entry {}: {e}", rec.filename))?;
            }

            // 4. Stream closed-hull ValueSets (one file at a time — giant VSAC files drop immediately!)
            let mut stmt_vs = tx
                .prepare(
                    "INSERT INTO tx_value_set
                     (vs_id, pkg_id, file, id, url, version, name, title, status, description,
                      publisher, date, has_expansion, has_compose, member_count, category,
                      compose_json, imports_json, include_systems_json)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19)",
                )
                .map_err(|e| format!("prepare tx_value_set: {e}"))?;

            let mut stmt_vs_member = tx
                .prepare(
                    "INSERT INTO tx_vs_member
                     (vs_id, sys_id, code, version, display, inactive, source)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
                     ON CONFLICT(vs_id, sys_id, code) DO UPDATE SET
                       display = COALESCE(tx_vs_member.display, excluded.display),
                       version = COALESCE(tx_vs_member.version, excluded.version)",
                )
                .map_err(|e| format!("prepare tx_vs_member: {e}"))?;

            let mut stmt_vs_exclude = tx
                .prepare(
                    "INSERT OR IGNORE INTO tx_vs_exclude (vs_id, sys_id, code) VALUES (?1, ?2, ?3)",
                )
                .map_err(|e| format!("prepare tx_vs_exclude: {e}"))?;

            for (idx, vs_url) in hull.all_vs_urls.iter().enumerate() {
                let vs_id = (idx + 1) as i64;
                let rec = &catalog.vss[vs_url];
                let pkg_id = pkg_id_map[&rec.pkg_idx];
                let file = File::open(&rec.path)
                    .map_err(|e| format!("open VS {}: {e}", rec.path.display()))?;
                let vs: FullVsDoc = serde_json::from_reader(BufReader::new(file))
                    .map_err(|e| format!("parse VS {}: {e}", rec.path.display()))?;

                let url = vs.url.as_deref().unwrap_or(vs_url);
                let has_compose = vs.compose.is_some();
                let has_expansion = vs
                    .expansion
                    .as_ref()
                    .and_then(|e| e.contains.as_deref())
                    .is_some_and(|c| !c.is_empty());

                // Build compact compose_json (replacing inline concept arrays with `concepts_in_table: true`)
                // while streaming inline concepts + excludes straight into SQLite!
                let mut imports: Vec<String> = Vec::new();
                let mut include_systems: Vec<(String, Option<String>)> = Vec::new();
                let mut vs_member_inserts = 0usize;
                let mut vs_exclude_inserts = 0usize;

                let compose_json = if let Some(comp) = &vs.compose {
                    let mut out_comp = serde_json::Map::new();
                    if let Some(inact) = comp.inactive {
                        out_comp.insert("inactive".into(), Value::Bool(inact));
                    }
                    if let Some(includes) = &comp.include {
                        let mut out_inc = Vec::with_capacity(includes.len());
                        for clause in includes {
                            let mut cobj = serde_json::Map::new();
                            if let Some(sys) = &clause.system {
                                cobj.insert("system".into(), Value::String(sys.clone()));
                                include_systems.push((sys.clone(), clause.version.clone()));
                            }
                            if let Some(ver) = &clause.version {
                                cobj.insert("version".into(), Value::String(ver.clone()));
                            }
                            if let Some(vss) = &clause.value_set {
                                for child in vss {
                                    imports.push(strip_version(child).to_string());
                                }
                                cobj.insert("valueSet".into(), json!(vss));
                            }
                            if let Some(flts) = &clause.filter {
                                if !flts.is_empty() {
                                    cobj.insert("filter".into(), json!(flts));
                                }
                            }
                            if let Some(concepts) = &clause.concept {
                                if !concepts.is_empty() {
                                    cobj.insert("concepts_in_table".into(), Value::Bool(true));
                                    cobj.insert("concept_count".into(), json!(concepts.len()));
                                    let sys_str = clause.system.as_deref().unwrap_or("");
                                    let sys_id = interner.intern(&mut stmt_sys, sys_str)?;
                                    for c in concepts {
                                        stmt_vs_member
                                            .execute(params![
                                                vs_id,
                                                sys_id,
                                                c.code,
                                                clause.version,
                                                c.display,
                                                0i64,
                                                0i64,
                                            ])
                                            .map_err(|e| {
                                                format!("insert vs_member compose {url}: {e}")
                                            })?;
                                        vs_member_inserts += 1;
                                    }
                                }
                            }
                            out_inc.push(Value::Object(cobj));
                        }
                        if !out_inc.is_empty() {
                            out_comp.insert("include".into(), Value::Array(out_inc));
                        }
                    }
                    if let Some(excludes) = &comp.exclude {
                        let mut out_exc = Vec::with_capacity(excludes.len());
                        for clause in excludes {
                            let mut cobj = serde_json::Map::new();
                            if let Some(sys) = &clause.system {
                                cobj.insert("system".into(), Value::String(sys.clone()));
                            }
                            if let Some(ver) = &clause.version {
                                cobj.insert("version".into(), Value::String(ver.clone()));
                            }
                            if let Some(vss) = &clause.value_set {
                                cobj.insert("valueSet".into(), json!(vss));
                            }
                            if let Some(flts) = &clause.filter {
                                if !flts.is_empty() {
                                    cobj.insert("filter".into(), json!(flts));
                                }
                            }
                            if let Some(concepts) = &clause.concept {
                                if !concepts.is_empty() {
                                    cobj.insert("excludes_in_table".into(), Value::Bool(true));
                                    let sys_str = clause.system.as_deref().unwrap_or("");
                                    let sys_id = interner.intern(&mut stmt_sys, sys_str)?;
                                    for c in concepts {
                                        stmt_vs_exclude
                                            .execute(params![vs_id, sys_id, c.code])
                                            .map_err(|e| {
                                                format!("insert vs_exclude {url}: {e}")
                                            })?;
                                        vs_exclude_inserts += 1;
                                    }
                                }
                            }
                            out_exc.push(Value::Object(cobj));
                        }
                        if !out_exc.is_empty() {
                            out_comp.insert("exclude".into(), Value::Array(out_exc));
                        }
                    }
                    if out_comp.is_empty() {
                        None
                    } else {
                        Some(
                            serde_json::to_string(&Value::Object(out_comp))
                                .map_err(|e| format!("serialize compose_json: {e}"))?,
                        )
                    }
                } else {
                    None
                };

                // Stream expansion.contains into tx_vs_member (`source = 1`)
                let mut exp_member_count = 0usize;
                if let Some(exp) = &vs.expansion {
                    if let Some(contains) = &exp.contains {
                        exp_member_count = count_vs_contains_typed(contains);
                        insert_vs_contains_recursive(
                            vs_id,
                            contains,
                            &mut interner,
                            &mut stmt_sys,
                            &mut stmt_vs_member,
                        )?;
                    }
                }

                // Exact distinct member count stored in tx_vs_member for this vs_id
                let distinct_members: i64 = tx
                    .query_row(
                        "SELECT count(*) FROM tx_vs_member WHERE vs_id = ?1",
                        [vs_id],
                        |r| r.get(0),
                    )
                    .map_err(|e| format!("count tx_vs_member: {e}"))?;
                total_vs_members += distinct_members as usize;
                total_vs_excludes += vs_exclude_inserts;
                total_vs += 1;

                let category = hull
                    .vs_primary_category
                    .get(vs_url)
                    .map(String::as_str)
                    .unwrap_or("finite_local");

                let imports_json = if imports.is_empty() {
                    None
                } else {
                    Some(
                        serde_json::to_string(&imports)
                            .map_err(|e| format!("serialize imports: {e}"))?,
                    )
                };
                let include_systems_json = if include_systems.is_empty() {
                    None
                } else {
                    Some(
                        serde_json::to_string(&include_systems)
                            .map_err(|e| format!("serialize include_systems: {e}"))?,
                    )
                };

                stmt_vs
                    .execute(params![
                        vs_id,
                        pkg_id,
                        rec.filename,
                        vs.id,
                        url,
                        vs.version,
                        vs.name,
                        vs.title,
                        vs.status,
                        vs.description,
                        vs.publisher,
                        vs.date,
                        i64::from(has_expansion),
                        i64::from(has_compose),
                        distinct_members,
                        category,
                        compose_json,
                        imports_json,
                        include_systems_json,
                    ])
                    .map_err(|e| format!("insert tx_value_set {url}: {e}"))?;

                let identifiers = vs.identifier.as_ref().map(|v| v.to_string());
                let raw_inline_total = vs_member_inserts.max(exp_member_count);
                let entry_bytes = if raw_inline_total > LARGE_TX_THRESHOLD {
                    stubbed_large_resources += 1;
                    let stub = build_vs_stub(&vs, url);
                    serde_json::to_vec(&stub)
                        .map_err(|e| format!("serialize VS stub: {e}"))?
                } else {
                    minify_file_json(&rec.path, strip_narrative)?
                };
                pkg_hashers[pkg_id as usize].update(&entry_bytes);
                let compressed = deflate_raw(&entry_bytes)?;

                stmt_entry
                    .execute(params![
                        pkg_id,
                        rec.filename,
                        "ValueSet",
                        vs.id,
                        url,
                        vs.version,
                        Option::<String>::None,
                        Option::<String>::None,
                        Option::<String>::None,
                        identifiers,
                        1i64,
                        entry_bytes.len() as i64,
                        compressed,
                    ])
                    .map_err(|e| format!("insert VS entry {}: {e}", rec.filename))?;
            }
        }

        // 5. External terminology ledger table
        {
            let mut stmt_ext = tx
                .prepare(
                    "INSERT INTO tx_external_system
                     (system_url, label, reasons, bounded_slice_count, open_world_vs_count)
                     VALUES (?1, ?2, ?3, ?4, ?5)",
                )
                .map_err(|e| format!("prepare tx_external_system: {e}"))?;
            for ext in &hull.external_systems {
                let reasons = ext.reasons.join(",");
                stmt_ext
                    .execute(params![
                        ext.system,
                        ext.label,
                        reasons,
                        ext.bounded_slice_count as i64,
                        ext.open_world_vs_count as i64,
                    ])
                    .map_err(|e| format!("insert tx_external_system: {e}"))?;
            }
        }

        // 6. Pack metadata
        {
            let root_pkg = &catalog.packages[0];
            let grammar_vec: Vec<&String> = hull.grammar_systems.iter().collect();
            let grammar_json = serde_json::to_string(&grammar_vec)
                .map_err(|e| format!("serialize grammar_systems: {e}"))?;

            let mut stmt_meta = tx
                .prepare("INSERT INTO pack_meta (key, value) VALUES (?1, ?2)")
                .map_err(|e| format!("prepare pack_meta: {e}"))?;

            let meta_pairs: [(&str, String); 13] = [
                ("schema_version", PACK_SCHEMA_VERSION.to_string()),
                ("root_ig", catalog.root_spec.clone()),
                ("ig_id", root_pkg.id.clone()),
                ("ig_version", root_pkg.version.clone()),
                ("fhir_version", root_pkg.fhir_version.clone()),
                ("canonical", root_pkg.canonical.clone().unwrap_or_default()),
                ("title", root_pkg.title.clone().unwrap_or_default()),
                (
                    "strip_narrative",
                    if strip_narrative { "1" } else { "0" }.to_string(),
                ),
                ("built_with", "pack-builder-rs/0.1".to_string()),
                ("importer_cs", "11".to_string()),
                ("importer_vs", "4".to_string()),
                ("grammar_systems", grammar_json),
                ("large_tx_threshold", LARGE_TX_THRESHOLD.to_string()),
            ];
            for (k, v) in meta_pairs {
                stmt_meta
                    .execute(params![k, v])
                    .map_err(|e| format!("insert pack_meta {k}: {e}"))?;
            }
        }

        // 7. Build secondary indexes AFTER bulk inserts for maximum speed & tight B-trees
        tx.execute_batch(SCHEMA_INDEXES)
            .map_err(|e| format!("create secondary indexes failed: {e}"))?;

        tx.commit()
            .map_err(|e| format!("commit failed: {e}"))?;

        // 8. Finalize immutable read-only SQLite file (ANALYZE + DELETE journal + VACUUM)
        db.execute_batch(
            "ANALYZE;
             DROP TABLE IF EXISTS sqlite_stat4;
             PRAGMA locking_mode = NORMAL;
             PRAGMA journal_mode = DELETE;
             VACUUM;",
        )
        .map_err(|e| format!("finalize VACUUM failed: {e}"))?;
    }

    fs::rename(&tmp_path, out_sqlite_path)
        .map_err(|e| format!("rename {} -> {}: {e}", tmp_path.display(), out_sqlite_path.display()))?;

    let (sqlite_sha256, sqlite_bytes) = streaming_file_sha256(out_sqlite_path)?;
    let root_pkg = &catalog.packages[0];

    let locked_packages: Vec<LockedPackage> = active_pkgs
        .iter()
        .enumerate()
        .map(|(load_order, p)| {
            let content_sha256 = format!("{:x}", pkg_hashers[load_order].clone().finalize());
            LockedPackage {
                load_order,
                id: p.id.clone(),
                version: p.version.clone(),
                vid: format!("{}#{}", p.id, p.version),
                requested: p.requested.clone(),
                fhir_version: p.fhir_version.clone(),
                is_core: p.is_core,
                is_root: p.is_root,
                content_sha256,
                counts: pkg_counts.get(&p.pkg_idx).cloned().unwrap_or_default(),
            }
        })
        .collect();

    Ok(PackLock {
        schema: "fhir-sqlite-pack-lock/v1".to_string(),
        pack_format: PACK_SCHEMA_VERSION.to_string(),
        ig: IgInfo {
            id: root_pkg.id.clone(),
            version: root_pkg.version.clone(),
            fhir_version: root_pkg.fhir_version.clone(),
            canonical: root_pkg.canonical.clone(),
            title: root_pkg.title.clone(),
        },
        strip_narrative,
        sqlite_pack: SqlitePackInfo {
            filename: out_sqlite_path
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or("pack.sqlite")
                .to_string(),
            sha256: sqlite_sha256,
            bytes: sqlite_bytes,
            page_size: PACK_PAGE_SIZE,
        },
        packages: locked_packages,
        terminology_summary: TerminologySummary {
            code_systems: total_cs,
            code_system_concepts: total_cs_concepts,
            value_sets: total_vs,
            value_set_members: total_vs_members,
            value_set_excludes: total_vs_excludes,
            stubbed_large_resources,
        },
        grammar_systems: hull.grammar_systems.iter().cloned().collect(),
        external_terminology_ledger: hull.external_systems.clone(),
        unresolved_value_sets: hull.unresolved_vs_urls.iter().cloned().collect(),
        unresolved_structure_definitions: hull.unresolved_sd_urls.iter().cloned().collect(),
        missing_package_dependencies: catalog.missing_deps.clone(),
    })
}

fn build_cs_stub(cs: &FullCsDoc, url: &str, content: &str, case_sensitive: bool) -> Value {
    let mut obj = serde_json::Map::new();
    obj.insert("resourceType".into(), Value::String("CodeSystem".into()));
    if let Some(id) = &cs.id {
        obj.insert("id".into(), Value::String(id.clone()));
    }
    obj.insert("url".into(), Value::String(url.to_string()));
    if let Some(v) = &cs.version {
        obj.insert("version".into(), Value::String(v.clone()));
    }
    if let Some(v) = &cs.name {
        obj.insert("name".into(), Value::String(v.clone()));
    }
    if let Some(v) = &cs.title {
        obj.insert("title".into(), Value::String(v.clone()));
    }
    if let Some(v) = &cs.status {
        obj.insert("status".into(), Value::String(v.clone()));
    }
    obj.insert("content".into(), Value::String(content.to_string()));
    obj.insert("caseSensitive".into(), Value::Bool(case_sensitive));
    Value::Object(obj)
}

fn build_vs_stub(vs: &FullVsDoc, url: &str) -> Value {
    let mut obj = serde_json::Map::new();
    obj.insert("resourceType".into(), Value::String("ValueSet".into()));
    if let Some(id) = &vs.id {
        obj.insert("id".into(), Value::String(id.clone()));
    }
    obj.insert("url".into(), Value::String(url.to_string()));
    if let Some(v) = &vs.version {
        obj.insert("version".into(), Value::String(v.clone()));
    }
    if let Some(v) = &vs.name {
        obj.insert("name".into(), Value::String(v.clone()));
    }
    if let Some(v) = &vs.title {
        obj.insert("title".into(), Value::String(v.clone()));
    }
    if let Some(v) = &vs.status {
        obj.insert("status".into(), Value::String(v.clone()));
    }
    Value::Object(obj)
}

fn insert_cs_concepts_recursive(
    cs_id: i64,
    concepts: &[FullCsConcept],
    parent_code: Option<&str>,
    stmt: &mut rusqlite::Statement<'_>,
    inserted: &mut usize,
) -> Result<(), String> {
    for c in concepts {
        let code_lc = c.code.to_lowercase();
        let active = !is_concept_inactive(c.property.as_deref());
        let desig_json = match &c.designation {
            Some(d) if !d.is_empty() => {
                Some(serde_json::to_string(d).map_err(|e| format!("serialize designation: {e}"))?)
            }
            _ => None,
        };
        let prop_json = match &c.property {
            Some(p) if !p.is_empty() => {
                Some(serde_json::to_string(p).map_err(|e| format!("serialize property: {e}"))?)
            }
            _ => None,
        };
        let rows = stmt
            .execute(params![
                cs_id,
                c.code,
                code_lc,
                c.display,
                i64::from(active),
                parent_code,
                desig_json,
                prop_json,
            ])
            .map_err(|e| format!("insert tx_cs_concept {}: {e}", c.code))?;
        *inserted += rows;

        if let Some(children) = &c.concept {
            insert_cs_concepts_recursive(cs_id, children, Some(&c.code), stmt, inserted)?;
        }
    }
    Ok(())
}

fn insert_vs_contains_recursive(
    vs_id: i64,
    contains: &[FullVsContains],
    interner: &mut SystemInterner,
    stmt_sys: &mut rusqlite::Statement<'_>,
    stmt_member: &mut rusqlite::Statement<'_>,
) -> Result<(), String> {
    let mut stack: Vec<&FullVsContains> = contains.iter().rev().collect();
    while let Some(c) = stack.pop() {
        if let (Some(sys), Some(code)) = (c.system.as_deref(), c.code.as_deref()) {
            let sys_id = interner.intern(stmt_sys, sys)?;
            let inactive = i64::from(c.inactive.unwrap_or(false));
            stmt_member
                .execute(params![
                    vs_id,
                    sys_id,
                    code,
                    c.version,
                    c.display,
                    inactive,
                    1i64,
                ])
                .map_err(|e| format!("insert tx_vs_member expansion {code}: {e}"))?;
        }
        if let Some(children) = &c.contains {
            for child in children.iter().rev() {
                stack.push(child);
            }
        }
    }
    Ok(())
}
