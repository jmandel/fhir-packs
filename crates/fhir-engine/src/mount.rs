//! ABI 3. Host verifies signatures and immutable bytes before registration.
use super::*;
#[cfg(feature = "seekable")]
use crate::vfs::{self, Lease};
use fhirsmith_next::{Catalog, clock::Instant, release::Release};
use pack_trust::{LeafDescriptor, PackLock, types::RouteRow};
use serde_json::{Value, json};
#[cfg(feature = "seekable")]
use sha2::{Digest, Sha256};
use std::{
    collections::{HashMap, HashSet},
    sync::atomic::Ordering,
};
type Key = (u32, String, String, Option<String>);
type Target = (u32, u32);
struct File {
    path: std::path::PathBuf,
    source: Option<db::Source>,

    opening: Option<Arc<Vec<u8>>>,
    db: Option<Arc<SharedDb>>,
    desc: LeafDescriptor,
    #[cfg(feature = "seekable")]
    handle: Option<u32>,
}
pub(crate) struct Stage {
    pub(crate) directory: loader::Directory,
    lock: PackLock,
    #[cfg(feature = "seekable")]
    leases: Vec<Lease>,
    files: HashMap<u32, File>,
    open_us: u128,
}
#[cfg(feature = "seekable")]
thread_local! {static STAGE:RefCell<Option<Stage>>=const{RefCell::new(None)};}
#[cfg(feature = "seekable")]
pub(crate) fn staging() -> bool {
    STAGE.with_borrow(Option::is_some)
}
type Plan = (u32, bool, Option<Arc<fhir_validator::package::Package>>);
// Demands only grow. Adding an earlier RID can renumber a whole slot, so
// Context::grow (which ignores an already loaded VID) cannot replace it.
// Reuse unchanged slots, including their parsed structures and outlines.
struct PreparedSlot {
    extra_count: usize,
    package: Arc<fhir_validator::package::Package>,
    ordinals: HashMap<u32, usize>,
}
pub struct Mounted {
    prepared: std::sync::Mutex<HashMap<u32, PreparedSlot>>,
    pub directory: Arc<loader::Directory>,
    plans: Vec<Plan>,
    scopes: Arc<HashMap<String, u32>>,

    routes: Arc<HashMap<Key, Target>>,
    leaves: HashMap<u32, loader::Leaf>,
    times: Value,
    files: HashMap<u32, File>,
}
impl Mounted {
    pub fn validator(&self, server: Arc<TxServer>, language: &str) -> Result<Validation, String> {
        let mut indexes = HashMap::new();
        let mut packs = vec![];
        let none = HashMap::new();
        let (revision, demanded) = self.directory.snapshot();
        let mut prepared = self.prepared.lock().map_err(|_| "package cache poisoned")?;
        for (slot, master, empty) in &self.plans {
            let extra = demanded.get(slot).unwrap_or(&none);
            if !prepared
                .get(slot)
                .is_some_and(|old| old.extra_count == extra.len())
            {
                let (package, ordinals) = match empty {
                    Some(p) if extra.is_empty() => (p.clone(), HashMap::new()),
                    Some(_) => self.directory.definitions_only(*slot)?.package(extra)?,
                    None => self.leaves[slot].package(extra)?,
                };
                prepared.insert(
                    *slot,
                    PreparedSlot {
                        extra_count: extra.len(),
                        package,
                        ordinals,
                    },
                );
            }
            let ready = &prepared[slot];
            for (&rid, &at) in &ready.ordinals {
                indexes.insert((*slot, rid), (packs.len(), at));
            }
            packs.push((ready.package.clone(), *master))
        }
        drop(prepared);
        let directory = self.directory.clone();
        let lookup = self.routes.clone();
        let scopes = self.scopes.clone();
        Validation::new(
            revision,
            self.directory.composed.clone(),
            packs,
            server,
            language,
            move |kind, url, v, source| {
                let scope = source.and_then(|s| scopes.get(s)).copied().unwrap_or(0);
                let mut key = (scope, kind.to_owned(), url.to_owned(), v.map(str::to_owned));
                let target = lookup
                    .get(&key)
                    .or_else(|| {
                        key.0 = 0;
                        lookup.get(&key)
                    })
                    .copied()
                    .or_else(|| directory.definition(kind, url, v))?;
                if target.0 == 0 {
                    Some(None)
                } else {
                    indexes.get(&target).copied().map(Some)
                }
            },
        )
    }
    pub fn check(&self) -> Result<(), String> {
        #[cfg(feature = "seekable")]
        let fault = self
            .files
            .values()
            .filter_map(|f| f.handle)
            .any(|l| vfs::stats(l).is_none_or(|s| s.faults != 0));
        #[cfg(not(feature = "seekable"))]
        let fault = false;
        if fault || self.directory.failed() || self.leaves.values().any(loader::Leaf::failed) {
            Err("fatal read fault; remount required".into())
        } else {
            Ok(())
        }
    }
    #[cfg(feature = "seekable")]
    fn resolve(&self, mut k: Key) -> Option<Target> {
        self.routes
            .get(&k)
            .or_else(|| {
                k.0 = 0;
                self.routes.get(&k)
            })
            .copied()
            .and_then(|(slot, rid)| Some((self.files.get(&slot)?.handle?, rid)))
    }
    pub fn report(&self, v: &mut Value) {
        #[cfg(feature = "seekable")]
        let (reads, bytes) = {
            let mut files: Vec<_> = self
                .files
                .values()
                .filter_map(|f| vfs::stats(f.handle?))
                .collect();
            files.sort_by_key(|s| s.handle);
            let result = (
                files.iter().map(|s| s.reads).sum::<u64>(),
                files.iter().map(|s| s.bytes).sum::<u64>(),
            );
            v["handles"] = json!(files);
            result
        };
        #[cfg(not(feature = "seekable"))]
        let (reads, bytes) = {
            v["handles"] = json!([]);
            (0, 0)
        };

        let sum = |f: fn(&db::DbMetrics) -> &std::sync::atomic::AtomicUsize| {
            self.files
                .values()
                .filter_map(|x| x.db.as_ref())
                .map(|db| f(&db.metrics).load(Ordering::Relaxed) as u64)
                .sum::<u64>()
        };
        v["packages"] = json!(
            self.plans
                .iter()
                .map(|(s, _, _)| self.files[s].desc.identity.join("#"))
                .collect::<Vec<_>>()
        );
        v["hydratedCodeSystems"] = json!(sum(|m| &m.sql_cs_lookups));
        v["hydratedValueSets"] = json!(sum(|m| &m.sql_vs_lookups));

        v["deferredSlots"] = json!(
            self.files
                .iter()
                .filter_map(|(k, f)| f.db.is_none().then_some(*k))
                .collect::<Vec<_>>()
        );
        v["routes"] = json!(self.routes.len());
        v["timesUs"] = self.times.clone();
        v["entryCount"] = json!(self.leaves.values().map(|x| x.entries.len()).sum::<usize>());
        v["metrics"] = json!({"lazyResourceReads":sum(|m|&m.lazy_resource_reads),"lazyBytesInflated":sum(|m|&m.lazy_bytes_inflated),"vfsReadCalls":reads,"vfsReadBytes":bytes});
    }
}
#[cfg(feature = "seekable")]
fn reply(r: Result<Value, String>) -> i32 {
    match r {
        Ok(v) => {
            set_out_str(v.to_string());
            0
        }
        Err(e) => {
            set_out_str(json!({"error":e}).to_string());
            -1
        }
    }
}
#[cfg(feature = "seekable")]
#[unsafe(no_mangle)]
pub extern "C" fn wasm_mount_begin(p: *const u8, n: usize) -> i32 {
    reply(Stage::new(unsafe { slice_from_raw(p, n) }).map(|stage| {
        STAGE.set(Some(stage));
        json!({"staged":true})
    }))
}
impl Stage {
    #[cfg(feature = "seekable")]
    pub(crate) fn new(raw: &[u8]) -> Result<Self, String> {
        if raw.len() > 16 << 20 || staging() {
            return Err("invalid or overlapping stage".into());
        }
        Self::from_lock(serde_json::from_slice(raw).map_err(|e| e.to_string())?)
    }
    pub(crate) fn from_lock(lock: PackLock) -> Result<Self, String> {
        let mut ids = HashSet::new();
        if lock.schema != "fhir-composite/1"
            || lock.abi != 3
            || lock.slots.len() > 64
            || lock.routes.len() > 100000
            || lock
                .slots
                .iter()
                .any(|s| s.slot == 0 || !ids.insert(s.slot))
        {
            return Err("invalid lock".into());
        }
        let mut order: Vec<_> = lock.slots.iter().map(|s| s.slot).collect();
        order.sort_unstable();
        Ok(Stage {
            lock,
            files: HashMap::new(),
            #[cfg(feature = "seekable")]
            leases: vec![],
            open_us: 0,
            directory: loader::Directory::legacy(order),
        })
    }
}
#[cfg(feature = "seekable")]
#[unsafe(no_mangle)]
pub extern "C" fn wasm_mount_leaf(slot: u32, handle: u32, len: i64, p: *const u8, n: usize) -> i32 {
    let r = STAGE.with_borrow_mut(|cell| -> Result<Value, String> {
        let stage = cell.as_mut().ok_or("no stage")?;
        stage.add(slot, handle, len, unsafe { slice_from_raw(p, n) }, None)
    });
    if r.is_err() {
        wasm_mount_abort()
    }
    reply(r)
}
#[cfg(feature = "seekable")]
#[unsafe(no_mangle)]
pub extern "C" fn wasm_mount_abort() {
    STAGE.set(None);
    crate::verified::discard_pending()
}
#[cfg(feature = "seekable")]
#[unsafe(no_mangle)]
pub extern "C" fn wasm_mount_commit() -> i32 {
    reply((|| {
        STAGE.take().ok_or("no stage")?.activate()?;
        Ok(json!({"mounted":true}))
    })())
}
impl Stage {
    #[cfg(feature = "seekable")]
    pub(crate) fn add(
        &mut self,
        slot: u32,
        handle: u32,
        len: i64,
        raw: &[u8],
        existing: Option<Lease>,
    ) -> Result<Value, String> {
        let stage = &mut *self;
        if raw.len() > 65536 || stage.files.contains_key(&slot) {
            return Err("invalid or duplicate leaf".into());
        }
        let spec = stage
            .lock
            .slots
            .iter()
            .find(|s| s.slot == slot)
            .ok_or("unknown slot")?;

        let digest = Sha256::digest(raw);
        if format!("{digest:x}") != spec.descriptor_sha {
            return Err("descriptor digest mismatch".into());
        }
        let desc = crate::verified::check(handle, raw)?;
        if desc.schema != "fhir-leaf-descriptor/1"
            || i64::try_from(desc.bytes) != Ok(len)
            || desc.release != stage.lock.release
        {
            return Err("descriptor mismatch".into());
        }
        let t = Instant::now();
        let lease = match existing {
            Some(lease) => lease,
            None => vfs::register(handle, len)?,
        };

        let (source, opening) = match desc.format.as_str() {
            "tx-terminology/1" => (
                None,
                Some(crate::verified::edition(handle, &desc.identity)?),
            ),
            "fhir-pkg-leaf/v1" => (Some(db::Source::Seekable(handle)), None),
            _ => return Err("unsupported leaf".into()),
        };
        let file = File {
            source,
            opening,
            desc,
            db: None,
            path: format!("pack-{handle:08x}.sqlite").into(),
            handle: Some(handle),
        };
        let deferred = self.insert(slot, file)?;
        self.leases.push(lease);
        self.open_us += t.elapsed().as_micros();
        Ok(if deferred {
            json!({"slot":slot,"handle":handle,"deferred":true})
        } else {
            json!({"slot":slot,"handle":handle})
        })
    }
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn disk(
        &mut self,
        slot: u32,
        desc: LeafDescriptor,
        path: std::path::PathBuf,
        meta: pack_compose::meta::Projection,
    ) -> Result<(), String> {
        use fhirsmith_next::package_store::{IMPORTER_VERSION, VALUE_SET_STORE_VERSION};
        use pack_compose::meta::Projection;
        let (source, opening) = match meta {
            Projection::Package(m)
                if desc.format == "fhir-pkg-leaf/v1"
                    && m.cs_rev == IMPORTER_VERSION
                    && m.vs_rev == VALUE_SET_STORE_VERSION =>
            {
                (Some(db::Source::Disk(path.clone(), Arc::new(m))), None)
            }
            Projection::Edition(id, b)
                if desc.format == "tx-terminology/1" && id == desc.identity =>
            {
                (None, Some(Arc::new(b)))
            }
            _ => return Err("projection mismatch".into()),
        };
        self.insert(
            slot,
            File {
                path,
                desc,
                source,
                opening,
                db: None,
                #[cfg(feature = "seekable")]
                handle: None,
            },
        )?;
        Ok(())
    }
    fn insert(&mut self, slot: u32, mut file: File) -> Result<bool, String> {
        let desc = &file.desc;
        if desc.schema != "fhir-leaf-descriptor/1"
            || desc.release != self.lock.release
            || desc.identity.iter().any(String::is_empty)
            || !desc.page_bytes.is_power_of_two()
            || !(512..=65536).contains(&desc.page_bytes)
            || desc.bytes % u64::from(desc.page_bytes) != 0
            || desc.bytes > i64::MAX as u64
        {
            return Err("invalid descriptor".into());
        }
        if let Some(source) = &file.source {
            if desc.page_bytes != 4096 {
                return Err("unsupported page size".into());
            }
            if cfg!(feature = "bench-eager")
                || self.lock.routes.iter().any(|r| r.slot == slot)
                || self
                    .lock
                    .supplements
                    .iter()
                    .any(|e| e.layer_slot == slot || e.base_slot == slot)
            {
                file.db = Some(source.open(desc.bytes as i64)?);
            }
        }
        let deferred = file.db.is_none();
        self.files.insert(slot, file);
        Ok(deferred)
    }
    #[cfg(feature = "seekable")]
    pub(crate) fn activate(self) -> Result<(), String> {
        let state = self.commit()?;
        state.check()?;
        ENGINE.set(Some(state));
        Ok(())
    }
    pub(crate) fn commit(self) -> Result<EngineState, String> {
        let Stage {
            lock,
            files,
            open_us,
            mut directory,
            #[cfg(feature = "seekable")]
            leases,
        } = self;
        let mut leaves = HashMap::new();
        let mut packs = vec![];
        let mut paths = vec![];
        let mut providers = vec![];
        let mut kept = HashSet::new();
        let mut installed = vec![];
        let mut tx_entries = HashMap::new();
        let mut selected_entries =
            HashMap::<u32, HashMap<u32, fhir_validator::package::Entry>>::new();
        for RouteRow {
            kind,
            url,
            version,
            slot,
            rid,
            ..
        } in &lock.routes
        {
            if *slot == 0 {
                continue;
            }
            let key = selected_entries
                .entry(*slot)
                .or_default()
                .entry(*rid)
                .or_default();
            key.resource_type = kind.clone();
            key.url = Some(url.clone());
            if version.is_some() {
                key.version = version.clone()
            }
        }
        let mut scopes = HashMap::new();
        let start = Instant::now();
        for s in &lock.slots {
            let Some(f) = files.get(&s.slot) else {
                if s.required {
                    return Err(format!("missing slot {}", s.slot));
                }
                continue;
            };
            let path = f.path.clone();
            if f.desc.format == "tx-terminology/1" {
                paths.push((path, f.opening.as_deref().cloned()));
                providers.push(json!(f.desc.identity));
                continue;
            }
            let Some(db) = &f.db else {
                use fhir_validator::package::{LazyBacking, Package, PackageInfo};
                struct Empty;
                impl LazyBacking for Empty {
                    fn read(&self, _: &str) -> Option<Vec<u8>> {
                        None
                    }
                }
                let [id, version] = f.desc.identity.clone();
                let dependencies = lock
                    .dependencies
                    .iter()
                    .filter(|d| d.from_slot == s.slot)
                    .map(|d| {
                        files
                            .get(&d.to_slot)
                            .map(|f| f.desc.identity.join("#"))
                            .ok_or("missing dependency")
                    })
                    .collect::<Result<_, _>>()?;
                let info = PackageInfo {
                    id,
                    version,
                    dependencies,
                    ..Default::default()
                };
                if scopes.insert(info.vid(), s.slot).is_some() {
                    return Err("duplicate package".into());
                }
                packs.push((
                    s.slot,
                    s.master,
                    Some(Arc::new(Package::from_lazy(
                        info,
                        vec![],
                        vec![],
                        HashMap::new(),
                        Arc::new(Empty),
                    ))),
                ));
                continue;
            };
            let layers = lock
                .supplements
                .iter()
                .filter(|x| x.layer_slot == s.slot)
                .map(|x| x.layer_rid)
                .collect();
            let entries = selected_entries.remove(&s.slot).unwrap_or_default();
            let mut routed: Vec<_> = entries
                .keys()
                .copied()
                .chain(
                    lock.supplements
                        .iter()
                        .flat_map(|e| [(e.base_slot, e.base_rid), (e.layer_slot, e.layer_rid)])
                        .filter_map(|(slot, rid)| (slot == s.slot).then_some(rid)),
                )
                .collect();
            routed.sort_unstable();
            routed.dedup();
            let leaf = loader::load(
                db.clone(),
                &path,
                &f.desc.identity,
                &routed,
                entries,
                &layers,
            )?;
            for (rid, idx) in &leaf.resources {
                let e = &leaf.entries[rid];
                if let Some(url) = &e.url {
                    if idx.resource["url"] != *url {
                        return Err("store canonical mismatch".into());
                    }
                    kept.insert(url.clone());
                    if let Some(v) = &e.version {
                        kept.insert(format!("{url}|{v}"));
                    }
                }
                tx_entries.insert((s.slot, *rid), idx.clone());
                installed.push(idx.clone());
            }
            if scopes.insert(leaf.info.vid(), s.slot).is_some() {
                return Err("duplicate package".into());
            }
            packs.push((s.slot, s.master, None));
            leaves.insert(s.slot, leaf);
        }
        if lock.roots.iter().any(|r| !scopes.values().any(|s| s == r)) {
            return Err("missing root".into());
        }
        let hydration = start.elapsed().as_micros();
        let start = Instant::now();
        let mut tx_routes = HashMap::new();
        let mut origins = HashMap::new();
        let mut routes = HashMap::with_capacity(lock.routes.len());
        for RouteRow {
            scope,
            kind,
            url,
            version: v,
            slot,
            rid,
        } in lock.routes
        {
            if scope != 0 && !scopes.values().any(|s| *s == scope) {
                return Err("unknown scope".into());
            }
            let target = if (slot, rid) == (0, 0) {
                (0, 0)
            } else {
                let e = leaves
                    .get(&slot)
                    .and_then(|l| l.entries.get(&rid))
                    .ok_or("unselected route")?;
                if kind != e.resource_type
                    || Some(&url) != e.url.as_ref()
                    || v.is_some() && v != e.version
                {
                    return Err(format!("route mismatch {url}"));
                }
                if kind == "CodeSystem" {
                    directory.known_systems.insert(url.clone());
                }
                (slot, rid)
            };
            if matches!(
                kind.as_str(),
                "CodeSystem" | "ValueSet" | "ConceptMap" | "NamingSystem"
            ) {
                let idx = if slot == 0 {
                    None
                } else {
                    Some(
                        tx_entries
                            .get(&(slot, rid))
                            .ok_or("missing TX route")?
                            .clone(),
                    )
                };
                if kind == "ValueSet" && scope == 0 {
                    origins.insert((url.clone(), v.clone()), slot);
                }
                tx_routes.insert((scope, kind.clone(), url.clone(), v.clone()), idx);
            }
            if routes.insert((scope, kind, url, v), target).is_some() {
                return Err("duplicate route".into());
            }
        }
        let dispatch = start.elapsed().as_micros();
        let start = Instant::now();
        let mut defaults = HashMap::new();
        let mut missing = HashSet::new();
        for (sys, ver, slot) in lock.policy.system_defaults {
            if !lock.slots.iter().any(|s| s.slot == slot)
                || defaults.insert(sys.clone(), ver.clone()).is_some()
            {
                return Err("invalid default".into());
            }
            if let Some(f) = files.get(&slot) {
                if f.desc.format == "tx-terminology/1" && f.desc.identity != [sys, ver] {
                    return Err("wrong default edition".into());
                }
            } else {
                missing.insert((sys, ver));
            }
        }
        let release = match lock.release.to_lowercase().as_str() {
            "r4" | "r4b" | "4.0.1" | "4.3.0" => Release::R4,
            "r5" | "5.0.0" => Release::R5,
            "r6" => Release::R6,
            "r3" => Release::R3,
            _ => return Err("unsupported release".into()),
        };
        // The ordered layers are part of the catalog identity: every commit creates
        // a new catalog and validator cache. Direct calls get a fresh language-bound View.
        let mut layers = vec![];
        let mut seen = HashMap::new();
        let mut edges = HashSet::new();
        for link in lock.supplements {
            let base = &tx_entries
                .get(&(link.base_slot, link.base_rid))
                .ok_or("unknown supplement base")?
                .resource;
            let layer = tx_entries
                .get(&(link.layer_slot, link.layer_rid))
                .ok_or("unknown supplement layer")?;
            let r = &layer.resource;
            let target = r["supplements"].as_str().ok_or("missing supplements")?;
            let (url, pin) = target
                .split_once('|')
                .map_or((target, None), |(u, v)| (u, Some(v)));
            if base["resourceType"] != "CodeSystem"
                || base["url"] != url
                || pin.is_some_and(|v| base["version"] != v)
                || r["content"] != "supplement"
                || r["resourceType"] != "CodeSystem"
            {
                return Err("wrong supplement base".into());
            }
            let mut key = r["url"]
                .as_str()
                .ok_or("missing supplement URL")?
                .to_owned();
            if let Some(v) = r["version"].as_str() {
                key.push('|');
                key.push_str(v)
            }
            // One signed layer may apply to the same base canonical in several
            // dependency scopes. Validate every edge but install that layer only once.
            let layer_id = (link.layer_slot, link.layer_rid);
            if !edges.insert((link.base_slot, link.base_rid, layer_id)) {
                return Err("duplicate supplement edge".into());
            }
            if let Some(previous) = seen.insert(key.clone(), layer_id) {
                if previous != layer_id {
                    return Err("ambiguous supplement identity".into());
                }
                continue;
            }
            layers.push(key);
            installed.retain(|i| !Arc::ptr_eq(i, layer));
            installed.push(layer.clone());
        }
        for (&slot, f) in &files {
            if f.desc.format == "fhir-pkg-leaf/v1" {
                directory.bind(
                    slot,
                    leaves.get(&slot),
                    f.source.clone().ok_or("missing source")?,
                    f.desc.bytes as i64,
                    f.desc.page_bytes,
                    &f.desc.identity,
                );
            }
        }
        let known_systems = std::mem::take(&mut directory.known_systems);
        let directory = Arc::new(directory);
        let base = Catalog::load_pack(paths).map_err(|e| e.message)?;
        let catalog = Arc::new(
            base.bind_resources(installed)
                .with_pack_routes(tx_routes)
                .with_pack_fallback(directory.clone())
                .with_global_supplements(&layers)
                .map_err(|e| e.message)?
                .with_installed_code_system_defaults(&defaults),
        );
        let tx_server = Arc::new(TxServer::new(Arc::new(crate::tx_server::TxPolicy {
            catalog,
            release,
            kept,
            origins,
            defaults,
            known_systems,
            missing,
            static_gaps: lock.gaps.into_iter().map(|g| json!(g)).collect(),
            providers,
        })));
        let routes = Arc::new(routes);
        let times = json!({"sqlOpen":open_us,"dispatch":dispatch,"hydration":hydration,"registration":start.elapsed().as_micros(),"signature":null});
        Ok(EngineState {
            tx_server,
            validation: Default::default(),
            #[cfg(feature = "seekable")]
            _leases: leases,
            language: lock.policy.language,
            mounted: Arc::new(Mounted {
                directory,
                prepared: Default::default(),
                plans: packs,
                scopes: Arc::new(scopes),

                leaves,
                files,
                times,
                routes,
            }),
        })
    }
}
#[cfg(feature = "seekable")]
#[unsafe(no_mangle)]
pub extern "C" fn wasm_resolve(p: *const u8, n: usize) -> i32 {
    reply(ENGINE.with_borrow(|e| {
        let s = e.as_ref().ok_or("no mount")?;
        s.check()?;
        let key =
            serde_json::from_slice(unsafe { slice_from_raw(p, n) }).map_err(|e| e.to_string())?;
        Ok(json!(s.mounted.resolve(key)))
    }))
}

#[cfg(feature = "seekable")]
mod prefetch;
