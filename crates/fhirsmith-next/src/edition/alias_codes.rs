//! Aliases that are codes of their own (`alias.answer` = `as-written`) in filters.
//!
//! An alias reports its concept's properties, except the `alias.literals`, which it reports
//! with its own values. A filter on one of those properties is evaluated against the alias's
//! value, any other filter against its concept. Aliases are listed only by a selection with a
//! filter on an alias literal that they pass: the concepts it selects come first, then the
//! aliases, in the order of their concepts. (FHIRsmith's NDC provider, the one such edition,
//! lists the 11 digit codes for `code-type = 11-digit` only, though an 11 digit code is a
//! member of every selection its package is in, except `code-type` ones.)
use super::{Edition, EditionError, Id, Result, err, sql_array};
use serde_json::Value;
use std::collections::HashMap;

fn field<'a>(f: &'a Value, key: &str) -> &'a str {
    f[key].as_str().unwrap_or("")
}

impl Edition {
    /// The value an alias reports for `property` (`{code}`: its concept's code), when the
    /// edition answers aliases as written.
    fn alias_literal(&self, property: &str) -> Option<&str> {
        if !self.config.alias_as_written {
            return None;
        }
        self.config
            .alias_literals
            .iter()
            .find(|(p, _)| p == property)
            .map(|(_, v)| v.as_str())
    }
    pub(super) fn has_alias_literal_filter(&self, filters: &[Value]) -> bool {
        filters
            .iter()
            .any(|f| self.alias_literal(field(f, "property")).is_some())
    }
    /// Split `filters` for an alias of `canonical`: false when a filter on an alias literal
    /// rejects it, else the filters left to evaluate against the concept.
    pub(super) fn alias_filters(
        &self,
        canonical: &str,
        filters: &[Value],
    ) -> Result<Option<Vec<Value>>> {
        let mut rest = Vec::with_capacity(filters.len());
        for f in filters {
            match self.alias_literal(field(f, "property")) {
                Some(template) => {
                    let value = template.replace("{code}", canonical);
                    let pass = crate::indexed::literal(
                        std::iter::once(value),
                        field(f, "op"),
                        field(f, "value"),
                    )
                    .map_err(EditionError::unsupported)?;
                    if !pass {
                        return Ok(None);
                    }
                }
                None => rest.push(f.clone()),
            }
        }
        Ok(Some(rest))
    }
    /// The aliases a selection lists. None: the filters list no aliases (no filter is on an
    /// alias literal). Some(None): no alias passes them. Some(Some(filters)): the aliases of
    /// the concepts `filters` select. A literal that names the concept's code becomes a filter
    /// on `code`; a constant one is decided here.
    pub(super) fn alias_listing(&self, filters: &[Value]) -> Result<Option<Option<Vec<Value>>>> {
        if !self.config.has_aliases() || !self.has_alias_literal_filter(filters) {
            return Ok(None);
        }
        let mut rest = Vec::with_capacity(filters.len());
        for f in filters {
            let Some(template) = self.alias_literal(field(f, "property")) else {
                rest.push(f.clone());
                continue;
            };
            if template.contains("{code}") {
                if template != "{code}" {
                    return Err(EditionError::Unsupported(format!(
                        "Unsupported filter {} {} on an alias property",
                        field(f, "property"),
                        field(f, "op")
                    )));
                }
                let mut on_code = f.clone();
                on_code["property"] = "code".into();
                rest.push(on_code);
                continue;
            }
            let pass = crate::indexed::literal(
                std::iter::once(template.to_owned()),
                field(f, "op"),
                field(f, "value"),
            )
            .map_err(EditionError::unsupported)?;
            if !pass {
                return Ok(Some(None));
            }
        }
        Ok(Some(Some(rest)))
    }
    pub(super) fn alias_counts(&self) -> Result<&[u32]> {
        if self.shared.alias_counts.get().is_none() {
            let mut counts = vec![0u32; self.total + 1];
            let mut stmt = self
                .db
                .prepare(self.sql("SELECT a.subject_id FROM identifier a LEFT JOIN concept k ON k.cs_id={cs} AND k.code=a.value WHERE a.resolves>0 AND k.id IS NULL"))
                .map_err(err)?;
            let mut rows = stmt.query([]).map_err(err)?;
            let mut seen = 0usize;
            while let Some(r) = rows.next().map_err(err)? {
                seen += 1;
                if seen & 16383 == 0 {
                    self.check_control()?;
                }
                let id: Id = r.get(0).map_err(err)?;
                if let Some(slot) = counts.get_mut(id as usize) {
                    *slot += 1;
                }
            }
            let _ = self.shared.alias_counts.set(counts.into_boxed_slice());
        }
        Ok(self.shared.alias_counts.get().unwrap())
    }
    /// A page of a selection that lists aliases: its concepts (`concepts`, the page of the
    /// selection as written), then the aliases of the concepts `alias_filters` selects.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn alias_window(
        &self,
        concepts: (usize, Vec<String>),
        alias_filters: Option<&[Value]>,
        active: bool,
        text: Option<&str>,
        offset: usize,
        count: usize,
        lang: Option<&str>,
    ) -> Result<(usize, Vec<String>)> {
        let (concept_total, mut page) = concepts;
        let Some(alias_filters) = alias_filters else {
            return Ok((concept_total, page));
        };
        let (_, ids) = self.sql_page_ids(alias_filters, active, text, 0, usize::MAX, lang)?;
        self.check_control()?;
        let counts = self.alias_counts()?;
        let skip = offset.saturating_sub(concept_total);
        let take = count.saturating_sub(page.len());
        // Single-pass O(1)-per-concept count + window selection without materializing all
        // `(id, k)` pairs across the edition.
        let mut total_aliases = 0usize;
        let mut slice: Vec<(Id, u32)> = Vec::with_capacity(take.min(1024));
        for id in ids {
            let n = counts.get(id as usize).copied().unwrap_or(0) as usize;
            if n == 0 {
                continue;
            }
            let end = total_aliases + n;
            if end > skip && slice.len() < take {
                let start_k = skip.saturating_sub(total_aliases);
                let end_k = n.min(start_k + (take - slice.len()));
                for k in start_k..end_k {
                    slice.push((id, k as u32));
                }
            }
            total_aliases = end;
        }
        let total = concept_total + total_aliases;
        if !slice.is_empty() {
            let mut ids: Vec<Id> = slice.iter().map(|(id, _)| *id).collect();
            ids.sort_unstable();
            ids.dedup();
            let mut names: HashMap<Id, Vec<String>> = HashMap::new();
            let mut stmt = self.db.prepare_cached(self.sql("SELECT a.subject_id,CAST(a.value AS TEXT) FROM ix_by_subject b JOIN identifier a ON a.property_id=b.property_id AND a.value=b.value AND a.subject_id=b.subject_id WHERE b.subject_id IN rarray(?) AND a.resolves>0 AND NOT EXISTS(SELECT 1 FROM concept k WHERE k.cs_id={cs} AND k.code=CAST(a.value AS TEXT)) ORDER BY a.subject_id,CAST(a.value AS TEXT)")).map_err(err)?;
            for chunk in ids.chunks(4096) {
                self.check_control()?;
                let mut rows = stmt
                    .query([sql_array(chunk.iter().copied())])
                    .map_err(err)?;
                while let Some(r) = rows.next().map_err(err)? {
                    names
                        .entry(r.get(0).map_err(err)?)
                        .or_default()
                        .push(r.get(1).map_err(err)?);
                }
            }
            for (id, k) in slice {
                if let Some(alias) = names.get_mut(&id).and_then(|v| v.get_mut(k as usize)) {
                    page.push(std::mem::take(alias));
                }
            }
        }
        Ok((total, page))
    }
}
