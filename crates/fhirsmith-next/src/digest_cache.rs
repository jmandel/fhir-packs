//! SHA-256 digests of input files, kept in the package store directory so that a start
//! does not read every package, snapshot and edition file again to hash it.
//!
//! A digest is recorded with what the file system says of the file when it was hashed
//! (device, inode, size, modification and status-change times in nanoseconds). A later
//! start that finds the same five values takes the recorded digest; any other value (the
//! file replaced, rewritten, touched, renamed over, its metadata changed) hashes the file
//! again. The status-change time cannot be set by a program (only the system clock moves
//! it), so a write that keeps the size and resets the modification time is still seen.
//! What is not seen: bytes changed under the file system (a raw write to the device, bit
//! rot in the medium), which hashing at every start would detect. A file whose times are
//! less than two seconds old when it is hashed is not recorded (a write in the same clock
//! tick could leave every value as it was: git's "racy clean" case); it is hashed again
//! at the next start.
//!
//! Without a package store directory every digest is computed from the bytes, as before.
use sha2::{Digest, Sha256};
use std::{
    collections::HashMap,
    io::Read,
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
    sync::{LazyLock, Mutex},
};

/// What the file system says of a file: device, inode, size, mtime ns, ctime ns.
type Stat = (u64, u64, u64, i128, i128);

/// Whether a file with these values may be recorded now: its modification and status
/// change are at least two seconds in the past.
fn settled(stat: &Stat) -> bool {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos() as i128);
    stat.3.max(stat.4) < now - 2_000_000_000
}

fn stat_of(meta: &std::fs::Metadata) -> Stat {
    (
        meta.dev(),
        meta.ino(),
        meta.size(),
        meta.mtime() as i128 * 1_000_000_000 + meta.mtime_nsec() as i128,
        meta.ctime() as i128 * 1_000_000_000 + meta.ctime_nsec() as i128,
    )
}

#[derive(Default)]
struct Cache {
    /// The directory the cache file is in (`None`: not loaded yet or no store).
    dir: Option<PathBuf>,
    known: HashMap<PathBuf, (Stat, [u8; 32])>,
    /// Digests computed since the cache was read, written by `save`.
    added: Vec<(PathBuf, Stat, [u8; 32])>,
}
static CACHE: LazyLock<Mutex<Cache>> = LazyLock::new(Default::default);
const FILE: &str = "digests-1.db";

fn store_dir() -> Option<PathBuf> {
    crate::package_store::settings().map(|s| s.dir.clone())
}

fn load(cache: &mut Cache, dir: &Path) {
    if cache.dir.as_deref() == Some(dir) {
        return;
    }
    cache.dir = Some(dir.to_owned());
    cache.known.clear();
    let path = dir.join(FILE);
    if !path.is_file() {
        return;
    }
    let read = || -> rusqlite::Result<HashMap<PathBuf, (Stat, [u8; 32])>> {
        let db = rusqlite::Connection::open_with_flags(
            &path,
            rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
        )?;
        let mut s = db.prepare("SELECT path,dev,ino,size,mtime,ctime,sha256 FROM digest")?;
        let rows = s.query_map([], |r| {
            let digest: Vec<u8> = r.get(6)?;
            Ok((
                PathBuf::from(r.get::<_, String>(0)?),
                (
                    r.get::<_, i64>(1)? as u64,
                    r.get::<_, i64>(2)? as u64,
                    r.get::<_, i64>(3)? as u64,
                    r.get::<_, String>(4)?.parse().unwrap_or(-1),
                    r.get::<_, String>(5)?.parse().unwrap_or(-1),
                ),
                digest,
            ))
        })?;
        let mut out = HashMap::new();
        for row in rows {
            let (path, stat, digest) = row?;
            if let Ok(digest) = <[u8; 32]>::try_from(digest.as_slice()) {
                out.insert(path, (stat, digest));
            }
        }
        Ok(out)
    };
    match read() {
        Ok(known) => cache.known = known,
        Err(e) => eprintln!("{}: {e} (digests are computed again)", path.display()),
    }
}

/// The SHA-256 of the bytes of a file, from what the file is (`stat`), without reading it
/// when the package store directory records a digest for exactly that file.
pub fn file_sha256(path: &Path) -> std::io::Result<[u8; 32]> {
    let meta = std::fs::metadata(path)?;
    file_sha256_with_metadata(path, &meta)
}

#[cfg(target_os = "linux")]
const DROP_CACHE_MIN_BYTES: u64 = 16 * 1024 * 1024;
#[cfg(target_os = "linux")]
const DROP_CACHE_CHUNK_BYTES: u64 = 32 * 1024 * 1024;

/// `file_sha256` using metadata the caller has just read.
pub fn file_sha256_with_metadata(
    path: &Path,
    meta: &std::fs::Metadata,
) -> std::io::Result<[u8; 32]> {
    let stat = stat_of(meta);
    let dir = store_dir();
    if let Some(dir) = &dir {
        let mut cache = CACHE.lock().unwrap();
        load(&mut cache, dir);
        if let Some((known, digest)) = cache.known.get(path)
            && *known == stat
        {
            return Ok(*digest);
        }
    }
    let mut file = std::fs::File::open(path)?;
    #[cfg(target_os = "linux")]
    let drop_cache = meta.len() >= DROP_CACHE_MIN_BYTES;
    #[cfg(target_os = "linux")]
    if drop_cache {
        let _ = rustix::fs::fadvise(&file, 0, None, rustix::fs::Advice::Sequential);
    }
    let mut hasher = Sha256::new();
    let mut buf = vec![0; 256 * 1024];
    #[cfg(target_os = "linux")]
    let (mut read_total, mut dropped) = (0u64, 0u64);
    loop {
        let n = file.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
        #[cfg(target_os = "linux")]
        if drop_cache {
            read_total += n as u64;
            let span = read_total - dropped;
            if span >= DROP_CACHE_CHUNK_BYTES {
                let _ = rustix::fs::fadvise(
                    &file,
                    dropped,
                    std::num::NonZeroU64::new(span),
                    rustix::fs::Advice::DontNeed,
                );
                dropped = read_total;
            }
        }
    }
    #[cfg(target_os = "linux")]
    if drop_cache && read_total > dropped {
        let _ = rustix::fs::fadvise(&file, dropped, None, rustix::fs::Advice::DontNeed);
    }
    let digest: [u8; 32] = hasher.finalize().into();
    // (a file changed while it was read is not recorded)
    if dir.is_some()
        && settled(&stat)
        && std::fs::metadata(path).is_ok_and(|after| stat_of(&after) == stat)
    {
        CACHE
            .lock()
            .unwrap()
            .added
            .push((path.to_owned(), stat, digest));
    }
    Ok(digest)
}

/// `file_sha256` of a file whose bytes the caller has read (`bytes`), recorded when the
/// file is still what `meta` says it was before it was read.
pub fn record_bytes(path: &Path, meta: &std::fs::Metadata, bytes: &[u8]) -> [u8; 32] {
    let digest: [u8; 32] = Sha256::digest(bytes).into();
    if store_dir().is_some()
        && settled(&stat_of(meta))
        && std::fs::metadata(path).is_ok_and(|after| stat_of(&after) == stat_of(meta))
    {
        CACHE
            .lock()
            .unwrap()
            .added
            .push((path.to_owned(), stat_of(meta), digest));
    }
    digest
}

/// The recorded digest of a file, when the package store directory has one for exactly
/// what the file is now; `None` otherwise (the caller reads and hashes it).
pub fn known_sha256(path: &Path, meta: &std::fs::Metadata) -> Option<[u8; 32]> {
    let dir = store_dir()?;
    let mut cache = CACHE.lock().unwrap();
    load(&mut cache, &dir);
    cache
        .known
        .get(path)
        .filter(|(known, _)| *known == stat_of(meta))
        .map(|(_, digest)| *digest)
}

/// Write the digests computed since start into the package store directory (once loading
/// is done). A failure to write only means they are computed again at the next start.
/// The in-memory table is dropped then so idle memory stays low, and `dir` is cleared so a
/// subsequent SIGHUP reload re-reads `digests-1.db` instead of re-hashing unchanged files.
pub fn save() {
    let Some(dir) = store_dir() else { return };
    let added = {
        let mut cache = CACHE.lock().unwrap();
        cache.dir = None;
        cache.known = HashMap::new();
        std::mem::take(&mut cache.added)
    };
    if added.is_empty() {
        return;
    }
    let write = || -> rusqlite::Result<()> {
        std::fs::create_dir_all(&dir).map_err(|e| {
            rusqlite::Error::SqliteFailure(
                rusqlite::ffi::Error::new(rusqlite::ffi::SQLITE_CANTOPEN),
                Some(e.to_string()),
            )
        })?;
        let mut db = rusqlite::Connection::open(dir.join(FILE))?;
        db.busy_timeout(std::time::Duration::from_secs(10))?;
        db.execute_batch(
            "CREATE TABLE IF NOT EXISTS digest(path TEXT PRIMARY KEY, dev INTEGER NOT NULL,
               ino INTEGER NOT NULL, size INTEGER NOT NULL, mtime TEXT NOT NULL, ctime TEXT NOT NULL,
               sha256 BLOB NOT NULL) WITHOUT ROWID;",
        )?;
        let tx = db.transaction()?;
        {
            let mut add = tx.prepare("INSERT OR REPLACE INTO digest VALUES(?,?,?,?,?,?,?)")?;
            for (path, (dev, ino, size, mtime, ctime), digest) in &added {
                let Some(path) = path.to_str() else { continue };
                add.execute(rusqlite::params![
                    path,
                    *dev as i64,
                    *ino as i64,
                    *size as i64,
                    mtime.to_string(),
                    ctime.to_string(),
                    digest.as_slice()
                ])?;
            }
        }
        tx.commit()
    };
    if let Err(e) = write() {
        eprintln!("{}: {e}", dir.join(FILE).display());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_just_written_is_not_recorded() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("f.json");
        std::fs::write(&file, b"one").unwrap();
        let stat = stat_of(&std::fs::metadata(&file).unwrap());
        assert!(!settled(&stat));
        let old = (
            stat.0,
            stat.1,
            stat.2,
            stat.3 - 5_000_000_000,
            stat.4 - 5_000_000_000,
        );
        assert!(settled(&old));
    }

    #[test]
    fn large_file_sha256_matches_direct_digest() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("large.bin");
        let payload = vec![0x5au8; 17 * 1024 * 1024];
        std::fs::write(&file, &payload).unwrap();
        let expected: [u8; 32] = Sha256::digest(&payload).into();
        assert_eq!(file_sha256(&file).unwrap(), expected);
    }
}
