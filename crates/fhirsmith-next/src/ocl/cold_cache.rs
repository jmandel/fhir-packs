use crate::outbound::lock_unpoison;
use serde_json::Value;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// Default maximum number of rows kept in the SQLite cold cache.
const COLD_CACHE_MAX_ROWS: usize = 2048;

/// Optional SQLite cold cache for persisting OCL resources across process restarts.
pub(super) struct ColdCacheDb {
    pub(super) conn: Mutex<rusqlite::Connection>,
    ttl_secs: u64,
    max_rows: usize,
}

impl ColdCacheDb {
    fn init_conn(path: &Path) -> Result<rusqlite::Connection, rusqlite::Error> {
        let conn = rusqlite::Connection::open(path)?;
        conn.busy_timeout(Duration::from_secs(5))?;
        conn.execute_batch(
            "PRAGMA journal_mode=WAL;
             CREATE TABLE IF NOT EXISTS ocl_resources (
                 kind TEXT NOT NULL,
                 url TEXT NOT NULL,
                 version TEXT NOT NULL,
                 json TEXT NOT NULL,
                 fetched_at INTEGER NOT NULL,
                 PRIMARY KEY (kind, url, version)
             );
             CREATE INDEX IF NOT EXISTS idx_ocl_resources_fetched_at
                 ON ocl_resources (fetched_at);",
        )?;
        Ok(conn)
    }

    fn is_corrupt_sqlite_err(err: &rusqlite::Error) -> bool {
        matches!(
            err.sqlite_error_code(),
            Some(
                rusqlite::ErrorCode::NotADatabase
                    | rusqlite::ErrorCode::DatabaseCorrupt
                    | rusqlite::ErrorCode::SchemaChanged
            )
        )
    }

    fn remove_corrupt_files(path: &Path) {
        let _ = std::fs::remove_file(path);
        let mut wal = path.as_os_str().to_os_string();
        wal.push("-wal");
        let _ = std::fs::remove_file(&wal);
        let mut shm = path.as_os_str().to_os_string();
        shm.push("-shm");
        let _ = std::fs::remove_file(&shm);
    }

    /// Open (or recover from corruption) the optional SQLite cold cache.
    ///
    /// Corrupt cache files are wiped and recreated; if the path is completely unusable
    /// (e.g. unwritable permissions or a directory), returns `None` so OCL continues
    /// functioning in-memory without crashing startup (matches upstream `tx/ocl/`).
    pub(super) fn open(path: &Path, ttl_secs: u64) -> Option<Self> {
        Self::open_with_max_rows(path, ttl_secs, COLD_CACHE_MAX_ROWS)
    }

    pub(super) fn open_with_max_rows(path: &Path, ttl_secs: u64, max_rows: usize) -> Option<Self> {
        if let Some(parent) = path.parent()
            && !parent.as_os_str().is_empty()
            && std::fs::create_dir_all(parent).is_err()
        {
            return None;
        }
        let conn = match Self::init_conn(path) {
            Ok(c) => c,
            Err(e) if Self::is_corrupt_sqlite_err(&e) => {
                Self::remove_corrupt_files(path);
                Self::init_conn(path).ok()?
            }
            Err(_) => return None,
        };
        Some(Self {
            conn: Mutex::new(conn),
            ttl_secs,
            max_rows: max_rows.max(1),
        })
    }

    pub(super) fn get(&self, kind: &str, url: &str, version: &str) -> Option<Value> {
        let now = SystemTime::now().duration_since(UNIX_EPOCH).ok()?.as_secs() as i64;
        let conn = lock_unpoison(&self.conn);
        let row: Option<(String, i64)> = conn
            .query_row(
                "SELECT json, fetched_at FROM ocl_resources WHERE kind = ?1 AND url = ?2 AND version = ?3",
                rusqlite::params![kind, url, version],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .ok();
        let (json_str, fetched_at) = row?;
        if fetched_at <= 0 || now < fetched_at || now - fetched_at > self.ttl_secs as i64 {
            return None;
        }
        // Corrupt, oversized-depth, non-object, or wrong-resourceType cache entries are
        // ignored gracefully (matches upstream tx/ocl README).
        serde_json::from_str::<Value>(&json_str)
            .ok()
            .filter(|v| v.is_object() && v["resourceType"].as_str() == Some(kind))
    }

    pub(super) fn put(&self, kind: &str, url: &str, version: &str, value: &Value) {
        let Ok(now) = SystemTime::now().duration_since(UNIX_EPOCH) else {
            return;
        };
        let Ok(json_str) = serde_json::to_string(value) else {
            return;
        };
        let now_secs = now.as_secs() as i64;
        let conn = lock_unpoison(&self.conn);
        if let Err(err) = conn.execute(
            "INSERT OR REPLACE INTO ocl_resources (kind, url, version, json, fetched_at) VALUES (?1, ?2, ?3, ?4, ?5)",
            rusqlite::params![kind, url, version, json_str, now_secs],
        ) {
            eprintln!("ocl cold cache write failed: {err}");
            return;
        }
        let expiry_cutoff = now_secs.saturating_sub(self.ttl_secs as i64);
        if let Err(err) = conn.execute(
            "DELETE FROM ocl_resources WHERE fetched_at <= 0 OR fetched_at < ?1",
            rusqlite::params![expiry_cutoff],
        ) {
            eprintln!("ocl cold cache expired-row prune failed: {err}");
        }
        match conn.query_row("SELECT COUNT(*) FROM ocl_resources", [], |r| {
            r.get::<_, i64>(0)
        }) {
            Ok(count) if count > self.max_rows as i64 => {
                let excess = count - self.max_rows as i64;
                if let Err(err) = conn.execute(
                    "DELETE FROM ocl_resources WHERE rowid IN (
                         SELECT rowid FROM ocl_resources ORDER BY fetched_at ASC, rowid ASC LIMIT ?1
                     )",
                    rusqlite::params![excess],
                ) {
                    eprintln!("ocl cold cache cap prune failed: {err}");
                }
            }
            Ok(_) => {}
            Err(err) => eprintln!("ocl cold cache count failed: {err}"),
        }
    }

    pub(super) async fn get_async(
        self: &Arc<Self>,
        kind: &'static str,
        url: String,
        version: String,
    ) -> Option<Value> {
        let db = Arc::clone(self);
        tokio::task::spawn_blocking(move || db.get(kind, &url, &version))
            .await
            .ok()
            .flatten()
    }

    pub(super) async fn put_async(
        self: &Arc<Self>,
        kind: &'static str,
        url: String,
        version: String,
        value: Value,
    ) {
        let db = Arc::clone(self);
        if let Err(err) =
            tokio::task::spawn_blocking(move || db.put(kind, &url, &version, &value)).await
        {
            eprintln!("ocl cold cache write task failed: {err}");
        }
    }
}
