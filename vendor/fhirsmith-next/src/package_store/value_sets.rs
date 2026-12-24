//! SQLite side-file store for installed package ValueSets (`vs<version>-<digest>.db`).
use super::{
    VS_BUILT, VS_OPENED, VS_ROWS, error, note_used, open_or_build_file,
    pool::{ReaderKind, ReaderPool},
    validate_digest,
};
use crate::TxError;
use rusqlite::{Connection, params};
use serde_json::Value;
#[cfg(not(target_arch = "wasm32"))]
use sha2::{Digest, Sha256};
#[cfg(not(target_arch = "wasm32"))]
use std::sync::atomic::AtomicUsize;
use std::{
    path::{Path, PathBuf},
    sync::{Arc, atomic::Ordering},
};

/// The installed ValueSets of one package directory (or VSAC snapshot), each read from a
/// file of its own, kept in a side file built ahead of start (`vs<version>-<digest>.db`, the
/// digest of the package's ValueSet files): per file, the metadata and what loading works
/// out from the compose (`Indexed::value_set_row`), and the resource with its compose as
/// text, read when a request needs it. A start reads the metadata and does not parse the
/// files. Not in the tx-terminology/1 format: a file of that format holds one code system.
pub struct ValueSets {
    pub(super) db: Arc<ReaderPool>,
}
/// A value-set store and its rows: (row id, file name, row).
pub type ValueSetStore = (Arc<ValueSets>, Vec<(i64, String, StoredValueSetRow)>);

/// Startup data read from a built value-set store, separate from the import body.
pub struct StoredValueSetRow {
    pub(crate) metadata: Value,
    pub(crate) defined: bool,
    pub(crate) imports: Vec<String>,
    pub(crate) costly: bool,
    pub(crate) include_systems: Vec<(String, Option<String>)>,
    pub(crate) contains_at: Option<usize>,
    pub(crate) summary: bool,
}

const REST_COLUMNS: [&str; 9] = [
    "id",
    "url",
    "version",
    "name",
    "title",
    "status",
    "description",
    "publisher",
    "date",
];
const VALUE_SET_SCHEMA: &str = "CREATE TABLE meta(key TEXT PRIMARY KEY, value TEXT NOT NULL) WITHOUT ROWID;
CREATE TABLE value_set(row INTEGER PRIMARY KEY, file TEXT NOT NULL,
  id TEXT,url TEXT,version TEXT,name TEXT,title TEXT,status TEXT,description TEXT,publisher TEXT,date TEXT,
  defined INTEGER NOT NULL,costly INTEGER NOT NULL,contains_at INTEGER,summary INTEGER NOT NULL,
  extra TEXT,imports TEXT,include_systems TEXT);
CREATE TABLE value_set_body(row INTEGER PRIMARY KEY, metadata TEXT NOT NULL, definition TEXT);";
/// The version of the value-set store (part of its file name and `meta` `importer`): 4
/// keeps the summary's strings the REST tables read as columns (`REST_COLUMNS`), the rest
/// of the summary, the imports and the included systems as JSON (NULL when empty).
pub const VALUE_SET_STORE_VERSION: u32 = 4;

/// A JSON column of `rows` (NULL: the type's default).
fn json_column<T: Default + serde::de::DeserializeOwned>(
    row: &rusqlite::Row<'_>,
    at: usize,
) -> Result<T, TxError> {
    match row.get_ref(at).map_err(error)? {
        rusqlite::types::ValueRef::Null => Ok(T::default()),
        value => serde_json::from_str(value.as_str().map_err(error)?).map_err(error),
    }
}
fn value_sets_path(dir: &Path, digest: &str) -> PathBuf {
    dir.join(format!("vs{VALUE_SET_STORE_VERSION}-{digest}.db"))
}

/// What the catalog holds in memory of a stored value set's metadata (`summary`): the
/// elements loading, canonical resolution and search read, which are its top-level
/// primitive elements (but `purpose` and `copyright`), `identifier`, `jurisdiction` and
/// `versionAlgorithmCoding`. The rest (`extension`, `meta`, `contact`, `useContext`,
/// `text`...) is read from the store when a request needs the whole metadata
/// (`Indexed::metadata`). None when the summary would not do: a value set with
/// `contained` resources (loading checks them) keeps its whole metadata.
pub(crate) fn value_set_summary(metadata: &Value) -> Option<serde_json::Map<String, Value>> {
    let fields = metadata.as_object()?;
    if fields.contains_key("contained") {
        return None;
    }
    let kept = fields
        .iter()
        .filter(|(name, value)| match name.as_str() {
            "purpose" | "copyright" => false,
            "identifier" | "jurisdiction" | "versionAlgorithmCoding" => true,
            _ => !(value.is_object() || value.is_array()),
        })
        .map(|(name, value)| (name.clone(), value.clone()))
        .collect();
    Some(kept)
}

/// The digest that names the value-set store of these files (name, length and SHA-256 of
/// each file's bytes, in order): the files are hashed on up to eight threads.
#[cfg(not(target_arch = "wasm32"))]
pub fn value_set_files_digest(files: &[impl AsRef<Path> + Sync]) -> std::io::Result<String> {
    let digests: Vec<std::io::Result<[u8; 32]>> = {
        let next = AtomicUsize::new(0);
        let threads = std::thread::available_parallelism()
            .map_or(1, |n| n.get())
            .clamp(1, 8);
        let mut done: Vec<(usize, std::io::Result<[u8; 32]>)> = std::thread::scope(|scope| {
            let workers: Vec<_> = (0..threads)
                .map(|_| {
                    scope.spawn(|| {
                        let mut mine = vec![];
                        loop {
                            let i = next.fetch_add(1, Ordering::Relaxed);
                            let Some(f) = files.get(i) else { break };
                            mine.push((i, crate::digest_cache::file_sha256(f.as_ref())));
                        }
                        mine
                    })
                })
                .collect();
            workers
                .into_iter()
                .flat_map(|w| w.join().expect("a hashing thread panicked"))
                .collect()
        });
        done.sort_by_key(|(i, _)| *i);
        done.into_iter().map(|(_, d)| d).collect()
    };
    let mut all = Sha256::new();
    for (file, digest) in files.iter().zip(digests) {
        let name = file
            .as_ref()
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("");
        all.update(name.as_bytes());
        all.update([0]);
        all.update(digest?);
    }
    Ok(format!("{:x}", all.finalize()))
}

impl ValueSets {
    fn open_file(path: &Path, leaf: bool) -> Result<Self, TxError> {
        note_used(path);
        let db = ReaderPool::connect(path, ReaderKind::ValueSet)?;
        let version: String = db
            .query_row(
                "SELECT CAST(value AS TEXT) FROM meta WHERE key=?",
                [if leaf { "vs_importer" } else { "importer" }],
                |r| r.get(0),
            )
            .map_err(error)?;
        if version != VALUE_SET_STORE_VERSION.to_string() {
            return Err(error(format!("{}: importer {version}", path.display())));
        }
        Ok(Self {
            db: ReaderPool::new(path, ReaderKind::ValueSet, db),
        })
    }
    /// The store for files with this digest and its rows (row id, file name, row), built
    /// first when it is not there or cannot be read (`open_or_build_file`) from the rows
    /// `next` gives, a batch at a time until it gives none, in order: a package's value
    /// sets need not all be in memory while their store is written.
    pub fn open_or_build(
        dir: &Path,
        digest: &str,
        next: impl FnMut() -> Result<Option<Vec<(String, crate::indexed::ValueSetRow)>>, TxError>,
    ) -> Result<ValueSetStore, TxError> {
        validate_digest(digest)?;
        open_or_build_file(&value_sets_path(dir, digest), Self::open, |pending| {
            Self::write(pending, next)
        })
    }
    pub(super) fn open(path: &Path) -> Result<ValueSetStore, TxError> {
        let store = Self::open_file(path, false)?;
        let rows = store.rows(None)?;
        VS_OPENED.fetch_add(1, Ordering::Relaxed);
        VS_ROWS.fetch_add(rows.len(), Ordering::Relaxed);
        Ok((Arc::new(store), rows))
    }
    fn rows(
        &self,
        selected: Option<&std::collections::HashSet<i64>>,
    ) -> Result<Vec<(i64, String, StoredValueSetRow)>, TxError> {
        let db = self.db.take()?;
        db.prepare("SELECT row,metadata,definition FROM value_set_body LIMIT 0")
            .map_err(error)?;
        let sql =
            "SELECT v.row,file,defined,costly,contains_at,summary,extra,imports,include_systems,
            id,url,version,name,title,status,description,publisher,date,
            CASE WHEN NOT summary THEN (SELECT metadata FROM value_set_body b WHERE b.row=v.row) END
            FROM value_set v";
        let ids: Option<rusqlite::vtab::array::Array> = selected.map(|ids| {
            std::rc::Rc::new(
                ids.iter()
                    .map(|&id| rusqlite::types::Value::Integer(id))
                    .collect(),
            )
        });
        let restrict = if ids.is_some() {
            " WHERE v.row IN (SELECT value FROM rarray(?))"
        } else {
            ""
        };
        let mut statement = db
            .prepare(&format!("{sql}{restrict} ORDER BY v.row"))
            .map_err(error)?;
        let mut out = Vec::new();
        let mut rows = statement
            .query(rusqlite::params_from_iter(ids))
            .map_err(error)?;
        while let Some(row) = rows.next().map_err(error)? {
            let summary: bool = row.get(5).map_err(error)?;
            let metadata = if summary {
                let extra: serde_json::Map<String, Value> = json_column(row, 6)?;
                let mut fields =
                    serde_json::Map::with_capacity(1 + extra.len() + REST_COLUMNS.len());
                fields.insert("resourceType".into(), Value::String("ValueSet".into()));
                for (column, name) in REST_COLUMNS.into_iter().enumerate() {
                    if let Some(text) = row.get::<_, Option<String>>(9 + column).map_err(error)? {
                        fields.insert(name.into(), Value::String(text));
                    }
                }
                fields.extend(extra);
                Value::Object(fields)
            } else {
                let text = super::cold_text(row, 18).map_err(error)?;
                serde_json::from_str(&text).map_err(error)?
            };
            out.push((
                row.get(0).map_err(error)?,
                row.get(1).map_err(error)?,
                StoredValueSetRow {
                    metadata,
                    defined: row.get(2).map_err(error)?,
                    costly: row.get(3).map_err(error)?,
                    contains_at: row.get(4).map_err(error)?,
                    summary,
                    imports: json_column(row, 7)?,
                    include_systems: json_column(row, 8)?,
                },
            ));
        }
        Ok(out)
    }
    /// Write the store at `pending` from the rows `next` gives (`open_or_build`).
    fn write(
        pending: &Path,
        mut next: impl FnMut() -> Result<Option<Vec<(String, crate::indexed::ValueSetRow)>>, TxError>,
    ) -> Result<(), TxError> {
        {
            let mut db = Connection::open(pending).map_err(error)?;
            db.execute_batch("PRAGMA journal_mode=OFF; PRAGMA synchronous=OFF;")
                .map_err(error)?;
            db.execute_batch(VALUE_SET_SCHEMA).map_err(error)?;
            let tx = db.transaction().map_err(error)?;
            tx.execute(
                "INSERT INTO meta VALUES('importer',?)",
                [VALUE_SET_STORE_VERSION.to_string()],
            )
            .map_err(error)?;
            {
                let mut add = tx
                    .prepare("INSERT INTO value_set VALUES(?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?)")
                    .map_err(error)?;
                let mut body = tx
                    .prepare("INSERT INTO value_set_body VALUES(?,?,?)")
                    .map_err(error)?;
                let mut n = 0i64;
                while let Some(rows) = next()? {
                    for (file, row) in rows {
                        n += 1;
                        let mut extra = row
                            .definition
                            .as_ref()
                            .and_then(|_| value_set_summary(&row.metadata));
                        let columns = REST_COLUMNS.map(|name| row.metadata[name].as_str());
                        let extra_json = if let Some(fields) = &mut extra {
                            fields.shift_remove("resourceType");
                            for (name, text) in REST_COLUMNS.into_iter().zip(columns) {
                                if text.is_some() {
                                    fields.shift_remove(name);
                                }
                            }
                            (!fields.is_empty())
                                .then(|| serde_json::to_string(fields))
                                .transpose()
                                .map_err(error)?
                        } else {
                            None
                        };
                        let imports = (!row.imports.is_empty())
                            .then(|| serde_json::to_string(&row.imports))
                            .transpose()
                            .map_err(error)?;
                        let systems = (!row.include_systems.is_empty())
                            .then(|| serde_json::to_string(&row.include_systems))
                            .transpose()
                            .map_err(error)?;
                        body.execute(params![n, row.metadata.to_string(), row.definition])
                            .map_err(error)?;
                        add.execute(params![
                            n,
                            file,
                            columns[0],
                            columns[1],
                            columns[2],
                            columns[3],
                            columns[4],
                            columns[5],
                            columns[6],
                            columns[7],
                            columns[8],
                            row.definition.is_some(),
                            row.costly,
                            row.contains_at,
                            extra.is_some(),
                            extra_json,
                            imports,
                            systems,
                        ])
                        .map_err(error)?;
                    }
                }
            }
            tx.commit().map_err(error)?;
        }
        VS_BUILT.fetch_add(1, Ordering::Relaxed);
        Ok(())
    }
    /// The whole metadata (the resource without its compose and stored expansion rows) of
    /// row `row`.
    pub fn metadata(&self, row: i64) -> Result<Value, TxError> {
        let text: String = self
            .db
            .take()?
            .prepare_cached("SELECT metadata FROM value_set_body WHERE row=?")
            .map_err(error)?
            .query_row([row], |r| super::cold_text(r, 0))
            .map_err(error)?;
        serde_json::from_str(&text).map_err(error)
    }
    /// The resource with its compose, as text, of row `row`, propagating SQLite errors.
    pub fn try_definition(&self, row: i64) -> Result<String, TxError> {
        self.db
            .take()?
            .prepare_cached("SELECT definition FROM value_set_body WHERE row=?")
            .map_err(error)?
            .query_row([row], |r| super::cold_text(r, 0))
            .map_err(error)
    }
}

impl ValueSets {
    pub fn open_leaf(
        path: &Path,
        selected: &std::collections::HashSet<i64>,
        large: &std::collections::HashMap<i64, u32>,
        read: impl Fn(i64) -> Result<Value, String> + Send + Sync + Clone + 'static,
    ) -> Result<Vec<(i64, crate::Indexed)>, TxError> {
        Self::leaf(path)?.read_leaf(selected, large, read)
    }
    pub fn leaf(path: &Path) -> Result<Arc<Self>, TxError> {
        Self::open_file(path, true).map(Arc::new)
    }
    pub fn read_leaf(
        self: &Arc<Self>,
        selected: &std::collections::HashSet<i64>,
        large: &std::collections::HashMap<i64, u32>,
        read: impl Fn(i64) -> Result<Value, String> + Send + Sync + Clone + 'static,
    ) -> Result<Vec<(i64, crate::Indexed)>, TxError> {
        let store = self;
        store
            .rows(Some(selected))?
            .into_iter()
            .map(|(id, file, mut row)| {
                let at = row.contains_at.take();
                let listed = large
                    .get(&id)
                    .map(|&rid| super::listed::Listed::load(&store, id, rid))
                    .transpose()?
                    .flatten();
                let defined = row.defined;
                let mut idx =
                    crate::Indexed::stored_value_set_row(row, &store, id, Path::new(&file), None)
                        .map_err(error)?;
                // A paged expansion is not evidence of absence. When the full
                // logical definition is available, let normal composition resolve
                // its imports and version pins, without loading the partial page.
                let partial = defined && listed.as_ref().is_some_and(|set| {
                    set.clauses.iter().any(|c| c.origin == 2
                        && set.expansion["total"].as_u64().is_some_and(|n| n > c.count))
                });
                if partial {
                    return Ok((id, idx));
                }
                idx.listed = listed;
                if let Some(at) = at {
                    let read = read.clone();
                    idx.leaf_contains(at, move || read(id));
                }
                Ok((id, idx))
            })
            .collect()
    }
}
