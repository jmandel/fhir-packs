//! Immutable, content-addressed indexes for large installed FHIR supplements.
//! Keys are terminology codes, so the same index can bind to multiple compatible editions.
//!
//! The file holds everything a request reads from such a supplement: its concepts
//! (`facts`, preserving first-seen traversal order while letting the last occurrence win
//! for duplicate codes), their property values (`prop`), its
//! names as a word index (`words`, `codes`, the vocabulary `Indexed`'s text index has for
//! a resource in memory, by `facts.ord`), the resource without its concepts and its name
//! languages (`meta`), and the resource as it was indexed (`meta.source`, for a read of the
//! whole resource). Nothing of the concepts needs to stay in memory.
use crate::{
    TxError,
    concept_names::NamePostings,
    field,
    indexed::str_value,
    list,
    package_store::store_util::{
        blob_ids, hex_digest, ids_blob, open_or_build_file, read_link_digest, write_link_file,
    },
    primitive,
    text_search::{self, Query},
};
use rusqlite::{Connection, OpenFlags, params};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    path::Path,
    sync::{Arc, Mutex, OnceLock},
};

/// The layout version, part of every file name: a new layout, or a change to how a loaded
/// resource is transformed before it is indexed (`manifest::collect`), needs a new
/// version, so that files of the old one are rebuilt instead of read.
const INDEX_VERSION: &str = "v8";

pub(crate) struct LayerStore {
    db: Mutex<Connection>,
    /// The largest concept ordinal.
    last: usize,
    /// The SHA-256 of the indexed resource's JSON, as hex: the file's name.
    digest: String,
    /// The primary languages the word index has names in.
    languages: Vec<String>,
    /// Every concept's code by ordinal, read in the background once the file is open
    /// (about 5 MB for 500,000 concepts); `None` if that failed, and codes are read by SQL.
    codes: Arc<OnceLock<Option<Codes>>>,
}
/// Codes by ordinal: the code of `ord` is `text[starts[ord]..starts[ord + 1]]`, empty
/// where there is no concept.
struct Codes {
    text: String,
    starts: Vec<u32>,
}
impl Codes {
    fn read(db: &Connection) -> rusqlite::Result<Self> {
        let (pages, page_size): (i64, i64) = db.query_row(
            "SELECT page_count, page_size FROM pragma_page_count, pragma_page_size",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        let db_bytes = u64::try_from(pages)
            .unwrap_or(0)
            .saturating_mul(u64::try_from(page_size).unwrap_or(0));
        // Each `facts` row occupies at least 4 bytes on disk; reject sparse/corrupt ordinals
        // that would blow up the dense `starts` table into a multi-GB OOM bomb.
        let max_ord = (db_bytes / 4)
            .saturating_add(1024)
            .min(u64::from(u32::MAX) - 1) as usize;
        let mut text = String::new();
        let mut starts = vec![0u32];
        let mut s = db.prepare("SELECT ord,code FROM facts ORDER BY ord")?;
        let mut rows = s.query([])?;
        while let Some(r) = rows.next()? {
            let ord_raw = r.get::<_, i64>(0)?;
            let ord = usize::try_from(ord_raw).map_err(|_| rusqlite::Error::InvalidQuery)?;
            if ord > max_ord || starts.len() > ord + 1 {
                return Err(rusqlite::Error::InvalidQuery);
            }
            let cur_len = u32::try_from(text.len()).map_err(|_| rusqlite::Error::InvalidQuery)?;
            while starts.len() <= ord {
                starts.push(cur_len);
            }
            text.push_str(r.get_ref(1)?.as_str()?);
            let next_len = u32::try_from(text.len()).map_err(|_| rusqlite::Error::InvalidQuery)?;
            starts.push(next_len);
        }
        Ok(Self { text, starts })
    }
    fn get(&self, ord: usize) -> Option<&str> {
        let (start, end) = (*self.starts.get(ord)?, *self.starts.get(ord + 1)?);
        (end > start)
            .then(|| self.text.get(start as usize..end as usize))
            .flatten()
    }
}
fn error(e: impl std::fmt::Display) -> TxError {
    TxError::new(500, "exception", format!("Supplement index: {e}"))
}
fn store_path(dir: &Path, digest: &str) -> std::path::PathBuf {
    dir.join(format!("{INDEX_VERSION}-{digest}.sqlite"))
}
fn link_path(dir: &Path, file_digest: &[u8; 32]) -> std::path::PathBuf {
    let hex = hex_digest(file_digest);
    dir.join(format!("{INDEX_VERSION}-file-{hex}.link"))
}
/// A word index of concept names by ordinal, as `Indexed`'s text search reads one from a
/// store (`Indexed::stored_search_ranked`): a supplement's (`LayerStore`) or a package code
/// system's (`crate::package_store::PackageStore`).
pub(crate) trait NameStore {
    /// The primary languages the word index has names in.
    fn name_languages(&self) -> &[String];
    /// The postings, in `lang`, of every word a candidate search for `query` reads.
    fn names(&self, lang: &str, query: &Query) -> Result<NamePostings<usize>, TxError>;
    /// The concepts (ordinal, code) whose lower-case code starts with `prefix`.
    fn code_prefix(&self, prefix: &str) -> Result<Vec<(usize, String)>, TxError>;
    /// The concepts of these ordinals as written, without their child concepts.
    fn bodies_at(&self, ords: &[usize]) -> Result<HashMap<usize, Value>, TxError>;
    /// The codes of these ordinals.
    fn codes_at(&self, ords: &[usize]) -> Result<Vec<(usize, String)>, TxError>;
}
impl NameStore for LayerStore {
    fn name_languages(&self) -> &[String] {
        LayerStore::name_languages(self)
    }
    fn names(&self, lang: &str, query: &Query) -> Result<NamePostings<usize>, TxError> {
        LayerStore::names(self, lang, query)
    }
    fn code_prefix(&self, prefix: &str) -> Result<Vec<(usize, String)>, TxError> {
        LayerStore::code_prefix(self, prefix)
    }
    fn bodies_at(&self, ords: &[usize]) -> Result<HashMap<usize, Value>, TxError> {
        LayerStore::bodies_at(self, ords)
    }
    fn codes_at(&self, ords: &[usize]) -> Result<Vec<(usize, String)>, TxError> {
        LayerStore::codes_at(self, ords)
    }
}
impl LayerStore {
    /// The index of `resource`, built first if `dir` has none.
    pub fn open(dir: &Path, resource: &Value) -> Result<Self, TxError> {
        std::fs::create_dir_all(dir).map_err(error)?;
        let source = serde_json::to_vec(resource).map_err(error)?;
        let digest = format!("{:x}", Sha256::digest(&source));
        let path = store_path(dir, &digest);
        open_or_build_file(
            &path,
            |p| Self::open_file(p, digest.clone()),
            |pending| Self::build(pending, resource, &source),
            error,
        )
    }
    /// The index recorded (`link`) for a file whose bytes have SHA-256 `file_digest`, when
    /// it is still there. Equal bytes parse to an equal resource, and its index is the file
    /// named by that resource's digest, so the file need not be parsed to find it.
    pub fn linked(dir: &Path, file_digest: &[u8; 32]) -> Result<Option<Self>, TxError> {
        let Some(digest) = read_link_digest(&link_path(dir, file_digest), |_| {}) else {
            return Ok(None);
        };
        let path = store_path(dir, &digest);
        if !path.is_file() {
            return Ok(None);
        }
        Self::open_file(&path, digest).map(Some)
    }
    /// Record that the file whose bytes have SHA-256 `file_digest` holds exactly the
    /// resource indexed here (see `linked`).
    pub fn link(&self, dir: &Path, file_digest: &[u8; 32]) -> Result<(), TxError> {
        write_link_file(dir, &link_path(dir, file_digest), &self.digest, error)
    }
    fn open_file(path: &Path, digest: String) -> Result<Self, TxError> {
        let db =
            Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY).map_err(error)?;
        crate::edition::set_read_only(&db, true).map_err(error)?;
        let last: Option<i64> = db
            .query_row("SELECT max(ord) FROM facts", [], |r| r.get(0))
            .map_err(error)?;
        let last = match last {
            None => 0usize,
            Some(v) if v >= 0 => usize::try_from(v).map_err(error)?,
            Some(v) => return Err(error(format!("invalid negative ordinal {v} in facts"))),
        };
        let languages = db
            .prepare("SELECT DISTINCT lang FROM words ORDER BY lang")
            .map_err(error)?
            .query_map([], |r| r.get(0))
            .map_err(error)?
            .collect::<rusqlite::Result<_>>()
            .map_err(error)?;
        let codes: Arc<OnceLock<Option<Codes>>> = Arc::default();
        let (pending, file) = (codes.clone(), path.to_owned());
        std::thread::spawn(move || {
            pending.get_or_init(|| {
                Connection::open_with_flags(file, OpenFlags::SQLITE_OPEN_READ_ONLY)
                    .and_then(|db| Codes::read(&db))
                    .ok()
            });
        });
        Ok(Self {
            db: Mutex::new(db),
            last,
            digest,
            languages,
            codes,
        })
    }
    fn build(path: &Path, r: &Value, source: &[u8]) -> Result<(), TxError> {
        let mut db = Connection::open(path).map_err(error)?;
        db.execute_batch(
            "PRAGMA journal_mode=OFF;
            CREATE TABLE facts(ord INTEGER PRIMARY KEY,code TEXT UNIQUE,body TEXT NOT NULL);
            CREATE TABLE prop(name TEXT,value TEXT,ord INTEGER);
            CREATE TABLE meta(key TEXT PRIMARY KEY,value BLOB NOT NULL);
            CREATE TABLE words(lang TEXT,word TEXT,stem TEXT,ids BLOB NOT NULL,PRIMARY KEY(lang,word)) WITHOUT ROWID;
            CREATE TABLE codes(lc TEXT,ord INTEGER);",
        )
        .map_err(error)?;
        let default = r["language"].as_str().unwrap_or("en");
        let mut names: HashMap<String, NamePostings<usize>> = HashMap::new();
        let mut languages = HashSet::new();
        let tx = db.transaction().map_err(error)?;
        {
            let mut add = tx
                .prepare("INSERT INTO facts(ord,code,body) VALUES(?,?,?)")
                .map_err(error)?;
            let mut prop = tx
                .prepare("INSERT INTO prop VALUES(?,?,?)")
                .map_err(error)?;
            let mut code_key = tx.prepare("INSERT INTO codes VALUES(?,?)").map_err(error)?;
            let mut seen: HashMap<&str, usize> = HashMap::new();
            let mut chosen: Vec<&Value> = Vec::new();
            let mut pending: Vec<_> = list(r, "concept").iter().rev().collect();
            while let Some(c) = pending.pop() {
                pending.extend(list(c, "concept").iter().rev());
                // The languages of every name, as `indexed::text_languages` reads them.
                let mut language = |lang: &str| {
                    languages.insert(lang.split('-').next().unwrap_or(lang).to_ascii_lowercase());
                };
                if !field(c, "display").is_empty() {
                    language(default);
                }
                for name in list(c, "designation") {
                    if !field(name, "value").is_empty() {
                        language(name["language"].as_str().unwrap_or(default));
                    }
                }
                let code = field(c, "code");
                if code.is_empty() {
                    continue;
                }
                // Preserve first-seen traversal ordinal while letting the last occurrence win
                // for the concept body and names (matching JS `codesystem.js` `codeMap.set`
                // and in-memory `Indexed`), while accumulating properties across occurrences.
                let slot = if let Some(&slot) = seen.get(code) {
                    chosen[slot] = c;
                    slot
                } else {
                    let slot = chosen.len();
                    seen.insert(code, slot);
                    chosen.push(c);
                    slot
                };
                let ord = (slot + 1) as i64;
                for p in list(c, "property") {
                    if let Some(v) = primitive(p) {
                        prop.execute(params![field(p, "code"), str_value(v), ord])
                            .map_err(error)?;
                    }
                }
            }
            for (slot, c) in chosen.into_iter().enumerate() {
                let ord = (slot + 1) as i64;
                let code = field(c, "code");
                let body: serde_json::Map<_, _> = c
                    .as_object()
                    .into_iter()
                    .flatten()
                    .filter(|(k, _)| k.as_str() != "concept")
                    .map(|(k, v)| (k.clone(), v.clone()))
                    .collect();
                add.execute(params![
                    ord,
                    code,
                    serde_json::to_string(&body).map_err(error)?
                ])
                .map_err(error)?;
                // The text index of `Indexed` (`TextIndex::build`), by ordinal.
                code_key
                    .execute(params![code.to_lowercase(), ord])
                    .map_err(error)?;
                let mut name = |lang: &str, text: &str| {
                    if !text.is_empty() {
                        names
                            .entry(text_search::primary(lang))
                            .or_default()
                            .add(ord as usize, text);
                    }
                };
                name(default, field(c, "display"));
                for designation in list(c, "designation") {
                    name(
                        designation["language"]
                            .as_str()
                            .filter(|s| !s.is_empty())
                            .unwrap_or(default),
                        field(designation, "value"),
                    );
                }
            }
            let mut word = tx
                .prepare("INSERT INTO words VALUES(?,?,?,?)")
                .map_err(error)?;
            for (lang, postings) in &mut names {
                postings.finish(lang);
                for (w, ids) in postings.entries() {
                    word.execute(params![lang, w, text_search::stem(w, lang), ids_blob(ids)])
                        .map_err(error)?;
                }
            }
            let mut metadata = r.clone();
            if let Some(object) = metadata.as_object_mut() {
                object.shift_remove("concept");
            }
            let mut languages: Vec<_> = languages.into_iter().collect();
            languages.sort();
            let mut meta = tx.prepare("INSERT INTO meta VALUES(?,?)").map_err(error)?;
            meta.execute(params!["source", source]).map_err(error)?;
            meta.execute(params![
                "resource",
                serde_json::to_vec(&metadata).map_err(error)?
            ])
            .map_err(error)?;
            meta.execute(params![
                "languages",
                serde_json::to_vec(&languages).map_err(error)?
            ])
            .map_err(error)?;
        }
        tx.execute_batch(
            "CREATE INDEX prop_value ON prop(name,value,ord);
            CREATE TABLE property_names AS SELECT DISTINCT name FROM prop;
            CREATE INDEX word_stem ON words(lang,stem);
            CREATE INDEX code_order ON codes(lc,ord);",
        )
        .map_err(error)?;
        tx.commit().map_err(error)
    }
    fn meta(&self, key: &str) -> Result<Value, TxError> {
        let db = self.db.lock().map_err(error)?;
        let bytes: Vec<u8> = db
            .query_row("SELECT value FROM meta WHERE key=?", [key], |r| r.get(0))
            .map_err(error)?;
        serde_json::from_slice(&bytes).map_err(error)
    }
    /// The resource without its concepts, and the primary languages of its names.
    pub fn metadata(&self) -> Result<(Value, HashSet<String>), TxError> {
        let languages = self.meta("languages")?;
        let languages = languages
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .map(str::to_owned)
            .collect();
        Ok((self.meta("resource")?, languages))
    }
    /// The resource as it was indexed, concepts included.
    pub fn source(&self) -> Result<Value, TxError> {
        self.meta("source")
    }
    /// The primary languages the word index has names in.
    pub fn name_languages(&self) -> &[String] {
        &self.languages
    }
    /// The postings, in `lang`, of every word a candidate search for `query` reads
    /// (`NamePostings::candidates`): for each token, the words it starts (the word itself
    /// for a one-letter token), the word spelled as its stem, and the words with that stem.
    pub fn names(&self, lang: &str, query: &Query) -> Result<NamePostings<usize>, TxError> {
        let db = self.db.lock().map_err(error)?;
        let mut rows: BTreeMap<String, Vec<usize>> = BTreeMap::new();
        let mut exact = db
            .prepare_cached("SELECT word,ids FROM words WHERE lang=?1 AND word=?2")
            .map_err(error)?;
        let mut prefix = db
            .prepare_cached("SELECT word,ids FROM words WHERE lang=?1 AND word>=?2 ORDER BY word")
            .map_err(error)?;
        let mut stems = db
            .prepare_cached(
                "SELECT word,ids FROM words INDEXED BY word_stem WHERE lang=?1 AND stem=?2",
            )
            .map_err(error)?;
        let mut read = |s: &mut rusqlite::Statement, word: &str, starts: bool| {
            let mut found = s.query(params![lang, word]).map_err(error)?;
            while let Some(r) = found.next().map_err(error)? {
                let w: String = r.get(0).map_err(error)?;
                if starts && !w.starts_with(word) {
                    break;
                }
                if let std::collections::btree_map::Entry::Vacant(row) = rows.entry(w) {
                    row.insert(blob_ids(&r.get::<_, Vec<u8>>(1).map_err(error)?));
                }
            }
            Ok::<_, TxError>(())
        };
        for (token, stem) in query.tokens.iter().zip(&query.stems) {
            if token.chars().count() == 1 {
                read(&mut exact, token, false)?;
            } else {
                read(&mut prefix, token, true)?;
                read(&mut exact, stem, false)?;
                read(&mut stems, stem, false)?;
            }
        }
        Ok(NamePostings::from_entries(rows.into_iter().collect(), lang))
    }
    /// The concepts (ordinal, code) whose lower-case code starts with `prefix`.
    pub fn code_prefix(&self, prefix: &str) -> Result<Vec<(usize, String)>, TxError> {
        let db = self.db.lock().map_err(error)?;
        let mut s = db
            .prepare_cached(
                "SELECT c.lc,c.ord,f.code FROM codes c JOIN facts f USING(ord) WHERE c.lc>=? ORDER BY c.lc,c.ord",
            )
            .map_err(error)?;
        let mut rows = s.query([prefix]).map_err(error)?;
        let mut out = vec![];
        while let Some(r) = rows.next().map_err(error)? {
            if !r.get::<_, String>(0).map_err(error)?.starts_with(prefix) {
                break;
            }
            out.push((
                r.get::<_, i64>(1).map_err(error)? as usize,
                r.get(2).map_err(error)?,
            ));
        }
        Ok(out)
    }
    /// The concepts of these ordinals, without their child concepts.
    pub fn bodies_at(&self, ords: &[usize]) -> Result<HashMap<usize, Value>, TxError> {
        let db = self.db.lock().map_err(error)?;
        let mut s = db
            .prepare_cached(
                "SELECT ord,body FROM facts WHERE ord IN (SELECT value FROM json_each(?))",
            )
            .map_err(error)?;
        let mut out = HashMap::with_capacity(ords.len());
        for chunk in ords.chunks(65536) {
            let mut rows = s
                .query([serde_json::to_string(chunk).map_err(error)?])
                .map_err(error)?;
            while let Some(r) = rows.next().map_err(error)? {
                out.insert(
                    r.get::<_, i64>(0).map_err(error)? as usize,
                    serde_json::from_str(&r.get::<_, String>(1).map_err(error)?).map_err(error)?,
                );
            }
        }
        Ok(out)
    }
    pub fn facts(&self, codes: &[String]) -> Result<HashMap<String, Value>, TxError> {
        let db = self.db.lock().map_err(error)?;
        let mut stmt = db
            .prepare_cached(
                "SELECT code,body FROM facts WHERE code IN (SELECT value FROM json_each(?))",
            )
            .map_err(error)?;
        let mut out = HashMap::new();
        let mut rows = stmt
            .query([serde_json::to_string(codes).map_err(error)?])
            .map_err(error)?;
        while let Some(r) = rows.next().map_err(error)? {
            out.insert(
                r.get(0).map_err(error)?,
                serde_json::from_str(&r.get::<_, String>(1).map_err(error)?).map_err(error)?,
            );
        }
        Ok(out)
    }
    pub fn property_names(&self) -> Result<Vec<String>, TxError> {
        let db = self.db.lock().map_err(error)?;
        let mut stmt = db
            .prepare_cached("SELECT name FROM property_names")
            .map_err(error)?;
        stmt.query_map([], |r| r.get(0))
            .map_err(error)?
            .collect::<rusqlite::Result<_>>()
            .map_err(error)
    }
    /// The ordinals (`facts.ord`) of the concepts `positive` gives, in the same order.
    pub fn positive_ords(&self, k: &str, op: &str, v: &str) -> Result<Vec<usize>, TxError> {
        let db = self.db.lock().map_err(error)?;
        let read = |s: &mut rusqlite::Statement, p: &[&dyn rusqlite::ToSql]| {
            s.query_map(p, |r| r.get::<_, i64>(0))
                .map_err(error)?
                .map(|r| r.map(|o| o as usize).map_err(error))
                .collect::<Result<Vec<_>, _>>()
        };
        if op == "regex" {
            let regex = crate::compile_filter_regex(v, false)
                .map_err(|e| TxError::new(400, "invalid", e))?;
            let mut s = db
                .prepare_cached("SELECT ord,value FROM prop WHERE name=?")
                .map_err(error)?;
            let mut rows = s.query([k]).map_err(error)?;
            let mut ords = std::collections::BTreeSet::new();
            while let Some(r) = rows.next().map_err(error)? {
                if regex.is_match(&r.get::<_, String>(1).map_err(error)?) {
                    ords.insert(r.get::<_, i64>(0).map_err(error)? as usize);
                }
            }
            return Ok(ords.into_iter().collect());
        }
        if op == "exists" {
            let mut s = db
                .prepare_cached("SELECT DISTINCT ord FROM prop WHERE name=?1 ORDER BY ord")
                .map_err(error)?;
            return read(&mut s, &[&k]);
        }
        let vals: Vec<&str> = if op == "in" {
            v.split(',').map(str::trim).collect()
        } else {
            vec![v]
        };
        let mut s = db
            .prepare_cached("SELECT DISTINCT ord FROM prop WHERE name=?1 AND value IN (SELECT value FROM json_each(?2)) ORDER BY ord")
            .map_err(error)?;
        read(&mut s, &[&k, &serde_json::to_string(&vals).map_err(error)?])
    }
    /// The codes of these ordinals.
    pub fn codes_at(&self, ords: &[usize]) -> Result<Vec<(usize, String)>, TxError> {
        let db = self.db.lock().map_err(error)?;
        // Waits for the background read when it has not finished.
        if let Some(codes) = self.codes.get_or_init(|| Codes::read(&db).ok()) {
            return Ok(ords
                .iter()
                .filter_map(|&o| Some((o, codes.get(o)?.to_owned())))
                .collect());
        }
        let max_wanted = ords.iter().copied().max().unwrap_or(0);
        if ords.len() > self.last / 8 && max_wanted <= self.last && max_wanted < 16_777_216 {
            // A large share of the concepts: one pass over the table beats a probe each.
            let mut wanted = vec![false; max_wanted + 1];
            for &o in ords {
                wanted[o] = true;
            }
            let mut s = db
                .prepare_cached("SELECT ord,code FROM facts ORDER BY ord")
                .map_err(error)?;
            let mut rows = s.query([]).map_err(error)?;
            let mut out = Vec::with_capacity(ords.len());
            while let Some(r) = rows.next().map_err(error)? {
                let Ok(ord) = usize::try_from(r.get::<_, i64>(0).map_err(error)?) else {
                    continue;
                };
                if wanted.get(ord).copied().unwrap_or(false) {
                    out.push((ord, r.get(1).map_err(error)?));
                }
            }
            return Ok(out);
        }
        let mut s = db
            .prepare_cached(
                "SELECT ord,code FROM facts WHERE ord IN (SELECT value FROM json_each(?))",
            )
            .map_err(error)?;
        let mut out = Vec::with_capacity(ords.len());
        for chunk in ords.chunks(65536) {
            let rows = s
                .query_map([serde_json::to_string(chunk).map_err(error)?], |r| {
                    Ok((r.get::<_, i64>(0)? as usize, r.get(1)?))
                })
                .map_err(error)?;
            for row in rows {
                out.push(row.map_err(error)?);
            }
        }
        Ok(out)
    }
    pub fn positive(&self, k: &str, op: &str, v: &str) -> Result<Vec<String>, TxError> {
        if op == "regex" {
            let regex = crate::compile_filter_regex(v, false)
                .map_err(|e| TxError::new(400, "invalid", e))?;
            let db = self.db.lock().map_err(error)?;
            let mut s = db
                .prepare_cached(
                    "SELECT f.ord,f.code,p.value FROM prop p JOIN facts f USING(ord) WHERE name=?",
                )
                .map_err(error)?;
            let mut rows = s.query([k]).map_err(error)?;
            let mut ids = std::collections::BTreeMap::new();
            while let Some(r) = rows.next().map_err(error)? {
                if regex.is_match(&r.get::<_, String>(2).map_err(error)?) {
                    ids.insert(r.get::<_, i64>(0).map_err(error)?, r.get(1).map_err(error)?);
                }
            }
            return Ok(ids.into_values().collect());
        }
        let vals = if op == "in" {
            v.split(',').map(str::trim).collect()
        } else {
            vec![v]
        };
        let db = self.db.lock().map_err(error)?;
        let sql = if op == "exists" {
            "SELECT code FROM facts WHERE ord IN (SELECT ord FROM prop WHERE name=?1) ORDER BY ord"
        } else {
            "SELECT code FROM facts WHERE ord IN (SELECT ord FROM prop WHERE name=?1 AND value IN (SELECT value FROM json_each(?2))) ORDER BY ord"
        };
        let mut s = db.prepare_cached(sql).map_err(error)?;
        let mut rows = if op == "exists" {
            s.query([k])
        } else {
            s.query(params![k, serde_json::to_string(&vals).map_err(error)?])
        }
        .map_err(error)?;
        let mut out = vec![];
        while let Some(r) = rows.next().map_err(error)? {
            out.push(r.get(0).map_err(error)?);
        }
        Ok(out)
    }
}

/// Fuzz helper exercising `LayerStore` SQLite reading, background/synchronous `Codes::read`,
/// JSON supplement indexing (`build`), and query methods on arbitrary/mutated bytes.
pub(crate) fn exercise_layer_store(data: &[u8]) {
    let _ = blob_ids(data);

    thread_local! {
        static FUZZ_LAYER: std::cell::RefCell<Option<(std::path::PathBuf, std::path::PathBuf, std::path::PathBuf)>> =
            const { std::cell::RefCell::new(None) };
    }
    let (raw_path, built_path) = FUZZ_LAYER.with(|slot| {
        let mut guard = slot.borrow_mut();
        if let Some((_, raw, built)) = guard.as_ref() {
            return (raw.clone(), built.clone());
        }
        let base = if Path::new("/dev/shm").is_dir() {
            std::path::PathBuf::from("/dev/shm")
        } else {
            std::env::temp_dir()
        };
        let dir = base.join(format!(
            "fsn-layer-fuzz-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::create_dir_all(&dir);
        let raw = dir.join("raw.sqlite");
        let built = dir.join("built.sqlite");
        *guard = Some((dir, raw.clone(), built.clone()));
        (raw, built)
    });

    let exercise_open = |store: LayerStore| {
        let _ = store.metadata();
        let _ = store.source();
        let langs: Vec<String> = store.name_languages().to_vec();
        let props = store.property_names().unwrap_or_default();
        let q_en = Query::new("alpha test", "en");
        let mut probe_ords: Vec<usize> = vec![0, 1, 2];
        if let Ok(postings) = store.names("en", &q_en) {
            for (_, ids) in postings.entries().take(4) {
                for &id in ids.iter().take(4) {
                    probe_ords.push(id);
                }
            }
        }
        for lang in langs.iter().take(2) {
            let q = Query::new("a", lang);
            let _ = store.names(lang, &q);
        }
        let prefixes = store.code_prefix("a").unwrap_or_default();
        let _ = store.code_prefix("");
        for (ord, _) in prefixes.iter().take(4) {
            probe_ords.push(*ord);
        }
        let _ = store.bodies_at(&probe_ords);
        // Calling `codes_at` synchronously initializes/joins `self.codes` (`Codes::read`).
        let _ = store.codes_at(&probe_ords);
        let mut probe_codes = vec!["a".to_owned(), "1".to_owned()];
        for (_, c) in prefixes.iter().take(3) {
            probe_codes.push(c.clone());
        }
        let _ = store.facts(&probe_codes);
        let prop_name = props.first().map(String::as_str).unwrap_or("status");
        for (op, val) in [
            ("=", "active"),
            ("in", "active,inactive"),
            ("exists", "true"),
            ("regex", "a.*"),
        ] {
            let _ = store.positive(prop_name, op, val);
            let _ = store.positive_ords(prop_name, op, val);
        }
    };

    // Path 1: Mutated SQLite layer file -> open_file + synchronous Codes::read + all queries
    if std::fs::write(&raw_path, data).is_ok() {
        if let Ok(db) = Connection::open_with_flags(&raw_path, OpenFlags::SQLITE_OPEN_READ_ONLY) {
            let _ = Codes::read(&db);
        }
        if let Ok(store) = LayerStore::open_file(&raw_path, "0".repeat(64)) {
            exercise_open(store);
        }
    }

    // Path 2: Arbitrary JSON supplement -> LayerStore::build -> open_file + queries
    if let Ok(val) = serde_json::from_slice::<Value>(data) {
        let _ = std::fs::remove_file(&built_path);
        if LayerStore::build(&built_path, &val, data).is_ok()
            && let Ok(store) = LayerStore::open_file(&built_path, "1".repeat(64))
        {
            exercise_open(store);
        }
    }
}
