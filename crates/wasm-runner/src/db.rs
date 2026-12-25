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

pub struct SharedDb {
    #[cfg(not(target_arch = "wasm32"))]
    conn: Mutex<Connection>,
    #[cfg(target_arch = "wasm32")]
    conn: std::sync::OnceLock<Result<Mutex<Connection>, String>>,
    #[cfg(target_arch = "wasm32")]
    pub meta: Arc<pack_compose::meta::LeafMeta>,
    #[cfg(target_arch = "wasm32")]
    handle: u32,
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

    #[cfg(target_arch = "wasm32")]
    pub fn open_wasm(handle: u32, len: i64, paged: bool) -> Result<Arc<Self>, String> {
        if !paged {
            return Err("expected SQZ".into());
        }
        Ok(Arc::new(Self {
            handle,
            meta: crate::verified::package(handle)?,
            conn: Default::default(),
            metrics: DbMetrics::default(),
            paged,
            db_bytes: len,
        }))
    }
    #[cfg(target_arch = "wasm32")]
    pub fn try_lock(&self) -> Option<MutexGuard<'_, Connection>> {
        self.conn
            .get_or_init(|| {
                let db = Connection::open_with_flags_and_vfs(
                    format!("pack-{:08x}.sqlite", self.handle),
                    OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
                    "pack",
                )
                .map_err(|e| e.to_string())?;
                Self::configure(&db)?;
                Ok(Mutex::new(db))
            })
            .as_ref()
            .ok()?
            .lock()
            .ok()
    }
    #[cfg(not(target_arch = "wasm32"))]
    pub fn open_file(path: &std::path::Path) -> Result<Arc<Self>, String> {
        let len = std::fs::metadata(path)
            .map_err(|e| format!("{}: {e}", path.display()))?
            .len() as i64;
        let db = Connection::open_with_flags(
            path,
            OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
        )
        .map_err(|e| format!("open {}: {e}", path.display()))?;
        Self::configure(&db)?;
        Ok(Arc::new(Self {
            conn: Mutex::new(db),
            metrics: DbMetrics::default(),
            paged: true,
            db_bytes: len,
        }))
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub fn lock(&self) -> MutexGuard<'_, Connection> {
        self.conn.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn snapshot(&self) -> MetricsSnapshot {
        #[cfg(target_arch = "wasm32")]
        let (vfs_read_calls, vfs_read_bytes) = crate::vfs::counters();
        #[cfg(not(target_arch = "wasm32"))]
        let (vfs_read_calls, vfs_read_bytes) = (0, 0);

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
