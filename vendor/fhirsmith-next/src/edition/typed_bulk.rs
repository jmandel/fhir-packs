//! Projected reads, set windows and ECL targets.
use super::{
    Edition, EditionError, Id, Result, Set, bitmap, err, expression_syntax, sql_array, typed,
};
use crate::fact::{Fact, PropValue, Property, Text};
use rusqlite::params;
use serde_json::Value;
use std::collections::{HashMap, HashSet};

/// A page's displays in page order, retained through HTTP serialization: the display texts
/// read from SQLite in one statement, kept as strings (no JSON value per row).
pub(crate) struct MappedDisplays(Vec<Option<String>>);

impl MappedDisplays {
    pub(crate) fn iter(&self) -> impl ExactSizeIterator<Item = Option<&str>> {
        self.0.iter().map(Option::as_deref)
    }
}

impl Edition {
    pub(crate) fn bulk_flat_expansion(
        &self,
        codes: &[String],
    ) -> Result<Option<HashMap<String, Fact>>> {
        self.flat_expansion_rows_with_ids(codes, None, |_, fact| fact)
    }
    /// `bulk_flat_expansion` using already-known local concept IDs (bypasses `KEPT_ROWS`).
    pub(crate) fn bulk_flat_expansion_by_ids(
        &self,
        codes: &[String],
        ids: &[Id],
    ) -> Result<Option<HashMap<String, Fact>>> {
        if codes.len() != ids.len() || self.config.aliases {
            return self.bulk_flat_expansion(codes);
        }
        self.flat_expansion_rows_with_ids(codes, Some(ids), |_, fact| fact)
    }
    /// `bulk_flat_expansion` with each row's concept id.
    pub(super) fn flat_expansion(
        &self,
        codes: &[String],
    ) -> Result<Option<HashMap<String, (Id, Fact)>>> {
        self.flat_expansion_rows_with_ids(codes, None, |id, fact| (id, fact))
    }

    fn supports_flat_expansion(&self) -> bool {
        self.config.flat_rows_from_concepts
    }

    /// Ordered codes and displays for the flat wire path directly from local concept IDs:
    /// one sorted B-tree scan on `concept`, no intermediate `codes()` read, no `KEPT_ROWS`
    /// ceiling, and no `concept_ids` table rescan. Decline if any row is inactive or needs
    /// a non-active LOINC STATUS property.
    pub(crate) fn mapped_expansion_codes_and_displays(
        &self,
        ids: &[Id],
    ) -> Result<Option<typed::MappedCodeDisplays>> {
        if !self.supports_flat_expansion()
            || self.config.aliases
            || !self.config.expansion_properties.is_empty()
        {
            return Ok(None);
        }
        if ids.is_empty() {
            return Ok(Some(typed::MappedCodeDisplays(Vec::new())));
        }
        let status_pid = self.config.property_names.status_pid();
        let mut sorted = ids.to_vec();
        sorted.sort_unstable();
        sorted.dedup();
        let sql = if status_pid.is_some() {
            "SELECT c.id,c.code,c.display,c.active,(SELECT cast(l.value AS text) FROM literal l WHERE l.subject_id=c.id AND l.property_id=+?2 AND l.active=1 ORDER BY l.value LIMIT 1) FROM rarray(?1) j CROSS JOIN concept c ON c.id=j.value"
        } else {
            "SELECT c.id,c.code,c.display,c.active,NULL FROM rarray(?1) j CROSS JOIN concept c ON c.id=j.value"
        };
        let mut stmt = self.db.prepare_cached(sql).map_err(err)?;
        type CodeDisplayRow = (Id, Option<(String, Option<String>)>);
        let mut read: Vec<CodeDisplayRow> = Vec::with_capacity(sorted.len());
        for chunk in sorted.chunks(4096) {
            self.check_control()?;
            let keys = sql_array(chunk.iter().copied());
            let mut rows = match status_pid {
                Some(pid) => stmt.query((keys.clone(), pid)),
                None => stmt.query([keys]),
            }
            .map_err(err)?;
            typed::mark(9, 1);
            let mut n = 0;
            while let Some(row) = rows.next().map_err(err)? {
                let id = row.get::<_, Id>(0).map_err(err)?;
                if chunk.get(n) != Some(&id) {
                    return Ok(None);
                }
                n += 1;
                let active: bool = row.get(3).map_err(err)?;
                let has_status = row
                    .get_ref(4)
                    .map_err(err)?
                    .as_str_or_null()
                    .map_err(EditionError::storage)?
                    .is_some_and(|s| !s.eq_ignore_ascii_case("active") && s != "NotStated");
                if !active || has_status {
                    return Ok(None);
                }
                let code: String = row.get(1).map_err(err)?;
                let display: Option<String> = row.get(2).map_err(err)?;
                read.push((id, Some((code, display))));
            }
            if n != chunk.len() {
                return Ok(None);
            }
        }
        let unique = sorted.len() == ids.len();
        let mut out = Vec::with_capacity(ids.len());
        if unique && ids.windows(2).all(|w| w[0] < w[1]) {
            for (_, pair) in read {
                if let Some(pair) = pair {
                    out.push(pair);
                }
            }
        } else {
            for &id in ids {
                let Ok(at) = read.binary_search_by_key(&id, |r| r.0) else {
                    return Ok(None);
                };
                if unique {
                    let Some(pair) = read[at].1.take() else {
                        return Ok(None);
                    };
                    out.push(pair);
                } else {
                    let Some(pair) = &read[at].1 else {
                        return Ok(None);
                    };
                    out.push(pair.clone());
                }
            }
        }
        if !ids.is_empty() {
            self.note_content();
        }
        Ok(Some(typed::MappedCodeDisplays(out)))
    }

    /// Ordered displays for the wire path. Decline if any row needs a status property,
    /// alias or expression treatment; the ordinary expansion handles those rows.
    pub(crate) fn mapped_expansion_displays<'a>(
        &self,
        codes: impl ExactSizeIterator<Item = &'a str>,
    ) -> Result<Option<MappedDisplays>> {
        if !self.supports_flat_expansion()
            || self.config.aliases
            || !self.config.expansion_properties.is_empty()
        {
            return Ok(None);
        }
        self.read_expansion_displays(codes)
    }

    /// `mapped_expansion_displays`: the page's concept ids (those this request has already
    /// read, else by code), then their display, activity and (LOINC) STATUS in one statement
    /// in page order.
    fn read_expansion_displays<'a>(
        &self,
        codes: impl ExactSizeIterator<Item = &'a str>,
    ) -> Result<Option<MappedDisplays>> {
        let codes: Vec<&str> = codes.collect();
        if self.config.snomed_grammar && codes.iter().any(|code| expression_syntax(code)) {
            return Ok(None);
        }
        let known: Option<Vec<Id>> = typed::Provider(self).with_known(|known| {
            codes
                .iter()
                .map(|code| known?.get(*code).copied())
                .collect()
        });
        let ids = match known {
            Some(ids) => ids,
            None => {
                let found =
                    self.concept_ids(&codes.iter().map(|c| (*c).to_owned()).collect::<Vec<_>>())?;
                let Some(ids) = codes.iter().map(|code| found.get(*code).copied()).collect() else {
                    return Ok(None);
                };
                ids
            }
        };
        let status_pid = self.config.property_names.status_pid();
        if status_pid.is_none()
            && let Some(rows) = typed::Provider(self).take_read_rows(&ids)
        {
            // (the rows the page's codes were read with)
            if rows.iter().any(|(_, active)| !active) {
                return Ok(None);
            }
            if !rows.is_empty() {
                self.note_content();
            }
            return Ok(Some(MappedDisplays(
                rows.into_iter().map(|(display, _)| display).collect(),
            )));
        }
        let sql = if status_pid.is_some() {
            "SELECT c.id,c.display,c.active,(SELECT cast(l.value AS text) FROM literal l WHERE l.subject_id=c.id AND l.property_id=+?2 AND l.active=1 ORDER BY l.value LIMIT 1) FROM rarray(?1) j CROSS JOIN concept c ON c.id=j.value"
        } else {
            "SELECT c.id,c.display,c.active,NULL FROM rarray(?1) j CROSS JOIN concept c ON c.id=j.value"
        };
        let mut stmt = self.db.prepare_cached(sql).map_err(err)?;
        let mut texts = Vec::with_capacity(ids.len());
        for chunk in ids.chunks(4096) {
            self.check_control()?;
            let keys = sql_array(chunk.iter().copied());
            let mut rows = match status_pid {
                Some(pid) => stmt.query((keys.clone(), pid)),
                None => stmt.query([keys]),
            }
            .map_err(err)?;
            typed::mark(9, 1);
            let mut n = 0;
            while let Some(row) = rows.next().map_err(err)? {
                // (the array is read in order and each id is one concept row: page order)
                if chunk.get(n) != Some(&row.get::<_, Id>(0).map_err(err)?) {
                    return Ok(None);
                }
                n += 1;
                let active: bool = row.get(2).map_err(err)?;
                let has_status = row
                    .get_ref(3)
                    .map_err(err)?
                    .as_str_or_null()
                    .map_err(EditionError::storage)?
                    .is_some_and(|s| !s.eq_ignore_ascii_case("active") && s != "NotStated");
                if !active || has_status {
                    return Ok(None);
                }
                texts.push(row.get::<_, Option<String>>(1).map_err(err)?);
            }
            if n != chunk.len() {
                return Ok(None);
            }
        }
        if !texts.is_empty() {
            self.note_content();
        }
        Ok(Some(MappedDisplays(texts)))
    }

    fn flat_expansion_rows_with_ids<T>(
        &self,
        codes: &[String],
        given_ids: Option<&[Id]>,
        output: impl Fn(Id, Fact) -> T,
    ) -> Result<Option<HashMap<String, T>>> {
        if !self.supports_flat_expansion()
            || (self.config.snomed_grammar && codes.iter().any(|code| expression_syntax(code)))
        {
            return Ok(None);
        }
        let code_query = self.sql("SELECT c.id,c.code,c.display,c.active FROM concept c WHERE c.cs_id={cs} AND c.code IN rarray(?1)");
        // The status literal (LOINC STATUS) is always part of a plain expansion when other than active.
        // Use first typed literal in provider order, preserving its original spelling.
        let status_pid = self.config.property_names.status.as_ref();
        let status_name = status_pid.and(self.config.property_names.status_name());
        // (by the ids passed in or read by this request: a join on the concept rowid,
        // no code index probe per row)
        let memo_known: Option<Vec<Id>> = if given_ids.is_some() || self.config.aliases {
            None
        } else {
            typed::Provider(self)
                .with_known(|known| codes.iter().map(|code| known?.get(code).copied()).collect())
        };
        let known: Option<&[Id]> = given_ids.or(memo_known.as_deref());
        let sql = match (status_pid.is_some(), known.is_some()) {
            (true, false) => self.sql("SELECT c.id,c.code,c.display,c.active,(SELECT cast(l.value AS text) FROM literal l WHERE l.subject_id=c.id AND l.property_id=+?2 AND l.active=1 ORDER BY l.value LIMIT 1) FROM concept c WHERE c.cs_id={cs} AND c.code IN rarray(?1)"),
            (false, false) => code_query,
            (true, true) => {
                "SELECT c.id,c.code,c.display,c.active,(SELECT cast(l.value AS text) FROM literal l WHERE l.subject_id=c.id AND l.property_id=+?2 AND l.active=1 ORDER BY l.value LIMIT 1) FROM rarray(?1) j CROSS JOIN concept c ON c.id=j.value"
            }
            (false, true) => "SELECT c.id,c.code,c.display,c.active FROM rarray(?1) j CROSS JOIN concept c ON c.id=j.value",
        };
        let mut stmt = self.db.prepare_cached(sql).map_err(err)?;
        let mut out = HashMap::new();
        for (n, chunk) in codes.chunks(512).enumerate() {
            self.check_control()?;
            let keys = match known {
                Some(ids) => sql_array(ids[n * 512..n * 512 + chunk.len()].iter().copied()),
                None => sql_array(chunk.iter().cloned()),
            };
            let mut rows = match status_pid {
                Some((pid, _)) => stmt.query((keys.clone(), pid)),
                None => stmt.query([keys]),
            }
            .map_err(err)?;
            typed::mark(9, 1);
            while let Some(row) = rows.next().map_err(err)? {
                let code: String = row.get(1).map_err(err)?;
                let mut v = flat_fact(
                    &code,
                    row.get::<_, Option<String>>(2).map_err(err)?,
                    row.get(3).map_err(err)?,
                );
                if let Some(name) = status_name
                    && let Some(status) = row.get::<_, Option<String>>(4).map_err(err)?
                {
                    v.properties = Some(vec![Property::new(
                        Text::copy(name),
                        PropValue::String(status.into()),
                    )]);
                }
                out.insert(code, output(row.get::<_, Id>(0).map_err(err)?, v));
            }
        }
        if !out.is_empty() {
            self.note_content();
        }
        Ok(Some(out))
    }

    // Without an independent walk order, the native edition declares ascending
    // concept ID order for equality selections. Stream its immutable posting.
    pub(super) fn sql_posting_window(
        &self,
        filters: &[Value],
        active: bool,
        text: Option<&str>,
        offset: usize,
        count: usize,
    ) -> Result<Option<(usize, Vec<Id>)>> {
        if self.walk.is_some()
            || !self.config.unlisted.is_empty()
            || text.is_some_and(|t| !t.is_empty())
        {
            return Ok(None);
        }
        // FHIRsmith's order is by code as a string, not by concept ID (`stored_rank`).
        if self.parity.expansion_order && self.config.js_order.code_text {
            return Ok(None);
        }
        let [f] = filters else { return Ok(None) };
        if f["op"] != "=" {
            return Ok(None);
        }
        let (Some(p), Some(val)) = (f["property"].as_str(), f["value"].as_str()) else {
            return Ok(None);
        };
        // Only a filter row that reads one link or literal property by its value, with no
        // other rule (the row's `value_prefix` removed, 5.5.2): its selection is that
        // property's posting for the value. Anything else is the general path's.
        let is_code = |x: &str| self.id(x).ok().flatten().is_some();
        let Some(routed) = self.filter_rows().route(p, "=", val, is_code) else {
            return Ok(None);
        };
        let [r] = routed.as_slice() else {
            return Ok(None);
        };
        let row = r.row;
        let [super::filter_rows::Reads::Property(code)] = row.reads.as_slice() else {
            return Ok(None);
        };
        if row.value_as_display || !row.where_literal.is_empty() || row.then_link.is_some() {
            return Ok(None);
        }
        let Some(prop) = self.catalog().get(code) else {
            return Ok(None);
        };
        let Some((pid, _)) = self.props.get(code.as_str()) else {
            return Ok(None);
        };
        let [val] = r.values.as_slice() else {
            return Ok(None);
        };
        let mut stmt = self
            .db
            .prepare_cached(self.sql("SELECT data FROM ix_set WHERE kind=5 AND property_id=+?1 AND value=+?2 AND value_kind=+?3"))
            .map_err(err)?;
        let value = match prop.shape {
            // a link's target, by its code
            super::format1::Shape::Link => {
                let Some(id) = typed::Provider(self).resolve(val)? else {
                    return Ok(Some((0, vec![])));
                };
                rusqlite::types::Value::Integer(id.into())
            }
            // a literal value with no label and no reading of a missing value (5.5.4)
            super::format1::Shape::Literal
                if self.value_labels_of(code).is_empty()
                    && !self
                        .config
                        .reading
                        .compatibility
                        .missing_value_filters_as
                        .contains_key(code.as_str()) =>
            {
                // (a value stored in another case is matched too: the general path)
                if !row.value_exact && !self.literal_case_variants(*pid, val)?.is_empty() {
                    return Ok(None);
                }
                rusqlite::types::Value::Text((*val).into())
            }
            _ => return Ok(None),
        };
        self.check_control()?;
        let vk = self.catalog().value_kind(5, *pid);
        let mut rows = { stmt.query(params![pid, value, vk]) }.map_err(err)?;
        typed::mark(10, 1);
        let Some(row) = rows.next().map_err(err)? else {
            return Ok(Some((0, vec![])));
        };
        let blob = row
            .get_ref(0)
            .map_err(err)?
            .as_blob()
            .map_err(EditionError::storage)?;
        let last = if active { self.active } else { self.total } as Id;
        let end = offset.saturating_add(count);
        let mut total = 0usize;
        let mut result = Vec::new();
        bitmap::checked_ranges(
            blob,
            || self.check_control(),
            |lo, hi| {
                let hi = hi.min(last);
                if lo > hi {
                    return;
                }
                let next = total + (hi - lo + 1) as usize;
                let start = offset.max(total);
                let stop = end.min(next);
                if start < stop {
                    result.extend((lo + (start - total) as Id)..=(lo + (stop - total - 1) as Id));
                }
                total = next;
            },
        )?;
        Ok(Some((total, result)))
    }

    pub(super) fn sql_dot_targets(
        &self,
        source: &Set,
        properties: Option<&HashSet<i64>>,
    ) -> Result<Set> {
        if let Some(ns) = properties
            && let Some(targets) = self.dot_targets_by_postings(source, ns)?
        {
            return Ok(targets);
        }
        self.dot_targets_by_links(source, properties)
    }
    /// `sql_dot_targets` from the sources' links.
    pub(super) fn dot_targets_by_links(
        &self,
        source: &Set,
        properties: Option<&HashSet<i64>>,
    ) -> Result<Set> {
        // the attributes named (is-a among them when named), else those a wildcard names
        // (catalog `refinable`, the hierarchy among them); `+l.property_id` for the list: a
        // subject's few links are read and tested, not one seek per refinable property
        let sql = self.sql_owned(match properties {
            Some(_) => "SELECT DISTINCT l.target_id FROM rarray(?1) j CROSS JOIN link l ON l.subject_id=j.value WHERE l.active=1 AND l.property_id IN rarray(?2)".to_owned(),
            None => format!(
                "SELECT DISTINCT l.target_id FROM rarray(?1) j CROSS JOIN link l ON l.subject_id=j.value WHERE l.active=1 AND +l.property_id IN ({})",
                self.wildcard_link_list(),
            ),
        });
        let mut stmt = self.db.prepare_cached(&sql).map_err(err)?;
        let names = properties.map(|p| sql_array(p.iter().copied()));
        // (targets in link order, across chunks: sorted once)
        let mut result = Vec::new();
        let mut iter = source.iter().peekable();
        while iter.peek().is_some() {
            self.check_control()?;
            let keys = sql_array(iter.by_ref().take(512));
            let mut rows = match &names {
                Some(p) => stmt.query((keys.clone(), p)),
                None => stmt.query([keys]),
            }
            .map_err(err)?;
            typed::mark(11, 1);
            while let Some(row) = rows.next().map_err(err)? {
                result.push(row.get(0).map_err(err)?);
            }
        }
        Ok(result.into_iter().collect())
    }
}

impl Edition {
    /// `sql_dot_targets` of named refinable link attributes from their stored `attribute =
    /// value` postings (kind 5: the subjects of a value's active links): the values whose
    /// posting holds a source. Read while it costs less than reading the sources' links
    /// (about one posting row, or fifty members, against one link seek per source and
    /// attribute); None when it would cost more, or an attribute is not a plain refinable link.
    pub(super) fn dot_targets_by_postings(
        &self,
        source: &Set,
        names: &HashSet<i64>,
    ) -> Result<Option<Set>> {
        let cat = self.catalog();
        if names.is_empty()
            || !names.iter().all(|pid| {
                cat.by_id.get(pid).is_some_and(|p| {
                    p.shape == super::format1::Shape::Link
                        && p.members.is_empty()
                        && p.refinable
                        && !p.subsumption
                })
            })
        {
            return Ok(None);
        }
        let budget = source.len().saturating_mul(names.len());
        let mut spent = 0usize;
        let mut targets = Vec::new();
        let mut stmt = self
            .db
            .prepare_cached(
                "SELECT CAST(value AS INTEGER),data FROM ix_set WHERE kind=5 AND property_id=?1 AND value_kind=1",
            )
            .map_err(err)?;
        for pid in names {
            let mut rows = stmt.query([pid]).map_err(err)?;
            while let Some(row) = rows.next().map_err(err)? {
                let blob = row
                    .get_ref(1)
                    .map_err(err)?
                    .as_blob()
                    .map_err(EditionError::storage)?;
                spent +=
                    1 + bitmap::declared_cardinality(blob).map_err(EditionError::storage)? / 50;
                if spent > budget {
                    return Ok(None);
                }
                if spent.is_multiple_of(1024) {
                    self.check_control()?;
                }
                let mut held = false;
                bitmap::visit_chunks(blob, |chunk| {
                    if held {
                        return;
                    }
                    held = match chunk {
                        bitmap::Chunk::Range(lo, hi) => (lo..=hi).any(|id| source.contains(&id)),
                        bitmap::Chunk::Word(base, mut word) => {
                            let mut any = false;
                            while word != 0 && !any {
                                any = source.contains(&(base | word.trailing_zeros()));
                                word &= word - 1;
                            }
                            any
                        }
                    };
                })
                .map_err(EditionError::storage)?;
                if held {
                    targets.push(row.get::<_, Id>(0).map_err(err)?);
                }
            }
        }
        Ok(Some(targets.into_iter().collect()))
    }
}

fn flat_fact(code: &str, display: Option<String>, active: bool) -> Fact {
    Fact {
        code: Some(Text::copy(code)),
        inactive: Some(!active),
        display: display.map(Text::from),
        ..Fact::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn editions() -> PathBuf {
        crate::edition::test_editions_dir()
    }

    /// Which files read flat expansion rows from their concept rows, and display-only rows
    /// from their items in the display languages, follows from the files' facts
    /// (`flat_rows_from_concepts`, `display_rows_from_language_items`), whatever the system;
    /// where the fast read is taken it gives each row the display and status of the whole read.
    #[test]
    #[ignore = "requires the installed edition files"]
    fn flat_rows_follow_the_file_facts() {
        let dir = editions();
        for (file, flat, display) in [
            ("sct-intl-20250201.db", true, true),
            ("loinc-2.83.db", true, true),
            // (a `status` literal: cs-rxnorm.js status, never reported)
            ("rxnorm-03022026.db", false, false),
            ("omop-20240716.db", true, true),
            ("unii-2024-06-22.db", true, true),
            // (alternate codes)
            ("ndc-20261117-t1.db", false, false),
            // (a `reading` row)
            ("icd11-mms-2026-01-t1.db", false, false),
        ] {
            let ed = Edition::open(&dir.join(file)).unwrap();
            assert_eq!(
                (
                    ed.config.flat_rows_from_concepts,
                    ed.config.display_rows_from_language_items
                ),
                (flat, display),
                "{file}"
            );
            if !flat {
                continue;
            }
            let codes: Vec<String> = ed
                .db
                .prepare("SELECT code FROM concept ORDER BY id LIMIT 200")
                .unwrap()
                .query_map([], |r| r.get(0))
                .unwrap()
                .collect::<rusqlite::Result<_>>()
                .unwrap();
            let whole = ed.facts(&codes).unwrap();
            let Some(rows) = ed.bulk_flat_expansion(&codes).unwrap() else {
                panic!("{file}: no flat rows");
            };
            assert_eq!(rows.len(), codes.len(), "{file}");
            for (code, row) in &rows {
                let fact = &whole[code];
                assert_eq!(row.display(), fact.display(), "{file} {code}");
                assert_eq!(row.is_inactive(), fact.is_inactive(), "{file} {code}");
            }
        }
    }
}
