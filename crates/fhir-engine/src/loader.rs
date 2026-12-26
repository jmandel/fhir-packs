//! Signed routes register the directory. Read a terminology row only on its
//! first resolution. No SQL lock survives decompression or a second query.

use crate::db::SharedDb;
use fhir_validator::package::{Entry, LazyBacking, Package, PackageInfo};
use fhirsmith_next::{Indexed, package_store::ValueSets};
use serde_json::json;
use std::{
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
    sync::{
        Arc, OnceLock,
        atomic::{AtomicBool, Ordering},
    },
};

struct Store {
    info: PackageInfo,
    db: Arc<SharedDb>,
    path: PathBuf,
    vs: OnceLock<Result<Arc<ValueSets>, String>>,
    failed: AtomicBool,
}
impl Store {
    fn body(&self, rid: u32) -> Option<Vec<u8>> {
        let len = self.db.meta.row(rid)?.len as usize;
        let blob: Vec<u8> = self
            .db
            .try_lock()?
            .prepare_cached("SELECT raw FROM body WHERE rid=?")
            .ok()?
            .query_row([rid], |r| r.get(0))
            .ok()?;
        if len > 64 * 1024 * 1024 || blob.len() != len {
            return None;
        }
        self.db
            .metrics
            .lazy_resource_reads
            .fetch_add(1, Ordering::Relaxed);
        self.db
            .metrics
            .lazy_bytes_inflated
            .fetch_add(len, Ordering::Relaxed);
        Some(blob)
    }
    fn hydrate(self: &Arc<Self>, rid: u32, key: &Entry) -> Option<Arc<Indexed>> {
        let (c, v, len, clean) = {
            let e = self.db.meta.row(rid)?;
            (e.cs, e.vs, e.len as usize, e.clean)
        };
        let idx = match (c, v) {
            (Some(id), None) => {
                self.db
                    .metrics
                    .sql_cs_lookups
                    .fetch_add(1, Ordering::Relaxed);
                let system =
                    fhirsmith_next::package_store::leaf_systems(&self.path, &HashSet::from([id]))
                        .ok()?
                        .pop()?
                        .1;
                if clean {
                    system.install_modifier_free_scan();
                }
                system
            }
            (None, Some(id)) => {
                self.db
                    .metrics
                    .sql_vs_lookups
                    .fetch_add(1, Ordering::Relaxed);
                let vs = self
                    .vs
                    .get_or_init(|| ValueSets::leaf(&self.path).map_err(|e| e.message))
                    .as_ref()
                    .ok()?;
                let large = if len >= 65536 {
                    HashMap::from([(id, rid)])
                } else {
                    HashMap::new()
                };
                let store = self.clone();
                vs.read_leaf(&HashSet::from([id]), &large, move |_| {
                    let bytes = store.body(rid).ok_or("invalid expansion body")?;
                    let mut value: serde_json::Value =
                        serde_json::from_slice(&bytes).map_err(|e| e.to_string())?;
                    let rows = value["expansion"]["contains"].take();
                    if rows.is_array() {
                        Ok(rows)
                    } else {
                        Err("missing stored expansion".into())
                    }
                })
                .ok()?
                .pop()?
                .1
            }
            (None, None) => Indexed::new_lazy(serde_json::from_slice(&self.body(rid)?).ok()?),
            _ => return None,
        };
        if idx.resource["resourceType"] != key.resource_type
            || key.url.as_ref().is_some_and(|u| idx.resource["url"] != *u)
            || key
                .version
                .as_ref()
                .is_some_and(|v| idx.resource["version"] != *v)
        {
            return None;
        }
        Some(Arc::new(idx))
    }
}

pub struct SqlitePackageBacking {
    store: Arc<Store>,
    files: HashMap<String, u32>,
    large: HashMap<String, Arc<Indexed>>,
}
impl LazyBacking for SqlitePackageBacking {
    fn read(&self, file: &str) -> Option<Vec<u8>> {
        if let Some(index) = self.large.get(file)
            && let Some(stub) = index.hydrated()?.listed_header()
        {
            return serde_json::to_vec(&stub).ok();
        }
        let result = self.store.body(*self.files.get(file)?);
        if result.is_none() {
            self.store.failed.store(true, Ordering::Relaxed)
        }
        result
    }
}

pub struct Leaf {
    pub info: PackageInfo,
    store: Arc<Store>,
    pub resources: Vec<(u32, Arc<Indexed>)>,
    pub entries: HashMap<u32, Entry>,
}
impl Leaf {
    pub fn failed(&self) -> bool {
        self.store.failed.load(Ordering::Relaxed)
    }
    pub fn metrics(&self) -> &crate::db::DbMetrics {
        &self.store.db.metrics
    }
    // The validator also indexes ids, derivation and business identifiers. These
    // are not lock fields. Only resource validation needs that package index.
    pub fn package(
        &self,
        extra: &HashMap<u32, Entry>,
    ) -> Result<(Arc<Package>, HashMap<u32, usize>), String> {
        let mut files = HashMap::new();
        let mut sizes = HashMap::new();
        let mut prepared = vec![];
        let mut ord = HashMap::new();
        let mut main = vec![];
        let mut other = vec![];
        let mut large = HashMap::new();
        let rows = self
            .store
            .db
            .meta
            .entries
            .iter()
            .filter(|e| self.entries.contains_key(&e.rid) || extra.contains_key(&e.rid))
            .map(|e| {
                Ok::<_, String>((
                    e.rid,
                    project(e),
                    e.other,
                    e.len as usize,
                    e.outline.as_slice(),
                ))
            });
        for row in rows {
            let (rid, e, aux, len, bytes) = row.map_err(|e| e.to_string())?;
            let key = self
                .entries
                .get(&rid)
                .or_else(|| extra.get(&rid))
                .ok_or("unexpected entry")?;
            if key.resource_type != e.resource_type
                || key.url != e.url
                || key.version.is_some() && key.version != e.version
            {
                return Err("route/entry mismatch".into());
            }
            if !bytes.is_empty() {
                prepared.push((e.file.clone(), bytes));
            }
            files.insert(e.file.clone(), rid);
            sizes.insert(e.file.clone(), len);
            if len >= 65536 && e.resource_type == "ValueSet" {
                let idx = self
                    .resources
                    .iter()
                    .find(|(i, _)| *i == rid)
                    .ok_or("missing indexed set")?;
                large.insert(e.file.clone(), idx.1.clone());
            }
            if aux {
                other.push(e)
            } else {
                ord.insert(rid, main.len());
                main.push(e)
            }
        }
        if files.len() != self.entries.len() + extra.len() {
            return Err("missing selected resource".into());
        }
        let backing = Arc::new(SqlitePackageBacking {
            store: self.store.clone(),
            files,
            large,
        });
        let mut pkg = Package::from_lazy(self.info.clone(), main, other, sizes, backing);
        for (file, bytes) in prepared {
            pkg.install_outline(&file, bytes);
        }
        Ok((Arc::new(pkg), ord))
    }
}
fn project(r: &pack_compose::meta::Row) -> Entry {
    let mut e = Entry::default().with_identifiers(r.identifiers.clone());
    e.file = r.file.clone();
    e.resource_type = r.kind.clone();
    e.id = r.id.clone();
    e.url = r.url.clone();
    e.version = r.version.clone();
    e.supplements = r.supplements.clone();
    e.content = r.content.clone();
    e.derivation = r.derivation.clone();
    e
}
pub fn load(
    db: Arc<SharedDb>,
    path: &Path,
    identity: &[String; 2],
    selected: &[u32],
    mut entries: HashMap<u32, Entry>,
    layers: &HashSet<u32>,
) -> Result<Leaf, String> {
    let (vid, pkg) = (identity.join("#"), db.meta.package_json.as_str());
    let info = PackageInfo::read(pkg.as_bytes())?;
    if info.vid() != identity.join("#") || vid != info.vid() {
        return Err("package identity mismatch".into());
    }
    for rid in selected {
        if !entries.contains_key(rid) || layers.contains(rid) {
            // Unrouted resources and signed supplements need their exact metadata.
            let e = project(db.meta.row(*rid).ok_or("missing entry")?);
            entries.insert(*rid, e);
        }
    }
    if entries.len() != selected.len() {
        return Err("unselected route".into());
    }
    let store = Arc::new(Store {
        info: info.clone(),
        db,
        path: path.into(),
        vs: OnceLock::new(),
        failed: false.into(),
    });
    let mut resources = vec![];
    for &rid in selected {
        let e = &entries[&rid];
        if !matches!(
            e.resource_type.as_str(),
            "CodeSystem" | "ValueSet" | "ConceptMap" | "NamingSystem"
        ) {
            continue;
        }
        // Routing carries canonicals only. Use the authenticated projection for REST metadata.
        let row = store.db.meta.row(rid).ok_or("missing terminology entry")?;
        let mut meta = json!({"resourceType":row.kind,"url":row.url,"version":row.version,"id":row.id,"content":row.content,"supplements":row.supplements});
        meta.as_object_mut().unwrap().retain(|_, v| !v.is_null());
        let data = store.clone();
        let key = e.clone();
        let idx = Indexed::deferred(meta, move || {
            let loaded = data.hydrate(rid, &key);
            if loaded.is_none() {
                data.failed.store(true, Ordering::Relaxed)
            }
            loaded
        });
        resources.push((rid, Arc::new(idx)))
    }
    Ok(Leaf {
        info,
        store,
        resources,
        entries,
    })
}

// One index for existence, lazy definitions and executable TX fallbacks.
// A declaration is sufficient for existence, never for code absence.
struct Candidate {
    slot: u32,
    rid: u32,
    version: Option<String>,
    executable: bool,
    loaded: OnceLock<Option<Arc<Indexed>>>,
}
#[derive(Default)]
pub(crate) struct Index {
    entries: HashMap<String, HashMap<String, Vec<Candidate>>>,
}
impl Index {
    fn find(&self, kind: &str, url: &str, v: Option<&str>, tx: bool) -> Option<&Candidate> {
        self.entries
            .get(kind)?
            .get(url)?
            .iter()
            .find(|c| (!tx || c.executable) && v.is_none_or(|v| c.version.as_deref() == Some(v)))
    }
    pub fn record(&mut self, slot: u32, e: &pack_compose::GraphEntryRow) {
        let Some(url) = &e.url else { return };
        let executable = e.kind != "CodeSystem"
            || (e.content.as_deref() == Some("complete") && e.supplements.is_none());
        self.entries
            .entry(e.kind.clone())
            .or_default()
            .entry(url.clone())
            .or_insert_with(|| Vec::with_capacity(1))
            .push(Candidate {
                slot,
                rid: e.rid,
                version: e.version.clone(),
                executable,
                loaded: OnceLock::new(),
            });
    }
    pub fn contains(&self, reference: &str) -> bool {
        let (url, v) = reference
            .split_once('|')
            .map_or((reference, None), |(url, v)| (url, Some(v)));
        self.entries
            .keys()
            .find_map(|k| self.find(k, url, v, false))
            .is_some()
    }
}

// Only graph metadata is retained. No database probes on a canonical miss,
pub use directory::Directory;

mod directory {
    use super::*;

    struct Source {
        legacy_index: OnceLock<Option<Index>>,
        source: crate::db::Source,
        bytes: i64,
        page: u32,
        identity: [String; 2],
        store: OnceLock<Option<Arc<Store>>>,
    }
    impl Source {
        fn open(&self) -> Option<Arc<Store>> {
            let db = self.source.open(self.bytes).ok()?;
            if self.page != 4096 {
                return None;
            }
            let path = self.source.path();
            Some(
                load(
                    db,
                    &path,
                    &self.identity,
                    &[],
                    HashMap::new(),
                    &HashSet::new(),
                )
                .ok()?
                .store,
            )
        }
    }

    #[derive(Default)]
    pub struct Directory {
        pub(crate) composed: Arc<Index>,
        pub known_systems: HashSet<String>,
        // Retain only exact hits across requests. A new hit invalidates the
        // derived validator index once, never the verified package stores.
        demanded: std::sync::Mutex<Arc<HashMap<u32, HashMap<u32, Entry>>>>,
        revision: std::sync::atomic::AtomicUsize,

        legacy_order: Vec<u32>,
        sources: HashMap<u32, Source>,
        failed: AtomicBool,
    }
    impl Directory {
        pub fn revision(&self) -> usize {
            self.revision.load(Ordering::Acquire)
        }
        pub fn snapshot(&self) -> (usize, Arc<HashMap<u32, HashMap<u32, Entry>>>) {
            let entries = self.demanded.lock().unwrap();
            (self.revision(), entries.clone())
        }
        pub fn definition(&self, kind: &str, url: &str, v: Option<&str>) -> Option<(u32, u32)> {
            if !matches!(kind, "StructureDefinition" | "Questionnaire") {
                return None;
            }
            let c = self.composed.find(kind, url, v, false)?;
            let mut current = self.demanded.lock().unwrap();
            if current.get(&c.slot).is_some_and(|m| m.contains_key(&c.rid)) {
                return Some((c.slot, c.rid));
            }
            Arc::make_mut(&mut current)
                .entry(c.slot)
                .or_default()
                .entry(c.rid)
                .or_insert_with(|| {
                    let mut key = Entry::default();
                    key.resource_type = kind.into();
                    key.url = Some(url.into());
                    key.version = c.version.clone();
                    self.revision.fetch_add(1, Ordering::Release);
                    key
                });
            Some((c.slot, c.rid))
        }
        pub fn definitions_only(&self, slot: u32) -> Result<Leaf, String> {
            let src = self.sources.get(&slot).ok_or("missing definition source")?;
            let store = src
                .store
                .get_or_init(|| src.open())
                .clone()
                .ok_or("cannot open definition source")?;
            Ok(Leaf {
                info: store.info.clone(),
                store,
                entries: HashMap::new(),
                resources: vec![],
            })
        }
        // A legacy mount has no composition session. Read each package's
        // graph at most once, only as far as the first matching slot.
        pub fn legacy(order: Vec<u32>) -> Self {
            Self {
                legacy_order: order,
                ..Default::default()
            }
        }
        fn candidate(&self, kind: &str, url: &str, version: Option<&str>) -> Option<&Candidate> {
            if !matches!(kind, "ValueSet" | "CodeSystem") {
                return None;
            }
            for slot in &self.legacy_order {
                let Some(src) = self.sources.get(slot) else {
                    continue;
                };
                let index = src.legacy_index.get_or_init(|| {
                    let store = src.store.get_or_init(|| src.open()).as_ref()?;
                    let graph = store.db.meta.graph().ok()?;
                    let mut index = Index::default();
                    for entry in graph.entries {
                        index.record(*slot, &entry);
                    }
                    Some(index)
                });
                let Some(index) = index else {
                    self.failed.store(true, Ordering::Relaxed);
                    return None;
                };
                if let Some(row) = index.find(kind, url, version, true) {
                    return Some(row);
                }
            }
            self.composed.find(kind, url, version, true)
        }
        pub(crate) fn bind(
            &mut self,
            slot: u32,
            leaf: Option<&Leaf>,
            source: crate::db::Source,
            bytes: i64,
            page: u32,
            identity: &[String; 2],
        ) {
            let store = OnceLock::new();
            if let Some(leaf) = leaf {
                let _ = store.set(Some(leaf.store.clone()));
            }
            self.sources.insert(
                slot,
                Source {
                    legacy_index: OnceLock::new(),
                    source,
                    bytes,
                    page,
                    identity: identity.clone(),
                    store,
                },
            );
        }
        pub fn failed(&self) -> bool {
            self.failed.load(Ordering::Relaxed)
                || self.sources.values().any(|s| {
                    s.store
                        .get()
                        .and_then(Option::as_ref)
                        .is_some_and(|store| store.failed.load(Ordering::Relaxed))
                })
        }
    }

    impl fhirsmith_next::PackFallback for Directory {
        fn has_code_system(&self, system: &str, version: &str) -> bool {
            self.composed
                .find("CodeSystem", system, Some(version), true)
                .is_some()
        }
        fn get(&self, kind: &str, url: &str, version: Option<&str>) -> Option<&Arc<Indexed>> {
            let row = self.candidate(kind, url, version)?;
            let source = self.sources.get(&row.slot)?;
            // Never try a different version or source after a failed verified read.
            let result = row.loaded.get_or_init(|| {
                let store = source.store.get_or_init(|| source.open()).as_ref()?;
                let mut key = Entry::default();
                key.resource_type = kind.into();
                key.url = Some(url.into());
                key.version = row.version.clone();
                store.hydrate(row.rid, &key)
            });
            if result.is_none() {
                self.failed.store(true, Ordering::Relaxed);
            }
            result.as_ref()
        }
    }
}

#[cfg(test)]
#[test]
fn demand_revision_is_shared_but_each_snapshot_is_stable() {
    let mut dir = Directory::default();
    for rid in [2, 1] {
        Arc::get_mut(&mut dir.composed).unwrap().record(
            7,
            &pack_compose::GraphEntryRow {
                rid,
                kind: "StructureDefinition".into(),
                url: Some(format!("urn:{rid}")),
                version: None,
                supplements: None,
                content: None,
            },
        );
    }
    dir.definition("StructureDefinition", "urn:2", None)
        .unwrap();
    let (rev, old) = dir.snapshot();
    std::thread::scope(|s| {
        for _ in 0..4 {
            s.spawn(|| {
                assert_eq!(
                    dir.definition("StructureDefinition", "urn:1", None),
                    Some((7, 1))
                );
                assert_eq!(dir.revision(), rev + 1);
            });
        }
    });
    assert_eq!(old[&7].len(), 1);
    let (new, entries) = dir.snapshot();
    assert_eq!(new, rev + 1);
    assert_eq!(entries[&7].len(), 2);
}
