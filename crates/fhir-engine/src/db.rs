//! Shared read-only SQLite connection wrapper + live telemetry counters.

use rusqlite::{Connection, OpenFlags, config::DbConfig, vtab::array};
use std::sync::{
    Arc, Mutex, MutexGuard,
    atomic::{AtomicUsize, Ordering},
};

#[derive(Default)]
pub struct DbMetrics {
    pub lazy_resource_reads: AtomicUsize,
    pub lazy_bytes_inflated: AtomicUsize,
    pub sql_vs_lookups: AtomicUsize,
    pub sql_cs_lookups: AtomicUsize,
    pub sql_vs_hits: AtomicUsize,
    pub sql_cs_hits: AtomicUsize,
}

#[derive(Debug, Clone, Copy, Default)]
pub struct MetricsSnapshot {
    pub lazy_resource_reads: usize,
    pub lazy_bytes_inflated: usize,
    pub sql_vs_lookups: usize,
    pub sql_cs_lookups: usize,
    pub sql_vs_hits: usize,
    pub sql_cs_hits: usize,
    pub vfs_read_calls: usize,
    pub vfs_read_bytes: usize,
}

#[derive(Clone)]
pub(crate) enum Source {
    #[cfg(feature = "seekable")]
    Seekable(u32),
    #[cfg(not(target_arch = "wasm32"))]
    Disk(std::path::PathBuf, Arc<pack_compose::meta::LeafMeta>),
}
impl Source {
    pub fn path(&self) -> std::path::PathBuf {
        match self {
            #[cfg(feature = "seekable")]
            Self::Seekable(h) => format!("pack-{h:08x}.sqlite").into(),
            #[cfg(not(target_arch = "wasm32"))]
            Self::Disk(path, _) => path.clone(),
        }
    }
    pub fn open(&self, len: i64) -> Result<Arc<SharedDb>, String> {
        let meta = match self {
            #[cfg(feature = "seekable")]
            Self::Seekable(h) => crate::verified::package(*h)?,
            #[cfg(not(target_arch = "wasm32"))]
            Self::Disk(_, meta) => meta.clone(),
        };
        Ok(Arc::new(SharedDb {
            source: self.clone(),
            meta,
            conn: Default::default(),
            metrics: Default::default(),
            paged: true,
            db_bytes: len,
        }))
    }
}
pub struct SharedDb {
    conn: std::sync::OnceLock<Result<Mutex<Connection>, String>>,
    pub meta: Arc<pack_compose::meta::LeafMeta>,
    source: Source,
    pub metrics: DbMetrics,
    pub paged: bool,
    pub db_bytes: i64,
}

impl SharedDb {
    fn configure(db: &Connection) -> Result<(), String> {
        db.set_db_config(DbConfig::SQLITE_DBCONFIG_ENABLE_QPSG, true)
            .map_err(|e| format!("SQLITE_DBCONFIG_ENABLE_QPSG: {e}"))?;
        db.set_prepared_statement_cache_capacity(128);
        db.execute_batch("PRAGMA query_only=ON; PRAGMA temp_store=MEMORY; PRAGMA cache_size=-768;")
            .map_err(|e| format!("PRAGMA init: {e}"))?;
        array::load_module(db).map_err(|e| format!("rarray load: {e}"))?;
        Ok(())
    }

    pub fn try_lock(&self) -> Option<MutexGuard<'_, Connection>> {
        self.conn
            .get_or_init(|| {
                let flags = OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX;
                let db = match &self.source {
                    #[cfg(feature = "seekable")]
                    Source::Seekable(_) => {
                        Connection::open_with_flags_and_vfs(self.source.path(), flags, "pack")
                    }
                    #[cfg(not(target_arch = "wasm32"))]
                    Source::Disk(p, _) => Connection::open_with_flags(p, flags),
                }
                .map_err(|e| e.to_string())?;
                Self::configure(&db)?;
                Ok(Mutex::new(db))
            })
            .as_ref()
            .ok()?
            .lock()
            .ok()
    }
    pub fn snapshot(&self) -> MetricsSnapshot {
        let (vfs_read_calls, vfs_read_bytes) = match self.source {
            #[cfg(feature = "seekable")]
            Source::Seekable(_) => crate::vfs::counters(),
            #[cfg(not(target_arch = "wasm32"))]
            Source::Disk(..) => (0, 0),
        };

        MetricsSnapshot {
            lazy_resource_reads: self.metrics.lazy_resource_reads.load(Ordering::Relaxed),
            lazy_bytes_inflated: self.metrics.lazy_bytes_inflated.load(Ordering::Relaxed),
            sql_vs_lookups: self.metrics.sql_vs_lookups.load(Ordering::Relaxed),
            sql_cs_lookups: self.metrics.sql_cs_lookups.load(Ordering::Relaxed),
            sql_vs_hits: self.metrics.sql_vs_hits.load(Ordering::Relaxed),
            sql_cs_hits: self.metrics.sql_cs_hits.load(Ordering::Relaxed),
            vfs_read_calls,
            vfs_read_bytes,
        }
    }
}
