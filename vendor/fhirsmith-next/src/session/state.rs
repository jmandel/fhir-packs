use super::{SessionError, Upload};
use serde_json::Value;
use std::{
    borrow::Cow,
    collections::{HashMap, HashSet},
    sync::{
        Arc,
        atomic::{AtomicI64, Ordering},
    },
    time::{SystemTime, UNIX_EPOCH},
};

/// Minimum closed or expired sessions remembered (as such, not unknown) when a session count
/// limit is configured.
const MIN_TOMBSTONES: usize = 4096;
/// Default tombstone cap when `max_sessions == 0` (unlimited open sessions), so high-churn
/// create/close traffic cannot grow memory or SQLite without bound while still remembering
/// tens of thousands of recently closed/expired sessions.
pub(super) const DEFAULT_MAX_TOMBSTONES: usize = 65_536;

#[derive(Clone, Copy)]
pub(super) struct SessionLimits {
    pub(super) max_bytes: usize,
    /// Open sessions per scope (`0`: unlimited).
    pub(super) max_sessions: usize,
    /// Bytes of distinct resources held by open sessions per scope (`0`: unlimited).
    pub(super) max_total_bytes: usize,
    /// Optional explicit tombstone cap override (used by tests; `0` uses the default policy).
    pub(super) max_tombstones_override: usize,
}

impl SessionLimits {
    /// How many closed or expired sessions `prune` keeps (always bounded, even when
    /// `max_sessions == 0`).
    pub(super) fn max_tombstones(&self) -> usize {
        if self.max_tombstones_override > 0 {
            self.max_tombstones_override
        } else if self.max_sessions > 0 {
            self.max_sessions.max(MIN_TOMBSTONES)
        } else {
            DEFAULT_MAX_TOMBSTONES
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Fate {
    Closed,
    Expired,
}

#[derive(Clone, PartialEq, Eq, Hash)]
pub(super) struct BindingKey {
    pub(super) kind: Cow<'static, str>,
    pub(super) url: String,
    pub(super) version: String,
}

pub(super) struct StoredResource {
    /// the text, kept only by a store without a database (`MemoryState::keep_bodies`)
    pub(super) body: Option<Arc<str>>,
    pub(super) bytes: usize,
    pub(super) refcount: usize,
}

pub(super) struct SessionEntry {
    pub(super) sealed: bool,
    pub(super) touched: AtomicI64,
    /// Millisecond-precision last-touch timestamp (in memory) for `idle` reporting
    /// (`Math.floor(idleMs / 1000)` in `cache-control.js`), avoiding 1-second boundary aliasing.
    pub(super) touched_ms: AtomicI64,
    /// Last `touched` timestamp persisted to SQLite (when disk-backed).
    pub(super) db_touched: i64,
    pub(super) revision: i64,
    pub(super) fate: Option<Fate>,
    /// Bound digests in ordinal (insertion) order. Replacing a binding with the same
    /// `BindingKey` updates its slot in place, preserving ordinal order.
    pub(super) digests: Vec<[u8; 32]>,
    /// Maps `(kind, url, version)` to its index in `digests`.
    pub(super) by_key: HashMap<BindingKey, usize>,
    /// Sum of `bytes` across all bindings in `digests`.
    pub(super) total_bytes: usize,
}

impl SessionEntry {
    pub(super) fn check_active(&self, now: i64, ttl: i64) -> Result<(bool, i64), SessionError> {
        match self.fate {
            None => {
                let touched = self.touched.load(Ordering::Relaxed);
                if touched > now.saturating_sub(ttl) {
                    Ok((self.sealed, touched))
                } else {
                    Err(SessionError::Expired)
                }
            }
            Some(Fate::Closed) => Err(SessionError::Closed),
            Some(Fate::Expired) => Err(SessionError::Expired),
        }
    }

    pub(super) fn lookup_and_touch(
        &self,
        now: i64,
        now_millis: i64,
        ttl: i64,
    ) -> Result<(bool, i64), SessionError> {
        let (sealed, touched) = self.check_active(now, ttl)?;
        if now > touched {
            self.touched.fetch_max(now, Ordering::Relaxed);
        }
        let prev_ms = self.touched_ms.fetch_max(now_millis, Ordering::Relaxed);
        Ok((sealed, prev_ms))
    }

    fn tombstone(&mut self, fate: Fate, now: i64) -> Vec<[u8; 32]> {
        self.fate = Some(fate);
        self.touched.store(now, Ordering::Relaxed);
        self.db_touched = now;
        self.by_key.clear();
        self.total_bytes = 0;
        std::mem::take(&mut self.digests)
    }
}

pub(super) type PinnedBinding = ([u8; 32], Option<Arc<str>>, usize);

pub(super) struct SlotUpdate {
    pub(super) pos: usize,
    pub(super) key: BindingKey,
    pub(super) digest: [u8; 32],
    pub(super) bytes: usize,
    pub(super) body: Option<Arc<str>>,
}

/// Prepared binding extracted outside any `SessionStore` lock. (`body`: none when the
/// resource was stored already as the request was read, and the store keeps no texts)
#[derive(Clone)]
pub(super) struct PreparedBinding {
    pub(super) key: BindingKey,
    pub(super) digest: [u8; 32],
    pub(super) bytes: usize,
    pub(super) body: Option<Arc<str>>,
}

/// Intermediate upload metadata computed outside locks before deciding whether a write
/// transaction is required.
pub(super) struct StagedUpload {
    pub(super) key: BindingKey,
    pub(super) digest: [u8; 32],
    pub(super) bytes: usize,
    raw_text: Option<String>,
}

pub(super) struct MergePlan {
    pub(super) changed: bool,
    /// Existing slot updates in ascending slot order.
    pub(super) existing_updates: Vec<SlotUpdate>,
    /// Newly appended bindings in ordinal order.
    pub(super) appends: Vec<PreparedBinding>,
    pub(super) final_total_bytes: usize,
}

impl MergePlan {
    fn unchanged(total_bytes: usize) -> Self {
        Self {
            changed: false,
            existing_updates: Vec::new(),
            appends: Vec::new(),
            final_total_bytes: total_bytes,
        }
    }
}

pub(super) struct PrunePlan {
    pub(super) dirty_touches: Vec<(String, i64)>,
    pub(super) to_expire: Vec<String>,
    pub(super) to_delete: Vec<String>,
}

impl PrunePlan {
    pub(super) fn is_empty(&self) -> bool {
        self.dirty_touches.is_empty() && self.to_expire.is_empty() && self.to_delete.is_empty()
    }
}

pub(super) struct MemoryState {
    pub(super) sessions: HashMap<String, SessionEntry>,
    pub(super) resources: HashMap<[u8; 32], StoredResource>,
    /// Number of active (`fate.is_none()`) sessions in `sessions`.
    pub(super) open_sessions: usize,
    /// Sum of `bytes` across all unique entries currently retained in `resources`.
    pub(super) total_stored_bytes: usize,
    /// Whether the texts of bound resources are kept here: only without a database. With
    /// one, a text is read from it when a request needs it, so memory holds no resource
    /// text (and a restart reads none).
    keep_bodies: bool,
}

impl MemoryState {
    pub(super) fn new(keep_bodies: bool) -> Self {
        Self {
            sessions: HashMap::new(),
            resources: HashMap::new(),
            open_sessions: 0,
            total_stored_bytes: 0,
            keep_bodies,
        }
    }

    pub(super) fn retain_resource(
        &mut self,
        digest: [u8; 32],
        body: Option<Arc<str>>,
        bytes: usize,
    ) {
        let body = body.filter(|_| self.keep_bodies);
        match self.resources.get_mut(&digest) {
            Some(stored) => {
                stored.refcount += 1;
            }
            None => {
                self.total_stored_bytes = self.total_stored_bytes.saturating_add(bytes);
                self.resources.insert(
                    digest,
                    StoredResource {
                        body,
                        bytes,
                        refcount: 1,
                    },
                );
            }
        }
    }

    fn release_resource(&mut self, digest: [u8; 32]) {
        if let Some(stored) = self.resources.get_mut(&digest) {
            stored.refcount = stored.refcount.saturating_sub(1);
            if stored.refcount == 0 {
                let bytes = stored.bytes;
                self.resources.remove(&digest);
                self.total_stored_bytes = self.total_stored_bytes.saturating_sub(bytes);
            }
        }
    }

    fn pin_bindings(&self, session: &SessionEntry) -> Vec<PinnedBinding> {
        session
            .digests
            .iter()
            .map(|&digest| {
                let stored = &self.resources[&digest];
                (digest, stored.body.clone(), stored.bytes)
            })
            .collect()
    }

    pub(super) fn is_active(&self, id: &str, now: i64, ttl: i64) -> bool {
        self.sessions
            .get(id)
            .is_some_and(|session| session.check_active(now, ttl).is_ok())
    }

    pub(super) fn apply_start(
        &mut self,
        id: String,
        sealed: bool,
        now: i64,
        bindings: Vec<PreparedBinding>,
        total_bytes: usize,
        revision: i64,
    ) {
        let mut digests = Vec::with_capacity(bindings.len());
        let mut by_key = HashMap::with_capacity(bindings.len());
        for binding in bindings {
            let pos = digests.len();
            digests.push(binding.digest);
            by_key.insert(binding.key, pos);
            self.retain_resource(binding.digest, binding.body, binding.bytes);
        }
        self.sessions.insert(
            id,
            SessionEntry {
                sealed,
                touched: AtomicI64::new(now),
                touched_ms: AtomicI64::new(now_ms()),
                db_touched: now,
                revision,
                fate: None,
                digests,
                by_key,
                total_bytes,
            },
        );
        self.open_sessions += 1;
    }

    pub(super) fn plan_merge_op(
        &self,
        id: &str,
        uploads: &[PreparedBinding],
        now: i64,
        ttl: i64,
        limits: SessionLimits,
        ledger: &mut Ledger<'_>,
    ) -> Result<(bool, MergePlan), SessionError> {
        let session = self.sessions.get(id).ok_or(SessionError::Unknown)?;
        let (sealed, _) = session.check_active(now, ttl)?;
        if sealed {
            return Ok((true, MergePlan::unchanged(session.total_bytes)));
        }
        let plan = plan_merge(session, &self.resources, uploads, limits.max_bytes)?;
        if !ledger.admit_merge(session, &plan, limits) {
            return Err(SessionError::StoreFull);
        }
        Ok((false, plan))
    }

    pub(super) fn apply_merge(
        &mut self,
        id: &str,
        plan: MergePlan,
        now: i64,
        persisted: bool,
    ) -> (bool, Vec<PinnedBinding>) {
        let mut released_any = false;
        let mut old_digests = Vec::new();
        let mut new_resources = Vec::new();

        if let Some(session) = self.sessions.get_mut(id) {
            if now > session.touched.load(Ordering::Relaxed) {
                session.touched.fetch_max(now, Ordering::Relaxed);
            }
            session.touched_ms.fetch_max(now_ms(), Ordering::Relaxed);
            if persisted && now > session.db_touched {
                session.db_touched = now;
            }
            if plan.changed {
                for upd in plan.existing_updates {
                    old_digests.push(session.digests[upd.pos]);
                    session.digests[upd.pos] = upd.digest;
                    new_resources.push((upd.digest, upd.body, upd.bytes));
                }
                for binding in plan.appends {
                    let pos = session.digests.len();
                    session.digests.push(binding.digest);
                    session.by_key.insert(binding.key, pos);
                    new_resources.push((binding.digest, binding.body, binding.bytes));
                }
                session.total_bytes = plan.final_total_bytes;
                session.revision += 1;
            }
        }

        for (digest, body, bytes) in new_resources {
            self.retain_resource(digest, body, bytes);
        }
        for digest in old_digests {
            released_any = true;
            self.release_resource(digest);
        }

        let pinned = self
            .sessions
            .get(id)
            .map(|s| self.pin_bindings(s))
            .unwrap_or_default();
        (released_any, pinned)
    }

    pub(super) fn apply_end(&mut self, id: &str, now: i64) -> bool {
        let Some(session) = self.sessions.get_mut(id) else {
            return false;
        };
        if session.fate.is_none() {
            self.open_sessions = self.open_sessions.saturating_sub(1);
        }
        let drained = session.tombstone(Fate::Closed, now);
        let released = !drained.is_empty();
        for digest in drained {
            self.release_resource(digest);
        }
        released
    }

    pub(super) fn plan_prune(
        &self,
        now: i64,
        ttl: i64,
        max_tombstones: usize,
        track_dirty_touches: bool,
    ) -> PrunePlan {
        let expire_before = now.saturating_sub(ttl);
        let delete_before = now.saturating_sub(ttl.max(3600));

        let mut dirty_touches: Vec<(String, i64)> = Vec::new();
        let mut to_expire: Vec<String> = Vec::new();
        let mut to_delete: Vec<String> = Vec::new();
        let mut surviving_tombstones: Vec<(i64, String)> = Vec::new();

        for (id, session) in &self.sessions {
            let touched = session.touched.load(Ordering::Relaxed);
            match session.fate {
                None if touched <= expire_before => to_expire.push(id.clone()),
                None if track_dirty_touches && touched > session.db_touched => {
                    dirty_touches.push((id.clone(), touched));
                }
                Some(_) if touched <= delete_before => to_delete.push(id.clone()),
                Some(_) => surviving_tombstones.push((touched, id.clone())),
                _ => {}
            }
        }

        let total_tombstones = surviving_tombstones.len() + to_expire.len();
        if total_tombstones > max_tombstones {
            surviving_tombstones.sort_unstable_by_key(|(touched, _)| *touched);
            let mut excess = total_tombstones - max_tombstones;
            for (_, id) in surviving_tombstones.into_iter().take(excess) {
                to_delete.push(id);
                excess -= 1;
            }
            if excess > 0 {
                // Also drop oldest newly expired entries if `to_expire` alone exceeds cap.
                let drain_n = excess.min(to_expire.len());
                to_delete.extend(to_expire.drain(..drain_n));
            }
        }

        PrunePlan {
            dirty_touches,
            to_expire,
            to_delete,
        }
    }

    pub(super) fn apply_prune(&mut self, plan: PrunePlan, now: i64) {
        self.mark_db_touched(plan.dirty_touches);
        let mut drained_digests = Vec::new();
        let mut expired_count = 0usize;
        for id in &plan.to_expire {
            if let Some(session) = self.sessions.get_mut(id) {
                if session.fate.is_none() {
                    expired_count += 1;
                }
                drained_digests.append(&mut session.tombstone(Fate::Expired, now));
            }
        }
        for id in &plan.to_delete {
            if let Some(mut session) = self.sessions.remove(id) {
                if session.fate.is_none() {
                    expired_count += 1;
                }
                drained_digests.append(&mut session.digests);
            }
        }
        self.open_sessions = self.open_sessions.saturating_sub(expired_count);
        for digest in drained_digests {
            self.release_resource(digest);
        }
    }

    pub(super) fn collect_dirty_touches(&self) -> Vec<(String, i64)> {
        let mut dirty_touches = Vec::new();
        for (id, session) in &self.sessions {
            if session.fate.is_none() {
                let touched = session.touched.load(Ordering::Relaxed);
                if touched > session.db_touched {
                    dirty_touches.push((id.clone(), touched));
                }
            }
        }
        dirty_touches
    }

    pub(super) fn mark_db_touched(&mut self, dirty_touches: Vec<(String, i64)>) {
        for (id, touched) in dirty_touches {
            if let Some(session) = self.sessions.get_mut(&id)
                && touched > session.db_touched
            {
                session.db_touched = touched;
            }
        }
    }

    pub(super) fn assert_invariants(&self, limits: SessionLimits) {
        let actual_open = self.sessions.values().filter(|s| s.fate.is_none()).count();
        assert_eq!(
            self.open_sessions, actual_open,
            "open_sessions drift: tracked={} actual={}",
            self.open_sessions, actual_open
        );
        if limits.max_sessions > 0 {
            assert!(
                self.open_sessions <= limits.max_sessions,
                "open_sessions {} > max_sessions {}",
                self.open_sessions,
                limits.max_sessions
            );
        }
        let actual_total_bytes: usize = self.resources.values().map(|r| r.bytes).sum();
        assert_eq!(
            self.total_stored_bytes, actual_total_bytes,
            "total_stored_bytes drift: tracked={} actual={}",
            self.total_stored_bytes, actual_total_bytes
        );
        if limits.max_total_bytes > 0 {
            assert!(
                self.total_stored_bytes <= limits.max_total_bytes,
                "total_stored_bytes {} > max_total_bytes {}",
                self.total_stored_bytes,
                limits.max_total_bytes
            );
        }
        let mut expected_refs: HashMap<[u8; 32], usize> = HashMap::new();
        for (id, session) in &self.sessions {
            if session.fate.is_some() {
                assert!(
                    session.digests.is_empty(),
                    "closed/expired session {id} holds digests"
                );
                assert!(
                    session.by_key.is_empty(),
                    "closed/expired session {id} holds by_key"
                );
                assert_eq!(
                    session.total_bytes, 0,
                    "closed/expired session {id} has nonzero bytes"
                );
                continue;
            }
            assert_eq!(
                session.digests.len(),
                session.by_key.len(),
                "session {id} digests/by_key mismatch"
            );
            let mut seen_pos = HashSet::new();
            for &pos in session.by_key.values() {
                assert!(
                    pos < session.digests.len(),
                    "session {id} by_key pos out of bounds"
                );
                assert!(seen_pos.insert(pos), "session {id} duplicate by_key pos");
            }
            let mut sum_bytes = 0usize;
            for &digest in &session.digests {
                let stored = self
                    .resources
                    .get(&digest)
                    .expect("session digest missing from resources");
                sum_bytes += stored.bytes;
                *expected_refs.entry(digest).or_insert(0) += 1;
            }
            assert_eq!(
                session.total_bytes, sum_bytes,
                "session {id} total_bytes drift"
            );
            assert!(
                session.total_bytes <= limits.max_bytes,
                "session {id} total_bytes {} > max_bytes {}",
                session.total_bytes,
                limits.max_bytes
            );
        }
        assert_eq!(
            self.resources.len(),
            expected_refs.len(),
            "resource table orphan/missing count mismatch"
        );
        for (digest, stored) in &self.resources {
            let expected = expected_refs.get(digest).copied().unwrap_or(0);
            assert!(stored.refcount > 0, "zero refcount resource retained");
            assert_eq!(stored.refcount, expected, "refcount mismatch for digest");
        }
    }
}

fn plan_merge(
    session: &SessionEntry,
    resources: &HashMap<[u8; 32], StoredResource>,
    uploads: &[PreparedBinding],
    max_bytes: usize,
) -> Result<MergePlan, SessionError> {
    let mut total_bytes = session.total_bytes;
    let mut pending_existing: HashMap<usize, SlotUpdate> = HashMap::new();
    let mut pending_new_index: HashMap<BindingKey, usize> = HashMap::new();
    let mut pending_new: Vec<PreparedBinding> = Vec::new();

    for u in uploads {
        if let Some(&pos) = session.by_key.get(&u.key) {
            let (cur_digest, cur_bytes) = match pending_existing.get(&pos) {
                Some(upd) => (upd.digest, upd.bytes),
                None => {
                    let d = session.digests[pos];
                    (d, resources[&d].bytes)
                }
            };
            if cur_digest != u.digest {
                total_bytes = total_bytes
                    .saturating_sub(cur_bytes)
                    .saturating_add(u.bytes);
                pending_existing.insert(
                    pos,
                    SlotUpdate {
                        pos,
                        key: u.key.clone(),
                        digest: u.digest,
                        bytes: u.bytes,
                        body: u.body.clone(),
                    },
                );
            }
        } else if let Some(&new_idx) = pending_new_index.get(&u.key) {
            let slot = &mut pending_new[new_idx];
            if slot.digest != u.digest {
                total_bytes = total_bytes
                    .saturating_sub(slot.bytes)
                    .saturating_add(u.bytes);
                slot.digest = u.digest;
                slot.bytes = u.bytes;
                slot.body = u.body.clone();
            }
        } else {
            total_bytes = total_bytes.saturating_add(u.bytes);
            let new_idx = pending_new.len();
            pending_new_index.insert(u.key.clone(), new_idx);
            pending_new.push(PreparedBinding {
                key: u.key.clone(),
                digest: u.digest,
                bytes: u.bytes,
                body: u.body.clone(),
            });
        }
    }

    let mut existing_updates: Vec<_> = pending_existing
        .into_values()
        .filter(|upd| session.digests[upd.pos] != upd.digest)
        .collect();
    existing_updates.sort_by_key(|upd| upd.pos);

    let changed = !existing_updates.is_empty() || !pending_new.is_empty();
    if changed && total_bytes > max_bytes {
        return Err(SessionError::TooLarge);
    }

    Ok(MergePlan {
        changed,
        existing_updates,
        appends: pending_new,
        final_total_bytes: total_bytes,
    })
}

/// The distinct resources the store would hold, and their bytes, after the operations
/// admitted so far (`SessionLimits::max_total_bytes`): a batch's operations are admitted one
/// after another, each seeing those before it.
pub(super) struct Ledger<'a> {
    resources: &'a HashMap<[u8; 32], StoredResource>,
    /// (references, bytes) of each resource an admitted operation changed.
    changed: HashMap<[u8; 32], (usize, usize)>,
    total: usize,
}

impl<'a> Ledger<'a> {
    pub(super) fn new(resources: &'a HashMap<[u8; 32], StoredResource>, total: usize) -> Self {
        Self {
            resources,
            changed: HashMap::new(),
            total,
        }
    }

    fn held(&self, digest: &[u8; 32]) -> (usize, usize) {
        self.changed.get(digest).copied().unwrap_or_else(|| {
            self.resources
                .get(digest)
                .map_or((0, 0), |stored| (stored.refcount, stored.bytes))
        })
    }

    /// Takes the references `retains` adds and `releases` drops (in that order, as
    /// `MemoryState::apply_merge` does), unless the store would then hold more than `limit` bytes
    /// and more than it does now: then nothing is taken and the answer is false. With no
    /// limit (0; the same for every operation on a store) nothing needs counting.
    pub(super) fn admit(
        &mut self,
        retains: impl IntoIterator<Item = ([u8; 32], usize)>,
        releases: impl IntoIterator<Item = [u8; 32]>,
        limit: usize,
    ) -> bool {
        if limit == 0 {
            return true;
        }
        let before = self.total;
        let mut undo = Vec::new();
        for (digest, bytes) in retains {
            let (refs, held_bytes) = self.held(&digest);
            undo.push((digest, self.changed.get(&digest).copied()));
            if refs == 0 {
                self.total = self.total.saturating_add(bytes);
                self.changed.insert(digest, (1, bytes));
            } else {
                self.changed.insert(digest, (refs + 1, held_bytes));
            }
        }
        for digest in releases {
            let (refs, held_bytes) = self.held(&digest);
            if refs == 0 {
                continue;
            }
            undo.push((digest, self.changed.get(&digest).copied()));
            if refs == 1 {
                self.total = self.total.saturating_sub(held_bytes);
            }
            self.changed.insert(digest, (refs - 1, held_bytes));
        }
        if self.total <= limit || self.total <= before {
            return true;
        }
        for (digest, previous) in undo.into_iter().rev() {
            match previous {
                Some(previous) => self.changed.insert(digest, previous),
                None => self.changed.remove(&digest),
            };
        }
        self.total = before;
        false
    }

    pub(super) fn admit_start(
        &mut self,
        open_sessions: &mut usize,
        bindings: &[PreparedBinding],
        limits: SessionLimits,
    ) -> bool {
        if (limits.max_sessions > 0 && *open_sessions >= limits.max_sessions)
            || !self.admit(
                bindings.iter().map(|b| (b.digest, b.bytes)),
                [],
                limits.max_total_bytes,
            )
        {
            false
        } else {
            *open_sessions += 1;
            true
        }
    }

    /// `admit` for a merge into `session`: the resources it binds, less those it replaces.
    fn admit_merge(
        &mut self,
        session: &SessionEntry,
        plan: &MergePlan,
        limits: SessionLimits,
    ) -> bool {
        self.admit(
            plan.existing_updates
                .iter()
                .map(|u| (u.digest, u.bytes))
                .chain(plan.appends.iter().map(|b| (b.digest, b.bytes))),
            plan.existing_updates
                .iter()
                .map(|u| session.digests[u.pos])
                .collect::<Vec<_>>(),
            limits.max_total_bytes,
        )
    }
}

pub(super) fn now_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs() as i64
}

pub(super) fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as i64
}

pub(super) fn poisoned() -> SessionError {
    SessionError::Storage("Session store lock poisoned".into())
}

fn static_kind(kind: Option<&str>) -> Option<&'static str> {
    match kind {
        Some("ValueSet") => Some("ValueSet"),
        Some("CodeSystem") => Some("CodeSystem"),
        Some("ConceptMap") => Some("ConceptMap"),
        _ => None,
    }
}

pub(super) fn intern_kind(kind: String) -> Cow<'static, str> {
    match kind.as_str() {
        "ValueSet" => Cow::Borrowed("ValueSet"),
        "CodeSystem" => Cow::Borrowed("CodeSystem"),
        "ConceptMap" => Cow::Borrowed("ConceptMap"),
        _ => Cow::Owned(kind),
    }
}

pub(super) fn prepare_start_bindings(
    resources: &[&Value],
    max_bytes: usize,
) -> Result<(Vec<PreparedBinding>, usize, bool), SessionError> {
    let mut by_key: HashMap<BindingKey, usize> = HashMap::new();
    let mut bindings: Vec<PreparedBinding> = Vec::new();
    let mut total_bytes = 0usize;
    let mut changed = false;

    for resource in resources {
        let Some(kind) = static_kind(resource["resourceType"].as_str()) else {
            continue;
        };
        let key = fhirsmith_next::Indexed::binding_key(resource);
        let url = key.as_ref();
        if url.is_empty() {
            continue;
        }
        let version = resource["version"].as_str().unwrap_or_default();
        let raw = serde_json::to_string(resource).expect("JSON is serializable");
        let digest: [u8; 32] = <sha2::Sha256 as sha2::Digest>::digest(raw.as_bytes()).into();
        let bytes = raw.len();
        let binding_key = BindingKey {
            kind: Cow::Borrowed(kind),
            url: url.to_owned(),
            version: version.to_owned(),
        };
        if let Some(&pos) = by_key.get(&binding_key) {
            if bindings[pos].digest != digest {
                changed = true;
                total_bytes = total_bytes
                    .saturating_sub(bindings[pos].bytes)
                    .saturating_add(bytes);
                bindings[pos].digest = digest;
                bindings[pos].bytes = bytes;
                bindings[pos].body = Some(Arc::from(raw));
            }
        } else {
            changed = true;
            total_bytes = total_bytes.saturating_add(bytes);
            let pos = bindings.len();
            by_key.insert(binding_key.clone(), pos);
            bindings.push(PreparedBinding {
                key: binding_key,
                digest,
                bytes,
                body: Some(Arc::from(raw)),
            });
        }
    }

    if changed && total_bytes > max_bytes {
        return Err(SessionError::TooLarge);
    }

    Ok((bindings, total_bytes, changed))
}

pub(super) fn stage_uploads(uploads: &[Upload<'_>]) -> Vec<Option<StagedUpload>> {
    let mut staged = Vec::with_capacity(uploads.len());
    for u in uploads {
        let resource = u.value();
        let Some(kind) = static_kind(resource["resourceType"].as_str()) else {
            staged.push(None);
            continue;
        };
        let key = fhirsmith_next::Indexed::binding_key(resource);
        let url = key.as_ref();
        if url.is_empty() {
            staged.push(None);
            continue;
        }
        let version = resource["version"].as_str().unwrap_or_default();
        let read = u.known.is_none().then_some(u.read).flatten();
        let known_merged = u.known.map(|k| k.1).or(read.map(|r| r.0));
        let mut raw_text = None;
        let (digest, bytes) = known_merged.unwrap_or_else(|| {
            let raw = serde_json::to_string(resource).expect("JSON is serializable");
            let digest = (
                <sha2::Sha256 as sha2::Digest>::digest(raw.as_bytes()).into(),
                raw.len(),
            );
            raw_text = Some(raw);
            digest
        });
        staged.push(Some(StagedUpload {
            key: BindingKey {
                kind: Cow::Borrowed(kind),
                url: url.to_owned(),
                version: version.to_owned(),
            },
            digest,
            bytes,
            raw_text,
        }));
    }
    staged
}

pub(super) fn materialize_uploads(
    staged: Vec<Option<StagedUpload>>,
    uploads: &[Upload<'_>],
    existing_resources: &HashMap<[u8; 32], StoredResource>,
) -> Vec<PreparedBinding> {
    let mut prepared = Vec::new();
    for (item, u) in staged.into_iter().zip(uploads.iter()) {
        let Some(item) = item else {
            continue;
        };
        let body = if let Some(stored) = existing_resources.get(&item.digest) {
            stored.body.clone()
        } else {
            let read = u.known.is_none().then_some(u.read).flatten();
            let stored_text = read.map(|r| r.1);
            Some(match (stored_text, item.raw_text) {
                (Some(given), _) => Arc::from(given),
                (None, Some(raw)) => Arc::from(raw),
                (None, None) => match u.known {
                    Some((index, _)) => Arc::from(index.resource_with_concepts().to_string()),
                    None => Arc::from(u.value().to_string()),
                },
            })
        };
        prepared.push(PreparedBinding {
            key: item.key,
            digest: item.digest,
            bytes: item.bytes,
            body,
        });
    }
    prepared
}
