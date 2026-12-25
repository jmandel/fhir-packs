//! Edition filter evaluation, hierarchy closure checks, and per-code membership probing.
use super::caches::PROBE_BITS_MAX_WORDS;
use super::{
    Edition, EditionError, Id, LiveIds, Result, Set, absorb, bitmap, cpt_grammar, ecl, err,
    expression_syntax, filter_rows, format1, native_filters, sql_array, sql_codes, typed,
};
use rusqlite::{ToSql, params};
use serde_json::Value;
use std::collections::{HashMap, HashSet};

/// For a `concept`/`code` `is-not-a` or `not-in` filter, the filter of the concepts it leaves
/// out (`is-a`, `in`): `Edition::filter` selects the whole edition less those.
pub(super) fn negated_concept_filter(f: &Value) -> Option<Value> {
    if !matches!(f["property"].as_str(), Some("concept" | "code")) {
        return None;
    }
    let op = match f["op"].as_str()? {
        "is-not-a" => "is-a",
        "not-in" => "in",
        _ => return None,
    };
    let mut positive = f.clone();
    positive["op"] = op.into();
    Some(positive)
}

/// A filter's selection as `filter_contains` holds it: a bitmap of local IDs or the set.
pub(super) enum Membership {
    Bits(std::sync::Arc<Vec<u64>>),
    Set(std::sync::Arc<Set>),
}
impl Membership {
    pub(super) fn contains(&self, id: Id) -> bool {
        match self {
            Self::Bits(bits) => bits
                .get(id as usize / 64)
                .is_some_and(|word| word & (1u64 << (id % 64)) != 0),
            Self::Set(set) => set.contains(&id),
        }
    }
}

/// Which concepts `Edition::filter_codes` keeps, decided by local ID (`Edition::id_filter`).
pub(crate) struct IdFilter {
    pub(super) selections: Vec<std::sync::Arc<Set>>,
    pub(super) domain: Option<std::sync::Arc<LiveIds>>,
    /// Active concepts have the lowest IDs.
    pub(super) last_active: Option<Id>,
}
impl IdFilter {
    pub(crate) fn accepts(&self, id: Id) -> bool {
        self.last_active.is_none_or(|last| id <= last)
            && self.domain.as_ref().is_none_or(|live| live.contains(id))
            && self.selections.iter().all(|set| set.contains(&id))
    }
}

impl Edition {
    pub(super) fn descendant_contains(&self, parent: Id, child: Id) -> Result<bool> {
        typed::Provider(self).hierarchy(parent, child)
    }
    pub(super) fn sql_descendant_contains(&self, parent: Id, child: Id) -> Result<bool> {
        crate::timing::measure(
            |t| &mut t.probe,
            || {
                self.with_descendants(parent, |blob| {
                    Ok(blob
                        .map(|b| {
                            bitmap::contains_validated(b, child).map_err(EditionError::storage)
                        })
                        .transpose()?
                        .unwrap_or(false))
                })
            },
        )
    }

    pub(super) fn with_descendants<T>(
        &self,
        parent: Id,
        read: impl FnOnce(Option<&[u8]>) -> Result<T>,
    ) -> Result<T> {
        self.check_control()?;
        let read_at = crate::trace::active().then(crate::clock::Instant::now);
        let mut stmt = self
            .db
            .prepare_cached(self.sql("SELECT data FROM ix_set WHERE kind=4 AND property_id=0 AND value=+? AND value_kind=1"))
            .map_err(err)?;
        let mut rows = stmt.query([parent]).map_err(err)?;
        let Some(row) = rows.next().map_err(err)? else {
            return read(None);
        };
        let blob = row
            .get_ref(0)
            .map_err(err)?
            .as_blob()
            .map_err(EditionError::storage)?;
        if let Some(at) = read_at {
            crate::trace::set_read(
                || self.trace_set_name(4, 0, Some(i64::from(parent).into()), 1),
                bitmap::declared_cardinality(blob).unwrap_or(0),
                blob.len(),
                at.elapsed(),
            );
        }
        // Checked on every read: the largest SNOMED International closure takes about two
        // microseconds, so there is nothing worth remembering between requests.
        bitmap::checked_ranges(blob, || self.check_control(), |_, _| {})?;
        read(Some(blob))
    }

    /// Resolve the supplied stored codes in bulk and probe one borrowed closure.
    pub(crate) fn hierarchy_candidates(
        &self,
        parent: &str,
        inclusive: bool,
        codes: &[&str],
    ) -> Result<HashSet<String>> {
        let Some(root) = self.id(parent)? else {
            return Ok(HashSet::new());
        };
        if self.config.aliases {
            let owned: Vec<String> = codes.iter().map(|c| (*c).to_owned()).collect();
            let aliases = self.aliases(&owned)?;
            if !aliases.is_empty() {
                return self.with_canonical_set(&owned, &aliases, |c| {
                    let c: Vec<&str> = c.iter().map(String::as_str).collect();
                    self.hierarchy_candidates(parent, inclusive, &c)
                });
            }
        }
        self.with_descendants(root, |blob| {
            let mut stmt = self
                .db
                .prepare_cached(
                    self.sql("SELECT id,code FROM concept WHERE cs_id={cs} AND code IN rarray(?)"),
                )
                .map_err(err)?;
            let mut rows = stmt.query([sql_codes(codes)]).map_err(err)?;
            let mut hits = HashSet::new();
            while let Some(row) = rows.next().map_err(err)? {
                let id = row.get(0).map_err(err)?;
                let matches = if id == root {
                    inclusive
                } else {
                    blob.map(|b| bitmap::contains_validated(b, id).map_err(EditionError::storage))
                        .transpose()?
                        .unwrap_or(false)
                };
                if matches {
                    hits.insert(row.get(1).map_err(err)?);
                }
            }
            Ok(hits)
        })
    }
    pub(crate) fn resolve_id(&self, code: &str) -> Result<Option<Id>> {
        self.id(code)
    }
    pub(super) fn hierarchy_id(&self, id: Id, include_self: bool) -> Result<Set> {
        let mut set = self.posting(4, 0, &id)?;
        if include_self {
            set.insert(id);
        } else {
            set.remove(&id);
        }
        Ok(set)
    }
    pub(super) fn hierarchy(&self, code: &str, include_self: bool) -> Result<Set> {
        let Some(id) = self.id(code)? else {
            return Ok(Set::new());
        };
        self.hierarchy_id(id, include_self)
    }
    // A filter that selects one concept's stored descendant closure, with or without the
    // concept itself: its local ID, whether it is included, and the closure's cardinality.
    pub(super) fn closure_filter(&self, f: &Value) -> Result<Option<(Id, bool, usize)>> {
        if !matches!(f["property"].as_str(), Some("concept" | "code"))
            || !matches!(f["op"].as_str(), Some("is-a" | "descendent-of"))
        {
            return Ok(None);
        }
        let Some(root) = f["value"]
            .as_str()
            .map(|v| self.id(v))
            .transpose()?
            .flatten()
        else {
            return Ok(None);
        };
        let size = self.with_descendants(root, |blob| {
            blob.map(bitmap::declared_cardinality)
                .transpose()
                .map_err(EditionError::storage)
        })?;
        Ok(size.map(|size| (root, f["op"] == "is-a", size)))
    }
    pub(crate) fn universe(&self) -> Set {
        Set::from_range(1, self.total as Id)
    }
    /// The concepts a link filter value names: its code, else (`filter.value_as_display`:
    /// LOINC links) the concepts whose display it is, case folded.
    pub(super) fn target_ids(&self, value: &str, match_display: bool) -> Result<Set> {
        let mut ids = Set::new();
        if let Some(id) = self.id(value)? {
            ids.insert(id);
        }
        if match_display && ids.is_empty() {
            // (a name of three or more characters: only the concepts whose display the
            // trigram index finds holding it, case folded, are compared)
            let indexed = value.chars().count() >= 3;
            let sql = if indexed {
                "SELECT id FROM concept WHERE id IN (SELECT rowid FROM ix_text_display WHERE ix_text_display MATCH ?2) AND display=?1 COLLATE NOCASE"
            } else {
                "SELECT id FROM concept WHERE display=?1 COLLATE NOCASE"
            };
            let mut stmt = self.db.prepare_cached(self.sql(sql)).map_err(err)?;
            let phrase = format!("\"{}\"", value.replace('"', "\"\""));
            let args: Vec<&dyn ToSql> = if indexed {
                vec![&value, &phrase]
            } else {
                vec![&value]
            };
            ids.extend(
                stmt.query_map(args.as_slice(), |r| r.get::<_, Id>(0))
                    .map_err(err)?
                    .collect::<rusqlite::Result<Vec<_>>>()
                    .map_err(err)?,
            );
        }
        Ok(ids)
    }
    pub(super) fn filter(&self, f: &Value) -> Result<Set> {
        let prop = f["property"]
            .as_str()
            .ok_or_else(|| EditionError::unsupported("Missing filter.property"))?;
        let op = f["op"]
            .as_str()
            .ok_or_else(|| EditionError::unsupported("Missing filter.op"))?;
        let v = f["value"]
            .as_str()
            .ok_or_else(|| EditionError::unsupported("Missing filter.value"))?;
        // the grammar's filters (5.5.6)
        if self.config.snomed_grammar && prop == "constraint" && op == "=" {
            return ecl::evaluate(self, v);
        }
        if self.config.cpt_grammar && cpt_grammar::is_modified_filter(f) {
            // no concept is an expression (cs-cpt.js filter `modified`)
            return Ok(if v == "true" {
                Set::new()
            } else {
                self.universe()
            });
        }
        // (the snomed grammar's `?fhir_vs=refset/<id>`: the reference set's members)
        if self.config.snomed_grammar && prop == "refset" && op == "=" {
            return match self.id(v)? {
                Some(id) => self.refset_members(id),
                None => Ok(Set::new()),
            };
        }
        let not_understood = || {
            EditionError::unsupported_filter(format!(
                "The filter \"{prop} {op} {v}\" is not understood or supported"
            ))
        };
        // the `filter` rows that understand it (5.5.1) and the values each reads (5.5.2);
        // without one (a filter this server makes itself, never a request's:
        // `check_filters`), the property or word of that name read with the defaults of a row
        let is_code = |x: &str| self.id(x).ok().flatten().is_some();
        let fallback;
        let routed = if self.filter_rows().find(prop, op).is_some() {
            self.filter_rows()
                .route(prop, op, v, is_code)
                .ok_or_else(not_understood)?
        } else {
            fallback = self.default_filter_row(prop).ok_or_else(not_understood)?;
            vec![filter_rows::Routed {
                row: &fallback,
                capture: None,
                values: fallback.values(op, v, is_code).ok_or_else(not_understood)?,
                text: v.to_owned(),
            }]
        };
        if let [one] = routed.as_slice() {
            return self.row_selection(f, one.row, one.capture, op, &one.values, v);
        }
        // rows told apart by `value_prefix`: `in` the union of each row's selection of its
        // values, `not-in` its complement
        let row_op = if op == "not-in" { "in" } else { op };
        let mut selected = Set::new();
        for r in &routed {
            absorb(
                &mut selected,
                self.row_selection(f, r.row, r.capture, row_op, &r.values, &r.text)?,
            );
        }
        if op == "not-in" {
            selected = &self.universe() - &selected;
        }
        Ok(selected)
    }
    /// What one `filter` row selects for the values it reads (5.5.3); `v` the values as
    /// written.
    fn row_selection(
        &self,
        f: &Value,
        row: &filter_rows::FilterRow,
        capture: Option<&str>,
        op: &str,
        values: &[&str],
        v: &str,
    ) -> Result<Set> {
        let not_understood = || {
            let prop = f["property"].as_str().unwrap_or("");
            EditionError::unsupported_filter(format!(
                "The filter \"{prop} {op} {v}\" is not understood or supported"
            ))
        };
        let mut selected = Set::new();
        for read in &row.reads {
            let part = match read {
                filter_rows::Reads::Concept => self.concept_filter(op, values, v)?,
                filter_rows::Reads::Property(code) => {
                    self.property_filter(row, code, op, values, v)?
                }
                filter_rows::Reads::Capture => {
                    let code = capture.unwrap_or("");
                    if self.catalog().get(code).is_some_and(|p| {
                        !p.internal
                            && matches!(
                                p.shape,
                                format1::Shape::Link
                                    | format1::Shape::Literal
                                    | format1::Shape::Both
                                    | format1::Shape::Union
                                    | format1::Shape::Identifier
                            )
                    }) {
                        self.property_filter(row, code, op, values, v)?
                    } else if matches!((op, v), ("exists", "false")) {
                        self.universe()
                    } else {
                        Set::new()
                    }
                }
                filter_rows::Reads::Inactive => match (op, v) {
                    ("=", "true") => Set::from_range(self.active as Id + 1, self.total as Id),
                    ("=", "false") => Set::from_range(1, self.active as Id),
                    _ => return Err(not_understood()),
                },
                filter_rows::Reads::Display => self.display_filter(op, values)?,
                filter_rows::Reads::Designations if op == "regex" => {
                    let lang = f.get("_language").and_then(Value::as_str).unwrap_or("en");
                    let re = crate::compile_filter_regex(v, false).map_err(|e| {
                        EditionError::Unsupported(format!("Invalid filter pattern: {e}"))
                    })?;
                    self.display_regex(&re, v, lang)?
                }
                filter_rows::Reads::Grammar if self.config.cpt_grammar => {
                    let prop = f["property"].as_str().unwrap_or("");
                    if prop == "modified" && op == "=" {
                        match v {
                            "true" => Set::new(),
                            "false" => self.universe(),
                            _ => return Err(not_understood()),
                        }
                    } else if prop == "kind" {
                        // Stored kinds are read by the row's `Reads::Property("kind")`;
                        // `expression` matches no stored concept.
                        Set::new()
                    } else if cpt_grammar::MODIFIER_FLAGS.contains(&prop) && op == "=" {
                        let has = if let Some(p) = self.catalog().get(prop) {
                            let indexed = self.posting(6, p.id, &0)?;
                            if !indexed.is_empty() {
                                indexed
                            } else {
                                let mut stmt = self
                                    .db
                                    .prepare_cached(
                                        "SELECT DISTINCT subject_id FROM literal \
                                         WHERE property_id=?1 AND active=1 ORDER BY subject_id",
                                    )
                                    .map_err(err)?;
                                let ids: Vec<Id> = stmt
                                    .query_map([p.id], |r| r.get::<_, Id>(0))
                                    .map_err(err)?
                                    .collect::<rusqlite::Result<Vec<_>>>()
                                    .map_err(err)?;
                                Set::from_sorted_iter(ids)
                            }
                        } else {
                            Set::new()
                        };
                        match v {
                            "true" => has,
                            "false" => &self.universe() - &has,
                            _ => return Err(not_understood()),
                        }
                    } else if prop == "code" && op == "in" {
                        let mut range_ids = Set::new();
                        for item in values {
                            let Some(ids) = self.cpt_code_range(item)? else {
                                return Err(not_understood());
                            };
                            absorb(&mut range_ids, ids);
                        }
                        range_ids
                    } else {
                        return Err(not_understood());
                    }
                }
                filter_rows::Reads::Designations | filter_rows::Reads::Grammar => {
                    return Err(not_understood());
                }
            };
            absorb(&mut selected, part);
        }
        for (code, required) in &row.where_literal {
            let pid = self
                .catalog()
                .get(code)
                .map(|p| p.id)
                .ok_or_else(not_understood)?;
            selected = &selected & &self.posting(5, pid, &required.as_str())?;
        }
        if let Some(link) = &row.then_link {
            // the targets of these links from what was read
            let pid = self.catalog().get(link).map_or(-1, |p| p.id);
            let mut targets = Set::new();
            for id in &selected {
                absorb(&mut targets, self.link_targets(id, pid)?);
            }
            selected = targets;
        }
        Ok(selected)
    }
    /// The defaults of a filter row for a filter this server makes itself (exclusions,
    /// supplement layers): `concept`/`code` read the concept, `inactive` the status, any other
    /// name the property of that name (also asked as).
    pub(super) fn default_filter_row(&self, prop: &str) -> Option<filter_rows::FilterRow> {
        let reads = match prop {
            "concept" | "code" => filter_rows::Reads::Concept,
            "inactive" => filter_rows::Reads::Inactive,
            _ => {
                let p = self.catalog().get(self.asked_name(prop))?;
                (!p.internal).then(|| filter_rows::Reads::Property(p.code.clone()))?
            }
        };
        Some(filter_rows::FilterRow {
            code: Some(prop.to_owned()),
            pattern: None,
            code_any_case: false,
            operators: format1::FILTER_OPS
                .iter()
                .filter(|o| **o != format1::VCL_OF)
                .map(|o| o.to_string())
                .collect(),
            reads: vec![reads],
            allowed: filter_rows::Allowed::Any,
            value_prefix: None,
            value_exact: false,
            value_as_display: false,
            where_literal: vec![],
            then_link: None,
        })
    }
    /// The active targets of a concept's links of property `pid`.
    pub(super) fn link_targets_of(&self, id: Id, pid: i64) -> Result<Set> {
        self.link_targets(id, pid)
    }
    /// The active targets of a concept's links of property `pid`.
    pub(super) fn link_targets(&self, id: Id, pid: i64) -> Result<Set> {
        let mut stmt = self
            .db
            .prepare_cached(
                "SELECT target_id FROM link WHERE subject_id=+?1 AND property_id=+?2 AND active=1",
            )
            .map_err(err)?;
        stmt.query_map(params![id, pid], |r| r.get::<_, Id>(0))
            .map_err(err)?
            .collect::<rusqlite::Result<Set>>()
            .map_err(err)
    }
    /// `display`: `concept.display` equals a value, or (`regex`) matches.
    fn display_filter(&self, op: &str, values: &[&str]) -> Result<Set> {
        let mut out = Set::new();
        let mut stmt = self
            .db
            .prepare_cached(self.sql("SELECT id,display FROM concept WHERE cs_id={cs}"))
            .map_err(err)?;
        let re = if op == "regex" {
            Some(
                crate::compile_filter_regex(values.first().unwrap_or(&""), false).map_err(|e| {
                    EditionError::Unsupported(format!("Invalid filter pattern: {e}"))
                })?,
            )
        } else {
            None
        };
        let mut rows = stmt.query([]).map_err(err)?;
        while let Some(r) = rows.next().map_err(err)? {
            let display: Option<String> = r.get(1).map_err(err)?;
            let Some(display) = display else { continue };
            let hit = match &re {
                Some(re) => re.is_match(&display),
                None => values.iter().any(|x| *x == display),
            };
            if hit {
                out.insert(r.get(0).map_err(err)?);
            }
        }
        if op == "not-in" {
            return Ok(&self.universe() - &out);
        }
        Ok(out)
    }
    /// Only the SNOMED grammar interprets a numeric property as an attribute.
    /// An uncatalogued attribute is assumed to take a concept value.
    pub(crate) fn concrete_attribute(&self, prop: &str) -> bool {
        self.catalog()
            .get(prop.trim())
            .is_some_and(|p| matches!(p.shape, format1::Shape::Literal | format1::Shape::Both))
    }

    /// The values of `concept in` / `not-in` the rule refuses (5.5.3 `concept`): a concept
    /// that defines a relation with role `language`, whose members are items (descriptions),
    /// which no concept set holds. ECL `^` has its own diagnostic.
    fn check_concept_list(&self, op: &str, values: &[&str]) -> Result<()> {
        if !matches!(op, "in" | "not-in") || self.catalog().language.is_empty() {
            return Ok(());
        }
        let refused = |code: &str| {
            let id = "SNOMED_REFSET_NOT_CONCEPTS";
            EditionError::InvalidFilter(
                id,
                crate::engine::translate_message(None, id, &[code, &format!("concept {op}")])
                    .unwrap(),
            )
        };
        if !self.config.has_aliases() && values.len() > self.catalog().language.len() {
            let lang_ids: Vec<Id> = self.catalog().language.iter().map(|(_, c)| *c).collect();
            let lang_codes: HashSet<String> = self.node_codes(&lang_ids)?.into_values().collect();
            for &val in values {
                if lang_codes.contains(val) {
                    return Err(refused(val));
                }
            }
            return Ok(());
        }
        for &val in values {
            if let Some(id) = self.id(val)?
                && self.catalog().language.iter().any(|(_, c)| *c == id)
            {
                return Err(refused(val));
            }
        }
        Ok(())
    }
    /// A filter that reads the concept named by its value (5.5.3 `concept`).
    fn concept_filter(&self, op: &str, values: &[&str], v: &str) -> Result<Set> {
        let mut result = Set::new();
        if matches!(op, "=" | "in" | "not-in") && values.len() > 16 {
            let mut uniq: Vec<String> = Vec::with_capacity(values.len());
            let mut seen: HashSet<&str> = HashSet::with_capacity(values.len());
            for &val in values {
                if seen.insert(val) {
                    uniq.push(val.to_owned());
                }
            }
            let resolved = self.concept_ids(&uniq)?;
            for val in &uniq {
                self.check_control()?;
                if let Some(&id) = resolved.get(val) {
                    if op != "=" && self.catalog().relations.contains_key(&id) {
                        self.check_concept_list(op, &[val.as_str()])?;
                        absorb(&mut result, self.refset_members(id)?);
                    } else {
                        result.insert(id);
                    }
                } else if self.config.snomed_grammar && matches!(op, "in" | "not-in") {
                    return Err(EditionError::Unsupported(format!(
                        "The SNOMED CT Concept {val} is not known"
                    )));
                }
            }
            if op == "not-in" {
                return Ok(&self.universe() - &result);
            }
            return Ok(result);
        }
        for &val in values {
            match op {
                "descendent-of" => absorb(&mut result, self.hierarchy(val, false)?),
                "is-a" | "is-not-a" => absorb(&mut result, self.hierarchy(val, true)?),
                "descendent-leaf" => {
                    let leaves = self.posting(3, 0, &0)?;
                    absorb(&mut result, &leaves & &self.hierarchy(val, false)?);
                }
                "generalizes" => {
                    if let Some(id) = self.id(val)? {
                        let mut q=self.db.prepare_cached(self.sql("WITH RECURSIVE ancestors(id) AS (VALUES(?1) UNION SELECT l.target_id FROM ancestors a JOIN link l ON l.subject_id=a.id WHERE l.property_id=+?2 AND l.active=1) SELECT id FROM ancestors")).map_err(err)?;
                        let hier = self.catalog().hierarchy.unwrap_or(-1);
                        let rows = q
                            .query_map(params![id, hier], |r| r.get::<_, Id>(0))
                            .map_err(err)?;
                        result.extend(rows.collect::<rusqlite::Result<Vec<_>>>().map_err(err)?);
                        // (compatibility.generalizesLeavesOutFocus: the ancestors leave out
                        // the concept itself; cs-snomed.js filterGeneralizes)
                        if self
                            .config
                            .reading
                            .compatibility
                            .generalizes_leaves_out_focus
                        {
                            result.remove(&id);
                        }
                    }
                }
                "child-of" => {
                    if let (Some(hier), Some(id)) = (self.catalog().hierarchy, self.id(val)?) {
                        absorb(&mut result, self.posting(5, hier, &id)?)
                    }
                }
                "=" | "in" | "not-in" => {
                    if let Some(id) = self.id(val)? {
                        // (`in` a concept that defines a record relation, catalog `relations`:
                        // its members, none when it has no active ones; a language relation's
                        // members are items, which no concept set holds: refused, as ECL `^`)
                        if op != "=" && self.catalog().relations.contains_key(&id) {
                            self.check_concept_list(op, &[val])?;
                            absorb(&mut result, self.refset_members(id)?);
                        } else {
                            result.insert(id);
                        }
                    } else if self.config.snomed_grammar && matches!(op, "in" | "not-in") {
                        // (the snomed grammar: an unknown concept in a list is an error)
                        return Err(EditionError::Unsupported(format!(
                            "The SNOMED CT Concept {val} is not known"
                        )));
                    }
                }
                _ => {
                    return Err(EditionError::unsupported_filter(format!(
                        "The filter \"concept {op} {v}\" is not understood or supported"
                    )));
                }
            }
        }
        if matches!(op, "not-in" | "is-not-a") {
            return Ok(&self.universe() - &result);
        }
        Ok(result)
    }
    /// A filter that reads property `code` (5.5.3: links, unions, inverse links, closure
    /// sources, literals, identifiers), with the row's value rules.
    fn property_filter(
        &self,
        row: &filter_rows::FilterRow,
        code: &str,
        op: &str,
        values: &[&str],
        v: &str,
    ) -> Result<Set> {
        use super::format1::Shape;
        let not_understood = || {
            EditionError::unsupported_filter(format!(
                "The filter \"{code} {op} {v}\" is not understood or supported"
            ))
        };
        let p = self.catalog().get(code).ok_or_else(not_understood)?.clone();
        let exists = |has: Set| -> Result<Set> {
            match v {
                "true" => Ok(has),
                "false" => Ok(&self.universe() - &has),
                _ => Err(EditionError::unsupported("Expected true or false")),
            }
        };
        let regex = || -> Result<regex::Regex> {
            crate::compile_filter_regex(v, false)
                .map_err(|e| EditionError::Unsupported(format!("Invalid filter pattern: {e}")))
        };
        // a closure source (LOINC `ancestor`): `ancestor = X` selects X's descendants
        if self.catalog().closure == Some(p.id) {
            if !matches!(op, "=" | "in") {
                return Err(not_understood());
            }
            let mut out = Set::new();
            for &val in values {
                absorb(&mut out, self.hierarchy(val, false)?);
            }
            return Ok(out);
        }
        // an inverse link (LOINC `child`, `AnswerList`): the concepts it reverses' targets
        if let Some(reversed) = p.inverse_of {
            let pids: Vec<i64> = match self.catalog().by_id.get(&reversed) {
                Some(r) if r.shape == Shape::Union => r.members.clone(),
                Some(r) => vec![r.id],
                None => vec![],
            };
            return self.inverse_filter(&pids, op, values, row.value_as_display, v);
        }
        // an identifier row, or a union of them: `=` / `in` the subjects of the identifiers
        // with the value (`not-in` the complement); `exists` (an identifier row) whether the
        // concept has one
        if let Some(rows) = self.catalog().identifier_reads(&p) {
            if !matches!(op, "=" | "in" | "not-in") {
                if op == "exists" && p.shape == Shape::Identifier {
                    let has = self
                        .db
                        .prepare_cached(
                            "SELECT DISTINCT subject_id FROM identifier WHERE property_id=?",
                        )
                        .map_err(err)?
                        .query_map([p.id], |r| r.get(0))
                        .map_err(err)?
                        .collect::<rusqlite::Result<Set>>()
                        .map_err(err)?;
                    return exists(has);
                }
                return Err(not_understood());
            }
            let subjects = self
                .db
                .prepare_cached(
                    "SELECT DISTINCT subject_id FROM identifier WHERE property_id IN rarray(?1) AND value IN rarray(?2)",
                )
                .map_err(err)?
                .query_map((sql_array(rows), sql_codes(values)), |r| r.get(0))
                .map_err(err)?
                .collect::<rusqlite::Result<Set>>()
                .map_err(err)?;
            return Ok(if op == "not-in" {
                &self.universe() - &subjects
            } else {
                subjects
            });
        }
        match p.shape {
            Shape::Link | Shape::Union | Shape::Both | Shape::Literal => {
                if op == "exists" {
                    return exists(self.posting(6, p.id, &0)?);
                }
                let labels = self.value_labels_of(&p.code);
                if op == "regex" {
                    if !labels.is_empty() {
                        // a value with a label (`value_label`: LOINC CLASSTYPE): the label
                        let re = regex()?;
                        let mut out = Set::new();
                        for (value, label) in labels {
                            if re.is_match(label) {
                                absorb(&mut out, self.posting(5, p.id, &value.as_str())?);
                            }
                        }
                        return Ok(out);
                    }
                    if p.shape == Shape::Union {
                        return Err(not_understood());
                    }
                    return self.regex_filter(&p.code, v);
                }
                if !matches!(op, "=" | "in" | "not-in") {
                    return Err(not_understood());
                }
                let mut out = Set::new();
                for &val in values {
                    // Captured concrete attributes use the literal half even when
                    // the spelling also resolves to a concept. ix_set.value has no
                    // affinity: a numeric SQLite key cannot be found by binding text.
                    if op == "="
                        && self.config.snomed_grammar
                        && row.reads.contains(&filter_rows::Reads::Capture)
                        && matches!(p.shape, Shape::Literal | Shape::Both)
                    {
                        let value = val.trim();
                        let value = value.strip_prefix('#').unwrap_or(value);
                        absorb(&mut out, self.posting_key(5, p.id, &value, 2)?);
                        if !row.value_exact
                            && p.shape == Shape::Literal
                            && value.bytes().any(|b| b.is_ascii_alphabetic())
                        {
                            for other in self.literal_case_variants(p.id, value)? {
                                absorb(&mut out, self.posting_key(5, p.id, &other, 2)?);
                            }
                        }
                        if let Ok(number) = value.parse::<f64>()
                            && number.is_finite()
                            && (p.shape == Shape::Both || number.to_string() == value)
                        {
                            absorb(&mut out, self.posting_key(5, p.id, &number, 2)?);
                        }
                        continue;
                    }
                    // `both`: the link half for a value that is a code, the literal half
                    // otherwise
                    let as_link = match p.shape {
                        Shape::Link | Shape::Union => true,
                        Shape::Both => self.id(val)?.is_some(),
                        _ => false,
                    };
                    if as_link {
                        for id in self.target_ids(val, row.value_as_display)? {
                            absorb(&mut out, self.posting(5, p.id, &id)?);
                        }
                        continue;
                    }
                    // a label names its value (labels match ignoring case: 5.5.4)
                    let val = match labels
                        .iter()
                        .find(|(_, label)| label.eq_ignore_ascii_case(val))
                    {
                        Some((value, _)) if row.value_as_display => value.as_str(),
                        _ => val,
                    };
                    // (compatibility.missingValueFiltersAs: a concept without a row has it)
                    if self
                        .config
                        .reading
                        .compatibility
                        .missing_value_filters_as
                        .get(&p.code)
                        .is_some_and(|m| m == val)
                    {
                        out.absorb(&self.universe() - &self.posting(6, p.id, &0)?);
                    }
                    absorb(&mut out, self.posting(5, p.id, &val)?);
                    // `value_case` `any`: a stored value is matched whatever its case
                    if !row.value_exact && val.bytes().any(|b| b.is_ascii_alphabetic()) {
                        for other in self.literal_case_variants(p.id, val)? {
                            absorb(&mut out, self.posting(5, p.id, &other)?);
                        }
                    }
                }
                if op == "not-in" {
                    return Ok(&self.universe() - &out);
                }
                Ok(out)
            }
            _ => Ok(Set::new()),
        }
    }
    // This flag controls post-coordinated expressions. Both settings include
    // all matching enumerated concepts, so neither needs a membership bitmap.
    pub(super) fn expressions_filter(&self, filter: &Value) -> bool {
        self.config.snomed_grammar && filter["property"] == "expressions" && filter["op"] == "="
    }
    /// An error for the first filter the edition does not understand (5.5.1, 5.5.2): no
    /// `filter` row names it with its operator, or its values are not ones the row accepts.
    pub(crate) fn check_filters(&self, filters: &[Value]) -> Result<()> {
        for f in filters {
            let (p, op, v) = (
                f["property"].as_str().unwrap_or(""),
                f["op"].as_str().unwrap_or(""),
                f["value"].as_str().unwrap_or(""),
            );
            // (the snomed grammar's own value set filter, `?fhir_vs=refset/<id>`)
            if self.config.snomed_grammar && p == "refset" && op == "=" {
                continue;
            }
            let Some(routed) = self
                .filter_rows()
                .route(p, op, v, |x| self.id(x).ok().flatten().is_some())
            else {
                return Err(EditionError::unsupported_filter(format!(
                    "The filter \"{p} {op} {v}\" is not understood or supported"
                )));
            };
            for r in &routed {
                if r.row.reads.contains(&filter_rows::Reads::Concept) {
                    self.check_concept_list(op, &r.values)?;
                }
                if self.config.cpt_grammar
                    && p == "code"
                    && op == "in"
                    && r.row.reads.contains(&filter_rows::Reads::Grammar)
                    && r.values
                        .iter()
                        .any(|item| !cpt_grammar::valid_code_range(item))
                {
                    return Err(EditionError::unsupported_filter(format!(
                        "The filter \"{p} {op} {v}\" is not understood or supported"
                    )));
                }
            }
        }
        Ok(())
    }
    /// Whether filters on `key` are the edition's own (a `filter` row names it).
    pub fn owns_filter(&self, key: &str) -> bool {
        self.filter_rows().names(key) || (self.config.snomed_grammar && key == "refset")
    }
    /// The listed concepts: those no `unlisted` reading of `conceptStatus` leaves out (5.1;
    /// RxNorm's archived concepts are unlisted), or None: every concept is listed.
    pub(crate) fn listed_ids(&self) -> Result<Option<std::sync::Arc<LiveIds>>> {
        if self.config.unlisted.is_empty() {
            return Ok(None);
        }
        if let Some(live) = self.shared.live.get() {
            return Ok(Some(live.clone()));
        }
        let mut unlisted = Set::new();
        for (pid, value) in &self.config.unlisted {
            absorb(&mut unlisted, self.posting(5, *pid, &value.as_str())?);
        }
        let live = std::sync::Arc::new(LiveIds::of(&self.universe() - &unlisted));
        let _ = self.shared.live.set(live.clone());
        Ok(Some(live))
    }
    /// The listed concepts as a set (`listed_ids`), or None: every concept is listed.
    pub(crate) fn listed_set(&self) -> Result<Option<Set>> {
        Ok(self.listed_ids()?.map(|live| {
            Set::from_sorted_iter((1..=self.total as Id).filter(|id| live.contains(*id)))
        }))
    }
    /// `set` without the unlisted concepts (`listed_ids`).
    pub(crate) fn within_listed(&self, set: Set) -> Result<Set> {
        Ok(match self.listed_ids()? {
            Some(live) => Set::from_sorted_iter(set.iter().filter(|id| live.contains(*id))),
            None => set,
        })
    }
    /// The concepts a whole-system text search may find (`search.candidates`, 5.7.2 step 3):
    /// the listed concepts; with `active`, the active ones; with `hasLiteral`, those with a
    /// literal of the property whose value is not one of `except` (the union of its value
    /// postings but those). None: every listed concept.
    pub(super) fn search_candidates(&self) -> Result<Option<std::sync::Arc<LiveIds>>> {
        let Some(search) = &self.config.reading.search else {
            return Ok(None);
        };
        let candidates = &search.candidates;
        if candidates.has_literal.is_none() {
            return Ok(None);
        }
        if let Some(found) = self.shared.searchable.get() {
            return Ok(Some(found.clone()));
        }
        let last = if candidates.active {
            self.active
        } else {
            self.total
        } as Id;
        let live = match self.listed_ids()? {
            Some(live) => live,
            None => std::sync::Arc::new(LiveIds::of((0..=last).collect())),
        };
        let mut bits = vec![0u64; live.0.len()];
        if let Some(has) = &candidates.has_literal
            && let Some(p) = self.catalog().get(&has.property)
        {
            let mut stmt = self
                .db
                .prepare_cached(
                    "SELECT data FROM ix_set WHERE kind=5 AND property_id=?1 AND value NOT IN rarray(?2)",
                )
                .map_err(err)?;
            let except = sql_codes(&has.except);
            let mut rows = stmt.query(params![p.id, except]).map_err(err)?;
            while let Some(row) = rows.next().map_err(err)? {
                let data = row
                    .get_ref(0)
                    .map_err(err)?
                    .as_blob()
                    .map_err(EditionError::storage)?;
                bitmap::try_visit(data, |id| {
                    if id <= last
                        && let Some(word) = bits.get_mut(id as usize / 64)
                    {
                        *word |= 1u64 << (id % 64);
                    }
                    Ok(())
                })
                .map_err(EditionError::storage)?;
            }
        }
        for (word, live) in bits.iter_mut().zip(&live.0) {
            *word &= live;
        }
        let found = std::sync::Arc::new(LiveIds(bits));
        let _ = self.shared.searchable.set(found.clone());
        Ok(Some(found))
    }
    pub(super) fn cached_filter(&self, f: &Value) -> Result<std::sync::Arc<Set>> {
        if crate::trace::active()
            && let Some(set) = self.filters.borrow().get(&f.to_string())
        {
            // (built earlier in this request: counted, not a step of its own)
            crate::trace::count("filterSetsReusedInRequest");
            return Ok(set.clone());
        }
        let traced = crate::trace::span(crate::trace::Kind::Set, Some(&self.system), || {
            format!(
                "filter {} {} {}",
                f["property"].as_str().unwrap_or(""),
                f["op"].as_str().unwrap_or(""),
                f["value"].as_str().unwrap_or("")
            )
        });
        let mut out = self.cached_filter_inner(f);
        // Include the control checks immediately before evaluation and cache insertion.
        if out.is_err() && self.config.snomed_grammar && f["property"] == "constraint" {
            out = self.ecl_result(out);
        }
        if let Ok(set) = &out {
            traced.card(set.len());
        }
        out
    }
    fn cached_filter_inner(&self, f: &Value) -> Result<std::sync::Arc<Set>> {
        self.check_control()?;
        let key = f.to_string();
        if let Some(set) = self.filters.borrow().get(&key) {
            crate::trace::annotate("requestMemo", || "hit".into());
            return Ok(set.clone());
        }
        let layer = &self.reuse.filter_sets;
        let shared = self
            .shared_filters
            .as_ref()
            .filter(|_| layer.enabled())
            .map(|(cache, source)| (cache, native_filters::key(source, &key)));
        let set = match shared.and_then(|(cache, digest)| cache.get(layer, &digest)) {
            Some(set) => set,
            None => {
                let set = std::sync::Arc::new(self.filter(f)?);
                self.check_control()?;
                if let Some((cache, digest)) = shared {
                    cache.put(layer, digest, &set);
                }
                set
            }
        };
        let mut cache = self.filters.borrow_mut();
        if cache.len() < 128
            && cache.values().map(|s| s.len()).sum::<usize>() + set.len() <= 500_000
        {
            cache.insert(key, set.clone());
        }
        Ok(set)
    }
    /// The stored display of each code that has one (no supplement, no language choice).
    pub fn stored_displays(&self, codes: &[String]) -> Result<HashMap<String, String>> {
        let mut stmt = self
            .db
            .prepare_cached(self.sql("SELECT c.code, c.display FROM concept c WHERE c.cs_id={cs} AND c.display IS NOT NULL AND c.code IN rarray(?)"))
            .map_err(err)?;
        let mut result = HashMap::new();
        for chunk in codes.chunks(1024) {
            self.check_control()?;
            let mut rows = stmt.query([sql_codes(chunk)]).map_err(err)?;
            while let Some(row) = rows.next().map_err(err)? {
                result.insert(row.get(0).map_err(err)?, row.get(1).map_err(err)?);
            }
        }
        Ok(result)
    }

    pub fn probe_codes(&self, codes: &[String]) -> Result<HashMap<String, String>> {
        let aliases = self.aliases(codes)?;
        if !aliases.is_empty() {
            let mut found = self.with_canonical(codes, &aliases, |c| self.probe_codes(c))?;
            if self.config.alias_as_written {
                for (written, code) in found.iter_mut() {
                    if aliases.contains_key(written) {
                        *code = written.clone();
                    }
                }
            }
            return Ok(found);
        }
        let mut result = HashMap::new();
        let mut stmt = self
            .db
            .prepare_cached(
                self.sql("SELECT c.code FROM concept c WHERE c.cs_id={cs} AND c.code IN rarray(?)"),
            )
            .map_err(err)?;
        for chunk in codes.chunks(1024) {
            self.check_control()?;
            let mut rows = stmt.query([sql_codes(chunk)]).map_err(err)?;
            while let Some(row) = rows.next().map_err(err)? {
                let code: String = row.get(0).map_err(err)?;
                result.insert(code.clone(), code);
            }
        }
        if self.config.snomed_grammar {
            for code in codes.iter().filter(|c| expression_syntax(c)) {
                if let Some(fact) = self.expression_fact(code)? {
                    result.insert(code.clone(), fact.code().unwrap().to_owned());
                }
            }
        }
        if self.config.postcoordination {
            for code in codes {
                if !result.contains_key(code)
                    && let Some(normal) = self.postcoordinated_code(code)?
                {
                    result.insert(code.clone(), normal);
                }
            }
        }
        if self.config.cpt_grammar {
            for code in self.cpt_expression_facts(codes)?.into_keys() {
                result.insert(code.clone(), code);
            }
        }
        Ok(result)
    }
    /// The codes of `codes` the edition lacks, as `probe_codes` finds them: in one statement
    /// that returns those it lacks (codes looked up in order), where no alias, expression or
    /// postcoordination can find a code that is not a concept code.
    pub fn absent_codes(&self, codes: &[String]) -> Result<HashSet<String>> {
        if self.config.aliases
            || self.config.postcoordination
            || (self.config.cpt_grammar && codes.iter().any(|c| cpt_grammar::is_expression(c)))
            || (self.config.snomed_grammar && codes.iter().any(|c| expression_syntax(c)))
        {
            let mut absent = HashSet::new();
            for chunk in codes.chunks(512) {
                let found = self.probe_codes(chunk)?;
                absent.extend(chunk.iter().filter(|c| !found.contains_key(*c)).cloned());
            }
            return Ok(absent);
        }
        self.check_control()?;
        let mut sorted: Vec<&str> = codes.iter().map(String::as_str).collect();
        sorted.sort_unstable();
        let mut stmt = self
            .db
            .prepare_cached(self.sql("SELECT j.value FROM rarray(?) j WHERE NOT EXISTS (SELECT 1 FROM concept c WHERE c.cs_id={cs} AND c.code=j.value)"))
            .map_err(err)?;
        let rows = stmt
            .query_map([sql_codes(sorted)], |r| r.get(0))
            .map_err(err)?
            .collect::<rusqlite::Result<HashSet<String>>>()
            .map_err(err)?;
        Ok(rows)
    }
    pub fn filter_codes(
        &self,
        codes: &[String],
        filters: &[Value],
        active_only: bool,
    ) -> Result<std::collections::HashSet<String>> {
        self.filter_codes_of(codes, filters, active_only, filters.is_empty())
    }
    /// `filter_codes` for a selection that is the whole code system (`whole`) or narrowed,
    /// also by filters the edition does not evaluate (a supplement's): only a whole SNOMED
    /// CT is limited to active concepts.
    pub(crate) fn filter_codes_of(
        &self,
        codes: &[String],
        filters: &[Value],
        active_only: bool,
        whole: bool,
    ) -> Result<std::collections::HashSet<String>> {
        self.check_filters(filters)?;
        let aliases = self.aliases(codes)?;
        if !aliases.is_empty() && self.has_alias_literal_filter(filters) {
            // An alias answered as written passes a filter on an alias literal by its own value.
            let concepts: Vec<String> = codes
                .iter()
                .filter(|c| !aliases.contains_key(*c))
                .cloned()
                .collect();
            let mut result = self.filter_codes_of(&concepts, filters, active_only, whole)?;
            // The filters left for the concepts are the same for every alias.
            let mut passing = HashMap::new();
            let mut rest = None;
            for (alias, canonical) in &aliases {
                if let Some(r) = self.alias_filters(canonical, filters)? {
                    rest = Some(r);
                    passing.insert(alias.clone(), canonical.clone());
                }
            }
            if let Some(rest) = rest {
                let written: Vec<String> = passing.keys().cloned().collect();
                result.extend(self.with_canonical_set(&written, &passing, |c| {
                    self.filter_codes_of(c, &rest, active_only, whole && rest.is_empty())
                })?);
            }
            return Ok(result);
        }
        if !aliases.is_empty() {
            return self.with_canonical_set(codes, &aliases, |c| {
                self.filter_codes_of(c, filters, active_only, whole)
            });
        }
        let selections = filters
            .iter()
            .filter(|f| !self.expressions_filter(f))
            .map(|f| self.cached_filter(f))
            .collect::<Result<Vec<_>>>()?;
        // a selection never holds an unlisted concept (5.1: every filter, and the whole
        // system, within the listed ones)
        let rx_live = self.listed_ids()?;
        let only_active = active_only || (whole && self.whole_active_only());
        let mut result = std::collections::HashSet::new();
        let mut stmt =
            self.db
                .prepare_cached(self.sql(
                    "SELECT id,code,active FROM concept WHERE cs_id={cs} AND code IN rarray(?)",
                ))
                .map_err(err)?;
        for chunk in codes.chunks(1024) {
            self.check_control()?;
            let mut rows = stmt.query([sql_codes(chunk)]).map_err(err)?;
            while let Some(row) = rows.next().map_err(err)? {
                let id: Id = row.get(0).map_err(err)?;
                if (!only_active || row.get::<_, bool>(2).map_err(err)?)
                    && rx_live.as_ref().is_none_or(|live| live.contains(id))
                    && selections.iter().all(|set| set.contains(&id))
                {
                    result.insert(row.get(1).map_err(err)?);
                }
            }
        }
        // An expression is in the whole code system, and in no filtered part of it.
        if self.config.postcoordination && filters.is_empty() {
            for code in codes {
                if !result.contains(code) && self.postcoordinated_code(code)?.is_some() {
                    result.insert(code.clone());
                }
            }
        }
        // A CPT expression is in the whole code system and in `modified = true`.
        if self.config.cpt_grammar && cpt_grammar::expression_passes(filters) {
            result.extend(self.cpt_expression_facts(codes)?.into_keys());
        }
        Ok(result)
    }
    pub(super) fn filter_contains(&self, filter: &Value, id: Id) -> Result<bool> {
        if let Some((last, members)) = &*self.last_probe.borrow()
            && last == filter
        {
            return Ok(members.contains(id));
        }
        let key = filter.to_string();
        let again = *self.last_key.borrow() == key;
        let keep = |members: Membership| {
            if again {
                *self.last_probe.borrow_mut() = Some((filter.clone(), members));
            }
        };
        let word = id as usize / 64;
        let mask = 1u64 << (id % 64);
        if let Some(bits) = self.probe_bits.borrow_mut().get(&key) {
            let member = bits.get(word).is_some_and(|bits| bits & mask != 0);
            keep(Membership::Bits(bits));
            *self.last_key.borrow_mut() = key;
            return Ok(member);
        }
        let selection = self.cached_filter(filter)?;
        let member = selection.contains(&id);
        if self.filters.borrow().contains_key(&key) {
            keep(Membership::Set(selection));
            *self.last_key.borrow_mut() = key;
        } else {
            // A broad exclusion can be tested for each candidate in a mixed
            // compose. Keep membership in a bounded LRU bitmap cache after the
            // ordered cache fills, evicting old entries instead of aborting.
            let words = selection.last().map_or(0, |id| id as usize / 64 + 1);
            if words <= PROBE_BITS_MAX_WORDS {
                self.probe_bits
                    .borrow_mut()
                    .insert(key, std::sync::Arc::new(selection.absolute_words()));
            }
        }
        Ok(member)
    }

    pub(crate) fn listed_text_hits(
        &self,
        codes: &[String],
        query: &str,
        lang: Option<&str>,
    ) -> Result<std::collections::HashSet<String>> {
        // (the `snomed` grammar's search over a list: 14, keyed on the grammar)
        if self.config.snomed_grammar {
            return self.listed_snomed_text_hits(codes, query, lang);
        }
        let aliases = self.aliases(codes)?;
        if !aliases.is_empty() {
            return self
                .with_canonical_set(codes, &aliases, |c| self.listed_text_hits(c, query, lang));
        }
        // (a search whose candidates hold a literal, RxNorm's: its name postings)
        let literal_candidates = self.literal_candidates();
        if literal_candidates
            && let Some(hits) = self.listed_rxnorm_text_hits_few(codes, query, lang)?
        {
            return Ok(hits);
        }
        if !literal_candidates && let Some(hits) = self.listed_text_hits_few(codes, query, lang)? {
            return Ok(hits);
        }
        // Search within the listed concepts: the text is tested against them, so the
        // cost follows the list when the words are common in the code system.
        let mut listed = HashMap::new();
        let mut stmt = self
            .db
            .prepare_cached(
                self.sql("SELECT id,code FROM concept WHERE cs_id={cs} AND code IN rarray(?)"),
            )
            .map_err(err)?;
        for chunk in codes.chunks(1024) {
            self.check_control()?;
            let mut rows = stmt.query([sql_codes(chunk)]).map_err(err)?;
            while let Some(row) = rows.next().map_err(err)? {
                listed.insert(
                    row.get::<_, Id>(0).map_err(err)?,
                    row.get::<_, String>(1).map_err(err)?,
                );
            }
        }
        let members: Set = listed.keys().copied().collect();
        if literal_candidates {
            return self.listed_rxnorm_text_hits(listed, &members, query, lang);
        }
        Ok(self
            .search_scores(query, lang, Some(&members), false, false)?
            .into_keys()
            .filter_map(|id| listed.remove(&id))
            .collect())
    }
    pub fn matches(&self, code: &str, filters: &[Value]) -> Result<bool> {
        self.matches_native(code, filters, false)
    }

    // A single validation probes hierarchy postings. A composition walk can
    // test many successive IDs, so it retains its compiled filter instead.
    pub(crate) fn matches_native(
        &self,
        code: &str,
        filters: &[Value],
        point: bool,
    ) -> Result<bool> {
        typed::Provider(self).membership(code, filters, point)
    }
    pub(crate) fn sql_matches_native(
        &self,
        code: &str,
        filters: &[Value],
        point: bool,
    ) -> Result<bool> {
        self.check_control()?;
        self.check_filters(filters)?;
        if self.config.cpt_grammar && cpt_grammar::is_expression(code) {
            return Ok(cpt_grammar::expression_passes(filters)
                && !self.cpt_expression_facts(&[code.to_owned()])?.is_empty());
        }
        if self.config.snomed_grammar && expression_syntax(code) {
            if let Some(concept) = self.simple_expression_concept(code) {
                return self.sql_matches_native(&concept, filters, point);
            }
            return self.expression_membership(code, filters);
        }
        if self.has_alias_literal_filter(filters)
            && let Some(canonical) = self.aliases(&[code.to_owned()])?.remove(code)
        {
            return match self.alias_filters(&canonical, filters)? {
                Some(rest) => self.sql_matches_native(&canonical, &rest, point),
                None => Ok(false),
            };
        }
        let Some(id) = self.id(code)? else {
            return Ok(self.config.postcoordination
                && filters.is_empty()
                && self.postcoordinated_code(code)?.is_some());
        };
        self.matches_id(id, filters, point, None)
    }
    /// `matches_native` for each of `codes`: the codes that are concept codes as written
    /// are resolved 1,024 at a time and tested as `sql_matches_native` tests them; any
    /// other code (an expression, an alias, a code written in another case) one by one.
    pub(crate) fn matches_native_many(
        &self,
        codes: &[String],
        filters: &[Value],
        point: bool,
    ) -> Result<Vec<bool>> {
        if codes.is_empty() {
            return Ok(vec![]);
        }
        self.check_control()?;
        self.check_filters(filters)?;
        let ids = if self.has_alias_literal_filter(filters) {
            HashMap::new()
        } else {
            self.concept_ids(codes)?
        };
        let mut out = Vec::with_capacity(codes.len());
        let mut memo = filters.iter().map(|_| None).collect::<Vec<_>>();
        for (i, code) in codes.iter().enumerate() {
            if i % 256 == 0 {
                self.check_control()?;
            }
            out.push(match ids.get(code) {
                Some(&id) if !(self.config.snomed_grammar && expression_syntax(code)) => {
                    typed::mark(5, 1);
                    self.matches_id(id, filters, point, Some(&mut memo))?
                }
                _ => self.matches_native(code, filters, point)?,
            });
        }
        Ok(out)
    }
    /// `memo`: each filter's membership once a concept has been tested against it (by
    /// `filter_contains`, which keeps it), so that later concepts read it directly.
    /// For one subject, compare just its active link targets. A code
    /// takes precedence over display, exactly as in target_ids. Leave
    /// unions, inverse links and compound routes to the set evaluator.
    fn link_display_point(&self, f: &Value, id: Id) -> Result<Option<bool>> {
        let (Some(prop), Some(op @ ("=" | "in")), Some(v)) = (
            f["property"].as_str(),
            f["op"].as_str(),
            f["value"].as_str(),
        ) else {
            return Ok(None);
        };
        if self.config.snomed_grammar || self.config.cpt_grammar {
            return Ok(None);
        }
        let Some((row, None)) = self.filter_rows().find(prop, op) else {
            return Ok(None);
        };
        let [filter_rows::Reads::Property(code)] = row.reads.as_slice() else {
            return Ok(None);
        };
        if !row.value_as_display || !row.where_literal.is_empty() || row.then_link.is_some() {
            return Ok(None);
        }
        let Some(p) = self.catalog().get(code) else {
            return Ok(None);
        };
        if p.shape != format1::Shape::Link
            || p.inverse_of.is_some()
            || self.catalog().closure == Some(p.id)
            || self.catalog().identifier_reads(p).is_some()
        {
            return Ok(None);
        }
        let Some(routes) = self
            .filter_rows()
            .route(prop, op, v, |x| self.id(x).ok().flatten().is_some())
        else {
            return Ok(None);
        };
        let [one] = routes.as_slice() else {
            return Ok(None);
        };
        if !std::ptr::eq(one.row, row) || one.values.iter().any(|s| s.contains('\0')) {
            return Ok(None);
        }
        for &value in &one.values {
            if self.link_point(p.id, value, id)? {
                return Ok(Some(true));
            }
        }
        Ok(Some(false))
    }

    // Cache after routing and splitting "in". Never hold the lock across SQL
    // or retain a cancelled/failed evaluation.
    fn link_point(&self, property: i64, value: &str, id: Id) -> Result<bool> {
        let cache = &self.shared.link_points;
        let key = (value.len() <= 256).then(|| (property, value.to_owned(), id));
        if let Some(key) = &key {
            if let Some(&hit) = cache.lock().unwrap().get(key) {
                return Ok(hit);
            }
        }
        let hit = if let Some(target) = self.id(value)? {
            self.posting(5, property, &target)?.contains(&id)
        } else {
            self.db.prepare_cached(
                "SELECT EXISTS(SELECT 1 FROM link l CROSS JOIN concept t ON t.id=l.target_id
                 WHERE l.subject_id=?1 AND l.property_id=?2 AND l.active=1 AND t.display=?3 COLLATE NOCASE)"
            ).map_err(err)?.query_row((id, property, value), |r| r.get::<_, bool>(0)).map_err(err)?
        };
        if let Some(key) = key {
            let mut points = cache.lock().unwrap();
            if points.len() < 8192 {
                points.insert(key, hit);
            }
        }
        Ok(hit)
    }
    fn matches_id(
        &self,
        id: Id,
        filters: &[Value],
        point: bool,
        mut memo: Option<&mut Vec<Option<Membership>>>,
    ) -> Result<bool> {
        for (k, f) in filters.iter().enumerate() {
            // ECL '*' is the persisted whole-edition universe. A resolved
            // native ID has already established membership, including inactivity.
            if self.config.snomed_grammar
                && f["property"] == "constraint"
                && f["op"] == "="
                && f["value"].as_str().is_some_and(|v| v.trim() == "*")
            {
                continue;
            }
            if self.expressions_filter(f) {
                continue;
            }
            if point
                && matches!(f["property"].as_str(), Some("concept" | "code"))
                && matches!(
                    f["op"].as_str(),
                    Some("is-a" | "descendent-of" | "is-not-a")
                )
                && let Some(parent_code) = f["value"].as_str()
            {
                let includes_self = f["op"] != "descendent-of";
                let inside = match self.id(parent_code)? {
                    None => false,
                    Some(parent) if parent == id => includes_self,
                    Some(parent) => self.descendant_contains(parent, id)?,
                };
                if inside == (f["op"] == "is-not-a") {
                    return Ok(false);
                }
            } else if memo.is_none()
                && let Some(inside) = self.link_display_point(f, id)?
            {
                if !inside {
                    return Ok(false);
                }
            } else if point
                && memo.is_none()
                && let Some(inside) = self.regex_point(f, id)?
            {
                if !inside {
                    return Ok(false);
                }
            } else {
                typed::fallback();
                let inside = match memo.as_deref_mut().map(|m| &mut m[k]) {
                    Some(Some(known)) => known.contains(id),
                    Some(slot) => {
                        let inside = self.filter_contains(f, id)?;
                        let key = f.to_string();
                        *slot = Some(match self.probe_bits.borrow().peek(&key) {
                            Some(bits) => Membership::Bits(bits.clone()),
                            None => Membership::Set(match self.filters.borrow().get(&key) {
                                Some(set) => set.clone(),
                                None => self.cached_filter(f)?,
                            }),
                        });
                        inside
                    }
                    None => self.filter_contains(f, id)?,
                };
                if !inside {
                    return Ok(false);
                }
            }
        }
        Ok(true)
    }
}

#[cfg(test)]
mod link_point_tests {
    use super::*;

    #[test]
    #[ignore = "requires a LOINC 2.83 edition in FHIRSMITH_EDITION_DIR"]
    fn link_points_agree_with_postings() {
        let path = crate::edition::test_fixtures_dir().join("loinc-2.83.db");
        let ed = Edition::open(&path).unwrap();
        let bytes = Edition::prepare_open(&path).unwrap();
        let (template, urls) = Edition::prepared_template(&bytes, &path).unwrap();
        assert_eq!(urls, ed.stored_value_set_urls().unwrap());
        let prepared = Edition::open_with_template(&path, &template).unwrap();
        for (op, v) in [
            ("=", "Doc"),
            ("=", "qN"),
            ("in", "Qn,Doc"),
            ("=", "unmapped display"),
        ] {
            let f = serde_json::json!({"property":"SCALE_TYP","op":op,"value":v});
            let all = ed.filter(&f).unwrap();
            if v == "Doc" {
                assert!(!all.is_empty());
            }
            for id in all
                .iter()
                .take(40)
                .chain((1..=ed.total as Id).step_by(1501))
            {
                assert_eq!(
                    prepared.link_display_point(&f, id).unwrap(),
                    Some(all.contains(&id)),
                    "{id} {v}"
                );
            }
        }
    }
}
