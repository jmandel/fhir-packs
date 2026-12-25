//! ABI 2. Host verifies signatures and immutable bytes before registration.
use super::*;
use crate::vfs::{self, Lease};
use fhirsmith_next::{Catalog, clock::Instant, release::Release};
use serde::Deserialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::{HashMap, HashSet},
    sync::atomic::Ordering,
};
type Route = (u32, String, String, Option<String>, u32, u32);
type Key = (u32, String, String, Option<String>);
type Target = (u32, u32);
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Slot {
    slot: u32,
    descriptor_sha: String,
    required: bool,
    master: bool,
}
#[derive(Deserialize)]
struct Lock {
    #[serde(default)]
    supplements: Vec<Supplement>,
    #[serde(default)]
    dependencies: Vec<Dependency>,
    schema: String,
    abi: u32,
    release: String,
    slots: Vec<Slot>,
    roots: Vec<u32>,
    routes: Vec<Route>,
    policy: Policy,
    gaps: Vec<Value>,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Policy {
    language: String,
    system_defaults: Vec<(String, String, u32)>,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Desc {
    schema: String,
    format: String,
    identity: [String; 2],
    bytes: i64,
    page_bytes: u32,
    release: String,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Supplement {
    base_slot: u32,
    base_rid: u32,
    layer_slot: u32,
    layer_rid: u32,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Dependency {
    from_slot: u32,
    to_slot: u32,
}
// Derived from full native edition opens. Only an exact descriptor hit
// (including identity, page size and authenticated SQZ root) may skip SQL.
// Missing entries use the regular identity check and catalog loader.
fn edition_opening(hash: &[u8]) -> Option<&'static [u8]> {
    let mut data: &[u8] = include_bytes!("loader/editions.bin");
    while !data.is_empty() {
        let (header, tail) = data.split_at(36);
        let n = u32::from_le_bytes(header[32..].try_into().unwrap()) as usize;
        let (entry, next) = tail.split_at(n);
        if hash == &header[..32] {
            return Some(entry);
        }
        data = next;
    }
    None
}
struct File {
    opening: Option<&'static [u8]>,
    db: Option<Arc<SharedDb>>,
    desc: Desc,
    lease: Lease,
}
pub(crate) struct Stage {
    pub(crate) directory: loader::Directory,
    lock: Lock,
    files: HashMap<u32, File>,
    open_us: u128,
}
thread_local! {static STAGE:RefCell<Option<Stage>>=const{RefCell::new(None)};}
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
    prepared: RefCell<HashMap<u32, PreparedSlot>>,
    pub directory: Arc<loader::Directory>,
    plans: Vec<Plan>,
    scopes: Arc<HashMap<String, u32>>,
    language: String,
    routes: Arc<HashMap<Key, Target>>,
    leaves: HashMap<u32, loader::Leaf>,
    times: Value,
    files: HashMap<u32, File>,
}
impl Mounted {
    pub fn validator(&self, server: Arc<TxServer>) -> Result<Validation, String> {
        let mut indexes = HashMap::new();
        let mut packs = vec![];
        let none = HashMap::new();
        let demanded = self.directory.demanded.lock().unwrap();
        let mut prepared = self.prepared.borrow_mut();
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
                indexes.insert((self.files[slot].lease.0, rid), (packs.len(), at));
            }
            packs.push((ready.package.clone(), *master))
        }
        drop(demanded);
        let directory = self.directory.clone();
        let lookup = self.routes.clone();
        let scopes = self.scopes.clone();
        Validation::new(
            self.directory.composed.clone(),
            packs,
            server,
            &self.language,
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
        if self
            .files
            .values()
            .any(|f| vfs::stats(f.lease.0).is_none_or(|s| s.faults != 0))
            || self.directory.failed()
            || self.leaves.values().any(loader::Leaf::failed)
        {
            Err("fatal read fault; remount required".into())
        } else {
            Ok(())
        }
    }
    fn resolve(&self, mut k: Key) -> Option<Target> {
        self.routes
            .get(&k)
            .or_else(|| {
                k.0 = 0;
                self.routes.get(&k)
            })
            .copied()
            .filter(|x| x.0 != 0)
    }
    pub fn report(&self, v: &mut Value) {
        let mut files: Vec<_> = self
            .files
            .values()
            .filter_map(|f| vfs::stats(f.lease.0))
            .collect();
        files.sort_by_key(|s| s.handle);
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
        v["handles"] = json!(files);
        v["deferredSlots"] = json!(
            self.files
                .iter()
                .filter_map(|(k, f)| f.db.is_none().then_some(*k))
                .collect::<Vec<_>>()
        );
        v["routes"] = json!(self.routes.len());
        v["timesUs"] = self.times.clone();
        v["entryCount"] = json!(self.leaves.values().map(|x| x.entries.len()).sum::<usize>());
        v["metrics"] = json!({"lazyResourceReads":sum(|m|&m.lazy_resource_reads),"lazyBytesInflated":sum(|m|&m.lazy_bytes_inflated),"vfsReadCalls":files.iter().map(|s|s.reads).sum::<u64>(),"vfsReadBytes":files.iter().map(|s|s.bytes).sum::<u64>()});
    }
}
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
#[unsafe(no_mangle)]
pub extern "C" fn wasm_mount_begin(p: *const u8, n: usize) -> i32 {
    reply(Stage::new(unsafe { slice_from_raw(p, n) }).map(|stage| {
        STAGE.set(Some(stage));
        json!({"staged":true})
    }))
}
impl Stage {
    pub(crate) fn new(raw: &[u8]) -> Result<Self, String> {
        if raw.len() > 16 << 20 || STAGE.with_borrow(Option::is_some) {
            return Err("invalid or overlapping stage".into());
        }
        let lock: Lock = serde_json::from_slice(raw).map_err(|e| e.to_string())?;
        let mut ids = HashSet::new();
        if lock.schema != "fhir-composite/1"
            || lock.abi != 2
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
            open_us: 0,
            directory: loader::Directory::legacy(order),
        })
    }
}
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
#[unsafe(no_mangle)]
pub extern "C" fn wasm_mount_abort() {
    STAGE.set(None);
    crate::verified::discard_pending()
}
#[unsafe(no_mangle)]
pub extern "C" fn wasm_mount_commit() -> i32 {
    reply((|| {
        STAGE.take().ok_or("no stage")?.activate()?;
        Ok(json!({"mounted":true}))
    })())
}
impl Stage {
    pub(crate) fn add(
        &mut self,
        slot: u32,
        handle: u32,
        len: i64,
        raw: &[u8],
        existing: Option<Lease>,
    ) -> Result<Value, String> {
        let stage = self;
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
        let desc: Desc = serde_json::from_slice(raw).map_err(|e| e.to_string())?;
        if desc.schema != "fhir-leaf-descriptor/1"
            || desc.bytes != len
            || desc.release != stage.lock.release
        {
            return Err("descriptor mismatch".into());
        }
        let t = Instant::now();
        let lease = match existing {
            Some(lease) => lease,
            None => vfs::register(handle, len)?,
        };
        crate::verified::check(handle, raw)?;
        if desc.identity.iter().any(String::is_empty)
            || !desc.page_bytes.is_power_of_two()
            || !(512..=65536).contains(&desc.page_bytes)
            || len % desc.page_bytes as i64 != 0
        {
            return Err("invalid descriptor".into());
        }
        let opening = if desc.format == "tx-terminology/1" && !cfg!(feature = "bench-eager") {
            edition_opening(&digest)
        } else {
            None
        };
        if opening.is_some()
            || desc.format == "fhir-pkg-leaf/v1"
                && !stage.lock.routes.iter().any(|r| r.4 == slot)
                && !stage
                    .lock
                    .supplements
                    .iter()
                    .any(|e| e.layer_slot == slot || e.base_slot == slot)
                && !cfg!(feature = "bench-eager")
        {
            stage.files.insert(
                slot,
                File {
                    opening,
                    db: None,
                    desc,
                    lease,
                },
            );
            return Ok(json!({"slot":slot,"handle":handle,"deferred":true}));
        }
        let db = SharedDb::open_wasm(handle, len, true)?;
        let page: u32 = db
            .lock()
            .query_row("PRAGMA page_size", [], |r| r.get(0))
            .map_err(|e| e.to_string())?;
        if page != desc.page_bytes {
            return Err("page size mismatch".into());
        }
        match desc.format.as_str() {
            "tx-terminology/1" => {
                let pair: [String; 2] = db
                    .lock()
                    .query_row(
                        "SELECT uri,version FROM code_system WHERE served=1",
                        [],
                        |r| Ok([r.get(0)?, r.get(1)?]),
                    )
                    .map_err(|e| e.to_string())?;
                if pair != desc.identity {
                    return Err("edition identity mismatch".into());
                }
            }
            "fhir-pkg-leaf/v1" => {}
            _ => return Err("unsupported format".into()),
        }
        stage.files.insert(
            slot,
            File {
                opening: None,
                db: Some(db),
                desc,
                lease,
            },
        );
        stage.open_us += t.elapsed().as_micros();
        Ok(json!({"slot":slot,"handle":handle}))
    }
    pub(crate) fn activate(self) -> Result<(), String> {
        let state = self.commit()?;
        state.check()?;
        ENGINE.set(Some(state));
        Ok(())
    }
    fn commit(self) -> Result<EngineState, String> {
        let Stage {
            lock,
            files,
            open_us,
            mut directory,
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
        for (_, kind, url, version, slot, rid) in &lock.routes {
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
            let path = std::path::PathBuf::from(format!("pack-{:08x}.sqlite", f.lease.0));
            if f.desc.format == "tx-terminology/1" {
                let prepared = f
                    .opening
                    .map(|bytes| {
                        use std::io::Read;
                        let mut out = Vec::new();
                        flate2::read::DeflateDecoder::new(bytes)
                            .read_to_end(&mut out)
                            .map_err(|e| e.to_string())?;
                        Ok::<_, String>(out)
                    })
                    .transpose()?;
                paths.push((path, prepared));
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
        for (scope, kind, url, v, slot, rid) in lock.routes {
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
                (files[&slot].lease.0, rid)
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
                    f.lease.0,
                    f.desc.bytes,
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
        let tx_server = Arc::new(TxServer {
            catalog,
            release,
            kept,
            origins,
            defaults,
            known_systems,
            missing,
            static_gaps: lock.gaps,
            gaps: Default::default(),
            providers,
            gap_epoch: Default::default(),
            lookups: Default::default(),
        });
        let routes = Arc::new(routes);
        let times = json!({"sqlOpen":open_us,"dispatch":dispatch,"hydration":hydration,"registration":start.elapsed().as_micros(),"signature":null});
        Ok(EngineState {
            tx_server,
            validation: Default::default(),
            mounted: Mounted {
                directory,
                prepared: RefCell::default(),
                plans: packs,
                scopes: Arc::new(scopes),
                language: lock.policy.language,
                leaves,
                files,
                times,
                routes,
            },
        })
    }
}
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
