//! The edition files the tests read, from one directory: `FHIRSMITH_EDITIONS` (or
//! `FHIRSMITH_EDITION_DIR`), default `<FHIRSMITH_SSD_CAS>/gate-editions` (`~/hobby/.tx-cas/gate-editions`). Its
//! `fixtures/` subdirectory holds the small fixture editions (`-lo`, `-ko`, `-disp` files); the
//! directory itself the full ones (ICD-11, NDC, ...). `tools/gate/gate.sh` sets the same variable
//! for the gate.
#![allow(dead_code)]
use fhirsmith_next::Catalog;
use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};

/// Maximum number of shared read-only `Catalog` instances retained in the per-process cache.
/// Evicted entries stay alive until in-flight tests drop their `Arc<Catalog>` clones, bounding
/// peak resident memory while reusing hot edition sets across parallel integration tests.
const SHARED_CATALOG_CAP: usize = 12;

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct SharedCatalogKey {
    paths: Vec<PathBuf>,
    fhirsmith_expansion_order: Option<bool>,
}

struct SharedCatalogCache {
    entries: HashMap<SharedCatalogKey, Arc<OnceLock<Arc<Catalog>>>>,
    lru: VecDeque<SharedCatalogKey>,
}

impl SharedCatalogCache {
    fn new() -> Self {
        Self {
            entries: HashMap::new(),
            lru: VecDeque::new(),
        }
    }

    fn slot(&mut self, key: SharedCatalogKey) -> Arc<OnceLock<Arc<Catalog>>> {
        if let Some(existing) = self.entries.get(&key) {
            if let Some(pos) = self.lru.iter().position(|k| k == &key) {
                self.lru.remove(pos);
            }
            self.lru.push_back(key);
            return Arc::clone(existing);
        }
        let slot = Arc::new(OnceLock::new());
        self.entries.insert(key.clone(), Arc::clone(&slot));
        self.lru.push_back(key);
        while self.entries.len() > SHARED_CATALOG_CAP {
            if let Some(oldest) = self.lru.pop_front() {
                self.entries.remove(&oldest);
            }
        }
        slot
    }
}

fn shared_cache() -> &'static Mutex<SharedCatalogCache> {
    static CACHE: OnceLock<Mutex<SharedCatalogCache>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(SharedCatalogCache::new()))
}

fn canonical_paths<I, P>(paths: I) -> Vec<PathBuf>
where
    I: IntoIterator<Item = P>,
    P: AsRef<Path>,
{
    // Canonicalize symlink aliases (e.g. `fixtures/sct-intl-20260701-lo.db` ->
    // `../sct-intl-20260701.db`) while preserving caller order, since `Catalog::load` uses load
    // order to determine the default edition when multiple versions of one system are loaded.
    paths
        .into_iter()
        .map(|p| {
            let pb = p.as_ref().to_path_buf();
            std::fs::canonicalize(&pb).unwrap_or(pb)
        })
        .collect()
}

fn load_shared(paths: Vec<PathBuf>, fhirsmith_expansion_order: Option<bool>) -> Arc<Catalog> {
    let key = SharedCatalogKey {
        paths: paths.clone(),
        fhirsmith_expansion_order,
    };
    let slot = {
        let mut guard = shared_cache()
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        guard.slot(key)
    };
    Arc::clone(slot.get_or_init(|| {
        let mut catalog = Catalog::load(paths, vec![]).expect("load shared read-only catalog");
        if let Some(order) = fhirsmith_expansion_order {
            catalog = catalog.with_fhirsmith_expansion_order(order);
        }
        Arc::new(catalog)
    }))
}

/// Shared immutable read-only `Arc<Catalog>` for a set of persistent edition files, keyed by
/// canonicalized paths (preserving load order) so symlink aliases (e.g.
/// `fixtures/sct-intl-20260701-lo.db` -> `../sct-intl-20260701.db`) share one loaded catalog.
///
/// Only use for strictly read-only tests (never mutate `reuse()` or pass temporary `TempDir` DBs).
pub fn shared_catalog<I, P>(paths: I) -> Arc<Catalog>
where
    I: IntoIterator<Item = P>,
    P: AsRef<Path>,
{
    load_shared(canonical_paths(paths), None)
}

/// Shared immutable read-only `Arc<Catalog>` with an explicit `with_fhirsmith_expansion_order`
/// setting, keyed separately from the default-order cache entry.
pub fn shared_catalog_ordered<I, P>(paths: I, fhirsmith_expansion_order: bool) -> Arc<Catalog>
where
    I: IntoIterator<Item = P>,
    P: AsRef<Path>,
{
    load_shared(canonical_paths(paths), Some(fhirsmith_expansion_order))
}

/// Shared immutable read-only empty `Arc<Catalog>` (no edition DBs, built-in registries only).
pub fn empty_catalog() -> Arc<Catalog> {
    load_shared(Vec::new(), None)
}

/// The local `.agent-scratch` directory, found by walking ancestors of `CARGO_MANIFEST_DIR`
/// (works both from the main repository checkout and from git worktrees inside `.agent-scratch/`).
pub fn scratch_dir() -> PathBuf {
    let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    for anc in manifest_dir.ancestors() {
        let cand = anc.join(".agent-scratch");
        if cand.is_dir() && !cand.is_symlink() {
            return cand;
        }
    }
    manifest_dir.join("../.agent-scratch")
}

/// The SSD CAS root (`FHIRSMITH_SSD_CAS`, falling back to `$HOME/hobby/.tx-cas` or an ancestor
/// `.tx-cas` beside `.agent-scratch`).
pub fn ssd_cas_dir() -> PathBuf {
    if let Some(cas) = std::env::var_os("FHIRSMITH_SSD_CAS").filter(|v| !v.is_empty()) {
        return PathBuf::from(cas);
    }
    if let Some(home) = std::env::var_os("HOME").filter(|v| !v.is_empty()) {
        let p = PathBuf::from(home).join("hobby/.tx-cas");
        if p.is_dir() {
            return p;
        }
    }
    let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    for anc in manifest_dir.ancestors() {
        let cand = anc.join(".tx-cas");
        if cand.is_dir() {
            return cand;
        }
    }
    manifest_dir.join("../.tx-cas")
}

/// The edition directory (`FHIRSMITH_EDITIONS`, falling back to `FHIRSMITH_EDITION_DIR`
/// — stripping a trailing `fixtures` component if present — then
/// `<ssd_cas>/gate-editions`).
pub fn edition_dir() -> PathBuf {
    if let Some(dir) = std::env::var_os("FHIRSMITH_EDITIONS").filter(|v| !v.is_empty()) {
        return PathBuf::from(dir);
    }
    if let Some(dir) = std::env::var_os("FHIRSMITH_EDITION_DIR").filter(|v| !v.is_empty()) {
        let p = PathBuf::from(dir);
        if p.file_name().and_then(|n| n.to_str()) == Some("fixtures")
            && let Some(parent) = p.parent()
        {
            return parent.to_path_buf();
        }
        return p;
    }
    ssd_cas_dir().join("gate-editions")
}

/// The fixture editions: `fixtures/` in the edition directory (or `FHIRSMITH_EDITION_DIR`
/// directly if `FHIRSMITH_EDITIONS` is unset and `FHIRSMITH_EDITION_DIR` has no `fixtures/`
/// subdirectory).
pub fn fixtures_dir() -> PathBuf {
    if std::env::var_os("FHIRSMITH_EDITIONS").is_none()
        && let Some(dir) = std::env::var_os("FHIRSMITH_EDITION_DIR")
    {
        let p = PathBuf::from(dir);
        if !p.join("fixtures").is_dir() {
            return p;
        }
    }
    edition_dir().join("fixtures")
}
