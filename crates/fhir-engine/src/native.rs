//! Native facade over the same verified composer, mount and validator as ABI 3.
//! A session lives entirely on its opening thread. Hosts may share encoded bytes.
#[cfg(feature = "seekable")]
use super::graph;
use super::{ComposeState, Stage, descriptor, finish};
use crate::EngineState;
pub use crate::disk::DiskStore;
#[cfg(feature = "seekable")]
pub use crate::host::NativeHost;
#[cfg(feature = "seekable")]
use crate::{host, verified};
pub use fhirsmith_next::TxError;
use pack_compose::{COMPOSER_REVISION, ComposeStep, ComposerSession};
pub use pack_compose::{ClockPolicy, ComposeRequest, EditionSelection};
use pack_trust::{self as trust, TrustStore};
pub use pack_trust::{
    LeafDescriptor, PackExportEnvelope, PackLock, RegistryHeadPayload, RegistrySnapshot,
};
use serde_json::Value;
use std::{
    sync::{
        Arc, OnceLock,
        atomic::{AtomicBool, AtomicU32, Ordering},
    },
    time::Duration,
};

/// Freeze the process-wide validator clock before starting workers. Idempotent.
pub fn set_clock(unix_seconds: u64) -> Result<(), String> {
    static CLOCK: OnceLock<u64> = OnceLock::new();
    if unix_seconds == 0 {
        return Err("fixed clock must be nonzero".into());
    }
    let epoch = CLOCK.get_or_init(|| {
        fhir_validator::clock::set(unix_seconds);
        unix_seconds
    });
    if *epoch != unix_seconds {
        return Err("process validation clock already fixed".into());
    }
    Ok(())
}
pub fn next_handle() -> Result<u32, String> {
    static NEXT: AtomicU32 = AtomicU32::new(1);
    NEXT.try_update(Ordering::Relaxed, Ordering::Relaxed, |n| n.checked_add(1))
        .map_err(|_| "pack handle space exhausted".into())
}

/// Only a verified head can authorize a live registry. The host persists the
/// rollback watermark and rejects equal-sequence forks before accepting it.
pub struct VerifiedHead {
    payload: RegistryHeadPayload,
    trust: TrustStore,
}
impl VerifiedHead {
    pub fn payload(&self) -> &RegistryHeadPayload {
        &self.payload
    }
}
pub fn verify_registry_head(
    bytes: &[u8],
    trust_bytes: &[u8],
    channel: &str,
    min_sequence: u64,
    now_epoch: u64,
) -> Result<VerifiedHead, String> {
    trust::validate_strict_json(trust_bytes, 1 << 20, true).map_err(|e| e.to_string())?;
    let trust: TrustStore = serde_json::from_slice(trust_bytes).map_err(|e| e.to_string())?;
    if trust.pinned_engine_sha.is_none() {
        return Err("missing engine pin".into());
    }
    let payload = trust::verify_registry_head_bytes(
        bytes,
        &trust,
        &trust::RegistryHeadVerifyOptions {
            expected_channel: Some(channel.into()),
            min_sequence: Some(min_sequence),
            now_epoch: Some(now_epoch),
            check_engine_sha: true,
        },
    )
    .map_err(|e| e.to_string())?;
    if payload.composer_revision != COMPOSER_REVISION || payload.minimum_host_revision > 1 {
        return Err("unsupported registry revision".into());
    }
    Ok(VerifiedHead { payload, trust })
}
pub struct VerifiedRegistry {
    head: RegistryHeadPayload,
    snapshot: RegistrySnapshot,
    releases: Vec<String>,
    signer: String,
}
impl VerifiedRegistry {
    pub fn head(&self) -> &RegistryHeadPayload {
        &self.head
    }
    pub fn snapshot(&self) -> &RegistrySnapshot {
        &self.snapshot
    }
}
pub fn verify_registry_snapshot(
    head: &VerifiedHead,
    bytes: &[u8],
    signature: &[u8],
) -> Result<VerifiedRegistry, String> {
    let snapshot = trust::verify_registry_snapshot_bytes(
        bytes,
        signature,
        &head.payload.snapshot_sha,
        &head.trust,
    )
    .map_err(|e| e.to_string())?;
    if snapshot.composer_revision != COMPOSER_REVISION {
        return Err("unsupported composer revision".into());
    }
    Ok(VerifiedRegistry {
        head: head.payload.clone(),
        snapshot,
        releases: trust::verify::snapshot_release_scope(&head.trust, signature)
            .map_err(|e| e.to_string())?,
        signer: trust::hex_encode(&trust::parse_sig_key_id(signature).map_err(|e| e.to_string())?),
    })
}

pub struct PlanResult {
    pub lock: PackLock,
    pub lock_json: String,
    pub lock_sha: String,
    pub export_envelope: PackExportEnvelope,
}
pub struct ValidateResult {
    pub outcome_json: String,
    pub valid: bool,
    pub complete: bool,
    pub coverage: Value,
}

#[cfg(feature = "seekable")]
type Bind<'a> = dyn FnMut(u32, &LeafDescriptor) -> Result<(), String> + 'a;

enum Backend<'a> {
    Disk(&'a DiskStore),
    #[cfg(feature = "seekable")]
    Seekable(&'a mut host::Guard, &'a mut Bind<'a>),
}
impl Backend<'_> {
    #[cfg(feature = "seekable")]
    fn bind(&mut self, d: &LeafDescriptor, raw: &[u8]) -> super::Result<u32> {
        let Self::Seekable(guard, bind) = self else {
            return Err("expected seekable backend".into());
        };
        let h = guard.allocate()?;
        verified::bind(h, raw)?;
        bind(h, d)?;
        Ok(h)
    }
}
/// Local inputs are explicitly distinct from verified registry evidence.
pub struct ProjectIndex<'a> {
    pub base: Option<&'a VerifiedRegistry>,
    pub snapshot: &'a RegistrySnapshot,
    pub archival: bool,
}
impl<'a> From<&'a VerifiedRegistry> for ProjectIndex<'a> {
    fn from(r: &'a VerifiedRegistry) -> Self {
        Self {
            base: Some(r),
            snapshot: r.snapshot(),
            archival: false,
        }
    }
}
fn compose(
    input: ProjectIndex<'_>,
    request: ComposeRequest,
    #[allow(unused_mut)] mut backend: Backend<'_>,
    mount: bool,
) -> super::Result<(PlanResult, Option<EngineState>)> {
    let snap = input.snapshot;
    let artifact = |sha: &str| snap.artifacts.get(sha).ok_or("missing descriptor");
    if let Some(r) = input.base {
        trust::verify::check_release_scope(&r.releases, &request.release)?;
    }
    let signed = input.base.filter(|r| std::ptr::eq(r.snapshot(), snap));
    let snapshot_sha = match signed {
        Some(r) => r.head.snapshot_sha.clone(),
        None => trust::sha256_hex(&serde_json::to_vec(snap)?),
    };
    let engine_sha = input
        .base
        .map(|r| r.head.engine_sha.clone())
        .unwrap_or_else(|| trust::sha256_hex(b"native-local/1"));
    let (session, mut step) = if input.archival {
        if signed.is_none() {
            return Err("archive requires unmodified signed snapshot".into());
        }
        crate::archive::begin(
            snap.clone(),
            snapshot_sha.clone(),
            engine_sha.clone(),
            request,
        )?
    } else {
        ComposerSession::begin(
            snap.clone(),
            snapshot_sha.clone(),
            engine_sha.clone(),
            request,
        )?
    };
    let mut state = ComposeState {
        session,
        editions: snap.editions.clone(),
        descriptors: Default::default(),
        signer: String::new(),
        #[cfg(feature = "seekable")]
        engine: engine_sha,
        #[cfg(feature = "seekable")]
        snapshot: snapshot_sha,
    };
    let mut opened = std::collections::HashMap::new();
    loop {
        match step {
            ComposeStep::NeedDescriptors(ids) => {
                step = ComposeStep::Ready;
                for id in ids {
                    state.signer = input
                        .base
                        .filter(|r| r.snapshot.artifacts.contains_key(&id))
                        .map(|r| r.signer.clone())
                        .unwrap_or_default();
                    step = descriptor(&mut state, &id, &serde_json::to_vec(artifact(&id)?)?)?;
                }
            }
            ComposeStep::NeedGraphs(needs) => {
                step = ComposeStep::Ready;
                for need in needs {
                    let rec = state
                        .descriptors
                        .get(&need.desc_sha)
                        .ok_or("unverified graph")?;
                    let d = artifact(&need.desc_sha)?;
                    if rec.file != need.file_sha || rec.edition {
                        return Err("wrong graph file".into());
                    }
                    step = match backend {
                        Backend::Disk(store) => {
                            let data = store.open(d)?;
                            let pack_compose::meta::Projection::Package(meta) = &data.1 else {
                                return Err("package required".into());
                            };
                            let graph = meta.graph()?;
                            opened.insert(need.desc_sha, data);
                            state.session.provide_graph(&need.file_sha, graph)?
                        }
                        #[cfg(feature = "seekable")]
                        Backend::Seekable(..) => {
                            let h = backend.bind(d, &rec.raw)?;
                            graph(&mut state, &need.file_sha, h)?
                        }
                    };
                }
            }
            ComposeStep::Ready => break,
        }
    }
    let (directory, out) = finish(state.session, &state.editions)?;
    let plan = PlanResult {
        lock: out.lock,
        lock_json: out.lock_json,
        lock_sha: out.lock_sha,
        export_envelope: serde_json::from_str(&out.export_envelope_json)?,
    };
    if !mount {
        return Ok((plan, None));
    }
    // Only the locally produced lock can reach Stage. Leases move exactly once.
    let mut stage = Stage::from_lock(plan.lock.clone())?;
    stage.directory = directory;
    for slot in &plan.lock.slots {
        let rec = state
            .descriptors
            .remove(&slot.descriptor_sha)
            .ok_or("unknown slot")?;
        if slot.signer_key_id != rec.signer {
            return Err("slot signer mismatch".into());
        }
        let d = artifact(&slot.descriptor_sha)?;
        match backend {
            Backend::Disk(store) => {
                let (path, meta) = match opened.remove(&slot.descriptor_sha) {
                    Some(pair) => pair,
                    None => store.open(d)?,
                };
                stage.disk(slot.slot, d.clone(), path, meta)?;
            }
            #[cfg(feature = "seekable")]
            Backend::Seekable(..) => {
                let h = match &rec.lease {
                    Some(l) => l.0,
                    None => backend.bind(d, &rec.raw)?,
                };
                stage.add(slot.slot, h, rec.len, &rec.raw, rec.lease)?;
            }
        }
    }
    let engine = stage.commit()?;
    engine.check()?;
    Ok((plan, Some(engine)))
}

/// Field order is significant. Rust drops validation, TX, then mounted readers
/// and leases inside EngineState before Guard clears pending files, LRU and host.
pub struct Session {
    engine: EngineState,
    plan: Arc<PlanResult>,
    #[cfg(feature = "seekable")]
    _guard: Option<host::Guard>,
}
impl Session {
    #[cfg(feature = "seekable")]
    pub fn project_plan(
        input: ProjectIndex<'_>,
        request: ComposeRequest,
        host: Arc<dyn NativeHost>,
        mut bind: impl FnMut(u32, &LeafDescriptor) -> Result<(), String>,
    ) -> Result<PlanResult, String> {
        let mut guard = host::install(host)?;
        compose(
            input,
            request,
            Backend::Seekable(&mut guard, &mut bind),
            false,
        )
        .map(|x| x.0)
        .map_err(|e| e.to_string())
    }
    pub fn project_disk(
        store: &DiskStore,
        input: ProjectIndex<'_>,
        request: ComposeRequest,
    ) -> Result<Self, String> {
        let ClockPolicy::Fixed { epoch } = request.clock else {
            return Err("fixed clock required".into());
        };
        set_clock(epoch)?;
        let (plan, engine) =
            compose(input, request, Backend::Disk(store), true).map_err(|e| e.to_string())?;
        Ok(Self {
            engine: engine.ok_or("mount failed")?,
            plan: Arc::new(plan),
            #[cfg(feature = "seekable")]
            _guard: None,
        })
    }
    pub fn plan_result(&self) -> &PlanResult {
        &self.plan
    }
    /// Mount from a verified registry and hydrated files alone. No host installation.
    pub fn open_disk(
        store: &DiskStore,
        reg: &VerifiedRegistry,
        request: ComposeRequest,
    ) -> Result<Self, String> {
        Self::project_disk(store, reg.into(), request)
    }
    #[cfg(feature = "seekable")]
    pub fn plan(
        host: Arc<dyn NativeHost>,
        reg: &VerifiedRegistry,
        request: ComposeRequest,
        bind_file: impl FnMut(u32, &LeafDescriptor) -> Result<(), String>,
    ) -> Result<PlanResult, String> {
        Self::project_plan(reg.into(), request, host, bind_file)
    }
    #[cfg(feature = "seekable")]
    pub fn open(
        host: Arc<dyn NativeHost>,
        reg: &VerifiedRegistry,
        request: ComposeRequest,
        mut bind_file: impl FnMut(u32, &LeafDescriptor) -> Result<(), String>,
    ) -> Result<Self, String> {
        let mut guard = host::install(host)?;
        let ClockPolicy::Fixed { epoch } = request.clock else {
            return Err("freeze the validation clock before opening workers".into());
        };
        set_clock(epoch)?;
        let (plan, engine) = compose(
            reg.into(),
            request,
            Backend::Seekable(&mut guard, &mut bind_file),
            true,
        )
        .map_err(|e| e.to_string())?;
        Ok(Self {
            engine: engine.ok_or("mount failed")?,
            plan: Arc::new(plan),
            _guard: Some(guard),
        })
    }
    pub fn lock(&self) -> &PackLock {
        &self.plan.lock
    }
    pub fn lock_json(&self) -> &str {
        &self.plan.lock_json
    }
    pub fn lock_sha(&self) -> &str {
        &self.plan.lock_sha
    }
    pub fn release(&self) -> &str {
        &self.lock().release
    }
    pub fn language(&self) -> &str {
        &self.engine.language
    }
    pub fn validate(&mut self, bytes: &[u8], profiles: &[&str]) -> Result<ValidateResult, String> {
        let outcome_json = self.engine.validate(bytes, profiles)?;
        let outcome: Value = serde_json::from_str(&outcome_json).map_err(|e| e.to_string())?;
        let valid = !outcome["issue"]
            .as_array()
            .into_iter()
            .flatten()
            .any(|i| matches!(i["severity"].as_str(), Some("fatal" | "error")));
        let coverage = self.coverage();
        Ok(ValidateResult {
            outcome_json,
            valid,
            complete: coverage["complete"] == true,
            coverage,
        })
    }
    /// Versioned systems and ValueSets use canonical|version.
    pub fn validate_code(
        &self,
        vs: Option<&str>,
        system: &str,
        code: &str,
        display: Option<&str>,
        language: Option<&str>,
    ) -> Result<Value, String> {
        self.check()?;
        self.engine.tx_server.reset();
        let answer = self
            .engine
            .tx_server
            .direct_with_language(vs, system, code, display, language);
        self.check()?;
        Ok(answer)
    }
    pub fn execute_tx(
        &self,
        kind: &str,
        op: &str,
        params: Value,
        cancel: Arc<AtomicBool>,
        timeout: Duration,
    ) -> Result<Value, TxError> {
        let check = || self.check().map_err(|e| TxError::new(500, "exception", e));
        check()?;
        let answer = self
            .engine
            .tx_server
            .execute_tx(kind, op, params, cancel, timeout);
        check()?;
        answer
    }
    pub fn coverage(&self) -> Value {
        self.engine.tx_server.coverage()
    }
    pub fn check(&self) -> Result<(), String> {
        self.engine.check()
    }
    pub fn stats(&self) -> Value {
        let mut stats = serde_json::json!({"initialized":true,"txEngine":"fhirsmith-next","lookups":self.engine.tx_server.lookups.load(Ordering::Relaxed)});
        self.engine.mounted.report(&mut stats);
        stats
    }
    pub fn close(self) {
        drop(self)
    }
}

/// CapabilityStatement source for the CLI. Operation names omit the FHIR '$'.
pub const TX_OPERATIONS: &[(&str, &str)] = &[
    ("ValueSet", "validate-code"),
    ("ValueSet", "expand"),
    ("CodeSystem", "validate-code"),
    ("CodeSystem", "lookup"),
    ("CodeSystem", "subsumes"),
];

/// Shared disk data. No host lease or Validator can enter a generation.
pub struct Generation {
    plan: Arc<PlanResult>,
    mounted: Arc<crate::mount::Mounted>,
    policy: Arc<crate::tx_server::TxPolicy>,
}
impl Generation {
    pub fn from_disk(session: Session) -> Result<Arc<Self>, String> {
        fn shared<T: Send + Sync>() {}
        shared::<Self>();
        #[cfg(feature = "seekable")]
        if session._guard.is_some() || !session.engine._leases.is_empty() {
            return Err("disk session required".into());
        }
        Ok(Arc::new(Self {
            plan: session.plan,
            mounted: session.engine.mounted,
            policy: session.engine.tx_server.policy.clone(),
        }))
    }
    pub fn plan(&self) -> &PlanResult {
        &self.plan
    }
    pub fn catalog(&self) -> Arc<fhirsmith_next::Catalog> {
        self.policy.catalog.clone()
    }
    pub fn worker(&self, language: &str) -> Session {
        Session {
            plan: self.plan.clone(),
            engine: EngineState {
                validation: Default::default(),
                language: language.to_owned(),
                tx_server: Arc::new(crate::tx_server::TxServer::new(self.policy.clone())),
                mounted: self.mounted.clone(),
                #[cfg(feature = "seekable")]
                _leases: vec![],
            },
            #[cfg(feature = "seekable")]
            _guard: None,
        }
    }
}

impl fhirsmith_next::http::ValidationWorker for Session {
    fn validate(
        &mut self,
        bytes: &[u8],
        profiles: &[String],
        deadline: std::time::Instant,
        cancel: Arc<AtomicBool>,
    ) -> Result<fhirsmith_next::http::ValidationReply, String> {
        let refs = profiles.iter().map(String::as_str).collect::<Vec<_>>();
        *self.engine.tx_server.control.lock().unwrap() = Some((deadline, cancel.clone()));
        let answer =
            fhir_validator::budget::controlled(deadline, cancel, || self.validate(bytes, &refs));
        self.engine.tx_server.control.lock().unwrap().take();
        let v = answer.map_err(|_| "validation cancelled or expired")??;
        Ok(fhirsmith_next::http::ValidationReply {
            valid: v.valid,
            complete: v.complete,
            outcome_json: v.outcome_json,
        })
    }
}
