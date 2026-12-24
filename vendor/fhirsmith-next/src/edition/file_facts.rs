//! What a `tx-terminology/1` file's meta says about the file, checked before it is read
//! (FORMAT-COMPAT.md, "Metadata"):
//!
//! - `requires` lists the features beyond the base format the file's content uses that a
//!   reader must understand; a feature this server does not know refuses the file;
//! - a key this server does not know is ignored (a writer that adds something a reader must
//!   understand names a feature in `requires`); a known key with a malformed value refuses the
//!   file. `provenance.*` is free-form and never read;
//! - `KNOWN_KEYS` is the list of the format's keys. The writer (`tx-import`) checks every key
//!   it writes against it and refuses to finish a file with a key not on it (a typo is caught
//!   where it is made).
//!
//! The keys of the FHIR reading (`conceptStatus`, `order`, `search`, ...) are checked by
//! `reading::Reading::read`.
use rusqlite::Connection;
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::path::Path;

pub type Result<T> = std::result::Result<T, String>;

/// Every `identifier.value` is TEXT (the column is declared `TEXT`): a reader binds identifier
/// values as text, in lists too (an integer passed through `json_each` does not match a text
/// value).
pub const IDENTIFIER_TEXT: &str = "identifier-text";
/// Apply only at a published file boundary. Builders validate their live
/// connections before they write this final marker.
pub fn check_complete(db: &Connection, path: &Path) -> Result<()> {
    let complete: bool = db
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM main.meta WHERE key='complete' AND value='true')",
            [],
            |r| r.get(0),
        )
        .map_err(|e| format!("{}: {e}", path.display()))?;
    if !complete {
        return Err(format!(
            "{} is an incomplete terminology file (meta complete is missing: its import or index build did not finish): re-import it with tx-import",
            path.display()
        ));
    }
    Ok(())
}

/// The features this server knows (meta `requires`); a file must require both.
pub const FEATURES: &[&str] = &[IDENTIFIER_TEXT, super::reading::FHIR_READING];

/// The meta keys of the format, besides `provenance.*` (free-form) and the patterns of
/// `is_known_key`.
pub const KNOWN_KEYS: &[&str] = &[
    "format",
    "requires",
    "languages",
    "displayContexts",
    "moduleDependencies",
    "edition",
    "titles",
    "derived-by-importer",
    "integrity",
    "complete",
    "ix.ix_word.format",
    "ix.ix_word.stemmers",
    "conceptStatus",
    "expansionLimits",
    "order",
    "search",
    "version",
    "implicitValueSets",
    "implicitMaps",
    "grammar",
    "compatibility",
    "codeLink",
];

/// Whether `key` is one of the format's meta keys: `KNOWN_KEYS`, `provenance.*`,
/// `ix.ix_order.<name>.reached` and `ix.ix_key.<name>.stats`.
pub fn is_known_key(key: &str) -> bool {
    KNOWN_KEYS.contains(&key)
        || key.starts_with("provenance.")
        || order_reached(key).is_some()
        || key
            .strip_prefix("ix.ix_key.")
            .and_then(|k| k.strip_suffix(".stats"))
            .is_some_and(|n| !n.is_empty())
}
/// The order name of an `ix.ix_order.<name>.reached` key.
fn order_reached(key: &str) -> Option<&str> {
    key.strip_prefix("ix.ix_order.")?
        .strip_suffix(".reached")
        .filter(|n| !n.is_empty())
}

/// The meta keys a writer wrote that are not the format's (`is_known_key`), sorted.
pub fn unknown_keys<'a>(keys: impl IntoIterator<Item = &'a String>) -> Vec<&'a str> {
    let mut out: Vec<&str> = keys
        .into_iter()
        .map(String::as_str)
        .filter(|k| !is_known_key(k))
        .collect();
    out.sort_unstable();
    out
}

/// Which names the word index (`ix_word`) holds, as a selection of rows: meta `search.names`,
/// with the counts row when `search.shortlist` is present (`reading::SearchNames::word_names`).
/// A writer builds the index from it; the reader searches the same names.
#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields)]
pub struct WordNames {
    /// each concept's non-empty `concept.display`, under this language tag
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub display: Option<String>,
    /// items of the served system
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub items: Option<ItemNames>,
    /// the row with word '' holds each concept's number of distinct words (u16 little-endian
    /// per concept id 0..N)
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub counts: bool,
}
/// The items a word index holds (`WordNames::items`).
#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct ItemNames {
    /// only active items
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub active: bool,
    /// only designations (`kind = 0 OR use_id IS NOT NULL`)
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub designations: bool,
    /// not the items with one of these uses (`item_use.code`)
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub exclude_uses: Vec<String>,
    /// only the items with one of these uses (`item_use.code`; null: an item without a use);
    /// absent: every use
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub include_uses: Option<Vec<Option<String>>>,
    /// every item under this language tag (absent: the item's own language's primary subtag;
    /// no language: `code_system.default_language`, then `en`)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub language: Option<String>,
}
impl WordNames {
    /// Read a selection; a field this server does not know is malformed (the index would hold
    /// names chosen by a rule no reader can check), as a wrong type is.
    pub fn parse(v: &Value) -> std::result::Result<Self, String> {
        // (serde would read a struct from a list too)
        if !v.is_object() || v.get("items").is_some_and(|i| !i.is_object()) {
            return Err("not a JSON object".into());
        }
        serde_json::from_value(v.clone()).map_err(|e| e.to_string())
    }
}

/// The SQL conditions on `item` (each ` AND ...`) that select the items of `items` (the word
/// index builder and the reader's text search read the same rows).
pub fn item_conditions(items: &ItemNames) -> String {
    let quote = |s: &str| format!("'{}'", s.replace('\'', "''"));
    let mut sql = String::new();
    if items.active {
        sql.push_str(" AND active=1");
    }
    if items.designations {
        sql.push_str(" AND (kind=0 OR use_id IS NOT NULL)");
    }
    if !items.exclude_uses.is_empty() {
        let codes: Vec<String> = items.exclude_uses.iter().map(|c| quote(c)).collect();
        sql.push_str(&format!(
            " AND (use_id IS NULL OR use_id NOT IN (SELECT use_id FROM item_use WHERE code IN ({})))",
            codes.join(",")
        ));
    }
    if let Some(include) = &items.include_uses {
        let codes: Vec<String> = include.iter().flatten().map(|c| quote(c)).collect();
        let listed = format!(
            "use_id IN (SELECT use_id FROM item_use WHERE code IN ({}))",
            if codes.is_empty() {
                "NULL".to_owned()
            } else {
                codes.join(",")
            }
        );
        if include.iter().any(Option::is_none) {
            sql.push_str(&format!(" AND (use_id IS NULL OR {listed})"));
        } else {
            sql.push_str(&format!(" AND {listed}"));
        }
    }
    sql
}

/// What the meta says about the file itself.
#[derive(Clone, Debug, Default)]
pub struct FileFacts {
    /// meta `requires` (absent: none)
    pub requires: Vec<String>,
    /// meta `ix.ix_word.stemmers`: language -> stemmer name (absent: None)
    pub word_stemmers: Option<HashMap<String, String>>,
}

impl FileFacts {
    /// meta `requires` names `identifier-text`.
    pub fn identifier_text(&self) -> bool {
        self.requires.iter().any(|f| f == IDENTIFIER_TEXT)
    }
    /// Check `requires` and the values of the known keys this module owns (`meta`: every row
    /// but `provenance.*`). Unknown keys are ignored.
    pub fn read(meta: &HashMap<String, String>, path: &Path) -> Result<Self> {
        let at = |m: String| format!("{}: {m}", path.display());
        let json = |key: &str| -> Result<Option<Value>> {
            meta.get(key)
                .map(|raw| {
                    serde_json::from_str::<Value>(raw)
                        .map_err(|_| at(format!("meta {key} is not JSON: {raw}")))
                })
                .transpose()
        };
        let malformed = |key: &str, v: &dyn std::fmt::Display, want: &str| {
            Err(at(format!("meta {key} = {v} ({want})")))
        };
        let mut requires = Vec::new();
        if let Some(v) = json("requires")? {
            let Some(list) = v.as_array().and_then(|a| {
                a.iter()
                    .map(|f| f.as_str().map(str::to_owned))
                    .collect::<Option<Vec<_>>>()
            }) else {
                return malformed("requires", &v, "a list of feature names");
            };
            for (i, f) in list.iter().enumerate() {
                if list[..i].contains(f) {
                    return Err(at(format!("meta requires names {f} twice")));
                }
                if !FEATURES.contains(&f.as_str()) {
                    return Err(at(format!(
                        "the file requires the feature {f}, which this server does not know (it knows {})",
                        if FEATURES.is_empty() {
                            "none".to_owned()
                        } else {
                            FEATURES.join(", ")
                        }
                    )));
                }
            }
            requires = list;
        }
        // (a file without the marker of the revision this server reads was written before it;
        // there is no path for older files in this reader)
        if !requires.iter().any(|f| f == super::reading::FHIR_READING)
            || !requires.iter().any(|f| f == IDENTIFIER_TEXT)
        {
            return Err(at(
                "a terminology file written before the fhir-reading revision; upgrade it with tx-import upgrade"
                    .to_owned(),
            ));
        }
        for (key, raw) in meta {
            if let Some(name) = order_reached(key)
                && raw.parse::<usize>().is_err()
            {
                return malformed(key, raw, &format!("the length of order {name} reached"));
            }
            if key.starts_with("ix.ix_key.") && key.ends_with(".stats") {
                let v = json(key)?.unwrap_or(Value::Null);
                if !v.is_object() {
                    return malformed(key, raw, "a JSON object");
                }
            }
        }
        for key in ["edition", "ix.ix_word.format"] {
            if meta.get(key).is_some_and(String::is_empty) {
                return malformed(key, &"\"\"", "a non-empty string");
            }
        }
        if let Some(v) = json("languages")?
            && !v
                .as_array()
                .is_some_and(|a| a.iter().all(|l| l.as_str().is_some_and(|s| !s.is_empty())))
        {
            return malformed("languages", &v, "a list of language tags");
        }
        if let Some(v) = json("titles")?
            && !v
                .as_object()
                .is_some_and(|o| o.values().all(Value::is_string))
        {
            return malformed("titles", &v, "an object of language -> title");
        }
        if let Some(v) = json("moduleDependencies")?
            && !v.is_array()
        {
            return malformed("moduleDependencies", &v, "a list of rows");
        }
        if let Some(v) = json("displayContexts")? {
            // {relations: [codes], preferred: code, use?: {system?, code}}
            let code = |v: &Value| v.is_string() || v.is_u64();
            let ok = v.as_object().is_some_and(|o| {
                o.get("relations")
                    .is_none_or(|r| r.as_array().is_some_and(|r| r.iter().all(code)))
                    && o.get("preferred").is_none_or(code)
                    && o.get("use").is_none_or(|u| {
                        u.as_object().is_some_and(|u| {
                            u.get("code").is_some_and(Value::is_string)
                                && u.get("system").is_none_or(Value::is_string)
                        })
                    })
            });
            if !ok {
                return malformed(
                    "displayContexts",
                    &v,
                    "{relations?: [codes], preferred?: code, use?: {system?, code}}",
                );
            }
        }
        if let Some(v) = json("derived-by-importer")? {
            let ok = v.as_array().is_some_and(|a| {
                a.iter().all(|d| {
                    matches!(d["table"].as_str(), Some("ix_key" | "ix_order"))
                        && d["name"].is_string()
                })
            });
            if !ok {
                return malformed(
                    "derived-by-importer",
                    &v,
                    "a list of {table: ix_key or ix_order, name}",
                );
            }
        }
        if let Some(v) = json("integrity")? {
            let hex = |s: &str| {
                s.len() == 64
                    && s.bytes()
                        .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
            };
            match serde_json::from_value::<Integrity>(v.clone()) {
                Ok(i) if hex(&i.schema) && hex(&i.catalog) => {}
                _ => {
                    return malformed(
                        "integrity",
                        &v,
                        "{items, schema, catalog}, the digests SHA-256 in lower-case hex",
                    );
                }
            }
        }
        let word_stemmers = match json("ix.ix_word.stemmers")? {
            None => None,
            Some(v) => match serde_json::from_value::<HashMap<String, String>>(v.clone()) {
                Ok(m) => Some(m),
                Err(_) => {
                    return malformed(
                        "ix.ix_word.stemmers",
                        &v,
                        "an object of language -> stemmer name",
                    );
                }
            },
        };
        Ok(Self {
            requires,
            word_stemmers,
        })
    }

    /// The word index (`ix_word`) the text search may read, and the languages in it it may
    /// not: None when the file has no search, none of the `text-match/1` rules or no
    /// stemmers (`ix.ix_word.stemmers`). The index holds exactly the names of `search.names`.
    /// A language whose stemmer is not this server's (`text_search::stemmer_name`) is
    /// searched without it.
    pub fn word_index(
        &self,
        meta: &HashMap<String, String>,
        search: Option<&super::reading::Search>,
    ) -> Option<Vec<String>> {
        if meta.get("ix.ix_word.format").map(String::as_str) != Some("text-match/1") {
            return None;
        }
        search?;
        let stemmers = self.word_stemmers.as_ref()?;
        let mut skip: Vec<String> = stemmers
            .iter()
            .filter(|(lang, name)| crate::text_search::stemmer_name(lang) != name.as_str())
            .map(|(lang, _)| lang.clone())
            .collect();
        skip.sort();
        Some(skip)
    }
}

/// meta `integrity` (optional): facts a writer stores at finish so that `tx-import verify` can
/// tell a changed or damaged file. Readers do not check them.
#[derive(Clone, Debug, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields)]
pub struct Integrity {
    /// the number of `item` rows (item ids are N+1..N+items)
    pub items: u64,
    /// SHA-256 of the schema listing (`schema_digest`)
    pub schema: String,
    /// SHA-256 of the catalog listing (`catalog_digest`)
    pub catalog: String,
}

fn sha256_hex(text: &str) -> String {
    format!("{:x}", Sha256::digest(text.as_bytes()))
}

/// SHA-256 of the schema listing: every `sqlite_master` row ordered by type and name, as
/// `type TAB name TAB tbl_name TAB sql` (NULL sql as empty), joined by LF.
pub fn schema_digest(db: &Connection) -> Result<String> {
    let mut stmt = db
        .prepare("SELECT type,name,tbl_name,coalesce(sql,'') FROM sqlite_master ORDER BY type,name")
        .map_err(|e| e.to_string())?;
    let rows = stmt
        .query_map([], |r| {
            Ok(format!(
                "{}\t{}\t{}\t{}",
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, String>(3)?
            ))
        })
        .map_err(|e| e.to_string())?
        .collect::<rusqlite::Result<Vec<_>>>()
        .map_err(|e| e.to_string())?;
    Ok(sha256_hex(&rows.join("\n")))
}

/// The catalog tables, in digest order, with their primary-key order.
const CATALOG: &[(&str, &str)] = &[
    ("code_system", "cs_id"),
    ("meta", "key"),
    ("property", "id"),
    ("property_member", "parent_id,child_id"),
    ("item_use", "use_id"),
    ("value_label", "property_id,value"),
];

/// SHA-256 of the catalog listing: the rows of `CATALOG` (meta without `provenance.*` and
/// `integrity` and `complete`), each as `table TAB quote(c1),quote(c2),...` in column order, joined by LF.
pub fn catalog_digest(db: &Connection) -> Result<String> {
    let mut lines: Vec<String> = Vec::new();
    for (table, order) in CATALOG {
        let columns: Vec<String> = db
            .prepare(&format!(
                "SELECT name FROM pragma_table_info('{table}') ORDER BY cid"
            ))
            .map_err(|e| e.to_string())?
            .query_map([], |r| r.get::<_, String>(0))
            .map_err(|e| e.to_string())?
            .collect::<rusqlite::Result<_>>()
            .map_err(|e| e.to_string())?;
        if columns.is_empty() {
            return Err(format!("no table {table}"));
        }
        let row = columns
            .iter()
            .map(|c| format!("quote(\"{c}\")"))
            .collect::<Vec<_>>()
            .join("||','||");
        let filter = if *table == "meta" {
            "WHERE key NOT LIKE 'provenance.%' AND key NOT IN ('integrity','complete')"
        } else {
            ""
        };
        let mut stmt = db
            .prepare(&format!(
                "SELECT {row} FROM \"{table}\" {filter} ORDER BY {order}"
            ))
            .map_err(|e| e.to_string())?;
        let mut rows = stmt.query([]).map_err(|e| e.to_string())?;
        while let Some(r) = rows.next().map_err(|e| e.to_string())? {
            lines.push(format!(
                "{table}\t{}",
                r.get::<_, String>(0).map_err(|e| e.to_string())?
            ));
        }
    }
    Ok(sha256_hex(&lines.join("\n")))
}

/// The integrity facts of a finished file, as a writer stores them in meta `integrity`.
pub fn integrity_of(db: &Connection) -> Result<Integrity> {
    Ok(Integrity {
        items: db
            .query_row("SELECT count(*) FROM item", [], |r| r.get::<_, i64>(0))
            .map_err(|e| e.to_string())? as u64,
        schema: schema_digest(db)?,
        catalog: catalog_digest(db)?,
    })
}

/// The id layout a reader relies on, checked at open with a few index probes: concepts are
/// 1..N (`concept_count`), the active ones 1..A (`active_count`) first, and every item id is
/// above N.
pub fn check_id_ranges(db: &rusqlite::Connection, concepts: u64, active: u64) -> Result<()> {
    use rusqlite::OptionalExtension;
    let e = |e: rusqlite::Error| e.to_string();
    // Local concept IDs are u32 and internal index arrays allocate `total + 2`, so reject
    // out-of-range counts and sparse fake `max(id)` bombs that exceed the database's physical
    // byte capacity before any downstream query allocates per-concept buffers.
    if concepts >= u64::from(u32::MAX) {
        return Err(format!(
            "concept_count {concepts} exceeds maximum supported concept id range"
        ));
    }
    if concepts > 0 {
        let (pages, page_size): (u64, u64) = db
            .query_row(
                "SELECT page_count, page_size FROM pragma_page_count, pragma_page_size",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .map_err(e)?;
        let bytes = pages.saturating_mul(page_size);
        if concepts > bytes / 4 {
            return Err(format!(
                "concept_count {concepts} exceeds database capacity ({bytes} bytes)"
            ));
        }
    }
    // (min and max in one statement would scan the table; each alone is one index probe)
    let one = |sql: &str| -> Result<Option<u64>> { db.query_row(sql, [], |r| r.get(0)).map_err(e) };
    let (lo, hi) = (
        one("SELECT min(id) FROM concept")?,
        one("SELECT max(id) FROM concept")?,
    );
    if lo.zip(hi) != (concepts > 0).then_some((1, concepts)) {
        return Err(format!(
            "concept ids {lo:?}..{hi:?}, concept_count {concepts} (ids are 1..N)"
        ));
    }
    let is_active = |id: u64| -> Result<Option<bool>> {
        db.query_row("SELECT active FROM concept WHERE id=?", [id], |r| r.get(0))
            .optional()
            .map_err(e)
    };
    if active > concepts
        || (active > 0 && is_active(active)? != Some(true))
        || (active < concepts && is_active(active + 1)? != Some(false))
    {
        return Err(format!(
            "concept {active} (active_count) is not the last active concept (the active concepts are 1..A)"
        ));
    }
    if let Some(first) = one("SELECT min(id) FROM item")?
        && first <= concepts
    {
        return Err(format!(
            "item id {first} is not above the concepts' 1..{concepts}"
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// meta with the `requires` of the revision unless the rows give `requires`
    fn meta(rows: &[(&str, &str)]) -> HashMap<String, String> {
        let mut m: HashMap<String, String> = rows
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect();
        m.entry("requires".into())
            .or_insert_with(|| r#"["identifier-text","fhir-reading"]"#.into());
        m
    }

    #[test]
    fn requires_names_only_known_features() {
        let p = Path::new("f.db");
        // every file states identifier-text and fhir-reading
        for requires in ["[]", r#"["identifier-text"]"#, r#"["fhir-reading"]"#] {
            let e = FileFacts::read(&meta(&[("requires", requires)]), p).unwrap_err();
            assert!(e.contains("upgrade it with tx-import upgrade"), "{e}");
        }
        let f = FileFacts::read(
            &meta(&[("requires", r#"["fhir-reading","identifier-text"]"#)]),
            p,
        )
        .unwrap();
        assert!(f.identifier_text());
        assert!(!FileFacts::default().identifier_text());
        let e = FileFacts::read(
            &meta(&[(
                "requires",
                r#"["identifier-text","identifier-text","fhir-reading"]"#,
            )]),
            p,
        )
        .unwrap_err();
        assert!(e.contains("twice"), "{e}");
        for (requires, says) in [
            (r#"["colour"]"#, "requires the feature colour"),
            (r#""x""#, "a list of feature names"),
            ("[1]", "a list of feature names"),
            ("[", "not JSON"),
        ] {
            let e = FileFacts::read(&meta(&[("requires", requires)]), p).unwrap_err();
            assert!(e.contains(says), "{requires}: {e}");
        }
    }

    #[test]
    fn unknown_keys_are_ignored_and_known_values_checked() {
        let p = Path::new("f.db");
        // unknown keys, whatever their value
        FileFacts::read(
            &meta(&[
                ("colour", "red"),
                ("behaviour.colour", "{"),
                ("ix.ix_word.scope", "snomed"),
            ]),
            p,
        )
        .unwrap();
        for (key, value) in [
            ("ix.ix_order.walk.reached", "x"),
            ("ix.ix_key.normalForm.stats", "[]"),
            ("languages", r#"["en", 1]"#),
            ("titles", r#"{"en": 1}"#),
            ("moduleDependencies", "{}"),
            ("displayContexts", r#"{"relations": [true]}"#),
            (
                "derived-by-importer",
                r#"[{"table": "ix_word", "name": "x"}]"#,
            ),
            ("edition", ""),
        ] {
            let e = FileFacts::read(&meta(&[(key, value)]), p).unwrap_err();
            assert!(e.contains(key), "{key}: {e}");
        }
    }

    #[test]
    fn word_index_by_selection_and_stemmer() {
        let p = Path::new("f.db");
        let read = |rows: &[(&str, &str)]| {
            let mut m = meta(rows);
            m.insert("ix.ix_word.format".into(), "text-match/1".into());
            let f = FileFacts::read(&m, p).unwrap();
            let search = crate::edition::reading::Reading::read(&m).unwrap().search;
            f.word_index(&m, search.as_ref())
        };
        let names =
            r#"{"names":{"items": {"designations": true, "active": true}},"shortlist":200}"#;
        let en = r#"{"en": "natural:PorterStemmer"}"#;
        // a file that does not state its selection and stemmers: the index is not used
        assert_eq!(read(&[]), None);
        assert_eq!(read(&[("search", names)]), None);
        assert_eq!(read(&[("ix.ix_word.stemmers", en)]), None);
        assert_eq!(
            read(&[("search", names), ("ix.ix_word.stemmers", en)]),
            Some(vec![])
        );
        // any selection: the index holds the names the search reads
        assert_eq!(
            read(&[
                ("search", r#"{"names":{"items": {"active": true}}}"#),
                ("ix.ix_word.stemmers", en)
            ]),
            Some(vec![])
        );
        // a language with a stemmer this server does not have: that language only
        assert_eq!(
            read(&[
                ("search", names),
                (
                    "ix.ix_word.stemmers",
                    r#"{"en": "natural:PorterStemmer", "sv": "natural:PorterStemmerSv", "da": "none", "de": "snowball:german"}"#
                )
            ]),
            Some(vec!["sv".to_owned()])
        );
        // malformed known fields refuse the file
        let e = FileFacts::read(&meta(&[("ix.ix_word.stemmers", r#"{"en": 1}"#)]), p).unwrap_err();
        assert!(e.contains("ix.ix_word.stemmers"), "{e}");
        // a selection serialises as written; includeUses with null (no use)
        let names = WordNames::parse(
            &serde_json::json!({"items": {"language": "en", "includeUses": [null, "indexTerm"]}}),
        )
        .unwrap();
        assert_eq!(
            serde_json::to_string(&names).unwrap(),
            r#"{"items":{"includeUses":[null,"indexTerm"],"language":"en"}}"#
        );
        let items = names.items.unwrap();
        assert_eq!(
            item_conditions(&items),
            " AND (use_id IS NULL OR use_id IN (SELECT use_id FROM item_use WHERE code IN ('indexTerm')))"
        );
    }

    #[test]
    fn known_keys_for_the_writer() {
        for key in [
            "format",
            "conceptStatus",
            "compatibility",
            "provenance.anything",
            "ix.ix_order.walk.reached",
            "ix.ix_key.normalForm.stats",
        ] {
            assert!(is_known_key(key), "{key}");
        }
        let keys: Vec<String> = [
            "behaviour.filters",
            "linkOrder",
            "format",
            "ix.ix_order..reached",
        ]
        .map(String::from)
        .into();
        assert_eq!(
            unknown_keys(&keys),
            ["behaviour.filters", "ix.ix_order..reached", "linkOrder"]
        );
    }
}
