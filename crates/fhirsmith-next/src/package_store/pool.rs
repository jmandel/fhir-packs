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
    #[cfg(not(target_arch = "wasm32"))]
    virtual_key: Option<super::virtual_pack::Key>,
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
fn file_identity(path: &Path) -> Result<(u64, u64, u64), TxError> {
    let meta = std::fs::metadata(path).map_err(error)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        // A truncated inode still has the same identity. Never reuse its old mmap on reload.
        Ok((meta.dev(), meta.ino(), meta.len()))
    }
    #[cfg(not(unix))]
    {
        let mtime = meta
            .modified()
            .ok()
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .map_or(0, |d| d.as_nanos() as u64);
        Ok((0, mtime, meta.len()))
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
                crate::edition::configure_reader(&db, path).map_err(error)?;
            }
            ReaderKind::Standalone => {
                db.set_prepared_statement_cache_capacity(32);
                db.execute_batch(STANDALONE_VIEWS).map_err(error)?;
                crate::edition::configure_reader(&db, path).map_err(error)?;
            }
            ReaderKind::ValueSet => {
                db.set_prepared_statement_cache_capacity(16);
                crate::edition::configure_reader(&db, path).map_err(error)?;
            }
        }
        Ok(db)
    }

    pub(super) fn new(path: &Path, kind: ReaderKind, first: Connection) -> Arc<Self> {
        Arc::new(Self {
            path: path.to_owned(),
            kind,
            #[cfg(not(target_arch = "wasm32"))]
            virtual_key: super::virtual_pack::key(path),
            state: Mutex::new((1, vec![first])),
            available: std::sync::Condvar::new(),
        })
    }

    pub(super) fn shared(path: &Path) -> Result<Arc<Self>, TxError> {
        #[cfg(not(target_arch = "wasm32"))]
        if let Some(key) = super::virtual_pack::key(path) {
            if let Some(pool) = super::virtual_pack::get(key) {
                return Ok(pool);
            }
            let kind = ReaderKind::Consolidated;
            let pool = Self::new(path, kind, Self::connect(path, kind)?);
            super::virtual_pack::put(key, &pool);
            return Ok(pool);
        }
        #[cfg(not(target_arch = "wasm32"))]
        type PoolKey = (PathBuf, u64, u64, u64);
        #[cfg(target_arch = "wasm32")]
        type PoolKey = (PathBuf, u64, u64);
        static POOLS: LazyLock<Mutex<HashMap<PoolKey, Weak<ReaderPool>>>> =
            LazyLock::new(Default::default);
        #[cfg(not(target_arch = "wasm32"))]
        let key = {
            let (dev, ino, len) = file_identity(path)?;
            (path.to_owned(), dev, ino, len)
        };
        #[cfg(target_arch = "wasm32")]
        let key = (path.to_owned(), 0, 0);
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
        #[cfg(not(target_arch = "wasm32"))]
        if self.virtual_key != super::virtual_pack::key(&self.path) {
            return Err(error("stale or foreign pack reader"));
        }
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
            #[cfg(not(target_arch = "wasm32"))]
            if self.virtual_key.is_some() {
                return Err(error("nested pack reader limit exceeded"));
            }
            state = self.available.wait(state).map_err(error)?;
        };
        Ok(Reader {
            pool: self,
            db: Some(db),
        })
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod virtual_tests {
    use super::*;
    use crate::package_store::{PackHandle, virtual_pack};

    #[test]
    fn virtual_generation_and_nested_checkout() {
        let path = Path::new("pack-000000ab.sqlite");
        let guard = PackHandle::register(0xab).unwrap();
        assert!(virtual_pack::active(path));
        for name in [
            "pack-000000AB.sqlite",
            "./pack-000000ab.sqlite",
            "pack-000000ab.sqlite-wal",
            "pack-ab.sqlite",
            "pack-000000ac.sqlite",
        ] {
            assert!(!virtual_pack::active(Path::new(name)));
        }
        let pool = ReaderPool::new(
            path,
            ReaderKind::Consolidated,
            Connection::open_in_memory().unwrap(),
        );
        let key = virtual_pack::key(path).unwrap();
        virtual_pack::put(key, &pool);
        assert!(Arc::ptr_eq(&pool, &ReaderPool::shared(path).unwrap()));
        // Simulate all four leases on this owner, without requiring the runner VFS.
        {
            let mut state = pool.state.lock().unwrap();
            state.0 = READER_POOL_LIMIT;
            state.1.clear();
        }
        assert!(pool.take().is_err());
        drop(guard);
        let _new = PackHandle::register(0xab).unwrap();
        assert!(virtual_pack::get(key).is_none());
        assert!(pool.take().is_err());
    }

    #[test]
    fn same_named_disk_file() {
        // Isolate the cwd so the test cannot clobber an existing user file.
        let name = "pack-00000001.sqlite";
        if std::env::var_os("FHIR_PACK_DISK_TEST_CHILD").is_some() {
            let path = Path::new(name);
            assert!(!virtual_pack::active(path));
            let db = crate::edition::reader(path).unwrap();
            assert_eq!(
                db.query_row("PRAGMA user_version", [], |r| r.get::<_, u32>(0))
                    .unwrap(),
                37
            );
            return;
        }
        let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join(format!("../../target/disk-test-{}", std::process::id()));
        std::fs::create_dir(&dir).unwrap();
        let path = dir.join(name);
        Connection::open(&path)
            .unwrap()
            .execute_batch("PRAGMA user_version=37")
            .unwrap();
        let before = std::fs::read(&path).unwrap();
        let ok = std::process::Command::new(std::env::current_exe().unwrap())
            .current_dir(&dir)
            .env("FHIR_PACK_DISK_TEST_CHILD", "1")
            .arg("virtual_tests::same_named_disk_file")
            .status()
            .unwrap();
        assert!(ok.success());
        assert_eq!(std::fs::read(&path).unwrap(), before);
        std::fs::remove_file(path).unwrap();
        std::fs::remove_dir(dir).unwrap();
    }
}
