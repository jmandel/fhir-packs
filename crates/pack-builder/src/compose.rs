//! Exact multi-IG composition engine (`fhir-composite/1`, ABI 2) and matched merged control DB builder.
//!
//! Strictly implements `COMPOSABLE-PACK-SPEC.md` §3 & §4:
//! - Exact `(id, version, sourceSha)` dependency resolution — NO `visited_ids` collapse!
//! - Both `hl7.fhir.us.core#8.0.1` and `hl7.fhir.us.core#6.1.0` coexist in `US Core 8.0.1 + mCODE 4.0.0`.
//! - Warm composition reads ONLY `manifest`, `entry` (metadata), `route`, and `edge` from leaves (zero JSON parsing!).
//! - Scoped worklist traversal preserves `|version`, `#fragment`, supplements, includes AND excludes, and records gaps.
//! - Emits compact signed `pack.lock` + `pack.lock.sig` (role=2) and optional matched merged SQLite DB.

use crate::leaf::{
    builder_sha_hex, hash_file_streaming, publish_cas_file, write_signed_descriptor,
    CS_IMPORTER_REV, LEAF_COLD_INDEXES, LEAF_HOT_COLD_SCHEMA, LEAF_PAGE_SIZE, VS_IMPORTER_REV,
};
use crate::metrics;
use pack_compose::{
    decode_compose_graph_parts, is_core_pkg, resolve_core, CoreEditionSlotInput, CoreLeafInput,
    CoreResolveInput, GraphEdgeRow, GraphEntryRow, LeafGraphInput,
};
use pack_trust::{
    hex_encode, parse_sig_key_id, parse_strict_descriptor, sha256_bytes, sha256_hex,
    HybridSigningKey, LeafDescriptor, LockPolicy, PackLock, RouteRow, SlotEntry, SupplementEdge,
    FORMAT_PKG_LEAF, FORMAT_TX_EDITION, ROLE_LOCK, SCHEMA_DESCRIPTOR, SCHEMA_LOCK,
};
use rusqlite::{params, Connection, OpenFlags};
use serde::Serialize;
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet, HashMap, VecDeque};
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
    /// Explicit per-package override `(pkg_id, pkg_ver) -> descriptorSha` (e.g. compact derivative leaves).
    pub leaf_overrides: HashMap<(String, String), String>,
    pub composer_key: HybridSigningKey,
    pub leaf_signer_key_for_merged: Option<HybridSigningKey>,
    pub engine_sha: String,
    pub release: String,
    pub channel: String,
    pub sequence: u64,
    pub issued_at: u64,
    pub expires_at: u64,
    pub registry_epoch: String,
    pub emit_merged: Option<PathBuf>,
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
    pub total_selected_rids: usize,
    pub routes_count: usize,
    pub scoped_override_routes: usize,
    pub supplements_count: usize,
    pub gaps_count: usize,
    pub leaf_union_bytes: u64,
    pub merged_path: Option<String>,
    pub merged_bytes: Option<u64>,
    pub merged_sha256: Option<String>,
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
    pub selected_rids: usize,
}

/// Scan `descriptors_dir` (defaulting to `<cas>/descriptors`) and index all signed descriptors.
/// `by_coord` indexes ONLY full leaves (`source_kind != "compact-subset-v1"`); compact derivatives
/// are still present in `by_sha` and activated explicitly via `leaf_overrides`.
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
        let is_compact = desc.source_kind == "compact-subset-v1";
        let coord = (
            desc.format.clone(),
            desc.identity[0].clone(),
            desc.identity[1].clone(),
        );
        by_sha.insert(dsha, loaded.clone());
        if !is_compact {
            by_coord.insert(coord, loaded);
        }
    }
    Ok((by_sha, by_coord))
}

pub fn load_cas_descriptors(
    cas_dir: &Path,
) -> Result<
    (
        HashMap<String, LoadedDescriptor>,
        HashMap<(String, String, String), LoadedDescriptor>,
    ),
    String,
> {
    load_cas_descriptors_from(cas_dir, &cas_dir.join("descriptors"))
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

    pub fn reload_descriptors(&mut self, cas_dir: &Path, descriptors_dir: &Path) -> Result<(), String> {
        let (by_sha, by_coord) = load_cas_descriptors_from(cas_dir, descriptors_dir)?;
        self.by_sha = by_sha;
        self.by_coord = by_coord;
        Ok(())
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

    // Build slot summary & leaves map for optional merged DB emission
    let mut leaves_for_merged: BTreeMap<u32, LoadedPkgLeaf> = BTreeMap::new();
    for (coord, &slot) in &resolved.coord_to_slot {
        let desc = loaded_by_coord[coord].clone();
        let is_core = is_core_pkg(&coord.0);
        leaves_for_merged.insert(slot, LoadedPkgLeaf { slot, desc, is_core });
    }

    let mut slots_summary: Vec<SlotComposeSummary> = Vec::with_capacity(lock.slots.len());
    let mut total_selected_rids = 0usize;
    let mut leaf_union_bytes = 0u64;
    let pkg_slot_count = leaves_for_merged.len();
    let ed_slot_count = loaded_editions.len();

    for s in &lock.slots {
        if let Some(leaf) = leaves_for_merged.get(&s.slot) {
            total_selected_rids += s.selected_rids.len();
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
                selected_rids: s.selected_rids.len(),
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
                selected_rids: 0,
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

    // 7. Optionally emit matched merged control DB from the EXACT same selected rows!
    let (merged_path_str, merged_bytes, merged_sha) = if let Some(ref mpath) = cfg.emit_merged {
        let (mbytes, msha) = emit_matched_merged_db(
            mpath,
            &leaves_for_merged,
            &resolved.selected,
            &lock,
            &cfg.roots,
            &cfg.composer_key,
            cfg.leaf_signer_key_for_merged
                .as_ref()
                .unwrap_or(&cfg.composer_key),
        )?;
        (Some(mpath.display().to_string()), Some(mbytes), Some(msha))
    } else {
        (None, None, None)
    };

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
        total_selected_rids,
        routes_count: lock.routes.len(),
        scoped_override_routes: scoped_override_count,
        supplements_count: lock.supplements.len(),
        gaps_count: lock.gaps.len(),
        leaf_union_bytes,
        merged_path: merged_path_str,
        merged_bytes,
        merged_sha256: merged_sha,
        slots_summary,
        resources: usage,
    })
}

/// Emit a matched merged benchmark DB (`fhir-pkg-leaf/v1` schema) containing the EXACT selected
/// rows from all package slots with globally remapped `rid`, `cs_idx`, and `vs_row` IDs, plus
/// a sibling single-slot signed `merged-pack/` lock + descriptor so Track 3 can benchmark
/// equal-content merged vs multi-leaf on the exact same ABI-2 engine!
fn emit_matched_merged_db(
    out_path: &Path,
    leaves: &BTreeMap<u32, LoadedPkgLeaf>,
    selected: &BTreeMap<u32, BTreeSet<u32>>,
    orig_lock: &PackLock,
    roots: &[String],
    composer_key: &HybridSigningKey,
    leaf_signer_key: &HybridSigningKey,
) -> Result<(u64, String), String> {
    if let Some(parent) = out_path.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent)
                .map_err(|e| format!("mkdir {}: {e}", parent.display()))?;
        }
    }
    let tmp_path = out_path.with_extension("sqlite.tmp");
    if tmp_path.exists() {
        let _ = fs::remove_file(&tmp_path);
    }

    let merged_vid = format!("merged.{}#1.0.0", roots.join("+").replace('#', "_"));
    let mut global_rid = 0i64;
    let mut global_cs_idx = 0i64;
    let mut global_vs_row = 0i64;
    let mut rid_remap: HashMap<(u32, u32), u32> = HashMap::new();

    {
        let mut dst = Connection::open(&tmp_path)
            .map_err(|e| format!("open merged tmp {}: {e}", tmp_path.display()))?;
        dst.execute_batch(&format!(
            "PRAGMA page_size = {LEAF_PAGE_SIZE};
             PRAGMA encoding = 'UTF-8';
             PRAGMA journal_mode = OFF;
             PRAGMA synchronous = OFF;
             PRAGMA temp_store = MEMORY;
             PRAGMA cache_size = -16384;"
        ))
        .map_err(|e| format!("merged pragmas: {e}"))?;
        dst.execute_batch(LEAF_HOT_COLD_SCHEMA)
            .map_err(|e| format!("merged LEAF_HOT_COLD_SCHEMA: {e}"))?;

        let tx = dst
            .transaction()
            .map_err(|e| format!("merged begin tx: {e}"))?;
        tx.execute(
            "INSERT INTO meta(key,value) VALUES('importer',?1),('vs_importer',?2)",
            params![CS_IMPORTER_REV.to_string(), VS_IMPORTER_REV.to_string()],
        )
        .map_err(|e| format!("merged meta: {e}"))?;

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

            for (&slot, leaf) in leaves {
                let sel_rids = &selected[&slot];
                if sel_rids.is_empty() {
                    continue;
                }
                let src = Connection::open_with_flags(
                    &leaf.desc.cas_path,
                    OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
                )?;

                let mut q_entry = src.prepare(
                    "SELECT file,kind,id,url,version,supplements,content,derivation,identifiers,other,plain_len,source_sha,cs_idx,vs_row FROM entry WHERE rid=?1",
                )?;
                let mut q_body = src.prepare("SELECT raw_deflate FROM body WHERE rid=?1")?;
                let mut q_edges = src
                    .prepare("SELECT seq,kind,target,path,flags FROM edge WHERE rid=?1 ORDER BY seq")?;
                let mut q_listed = src.prepare(
                    "SELECT origin,clause,system,version,code,ordinal,display,flags,detail FROM listed WHERE vs_row=?1 ORDER BY origin,clause,ordinal",
                )?;

                for &old_rid in sel_rids {
                    global_rid += 1;
                    let new_rid = global_rid;
                    rid_remap.insert((slot, old_rid), new_rid as u32);

                    let (
                        orig_file,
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
                        source_sha,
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

                    let unique_file = format!("s{slot}/{orig_file}");

                    let new_cs_idx = if let Some(oci) = old_cs_idx {
                        global_cs_idx += 1;
                        let nci = global_cs_idx;
                        src.query_row(
                            "SELECT slot,count,resource,languages,declared,word_languages,dynamic_known FROM p_header WHERE cs_idx=?1",
                            [oci],
                            |r| {
                                ins_p_header.execute(params![
                                    nci,
                                    &unique_file,
                                    r.get::<_, i64>(0)?,
                                    r.get::<_, i64>(1)?,
                                    r.get::<_, String>(2)?,
                                    r.get::<_, String>(3)?,
                                    r.get::<_, String>(4)?,
                                    r.get::<_, String>(5)?,
                                    r.get::<_, i64>(6)?,
                                ])?;
                                Ok(())
                            },
                        )?;
                        ins_p_complete.execute(params![&unique_file])?;
                        let src_json: rusqlite::types::Value = src
                            .query_row("SELECT json FROM p_source WHERE cs_idx=?1", [oci], |r| {
                                r.get(0)
                            })?;
                        ins_p_source.execute(params![nci, src_json])?;
                        {
                            let mut s = src.prepare_cached(
                                "SELECT ord,nest,code,active FROM p_concept WHERE cs_idx=?1 ORDER BY ord",
                            )?;
                            let mut rows = s.query([oci])?;
                            while let Some(r) = rows.next()? {
                                ins_p_concept.execute(params![
                                    nci,
                                    r.get::<_, i64>(0)?,
                                    r.get::<_, Option<i64>>(1)?,
                                    r.get::<_, String>(2)?,
                                    r.get::<_, i64>(3)?,
                                ])?;
                            }
                        }
                        {
                            let mut s = src.prepare_cached(
                                "SELECT ord,json FROM p_node WHERE cs_idx=?1 ORDER BY ord",
                            )?;
                            let mut rows = s.query([oci])?;
                            while let Some(r) = rows.next()? {
                                ins_p_node.execute(params![
                                    nci,
                                    r.get::<_, i64>(0)?,
                                    r.get::<_, String>(1)?
                                ])?;
                            }
                        }
                        {
                            let mut s = src.prepare_cached(
                                "SELECT ord,seq,code FROM p_parent WHERE cs_idx=?1 ORDER BY ord,seq",
                            )?;
                            let mut rows = s.query([oci])?;
                            while let Some(r) = rows.next()? {
                                ins_p_parent.execute(params![
                                    nci,
                                    r.get::<_, i64>(0)?,
                                    r.get::<_, i64>(1)?,
                                    r.get::<_, String>(2)?
                                ])?;
                            }
                        }
                        {
                            let mut s = src.prepare_cached(
                                "SELECT ord,seq,code FROM p_child WHERE cs_idx=?1 ORDER BY ord,seq",
                            )?;
                            let mut rows = s.query([oci])?;
                            while let Some(r) = rows.next()? {
                                ins_p_child.execute(params![
                                    nci,
                                    r.get::<_, i64>(0)?,
                                    r.get::<_, i64>(1)?,
                                    r.get::<_, String>(2)?
                                ])?;
                            }
                        }
                        {
                            let mut s = src.prepare_cached(
                                "SELECT name,value,ord,derived FROM p_value WHERE cs_idx=?1",
                            )?;
                            let mut rows = s.query([oci])?;
                            while let Some(r) = rows.next()? {
                                ins_p_value.execute(params![
                                    nci,
                                    r.get::<_, String>(0)?,
                                    r.get::<_, String>(1)?,
                                    r.get::<_, i64>(2)?,
                                    r.get::<_, i64>(3)?
                                ])?;
                            }
                        }
                        {
                            let mut s = src.prepare_cached(
                                "SELECT lang,word,stem,ids FROM p_word WHERE cs_idx=?1 ORDER BY lang,word",
                            )?;
                            let mut rows = s.query([oci])?;
                            while let Some(r) = rows.next()? {
                                ins_p_word.execute(params![
                                    nci,
                                    r.get::<_, String>(0)?,
                                    r.get::<_, String>(1)?,
                                    r.get::<_, String>(2)?,
                                    r.get::<_, Vec<u8>>(3)?
                                ])?;
                            }
                        }
                        {
                            let mut s = src.prepare_cached(
                                "SELECT lc,ord FROM p_code WHERE cs_idx=?1 ORDER BY lc,ord",
                            )?;
                            let mut rows = s.query([oci])?;
                            while let Some(r) = rows.next()? {
                                ins_p_code.execute(params![
                                    nci,
                                    r.get::<_, String>(0)?,
                                    r.get::<_, i64>(1)?
                                ])?;
                            }
                        }
                        {
                            let mut s = src.prepare_cached(
                                "SELECT ord,not_selectable,status,inactive,deprecated FROM p_known WHERE cs_idx=?1 ORDER BY ord",
                            )?;
                            let mut rows = s.query([oci])?;
                            while let Some(r) = rows.next()? {
                                ins_p_known.execute(params![
                                    nci,
                                    r.get::<_, i64>(0)?,
                                    r.get::<_, Option<String>>(1)?,
                                    r.get::<_, Option<String>>(2)?,
                                    r.get::<_, i64>(3)?,
                                    r.get::<_, i64>(4)?,
                                ])?;
                            }
                        }
                        let walk_val: String = src
                            .query_row("SELECT value FROM p_walk WHERE cs_idx=?1", [oci], |r| {
                                r.get(0)
                            })?;
                        ins_p_walk.execute(params![nci, walk_val])?;

                        Some(nci)
                    } else {
                        None
                    };

                    let new_vs_row = if let Some(ovr) = old_vs_row {
                        global_vs_row += 1;
                        let nvr = global_vs_row;
                        src.query_row(
                            "SELECT id,url,version,name,title,status,description,publisher,date,defined,costly,contains_at,summary,extra,imports,include_systems FROM value_set WHERE row=?1",
                            [ovr],
                            |r| {
                                ins_vs.execute(params![
                                    nvr,
                                    &unique_file,
                                    r.get::<_, Option<String>>(0)?,
                                    r.get::<_, Option<String>>(1)?,
                                    r.get::<_, Option<String>>(2)?,
                                    r.get::<_, Option<String>>(3)?,
                                    r.get::<_, Option<String>>(4)?,
                                    r.get::<_, Option<String>>(5)?,
                                    r.get::<_, Option<String>>(6)?,
                                    r.get::<_, Option<String>>(7)?,
                                    r.get::<_, Option<String>>(8)?,
                                    r.get::<_, i64>(9)?,
                                    r.get::<_, i64>(10)?,
                                    r.get::<_, Option<i64>>(11)?,
                                    r.get::<_, i64>(12)?,
                                    r.get::<_, Option<String>>(13)?,
                                    r.get::<_, Option<String>>(14)?,
                                    r.get::<_, Option<String>>(15)?,
                                ])?;
                                Ok(())
                            },
                        )?;
                        let (vmeta, vdef): (rusqlite::types::Value, rusqlite::types::Value) = src.query_row(
                            "SELECT metadata, definition FROM value_set_body WHERE row=?1",
                            [ovr],
                            |r| Ok((r.get(0)?, r.get(1)?)),
                        )?;
                        ins_vs_body.execute(params![nvr, vmeta, vdef])?;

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
                        }
                        Some(nvr)
                    } else {
                        None
                    };

                    let raw_deflate: Vec<u8> = q_body.query_row([old_rid as i64], |r| r.get(0))?;

                    ins_entry.execute(params![
                        new_rid,
                        &unique_file,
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
                        &source_sha,
                        new_cs_idx,
                        new_vs_row,
                    ])?;
                    ins_body.execute(params![new_rid, raw_deflate])?;
                    if let Some(ref u) = url {
                        ins_route.execute(params![
                            new_rid, &kind, u, &version, new_cs_idx, new_vs_row
                        ])?;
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
                    }
                }
            }
            Ok(())
        })()
        .map_err(|e| format!("merged copy failed: {e}"))?;

        let pkg_json = serde_json::json!({
            "name": merged_vid.split('#').next().unwrap_or("merged"),
            "version": "1.0.0",
            "fhirVersions": ["4.0.1"],
            "mergedRoots": roots,
        })
        .to_string();
        let src_sha = sha256_bytes(pkg_json.as_bytes());
        tx.execute(
            "INSERT INTO manifest VALUES(1,?1,?2,'4.0.1',?3,?4,?5,?6,?7,1)",
            params![
                FORMAT_PKG_LEAF,
                &merged_vid,
                &src_sha[..],
                &pkg_json,
                global_rid,
                CS_IMPORTER_REV as i64,
                VS_IMPORTER_REV as i64,
            ],
        )
        .map_err(|e| format!("merged manifest: {e}"))?;
        tx.execute_batch(LEAF_COLD_INDEXES)
            .map_err(|e| format!("merged LEAF_COLD_INDEXES: {e}"))?;
        tx.commit().map_err(|e| format!("merged commit: {e}"))?;

        dst.execute_batch(
            "PRAGMA user_version = 1;
             PRAGMA journal_mode = DELETE;
             VACUUM;",
        )
        .map_err(|e| format!("merged finalize: {e}"))?;
        let check: String = dst
            .query_row("PRAGMA integrity_check;", [], |r| r.get(0))
            .map_err(|e| format!("merged integrity_check: {e}"))?;
        if check != "ok" {
            return Err(format!("merged integrity_check failed: {check}"));
        }
    }

    fs::rename(&tmp_path, out_path)
        .map_err(|e| format!("rename merged {}: {e}", out_path.display()))?;
    let (file_sha_raw, bytes, _, _, _) = hash_file_streaming(out_path, false, false)?;
    let file_sha_hex = hex_encode(&file_sha_raw);

    // Emit sibling single-slot signed pack (`<out_path>.pack/`) for 1-to-1 ABI-2 benchmarking!
    let merged_pack_dir = PathBuf::from(format!("{}.pack", out_path.display()));
    fs::create_dir_all(&merged_pack_dir)
        .map_err(|e| format!("mkdir {}: {e}", merged_pack_dir.display()))?;
    let tmp_copy = merged_pack_dir.join(".tmp-copy.sqlite");
    fs::copy(out_path, &tmp_copy).map_err(|e| format!("copy merged: {e}"))?;
    let _ = publish_cas_file(&merged_pack_dir, &tmp_copy, &file_sha_hex)?;

    let (mid, mver) = merged_vid.split_once('#').unwrap_or(("merged", "1.0.0"));
    let desc = LeafDescriptor {
        schema: SCHEMA_DESCRIPTOR.into(),
        format: FORMAT_PKG_LEAF.into(),
        identity: [mid.to_string(), mver.to_string()],
        release: orig_lock.release.clone(),
        source_kind: "merged-control-v1".into(),
        source_sha: file_sha_hex.clone(),
        builder_sha: builder_sha_hex(),
        file_sha: file_sha_hex.clone(),
        bytes,
        page_bytes: LEAF_PAGE_SIZE,
        capabilities: vec![
            FORMAT_PKG_LEAF.into(),
            format!("cs-importer/{CS_IMPORTER_REV}"),
            format!("vs-importer/{VS_IMPORTER_REV}"),
        ],
        rights: "merged-benchmark-control".into(),
        merkle: None,
    };
    let (desc_sha, signer_kid, _) = write_signed_descriptor(&merged_pack_dir, &desc, leaf_signer_key)?;

    // Remap default scope (0) routes to single slot 1 with global remapped rids!
    let merged_routes: Vec<RouteRow> = orig_lock
        .routes
        .iter()
        .filter(|r| r.scope == 0 && r.slot > 0 && r.rid > 0)
        .filter_map(|r| {
            let new_rid = *rid_remap.get(&(r.slot, r.rid))?;
            Some(RouteRow {
                scope: 0,
                kind: r.kind.clone(),
                url: r.url.clone(),
                version: r.version.clone(),
                slot: 1,
                rid: new_rid,
            })
        })
        .collect();
    let merged_supps: Vec<SupplementEdge> = orig_lock
        .supplements
        .iter()
        .filter_map(|s| {
            Some(SupplementEdge {
                base_slot: 1,
                base_rid: *rid_remap.get(&(s.base_slot, s.base_rid))?,
                layer_slot: 1,
                layer_rid: *rid_remap.get(&(s.layer_slot, s.layer_rid))?,
            })
        })
        .collect();

    let merged_lock = PackLock {
        schema: SCHEMA_LOCK.into(),
        abi: 2,
        engine_sha: orig_lock.engine_sha.clone(),
        release: orig_lock.release.clone(),
        channel: orig_lock.channel.clone(),
        sequence: orig_lock.sequence,
        issued_at: orig_lock.issued_at,
        expires_at: orig_lock.expires_at,
        roots: vec![1],
        slots: vec![SlotEntry {
            slot: 1,
            descriptor_sha: desc_sha,
            signer_key_id: signer_kid,
            required: true,
            master: true,
            selected_rids: (1..=global_rid as u32).collect(),
        }],
        dependencies: vec![],
        routes: merged_routes,
        supplements: merged_supps,
        policy: LockPolicy {
            language: orig_lock.policy.language.clone(),
            timezone: orig_lock.policy.timezone.clone(),
            strict: orig_lock.policy.strict,
            registry_epoch: orig_lock.policy.registry_epoch.clone(),
            system_defaults: vec![],
            parameters: orig_lock.policy.parameters.clone(),
        },
        gaps: vec![],
    };
    let mlock_bytes =
        serde_json::to_vec(&merged_lock).map_err(|e| format!("serialize merged lock: {e}"))?;
    let mlock_sig = composer_key
        .sign_detached(ROLE_LOCK, &mlock_bytes)
        .map_err(|e| format!("sign merged lock: {e}"))?;
    fs::write(merged_pack_dir.join("pack.lock"), &mlock_bytes)
        .map_err(|e| format!("write merged pack.lock: {e}"))?;
    fs::write(merged_pack_dir.join("pack.lock.sig"), mlock_sig)
        .map_err(|e| format!("write merged pack.lock.sig: {e}"))?;

    Ok((bytes, file_sha_hex))
}
