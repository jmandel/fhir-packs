//! The `fhir-reading` revision of `tx-terminology/1` (docs/format-round4-spec.md): what the
//! writer adds to a file its importer (or `tx-import upgrade`) has built in the round-3 shape.
//!
//! One code path for every importer and for `upgrade`: the importer writes its source material
//! and its round-3 catalog as before, then `apply` gives the file the FHIR reading of its
//! system, stated as data by the system's importer (`importers::system_reading`, each
//! importer's `reading()`): property columns by rule, item uses, new catalog rows, the data
//! changes of section 8.4, the `filter` rows and the meta keys of section 7. The result is a
//! file of the revision: `requires` is `["identifier-text","fhir-reading"]`; the round-3 keys
//! and columns the spec drops are gone; the data changes are made; the caller rebuilds the
//! derived tables from the new catalog (`ix_set` kind 5 sets from the `filter` rows, the word
//! index from `search`). The round-3 shape exists only between an importer's tables (or a
//! round-3 file `tx-import upgrade` copied) and `apply`.

mod apply;
mod contracts;
mod renumber;

pub use apply::{apply, apply_reading};
pub use contracts::check_contracts;
pub use fhirsmith_next::edition::reading::FHIR_READING;
pub use renumber::{renumber_active_first, status_disagreements, unlisted_sql};

use crate::writer::Result;
use regex::Regex;
use rusqlite::{Connection, OptionalExtension};
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};

/// meta `requires` of a file of this revision.
pub const REQUIRES: &[&str] = &["identifier-text", FHIR_READING];
/// The `property` columns a file of this revision must not have (section 3.1).
pub const REMOVED_PROPERTY_COLUMNS: &[&str] = &[
    "filterable",
    "filter_ops",
    "report",
    "reported_as",
    "named_links",
    "name_any_case",
    "value_any_case",
    "default_value",
    "match_display",
    "selects_members",
    "n_rows",
    "target_kind",
];

// ---------------------------------------------------------------------------------------------
// DDL (section 3)

pub const PROPERTY_DDL: &str = "CREATE TABLE property (
  id INTEGER PRIMARY KEY, cs_id INTEGER NOT NULL,
  code TEXT NOT NULL,
  fhir_code TEXT,
  also_asked_as TEXT,
  uri TEXT, display TEXT,
  concept_id INTEGER,
  shape TEXT NOT NULL,
  role TEXT,
  fhir_type TEXT,
  subject_kind TEXT,
  subsumption INTEGER NOT NULL DEFAULT 0,
  closure_from INTEGER,
  refinable INTEGER NOT NULL DEFAULT 0,
  wildcard INTEGER NOT NULL DEFAULT 0,
  inverse_of INTEGER,
  by_target INTEGER NOT NULL DEFAULT 0,
  by_subject INTEGER NOT NULL DEFAULT 0,
  ordered INTEGER NOT NULL DEFAULT 0,
  lookup TEXT NOT NULL DEFAULT 'default',
  expansion TEXT NOT NULL DEFAULT 'asked',
  lookup_rank INTEGER,
  expansion_rank INTEGER,
  true_value TEXT,
  presentation TEXT,
  value_system TEXT,
  internal INTEGER NOT NULL DEFAULT 0,
  alias_parameter TEXT,
  alias_extension TEXT,
  alias_literals TEXT,
  fields TEXT,
  UNIQUE (cs_id, code)
);";

pub const ITEM_USE_DDL: &str = "CREATE TABLE item_use (use_id INTEGER PRIMARY KEY, system TEXT, code TEXT NOT NULL, display TEXT,
  role TEXT,
  as_property TEXT,
  language_display_rank INTEGER);";

pub const FILTER_DDL: &str = "CREATE TABLE filter (
  id INTEGER PRIMARY KEY,
  code TEXT,
  code_pattern TEXT,
  code_any_case INTEGER NOT NULL DEFAULT 0,
  description TEXT,
  operators TEXT NOT NULL,
  reads TEXT NOT NULL,
  allowed_values TEXT,
  value_prefix TEXT,
  value_case TEXT NOT NULL DEFAULT 'any',
  value_as_display INTEGER NOT NULL DEFAULT 0,
  where_literal TEXT,
  then_link TEXT
);
CREATE INDEX filter_code ON filter(code);";

// ---------------------------------------------------------------------------------------------
// Per-system content, as data (each importer's `reading()`)

/// Which catalog rows a rule names.
#[derive(Clone, Copy, Debug)]
pub enum Sel {
    Code(&'static str),
    Codes(&'static [&'static str]),
    Shape(&'static str),
    Shapes(&'static [&'static str]),
    /// a code containing this text
    CodeContains(&'static str),
    /// an identifier scheme whose values are codes of this system
    ValueSystem(&'static str),
}

impl Sel {
    pub(super) fn matches(&self, p: &Prop) -> bool {
        match *self {
            Sel::Code(c) => p.code == c,
            Sel::Codes(cs) => cs.contains(&p.code.as_str()),
            Sel::Shape(s) => p.shape == s,
            Sel::Shapes(ss) => ss.contains(&p.shape.as_str()),
            Sel::CodeContains(t) => p.code.contains(t),
            Sel::ValueSystem(v) => p.value_system.as_deref() == Some(v),
        }
    }
}

/// The FHIR-reading columns of the catalog rows a selector names (section 7 "property rows");
/// `None`: the column as the round-3 row gives it (section 8.2) or its default. The first rule
/// that names a row applies to it.
#[derive(Clone, Copy, Debug)]
pub struct Row {
    pub sel: Sel,
    pub fhir_code: Option<&'static str>,
    pub also_asked_as: Option<&'static [&'static str]>,
    pub lookup: Option<&'static str>,
    pub expansion: Option<&'static str>,
    pub lookup_rank: Option<i64>,
    pub expansion_rank: Option<i64>,
    pub true_value: Option<&'static str>,
    pub internal: bool,
    pub alias_parameter: Option<&'static str>,
    pub alias_extension: Option<&'static str>,
    /// JSON object `{fhir_code: template}`
    pub alias_literals: Option<&'static str>,
    /// `property.presentation` (JSON `{value?, parts?}`)
    pub presentation: Option<&'static str>,
    /// the row's new shape (`reading`, `mapping`)
    pub shape: Option<&'static str>,
    /// the row's FHIR type with its new shape
    pub fhir_type: Option<&'static str>,
}

/// A rule naming nothing but its selector (`Row { lookup_rank: Some(1), ..row(Sel::Code("x")) }`).
pub const fn row(sel: Sel) -> Row {
    Row {
        sel,
        fhir_code: None,
        also_asked_as: None,
        lookup: None,
        expansion: None,
        lookup_rank: None,
        expansion_rank: None,
        true_value: None,
        internal: false,
        alias_parameter: None,
        alias_extension: None,
        alias_literals: None,
        presentation: None,
        shape: None,
        fhir_type: None,
    }
}

/// A rule: `lookup = never`, `expansion = never`.
pub const fn never(sel: Sel) -> Row {
    Row {
        lookup: Some("never"),
        expansion: Some("never"),
        ..row(sel)
    }
}

/// A rule: `lookup_rank`.
pub const fn ranked(sel: Sel, rank: i64) -> Row {
    Row {
        lookup_rank: Some(rank),
        ..row(sel)
    }
}

/// A catalog row of this revision that has no round-3 counterpart.
#[derive(Clone, Debug)]
pub struct NewProperty {
    pub code: String,
    /// `item-use`, `mapping` or `reading`
    pub shape: &'static str,
    pub fhir_type: &'static str,
    /// `property.presentation` (JSON `{value?, parts?}`)
    pub presentation: Option<&'static str>,
}

/// What an item use is in the FHIR reading (section 3.2).
#[derive(Clone, Debug, Default)]
pub struct UseRow {
    pub code: &'static str,
    /// `fsn`, `synonym`, `display`
    pub role: Option<&'static str>,
    pub as_property: Option<&'static str>,
    pub language_display_rank: Option<i64>,
}

/// The data changes of section 8.4.
#[derive(Clone, Debug)]
pub enum Step {
    /// every concept without a row of the literal `property` gets one with `value`
    /// (RxNorm `status` `active`)
    LiteralOnEveryConcept {
        property: &'static str,
        value: &'static str,
    },
    /// every item stored active (RxNorm archive atoms)
    AllItemsActive,
    /// the literal rows of `property` dropped; the catalog row stays (it becomes shape `reading`)
    DropLiterals { property: &'static str },
    /// the item literal `property` becomes `item.use_id`: one `item_use` row per value
    /// (`system` NULL, `code` = `display` = the value), `values` in this order then any other
    /// value the file has, then the literal rows and the catalog row are dropped (CPT
    /// `designationType`)
    UsesFromItemLiteral {
        property: &'static str,
        values: &'static [&'static str],
    },
    /// `mapping.property_id` = the `mapping`-shape row named by the key of the map of
    /// `implicitMaps.maps` whose system is the row's system (LOINC)
    MappingsByImplicitMaps,
}

impl Step {
    /// The step's name in the writer's statistics.
    pub fn name(&self) -> &'static str {
        match self {
            Step::LiteralOnEveryConcept { .. } => "literalOnEveryConcept",
            Step::AllItemsActive => "allItemsActive",
            Step::DropLiterals { .. } => "dropLiterals",
            Step::UsesFromItemLiteral { .. } => "usesFromItemLiteral",
            Step::MappingsByImplicitMaps => "mappingsByImplicitMaps",
        }
    }
}

/// What a filter row reads (`filter.reads`).
#[derive(Clone, Debug)]
pub enum Reads {
    One(String),
    Many(Vec<String>),
}

/// One `filter` row (section 3.3).
#[derive(Clone, Debug)]
pub struct FilterRow {
    pub code: Option<String>,
    pub code_pattern: Option<String>,
    pub code_any_case: bool,
    pub description: Option<String>,
    pub operators: Vec<&'static str>,
    pub reads: Reads,
    pub allowed_values: Option<Value>,
    pub value_prefix: Option<&'static str>,
    pub value_case: &'static str,
    pub value_as_display: bool,
    pub where_literal: Option<Value>,
    pub then_link: Option<&'static str>,
}

/// A filter row named `code` with `operators`, reading `reads` (one element).
pub fn filter(code: &str, operators: &[&'static str], reads: &str) -> FilterRow {
    FilterRow {
        code: Some(code.to_owned()),
        code_pattern: None,
        code_any_case: false,
        description: None,
        operators: operators.to_vec(),
        reads: Reads::One(reads.to_owned()),
        allowed_values: None,
        value_prefix: None,
        value_case: "any",
        value_as_display: false,
        where_literal: None,
        then_link: None,
    }
}

/// A filter row whose name matches `pattern`, reading `reads`.
pub fn filter_pattern(pattern: &str, operators: &[&'static str], reads: &str) -> FilterRow {
    FilterRow {
        code: None,
        code_pattern: Some(pattern.to_owned()),
        ..filter("", operators, reads)
    }
}

impl FilterRow {
    pub fn reads_many(mut self, reads: &[&str]) -> Self {
        self.reads = Reads::Many(reads.iter().map(|s| (*s).to_owned()).collect());
        self
    }
    pub fn allowed(mut self, values: &[&str]) -> Self {
        self.allowed_values = Some(json!(values));
        self
    }
    pub fn allowed_codes(mut self) -> Self {
        self.allowed_values = Some(json!("codes"));
        self
    }
    pub fn exact(mut self) -> Self {
        self.value_case = "exact";
        self
    }
    pub fn as_display(mut self) -> Self {
        self.value_as_display = true;
        self
    }
    pub fn then_link(mut self, link: &'static str) -> Self {
        self.then_link = Some(link);
        self
    }
    pub fn where_literal(mut self, w: Value) -> Self {
        self.where_literal = Some(w);
        self
    }
}

/// How a system's filter rows are generated, in order.
#[derive(Clone, Debug)]
#[allow(clippy::large_enum_variant)] // (a few rows per system, built once)
pub enum Filters {
    Row(FilterRow),
    /// one row per catalog row the selector names (in property id order), except `except`, the
    /// `internal` rows and the rows of shape `record`: named by the row's code, reading it
    EachProperty {
        sel: Sel,
        except: &'static [&'static str],
        operators: &'static [&'static str],
        code_any_case: bool,
        value_prefix: Option<&'static str>,
        /// When set, each generated filter row reads `"{reads_prefix}{code}"` (e.g. `"AUI:{code}"`)
        /// and is emitted only if that target property exists in the catalog.
        reads_prefix: Option<&'static str>,
        /// link rows: a value may be the target's display
        links_as_display: bool,
        /// literal rows with `value_label` rows: a value may be a label
        labels_as_display: bool,
    },
}

/// A system's FHIR reading (section 7), stated by its importer.
#[derive(Clone, Debug, Default)]
pub struct SystemReading {
    pub rows: Vec<Row>,
    /// every row's `expansion_rank` is its property id (NDC)
    pub expansion_rank_is_id: bool,
    pub new_properties: Vec<NewProperty>,
    pub uses: Vec<UseRow>,
    pub steps: Vec<Step>,
    pub filters: Vec<Filters>,
    /// the meta keys of section 7 (`KEYS`), as JSON
    pub meta: Vec<(&'static str, Value)>,
    /// `implicitMaps.associations` entries (`relation` = a record relation's code), written
    /// for the relations the file has
    pub associations: Vec<Value>,
}

// ---------------------------------------------------------------------------------------------
// Shared SQLite helpers

#[derive(Clone, Debug)]
pub(super) struct Prop {
    pub(super) id: i64,
    pub(super) code: String,
    pub(super) shape: String,
    pub(super) value_system: Option<String>,
}

pub(super) fn e(err: rusqlite::Error) -> String {
    err.to_string()
}

pub(super) fn has_column(db: &Connection, table: &str, column: &str) -> Result<bool> {
    db.query_row(
        &format!("SELECT EXISTS(SELECT 1 FROM pragma_table_info('{table}') WHERE name=?)"),
        [column],
        |r| r.get(0),
    )
    .map_err(e)
}

pub(super) fn has_table(db: &Connection, table: &str) -> Result<bool> {
    db.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name=?)",
        [table],
        |r| r.get(0),
    )
    .map_err(e)
}

pub(super) fn meta_value(db: &Connection, key: &str) -> Result<Option<String>> {
    db.query_row("SELECT value FROM meta WHERE key=?", [key], |r| r.get(0))
        .optional()
        .map_err(e)
}

pub(super) fn meta_json(db: &Connection, key: &str) -> Result<Option<Value>> {
    meta_value(db, key)?
        .map(|raw| serde_json::from_str(&raw).map_err(|err| format!("meta {key} = {raw}: {err}")))
        .transpose()
}

/// Whether the file is of this revision (meta `requires` names `fhir-reading`).
pub fn is_final(db: &Connection) -> Result<bool> {
    Ok(meta_json(db, "requires")?
        .and_then(|v| v.as_array().cloned())
        .is_some_and(|a| a.iter().any(|f| f == FHIR_READING)))
}

pub(super) fn props(db: &Connection) -> Result<Vec<Prop>> {
    db.prepare("SELECT id, code, shape, value_system FROM property ORDER BY id")
        .map_err(e)?
        .query_map([], |r| {
            Ok(Prop {
                id: r.get(0)?,
                code: r.get(1)?,
                shape: r.get(2)?,
                value_system: r.get(3)?,
            })
        })
        .map_err(e)?
        .collect::<rusqlite::Result<_>>()
        .map_err(e)
}

pub(super) fn pid_of(db: &Connection, code: &str) -> Result<Option<i64>> {
    db.query_row("SELECT id FROM property WHERE code=?", [code], |r| r.get(0))
        .optional()
        .map_err(e)
}

// ---------------------------------------------------------------------------------------------
// Derived data of a final file

/// The properties whose `ix_set` kind 5 sets a final file has (section 10 + PR #489 JS
/// `indexes.js` `setPropertyIds`): those a filter row reads by code (a `{1}` row: every row whose
/// code its capture can be), the literals of `where_literal`, the refinable ones, the hierarchy
/// (`subsumption = 1`) property, `search.candidates.hasLiteral.property`, and those
/// `conceptStatus` names. (Union members are added by the set builder.)
pub fn set_properties(db: &Connection) -> Result<HashSet<i64>> {
    let catalog = props(db)?;
    let by_code: HashMap<&str, i64> = catalog.iter().map(|p| (p.code.as_str(), p.id)).collect();
    let mut out: HashSet<i64> = HashSet::new();
    let rows: Vec<(Option<String>, String, Option<String>)> = db
        .prepare("SELECT code_pattern, reads, where_literal FROM filter")
        .map_err(e)?
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
        .map_err(e)?
        .collect::<rusqlite::Result<_>>()
        .map_err(e)?;
    for (pattern, reads, where_literal) in rows {
        for r in reads_list(&reads)? {
            if r == "{1}" {
                let capture = pattern
                    .as_deref()
                    .and_then(first_group)
                    .ok_or("a {1} filter row without a capture group")?;
                let re = Regex::new(&format!("^(?:{capture})$")).map_err(|err| err.to_string())?;
                for p in &catalog {
                    if matches!(
                        p.shape.as_str(),
                        "link" | "literal" | "both" | "union" | "identifier"
                    ) && re.is_match(&p.code)
                    {
                        out.insert(p.id);
                    }
                }
            } else if let Some(&id) = by_code.get(r.as_str()) {
                out.insert(id);
            }
        }
        if let Some(w) = where_literal {
            let w: Value =
                serde_json::from_str(&w).map_err(|err| format!("where_literal: {err}"))?;
            for k in w.as_object().into_iter().flatten().map(|(k, _)| k) {
                if let Some(&id) = by_code.get(k.as_str()) {
                    out.insert(id);
                }
            }
        }
    }
    for id in db
        .prepare("SELECT id FROM property WHERE refinable = 1 OR subsumption = 1")
        .map_err(e)?
        .query_map([], |r| r.get::<_, i64>(0))
        .map_err(e)?
    {
        out.insert(id.map_err(e)?);
    }
    if let Some(search_raw) = db
        .query_row("SELECT value FROM meta WHERE key = 'search'", [], |r| {
            r.get::<_, String>(0)
        })
        .optional()
        .map_err(e)?
        && let Ok(search_val) = serde_json::from_str::<Value>(&search_raw)
        && let Some(prop) = search_val
            .get("candidates")
            .and_then(|c| c.get("hasLiteral"))
            .and_then(|h| h.get("property"))
            .and_then(Value::as_str)
        && let Some(&id) = by_code.get(prop)
    {
        out.insert(id);
    }
    for en in renumber::status_entries(db)? {
        if let Some(&id) = by_code.get(en.property.as_str()) {
            out.insert(id);
        }
    }
    Ok(out)
}

/// The text of the first capturing group of a regular expression.
fn first_group(pattern: &str) -> Option<String> {
    let b = pattern.as_bytes();
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'\\' => i += 2,
            b'(' if b.get(i + 1) != Some(&b'?') => {
                let mut depth = 0;
                let mut j = i;
                while j < b.len() {
                    match b[j] {
                        b'\\' => j += 1,
                        b'(' => depth += 1,
                        b')' => {
                            depth -= 1;
                            if depth == 0 {
                                return Some(pattern[i + 1..j].to_owned());
                            }
                        }
                        _ => {}
                    }
                    j += 1;
                }
                return None;
            }
            _ => i += 1,
        }
    }
    None
}

pub(super) fn reads_list(raw: &str) -> Result<Vec<String>> {
    let v: Value = serde_json::from_str(raw).map_err(|err| format!("filter.reads {raw}: {err}"))?;
    match v {
        Value::String(s) => Ok(vec![s]),
        Value::Array(a) if !a.is_empty() => a
            .into_iter()
            .map(|x| {
                x.as_str()
                    .map(str::to_owned)
                    .ok_or_else(|| format!("filter.reads {raw}"))
            })
            .collect(),
        _ => Err(format!(
            "filter.reads {raw}: a string or a non-empty list of strings"
        )),
    }
}

/// The word-index selection of a final file: `search.names`, with the counts row when
/// `search.shortlist` is present. None: no `search`, no word index.
pub fn search_word_names(
    db: &Connection,
) -> Result<Option<fhirsmith_next::edition::file_facts::WordNames>> {
    let Some(search) = meta_json(db, "search")? else {
        return Ok(None);
    };
    let mut names = search.get("names").cloned().unwrap_or(json!({}));
    if search.get("shortlist").is_some() {
        names["counts"] = json!(true);
    }
    fhirsmith_next::edition::file_facts::WordNames::parse(&names)
        .map(Some)
        .map_err(|err| format!("meta search.names: {err}"))
}

// ---------------------------------------------------------------------------------------------
// Integrity: the catalog digest lists `filter` after `item_use` (section 10)

const CATALOG_R4: &[(&str, &str)] = &[
    ("code_system", "cs_id"),
    ("meta", "key"),
    ("property", "id"),
    ("property_member", "parent_id,child_id"),
    ("item_use", "use_id"),
    ("filter", "id"),
    ("value_label", "property_id,value"),
];

/// The catalog digest of a file of this revision: `file_facts::catalog_digest` with `filter`
/// after `item_use`.
pub fn catalog_digest(db: &Connection) -> Result<String> {
    use sha2::{Digest, Sha256};
    let mut lines: Vec<String> = Vec::new();
    for (table, order) in CATALOG_R4 {
        let columns: Vec<String> = db
            .prepare(&format!(
                "SELECT name FROM pragma_table_info('{table}') ORDER BY cid"
            ))
            .map_err(e)?
            .query_map([], |r| r.get::<_, String>(0))
            .map_err(e)?
            .collect::<rusqlite::Result<_>>()
            .map_err(e)?;
        if columns.is_empty() {
            return Err(format!("no table {table}"));
        }
        let row = columns
            .iter()
            .map(|c| format!("quote(\"{c}\")"))
            .collect::<Vec<_>>()
            .join("||','||");
        let where_ = if *table == "meta" {
            "WHERE key NOT LIKE 'provenance.%' AND key NOT IN ('integrity','complete')"
        } else {
            ""
        };
        let mut stmt = db
            .prepare(&format!(
                "SELECT {row} FROM \"{table}\" {where_} ORDER BY {order}"
            ))
            .map_err(e)?;
        let mut rows = stmt.query([]).map_err(e)?;
        while let Some(r) = rows.next().map_err(e)? {
            lines.push(format!("{table}\t{}", r.get::<_, String>(0).map_err(e)?));
        }
    }
    Ok(format!("{:x}", Sha256::digest(lines.join("\n").as_bytes())))
}

/// The integrity facts of a finished file (`file_facts::integrity_of`, with this revision's
/// catalog digest).
pub fn integrity_of(db: &Connection) -> Result<fhirsmith_next::edition::file_facts::Integrity> {
    let mut i = fhirsmith_next::edition::file_facts::integrity_of(db)?;
    i.catalog = catalog_digest(db)?;
    Ok(i)
}

#[cfg(test)]
mod tests {
    use super::contracts::column_names_of_ddl;
    use super::*;
    use crate::writer::{PropertySpec, Writer};
    use fhirsmith_next::edition::reading::KEYS;
    use std::path::Path;

    /// A file built by the writer with the test `reading()` (the stats of `apply`): three
    /// concepts, `a` and `b` active, `c` not; a status literal; a link with an internal storage
    /// twin; a labelled literal; an item literal naming item kinds.
    fn built(path: &Path) -> Value {
        {
            let mut w = Writer::create(path).unwrap();
            w.db.execute(
                "INSERT INTO code_system (cs_id,uri,version,name,content,default_language,served,concept_count,active_count) \
                 VALUES (1,'http://example.org/r4','1','R4','complete','en',1,3,2)",
                [],
            )
            .unwrap();
            let parent = w.add_property(
                PropertySpec::new("parent", "link")
                    .subsumption(true)
                    .by_target(true),
            );
            let twin = w.add_property(
                PropertySpec::new("parent@x", "link").uri("http://example.org/parent"),
            );
            let status = w.add_property(PropertySpec::new("status", "literal").role("status"));
            let kind = w.add_property(PropertySpec::new("kind", "literal"));
            let dtype = w.add_property(PropertySpec::new("dtype", "literal").filterable(false));
            w.db.execute_batch(&format!(
                "INSERT INTO concept VALUES (1,1,'a',1,'Alpha'),(2,1,'b',1,'Beta'),(3,1,'c',0,'Gamma');
                 INSERT INTO item VALUES (4,1,0,NULL,1,'en',NULL,'Alpha',1,1,NULL),(5,1,0,NULL,1,'en',NULL,'Alpha long',1,0,NULL),
                   (6,2,0,NULL,1,'en',NULL,'Beta other',1,0,NULL),(7,3,0,NULL,1,'en',NULL,'Gamma',1,1,NULL);
                 INSERT INTO link VALUES (2,{parent},0,1,1,0),(3,{parent},0,1,1,0),(3,{twin},0,2,1,0);
                 INSERT INTO literal (subject_id, property_id, group_id, value, active) VALUES (1,{status},0,'current',1),(3,{status},0,'retired',1),
                   (1,{kind},0,'k1',1),(2,{kind},0,'k2',1),(5,{dtype},0,'long',1),(6,{dtype},0,'short',1);
                 INSERT INTO value_label VALUES ({kind},'k1','Kind one');"
            ))
            .unwrap();
            w.write_order("walk", &[1, 2, 3], Some(3)).unwrap();
            let done = w
                .finish_with_reading("test", &[], &json!({}), &reading())
                .unwrap();
            done["reading"].clone()
        }
    }

    fn reading() -> SystemReading {
        SystemReading {
            rows: vec![
                Row {
                    internal: true,
                    ..never(Sel::CodeContains("@"))
                },
                never(Sel::Code("status")),
                Row {
                    fhir_code: Some("category"),
                    also_asked_as: Some(&["sort"]),
                    ..ranked(Sel::Code("kind"), 0)
                },
            ],
            steps: vec![Step::UsesFromItemLiteral {
                property: "dtype",
                values: &["long", "short"],
            }],
            filters: vec![
                Filters::EachProperty {
                    sel: Sel::Shapes(&["link", "literal"]),
                    except: &["status"],
                    operators: &["=", "in"],
                    code_any_case: false,
                    value_prefix: None,
                    reads_prefix: None,
                    links_as_display: true,
                    labels_as_display: true,
                },
                Filters::Row(filter("concept", &["is-a", "="], "concept")),
                Filters::Row(filter("status", &["="], "status").exact()),
            ],
            meta: vec![
                (
                    "conceptStatus",
                    json!([{"property": "status", "values": {"retired": ["inactive"], "current": ["deprecated"]}}]),
                ),
                (
                    "order",
                    json!({"expansion": ["id"], "links": ["property-id", "code"]}),
                ),
                (
                    "search",
                    json!({"names": {"display": "en"}, "shortlist": 5}),
                ),
                ("version", json!({"match": "prefix"})),
                ("compatibility", json!({"displayDesignation": "once"})),
            ],
            ..Default::default()
        }
    }

    fn strings(db: &Connection, sql: &str) -> Vec<String> {
        db.prepare(sql)
            .unwrap()
            .query_map([], |r| r.get::<_, String>(0))
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap()
    }

    #[test]
    fn a_finished_file_has_the_reading_and_none_of_round_three() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("r4.db");
        let stats = built(&path);
        assert_eq!(stats["usesFromItemLiteral"], 2, "{stats}");
        crate::verify::verify(&path).unwrap();
        fhirsmith_next::edition::Edition::open(&path).unwrap();
        let db = Connection::open(&path).unwrap();
        assert!(is_final(&db).unwrap());
        assert_eq!(
            meta_value(&db, "requires").unwrap().as_deref(),
            Some(r#"["identifier-text","fhir-reading"]"#)
        );
        assert!(
            strings(
                &db,
                "SELECT key FROM meta WHERE key LIKE 'behaviour.%' OR key='ix.ix_word.names'"
            )
            .is_empty()
        );
        for c in REMOVED_PROPERTY_COLUMNS {
            assert!(!has_column(&db, "property", c).unwrap(), "{c}");
        }
        // the rules: internal twin (no uri, never reported), the status row never, kind ranked
        let row = |code: &str| -> (
            String,
            String,
            Option<i64>,
            i64,
            Option<String>,
            Option<String>,
        ) {
            db.query_row(
                "SELECT lookup, expansion, lookup_rank, internal, uri, fhir_code FROM property WHERE code=?",
                [code],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?)),
            )
            .unwrap()
        };
        assert_eq!(
            row("parent@x"),
            ("never".into(), "never".into(), None, 1, None, None)
        );
        assert_eq!(
            row("status"),
            ("never".into(), "never".into(), None, 0, None, None)
        );
        assert_eq!(
            row("kind"),
            (
                "default".into(),
                "asked".into(),
                Some(0),
                0,
                None,
                Some("category".into())
            )
        );
        // the item literal became uses; every item stays
        assert_eq!(
            strings(&db, "SELECT code FROM item_use ORDER BY use_id"),
            ["long", "short"]
        );
        assert!(strings(&db, "SELECT code FROM property WHERE code='dtype'").is_empty());
        assert_eq!(
            strings(
                &db,
                "SELECT id||':'||text||':'||coalesce(use_id,'-') FROM item ORDER BY id"
            ),
            ["4:Alpha:-", "5:Alpha long:1", "6:Beta other:2", "7:Gamma:-"]
        );
        // filters: one per link and literal but the status and the internal twin, then the rows
        assert_eq!(
            strings(
                &db,
                "SELECT coalesce(code, code_pattern)||':'||value_as_display||':'||value_case FROM filter ORDER BY id"
            ),
            [
                "parent:1:any",
                "kind:1:any",
                "concept:0:any",
                "status:0:exact"
            ]
        );
        // kind 5 sets: the filtered properties and the status one; none for the twin
        let mut sets = strings(
            &db,
            "SELECT DISTINCT p.code FROM ix_set s JOIN property p ON p.id=s.property_id WHERE kind=5 ORDER BY 1",
        );
        sets.sort();
        assert_eq!(sets, ["kind", "parent", "status"]);
        // the word index from search.names, with its counts row (shortlist)
        assert_eq!(
            strings(
                &db,
                "SELECT key FROM meta WHERE key LIKE 'ix.ix_word.%' ORDER BY 1"
            ),
            ["ix.ix_word.format", "ix.ix_word.stemmers"]
        );
        let counts: i64 = db
            .query_row("SELECT count(*) FROM ix_word WHERE word=''", [], |r| {
                r.get(0)
            })
            .unwrap();
        assert_eq!(counts, 1);
        // a file of the revision is not upgraded again
        drop(db);
        let again = dir.path().join("again.db");
        assert!(
            crate::upgrade::upgrade(&path, &again)
                .unwrap_err()
                .contains("already in the fhir-reading revision")
        );
    }

    /// A status edit, then `rebuild`: concept.active by 5.1, the active concepts first.
    #[test]
    fn rebuild_after_a_status_edit_numbers_the_active_concepts_first() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("r4.db");
        built(&path);
        let edited = dir.path().join("edited.db");
        std::fs::copy(&path, &edited).unwrap();
        Connection::open(&edited)
            .unwrap()
            .execute(
                "UPDATE meta SET value=?1 WHERE key='conceptStatus'",
                [
                    json!([{"property": "status", "values": {"current": ["inactive"]}}])
                        .to_string(),
                ],
            )
            .unwrap();
        let err = crate::verify::verify(&edited).unwrap_err();
        assert!(err.contains("disagrees with conceptStatus"), "{err}");
        let rebuilt = dir.path().join("rebuilt.db");
        let stats = crate::upgrade::rebuild(&edited, &rebuilt).unwrap();
        assert_eq!(stats["statusDisagreed"], 2, "{stats}");
        crate::verify::verify(&rebuilt).unwrap();
        let db = Connection::open(&rebuilt).unwrap();
        // b (was 2) and c (was 3, no longer retired) first; a (was 1) last
        assert_eq!(
            strings(&db, "SELECT id||code||active FROM concept ORDER BY id"),
            ["1b1", "2c1", "3a0"]
        );
        // links follow their concepts: b and c are children of a; c's twin points at b
        assert_eq!(
            strings(
                &db,
                "SELECT s.code||'>'||t.code FROM link l JOIN concept s ON s.id=l.subject_id JOIN concept t ON t.id=l.target_id ORDER BY 1"
            ),
            ["b>a", "c>a", "c>b"]
        );
        let walk: Vec<u8> = db
            .query_row("SELECT data FROM ix_order WHERE name='walk'", [], |r| {
                r.get(0)
            })
            .unwrap();
        assert_eq!(walk, [3, 0, 0, 0, 1, 0, 0, 0, 2, 0, 0, 0]);
        let active: i64 = db
            .query_row("SELECT active_count FROM code_system", [], |r| r.get(0))
            .unwrap();
        assert_eq!(active, 2);
    }

    /// Copies of a final file broken one way each: verify names the broken rule.
    #[test]
    fn verify_checks_the_rules_of_the_revision() {
        let dir = tempfile::tempdir().unwrap();
        let good = dir.path().join("good.db");
        built(&good);
        for (i, (stmt, says)) in [
            ("UPDATE filter SET reads='\"nope\"' WHERE code='kind'", "no property of the file"),
            ("INSERT INTO filter (code, operators, reads) VALUES ('kind', '[\"in\"]', '\"kind\"')", "share an operator"),
            ("INSERT INTO filter (code, operators, reads) VALUES ('x', '[\"near\"]', '\"kind\"')", "unknown or repeated"),
            ("INSERT INTO filter (code, operators, reads) VALUES ('parent@x', '[\"=\"]', '\"kind\"')", "named by the internal property"),
            ("INSERT INTO filter (code, operators, reads, value_prefix) VALUES ('kind', '[\"in\"]', '\"kind\"', 'A:')", "share an operator"),
            ("INSERT INTO filter (code_pattern, operators, reads) VALUES ('^x$', '[\"=\"]', '\"{1}\"')", "capture group"),
            ("INSERT INTO meta VALUES ('behaviour.grammar', '\"cpt\"')", "does not know: behaviour.grammar"),
            ("INSERT INTO meta VALUES ('linkOrder', 'seq')", "does not know: linkOrder"),
            ("INSERT INTO meta VALUES ('grammar', '\"loinc\"')", "grammar"),
            ("UPDATE meta SET value='{\"expansion\":[\"rank\"]}' WHERE key='order'", "order.expansion"),
            ("UPDATE meta SET value='[{\"property\":\"parent\",\"values\":{\"x\":[\"inactive\"]}}]' WHERE key='conceptStatus'", "not a literal property"),
            ("UPDATE meta SET value='{\"displayDesignation\":\"twice\"}' WHERE key='compatibility'", "compatibility.displayDesignation"),
            ("UPDATE meta SET value='{\"lookupListsCopyright\":true}' WHERE key='compatibility'", "copyright"),
            ("UPDATE meta SET value='{\"newMember\":true}' WHERE key='compatibility'", "unknown member"),
            ("UPDATE property SET also_asked_as='[\"parent\"]' WHERE code='kind'", "another row's name"),
            ("UPDATE property SET lookup='sometimes' WHERE code='kind'", "lookup"),
            ("UPDATE property SET lookup='default' WHERE code='parent@x'", "internal, but reported"),
            ("UPDATE property SET alias_parameter='x' WHERE code='kind'", "not an identifier scheme"),
            ("UPDATE concept SET active=0 WHERE id=1", "active"),
            ("DELETE FROM meta WHERE key='search'", "word index without meta search"),
            ("ALTER TABLE property ADD COLUMN filterable INTEGER", "removed column"),
            ("UPDATE property SET presentation='{\"parts\":[\"equivalence\"]}' WHERE code='kind'", "part equivalence on a literal row"),
            ("UPDATE property SET presentation='{\"value\":\"number\"}' WHERE code='kind'", "value is not one of"),
            ("INSERT INTO meta VALUES ('implicitMaps', '{\"maps\":[],\"forwardOnly\":1}')", "forwardOnly"),
            ("INSERT INTO meta VALUES ('implicitValueSets', '[{\"url\":\"http://x/{v}\",\"include\":{},\"name\":\"N{w}\"}]')", "placeholder {w}"),
            ("UPDATE meta SET value='{\"translationDisplayIsSourceDisplay\":\"yes\"}' WHERE key='compatibility'", "translationDisplayIsSourceDisplay"),
        ]
        .into_iter()
        .enumerate()
        {
            let copy = dir.path().join(format!("bad{i}.db"));
            std::fs::copy(&good, &copy).unwrap();
            Connection::open(&copy).unwrap().execute_batch(stmt).unwrap();
            let err = crate::verify::verify(&copy).unwrap_err();
            assert!(err.contains(says), "{stmt}: {err}");
        }
    }

    #[test]
    fn capture_groups_and_ddl_columns() {
        assert_eq!(
            first_group("^([0-9]{6,18})$").as_deref(),
            Some("[0-9]{6,18}")
        );
        assert_eq!(first_group("^mapped:((a|b)c)$").as_deref(), Some("(a|b)c"));
        assert_eq!(first_group("^(?:x)(y)$").as_deref(), Some("y"));
        assert_eq!(first_group("^x$"), None);
        let cols = column_names_of_ddl(PROPERTY_DDL);
        assert_eq!(cols.len(), 32);
        assert_eq!(cols.first().map(String::as_str), Some("id"));
        assert_eq!(cols.last().map(String::as_str), Some("fields"));
        assert_eq!(
            column_names_of_ddl(ITEM_USE_DDL),
            [
                "use_id",
                "system",
                "code",
                "display",
                "role",
                "as_property",
                "language_display_rank"
            ]
        );
    }

    /// Every importer's reading names only keys of the revision, rows of the meanings and
    /// words the format has (the verifier would refuse the file otherwise).
    #[test]
    fn every_importer_states_a_reading_of_known_keys() {
        for system in [
            "http://snomed.info/sct",
            "http://loinc.org",
            "http://www.nlm.nih.gov/research/umls/rxnorm",
            "http://hl7.org/fhir/sid/ndc",
            "https://fhir-terminology.ohdsi.org",
            "http://fdasis.nlm.nih.gov",
            "http://www.ama-assn.org/go/cpt",
            "http://id.who.int/icd/release/11/mms",
            "http://id.who.int/icd/entity",
        ] {
            let r = crate::importers::system_reading(system).unwrap();
            for (k, _) in &r.meta {
                assert!(KEYS.contains(k), "{system}: {k}");
            }
        }
        assert!(crate::importers::system_reading("http://example.org").is_none());
        let foundation = crate::importers::system_reading("http://id.who.int/icd/entity").unwrap();
        assert!(
            !foundation
                .meta
                .iter()
                .any(|(k, _)| *k == "grammar" || *k == "conceptStatus")
        );
    }
}
