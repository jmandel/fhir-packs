//! ABI 3 additions. New operations return 1 for success and 0 for error.
//! The host pins the engine bytes and trust store. Never accept a host-supplied
//! graph, or confer local provenance on a legacy mount_begin/commit operation.
use crate::mount::Stage;
#[cfg(feature = "seekable")]
use crate::vfs::Lease;
use pack_compose::{ComposeStep, ComposerSession};
use pack_trust::{self as trust, sha256_hex};
use std::{collections::BTreeMap, error::Error};
type Result<T> = std::result::Result<T, Box<dyn Error>>;
struct Descriptor {
    #[cfg(feature = "seekable")]
    raw: Vec<u8>,
    signer: String,
    file: String,
    #[cfg(feature = "seekable")]
    len: i64,
    edition: bool,
    #[cfg(feature = "seekable")]
    lease: Option<Lease>,
}
type Verified = BTreeMap<String, Descriptor>;
struct ComposeState {
    editions: Vec<trust::RegistryEditionRow>,
    session: ComposerSession,
    descriptors: Verified,
    signer: String,
    #[cfg(feature = "seekable")]
    engine: String,
    #[cfg(feature = "seekable")]
    snapshot: String,
}
#[cfg(feature = "seekable")]
#[cfg(target_arch = "wasm32")]
pub(crate) use abi::wasm_compose_abort;
#[cfg(feature = "seekable")]
mod abi {
    use super::*;
    use crate::{host, set_out, slice_from_raw, verified, vfs};
    use pack_compose::{COMPOSER_REVISION, ComposeRequest};
    use pack_trust::{RegistryHeadPayload, RegistryHeadVerifyOptions};
    use serde::{Deserialize, Serialize};
    use serde_json::json;
    use std::{cell::RefCell, str::from_utf8};
    #[derive(Deserialize, Default)]
    #[serde(default, rename_all = "camelCase", deny_unknown_fields)]
    struct Options {
        #[serde(alias = "expected_channel")]
        expected_channel: Option<String>,
        #[serde(alias = "min_sequence")]
        min_sequence: Option<u64>,
        #[serde(alias = "now_epoch")]
        now_epoch: Option<u64>,
        #[serde(alias = "check_engine_sha")]
        check_engine_sha: Option<bool>,
    }

    struct Registry {
        head: RegistryHeadPayload,
        trust_sha: String,
        now: u64,
    }
    // A separate selection keeps the live rollback watermark intact during replay.
    struct Selection {
        // Move into the first session. Legacy clients may start again with the
        // signed bytes, without retaining a second registry throughout validation.
        parsed: Option<trust::RegistrySnapshot>,
        releases: Vec<String>,
        snapshot_sha: String,
        engine_sha: Option<String>,
        signer: String,
        archival: bool,
    }
    struct Pending {
        directory: crate::loader::Directory,
        token: String,
        lock_sha: String,
        descriptors: Verified,
        engine: String,
        snapshot: String,
    }
    thread_local! {
        static REGISTRY:RefCell<Option<Registry>>=const{RefCell::new(None)};
        static SELECTION:RefCell<Option<Selection>>=const{RefCell::new(None)};
        static COMPOSE:RefCell<Option<ComposeState>>=const{RefCell::new(None)};
        static PENDING_MOUNT:RefCell<Option<Pending>>=const{RefCell::new(None)};
    }

    fn reply<T: Serialize>(f: impl FnOnce() -> Result<T>) -> i32 {
        match f().and_then(|v| Ok(serde_json::to_vec(&v)?)) {
            Ok(bytes) => {
                set_out(bytes);
                1
            }
            Err(e) => {
                crate::set_out_str(json!({"error":e.to_string()}).to_string());
                0
            }
        }
    }
    // Inputs use the same wasm_alloc ownership contract as the other runner exports.
    fn bytes<'a>(p: *const u8, n: usize) -> &'a [u8] {
        unsafe { slice_from_raw(p, n) }
    }
    fn text<'a>(p: *const u8, n: usize) -> Result<&'a str> {
        Ok(from_utf8(bytes(p, n))?)
    }

    #[unsafe(no_mangle)]
    pub extern "C" fn wasm_verify_registry_head(
        p: *const u8,
        n: usize,
        t: *const u8,
        tn: usize,
        o: *const u8,
        on: usize,
    ) -> i32 {
        reply(|| {
            let opts: Options = if on == 0 {
                Options::default()
            } else {
                serde_json::from_slice(bytes(o, on))?
            };
            let raw = bytes(t, tn);
            let store = verified::store(raw)?;
            let now = opts
                .now_epoch
                .unwrap_or_else(|| unsafe { host::now_ms() }.max(0) as u64 / 1000);
            let head = trust::verify_registry_head_bytes(
                bytes(p, n),
                &store,
                &RegistryHeadVerifyOptions {
                    expected_channel: opts.expected_channel,
                    min_sequence: opts.min_sequence,
                    now_epoch: Some(now),
                    check_engine_sha: store.pinned_engine_sha.is_some()
                        || opts.check_engine_sha.unwrap_or(true),
                },
            )?;
            if head.composer_revision != COMPOSER_REVISION {
                return Err("unsupported composer revision".into());
            }
            REGISTRY.with_borrow_mut(|r| -> Result<()> {
                if let Some(old) = r.as_ref()
                    && old.head.channel == head.channel
                    && (head.sequence < old.head.sequence
                        || (head.sequence == old.head.sequence && head != old.head))
                {
                    return Err("registry rollback or sequence fork".into());
                }
                *r = Some(Registry {
                    head: head.clone(),
                    trust_sha: sha256_hex(raw),
                    now,
                });
                Ok(())
            })?;
            SELECTION.set(None);
            COMPOSE.set(None);
            PENDING_MOUNT.set(None);
            Ok(head)
        })
    }
    #[unsafe(no_mangle)]
    pub extern "C" fn wasm_verify_registry_snapshot(
        p: *const u8,
        n: usize,
        s: *const u8,
        sn: usize,
        d: *const u8,
        dn: usize,
        t: *const u8,
        tn: usize,
    ) -> i32 {
        reply(|| {
            SELECTION.set(None);
            COMPOSE.set(None);
            PENDING_MOUNT.set(None);
            let digest = text(d, dn)?;
            let raw = bytes(t, tn);
            let store = verified::store(raw)?;
            let snapshot =
                trust::verify_registry_snapshot_bytes(bytes(p, n), bytes(s, sn), digest, &store)?;
            if snapshot.composer_revision != COMPOSER_REVISION {
                return Err("unsupported snapshot composer revision".into());
            }
            let releases = trust::verify::snapshot_release_scope(&store, bytes(s, sn))?;
            let trust_sha = sha256_hex(raw);
            let (archival, engine_sha, _now) = REGISTRY.with_borrow(|live| -> Result<_> {
                if let Some(r) = live {
                    if r.trust_sha != trust_sha {
                        return Err("snapshot/head trust mismatch".into());
                    }
                    return Ok((
                        r.head.snapshot_sha != digest,
                        Some(r.head.engine_sha.clone()),
                        r.now,
                    ));
                }
                // No signed live head. Never take the engine pin or verification time
                // from the link. Verification alone need not grant permission to mount.
                Ok((
                    true,
                    store.pinned_engine_sha,
                    unsafe { host::now_ms() }.max(0) as u64 / 1000,
                ))
            })?;
            let generated_at = snapshot.generated_at;
            SELECTION.set(Some(Selection {
                parsed: Some(snapshot),
                releases,
                snapshot_sha: digest.into(),
                engine_sha,
                signer: trust::hex_encode(&trust::parse_sig_key_id(bytes(s, sn))?),
                archival,
            }));
            Ok(
                json!({"ok":true,"snapshotSha":digest,"archival":archival,"generatedAt":generated_at}),
            )
        })
    }
    #[unsafe(no_mangle)]
    pub extern "C" fn wasm_compose_begin(
        p: *const u8,
        n: usize,
        d: *const u8,
        dn: usize,
        e: *const u8,
        en: usize,
        q: *const u8,
        qn: usize,
    ) -> i32 {
        begin(Some(bytes(p, n)), d, dn, e, en, q, qn)
    }

    /// Consume the verified selection without copying the entire snapshot back
    /// across the ABI. The digest, engine and signer scope are still checked.
    #[unsafe(no_mangle)]
    pub extern "C" fn wasm_compose_begin_verified(
        d: *const u8,
        dn: usize,
        e: *const u8,
        en: usize,
        q: *const u8,
        qn: usize,
    ) -> i32 {
        begin(None, d, dn, e, en, q, qn)
    }

    fn begin(
        raw: Option<&[u8]>,
        d: *const u8,
        dn: usize,
        e: *const u8,
        en: usize,
        q: *const u8,
        qn: usize,
    ) -> i32 {
        reply(|| {
            let snapshot = text(d, dn)?;
            let engine = text(e, en)?;
            let (signer, archival) = SELECTION.with_borrow(|r| -> Result<_> {
                let r = r.as_ref().ok_or("unverified registry")?;
                if snapshot != r.snapshot_sha
                    || Some(engine) != r.engine_sha.as_deref()
                    || raw.is_some_and(|b| sha256_hex(b) != snapshot)
                {
                    return Err("unverified snapshot or wrong engine pin".into());
                }
                Ok((r.signer.clone(), r.archival))
            })?;
            if COMPOSE.with_borrow(Option::is_some) || PENDING_MOUNT.with_borrow(Option::is_some) {
                return Err("composition in progress; abort it first".into());
            }
            let req = bytes(q, qn);
            trust::validate_strict_json(req, 1 << 20, true)?;
            let req: ComposeRequest = serde_json::from_slice(req)?;
            SELECTION.with_borrow(|r| -> Result<()> {
                let selected = r.as_ref().ok_or("unverified registry")?;
                trust::verify::check_release_scope(&selected.releases, &req.release)?;
                Ok(())
            })?;
            let registry = match SELECTION.with_borrow_mut(|r| r.as_mut()?.parsed.take()) {
                Some(verified) => verified,
                None => trust::parse_strict_registry_snapshot(
                    raw.ok_or("verified snapshot already consumed")?,
                )?,
            };
            let editions = registry.editions.clone();
            let (session, step) = if archival {
                crate::archive::begin(registry, snapshot.into(), engine.into(), req)?
            } else {
                ComposerSession::begin(registry, snapshot.into(), engine.into(), req)?
            };
            COMPOSE.set(Some(ComposeState {
                session,
                editions,
                descriptors: Verified::new(),
                signer,
                engine: engine.into(),
                snapshot: snapshot.into(),
            }));
            Ok(step)
        })
    }
    fn advance(f: impl FnOnce(&mut ComposeState) -> Result<ComposeStep>) -> i32 {
        reply(|| COMPOSE.with_borrow_mut(|s| f(s.as_mut().ok_or("no composition in progress")?)))
    }
    #[unsafe(no_mangle)]
    pub extern "C" fn wasm_compose_provide_descriptor(
        d: *const u8,
        dn: usize,
        p: *const u8,
        n: usize,
    ) -> i32 {
        advance(|state| {
            let sha = text(d, dn)?;
            let raw = bytes(p, n);
            // provide_descriptor requires this exact digest in the signed snapshot's plan.
            descriptor(state, sha, raw)
        })
    }
    #[unsafe(no_mangle)]
    pub extern "C" fn wasm_compose_provide_graph_handle(f: *const u8, flen: usize, h: u32) -> i32 {
        advance(|state| {
            let sha = text(f, flen)?;
            graph(state, sha, h)
        })
    }

    #[derive(Serialize)]
    #[serde(rename_all = "camelCase")]
    struct Finished {
        lock: trust::PackLock,
        lock_json: String,
        lock_sha: String,
        export_envelope: trust::PackExportEnvelope,
        mount_token: String,
    }
    #[unsafe(no_mangle)]
    pub extern "C" fn wasm_compose_finish() -> i32 {
        reply(|| {
            if !COMPOSE.with_borrow(|s| {
                s.as_ref()
                    .is_some_and(|s| s.session.next_step() == ComposeStep::Ready)
            }) {
                return Err("composition not ready".into());
            }
            let mut random = [0u8; 32];
            if unsafe { host::sqlite_wasm_random(random.as_mut_ptr(), random.len()) } != 0
                || random == [0; 32]
            {
                return Err("random_fill failed".into());
            }
            let token = trust::hex_encode(&random);
            let state = COMPOSE.take().ok_or("no session")?;
            let (directory, out) = finish(state.session, &state.editions)?;
            let export_envelope = serde_json::from_str(&out.export_envelope_json)?;
            PENDING_MOUNT.set(Some(Pending {
                token: token.clone(),
                directory,
                lock_sha: out.lock_sha.clone(),
                descriptors: state.descriptors,
                engine: state.engine,
                snapshot: state.snapshot,
            }));
            Ok(Finished {
                lock: out.lock,
                lock_json: out.lock_json,
                lock_sha: out.lock_sha,
                export_envelope,
                mount_token: token,
            })
        })
    }
    #[unsafe(no_mangle)]
    pub extern "C" fn wasm_compose_abort() -> i32 {
        COMPOSE.set(None);
        PENDING_MOUNT.set(None);
        verified::discard_pending();
        reply(|| Ok(json!({"aborted":true})))
    }
    #[unsafe(no_mangle)]
    pub extern "C" fn wasm_init_local_composed(
        t: *const u8,
        tn: usize,
        p: *const u8,
        n: usize,
        l: *const u8,
        ln: usize,
    ) -> i32 {
        reply(|| {
            let token = text(t, tn)?;
            let raw = bytes(p, n);
            let lang = text(l, ln)?;
            // Check every binding before consuming anything. Failed authentication
            // is retryable. Once SQLite activation starts the capability is spent.
            if raw.len() > 16 << 20 || crate::mount::staging() {
                return Err("invalid or overlapping stage".into());
            }
            let (lock, bindings) =
                PENDING_MOUNT.with_borrow(|pending| -> Result<(trust::PackLock, Vec<_>)> {
                    let pending = pending.as_ref().ok_or("missing or spent mount token")?;
                    if token != pending.token || sha256_hex(raw) != pending.lock_sha {
                        return Err("mount token or lock digest mismatch".into());
                    }
                    let lock: trust::PackLock = serde_json::from_slice(raw)?;
                    if lock.engine_sha != pending.engine
                        || lock.policy.registry_epoch != format!("snap:{}", &pending.snapshot[..16])
                        || (!lang.is_empty() && lang != lock.policy.language)
                    {
                        return Err("mount policy mismatch".into());
                    }
                    let mut bindings = Vec::new();
                    for slot in &lock.slots {
                        let rec = pending
                            .descriptors
                            .get(&slot.descriptor_sha)
                            .ok_or("unverified slot")?;
                        if slot.signer_key_id != rec.signer
                            || sha256_hex(&rec.raw) != slot.descriptor_sha
                        {
                            return Err("slot descriptor mismatch".into());
                        }
                        let h = if rec.edition || rec.lease.is_none() {
                            verified::edition_handle(&rec.file, &rec.raw)?
                        } else {
                            let h = rec.lease.as_ref().ok_or("missing graph handle")?.0;
                            if !vfs::stats(h).is_some_and(|s| s.faults == 0) {
                                return Err("stale or faulted graph handle".into());
                            }
                            verified::require_tree(h, &rec.raw)?;
                            h
                        };
                        bindings.push((slot.clone(), h));
                    }
                    Ok((lock, bindings))
                })?;
            let mut pending = PENDING_MOUNT.take().ok_or("spent mount token")?;
            let stage = stage(lock, pending.directory, &mut pending.descriptors, bindings)?;
            stage.activate()?;
            Ok(json!({"mounted":true,"lockSha":pending.lock_sha,"snapshotSha":pending.snapshot}))
        })
    }
}
#[inline(always)]
fn descriptor(state: &mut ComposeState, sha: &str, raw: &[u8]) -> Result<ComposeStep> {
    if sha256_hex(raw) != sha || state.descriptors.contains_key(sha) {
        return Err("descriptor digest mismatch or duplicate".into());
    }
    let desc = trust::parse_strict_descriptor(raw)?;
    let signer = state.signer.clone();
    if desc.sqz.is_none() {
        return Err("SQZ metadata required".into());
    }
    let rec = Descriptor {
        #[cfg(feature = "seekable")]
        raw: raw.to_vec(),
        signer: signer.clone(),
        file: desc.file_sha.clone(),
        #[cfg(feature = "seekable")]
        len: desc.bytes.try_into()?,
        edition: desc.format == trust::FORMAT_TX_EDITION,
        #[cfg(feature = "seekable")]
        lease: None,
    };
    let step = state.session.provide_descriptor(sha, desc, signer)?;
    state.descriptors.insert(sha.into(), rec);
    Ok(step)
}
#[cfg(feature = "seekable")]
#[inline(always)]
fn graph(state: &mut ComposeState, sha: &str, h: u32) -> Result<ComposeStep> {
    let ComposeStep::NeedGraphs(needs) = state.session.next_step() else {
        return Err("no graphs requested".into());
    };
    let need = needs
        .iter()
        .find(|g| g.file_sha == sha)
        .ok_or("unexpected graph")?;
    let rec = state
        .descriptors
        .get_mut(&need.desc_sha)
        .ok_or("unverified descriptor")?;
    if rec.file != sha || rec.edition {
        return Err("wrong graph file".into());
    }
    crate::verified::require_tree(h, &rec.raw)?;
    let lease = crate::vfs::register(h, rec.len)?;
    let graph = crate::verified::package(h)?.graph()?;
    if !crate::vfs::stats(h).is_some_and(|s| s.faults == 0) {
        return Err("graph VFS fault".into());
    }
    let step = state.session.provide_graph(sha, graph)?;
    rec.lease = Some(lease);
    Ok(step)
}
#[inline(always)]
fn finish(
    session: ComposerSession,
    editions: &[trust::RegistryEditionRow],
) -> Result<(crate::loader::Directory, pack_compose::ComposeOutput)> {
    let mut directory = crate::loader::Directory::default();
    directory
        .known_systems
        .extend(editions.iter().map(|e| e.system.clone()));
    let index = std::sync::Arc::get_mut(&mut directory.composed).unwrap();
    let out = session.finish_with_directory(|slot, e| {
        if e.kind == "CodeSystem"
            && let Some(url) = &e.url
        {
            directory.known_systems.insert(url.clone());
        }
        index.record(slot, e)
    })?;
    Ok((directory, out))
}
#[cfg(feature = "seekable")]
#[inline(always)]
fn stage(
    lock: trust::PackLock,
    directory: crate::loader::Directory,
    descriptors: &mut Verified,
    bindings: Vec<(trust::SlotEntry, u32)>,
) -> Result<Stage> {
    let mut stage = Stage::from_lock(lock)?;
    stage.directory = directory;
    for (slot, h) in bindings {
        let rec = descriptors
            .remove(&slot.descriptor_sha)
            .ok_or("repeated descriptor")?;
        stage.add(slot.slot, h, rec.len, &rec.raw, rec.lease)?;
    }
    Ok(stage)
}

#[cfg(not(target_arch = "wasm32"))]
#[path = "native.rs"]
pub mod native;
