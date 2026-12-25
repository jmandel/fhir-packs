//! Signed routes register the directory. Read a terminology row only on its
//! first resolution. No SQL lock survives decompression or a second query.

use crate::db::SharedDb;
use fhir_validator::package::{Entry, LazyBacking, Package, PackageInfo};
use fhirsmith_next::{Indexed, package_store::ValueSets};
#[cfg(not(target_arch = "wasm32"))]
use rusqlite::types::Value;
use serde_json::json;
#[cfg(not(target_arch = "wasm32"))]
use sha2::{Digest, Sha256};
use std::{
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
    sync::{
        Arc, OnceLock,
        atomic::{AtomicBool, Ordering},
    },
};

struct Store {
    #[cfg(target_arch = "wasm32")]
    info: PackageInfo,
    db: Arc<SharedDb>,
    path: PathBuf,
    vs: OnceLock<Result<Arc<ValueSets>, String>>,
    failed: AtomicBool,
}
impl Store {
    fn body(&self, rid: u32) -> Option<Vec<u8>> {
        #[cfg(target_arch = "wasm32")]
        let len = self.db.meta.row(rid)?.len as usize;
        #[cfg(target_arch = "wasm32")]
        let blob: Vec<u8> = self
            .db
            .try_lock()?
            .prepare_cached("SELECT raw FROM body WHERE rid=?")
            .ok()?
            .query_row([rid], |r| r.get(0))
            .ok()?;
        #[cfg(not(target_arch = "wasm32"))]
        let (blob, sha, len): (Vec<u8>, Vec<u8>, usize) = self
            .db
            .lock()
            .prepare_cached(
                "SELECT raw,source_sha,plain_len FROM body JOIN entry USING(rid) WHERE rid=?",
            )
            .ok()?
            .query_row([rid], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
            .ok()?;
        if len > 64 * 1024 * 1024 || blob.len() != len {
            return None;
        }
        // Raw native SQLite inputs lack the authenticated SQZ frame layer.
        #[cfg(not(target_arch = "wasm32"))]
        if Sha256::digest(&blob)[..] != sha {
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
        #[cfg(target_arch = "wasm32")]
        let (c, v, len, clean) = {
            let e = self.db.meta.row(rid)?;
            (e.cs, e.vs, e.len as usize, e.clean)
        };
        #[cfg(not(target_arch = "wasm32"))]
        let clean = false;
        #[cfg(not(target_arch = "wasm32"))]
        let (c, v, len): (Option<i64>, Option<i64>, usize) = self
            .db
            .lock()
            .prepare_cached("SELECT cs_idx,vs_row,plain_len FROM entry WHERE rid=?")
            .ok()?
            .query_row([rid], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
            .ok()?;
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
        #[cfg(not(target_arch = "wasm32"))]
        let ids: rusqlite::vtab::array::Array = std::rc::Rc::new(
            self.entries
                .keys()
                .chain(extra.keys())
                .map(|&i| Value::Integer(i.into()))
                .collect(),
        );
        #[cfg(not(target_arch = "wasm32"))]
        let db = self.store.db.lock();
        #[cfg(not(target_arch="wasm32"))]
        let mut stmt=db.prepare("SELECT rid,file,kind,id,url,version,supplements,content,derivation,identifiers,other,plain_len FROM entry WHERE rid IN (SELECT value FROM rarray(?)) ORDER BY rid").map_err(|e|e.to_string())?;
        #[cfg(not(target_arch = "wasm32"))]
        let rows = stmt
            .query_map([ids], |r| {
                Ok((
                    r.get::<_, u32>(0)?,
                    entry(r)?,
                    r.get::<_, bool>(10)?,
                    r.get::<_, usize>(11)?,
                    &[] as &[u8],
                ))
            })
            .map_err(|e| e.to_string())?;
        #[cfg(target_arch = "wasm32")]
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
#[cfg(target_arch = "wasm32")]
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
#[cfg(not(target_arch = "wasm32"))]
fn entry(r: &rusqlite::Row) -> rusqlite::Result<Entry> {
    let mut e = Entry::default().with_identifiers(r.get(9)?);
    e.file = r.get(1)?;
    e.resource_type = r.get(2)?;
    e.id = r.get(3)?;
    e.url = r.get(4)?;
    e.version = r.get(5)?;
    e.supplements = r.get(6)?;
    e.content = r.get(7)?;
    e.derivation = r.get(8)?;
    Ok(e)
}
pub fn load(
    db: Arc<SharedDb>,
    path: &Path,
    identity: &[String; 2],
    selected: &[u32],
    mut entries: HashMap<u32, Entry>,
    layers: &HashSet<u32>,
) -> Result<Leaf, String> {
    #[cfg(target_arch = "wasm32")]
    let (vid, pkg) = (identity.join("#"), db.meta.package_json.as_str());
    #[cfg(not(target_arch = "wasm32"))]
    let conn = db.lock();
    #[cfg(not(target_arch="wasm32"))]
    let (vid,pkg):(String,String)=conn.query_row("SELECT vid,package_json FROM manifest WHERE singleton=1 AND format='fhir-pkg-leaf/v1' AND complete=1 AND cs_rev=11 AND vs_rev=4 AND (SELECT user_version FROM pragma_user_version)=1 AND (SELECT CAST(value AS INTEGER) FROM meta WHERE key='importer')=11 AND (SELECT CAST(value AS INTEGER) FROM meta WHERE key='vs_importer')=4",[],|r|Ok((r.get(0)?,r.get(1)?))).map_err(|e|format!("manifest: {e}"))?;
    let info = PackageInfo::read(pkg.as_bytes())?;
    if info.vid() != identity.join("#") || vid != info.vid() {
        return Err("package identity mismatch".into());
    }
    for rid in selected {
        if !entries.contains_key(rid) || layers.contains(rid) {
            // Unrouted resources and signed supplements need their exact metadata.
            #[cfg(target_arch = "wasm32")]
            let e = project(db.meta.row(*rid).ok_or("missing entry")?);
            #[cfg(not(target_arch="wasm32"))]
            let e=conn.query_row("SELECT rid,file,kind,id,url,version,supplements,content,derivation,identifiers FROM entry WHERE rid=?",[rid],entry).map_err(|e|e.to_string())?;
            entries.insert(*rid, e);
        }
    }
    if entries.len() != selected.len() {
        return Err("unselected route".into());
    }
    #[cfg(not(target_arch = "wasm32"))]
    drop(conn);
    let store = Arc::new(Store {
        #[cfg(target_arch = "wasm32")]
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
        let meta = json!({"resourceType":e.resource_type,"url":e.url,"version":e.version,"id":e.id,"content":e.content,"supplements":e.supplements});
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
#[cfg(any(test, target_arch = "wasm32"))]
struct Candidate {
    #[cfg(target_arch = "wasm32")]
    slot: u32,
    #[cfg(target_arch = "wasm32")]
    rid: u32,
    version: Option<String>,
    executable: bool,
    #[cfg(target_arch = "wasm32")]
    loaded: OnceLock<Option<Arc<Indexed>>>,
}
#[derive(Default)]
#[cfg(any(test, target_arch = "wasm32"))]
pub(crate) struct Index {
    entries: HashMap<String, HashMap<String, Vec<Candidate>>>,
}
#[cfg(any(test, target_arch = "wasm32"))]
impl Index {
    fn find(&self, kind: &str, url: &str, v: Option<&str>, tx: bool) -> Option<&Candidate> {
        self.entries
            .get(kind)?
            .get(url)?
            .iter()
            .find(|c| (!tx || c.executable) && v.is_none_or(|v| c.version.as_deref() == Some(v)))
    }
    #[cfg(any(target_arch = "wasm32", test))]
    pub fn record(&mut self, slot: u32, e: &pack_compose::GraphEntryRow) {
        #[cfg(not(target_arch = "wasm32"))]
        let _ = slot;
        let Some(url) = &e.url else { return };
        let executable = e.kind != "CodeSystem"
            || (e.content.as_deref() == Some("complete") && e.supplements.is_none());
        self.entries
            .entry(e.kind.clone())
            .or_default()
            .entry(url.clone())
            .or_insert_with(|| Vec::with_capacity(1))
            .push(Candidate {
                #[cfg(target_arch = "wasm32")]
                slot,
                #[cfg(target_arch = "wasm32")]
                rid: e.rid,
                version: e.version.clone(),
                executable,
                #[cfg(target_arch = "wasm32")]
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
#[cfg(target_arch = "wasm32")]
pub use directory::Directory;

#[cfg(target_arch = "wasm32")]
mod directory {
    use super::*;

    struct Source {
        legacy_index: OnceLock<Option<Index>>,
        handle: u32,
        bytes: i64,
        page: u32,
        identity: [String; 2],
        store: OnceLock<Option<Arc<Store>>>,
    }
    impl Source {
        fn open(&self) -> Option<Arc<Store>> {
            let db = SharedDb::open_wasm(self.handle, self.bytes, true).ok()?;
            if self.page != 4096 {
                return None;
            }
            let path = PathBuf::from(format!("pack-{:08x}.sqlite", self.handle));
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
        pub demanded: std::sync::Mutex<HashMap<u32, HashMap<u32, Entry>>>,
        dirty: AtomicBool,

        legacy_order: Vec<u32>,
        sources: HashMap<u32, Source>,
        failed: AtomicBool,
    }
    impl Directory {
        pub fn changed(&self) -> bool {
            self.dirty.swap(false, Ordering::Relaxed)
        }
        pub fn definition(&self, kind: &str, url: &str, v: Option<&str>) -> Option<(u32, u32)> {
            if !matches!(kind, "StructureDefinition" | "Questionnaire") {
                return None;
            }
            let c = self.composed.find(kind, url, v, false)?;
            self.demanded
                .lock()
                .unwrap()
                .entry(c.slot)
                .or_default()
                .entry(c.rid)
                .or_insert_with(|| {
                    let mut key = Entry::default();
                    key.resource_type = kind.into();
                    key.url = Some(url.into());
                    key.version = c.version.clone();
                    self.dirty.store(true, Ordering::Relaxed);
                    key
                });
            Some((self.sources.get(&c.slot)?.handle, c.rid))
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
        pub fn bind(
            &mut self,
            slot: u32,
            leaf: Option<&Leaf>,
            handle: u32,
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
                    handle,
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
