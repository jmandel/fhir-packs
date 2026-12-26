pub mod intent;
mod local;
pub mod registry;
pub mod store;
pub mod targets;
pub mod transport;
pub mod trust;
use fhir_engine::native::{
    ClockPolicy, ComposeRequest, DiskStore, EditionSelection, Generation, PlanResult, ProjectIndex,
    Session, VerifiedRegistry, verify_registry_head, verify_registry_snapshot,
};
use intent::Intent;
use pack_compose::COMPOSER_REVISION;
use pack_trust::*;
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::{Path, PathBuf},
    sync::Arc,
    time::{SystemTime, UNIX_EPOCH},
};
use store::PackStore;
use transport::SqzTransport;
type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;
fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}
fn check_sha(s: &str) -> Result<()> {
    if !is_lowercase_hex(s, 32) {
        return Err("invalid SHA-256".into());
    }
    Ok(())
}
fn check_pin(s: &str, pin: &Option<String>) -> Result<()> {
    if pin.as_ref().is_some_and(|v| v != s) {
        return Err("source digest mismatch".into());
    }
    Ok(())
}
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Local {
    kind: String,
    sha256: String,
    tree_sha: Option<String>,
    descriptor: LeafDescriptor,
    deps: Vec<[String; 2]>,
}
#[derive(Serialize, Deserialize, PartialEq)]
#[serde(tag = "kind", rename_all = "lowercase", deny_unknown_fields)]
enum Composition {
    Registry { export: PackExportEnvelope },
    Local { graph: PackLock },
}
#[derive(Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ProjectSlot {
    slot: u32,
    package: String,
    descriptor_sha: String,
    meta_sha256: String,
}
#[derive(Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Lock {
    // Outside the signed composite. Older locks lack this diagnostic index.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    slots: Option<Vec<ProjectSlot>>,
    schema: String,
    intent_sha: String,
    composer_revision: u32,
    recipe: String,
    head_sha: Option<String>,
    signed_head: Option<String>,
    objects: BTreeMap<String, Local>,
    request: ComposeRequest,
    lock_sha: String,
    composition: Composition,
}
impl Lock {
    fn graph(&self) -> &PackLock {
        match &self.composition {
            Composition::Registry { export } => &export.lock,
            Composition::Local { graph } => graph,
        }
    }
}
pub struct Project {
    pub intent: Intent,
    base: PathBuf,
    tr: Arc<SqzTransport>,
    trust: Vec<u8>,
    pub archival: bool,
}
struct Index {
    signed: Option<Arc<VerifiedRegistry>>,
    mixed: Option<RegistrySnapshot>,
    head: Option<String>,
    signed_head: Option<String>,
}
impl Index {
    fn input(&self, archival: bool) -> ProjectIndex<'_> {
        ProjectIndex {
            base: self.signed.as_deref(),
            snapshot: self
                .mixed
                .as_ref()
                .unwrap_or_else(|| self.signed.as_ref().unwrap().snapshot()),
            archival,
        }
    }
    fn desc(&self, id: &str) -> Result<&LeafDescriptor> {
        self.input(false)
            .snapshot
            .artifacts
            .get(id)
            .ok_or_else(|| format!("unknown descriptor {id}").into())
    }
}
impl Project {
    pub fn read(
        path: &Path,
        cache: Option<&Path>,
        trust: Vec<u8>,
        offline: bool,
        archival: bool,
    ) -> Result<Self> {
        let path = if path.is_dir() {
            path.join("fhir.toml")
        } else if matches!(
            path.file_name().and_then(|s| s.to_str()),
            Some("fhir.toml" | "fhir.lock")
        ) {
            path.with_file_name("fhir.toml")
        } else {
            return Err(format!(
                "expected a project directory, fhir.toml or fhir.lock at {}",
                path.display()
            )
            .into());
        };
        if !path.try_exists()? {
            return Err(format!("no fhir.toml found in {}. Run inside a project or pass a target (e.g. 'fhirpack validate hl7.fhir.r4.core#4.0.1 <file>')",std::path::absolute(&path)?.parent().unwrap().display()).into());
        }
        let intent = Intent::read(&path)?;
        let base = path.parent().unwrap().to_owned();
        let store = PackStore::resolve(Some(cache.unwrap_or(&base.join(".fhir"))))?;
        let tr = Arc::new(if offline || archival {
            SqzTransport::offline(store)
        } else {
            SqzTransport::online(store, &intent.sources.packs)
        });
        Ok(Self {
            intent,
            base,
            tr,
            trust,
            archival,
        })
    }
    fn disk(&self, verify_db: bool) -> DiskStore {
        DiskStore::new(self.tr.store().root.join("db")).verify_db(verify_db)
    }
    fn lock(&self) -> Result<Lock> {
        let path = std::path::absolute(self.base.join("fhir.lock"))?;
        let bytes = fs::read(&path).map_err(|e| {
            if e.kind() == std::io::ErrorKind::NotFound {
                format!(
                    "fhir.lock not found at {}. Run 'fhirpack sync' first",
                    path.display()
                )
            } else {
                format!("{}: {e}", path.display())
            }
        })?;
        validate_strict_json(&bytes, 128 << 20, true)?;
        let lock: Lock = serde_json::from_slice(&bytes)?;
        if lock.schema != "fhir-project/1"
            || lock.intent_sha != self.intent.digest()?
            || lock.recipe != pack_builder::leaf::builder_sha_hex()
            || lock.composer_revision != COMPOSER_REVISION
        {
            return Err("project intent or recipe drift, run resolve".into());
        }
        if self.request(Some(&lock))? != lock.request {
            return Err("request drift".into());
        }
        Ok(lock)
    }
    fn request(&self, prev: Option<&Lock>) -> Result<ComposeRequest> {
        let clock = match prev {
            Some(lock) => match lock.request.clock {
                ClockPolicy::Fixed { epoch } => epoch,
                _ => return Err("expected fixed clock".into()),
            },
            None => now(),
        };
        let names = self.intent.editions.keys().cloned().collect::<Vec<_>>();
        Ok(ComposeRequest {
            roots: self.intent.roots.clone(),
            release: self.intent.release.clone(),
            editions: if names.is_empty() {
                EditionSelection::default()
            } else {
                EditionSelection {
                    mode: "explicit".into(),
                    r#use: names,
                }
            },
            language: self.intent.language.clone(),
            clock: ClockPolicy::Fixed {
                epoch: self.intent.clock.unwrap_or(clock),
            },
            allow_ci: false,
        })
    }
    fn pinned(&self, sha: &str, raw: &str) -> Result<Arc<VerifiedRegistry>> {
        check_sha(sha)?;
        let store = self.tr.store();
        let head = raw.as_bytes();
        if sha256_hex(&head) != sha {
            return Err("head digest mismatch".into());
        }
        let stamp = if self.archival {
            let trust: TrustStore = serde_json::from_slice(&self.trust)?;
            let h = pack_trust::verify_registry_head_bytes(
                &head,
                &trust,
                &RegistryHeadVerifyOptions {
                    now_epoch: None,
                    check_engine_sha: true,
                    ..Default::default()
                },
            )?;
            if h.issued_at > now() {
                return Err("future archival evidence".into());
            }
            eprintln!(
                "archival replay: signed evidence age {} seconds",
                now() - h.issued_at
            );
            h.issued_at
        } else {
            now()
        };
        let h = verify_registry_head(&head, &self.trust, trust::DEFAULT_CHANNEL, 0, stamp)?;
        let payload = h.payload();
        if !self.archival {
            store.check_and_record_sequence(
                &trust::trust_domain_id(&self.trust),
                &payload.channel,
                &payload.trust_epoch,
                payload.sequence,
                sha,
                !self.tr.is_offline(),
            )?;
        }
        let snap = &payload.snapshot_sha;
        let read = |path: PathBuf, suffix: &str| -> Result<Vec<u8>> {
            if path.exists() || self.tr.is_offline() {
                return Ok(fs::read(path)?);
            }
            Ok(self
                .tr
                .fetch_metadata(&format!("registry/{snap}.json{suffix}"), suffix.is_empty())?)
        };
        let bytes = read(store.snapshot_path(snap), "")?;
        let sig = read(store.snapshot_sig_path(snap), ".sig")?;
        let verified = verify_registry_snapshot(&h, &bytes, &sig)?;
        if !self.tr.is_offline() {
            store.write_atomic(&store.snapshot_path(snap), &bytes)?;
            store.write_atomic(&store.snapshot_sig_path(snap), &sig)?;
        }
        Ok(Arc::new(verified))
    }
    fn index(&self, objects: &BTreeMap<String, Local>, prev: Option<&Lock>) -> Result<Index> {
        let local_only = |coord: &str| objects.contains_key(coord);
        let requires = self.intent.roots.iter().any(|k| !local_only(k))
            || self.intent.editions.keys().any(|k| !local_only(k))
            || objects
                .values()
                .any(|o| o.deps.iter().any(|[k, v]| !local_only(&format!("{k}#{v}"))));
        let (signed, head, signed_head) = if requires {
            if self.intent.sources.default == "local"
                && self
                    .intent
                    .packages
                    .values()
                    .all(|p| p.source.as_deref() != Some("packs"))
                && self.intent.editions.values().all(|e| e.path.is_some())
            {
                return Err("unresolved local dependency".into());
            }
            if let Some(l) = prev {
                let sha = l.head_sha.as_deref().ok_or("missing signed evidence")?;
                (
                    Some(self.pinned(sha, l.signed_head.as_deref().ok_or("missing signed head")?)?),
                    Some(sha.to_owned()),
                    l.signed_head.clone(),
                )
            } else {
                let loaded =
                    registry::load_verified_registry(&self.tr, self.trust.clone(), None, true)?;
                let sha = sha256_hex(&loaded.head_bytes);
                (
                    Some(loaded.verified),
                    Some(sha),
                    Some(String::from_utf8(loaded.head_bytes)?),
                )
            }
        } else {
            (None, None, None)
        };
        let mut mixed = None;
        if !objects.is_empty() {
            let mut snap = signed
                .as_ref()
                .map(|s| s.snapshot().clone())
                .unwrap_or_else(|| RegistrySnapshot {
                    schema: SCHEMA_REGISTRY_SNAPSHOT.into(),
                    snapshot_revision: 2,
                    composer_revision: COMPOSER_REVISION,
                    generated_at: 0,
                    artifacts: Default::default(),
                    ambient_tx: None,
                    pkg_ids: vec![],
                    versions: vec![],
                    packages: vec![],
                    editions: vec![],
                    presets: vec![],
                });
            for (key, obj) in objects {
                let d = &obj.descriptor;
                check_sha(&obj.sha256)?;
                check_sha(&d.file_sha)?;
                let raw = serde_json::to_vec(d)?;
                parse_strict_descriptor(&raw)?;
                let sha = sha256_hex(&raw);
                if d.release != self.intent.release {
                    return Err("local release mismatch".into());
                }
                if d.format == FORMAT_TX_EDITION {
                    let spec = self.intent.editions.get(key).ok_or("unrequested edition")?;
                    if spec.path.is_none() && spec.source.as_deref().unwrap_or("packs") == "packs" {
                        return Err("unsigned edition substitution".into());
                    }
                    check_pin(&obj.sha256, &spec.sha256)?;
                    snap.editions.retain(|e| e.key != *key);
                    snap.editions.push(RegistryEditionRow {
                        key: key.clone(),
                        edition_id: key.clone(),
                        system: d.identity[0].clone(),
                        version: d.identity[1].clone(),
                        release: d.release.clone(),
                        desc_sha: sha.clone(),
                        file_sha: d.file_sha.clone(),
                        file_size: d.bytes,
                        chunk_bytes: 131072,
                        availability: "available".into(),
                        default_rank: None,
                        aliases: vec![],
                    });
                } else {
                    if key != &d.identity.join("#") || !self.local_package(key) {
                        return Err(format!("undeclared local override {key}").into());
                    }
                    if let Some(spec) = self.intent.packages.get(key) {
                        check_pin(&obj.sha256, &spec.sha256)?
                    }
                    let id = &d.identity[0];
                    let idx = snap
                        .pkg_ids
                        .iter()
                        .position(|x| x == id)
                        .unwrap_or_else(|| {
                            snap.pkg_ids.push(id.clone());
                            snap.pkg_ids.len() - 1
                        }) as u32;
                    if snap.versions.iter().any(|v| {
                        v.id_idx == idx && v.version == d.identity[1] && v.release == d.release
                    }) {
                        return Err(format!("conflicting coordinate {key}").into());
                    }
                    snap.versions.push(RegistryVersionRow {
                        id_idx: idx,
                        version: d.identity[1].clone(),
                        channel: "stable".into(),
                        build_id: None,
                        release: d.release.clone(),
                        status: "ok".into(),
                        desc_sha: Some(sha.clone()),
                        file_sha: Some(d.file_sha.clone()),
                        file_size: Some(d.bytes),
                        compose_graph_spans: vec![],
                        deps: obj.deps.clone(),
                        external_systems: vec![],
                        edition_families_mask: 0,
                        published_at: None,
                        failure_reason: None,
                        ready: None,
                        unresolvable_reason: None,
                    });
                }
                snap.artifacts.insert(sha, d.clone());
            }
            mixed = Some(snap)
        }
        let index = Index {
            signed,
            mixed,
            signed_head,
            head,
        };
        let snap = index.input(false).snapshot;
        for (name, spec) in &self.intent.editions {
            let row = snap
                .editions
                .iter()
                .find(|e| e.key == *name || e.aliases.contains(name))
                .ok_or_else(|| format!("unknown edition {name}"))?;
            if spec.version.as_ref().is_some_and(|v| *v != row.version) {
                return Err(format!("edition version mismatch {name}").into());
            }
            check_pin(&row.file_sha, &spec.sha256)?;
        }
        for (key, spec) in &self.intent.packages {
            if !self.local_package(key)
                && let Some(hash) = &spec.sha256
                && !snap
                    .artifacts
                    .values()
                    .any(|d| d.identity.join("#") == *key && d.file_sha == *hash)
            {
                return Err(format!("missing package digest {key}").into());
            }
        }
        Ok(index)
    }
    fn local_package(&self, key: &str) -> bool {
        let spec = self.intent.packages.get(key);
        spec.is_some_and(|p| p.path.is_some() || p.archive.is_some())
            || spec
                .and_then(|p| p.source.as_deref())
                .unwrap_or(&self.intent.sources.default)
                == "npm"
    }
    fn objects(&self) -> Result<BTreeMap<String, Local>> {
        let mut objects = BTreeMap::new();
        let mut todo = self.intent.roots.clone();
        todo.extend(self.intent.packages.keys().cloned());
        while let Some(key) = todo.pop() {
            if objects.contains_key(&key) || !self.local_package(&key) {
                continue;
            }
            if objects.len() >= pack_compose::MAX_COMPOSE_SLOTS as usize {
                return Err("too many package dependencies".into());
            }
            let o = local::build(self, &key, self.intent.packages.get(&key), None)?;
            todo.extend(o.deps.iter().map(|[k, v]| format!("{k}#{v}")));
            objects.insert(key, o);
        }
        for (k, e) in &self.intent.editions {
            if e.path.is_some() || e.source.as_deref().unwrap_or("packs") != "packs" {
                objects.insert(k.clone(), local::build(self, k, None, Some(e))?);
            }
        }
        Ok(objects)
    }
    fn make(
        &self,
        index: &Index,
        objects: BTreeMap<String, Local>,
        request: ComposeRequest,
        plan: &PlanResult,
    ) -> Result<Lock> {
        let composition = if objects.is_empty() {
            Composition::Registry {
                export: plan.export_envelope.clone(),
            }
        } else {
            Composition::Local {
                graph: plan.lock.clone(),
            }
        };
        Ok(Lock {
            slots: None,
            schema: "fhir-project/1".into(),
            intent_sha: self.intent.digest()?,
            composer_revision: COMPOSER_REVISION,
            recipe: pack_builder::leaf::builder_sha_hex(),
            head_sha: index.head.clone(),
            signed_head: index.signed_head.clone(),
            objects,
            request,
            lock_sha: plan.lock_sha.clone(),
            composition,
        })
    }
    pub fn resolve(&self, hydrate: bool) -> Result<String> {
        if self.archival {
            return Err("archival replay requires an existing lock".into());
        }
        let request = self.request(None)?;
        let objects = self.objects()?;
        let index = self.index(&objects, None)?;
        let plan = Session::project_plan(
            index.input(false),
            request.clone(),
            self.tr.clone(),
            |h, d| self.tr.bind(h, d),
        )?;
        let mut lock = self.make(&index, objects, request, &plan)?;
        lock.slots = Some(self.slot_index(&index, &lock)?);
        if hydrate {
            self.install(&index, &lock)?;
            self.open_checked(index, &lock, true)?;
        }
        self.tr.store().write_atomic(
            &self.base.join("fhir.lock"),
            &serde_json::to_vec_pretty(&lock)?,
        )?;
        Ok(lock.lock_sha)
    }
    fn install(&self, index: &Index, l: &Lock) -> Result<()> {
        let mut done = BTreeSet::new();
        for slot in &l.graph().slots {
            let d = index.desc(&slot.descriptor_sha)?;
            if !done.insert(slot.descriptor_sha.clone()) || self.disk(true).installed(d) {
                continue;
            }
            let info = d.sqz.as_ref().ok_or("missing sqz")?;
            if index
                .signed
                .as_ref()
                .is_some_and(|s| s.snapshot().artifacts.contains_key(&slot.descriptor_sha))
            {
                self.tr.download_full_sqz(&info.sha256, info.sqz_bytes)?;
            } else if !self.tr.store().has_full_sqz(&info.sha256, info.sqz_bytes) {
                let (k, o) = l
                    .objects
                    .iter()
                    .find(|(_, o)| o.descriptor == *d)
                    .ok_or("unknown local input")?;
                let rebuilt = local::build(
                    self,
                    k,
                    self.intent.packages.get(k),
                    self.intent.editions.get(k),
                )?;
                if rebuilt != *o {
                    return Err(format!("source changed {k}").into());
                }
            }
            self.disk(true)
                .hydrate(d, &self.tr.store().sqz_path(&info.sha256))?;
        }
        Ok(())
    }
    fn slot_index(&self, index: &Index, l: &Lock) -> Result<Vec<ProjectSlot>> {
        l.graph().slots.iter().enumerate().map(|(i,s)|{
            let d=index.desc(&s.descriptor_sha)?;
            let package=d.identity.join("#");
            let meta_sha256=if let Some(slots)=&l.slots {
                let info=d.sqz.as_ref().ok_or("missing SQZ")?;
                let path=self.tr.store().root.join("db").join(format!("{}.meta",info.sha256));
                let actual=local::digest(&path).map_err(|e|format!("{package} at {}: {e}",path.display()))?;
                let expected=&slots.get(i).ok_or("missing slot metadata")?.meta_sha256;
                if expected!=&actual {
                    return Err(format!("slot {} {package} at {}: SHA-256 mismatch: expected {expected}, actual {actual}",s.slot,path.display()).into())
                }
                actual
            }else{ self.tr.projection_sha(d)? };
            Ok(ProjectSlot{slot:s.slot,package,descriptor_sha:s.descriptor_sha.clone(),meta_sha256})
        }).collect()
    }
    fn open_checked(&self, index: Index, l: &Lock, verify_db: bool) -> Result<Session> {
        let slots = l
            .slots
            .as_ref()
            .map(|_| self.slot_index(&index, l))
            .transpose()?;
        let s = Session::project_disk(
            &self.disk(verify_db),
            index.input(self.archival),
            l.request.clone(),
        )?;
        let mut expected = self.make(
            &index,
            l.objects.clone(),
            l.request.clone(),
            s.plan_result(),
        )?;
        expected.slots = slots;
        if expected != *l {
            return Err("pinned composition mismatch".into());
        }
        Ok(s)
    }
    pub fn open(&self, hydrate: bool) -> Result<Session> {
        self.open_with_verify(hydrate, true)
    }
    pub fn open_fast(&self) -> Result<Session> {
        self.open_with_verify(false, false)
    }
    pub fn open_with_verify(&self, hydrate: bool, verify_db: bool) -> Result<Session> {
        let lock = self.lock()?;
        let index = self.index(&lock.objects, Some(&lock))?;
        if hydrate {
            // A frozen deployment replays installed data alone. During sync, compare
            // any available developer inputs before reusing a compiled derivative.
            for (key, local) in &lock.objects {
                let origin = self
                    .intent
                    .packages
                    .get(key)
                    .and_then(|p| p.path.as_ref().or(p.archive.as_ref()))
                    .or_else(|| self.intent.editions.get(key).and_then(|e| e.path.as_ref()));
                if let Some(source) = origin {
                    let path = self.base.join(source);
                    if path.try_exists()? {
                        let hash = if local.kind == "directory" {
                            hex_encode(&pack_builder::leaf::hash_directory_tree_v1(
                                &local::package_dir(&path),
                            )?)
                        } else {
                            local::digest(&path)?
                        };
                        if hash != local.sha256 {
                            return Err(format!("source drift for {key}, run sync --update").into());
                        }
                    }
                }
            }
            self.install(&index, &lock)?
        }
        self.open_checked(index, &lock, verify_db)
    }
    pub fn export(&self, dest: &Path) -> Result<serde_json::Value> {
        if dest.exists() {
            return Err("export path already exists".into());
        }
        self.open(false)?;
        let l = self.lock()?;
        let index = self.index(&l.objects, Some(&l))?;
        let temp = tempfile::tempdir_in(
            dest.parent()
                .filter(|s| !s.as_os_str().is_empty())
                .unwrap_or(Path::new(".")),
        )?;
        let out = temp.path();
        let mut bytes = 0;
        for f in ["fhir.toml", "fhir.lock"] {
            bytes += fs::copy(self.base.join(f), out.join(f))?;
        }
        let mut files = BTreeSet::new();
        if l.head_sha.is_some() {
            let sha = &index.signed.as_ref().unwrap().head().snapshot_sha;
            files.insert(format!("registry/{sha}.json"));
            files.insert(format!("registry/{sha}.json.sig"));
        }
        for slot in &l.graph().slots {
            let d = index.desc(&slot.descriptor_sha)?;
            files.insert(format!("db/{}.sqlite", d.file_sha));
            files.insert(format!("db/{}.meta", d.sqz.as_ref().unwrap().sha256));
        }
        let count = files.len() + 2;
        for f in files {
            let path = out.join(".fhir").join(&f);
            fs::create_dir_all(path.parent().unwrap())?;
            bytes += fs::copy(self.tr.store().root.join(f), &path)?;
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                fs::set_permissions(&path, fs::Permissions::from_mode(0o644))?;
            }
        }
        Self::read(out, None, self.trust.clone(), true, self.archival)?.open(false)?;
        fs::rename(out, dest)?;
        Ok(
            serde_json::json!({"ok":true,"dir":dest,"lockSha":l.lock_sha,"files":count,"bytes":bytes}),
        )
    }
}

/// Install an ephemeral command-line target with the same verified disk path.
pub fn ephemeral(
    reg: &VerifiedRegistry,
    tr: Arc<SqzTransport>,
    req: ComposeRequest,
) -> Result<Arc<Generation>> {
    let plan = Session::plan(tr.clone(), reg, req.clone(), |h, d| tr.bind(h, d))?;
    let disk = DiskStore::new(tr.store().root.join("db")).verify_db(false);
    for slot in plan.lock.slots {
        let d = &reg.snapshot().artifacts[&slot.descriptor_sha];
        if disk.installed(d) {
            continue;
        }
        let info = d.sqz.as_ref().unwrap();
        tr.download_full_sqz(&info.sha256, info.sqz_bytes)?;
        disk.hydrate(d, &tr.store().sqz_path(&info.sha256))?;
    }
    Ok(Generation::from_disk(Session::open_disk(&disk, reg, req)?)?)
}
impl Project {
    pub fn has_lock(&self) -> bool {
        self.base.join("fhir.lock").is_file()
    }
}
