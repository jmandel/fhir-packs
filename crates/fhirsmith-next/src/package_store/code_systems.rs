//! Package CodeSystem reader (`PackageStore`), consolidated per-package CodeSystem
//! database (`CodeSystems`), and bounded fact cache (`Stored` / `Facts` / `KnownTable`).
use super::{
    BUILD_MILLIS, BUILT, DEFAULT_MIN_CONCEPTS, IMPORTER_VERSION, OPENED, error, note_used,
    open_or_build_file,
    pool::{ReaderKind, ReaderPool},
    store_util::{blob_ids, ids_blob},
    validate_digest,
};
use crate::{
    TxError,
    cache::LruCache,
    concept_names::NamePostings,
    field,
    indexed::{Concepts, Indexed, Walk, inactive, str_value},
    layer_store::NameStore,
    list, primitive,
    text_search::{self, Query},
};
use rusqlite::OptionalExtension;
use rusqlite::{Connection, params};
use serde_json::Value;
use std::{
    collections::{BTreeMap, BTreeSet, HashMap, HashSet},
    path::Path,
    sync::{
        Arc, LazyLock, Mutex, OnceLock, Weak,
        atomic::{AtomicUsize, Ordering},
    },
};

const PACKAGE_SCHEMA: &str = "
CREATE TABLE meta (key TEXT PRIMARY KEY,value TEXT NOT NULL) WITHOUT ROWID;
CREATE TABLE p_header (cs_idx INTEGER PRIMARY KEY,file TEXT NOT NULL,slot INTEGER NOT NULL,
  count INTEGER NOT NULL,resource TEXT NOT NULL,languages TEXT NOT NULL,declared TEXT NOT NULL,word_languages TEXT NOT NULL,
  dynamic_known INTEGER NOT NULL);
CREATE TABLE p_complete (file TEXT PRIMARY KEY) WITHOUT ROWID;
CREATE TABLE p_source (cs_idx INTEGER PRIMARY KEY,json TEXT NOT NULL);
CREATE TABLE p_concept (cs_idx INTEGER NOT NULL,ord INTEGER NOT NULL,nest INTEGER,code TEXT NOT NULL,
  active INTEGER NOT NULL,PRIMARY KEY (cs_idx,ord)) WITHOUT ROWID;
CREATE TABLE p_node (cs_idx INTEGER NOT NULL,ord INTEGER NOT NULL,json TEXT NOT NULL,
  PRIMARY KEY (cs_idx,ord)) WITHOUT ROWID;
CREATE TABLE p_parent (cs_idx INTEGER NOT NULL,ord INTEGER NOT NULL,seq INTEGER NOT NULL,code TEXT NOT NULL,
  PRIMARY KEY (cs_idx,ord,seq)) WITHOUT ROWID;
CREATE TABLE p_child (cs_idx INTEGER NOT NULL,ord INTEGER NOT NULL,seq INTEGER NOT NULL,code TEXT NOT NULL,
  PRIMARY KEY (cs_idx,ord,seq)) WITHOUT ROWID;
CREATE TABLE p_value (cs_idx INTEGER NOT NULL,name TEXT NOT NULL,value TEXT NOT NULL,ord INTEGER NOT NULL,derived INTEGER NOT NULL);
CREATE TABLE p_word (cs_idx INTEGER NOT NULL,lang TEXT NOT NULL,word TEXT NOT NULL,stem TEXT NOT NULL,ids BLOB NOT NULL,
  PRIMARY KEY (cs_idx,lang,word)) WITHOUT ROWID;
CREATE TABLE p_code (cs_idx INTEGER NOT NULL,lc TEXT NOT NULL,ord INTEGER NOT NULL,
  PRIMARY KEY (cs_idx,lc,ord)) WITHOUT ROWID;
CREATE TABLE p_known (cs_idx INTEGER NOT NULL,ord INTEGER NOT NULL,not_selectable TEXT,status TEXT,inactive INTEGER NOT NULL,
  deprecated INTEGER NOT NULL,PRIMARY KEY (cs_idx,ord)) WITHOUT ROWID;
CREATE TABLE p_walk (cs_idx INTEGER PRIMARY KEY,value TEXT NOT NULL);";

const PACKAGE_INDEXES: &str = "
CREATE INDEX p_value_name ON p_value(cs_idx,name,value,derived,ord);
CREATE INDEX p_word_stem ON p_word(cs_idx,lang,stem);";

/// What a start reads of a package store: the resource without its concepts, the primary
/// languages of its names (`Indexed::text_languages`) and every property code its concepts
/// use (`Indexed::declared`).
pub(crate) struct Header {
    pub resource: Value,
    pub languages: HashSet<String>,
    pub declared: Vec<String>,
}

pub(crate) struct PackageStore {
    pub(super) db: Arc<ReaderPool>,
    pub(super) cs_idx: i64,
    /// Only standalone resources are linked by their own JSON digest.
    pub(super) digest: String,
    /// The number of concepts (ordinals 0..count).
    pub(super) count: usize,
    pub(super) dynamic_known: bool,
    /// The primary languages the word index has names in.
    pub(super) languages: Vec<String>,
}

impl PackageStore {
    /// The `x_fsn_known` rows of the `count` concepts (`Stored::known`).
    pub(super) fn known(&self, count: usize) -> Result<KnownTable, TxError> {
        let db = self.db.take()?;
        let actual: i64 = db
            .query_row(
                "SELECT count(*) FROM p_concept WHERE cs_idx=?",
                [self.cs_idx],
                |r| r.get(0),
            )
            .map_err(error)?;
        let actual = usize::try_from(actual).map_err(|_| error("negative concept count"))?;
        let count = count.min(actual);
        let mut s = db
            .prepare_cached(
                "SELECT ord,not_selectable,status,inactive,deprecated FROM p_known WHERE cs_idx=?",
            )
            .map_err(error)?;
        let mut rows = s.query([self.cs_idx]).map_err(error)?;
        let mut table = KnownTable {
            texts: vec![],
            not_selectable: vec![0; count],
            status: vec![0; count],
            inactive: vec![false; count],
            deprecated: vec![false; count],
        };
        let mut interned: HashMap<String, u32> = HashMap::new();
        let mut intern = |text: Option<String>, texts: &mut Vec<String>| -> u32 {
            let Some(text) = text else { return 0 };
            *interned.entry(text).or_insert_with_key(|t| {
                texts.push(t.clone());
                texts.len() as u32
            })
        };
        while let Some(r) = rows.next().map_err(error)? {
            let Ok(ord) = usize::try_from(r.get::<_, i64>(0).map_err(error)?) else {
                continue;
            };
            if ord >= count {
                continue;
            }
            table.not_selectable[ord] = intern(r.get(1).map_err(error)?, &mut table.texts);
            table.status[ord] = intern(r.get(2).map_err(error)?, &mut table.texts);
            table.inactive[ord] = r.get(3).map_err(error)?;
            table.deprecated[ord] = r.get(4).map_err(error)?;
        }
        Ok(table)
    }
    /// The resource as it was imported, concepts included.
    pub fn source(&self) -> Result<Value, TxError> {
        serde_json::from_str(&self.source_text()?).map_err(error)
    }
    /// `source` as the text it was imported from.
    pub fn source_text(&self) -> Result<String, TxError> {
        self.db
            .take()?
            .prepare_cached("SELECT json FROM p_source WHERE cs_idx=?")
            .map_err(error)?
            .query_row([self.cs_idx], |r| r.get(0))
            .map_err(error)
    }
    /// Codes, ordinals and hierarchy, as the importer's `Indexed` had them.
    pub(super) fn concepts(
        &self,
        case_insensitive: bool,
        complete: bool,
    ) -> Result<Concepts, TxError> {
        let db = self.db.take()?;
        let initial = self.count.min(65_536);
        let mut c = Concepts {
            order: Vec::with_capacity(initial),
            nesting: Vec::with_capacity(initial),
            ..Default::default()
        };
        let mut s = db
            .prepare_cached("SELECT nest,code FROM p_concept WHERE cs_idx=? ORDER BY ord")
            .map_err(error)?;
        let mut rows = s.query([self.cs_idx]).map_err(error)?;
        while let Some(r) = rows.next().map_err(error)? {
            let nest = match r.get::<_, Option<i64>>(0).map_err(error)? {
                Some(n) => Some(u32::try_from(n).map_err(|_| error("invalid concept nesting"))?),
                None => None,
            };
            c.nesting.push(nest);
            c.order.push(r.get(1).map_err(error)?);
        }
        for nest in &c.nesting {
            if let Some(n) = nest
                && (*n as usize) >= c.order.len()
            {
                return Err(error("concept nesting ordinal out of bounds"));
            }
        }
        c.index_order();
        c.set_positions(case_insensitive, complete);
        let mut s = db
            .prepare_cached("SELECT ord,code FROM p_parent WHERE cs_idx=? ORDER BY ord,seq")
            .map_err(error)?;
        let mut rows = s.query([self.cs_idx]).map_err(error)?;
        while let Some(r) = rows.next().map_err(error)? {
            let ord = usize::try_from(r.get::<_, i64>(0).map_err(error)?)
                .map_err(|_| error("negative parent ordinal"))?;
            let Some(code) = c.order.get(ord) else {
                return Err(error("parent ordinal out of bounds"));
            };
            c.parents
                .entry(code.clone())
                .or_default()
                .push(r.get(1).map_err(error)?);
        }
        let mut s = db
            .prepare_cached("SELECT ord,code FROM p_child WHERE cs_idx=? ORDER BY ord,seq")
            .map_err(error)?;
        let mut rows = s.query([self.cs_idx]).map_err(error)?;
        while let Some(r) = rows.next().map_err(error)? {
            let ord = usize::try_from(r.get::<_, i64>(0).map_err(error)?)
                .map_err(|_| error("negative child ordinal"))?;
            if ord >= c.order.len() {
                return Err(error("child ordinal out of bounds"));
            }
            c.children
                .entry(ord)
                .or_default()
                .push(r.get(1).map_err(error)?);
        }
        Ok(c)
    }
    pub(super) fn active_flags(&self) -> Result<Vec<bool>, TxError> {
        let db = self.db.take()?;
        let mut s = db
            .prepare("SELECT active FROM p_concept WHERE cs_idx=? ORDER BY ord")
            .map_err(error)?;
        s.query_map([self.cs_idx], |r| r.get::<_, bool>(0))
            .map_err(error)?
            .collect::<rusqlite::Result<_>>()
            .map_err(error)
    }
    pub(super) fn walk(&self) -> Result<Option<Walk>, TxError> {
        let text: String = self
            .db
            .take()?
            .prepare_cached("SELECT value FROM p_walk WHERE cs_idx=?")
            .map_err(error)?
            .query_row([self.cs_idx], |r| r.get(0))
            .map_err(error)?;
        let walk: Value = serde_json::from_str(&text).map_err(error)?;
        if walk.is_null() {
            return Ok(None);
        }
        let strings = |v: &Value| -> Vec<String> {
            v.as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect()
        };
        let order = walk.get("order").filter(|v| v.is_array()).map(strings);
        let children = walk["children"]
            .as_object()
            .into_iter()
            .flatten()
            .map(|(k, v)| (k.clone(), strings(v)))
            .collect();
        let reached = walk["reached"]
            .as_object()
            .into_iter()
            .flatten()
            .filter_map(|(k, v)| Some((k.clone(), v.as_str()?.to_owned())))
            .collect();
        Ok(Some((order, children, reached)))
    }
    /// The concepts as written (without their child concepts), by ordinal.
    pub(super) fn nodes_at(&self, ords: &[usize]) -> Result<Vec<(usize, String)>, TxError> {
        let db = self.db.take()?;
        let mut s = db
            .prepare_cached(
                "SELECT ord,json FROM p_node WHERE cs_idx=?1 AND ord IN (SELECT value FROM json_each(?2))",
            )
            .map_err(error)?;
        let mut out = Vec::with_capacity(ords.len());
        for chunk in ords.chunks(32768) {
            let mut rows = s
                .query(params![
                    self.cs_idx,
                    serde_json::to_string(chunk).map_err(error)?
                ])
                .map_err(error)?;
            while let Some(r) = rows.next().map_err(error)? {
                let Ok(ord) = usize::try_from(r.get::<_, i64>(0).map_err(error)?) else {
                    continue;
                };
                out.push((ord, r.get(1).map_err(error)?));
            }
        }
        Ok(out)
    }
    pub(super) fn node_at(&self, ord: usize) -> Result<Option<String>, TxError> {
        let db = self.db.take()?;
        let mut s = db
            .prepare_cached("SELECT json FROM p_node WHERE cs_idx=?1 AND ord=?2")
            .map_err(error)?;
        let mut rows = s.query(params![self.cs_idx, ord as i64]).map_err(error)?;
        match rows.next().map_err(error)? {
            Some(r) => Ok(Some(r.get(0).map_err(error)?)),
            None => Ok(None),
        }
    }
    /// `Indexed::property_ordinals` over the stored values (those of the concepts' own
    /// properties and of the property `parent` for nesting), propagating SQLite errors.
    /// Returns `Ok(None)` when `op` is not supported by the stored property index.
    pub(super) fn try_property_ordinals(
        &self,
        key: &str,
        op: &str,
        operand: &str,
    ) -> Result<Option<Vec<usize>>, TxError> {
        let values: Option<Vec<&str>> = match op {
            "=" => Some(vec![operand]),
            "in" => Some(operand.split(',').map(str::trim).collect()),
            "exists" if operand == "true" => None,
            _ => return Ok(None),
        };
        let db = self.db.take()?;
        let out = match &values {
            Some(values) => {
                let mut s = db
                    .prepare_cached(
                        "SELECT DISTINCT ord FROM p_value WHERE cs_idx=?1 AND name=?2 AND value IN (SELECT value FROM json_each(?3)) AND derived=0 ORDER BY ord",
                    )
                    .map_err(error)?;
                let rows = s
                    .query_map(
                        params![
                            self.cs_idx,
                            key,
                            serde_json::to_string(values).map_err(error)?
                        ],
                        |r| r.get::<_, i64>(0),
                    )
                    .map_err(error)?;
                let mut out = Vec::new();
                for r in rows {
                    let o = r.map_err(error)?;
                    if let Ok(ord) = usize::try_from(o)
                        && ord < self.count
                    {
                        out.push(ord);
                    }
                }
                out
            }
            None => {
                let mut s = db
                    .prepare_cached(
                        "SELECT DISTINCT ord FROM p_value WHERE cs_idx=?1 AND name=?2 AND derived=0 ORDER BY ord",
                    )
                    .map_err(error)?;
                let rows = s
                    .query_map(params![self.cs_idx, key], |r| r.get::<_, i64>(0))
                    .map_err(error)?;
                let mut out = Vec::new();
                for r in rows {
                    let o = r.map_err(error)?;
                    if let Ok(ord) = usize::try_from(o)
                        && ord < self.count
                    {
                        out.push(ord);
                    }
                }
                out
            }
        };
        Ok(Some(out))
    }
    /// The ordinals of the concepts with any value of `key` in their facts (the derived
    /// `child` ones included) that is one of `values` (any value: `None`).
    pub(super) fn ordinals_with_values(
        &self,
        key: &str,
        values: Option<&[&str]>,
    ) -> Result<BTreeSet<usize>, TxError> {
        let db = self.db.take()?;
        let mut out = BTreeSet::new();
        match values {
            Some(values) => {
                let mut s = db
                    .prepare_cached(
                        "SELECT ord FROM p_value WHERE cs_idx=?1 AND name=?2 AND value IN (SELECT value FROM json_each(?3))",
                    )
                    .map_err(error)?;
                let mut rows = s
                    .query(params![
                        self.cs_idx,
                        key,
                        serde_json::to_string(values).map_err(error)?
                    ])
                    .map_err(error)?;
                while let Some(r) = rows.next().map_err(error)? {
                    if let Ok(ord) = usize::try_from(r.get::<_, i64>(0).map_err(error)?)
                        && ord < self.count
                    {
                        out.insert(ord);
                    }
                }
            }
            None => {
                let mut s = db
                    .prepare_cached("SELECT ord FROM p_value WHERE cs_idx=?1 AND name=?2")
                    .map_err(error)?;
                let mut rows = s.query(params![self.cs_idx, key]).map_err(error)?;
                while let Some(r) = rows.next().map_err(error)? {
                    if let Ok(ord) = usize::try_from(r.get::<_, i64>(0).map_err(error)?)
                        && ord < self.count
                    {
                        out.insert(ord);
                    }
                }
            }
        }
        Ok(out)
    }
    /// The ordinals of the concepts with a value of `key` (its facts' properties, the derived
    /// `child` ones included) matching `regex`, in order.
    pub(super) fn regex_ordinals(
        &self,
        key: &str,
        regex: &regex::Regex,
    ) -> Result<Vec<usize>, TxError> {
        let db = self.db.take()?;
        let mut s = db
            .prepare_cached("SELECT ord,value FROM p_value WHERE cs_idx=?1 AND name=?2")
            .map_err(error)?;
        let mut rows = s.query(params![self.cs_idx, key]).map_err(error)?;
        let mut ords = BTreeSet::new();
        while let Some(r) = rows.next().map_err(error)? {
            if regex.is_match(r.get_ref(1).map_err(error)?.as_str().map_err(error)?)
                && let Ok(ord) = usize::try_from(r.get::<_, i64>(0).map_err(error)?)
                && ord < self.count
            {
                ords.insert(ord);
            }
        }
        Ok(ords.into_iter().collect())
    }
}

impl NameStore for PackageStore {
    fn name_languages(&self) -> &[String] {
        &self.languages
    }
    fn names(&self, lang: &str, query: &Query) -> Result<NamePostings<usize>, TxError> {
        let db = self.db.take()?;
        let mut rows: BTreeMap<String, Vec<usize>> = BTreeMap::new();
        let mut exact = db
            .prepare_cached("SELECT word,ids FROM p_word WHERE cs_idx=?1 AND lang=?2 AND word=?3")
            .map_err(error)?;
        let mut prefix = db
            .prepare_cached(
                "SELECT word,ids FROM p_word WHERE cs_idx=?1 AND lang=?2 AND word>=?3 ORDER BY word",
            )
            .map_err(error)?;
        let mut stems = db
            .prepare_cached("SELECT word,ids FROM p_word WHERE cs_idx=?1 AND lang=?2 AND stem=?3")
            .map_err(error)?;
        let mut read = |s: &mut rusqlite::Statement, word: &str, starts: bool| {
            let mut found = s.query(params![self.cs_idx, lang, word]).map_err(error)?;
            while let Some(r) = found.next().map_err(error)? {
                let w: String = r.get(0).map_err(error)?;
                if starts && !w.starts_with(word) {
                    break;
                }
                if let std::collections::btree_map::Entry::Vacant(row) = rows.entry(w) {
                    let ids: Vec<usize> = blob_ids(&r.get::<_, Vec<u8>>(1).map_err(error)?)
                        .into_iter()
                        .filter(|&o| o < self.count)
                        .collect();
                    row.insert(ids);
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
    fn code_prefix(&self, prefix: &str) -> Result<Vec<(usize, String)>, TxError> {
        let db = self.db.take()?;
        let mut s = db
            .prepare_cached(
                "SELECT k.lc,k.ord,c.code FROM p_code k JOIN p_concept c ON c.cs_idx=k.cs_idx AND c.ord=k.ord WHERE k.cs_idx=?1 AND k.lc>=?2 ORDER BY k.lc,k.ord",
            )
            .map_err(error)?;
        let mut rows = s.query(params![self.cs_idx, prefix]).map_err(error)?;
        let mut out = vec![];
        while let Some(r) = rows.next().map_err(error)? {
            if !r
                .get_ref(0)
                .map_err(error)?
                .as_str()
                .map_err(error)?
                .starts_with(prefix)
            {
                break;
            }
            if let Ok(ord) = usize::try_from(r.get::<_, i64>(1).map_err(error)?)
                && ord < self.count
            {
                out.push((ord, r.get(2).map_err(error)?));
            }
        }
        Ok(out)
    }
    fn bodies_at(&self, ords: &[usize]) -> Result<HashMap<usize, Value>, TxError> {
        self.nodes_at(ords)?
            .into_iter()
            .map(|(o, json)| Ok((o, serde_json::from_str(&json).map_err(error)?)))
            .collect()
    }
    fn codes_at(&self, ords: &[usize]) -> Result<Vec<(usize, String)>, TxError> {
        let db = self.db.take()?;
        let mut s = db
            .prepare_cached(
                "SELECT ord,code FROM p_concept WHERE cs_idx=?1 AND ord IN (SELECT value FROM json_each(?2))",
            )
            .map_err(error)?;
        let mut out = Vec::with_capacity(ords.len());
        for chunk in ords.chunks(32768) {
            let rows = s
                .query_map(
                    params![self.cs_idx, serde_json::to_string(chunk).map_err(error)?],
                    |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?)),
                )
                .map_err(error)?;
            for row in rows {
                let (ord, code) = row.map_err(error)?;
                if let Ok(ord) = usize::try_from(ord)
                    && ord < self.count
                {
                    out.push((ord, code));
                }
            }
        }
        Ok(out)
    }
}

/// The consolidated CodeSystems in one source file, at their original positions.
#[derive(Default)]
pub struct PackageCodeSystems {
    pub indexes: Vec<(usize, Indexed)>,
    /// Every terminology resource in the source file is a stored CodeSystem.
    pub complete: bool,
}

/// Builder for the private CodeSystem database of a package or a manifest source.
pub struct CodeSystems<'a> {
    tx: &'a Connection,
    next: i64,
}

impl CodeSystems<'_> {
    /// The store of a package or manifest source whose input files (their names and bytes)
    /// have digest `digest`, built by `import` when it is not there or cannot be read
    /// (`open_or_build_file`): its code systems by the input file they are in. The importer
    /// version is in the name, so a server of another version builds its own.
    pub fn open_or_build(
        dir: &Path,
        digest: &str,
        import: impl FnOnce(&mut CodeSystems<'_>) -> Result<(), TxError>,
    ) -> Result<HashMap<String, PackageCodeSystems>, TxError> {
        validate_digest(digest)?;
        let path = dir.join(format!("csp{IMPORTER_VERSION}-{digest}.db"));
        open_or_build_file(&path, Self::open, |pending| {
            let started = crate::clock::Instant::now();
            let mut db = Connection::open(pending).map_err(error)?;
            db.execute_batch("PRAGMA journal_mode=OFF; PRAGMA synchronous=OFF;")
                .map_err(error)?;
            db.execute_batch(PACKAGE_SCHEMA).map_err(error)?;
            let tx = db.transaction().map_err(error)?;
            tx.execute("INSERT INTO meta VALUES('importer',?)", [IMPORTER_VERSION])
                .map_err(error)?;
            let mut writer = CodeSystems { tx: &tx, next: 0 };
            import(&mut writer)?;
            let count = writer.next as usize;
            tx.execute_batch(PACKAGE_INDEXES).map_err(error)?;
            tx.commit().map_err(error)?;
            db.execute_batch("ANALYZE; DROP TABLE IF EXISTS sqlite_stat4;")
                .map_err(error)?;
            BUILT.fetch_add(count, Ordering::Relaxed);
            BUILD_MILLIS.fetch_add(started.elapsed().as_millis() as usize, Ordering::Relaxed);
            Ok(())
        })
    }

    pub(super) fn open(path: &Path) -> Result<HashMap<String, PackageCodeSystems>, TxError> {
        Self::read_headers(path, None, &mut vec![])
    }
    pub fn open_leaf(
        path: &Path,
        selected: &std::collections::HashSet<i64>,
    ) -> Result<Vec<(i64, Indexed)>, TxError> {
        let mut result = vec![];
        Self::read_headers(path, Some(selected), &mut result)?;
        Ok(result)
    }
    fn read_headers(
        path: &Path,
        selected: Option<&std::collections::HashSet<i64>>,
        result: &mut Vec<(i64, Indexed)>,
    ) -> Result<HashMap<String, PackageCodeSystems>, TxError> {
        if selected.is_none() {
            note_used(path);
        }
        let pool = ReaderPool::shared(path)?;
        let db = pool.take()?;
        let version: u32 = db
            .query_row(
                "SELECT CAST(value AS INTEGER) FROM meta WHERE key='importer'",
                [],
                |r| r.get(0),
            )
            .map_err(error)?;
        if version != IMPORTER_VERSION {
            return Err(error(format!("{}: importer {version}", path.display())));
        }
        // Verify all required package-store tables exist and have the expected columns
        // so truncated or partially written stores are rejected and rebuilt cleanly.
        for check in [
            "SELECT json FROM p_source LIMIT 0",
            "SELECT cs_idx,ord,nest,code,active FROM p_concept LIMIT 0",
            "SELECT cs_idx,ord,json FROM p_node LIMIT 0",
            "SELECT cs_idx,ord,seq,code FROM p_parent LIMIT 0",
            "SELECT cs_idx,ord,seq,code FROM p_child LIMIT 0",
            "SELECT cs_idx,name,value,ord,derived FROM p_value LIMIT 0",
            "SELECT cs_idx,lang,word,stem,ids FROM p_word LIMIT 0",
            "SELECT cs_idx,lc,ord FROM p_code LIMIT 0",
            "SELECT cs_idx,ord,not_selectable,status,inactive,deprecated FROM p_known LIMIT 0",
            "SELECT cs_idx,value FROM p_walk LIMIT 0",
        ] {
            db.prepare(check).map_err(error)?;
        }
        let mut files = HashMap::<_, PackageCodeSystems>::new();
        let mut count = 0;
        let sql = "SELECT cs_idx,file,slot,count,resource,languages,declared,word_languages,dynamic_known FROM p_header";
        let ids: Option<rusqlite::vtab::array::Array> = selected.map(|ids| {
            std::rc::Rc::new(
                ids.iter()
                    .map(|&id| rusqlite::types::Value::Integer(id))
                    .collect(),
            )
        });
        let restrict = if ids.is_some() {
            " WHERE cs_idx IN (SELECT value FROM rarray(?))"
        } else {
            ""
        };
        let mut headers = db
            .prepare(&format!("{sql}{restrict} ORDER BY cs_idx"))
            .map_err(error)?;
        let mut rows = headers
            .query(rusqlite::params_from_iter(ids))
            .map_err(error)?;
        while let Some(row) = rows.next().map_err(error)? {
            let json = |at| -> Result<&str, TxError> {
                row.get_ref(at).map_err(error)?.as_str().map_err(error)
            };
            let header = Header {
                resource: serde_json::from_str(json(4)?).map_err(error)?,
                languages: serde_json::from_str(json(5)?).map_err(error)?,
                declared: serde_json::from_str(json(6)?).map_err(error)?,
            };
            let cs_idx: i64 = row.get(0).map_err(error)?;
            let declared_count = usize::try_from(row.get::<_, i64>(3).map_err(error)?)
                .map_err(|_| error("negative concept count"))?;
            let store = PackageStore {
                db: Arc::clone(&pool),
                cs_idx,
                digest: String::new(),
                count: declared_count,
                languages: serde_json::from_str(json(7)?).map_err(error)?,
                dynamic_known: row.get(8).map_err(error)?,
            };
            if selected.is_some() {
                result.push((cs_idx, Indexed::from_package_header(store, header)));
                continue;
            }
            let file: String = row.get(1).map_err(error)?;
            let slot = row.get(2).map_err(error)?;
            files
                .entry(file)
                .or_default()
                .indexes
                .push((slot, Indexed::from_package_header(store, header)));
            count += 1;
        }
        if selected.is_some() {
            return Ok(files);
        }
        let mut complete = db.prepare("SELECT file FROM p_complete").map_err(error)?;
        let mut rows = complete.query([]).map_err(error)?;
        while let Some(row) = rows.next().map_err(error)? {
            let file = row.get_ref(0).map_err(error)?.as_str().map_err(error)?;
            files
                .get_mut(file)
                .ok_or_else(|| error("complete file has no CodeSystems"))?
                .complete = true;
        }
        OPENED.fetch_add(count, Ordering::Relaxed);
        Ok(files)
    }

    /// Supplement layers have their own storage and rules. Ordinary package code
    /// systems, including empty or not-present stubs, share the package database.
    pub fn contains(resource: &Value) -> bool {
        resource["resourceType"] == "CodeSystem" && resource["supplements"].is_null()
    }

    pub fn complete_file(&mut self, file: &str) -> Result<(), TxError> {
        self.tx
            .execute("INSERT INTO p_complete VALUES(?)", [file])
            .map_err(error)?;
        Ok(())
    }

    pub fn add(&mut self, file: &str, slot: usize, source: Value) -> Result<(), TxError> {
        self.next += 1;
        let cs = self.next;
        let tx = self.tx;
        tx.prepare_cached("INSERT INTO p_source VALUES(?,?)")
            .map_err(error)?
            .execute(params![cs, source.to_string()])
            .map_err(error)?;
        let index = Indexed::new(source);
        let c = index.c();
        let resource = &index.resource;
        let mut concept = tx
            .prepare_cached("INSERT INTO p_concept VALUES(?,?,?,?,?)")
            .map_err(error)?;
        let mut node = tx
            .prepare_cached("INSERT INTO p_node VALUES(?,?,?)")
            .map_err(error)?;
        let mut parents = tx
            .prepare_cached("INSERT INTO p_parent VALUES(?,?,?,?)")
            .map_err(error)?;
        let mut children = tx
            .prepare_cached("INSERT INTO p_child VALUES(?,?,?,?)")
            .map_err(error)?;
        let mut values = tx
            .prepare_cached("INSERT INTO p_value VALUES(?,?,?,?,?)")
            .map_err(error)?;
        let mut lower_codes = tx
            .prepare_cached("INSERT INTO p_code VALUES(?,?,?)")
            .map_err(error)?;
        let mut known = tx
            .prepare_cached("INSERT INTO p_known VALUES(?,?,?,?,?,?)")
            .map_err(error)?;
        let mut names = HashMap::<String, NamePostings<usize>>::new();
        let default = resource["language"].as_str().unwrap_or("en");
        let mut dynamic_known = false;
        for (ord, code) in c.order.iter().enumerate() {
            let fact = index.uncached_fact(ord);
            concept
                .execute(params![cs, ord, c.nesting[ord], code, !inactive(&fact)])
                .map_err(error)?;
            let own = index.node_of(ord);
            let own = &*own;
            node.execute(params![cs, ord, without(own, "concept").to_string()])
                .map_err(error)?;
            lower_codes
                .execute(params![cs, code.to_lowercase(), ord])
                .map_err(error)?;
            let k = index.known_values(&fact);
            if k.not_selectable.is_some() || k.status.is_some() || k.inactive || k.deprecated {
                known
                    .execute(params![
                        cs,
                        ord,
                        k.not_selectable,
                        k.status,
                        k.inactive,
                        k.deprecated
                    ])
                    .map_err(error)?;
            }
            for p in list(&fact, "property") {
                dynamic_known |= p["valueDateTime"].is_string();
                if let Some(v) = primitive(p) {
                    values
                        .execute(params![
                            cs,
                            field(p, "code"),
                            str_value(v),
                            ord,
                            p["_derived"] == true
                        ])
                        .map_err(error)?;
                }
            }
            for (seq, parent) in c.parents.get(code).into_iter().flatten().enumerate() {
                parents
                    .execute(params![cs, ord, seq, parent])
                    .map_err(error)?;
            }
            for (seq, child) in c.children.get(&ord).into_iter().flatten().enumerate() {
                children
                    .execute(params![cs, ord, seq, child])
                    .map_err(error)?;
            }
            add_names(&mut names, ord, own, default);
        }
        let mut word = tx
            .prepare_cached("INSERT INTO p_word VALUES(?,?,?,?,?)")
            .map_err(error)?;
        let mut word_languages = Vec::new();
        for (lang, postings) in &mut names {
            postings.finish(lang);
            if postings.entries().next().is_some() {
                word_languages.push(lang);
            }
            for (w, ids) in postings.entries() {
                word.execute(params![
                    cs,
                    lang,
                    w,
                    text_search::stem(w, lang),
                    ids_blob(ids)
                ])
                .map_err(error)?;
            }
        }
        word_languages.sort_unstable();
        tx.prepare_cached("INSERT INTO p_walk VALUES(?,?)")
            .map_err(error)?
            .execute(params![cs, walk_value(&index).to_string()])
            .map_err(error)?;
        tx.prepare_cached("INSERT INTO p_header VALUES(?,?,?,?,?,?,?,?,?)")
            .map_err(error)?
            .execute(params![
                cs,
                file,
                slot,
                c.order.len(),
                without(resource, "concept").to_string(),
                serde_json::to_string(index.text_languages()).map_err(error)?,
                serde_json::to_string(index.declared()).map_err(error)?,
                serde_json::to_string(&word_languages).map_err(error)?,
                dynamic_known
            ])
            .map_err(error)?;
        Ok(())
    }
}

pub(super) fn without(resource: &Value, key: &str) -> Value {
    Value::Object(
        resource
            .as_object()
            .into_iter()
            .flatten()
            .filter(|(k, _)| *k != key)
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect(),
    )
}

pub(super) fn walk_value(index: &Indexed) -> Value {
    match index.walk_details() {
        None => Value::Null,
        Some((order, children, reached)) => serde_json::json!({
            "order": order, "children": children, "reached": reached,
        }),
    }
}

pub(super) fn add_names(
    names: &mut HashMap<String, NamePostings<usize>>,
    ord: usize,
    node: &Value,
    default: &str,
) {
    let mut add = |lang: &str, text: &str| {
        if !text.is_empty() {
            names
                .entry(text_search::primary(lang))
                .or_default()
                .add(ord, text);
        }
    };
    add(default, field(node, "display"));
    for d in list(node, "designation") {
        let lang = d["language"]
            .as_str()
            .filter(|s| !s.is_empty())
            .unwrap_or(default);
        add(lang, field(d, "value"));
    }
}

/// The facts of a stored code system kept in memory: true O(1) LRU by read recency,
/// bounded by `FACT_BYTES` per store and `ALL_FACT_BYTES` globally across all live stores,
/// with fair-share trimming so a saturated store cannot thrash a newly active store.
const FACT_BYTES: usize = 128 << 20;
const ALL_FACT_BYTES: usize = 256 << 20;
const MIN_STORE_FACT_BYTES: usize = 4 << 20;
pub(super) static ALL_KEPT: AtomicUsize = AtomicUsize::new(0);
static ALL_FACTS: LazyLock<Mutex<Vec<Weak<Mutex<Facts>>>>> = LazyLock::new(Default::default);

pub(super) struct Facts {
    pub(super) kept: LruCache<usize, (Arc<Value>, usize)>,
    pub(super) bytes: usize,
    max_bytes: usize,
    fair_floor: usize,
}
impl Default for Facts {
    fn default() -> Self {
        Self::with_limits(FACT_BYTES, MIN_STORE_FACT_BYTES)
    }
}
impl Facts {
    pub(super) fn with_limits(max_bytes: usize, fair_floor: usize) -> Self {
        Self {
            kept: LruCache::new(usize::MAX),
            bytes: 0,
            max_bytes,
            fair_floor,
        }
    }
    pub(super) fn get(&mut self, ord: usize) -> Option<Arc<Value>> {
        self.kept.get(&ord).map(|(fact, _)| Arc::clone(fact))
    }
    pub(super) fn contains(&self, ord: usize) -> bool {
        self.kept.peek(&ord).is_some()
    }
    pub(super) fn insert(&mut self, ord: usize, fact: Arc<Value>, bytes: usize) -> bool {
        if let Some((_, old_bytes)) = self.kept.insert(ord, (fact, bytes)) {
            self.bytes = self.bytes.saturating_sub(old_bytes);
            ALL_KEPT.fetch_sub(old_bytes, Ordering::Relaxed);
        }
        self.bytes += bytes;
        ALL_KEPT.fetch_add(bytes, Ordering::Relaxed);
        while self.bytes > self.max_bytes && self.kept.len() > 1 {
            if !self.evict_one() {
                break;
            }
        }
        ALL_KEPT.load(Ordering::Relaxed) > ALL_FACT_BYTES
    }
    fn evict_one(&mut self) -> bool {
        if let Some((_, (_, b))) = self.kept.pop_lru() {
            self.bytes = self.bytes.saturating_sub(b);
            ALL_KEPT.fetch_sub(b, Ordering::Relaxed);
            true
        } else {
            false
        }
    }
    fn trim_to(&mut self, target_bytes: usize, remaining_excess: &mut usize) {
        while self.bytes > target_bytes && *remaining_excess > 0 && self.kept.len() > 1 {
            let before = self.bytes;
            if !self.evict_one() {
                break;
            }
            *remaining_excess = remaining_excess.saturating_sub(before.saturating_sub(self.bytes));
        }
    }
}
impl Drop for Facts {
    fn drop(&mut self) {
        ALL_KEPT.fetch_sub(self.bytes, Ordering::Relaxed);
    }
}

pub(super) fn register_facts(facts: &Arc<Mutex<Facts>>) {
    let mut all = ALL_FACTS.lock().unwrap_or_else(|e| e.into_inner());
    all.retain(|w| w.strong_count() > 0);
    all.push(Arc::downgrade(facts));
}

/// Evicts LRU facts from stores exceeding their fair share until `ALL_KEPT <= global_cap`.
/// Must be called WITHOUT holding any individual `Facts` lock (uses `try_lock` so it
/// never deadlocks).
pub(super) fn trim_global_facts_to(global_cap: usize) {
    let current = ALL_KEPT.load(Ordering::Relaxed);
    if current <= global_cap {
        return;
    }
    let live: Vec<Arc<Mutex<Facts>>> = {
        let mut all = ALL_FACTS.lock().unwrap_or_else(|e| e.into_inner());
        all.retain(|w| w.strong_count() > 0);
        all.iter().filter_map(Weak::upgrade).collect()
    };
    trim_facts_slice(&live, current - global_cap, global_cap);
}

pub(super) fn trim_facts_slice(live: &[Arc<Mutex<Facts>>], mut excess: usize, global_cap: usize) {
    if live.is_empty() || excess == 0 {
        return;
    }
    let share = (global_cap / live.len()).max(1);
    for facts in live {
        if excess == 0 {
            return;
        }
        if let Ok(mut guard) = facts.try_lock() {
            let target = share.max(guard.fair_floor);
            guard.trim_to(target, &mut excess);
        }
    }
    if excess == 0 {
        return;
    }
    // Second pass without the floor if many active stores exceed the global cap.
    for facts in live {
        if excess == 0 {
            return;
        }
        if let Ok(mut guard) = facts.try_lock() {
            guard.trim_to(share, &mut excess);
        }
    }
}

/// `Indexed::known_values` of every concept of a stored code system, by ordinal: each
/// value as an index into `texts` (0: none) and the two flags.
pub(crate) struct KnownTable {
    texts: Vec<String>,
    not_selectable: Vec<u32>,
    status: Vec<u32>,
    inactive: Vec<bool>,
    deprecated: Vec<bool>,
}
impl KnownTable {
    /// (notSelectable, status, (inactive, deprecated)) of the concept at `ord`.
    pub fn at(&self, ord: usize) -> (Option<&str>, Option<&str>, (bool, bool)) {
        let text = |i: u32| (i > 0).then(|| self.texts[i as usize - 1].as_str());
        (
            self.not_selectable.get(ord).copied().and_then(text),
            self.status.get(ord).copied().and_then(text),
            (
                self.inactive.get(ord).copied().unwrap_or(false),
                self.deprecated.get(ord).copied().unwrap_or(false),
            ),
        )
    }
}

/// A code system resource of an `Indexed` held in a package store.
pub(crate) struct Stored {
    store: PackageStore,
    facts: Arc<Mutex<Facts>>,
    known: OnceLock<KnownTable>,
}
impl Stored {
    pub fn new(store: PackageStore) -> Self {
        let facts = Arc::new(Mutex::new(Facts::default()));
        register_facts(&facts);
        Self {
            store,
            facts,
            known: OnceLock::new(),
        }
    }
    /// The stored `known_values` of the `count` concepts (read on first use); transient SQLite
    /// errors are reported and return `None` without permanently caching `None` in `OnceLock`.
    pub fn known(&self, count: usize) -> Option<&KnownTable> {
        // The interpretation of deprecation dates can change without rebuilding the file.
        if self.store.dynamic_known {
            return None;
        }
        if let Some(table) = self.known.get() {
            return Some(table);
        }
        match self.store.known(count) {
            Ok(table) => {
                let _ = self.known.set(table);
                self.known.get()
            }
            Err(e) => {
                eprintln!("{}: {}", self.store.db.path.display(), e.message);
                None
            }
        }
    }
    pub fn store(&self) -> &PackageStore {
        &self.store
    }
    /// Small package systems stay lazy, including their code and hierarchy vectors.
    pub fn worth_warming(&self) -> bool {
        self.store.db.kind != ReaderKind::Consolidated || self.store.count >= DEFAULT_MIN_CONCEPTS
    }
    pub fn ordinals_with_values(
        &self,
        key: &str,
        values: Option<&[&str]>,
    ) -> Option<BTreeSet<usize>> {
        self.store
            .ordinals_with_values(key, values)
            .map_err(|e| eprintln!("{}: {}", self.store.db.path.display(), e.message))
            .ok()
    }
    fn report<T: Default>(&self, r: Result<T, TxError>) -> T {
        r.unwrap_or_else(|e| {
            eprintln!("{}: {}", self.store.db.path.display(), e.message);
            T::default()
        })
    }
    /// Same precedence as Concepts::ordinal + positions: exact spelling,
    /// otherwise the last folded ordinal in a case-insensitive system.
    pub fn point(&self, code: &str, folded: bool) -> Result<Option<usize>, TxError> {
        let db = self.store.db.take()?;
        db.query_row(
            "SELECT k.ord FROM p_code k JOIN p_concept c ON (k.cs_idx,k.ord)=(c.cs_idx,c.ord)
            WHERE k.cs_idx=?1 AND k.lc=?2 AND (?3 OR c.code=?4)
            ORDER BY (c.code=?4) DESC,k.ord DESC LIMIT 1",
            params![self.store.cs_idx, code.to_lowercase(), folded, code],
            |r| r.get(0),
        )
        .optional()
        .map_err(error)
    }
    fn relatives(&self, ord: usize) -> Result<(Option<String>, Vec<String>), TxError> {
        let db = self.store.db.take()?;
        let parent=db.query_row("SELECT p.code FROM p_concept c LEFT JOIN p_concept p ON p.cs_idx=c.cs_idx AND p.ord=c.nest WHERE c.cs_idx=? AND c.ord=?",params![self.store.cs_idx,ord],|r|r.get(0)).map_err(error)?;
        let mut stmt = db
            .prepare_cached("SELECT code FROM p_child WHERE cs_idx=? AND ord=? ORDER BY seq")
            .map_err(error)?;
        let children = stmt
            .query_map(params![self.store.cs_idx, ord], |r| r.get(0))
            .map_err(error)?
            .collect::<rusqlite::Result<_>>()
            .map_err(error)?;
        Ok((parent, children))
    }
    pub fn concepts(&self, resource: &Value) -> Concepts {
        self.report(self.store.concepts(
            crate::indexed::case_insensitive(resource),
            resource["content"] == "complete",
        ))
    }
    pub fn active_flags(&self) -> Vec<bool> {
        self.report(self.store.active_flags())
    }
    pub fn walk(&self) -> Option<Walk> {
        self.report(self.store.walk())
    }
    pub fn source(&self) -> Result<Value, TxError> {
        self.store.source()
    }
    pub fn source_text(&self) -> Result<String, TxError> {
        self.store.source_text()
    }
    pub fn try_property_ordinals(
        &self,
        key: &str,
        op: &str,
        operand: &str,
    ) -> Result<Option<Vec<usize>>, TxError> {
        self.store.try_property_ordinals(key, op, operand)
    }
    pub fn regex_ordinals(&self, key: &str, regex: &regex::Regex) -> Result<Vec<usize>, TxError> {
        self.store.regex_ordinals(key, regex)
    }
    pub fn fact(&self, index: &Indexed, ord: usize) -> Option<Arc<Value>> {
        if let Some(fact) = self
            .facts
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(ord)
        {
            return Some(fact);
        }
        if ord >= self.store.count {
            return None;
        }
        let text = match self.store.node_at(ord) {
            Ok(text) => text?,
            Err(e) => {
                eprintln!("{}: {}", self.store.db.path.display(), e.message);
                return None;
            }
        };
        let node: Value = serde_json::from_str(&text).ok()?;
        let fact = Arc::new(
            if !index.has_concepts()
                && let Ok((parent, children)) = self.relatives(ord)
            {
                index.enrich_fact(node, parent.as_deref(), &children)
            } else {
                index.fact_from(ord, node)
            },
        );
        let needs_global_trim = self.facts.lock().unwrap_or_else(|e| e.into_inner()).insert(
            ord,
            fact.clone(),
            text.len().saturating_mul(3),
        );
        if needs_global_trim {
            trim_global_facts_to(ALL_FACT_BYTES);
        }
        Some(fact)
    }
    pub fn prefetch(&self, index: &Indexed, ords: &[usize]) {
        let missing: Vec<usize> = {
            let kept = self.facts.lock().unwrap_or_else(|e| e.into_inner());
            ords.iter()
                .copied()
                .filter(|o| !kept.contains(*o) && *o < index.order().len())
                .collect()
        };
        if missing.len() < 2 {
            return;
        }
        // (no more than the store keeps: the loop that follows reads the rest one by one;
        // a large read is parsed on up to four threads)
        let build = |rows: &[(usize, String)]| -> Vec<(usize, Arc<Value>, usize)> {
            rows.iter()
                .filter_map(|(ord, text)| {
                    if *ord >= index.order().len() {
                        return None;
                    }
                    let node = serde_json::from_str::<Value>(text).ok()?;
                    Some((
                        *ord,
                        Arc::new(index.fact_from(*ord, node)),
                        text.len().saturating_mul(3),
                    ))
                })
                .collect()
        };
        let mut needs_global_trim = false;
        for chunk in missing.chunks(32768) {
            let read = self.report(self.store.nodes_at(chunk));
            let threads = if read.len() >= 8192 {
                std::thread::available_parallelism().map_or(1, |n| n.get().min(4))
            } else {
                1
            };
            let built: Vec<(usize, Arc<Value>, usize)> = if threads > 1 {
                std::thread::scope(|scope| {
                    let parts: Vec<_> = read
                        .chunks(read.len().div_ceil(threads))
                        .map(|part| scope.spawn(move || build(part)))
                        .collect();
                    parts
                        .into_iter()
                        .flat_map(|p| p.join().expect("a fact reading thread panicked"))
                        .collect()
                })
            } else {
                build(&read)
            };
            let mut kept = self.facts.lock().unwrap_or_else(|e| e.into_inner());
            for (ord, fact, bytes) in built {
                needs_global_trim |= kept.insert(ord, fact, bytes);
            }
            if kept.bytes > FACT_BYTES * 3 / 4 {
                break;
            }
        }
        if needs_global_trim {
            trim_global_facts_to(ALL_FACT_BYTES);
        }
    }
}
