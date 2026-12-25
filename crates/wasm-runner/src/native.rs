//! Native facade over the same verified composer, mount and validator as ABI 3.
//! A session lives entirely on its opening thread. Hosts may share encoded bytes.
use super::{ComposeState, descriptor, finish, graph, stage};
pub use crate::host::NativeHost;
use crate::{EngineState, host, verified};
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
    let trust = verified::store(trust_bytes)?;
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

type Bind<'a> = dyn FnMut(u32, &LeafDescriptor) -> Result<(), String> + 'a;

fn compose(
    reg: &VerifiedRegistry,
    request: ComposeRequest,
    guard: &mut host::Guard,
    bind_file: &mut Bind<'_>,
    mount: bool,
) -> super::Result<(PlanResult, Option<EngineState>)> {
    trust::verify::check_release_scope(&reg.releases, &request.release)?;
    let head = &reg.head;
    let snap = &reg.snapshot;
    let artifact = |sha: &str| snap.artifacts.get(sha).ok_or("missing signed descriptor");
    // ComposerSession takes ownership of its working copy. The signed payload
    // is parsed and signature-checked once regardless of worker count.
    let (session, mut step) = ComposerSession::begin(
        snap.clone(),
        head.snapshot_sha.clone(),
        head.engine_sha.clone(),
        request,
    )?;
    let mut state = ComposeState {
        session,
        editions: snap.editions.clone(),
        descriptors: Default::default(),
        signer: reg.signer.clone(),
        engine: head.engine_sha.clone(),
        snapshot: head.snapshot_sha.clone(),
    };
    let mut bind = |sha: &str, raw: &[u8]| -> super::Result<u32> {
        let handle = guard.allocate()?;
        verified::bind(handle, raw)?;
        bind_file(handle, artifact(sha)?)?;
        Ok(handle)
    };
    loop {
        match step {
            ComposeStep::NeedDescriptors(ids) => {
                step = ComposeStep::Ready;
                for id in ids {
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
                    let h = bind(&need.desc_sha, &rec.raw)?;
                    step = graph(&mut state, &need.file_sha, h)?;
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
    let mut bindings = Vec::new();
    for slot in &plan.lock.slots {
        let rec = state
            .descriptors
            .get(&slot.descriptor_sha)
            .ok_or("unknown slot")?;
        if slot.signer_key_id != rec.signer {
            return Err("slot signer mismatch".into());
        }
        let h = match &rec.lease {
            Some(l) => l.0,
            None => bind(&slot.descriptor_sha, &rec.raw)?,
        };
        bindings.push((slot.clone(), h));
    }
    let engine = stage(
        plan.lock_json.as_bytes(),
        directory,
        &mut state.descriptors,
        bindings,
    )?
    .commit()?;
    engine.check()?;
    Ok((plan, Some(engine)))
}

/// Field order is significant. Rust drops validation, TX, then mounted readers
/// and leases inside EngineState before Guard clears pending files, LRU and host.
pub struct Session {
    engine: EngineState,
    plan: PlanResult,
    _guard: host::Guard,
}
impl Session {
    pub fn plan(
        host: Arc<dyn NativeHost>,
        reg: &VerifiedRegistry,
        request: ComposeRequest,
        mut bind_file: impl FnMut(u32, &LeafDescriptor) -> Result<(), String>,
    ) -> Result<PlanResult, String> {
        let mut guard = host::install(host)?;
        compose(reg, request, &mut guard, &mut bind_file, false)
            .map(|p| p.0)
            .map_err(|e| e.to_string())
    }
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
        let (plan, engine) =
            compose(reg, request, &mut guard, &mut bind_file, true).map_err(|e| e.to_string())?;
        Ok(Self {
            engine: engine.ok_or("mount failed")?,
            plan,
            _guard: guard,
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
        &self.lock().policy.language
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
