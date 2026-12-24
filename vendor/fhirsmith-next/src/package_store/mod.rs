//! Package code systems held in SQLite files built ahead of start ("package stores").
//!
//! A CodeSystem resource from a FHIR package (or a manifest file) with at least
//! `min_concepts` concepts is imported once into a `tx-terminology/1` file (the edition format,
//! `tx/importers/sqlite-v2/schema.sql`), named by the SHA-256 of the resource and the
//! importer version, in the server's package store directory. A start finds the file by the
//! digest of the package file's bytes (a link file, as supplement indexes do), so the file is
//! not parsed; a resource with no built file is imported then and kept. The server answers
//! for it with the rules of a code system resource (FHIRsmith tx/cs/cs-cs.js, `Indexed`), which
//! run on what the file holds: the concepts as written, their codes, hierarchy and property
//! values, read on demand.
//!
//! What the shared format holds natively: `code_system` (with the resource without its
//! concepts), `concept` (code, active, display), `item` (designations and definitions),
//! `item_use`, `property` (the declared properties and the hierarchy), `link` (parent links
//! between concepts, in order), `literal` (property values), `node_extra` (each concept as
//! written), `resource` (the resource as read, for a read of the whole resource) and
//! `ix_order` (`ids` and `rank`: the written order; `walk`: the order FHIRsmith lists the whole
//! system in). What the resource-provider rules need beyond it is in side tables private to
//! this server, named `x_fsn_*` (see docs/package-store.md): the hierarchy as those rules order it
//! (parents and children by ordinal, the nesting of each concept), property values by
//! ordinal, the rules' word index and the walk's details.
mod code_systems;
mod pool;
mod standalone;
pub(crate) mod store_util;
#[cfg(test)]
mod tests;
mod value_sets;
pub(crate) mod listed;

pub use code_systems::{CodeSystems, PackageCodeSystems};
pub(crate) use code_systems::{Header, PackageStore, Stored};
pub(crate) use value_sets::value_set_summary;
pub use value_sets::{StoredValueSetRow, VALUE_SET_STORE_VERSION, ValueSetStore, ValueSets};

use crate::{TxError, field, indexed::Indexed, layer_store::NameStore, list, text_search::Query};
use serde_json::Value;
use std::{
    collections::{BTreeSet, HashSet},
    path::{Path, PathBuf},
    sync::{
        Mutex, OnceLock,
        atomic::{AtomicUsize, Ordering},
    },
};

/// The importer version, part of every file name and of `meta`: a change to what is stored,
/// or to how a loaded resource is transformed before it is imported (`manifest::collect`),
/// needs a new version, so that files of the old one are rebuilt instead of read.
pub const IMPORTER_VERSION: u32 = 11;
/// The default least number of concepts for a code system resource to be stored.
pub const DEFAULT_MIN_CONCEPTS: usize = 200;

/// Where package stores are kept, and which code systems go there.
#[derive(Clone, Debug)]
pub struct Settings {
    pub dir: PathBuf,
    pub min_concepts: usize,
}
static SETTINGS: OnceLock<Option<Settings>> = OnceLock::new();

/// Set where package stores are kept (`None`: code systems stay in memory), before any
/// resource is loaded; the environment's `FHIRSMITH_PACKAGE_STORE_DIR` (`off` for none) and
/// `FHIRSMITH_PACKAGE_STORE_MIN` override. A second call changes nothing.
pub fn configure(dir: Option<PathBuf>, min_concepts: Option<usize>) {
    let _ = SETTINGS.set(from_environment(dir, min_concepts));
}
fn from_environment(dir: Option<PathBuf>, min_concepts: Option<usize>) -> Option<Settings> {
    let dir = match std::env::var("FHIRSMITH_PACKAGE_STORE_DIR") {
        Ok(v) if v == "off" || v.is_empty() => None,
        Ok(v) => Some(PathBuf::from(v)),
        Err(_) => dir,
    }?;
    let min_concepts = std::env::var("FHIRSMITH_PACKAGE_STORE_MIN")
        .ok()
        .and_then(|v| v.parse().ok())
        .or(min_concepts)
        .unwrap_or(DEFAULT_MIN_CONCEPTS);
    Some(Settings { dir, min_concepts })
}
pub(crate) fn settings() -> Option<&'static Settings> {
    SETTINGS
        .get_or_init(|| from_environment(None, None))
        .as_ref()
}
/// The settings in force (`configure`, else the environment).
pub fn current() -> Option<&'static Settings> {
    settings()
}

/// How many code systems were served from built files, and how many were built, since start.
pub(super) static OPENED: AtomicUsize = AtomicUsize::new(0);
pub(super) static BUILT: AtomicUsize = AtomicUsize::new(0);
pub(super) static BUILD_MILLIS: AtomicUsize = AtomicUsize::new(0);
pub(super) static VS_OPENED: AtomicUsize = AtomicUsize::new(0);
pub(super) static VS_ROWS: AtomicUsize = AtomicUsize::new(0);
pub(super) static VS_BUILT: AtomicUsize = AtomicUsize::new(0);

/// (value-set stores opened, value sets read from them, stores built now)
pub fn value_set_counts() -> (usize, usize, usize) {
    (
        VS_OPENED.load(Ordering::Relaxed),
        VS_ROWS.load(Ordering::Relaxed),
        VS_BUILT.load(Ordering::Relaxed),
    )
}
/// Start the counts of stores opened and value sets read again (a start that loads its
/// inputs a second time, from the files the first load built); the built counts stay.
pub fn forget_opened() {
    OPENED.store(0, Ordering::Relaxed);
    VS_OPENED.store(0, Ordering::Relaxed);
    VS_ROWS.store(0, Ordering::Relaxed);
}
/// The names of the store files this process has read or written (code-system stores,
/// their link files, value-set stores): what a complete build records it uses.
static USED: Mutex<BTreeSet<String>> = Mutex::new(BTreeSet::new());
pub(super) fn note_used(path: &Path) {
    if let Some(name) = path.file_name().and_then(|n| n.to_str()) {
        USED.lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(name.to_owned());
    }
}
/// The store files this process has used, by name (see `note_used`).
pub fn used_files() -> Vec<String> {
    USED.lock()
        .unwrap_or_else(|e| e.into_inner())
        .iter()
        .cloned()
        .collect()
}

/// What a complete-build marker says: the manifest it is for, then (where the load that wrote
/// it knows them) the store files that load used.
pub struct Marker {
    pub manifest: String,
    pub files: Option<Vec<String>>,
}
const FILES_LINE: &str = "files:";
impl Marker {
    /// The marker's text: the manifest path, the store versions, `files:` and one store file
    /// name a line (a marker written by a load that only builds, or by an earlier server,
    /// names no files).
    pub fn text(manifest: &str, files: Option<&[String]>) -> String {
        let mut out =
            format!("{manifest}\nimporter cs{IMPORTER_VERSION} vs{VALUE_SET_STORE_VERSION}\n");
        if let Some(files) = files {
            out.push_str(FILES_LINE);
            out.push('\n');
            for f in files {
                out.push_str(f);
                out.push('\n');
            }
        }
        out
    }
    pub fn read(path: &Path) -> std::io::Result<Self> {
        let text = std::fs::read_to_string(path)?;
        let mut lines = text.lines();
        let manifest = lines.next().unwrap_or_default().to_owned();
        let mut files = None;
        for line in lines {
            if line == FILES_LINE {
                files = Some(vec![]);
            } else if let Some(list) = files.as_mut() {
                list.push(line.to_owned());
            }
        }
        Ok(Self { manifest, files })
    }
}

/// Whether `name` is a store file this server writes (`cs<V>-<digest>.db`,
/// `cs<V>-file-<digest>.link`, `csp<V>-<digest>.db`, `vs<V>-<digest>.db`), SQLite's journal of
/// one, or its `.lock` file: the base name.
pub(super) fn store_file_base(name: &str) -> Option<&str> {
    let base = ["-journal", "-wal", "-shm", ".lock"]
        .iter()
        .find_map(|suffix| name.strip_suffix(suffix))
        .unwrap_or(name);
    fn versioned<'a>(rest: &'a str, prefix: &str) -> Option<&'a str> {
        let rest = rest.strip_prefix(prefix)?;
        let digits = rest.bytes().take_while(u8::is_ascii_digit).count();
        (digits > 0).then_some(())?;
        rest[digits..].strip_prefix('-')
    }
    let ok = if let Some(rest) = versioned(base, "cs") {
        rest.strip_prefix("file-")
            .and_then(|r| r.strip_suffix(".link"))
            .map_or_else(
                || {
                    rest.strip_suffix(".db")
                        .is_some_and(store_util::is_sha256_hex)
                },
                store_util::is_sha256_hex,
            )
    } else if let Some(rest) = versioned(base, "vs").or_else(|| versioned(base, "csp")) {
        rest.strip_suffix(".db")
            .is_some_and(store_util::is_sha256_hex)
    } else {
        false
    };
    ok.then_some(base)
}

/// Removes the store files of `dir` that no recorded complete build refers to, after the
/// complete build of `manifest` recorded in `current` (which names the files it used).
/// The other markers of `manifest` (its earlier bytes, or other store versions) are of
/// builds that no longer describe it: they and what only they use go. Every other marker's
/// files stay; when one of them names no files (a load that only built, an earlier server)
/// nothing is removed. Only store files (`store_file_base`) are removed, only regular files
/// in `dir` itself, and none changed in the last `grace` (a start of another manifest may be
/// building them). Returns (files removed, their bytes).
pub fn prune(
    dir: &Path,
    current: &Path,
    manifest: &str,
    grace: std::time::Duration,
) -> std::io::Result<(usize, u64)> {
    let mine = Marker::read(current)?;
    let Some(files) = mine.files else {
        return Ok((0, 0));
    };
    let mut keep: HashSet<String> = files.into_iter().collect();
    let mut superseded = vec![];
    for entry in std::fs::read_dir(dir)? {
        let entry = entry?;
        let name = entry.file_name();
        let Some(name) = name.to_str() else { continue };
        if !name.starts_with("complete-") || entry.path() == current {
            continue;
        }
        if !entry.file_type()?.is_file() {
            continue;
        }
        let marker = Marker::read(&entry.path())?;
        if marker.manifest == manifest {
            superseded.push(entry.path());
            continue;
        }
        match marker.files {
            Some(files) => keep.extend(files),
            None => return Ok((0, 0)),
        }
    }
    let now = std::time::SystemTime::now();
    let (mut removed, mut bytes) = (0, 0);
    for entry in std::fs::read_dir(dir)? {
        let entry = entry?;
        let name = entry.file_name();
        let Some(name) = name.to_str() else { continue };
        let Some(base) = store_file_base(name) else {
            continue;
        };
        let meta = entry.metadata()?;
        let is_lock = name.ends_with(".lock");
        if (!is_lock && keep.contains(base)) || !entry.file_type()?.is_file() {
            continue;
        }
        let recent = meta
            .modified()
            .ok()
            .and_then(|m| now.duration_since(m).ok())
            .is_none_or(|age| age < grace);
        if recent {
            continue;
        }
        std::fs::remove_file(entry.path())?;
        removed += 1;
        bytes += meta.len();
    }
    for marker in superseded {
        std::fs::remove_file(marker)?;
    }
    Ok((removed, bytes))
}

/// (stores opened, of which built now, milliseconds spent building)
pub fn counts() -> (usize, usize, usize) {
    (
        OPENED.load(Ordering::Relaxed),
        BUILT.load(Ordering::Relaxed),
        BUILD_MILLIS.load(Ordering::Relaxed),
    )
}

/// Whether a resource is a code system resource kept in a package store.
pub(crate) fn qualifies(r: &Value, min_concepts: usize) -> bool {
    if r["resourceType"] != "CodeSystem" || !r["supplements"].is_null() {
        return false;
    }
    let mut count = 0;
    let mut pending: Vec<&Value> = list(r, "concept").iter().collect();
    while let Some(c) = pending.pop() {
        if field(c, "code").is_empty() {
            continue;
        }
        count += 1;
        if count >= min_concepts.max(1) {
            return true;
        }
        pending.extend(list(c, "concept"));
    }
    false
}

pub(super) fn error(e: impl std::fmt::Display) -> TxError {
    TxError::new(500, "exception", format!("Package store: {e}"))
}

pub(super) fn validate_digest(digest: &str) -> Result<(), TxError> {
    if digest.is_empty()
        || digest.len() > 128
        || digest.contains('/')
        || digest.contains('\\')
        || digest.contains("..")
        || digest.contains('\0')
    {
        return Err(error("invalid store digest"));
    }
    Ok(())
}

pub(super) fn open_or_build_file<T>(
    path: &Path,
    open: impl Fn(&Path) -> Result<T, TxError>,
    write: impl FnOnce(&Path) -> Result<(), TxError>,
) -> Result<T, TxError> {
    store_util::open_or_build_file(path, open, write, error)
}

pub(crate) fn exercise_package_store(data: &[u8]) {
    let _ = store_util::blob_ids(data);
    if let Ok(text) = std::str::from_utf8(data) {
        let _ = store_file_base(text);
    }
    if let Ok(value) = serde_json::from_slice::<Value>(data) {
        let _ = qualifies(&value, 1);
        let _ = qualifies(&value, 200);
        let _ = value_set_summary(&value);
        let _ = CodeSystems::contains(&value);
    }

    // Exercise SQLite store readers on raw/mutated database bytes using a per-thread scratch file.
    thread_local! {
        static FUZZ_DB: std::cell::RefCell<Option<(PathBuf, PathBuf)>> = const { std::cell::RefCell::new(None) };
    }
    let path = FUZZ_DB.with(|slot| {
        let mut guard = slot.borrow_mut();
        if let Some((_, p)) = guard.as_ref() {
            return p.clone();
        }
        let dir = std::env::temp_dir().join(format!(
            "fsn-pkg-fuzz-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::create_dir_all(&dir);
        let p = dir.join("fuzz.db");
        *guard = Some((dir, p.clone()));
        p
    });
    if std::fs::write(&path, data).is_err() {
        return;
    }

    if let Ok(store) = PackageStore::open_file(&path, "0".repeat(64)) {
        let _ = store.known(store.count);
        let _ = store.concepts(false, true);
        let _ = store.concepts(true, false);
        let _ = store.active_flags();
        let _ = store.walk();
        let _ = store.source();
        let _ = store.source_text();
        let _ = store.node_at(0);
        let _ = store.nodes_at(&[0, 1]);
        let _ = store.try_property_ordinals("status", "=", "active");
        let _ = store.ordinals_with_values("status", Some(&["active"]));
        let _ = store.code_prefix("a");
        let _ = store.bodies_at(&[0, 1]);
        let _ = store.codes_at(&[0, 1]);
        let q = Query::new("a", "en");
        let _ = store.names("en", &q);
        if let Ok(idx) = Indexed::from_package_store(store) {
            idx.prefetch(&[0, 1, 2]);
            crate::indexed::exercise_one_indexed(&idx);
        }
    }

    if let Ok(map) = CodeSystems::open(&path) {
        for pcs in map.values() {
            for (_, idx) in &pcs.indexes {
                idx.prefetch(&[0, 1, 2]);
                crate::indexed::exercise_one_indexed(idx);
            }
        }
    }

    if let Ok((store, rows)) = ValueSets::open(&path) {
        for (id, _name, row) in rows.into_iter().take(16) {
            let _ = store.metadata(id);
            let _ = store.try_definition(id);
            if let Ok(idx) = Indexed::stored_value_set_row(row, &store, id, &path, None) {
                let _ = idx.metadata();
                let _ = idx.definition_text();
                let _ = idx.parsed_definition();
                let _ = idx.whole_resource();
                let _ = idx.unknown_modifier();
            }
        }
    }
}
#[cfg(not(target_arch = "wasm32"))]
pub use value_sets::value_set_files_digest;

pub fn leaf_systems(
    path: &std::path::Path,
    ids: &std::collections::HashSet<i64>,
) -> Result<Vec<(i64, crate::Indexed)>, crate::TxError> {
    CodeSystems::open_leaf(path, ids)
}

/// Legacy TEXT or pack-builder FPZ1 (u32 LE byte count, raw DEFLATE-6).
fn cold_text(row: &rusqlite::Row<'_>, i: usize) -> rusqlite::Result<String> {
    use rusqlite::types::{Type, ValueRef};
    let ValueRef::Blob(blob) = row.get_ref(i)? else { return row.get(i) };
    let invalid = || rusqlite::Error::FromSqlConversionFailure(i, Type::Blob, "invalid FPZ1 column".into());
    if blob.len() < 8 || &blob[..4] != b"FPZ1" { return Err(invalid()); }
    let len = u32::from_le_bytes(blob[4..8].try_into().unwrap()) as usize;
    if len > 256 * 1024 * 1024 || len <= blob.len() { return Err(invalid()); }
    let mut decoder = flate2::Decompress::new(false);
    let mut out = vec![0; len+1];
    let status = decoder.decompress(&blob[8..], &mut out, flate2::FlushDecompress::Finish)
        .map_err(|_| invalid())?;
    if status != flate2::Status::StreamEnd || decoder.total_out() != len as u64
        || decoder.total_in() != (blob.len()-8) as u64 { return Err(invalid()); }
    out.truncate(len);
    String::from_utf8(out).map_err(|_| invalid())
}
