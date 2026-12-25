//! Shared file, link, and compact posting-list helpers used by both `package_store`
//! and `layer_store`.
use crate::TxError;
use std::path::Path;

/// Whether `s` is a 64-character ASCII hexadecimal SHA-256 digest.
pub(crate) fn is_sha256_hex(s: &str) -> bool {
    s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit())
}

/// Format a 32-byte digest as lower-case hexadecimal.
pub(crate) fn hex_digest(bytes: &[u8; 32]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// Open the store file `path` with `open`, building it first with `write` when it is not
/// there or cannot be opened (a file `open` refuses is rebuilt and replaced, never read).
/// Builds of one file are serialized across threads and servers by a lock beside it; one
/// that waited opens what the other built. `write` writes a temporary file, which is
/// synced and then renamed to `path`: a crash or a full disk leaves no partial file under
/// the name. Another server that has the old file open keeps reading it.
pub(crate) fn open_or_build_file<T>(
    path: &Path,
    open: impl Fn(&Path) -> Result<T, TxError>,
    write: impl FnOnce(&Path) -> Result<(), TxError>,
    err: impl Fn(std::io::Error) -> TxError,
) -> Result<T, TxError> {
    if path.is_file() {
        match open(path) {
            Ok(t) => return Ok(t),
            Err(e) => eprintln!("{} ({}); rebuilding it", e.message, path.display()),
        }
    }
    let dir = path.parent().unwrap_or(Path::new("."));
    std::fs::create_dir_all(dir).map_err(&err)?;
    let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("store");
    let lock_path = dir.join(format!("{name}.lock"));
    let lock = std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(&lock_path)
        .map_err(&err)?;
    lock.lock().map_err(&err)?;
    // (another server or thread may have built or replaced it while this one waited)
    if path.is_file()
        && let Ok(t) = open(path)
    {
        return Ok(t);
    }
    let pending = dir.join(format!(".{}.building", crate::clock::uuid()));
    let built = write(&pending).and_then(|()| {
        std::fs::File::open(&pending)
            .and_then(|f| f.sync_all())
            .and_then(|()| std::fs::rename(&pending, path))
            .map_err(&err)
    });
    if built.is_err() {
        let _ = std::fs::remove_file(&pending);
    }
    // Never unlink `lock_path` while holding the flock (POSIX flock+unlink race lets a
    // third waiter create a new inode and acquire a second concurrent lock); `prune()`
    // removes stale `.lock` files after the grace period.
    drop(lock);
    built?;
    open(path)
}

/// Read a `.link` file pointing to a 64-char hex digest. Calls `on_read` whenever the
/// link file exists and was read (before digest validation).
pub(crate) fn read_link_digest(path: &Path, on_read: impl FnOnce(&Path)) -> Option<String> {
    let text = std::fs::read_to_string(path).ok()?;
    on_read(path);
    let digest = text.trim();
    is_sha256_hex(digest).then(|| digest.to_owned())
}

/// Atomically write a `.link` file pointing to `digest` unless it already has that content.
pub(crate) fn write_link_file(
    dir: &Path,
    path: &Path,
    digest: &str,
    err: impl Fn(std::io::Error) -> TxError,
) -> Result<(), TxError> {
    if std::fs::read_to_string(path).is_ok_and(|text| text.trim() == digest) {
        return Ok(());
    }
    let pending = dir.join(format!(".{}.link", crate::clock::uuid()));
    std::fs::write(&pending, digest)
        .and_then(|()| std::fs::rename(&pending, path))
        .map_err(|e| {
            let _ = std::fs::remove_file(&pending);
            err(e)
        })
}

/// Encode ordinal IDs as little-endian `u32` bytes.
pub(crate) fn ids_blob(ids: &[usize]) -> Vec<u8> {
    ids.iter().flat_map(|&i| (i as u32).to_le_bytes()).collect()
}

/// Decode little-endian `u32` bytes into ordinal IDs, ignoring any trailing partial chunk.
pub(crate) fn blob_ids(blob: &[u8]) -> Vec<usize> {
    blob.as_chunks::<4>()
        .0
        .iter()
        .map(|b| u32::from_le_bytes(*b) as usize)
        .collect()
}

/// Encode an iterator of `u32` values as little-endian bytes.
pub(crate) fn u32s(values: impl Iterator<Item = u32>) -> Vec<u8> {
    values.flat_map(u32::to_le_bytes).collect()
}
