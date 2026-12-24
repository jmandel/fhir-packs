//! `tx-terminology/1` SQLite writer and native Rust index builder.
//!
//! Replaces both `tools/tx_terminology.py` and the Node `sqlite-v2/indexes.js` build step
//! with pure Rust: creates fact tables, validates active-first concept numbering, builds
//! every `ix_*` table (`ix_set`, `ix_in`, `ix_by_subject`, `ix_order`, `ix_word`,
//! `ix_text_display`, `ix_text_item`), runs `ANALYZE` (keeping `sqlite_stat1` only),
//! `VACUUM`, and `PRAGMA integrity_check`.

use crate::roaring::RoaringBitmap;
use chrono::Utc;
use fhirsmith_next::edition::{bitmap, file_facts};
use fhirsmith_next::text_search;
use rusqlite::{Connection, OptionalExtension, params, types::Value as SqlValue};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::fs::File;
use std::io::{BufReader, Read};
use std::path::{Path, PathBuf};

pub const FORMAT: &str = "tx-terminology/1";
pub const USER_VERSION: i64 = 1;
pub const ORDER_BLOCK: usize = 1024;
pub const WORD_INDEX_FORMAT: &str = "text-match/1";
/// meta `requires` of the round-3 shape an importer writes before `reading::apply`, which
/// replaces it with `reading::REQUIRES` (a file is finished only in the fhir-reading revision).
pub const REQUIRES: &[&str] = &[file_facts::IDENTIFIER_TEXT];

pub const KIND_ALL: i64 = 1;
pub const KIND_ACTIVE: i64 = 2;
pub const KIND_LEAF: i64 = 3;
pub const KIND_DESCENDANTS: i64 = 4;
pub const KIND_PROP: i64 = 5;
pub const KIND_HAS_PROP: i64 = 6;
pub const KIND_RECORD: i64 = 7;

pub const VK_NONE: i64 = 0;
pub const VK_NODE: i64 = 1;
pub const VK_LITERAL: i64 = 2;

pub const FACTS_DDL: &str = r#"
CREATE TABLE code_system (
  cs_id INTEGER PRIMARY KEY, uri TEXT NOT NULL, version TEXT NOT NULL,
  name TEXT, title TEXT, description TEXT, release_date TEXT,
  content TEXT NOT NULL, case_sensitive INTEGER, hierarchy_meaning TEXT, default_language TEXT,
  compositional INTEGER,
  served INTEGER NOT NULL,
  concept_count INTEGER NOT NULL, active_count INTEGER NOT NULL,
  resource TEXT
);
CREATE TABLE meta (key TEXT PRIMARY KEY, value TEXT NOT NULL) WITHOUT ROWID;

CREATE TABLE concept (
  id INTEGER PRIMARY KEY, cs_id INTEGER NOT NULL, code TEXT NOT NULL, active INTEGER NOT NULL,
  display TEXT
);

CREATE TABLE item (
  id INTEGER PRIMARY KEY,
  concept_id INTEGER NOT NULL,
  kind INTEGER NOT NULL,
  external_id,
  cs_id INTEGER NOT NULL,
  language TEXT, use_id INTEGER, text TEXT NOT NULL,
  active INTEGER NOT NULL,
  preferred INTEGER NOT NULL DEFAULT 0,
  rank INTEGER
);
CREATE TABLE item_use (use_id INTEGER PRIMARY KEY, system TEXT, code TEXT NOT NULL, display TEXT,
  reported_as TEXT, role TEXT);

CREATE TABLE property (
  id INTEGER PRIMARY KEY, cs_id INTEGER NOT NULL, code TEXT NOT NULL, uri TEXT, display TEXT,
  concept_id INTEGER,
  shape TEXT NOT NULL,
  role TEXT,
  fhir_type TEXT,
  subject_kind TEXT,
  subsumption INTEGER NOT NULL DEFAULT 0,
  closure_from INTEGER,
  filterable INTEGER NOT NULL DEFAULT 1,
  refinable INTEGER NOT NULL DEFAULT 0,
  wildcard INTEGER NOT NULL DEFAULT 0,
  inverse_of INTEGER,
  by_target INTEGER NOT NULL DEFAULT 0,
  by_subject INTEGER NOT NULL DEFAULT 0,
  ordered INTEGER NOT NULL DEFAULT 0,
  filter_ops TEXT,
  report TEXT,
  fields TEXT,
  reported_as TEXT,
  also_asked_as TEXT,
  true_value TEXT,
  named_links INTEGER NOT NULL DEFAULT 0,
  name_any_case INTEGER NOT NULL DEFAULT 0,
  value_any_case INTEGER NOT NULL DEFAULT 0,
  default_value TEXT,
  match_display INTEGER NOT NULL DEFAULT 0,
  selects_members INTEGER NOT NULL DEFAULT 0,
  value_system TEXT,
  presentation TEXT,
  UNIQUE (cs_id, code)
);
CREATE TABLE property_member (parent_id INTEGER NOT NULL, child_id INTEGER NOT NULL,
  PRIMARY KEY (parent_id, child_id)) WITHOUT ROWID;

CREATE TABLE link (
  subject_id INTEGER NOT NULL, property_id INTEGER NOT NULL, group_id INTEGER NOT NULL,
  target_id INTEGER NOT NULL, active INTEGER NOT NULL,
  seq INTEGER,
  PRIMARY KEY (subject_id, property_id, group_id, target_id, active)
) WITHOUT ROWID;

CREATE TABLE literal (
  subject_id INTEGER NOT NULL, property_id INTEGER NOT NULL, group_id INTEGER NOT NULL,
  value NOT NULL, active INTEGER NOT NULL,
  seq INTEGER,
  PRIMARY KEY (subject_id, property_id, group_id, value, active)
) WITHOUT ROWID;

CREATE TABLE identifier (
  property_id INTEGER NOT NULL,
  value TEXT NOT NULL,
  subject_id INTEGER NOT NULL,
  resolves INTEGER NOT NULL DEFAULT 0,
  PRIMARY KEY (property_id, value, subject_id)
) WITHOUT ROWID;

CREATE TABLE record (
  relation_id INTEGER NOT NULL,
  subject_id INTEGER NOT NULL,
  seq INTEGER NOT NULL,
  target_id INTEGER,
  active INTEGER NOT NULL,
  fields TEXT,
  PRIMARY KEY (relation_id, subject_id, seq)
) WITHOUT ROWID;

CREATE TABLE value_label (property_id INTEGER NOT NULL, value NOT NULL, display TEXT NOT NULL,
  PRIMARY KEY (property_id, value)) WITHOUT ROWID;

CREATE TABLE mapping (
  concept_id INTEGER NOT NULL, property_id INTEGER, system TEXT NOT NULL, version TEXT, code TEXT NOT NULL,
  display TEXT,
  relationship TEXT NOT NULL,
  PRIMARY KEY (concept_id, system, code)
) WITHOUT ROWID;

CREATE TABLE resource (type TEXT NOT NULL, id TEXT NOT NULL, url TEXT, version TEXT, json TEXT NOT NULL,
  PRIMARY KEY (type, id)) WITHOUT ROWID;
CREATE TABLE node_extra (id INTEGER PRIMARY KEY, json TEXT NOT NULL);
"#;

pub const FACT_INDEXES_DDL: &str = r#"
CREATE UNIQUE INDEX concept_code ON concept(cs_id, code);
CREATE INDEX item_concept ON item(concept_id);
CREATE INDEX item_external ON item(external_id) WHERE external_id IS NOT NULL;
CREATE INDEX item_definition ON item(concept_id) WHERE kind = 1 AND preferred = 1;
CREATE INDEX identifier_code ON identifier(value) WHERE resolves > 0;
CREATE INDEX resource_url ON resource(type, url, version);
"#;

pub const IX_DDL: &str = r#"
CREATE TABLE IF NOT EXISTS ix_set   (kind INTEGER, property_id INTEGER, value_kind INTEGER, value, card INTEGER, data BLOB,
                       PRIMARY KEY (kind, property_id, value, value_kind)) WITHOUT ROWID;
CREATE TABLE IF NOT EXISTS ix_in    (target_id INTEGER NOT NULL, property_id INTEGER NOT NULL, active INTEGER NOT NULL,
                       group_id INTEGER NOT NULL, seq INTEGER NOT NULL, subject_id INTEGER NOT NULL,
                       PRIMARY KEY (target_id, property_id, active, group_id, seq, subject_id)) WITHOUT ROWID;
CREATE TABLE IF NOT EXISTS ix_by_subject (subject_id INTEGER NOT NULL, property_id INTEGER NOT NULL, value TEXT NOT NULL,
                       PRIMARY KEY (subject_id, property_id, value)) WITHOUT ROWID;
CREATE TABLE IF NOT EXISTS ix_order (name TEXT, block INTEGER, data BLOB, PRIMARY KEY (name, block)) WITHOUT ROWID;
CREATE TABLE IF NOT EXISTS ix_key   (name TEXT, key TEXT, id INTEGER, PRIMARY KEY (name, key, id)) WITHOUT ROWID;
CREATE INDEX IF NOT EXISTS ix_key_id ON ix_key(name, id);
CREATE TABLE IF NOT EXISTS ix_word  (lang TEXT NOT NULL, word TEXT NOT NULL, stem TEXT NOT NULL, ids BLOB NOT NULL,
                       PRIMARY KEY (lang, word)) WITHOUT ROWID;
CREATE INDEX IF NOT EXISTS ix_word_stem ON ix_word(lang, stem);
CREATE VIRTUAL TABLE IF NOT EXISTS ix_text_display USING fts5(text, tokenize = 'trigram', content = '');
CREATE VIRTUAL TABLE IF NOT EXISTS ix_text_item    USING fts5(text, tokenize = 'trigram', content = '');
"#;

pub type Result<T> = std::result::Result<T, String>;

/// What an importer states by rule about a property of its system (catalog `report`,
/// `reported_as`, `also_asked_as`, `true_value`, `role`); None / empty: nothing.
#[derive(Clone, Copy, Debug, Default)]
pub struct CatalogRule {
    pub report: Option<&'static str>,
    pub reported_as: Option<&'static str>,
    pub also_asked_as: &'static [&'static str],
    pub true_value: Option<&'static str>,
    pub role: Option<&'static str>,
    pub named_links: bool,
    /// a filter may name the property in any case
    pub name_any_case: bool,
    /// filter values match stored values in any case
    pub value_any_case: bool,
    /// the value of a concept without a row of the property
    pub default_value: Option<&'static str>,
    /// a link filter value may be the target's display
    pub match_display: bool,
    /// `=` / `in` select the members of the lists the property links to
    pub selects_members: bool,
    /// an identifier property's values are codes of this system
    pub value_system: Option<&'static str>,
    /// how a value is reported (JSON `{value?, parts?}`)
    pub presentation: Option<&'static str>,
}

/// Canonical identifier value: INTEGER when a canonical decimal signed 64-bit integer, else TEXT.
pub fn id_value(v: &str) -> SqlValue {
    let canonical = v == "0"
        || (!v.is_empty()
            && v.len() <= 19
            && !v.starts_with('0')
            && v.bytes().all(|b| b.is_ascii_digit()));
    if canonical && let Ok(n) = v.parse::<i64>() {
        return SqlValue::Integer(n);
    }
    SqlValue::Text(v.to_owned())
}

/// SHA-256 hex digest of a file, streamed in 4 MiB chunks.
pub fn sha256_file(path: &Path) -> Result<String> {
    let f = File::open(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let mut reader = BufReader::with_capacity(4 * 1024 * 1024, f);
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; 4 * 1024 * 1024];
    loop {
        let n = reader
            .read(&mut buf)
            .map_err(|e| format!("{}: {e}", path.display()))?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(format!("{:x}", hasher.finalize()))
}

/// Source provenance entry for `meta['provenance.sources']`.
pub fn source_info(path: &Path) -> Result<Value> {
    let meta = std::fs::metadata(path).map_err(|e| format!("{}: {e}", path.display()))?;
    Ok(json!({
        "name": path.file_name().and_then(|s| s.to_str()).unwrap_or(""),
        "size": meta.len(),
        "sha256": sha256_file(path)?,
    }))
}

#[derive(Clone, Debug)]
pub struct PropertySpec {
    pub id: i64,
    pub cs_id: i64,
    pub code: String,
    pub uri: Option<String>,
    pub display: Option<String>,
    pub concept_id: Option<i64>,
    pub shape: String,
    pub role: Option<String>,
    pub fhir_type: Option<String>,
    pub subsumption: i64,
    pub closure_from: Option<i64>,
    pub filterable: i64,
    pub refinable: i64,
    pub wildcard: i64,
    pub inverse_of: Option<i64>,
    pub by_target: i64,
    pub by_subject: i64,
    pub ordered: i64,
    pub filter_ops: Option<String>,
    pub report: Option<String>,
    pub fields: Option<String>,
    /// the name the property is reported and asked for under (NULL: its code)
    pub reported_as: Option<String>,
    /// further names a request may ask for it by (JSON list)
    pub also_asked_as: Option<String>,
    /// reported as a boolean: true when its value is this
    pub true_value: Option<String>,
    /// its links are read only where it is named
    pub named_links: i64,
    pub name_any_case: i64,
    pub value_any_case: i64,
    pub default_value: Option<String>,
    pub match_display: i64,
    pub selects_members: i64,
    pub value_system: Option<String>,
    pub presentation: Option<String>,
}

impl PropertySpec {
    pub fn new(code: impl Into<String>, shape: impl Into<String>) -> Self {
        let shape = shape.into();
        let by_subject = if shape == "identifier" { 1 } else { 0 };
        Self {
            id: 0,
            cs_id: 1,
            code: code.into(),
            uri: None,
            display: None,
            concept_id: None,
            shape,
            role: None,
            fhir_type: None,
            subsumption: 0,
            closure_from: None,
            filterable: 1,
            refinable: 0,
            wildcard: 0,
            inverse_of: None,
            by_target: 0,
            by_subject,
            ordered: 0,
            filter_ops: None,
            report: None,
            fields: None,
            reported_as: None,
            also_asked_as: None,
            true_value: None,
            named_links: 0,
            name_any_case: 0,
            value_any_case: 0,
            default_value: None,
            match_display: 0,
            selects_members: 0,
            value_system: None,
            presentation: None,
        }
    }
    pub fn uri(mut self, v: impl Into<String>) -> Self {
        self.uri = Some(v.into());
        self
    }
    pub fn display(mut self, v: impl Into<String>) -> Self {
        self.display = Some(v.into());
        self
    }
    pub fn concept_id(mut self, v: i64) -> Self {
        self.concept_id = Some(v);
        self
    }
    pub fn role(mut self, v: impl Into<String>) -> Self {
        self.role = Some(v.into());
        self
    }
    pub fn fhir_type(mut self, v: impl Into<String>) -> Self {
        self.fhir_type = Some(v.into());
        self
    }
    pub fn subsumption(mut self, v: bool) -> Self {
        self.subsumption = i64::from(v);
        self
    }
    pub fn closure_from(mut self, v: i64) -> Self {
        self.closure_from = Some(v);
        self
    }
    pub fn filterable(mut self, v: bool) -> Self {
        self.filterable = i64::from(v);
        self
    }
    pub fn refinable(mut self, v: bool) -> Self {
        self.refinable = i64::from(v);
        self
    }
    pub fn wildcard(mut self, v: bool) -> Self {
        self.wildcard = i64::from(v);
        self
    }
    pub fn inverse_of(mut self, v: i64) -> Self {
        self.inverse_of = Some(v);
        self
    }
    pub fn by_target(mut self, v: bool) -> Self {
        self.by_target = i64::from(v);
        self
    }
    pub fn by_subject(mut self, v: bool) -> Self {
        self.by_subject = i64::from(v);
        self
    }
    pub fn ordered(mut self, v: bool) -> Self {
        self.ordered = i64::from(v);
        self
    }
    pub fn filter_ops(mut self, ops: &[&str]) -> Self {
        self.filter_ops = Some(json!(ops).to_string());
        self
    }
    pub fn report(mut self, v: impl Into<String>) -> Self {
        self.report = Some(v.into());
        self
    }
    pub fn reported_as(mut self, v: impl Into<String>) -> Self {
        self.reported_as = Some(v.into());
        self
    }
    pub fn also_asked_as(mut self, names: &[&str]) -> Self {
        self.also_asked_as = Some(json!(names).to_string());
        self
    }
    pub fn true_value(mut self, v: impl Into<String>) -> Self {
        self.true_value = Some(v.into());
        self
    }
    pub fn fields(mut self, fields_json: &Value) -> Self {
        self.fields = Some(fields_json.to_string());
        self
    }
}

thread_local! {
    static ALLOW_OVERWRITE: std::cell::Cell<bool> = const { std::cell::Cell::new(true) };
}

/// Run `f` with overwrite enforcement enabled or disabled for `Writer::create` and
/// `check_dest_overwrite` on the current thread.
pub fn with_overwrite_policy<T>(allow_overwrite: bool, f: impl FnOnce() -> T) -> T {
    struct Reset(bool);
    impl Drop for Reset {
        fn drop(&mut self) {
            ALLOW_OVERWRITE.with(|c| c.set(self.0));
        }
    }
    let prev = ALLOW_OVERWRITE.with(|c| c.replace(allow_overwrite));
    let _reset = Reset(prev);
    f()
}

/// Refuse to overwrite an existing destination `.db` file when the current thread's
/// overwrite policy is `false` (used by `tx-import convert` without `-y`/`--yes`).
pub fn check_dest_overwrite(dest: &Path) -> Result<()> {
    let allow = ALLOW_OVERWRITE.with(|c| c.get());
    if !allow && dest.exists() {
        return Err(format!(
            "destination already exists: {} (pass -y / --yes to replace it)",
            dest.display()
        ));
    }
    Ok(())
}

struct TmpGuard {
    path: PathBuf,
    active: bool,
}

impl Drop for TmpGuard {
    fn drop(&mut self) {
        if self.active {
            let _ = std::fs::remove_file(&self.path);
            let _ = std::fs::remove_file(format!("{}-journal", self.path.display()));
            let _ = std::fs::remove_file(format!("{}-wal", self.path.display()));
            let _ = std::fs::remove_file(format!("{}-shm", self.path.display()));
        }
    }
}

pub struct Writer {
    pub dest: PathBuf,
    tmp: PathBuf,
    pub db: Connection,
    pub meta: BTreeMap<String, String>,
    pub properties: Vec<PropertySpec>,
    derived: Vec<(String, String)>,
    // Declared after `db` so SQLite closes its file handle before `TmpGuard` unlinks `tmp`.
    tmp_guard: TmpGuard,
}

impl Writer {
    pub fn create(dest: impl AsRef<Path>) -> Result<Self> {
        let dest = dest.as_ref().to_path_buf();
        check_dest_overwrite(&dest)?;
        if let Some(parent) = dest.parent()
            && !parent.as_os_str().is_empty()
        {
            std::fs::create_dir_all(parent).map_err(|e| format!("{}: {e}", parent.display()))?;
        }
        let mut tmp_name = dest
            .file_name()
            .ok_or_else(|| format!("invalid dest path: {}", dest.display()))?
            .to_os_string();
        tmp_name.push(".build");
        let tmp = dest.with_file_name(tmp_name);
        for suffix in ["", "-journal", "-wal", "-shm"] {
            let mut name = tmp.as_os_str().to_owned();
            name.push(suffix);
            if let Err(e) = std::fs::remove_file(&name)
                && e.kind() != std::io::ErrorKind::NotFound
            {
                return Err(format!("remove stale build {name:?}: {e}"));
            }
        }
        let tmp_guard = TmpGuard {
            path: tmp.clone(),
            active: true,
        };

        let db = Connection::open(&tmp).map_err(|e| format!("open {}: {e}", tmp.display()))?;
        db.execute_batch("PRAGMA page_size=4096; PRAGMA journal_mode=OFF; PRAGMA synchronous=OFF;")
            .map_err(|e| e.to_string())?;
        db.execute_batch(FACTS_DDL).map_err(|e| e.to_string())?;
        db.execute_batch(&format!("PRAGMA user_version={USER_VERSION}; BEGIN;"))
            .map_err(|e| e.to_string())?;

        Ok(Self {
            dest,
            tmp,
            db,
            meta: BTreeMap::new(),
            properties: Vec::new(),
            derived: Vec::new(),
            tmp_guard,
        })
    }

    pub fn add_property(&mut self, mut spec: PropertySpec) -> i64 {
        spec.id = (self.properties.len() + 1) as i64;
        let id = spec.id;
        self.properties.push(spec);
        id
    }

    pub fn property_mut(&mut self, id: i64) -> &mut PropertySpec {
        &mut self.properties[(id - 1) as usize]
    }

    /// Set each property's catalog facts as the importer's rule states them for its code and
    /// shape (`CatalogRule`).
    pub fn set_rules(&mut self, rule_of: fn(&str, &str) -> CatalogRule) {
        for p in &mut self.properties {
            let r = rule_of(&p.code, &p.shape);
            if let Some(v) = r.report {
                p.report = Some(v.to_owned());
            }
            if let Some(v) = r.reported_as {
                p.reported_as = Some(v.to_owned());
            }
            if !r.also_asked_as.is_empty() {
                p.also_asked_as = Some(json!(r.also_asked_as).to_string());
            }
            if let Some(v) = r.true_value {
                p.true_value = Some(v.to_owned());
            }
            if let Some(v) = r.role {
                p.role = Some(v.to_owned());
            }
            if r.named_links {
                p.named_links = 1;
            }
            if r.name_any_case {
                p.name_any_case = 1;
            }
            if r.value_any_case {
                p.value_any_case = 1;
            }
            if let Some(v) = r.default_value {
                p.default_value = Some(v.to_owned());
            }
            if r.match_display {
                p.match_display = 1;
            }
            if r.selects_members {
                p.selects_members = 1;
            }
            if let Some(v) = r.value_system {
                p.value_system = Some(v.to_owned());
            }
            if let Some(v) = r.presentation {
                p.presentation = Some(v.to_owned());
            }
        }
    }
    /// Merge `fields` into the served `code_system.resource` (an absent resource: a new
    /// object), keeping fields it already has.
    pub fn merge_resource(&self, fields: Vec<(&'static str, Value)>) -> Result<()> {
        if fields.is_empty() {
            return Ok(());
        }
        let raw: Option<String> = self
            .db
            .query_row("SELECT resource FROM code_system WHERE served=1", [], |r| {
                r.get(0)
            })
            .map_err(|e| e.to_string())?;
        let mut resource: Value = raw
            .as_deref()
            .map(serde_json::from_str)
            .transpose()
            .map_err(|e| format!("code_system.resource: {e}"))?
            .unwrap_or_else(|| json!({}));
        for (field, value) in fields {
            if resource.get(field).is_none() {
                resource[field] = value;
            }
        }
        self.db
            .execute(
                "UPDATE code_system SET resource=?1 WHERE served=1",
                [resource.to_string()],
            )
            .map_err(|e| e.to_string())?;
        Ok(())
    }
    pub fn set_meta(&mut self, key: impl Into<String>, value: impl Into<String>) {
        self.meta.insert(key.into(), value.into());
    }

    pub fn behaviour(&mut self, key: &str, value: &Value) {
        self.meta
            .insert(format!("behaviour.{key}"), value.to_string());
    }

    /// Write a derived-by-importer `ix_order` array (1,024 LE u32s per block).
    pub fn write_order(
        &mut self,
        name: &str,
        values: &[u32],
        reached: Option<usize>,
    ) -> Result<()> {
        self.db
            .execute_batch(
                "CREATE TABLE IF NOT EXISTS ix_order (name TEXT, block INTEGER, data BLOB, PRIMARY KEY (name, block)) WITHOUT ROWID;",
            )
            .map_err(|e| e.to_string())?;
        write_order_array(&self.db, name, values, reached)?;
        if !self
            .derived
            .iter()
            .any(|(t, n)| t == "ix_order" && n == name)
        {
            self.derived.push(("ix_order".into(), name.into()));
        }
        if let Some(r) = reached {
            self.meta
                .insert(format!("ix.ix_order.{name}.reached"), r.to_string());
        }
        Ok(())
    }

    /// Write a derived-by-importer `ix_key` table slice (e.g. SNOMED normal forms).
    pub fn write_keys<'a>(
        &mut self,
        name: &str,
        entries: impl IntoIterator<Item = (&'a str, u32)>,
    ) -> Result<usize> {
        self.db
            .execute_batch(
                "CREATE TABLE IF NOT EXISTS ix_key (name TEXT, key TEXT, id INTEGER, PRIMARY KEY (name, key, id)) WITHOUT ROWID;",
            )
            .map_err(|e| e.to_string())?;
        let mut stmt = self
            .db
            .prepare("INSERT OR IGNORE INTO ix_key VALUES (?1, ?2, ?3)")
            .map_err(|e| e.to_string())?;
        let mut count = 0usize;
        for (k, id) in entries {
            stmt.execute(params![name, k, id as i64])
                .map_err(|e| e.to_string())?;
            count += 1;
        }
        if !self.derived.iter().any(|(t, n)| t == "ix_key" && n == name) {
            self.derived.push(("ix_key".into(), name.into()));
        }
        Ok(count)
    }

    /// Finalize properties, fact indexes, metadata, the FHIR reading of the served system
    /// (`importers::system_reading`), all `ix_*` indexes, `ANALYZE`, `VACUUM`, integrity
    /// check, and atomic rename to `self.dest`.
    pub fn finish(self, importer: &str, sources: &[Value], summary: &Value) -> Result<Value> {
        let system: String = self
            .db
            .query_row("SELECT uri FROM code_system WHERE served=1", [], |r| {
                r.get(0)
            })
            .map_err(|e| format!("code_system row missing: {e}"))?;
        let reading = crate::importers::system_reading(&system).unwrap_or_default();
        self.finish_with_reading(importer, sources, summary, &reading)
    }

    /// `finish` with the FHIR reading given (tests: a reading of their own).
    pub fn finish_with_reading(
        mut self,
        importer: &str,
        sources: &[Value],
        summary: &Value,
        system_reading: &crate::reading::SystemReading,
    ) -> Result<Value> {
        let (cs_id, n) = self.write_round3(importer, sources, summary)?;

        // the FHIR reading of the system (docs/format-round4-spec.md)
        let reading = crate::reading::apply_reading(&self.db, system_reading, cs_id, n)
            .map_err(|e| format!("{}: {e}", self.dest.display()))?;

        // Build all ix_* tables natively in Rust
        let ix_stats = build_indexes(&self.db)?;
        check_meta_keys(&self.db).map_err(|e| format!("{}: {e}", self.dest.display()))?;

        // ANALYZE (sqlite_stat1 only), VACUUM, verify integrity
        finalize_sqlite(&self.db, &self.tmp)?;
        drop(self.db);
        verify_opens(&self.tmp)?;

        std::fs::rename(&self.tmp, &self.dest).map_err(|e| {
            format!(
                "rename {} -> {}: {e}",
                self.tmp.display(),
                self.dest.display()
            )
        })?;
        self.tmp_guard.active = false;
        let file_bytes = std::fs::metadata(&self.dest)
            .map_err(|e| e.to_string())?
            .len();
        Ok(json!({
            "indexes": ix_stats,
            "reading": reading,
            "fileBytes": file_bytes,
        }))
    }

    /// A round-3 file at `self.dest`, as an importer leaves it before `reading::apply` (tests
    /// of `tx-import upgrade`, which reads such files).
    #[cfg(test)]
    pub(crate) fn finish_round3(mut self) -> Result<()> {
        self.write_round3("test", &[], &json!({}))?;
        self.db
            .execute("VACUUM INTO ?1", [self.dest.to_string_lossy()])
            .map_err(|e| e.to_string())?;
        Ok(())
    }

    /// The round-3 shape every importer writes: the catalog rows, the fact indexes, the
    /// active-first numbering checked, the meta. Returns the served system's id and N.
    fn write_round3(
        &mut self,
        importer: &str,
        sources: &[Value],
        summary: &Value,
    ) -> Result<(i64, i64)> {
        let (cs_id, n, active_count): (i64, i64, i64) = self
            .db
            .query_row(
                "SELECT cs_id, concept_count, active_count FROM code_system WHERE served=1",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .map_err(|e| format!("code_system row missing: {e}"))?;

        // Aggregate property stats across all four statement tables
        type PropStat = (i64, Option<(i64, i64)>);
        let mut stats: HashMap<i64, PropStat> = HashMap::new();
        for sql in [
            "SELECT property_id,count(*),min(subject_id),max(subject_id) FROM link GROUP BY 1",
            "SELECT property_id,count(*),min(subject_id),max(subject_id) FROM literal GROUP BY 1",
            "SELECT property_id,count(*),min(subject_id),max(subject_id) FROM identifier GROUP BY 1",
            "SELECT relation_id,count(*),min(subject_id),max(subject_id) FROM record GROUP BY 1",
        ] {
            let mut stmt = self.db.prepare(sql).map_err(|e| e.to_string())?;
            let mut rows = stmt.query([]).map_err(|e| e.to_string())?;
            while let Some(r) = rows.next().map_err(|e| e.to_string())? {
                let pid: i64 = r.get(0).map_err(|e| e.to_string())?;
                let c: i64 = r.get(1).map_err(|e| e.to_string())?;
                let s_min: Option<i64> = r.get(2).map_err(|e| e.to_string())?;
                let s_max: Option<i64> = r.get(3).map_err(|e| e.to_string())?;
                let entry = stats.entry(pid).or_insert((0, None));
                entry.0 += c;
                if let (Some(a), Some(b)) = (s_min, s_max) {
                    entry.1 = Some(match entry.1 {
                        Some((lo, hi)) => (lo.min(a), hi.max(b)),
                        None => (a, b),
                    });
                }
            }
        }

        let kind_of = |range: Option<(i64, i64)>| -> Option<&'static str> {
            let (lo, hi) = range?;
            if hi <= n {
                Some("concept")
            } else if lo > n {
                Some("item")
            } else {
                Some("both")
            }
        };

        {
            let mut ins = self
                .db
                .prepare(
                    "INSERT INTO property (id,cs_id,code,uri,display,concept_id,shape,role,fhir_type,\
                     subsumption,closure_from,filterable,refinable,wildcard,inverse_of,by_target,\
                     by_subject,ordered,filter_ops,report,fields,subject_kind,reported_as,also_asked_as,true_value,named_links,\
                     name_any_case,value_any_case,default_value,match_display,selects_members,value_system,presentation) \
                     VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16,?17,?18,?19,?20,?21,?22,?23,?24,?25,?26,?27,?28,?29,?30,?31,?32,?33)",
                )
                .map_err(|e| e.to_string())?;
            for p in &self.properties {
                let s_kind = stats.get(&p.id).and_then(|&(_, s)| kind_of(s));
                ins.execute(params![
                    p.id,
                    p.cs_id,
                    p.code,
                    p.uri,
                    p.display,
                    p.concept_id,
                    p.shape,
                    p.role,
                    p.fhir_type,
                    p.subsumption,
                    p.closure_from,
                    p.filterable,
                    p.refinable,
                    p.wildcard,
                    p.inverse_of,
                    p.by_target,
                    p.by_subject,
                    p.ordered,
                    p.filter_ops,
                    p.report,
                    p.fields,
                    s_kind,
                    p.reported_as,
                    p.also_asked_as,
                    p.true_value,
                    p.named_links,
                    p.name_any_case,
                    p.value_any_case,
                    p.default_value,
                    p.match_display,
                    p.selects_members,
                    p.value_system,
                    p.presentation,
                ])
                .map_err(|e| format!("insert property {}: {e}", p.code))?;
            }
        }

        self.db
            .execute_batch("COMMIT;")
            .map_err(|e| e.to_string())?;
        self.db
            .execute_batch(FACT_INDEXES_DDL)
            .map_err(|e| e.to_string())?;

        // Check active-first concept numbering invariant
        let bad: i64 = self
            .db
            .query_row(
                "SELECT (SELECT count(*) FROM concept) <> ?1 \
                 OR (SELECT count(*) FROM concept WHERE active <> (id <= ?2)) \
                 OR (SELECT count(*) FROM item WHERE id <= ?1)",
                params![n, active_count],
                |r| r.get(0),
            )
            .map_err(|e| e.to_string())?;
        if bad != 0 {
            return Err(format!(
                "{}: concept numbering is not active-first 1..N (n={n}, active={active_count}), or an item id is <= N",
                self.tmp.display()
            ));
        }

        // Write meta
        let languages: Vec<String> = {
            let mut stmt = self
                .db
                .prepare(
                    "SELECT language FROM item WHERE cs_id=1 AND language IS NOT NULL GROUP BY language ORDER BY min(id)",
                )
                .map_err(|e| e.to_string())?;
            stmt.query_map([], |r| r.get(0))
                .map_err(|e| e.to_string())?
                .collect::<rusqlite::Result<Vec<_>>>()
                .map_err(|e| e.to_string())?
        };
        self.meta.insert("format".into(), FORMAT.into());
        self.meta
            .insert("requires".into(), json!(REQUIRES).to_string());
        self.meta
            .insert("languages".into(), json!(languages).to_string());
        if !self.derived.is_empty() {
            let d: Vec<Value> = self
                .derived
                .iter()
                .map(|(t, n)| json!({"table": t, "name": n}))
                .collect();
            self.meta
                .insert("derived-by-importer".into(), json!(d).to_string());
        }
        self.meta
            .insert("provenance.importer".into(), importer.into());
        self.meta.insert(
            "provenance.builtAt".into(),
            Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true),
        );
        self.meta
            .insert("provenance.sources".into(), json!(sources).to_string());
        self.meta
            .insert("provenance.importerStats".into(), summary.to_string());

        self.db.execute_batch("BEGIN;").map_err(|e| e.to_string())?;
        {
            let mut ins = self
                .db
                .prepare("INSERT OR REPLACE INTO meta VALUES (?1, ?2)")
                .map_err(|e| e.to_string())?;
            for (k, v) in &self.meta {
                ins.execute(params![k, v]).map_err(|e| e.to_string())?;
            }
        }
        self.db
            .execute_batch("COMMIT;")
            .map_err(|e| e.to_string())?;
        Ok((cs_id, n))
    }
}

/// Refuse a file whose meta has a key the format does not have (`file_facts::is_known_key`,
/// the keys of the fhir-reading revision): a misspelt key would be ignored by every reader.
pub fn check_meta_keys(db: &Connection) -> Result<()> {
    let keys: Vec<String> = db
        .prepare("SELECT key FROM meta")
        .map_err(|e| e.to_string())?
        .query_map([], |r| r.get(0))
        .map_err(|e| e.to_string())?
        .collect::<rusqlite::Result<_>>()
        .map_err(|e| e.to_string())?;
    let mut unknown: Vec<&str> = keys
        .iter()
        .map(String::as_str)
        .filter(|k| !file_facts::is_known_key(k))
        .collect();
    unknown.sort_unstable();
    if unknown.is_empty() {
        Ok(())
    } else {
        Err(format!(
            "meta keys this writer does not know: {} (a misspelling? the format's keys are in docs/format-round4-spec.md)",
            unknown.join(", ")
        ))
    }
}

pub(crate) fn mark_complete(db: &Connection) -> Result<()> {
    db.execute(
        "INSERT OR REPLACE INTO meta VALUES ('complete', 'true')",
        [],
    )
    .map_err(|e| e.to_string())?;
    Ok(())
}

/// Finish a file: check the format's contracts (`check_contracts`), `ANALYZE` keeping
/// `sqlite_stat1` only, store the integrity facts (meta `integrity`), mark the file
/// complete, `VACUUM`, and run `PRAGMA integrity_check`.
pub fn finalize_sqlite(db: &Connection, path: &Path) -> Result<()> {
    check_contracts(db).map_err(|e| format!("{}: {e}", path.display()))?;
    db.execute_batch("ANALYZE; DROP TABLE IF EXISTS sqlite_stat4;")
        .map_err(|e| format!("finalize {}: {e}", path.display()))?;
    let integrity = crate::reading::integrity_of(db)?;
    db.execute(
        "INSERT OR REPLACE INTO meta VALUES ('integrity', ?1)",
        [serde_json::to_string(&integrity).map_err(|e| e.to_string())?],
    )
    .map_err(|e| e.to_string())?;
    mark_complete(db)?;
    db.execute_batch("PRAGMA journal_mode=DELETE; VACUUM;")
        .map_err(|e| format!("finalize {}: {e}", path.display()))?;
    let stat_tables: Vec<String> = {
        let mut s = db
            .prepare("SELECT name FROM sqlite_master WHERE name LIKE 'sqlite_stat%' ORDER BY 1")
            .map_err(|e| e.to_string())?;
        s.query_map([], |r| r.get(0))
            .map_err(|e| e.to_string())?
            .collect::<rusqlite::Result<Vec<_>>>()
            .map_err(|e| e.to_string())?
    };
    let check: String = db
        .query_row("PRAGMA integrity_check", [], |r| r.get(0))
        .map_err(|e| e.to_string())?;
    let uv: i64 = db
        .query_row("PRAGMA user_version", [], |r| r.get(0))
        .map_err(|e| e.to_string())?;
    if check != "ok" || stat_tables != ["sqlite_stat1"] || uv != USER_VERSION {
        return Err(format!(
            "{}: integrity={check}, stats={stat_tables:?}, user_version={uv}",
            path.display()
        ));
    }
    Ok(())
}

/// Open a finished file with the reader (its checks at open: meta, requires, id ranges,
/// catalog).
pub fn verify_opens(path: &Path) -> Result<()> {
    fhirsmith_next::edition::Edition::open(path)
        .map(drop)
        .map_err(|e| format!("the finished file does not open: {e}"))
}

/// The secondary indexes every file has (readers create none).
const REQUIRED_INDEXES: &[&str] = &[
    "concept_code",
    "item_concept",
    "item_external",
    "item_definition",
    "identifier_code",
    "resource_url",
    "ix_key_id",
    "ix_word_stem",
];

/// The contracts of the format a reader relies on (FORMAT-COMPAT.md, "Contracts"), checked
/// on a built file before it is finished. Reads every fact table once at most, and decodes
/// every descendants set (`ix_set` kind 4).
pub fn check_contracts(db: &Connection) -> Result<()> {
    let e = |e: rusqlite::Error| e.to_string();
    let one = |sql: &str| -> Result<i64> { db.query_row(sql, [], |r| r.get(0)).map_err(e) };
    let fail = |m: String| Err(format!("contract: {m}"));
    let (n, a): (i64, i64) = db
        .query_row(
            "SELECT concept_count,active_count FROM code_system WHERE served=1",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .map_err(|e| format!("contract: the served code_system row: {e}"))?;
    if n < 0 || a < 0 || a > n {
        return fail(format!(
            "invalid concept_count={n} / active_count={a} in served code_system"
        ));
    }
    // nodes: concepts 1..N, the active ones first (every row); items above N
    if one("SELECT count(*) FROM concept")? != n
        || one("SELECT coalesce(max(id),0) FROM concept")? != n
        || one("SELECT coalesce(min(id),1) FROM concept")? != 1
    {
        return fail(format!("concept ids are not 1..{n}"));
    }
    if one(&format!(
        "SELECT count(*) FROM concept WHERE active <> (id <= {a})"
    ))? != 0
    {
        return fail(format!("the active concepts are not 1..{a}"));
    }
    file_facts::check_id_ranges(db, n as u64, a as u64).map_err(|m| format!("contract: {m}"))?;
    let m = one("SELECT count(*) FROM item")?;
    let max_item = n
        .checked_add(m)
        .ok_or_else(|| "contract: item id range overflow".to_owned())?;
    if m > 0 && one("SELECT max(id) FROM item")? != max_item {
        return fail(format!("item ids are not exactly {}..{}", n + 1, max_item));
    }
    // the all and active sets: N and A members
    for (kind, card) in [(1, n), (2, a)] {
        let got: i64 = db
            .query_row(
                "SELECT coalesce(max(card),0) FROM ix_set WHERE kind=? AND property_id=0 AND value=0 AND value_kind=0",
                [kind],
                |r| r.get(0),
            )
            .map_err(e)?;
        if got != card {
            return fail(format!("ix_set kind {kind} has {got} members, not {card}"));
        }
    }
    // the catalog: one hierarchy, one list property
    if one("SELECT count(*) FROM property WHERE subsumption=1")? > 1 {
        return fail("more than one property with subsumption = 1".into());
    }
    if one("SELECT count(*) FROM property WHERE role='status'")? > 1 {
        return fail("more than one property with role status".into());
    }
    if one("SELECT count(*) FROM property WHERE ordered=1 AND shape='link'")? > 1 {
        return fail("more than one ordered link property".into());
    }
    // ix_set keys
    if one(
        "SELECT count(*) FROM ix_set WHERE kind NOT BETWEEN 1 AND 7 \
         OR (kind IN (1,2,3) AND (property_id<>0 OR value<>0 OR value_kind<>0)) \
         OR (kind IN (6,7) AND (value<>0 OR value_kind<>0)) OR (kind=4 AND value_kind<>1)",
    )? != 0
    {
        return fail(
            "an ix_set row whose kind, property, value or value kind breaks the conventions".into(),
        );
    }
    // descendants sets: concept ids, never their own anchor (the anchor is a number; the JS
    // index builder stores it as REAL)
    {
        let mut stmt = db
            .prepare("SELECT CAST(value AS INTEGER),data FROM ix_set WHERE kind=4")
            .map_err(e)?;
        let mut rows = stmt.query([]).map_err(e)?;
        while let Some(r) = rows.next().map_err(e)? {
            let anchor: i64 = r.get(0).map_err(e)?;
            let data: Vec<u8> = r.get(1).map_err(e)?;
            let mut bad = None;
            bitmap::ranges(&data, |lo, hi| {
                if lo < 1 || i64::from(hi) > n {
                    bad = Some(format!("ids {lo}..{hi} outside 1..{n}"));
                } else if i64::from(lo) <= anchor && anchor <= i64::from(hi) {
                    bad = Some("it contains its own concept".to_owned());
                }
            })
            .map_err(|m| format!("contract: descendants set of {anchor}: {m}"))?;
            if let Some(m) = bad {
                return fail(format!("the descendants set of concept {anchor}: {m}"));
            }
        }
    }
    // links by target, identifiers by subject: exactly the rows the catalog flags name
    if one("SELECT count(*) FROM ix_in")?
        != one(
            "SELECT count(*) FROM link WHERE property_id IN (SELECT id FROM property WHERE by_target=1)",
        )?
    {
        return fail("ix_in does not hold exactly the links of the by_target properties".into());
    }
    if one("SELECT count(*) FROM ix_by_subject")?
        != one(
            "SELECT count(*) FROM identifier WHERE property_id IN (SELECT id FROM property WHERE by_subject=1)",
        )?
    {
        return fail(
            "ix_by_subject does not hold exactly the identifiers of the by_subject properties"
                .into(),
        );
    }
    // stored orders: contiguous blocks of 1,024 little-endian u32s, all full but the last
    {
        let mut stmt = db
            .prepare("SELECT name,count(*),max(block),min(block),sum(length(data)),sum(length(data)<>4096 AND block<>(SELECT max(block) FROM ix_order o WHERE o.name=x.name)) FROM ix_order x GROUP BY name")
            .map_err(e)?;
        let mut rows = stmt.query([]).map_err(e)?;
        let walk_reached: Option<i64> = db
            .query_row(
                "SELECT CAST(value AS INTEGER) FROM meta WHERE key='ix.ix_order.walk.reached'",
                [],
                |r| r.get(0),
            )
            .optional()
            .map_err(e)?;
        while let Some(r) = rows.next().map_err(e)? {
            let name: String = r.get(0).map_err(e)?;
            let (blocks, last, first, bytes, short): (i64, i64, i64, i64, i64) = (
                r.get(1).map_err(e)?,
                r.get(2).map_err(e)?,
                r.get(3).map_err(e)?,
                r.get(4).map_err(e)?,
                r.get(5).map_err(e)?,
            );
            if first != 0 || last != blocks - 1 || short != 0 || bytes % 4 != 0 {
                return fail(format!(
                    "ix_order {name}: blocks are not 0..k of 1,024 entries"
                ));
            }
            let len = bytes / 4;
            let ok = match name.as_str() {
                "rank" | "ids" => len == n + 1,
                "walk" | "active" => len <= n,
                _ => true,
            };
            if !ok {
                return fail(format!("ix_order {name} has {len} entries (N = {n})"));
            }
            if name == "walk" && walk_reached.is_some_and(|r| r > len) {
                return fail(format!(
                    "ix.ix_order.walk.reached is above the walk's {len} entries"
                ));
            }
        }
    }
    // word index: little-endian u16 counts per concept id 0..N; a stemmer for every language
    if one(&format!(
        "SELECT count(*) FROM ix_word WHERE word='' AND length(ids)<>{}",
        2 * (n + 1)
    ))? != 0
    {
        return fail("an ix_word counts row is not 2 * (N + 1) bytes".into());
    }
    let stemmers: Option<String> = db
        .query_row(
            "SELECT value FROM meta WHERE key='ix.ix_word.stemmers'",
            [],
            |r| r.get(0),
        )
        .optional()
        .map_err(e)?;
    let stemmers: HashMap<String, String> = stemmers
        .map(|s| {
            serde_json::from_str(&s).map_err(|e| format!("contract: ix.ix_word.stemmers: {e}"))
        })
        .transpose()?
        .unwrap_or_default();
    {
        let mut stmt = db.prepare("SELECT DISTINCT lang FROM ix_word").map_err(e)?;
        let langs = stmt
            .query_map([], |r| r.get::<_, String>(0))
            .map_err(e)?
            .collect::<rusqlite::Result<Vec<_>>>()
            .map_err(e)?;
        if let Some(l) = langs.iter().find(|l| !stemmers.contains_key(*l)) {
            return fail(format!(
                "ix_word language {l} has no ix.ix_word.stemmers entry"
            ));
        }
    }
    for name in REQUIRED_INDEXES {
        if one(&format!(
            "SELECT count(*) FROM sqlite_master WHERE type='index' AND name='{name}'"
        ))? != 1
        {
            return fail(format!("the index {name} is missing"));
        }
    }
    // meta: the reader's checks of its values, and every key known
    let meta: HashMap<String, String> = db
        .prepare("SELECT key,value FROM meta WHERE key NOT LIKE 'provenance.%'")
        .map_err(e)?
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
        .map_err(e)?
        .collect::<rusqlite::Result<_>>()
        .map_err(e)?;
    check_meta_keys(db).map_err(|m| format!("contract: {m}"))?;
    if !meta.contains_key("requires") {
        return fail("meta requires is missing".into());
    }
    file_facts::FileFacts::read(&meta, Path::new("meta")).map_err(|m| format!("contract: {m}"))?;
    if one("SELECT count(*) FROM sqlite_master WHERE type='index' AND name='filter_code'")? != 1 {
        return fail("the index filter_code is missing".into());
    }
    crate::reading::check_contracts(db)
}

/// Rebuild all `ix_*` tables in-place on an existing `tx-terminology/1` SQLite database,
/// preserving rows listed in `meta['derived-by-importer']`.
pub fn build_indexes(db: &Connection) -> Result<Value> {
    let derived = derived_by_importer(db)?;
    // the word-index selection: `search.names`, without the unlisted concepts
    let word_names = crate::reading::search_word_names(db)?;
    let unlisted = crate::reading::unlisted_sql(db)?;
    drop_indexes(db, &derived)?;
    db.execute_batch(IX_DDL).map_err(|e| e.to_string())?;

    let (cs_id, uri, n_i64, active_i64, default_lang): (i64, String, i64, i64, Option<String>) =
        db.query_row(
            "SELECT cs_id, uri, concept_count, active_count, default_language FROM code_system WHERE served=1",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
        )
        .map_err(|e| e.to_string())?;
    if n_i64 < 0 || active_i64 < 0 || active_i64 > n_i64 {
        return Err(format!(
            "invalid concept_count={n_i64} / active_count={active_i64}"
        ));
    }
    file_facts::check_id_ranges(db, n_i64 as u64, active_i64 as u64)?;
    let n = n_i64 as usize;
    let active_count = active_i64 as usize;

    db.execute_batch("BEGIN;").map_err(|e| e.to_string())?;
    let set_stats = build_sets(db, n, active_count)?;
    let in_rows = db
        .execute(
            "INSERT INTO ix_in SELECT target_id, property_id, active, group_id, coalesce(seq, 0), subject_id \
             FROM link WHERE property_id IN (SELECT id FROM property WHERE by_target = 1) ORDER BY 1, 2, 3, 4, 5, 6",
            [],
        )
        .map_err(|e| e.to_string())?;
    let by_subject_rows = db
        .execute(
            "INSERT INTO ix_by_subject SELECT subject_id, property_id, value \
             FROM identifier WHERE property_id IN (SELECT id FROM property WHERE by_subject = 1) ORDER BY 1, 2, 3",
            [],
        )
        .map_err(|e| e.to_string())?;
    let text_display_rows = db
        .execute(
            "INSERT INTO ix_text_display(rowid, text) SELECT id, display FROM concept \
             WHERE display IS NOT NULL AND display <> '' ORDER BY id",
            [],
        )
        .map_err(|e| e.to_string())?;
    let text_item_rows = db
        .execute(
            "INSERT INTO ix_text_item(rowid, text) SELECT id, text FROM item ORDER BY id",
            [],
        )
        .map_err(|e| e.to_string())?;
    db.execute_batch("COMMIT;").map_err(|e| e.to_string())?;

    let dialect = dialect_of(&uri);
    let derived_orders: HashSet<String> = derived
        .iter()
        .filter(|(t, _)| t == "ix_order")
        .map(|(_, n)| n.clone())
        .collect();

    db.execute_batch("BEGIN;").map_err(|e| e.to_string())?;
    let mut order_rows = 0usize;
    let mut derived_updated = false;
    let mut derived = derived;
    if matches!(dialect, Some("snomed" | "rxnorm"))
        && !(derived_orders.contains("rank") && derived_orders.contains("ids"))
    {
        let (rank, ids) = compute_order(db, dialect.unwrap(), n)?;
        if !derived_orders.contains("rank") {
            order_rows += write_order_array(db, "rank", &rank, None)?;
            derived.push(("ix_order".into(), "rank".into()));
            derived_updated = true;
        }
        if !derived_orders.contains("ids") {
            order_rows += write_order_array(db, "ids", &ids, None)?;
            derived.push(("ix_order".into(), "ids".into()));
            derived_updated = true;
        }
    }
    if derived_updated {
        // Record `rank` and `ids` in `derived-by-importer` (matching PR #489 JS
        // `sct-v2-common.js` / `import-rxnorm-v2.module.js`) so JS `indexes.js`
        // reindex preserves them instead of dropping them.
        let d: Vec<Value> = derived
            .iter()
            .map(|(t, n)| json!({"table": t, "name": n}))
            .collect();
        db.execute(
            "INSERT OR REPLACE INTO meta VALUES ('derived-by-importer', ?1)",
            [json!(d).to_string()],
        )
        .map_err(|e| e.to_string())?;
    }
    let word_rows = match &word_names {
        Some(names) => write_word_index(
            db,
            names,
            cs_id,
            n,
            default_lang.as_deref(),
            unlisted.as_deref(),
        )?,
        None => 0,
    };
    let active_order_rows = write_active_order(db, active_count)?;
    db.execute_batch("COMMIT;").map_err(|e| e.to_string())?;

    Ok(json!({
        "sets": set_stats,
        "in": in_rows,
        "bySubject": by_subject_rows,
        "textDisplay": text_display_rows,
        "textItem": text_item_rows,
        "order": order_rows,
        "words": word_rows,
        "activeOrder": active_order_rows,
    }))
}

/// Build the word index (`ix_word`) of the names `names` selects (`search.names`), leaving out
/// the names of the concepts `exclude` selects (SQL of concept ids), and write its meta:
/// `ix.ix_word.format` and each language's stemmer (`ix.ix_word.stemmers`).
pub fn write_word_index(
    db: &Connection,
    names: &file_facts::WordNames,
    cs_id: i64,
    n: usize,
    default_lang: Option<&str>,
    exclude: Option<&str>,
) -> Result<usize> {
    db.execute_batch(
        "DELETE FROM ix_word; DELETE FROM meta WHERE key IN ('ix.ix_word.format','ix.ix_word.stemmers');",
    )
    .map_err(|e| e.to_string())?;
    let count = build_word_index(db, names, cs_id, n, default_lang.unwrap_or("en"), exclude)?;
    let stemmers: BTreeMap<String, &str> = {
        let mut s = db
            .prepare("SELECT DISTINCT lang FROM ix_word")
            .map_err(|e| e.to_string())?;
        s.query_map([], |r| r.get::<_, String>(0))
            .map_err(|e| e.to_string())?
            .map(|l| l.map(|l| (l.clone(), text_search::stemmer_name(&l))))
            .collect::<rusqlite::Result<_>>()
            .map_err(|e| e.to_string())?
    };
    let keys = [
        ("ix.ix_word.format", WORD_INDEX_FORMAT.to_owned()),
        ("ix.ix_word.stemmers", json!(stemmers).to_string()),
    ];
    for (key, value) in keys {
        db.execute("INSERT OR REPLACE INTO meta VALUES (?1, ?2)", [key, &value])
            .map_err(|e| e.to_string())?;
    }
    Ok(count)
}

fn dialect_of(uri: &str) -> Option<&'static str> {
    match uri {
        "http://snomed.info/sct" => Some("snomed"),
        "http://loinc.org" => Some("loinc"),
        "http://www.nlm.nih.gov/research/umls/rxnorm" => Some("rxnorm"),
        _ => None,
    }
}

fn derived_by_importer(db: &Connection) -> Result<Vec<(String, String)>> {
    let raw: Option<String> = db
        .query_row(
            "SELECT value FROM meta WHERE key = 'derived-by-importer'",
            [],
            |r| r.get(0),
        )
        .optional()
        .map_err(|e| e.to_string())?;
    let Some(raw) = raw else {
        return Ok(vec![]);
    };
    let val: Value = serde_json::from_str(&raw).map_err(|e| e.to_string())?;
    let mut out = Vec::new();
    if let Some(arr) = val.as_array() {
        for item in arr {
            let t = item["table"]
                .as_str()
                .ok_or("bad derived-by-importer table")?;
            let n = item["name"]
                .as_str()
                .ok_or("bad derived-by-importer name")?;
            if t != "ix_key" && t != "ix_order" {
                return Err(format!("derived-by-importer: {t} rows cannot be kept"));
            }
            out.push((t.to_owned(), n.to_owned()));
        }
    }
    Ok(out)
}

fn drop_indexes(db: &Connection, derived: &[(String, String)]) -> Result<()> {
    db.execute("DELETE FROM meta WHERE key IN ('complete','integrity')", [])
        .map_err(|e| e.to_string())?;
    let mut keep: HashMap<&str, Vec<&str>> = HashMap::new();
    for (t, n) in derived {
        keep.entry(t.as_str()).or_default().push(n.as_str());
    }
    let tables: Vec<String> = {
        let mut s = db
            .prepare(
                "SELECT name FROM sqlite_master WHERE type = 'table' AND name LIKE 'ix\\_%' ESCAPE '\\' \
                 AND sql IS NOT NULL AND name NOT LIKE 'ix\\_text\\_%\\_%' ESCAPE '\\'",
            )
            .map_err(|e| e.to_string())?;
        s.query_map([], |r| r.get(0))
            .map_err(|e| e.to_string())?
            .collect::<rusqlite::Result<Vec<_>>>()
            .map_err(|e| e.to_string())?
    };
    for t in tables {
        if let Some(names) = keep.get(t.as_str()) {
            let j = json!(names).to_string();
            db.execute(
                &format!("DELETE FROM \"{t}\" WHERE name NOT IN (SELECT value FROM json_each(?1))"),
                [j],
            )
            .map_err(|e| e.to_string())?;
        } else {
            db.execute_batch(&format!("DROP TABLE IF EXISTS \"{t}\";"))
                .map_err(|e| e.to_string())?;
        }
    }
    let keep_prefixes: Vec<String> = derived
        .iter()
        .map(|(t, n)| format!("ix.{t}.{n}."))
        .collect();
    let ix_keys: Vec<String> = {
        let mut s = db
            .prepare("SELECT key FROM meta WHERE key LIKE 'ix.%'")
            .map_err(|e| e.to_string())?;
        s.query_map([], |r| r.get(0))
            .map_err(|e| e.to_string())?
            .collect::<rusqlite::Result<Vec<_>>>()
            .map_err(|e| e.to_string())?
    };
    for k in ix_keys {
        if !keep_prefixes.iter().any(|p| k.starts_with(p)) {
            db.execute("DELETE FROM meta WHERE key = ?1", [&k])
                .map_err(|e| e.to_string())?;
        }
    }
    Ok(())
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
enum SetVal {
    Int(i64),
    Text(String),
    Real(u64),
}

impl SetVal {
    fn from_sql(v: SqlValue) -> Self {
        match v {
            SqlValue::Integer(i) => SetVal::Int(i),
            SqlValue::Text(s) => SetVal::Text(s),
            SqlValue::Real(f) => SetVal::Real(f.to_bits()),
            SqlValue::Null => SetVal::Text(String::new()),
            SqlValue::Blob(b) => SetVal::Text(String::from_utf8_lossy(&b).into_owned()),
        }
    }
    fn to_sql(&self) -> SqlValue {
        match self {
            SetVal::Int(i) => SqlValue::Integer(*i),
            SetVal::Text(s) => SqlValue::Text(s.clone()),
            SetVal::Real(bits) => SqlValue::Real(f64::from_bits(*bits)),
        }
    }
}

fn build_sets(db: &Connection, n: usize, active_count: usize) -> Result<Value> {
    let mut out: HashMap<(i64, i64, i64, SetVal), RoaringBitmap> = HashMap::new();
    let mut put = |kind: i64, pid: i64, vk: i64, val: SetVal, bm: RoaringBitmap| {
        if bm.is_empty() {
            return;
        }
        out.entry((kind, pid, vk, val))
            .and_modify(|cur| cur.or_in_place(&bm))
            .or_insert(bm);
    };

    put(
        KIND_ALL,
        0,
        VK_NONE,
        SetVal::Int(0),
        RoaringBitmap::from_range_inclusive(1, n as u32),
    );
    put(
        KIND_ACTIVE,
        0,
        VK_NONE,
        SetVal::Int(0),
        RoaringBitmap::from_range_inclusive(1, active_count as u32),
    );

    // Descendants: explicit closure_from pairs, else topological closure of subsumption=1 links
    let sub: Vec<(i64, Option<i64>)> = {
        let mut s = db
            .prepare("SELECT id, closure_from FROM property WHERE subsumption = 1")
            .map_err(|e| e.to_string())?;
        s.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
            .map_err(|e| e.to_string())?
            .collect::<rusqlite::Result<Vec<_>>>()
            .map_err(|e| e.to_string())?
    };
    let closure_from: Vec<i64> = sub.iter().filter_map(|(_, c)| *c).collect();
    let desc: Vec<Option<RoaringBitmap>> = if !closure_from.is_empty() {
        let in_list = join_i64(&closure_from);
        let sql = format!(
            "SELECT subject_id, target_id FROM link WHERE active = 1 AND property_id IN ({in_list}) \
             AND subject_id <= {n} AND target_id <= {n}"
        );
        let mut lists: Vec<Vec<u32>> = vec![Vec::new(); n + 1];
        let mut s = db.prepare(&sql).map_err(|e| e.to_string())?;
        let mut rows = s.query([]).map_err(|e| e.to_string())?;
        while let Some(r) = rows.next().map_err(|e| e.to_string())? {
            let d: u32 = r.get(0).map_err(|e| e.to_string())?;
            let a: u32 = r.get(1).map_err(|e| e.to_string())?;
            if a != d {
                lists[a as usize].push(d);
            }
        }
        lists
            .into_iter()
            .map(|l| (!l.is_empty()).then(|| RoaringBitmap::from_iter_unsorted(l)))
            .collect()
    } else if !sub.is_empty() {
        let sub_ids: Vec<i64> = sub.iter().map(|(id, _)| *id).collect();
        let in_list = join_i64(&sub_ids);
        let sql = format!(
            "SELECT subject_id, target_id FROM link WHERE active = 1 AND property_id IN ({in_list}) \
             AND subject_id <= {n} AND target_id <= {n}"
        );
        let mut children: Vec<Vec<u32>> = vec![Vec::new(); n + 1];
        let mut parents: Vec<Vec<u32>> = vec![Vec::new(); n + 1];
        let mut s = db.prepare(&sql).map_err(|e| e.to_string())?;
        let mut rows = s.query([]).map_err(|e| e.to_string())?;
        while let Some(r) = rows.next().map_err(|e| e.to_string())? {
            let c: u32 = r.get(0).map_err(|e| e.to_string())?;
            let p: u32 = r.get(1).map_err(|e| e.to_string())?;
            children[p as usize].push(c);
            parents[c as usize].push(p);
        }
        let mut pending: Vec<usize> = (0..=n).map(|i| children[i].len()).collect();
        let mut queue: VecDeque<u32> = VecDeque::new();
        for (i, &p) in pending.iter().enumerate().take(n + 1).skip(1) {
            if p == 0 {
                queue.push_back(i as u32);
            }
        }
        let mut desc: Vec<Option<RoaringBitmap>> = vec![None; n + 1];
        let mut done = 0usize;
        while let Some(node) = queue.pop_front() {
            done += 1;
            let kids = &children[node as usize];
            if !kids.is_empty() {
                let mut bm = RoaringBitmap::from_iter_unsorted(kids.iter().copied());
                for &k in kids {
                    if let Some(ref kd) = desc[k as usize] {
                        bm.or_in_place(kd);
                    }
                }
                desc[node as usize] = Some(bm);
            }
            for &p in &parents[node as usize] {
                pending[p as usize] -= 1;
                if pending[p as usize] == 0 {
                    queue.push_back(p);
                }
            }
        }
        if done != n {
            return Err(format!(
                "hierarchy has a cycle: {} concepts could not be closed",
                n - done
            ));
        }
        desc
    } else {
        vec![None; n + 1]
    };

    let mut leaf_ids: Vec<u32> = Vec::new();
    for (id, d_opt) in desc.into_iter().enumerate().skip(1) {
        if let Some(d) = d_opt {
            put(KIND_DESCENDANTS, 0, VK_NODE, SetVal::Int(id as i64), d);
        } else if id <= active_count {
            leaf_ids.push(id as u32);
        }
    }
    put(
        KIND_LEAF,
        0,
        VK_NONE,
        SetVal::Int(0),
        RoaringBitmap::from_sorted_dedup(&leaf_ids),
    );

    // the properties of section 10 (`reading::set_properties`), plus the transitive members of
    // their unions
    let mut named: HashSet<i64> = crate::reading::set_properties(db)?;
    let member_rows: Vec<(i64, i64)> = {
        let mut s = db
            .prepare("SELECT parent_id, child_id FROM property_member")
            .map_err(|e| e.to_string())?;
        s.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
            .map_err(|e| e.to_string())?
            .collect::<rusqlite::Result<Vec<_>>>()
            .map_err(|e| e.to_string())?
    };
    loop {
        let mut grew = false;
        for &(a, c) in &member_rows {
            if named.contains(&a) && named.insert(c) {
                grew = true;
            }
        }
        if !grew {
            break;
        }
    }

    let has_item_rows = |table: &str| -> Result<bool> {
        let sql = format!("SELECT EXISTS(SELECT 1 FROM {table} WHERE subject_id > {n} LIMIT 1)");
        db.query_row(&sql, [], |r| r.get(0))
            .map_err(|e| e.to_string())
    };
    let closure_clause = if closure_from.is_empty() {
        String::new()
    } else {
        format!("AND property_id NOT IN ({})", join_i64(&closure_from))
    };

    let mut has_prop: BTreeMap<i64, RoaringBitmap> = BTreeMap::new();
    let mut passes: Vec<(i64, String)> = Vec::new();
    for (table, val_col, vk) in [
        ("link", "target_id", VK_NODE),
        ("literal", "value", VK_LITERAL),
    ] {
        let cc = if table == "link" {
            closure_clause.as_str()
        } else {
            ""
        };
        passes.push((
            vk,
            format!(
                "SELECT property_id, {val_col}, subject_id FROM {table} WHERE active = 1 AND subject_id <= {n} {cc} \
                 ORDER BY property_id, {val_col}, subject_id"
            ),
        ));
        if has_item_rows(table)? {
            let xcc = cc.replace("property_id", "x.property_id");
            passes.push((
                vk,
                format!(
                    "SELECT x.property_id, x.{val_col}, i.concept_id FROM {table} x JOIN item i ON i.id = x.subject_id \
                     WHERE x.active = 1 AND x.subject_id > {n} {xcc} ORDER BY 1, 2, 3"
                ),
            ));
        }
    }

    for (vk, sql) in passes {
        let mut s = db.prepare(&sql).map_err(|e| e.to_string())?;
        let mut rows = s.query([]).map_err(|e| e.to_string())?;
        let mut cur_p: Option<i64> = None;
        let mut cur_v: Option<SetVal> = None;
        let mut members: Vec<u32> = Vec::new();

        let flush = |cur_p: Option<i64>,
                     cur_v: Option<SetVal>,
                     members: &mut Vec<u32>,
                     put: &mut dyn FnMut(i64, i64, i64, SetVal, RoaringBitmap),
                     has_prop: &mut BTreeMap<i64, RoaringBitmap>| {
            if let (Some(p), Some(v)) = (cur_p, cur_v) {
                let bm = RoaringBitmap::from_iter_unsorted(members.drain(..));
                has_prop
                    .entry(p)
                    .and_modify(|e| e.or_in_place(&bm))
                    .or_insert_with(|| bm.clone());
                if named.contains(&p) {
                    put(KIND_PROP, p, vk, v, bm);
                }
            }
        };

        while let Some(r) = rows.next().map_err(|e| e.to_string())? {
            let p: i64 = r.get(0).map_err(|e| e.to_string())?;
            let v = SetVal::from_sql(r.get(1).map_err(|e| e.to_string())?);
            let subj: u32 = r.get(2).map_err(|e| e.to_string())?;
            if cur_p != Some(p) || cur_v.as_ref() != Some(&v) {
                flush(cur_p, cur_v.take(), &mut members, &mut put, &mut has_prop);
                cur_p = Some(p);
                cur_v = Some(v);
            }
            members.push(subj);
        }
        flush(cur_p, cur_v.take(), &mut members, &mut put, &mut has_prop);
    }

    // inverse_of has-property sets
    let mut union_map: HashMap<i64, Vec<i64>> = HashMap::new();
    for &(a, c) in &member_rows {
        union_map.entry(a).or_default().push(c);
    }
    fn expand_union(pid: i64, union_map: &HashMap<i64, Vec<i64>>, out: &mut Vec<i64>) {
        if let Some(kids) = union_map.get(&pid) {
            for &k in kids {
                expand_union(k, union_map, out);
            }
        } else {
            out.push(pid);
        }
    }
    let inv_rows: Vec<(i64, i64)> = {
        let mut s = db
            .prepare("SELECT id, inverse_of FROM property WHERE inverse_of IS NOT NULL")
            .map_err(|e| e.to_string())?;
        s.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
            .map_err(|e| e.to_string())?
            .collect::<rusqlite::Result<Vec<_>>>()
            .map_err(|e| e.to_string())?
    };
    for (inv, of) in inv_rows {
        let mut pids = Vec::new();
        expand_union(of, &union_map, &mut pids);
        let in_list = join_i64(&pids);
        let sql = format!(
            "SELECT DISTINCT target_id FROM link WHERE active = 1 AND subject_id <= {n} AND target_id <= {n} \
             AND property_id IN ({in_list}) ORDER BY 1"
        );
        let mut s = db.prepare(&sql).map_err(|e| e.to_string())?;
        let ids: Vec<u32> = s
            .query_map([], |r| r.get(0))
            .map_err(|e| e.to_string())?
            .collect::<rusqlite::Result<Vec<_>>>()
            .map_err(|e| e.to_string())?;
        if !ids.is_empty() {
            has_prop.insert(inv, RoaringBitmap::from_sorted_dedup(&ids));
        }
    }
    for (p, bm) in has_prop {
        put(KIND_HAS_PROP, p, VK_NONE, SetVal::Int(0), bm);
    }

    // record members
    let lang_rels: Vec<i64> = {
        let mut s = db
            .prepare("SELECT id FROM property WHERE role = 'language'")
            .map_err(|e| e.to_string())?;
        s.query_map([], |r| r.get(0))
            .map_err(|e| e.to_string())?
            .collect::<rusqlite::Result<Vec<_>>>()
            .map_err(|e| e.to_string())?
    };
    let mut rec_passes = vec![format!(
        "SELECT DISTINCT relation_id, subject_id FROM record WHERE active = 1 AND subject_id <= {n} ORDER BY 1, 2"
    )];
    if has_item_rows("record")? {
        let excl = if lang_rels.is_empty() {
            String::new()
        } else {
            format!("AND x.relation_id NOT IN ({})", join_i64(&lang_rels))
        };
        rec_passes.push(format!(
            "SELECT x.relation_id, i.concept_id FROM record x JOIN item i ON i.id = x.subject_id \
             WHERE x.active = 1 AND x.subject_id > {n} {excl} ORDER BY 1, 2"
        ));
    }
    for sql in rec_passes {
        let mut s = db.prepare(&sql).map_err(|e| e.to_string())?;
        let mut rows = s.query([]).map_err(|e| e.to_string())?;
        let mut cur: Option<i64> = None;
        let mut members: Vec<u32> = Vec::new();
        while let Some(r) = rows.next().map_err(|e| e.to_string())? {
            let rel: i64 = r.get(0).map_err(|e| e.to_string())?;
            let subj: u32 = r.get(1).map_err(|e| e.to_string())?;
            if cur != Some(rel) {
                if let Some(prev) = cur {
                    put(
                        KIND_RECORD,
                        prev,
                        VK_NONE,
                        SetVal::Int(0),
                        RoaringBitmap::from_iter_unsorted(members.drain(..)),
                    );
                }
                cur = Some(rel);
            }
            members.push(subj);
        }
        if let Some(prev) = cur {
            put(
                KIND_RECORD,
                prev,
                VK_NONE,
                SetVal::Int(0),
                RoaringBitmap::from_iter_unsorted(members.drain(..)),
            );
        }
    }

    // Write all sets to ix_set
    let mut ins = db
        .prepare("INSERT INTO ix_set VALUES (?1, ?2, ?3, ?4, ?5, ?6)")
        .map_err(|e| e.to_string())?;
    let mut kind_stats: BTreeMap<i64, (usize, usize, usize)> = BTreeMap::new();
    for ((kind, pid, vk, val), bm) in out {
        let card = bm.len();
        let buf = bm.serialize_portable();
        ins.execute(params![kind, pid, vk, val.to_sql(), card as i64, &buf])
            .map_err(|e| e.to_string())?;
        let st = kind_stats.entry(kind).or_insert((0, 0, 0));
        st.0 += 1;
        st.1 += card;
        st.2 += buf.len();
    }
    let mut stat_obj = serde_json::Map::new();
    for (k, (sets, members, bytes)) in kind_stats {
        let name = match k {
            KIND_ALL => "all",
            KIND_ACTIVE => "active",
            KIND_LEAF => "leaf",
            KIND_DESCENDANTS => "descendants",
            KIND_PROP => "prop",
            KIND_HAS_PROP => "hasProp",
            KIND_RECORD => "record",
            _ => "other",
        };
        stat_obj.insert(
            name.into(),
            json!({"sets": sets, "members": members, "bytes": bytes}),
        );
    }
    Ok(Value::Object(stat_obj))
}

fn compute_order(db: &Connection, kind: &str, n: usize) -> Result<(Vec<u32>, Vec<u32>)> {
    let mut rows: Vec<(u32, String)> = {
        let mut s = db
            .prepare(
                "SELECT id, code FROM concept WHERE cs_id = (SELECT cs_id FROM code_system WHERE served = 1)",
            )
            .map_err(|e| e.to_string())?;
        s.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
            .map_err(|e| e.to_string())?
            .collect::<rusqlite::Result<Vec<_>>>()
            .map_err(|e| e.to_string())?
    };
    if kind == "rxnorm" {
        rows.sort_by(|a, b| a.1.cmp(&b.1));
    } else if kind == "snomed" {
        rows.sort_by(|a, b| a.1.len().cmp(&b.1.len()).then_with(|| a.1.cmp(&b.1)));
    } else {
        return Err(format!("no system order computable for {kind}"));
    }
    let mut rank = vec![0u32; n + 1];
    let mut ids = vec![0u32; n + 1];
    for (i, (id, _)) in rows.into_iter().enumerate() {
        let slot = id as usize;
        if slot >= rank.len() || i >= ids.len() {
            return Err(format!(
                "compute_order: concept id {id} (row {i}) exceeds concept_count {n}"
            ));
        }
        rank[slot] = i as u32;
        ids[i] = id;
    }
    Ok((rank, ids))
}

pub fn write_order_array(
    db: &Connection,
    name: &str,
    values: &[u32],
    reached: Option<usize>,
) -> Result<usize> {
    let mut ins = db
        .prepare("INSERT INTO ix_order VALUES (?1, ?2, ?3)")
        .map_err(|e| e.to_string())?;
    let mut rows = 0usize;
    let mut buf = Vec::with_capacity(ORDER_BLOCK * 4);
    for (block, chunk) in values.chunks(ORDER_BLOCK).enumerate() {
        buf.clear();
        for &v in chunk {
            buf.extend_from_slice(&v.to_le_bytes());
        }
        ins.execute(params![name, block as i64, &buf])
            .map_err(|e| e.to_string())?;
        rows += 1;
    }
    if let Some(r) = reached {
        db.execute(
            "INSERT OR REPLACE INTO meta VALUES (?1, ?2)",
            params![format!("ix.ix_order.{name}.reached"), r.to_string()],
        )
        .map_err(|e| e.to_string())?;
    }
    Ok(rows)
}

fn write_active_order(db: &Connection, active_count: usize) -> Result<usize> {
    db.execute("DELETE FROM ix_order WHERE name = 'active'", [])
        .map_err(|e| e.to_string())?;
    let blocks: Vec<Vec<u8>> = {
        let mut s = db
            .prepare("SELECT data FROM ix_order WHERE name = 'walk' ORDER BY block")
            .map_err(|e| e.to_string())?;
        s.query_map([], |r| r.get(0))
            .map_err(|e| e.to_string())?
            .collect::<rusqlite::Result<Vec<_>>>()
            .map_err(|e| e.to_string())?
    };
    if blocks.is_empty() {
        return Ok(0);
    }
    let mut walk: Vec<u32> = Vec::new();
    for b in blocks {
        for &chunk in b.as_chunks::<4>().0 {
            walk.push(u32::from_le_bytes(chunk));
        }
    }
    let a = active_count as u32;
    let prefix = walk.len() >= active_count && walk[..active_count].iter().all(|&id| id <= a);
    if prefix {
        return Ok(0);
    }
    let active: Vec<u32> = walk.into_iter().filter(|&id| id <= a).collect();
    write_order_array(db, "active", &active, None)
}

/// The names `names` selects (FORMAT-COMPAT.md, "Word index"), indexed by word in their
/// language; with `counts`, each concept's number of distinct words per language.
fn build_word_index(
    db: &Connection,
    names: &file_facts::WordNames,
    cs_id: i64,
    n: usize,
    def_lang: &str,
    exclude: Option<&str>,
) -> Result<usize> {
    let not_excluded = |col: &str| {
        exclude
            .map(|x| format!(" AND {col} NOT IN ({x})"))
            .unwrap_or_default()
    };
    let counting = names.counts;
    type LangWordIndex = (HashMap<String, Vec<u32>>, Option<Vec<u16>>);
    let mut by_lang: BTreeMap<String, LangWordIndex> = BTreeMap::new();

    let mut feed = |id: u32, lang: String, term: &str| {
        let entry = by_lang
            .entry(lang)
            .or_insert_with(|| (HashMap::new(), counting.then(|| vec![0u16; n + 1])));
        for w in text_search::words(term) {
            if w.is_empty() {
                continue;
            }
            let list = entry.0.entry(w).or_default();
            if list.last().copied() != Some(id) {
                list.push(id);
                if let Some(ref mut counts) = entry.1
                    && let Some(c) = counts.get_mut(id as usize)
                {
                    *c = c.saturating_add(1);
                }
            }
        }
    };

    // one statement, rows by concept: (concept id, language tag or NULL, text, from display)
    let mut parts: Vec<String> = Vec::new();
    let mut args: Vec<SqlValue> = Vec::new();
    if let Some(lang) = &names.display {
        args.push(SqlValue::Text(lang.clone()));
        parts.push(format!(
            "SELECT id, ?{} AS lang, display FROM concept WHERE cs_id = {cs_id} AND display IS NOT NULL AND display <> ''{}",
            args.len(),
            not_excluded("id")
        ));
    }
    if let Some(items) = &names.items {
        let mut sql = format!("SELECT concept_id, language, text FROM item WHERE cs_id = {cs_id}");
        sql.push_str(&file_facts::item_conditions(items));
        sql.push_str(&not_excluded("concept_id"));
        if let Some(lang) = &items.language {
            args.push(SqlValue::Text(lang.clone()));
            sql = sql.replacen(
                "SELECT concept_id, language, text",
                &format!("SELECT concept_id, ?{}, text", args.len()),
                1,
            );
        }
        parts.push(sql);
    }
    if !parts.is_empty() {
        let sql = format!("{} ORDER BY 1", parts.join(" UNION ALL "));
        let mut s = db.prepare(&sql).map_err(|e| e.to_string())?;
        let mut rows = s
            .query(rusqlite::params_from_iter(args.iter()))
            .map_err(|e| e.to_string())?;
        while let Some(r) = rows.next().map_err(|e| e.to_string())? {
            let id: u32 = r.get(0).map_err(|e| e.to_string())?;
            let lang: Option<String> = r.get(1).map_err(|e| e.to_string())?;
            let term: String = r.get(2).map_err(|e| e.to_string())?;
            let p = text_search::primary(lang.as_deref().unwrap_or(def_lang));
            feed(id, p, &term);
        }
    }

    let mut ins = db
        .prepare("INSERT INTO ix_word VALUES (?1, ?2, ?3, ?4)")
        .map_err(|e| e.to_string())?;
    let mut count = 0usize;
    for (lang, (words, counts)) in by_lang {
        let mut sorted_words: Vec<(String, Vec<u32>)> = words.into_iter().collect();
        sorted_words.sort_by(|a, b| a.0.cmp(&b.0));
        for (w, ids) in sorted_words {
            let st = text_search::stem(&w, &lang);
            let bm = RoaringBitmap::from_sorted_dedup(&ids);
            let bytes = bm.serialize_portable();
            ins.execute(params![&lang, &w, &st, &bytes])
                .map_err(|e| e.to_string())?;
            count += 1;
        }
        if let Some(counts) = counts {
            let mut bytes = Vec::with_capacity(counts.len() * 2);
            for c in counts {
                bytes.extend_from_slice(&c.to_le_bytes());
            }
            ins.execute(params![&lang, "", "", &bytes])
                .map_err(|e| e.to_string())?;
        }
    }
    Ok(count)
}

fn join_i64(vals: &[i64]) -> String {
    vals.iter()
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join(",")
}

/// Open a SQLite file read-only (immutable, no locks/WAL needed).
pub fn open_readonly(path: &Path) -> Result<Connection> {
    let flags =
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY | rusqlite::OpenFlags::SQLITE_OPEN_NO_MUTEX;
    Connection::open_with_flags(path, flags)
        .map_err(|e| format!("open {} read-only: {e}", path.display()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use fhirsmith_next::edition::Edition;

    #[test]
    fn writer_produces_openable_tx_terminology_v1() {
        let dir = tempfile::tempdir().unwrap();
        let dest = dir.path().join("mini.db");
        mini(&dest)
            .finish("test", &[], &json!({"concepts": 2}))
            .unwrap();

        let ed = Edition::open(&dest).expect("fhirsmith-next must open tx-terminology/1 DB");
        assert_eq!(ed.system, "http://example.org/mini");
        assert_eq!(ed.version, "1.0");
        let facts = ed.bulk(&["root".into(), "child".into()]).unwrap();
        assert_eq!(facts.len(), 2);
        assert_eq!(facts["root"]["display"], "Root Concept");
        assert_eq!(facts["child"]["display"], "Child Concept");
        let db = open_readonly(&dest).unwrap();
        let requires: String = db
            .query_row("SELECT value FROM meta WHERE key='requires'", [], |r| {
                r.get(0)
            })
            .unwrap();
        assert_eq!(requires, json!(crate::reading::REQUIRES).to_string());
    }

    #[test]
    fn writer_refuses_a_meta_key_it_does_not_know() {
        let dir = tempfile::tempdir().unwrap();
        let dest = dir.path().join("typo.db");
        let mut w = mini(&dest);
        w.set_meta("lookupname", "\"title\"");
        w.set_meta("provenance.note", "free-form");
        let e = w.finish("test", &[], &json!({})).unwrap_err();
        assert!(
            e.contains("meta keys this writer does not know: lookupname"),
            "{e}"
        );
        assert!(!dest.exists());
    }

    type Words = BTreeMap<(String, String), Vec<u32>>;
    /// The words of a finished file's index: (lang, word) -> concept ids, and the counts rows.
    fn words_of(dest: &Path) -> (Words, BTreeMap<String, Vec<u8>>) {
        let db = open_readonly(dest).unwrap();
        let mut words = BTreeMap::new();
        let mut counts = BTreeMap::new();
        let mut stmt = db.prepare("SELECT lang,word,ids FROM ix_word").unwrap();
        let mut rows = stmt.query([]).unwrap();
        while let Some(r) = rows.next().unwrap() {
            let (lang, word, ids): (String, String, Vec<u8>) =
                (r.get(0).unwrap(), r.get(1).unwrap(), r.get(2).unwrap());
            if word.is_empty() {
                counts.insert(lang, ids);
            } else {
                let mut out = vec![];
                fhirsmith_next::edition::bitmap::visit(&ids, |id| out.push(id)).unwrap();
                words.insert((lang, word), out);
            }
        }
        (words, counts)
    }

    /// The word index holds the names `search.names` selects, without the unlisted concepts;
    /// the counts row iff `search.shortlist`.
    #[test]
    fn the_word_index_holds_the_names_its_selection_names() {
        let dir = tempfile::tempdir().unwrap();
        let build = |name: &str, search: &str, status: Option<&str>| {
            let dest = dir.path().join(name);
            let mut w = mini(&dest);
            let flag = w.add_property(PropertySpec::new("FLAG", "literal"));
            w.db.execute_batch(&format!(
                "INSERT INTO item_use(use_id,system,code,display) VALUES (1,'http://example.org/mini','HIDDEN',NULL);
                 INSERT INTO item VALUES (5,1,0,NULL,1,'de',NULL,'Wurzel',1,0,NULL);
                 INSERT INTO item VALUES (6,2,1,NULL,1,NULL,NULL,'definition text',1,0,NULL);
                 INSERT INTO item VALUES (7,2,1,NULL,1,'en',1,'hidden words',1,0,NULL);
                 INSERT INTO item VALUES (8,1,0,NULL,1,'en',NULL,'retired name',0,0,NULL);
                 INSERT INTO literal (subject_id, property_id, group_id, value, active) VALUES (2,{flag},0,'x',1);"
            ))
            .unwrap();
            w.set_meta("search", search);
            if let Some(status) = status {
                w.set_meta("conceptStatus", status);
            }
            w.finish("test", &[], &json!({})).unwrap();
            dest
        };
        let has =
            |w: &Words, lang: &str, word: &str| w.get(&(lang.to_owned(), word.to_owned())).cloned();
        // every item, in its own language (no language: the default, en)
        let (w, counts) = words_of(&build("all.db", r#"{"names":{"items":{}}}"#, None));
        assert_eq!(has(&w, "de", "wurzel"), Some(vec![1]));
        assert_eq!(has(&w, "en", "definition"), Some(vec![2]));
        assert_eq!(has(&w, "en", "hidden"), Some(vec![2]));
        assert_eq!(has(&w, "en", "retired"), Some(vec![1]));
        assert!(counts.is_empty());
        // active designations, counted
        let (w, counts) = words_of(&build(
            "sct.db",
            r#"{"names":{"items":{"active":true,"designations":true}},"shortlist":200}"#,
            None,
        ));
        assert_eq!(has(&w, "en", "definition"), None);
        assert_eq!(has(&w, "en", "retired"), None);
        assert_eq!(has(&w, "en", "hidden"), Some(vec![2]));
        assert_eq!(has(&w, "en", "root"), Some(vec![1]));
        // counts: u16 little-endian per concept id 0..N: concept 2 has "child", "concept",
        // "hidden", "words"
        assert_eq!(counts["en"], [0, 0, 2, 0, 4, 0]);
        assert_eq!(counts["de"], [0, 0, 1, 0, 0, 0]);
        // displays under a tag, items but the HIDDEN ones, all as English, of the concepts
        // that are not unlisted (FLAG x: concept 2)
        let (w, _) = words_of(&build(
            "mixed.db",
            r#"{"names":{"display":"en","items":{"excludeUses":["HIDDEN"],"language":"en"}}}"#,
            Some(r#"[{"property":"FLAG","values":{"x":["unlisted"]}}]"#),
        ));
        assert_eq!(has(&w, "en", "root"), Some(vec![1]));
        assert_eq!(has(&w, "en", "wurzel"), Some(vec![1]));
        assert_eq!(has(&w, "en", "hidden"), None);
        assert_eq!(has(&w, "en", "definition"), None);
        assert_eq!(has(&w, "en", "child"), None);
        let db = open_readonly(&dir.path().join("mixed.db")).unwrap();
        let meta = |k: &str| -> String {
            db.query_row("SELECT value FROM meta WHERE key=?", [k], |r| r.get(0))
                .unwrap()
        };
        assert_eq!(
            meta("ix.ix_word.stemmers"),
            r#"{"en":"natural:PorterStemmer"}"#
        );
        assert_eq!(meta("ix.ix_word.format"), WORD_INDEX_FORMAT);
        // no search: no word index
        let dest = dir.path().join("none.db");
        mini(&dest).finish("test", &[], &json!({})).unwrap();
        assert!(words_of(&dest).0.is_empty());
        // a selection this writer cannot build is refused
        for (name, search) in [
            ("bad1.db", r#"{"names":{"items":{"colour":1}}}"#),
            ("bad2.db", r#"{"names":{"items":{"conceptsWith":"FLAG"}}}"#),
        ] {
            let dest = dir.path().join(name);
            let mut w = mini(&dest);
            w.set_meta("search", search);
            assert!(w.finish("test", &[], &json!({})).is_err(), "{search}");
        }
    }

    /// The importers of the systems with a text search state its names (section 7), as a
    /// selection this writer builds, with designations; the others have no search.
    #[test]
    fn every_importer_states_its_search_names() {
        for (system, searched) in [
            ("http://snomed.info/sct", true),
            ("http://loinc.org", true),
            ("http://www.nlm.nih.gov/research/umls/rxnorm", true),
            ("http://id.who.int/icd/release/11/mms", true),
            ("http://id.who.int/icd/entity", true),
            ("http://hl7.org/fhir/sid/ndc", false),
            ("https://fhir-terminology.ohdsi.org", false),
            ("http://fdasis.nlm.nih.gov", false),
            (crate::importers::cpt::SYSTEM, false),
        ] {
            let reading = crate::importers::system_reading(system).unwrap();
            let search = reading.meta.iter().find(|(k, _)| *k == "search");
            assert_eq!(search.is_some(), searched, "{system}");
            if let Some((_, v)) = search {
                let names = file_facts::WordNames::parse(&v["names"]).unwrap();
                assert!(names.items.unwrap().designations, "{system}");
            }
        }
    }

    /// The contracts hold on a finished file, and each broken one is found (the revision's
    /// own: `reading::tests`).
    #[test]
    fn contracts_are_checked_before_a_file_is_finished() {
        let dir = tempfile::tempdir().unwrap();
        let dest = dir.path().join("ok.db");
        let mut w = mini(&dest);
        w.set_meta(
            "search",
            r#"{"names":{"items":{"active":true,"designations":true}},"shortlist":200}"#,
        );
        w.finish("test", &[], &json!({})).unwrap();
        check_contracts(&open_readonly(&dest).unwrap()).unwrap();
        for (i, (breakage, says)) in [
            ("UPDATE concept SET active=0 WHERE id=1", "active concepts"),
            ("UPDATE item SET id=2 WHERE id=3", "item id"),
            ("DELETE FROM ix_in", "ix_in"),
            ("UPDATE ix_word SET ids=x'00' WHERE word=''", "counts row"),
            (
                "DELETE FROM meta WHERE key='ix.ix_word.stemmers'",
                "no ix.ix_word.stemmers entry",
            ),
            ("DELETE FROM meta WHERE key='requires'", "meta requires"),
            ("INSERT INTO meta VALUES('linkorder','seq')", "linkorder"),
            (
                "UPDATE meta SET value='x' WHERE key='ix.ix_order.walk.reached'",
                "walk.reached",
            ),
            ("DROP INDEX concept_code", "concept_code"),
            (
                "INSERT INTO meta VALUES('order','{\"expansion\":[\"stored\"]}')",
                "without ix_order rank",
            ),
        ]
        .into_iter()
        .enumerate()
        {
            let copy = dir.path().join(format!("broken{i}.db"));
            std::fs::copy(&dest, &copy).unwrap();
            let db = Connection::open(&copy).unwrap();
            db.execute_batch(breakage).unwrap();
            let e = check_contracts(&db).unwrap_err();
            assert!(e.contains(says), "{breakage}: {e}");
        }
    }

    /// A two-concept file, ready to finish.
    fn mini(dest: &Path) -> Writer {
        let mut w = Writer::create(dest).unwrap();
        w.db.execute(
            "INSERT INTO code_system (cs_id,uri,version,name,title,description,content,case_sensitive,hierarchy_meaning,default_language,served,concept_count,active_count) \
             VALUES (1,'http://example.org/mini','1.0','Mini','Mini CS','Mini','complete',1,'is-a','en',1,2,2)",
            [],
        )
        .unwrap();
        let parent = w.add_property(
            PropertySpec::new("parent", "link")
                .subsumption(true)
                .by_target(true),
        );
        w.db.execute(
            "INSERT INTO concept VALUES (1,1,'root',1,'Root Concept')",
            [],
        )
        .unwrap();
        w.db.execute(
            "INSERT INTO concept VALUES (2,1,'child',1,'Child Concept')",
            [],
        )
        .unwrap();
        w.db.execute(
            "INSERT INTO item VALUES (3,1,0,NULL,1,'en',NULL,'Root Concept',1,1,NULL)",
            [],
        )
        .unwrap();
        w.db.execute(
            "INSERT INTO item VALUES (4,2,0,NULL,1,'en',NULL,'Child Concept',1,1,NULL)",
            [],
        )
        .unwrap();
        w.db.execute("INSERT INTO link VALUES (2,?1,0,1,1,0)", [parent])
            .unwrap();
        w.write_order("walk", &[1, 2], Some(2)).unwrap();
        w
    }

    #[test]
    fn writer_cleans_up_tmp_file_on_error_and_respects_overwrite_policy() {
        let dir = tempfile::tempdir().unwrap();
        let dest = dir.path().join("fail.db");
        let tmp = dir.path().join("fail.db.build");

        // Error during finish() (missing code_system row) must delete .tmp
        let w = Writer::create(&dest).unwrap();
        assert!(tmp.exists());
        let err = w.finish("test", &[], &json!({})).unwrap_err();
        assert!(err.contains("code_system"), "{err}");
        assert!(!tmp.exists(), ".build must be removed after finish() error");
        assert!(!dest.exists());

        // Drop without finish() must also delete .tmp
        {
            let _w = Writer::create(&dest).unwrap();
            assert!(tmp.exists());
        }
        assert!(
            !tmp.exists(),
            ".build must be removed when Writer is dropped"
        );

        // Overwrite policy guard
        std::fs::write(&dest, b"existing").unwrap();
        let err = with_overwrite_policy(false, || Writer::create(&dest))
            .err()
            .expect("must refuse overwrite without -y");
        assert!(err.contains("already exists"), "{err}");
        assert!(!tmp.exists());

        std::fs::write(&tmp, b"stale partial build").unwrap();
        with_overwrite_policy(true, || {
            let _w = Writer::create(&dest).unwrap();
            assert!(tmp.exists());
        });
        assert!(!tmp.exists());
        assert_eq!(std::fs::read(&dest).unwrap(), b"existing");
    }
}
