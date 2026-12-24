//! Exact multi-IG composition engine (`fhir-composite/1`, ABI 2).
//!
//! Strictly implements `COMPOSABLE-PACK-SPEC.md` §3 & §4:
//! - Exact `(id, version, sourceSha)` dependency resolution — NO `visited_ids` collapse!
//! - Both `hl7.fhir.us.core#8.0.1` and `hl7.fhir.us.core#6.1.0` coexist in `US Core 8.0.1 + mCODE 4.0.0`.
//! - Warm composition reads ONLY `manifest`, `entry` (metadata), `route`, and `edge` from leaves (zero JSON parsing!).
//! - Scoped worklist traversal preserves `|version`, `#fragment`, supplements, includes AND excludes, and records gaps.
//! - Emits compact signed `pack.lock` + `pack.lock.sig` (role=2).

use crate::metrics;
use pack_compose::{
    decode_compose_graph_parts, is_core_pkg, resolve_core, CoreEditionSlotInput, CoreLeafInput,
    CoreResolveInput, GraphEdgeRow, GraphEntryRow, LeafGraphInput,
};
use pack_trust::{
    hex_encode, parse_sig_key_id, parse_strict_descriptor, sha256_hex,
    HybridSigningKey, LeafDescriptor,
    FORMAT_PKG_LEAF, FORMAT_TX_EDITION, ROLE_LOCK,
};
use rusqlite::{Connection, OpenFlags};
use serde::Serialize;
use serde_json::Value;
use std::collections::{BTreeMap, HashMap, VecDeque};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Instant;

#[derive(Debug, Clone)]
pub struct LoadedDescriptor {
    pub descriptor_sha: String,
    pub signer_key_id: String,
    pub desc: LeafDescriptor,
    pub cas_path: PathBuf,
}

#[allow(dead_code)]
struct LoadedPkgLeaf {
    slot: u32,
    desc: LoadedDescriptor,
    is_core: bool,
}

#[derive(Debug, Clone)]
pub struct ComposeConfig {
    pub roots: Vec<String>,
    pub cas_dir: PathBuf,
    pub descriptors_dir: Option<PathBuf>,
    pub out_dir: PathBuf,
    pub edition_descriptors: Vec<String>,
    /// Explicit per-package override `(pkg_id, pkg_ver) -> descriptorSha`.
    pub leaf_overrides: HashMap<(String, String), String>,
    pub composer_key: HybridSigningKey,
    pub engine_sha: String,
    pub release: String,
    pub channel: String,
    pub sequence: u64,
    pub issued_at: u64,
    pub expires_at: u64,
    pub registry_epoch: String,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ComposeReport {
    pub roots: Vec<String>,
    pub out_dir: String,
    pub lock_path: String,
    pub lock_sha: String,
    pub lock_bytes: usize,
    pub composer_key_id: String,
    pub package_slots: usize,
    pub edition_slots: usize,
    pub routes_count: usize,
    pub scoped_override_routes: usize,
    pub supplements_count: usize,
    pub gaps_count: usize,
    pub leaf_union_bytes: u64,
    pub slots_summary: Vec<SlotComposeSummary>,
    pub resources: metrics::ResourceUsage,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SlotComposeSummary {
    pub slot: u32,
    pub format: String,
    pub identity: [String; 2],
    pub descriptor_sha: String,
    pub file_sha: String,
    pub bytes: u64,
    pub required: bool,
    pub master: bool,
}

/// Scan `descriptors_dir` (defaulting to `<cas>/descriptors`) and index all signed descriptors.
pub fn load_cas_descriptors_from(
    cas_dir: &Path,
    descriptors_dir: &Path,
) -> Result<
    (
        HashMap<String, LoadedDescriptor>,
        HashMap<(String, String, String), LoadedDescriptor>,
    ),
    String,
> {
    let mut by_sha = HashMap::new();
    let mut by_coord = HashMap::new();
    if !descriptors_dir.is_dir() {
        return Err(format!(
            "CAS descriptors directory not found: {}",
            descriptors_dir.display()
        ));
    }
    let mut paths: Vec<PathBuf> = fs::read_dir(descriptors_dir)
        .map_err(|e| format!("read_dir {}: {e}", descriptors_dir.display()))?
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().and_then(|s| s.to_str()) == Some("json"))
        .collect();
    paths.sort();

    for p in paths {
        let bytes = fs::read(&p).map_err(|e| format!("read {}: {e}", p.display()))?;
        let dsha = sha256_hex(&bytes);
        let sig_path = PathBuf::from(format!("{}.sig", p.display()));
        let sig_bytes = fs::read(&sig_path)
            .map_err(|e| format!("read {}: {e}", sig_path.display()))?;
        let key_id_bytes = parse_sig_key_id(&sig_bytes)
            .map_err(|e| format!("invalid sig at {}: {e}", sig_path.display()))?;
        let signer_key_id = hex_encode(&key_id_bytes);
        let desc = parse_strict_descriptor(&bytes)
            .map_err(|e| format!("parse {}: {e}", p.display()))?;
        let cas_path = cas_dir
            .join("sha256")
            .join(&desc.file_sha[..2])
            .join(&desc.file_sha);
        let loaded = LoadedDescriptor {
            descriptor_sha: dsha.clone(),
            signer_key_id,
            desc: desc.clone(),
            cas_path,
        };
        let coord = (
            desc.format.clone(),
            desc.identity[0].clone(),
            desc.identity[1].clone(),
        );
        by_sha.insert(dsha, loaded.clone());
            by_coord.insert(coord, loaded);
    }
    Ok((by_sha, by_coord))
}

/// Reusable in-memory cache of leaf metadata/graphs for fast batch composition.
pub struct LeafGraphCache {
    pub by_sha: HashMap<String, LoadedDescriptor>,
    pub by_coord: HashMap<(String, String, String), LoadedDescriptor>,
    manifest_deps: HashMap<String, (String, Vec<(String, String)>, bool)>,
    graphs: HashMap<String, LeafGraphInput>,
}

impl LeafGraphCache {
    pub fn open(cas_dir: &Path, descriptors_dir: &Path) -> Result<Self, String> {
        let (by_sha, by_coord) = load_cas_descriptors_from(cas_dir, descriptors_dir)?;
        Ok(Self {
            by_sha,
            by_coord,
            manifest_deps: HashMap::new(),
            graphs: HashMap::new(),
        })
    }

    fn get_manifest_deps(
        &mut self,
        file_sha: &str,
        db_path: &Path,
    ) -> Result<(String, Vec<(String, String)>, bool), String> {
        if let Some(cached) = self.manifest_deps.get(file_sha) {
            return Ok(cached.clone());
        }
        let res = read_leaf_manifest_deps(db_path)?;
        self.manifest_deps.insert(file_sha.to_string(), res.clone());
        Ok(res)
    }

    fn get_graph(&mut self, desc: &LoadedDescriptor) -> Result<LeafGraphInput, String> {
        if let Some(cached) = self.graphs.get(&desc.desc.file_sha) {
            return Ok(cached.clone());
        }
        let g = load_leaf_graph_from_sqlite(&desc.cas_path, true)?;
        self.graphs.insert(desc.desc.file_sha.clone(), g.clone());
        Ok(g)
    }
}

/// Load a leaf's `LeafGraphInput` from SQLite:
/// - When `prefer_compose_graph` is true and the `compose_graph` table exists, reads ONLY `compose_graph`
///   and decodes via `pack_compose::decode_compose_graph_parts` (zero `entry`/`edge` scan!).
/// - Otherwise falls back to scanning `entry` and `edge` in primary-key order (oracle / old leaves).
pub fn load_leaf_graph_from_sqlite(
    db_path: &Path,
    prefer_compose_graph: bool,
) -> Result<LeafGraphInput, String> {
    let db = Connection::open_with_flags(
        db_path,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
    .map_err(|e| format!("open leaf {}: {e}", db_path.display()))?;

    if prefer_compose_graph {
        let has_cg: bool = db
            .query_row(
                "SELECT count(*) > 0 FROM sqlite_master WHERE type='table' AND name='compose_graph'",
                [],
                |r| r.get(0),
            )
            .unwrap_or(false);
        if has_cg {
            let mut parts: Vec<(u32, Vec<u8>)> = Vec::new();
            {
                let mut stmt = db
                    .prepare("SELECT part, raw_deflate FROM compose_graph ORDER BY part")
                    .map_err(|e| format!("prepare compose_graph scan: {e}"))?;
                let mut rows = stmt
                    .query([])
                    .map_err(|e| format!("query compose_graph scan: {e}"))?;
                while let Some(r) = rows.next().map_err(|e| format!("next compose_graph: {e}"))? {
                    let p = r.get::<_, i64>(0).map_err(|e| format!("part: {e}"))? as u32;
                    let blob: Vec<u8> = r.get(1).map_err(|e| format!("raw_deflate: {e}"))?;
                    parts.push((p, blob));
                }
            }
            if !parts.is_empty() {
                let slices: Vec<(u32, &[u8])> = parts
                    .iter()
                    .map(|(p, b)| (*p, b.as_slice()))
                    .collect();
                return decode_compose_graph_parts(&slices)
                    .map_err(|e| format!("decode compose_graph in {}: {e}", db_path.display()));
            }
        }
    }

    let (_, raw_deps, is_examples) = read_leaf_manifest_deps(db_path)?;
    let deps: Vec<[String; 2]> = raw_deps.into_iter().map(|(a, b)| [a, b]).collect();

    let mut entries = Vec::new();
    {
        let mut stmt = db
            .prepare("SELECT rid, kind, url, version, supplements, content FROM entry ORDER BY rid")
            .map_err(|e| format!("prepare entry scan: {e}"))?;
        let mut rows = stmt
            .query([])
            .map_err(|e| format!("query entry scan: {e}"))?;
        while let Some(r) = rows.next().map_err(|e| format!("next entry: {e}"))? {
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

    let mut edges = Vec::new();
    {
        let mut stmt = db
            .prepare("SELECT rid, seq, kind, target, path, flags FROM edge ORDER BY rid, seq")
            .map_err(|e| format!("prepare edge scan: {e}"))?;
        let mut rows = stmt
            .query([])
            .map_err(|e| format!("query edge scan: {e}"))?;
        while let Some(r) = rows.next().map_err(|e| format!("next edge: {e}"))? {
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

    Ok(LeafGraphInput {
        entries,
        edges,
        deps: Some(deps),
        is_examples,
    })
}

/// Resolve an exact package version or a pinned `.x` patch wildcard (e.g. `3.3.x` -> highest `3.3.*` in CAS).
fn resolve_dep_version(
    by_coord: &HashMap<(String, String, String), LoadedDescriptor>,
    dep_id: &str,
    dep_ver: &str,
) -> Option<String> {
    if by_coord.contains_key(&(
        FORMAT_PKG_LEAF.to_string(),
        dep_id.to_string(),
        dep_ver.to_string(),
    )) {
        return Some(dep_ver.to_string());
    }
    if let Some(prefix) = dep_ver.strip_suffix(".x") {
        let dot_prefix = format!("{prefix}.");
        let mut matches: Vec<String> = by_coord
            .keys()
            .filter(|(fmt, id, ver)| {
                fmt == FORMAT_PKG_LEAF
                    && id == dep_id
                    && ver.starts_with(&dot_prefix)
                    && !ver.contains('-')
            })
            .map(|(_, _, ver)| ver.clone())
            .collect();
        matches.sort();
        return matches.pop();
    }
    None
}

pub fn read_leaf_manifest_deps(db_path: &Path) -> Result<(String, Vec<(String, String)>, bool), String> {
    let db = Connection::open_with_flags(
        db_path,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
    .map_err(|e| format!("open leaf {}: {e}", db_path.display()))?;
    let pkg_json_str: String = db
        .query_row("SELECT package_json FROM manifest WHERE singleton=1", [], |r| {
            r.get(0)
        })
        .map_err(|e| format!("read manifest.package_json in {}: {e}", db_path.display()))?;
    let val: Value = serde_json::from_str(&pkg_json_str)
        .map_err(|e| format!("parse package_json: {e}"))?;
    let is_examples = val.get("type").and_then(Value::as_str) == Some("fhir.examples");
    let mut deps = Vec::new();
    if let Some(obj) = val.get("dependencies").and_then(Value::as_object) {
        for (k, v) in obj {
            let ver = match v {
                Value::String(s) => s.clone(),
                other => other.to_string(),
            };
            deps.push((k.clone(), ver));
        }
    }
    deps.sort();
    Ok((pkg_json_str, deps, is_examples))
}

pub fn compose_pack(cfg: &ComposeConfig) -> Result<ComposeReport, String> {
    let ddir = cfg
        .descriptors_dir
        .clone()
        .unwrap_or_else(|| cfg.cas_dir.join("descriptors"));
    let mut cache = LeafGraphCache::open(&cfg.cas_dir, &ddir)?;
    compose_pack_cached(cfg, &mut cache)
}

pub fn compose_pack_cached(
    cfg: &ComposeConfig,
    cache: &mut LeafGraphCache,
) -> Result<ComposeReport, String> {
    let t_start = Instant::now();
    let cpu_start = metrics::cpu_snapshot();

    if cfg.roots.is_empty() {
        return Err("compose requires at least one --root <id#version>".into());
    }

    // 1. Resolve exact dependency graph WITHOUT collapsing by package ID!
    // Keyed by exact (id, version).
    let mut visited: BTreeMap<(String, String), (LoadedDescriptor, bool, usize, Vec<(String, String)>)> =
        BTreeMap::new();
    let mut ordered_root_coords: Vec<(String, String)> = Vec::new();
    let mut queue: VecDeque<(String, String, bool, usize)> = VecDeque::new();

    for root_spec in &cfg.roots {
        let (id, ver) = root_spec
            .split_once('#')
            .ok_or_else(|| format!("Root must be id#version, got '{root_spec}'"))?;
        let coord = (id.to_string(), ver.to_string());
        ordered_root_coords.push(coord.clone());
        queue.push_back((coord.0, coord.1, true, 0));
    }

    let mut raw_dep_edges: Vec<((String, String), String, (String, String))> = Vec::new();

    while let Some((id, ver, is_root, depth)) = queue.pop_front() {
        let key = (id.clone(), ver.clone());
        if let Some(existing) = visited.get_mut(&key) {
            if is_root {
                existing.1 = true;
            }
            if depth < existing.2 {
                existing.2 = depth;
            }
            continue;
        }
        let desc = if let Some(override_sha) = cfg.leaf_overrides.get(&key) {
            cache
                .by_sha
                .get(override_sha)
                .cloned()
                .ok_or_else(|| format!("Override descriptor SHA '{override_sha}' not found in CAS"))?
        } else {
            let lookup_key = (FORMAT_PKG_LEAF.to_string(), id.clone(), ver.clone());
            cache.by_coord.get(&lookup_key).cloned().ok_or_else(|| {
                format!(
                    "Missing exact leaf in CAS for {id}#{ver} (build it first with `pack-builder leaf`)"
                )
            })?
        };
        if desc.desc.release != cfg.release {
            return Err(format!(
                "Incompatible FHIR release for {id}#{ver}: leaf release '{}' != lock release '{}'",
                desc.desc.release, cfg.release
            ));
        }
        if !desc.cas_path.is_file() {
            return Err(format!(
                "Leaf CAS object missing for {id}#{ver}: {}",
                desc.cas_path.display()
            ));
        }
        let (_, deps, is_examples) = cache.get_manifest_deps(&desc.desc.file_sha, &desc.cas_path)?;
        if is_examples && !is_root {
            continue;
        }
        let mut kept_deps = Vec::new();
        for (raw_dep_id, raw_dep_ver) in deps {
            // Skip known example packages (fhir.examples)
            if raw_dep_id.ends_with(".examples") {
                continue;
            }
            // Official HL7 release-specific package mapping (same exact version, never arbitrary fallback)
            let dep_id = if cfg.release == "R4"
                && matches!(
                    raw_dep_id.as_str(),
                    "hl7.fhir.uv.extensions" | "hl7.terminology"
                ) {
                let r4_id = format!("{raw_dep_id}.r4");
                if resolve_dep_version(&cache.by_coord, &r4_id, &raw_dep_ver).is_some() {
                    r4_id
                } else {
                    raw_dep_id.clone()
                }
            } else {
                raw_dep_id.clone()
            };
            let Some(dep_ver) = resolve_dep_version(&cache.by_coord, &dep_id, &raw_dep_ver) else {
                return Err(format!(
                    "Package {id}#{ver} requires exact dependency {dep_id}#{raw_dep_ver}, which is missing from CAS"
                ));
            };
            raw_dep_edges.push((
                key.clone(),
                format!("{raw_dep_id}#{raw_dep_ver}"),
                (dep_id.clone(), dep_ver.clone()),
            ));
            kept_deps.push((dep_id.clone(), dep_ver.clone()));
            if !visited.contains_key(&(dep_id.clone(), dep_ver.clone())) {
                queue.push_back((dep_id, dep_ver, false, depth + 1));
            }
        }
        visited.insert(key, (desc, is_root, depth, kept_deps));
    }

    // 2. Build pure `pack_compose::CoreResolveInput` and run shared Resolution Algorithm rev 1!
    let mut core_leaves: Vec<CoreLeafInput> = Vec::with_capacity(visited.len());
    let mut loaded_by_coord: HashMap<(String, String), LoadedDescriptor> = HashMap::new();
    for (coord, (desc, is_root, depth, _deps)) in visited {
        let graph = cache.get_graph(&desc)?;
        loaded_by_coord.insert(coord.clone(), desc.clone());
        core_leaves.push(CoreLeafInput {
            coord,
            descriptor_sha: desc.descriptor_sha,
            signer_key_id: desc.signer_key_id,
            desc: desc.desc,
            is_root,
            depth,
            graph,
        });
    }

    let mut core_editions: Vec<CoreEditionSlotInput> = Vec::new();
    let mut loaded_editions: Vec<LoadedDescriptor> = Vec::new();
    for ed_ref in &cfg.edition_descriptors {
        let loaded = cache
            .by_sha
            .get(ed_ref)
            .cloned()
            .or_else(|| {
                let p = Path::new(ed_ref);
                if p.is_file() {
                    let bytes = fs::read(p).ok()?;
                    let sha = sha256_hex(&bytes);
                    cache.by_sha.get(&sha).cloned()
                } else {
                    None
                }
            })
            .ok_or_else(|| format!("Edition descriptor not found in CAS: '{ed_ref}'"))?;
        if loaded.desc.format != FORMAT_TX_EDITION {
            return Err(format!(
                "Descriptor {} has format '{}', expected '{FORMAT_TX_EDITION}'",
                loaded.descriptor_sha, loaded.desc.format
            ));
        }
        core_editions.push(CoreEditionSlotInput {
            descriptor_sha: loaded.descriptor_sha.clone(),
            signer_key_id: loaded.signer_key_id.clone(),
            desc: loaded.desc.clone(),
        });
        loaded_editions.push(loaded);
    }

    let core_in = CoreResolveInput {
        ordered_root_coords,
        leaves: core_leaves,
        raw_dep_edges,
        editions: core_editions,
        engine_sha: cfg.engine_sha.clone(),
        release: cfg.release.clone(),
        channel: cfg.channel.clone(),
        sequence: cfg.sequence,
        issued_at: cfg.issued_at,
        expires_at: cfg.expires_at,
        registry_epoch: cfg.registry_epoch.clone(),
        language: "en".to_string(),
    };
    let resolved = resolve_core(&core_in).map_err(|e| format!("pack-compose: {e}"))?;
    let lock = resolved.lock;
    let scoped_override_count = resolved.scoped_override_routes;

    // Build slot summary
    let mut packages: BTreeMap<u32, LoadedPkgLeaf> = BTreeMap::new();
    for (coord, &slot) in &resolved.coord_to_slot {
        let desc = loaded_by_coord[coord].clone();
        let is_core = is_core_pkg(&coord.0);
        packages.insert(slot, LoadedPkgLeaf { slot, desc, is_core });
    }

    let mut slots_summary: Vec<SlotComposeSummary> = Vec::with_capacity(lock.slots.len());
    let mut leaf_union_bytes = 0u64;
    let pkg_slot_count = packages.len();
    let ed_slot_count = loaded_editions.len();

    for s in &lock.slots {
        if let Some(leaf) = packages.get(&s.slot) {
            leaf_union_bytes += leaf.desc.desc.bytes;
            slots_summary.push(SlotComposeSummary {
                slot: s.slot,
                format: leaf.desc.desc.format.clone(),
                identity: leaf.desc.desc.identity.clone(),
                descriptor_sha: s.descriptor_sha.clone(),
                file_sha: leaf.desc.desc.file_sha.clone(),
                bytes: leaf.desc.desc.bytes,
                required: s.required,
                master: s.master,
            });
        } else if let Some(ed) = loaded_editions
            .iter()
            .find(|e| e.descriptor_sha == s.descriptor_sha)
        {
            slots_summary.push(SlotComposeSummary {
                slot: s.slot,
                format: ed.desc.format.clone(),
                identity: ed.desc.identity.clone(),
                descriptor_sha: s.descriptor_sha.clone(),
                file_sha: ed.desc.file_sha.clone(),
                bytes: ed.desc.bytes,
                required: s.required,
                master: s.master,
            });
        }
    }

    // 6. Write compact signed `pack.lock` + `pack.lock.sig`
    fs::create_dir_all(&cfg.out_dir)
        .map_err(|e| format!("mkdir {}: {e}", cfg.out_dir.display()))?;
    let lock_bytes =
        serde_json::to_vec(&lock).map_err(|e| format!("serialize pack.lock: {e}"))?;
    let lock_sha = sha256_hex(&lock_bytes);
    let lock_sig = cfg
        .composer_key
        .sign_detached(ROLE_LOCK, &lock_bytes)
        .map_err(|e| format!("sign pack.lock: {e}"))?;
    let composer_key_id = cfg.composer_key.key_id_hex();

    let lock_path = cfg.out_dir.join("pack.lock");
    let sig_path = cfg.out_dir.join("pack.lock.sig");
    fs::write(&lock_path, &lock_bytes)
        .map_err(|e| format!("write {}: {e}", lock_path.display()))?;
    fs::write(&sig_path, lock_sig)
        .map_err(|e| format!("write {}: {e}", sig_path.display()))?;

    let usage = metrics::summarize_usage(t_start.elapsed().as_secs_f64() * 1000.0, cpu_start);

    Ok(ComposeReport {
        roots: cfg.roots.clone(),
        out_dir: cfg.out_dir.display().to_string(),
        lock_path: lock_path.display().to_string(),
        lock_sha,
        lock_bytes: lock_bytes.len(),
        composer_key_id,
        package_slots: pkg_slot_count,
        edition_slots: ed_slot_count,
        routes_count: lock.routes.len(),
        scoped_override_routes: scoped_override_count,
        supplements_count: lock.supplements.len(),
        gaps_count: lock.gaps.len(),
        leaf_union_bytes,
        slots_summary,
        resources: usage,
    })
}