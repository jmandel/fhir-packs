//! Standalone `tx-terminology/1` edition-format CodeSystem stores (`cs<V>-<digest>.db`).
use super::{
    BUILD_MILLIS, BUILT, IMPORTER_VERSION, OPENED,
    code_systems::{Header, PackageStore, add_names, walk_value, without},
    error, note_used, open_or_build_file,
    pool::{ReaderKind, ReaderPool},
    store_util::{hex_digest, ids_blob, read_link_digest, u32s, write_link_file},
};
use crate::{
    TxError,
    concept_names::NamePostings,
    field,
    indexed::{Indexed, inactive, str_value},
    list, primitive, text_search,
};
use rusqlite::{Connection, params};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
    sync::atomic::Ordering,
};

const FORMAT: &str = "tx-terminology/1";

fn store_path(dir: &Path, digest: &str) -> PathBuf {
    dir.join(format!("cs{IMPORTER_VERSION}-{digest}.db"))
}

fn link_path(dir: &Path, file_digest: &[u8; 32]) -> PathBuf {
    let hex = hex_digest(file_digest);
    dir.join(format!("cs{IMPORTER_VERSION}-file-{hex}.link"))
}

/// The format's tables, as tx/importers/sqlite-v2/schema.sql defines them, and this server's
/// side tables (`x_fsn_*`).
const SCHEMA: &str = "PRAGMA user_version=1;
CREATE TABLE code_system (cs_id INTEGER PRIMARY KEY, uri TEXT NOT NULL, version TEXT NOT NULL,
  name TEXT, title TEXT, description TEXT, release_date TEXT, content TEXT NOT NULL, case_sensitive INTEGER,
  hierarchy_meaning TEXT, default_language TEXT, compositional INTEGER, served INTEGER NOT NULL,
  concept_count INTEGER NOT NULL, active_count INTEGER NOT NULL, resource TEXT);
CREATE TABLE meta (key TEXT PRIMARY KEY, value TEXT NOT NULL) WITHOUT ROWID;
CREATE TABLE concept (id INTEGER PRIMARY KEY, cs_id INTEGER NOT NULL, code TEXT NOT NULL, active INTEGER NOT NULL,
  display TEXT);
CREATE TABLE item (id INTEGER PRIMARY KEY, concept_id INTEGER NOT NULL, kind INTEGER NOT NULL, external_id,
  cs_id INTEGER NOT NULL, language TEXT, use_id INTEGER, text TEXT NOT NULL, active INTEGER NOT NULL,
  preferred INTEGER NOT NULL DEFAULT 0, rank INTEGER);
CREATE TABLE item_use (use_id INTEGER PRIMARY KEY, system TEXT, code TEXT NOT NULL, display TEXT, role TEXT,
  as_property TEXT, language_display_rank INTEGER);
CREATE TABLE property (id INTEGER PRIMARY KEY, cs_id INTEGER NOT NULL, code TEXT NOT NULL, fhir_code TEXT,
  also_asked_as TEXT, uri TEXT, display TEXT, concept_id INTEGER, shape TEXT NOT NULL, role TEXT, fhir_type TEXT,
  subject_kind TEXT, subsumption INTEGER NOT NULL DEFAULT 0, closure_from INTEGER,
  refinable INTEGER NOT NULL DEFAULT 0, wildcard INTEGER NOT NULL DEFAULT 0, inverse_of INTEGER,
  by_target INTEGER NOT NULL DEFAULT 0, by_subject INTEGER NOT NULL DEFAULT 0, ordered INTEGER NOT NULL DEFAULT 0,
  lookup TEXT NOT NULL DEFAULT 'default', expansion TEXT NOT NULL DEFAULT 'asked', lookup_rank INTEGER,
  expansion_rank INTEGER, true_value TEXT, presentation TEXT, value_system TEXT,
  internal INTEGER NOT NULL DEFAULT 0, alias_parameter TEXT, alias_extension TEXT, alias_literals TEXT, fields TEXT,
  UNIQUE (cs_id, code));
CREATE TABLE filter (id INTEGER PRIMARY KEY, code TEXT, code_pattern TEXT, code_any_case INTEGER NOT NULL DEFAULT 0,
  description TEXT, operators TEXT NOT NULL, reads TEXT NOT NULL, allowed_values TEXT, value_prefix TEXT,
  value_case TEXT NOT NULL DEFAULT 'any', value_as_display INTEGER NOT NULL DEFAULT 0, where_literal TEXT,
  then_link TEXT);
CREATE TABLE property_member (parent_id INTEGER NOT NULL, child_id INTEGER NOT NULL,
  PRIMARY KEY (parent_id, child_id)) WITHOUT ROWID;
CREATE TABLE link (subject_id INTEGER NOT NULL, property_id INTEGER NOT NULL, group_id INTEGER NOT NULL,
  target_id INTEGER NOT NULL, active INTEGER NOT NULL, seq INTEGER,
  PRIMARY KEY (subject_id, property_id, group_id, target_id, active)) WITHOUT ROWID;
CREATE TABLE literal (subject_id INTEGER NOT NULL, property_id INTEGER NOT NULL, group_id INTEGER NOT NULL,
  value NOT NULL, active INTEGER NOT NULL, seq INTEGER,
  PRIMARY KEY (subject_id, property_id, group_id, value, active)) WITHOUT ROWID;
CREATE TABLE identifier (property_id INTEGER NOT NULL, value TEXT NOT NULL, subject_id INTEGER NOT NULL,
  resolves INTEGER NOT NULL DEFAULT 0, PRIMARY KEY (property_id, value, subject_id)) WITHOUT ROWID;
CREATE TABLE record (relation_id INTEGER NOT NULL, subject_id INTEGER NOT NULL, seq INTEGER NOT NULL,
  target_id INTEGER, active INTEGER NOT NULL, fields TEXT, PRIMARY KEY (relation_id, subject_id, seq)) WITHOUT ROWID;
CREATE TABLE value_label (property_id INTEGER NOT NULL, value NOT NULL, display TEXT NOT NULL,
  PRIMARY KEY (property_id, value)) WITHOUT ROWID;
CREATE TABLE mapping (concept_id INTEGER NOT NULL, property_id INTEGER, system TEXT NOT NULL, version TEXT,
  code TEXT NOT NULL, display TEXT, relationship TEXT NOT NULL, PRIMARY KEY (concept_id, system, code)) WITHOUT ROWID;
CREATE TABLE resource (type TEXT NOT NULL, id TEXT NOT NULL, url TEXT, version TEXT, json TEXT NOT NULL,
  PRIMARY KEY (type, id)) WITHOUT ROWID;
CREATE TABLE node_extra (id INTEGER PRIMARY KEY, json TEXT NOT NULL);
CREATE TABLE ix_set (kind INTEGER, property_id INTEGER, value_kind INTEGER, value, card INTEGER, data BLOB,
  PRIMARY KEY (kind, property_id, value, value_kind)) WITHOUT ROWID;
CREATE TABLE ix_in (target_id INTEGER NOT NULL, property_id INTEGER NOT NULL, active INTEGER NOT NULL,
  group_id INTEGER NOT NULL, seq INTEGER NOT NULL, subject_id INTEGER NOT NULL,
  PRIMARY KEY (target_id, property_id, active, group_id, seq, subject_id)) WITHOUT ROWID;
CREATE TABLE ix_by_subject (subject_id INTEGER NOT NULL, property_id INTEGER NOT NULL, value TEXT NOT NULL,
  PRIMARY KEY (subject_id, property_id, value)) WITHOUT ROWID;
CREATE TABLE ix_order (name TEXT, block INTEGER, data BLOB, PRIMARY KEY (name, block)) WITHOUT ROWID;
CREATE TABLE ix_key (name TEXT, key TEXT, id INTEGER, PRIMARY KEY (name, key, id)) WITHOUT ROWID;
CREATE TABLE ix_word (lang TEXT NOT NULL, word TEXT NOT NULL, stem TEXT NOT NULL, ids BLOB NOT NULL,
  PRIMARY KEY (lang, word)) WITHOUT ROWID;
CREATE VIRTUAL TABLE ix_text_display USING fts5(text, tokenize = 'trigram', content = '');
CREATE VIRTUAL TABLE ix_text_item USING fts5(text, tokenize = 'trigram', content = '');
CREATE TABLE x_fsn_meta (key TEXT PRIMARY KEY, value TEXT NOT NULL) WITHOUT ROWID;
CREATE TABLE x_fsn_concept (ord INTEGER PRIMARY KEY, id INTEGER NOT NULL, nest INTEGER);
CREATE TABLE x_fsn_parent (ord INTEGER NOT NULL, seq INTEGER NOT NULL, code TEXT NOT NULL,
  PRIMARY KEY (ord, seq)) WITHOUT ROWID;
CREATE TABLE x_fsn_child (ord INTEGER NOT NULL, seq INTEGER NOT NULL, code TEXT NOT NULL,
  PRIMARY KEY (ord, seq)) WITHOUT ROWID;
CREATE TABLE x_fsn_value (name TEXT NOT NULL, value TEXT NOT NULL, ord INTEGER NOT NULL, derived INTEGER NOT NULL);
CREATE TABLE x_fsn_word (lang TEXT NOT NULL, word TEXT NOT NULL, stem TEXT NOT NULL, ids BLOB NOT NULL,
  PRIMARY KEY (lang, word)) WITHOUT ROWID;
CREATE TABLE x_fsn_code (lc TEXT NOT NULL, ord INTEGER NOT NULL, PRIMARY KEY (lc, ord)) WITHOUT ROWID;
CREATE TABLE x_fsn_known (ord INTEGER PRIMARY KEY, not_selectable TEXT, status TEXT, inactive INTEGER NOT NULL,
  deprecated INTEGER NOT NULL);";

/// Built after the rows are in.
const INDEXES: &str = "CREATE UNIQUE INDEX concept_code ON concept(cs_id, code);
CREATE INDEX item_concept ON item(concept_id);
CREATE INDEX item_external ON item(external_id) WHERE external_id IS NOT NULL;
CREATE INDEX item_definition ON item(concept_id) WHERE kind = 1 AND preferred = 1;
CREATE INDEX identifier_code ON identifier(value) WHERE resolves > 0;
CREATE INDEX resource_url ON resource(type, url, version);
CREATE INDEX x_fsn_value_name ON x_fsn_value(name, value, derived, ord);
CREATE INDEX x_fsn_word_stem ON x_fsn_word(lang, stem);";

impl PackageStore {
    /// The store of `resource`, imported first if `dir` has none.
    #[cfg(test)]
    pub fn open(dir: &Path, resource: &Value) -> Result<Self, TxError> {
        Self::open_owned(dir, resource.clone())
    }
    /// `open` of a resource the caller no longer needs (building indexes it, not a copy).
    pub fn open_owned(dir: &Path, resource: Value) -> Result<Self, TxError> {
        std::fs::create_dir_all(dir).map_err(error)?;
        let source = serde_json::to_vec(&resource).map_err(error)?;
        let digest = format!("{:x}", Sha256::digest(&source));
        let path = store_path(dir, &digest);
        open_or_build_file(
            &path,
            |path| Self::open_file(path, digest.clone()),
            |pending| {
                let started = crate::clock::Instant::now();
                build(pending, resource, &source, &digest)?;
                BUILT.fetch_add(1, Ordering::Relaxed);
                BUILD_MILLIS.fetch_add(started.elapsed().as_millis() as usize, Ordering::Relaxed);
                Ok(())
            },
        )
    }
    /// The store recorded (`link`) for a file whose bytes have SHA-256 `file_digest`, when it
    /// is still there: equal bytes parse to an equal resource.
    pub fn linked(dir: &Path, file_digest: &[u8; 32]) -> Result<Option<Self>, TxError> {
        let link = link_path(dir, file_digest);
        let Some(digest) = read_link_digest(&link, note_used) else {
            return Ok(None);
        };
        let path = store_path(dir, &digest);
        if !path.is_file() {
            return Ok(None);
        }
        match Self::open_file(&path, digest) {
            Ok(store) => Ok(Some(store)),
            Err(e) => {
                eprintln!(
                    "{} ({}); ignoring corrupt linked store",
                    e.message,
                    path.display()
                );
                Ok(None)
            }
        }
    }
    /// Record that the file whose bytes have SHA-256 `file_digest` holds exactly the resource
    /// stored here (see `linked`).
    pub fn link(&self, dir: &Path, file_digest: &[u8; 32]) -> Result<(), TxError> {
        let path = link_path(dir, file_digest);
        note_used(&path);
        write_link_file(dir, &path, &self.digest, error)
    }
    pub(super) fn open_file(path: &Path, digest: String) -> Result<Self, TxError> {
        note_used(path);
        let db = ReaderPool::connect(path, ReaderKind::Standalone)?;
        crate::edition::file_facts::check_complete(&db, path).map_err(error)?;
        let (format, version): (String, String) = db
            .query_row(
                "SELECT (SELECT value FROM meta WHERE key='format'),(SELECT value FROM x_fsn_meta WHERE key='importer')",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .map_err(|e| error(format!("{}: {e}", path.display())))?;
        if format != FORMAT || version != IMPORTER_VERSION.to_string() {
            return Err(error(format!(
                "{}: format {format}, importer {version}; expected {FORMAT}, importer {IMPORTER_VERSION}",
                path.display()
            )));
        }
        let count: i64 = db
            .query_row("SELECT count(*) FROM x_fsn_concept", [], |r| r.get(0))
            .map_err(error)?;
        let count = usize::try_from(count).map_err(|_| error("negative concept count"))?;
        // Verify required schema tables/views are present and queryable so truncated or
        // corrupt databases are rejected at open time and rebuilt.
        for check in [
            "SELECT resource FROM code_system WHERE served=1 LIMIT 0",
            "SELECT json FROM p_source WHERE cs_idx=1 LIMIT 0",
            "SELECT nest,code,active FROM p_concept WHERE cs_idx=1 LIMIT 0",
            "SELECT ord,json FROM p_node WHERE cs_idx=1 LIMIT 0",
            "SELECT ord,seq,code FROM p_parent WHERE cs_idx=1 LIMIT 0",
            "SELECT ord,seq,code FROM p_child WHERE cs_idx=1 LIMIT 0",
            "SELECT name,value,ord,derived FROM p_value WHERE cs_idx=1 LIMIT 0",
            "SELECT lc,ord FROM p_code WHERE cs_idx=1 LIMIT 0",
            "SELECT ord,not_selectable,status,inactive,deprecated FROM p_known WHERE cs_idx=1 LIMIT 0",
            "SELECT value FROM p_walk WHERE cs_idx=1 LIMIT 0",
        ] {
            db.prepare(check).map_err(error)?;
        }
        let languages = db
            .prepare("SELECT DISTINCT lang FROM x_fsn_word ORDER BY lang")
            .map_err(error)?
            .query_map([], |r| r.get(0))
            .map_err(error)?
            .collect::<rusqlite::Result<_>>()
            .map_err(error)?;
        OPENED.fetch_add(1, Ordering::Relaxed);
        Ok(Self {
            db: ReaderPool::new(path, ReaderKind::Standalone, db),
            cs_idx: 1,
            digest,
            count,
            dynamic_known: false,
            languages,
        })
    }
    fn meta(&self, key: &str) -> Result<Value, TxError> {
        let db = self.db.take()?;
        let text: String = db
            .query_row("SELECT value FROM x_fsn_meta WHERE key=?", [key], |r| {
                r.get(0)
            })
            .map_err(error)?;
        serde_json::from_str(&text).map_err(error)
    }
    pub fn header(&self) -> Result<Header, TxError> {
        let resource: String = self
            .db
            .take()?
            .query_row("SELECT resource FROM code_system WHERE served=1", [], |r| {
                r.get(0)
            })
            .map_err(error)?;
        let strings = |v: Value| -> Vec<String> {
            v.as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect()
        };
        Ok(Header {
            resource: serde_json::from_str(&resource).map_err(error)?,
            languages: strings(self.meta("languages")?).into_iter().collect(),
            declared: strings(self.meta("declared")?),
        })
    }
}

/// Import `resource` (whose JSON is `source`, SHA-256 `digest`) into a new file at `path`.
fn build(path: &Path, resource: Value, source: &[u8], digest: &str) -> Result<(), TxError> {
    // (the resource is indexed, not copied; each concept's fact is made when it is
    // written and dropped, not kept for all concepts at once)
    let index = Indexed::new(resource);
    let resource = &index.resource;
    let c = index.c();
    let n = c.order.len();
    let fact = |o: usize| index.uncached_fact(o);
    let active: Vec<bool> = (0..n).map(|o| !inactive(&fact(o))).collect();
    // concept ids 1..=n, active ones first (the format's numbering), each group in
    // traversal order
    let mut id_of = vec![0u32; n];
    let mut next = 1u32;
    for want in [true, false] {
        for o in 0..n {
            if active[o] == want {
                id_of[o] = next;
                next += 1;
            }
        }
    }
    let active_count = active.iter().filter(|a| **a).count();
    let metadata = without(resource, "concept");
    let mut db = Connection::open(path).map_err(error)?;
    db.execute_batch("PRAGMA journal_mode=OFF; PRAGMA synchronous=OFF;")
        .map_err(error)?;
    db.execute_batch(SCHEMA).map_err(error)?;
    let tx = db.transaction().map_err(error)?;
    {
        let text = |k: &str| resource[k].as_str().map(str::to_owned);
        tx.execute(
            "INSERT INTO code_system VALUES(1,?,?,?,?,?,?,?,?,?,?,?,1,?,?,?)",
            params![
                field(resource, "url"),
                field(resource, "version"),
                text("name"),
                text("title"),
                text("description"),
                text("date"),
                text("content").unwrap_or_else(|| "complete".into()),
                resource["caseSensitive"].as_bool(),
                text("hierarchyMeaning"),
                text("language"),
                resource["compositional"].as_bool(),
                n as i64,
                active_count as i64,
                serde_json::to_string(&metadata).map_err(error)?,
            ],
        )
        .map_err(error)?;
        let mut meta = tx.prepare("INSERT INTO meta VALUES(?,?)").map_err(error)?;
        for (k, v) in [
            ("format", FORMAT.to_owned()),
            (
                "requires",
                "[\"identifier-text\",\"fhir-reading\"]".to_owned(),
            ),
            // (the written order; the server answers by the rules of a code system resource,
            // `Indexed`, not by the edition reader)
            (
                "order",
                r#"{"expansion":["stored"],"searchTies":["code"]}"#.to_owned(),
            ),
            (
                "provenance.importer",
                "fhirsmith-next package_store".to_owned(),
            ),
            ("provenance.importerVersion", IMPORTER_VERSION.to_string()),
            ("provenance.source.sha256", digest.to_owned()),
        ] {
            meta.execute(params![k, v]).map_err(error)?;
        }
        tx.execute(
            "INSERT INTO resource VALUES('CodeSystem',?,?,?,?)",
            params![
                field(resource, "id"),
                text("url"),
                text("version"),
                std::str::from_utf8(source).map_err(error)?,
            ],
        )
        .map_err(error)?;
        // the catalog: declared properties, then the other codes the concepts use, then the
        // hierarchy (`parent`, and `child` as its inverse)
        let mut codes: Vec<(String, Option<&Value>)> = vec![];
        let mut seen_codes: HashSet<String> = HashSet::new();
        for p in list(resource, "property") {
            let code = field(p, "code");
            if !code.is_empty() && seen_codes.insert(code.to_owned()) {
                codes.push((code.to_owned(), Some(p)));
            }
        }
        let mut used: Vec<&String> = index.declared().iter().collect();
        used.sort();
        for code in used {
            if seen_codes.insert(code.clone()) {
                codes.push((code.clone(), None));
            }
        }
        for code in ["parent", "child"] {
            if seen_codes.insert(code.to_owned()) {
                codes.push((code.to_owned(), None));
            }
        }
        let property_id: HashMap<&str, i64> = codes
            .iter()
            .enumerate()
            .map(|(i, (c, _))| (c.as_str(), i as i64 + 1))
            .collect();
        let mut prop = tx
            .prepare("INSERT INTO property(id,cs_id,code,uri,display,shape,fhir_type,subject_kind,subsumption,inverse_of) VALUES(?,1,?,?,?,?,?,'concept',?,?)")
            .map_err(error)?;
        for (code, declared) in &codes {
            let decl = |k: &str| declared.and_then(|p| p[k].as_str()).map(str::to_owned);
            let (shape, _target, subsumption, inverse) = match code.as_str() {
                "parent" => ("link", Some("concept"), 1, None),
                "child" => (
                    "link",
                    Some("concept"),
                    0,
                    property_id.get("parent").copied(),
                ),
                _ => ("literal", None, 0, None),
            };
            prop.execute(params![
                property_id[code.as_str()],
                code,
                decl("uri"),
                decl("description"),
                shape,
                decl("type"),
                subsumption,
                inverse,
            ])
            .map_err(error)?;
        }
        let mut concept = tx
            .prepare("INSERT INTO concept VALUES(?,1,?,?,?)")
            .map_err(error)?;
        let mut extra = tx
            .prepare("INSERT INTO node_extra VALUES(?,?)")
            .map_err(error)?;
        let mut xc = tx
            .prepare("INSERT INTO x_fsn_concept VALUES(?,?,?)")
            .map_err(error)?;
        let mut item = tx
            .prepare("INSERT INTO item(id,concept_id,kind,cs_id,language,use_id,text,active,preferred) VALUES(?,?,?,1,?,?,?,1,?)")
            .map_err(error)?;
        let mut item_use = tx
            .prepare("INSERT INTO item_use(use_id,system,code,display) VALUES(?,?,?,?)")
            .map_err(error)?;
        let mut literal = tx
            .prepare("INSERT OR IGNORE INTO literal(subject_id,property_id,group_id,value,active) VALUES(?,?,0,?,1)")
            .map_err(error)?;
        let mut link = tx
            .prepare("INSERT OR IGNORE INTO link VALUES(?,?,0,?,1,?)")
            .map_err(error)?;
        let mut xp = tx
            .prepare("INSERT INTO x_fsn_parent VALUES(?,?,?)")
            .map_err(error)?;
        let mut xch = tx
            .prepare("INSERT INTO x_fsn_child VALUES(?,?,?)")
            .map_err(error)?;
        let mut xv = tx
            .prepare("INSERT INTO x_fsn_value VALUES(?,?,?,?)")
            .map_err(error)?;
        let mut xcode = tx
            .prepare("INSERT OR IGNORE INTO x_fsn_code VALUES(?,?)")
            .map_err(error)?;
        let mut xknown = tx
            .prepare("INSERT INTO x_fsn_known VALUES(?,?,?,?,?)")
            .map_err(error)?;
        let mut uses: HashMap<String, i64> = HashMap::new();
        let mut next_item = n as i64 + 1;
        let default = resource["language"].as_str().unwrap_or("en");
        let mut names: HashMap<String, NamePostings<usize>> = HashMap::new();
        for o in 0..n {
            let fact = &fact(o);
            let id = id_of[o] as i64;
            let code = &c.order[o];
            concept
                .execute(params![id, code, active[o], fact["display"].as_str()])
                .map_err(error)?;
            let node = index.node_of(o);
            let node = &*node;
            let body = without(node, "concept");
            extra
                .execute(params![id, serde_json::to_string(&body).map_err(error)?])
                .map_err(error)?;
            xc.execute(params![o as i64, id, c.nesting[o].map(|n| n as i64)])
                .map_err(error)?;
            xcode
                .execute(params![code.to_lowercase(), o as i64])
                .map_err(error)?;
            // (only a concept with a value of one of them)
            let known = index.known_values(fact);
            if known.not_selectable.is_some()
                || known.status.is_some()
                || known.inactive
                || known.deprecated
            {
                xknown
                    .execute(params![
                        o as i64,
                        known.not_selectable,
                        known.status,
                        known.inactive,
                        known.deprecated
                    ])
                    .map_err(error)?;
            }
            // the rules' word index (`Indexed`'s text index), by ordinal
            add_names(&mut names, o, node, default);
            for designation in list(fact, "designation") {
                let value = field(designation, "value");
                if value.is_empty() {
                    continue;
                }
                let usage = &designation["use"];
                let use_id = if usage.is_object() {
                    let key = usage.to_string();
                    let fresh = uses.len() as i64 + 1;
                    let id = *uses.entry(key).or_insert(fresh);
                    if id == fresh {
                        item_use
                            .execute(params![
                                id,
                                usage["system"].as_str(),
                                field(usage, "code"),
                                usage["display"].as_str()
                            ])
                            .map_err(error)?;
                    }
                    Some(id)
                } else {
                    None
                };
                item.execute(params![
                    next_item,
                    id,
                    0,
                    designation["language"].as_str(),
                    use_id,
                    value,
                    0
                ])
                .map_err(error)?;
                next_item += 1;
            }
            if let Some(definition) = fact["definition"].as_str().filter(|d| !d.is_empty()) {
                item.execute(params![
                    next_item,
                    id,
                    1,
                    resource["language"].as_str(),
                    None::<i64>,
                    definition,
                    1
                ])
                .map_err(error)?;
                next_item += 1;
            }
            for p in list(fact, "property") {
                let key = field(p, "code");
                let Some(v) = primitive(p) else { continue };
                let value = str_value(v);
                let derived = p["_derived"] == true;
                xv.execute(params![key, value, o as i64, derived])
                    .map_err(error)?;
                if key == "parent" || key == "child" {
                    continue;
                }
                if let Some(pid) = property_id.get(key) {
                    literal.execute(params![id, pid, value]).map_err(error)?;
                }
            }
            for (seq, parent) in c.parents.get(code).into_iter().flatten().enumerate() {
                xp.execute(params![o as i64, seq as i64, parent])
                    .map_err(error)?;
                if let Some(po) = c.ordinal(parent) {
                    link.execute(params![
                        id,
                        property_id["parent"],
                        id_of[po] as i64,
                        seq as i64
                    ])
                    .map_err(error)?;
                }
            }
            for (seq, child) in c.children.get(&o).into_iter().flatten().enumerate() {
                xch.execute(params![o as i64, seq as i64, child])
                    .map_err(error)?;
            }
        }
        let mut word = tx
            .prepare("INSERT INTO x_fsn_word VALUES(?,?,?,?)")
            .map_err(error)?;
        for (lang, postings) in &mut names {
            postings.finish(lang);
            for (w, ids) in postings.entries() {
                word.execute(params![lang, w, text_search::stem(w, lang), ids_blob(ids)])
                    .map_err(error)?;
            }
        }
        // the written order (ids: place -> id; rank: id -> place) and FHIRsmith's walk
        let mut ids = vec![0u32; n + 1];
        let mut rank = vec![0u32; n + 1];
        for o in 0..n {
            ids[o] = id_of[o];
            rank[id_of[o] as usize] = o as u32;
        }
        let walk_codes = index.fhirsmith_walk();
        let walk: Vec<u32> = walk_codes
            .iter()
            .filter_map(|code| c.ordinal(code).map(|o| id_of[o]))
            .collect();
        let mut order = tx
            .prepare("INSERT INTO ix_order VALUES(?,?,?)")
            .map_err(error)?;
        for (name, array) in [("ids", &ids), ("rank", &rank), ("walk", &walk)] {
            for (block, part) in array.chunks(1024).enumerate() {
                order
                    .execute(params![name, block as i64, u32s(part.iter().copied())])
                    .map_err(error)?;
            }
        }
        let mut xmeta = tx
            .prepare("INSERT INTO x_fsn_meta VALUES(?,?)")
            .map_err(error)?;
        let mut languages: Vec<&String> = index.text_languages().iter().collect();
        languages.sort();
        let mut declared: Vec<&String> = index.declared().iter().collect();
        declared.sort();
        let walk = walk_value(&index);
        for (k, v) in [
            ("importer", Value::String(IMPORTER_VERSION.to_string())),
            ("languages", serde_json::json!(languages)),
            ("declared", serde_json::json!(declared)),
            ("walk", walk),
        ] {
            let text = match v {
                Value::String(s) if k == "importer" => s,
                v => v.to_string(),
            };
            xmeta.execute(params![k, text]).map_err(error)?;
        }
    }
    tx.execute_batch(INDEXES).map_err(error)?;
    tx.execute_batch(
        "INSERT INTO ix_text_display(rowid,text) SELECT id,display FROM concept WHERE display IS NOT NULL;
         INSERT INTO ix_text_item(rowid,text) SELECT id,text FROM item;",
    )
    .map_err(error)?;
    tx.commit().map_err(error)?;
    db.execute_batch(
        "ANALYZE; DROP TABLE IF EXISTS sqlite_stat4; INSERT INTO meta VALUES('complete','true');",
    )
    .map_err(error)?;
    Ok(())
}
