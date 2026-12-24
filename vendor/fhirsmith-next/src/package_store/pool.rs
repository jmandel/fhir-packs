//! Bounded read-only SQLite connection pools for package stores.
use super::error;
use crate::TxError;
use rusqlite::Connection;
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::{Arc, LazyLock, Mutex, Weak},
};

// Both layouts present the same provider tables to the reader. Standalone files
// retain their edition-compatible schema; these views are local to that connection.
const STANDALONE_VIEWS: &str = "
CREATE TEMP VIEW p_source AS SELECT 1 AS cs_idx,json FROM resource WHERE type='CodeSystem';
CREATE TEMP VIEW p_concept AS
 SELECT 1 AS cs_idx,x.ord,x.nest,c.code,c.active FROM x_fsn_concept x JOIN concept c ON c.id=x.id;
CREATE TEMP VIEW p_node AS
 SELECT 1 AS cs_idx,x.ord,n.json FROM x_fsn_concept x JOIN node_extra n ON n.id=x.id;
CREATE TEMP VIEW p_parent AS SELECT 1 AS cs_idx,* FROM x_fsn_parent;
CREATE TEMP VIEW p_child AS SELECT 1 AS cs_idx,* FROM x_fsn_child;
CREATE TEMP VIEW p_value AS SELECT 1 AS cs_idx,* FROM x_fsn_value;
CREATE TEMP VIEW p_word AS SELECT 1 AS cs_idx,* FROM x_fsn_word;
CREATE TEMP VIEW p_code AS SELECT 1 AS cs_idx,* FROM x_fsn_code;
CREATE TEMP VIEW p_known AS SELECT 1 AS cs_idx,* FROM x_fsn_known;
CREATE TEMP VIEW p_walk AS SELECT 1 AS cs_idx,value FROM x_fsn_meta WHERE key='walk';";

/// Maximum concurrent read-only SQLite connections opened lazily per reader pool.
const READER_POOL_LIMIT: usize = 4;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum ReaderKind {
    Consolidated,
    Standalone,
    ValueSet,
}

/// One lazy, bounded reader pool per store file (consolidated package stores, standalone
/// code-system stores, and value-set stores). Idle connections retain prepared SQL, not answers.
pub(super) struct ReaderPool {
    pub(super) path: PathBuf,
    pub(super) kind: ReaderKind,
    state: Mutex<(usize, Vec<Connection>)>,
    available: std::sync::Condvar,
}

pub(super) struct Reader<'a> {
    pool: &'a ReaderPool,
    db: Option<Connection>,
}

impl std::ops::Deref for Reader<'_> {
    type Target = Connection;

    fn deref(&self) -> &Connection {
        self.db.as_ref().unwrap()
    }
}

impl Drop for Reader<'_> {
    fn drop(&mut self) {
        if let Some(db) = self.db.take() {
            self.pool
                .state
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .1
                .push(db);
            self.pool.available.notify_one();
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn file_identity(path: &Path) -> Result<(u64, u64), TxError> {
    let meta = std::fs::metadata(path).map_err(error)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        Ok((meta.dev(), meta.ino()))
    }
    #[cfg(not(unix))]
    {
        let mtime = meta
            .modified()
            .ok()
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .map_or(0, |d| d.as_nanos() as u64);
        Ok((meta.len(), mtime))
    }
}

impl ReaderPool {
    pub(super) fn connect(path: &Path, kind: ReaderKind) -> Result<Connection, TxError> {
        let db = crate::edition::reader(path).map_err(error)?;
        crate::edition::plan_without_bound_values(&db).map_err(error)?;
        rusqlite::vtab::array::load_module(&db).map_err(error)?;
        match kind {
            ReaderKind::Consolidated => {
                db.set_prepared_statement_cache_capacity(32);
                crate::edition::set_read_only(&db, true).map_err(error)?;
            }
            ReaderKind::Standalone => {
                db.set_prepared_statement_cache_capacity(32);
                db.execute_batch(STANDALONE_VIEWS).map_err(error)?;
                crate::edition::set_read_only(&db, true).map_err(error)?;
            }
            ReaderKind::ValueSet => {
                db.set_prepared_statement_cache_capacity(16);
                crate::edition::set_read_only(&db, true).map_err(error)?;
            }
        }
        Ok(db)
    }

    pub(super) fn new(path: &Path, kind: ReaderKind, first: Connection) -> Arc<Self> {
        Arc::new(Self {
            path: path.to_owned(),
            kind,
            state: Mutex::new((1, vec![first])),
            available: std::sync::Condvar::new(),
        })
    }

    pub(super) fn shared(path: &Path) -> Result<Arc<Self>, TxError> {
        type PoolKey = (PathBuf, u64, u64);
        static POOLS: LazyLock<Mutex<HashMap<PoolKey, Weak<ReaderPool>>>> =
            LazyLock::new(Default::default);
        #[cfg(not(target_arch = "wasm32"))]
        let (dev, ino) = file_identity(path)?;
        #[cfg(target_arch = "wasm32")]
        let (dev, ino) = (0, 0);
        let key = (path.to_owned(), dev, ino);
        let mut pools = POOLS.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(pool) = pools.get(&key).and_then(Weak::upgrade) {
            return Ok(pool);
        }
        pools.retain(|_, pool| pool.strong_count() != 0);
        let pool = Self::new(
            path,
            ReaderKind::Consolidated,
            Self::connect(path, ReaderKind::Consolidated)?,
        );
        pools.insert(key, Arc::downgrade(&pool));
        Ok(pool)
    }

    pub(super) fn take(&self) -> Result<Reader<'_>, TxError> {
        let mut state = self.state.lock().map_err(error)?;
        let db = loop {
            if let Some(db) = state.1.pop() {
                break db;
            }
            if state.0 < READER_POOL_LIMIT {
                state.0 += 1;
                drop(state);
                match Self::connect(&self.path, self.kind) {
                    Ok(db) => break db,
                    Err(e) => {
                        self.state.lock().map_err(error)?.0 -= 1;
                        self.available.notify_one();
                        return Err(e);
                    }
                }
            }
            state = self.available.wait(state).map_err(error)?;
        };
        Ok(Reader {
            pool: self,
            db: Some(db),
        })
    }
}
