use super::{Edition, EditionError, Id, Result, Set, absorb, bitmap, err, format1, sql_array};
use rusqlite::params;
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

/// The texts of an edition's active fully specified names and synonyms in one language, as
/// `Edition::display_regex` reads them: each with its concept, side by side in one string.
pub(crate) struct DisplayTable {
    concepts: Vec<Id>,
    /// where each text ends in `text` (it starts where the one before ends)
    ends: Vec<u32>,
    text: String,
}

impl DisplayTable {
    fn bytes(&self) -> usize {
        self.concepts.len() * 4 + self.ends.len() * 4 + self.text.len()
    }
}

/// Display tables kept for the editions of one reader pool (one catalog generation), most
/// recently used last, at most `DISPLAY_TEXT_BYTES` in all; an edition with fewer than
/// `DISPLAY_TEXT_MIN_CONCEPTS` concepts is scanned in its file instead.
#[derive(Default)]
pub(crate) struct DisplayTexts(Mutex<Vec<DisplayEntry>>);
/// A display table kept by its edition file and language.
type DisplayEntry = ((PathBuf, String), Arc<DisplayTable>);

/// The bound of the kept display tables: 256 MiB, about three SNOMED CT editions in English
/// (an International edition's is about 67 MiB).
const DISPLAY_TEXT_BYTES: usize = 256 << 20;
/// Editions smaller than this read their descriptions from the file for each scan.
const DISPLAY_TEXT_MIN_CONCEPTS: usize = 50_000;

impl DisplayTexts {
    fn get(&self, path: &Path, lang: &str) -> Option<Arc<DisplayTable>> {
        let mut kept = self.0.lock().unwrap();
        let at = kept.iter().position(|((p, l), _)| p == path && l == lang)?;
        let entry = kept.remove(at);
        let table = entry.1.clone();
        kept.push(entry);
        Some(table)
    }
    fn keep(&self, path: &Path, lang: &str, table: Arc<DisplayTable>) {
        let mut kept = self.0.lock().unwrap();
        if kept.iter().any(|((p, l), _)| p == path && l == lang) {
            return;
        }
        kept.push(((path.to_owned(), lang.to_owned()), table));
        while kept.len() > 1
            && kept.iter().map(|(_, t)| t.bytes()).sum::<usize>() > DISPLAY_TEXT_BYTES
        {
            kept.remove(0);
        }
    }
}

impl Edition {
    pub(super) fn regex_filter(&self, name: &str, value: &str) -> Result<Set> {
        let re = crate::compile_filter_regex(value, false)
            .map_err(|e| EditionError::Unsupported(format!("Invalid filter pattern: {e}")))?;
        if name == "code" {
            let mut stmt = self
                .db
                .prepare_cached(self.sql("SELECT id,code FROM concept WHERE cs_id={cs}"))
                .map_err(err)?;
            let mut rows = stmt.query([]).map_err(err)?;
            // (in the order the query reads them: the set is built once all are read)
            let mut hits = Vec::new();
            while let Some(r) = rows.next().map_err(err)? {
                if re.is_match(
                    r.get_ref(1)
                        .map_err(err)?
                        .as_str()
                        .map_err(EditionError::storage)?,
                ) {
                    hits.push(r.get(0).map_err(err)?);
                }
            }
            return Ok(hits.into_iter().collect());
        }
        let (pid, kind) = self.props.get(name).ok_or_else(|| {
            EditionError::Unsupported(format!("Unsupported filter property {name}"))
        })?;
        let sql = if kind == "concept" {
            "SELECT t.display,s.data FROM ix_set s JOIN concept t ON t.id=s.value WHERE s.kind=5 AND s.property_id=? AND s.value_kind=1"
        } else {
            "SELECT cast(value as text),data FROM ix_set WHERE kind=5 AND property_id=? AND value_kind=2"
        };
        let mut stmt = self.db.prepare_cached(sql).map_err(err)?;
        let mut rows = stmt.query([pid]).map_err(err)?;
        // (each matching value's members ascending; one sort of the runs and a bulk build)
        let mut ids = Vec::new();
        while let Some(r) = rows.next().map_err(err)? {
            let val = r
                .get_ref(0)
                .map_err(err)?
                .as_str()
                .map_err(EditionError::storage)?;
            if re.is_match(val) {
                super::bitmap::visit(
                    r.get_ref(1)
                        .map_err(err)?
                        .as_blob()
                        .map_err(EditionError::storage)?,
                    |id| ids.push(id),
                )
                .map_err(EditionError::storage)?
            }
        }
        Ok(Set::from_iter(ids))
    }
    /// A filter on an inverse link property (LOINC `child`, `AnswerList`): the concepts some
    /// value has a link of `pids` (the property it reverses, a union's members) to. `regex`:
    /// the values are the concepts whose display matches.
    pub(super) fn inverse_filter(
        &self,
        pids: &[i64],
        op: &str,
        values: &[&str],
        by_display: bool,
        v: &str,
    ) -> Result<Set> {
        let pid_list = sql_array(pids.iter().copied());
        if op == "exists" {
            let mut stmt = self
                .db
                .prepare_cached("SELECT DISTINCT CAST(value AS INTEGER) FROM ix_set WHERE kind=5 AND value_kind=1 AND property_id IN rarray(?1)")
                .map_err(err)?;
            let result = stmt
                .query_map([pid_list], |r| r.get(0))
                .map_err(err)?
                .collect::<rusqlite::Result<Set>>()
                .map_err(err)?;
            return match v {
                "true" => Ok(result),
                "false" => Ok(&self.universe() - &result),
                _ => Err(EditionError::unsupported("Expected true or false")),
            };
        }
        let mut ids = Set::new();
        match op {
            "=" | "in" => {
                for code in values {
                    ids.extend(self.target_ids(code, by_display)?)
                }
            }
            "regex" => {
                let re = crate::compile_filter_regex(v, false).map_err(|e| {
                    EditionError::Unsupported(format!("Invalid filter pattern: {e}"))
                })?;
                let mut stmt = self
                    .db
                    .prepare_cached(self.sql("SELECT id,display FROM concept WHERE cs_id={cs}"))
                    .map_err(err)?;
                let mut rows = stmt.query([]).map_err(err)?;
                while let Some(r) = rows.next().map_err(err)? {
                    if r.get_ref(1)
                        .map_err(err)?
                        .as_str_or_null()
                        .map_err(EditionError::storage)?
                        .is_some_and(|d| re.is_match(d))
                    {
                        ids.insert(r.get(0).map_err(err)?);
                    }
                }
            }
            _ => {
                return Err(EditionError::unsupported_filter(format!(
                    "The filter \"{op} {v}\" is not understood or supported"
                )));
            }
        }
        let mut stmt = self
            .db
            .prepare_cached("SELECT target_id FROM link WHERE subject_id IN rarray(?1) AND property_id IN rarray(?2) AND active=1")
            .map_err(err)?;
        stmt.query_map((sql_array(ids.iter()), pid_list), |r| r.get::<_, Id>(0))
            .map_err(err)?
            .collect::<rusqlite::Result<Set>>()
            .map_err(err)
    }
    pub(super) fn clause_order(&self, filters: &[Value]) -> Result<HashMap<Id, usize>> {
        // (an include with several filters: the caller passes the filter that orders it, if
        // any; `Edition::sql_page_ids_ordered`)
        let [f] = filters else {
            return Ok(HashMap::new());
        };
        let property = f["property"].as_str().unwrap_or("");
        let val = f["value"].as_str().unwrap_or("");
        // (the SNOMED CT grammar's clause orders)
        if self.config.snomed_grammar
            && matches!(property, "concept" | "code")
            && f["op"] == "in"
            && val.contains(',')
        {
            // cs-snomed.js filterIn: comma-separated concept IDs keep their written order
            let mut order = HashMap::new();
            for item in val.split(',').map(str::trim).filter(|s| !s.is_empty()) {
                let Some(id) = self.id(item)? else {
                    continue;
                };
                if self.is_refset_id(id)? {
                    return Ok(HashMap::new());
                }
                let seq = order.len();
                order.entry(id).or_insert(seq);
            }
            return Ok(order);
        }
        // a row that reads on to the targets of a link (`filter.then_link`: LOINC `LIST`,
        // `answers-for`): a value that has such links (an answer list) is listed in their
        // order; another (a term) by the lists the row's property finds for it, each in its
        // order
        let op = f["op"].as_str().unwrap_or("");
        let row = self.filter_rows().find(property, op).map(|(r, _)| r);
        let then = row
            .and_then(|r| r.then_link.as_deref())
            .and_then(|l| self.catalog().get(l))
            .map(|p| p.id);
        let is_list = match (then, self.id(val)?) {
            (Some(pid), Some(id)) if op == "=" => !self.link_targets_of(id, pid)?.is_empty(),
            _ => false,
        };
        // (a list in its own order where the row also reads a property, `answers-for`, or the
        // filter enumerates an implicit value set, `LIST_ORDER`; a bare `LIST = LL` filter is in
        // the stored order, as upstream's `ORDER BY TargetKey`)
        let reads_property = row.is_some_and(|r| {
            r.reads
                .iter()
                .any(|x| matches!(x, super::filter_rows::Reads::Property(_)))
        });
        let list = op == "="
            && then.is_some()
            && is_list
            && (reads_property || f.get(super::LIST_ORDER).is_some());
        let term_property = row.and_then(|r| {
            r.reads.iter().find_map(|x| match x {
                super::filter_rows::Reads::Property(p) => self.catalog().get(p).map(|p| p.id),
                _ => None,
            })
        });
        let term = op == "=" && then.is_some() && !is_list && term_property.is_some();
        // (compatibility.isAListsFocusFirst: child-of lists the children in stored link order,
        // generalizes the ancestors level by level)
        let stored_hierarchy_order = self.config.reading.compatibility.is_a_lists_focus_first;
        let children = stored_hierarchy_order && op == "child-of";
        let generalizes = stored_hierarchy_order && op == "generalizes";
        if !list && !children && !generalizes && !term {
            return Ok(HashMap::new());
        }
        let Some(id) = self.id(val)? else {
            return Ok(HashMap::new());
        };
        if generalizes {
            let mut seq = Vec::new();
            if !self
                .config
                .reading
                .compatibility
                .generalizes_leaves_out_focus
            {
                seq.push(id);
            }
            seq.extend(self.ancestors_in_order(id)?);
            return Ok(seq
                .into_iter()
                .enumerate()
                .map(|(at, id)| (id, at))
                .collect());
        }
        if term {
            // a term's answers: its answer lists in the system order, each in its sequence,
            // an answer in several lists once (sqlite-v2 engine.js _listsInSequence)
            let Some(pid) = term_property else {
                return Ok(HashMap::new());
            };
            let mut lists: Vec<Id> = self.posting(5, pid, &id)?.into_iter().collect();
            let rank = self.stored_rank()?;
            lists.sort_by_key(|l| (rank.get(*l as usize).copied().unwrap_or(*l), *l));
            let mut stmt = self
                .db
                .prepare_cached("SELECT target_id FROM link WHERE subject_id=+?1 AND property_id=+?2 AND active=1 ORDER BY seq,target_id")
                .map_err(err)?;
            let lid = then.unwrap_or(-1);
            let mut order = HashMap::new();
            for l in lists {
                let mut rows = stmt.query(params![l, lid]).map_err(err)?;
                while let Some(row) = rows.next().map_err(err)? {
                    let seq = order.len();
                    order.entry(row.get(0).map_err(err)?).or_insert(seq);
                }
            }
            return Ok(order);
        }
        let sql = if list {
            // an answer list's members in its order (the ordered list property)
            "SELECT target_id FROM link WHERE subject_id=+?1 AND property_id=+?2 AND active=1 ORDER BY seq,target_id"
        } else {
            // children in release order (the hierarchy's links by target)
            "SELECT subject_id FROM ix_in WHERE target_id=+?1 AND property_id=+?2 AND active=1 ORDER BY seq"
        };
        let mut stmt = self.db.prepare_cached(sql).map_err(err)?;
        let pid = if list { then } else { self.catalog().hierarchy }.unwrap_or(-1);
        let mut rows = { stmt.query(params![id, pid]) }.map_err(err)?;
        let mut order = HashMap::new();
        while let Some(row) = rows.next().map_err(err)? {
            let seq = order.len();
            order.entry(row.get(0).map_err(err)?).or_insert(seq);
        }
        Ok(order)
    }
}

impl Edition {
    /// `id`'s parents by the hierarchy property's active `link` rows, in their stored order
    /// (`seq`: the release's row order).
    pub(super) fn parents_in_order(&self, id: Id) -> Result<Vec<Id>> {
        let Some(pid) = self.catalog().hierarchy else {
            return Ok(vec![]);
        };
        self.db
            .prepare_cached("SELECT target_id FROM link WHERE subject_id=+?1 AND property_id=+?2 AND active=1 ORDER BY seq,target_id")
            .map_err(err)?
            .query_map(params![id, pid], |r| r.get::<_, Id>(0))
            .map_err(err)?
            .collect::<rusqlite::Result<Vec<_>>>()
            .map_err(err)
    }
    /// `id`'s ancestors, `id` left out, level by level from its parents: each concept's parents
    /// in stored order (`parents_in_order`), a concept listed where it is first reached
    /// (tx/cs/cs-snomed.js `filterGeneralizes`, which also serves ECL `>` and `>>`).
    pub(super) fn ancestors_in_order(&self, id: Id) -> Result<Vec<Id>> {
        let mut out = Vec::new();
        let mut queue = std::collections::VecDeque::from([id]);
        let mut seen = std::collections::HashSet::from([id]);
        while let Some(cur) = queue.pop_front() {
            self.check_control()?;
            for p in self.parents_in_order(cur)? {
                if seen.insert(p) {
                    out.push(p);
                    queue.push_back(p);
                }
            }
        }
        Ok(out)
    }
}

impl Edition {
    /// The concepts with an active fully specified name or synonym in `lang` (its
    /// language or a subtag of it, as SQL `lower(language)=lower(lang) OR lower(language)
    /// LIKE lower(lang)||'-%'` decides, asked once per distinct language) whose text the
    /// pattern matches in full. A concept already found is not matched again. When every
    /// match must hold some literal text (`pattern`'s required literals), only the
    /// descriptions the trigram index finds with all of them are read.
    /// Whether concept `id` is in a `regex` filter's selection, tested on that concept's own
    /// texts and values (a single validation), not by selecting every concept that matches:
    /// SNOMED CT `display` (its active FSN and synonyms in the filter's language, as
    /// `display_regex`), `code`, and a property's values (a literal's text, a link target's
    /// display; each matching value confirmed by its stored posting, as `regex_filter` selects
    /// them). None: another filter.
    pub(super) fn regex_point(&self, f: &Value, id: Id) -> Result<Option<bool>> {
        let (Some(prop), Some("regex"), Some(v)) = (
            f["property"].as_str(),
            f["op"].as_str(),
            f["value"].as_str(),
        ) else {
            return Ok(None);
        };
        let compiled = || {
            crate::compile_filter_regex(v, false)
                .map_err(|e| EditionError::Unsupported(format!("Invalid filter pattern: {e}")))
        };
        use super::filter_rows::Reads;
        let Some((row, _)) = self.filter_rows().find(prop, "regex") else {
            return Ok(None);
        };
        if row.reads == [Reads::Designations] {
            let re = compiled()?;
            let lang = f.get("_language").and_then(Value::as_str).unwrap_or("en");
            let mut q = self
                .db
                .prepare_cached(self.sql("SELECT d.text,d.language,lower(?2)=lower(d.language) OR lower(d.language) LIKE lower(?2)||'-%' FROM item d JOIN item_use u ON u.use_id=d.use_id WHERE d.concept_id=?1 AND d.cs_id={cs} AND d.active=1 AND u.role IN ('fsn','synonym')"))
                .map_err(err)?;
            let mut rows = q.query(params![id, lang]).map_err(err)?;
            while let Some(r) = rows.next().map_err(err)? {
                // (an item without a language is in none)
                if r.get_ref(1)
                    .map_err(err)?
                    .as_str_or_null()
                    .map_err(EditionError::storage)?
                    .is_none()
                    || !r.get::<_, Option<bool>>(2).map_err(err)?.unwrap_or(false)
                {
                    continue;
                }
                if re.is_match(
                    r.get_ref(0)
                        .map_err(err)?
                        .as_str()
                        .map_err(EditionError::storage)?,
                ) {
                    return Ok(Some(true));
                }
            }
            return Ok(Some(false));
        }
        // (a plain link or literal; the filters `Edition::filter` answers otherwise: as there)
        let [Reads::Property(code)] = row.reads.as_slice() else {
            return Ok(None);
        };
        let prop = code.as_str();
        if !row.where_literal.is_empty()
            || row.then_link.is_some()
            || !self.value_labels_of(prop).is_empty()
            || self
                .catalog()
                .get(prop)
                .is_some_and(|p| p.shape == format1::Shape::Union || p.inverse_of.is_some())
        {
            return Ok(None);
        }
        let Some((pid, kind)) = self.props.get(prop) else {
            return Ok(None);
        };
        let pid = *pid;
        // (a union's rows are its members': as `regex_filter` reads it)
        if self
            .catalog()
            .by_id
            .get(&pid)
            .is_some_and(|p| !p.members.is_empty())
        {
            return Ok(None);
        }
        let re = compiled()?;
        // the concept's own values of the property, every row (the postings decide)
        let sql = if kind == "concept" {
            "SELECT t.display,l.target_id FROM link l JOIN concept t ON t.id=l.target_id WHERE l.subject_id=?1 AND l.property_id=?2"
        } else {
            "SELECT cast(l.value AS text),l.value FROM literal l WHERE l.subject_id=?1 AND l.property_id=?2"
        };
        let mut q = self.db.prepare_cached(sql).map_err(err)?;
        let mut rows = q.query(params![id, pid]).map_err(err)?;
        let mut matching: Vec<rusqlite::types::Value> = Vec::new();
        while let Some(r) = rows.next().map_err(err)? {
            let Some(text) = r
                .get_ref(0)
                .map_err(err)?
                .as_str_or_null()
                .map_err(EditionError::storage)?
            else {
                continue;
            };
            if re.is_match(text) {
                matching.push(r.get(1).map_err(err)?);
            }
        }
        for value in matching {
            if self.posting(5, pid, &value)?.contains(&id) {
                return Ok(Some(true));
            }
        }
        Ok(Some(false))
    }
    pub(super) fn display_regex(
        &self,
        re: &regex::Regex,
        pattern: &str,
        lang: &str,
    ) -> Result<Set> {
        let uses: Vec<i64> = self
            .db
            .prepare_cached("SELECT use_id FROM item_use WHERE role IN ('fsn','synonym')")
            .map_err(err)?
            .query_map([], |r| r.get(0))
            .map_err(err)?
            .collect::<rusqlite::Result<_>>()
            .map_err(err)?;
        let mut in_language = self
            .db
            .prepare_cached("SELECT lower(?2)=lower(?1) OR lower(?2) LIKE lower(?1)||'-%'")
            .map_err(err)?;
        // (few distinct languages: a list beats hashing each row's)
        let mut languages: Vec<(String, bool)> = Vec::new();
        if uses.is_empty() {
            return Ok(Set::new());
        }
        let uses: Vec<String> = uses.iter().map(i64::to_string).collect();
        let needles: Vec<String> = super::regex_literals::required_literals(pattern, 3)
            .iter()
            .map(|l| format!("\"{}\"", l.replace('"', "\"\"")))
            .collect();
        let narrowed = if needles.is_empty() {
            ""
        } else {
            " AND d.id IN (SELECT rowid FROM ix_text_item WHERE ix_text_item MATCH ?1)"
        };
        // With no literal to narrow by, every description in the language is tested: a
        // large edition keeps them as one table (`DisplayTexts`) and scans that.
        let kept = (needles.is_empty() && self.total >= DISPLAY_TEXT_MIN_CONCEPTS)
            .then_some(self.display_texts.as_ref())
            .flatten();
        if let Some((texts, path)) = kept {
            let table = match texts.get(path, lang) {
                Some(t) => t,
                None => {
                    let _span =
                        crate::trace::span(crate::trace::Kind::Rows, Some(&self.system), || {
                            format!("read the display texts in '{lang}' into a kept table")
                        });
                    let mut table = DisplayTable {
                        concepts: Vec::new(),
                        ends: Vec::new(),
                        text: String::new(),
                    };
                    let mut q = self
                        .db
                        .prepare_cached(&self.sql_owned(format!(
                            "SELECT d.concept_id,d.text,d.language FROM item d WHERE d.cs_id={{cs}} AND d.active=1 AND d.use_id IN ({})",
                            uses.join(",")
                        )))
                        .map_err(err)?;
                    let mut rows = q.query([]).map_err(err)?;
                    let mut n = 0usize;
                    while let Some(r) = rows.next().map_err(err)? {
                        n += 1;
                        if n.is_multiple_of(65536) {
                            self.check_control()?;
                        }
                        let Some(language) = r
                            .get_ref(2)
                            .map_err(err)?
                            .as_str_or_null()
                            .map_err(EditionError::storage)?
                        else {
                            continue;
                        };
                        let matches = match languages.iter().find(|(l, _)| l == language) {
                            Some(&(_, m)) => m,
                            None => {
                                let m = in_language
                                    .query_row(rusqlite::params![lang, language], |r| {
                                        r.get::<_, Option<bool>>(0)
                                    })
                                    .map_err(err)?
                                    .unwrap_or(false);
                                languages.push((language.to_owned(), m));
                                m
                            }
                        };
                        if !matches {
                            continue;
                        }
                        table.concepts.push(r.get(0).map_err(err)?);
                        table.text.push_str(
                            r.get_ref(1)
                                .map_err(err)?
                                .as_str()
                                .map_err(EditionError::storage)?,
                        );
                        table.ends.push(
                            u32::try_from(table.text.len())
                                .map_err(|_| EditionError::storage("display texts above 4 GiB"))?,
                        );
                    }
                    table.concepts.shrink_to_fit();
                    table.ends.shrink_to_fit();
                    table.text.shrink_to_fit();
                    let table = Arc::new(table);
                    texts.keep(path, lang, table.clone());
                    table
                }
            };
            let mut found: Vec<u64> = vec![0; self.total / 64 + 1];
            let mut hits = Vec::new();
            let mut start = 0usize;
            for (i, (&id, &end)) in table.concepts.iter().zip(&table.ends).enumerate() {
                let end = end as usize;
                let text = &table.text[start..end];
                start = end;
                if i.is_multiple_of(65536) {
                    self.check_control()?;
                }
                if id == 0 || id as usize > self.total {
                    continue;
                }
                let (word, mask) = (id as usize / 64, 1u64 << (id % 64));
                if found[word] & mask != 0 {
                    continue;
                }
                if re.is_match(text) {
                    found[word] |= mask;
                    hits.push(id);
                }
            }
            return Ok(Set::from_iter(hits));
        }
        let mut q = self
            .db
            .prepare_cached(&self.sql_owned(format!(
                "SELECT d.concept_id,d.text,d.language FROM item d WHERE d.cs_id={{cs}} AND d.active=1 AND d.use_id IN ({}){narrowed}",
                uses.join(",")
            )))
            .map_err(err)?;
        let mut rows = if needles.is_empty() {
            q.query([])
        } else {
            q.query([needles.join(" AND ")])
        }
        .map_err(err)?;
        let mut found: Vec<u64> = vec![0; self.total / 64 + 1];
        let mut hits = Vec::new();
        while let Some(r) = rows.next().map_err(err)? {
            let id: Id = r.get(0).map_err(err)?;
            if id == 0 || id as usize > self.total {
                continue;
            }
            let (word, mask) = (id as usize / 64, 1u64 << (id % 64));
            if found[word] & mask != 0 {
                continue;
            }
            let Some(language) = r
                .get_ref(2)
                .map_err(err)?
                .as_str_or_null()
                .map_err(EditionError::storage)?
            else {
                continue;
            };
            let matches = match languages.iter().find(|(l, _)| l == language) {
                Some(&(_, m)) => m,
                None => {
                    let m = in_language
                        .query_row(rusqlite::params![lang, language], |r| {
                            r.get::<_, Option<bool>>(0)
                        })
                        .map_err(err)?
                        .unwrap_or(false);
                    languages.push((language.to_owned(), m));
                    m
                }
            };
            if matches
                && re.is_match(
                    r.get_ref(1)
                        .map_err(err)?
                        .as_str()
                        .map_err(EditionError::storage)?,
                )
            {
                found[word] |= mask;
                hits.push(id);
            }
        }
        Ok(Set::from_iter(hits))
    }
}

/// Source concepts for evaluating a VCL `of` filter (`v.p`) on a native edition.
#[derive(Clone, Copy)]
pub(crate) enum EditionOfSource<'a> {
    All,
    Ids(&'a Set),
}

enum ExtProp {
    Catalog(i64),
    HierarchyChild(i64),
    LoincAncestor(i64),
}

impl Edition {
    /// The property a VCL `of` or set-valued `in` on `prop` reads (5.5.5): the one property a
    /// `filter` row that names `prop` with the operator `in` or `of` reads, or a pattern
    /// row's captured property (link, union, literal, both, or an inverse or closure of the
    /// hierarchy).
    fn resolve_ext_prop(&self, prop: &str) -> Option<ExtProp> {
        let (row, capture) = self.filter_rows().find_vcl(prop)?;
        let code = match row.reads.as_slice() {
            [super::filter_rows::Reads::Property(code)] => code.as_str(),
            [super::filter_rows::Reads::Capture] => capture?,
            _ => return None,
        };
        let cat = self.catalog();
        let p = cat.get(code)?;
        if cat.closure == Some(p.id) {
            return Some(ExtProp::LoincAncestor(p.id));
        }
        if let Some(h) = cat.hierarchy
            && p.inverse_of == Some(h)
        {
            return Some(ExtProp::HierarchyChild(h));
        }
        matches!(
            p.shape,
            format1::Shape::Link
                | format1::Shape::Union
                | format1::Shape::Literal
                | format1::Shape::Both
        )
        .then_some(ExtProp::Catalog(p.id))
    }

    /// The `filter` row that reads property `code` alone with the operator `in`.
    fn in_row(&self, code: &str) -> Option<&super::filter_rows::FilterRow> {
        self.filter_rows().0.iter().find(|r| {
            r.operators.iter().any(|o| o == "in")
                && matches!(r.reads.as_slice(), [super::filter_rows::Reads::Property(c)] if c == code)
        })
    }
    /// A link filter value may name its target by display (the row's `value_as_display`).
    fn by_display(&self, code: &str) -> bool {
        self.in_row(code).is_some_and(|r| r.value_as_display)
    }
    /// A value without the row's `value_prefix` (RxNorm `CUI:`).
    fn strip_value_prefix<'v>(&self, code: &str, value: &'v str) -> &'v str {
        match self.in_row(code).and_then(|r| r.value_prefix.as_deref()) {
            Some(prefix) => value.strip_prefix(prefix).unwrap_or(value),
            None => value,
        }
    }
    /// Whether this edition understands property `prop` for VCL `of` (`v.p`).
    pub(crate) fn understands_of(&self, prop: &str) -> bool {
        self.resolve_ext_prop(prop).is_some()
    }

    /// Whether this edition understands property `prop` for VCL set-valued `in`/`not-in`.
    pub(crate) fn understands_set_in(&self, prop: &str) -> bool {
        self.resolve_ext_prop(prop).is_some()
    }

    /// Whether `prop` is purely a literal-valued property in this edition.
    pub(crate) fn prop_is_literal(&self, prop: &str) -> bool {
        matches!(
            self.resolve_ext_prop(prop),
            Some(ExtProp::Catalog(pid))
                if self
                    .catalog()
                    .by_id
                    .get(&pid)
                    .is_some_and(|p| p.shape == format1::Shape::Literal)
        )
    }

    /// Collect target concept IDs of active property `prop` across `source` (`v.p`).
    pub(crate) fn of_targets(
        &self,
        prop: &str,
        source: EditionOfSource<'_>,
        raw_op: &str,
        raw_val: &str,
    ) -> Result<Set> {
        self.check_control()?;
        let Some(ep) = self.resolve_ext_prop(prop) else {
            return Err(EditionError::unsupported_filter(format!(
                "The filter \"{prop} {raw_op} {raw_val}\" is not understood or supported"
            )));
        };
        if matches!(source, EditionOfSource::Ids(s) if s.is_empty()) {
            return Ok(Set::new());
        }
        let out = match ep {
            ExtProp::LoincAncestor(pid) => self.forward_link_targets(pid, source)?,
            ExtProp::HierarchyChild(hpid) => self.inverse_link_targets(hpid, source)?,
            ExtProp::Catalog(pid) => {
                let p = self.catalog().by_id[&pid].clone();
                if let Some(orig_pid) = p.inverse_of {
                    self.inverse_link_targets(orig_pid, source)?
                } else {
                    match p.shape {
                        format1::Shape::Link => self.forward_link_targets(pid, source)?,
                        format1::Shape::Union => self.forward_union_targets(&p.members, source)?,
                        format1::Shape::Literal => self.literal_of_targets(pid, source)?,
                        format1::Shape::Both => {
                            let mut set = self.forward_link_targets(pid, source)?;
                            absorb(&mut set, self.literal_of_targets(pid, source)?);
                            set
                        }
                        _ => Set::new(),
                    }
                }
            }
        };
        self.within_listed(out)
    }

    fn forward_link_targets(&self, pid: i64, source: EditionOfSource<'_>) -> Result<Set> {
        match source {
            EditionOfSource::Ids(src) => self.sql_dot_targets(src, Some(&HashSet::from([pid]))),
            EditionOfSource::All => {
                if let Some(live) = self.listed_ids()? {
                    let mut stmt = self
                        .db
                        .prepare_cached(
                            "SELECT subject_id, target_id FROM link WHERE property_id=?1 AND active=1",
                        )
                        .map_err(err)?;
                    let mut rows = stmt.query([pid]).map_err(err)?;
                    let mut out = Vec::new();
                    let mut n = 0usize;
                    while let Some(r) = rows.next().map_err(err)? {
                        n += 1;
                        if n.is_multiple_of(16_384) {
                            self.check_control()?;
                        }
                        let subj: Id = r.get(0).map_err(err)?;
                        if live.contains(subj) {
                            out.push(r.get::<_, Id>(1).map_err(err)?);
                        }
                    }
                    return Ok(Set::from_iter(out));
                }
                let is_loinc_ancestor = self.catalog().closure == Some(pid);
                if !is_loinc_ancestor {
                    let mut stmt = self
                        .db
                        .prepare_cached(
                            "SELECT DISTINCT CAST(value AS INTEGER) FROM ix_set WHERE kind=5 AND property_id=?1 AND value_kind=1",
                        )
                        .map_err(err)?;
                    let mut rows = stmt.query([pid]).map_err(err)?;
                    let mut out = Vec::new();
                    let mut n = 0usize;
                    while let Some(r) = rows.next().map_err(err)? {
                        n += 1;
                        if n.is_multiple_of(8192) {
                            self.check_control()?;
                        }
                        out.push(r.get::<_, Id>(0).map_err(err)?);
                    }
                    return Ok(Set::from_iter(out));
                }
                let mut stmt = self
                    .db
                    .prepare_cached(
                        "SELECT DISTINCT target_id FROM link WHERE property_id=?1 AND active=1",
                    )
                    .map_err(err)?;
                let mut rows = stmt.query([pid]).map_err(err)?;
                let mut out = Vec::new();
                let mut n = 0usize;
                while let Some(r) = rows.next().map_err(err)? {
                    n += 1;
                    if n.is_multiple_of(16_384) {
                        self.check_control()?;
                    }
                    out.push(r.get::<_, Id>(0).map_err(err)?);
                }
                Ok(Set::from_iter(out))
            }
        }
    }

    fn forward_union_targets(&self, members: &[i64], source: EditionOfSource<'_>) -> Result<Set> {
        match source {
            EditionOfSource::Ids(src) => {
                let set: HashSet<i64> = members.iter().copied().collect();
                self.sql_dot_targets(src, Some(&set))
            }
            EditionOfSource::All => {
                let mut out = Set::new();
                for &pid in members {
                    self.check_control()?;
                    absorb(
                        &mut out,
                        self.forward_link_targets(pid, EditionOfSource::All)?,
                    );
                }
                Ok(out)
            }
        }
    }

    fn inverse_link_targets(&self, orig_pid: i64, source: EditionOfSource<'_>) -> Result<Set> {
        match source {
            EditionOfSource::All => self.posting(6, orig_pid, &0),
            EditionOfSource::Ids(src) => {
                let mut out = Set::new();
                for (i, id) in src.iter().enumerate() {
                    if i.is_multiple_of(64) {
                        self.check_control()?;
                    }
                    absorb(&mut out, self.posting(5, orig_pid, &id)?);
                }
                Ok(out)
            }
        }
    }

    fn literal_of_targets(&self, pid: i64, source: EditionOfSource<'_>) -> Result<Set> {
        let mut raw = HashSet::new();
        match source {
            EditionOfSource::All => {
                let mut stmt = self
                    .db
                    .prepare_cached(
                        "SELECT DISTINCT CAST(value AS TEXT) FROM literal WHERE property_id=?1 AND active=1",
                    )
                    .map_err(err)?;
                let mut rows = stmt.query([pid]).map_err(err)?;
                let mut n = 0usize;
                while let Some(r) = rows.next().map_err(err)? {
                    n += 1;
                    if n.is_multiple_of(8192) {
                        self.check_control()?;
                    }
                    if let Some(s) = r
                        .get_ref(0)
                        .map_err(err)?
                        .as_str_or_null()
                        .map_err(EditionError::storage)?
                    {
                        raw.insert(s.to_owned());
                    }
                }
            }
            EditionOfSource::Ids(src) => {
                let mut stmt = self
                    .db
                    .prepare_cached(
                        "SELECT DISTINCT CAST(l.value AS TEXT) FROM rarray(?1) j CROSS JOIN literal l ON l.subject_id=j.value WHERE l.property_id=?2 AND l.active=1",
                    )
                    .map_err(err)?;
                let mut iter = src.iter().peekable();
                while iter.peek().is_some() {
                    self.check_control()?;
                    let keys = sql_array(iter.by_ref().take(512));
                    let mut rows = stmt.query((keys.clone(), pid)).map_err(err)?;
                    while let Some(r) = rows.next().map_err(err)? {
                        if let Some(s) = r
                            .get_ref(0)
                            .map_err(err)?
                            .as_str_or_null()
                            .map_err(EditionError::storage)?
                        {
                            raw.insert(s.to_owned());
                        }
                    }
                }
            }
        }
        if raw.is_empty() {
            return Ok(Set::new());
        }
        let codes: Vec<String> = raw.into_iter().collect();
        let found = self.concept_ids(&codes)?;
        Ok(found.into_values().collect())
    }

    /// Select concepts whose property `prop` has a value in `targets` (or does not, when `negated`).
    pub(crate) fn prop_in_ids(
        &self,
        prop: &str,
        targets: &Set,
        negated: bool,
        raw_op: &str,
        raw_val: &str,
    ) -> Result<Set> {
        self.check_control()?;
        let Some(ep) = self.resolve_ext_prop(prop) else {
            return Err(EditionError::unsupported_filter(format!(
                "The filter \"{prop} {raw_op} {raw_val}\" is not understood or supported"
            )));
        };
        let hits = if targets.is_empty() {
            Set::new()
        } else {
            match ep {
                ExtProp::LoincAncestor(_) => {
                    let mut acc = Set::new();
                    for (i, tid) in targets.iter().enumerate() {
                        if i.is_multiple_of(64) {
                            self.check_control()?;
                        }
                        absorb(&mut acc, self.hierarchy_id(tid, false)?);
                    }
                    acc
                }
                ExtProp::HierarchyChild(hpid) => {
                    self.sql_dot_targets(targets, Some(&HashSet::from([hpid])))?
                }
                ExtProp::Catalog(pid) => {
                    let p = self.catalog().by_id[&pid].clone();
                    if let Some(orig_pid) = p.inverse_of {
                        let pids: HashSet<i64> = match self.catalog().by_id.get(&orig_pid) {
                            Some(orig) if !orig.members.is_empty() => {
                                orig.members.iter().copied().collect()
                            }
                            _ => HashSet::from([orig_pid]),
                        };
                        self.sql_dot_targets(targets, Some(&pids))?
                    } else {
                        match p.shape {
                            format1::Shape::Link => self.link_prop_in_ids(&[pid], targets)?,
                            format1::Shape::Union => self.link_prop_in_ids(&p.members, targets)?,
                            format1::Shape::Literal => {
                                let id_vec: Vec<Id> = targets.iter().collect();
                                let codes: HashSet<String> =
                                    self.codes_of(&id_vec)?.into_iter().collect();
                                self.literal_prop_in_values(pid, &p.code, &codes)?
                            }
                            format1::Shape::Both => {
                                let mut acc = self.link_prop_in_ids(&[pid], targets)?;
                                let id_vec: Vec<Id> = targets.iter().collect();
                                let codes: HashSet<String> =
                                    self.codes_of(&id_vec)?.into_iter().collect();
                                absorb(
                                    &mut acc,
                                    self.literal_prop_in_values(pid, &p.code, &codes)?,
                                );
                                acc
                            }
                            _ => Set::new(),
                        }
                    }
                }
            }
        };
        let out = if negated {
            &self.universe() - &hits
        } else {
            hits
        };
        self.within_listed(out)
    }

    /// Select concepts whose property `prop` matches any code in `values` (or does not, when
    /// `negated`). Handles both literal properties and cross-system/code-list target sets.
    pub(crate) fn prop_in_values(
        &self,
        prop: &str,
        values: &HashSet<String>,
        negated: bool,
        raw_op: &str,
        raw_val: &str,
    ) -> Result<Set> {
        self.check_control()?;
        let Some(ep) = self.resolve_ext_prop(prop) else {
            return Err(EditionError::unsupported_filter(format!(
                "The filter \"{prop} {raw_op} {raw_val}\" is not understood or supported"
            )));
        };
        if let ExtProp::Catalog(pid) = ep {
            let p = self.catalog().by_id[&pid].clone();
            if p.shape == format1::Shape::Literal {
                let hits = self.literal_prop_in_values(pid, &p.code, values)?;
                let out = if negated {
                    &self.universe() - &hits
                } else {
                    hits
                };
                return self.within_listed(out);
            }
            if p.shape == format1::Shape::Both {
                let mut target_ids = Set::new();
                for (i, val) in values.iter().enumerate() {
                    if i.is_multiple_of(128) {
                        self.check_control()?;
                    }
                    target_ids.extend(self.target_ids(
                        self.strip_value_prefix(&p.code, val),
                        self.by_display(&p.code),
                    )?);
                }
                let mut hits = self.link_prop_in_ids(&[pid], &target_ids)?;
                absorb(
                    &mut hits,
                    self.literal_prop_in_values(pid, &p.code, values)?,
                );
                let out = if negated {
                    &self.universe() - &hits
                } else {
                    hits
                };
                return self.within_listed(out);
            }
        }
        let code = match &ep {
            ExtProp::Catalog(pid) => self.catalog().by_id[pid].code.clone(),
            _ => prop.to_owned(),
        };
        let by_display = self.by_display(&code);
        let mut target_ids = Set::new();
        for (i, val) in values.iter().enumerate() {
            if i.is_multiple_of(128) {
                self.check_control()?;
            }
            target_ids.extend(self.target_ids(self.strip_value_prefix(&code, val), by_display)?);
        }
        self.prop_in_ids(prop, &target_ids, negated, raw_op, raw_val)
    }

    fn link_prop_in_ids(&self, pids: &[i64], targets: &Set) -> Result<Set> {
        let mut hits = Set::new();
        if targets.len() <= 256 {
            for &pid in pids {
                for (i, tid) in targets.iter().enumerate() {
                    if i.is_multiple_of(64) {
                        self.check_control()?;
                    }
                    absorb(&mut hits, self.posting(5, pid, &tid)?);
                }
            }
            return Ok(hits);
        }
        let mut stmt = self
            .db
            .prepare_cached(
                "SELECT CAST(value AS INTEGER), data FROM ix_set WHERE kind=5 AND property_id=?1 AND value_kind=1",
            )
            .map_err(err)?;
        let mut ids = Vec::new();
        for &pid in pids {
            let mut rows = stmt.query([pid]).map_err(err)?;
            let mut n = 0usize;
            while let Some(r) = rows.next().map_err(err)? {
                n += 1;
                if n.is_multiple_of(1024) {
                    self.check_control()?;
                }
                let tid: Id = r.get(0).map_err(err)?;
                if targets.contains(&tid) {
                    bitmap::visit(
                        r.get_ref(1)
                            .map_err(err)?
                            .as_blob()
                            .map_err(EditionError::storage)?,
                        |id| ids.push(id),
                    )
                    .map_err(EditionError::storage)?;
                }
            }
        }
        Ok(Set::from_iter(ids))
    }

    fn literal_prop_in_values(
        &self,
        pid: i64,
        name: &str,
        values: &HashSet<String>,
    ) -> Result<Set> {
        if values.is_empty() {
            return Ok(Set::new());
        }
        let mut result = Set::new();
        let ci = !self.in_row(name).is_some_and(|r| r.value_exact);
        let default_value = self
            .config
            .reading
            .compatibility
            .missing_value_filters_as
            .get(name)
            .cloned();
        if values.len() <= 256 {
            for (i, raw) in values.iter().enumerate() {
                if i.is_multiple_of(64) {
                    self.check_control()?;
                }
                let val = if !self.value_labels_of(name).is_empty() {
                    self.value_labels_of(name)
                        .iter()
                        .find(|(_, label)| label == raw)
                        .map_or(raw.as_str(), |(code, _)| code.as_str())
                } else {
                    raw.as_str()
                };
                if default_value.as_deref() == Some(val) {
                    result.absorb(&self.universe() - &self.posting(6, pid, &0)?);
                }
                absorb(&mut result, self.posting(5, pid, &val)?);
                if ci && val.bytes().any(|b| b.is_ascii_alphabetic()) {
                    for other in self.literal_case_variants(pid, val)? {
                        absorb(&mut result, self.posting(5, pid, &other)?);
                    }
                }
            }
            return Ok(result);
        }
        if default_value.as_ref().is_some_and(|d| values.contains(d)) {
            result.absorb(&self.universe() - &self.posting(6, pid, &0)?);
        }
        let lower: Option<HashSet<String>> =
            ci.then(|| values.iter().map(|s| s.to_ascii_lowercase()).collect());
        let mut stmt = self
            .db
            .prepare_cached(
                "SELECT CAST(value AS TEXT), data FROM ix_set WHERE kind=5 AND property_id=?1 AND value_kind=2",
            )
            .map_err(err)?;
        let mut rows = stmt.query([pid]).map_err(err)?;
        let mut ids = Vec::new();
        let mut n = 0usize;
        while let Some(r) = rows.next().map_err(err)? {
            n += 1;
            if n.is_multiple_of(1024) {
                self.check_control()?;
            }
            let val = r
                .get_ref(0)
                .map_err(err)?
                .as_str()
                .map_err(EditionError::storage)?;
            let matched = match &lower {
                Some(l) => l.contains(&val.to_ascii_lowercase()),
                None => values.contains(val),
            };
            if matched {
                bitmap::visit(
                    r.get_ref(1)
                        .map_err(err)?
                        .as_blob()
                        .map_err(EditionError::storage)?,
                    |id| ids.push(id),
                )
                .map_err(EditionError::storage)?;
            }
        }
        absorb(&mut result, Set::from_iter(ids));
        Ok(result)
    }
}

#[cfg(test)]
mod regex_point_tests {
    use super::*;

    /// A single validation's regex test of one concept (`regex_point`, task 163) agrees with
    /// membership of the filter's whole selection, for concepts inside and outside it.
    #[test]
    #[ignore = "requires the pinned SNOMED CT and LOINC fixtures"]
    fn a_point_regex_test_agrees_with_the_selection() {
        let dir = crate::edition::test_fixtures_dir();
        // (only filters the file's rows understand: `code regex` is not understood on
        // SNOMED CT or LOINC, as on the files before this revision, and a SNOMED CT attribute
        // takes `=` alone, section 11 row 8; LOINC `parent` reads a link's target displays)
        let cases = [
            ("sct-intl-20260701-lo.db", "display", ".*[Hh]eart.*"),
            ("sct-intl-20260701-lo.db", "display", "(a|aa)+$"),
            ("sct-intl-20260701-lo.db", "display", "Diabetes.*"),
            ("sct-intl-20260701-lo.db", "effectiveTime", "2002.*"),
            ("sct-intl-20260701-lo.db", "definitionStatusId", "Def.*"),
            ("loinc-2.83-ko.db", "COMPONENT", ".*ose.*"),
            ("loinc-2.83-ko.db", "SCALE_TYP", "Q.*"),
            ("loinc-2.83-ko.db", "parent", ".*[Gg]lucose.*"),
        ];
        for (file, prop, pattern) in cases {
            let ed = Edition::open(&dir.join(file)).unwrap();
            let f = serde_json::json!({"property": prop, "op": "regex", "value": pattern});
            let selected = ed.filter(&f).unwrap();
            let mut ids: Vec<Id> = selected
                .iter()
                .step_by((selected.len() / 300).max(1))
                .collect();
            let mut x: u64 = 163;
            for _ in 0..600 {
                x = x
                    .wrapping_mul(6364136223846793005)
                    .wrapping_add(1442695040888963407);
                ids.push(1 + (x >> 33) as Id % ed.total as Id);
            }
            let mut inside = 0;
            for id in ids {
                let point = ed.regex_point(&f, id).unwrap().expect("a point test");
                assert_eq!(
                    point,
                    selected.contains(&id),
                    "{file} {prop} {pattern} id {id}"
                );
                inside += point as usize;
            }
            assert!(inside > 0 || selected.is_empty(), "{file} {prop} {pattern}");
        }
    }
}
