//! Edition files of the shared terminology format `tx-terminology/1` (FHIRsmith
//! `tx/sqlite-v2/README.md`, schema `tx/importers/sqlite-v2/schema.sql`): one code system
//! version per file, nodes (concepts 1..N, items above N), a catalog (`property`) and
//! statements (`link`, `literal`, `identifier`, `record`), with rebuildable `ix_*` indexes.
//!
//! What a property is and how to read it comes from the catalog, never from probing tables.
//! How the system is presented, where both servers would do the same, comes from the file's
//! FHIR reading (meta keys of the `fhir-reading` revision: `reading.rs`); a known key with a
//! value this server does not know is an error at open,
//! an unknown key is ignored (`file_facts`).
//!
//! This is the only terminology file format the server reads (FHIRsmith's CPT database is
//! converted with `tx-import convert cpt`): a file of the earlier sqlite-v2 schema (`PRAGMA user_version` 5, `cs_config`,
//! `concept_set`, sidecars) is refused at open with a message to re-import it.
use super::{Edition, EditionError, Id, Result, Set, bitmap, err, sql_array};
use rusqlite::{Connection, OptionalExtension, params};
use serde_json::Value;
use std::collections::HashMap;

pub(crate) const FORMAT: &str = "tx-terminology/1";

const USER_VERSION: i64 = 1;

fn has_table(db: &Connection, name: &str) -> Result<bool> {
    db.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name=?)",
        [name],
        |r| r.get(0),
    )
    .map_err(err)
}

/// Check the file's format before reading any other table: `tx-terminology/1` (user_version 1
/// and meta `format`). Any other file is refused with a message saying what it is.
pub(super) fn detect(db: &Connection, path: &std::path::Path) -> Result<()> {
    let user_version: i64 = db
        .query_row("PRAGMA user_version", [], |r| r.get(0))
        .map_err(err)?;
    let format: Option<String> = if has_table(db, "meta")? {
        db.query_row("SELECT value FROM meta WHERE key='format'", [], |r| {
            r.get(0)
        })
        .optional()
        .map_err(err)?
    } else {
        None
    };
    match format {
        Some(f) if f == FORMAT && user_version == USER_VERSION => Ok(()),
        Some(f) => Err(EditionError::Storage(format!(
            "{}: a terminology file in format {f} (user_version {user_version}); this server reads {FORMAT} with user_version {USER_VERSION}: re-import it",
            path.display()
        ))),
        None if user_version == 5
            || has_table(db, "cs_config")?
            || has_table(db, "concept_set")? =>
        {
            Err(EditionError::Storage(format!(
                "{}: an edition file of the earlier sqlite-v2 schema (user_version {user_version}); this server reads only {FORMAT} files: re-import it with the tx-terminology/1 importers",
                path.display()
            )))
        }
        None => Err(EditionError::Storage(format!(
            "{}: not a terminology file (no meta format; user_version {user_version}); this server reads {FORMAT} files: convert a FHIRsmith source database with `tx-import convert <kind> <source> <dest>`",
            path.display()
        ))),
    }
}

/// `property.presentation`: how a value is reported (`value`: `code`, `string`, `display`,
/// `coding`) and the parts it carries (`description`, `code-display`, `partCode`).
#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Presentation {
    #[serde(default)]
    pub value: Option<PresentedValue>,
    #[serde(default)]
    pub parts: Vec<PresentedPart>,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "kebab-case")]
pub(crate) enum PresentedValue {
    Code,
    String,
    Display,
    Coding,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
pub(crate) enum PresentedPart {
    #[serde(rename = "description")]
    Description,
    #[serde(rename = "code-display")]
    CodeDisplay,
    #[serde(rename = "partCode")]
    PartCode,
    /// a mapping row's relationship as the subproperty `equivalence`
    #[serde(rename = "equivalence")]
    Equivalence,
    /// a mapping row's Coding carries the row's version
    #[serde(rename = "version")]
    Version,
}
#[derive(Clone, Copy, PartialEq, Eq, Debug, serde::Serialize, serde::Deserialize)]
pub(crate) enum Shape {
    Link,
    Literal,
    Both,
    Identifier,
    Record,
    Union,
    /// the texts of the items of an `item_use` with this row as `as_property` (3.1.1)
    ItemUse,
    /// the `mapping` rows that name this row (3.1.1)
    Mapping,
    /// a FHIR status property computed from `conceptStatus` (3.1.1)
    Reading,
}

/// Which `$lookup` reports a property (`property.lookup`).
#[derive(Clone, Copy, PartialEq, Eq, Debug, serde::Serialize, serde::Deserialize)]
pub(crate) enum Lookup {
    /// with no `property` parameter, or named, or `*`
    Default,
    /// only when named or `*`
    Named,
    Never,
}
/// Which expansion rows report a property (`property.expansion`).
#[derive(Clone, Copy, PartialEq, Eq, Debug, serde::Serialize, serde::Deserialize)]
pub(crate) enum Expansion {
    /// when named or `*`
    Asked,
    /// on every row
    Always,
    Never,
}

/// A record relation's column (`property.fields`).
#[derive(Clone, Debug, serde::Deserialize, serde::Serialize)]
pub(crate) struct Field {
    pub name: String,
    #[serde(rename = "type")]
    pub ty: String,
    #[serde(default)]
    pub target: bool,
}

/// One catalog row (docs/format-round4-spec.md 3.1).
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub(crate) struct Prop {
    pub id: i64,
    pub code: String,
    pub shape: Shape,
    pub role: Option<String>,
    #[allow(dead_code)] // validated at open; not read yet
    pub fhir_type: Option<String>,
    pub subject_kind: Option<String>,
    pub concept_id: Option<Id>,
    pub subsumption: bool,
    pub closure_from: Option<i64>,
    pub refinable: bool,
    pub inverse_of: Option<i64>,
    #[allow(dead_code)] // validated at open; not read yet
    pub by_target: bool,
    pub ordered: bool,
    pub fields: Vec<Field>,
    /// a union's members (`property_member`)
    pub members: Vec<i64>,
    /// the name it is reported and asked for under (`fhir_code`; None: its code)
    pub fhir_code: Option<String>,
    /// further names a `$lookup` or expansion request may ask for it by (`also_asked_as`)
    pub also_asked_as: Vec<String>,
    /// reported as a boolean, true for this value (`true_value`)
    pub true_value: Option<String>,
    pub lookup: Lookup,
    pub expansion: Expansion,
    /// place among the properties `$lookup` lists (None: after every ranked row)
    pub lookup_rank: Option<i64>,
    /// place in an expansion that asks for `*` (None: after the ranked rows)
    pub expansion_rank: Option<i64>,
    /// storage only: never reported, filtered or declared
    pub internal: bool,
    /// `property.uri`
    pub uri: Option<String>,
    /// identifier schemes: the `$validate-code` output parameter that restates the alias
    pub alias_parameter: Option<String>,
    /// identifier schemes: the Coding extension that restates the alias
    pub alias_extension: Option<String>,
    /// identifier schemes: the property values a concept read through an alias reports
    /// (property, value; `{code}`: the concept's code)
    pub alias_literals: Vec<(String, String)>,
    /// an identifier property's values are codes of this system
    pub value_system: Option<String>,
    /// how a value is reported
    pub presentation: Option<Presentation>,
}
impl Prop {
    /// The name the property is reported and asked for under.
    pub fn name(&self) -> &str {
        self.fhir_code.as_deref().unwrap_or(&self.code)
    }
}

/// The served system's catalog (`property` rows with its `cs_id`).
#[derive(Clone, Debug, Default, serde::Serialize, serde::Deserialize)]
pub(crate) struct Catalog {
    pub by_id: HashMap<i64, Prop>,
    pub by_code: HashMap<String, i64>,
    /// the subsumption property (child -> parent)
    pub hierarchy: Option<i64>,
    /// the property whose pairs are the hierarchy's closure (LOINC `ancestor`)
    pub closure: Option<i64>,
    /// record relations by the concept that defines them (SNOMED CT reference sets)
    pub relations: HashMap<Id, i64>,
    /// relations with role `language`: relation id, refset concept
    pub language: Vec<(i64, Id)>,
    /// the ordered list property (LOINC Answer)
    pub list: Option<i64>,
    /// identifier schemes by their concept
    pub schemes: HashMap<Id, i64>,
}

pub(crate) const FILTER_OPS: &[&str] = &[
    "=",
    "is-a",
    "descendent-of",
    "is-not-a",
    "regex",
    "in",
    "not-in",
    "generalizes",
    "child-of",
    "descendent-leaf",
    "exists",
    VCL_OF,
];
/// The `filter.operators` entry that offers VCL `of` and set-valued `in` on a row without
/// `in` (3.3, 5.5.5); never a filter's operator.
pub(crate) const VCL_OF: &str = "of";

/// The `property` columns of the revision before `fhir-reading`: a file that has one is
/// refused (3.1).
const REMOVED_COLUMNS: &[&str] = &[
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

impl Catalog {
    pub(super) fn load(db: &Connection, cs: i64, path: &std::path::Path) -> Result<Self> {
        let at = |m: String| EditionError::Storage(format!("{}: {m}", path.display()));
        let columns: Vec<String> = db
            .prepare("SELECT name FROM pragma_table_info('property')")
            .map_err(err)?
            .query_map([], |r| r.get(0))
            .map_err(err)?
            .collect::<rusqlite::Result<_>>()
            .map_err(err)?;
        if let Some(c) = REMOVED_COLUMNS
            .iter()
            .find(|c| columns.iter().any(|x| x == *c))
        {
            return Err(at(format!(
                "property has the column {c} of an earlier revision (a writer bug)"
            )));
        }
        let mut stmt = db
            .prepare("SELECT id,code,shape,role,fhir_type,subject_kind,concept_id,subsumption,closure_from,refinable,inverse_of,by_target,ordered,fields,fhir_code,also_asked_as,true_value,lookup,expansion,lookup_rank,expansion_rank,internal,uri,alias_parameter,alias_extension,alias_literals,value_system,presentation FROM property WHERE cs_id=? ORDER BY id")
            .map_err(|e| at(format!("the catalog ({e})")))?;
        let mut rows = stmt.query([cs]).map_err(err)?;
        let mut cat = Catalog::default();
        while let Some(r) = rows.next().map_err(err)? {
            let code: String = r.get(1).map_err(err)?;
            let bad = |column: &str, value: &dyn std::fmt::Debug| {
                at(format!("property {code} has {column} {value:?}"))
            };
            let shape: String = r.get(2).map_err(err)?;
            let shape = match shape.as_str() {
                "link" => Shape::Link,
                "literal" => Shape::Literal,
                "both" => Shape::Both,
                "identifier" => Shape::Identifier,
                "record" => Shape::Record,
                "union" => Shape::Union,
                "item-use" => Shape::ItemUse,
                "mapping" => Shape::Mapping,
                "reading" => Shape::Reading,
                other => return Err(bad("shape", &other)),
            };
            let json_of = |i: usize, what: &str| -> Result<Option<Value>> {
                r.get::<_, Option<String>>(i)
                    .map_err(err)?
                    .map(|raw: String| {
                        serde_json::from_str::<Value>(&raw).map_err(|_| bad(what, &raw))
                    })
                    .transpose()
            };
            let fields = match json_of(13, "fields")? {
                Some(v) => serde_json::from_value::<Vec<Field>>(v.clone())
                    .map_err(|_| bad("fields", &v))?,
                None => vec![],
            };
            let also_asked_as = match json_of(15, "also_asked_as")? {
                Some(v) => serde_json::from_value::<Vec<String>>(v.clone())
                    .map_err(|_| bad("also_asked_as", &v))?,
                None => vec![],
            };
            let lookup: String = r.get(17).map_err(err)?;
            let lookup = match lookup.as_str() {
                "default" => Lookup::Default,
                "named" => Lookup::Named,
                "never" => Lookup::Never,
                other => return Err(bad("lookup", &other)),
            };
            let expansion: String = r.get(18).map_err(err)?;
            let expansion = match expansion.as_str() {
                "asked" => Expansion::Asked,
                "always" => Expansion::Always,
                "never" => Expansion::Never,
                other => return Err(bad("expansion", &other)),
            };
            let internal: i64 = r.get(21).map_err(err)?;
            if !matches!(internal, 0 | 1) {
                return Err(bad("internal", &internal));
            }
            let alias_literals = match json_of(25, "alias_literals")? {
                Some(v) => {
                    serde_json::from_value::<std::collections::BTreeMap<String, String>>(v.clone())
                        .map_err(|_| bad("alias_literals", &v))?
                        .into_iter()
                        .collect()
                }
                None => vec![],
            };
            let presentation = match json_of(27, "presentation")? {
                Some(v) => Some(
                    serde_json::from_value::<Presentation>(v.clone())
                        .map_err(|_| bad("presentation", &v))?,
                ),
                None => None,
            };
            let role: Option<String> = r.get(3).map_err(err)?;
            if role
                .as_deref()
                .is_some_and(|x| !matches!(x, "language" | "status"))
            {
                return Err(bad("role", &role));
            }
            let p = Prop {
                id: r.get(0).map_err(err)?,
                code: code.clone(),
                shape,
                role,
                fhir_type: r.get(4).map_err(err)?,
                subject_kind: r.get(5).map_err(err)?,
                concept_id: r.get(6).map_err(err)?,
                subsumption: r.get(7).map_err(err)?,
                closure_from: r.get(8).map_err(err)?,
                refinable: r.get(9).map_err(err)?,
                inverse_of: r.get(10).map_err(err)?,
                by_target: r.get(11).map_err(err)?,
                ordered: r.get(12).map_err(err)?,
                fields,
                members: vec![],
                fhir_code: r.get(14).map_err(err)?,
                also_asked_as,
                true_value: r.get(16).map_err(err)?,
                lookup,
                expansion,
                lookup_rank: r.get(19).map_err(err)?,
                expansion_rank: r.get(20).map_err(err)?,
                internal: internal == 1,
                uri: r.get(22).map_err(err)?,
                alias_parameter: r.get(23).map_err(err)?,
                alias_extension: r.get(24).map_err(err)?,
                alias_literals,
                value_system: r.get(26).map_err(err)?,
                presentation,
            };
            cat.by_code.insert(code, p.id);
            cat.by_id.insert(p.id, p);
        }
        let mut stmt = db
            .prepare("SELECT parent_id,child_id FROM property_member ORDER BY parent_id,child_id")
            .map_err(err)?;
        let pairs = stmt
            .query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?)))
            .map_err(err)?
            .collect::<rusqlite::Result<Vec<_>>>()
            .map_err(err)?;
        for (parent, child) in pairs {
            if cat.by_id.contains_key(&child)
                && let Some(p) = cat.by_id.get_mut(&parent)
            {
                p.members.push(child);
            }
        }
        let mut ids: Vec<i64> = cat.by_id.keys().copied().collect();
        ids.sort_unstable();
        for id in ids {
            let p = &cat.by_id[&id];
            if p.subsumption && cat.hierarchy.is_none() {
                cat.hierarchy = Some(id);
                cat.closure = p.closure_from;
            }
            if p.shape == Shape::Record
                && let Some(c) = p.concept_id
            {
                cat.relations.insert(c, id);
                if p.role.as_deref() == Some("language") {
                    cat.language.push((id, c));
                }
            }
            if p.ordered && p.shape == Shape::Link && cat.list.is_none() {
                cat.list = Some(id);
            }
            if p.shape == Shape::Identifier
                && let Some(c) = p.concept_id
            {
                cat.schemes.insert(c, id);
            }
            // a union's stored rows are all identifier rows (read by value) or none
            if p.shape == Shape::Union {
                let stored = cat.stored_rows(id);
                let identifiers = stored
                    .iter()
                    .filter(|m| cat.by_id[m].shape == Shape::Identifier)
                    .count();
                if identifiers > 0 && identifiers < stored.len() {
                    return Err(at(format!(
                        "property {}: a union of identifier and other rows",
                        p.code
                    )));
                }
            }
        }
        Ok(cat)
    }
    pub fn get(&self, code: &str) -> Option<&Prop> {
        self.by_id.get(self.by_code.get(code)?)
    }
    /// The rows a property stores its statements in: a union's members through nested
    /// unions, else (a union with no members too) the row itself.
    pub fn stored_rows(&self, id: i64) -> Vec<i64> {
        let mut out = vec![];
        let mut todo = vec![id];
        let mut seen = std::collections::HashSet::new();
        while let Some(at) = todo.pop() {
            if !seen.insert(at) {
                continue;
            }
            match self.by_id.get(&at) {
                // (a union with no members stands for itself: it has no statements)
                Some(p) if p.shape == Shape::Union && !p.members.is_empty() => {
                    todo.extend(p.members.iter().rev())
                }
                Some(_) => out.push(at),
                None => {}
            }
        }
        out
    }
    /// The identifier rows a filter reads by value (5.5.3): an identifier row, or a union
    /// whose stored rows are identifier rows (RxNorm `AUI:<name>`). None for any other row,
    /// a union with no members included.
    pub fn identifier_reads(&self, p: &Prop) -> Option<Vec<i64>> {
        match p.shape {
            Shape::Identifier => Some(vec![p.id]),
            Shape::Union => {
                let stored = self.stored_rows(p.id);
                stored
                    .iter()
                    .all(|m| self.by_id[m].shape == Shape::Identifier)
                    .then_some(stored)
            }
            _ => None,
        }
    }
    /// The properties a filter or a lookup names: links,
    /// literals and both; not the inverse rows, unions, records, identifiers, nor a closure
    /// source (its pairs are the descendant sets). Value kind: concept or literal.
    pub fn props(&self) -> HashMap<String, (i64, String)> {
        let closures: Vec<i64> = self.by_id.values().filter_map(|p| p.closure_from).collect();
        self.by_id
            .values()
            .filter(|p| {
                matches!(p.shape, Shape::Link | Shape::Literal | Shape::Both)
                    && p.inverse_of.is_none()
                    && !closures.contains(&p.id)
            })
            .map(|p| {
                let kind = if p.shape == Shape::Literal {
                    "literal"
                } else {
                    "concept"
                };
                (p.code.clone(), (p.id, kind.to_owned()))
            })
            .collect()
    }
    /// The ix_set value kind of a (kind, property) key: 1 node, 2 literal, 0 none. A `both`
    /// property is read for its node values (this server's rule: one value kind each).
    pub fn value_kind(&self, kind: i64, pid: i64) -> i64 {
        match kind {
            4 => 1,
            5 => match self.by_id.get(&pid).map(|p| p.shape) {
                Some(Shape::Literal) => 2,
                _ => 1,
            },
            _ => 0,
        }
    }
    /// The link properties ECL refines by (refinable, not the hierarchy)
    pub fn refinable_links(&self) -> Vec<i64> {
        let mut ids: Vec<i64> = self
            .by_id
            .values()
            .filter(|p| {
                p.refinable && !p.subsumption && matches!(p.shape, Shape::Link | Shape::Both)
            })
            .map(|p| p.id)
            .collect();
        ids.sort_unstable();
        ids
    }
    /// The link properties an ECL wildcard attribute (`*`) names: those ECL refines by and
    /// the hierarchy when it is refinable (is-a is an attribute like the others, in either
    /// direction: tx/sqlite-v2/engine/compile.js `eclAttrIds`).
    pub fn wildcard_links(&self) -> Vec<i64> {
        let mut ids: Vec<i64> = self
            .by_id
            .values()
            .filter(|p| p.refinable && matches!(p.shape, Shape::Link | Shape::Both))
            .map(|p| p.id)
            .collect();
        ids.sort_unstable();
        ids
    }
    pub fn refinable_literals(&self) -> Vec<i64> {
        let mut ids: Vec<i64> = self
            .by_id
            .values()
            .filter(|p| p.refinable && matches!(p.shape, Shape::Literal | Shape::Both))
            .map(|p| p.id)
            .collect();
        ids.sort_unstable();
        ids
    }
}

/// A static statement with `{cs}` replaced, made once per thread for each (statement, cs_id):
/// the statements are a fixed set, so point reads allocate nothing for it.
fn interned(sql: &'static str, cs: i64) -> &'static str {
    thread_local! {
        static DONE: std::cell::RefCell<HashMap<(usize, i64), &'static str>> = Default::default();
    }
    if !sql.contains("{cs}") {
        return sql;
    }
    DONE.with_borrow_mut(|done| {
        *done
            .entry((sql.as_ptr() as usize, cs))
            .or_insert_with(|| Box::leak(sql.replace("{cs}", &cs.to_string()).into_boxed_str()))
    })
}

/// Property id lists for SQL `IN (...)`, computed once at open.
#[derive(Clone, Debug, Default)]
pub(crate) struct Lists {
    pub hidden_links: String,
    pub language_relations: String,
    pub refinable_links: String,
    pub wildcard_links: String,
    pub refinable_literals: String,
}
fn id_list(mut ids: Vec<i64>) -> String {
    ids.sort_unstable();
    ids.dedup();
    if ids.is_empty() {
        "-1".into()
    } else {
        ids.iter().map(i64::to_string).collect::<Vec<_>>().join(",")
    }
}
impl Lists {
    fn new(cat: &Catalog) -> Self {
        let closures: Vec<i64> = cat.by_id.values().filter_map(|p| p.closure_from).collect();

        Self {
            hidden_links: id_list(
                cat.by_id
                    .values()
                    .filter(|p| {
                        closures.contains(&p.id)
                            || (p.lookup == Lookup::Never
                                && matches!(p.shape, Shape::Link | Shape::Both))
                    })
                    .map(|p| p.id)
                    .collect(),
            ),
            language_relations: id_list(cat.language.iter().map(|(r, _)| *r).collect()),
            refinable_links: id_list(cat.refinable_links()),
            wildcard_links: id_list(cat.wildcard_links()),
            refinable_literals: id_list(cat.refinable_literals()),
        }
    }
}

/// One active row of a reference set (record relation), decoded by the relation's columns:
/// its effectiveTime, and the refset's own columns in order, node values as codes.
pub(crate) struct RefsetRow {
    pub effective_time: Option<i64>,
    pub names: Vec<String>,
    pub values: Vec<Value>,
}

impl Edition {
    /// A concept's items that have a use, as (use code, text, language) in item id order:
    /// what `$lookup` lists again with `compatibility.typedDesignationsInLookup`.
    pub(crate) fn typed_designations(
        &self,
        code: &str,
    ) -> Result<Vec<(String, String, Option<String>)>> {
        let mut q = self
            .db
            .prepare_cached(self.sql(
                "SELECT u.code,i.text,i.language FROM concept c \
                 JOIN item i ON i.concept_id=c.id \
                 JOIN item_use u ON u.use_id=i.use_id \
                 WHERE c.cs_id={cs} AND c.code=?1 ORDER BY i.id",
            ))
            .map_err(err)?;
        q.query_map(params![code], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
            .map_err(err)?
            .collect::<rusqlite::Result<_>>()
            .map_err(err)
    }
    /// The code of the item use whose items are a property (`item_use.as_property`).
    pub(crate) fn reported_use_code(&self) -> Option<&str> {
        self.config.reported_use.as_ref().map(|(c, _)| c.as_str())
    }
    /// An identifier value for a probe (lists through `rarray` or `json_each` included): text,
    /// as every identifier value is (`identifier-text`: the column is declared TEXT).
    pub(crate) fn identifier_value(&self, v: &str) -> rusqlite::types::Value {
        rusqlite::types::Value::Text(v.to_owned())
    }
    /// The format of the file, as named in logs.
    pub fn format_name(&self) -> &'static str {
        FORMAT
    }
    pub(crate) fn catalog(&self) -> &Catalog {
        &self.t1.catalog
    }
    /// Whether a property of the file states a concept's status or abstractness: a `status`
    /// literal, or a `reading` row (3.1.1) computed from `conceptStatus`. Reads that leave
    /// properties out decline such files.
    pub(crate) fn status_from_properties(&self) -> bool {
        status_from_properties(&self.t1.catalog, &self.props)
    }
    /// The file's `filter` rows.
    pub(crate) fn filter_rows(&self) -> &super::filter_rows::FilterRows {
        &self.config.filter_rows
    }
    /// The served system's `cs_id`.
    pub(crate) fn cs(&self) -> i64 {
        self.t1.cs
    }
    /// The statement with `{cs}` replaced by the served system's `cs_id` (bound on every
    /// concept-by-code read, so the `(cs_id, code)` index is used without statistics).
    pub(crate) fn sql(&self, sql: &'static str) -> &'static str {
        interned(sql, self.cs())
    }
    /// `sql` for a statement built at run time.
    pub(crate) fn sql_owned(&self, sql: String) -> String {
        sql.replace("{cs}", &self.cs().to_string())
    }

    /// The link properties a lookup does not read, as a SQL list: the closure sources and the
    /// link rows with `lookup = 'never'`.
    pub(crate) fn hidden_link_list(&self) -> &str {
        &self.t1.lists.hidden_links
    }
    /// Each language relation's id and its reference set's code.
    pub(crate) fn language_refsets(&self) -> &[(i64, String)] {
        &self.t1.language_refsets
    }
    /// Whether the served system may have an item in a language of primary subtag `primary`
    /// (lower case): false only when meta `languages` lists every item language and none of
    /// them has it.
    pub(crate) fn may_have_items_in(&self, primary: &str) -> bool {
        self.t1
            .item_languages
            .as_ref()
            .is_none_or(|have| have.iter().any(|l| l == primary))
    }
    /// The language relations (role `language`) as a SQL list.
    pub(crate) fn language_relation_list(&self) -> &str {
        &self.t1.lists.language_relations
    }
    /// The link properties ECL refines by, as a SQL list (for `IN (...)`).
    pub(crate) fn refinable_link_list(&self) -> &str {
        &self.t1.lists.refinable_links
    }
    /// The link properties an ECL wildcard attribute names (`Catalog::wildcard_links`), as a
    /// SQL list.
    pub(crate) fn wildcard_link_list(&self) -> &str {
        &self.t1.lists.wildcard_links
    }
    /// The literal properties ECL refines by, as a SQL list.
    pub(crate) fn refinable_literal_list(&self) -> &str {
        &self.t1.lists.refinable_literals
    }
    /// The concepts in a reference set (or, in LOINC, an answer list): the relation's member
    /// set (kind 7 keyed by the relation; rows about items count for their concept), else the
    /// targets of the ordered list property.
    pub(crate) fn refset_members(&self, refset: Id) -> Result<Set> {
        let cat = self.catalog();
        if let Some(rel) = cat.relations.get(&refset) {
            return self.posting_key(7, *rel, &0, 0);
        }
        let Some(list) = cat.list else {
            return Ok(Set::new());
        };
        let mut stmt = self
            .db
            .prepare_cached(
                "SELECT target_id FROM link WHERE subject_id=+?1 AND property_id=+?2 AND active=1",
            )
            .map_err(err)?;
        stmt.query_map(params![refset, list], |r| r.get::<_, Id>(0))
            .map_err(err)?
            .collect::<rusqlite::Result<Set>>()
            .map_err(err)
    }
    /// Whether the concept is a reference set (or a LOINC answer list) with members.
    pub(crate) fn is_refset_id(&self, refset: Id) -> Result<bool> {
        let cat = self.catalog();
        if let Some(rel) = cat.relations.get(&refset) {
            return self
                .db
                .query_row(
                    "SELECT EXISTS(SELECT 1 FROM ix_set WHERE kind=7 AND property_id=+? AND value=0 AND value_kind=0)",
                    [rel],
                    |r| r.get(0),
                )
                .map_err(err);
        }
        Ok(match cat.list {
            Some(list) => self
                .db
                .query_row(
                    "SELECT EXISTS(SELECT 1 FROM link WHERE subject_id=+? AND property_id=+? AND active=1)",
                    params![refset, list],
                    |r| r.get(0),
                )
                .map_err(err)?,
            None => false,
        })
    }
    /// The codes of the reference sets with members, sorted as text
    /// (sqlite-v2/store.js refsetIds, the `?fhir_vs=refset` list of snomed.js).
    pub(crate) fn refset_codes(&self) -> Result<Vec<String>> {
        let cat = self.catalog();
        let by_relation: HashMap<i64, Id> = cat.relations.iter().map(|(c, r)| (*r, *c)).collect();
        let mut stmt = self
            .db
            .prepare_cached("SELECT DISTINCT property_id FROM ix_set WHERE kind=7")
            .map_err(err)?;
        let mut ids: Vec<Id> = stmt
            .query_map([], |r| r.get::<_, i64>(0))
            .map_err(err)?
            .collect::<rusqlite::Result<Vec<_>>>()
            .map_err(err)?
            .into_iter()
            .filter_map(|p| by_relation.get(&p).copied())
            .collect();
        // Language reference sets (role='language') store their rows in `record` (on items)
        // rather than in `ix_set` kind=7, yet `?fhir_vs=refset` includes them (cs-snomed.js
        // refSetIndex).
        for &(rel_id, concept_id) in &cat.language {
            let has_rows: bool = self
                .db
                .query_row(
                    "SELECT EXISTS(SELECT 1 FROM record WHERE relation_id=?1)",
                    [rel_id],
                    |r| r.get(0),
                )
                .map_err(err)?;
            if has_rows {
                ids.push(concept_id);
            }
        }
        // Module dependency reference set (900000000000534007): the sct-v2 importer stores
        // its rows in meta `moduleDependencies` rather than `record`.
        let has_module_deps: bool = self
            .db
            .query_row(
                "SELECT value FROM meta WHERE key='moduleDependencies'",
                [],
                |r| r.get::<_, String>(0),
            )
            .optional()
            .map_err(err)?
            .and_then(|raw| serde_json::from_str::<Vec<Value>>(&raw).ok())
            .is_some_and(|rows| !rows.is_empty());
        if has_module_deps && let Some(id) = self.plain_id("900000000000534007")? {
            ids.push(id);
        }
        let mut codes = self.codes_of(&ids)?;
        codes.sort();
        codes.dedup();
        Ok(codes)
    }
    /// Every concept that is a member of some reference set (ECL `^ *`).
    pub(crate) fn all_refset_members(&self) -> Result<Set> {
        let mut out = Vec::new();
        let mut stmt = self
            .db
            .prepare_cached("SELECT data FROM ix_set WHERE kind=7")
            .map_err(err)?;
        let mut rows = stmt.query([]).map_err(err)?;
        while let Some(r) = rows.next().map_err(err)? {
            bitmap::checked_ranges_bounded(
                r.get_ref(0)
                    .map_err(err)?
                    .as_blob()
                    .map_err(EditionError::storage)?,
                self.total as Id,
                || Ok(()),
                |lo, hi| out.extend(lo..=hi),
            )?;
        }
        Ok(Set::from_iter(out))
    }

    /// The active rows of a reference set, optionally of one concept, decoded. `target`: only the rows whose target column is that node.
    pub(crate) fn refset_rows(
        &self,
        refset: Id,
        concept: Option<Id>,
        target: Option<Id>,
    ) -> Result<Vec<RefsetRow>> {
        let cat = self.catalog();
        let Some(rel) = cat.relations.get(&refset).and_then(|r| cat.by_id.get(r)) else {
            return Ok(vec![]);
        };
        let on_items = rel.role.as_deref() != Some("language")
            && matches!(rel.subject_kind.as_deref(), Some("item" | "both"));
        let hi = self.total as Id;
        let mut raw: Vec<(Id, Option<Id>, Option<String>)> = vec![];
        let mut read = |sql: &str, args: &[&dyn rusqlite::ToSql]| -> Result<()> {
            let mut stmt = self.db.prepare_cached(sql).map_err(err)?;
            let mut rows = stmt.query(args).map_err(err)?;
            while let Some(r) = rows.next().map_err(err)? {
                raw.push((
                    r.get(0).map_err(err)?,
                    r.get(1).map_err(err)?,
                    r.get(2).map_err(err)?,
                ));
            }
            Ok(())
        };
        match (concept, target) {
            (Some(c), _) => {
                read(
                    "SELECT subject_id,target_id,fields FROM record WHERE relation_id=+?1 AND subject_id=+?2 AND active=1 ORDER BY seq",
                    &[&rel.id, &c],
                )?;
                if on_items {
                    read(
                        "SELECT i.concept_id,r.target_id,r.fields FROM item i JOIN record r ON r.relation_id=+?1 AND r.subject_id=i.id WHERE i.concept_id=+?2 AND r.active=1 ORDER BY i.id,r.seq",
                        &[&rel.id, &c],
                    )?;
                }
            }
            (None, Some(t)) => {
                read(
                    "SELECT subject_id,target_id,fields FROM record WHERE relation_id=?1 AND active=1 AND subject_id<=?2 AND target_id=?3 ORDER BY subject_id,seq",
                    &[&rel.id, &hi, &t],
                )?;
                if on_items {
                    read(
                        "SELECT i.concept_id,r.target_id,r.fields FROM record r JOIN item i ON i.id=r.subject_id WHERE r.relation_id=?1 AND r.active=1 AND r.subject_id>?2 AND r.target_id=?3 ORDER BY i.concept_id,r.subject_id,r.seq",
                        &[&rel.id, &hi, &t],
                    )?;
                }
            }
            (None, None) => {
                read(
                    "SELECT subject_id,target_id,fields FROM record WHERE relation_id=?1 AND active=1 AND subject_id<=?2 ORDER BY subject_id,seq",
                    &[&rel.id, &hi],
                )?;
                if on_items {
                    read(
                        "SELECT i.concept_id,r.target_id,r.fields FROM record r JOIN item i ON i.id=r.subject_id WHERE r.relation_id=?1 AND r.active=1 AND r.subject_id>?2 ORDER BY i.concept_id,r.subject_id,r.seq",
                        &[&rel.id, &hi],
                    )?;
                }
            }
        }
        let has_target = rel.fields.iter().any(|f| f.target);
        let mut decoded = Vec::with_capacity(raw.len());
        let mut nodes = Vec::new();
        for (_subject, target, fields) in raw {
            let mut rest: Vec<Value> = match fields {
                Some(f) => serde_json::from_str(&f).map_err(EditionError::storage)?,
                None => vec![],
            };
            let tail = if target.is_none() && has_target {
                rest.pop()
            } else {
                None
            };
            let mut it = rest.into_iter();
            let mut tail = tail;
            let mut row = RefsetRow {
                effective_time: None,
                names: vec![],
                values: vec![],
            };
            for f in &rel.fields {
                let (v, node) = if f.target {
                    match target {
                        Some(t) => (Value::from(t), true),
                        None => (tail.take().unwrap_or(Value::Null), false),
                    }
                } else {
                    let v = it.next().unwrap_or(Value::Null);
                    let node = matches!(f.ty.as_str(), "c" | "n") && v.is_number();
                    (v, node)
                };
                if f.name == "effectiveTime" && f.ty == "t" {
                    row.effective_time = v.as_i64();
                } else if f.name == "moduleId" && !f.target {
                } else {
                    if node && let Some(n) = v.as_u64() {
                        nodes.push(n as Id);
                    }
                    row.names.push(f.name.clone());
                    // node ids are resolved to codes below; mark them
                    row.values.push(if node {
                        serde_json::json!({ "$node": v })
                    } else {
                        v
                    });
                }
            }
            decoded.push(row);
        }
        let codes = self.node_codes(&nodes)?;
        for row in &mut decoded {
            for v in &mut row.values {
                if let Some(n) = v.get("$node").and_then(Value::as_u64) {
                    *v = codes
                        .get(&(n as Id))
                        .cloned()
                        .map_or(Value::from(""), Value::from);
                } else if v.is_null() {
                    *v = Value::from("");
                } else if !v.is_string() {
                    *v = Value::from(v.to_string());
                }
            }
        }
        Ok(decoded)
    }
    /// node id -> code (a concept's code, an item's external id)
    pub(crate) fn node_codes(&self, ids: &[Id]) -> Result<HashMap<Id, String>> {
        let mut out = HashMap::new();
        for chunk in ids.chunks(20000) {
            let keys = sql_array(chunk.iter().copied());
            for sql in [
                "SELECT id,code FROM concept WHERE id IN rarray(?)",
                "SELECT id,CAST(external_id AS TEXT) FROM item WHERE id IN rarray(?) AND external_id IS NOT NULL",
            ] {
                let mut stmt = self.db.prepare_cached(sql).map_err(err)?;
                let mut rows = stmt.query([&keys]).map_err(err)?;
                while let Some(r) = rows.next().map_err(err)? {
                    out.insert(r.get(0).map_err(err)?, r.get(1).map_err(err)?);
                }
            }
        }
        Ok(out)
    }

    /// A stored per-id array (`ix_order`, 1,024 little-endian u32 per block), entries
    /// offset..offset+len; bounded reads of the blocks that hold them.
    pub(crate) fn order_blocks(&self, name: &str, offset: usize, len: usize) -> Result<Vec<Id>> {
        if len == 0 {
            return Ok(vec![]);
        }
        let _traced = crate::trace::span(crate::trace::Kind::Rows, Some(&self.system), || {
            format!(
                "read stored order '{name}' [{offset}, {})",
                offset.saturating_add(len)
            )
        });
        let end = offset
            .checked_add(len)
            .ok_or_else(|| EditionError::storage("Order span exceeds edition"))?;
        let mut stmt = self
            .db
            .prepare_cached(
                "SELECT block,data FROM ix_order WHERE name=+? AND block BETWEEN +? AND +? ORDER BY block",
            )
            .map_err(err)?;
        let mut rows = stmt
            .query(params![name, offset / 1024, (end - 1) / 1024])
            .map_err(err)?;
        let mut ids = Vec::with_capacity(len.min(self.total.saturating_add(1)).min(65_536));
        while let Some(r) = rows.next().map_err(err)? {
            let start = r
                .get::<_, usize>(0)
                .map_err(err)?
                .checked_mul(1024)
                .ok_or_else(|| EditionError::storage("Invalid ix_order block index"))?;
            let bytes = r
                .get_ref(1)
                .map_err(err)?
                .as_blob()
                .map_err(EditionError::storage)?;
            let lo = offset.saturating_sub(start);
            let hi = end.saturating_sub(start).min(bytes.len() / 4);
            if lo < hi {
                for chunk in bytes
                    .get(4 * lo..4 * hi)
                    .ok_or_else(|| EditionError::storage("Invalid ix_order block length"))?
                    .as_chunks::<4>()
                    .0
                {
                    ids.push(Id::from_le_bytes(*chunk));
                }
            }
        }
        Ok(ids)
    }
    /// The number of entries of a stored order, or None when the file has none of that name.
    pub(super) fn order_length(db: &Connection, name: &str) -> Result<Option<usize>> {
        db.query_row(
            "SELECT block*1024+length(data)/4 FROM ix_order WHERE name=? ORDER BY block DESC LIMIT 1",
            [name],
            |r| r.get::<_, usize>(0),
        )
        .optional()
        .map_err(err)
    }
}

// Immutable input to the reader, extracted once from an authenticated file.
// Preserve raw reading rules: both cached and native opens build the same Config.
#[derive(serde::Serialize, serde::Deserialize)]
struct Opening {
    cs: i64,
    system: String,
    version: String,
    name: String,
    title: Option<String>,
    total: usize,
    active: usize,
    resource: Option<String>,
    default_language: Option<String>,
    meta: HashMap<String, String>,
    catalog: Catalog,
    filter_rows: super::filter_rows::FilterRows,
    walk: Option<usize>,
    active_order: bool,
    map_pairs: Vec<(String, Option<i64>)>,
    alias_resolves: bool,
    as_written: bool,
    item_uses: Vec<UseRow>,
    value_labels: HashMap<String, Vec<(String, String)>>,
    language_refsets: Vec<(i64, String)>,
}
type UseRow = (String, Option<String>, Option<String>, Option<i64>);

impl Edition {
    fn opening(db: &Connection, path: &std::path::Path) -> Result<Opening> {
        use super::reading::Reading;
        let at = |m: String| EditionError::Storage(format!("{}: {m}", path.display()));
        type Row = (
            i64,
            String,
            String,
            Option<String>,
            Option<String>,
            usize,
            usize,
            Option<String>,
            Option<String>,
        );
        let served: Vec<Row> = db
            .prepare("SELECT cs_id,uri,version,name,title,concept_count,active_count,resource,default_language FROM code_system WHERE served=1")
            .map_err(err)?
            .query_map([], |r| {
                Ok((
                    r.get(0)?,
                    r.get(1)?,
                    r.get(2)?,
                    r.get(3)?,
                    r.get(4)?,
                    r.get(5)?,
                    r.get(6)?,
                    r.get(7)?,
                    r.get(8)?,
                ))
            })
            .map_err(err)?
            .collect::<rusqlite::Result<_>>()
            .map_err(err)?;
        let [(cs, system, version, name, title, total, active, resource, default_language)] =
            <[Row; 1]>::try_from(served).map_err(|rows| {
                at(format!(
                    "expected one code_system row with served = 1, found {}",
                    rows.len()
                ))
            })?;
        // (shown as stored: the importer writes the name to show)
        let name = name.unwrap_or_else(|| system.clone());
        let meta: HashMap<String, String> = db
            .prepare("SELECT key,value FROM meta WHERE key NOT LIKE 'provenance.%'")
            .map_err(err)?
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
            .map_err(err)?
            .collect::<rusqlite::Result<_>>()
            .map_err(err)?;
        let reading = Reading::read(&meta).map_err(at)?;
        super::file_facts::check_id_ranges(&db, total as u64, active as u64).map_err(at)?;
        let catalog = Catalog::load(&db, cs, path)?;
        let grammar = reading.grammar;
        let filter_rows =
            super::filter_rows::FilterRows::load(&db, &catalog, grammar.is_some(), path)?;
        // the stored walk (ix_order `walk`) where the file has one
        let walk = match meta.get("ix.ix_order.walk.reached") {
            Some(v) => Some(
                v.parse::<usize>()
                    .map_err(|_| at(format!("ix.ix_order.walk.reached = {v}")))?,
            ),
            None => Self::order_length(&db, "walk")?,
        };
        let active_order = Self::order_length(&db, "active")?.is_some();
        // (a property whose only rows are maps is no filter or lookup property of its own)
        let map_pairs: Vec<(String, Option<i64>)> = db
            .prepare("SELECT DISTINCT system,property_id FROM mapping")
            .map_err(err)?
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
            .map_err(err)?
            .collect::<rusqlite::Result<_>>()
            .map_err(err)?;
        let exists =
            |sql: &str| -> Result<bool> { db.query_row(sql, [], |r| r.get(0)).map_err(err) };
        // (`resolves>0` names the partial index identifier_code: a probe, not a scan of every
        // identifier row, of which an RxNorm atom-relationship build has millions)
        let (alias_resolves, as_written) = (
            exists("SELECT EXISTS(SELECT 1 FROM identifier WHERE resolves>0 AND resolves=1)")?,
            exists("SELECT EXISTS(SELECT 1 FROM identifier WHERE resolves>0 AND resolves=2)")?,
        );
        let item_uses: Vec<UseRow> = db
            .prepare(
                "SELECT code,role,as_property,language_display_rank FROM item_use ORDER BY use_id",
            )
            .map_err(|e| at(format!("item_use ({e})")))?
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))
            .map_err(err)?
            .collect::<rusqlite::Result<_>>()
            .map_err(err)?;
        // the displays the file gives literal values (LOINC CLASSTYPE), as the JS reader
        // reads them (store.js valueLabels)
        let mut value_labels: HashMap<String, Vec<(String, String)>> = HashMap::new();
        let mut stmt = db
            .prepare("SELECT p.code,CAST(v.value AS TEXT),v.display FROM value_label v JOIN property p ON p.id=v.property_id ORDER BY p.code,v.value")
            .map_err(err)?;
        let mut rows = stmt.query([]).map_err(err)?;
        while let Some(r) = rows.next().map_err(err)? {
            value_labels
                .entry(r.get(0).map_err(err)?)
                .or_default()
                .push((r.get(1).map_err(err)?, r.get(2).map_err(err)?));
        }
        drop(rows);
        drop(stmt);
        let mut language_refsets = Vec::with_capacity(catalog.language.len());
        for (relation, concept) in &catalog.language {
            if let Some(code) = db
                .query_row("SELECT code FROM concept WHERE id=?", [concept], |r| {
                    r.get::<_, String>(0)
                })
                .optional()
                .map_err(err)?
            {
                language_refsets.push((*relation, code));
            }
        }

        Ok(Opening {
            cs,
            system,
            version,
            name,
            title,
            total,
            active,
            resource,
            default_language,
            meta,
            catalog,
            filter_rows,
            walk,
            active_order,
            map_pairs,
            alias_resolves,
            as_written,
            item_uses,
            value_labels,
            language_refsets,
        })
    }
    pub(super) fn open_t1(db: Connection, path: &std::path::Path) -> Result<Self> {
        let data = Self::opening(&db, path)?;
        Self::attach(db, &Self::template(data, path)?)
    }
    /// For a trusted builder. Validate through the native reader before export.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn prepare_open(path: &std::path::Path) -> Result<Vec<u8>> {
        let e = Self::open(path)?;
        let urls = e.stored_value_set_urls()?;
        let data = Self::opening(&e.db, path)?;
        let mut value = serde_json::to_value((data, urls)).map_err(EditionError::storage)?;
        value.sort_all_objects();
        serde_json::to_vec(&value).map_err(EditionError::storage)
    }
    pub(crate) fn prepared_template(
        bytes: &[u8],
        path: &std::path::Path,
    ) -> Result<(super::EditionTemplate, Vec<String>)> {
        let (data, urls) = serde_json::from_slice(bytes).map_err(EditionError::storage)?;
        Ok((Self::template(data, path)?, urls))
    }
    fn template(input: Opening, path: &std::path::Path) -> Result<super::EditionTemplate> {
        let Opening {
            cs,
            system,
            version,
            name,
            title,
            total,
            active,
            resource,
            default_language,
            meta,
            catalog,
            filter_rows,
            walk,
            active_order,
            map_pairs,
            alias_resolves,
            as_written,
            item_uses,
            value_labels,
            language_refsets,
        } = input;
        use super::reading::{ConceptWord, Grammar, Meaning, Reading};
        use super::{Config, ImplicitMaps, LookupName};
        let at = |m: String| EditionError::Storage(format!("{}: {m}", path.display()));
        let facts =
            super::file_facts::FileFacts::read(&meta, path).map_err(EditionError::Storage)?;
        let reading = Reading::read(&meta).map_err(at)?;
        // (orders of concepts this server implements: 4.3 allows more words than any file
        // uses; a file asking for another is refused, not read in some other order)
        if !matches!(
            reading.order.expansion.as_slice(),
            [ConceptWord::Id] | [ConceptWord::Stored]
        ) {
            return Err(at(format!(
                "meta order.expansion {:?}: an order this server does not implement (it implements [\"id\"] and [\"stored\"])",
                reading.order.expansion
            )));
        }
        let search_tie_break = super::order::search_ties(&reading.order.search_ties).map_err(at)?;
        let grammar = reading.grammar;
        // the stored word index (it holds the names of `search.names`)
        let word_index = facts
            .word_index(&meta, reading.search.as_ref())
            .map(|skip| super::search::WordSource::Format1 { skip });
        let props = catalog.props();
        if alias_resolves && as_written {
            return Err(at(
                "identifiers that resolve as aliases (1) and as codes of their own (2) in one file are not supported by this server yet".into(),
            ));
        }
        let resource: Value = resource
            .as_deref()
            .map(serde_json::from_str)
            .transpose()
            .map_err(|e| at(format!("code_system.resource: {e}")))?
            .unwrap_or(Value::Null);
        // the identifier scheme that states how aliases read (3.1 `alias_*`; at most one)
        let mut aliased: Vec<&Prop> = catalog
            .by_id
            .values()
            .filter(|p| {
                p.alias_parameter.is_some()
                    || p.alias_extension.is_some()
                    || !p.alias_literals.is_empty()
            })
            .collect();
        if aliased.len() > 1 || aliased.iter().any(|p| p.shape != Shape::Identifier) {
            return Err(at(
                "alias columns on more than one row, or on a row that is no identifier scheme"
                    .into(),
            ));
        }
        let alias_row = aliased.pop();
        // the literal values of each meaning of `conceptStatus` (5.1)
        let status_values = |meaning: Meaning| -> Result<Vec<(i64, String)>> {
            reading
                .values_meaning(meaning)
                .into_iter()
                .map(|(property, value)| match catalog.get(property) {
                    Some(p) if p.shape == Shape::Literal => Ok((p.id, value.to_owned())),
                    _ => Err(at(format!(
                        "meta conceptStatus names {property}, not a literal property"
                    ))),
                })
                .collect()
        };
        let unlisted = status_values(Meaning::Unlisted)?;
        let deprecated = status_values(Meaning::Deprecated)?;
        let not_selectable = status_values(Meaning::NotSelectable)?;
        for e in &reading.compatibility.status_readings_ignored {
            if !reading
                .concept_status
                .iter()
                .any(|s| s.property == e.property)
            {
                return Err(at(format!(
                    "compatibility.statusReadingsIgnored names {}, which conceptStatus does not",
                    e.property
                )));
            }
        }
        for p in reading.compatibility.missing_value_filters_as.keys() {
            if !catalog.get(p).is_some_and(|r| r.shape == Shape::Literal) {
                return Err(at(format!(
                    "compatibility.missingValueFiltersAs names {p}, not a literal property"
                )));
            }
        }
        for r in &reading.compatibility.lookup_rank_when_concept_has {
            if catalog.get(&r.property).is_none() || catalog.get(&r.when).is_none() {
                return Err(at(format!(
                    "compatibility.lookupRankWhenConceptHas names {} or {}, not properties of the catalog",
                    r.property, r.when
                )));
            }
        }
        // meta displayContexts (FORMAT-COMPAT.md, the JS engine's store.displayRefsets)
        let display_contexts: Value = meta
            .get("displayContexts")
            .map(|v| serde_json::from_str(v))
            .transpose()
            .map_err(|e| at(format!("meta displayContexts: {e}")))?
            .unwrap_or(Value::Null);
        if let Some((code, role, ..)) = item_uses.iter().find(|(_, r, ..)| {
            r.as_deref()
                .is_some_and(|r| !matches!(r, "fsn" | "synonym" | "display"))
        }) {
            return Err(at(format!(
                "item use {code} has role {role:?} (fsn, synonym or display)"
            )));
        }
        let mut reported_uses = vec![];
        for (code, _, as_property, _) in &item_uses {
            if let Some(name) = as_property {
                match catalog.get(name) {
                    Some(p) if p.shape == Shape::ItemUse => {
                        reported_uses.push((code.clone(), p.name().to_owned()))
                    }
                    _ => {
                        return Err(at(format!(
                            "item use {code}: as_property {name} is no item-use property"
                        )));
                    }
                }
            }
        }
        if reported_uses.len() > 1 {
            return Err(at(
                "more than one item use reported as a property (this server reads one)".into(),
            ));
        }
        let mut ranked_uses: Vec<(i64, String)> = item_uses
            .iter()
            .filter_map(|(c, _, _, r)| Some(((*r)?, c.clone())))
            .collect();
        ranked_uses.sort();
        // the rows an expansion lists and declares (5.4.3)
        let mut listed: Vec<&Prop> = catalog
            .by_id
            .values()
            .filter(|p| p.expansion_rank.is_some() && p.expansion != Expansion::Never)
            .collect();
        listed.sort_by_key(|p| (p.expansion_rank, p.id));
        let property_uris: HashMap<String, String> =
            if reading.compatibility.expansion_declares_properties {
                catalog
                    .by_id
                    .values()
                    .filter(|p| p.expansion != Expansion::Never && !p.internal)
                    .filter_map(|p| Some((p.name().to_owned(), p.uri.clone()?)))
                    .collect()
            } else {
                HashMap::new()
            };
        let mut expansion_properties: Vec<String> = catalog
            .by_id
            .values()
            .filter(|p| p.expansion == Expansion::Always)
            .map(|p| p.code.clone())
            .collect();
        expansion_properties.sort();
        let lookup_copyright = if reading.compatibility.lookup_lists_copyright {
            Some(
                resource["copyright"]
                    .as_str()
                    .ok_or_else(|| {
                        at("compatibility.lookupListsCopyright without code_system.resource.copyright".into())
                    })?
                    .to_owned(),
            )
        } else {
            None
        };
        let search_names = reading
            .search
            .as_ref()
            .map(|search| super::search::SearchNames {
                display: search
                    .names
                    .display
                    .as_deref()
                    .map(crate::text_search::primary),
                items: match &search.names.word_names(false).items {
                    None => " AND 0".to_owned(),
                    Some(items) => super::file_facts::item_conditions(items),
                },
                language: search
                    .names
                    .items
                    .as_ref()
                    .and_then(|i| i.language.as_deref())
                    .map(crate::text_search::primary),
            });
        let stored = reading.order.expansion == [ConceptWord::Stored];
        let mut config = Config {
            aliases: alias_resolves || as_written,
            alias_as_written: as_written,
            expansion_properties,
            catalog_id: resource["id"].as_str().map(str::to_owned),
            resource_name: resource["name"].as_str().map(str::to_owned),
            resource_extension: resource.get("extension").filter(|x| x.is_array()).cloned(),
            alias_property: alias_row.and_then(|p| p.alias_parameter.clone()),
            alias_extension: alias_row.and_then(|p| p.alias_extension.clone()),
            alias_literals: alias_row
                .map(|p| p.alias_literals.clone())
                .unwrap_or_default(),
            postcoordination: grammar == Some(Grammar::Icd11),
            open_grammar: grammar == Some(Grammar::Icd11),
            cpt_grammar: grammar == Some(Grammar::Cpt),
            snomed_grammar: grammar == Some(Grammar::Snomed),
            narrowed_designation_read: reading.compatibility.display_designation
                == super::reading::DisplayDesignation::Always,
            module_dependencies: meta
                .get("moduleDependencies")
                .and_then(|v| serde_json::from_str(v).ok())
                .unwrap_or_default(),
            display_relations: display_contexts["relations"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|r| match r {
                    Value::String(s) => Some(s.clone()),
                    Value::Number(n) => Some(n.to_string()),
                    _ => None,
                })
                .collect(),
            display_preferred: match &display_contexts["preferred"] {
                Value::String(s) => Some(s.clone()),
                Value::Number(n) => Some(n.to_string()),
                _ => None,
            },
            js_order: super::order::JsOrder {
                whole_walk: stored,
                code_text: stored,
                concept_rank: stored,
            },
            lookup_copyright,
            unlisted,
            deprecated,
            not_selectable,
            use_roles: item_uses
                .iter()
                .filter_map(|(c, r, ..)| Some((c.clone(), r.clone()?)))
                .collect(),
            language_display_uses: ranked_uses.into_iter().map(|(_, c)| c).collect(),
            reported_use: reported_uses.pop(),
            search_names,
            expansion_listed: (!listed.is_empty())
                .then(|| listed.iter().map(|p| p.name().to_owned()).collect()),
            property_uris,
            search_tie_break,
            filter_rows,
            hierarchy_is_tree: meta.get("ix.ix_set.hierarchyIsTree").and_then(|v| {
                match v.as_str() {
                    "true" => Some(true),
                    "false" => Some(false),
                    _ => None,
                }
            }),
            display_language: default_language.clone().unwrap_or_else(|| "en".to_owned()),
            link_order_sql: super::order::link_order_sql(&reading.order.links),
            literal_order_sql: super::order::literal_order_sql(&reading.order.literals),
            ..Default::default()
        };
        let mut map_properties: Vec<(String, String)> = map_pairs
            .iter()
            .filter_map(|(s, p)| Some((s.clone(), catalog.by_id.get(&(*p)?)?.name().to_owned())))
            .collect();
        map_properties.sort();
        map_properties.dedup();
        config.map_properties = map_properties;
        config.value_labels = value_labels;
        // the file's implicit concept maps (`implicitMaps`): every map it names, whether or
        // not the file has rows for it (sqlite-v2 provider.js findImplicitConceptMap)
        config.implicit_maps = reading
            .implicit_maps
            .base
            .as_ref()
            .map(|base| ImplicitMaps {
                base: base.clone(),
                maps: reading.implicit_maps.maps.clone(),
                used: reading.implicit_maps.used.clone(),
                within: reading.implicit_maps.within.clone(),
                through: reading.implicit_maps.through.clone(),
            });
        // `$lookup` reports the title where the file says so
        if reading.compatibility.lookup_name_is_title {
            // meta titles: the system's title per language
            let mut by_language: Vec<(String, String)> = meta
                .get("titles")
                .map(|v| {
                    serde_json::from_str::<HashMap<String, String>>(v)
                        .map_err(|e| at(format!("meta titles: {e}")))
                })
                .transpose()?
                .unwrap_or_default()
                .into_iter()
                .collect();
            by_language.sort();
            config.lookup_name = Some(LookupName {
                default: title.clone().unwrap_or_else(|| name.clone()),
                by_language,
            });
        } else if config.resource_name.is_some() {
            config.lookup_name = Some(LookupName {
                default: name.clone(),
                by_language: vec![],
            });
        }
        config.reading = reading;
        config.property_names =
            super::property_names::PropertyNames::new(&catalog, &props, &config);
        config.flat_rows_from_concepts = flat_rows_from_concepts(&catalog, &props, &config);
        config.display_rows_from_language_items = display_rows_from_language_items(&config);
        // meta languages: every language of the served system's items (the importer's
        // `SELECT language FROM item WHERE cs_id = 1 ... GROUP BY language`)
        let item_languages = meta
            .get("languages")
            .and_then(|v| serde_json::from_str::<Vec<String>>(v).ok())
            .map(|tags| {
                let mut primaries: Vec<String> = tags
                    .iter()
                    .map(|t| t.split('-').next().unwrap_or(t).to_ascii_lowercase())
                    .collect();
                primaries.sort();
                primaries.dedup();
                primaries
            });
        Ok(super::EditionTemplate {
            config: std::sync::Arc::new(config),
            word_index,
            system,
            version,
            name,
            total,
            active,
            walk,
            props: std::sync::Arc::new(props),
            t1: std::sync::Arc::new(super::T1 {
                cs,
                lists: Lists::new(&catalog),
                item_languages,
                language_refsets,
                catalog,
                active_order,
            }),
        })
    }
}

/// Small `tx-terminology/1` files for unit tests: the format's tables (as
/// `tx/importers/sqlite-v2/schema.sql`, without its secondary indexes), one served system with
/// concepts 1..=total (the first `active` active), meta format and the given meta keys,
/// and the identity walk.
/// Whether a property of the file states a concept's status or abstractness: a `status`
/// literal, or a `reading` row (3.1.1) computed from `conceptStatus`.
fn status_from_properties(catalog: &Catalog, props: &HashMap<String, (i64, String)>) -> bool {
    props.contains_key("status") || catalog.by_id.values().any(|p| p.shape == Shape::Reading)
}

/// Whether a flat expansion row (code, display and status; no designation, property,
/// language or nesting) is read from the `concept` row alone, with the value of the reported
/// status literal: no property states a status or abstractness (`status_from_properties`);
/// the status literal (role `status`), where reported, is a literal; every `conceptStatus`
/// reading but `inactive` (which `concept.active` carries) is a value of that literal, so a
/// row with one is seen by its status value; no code is read through an alias; no property
/// is listed on every row. The fast reads of such rows (`Edition::bulk_flat_expansion`,
/// `mapped_expansion_*`, `bulk_without_properties`) decline other files.
fn flat_rows_from_concepts(
    catalog: &Catalog,
    props: &HashMap<String, (i64, String)>,
    config: &super::Config,
) -> bool {
    let status = config.property_names.status.as_ref();
    !status_from_properties(catalog, props)
        && status.is_none_or(|(_, kind)| kind == "literal")
        && (config.deprecated.iter())
            .chain(&config.not_selectable)
            .all(|(pid, _)| status.is_some_and(|(s, _)| s == pid))
        && !config.aliases
        && config.expansion_properties.is_empty()
}

/// Whether a row that shows a display only, in display languages, can be read from the
/// file's items in those languages (`Edition::expansion_displays`) and give the display the
/// whole read gives: flat rows from concepts (`flat_rows_from_concepts`); no alias parameter;
/// designations kept as stored (`compatibility.displayDesignation` not `once`, no
/// `expansionKeepsRepeatedDesignations`); each designation's use its own
/// (`compatibility.designationUse` `source`: no stored item gains `preferredForLanguage`
/// from `preferred`); no status literal that is never reported (whose values the ordinary
/// read adds to an inactive row: `Edition::unreported_status`).
fn display_rows_from_language_items(config: &super::Config) -> bool {
    let compatibility = &config.reading.compatibility;
    config.flat_rows_from_concepts
        && config.alias_property.is_none()
        && compatibility.display_designation != super::reading::DisplayDesignation::Once
        && !compatibility.expansion_keeps_repeated_designations
        && compatibility.designation_use == super::reading::DesignationUse::Source
        && !config.property_names.status_row_never_reported
}

#[cfg(test)]
pub(crate) mod test_file {
    use rusqlite::{Connection, params};

    pub(crate) const DDL: &str = "PRAGMA user_version=1;
        CREATE TABLE code_system(cs_id INTEGER PRIMARY KEY,uri TEXT NOT NULL,version TEXT NOT NULL,
          name,title,description,release_date,content TEXT NOT NULL,case_sensitive,hierarchy_meaning,
          default_language,compositional,served INTEGER NOT NULL,concept_count INTEGER NOT NULL,
          active_count INTEGER NOT NULL,resource);
        CREATE TABLE meta(key TEXT PRIMARY KEY,value TEXT NOT NULL) WITHOUT ROWID;
        CREATE TABLE concept(id INTEGER PRIMARY KEY,cs_id INTEGER NOT NULL,code TEXT NOT NULL,
          active INTEGER NOT NULL,display TEXT);
        CREATE UNIQUE INDEX concept_code ON concept(cs_id,code);
        CREATE TABLE item(id INTEGER PRIMARY KEY,concept_id INTEGER NOT NULL,kind INTEGER NOT NULL,
          external_id,cs_id INTEGER NOT NULL,language,use_id,text TEXT NOT NULL,active INTEGER NOT NULL,
          preferred INTEGER NOT NULL DEFAULT 0,rank INTEGER);
        CREATE INDEX item_concept ON item(concept_id);
        CREATE TABLE item_use(use_id INTEGER PRIMARY KEY,system,code TEXT NOT NULL,display,role,
          as_property,language_display_rank);
        CREATE TABLE property(id INTEGER PRIMARY KEY,cs_id INTEGER NOT NULL,code TEXT NOT NULL,fhir_code,
          also_asked_as,uri,display,concept_id,shape TEXT NOT NULL,role,fhir_type,subject_kind,
          subsumption INTEGER NOT NULL DEFAULT 0,closure_from,refinable INTEGER NOT NULL DEFAULT 0,
          wildcard INTEGER NOT NULL DEFAULT 0,inverse_of,by_target INTEGER NOT NULL DEFAULT 0,
          by_subject INTEGER NOT NULL DEFAULT 0,ordered INTEGER NOT NULL DEFAULT 0,
          lookup TEXT NOT NULL DEFAULT 'default',expansion TEXT NOT NULL DEFAULT 'asked',lookup_rank,
          expansion_rank,true_value,presentation,value_system,internal INTEGER NOT NULL DEFAULT 0,
          alias_parameter,alias_extension,alias_literals,fields,
          UNIQUE(cs_id,code));
        CREATE TABLE filter(id INTEGER PRIMARY KEY,code,code_pattern,code_any_case INTEGER NOT NULL DEFAULT 0,
          description,operators TEXT NOT NULL,reads TEXT NOT NULL,allowed_values,value_prefix,
          value_case TEXT NOT NULL DEFAULT 'any',value_as_display INTEGER NOT NULL DEFAULT 0,where_literal,
          then_link);
        CREATE TABLE property_member(parent_id,child_id,PRIMARY KEY(parent_id,child_id)) WITHOUT ROWID;
        CREATE TABLE link(subject_id,property_id,group_id,target_id,active,seq,
          PRIMARY KEY(subject_id,property_id,group_id,target_id,active)) WITHOUT ROWID;
        CREATE TABLE literal(subject_id,property_id,group_id,value NOT NULL,active,seq,
          PRIMARY KEY(subject_id,property_id,group_id,value,active)) WITHOUT ROWID;
        CREATE TABLE identifier(property_id,value TEXT NOT NULL,subject_id,resolves INTEGER NOT NULL DEFAULT 0,
          PRIMARY KEY(property_id,value,subject_id)) WITHOUT ROWID;
        CREATE INDEX identifier_code ON identifier(value) WHERE resolves>0;
        CREATE TABLE record(relation_id,subject_id,seq,target_id,active,fields,
          PRIMARY KEY(relation_id,subject_id,seq)) WITHOUT ROWID;
        CREATE TABLE value_label(property_id,value,display,PRIMARY KEY(property_id,value)) WITHOUT ROWID;
        CREATE TABLE mapping(concept_id,property_id,system,version,code,display,relationship,
          PRIMARY KEY(concept_id,system,code)) WITHOUT ROWID;
        CREATE TABLE resource(type,id,url,version,json,PRIMARY KEY(type,id)) WITHOUT ROWID;
        CREATE TABLE node_extra(id INTEGER PRIMARY KEY,json TEXT NOT NULL);
        CREATE TABLE ix_set(kind,property_id,value_kind,value,card,data BLOB,
          PRIMARY KEY(kind,property_id,value,value_kind)) WITHOUT ROWID;
        CREATE TABLE ix_in(target_id,property_id,active,group_id,seq,subject_id,
          PRIMARY KEY(target_id,property_id,active,group_id,seq,subject_id)) WITHOUT ROWID;
        CREATE TABLE ix_by_subject(subject_id,property_id,value,
          PRIMARY KEY(subject_id,property_id,value)) WITHOUT ROWID;
        CREATE TABLE ix_order(name,block,data BLOB,PRIMARY KEY(name,block)) WITHOUT ROWID;
        CREATE TABLE ix_key(name,key,id,PRIMARY KEY(name,key,id)) WITHOUT ROWID;
        CREATE TABLE ix_word(lang TEXT NOT NULL,word TEXT NOT NULL,stem TEXT NOT NULL,ids BLOB NOT NULL,
          PRIMARY KEY(lang,word)) WITHOUT ROWID;
        CREATE VIRTUAL TABLE ix_text_display USING fts5(text,tokenize='trigram',content='');
        CREATE VIRTUAL TABLE ix_text_item USING fts5(text,tokenize='trigram',content='');";

    /// The file with `total` concepts coded by `code`; `meta`: (key, JSON value) of the
    /// FHIR reading (`order`, `search`, `grammar`, `compatibility`, ...). Without a `search`
    /// key the file gets the generic search (its designations as names).
    pub(crate) fn create(
        path: &std::path::Path,
        uri: &str,
        total: u32,
        active: u32,
        code: impl Fn(u32) -> String,
        display: impl Fn(u32) -> Option<String>,
        meta: &[(&str, &str)],
    ) -> Connection {
        let db = Connection::open(path).unwrap();
        db.execute_batch(DDL).unwrap();
        db.execute(
            "INSERT INTO code_system VALUES(1,?,'v','Test',NULL,NULL,NULL,'complete',1,'is-a','en',NULL,1,?,?,NULL)",
            params![uri, total, active],
        )
        .unwrap();
        db.execute("INSERT INTO meta VALUES('format',?)", [super::FORMAT])
            .unwrap();
        db.execute(
            "INSERT INTO meta VALUES('complete','true'),('requires','[\"identifier-text\",\"fhir-reading\"]')",
            [],
        )
        .unwrap();
        for (k, v) in meta {
            db.execute("INSERT INTO meta VALUES(?,?)", [k, v]).unwrap();
        }
        // the filter rows SNOMED CT's importer writes (7.1) for a file of the snomed grammar
        if meta
            .iter()
            .any(|(k, v)| *k == "grammar" && *v == "\"snomed\"")
        {
            let concept = r#"["=","is-a","descendent-of","child-of","generalizes","in","is-not-a","descendent-leaf"]"#;
            for (code, pattern, ops, reads, allowed) in [
                (Some("concept"), None, concept, "\"concept\"", None),
                (Some("code"), None, concept, "\"concept\"", None),
                (
                    Some("inactive"),
                    None,
                    r#"["="]"#,
                    "\"inactive\"",
                    Some(r#"["true","false"]"#),
                ),
                (
                    Some("display"),
                    None,
                    r#"["regex"]"#,
                    "\"designations\"",
                    None,
                ),
                (Some("constraint"), None, r#"["="]"#, "\"grammar\"", None),
                (Some("expressions"), None, r#"["="]"#, "\"grammar\"", None),
                (
                    None,
                    Some("^([0-9]{6,18})$"),
                    r#"["=","of"]"#,
                    "\"{1}\"",
                    None,
                ),
                (
                    None,
                    Some("^mapped:([0-9]{6,18})$"),
                    r#"["exists"]"#,
                    "\"{1}\"",
                    None,
                ),
            ] {
                db.execute(
                    "INSERT INTO filter(code,code_pattern,operators,reads,allowed_values) VALUES(?,?,?,?,?)",
                    params![code, pattern, ops, reads, allowed],
                )
                .unwrap();
            }
        }
        if !meta.iter().any(|(k, _)| *k == "search") {
            db.execute(
                "INSERT INTO meta VALUES('search','{\"names\":{\"items\":{\"designations\":true}}}')",
                [],
            )
            .unwrap();
        }
        let walk: Vec<u8> = (1..=total).flat_map(u32::to_le_bytes).collect();
        for (n, block) in walk.chunks(4096).enumerate() {
            db.execute("INSERT INTO ix_order VALUES('walk',?,?)", params![n, block])
                .unwrap();
        }
        for id in 1..=total {
            db.execute(
                "INSERT INTO concept VALUES(?,1,?,?,?)",
                params![id, code(id), id <= active, display(id)],
            )
            .unwrap();
        }
        db.execute(
            "INSERT INTO ix_text_display(rowid,text) SELECT id,display FROM concept WHERE display IS NOT NULL",
            [],
        )
        .unwrap();
        db
    }
    /// A `filter` row: name, operators (JSON list), what it reads (JSON).
    pub(crate) fn filter(db: &Connection, code: &str, operators: &str, reads: &str) {
        db.execute(
            "INSERT INTO filter(code,operators,reads) VALUES(?,?,?)",
            params![code, operators, reads],
        )
        .unwrap();
    }
    /// A word index of one language: (word, stem, Roaring ids) rows, and per-concept counts,
    /// with an English stemmer.
    pub(crate) fn words(db: &Connection, rows: &[(&str, &str, &[u8])], counts: Option<&[u8]>) {
        for (k, v) in [
            ("ix.ix_word.format", "text-match/1"),
            ("ix.ix_word.stemmers", r#"{"en":"natural:PorterStemmer"}"#),
        ] {
            db.execute("INSERT OR REPLACE INTO meta VALUES(?,?)", [k, v])
                .unwrap();
        }
        for (w, stem, ids) in rows {
            db.execute("INSERT INTO ix_word VALUES('en',?,?,?)", (w, stem, ids))
                .unwrap();
        }
        if let Some(c) = counts {
            db.execute("INSERT INTO ix_word VALUES('en','','',?)", [c])
                .unwrap();
        }
    }
    /// The meta of a SNOMED CT file (section 7.1), for tests of its grammar and search.
    pub(crate) const SNOMED: &[(&str, &str)] = &[
        ("grammar", "\"snomed\""),
        (
            "order",
            r#"{"expansion":["stored"],"searchTies":["code-number"],"links":["stored","property-id","group","code"],"literals":["property","value"]}"#,
        ),
        (
            "search",
            r#"{"names":{"items":{"active":true,"designations":true}},"candidates":{"active":true},"codeMatch":"number-prefix","codeHits":"first","nameScore":"as-written","shortlist":200,"supplementsChooseLanguage":false}"#,
        ),
        ("version", r#"{"match":"prefix","partial":"/version/"}"#),
        ("implicitValueSets", r#"[{"grammar":"fhir_vs"}]"#),
        (
            "compatibility",
            r#"{"generalizesLeavesOutFocus":true,"wholeSystemIncludeActiveOnly":true,"isAListsFocusFirst":true,"lookupOmitsTextDefinitions":true,"expansionDeclaresProperties":false,"expansionNeverNests":true}"#,
        ),
    ];
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// A CRoaring portable bitmap of the ids (one array container).
    fn bitmap(ids: &[u16]) -> Vec<u8> {
        let mut blob = Vec::new();
        blob.extend_from_slice(&12346u32.to_le_bytes());
        blob.extend_from_slice(&1u32.to_le_bytes());
        blob.extend_from_slice(&0u16.to_le_bytes());
        blob.extend_from_slice(&(ids.len() as u16 - 1).to_le_bytes());
        blob.extend_from_slice(&16u32.to_le_bytes());
        for id in ids {
            blob.extend_from_slice(&id.to_le_bytes());
        }
        blob
    }

    #[test]
    fn only_tx_terminology_1_with_user_version_1_is_read() {
        let dir = tempfile::tempdir().unwrap();
        for (n, (user_version, format, expected)) in [
            (1, Some("tx-terminology/1"), Ok(())),
            (0, Some("tx-terminology/1"), Err("user_version 0")),
            (1, Some("tx-terminology/2"), Err("format tx-terminology/2")),
            (5, None, Err("earlier sqlite-v2 schema (user_version 5)")),
            (0, None, Err("not a terminology file")),
        ]
        .into_iter()
        .enumerate()
        {
            let path = dir.path().join(format!("{n}.db"));
            let db = Connection::open(&path).unwrap();
            db.execute_batch(&format!("PRAGMA user_version={user_version}"))
                .unwrap();
            if let Some(f) = format {
                db.execute_batch("CREATE TABLE meta(key TEXT PRIMARY KEY,value TEXT)")
                    .unwrap();
                db.execute("INSERT INTO meta VALUES('format',?)", [f])
                    .unwrap();
            }
            match (detect(&db, &path), expected) {
                (Ok(()), Ok(())) => {}
                (Err(m), Err(says)) => assert!(m.contains(says), "{m}"),
                (got, want) => panic!("{user_version} {format:?}: {got:?} want {want:?}"),
            }
        }
    }

    /// A file without the marker of the revision, with a key or column of an earlier one, or
    /// with a value this server does not implement, is refused (section 1).
    #[test]
    fn files_of_earlier_revisions_and_unknown_values_are_refused() {
        let dir = tempfile::tempdir().unwrap();
        let make = |name: &str, meta: &[(&str, &str)]| {
            let path = dir.path().join(name);
            drop(test_file::create(
                &path,
                "http://example.org/x",
                1,
                1,
                |_| "a".into(),
                |_| None,
                meta,
            ));
            path
        };
        assert!(Edition::open(&make("ok.db", &[])).is_ok());
        let old = make("old.db", &[]);
        let db = Connection::open(&old).unwrap();
        db.execute(
            "UPDATE meta SET value='[\"identifier-text\"]' WHERE key='requires'",
            [],
        )
        .unwrap();
        drop(db);
        let e = Edition::open(&old).err().unwrap();
        assert!(e.contains("before the fhir-reading revision"), "{e}");
        for (name, meta, says) in [
            (
                "b.db",
                vec![("behaviour.grammar", "\"snomed\"")],
                "behaviour.grammar",
            ),
            ("l.db", vec![("linkOrder", "seq")], "linkOrder"),
            ("g.db", vec![("grammar", "\"hl7v2\"")], "grammar"),
            (
                "c.db",
                vec![("compatibility", r#"{"newHabit":true}"#)],
                "compatibility",
            ),
            (
                "o.db",
                vec![("order", r#"{"expansion":["code"]}"#)],
                "order.expansion",
            ),
        ] {
            let e = Edition::open(&make(name, &meta)).err().unwrap();
            assert!(e.contains(says), "{name}: {e}");
        }
        let col = make("col.db", &[]);
        let db = Connection::open(&col).unwrap();
        db.execute_batch("ALTER TABLE property ADD COLUMN filterable INTEGER")
            .unwrap();
        drop(db);
        let e = Edition::open(&col).err().unwrap();
        assert!(e.contains("filterable"), "{e}");
    }

    #[test]
    fn refset_codes_are_always_sorted_by_code() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("sct.db");
        let codes_by_id = ["300", "100", "200"];
        let db = test_file::create(
            &path,
            "http://snomed.info/sct",
            3,
            3,
            |id| codes_by_id[(id - 1) as usize].to_owned(),
            |id| Some(format!("Refset {id}")),
            &[],
        );
        for (pid, concept_id) in [(10i64, 1i64), (11, 2), (12, 3)] {
            db.execute(
                "INSERT INTO property(id,cs_id,code,concept_id,shape) VALUES(?,1,?,?,'record')",
                params![pid, format!("r{concept_id}"), concept_id],
            )
            .unwrap();
            db.execute(
                "INSERT INTO ix_set VALUES(7,?,0,0,1,?)",
                params![pid, bitmap(&[1])],
            )
            .unwrap();
        }
        drop(db);
        let mut ed = Edition::open(&path).unwrap();
        assert_eq!(ed.refset_codes().unwrap(), vec!["100", "200", "300"]);
        ed.parity.expansion_order = true;
        assert_eq!(ed.refset_codes().unwrap(), vec!["100", "200", "300"]);
    }

    /// Names and reporting come from the catalog's reading columns, for any system:
    /// `fhir_code`, `also_asked_as`, `true_value`, `lookup`, `expansion`, `internal`.
    #[test]
    fn names_and_reporting_come_from_the_catalog() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("names.db");
        let db = test_file::create(
            &path,
            "http://example.org/n",
            1,
            1,
            |_| "1".into(),
            |_| None,
            &[],
        );
        db.execute_batch(
            r#"INSERT INTO property(id,cs_id,code,shape,fhir_code,also_asked_as,true_value,lookup,expansion,role,internal) VALUES
               (1,1,'isa','link','parent',NULL,NULL,'default','asked',NULL,0),
               (2,1,'mod','link',NULL,'["module"]',NULL,'default','asked',NULL,0),
               (3,1,'def','link','sufficientlyDefined',NULL,'900','named','asked',NULL,0),
               (4,1,'SUPPRESS','literal',NULL,NULL,NULL,'never','never',NULL,0),
               (5,1,'STATUS','literal',NULL,NULL,NULL,'default','asked','status',0),
               (6,1,'x@y','link',NULL,NULL,NULL,'never','never',NULL,1);"#,
        )
        .unwrap();
        drop(db);
        let ed = Edition::open(&path).unwrap();
        let names = &ed.config.property_names;
        assert_eq!(names.reported("isa"), "parent");
        assert_eq!(names.reported("def"), "sufficientlyDefined");
        assert_eq!(names.true_value("def"), Some("900"));
        assert_eq!(
            names.lookup_aliases,
            [("module".to_owned(), "mod".to_owned())]
        );
        assert!(names.named_only.contains("sufficientlyDefined"));
        assert_eq!(names.filter_only, ["SUPPRESS", "x@y"]);
        assert_eq!(names.status_pid(), Some(5));
        drop(ed);
        let db = Connection::open(&path).unwrap();
        db.execute("UPDATE property SET lookup='hidden' WHERE id=4", [])
            .unwrap();
        drop(db);
        assert!(Edition::open(&path).err().unwrap().contains("lookup"));
    }

    /// `compatibility.lookupListsCopyright` lists the resource's copyright; without one the
    /// file is refused.
    #[test]
    fn lookup_copyright_is_the_resources() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("c.db");
        drop(test_file::create(
            &path,
            "http://example.org/c",
            1,
            1,
            |_| "a".into(),
            |_| None,
            &[("compatibility", r#"{"lookupListsCopyright":true}"#)],
        ));
        assert!(Edition::open(&path).err().unwrap().contains("copyright"));
        let db = rusqlite::Connection::open(&path).unwrap();
        db.execute(
            "UPDATE code_system SET resource='{\"copyright\":\"A notice\"}'",
            [],
        )
        .unwrap();
        drop(db);
        let ed = Edition::open(&path).unwrap();
        assert_eq!(ed.config.lookup_copyright.as_deref(), Some("A notice"));
    }

    /// VCL `of` and set-valued `in` are offered on a property a `filter` row reads with `in`
    /// or `of` (5.5.5), whatever the system.
    #[test]
    fn of_and_set_in_follow_the_filter_rows() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("ops.db");
        let db = test_file::create(
            &path,
            "http://example.org/ops",
            1,
            1,
            |_| "a".into(),
            |_| None,
            &[],
        );
        db.execute_batch(
            "INSERT INTO property(id,cs_id,code,shape) VALUES
               (1,1,'kind','literal'),(2,1,'listed','literal'),(3,1,'hidden','literal');",
        )
        .unwrap();
        test_file::filter(&db, "kind", r#"["="]"#, r#""kind""#);
        test_file::filter(&db, "listed", r#"["=","in"]"#, r#""listed""#);
        test_file::filter(&db, "navigated", r#"["=","of"]"#, r#""hidden""#);
        test_file::filter(&db, "vcl-only", r#"["of"]"#, r#""hidden""#);
        drop(db);
        let ed = Edition::open(&path).unwrap();
        assert!(!ed.understands_of("kind") && !ed.understands_set_in("kind"));
        assert!(ed.understands_of("listed") && ed.understands_set_in("listed"));
        assert!(!ed.understands_of("hidden"));
        // `of` offers VCL `of` and set-valued `in`, never a filter of its own
        assert!(ed.understands_of("navigated") && ed.understands_set_in("navigated"));
        assert!(ed.understands_of("vcl-only") && !ed.owns_filter("vcl-only"));
        for (p, op) in [("navigated", "in"), ("navigated", "of"), ("vcl-only", "=")] {
            assert!(
                ed.check_filters(&[json!({"property":p,"op":op,"value":"x"})])
                    .is_err(),
                "{p} {op}"
            );
        }
        assert!(
            ed.check_filters(&[json!({"property":"navigated","op":"=","value":"x"})])
                .is_ok()
        );
        assert!(
            ed.check_filters(&[json!({"property":"kind","op":"=","value":"x"})])
                .is_ok()
        );
        assert!(
            ed.check_filters(&[json!({"property":"kind","op":"in","value":"x"})])
                .is_err()
        );
        assert!(
            ed.check_filters(&[json!({"property":"hidden","op":"=","value":"x"})])
                .is_err()
        );
        assert!(
            ed.check_filters(&[json!({"property":"listed","op":"in","value":" , "})])
                .is_err()
        );
    }

    /// Rows of one filter name told apart by `value_prefix` (RxNorm `CUI:` and `AUI:`): each
    /// value is read by the row whose prefix it has, `in` the union, `not-in` its complement;
    /// an identifier row, or a union of identifier rows, read by `=` / `in` selects the
    /// subjects of the identifiers with the value; a filter row may read an internal row.
    #[test]
    fn prefixed_rows_and_identifier_reads() {
        let dir = tempfile::tempdir().unwrap();
        let build = |name: &str, extra: &str| {
            let path = dir.path().join(name);
            let db = test_file::create(
                &path,
                "http://example.org/drugs",
                6,
                6,
                |id| ["a", "b", "c", "d", "e", "f"][id as usize - 1].to_owned(),
                |_| None,
                &[],
            );
            db.execute_batch(
                "INSERT INTO property(id,cs_id,code,shape,internal,lookup,expansion) VALUES
                   (1,1,'rel','link',0,'default','asked'),
                   (2,1,'AUI:rel:x','identifier',1,'never','never'),
                   (3,1,'AUI:rel:y','identifier',1,'never','never'),
                   (4,1,'AUI:rel','union',1,'never','never'),
                   (5,1,'AUI:none','identifier',1,'never','never'),
                   (6,1,'scheme','identifier',0,'default','asked');
                 INSERT INTO property_member VALUES(4,2),(4,3);
                 INSERT INTO link VALUES(2,1,0,1,1,NULL);
                 INSERT INTO identifier(property_id,value,subject_id) VALUES
                   (2,'828',3),(3,'829',4),(3,'828',5),(6,'X1',6);
                 INSERT INTO filter(code,operators,reads,value_prefix) VALUES
                   ('rel','[\"=\",\"in\",\"not-in\"]','\"rel\"','CUI:'),
                   ('rel','[\"=\",\"in\",\"not-in\"]','\"AUI:rel\"','AUI:'),
                   ('none','[\"=\",\"in\"]','\"AUI:none\"',NULL),
                   ('scheme','[\"=\",\"in\",\"exists\"]','\"scheme\"',NULL),
                   ('aui','[\"=\",\"exists\"]','\"AUI:rel\"',NULL);",
            )
            .unwrap();
            db.execute("INSERT INTO ix_set VALUES(5,1,1,1,1,?)", [bitmap(&[2])])
                .unwrap();
            db.execute_batch(extra).unwrap();
            drop(db);
            path
        };
        let ed = Edition::open(&build("ok.db", "")).unwrap();
        let f = |p: &str, op: &str, v: &str| json!({"property": p, "op": op, "value": v});
        let codes = |filter: Value| -> Vec<String> {
            let ids: Vec<Id> = ed.filter(&filter).unwrap().iter().collect();
            ids.iter()
                .map(|id| ["a", "b", "c", "d", "e", "f"][*id as usize - 1].to_owned())
                .collect()
        };
        assert_eq!(codes(f("rel", "=", "CUI:a")), ["b"]);
        assert_eq!(codes(f("rel", "=", "AUI:828")), ["c", "e"]);
        assert_eq!(codes(f("rel", "in", "CUI:a,AUI:829")), ["b", "d"]);
        assert_eq!(codes(f("rel", "not-in", "AUI:828")), ["a", "b", "d", "f"]);
        assert_eq!(
            codes(f("rel", "not-in", "CUI:a, AUI:829")),
            ["a", "c", "e", "f"]
        );
        assert!(codes(f("rel", "=", "AUI:999")).is_empty());
        assert!(codes(f("none", "=", "828")).is_empty());
        assert_eq!(codes(f("scheme", "in", "X1,X2")), ["f"]);
        assert_eq!(codes(f("scheme", "exists", "true")), ["f"]);
        assert_eq!(codes(f("aui", "=", "829")), ["d"]);
        // the window of one `=` filter reads the routed row too
        assert_eq!(
            ed.page(&[f("rel", "=", "AUI:828")], false, None, 0, 10)
                .unwrap(),
            (2, vec!["c".to_owned(), "e".into()])
        );
        // a value with none of the rows' prefixes, or that a row does not take, is not
        // understood; a union of identifier rows takes no `exists`
        for filter in [
            f("rel", "=", "828"),
            f("rel", "in", "AUI:828,828"),
            f("aui", "exists", "true"),
        ] {
            let e = ed.filter(&filter).err().unwrap();
            assert!(
                e.ends_with("is not understood or supported"),
                "{filter}: {e}"
            );
        }
        for filter in [f("rel", "=", "828"), f("rel", "in", "AUI:828,828")] {
            assert!(ed.check_filters(&[filter]).is_err());
        }
        assert!(ed.check_filters(&[f("rel", "in", "AUI:828,CUI:a")]).is_ok());
        drop(ed);
        // what a reader refuses: rows of one name whose values both could read, a row named
        // by an internal property, a union of identifier and other rows
        for (name, extra, says) in [
            (
                "shared.db",
                "INSERT INTO filter(code,operators,reads) VALUES('rel','[\"in\"]','\"rel\"')",
                "values could be read by both",
            ),
            (
                "nested.db",
                "INSERT INTO filter(code,operators,reads,value_prefix) VALUES('rel','[\"in\"]','\"rel\"','AUI:1')",
                "values could be read by both",
            ),
            (
                "exists.db",
                "UPDATE filter SET operators='[\"=\",\"in\",\"exists\"]' WHERE code='rel'",
                "values could be read by both",
            ),
            (
                "internal.db",
                "INSERT INTO filter(code,operators,reads) VALUES('AUI:rel','[\"=\"]','\"AUI:rel\"')",
                "named by the internal property AUI:rel",
            ),
            (
                "mixed.db",
                "INSERT INTO property(id,cs_id,code,shape) VALUES(7,1,'both-kinds','union');
                 INSERT INTO property_member VALUES(7,1),(7,4);",
                "a union of identifier and other rows",
            ),
        ] {
            let e = Edition::open(&build(name, extra)).err().unwrap();
            assert!(e.contains(says), "{name}: {e}");
        }
    }

    /// `concept in R`, R a concept that defines a record relation: its members, none when it
    /// has no active ones; a language relation (members are items) is refused as the request's
    /// fault, as ECL `^` refuses it. `concept = R` is R itself, and any other concept itself.
    #[test]
    fn concept_in_reads_reference_sets_and_refuses_language_ones() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("sct.db");
        let db = test_file::create(
            &path,
            "http://example.org/sct",
            8,
            8,
            |id| format!("{id}00001"),
            |_| None,
            test_file::SNOMED,
        );
        db.execute_batch(
            "INSERT INTO property(id,cs_id,code,concept_id,shape,role,subject_kind,lookup,expansion) VALUES
               (10,1,'500001',5,'record',NULL,'concept','never','never'),
               (11,1,'600001',6,'record',NULL,'concept','never','never'),
               (12,1,'700001',7,'record','language','item','never','never');
             INSERT INTO item VALUES(9,1,0,NULL,1,'nl',NULL,'term',1,0,NULL);
             INSERT INTO record VALUES(12,9,0,8,1,NULL),(11,3,0,NULL,0,NULL);",
        )
        .unwrap();
        db.execute("INSERT INTO ix_set VALUES(7,10,0,0,2,?)", [bitmap(&[1, 2])])
            .unwrap();
        drop(db);
        let ed = Edition::open(&path).unwrap();
        let f = |op: &str, v: &str| json!({"property": "concept", "op": op, "value": v});
        let ids = |filter: Value| -> Vec<Id> { ed.filter(&filter).unwrap().iter().collect() };
        assert_eq!(ids(f("in", "500001")), [1, 2]);
        assert!(ids(f("in", "600001")).is_empty());
        assert_eq!(ids(f("in", "600001,300001")), [3]);
        assert_eq!(ids(f("=", "700001")), [7]);
        let refused = "The members of reference set 700001 aren't concepts (a language reference set's members are descriptions), so concept in can't be evaluated for it";
        for filter in [f("in", "700001"), f("in", "100001,700001")] {
            let e = ed.filter(&filter).err().unwrap();
            assert_eq!(
                e,
                EditionError::InvalidFilter("SNOMED_REFSET_NOT_CONCEPTS", refused.to_owned())
            );
            let e = ed.check_filters(&[filter]).err().unwrap();
            assert_eq!(
                e,
                EditionError::InvalidFilter("SNOMED_REFSET_NOT_CONCEPTS", refused.to_owned())
            );
        }
        let e = ed.check_ecl("^ 700001").err().unwrap();
        assert!(
            e.as_str().ends_with("so ^ cannot be evaluated for it"),
            "{e}"
        );
        assert!(ed.check_ecl("^ 500001").is_ok());
    }

    /// `conceptStatus` meaning `unlisted`: a concept whose status reads it (RxNorm's archived
    /// concepts) is not selected by the whole system, a filter or a text search, and is still
    /// found by `$lookup`. Without the reading every concept is listed.
    #[test]
    fn unlisted_concepts_are_found_but_never_selected() {
        let dir = tempfile::tempdir().unwrap();
        let build = |name: &str, status: Option<&str>| {
            let path = dir.path().join(name);
            let meta: Vec<(&str, &str)> =
                status.map(|d| ("conceptStatus", d)).into_iter().collect();
            let db = test_file::create(
                &path,
                "http://example.org/drugs",
                4,
                4,
                |id| ["1", "2", "3", "4"][id as usize - 1].to_owned(),
                |id| Some(format!("Aspirin tablet {id}")),
                &meta,
            );
            db.execute_batch(
                "INSERT INTO property(id,cs_id,code,shape,fhir_type,role,lookup,expansion) VALUES
                   (1,1,'status','literal','code','status','never','never'),(2,1,'TTY','literal','code',NULL,'default','asked');
                 INSERT INTO literal(subject_id,property_id,group_id,value,active) VALUES(1,1,0,'active',1),(2,1,0,'active',1),(3,1,0,'active',1),(4,1,0,'archived',1),
                   (1,2,0,'SCD',1),(2,2,0,'SCD',1),(3,2,0,'SCD',1),(4,2,0,'SCD',1);
                 INSERT INTO item VALUES(5,1,0,NULL,1,'en',NULL,'Aspirin 81 MG',1,0,NULL),
                   (6,2,0,NULL,1,'en',NULL,'Aspirin 325 MG',1,0,NULL),
                   (7,3,0,NULL,1,'en',NULL,'Aspirin 500 MG',1,0,NULL),
                   (8,4,0,NULL,1,'en',NULL,'Aspirin 650 MG',1,0,NULL);
                 INSERT INTO ix_text_item(rowid,text) SELECT id,text FROM item;",
            )
            .unwrap();
            test_file::filter(&db, "TTY", r#"["=","in"]"#, r#""TTY""#);
            db.execute(
                "INSERT INTO ix_set VALUES(5,1,2,'active',3,?)",
                [bitmap(&[1, 2, 3])],
            )
            .unwrap();
            db.execute(
                "INSERT INTO ix_set VALUES(5,1,2,'archived',1,?)",
                [bitmap(&[4])],
            )
            .unwrap();
            db.execute(
                "INSERT INTO ix_set VALUES(5,2,2,'SCD',4,?)",
                [bitmap(&[1, 2, 3, 4])],
            )
            .unwrap();
            drop(db);
            path
        };
        let tty = json!({"property": "TTY", "op": "=", "value": "SCD"});
        let all: Vec<String> = ["1", "2", "3", "4"].map(String::from).to_vec();
        let ed = Edition::open(&build(
            "unlisted.db",
            Some(r#"[{"property":"status","values":{"archived":["unlisted"]}}]"#),
        ))
        .unwrap();
        let selected = (3, vec!["1".to_owned(), "2".into(), "3".into()]);
        assert_eq!(ed.page(&[], false, None, 0, 10).unwrap(), selected);
        assert_eq!(
            ed.page(std::slice::from_ref(&tty), false, None, 0, 10)
                .unwrap(),
            selected
        );
        assert_eq!(ed.page(&[], false, Some("aspirin"), 0, 10).unwrap().0, 3);
        assert_eq!(
            ed.filter_codes(&all, &[], false).unwrap(),
            std::collections::HashSet::from(["1".to_owned(), "2".into(), "3".into()])
        );
        assert!(ed.lookup("4").unwrap().is_some());
        drop(ed);
        let ed = Edition::open(&build("every.db", None)).unwrap();
        assert_eq!(ed.page(&[], false, None, 0, 10).unwrap().0, 4);
        assert_eq!(ed.page(&[], false, Some("aspirin"), 0, 10).unwrap().0, 4);
        assert_eq!(ed.filter_codes(&all, &[tty], false).unwrap().len(), 4);
        drop(ed);
        // a reading of a property that is no literal of the catalog refuses the file
        let refused = Edition::open(&build(
            "refused.db",
            Some(r#"[{"property":"RXNCONSO","values":{"x":["unlisted"]}}]"#),
        ))
        .err()
        .unwrap();
        assert!(refused.contains("RXNCONSO"), "{refused}");
    }

    /// `compatibility.typedDesignationsInLookup` reads each item's use (CPT's designation
    /// types).
    #[test]
    fn typed_designations_read_the_item_uses() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("d.db");
        let db = test_file::create(
            &path,
            "http://example.org/d",
            1,
            1,
            |_| "a".into(),
            |_| Some("Alpha".into()),
            &[("compatibility", r#"{"typedDesignationsInLookup":true}"#)],
        );
        db.execute_batch(
            "INSERT INTO item_use VALUES(1,NULL,'display','display',NULL,NULL,NULL),(2,NULL,'short','short',NULL,NULL,NULL);
             INSERT INTO item VALUES(2,1,0,NULL,1,'en',1,'Alpha',1,1,NULL),(3,1,0,NULL,1,NULL,2,'Alp',1,0,NULL),
               (4,1,1,NULL,1,'en',NULL,'A definition',1,1,NULL);",
        )
        .unwrap();
        drop(db);
        let ed = Edition::open(&path).unwrap();
        assert_eq!(
            ed.typed_designations("a").unwrap(),
            vec![
                (
                    "display".to_owned(),
                    "Alpha".to_owned(),
                    Some("en".to_owned())
                ),
                ("short".to_owned(), "Alp".to_owned(), None),
            ]
        );
    }

    /// The identifier scheme's `alias_*` columns state how aliases read; on more than one
    /// row the file is refused.
    #[test]
    fn aliases_come_from_the_scheme_row() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.db");
        let db = test_file::create(
            &path,
            "http://example.org/a",
            1,
            1,
            |_| "a".into(),
            |_| None,
            &[],
        );
        db.execute_batch(
            r#"INSERT INTO property(id,cs_id,code,shape,lookup,expansion,alias_parameter,alias_extension,alias_literals) VALUES
               (1,1,'short','identifier','never','never','classificationCode','http://x/ext','{"code-type":"11-digit"}');"#,
        )
        .unwrap();
        drop(db);
        let ed = Edition::open(&path).unwrap();
        assert_eq!(
            ed.config.alias_property.as_deref(),
            Some("classificationCode")
        );
        assert_eq!(ed.config.alias_extension.as_deref(), Some("http://x/ext"));
        assert_eq!(
            ed.config.alias_literals,
            [("code-type".to_owned(), "11-digit".to_owned())]
        );
        drop(ed);
        let db = Connection::open(&path).unwrap();
        db.execute(
            "INSERT INTO property(id,cs_id,code,shape,alias_extension) VALUES(2,1,'other','identifier','http://y')",
            [],
        )
        .unwrap();
        drop(db);
        assert!(Edition::open(&path).err().unwrap().contains("alias"));
    }

    /// The grammars this server implements (`grammar`): SNOMED CT expressions and ECL,
    /// ICD-11 postcoordination, CPT codes with modifiers; whatever the system URI.
    #[test]
    fn grammars_by_name_whatever_the_system() {
        let dir = tempfile::tempdir().unwrap();
        for (n, g) in ["snomed", "icd11", "cpt"].into_iter().enumerate() {
            let path = dir.path().join(format!("{n}.db"));
            let grammar = format!("\"{g}\"");
            drop(test_file::create(
                &path,
                "http://example.org/any",
                1,
                1,
                |_| "a".into(),
                |_| None,
                &[("grammar", grammar.as_str())],
            ));
            let ed = Edition::open(&path).unwrap();
            assert_eq!(ed.config.snomed_grammar, g == "snomed");
            assert_eq!(ed.config.open_grammar, g == "icd11");
            assert_eq!(ed.config.cpt_grammar, g == "cpt");
        }
    }

    /// The orders of links and literals are the file's words with their final ties.
    #[test]
    fn link_and_literal_orders_come_from_the_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("o.db");
        drop(test_file::create(
            &path,
            "http://example.org/o",
            1,
            1,
            |_| "a".into(),
            |_| None,
            &[(
                "order",
                r#"{"links":["code-number","stored"],"searchTies":["display","stored"]}"#,
            )],
        ));
        let ed = Edition::open(&path).unwrap();
        assert!(
            ed.config
                .link_order_sql
                .starts_with("CAST(t.code AS INTEGER),length(t.code),t.code,coalesce(l.seq,0),")
        );
        assert!(
            ed.config
                .literal_order_sql
                .starts_with("l.property_id,l.group_id,l.value")
        );
        assert_eq!(
            ed.config.search_tie_break,
            super::super::order::SearchTieBreak::Display
        );
    }
}
