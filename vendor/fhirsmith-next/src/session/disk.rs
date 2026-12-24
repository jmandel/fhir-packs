use super::{
    SessionError,
    state::{
        BindingKey, Fate, Ledger, MemoryState, MergePlan, PinnedBinding, PreparedBinding,
        SessionEntry, SessionLimits, intern_kind, now_secs, poisoned,
    },
};
use rusqlite::{
    Connection, ErrorCode, OpenFlags, OptionalExtension, Transaction, TransactionBehavior, params,
};
use std::{
    collections::{HashMap, HashSet, VecDeque},
    path::{Path, PathBuf},
    sync::{
        Arc, Condvar, Mutex, MutexGuard, OnceLock, PoisonError, RwLock, Weak,
        atomic::{AtomicBool, AtomicI64, Ordering},
    },
    time::Duration,
};

/// Maximum concurrent read-only SQLite connections opened lazily by `DiskBackend`
/// (shared across all scopes opened on the same SQLite file).
const SESSION_READER_POOL_LIMIT: usize = 8;
const MAX_BATCH_SIZE: usize = 64;

pub(super) fn is_busy_error(error: &rusqlite::Error) -> bool {
    matches!(
        error.sqlite_error_code(),
        Some(ErrorCode::DatabaseBusy | ErrorCode::DatabaseLocked)
    )
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
enum FileKey {
    #[cfg(unix)]
    Inode(u64, u64),
    Path(PathBuf),
}

fn file_key(path: &Path) -> Option<FileKey> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if let Ok(meta) = std::fs::metadata(path) {
            return Some(FileKey::Inode(meta.dev(), meta.ino()));
        }
    }
    std::fs::canonicalize(path).ok().map(FileKey::Path)
}

fn shared_backends() -> &'static Mutex<HashMap<FileKey, Weak<DiskBackend>>> {
    static REGISTRY: OnceLock<Mutex<HashMap<FileKey, Weak<DiskBackend>>>> = OnceLock::new();
    REGISTRY.get_or_init(|| Mutex::new(HashMap::new()))
}

/// Lazy, bounded pool of read-only SQLite connections (`query_only=ON`, QPSG enabled)
/// for concurrent `read_body` lookups in `DiskBackend`.
pub(super) struct SessionReaderPool {
    path: PathBuf,
    state: Mutex<(usize, Vec<Connection>)>,
    available: Condvar,
}

pub(super) struct SessionReaderGuard<'a> {
    pool: &'a SessionReaderPool,
    conn: Option<Connection>,
}

impl std::ops::Deref for SessionReaderGuard<'_> {
    type Target = Connection;

    fn deref(&self) -> &Connection {
        self.conn.as_ref().expect("reader held until drop")
    }
}

impl Drop for SessionReaderGuard<'_> {
    fn drop(&mut self) {
        if let Some(conn) = self.conn.take() {
            lock(&self.pool.state).1.push(conn);
            self.pool.available.notify_one();
        }
    }
}

impl SessionReaderPool {
    fn connect(path: &Path) -> rusqlite::Result<Connection> {
        let reader = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
        reader.busy_timeout(Duration::from_secs(5))?;
        reader.set_prepared_statement_cache_capacity(16);
        reader.set_db_config(
            rusqlite::config::DbConfig::SQLITE_DBCONFIG_ENABLE_QPSG,
            true,
        )?;
        reader.execute_batch("PRAGMA query_only = ON;")?;
        Ok(reader)
    }

    fn open(path: &Path) -> rusqlite::Result<Self> {
        let first = Self::connect(path)?;
        Ok(Self {
            path: path.to_owned(),
            state: Mutex::new((1, vec![first])),
            available: Condvar::new(),
        })
    }

    pub(super) fn take(&self) -> rusqlite::Result<SessionReaderGuard<'_>> {
        let mut state = lock(&self.state);
        let conn = loop {
            if let Some(conn) = state.1.pop() {
                break conn;
            }
            if state.0 < SESSION_READER_POOL_LIMIT {
                state.0 += 1;
                drop(state);
                match Self::connect(&self.path) {
                    Ok(conn) => break conn,
                    Err(err) => {
                        lock(&self.state).0 -= 1;
                        self.available.notify_one();
                        return Err(err);
                    }
                }
            }
            state = self
                .available
                .wait(state)
                .unwrap_or_else(PoisonError::into_inner);
        };
        Ok(SessionReaderGuard {
            pool: self,
            conn: Some(conn),
        })
    }
}

/// Leader-follower group-commit backend for disk-backed SQLite persistence.
///
/// All `SessionStore` scopes opened on the same SQLite file share a single `DiskBackend`
/// (one write connection, one batch queue, one reader pool), so concurrent mutators across
/// `/r3`, `/r4`, `/r5` and `/r6` coalesce into a single SQLite `IMMEDIATE` transaction
/// without competing on SQLite's file lock. Read-only `snapshot` and `check` calls never
/// touch the write queue; they read resource texts through `readers`.
pub(super) struct DiskBackend {
    pub(super) queue: Mutex<BatchQueue>,
    pub(super) cv: Condvar,
    pub(super) conn: Mutex<Connection>,
    pub(super) readers: SessionReaderPool,
}

pub(super) struct ScopeTarget {
    pub(super) state: Arc<RwLock<MemoryState>>,
    pub(super) scope: Arc<str>,
    pub(super) ttl: i64,
    pub(super) limits: SessionLimits,
    pub(super) orphaned: Arc<AtomicBool>,
}

impl ScopeTarget {
    fn state_key(&self) -> usize {
        Arc::as_ptr(&self.state) as usize
    }
}

pub(super) struct QueuedOp {
    pub(super) op: DiskOp,
    pub(super) target: ScopeTarget,
    pub(super) slot: ResultSlot,
}

pub(super) struct BatchQueue {
    pub(super) leader_active: bool,
    pub(super) pending: VecDeque<QueuedOp>,
}

type ResultSlot = Arc<Mutex<Option<DiskResult>>>;

pub(super) enum DiskOp {
    Start {
        id: String,
        sealed: bool,
        bindings: Vec<PreparedBinding>,
        total_bytes: usize,
        changed: bool,
    },
    Merge {
        id: String,
        uploads: Vec<PreparedBinding>,
    },
    End {
        id: String,
    },
    Prune,
    FlushTouched,
}

impl DiskOp {
    fn session_id(&self) -> Option<&str> {
        match self {
            Self::Start { id, .. } | Self::Merge { id, .. } | Self::End { id } => Some(id),
            Self::Prune | Self::FlushTouched => None,
        }
    }
}

/// The outcome of an operation. A `Merge` gives the session's sealed flag and its pinned
/// bindings, or none when a resource it reuses is no longer stored (the session changed
/// since the request read it: the request reads it again); the others give none.
pub(super) type DiskResult = Result<Option<(bool, Vec<PinnedBinding>)>, SessionError>;

enum CommittedDelta {
    Start {
        id: String,
        sealed: bool,
        now: i64,
        bindings: Vec<PreparedBinding>,
        total_bytes: usize,
        revision: i64,
    },
    Merge {
        id: String,
        sealed: bool,
        now: i64,
        plan: MergePlan,
    },
    End {
        id: String,
        now: i64,
    },
    /// `End` of a session that is unknown, closed or expired
    Nothing,
    Failed(SessionError),
}

impl CommittedDelta {
    fn writes(&self) -> bool {
        match self {
            Self::Start { .. } | Self::End { .. } => true,
            Self::Merge { plan, .. } => plan.changed,
            Self::Nothing | Self::Failed(_) => false,
        }
    }
}

/// Locks a mutex whether or not a thread panicked holding it: the queue, the result slots
/// and the connections stay consistent (a transaction is rolled back as it is dropped).
pub(super) fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

struct LeaderGuard<'a>(&'a DiskBackend);

impl Drop for LeaderGuard<'_> {
    fn drop(&mut self) {
        lock(&self.0.queue).leader_active = false;
        self.0.cv.notify_all();
    }
}

fn take_non_conflicting_batch(pending: &mut VecDeque<QueuedOp>) -> Vec<QueuedOp> {
    if pending.len() == 1 {
        return pending.pop_front().into_iter().collect();
    }
    let mut batch = Vec::with_capacity(pending.len().min(MAX_BATCH_SIZE));
    let mut seen: HashSet<(usize, String)> = HashSet::new();
    let mut deferred = VecDeque::new();

    while let Some(item) = pending.pop_front() {
        match item.op.session_id() {
            None => {
                // Barrier op (`Prune` / `FlushTouched`): runs alone in FIFO order.
                if batch.is_empty() {
                    batch.push(item);
                    break;
                } else {
                    deferred.push_back(item);
                    break;
                }
            }
            Some(id) => {
                let key = (item.target.state_key(), id.to_owned());
                if batch.len() < MAX_BATCH_SIZE && !seen.contains(&key) {
                    seen.insert(key);
                    batch.push(item);
                } else {
                    deferred.push_back(item);
                }
            }
        }
    }

    // Put any deferred items back at the front in their original relative order.
    while let Some(item) = deferred.pop_back() {
        pending.push_front(item);
    }
    batch
}

/// Writes the deltas (potentially spanning multiple scopes) in one transaction; false,
/// writing nothing, when a merge reuses a resource text that is no longer stored (`store_text`).
fn write_deltas(
    conn: &mut Connection,
    deltas: &[(&str, &CommittedDelta)],
) -> rusqlite::Result<bool> {
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    for (scope, delta) in deltas {
        if !write_delta_sql(&tx, scope, delta)? {
            return Ok(false);
        }
    }
    tx.commit()?;
    Ok(true)
}

/// Stores a resource's text unless it is stored already; false when it is not stored and
/// the binding came without it (it reused a text that was released and pruned since).
fn store_text(
    tx: &Transaction<'_>,
    digest: [u8; 32],
    body: Option<&str>,
    bytes: usize,
) -> rusqlite::Result<bool> {
    let stored: bool = tx
        .prepare_cached("SELECT EXISTS(SELECT 1 FROM resources WHERE digest = ?1)")?
        .query_row([digest.as_slice()], |row| row.get(0))?;
    if stored {
        return Ok(true);
    }
    let Some(body) = body else {
        return Ok(false);
    };
    tx.prepare_cached("INSERT INTO resources VALUES (?1, ?2, ?3)")?
        .execute(params![digest.as_slice(), body, bytes])?;
    Ok(true)
}

/// Applies a committed delta to the memory state; the operation's result.
fn apply_delta(
    guard: &mut MemoryState,
    delta: CommittedDelta,
    released_any: &mut bool,
) -> DiskResult {
    match delta {
        CommittedDelta::Start {
            id,
            sealed,
            now,
            bindings,
            total_bytes,
            revision,
        } => {
            guard.apply_start(id, sealed, now, bindings, total_bytes, revision);
            Ok(None)
        }
        CommittedDelta::Merge {
            id,
            sealed,
            now,
            plan,
        } => {
            let persisted = plan.changed;
            let (released, pinned) = guard.apply_merge(&id, plan, now, persisted);
            *released_any |= released;
            Ok(Some((sealed, pinned)))
        }
        CommittedDelta::End { id, now } => {
            *released_any |= guard.apply_end(&id, now);
            Ok(None)
        }
        CommittedDelta::Nothing => Ok(None),
        CommittedDelta::Failed(err) => Err(err),
    }
}

impl DiskBackend {
    pub(super) fn open(path: &Path, scope: &str) -> rusqlite::Result<(Arc<Self>, MemoryState)> {
        let mut registry = lock(shared_backends());
        registry.retain(|_, weak| weak.strong_count() > 0);
        if let Some(key) = file_key(path)
            && let Some(existing) = registry.get(&key).and_then(Weak::upgrade)
        {
            drop(registry);
            let conn = lock(&existing.conn);
            let memory = load_from_db(&conn, scope)?;
            drop(conn);
            return Ok((existing, memory));
        }

        let connection = Connection::open(path)?;
        connection.busy_timeout(Duration::from_secs(5))?;
        // (every statement a request runs is kept prepared: more than rusqlite's default 16)
        connection.set_prepared_statement_cache_capacity(32);
        // Plan each statement once, not again each time new values are bound.
        connection.set_db_config(
            rusqlite::config::DbConfig::SQLITE_DBCONFIG_ENABLE_QPSG,
            true,
        )?;
        // (`synchronous` stays SQLite's default, FULL: a change a client was told of
        // survives a power loss)
        connection.execute_batch(
            "PRAGMA foreign_keys = ON;
             PRAGMA journal_mode = WAL;
             PRAGMA temp_store = MEMORY;
             PRAGMA journal_size_limit = 8388608;
             CREATE TABLE IF NOT EXISTS sessions(
                id TEXT PRIMARY KEY, scope TEXT NOT NULL, touched INTEGER NOT NULL,
                sealed INTEGER NOT NULL, revision INTEGER NOT NULL, fate TEXT
             );
             CREATE INDEX IF NOT EXISTS session_idle ON sessions(scope, fate, touched);
             CREATE TABLE IF NOT EXISTS resources(
                digest BLOB PRIMARY KEY, body TEXT NOT NULL, bytes INTEGER NOT NULL
             );
             CREATE TABLE IF NOT EXISTS bindings(
                ordinal INTEGER PRIMARY KEY,
                session TEXT NOT NULL REFERENCES sessions(id) ON DELETE CASCADE,
                kind TEXT NOT NULL, url TEXT NOT NULL, version TEXT NOT NULL,
                digest BLOB NOT NULL REFERENCES resources(digest),
                UNIQUE(session, kind, url, version)
             );
             CREATE INDEX IF NOT EXISTS bindings_digest ON bindings(digest);",
        )?;
        let memory = load_from_db(&connection, scope)?;
        let readers = SessionReaderPool::open(path)?;
        let backend = Arc::new(Self {
            queue: Mutex::new(BatchQueue {
                leader_active: false,
                pending: VecDeque::new(),
            }),
            cv: Condvar::new(),
            conn: Mutex::new(connection),
            readers,
        });
        if let Some(key) = file_key(path) {
            registry.insert(key, Arc::downgrade(&backend));
        }
        drop(registry);
        Ok((backend, memory))
    }

    /// The text of a stored resource; none when it is no longer stored.
    pub(super) fn read_body(&self, digest: [u8; 32]) -> Result<Option<String>, SessionError> {
        let reader = self.readers.take()?;
        Ok(reader
            .prepare_cached("SELECT body FROM resources WHERE digest = ?1")?
            .query_row([digest.as_slice()], |row| row.get(0))
            .optional()?)
    }

    pub(super) fn submit(&self, op: DiskOp, target: ScopeTarget) -> DiskResult {
        let slot: ResultSlot = Arc::new(Mutex::new(None));
        let mut q = lock(&self.queue);
        q.pending.push_back(QueuedOp {
            op,
            target,
            slot: Arc::clone(&slot),
        });
        loop {
            if let Some(res) = lock(&slot).take() {
                return res;
            }
            if !q.leader_active {
                q.leader_active = true;
                let batch = take_non_conflicting_batch(&mut q.pending);
                drop(q);
                let _guard = LeaderGuard(self);
                let slots: Vec<ResultSlot> =
                    batch.iter().map(|item| Arc::clone(&item.slot)).collect();
                let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    self.execute_batch(batch)
                }));
                // (a panic leaves the batch without results: each of its operations fails,
                // and no thread waits for a result that will not come)
                for slot in slots {
                    lock(&slot).get_or_insert_with(|| {
                        Err(SessionError::Storage(
                            "Session store operation failed".into(),
                        ))
                    });
                }
                drop(_guard);
                q = lock(&self.queue);
                continue;
            }
            q = self.cv.wait(q).unwrap_or_else(PoisonError::into_inner);
        }
    }

    fn execute_batch(&self, batch: Vec<QueuedOp>) {
        if batch.len() == 1 && matches!(batch[0].op, DiskOp::Prune | DiskOp::FlushTouched) {
            let item = batch.into_iter().next().unwrap();
            let res = match item.op {
                DiskOp::Prune => self.execute_prune(&item.target),
                _ => self.execute_flush_touched(&item.target),
            };
            *lock(&item.slot) = Some(res.map(|()| None));
            return;
        }

        let mut conn = lock(&self.conn);
        let now = now_secs();
        let len = batch.len();
        let mut ops: Vec<Option<DiskOp>> = Vec::with_capacity(len);
        let mut targets: Vec<ScopeTarget> = Vec::with_capacity(len);
        let mut slots: Vec<ResultSlot> = Vec::with_capacity(len);
        for item in batch {
            ops.push(Some(item.op));
            targets.push(item.target);
            slots.push(item.slot);
        }

        // Group batch indices by scope `MemoryState` identity so we acquire each scope's
        // read/write lock at most once and never hold two scope locks concurrently.
        let mut scope_groups: Vec<(usize, Vec<usize>)> = Vec::new();
        for (idx, target) in targets.iter().enumerate() {
            let key = target.state_key();
            if let Some((_, indices)) = scope_groups.iter_mut().find(|(k, _)| *k == key) {
                indices.push(idx);
            } else {
                scope_groups.push((key, vec![idx]));
            }
        }

        // Validate ops against each scope's current in-memory state under a brief read lock,
        // then release the read lock before touching SQLite so concurrent read-only
        // `snapshot`/`check` calls are never blocked by disk I/O.
        let mut planned: Vec<Option<CommittedDelta>> = (0..len).map(|_| None).collect();
        for (_, indices) in &scope_groups {
            let first = &targets[indices[0]];
            let Ok(guard) = first.state.read() else {
                for &idx in indices {
                    planned[idx] = Some(CommittedDelta::Failed(poisoned()));
                }
                continue;
            };
            let mut batch_open = guard.open_sessions;
            let mut ledger = Ledger::new(&guard.resources, guard.total_stored_bytes);
            for &idx in indices {
                let target = &targets[idx];
                let op = ops[idx].take().expect("op present once");
                planned[idx] = Some(match op {
                    DiskOp::Start {
                        id,
                        sealed,
                        bindings,
                        total_bytes,
                        changed,
                    } => {
                        if !ledger.admit_start(&mut batch_open, &bindings, target.limits) {
                            CommittedDelta::Failed(SessionError::StoreFull)
                        } else {
                            CommittedDelta::Start {
                                id,
                                sealed,
                                now,
                                bindings,
                                total_bytes,
                                revision: i64::from(changed),
                            }
                        }
                    }
                    DiskOp::Merge { id, uploads } => match guard.plan_merge_op(
                        &id,
                        &uploads,
                        now,
                        target.ttl,
                        target.limits,
                        &mut ledger,
                    ) {
                        Ok((sealed, plan)) => CommittedDelta::Merge {
                            id,
                            sealed,
                            now,
                            plan,
                        },
                        Err(e) => CommittedDelta::Failed(e),
                    },
                    DiskOp::End { id } => match guard.sessions.get(&id) {
                        Some(session) if session.check_active(now, target.ttl).is_ok() => {
                            batch_open = batch_open.saturating_sub(1);
                            ledger.admit(
                                [],
                                session.digests.iter().copied(),
                                target.limits.max_total_bytes,
                            );
                            CommittedDelta::End { id, now }
                        }
                        // Already unknown, closed, or expired: no-op.
                        _ => CommittedDelta::Nothing,
                    },
                    // (a barrier op runs alone: `take_non_conflicting_batch`)
                    DiskOp::Prune | DiskOp::FlushTouched => {
                        CommittedDelta::Failed(SessionError::Storage("Unbatched operation".into()))
                    }
                });
            }
        }
        let mut planned: Vec<CommittedDelta> = planned
            .into_iter()
            .map(|d| d.expect("every op planned"))
            .collect();

        // One transaction for the whole multi-scope batch, applied to memory as it commits.
        let mut results: Vec<Option<DiskResult>> = (0..len).map(|_| None).collect();
        let writers = planned.iter().filter(|delta| delta.writes()).count();
        let together = if writers == 0 {
            Ok(true)
        } else {
            let pairs: Vec<(&str, &CommittedDelta)> = targets
                .iter()
                .zip(planned.iter())
                .map(|(t, d)| (t.scope.as_ref(), d))
                .collect();
            write_deltas(&mut conn, &pairs)
        };
        if let Ok(true) = together {
            let mut planned_opts: Vec<Option<CommittedDelta>> =
                planned.into_iter().map(Some).collect();
            for (_, indices) in &scope_groups {
                let first = &targets[indices[0]];
                let mut released_any = false;
                match first.state.write() {
                    Ok(mut guard) => {
                        for &idx in indices {
                            let delta = planned_opts[idx].take().expect("delta present once");
                            results[idx] = Some(apply_delta(&mut guard, delta, &mut released_any));
                        }
                    }
                    Err(_) => {
                        for &idx in indices {
                            results[idx] = Some(Err(poisoned()));
                        }
                    }
                }
                if released_any {
                    first.orphaned.store(true, Ordering::Relaxed);
                }
            }
        } else {
            // When it fails, each operation is written in its own transaction, so that one
            // operation's error fails only that operation (as when each request had its own
            // transaction); unless the database is busy, which would fail each again after
            // its own wait. Each is applied to memory right after its commit, so a panic in a
            // later one leaves memory in step with the database.
            let mut batch_error: Option<(bool, String)> = match &together {
                Err(error) if is_busy_error(error) => Some((true, error.to_string())),
                Err(error) if writers == 1 => Some((false, error.to_string())),
                _ => None,
            };
            for (idx, (target, delta)) in targets.into_iter().zip(planned.drain(..)).enumerate() {
                let written: Result<bool, SessionError> = if !delta.writes() {
                    Ok(true)
                } else if let Some((is_busy, msg)) = &batch_error {
                    Err(if *is_busy {
                        SessionError::Busy(msg.clone())
                    } else {
                        SessionError::Storage(msg.clone())
                    })
                } else {
                    write_deltas(&mut conn, &[(target.scope.as_ref(), &delta)]).map_err(|error| {
                        let busy = is_busy_error(&error);
                        let msg = error.to_string();
                        if busy {
                            batch_error = Some((true, msg.clone()));
                            SessionError::Busy(msg)
                        } else {
                            SessionError::Storage(msg)
                        }
                    })
                };
                let mut released_any = false;
                results[idx] = Some(match written {
                    Ok(true) => match target.state.write() {
                        Ok(mut guard) => apply_delta(&mut guard, delta, &mut released_any),
                        Err(_) => Err(poisoned()),
                    },
                    // (a merge that reused a text no longer stored: its request reads the
                    // session again, and sends the text)
                    Ok(false) => Ok(None),
                    Err(error) => Err(error),
                });
                if released_any {
                    target.orphaned.store(true, Ordering::Relaxed);
                }
            }
        }
        for (slot, res) in slots.into_iter().zip(results) {
            *lock(&slot) = Some(res.expect("every op produced a result"));
        }
    }

    fn execute_prune(&self, target: &ScopeTarget) -> Result<(), SessionError> {
        let now = now_secs();
        let plan = {
            let guard = target.state.read().map_err(|_| poisoned())?;
            guard.plan_prune(now, target.ttl, target.limits.max_tombstones(), true)
        };

        let has_orphans = target.orphaned.load(Ordering::Relaxed);
        if plan.is_empty() && !has_orphans {
            return Ok(());
        }

        let mut conn = lock(&self.conn);
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        {
            let mut touch_stmt =
                tx.prepare_cached("UPDATE sessions SET touched = ?1 WHERE id = ?2")?;
            for (id, touched) in &plan.dirty_touches {
                touch_stmt.execute(params![touched, id])?;
            }
            let mut del_bindings = tx.prepare_cached("DELETE FROM bindings WHERE session = ?1")?;
            let mut mark_expired = tx.prepare_cached(
                "UPDATE sessions SET fate = 'expired', touched = ?1 WHERE id = ?2",
            )?;
            for id in &plan.to_expire {
                del_bindings.execute([id])?;
                mark_expired.execute(params![now, id])?;
            }
            let mut del_session =
                tx.prepare_cached("DELETE FROM sessions WHERE id = ?1 AND scope = ?2")?;
            for id in &plan.to_delete {
                del_session.execute(params![id, target.scope.as_ref()])?;
            }
        }
        if !plan.to_expire.is_empty() || !plan.to_delete.is_empty() || has_orphans {
            tx.execute(
                "DELETE FROM resources WHERE NOT EXISTS
                 (SELECT 1 FROM bindings WHERE bindings.digest = resources.digest)",
                [],
            )?;
        }
        tx.commit()?;

        {
            let mut guard = target.state.write().map_err(|_| poisoned())?;
            guard.apply_prune(plan, now);
        }
        target.orphaned.store(false, Ordering::Relaxed);
        Ok(())
    }

    fn execute_flush_touched(&self, target: &ScopeTarget) -> Result<(), SessionError> {
        let dirty_touches = {
            let guard = target.state.read().map_err(|_| poisoned())?;
            guard.collect_dirty_touches()
        };
        if dirty_touches.is_empty() {
            return Ok(());
        }
        let mut conn = lock(&self.conn);
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        {
            let mut touch_stmt =
                tx.prepare_cached("UPDATE sessions SET touched = ?1 WHERE id = ?2")?;
            for (id, touched) in &dirty_touches {
                touch_stmt.execute(params![touched, id])?;
            }
        }
        tx.commit()?;
        let mut guard = target.state.write().map_err(|_| poisoned())?;
        guard.mark_db_touched(dirty_touches);
        Ok(())
    }
}

fn write_delta_sql(
    tx: &Transaction<'_>,
    scope: &str,
    delta: &CommittedDelta,
) -> rusqlite::Result<bool> {
    match delta {
        CommittedDelta::Start {
            id,
            sealed,
            now,
            bindings,
            revision,
            ..
        } => {
            tx.prepare_cached("INSERT INTO sessions VALUES (?1, ?2, ?3, ?4, ?5, NULL)")?
                .execute(params![id, scope, now, sealed, revision])?;
            if !bindings.is_empty() {
                let mut insert_binding = tx.prepare_cached(
                    "INSERT INTO bindings(session, kind, url, version, digest) VALUES (?1, ?2, ?3, ?4, ?5)",
                )?;
                for b in bindings {
                    if !store_text(tx, b.digest, b.body.as_deref(), b.bytes)? {
                        return Ok(false);
                    }
                    insert_binding.execute(params![
                        id,
                        b.key.kind.as_ref(),
                        &b.key.url,
                        &b.key.version,
                        b.digest.as_slice(),
                    ])?;
                }
            }
        }
        CommittedDelta::Merge { id, now, plan, .. } if plan.changed => {
            let mut upsert_binding = tx.prepare_cached(
                "INSERT INTO bindings(session, kind, url, version, digest) VALUES (?1, ?2, ?3, ?4, ?5)
                 ON CONFLICT(session, kind, url, version) DO UPDATE SET digest = excluded.digest
                 WHERE bindings.digest != excluded.digest",
            )?;
            for upd in &plan.existing_updates {
                if !store_text(tx, upd.digest, upd.body.as_deref(), upd.bytes)? {
                    return Ok(false);
                }
                upsert_binding.execute(params![
                    id,
                    upd.key.kind.as_ref(),
                    &upd.key.url,
                    &upd.key.version,
                    upd.digest.as_slice(),
                ])?;
            }
            for b in &plan.appends {
                if !store_text(tx, b.digest, b.body.as_deref(), b.bytes)? {
                    return Ok(false);
                }
                upsert_binding.execute(params![
                    id,
                    b.key.kind.as_ref(),
                    &b.key.url,
                    &b.key.version,
                    b.digest.as_slice(),
                ])?;
            }
            tx.prepare_cached(
                "UPDATE sessions SET revision = revision + 1, touched = max(touched, ?1) WHERE id = ?2",
            )?
            .execute(params![now, id])?;
        }
        CommittedDelta::End { id, now } => {
            tx.prepare_cached("UPDATE sessions SET fate = 'closed', touched = ?1 WHERE id = ?2")?
                .execute(params![now, id])?;
            tx.prepare_cached("DELETE FROM bindings WHERE session = ?1")?
                .execute([id])?;
        }
        CommittedDelta::Merge { .. } | CommittedDelta::Nothing | CommittedDelta::Failed(_) => {}
    }
    Ok(true)
}

/// The scope's sessions and their bindings, without the resources' texts.
fn load_from_db(conn: &Connection, scope: &str) -> rusqlite::Result<MemoryState> {
    let mut mem = MemoryState::new(false);
    {
        let mut stmt = conn
            .prepare("SELECT id, touched, sealed, revision, fate FROM sessions WHERE scope = ?1")?;
        let mut rows = stmt.query([scope])?;
        while let Some(row) = rows.next()? {
            let id: String = row.get(0)?;
            let touched: i64 = row.get(1)?;
            let sealed: bool = row.get(2)?;
            let revision: i64 = row.get(3)?;
            let fate_str: Option<String> = row.get(4)?;
            let fate = match fate_str.as_deref() {
                None => None,
                Some("closed") => Some(Fate::Closed),
                Some(_) => Some(Fate::Expired),
            };
            if fate.is_none() {
                mem.open_sessions += 1;
            }
            mem.sessions.insert(
                id,
                SessionEntry {
                    sealed,
                    touched: AtomicI64::new(touched),
                    touched_ms: AtomicI64::new(touched.saturating_mul(1000)),
                    db_touched: touched,
                    revision,
                    fate,
                    digests: Vec::new(),
                    by_key: HashMap::new(),
                    total_bytes: 0,
                },
            );
        }
    }

    if mem.sessions.is_empty() {
        return Ok(mem);
    }

    {
        let mut stmt = conn.prepare(
            "SELECT b.session, b.kind, b.url, b.version, b.digest, r.bytes
             FROM bindings b
             JOIN sessions s ON s.id = b.session
             JOIN resources r ON r.digest = b.digest
             WHERE s.scope = ?1
             ORDER BY b.ordinal",
        )?;
        let mut rows = stmt.query([scope])?;
        while let Some(row) = rows.next()? {
            let session_id: String = row.get(0)?;
            let kind = intern_kind(row.get(1)?);
            let url: String = row.get(2)?;
            let version: String = row.get(3)?;
            let digest: [u8; 32] = row.get(4)?;
            let bytes: usize = row.get(5)?;
            mem.retain_resource(digest, None, bytes);
            if let Some(session) = mem.sessions.get_mut(&session_id) {
                let pos = session.digests.len();
                session.digests.push(digest);
                session
                    .by_key
                    .insert(BindingKey { kind, url, version }, pos);
                session.total_bytes += bytes;
            }
        }
    }

    Ok(mem)
}
