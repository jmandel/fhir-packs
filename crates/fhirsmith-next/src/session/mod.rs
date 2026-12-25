mod disk;
mod state;
#[cfg(test)]
mod tests;

use disk::{DiskBackend, DiskOp, ScopeTarget, is_busy_error, lock};
use rusqlite::params;
use serde_json::Value;
use state::{
    Ledger, MemoryState, SessionLimits, materialize_uploads, now_ms, now_secs, poisoned,
    prepare_start_bindings, stage_uploads,
};
use std::{
    path::Path,
    sync::{
        Arc, RwLock,
        atomic::{AtomicBool, Ordering},
    },
};
use uuid::Uuid;

pub struct SessionStore {
    state: Arc<RwLock<MemoryState>>,
    disk: Option<Arc<DiskBackend>>,
    scope: Arc<str>,
    ttl: i64,
    limits: SessionLimits,
    /// True when SQLite's `resources` table may contain rows no longer referenced by any
    /// binding (after `end`, a replacing `merge`, expiration, or on initial open).
    orphaned_db_resources: Arc<AtomicBool>,
}

#[derive(Debug)]
pub enum SessionError {
    Unknown,
    Expired,
    Closed,
    TooLarge,
    StoreFull,
    Busy(String),
    Storage(String),
}

impl From<rusqlite::Error> for SessionError {
    fn from(error: rusqlite::Error) -> Self {
        if is_busy_error(&error) {
            Self::Busy(error.to_string())
        } else {
            Self::Storage(error.to_string())
        }
    }
}

enum BoundBody<T> {
    Cached(T),
    /// the digest, the stored text and the length of the resource's compact text
    InMemory([u8; 32], Arc<str>, usize),
    /// the digest and length of a resource whose text is in the database, not yet read
    OnDisk([u8; 32], usize),
    /// the digest, the text read from the database and the length
    Read([u8; 32], String, usize),
    /// one of the request's uploads (its position), with its digest and length
    Uploaded(usize, [u8; 32], usize),
}

impl<T> BoundBody<T> {
    fn stored(digest: [u8; 32], body: Option<Arc<str>>, bytes: usize) -> Self {
        match body {
            Some(body) => Self::InMemory(digest, body, bytes),
            None => Self::OnDisk(digest, bytes),
        }
    }
}

/// The digest and length (`json_digest`) of a resource a session bound.
pub type Merged = ([u8; 32], usize);

/// A resource a request supplies to its session. A binding to it that the catalog has no
/// index of is indexed from this value rather than from its stored text (which would be
/// parsed again): taken from the request when the request has no use for it after
/// (`movable`: a `tx-resource` of a session that is not sealed, which the request drops),
/// else copied.
///
/// `known`: the resource the request names by a placeholder (`resource`), not sent in full
/// because the server has it already, with its digest and length.
///
/// `slot`: the request reads the resource through a placeholder once its session holds it
/// (its own `valueSet`): `Snapshot::indexes` names the resource the session holds for it.
///
/// `read`: the resource's digest and length, written as the request was read, and its text
/// in the request, which is stored for it (any JSON text of the resource decodes to it: the
/// stored length is that of its compact text, which the digest is of).
pub struct Upload<'a> {
    pub resource: &'a mut Value,
    pub movable: bool,
    pub known: Option<(&'a fhirsmith_next::Indexed, Merged)>,
    pub slot: bool,
    pub read: Option<(Merged, &'a str)>,
}

impl Upload<'_> {
    fn value(&self) -> &Value {
        // (its metadata: the index of an upload may keep its concepts as text)
        self.known
            .map_or(&*self.resource, |(index, _)| &index.resource)
    }
}

pub struct Snapshot<T> {
    pub sealed: bool,
    pub resources: Vec<T>,
    /// the digest and length of each upload the session bound (in `uploads` order)
    pub merged: Vec<Option<Merged>>,
    /// for each upload the session bound, the position in `resources` of what it holds for
    /// it (in `uploads` order)
    pub indexes: Vec<Option<usize>>,
}

pub struct SessionStatus {
    pub sealed: bool,
    pub resources: usize,
    pub idle: i64,
}

pub struct SessionResourceEntry {
    pub kind: String,
    pub url: Option<String>,
    pub version: Option<String>,
}

pub struct SessionList {
    pub sealed: bool,
    pub resources: Vec<SessionResourceEntry>,
}

impl SessionStore {
    pub fn open(path: &Path, scope: String, ttl: i64, max_bytes: usize) -> rusqlite::Result<Self> {
        let (disk, memory) = if path == Path::new(":memory:") {
            (None, MemoryState::new(true))
        } else {
            let (backend, mem) = DiskBackend::open(path, &scope)?;
            (Some(backend), mem)
        };
        Ok(Self {
            state: Arc::new(RwLock::new(memory)),
            orphaned_db_resources: Arc::new(AtomicBool::new(disk.is_some())),
            disk,
            scope: Arc::from(scope),
            ttl,
            limits: SessionLimits {
                max_bytes,
                max_sessions: 0,
                max_total_bytes: 0,
                max_tombstones_override: 0,
            },
        })
    }

    fn scope_target(&self) -> ScopeTarget {
        ScopeTarget {
            state: Arc::clone(&self.state),
            scope: Arc::clone(&self.scope),
            ttl: self.ttl,
            limits: self.limits,
            orphaned: Arc::clone(&self.orphaned_db_resources),
        }
    }

    pub fn with_global_limits(mut self, max_sessions: usize, max_total_bytes: usize) -> Self {
        self.limits.max_sessions = max_sessions;
        self.limits.max_total_bytes = max_total_bytes;
        self
    }

    pub fn ttl(&self) -> i64 {
        self.ttl
    }

    #[cfg(test)]
    pub fn start(&self, sealed: bool, resources: &[Value]) -> Result<String, SessionError> {
        let refs: Vec<&Value> = resources.iter().collect();
        self.start_refs(sealed, &refs)
    }

    pub fn start_refs(&self, sealed: bool, resources: &[&Value]) -> Result<String, SessionError> {
        // Compute digests and enforce per-session max_bytes outside any lock.
        let (bindings, total_bytes, changed) =
            prepare_start_bindings(resources, self.limits.max_bytes)?;
        let id = Uuid::new_v4().to_string();

        for attempt in 0..2 {
            let res = if let Some(disk) = &self.disk {
                disk.submit(
                    DiskOp::Start {
                        id: id.clone(),
                        sealed,
                        bindings: bindings.clone(),
                        total_bytes,
                        changed,
                    },
                    self.scope_target(),
                )
                .map(|_| id.clone())
            } else {
                let now = now_secs();
                let mut guard = self.state.write().map_err(|_| poisoned())?;
                let admitted = {
                    let mut open = guard.open_sessions;
                    let mut ledger = Ledger::new(&guard.resources, guard.total_stored_bytes);
                    ledger.admit_start(&mut open, &bindings, self.limits)
                };
                if !admitted {
                    Err(SessionError::StoreFull)
                } else {
                    guard.apply_start(
                        id.clone(),
                        sealed,
                        now,
                        bindings.clone(),
                        total_bytes,
                        i64::from(changed),
                    );
                    Ok(id.clone())
                }
            };
            match res {
                Err(SessionError::StoreFull) if attempt == 0 => {
                    let _ = self.prune();
                }
                other => return other,
            }
        }
        Err(SessionError::StoreFull)
    }

    pub fn snapshot<T>(
        &self,
        id: &str,
        uploads: &mut [Upload<'_>],
        mut cached: impl FnMut([u8; 32]) -> Option<T>,
        mut bind: impl FnMut([u8; 32], usize, Value) -> T,
    ) -> Result<Snapshot<T>, SessionError> {
        // (a text is read from the database after the session's bindings are pinned: when
        // the session changed in between and the text is no longer stored, the session is
        // read again, at its newer revision)
        for _ in 0..3 {
            if let Some(snapshot) = self.try_snapshot(id, uploads, &mut cached, &mut bind)? {
                return Ok(snapshot);
            }
        }
        Err(SessionError::Storage(
            "Session changed each time it was read".into(),
        ))
    }

    /// Reads from the database the texts of the pinned resources the store does not keep;
    /// false when one is no longer stored.
    fn read_bodies<T>(&self, bodies: &mut [BoundBody<T>]) -> Result<bool, SessionError> {
        let Some(disk) = &self.disk else {
            return Ok(true);
        };
        for body in bodies {
            if let BoundBody::OnDisk(digest, bytes) = *body {
                let Some(text) = disk.read_body(digest)? else {
                    return Ok(false);
                };
                *body = BoundBody::Read(digest, text, bytes);
            }
        }
        Ok(true)
    }

    fn finalize_snapshot<T>(
        &self,
        sealed: bool,
        mut bodies: Vec<BoundBody<T>>,
        merged: Vec<Option<Merged>>,
        indexes: Vec<Option<usize>>,
        uploads: &mut [Upload<'_>],
        bind: impl FnMut([u8; 32], usize, Value) -> T,
    ) -> Result<Option<Snapshot<T>>, SessionError> {
        if !self.read_bodies(&mut bodies)? {
            return Ok(None);
        }
        finish_snapshot(sealed, bodies, merged, indexes, uploads, bind).map(Some)
    }

    fn try_snapshot<T>(
        &self,
        id: &str,
        uploads: &mut [Upload<'_>],
        mut cached: impl FnMut([u8; 32]) -> Option<T>,
        bind: impl FnMut([u8; 32], usize, Value) -> T,
    ) -> Result<Option<Snapshot<T>>, SessionError> {
        let now = now_secs();

        // Fast path 1: empty uploads or sealed session — pure shared read lock, zero SQLite.
        {
            let guard = self.state.read().map_err(|_| poisoned())?;
            let session = guard.sessions.get(id).ok_or(SessionError::Unknown)?;
            let (sealed, _) = session.check_active(now, self.ttl)?;
            if sealed || uploads.is_empty() {
                let _ = session.lookup_and_touch(now, now_ms(), self.ttl)?;
                let (bodies, merged, indexes) = assemble_bound_bodies(
                    session.digests.iter().map(|&d| (d, ())),
                    sealed,
                    None,
                    uploads.len(),
                    &mut cached,
                    |digest, ()| {
                        let stored = &guard.resources[&digest];
                        (stored.body.clone(), stored.bytes)
                    },
                );
                drop(guard);
                return self.finalize_snapshot(sealed, bodies, merged, indexes, uploads, bind);
            }
        }

        // Compute binding keys and SHA-256 digests outside any lock.
        let staged = stage_uploads(uploads);
        let bound: Vec<Option<Merged>> = staged
            .iter()
            .map(|s| s.as_ref().map(|item| (item.digest, item.bytes)))
            .collect();

        // Fast path 2: every bindable upload is already bound at the exact same digest —
        // pure shared read lock, zero SQLite write! Also prepare `Arc<str>` bodies under
        // this same read lock if a mutation IS needed.
        let prepared = {
            let guard = self.state.read().map_err(|_| poisoned())?;
            let session = guard.sessions.get(id).ok_or(SessionError::Unknown)?;
            let (sealed, _) = session.check_active(now, self.ttl)?;
            let unchanged = sealed
                || staged.iter().flatten().all(|item| {
                    session
                        .by_key
                        .get(&item.key)
                        .is_some_and(|&pos| session.digests[pos] == item.digest)
                });
            if unchanged {
                let _ = session.lookup_and_touch(now, now_ms(), self.ttl)?;
                let (bodies, merged, indexes) = assemble_bound_bodies(
                    session.digests.iter().map(|&d| (d, ())),
                    sealed,
                    Some(bound),
                    uploads.len(),
                    &mut cached,
                    |digest, ()| {
                        let stored = &guard.resources[&digest];
                        (stored.body.clone(), stored.bytes)
                    },
                );
                drop(guard);
                return self.finalize_snapshot(sealed, bodies, merged, indexes, uploads, bind);
            }
            materialize_uploads(staged, uploads, &guard.resources)
        };

        // Slow path: at least one binding is new or replaced. Persist atomically and pin the
        // resulting revision's bindings in the same critical section.
        let (sealed, pinned) = {
            let mut merged_out = None;
            for attempt in 0..2 {
                let res = if let Some(disk) = &self.disk {
                    disk.submit(
                        DiskOp::Merge {
                            id: id.to_owned(),
                            uploads: prepared.clone(),
                        },
                        self.scope_target(),
                    )
                } else {
                    let now = now_secs();
                    let mut guard = self.state.write().map_err(|_| poisoned())?;
                    let planned = {
                        let mut ledger = Ledger::new(&guard.resources, guard.total_stored_bytes);
                        guard.plan_merge_op(id, &prepared, now, self.ttl, self.limits, &mut ledger)
                    };
                    match planned {
                        Ok((sealed, plan)) => {
                            let (_, pinned) = guard.apply_merge(id, plan, now, false);
                            Ok(Some((sealed, pinned)))
                        }
                        Err(err) => Err(err),
                    }
                };
                match res {
                    Err(SessionError::StoreFull) if attempt == 0 => {
                        let _ = self.prune();
                    }
                    Ok(Some(merged)) => {
                        merged_out = Some(merged);
                        break;
                    }
                    Ok(None) => return Ok(None),
                    Err(e) => return Err(e),
                }
            }
            match merged_out {
                Some(merged) => merged,
                None => return Err(SessionError::StoreFull),
            }
        };

        let (bodies, merged, indexes) = assemble_bound_bodies(
            pinned
                .into_iter()
                .map(|(d, body, bytes)| (d, (body, bytes))),
            sealed,
            Some(bound),
            uploads.len(),
            cached,
            |_, stored| stored,
        );
        self.finalize_snapshot(sealed, bodies, merged, indexes, uploads, bind)
    }

    /// Checks whether `id` names an active session without touching its idle clock or
    /// reading any stored resource bodies. Returns `Ok(())` when active, or
    /// `Err(Unknown | Expired | Closed | Storage)` matching what `snapshot` would return.
    pub fn check_active(&self, id: &str) -> Result<(), SessionError> {
        let now = now_secs();
        let guard = self.state.read().map_err(|_| poisoned())?;
        let session = guard.sessions.get(id).ok_or(SessionError::Unknown)?;
        session.check_active(now, self.ttl).map(|_| ())
    }

    pub fn check(&self, id: &str) -> Result<SessionStatus, SessionError> {
        let now = now_secs();
        let now_millis = now_ms();
        let guard = self.state.read().map_err(|_| poisoned())?;
        let session = guard.sessions.get(id).ok_or(SessionError::Unknown)?;
        let (sealed, prev_touched_ms) = session.lookup_and_touch(now, now_millis, self.ttl)?;
        Ok(SessionStatus {
            sealed,
            resources: session.digests.len(),
            idle: now_millis.saturating_sub(prev_touched_ms) / 1000,
        })
    }

    /// Returns the resources held by session `id` in insertion order and touches its idle clock
    /// (`$cache-control?mode=list`). Reads only the in-memory index (no SQLite I/O).
    pub fn list(&self, id: &str) -> Result<SessionList, SessionError> {
        let now = now_secs();
        let now_millis = now_ms();
        let guard = self.state.read().map_err(|_| poisoned())?;
        let session = guard.sessions.get(id).ok_or(SessionError::Unknown)?;
        let (sealed, _) = session.lookup_and_touch(now, now_millis, self.ttl)?;
        let mut ordered: Vec<(usize, &state::BindingKey)> =
            session.by_key.iter().map(|(k, &pos)| (pos, k)).collect();
        ordered.sort_unstable_by_key(|(pos, _)| *pos);
        let resources = ordered
            .into_iter()
            .map(|(_, key)| SessionResourceEntry {
                kind: key.kind.to_string(),
                url: (!key.url.is_empty() && !key.url.starts_with('\0')).then(|| key.url.clone()),
                version: (!key.version.is_empty()).then(|| key.version.clone()),
            })
            .collect();
        Ok(SessionList { sealed, resources })
    }

    pub fn end(&self, id: &str) -> Result<(), SessionError> {
        let now = now_secs();
        // Fast path: already unknown, closed, or expired — no write lock or SQLite needed.
        {
            let guard = self.state.read().map_err(|_| poisoned())?;
            if !guard.is_active(id, now, self.ttl) {
                return Ok(());
            }
        }

        let res = if let Some(disk) = &self.disk {
            disk.submit(DiskOp::End { id: id.to_owned() }, self.scope_target())
                .map(drop)
        } else {
            let now = now_secs();
            let mut guard = self.state.write().map_err(|_| poisoned())?;
            if guard.is_active(id, now, self.ttl) {
                guard.apply_end(id, now);
            }
            Ok(())
        };
        if res.is_ok() {
            // Amortized tombstone cap enforcement under high-churn create/close traffic
            // even between periodic background `prune()` ticks.
            let max_tombstones = self.limits.max_tombstones();
            let high_water = max_tombstones.saturating_add((max_tombstones / 4).max(1));
            let over_cap = self.state.read().is_ok_and(|guard| {
                guard.sessions.len().saturating_sub(guard.open_sessions) > high_water
            });
            if over_cap {
                let _ = self.prune();
            }
        }
        res
    }

    pub fn prune(&self) -> Result<(), SessionError> {
        if let Some(disk) = &self.disk {
            disk.submit(DiskOp::Prune, self.scope_target()).map(drop)
        } else {
            let now = now_secs();
            let mut guard = self.state.write().map_err(|_| poisoned())?;
            let plan = guard.plan_prune(now, self.ttl, self.limits.max_tombstones(), false);
            if !plan.is_empty() {
                guard.apply_prune(plan, now);
            }
            Ok(())
        }
    }

    #[doc(hidden)]
    #[allow(dead_code)]
    pub fn fuzz_set_touched(&self, id: &str, touched: i64) {
        if let Some(session) = self
            .state
            .write()
            .unwrap_or_else(|e| e.into_inner())
            .sessions
            .get_mut(id)
        {
            session.touched.store(touched, Ordering::Relaxed);
            session
                .touched_ms
                .store(touched.saturating_mul(1000), Ordering::Relaxed);
            session.db_touched = touched;
        }
        if let Some(disk) = &self.disk {
            let _ = lock(&disk.conn).execute(
                "UPDATE sessions SET touched = ?1 WHERE id = ?2",
                params![touched, id],
            );
        }
    }

    #[doc(hidden)]
    #[allow(dead_code)]
    pub fn fuzz_assert_invariants(&self) {
        let guard = self.state.read().unwrap_or_else(|e| e.into_inner());
        guard.assert_invariants(self.limits);
    }
}

impl Drop for SessionStore {
    fn drop(&mut self) {
        if let Some(disk) = &self.disk {
            let _ = disk.submit(DiskOp::FlushTouched, self.scope_target());
        }
    }
}

type AssembledBodies<T> = (Vec<BoundBody<T>>, Vec<Option<Merged>>, Vec<Option<usize>>);

/// Assembles `BoundBody` entries and upload slot `indexes` from an ordered sequence of
/// bound digests. `into_stored` is only called when a digest is neither cached nor
/// satisfied by one of the request's uploads.
fn assemble_bound_bodies<T, S>(
    items: impl ExactSizeIterator<Item = ([u8; 32], S)>,
    sealed: bool,
    bound: Option<Vec<Option<Merged>>>,
    upload_count: usize,
    mut cached: impl FnMut([u8; 32]) -> Option<T>,
    mut into_stored: impl FnMut([u8; 32], S) -> (Option<Arc<str>>, usize),
) -> AssembledBodies<T> {
    let effective_bound = match bound {
        Some(bound) if !sealed => bound,
        _ => vec![None; upload_count],
    };
    let has_bound = effective_bound.iter().any(Option::is_some);
    let mut merged = if has_bound {
        effective_bound.clone()
    } else {
        Vec::new()
    };
    let mut bodies = Vec::with_capacity(items.len());
    let mut indexes = vec![None; upload_count];
    for (digest, item) in items {
        if has_bound {
            for (n, m) in effective_bound.iter().enumerate() {
                if m.is_some_and(|(d, _)| d == digest) {
                    indexes[n] = Some(bodies.len());
                }
            }
        }
        if let Some(resource) = cached(digest) {
            bodies.push(BoundBody::Cached(resource));
        } else if let Some(n) = merged
            .iter()
            .position(|m| m.is_some_and(|(d, _)| d == digest))
        {
            let (_, bytes) = merged[n].take().unwrap();
            bodies.push(BoundBody::Uploaded(n, digest, bytes));
        } else {
            let (body, bytes) = into_stored(digest, item);
            bodies.push(BoundBody::stored(digest, body, bytes));
        }
    }
    (bodies, effective_bound, indexes)
}

fn finish_snapshot<T>(
    sealed: bool,
    bodies: Vec<BoundBody<T>>,
    merged: Vec<Option<Merged>>,
    indexes: Vec<Option<usize>>,
    uploads: &mut [Upload<'_>],
    mut bind: impl FnMut([u8; 32], usize, Value) -> T,
) -> Result<Snapshot<T>, SessionError> {
    let resources = bodies
        .into_iter()
        .map(|body| match body {
            BoundBody::Cached(resource) => Ok(resource),
            BoundBody::InMemory(digest, body, bytes) => fhirsmith_next::json_deep::from_str(&body)
                .map(|resource| bind(digest, bytes, resource))
                .map_err(|error| SessionError::Storage(error.to_string())),
            BoundBody::Read(digest, body, bytes) => fhirsmith_next::json_deep::from_str(&body)
                .map(|resource| bind(digest, bytes, resource))
                .map_err(|error| SessionError::Storage(error.to_string())),
            BoundBody::OnDisk(..) => Err(SessionError::Storage(
                "Session resource text not read".into(),
            )),
            BoundBody::Uploaded(n, digest, bytes) => {
                let upload = &mut uploads[n];
                let resource = match upload.known {
                    Some((index, _)) => index.resource_with_concepts().into_owned(),
                    None if upload.movable => std::mem::take(upload.resource),
                    None => upload.resource.clone(),
                };
                Ok(bind(digest, bytes, resource))
            }
        })
        .collect::<Result<_, _>>()?;
    Ok(Snapshot {
        sealed,
        resources,
        merged,
        indexes,
    })
}
