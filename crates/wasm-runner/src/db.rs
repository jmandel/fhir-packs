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
    conn: Mutex<Connection>,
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
        use rusqlite::{ffi, serialize::OwnedData};
        use std::ptr::NonNull;

        if len < 100 {
            return Err("invalid sqlite pack length".into());
        }
        let db = if paged {
            Connection::open_with_flags_and_vfs(
                format!("pack-{handle:08x}.sqlite"),
                OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
                "pack",
            )
            .map_err(|e| format!("open paged vfs: {e}"))?
        } else {
            let mut c = Connection::open_in_memory().map_err(|e| format!("open_in_memory: {e}"))?;
            let n = usize::try_from(len).map_err(|_| "pack size overflows usize".to_string())?;
            let ptr = NonNull::new(unsafe { ffi::sqlite3_malloc64(len as u64) }.cast::<u8>())
                .ok_or_else(|| "sqlite3_malloc64 failed".to_string())?;
            let bytes = unsafe { OwnedData::from_raw_nonnull(ptr, n) };
            if unsafe { crate::host::read_at(handle, 0, ptr.as_ptr(), n) } != 0 {
                return Err("host read_at failed during deserialize".into());
            }
            c.deserialize("main", bytes, true)
                .map_err(|e| format!("sqlite3_deserialize: {e}"))?;
            c
        };
        Self::configure(&db)?;
        Ok(Arc::new(Self {
            conn: Mutex::new(db),
            metrics: DbMetrics::default(),
            paged,
            db_bytes: len,
        }))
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
