//! Edition paging, broad hierarchy slicing, walk ordering, and cross-edition ID mapping.
use super::filter_eval::negated_concept_filter;
use super::{
    Edition, EditionError, Id, LOINC, Result, SCT, Set, WALK_ORDER, bitmap, ecl, err, selection,
    typed,
};
use rusqlite::params;
use serde_json::Value;
use std::collections::HashMap;

/// The concept a broad hierarchy selection is cut from (`broad_hierarchy_page`): its code,
/// whether the concept itself is selected, and whether the stored closure's ranges omit it.
fn broad_hierarchy_root(filter: &Value) -> Option<(String, bool, bool)> {
    let value = filter["value"].as_str()?;
    match (filter["property"].as_str(), filter["op"].as_str()) {
        (Some("code" | "concept"), Some("is-a")) => Some((value.to_owned(), true, true)),
        (Some("code" | "concept"), Some("descendent-of")) => Some((value.to_owned(), false, true)),
        (Some("constraint"), Some("=")) => {
            let (code, incl) = ecl::single_hierarchy(value)?;
            Some((code, incl, incl))
        }
        _ => None,
    }
}

impl Edition {
    pub(super) fn order_slice(&self, name: &str, offset: usize, count: usize) -> Result<Vec<Id>> {
        self.order_blocks(name, offset, count)
    }
    pub fn page(
        &self,
        filters: &[Value],
        active_only: bool,
        text: Option<&str>,
        offset: usize,
        count: usize,
    ) -> Result<(usize, Vec<String>)> {
        self.page_in_language(filters, active_only, text, offset, count, None)
    }
    /// Broad SNOMED hierarchy selections. In stored order the page is cut from the closure
    /// ranges as they are read, with the included root first; with
    /// `fhirsmith_expansion_order` the whole selection is sorted into ascending concept order.
    /// `broad_hierarchy_page` of the concepts `keep` keeps (it is asked once about each
    /// concept of the selection, in no particular order): the number kept and the page of
    /// them. Only the page is put in order (linear-time selection), not the whole selection.
    /// None where `broad_hierarchy_page` is None.
    pub(crate) fn broad_hierarchy_page_kept(
        &self,
        filters: &[Value],
        active_only: bool,
        keep: &mut dyn FnMut(Id) -> bool,
        offset: usize,
        count: usize,
    ) -> Result<Option<(usize, Vec<Id>)>> {
        // (`sql_page_ids_ordered` cuts these pages from the stored closure)
        let [filter] = filters else {
            return Ok(None);
        };
        // (compatibility.isAListsFocusFirst with the stored order: SNOMED CT)
        if !self.self_first() {
            return Ok(None);
        }
        let Some((code, include_self, omit_self)) = broad_hierarchy_root(filter) else {
            return Ok(None);
        };
        let code = code.as_str();
        let Some(root) = self.id(code)? else {
            return Ok(None);
        };
        let limit = if active_only {
            self.active as Id
        } else {
            Id::MAX
        };
        let mut all = 0usize;
        let mut kept = Vec::new();
        let read = self.with_descendants(root, |blob| {
            let Some(blob) = blob else {
                return Ok(false);
            };
            if bitmap::declared_cardinality(blob)
                .map_err(EditionError::storage)?
                .saturating_add(usize::from(include_self))
                <= 4096
            {
                return Ok(false);
            }
            bitmap::checked_ranges(
                blob,
                || self.check_control(),
                |lo, hi| {
                    let hi = hi.min(limit);
                    for id in lo..=hi {
                        if omit_self && id == root {
                            continue;
                        }
                        all += 1;
                        if keep(id) {
                            kept.push(id);
                        }
                    }
                },
            )?;
            Ok(true)
        })?;
        if !read {
            return Ok(None);
        }
        let lead = include_self && root <= limit;
        if all + usize::from(lead) <= 4096 {
            return Ok(None);
        }
        self.check_control()?;
        let lead = lead && keep(root);
        let total = kept.len() + usize::from(lead);
        let mut page = Vec::with_capacity(count.min(total));
        if lead && offset == 0 && count > 0 {
            page.push(root);
        }
        let start = offset.saturating_sub(usize::from(lead));
        let end = offset
            .saturating_add(count)
            .saturating_sub(usize::from(lead))
            .min(kept.len());
        if start < end {
            if self.parity.expansion_order || filter["property"] == "constraint" {
                // FHIRsmith keeps a concept's descendants in ascending concept order and puts
                // the concept itself first (tx/cs/cs-snomed.js filterIsA), and always orders
                // ECL constraint expansions by ascending numeric SCTID.
                let rank = self.stored_rank()?;
                let key = |id: &Id| rank.get(*id as usize).copied().unwrap_or(*id);
                if end < kept.len() {
                    kept.select_nth_unstable_by_key(end, key);
                    kept.truncate(end);
                }
                if start > 0 {
                    kept.select_nth_unstable_by_key(start, key);
                    kept.drain(..start);
                }
                kept.sort_unstable_by_key(key);
                page.extend(kept);
            } else {
                page.extend_from_slice(&kept[start..end]);
            }
        }
        Ok(Some((total, page)))
    }
    pub(super) fn broad_hierarchy_page(
        &self,
        filter: &Value,
        active_only: bool,
        offset: usize,
        count: usize,
    ) -> Result<Option<(usize, Vec<Id>)>> {
        let Some((code, include_self, omit_self)) = broad_hierarchy_root(filter) else {
            return Ok(None);
        };
        let code = code.as_str();
        let Some(root) = self.id(code)? else {
            return Ok(None);
        };
        let mut stmt = self
            .db
            .prepare_cached(self.sql("SELECT data FROM ix_set WHERE kind=4 AND property_id=0 AND value=+? AND value_kind=1"))
            .map_err(err)?;
        let mut rows = stmt.query([root]).map_err(err)?;
        let Some(row) = rows.next().map_err(err)? else {
            return Ok(None);
        };
        let blob = row
            .get_ref(0)
            .map_err(err)?
            .as_blob()
            .map_err(EditionError::storage)?;
        if bitmap::declared_cardinality(blob)
            .map_err(EditionError::storage)?
            .saturating_add(usize::from(include_self))
            <= 4096
        {
            return Ok(None);
        }
        let limit = if active_only {
            self.active as Id
        } else {
            Id::MAX
        };
        let sorted = self.parity.expansion_order || filter["property"] == "constraint";
        let mut ids = Vec::new();
        let mut total = 0;
        let end = offset.saturating_add(count);
        let mut range = |start: Id, stop: Id| {
            let stop = stop.min(limit);
            if start > stop {
                return;
            }
            if sorted {
                ids.extend(start..=stop);
                return;
            }
            let next = total + (u64::from(stop) - u64::from(start) + 1) as usize;
            let lo = total.max(offset);
            let hi = next.min(end);
            if lo < hi {
                ids.extend(start + (lo - total) as Id..=start + (hi - total - 1) as Id);
            }
            total = next;
        };
        if include_self && !sorted {
            range(root, root);
        }
        bitmap::checked_ranges(
            blob,
            || self.check_control(),
            |lo, hi| {
                if omit_self && (lo..=hi).contains(&root) {
                    if lo < root {
                        range(lo, root - 1);
                    }
                    if root < hi {
                        range(root + 1, hi);
                    }
                } else {
                    range(lo, hi);
                }
            },
        )?;
        if !sorted {
            if total <= 4096 {
                return Ok(None);
            }
            return Ok(Some((total, ids)));
        }
        let total = ids.len() + usize::from(include_self && root <= limit);
        if total <= 4096 {
            return Ok(None);
        }
        self.check_control()?;
        // FHIRsmith keeps a concept's descendants in ascending concept order and puts the
        // concept itself first (tx/cs/cs-snomed.js filterIsA, getConceptDescendants).
        let rank = self.stored_rank()?;
        let key = |id: &Id| rank.get(*id as usize).copied().unwrap_or(*id);
        // The page of [root] + the descendants by rank: only the page is sorted; the rest
        // is partitioned around it in linear time (ranks are distinct).
        let lead = usize::from(include_self && root <= limit);
        let start = offset.saturating_sub(lead);
        let end = offset
            .saturating_add(count)
            .saturating_sub(lead)
            .min(ids.len());
        let mut page = Vec::with_capacity(count.min(total));
        if lead == 1 && offset == 0 && count > 0 {
            page.push(root);
        }
        if start < end {
            if end < ids.len() {
                ids.select_nth_unstable_by_key(end, key);
                ids.truncate(end);
            }
            if start > 0 {
                ids.select_nth_unstable_by_key(start, key);
                ids.drain(..start);
            }
            ids.sort_unstable_by_key(key);
            page.extend(ids);
        }
        Ok(Some((total, page)))
    }
    /// A page of a whole SNOMED CT or LOINC include as FHIRsmith walks it when the compose
    /// is not handed to the code system provider (more than one system, value sets or listed
    /// codes): from the roots (SNOMED CT: the active concepts without a parent; LOINC: every
    /// concept, in concept order), depth first, each concept's children in concept order, a
    /// concept reached again skipped (tx/workers/expand.js includeCodeAndDescendants, sqlite-v2
    /// provider.js iterator). The walk stops once the page is full; the total is the
    /// include's size. None without the parity profile's expansion order, or for an
    /// edition whose `order::JsOrder` has no `whole_walk`.
    pub fn usual_whole_page(
        &self,
        active_only: bool,
        offset: usize,
        count: usize,
    ) -> Result<Option<(usize, Vec<String>)>> {
        let Some((total, page)) = self.usual_whole_ids(active_only, offset, count)? else {
            return Ok(None);
        };
        Ok(Some((total, self.codes(&page)?)))
    }
    /// `usual_whole_page` as local IDs.
    pub(crate) fn usual_whole_ids(
        &self,
        active_only: bool,
        offset: usize,
        count: usize,
    ) -> Result<Option<(usize, Vec<Id>)>> {
        if !(self.parity.expansion_order && self.config.js_order.whole_walk) {
            return Ok(None);
        }
        let Some(hierarchy) = self.catalog().hierarchy else {
            return Ok(None);
        };
        let total = if self.whole_active_only() || active_only {
            self.active
        } else {
            self.total
        };
        let end = offset.saturating_add(count);
        if count == 0 || offset >= total {
            return Ok(Some((total, vec![])));
        }
        // A long walk is kept whole: a later one is a slice of it.
        if end > 20_000 || self.shared.whole_walk.get().is_some() {
            if self.shared.whole_walk.get().is_none() {
                let all = self.walk_from_roots(hierarchy, false, 0, usize::MAX)?;
                let _ = self.shared.whole_walk.set(all);
            }
            let page = self
                .shared
                .whole_walk
                .get()
                .unwrap()
                .iter()
                .copied()
                .filter(|&id| !active_only || id as usize <= self.active)
                .skip(offset)
                .take(count)
                .collect();
            return Ok(Some((total, page)));
        }
        Ok(Some((
            total,
            self.walk_from_roots(hierarchy, active_only, offset, end)?,
        )))
    }
    /// The concepts from the `offset`th to before the `end`th that the walk of the edition
    /// from its roots down `hierarchy` reaches (each once, children in stored order;
    /// `active_only`: only active concepts counted).
    pub(super) fn walk_from_roots(
        &self,
        hierarchy: i64,
        active_only: bool,
        offset: usize,
        end: usize,
    ) -> Result<Vec<Id>> {
        let mut page = Vec::new();
        // (tx/sqlite-v2/provider.js _roots: an edition whose hierarchy is given as explicit
        // closure pairs (LOINC) starts from its stored walk (`ix_order.walk`), or stored `ids`
        // order if no walk is present; compatibility.wholeSystemIncludeActiveOnly starts from
        // active concepts without a parent; else the walk starts at every concept)
        let roots: Vec<Id> = if self.catalog().closure.is_some() {
            let ordered = if let Some(walk_len) = self.walk {
                self.order_blocks("walk", 0, walk_len)?
            } else {
                self.order_blocks("ids", 0, self.total)?
            };
            if ordered.is_empty() {
                (1..=self.total as Id).collect()
            } else {
                ordered
            }
        } else if self.whole_active_only() {
            let has_parent = self.posting(6, hierarchy, &0)?;
            (1..=self.active as Id)
                .filter(|id| !has_parent.contains(id))
                .collect()
        } else {
            (1..=self.total as Id).collect()
        };
        // a long walk reads every concept's children at once
        let adjacency: Option<HashMap<Id, Vec<Id>>> = if end > 20_000 {
            let mut stmt = self
                .db
                .prepare_cached("SELECT CAST(value AS INTEGER), data FROM ix_set WHERE kind=5 AND property_id=+?1 AND value_kind=+?2")
                .map_err(err)?;
            let vk = self.catalog().value_kind(5, hierarchy);
            let mut rows = stmt.query(params![hierarchy, vk]).map_err(err)?;
            let mut map = HashMap::new();
            while let Some(r) = rows.next().map_err(err)? {
                let parent: Id = r.get(0).map_err(err)?;
                let mut children = Vec::new();
                bitmap::checked_ranges_bounded(
                    r.get_ref(1)
                        .map_err(err)?
                        .as_blob()
                        .map_err(EditionError::storage)?,
                    self.total as Id,
                    || Ok(()),
                    |lo, hi| children.extend(lo..=hi),
                )?;
                map.insert(parent, children);
            }
            Some(map)
        } else {
            None
        };
        let mut seen = vec![false; self.total + 2];
        let mut emitted = 0usize;
        let mut stack = Vec::new();
        'walk: for root in roots {
            stack.push(root);
            while let Some(id) = stack.pop() {
                let slot = id as usize;
                if slot == 0 || slot >= seen.len() || seen[slot] {
                    continue;
                }
                seen[slot] = true;
                if emitted.is_multiple_of(1024) {
                    self.check_control()?;
                }
                if !active_only || slot <= self.active {
                    if emitted >= offset {
                        page.push(id);
                    }
                    emitted += 1;
                    if emitted >= end {
                        break 'walk;
                    }
                }
                let unseen = |c: &Id| seen.get(*c as usize).is_some_and(|s| !s);
                if let Some(map) = &adjacency {
                    if let Some(children) = map.get(&id) {
                        stack.extend(children.iter().rev().copied().filter(unseen));
                    }
                } else {
                    let children = self.posting(5, hierarchy, &id)?;
                    stack.extend(children.into_iter().rev().filter(unseen));
                }
            }
        }
        Ok(page)
    }
    /// For each local ID of this edition, the local ID of the concept with the same code in
    /// `other` (an edition of the same code system), or 0 where `other` has no such concept:
    /// one walk of both editions' concept codes in code order, side by side. None for an
    /// edition with aliases (a code can name another concept).
    pub(crate) fn id_map(&self, other: &Edition) -> Result<Option<Vec<Id>>> {
        if other.config.aliases {
            return Ok(None);
        }
        let sql = "SELECT code,id FROM concept WHERE cs_id={cs} ORDER BY code";
        let mut mine = self.db.prepare(self.sql(sql)).map_err(err)?;
        let mut theirs = other.db.prepare(other.sql(sql)).map_err(err)?;
        let mut a = mine.query([]).map_err(err)?;
        let mut b = theirs.query([]).map_err(err)?;
        let mut map = vec![0 as Id; self.total + 1];
        let mut other_code = String::new();
        let mut other_id: Option<Id> = None;
        let mut advance_other = |code: &mut String, id: &mut Option<Id>| -> Result<()> {
            *id = match b.next().map_err(err)? {
                Some(r) => {
                    code.clear();
                    code.push_str(
                        r.get_ref(0)
                            .map_err(err)?
                            .as_str()
                            .map_err(EditionError::storage)?,
                    );
                    Some(r.get(1).map_err(err)?)
                }
                None => None,
            };
            Ok(())
        };
        advance_other(&mut other_code, &mut other_id)?;
        let mut n = 0usize;
        while let Some(r) = a.next().map_err(err)? {
            n += 1;
            if n.is_multiple_of(65536) {
                self.check_control()?;
            }
            let code = r
                .get_ref(0)
                .map_err(err)?
                .as_str()
                .map_err(EditionError::storage)?;
            let id: Id = r.get(1).map_err(err)?;
            while let Some(theirs) = other_id {
                match other_code.as_str().cmp(code) {
                    std::cmp::Ordering::Less => {
                        advance_other(&mut other_code, &mut other_id)?;
                    }
                    std::cmp::Ordering::Equal => {
                        let slot = id as usize;
                        if slot >= map.len() {
                            return Err(EditionError::Storage(format!(
                                "Corrupt concept id {id} exceeds edition concept_count {}",
                                self.total
                            )));
                        }
                        map[slot] = theirs;
                        break;
                    }
                    std::cmp::Ordering::Greater => break,
                }
            }
            if other_id.is_none() {
                break;
            }
        }
        Ok(Some(map))
    }
    /// Page edition-local IDs within a pre-resolved seed `Set` (e.g. from VCL `of` or
    /// set-valued property `in`/`not-in`), intersected with any ordinary `filters`, optional
    /// `active_only`, and optional text query, in the edition's standard selection order.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn page_ids_within(
        &self,
        seed: &Set,
        filters: &[Value],
        active_only: bool,
        text: Option<&str>,
        offset: usize,
        count: usize,
        lang: Option<&str>,
    ) -> Result<(usize, Vec<Id>)> {
        self.check_control()?;
        self.check_filters(filters)?;
        let text = text.filter(|s| !s.is_empty());
        if let Some(q) = text {
            let mut scope = selection::Selection::Members(std::sync::Arc::new(seed.clone()));
            if let Some(f_scope) = self.text_scope(filters)? {
                scope = scope.and(f_scope);
            }
            return self.ranked_page_within(q, lang, Some(&scope), active_only, offset, count);
        }
        let mut result = std::sync::Arc::new(seed.clone());
        let mut closures = Vec::new();
        let mut negated = Vec::new();
        for f in filters.iter().filter(|f| !self.expressions_filter(f)) {
            self.check_control()?;
            if let Some(positive) = negated_concept_filter(f) {
                negated.push(self.cached_filter(&positive)?);
                continue;
            }
            if let Some((root, include_self, size)) = self.closure_filter(f)? {
                closures.push((size, root, include_self, f));
                continue;
            }
            let set = self.cached_filter(f)?;
            result = std::sync::Arc::new(result.as_ref() & set.as_ref());
        }
        closures.sort_by_key(|(size, ..)| *size);
        for (size, root, include_self, f) in closures {
            self.check_control()?;
            result = if result.len() < size {
                std::sync::Arc::new(self.with_descendants(root, |blob| {
                    let blob =
                        blob.ok_or_else(|| EditionError::storage("Missing hierarchy closure"))?;
                    let mut kept = Set::new();
                    for id in result.iter() {
                        if if id == root {
                            include_self
                        } else {
                            bitmap::contains_validated(blob, id).map_err(EditionError::storage)?
                        } {
                            kept.insert(id);
                        }
                    }
                    Ok(kept)
                })?)
            } else {
                std::sync::Arc::new(result.as_ref() & self.cached_filter(f)?.as_ref())
            };
        }
        for left_out in negated {
            result = std::sync::Arc::new(result.as_ref() - left_out.as_ref());
        }
        let mut selected = self.within_listed(std::sync::Arc::unwrap_or_clone(result))?;
        if active_only {
            selected.retain(|id| (*id as usize) <= self.active);
        }
        let total = selected.len();
        if offset >= total || count == 0 {
            return Ok((total, vec![]));
        }
        let mut ids: Vec<Id> = selected.into_iter().collect();
        let rxnorm_code_order = self.parity.expansion_order && self.config.js_order.code_text;
        if self.walk.is_some() {
            let is_ecl = self.self_first()
                && filters
                    .first()
                    .is_some_and(|f| f["property"] == "constraint" && f[WALK_ORDER] != true);
            let concept_order =
                (self.parity.expansion_order || is_ecl) && self.config.js_order.concept_rank;
            if self.system != LOINC && !concept_order && total > 4096 {
                return Ok((
                    total,
                    ids[offset..offset + count.min(total - offset)].to_vec(),
                ));
            }
            let rank = self.stored_rank()?;
            let mut keyed: Vec<(Id, Id)> = ids
                .into_iter()
                .map(|id| (rank.get(id as usize).copied().unwrap_or(id), id))
                .collect();
            let end = offset + count.min(total - offset);
            if end < keyed.len() {
                keyed.select_nth_unstable(end);
                keyed.truncate(end);
            }
            if offset > 0 && offset < keyed.len() {
                keyed.select_nth_unstable(offset);
            }
            keyed.drain(..offset.min(keyed.len()));
            keyed.sort_unstable();
            return Ok((total, keyed.into_iter().map(|(_, id)| id).collect()));
        }
        if rxnorm_code_order {
            let rank = self.stored_rank()?;
            let key = |id: &Id| rank.get(*id as usize).copied().unwrap_or(Id::MAX);
            let end = offset + count.min(total - offset);
            if end < ids.len() {
                ids.select_nth_unstable_by_key(end, key);
                ids.truncate(end);
            }
            if offset > 0 {
                ids.select_nth_unstable_by_key(offset, key);
            }
            ids.drain(..offset);
            ids.sort_unstable_by_key(key);
            return Ok((total, ids));
        }
        let end = offset + count.min(total - offset);
        Ok((total, ids[offset..end].to_vec()))
    }
    pub fn page_in_language(
        &self,
        filters: &[Value],
        active_only: bool,
        text: Option<&str>,
        offset: usize,
        count: usize,
        lang: Option<&str>,
    ) -> Result<(usize, Vec<String>)> {
        typed::Provider(self).window(filters, active_only, text, offset, count, lang)
    }
    /// A page of the ordered union of several filter selections: each selection in its own
    /// page order, omitting concepts an earlier selection already supplied. The selections
    /// are combined as local IDs, so only the returned rows are read.
    pub(crate) fn union_page(
        &self,
        clauses: &[&[Value]],
        active_only: bool,
        offset: usize,
        count: usize,
    ) -> Result<Option<(usize, Vec<String>)>> {
        let mut seen = vec![0u64; self.total / 64 + 1];
        let mut total = 0usize;
        let mut page = Vec::new();
        for filters in clauses {
            self.check_control()?;
            let Some((_, ids)) = typed::Provider(self).window_ids(filters, active_only)? else {
                return Ok(None);
            };
            for id in ids {
                if id == 0 || id as usize > self.total {
                    continue;
                }
                let (word, mask) = (id as usize / 64, 1u64 << (id % 64));
                if seen[word] & mask != 0 {
                    continue;
                }
                seen[word] |= mask;
                if total >= offset && page.len() < count {
                    page.push(id);
                }
                total += 1;
            }
        }
        Ok(Some((total, self.codes(&page)?)))
    }
    pub fn sql_page_in_language(
        &self,
        filters: &[Value],
        active_only: bool,
        text: Option<&str>,
        offset: usize,
        count: usize,
        lang: Option<&str>,
    ) -> Result<(usize, Vec<String>)> {
        self.check_control()?;
        let text = text.filter(|s| !s.is_empty());
        let (total, ids) = self.sql_page_ids(filters, active_only, text, offset, count, lang)?;
        Ok((
            total,
            if ids.is_empty() {
                Vec::new()
            } else {
                self.codes(&ids)?
            },
        ))
    }
    // The ordered page as edition-local IDs. Callers that combine several
    // selections convert only the rows they return.
    pub(super) fn sql_page_ids(
        &self,
        filters: &[Value],
        active_only: bool,
        text: Option<&str>,
        offset: usize,
        count: usize,
        lang: Option<&str>,
    ) -> Result<(usize, Vec<Id>)> {
        self.sql_page_ids_ordered(filters, active_only, text, offset, count, lang, usize::MAX)
    }
    /// `sql_page_ids`; a text search asked for every concept (offset 0, no count) puts only
    /// the first `ordered` in rank order.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn sql_page_ids_ordered(
        &self,
        filters: &[Value],
        active_only: bool,
        text: Option<&str>,
        offset: usize,
        count: usize,
        lang: Option<&str>,
        ordered: usize,
    ) -> Result<(usize, Vec<Id>)> {
        let partial = offset == 0 && count == usize::MAX && ordered != usize::MAX;
        // (compatibility.isAListsFocusFirst: a broad hierarchy page is cut from the stored
        // closure's ranges, the root first)
        if self.self_first()
            && text.is_none()
            && let [filter] = filters
            && let Some(page) = {
                let traced = crate::trace::span(crate::trace::Kind::Set, Some(SCT), || {
                    "page cut from the stored closure's ranges (broad hierarchy)".into()
                });
                let page = self.broad_hierarchy_page(filter, active_only, offset, count)?;
                if let Some((total, _)) = &page {
                    traced.card(*total);
                } else {
                    traced.relabel(|| {
                        "check the stored closure's size (4,096 or fewer: not cut from ranges)"
                            .into()
                    });
                }
                page
            }
        {
            return Ok(page);
        }
        // Wildcard ECL includes historical concepts, in concept id order (the stored `ids`
        // order: SNOMED CT codes as numbers), as FHIRsmith's `all` set is listed
        // (tx/sqlite-v2/orders.js rankBy byNumber). With active concepts only, the stored
        // walk starts with the reachable hierarchy and appends unvisited IDs. (ECL: the SNOMED
        // CT grammar)
        if self.config.snomed_grammar
            && text.is_none()
            && !active_only
            && let [filter] = filters
            && filter["property"] == "constraint"
            && filter["op"] == "="
            && filter["value"] == "*"
            && filter[WALK_ORDER] != true
        {
            crate::trace::annotate("plan", || "wildcard ECL: the stored id order".into());
            let total = self.total;
            let end = offset.saturating_add(count).min(total);
            if offset >= end {
                return Ok((total, Vec::new()));
            }
            return Ok((total, self.order_blocks("ids", offset, end - offset)?));
        }
        if self.config.snomed_grammar
            && text.is_none()
            && let [filter] = filters
            && filter["property"] == "constraint"
            && filter["op"] == "="
            && filter["value"] == "*"
        {
            let reached = self.walk.unwrap_or(0);
            if !active_only || reached == self.active {
                crate::trace::annotate("plan", || "wildcard ECL: the stored walk".into());
                let total = if active_only { self.active } else { self.total };
                let end = offset.saturating_add(count).min(total);
                if offset >= end {
                    return Ok((total, Vec::new()));
                }
                return Ok((total, self.order_blocks("walk", offset, end - offset)?));
            }
        }
        let whole = filters.is_empty() && text.is_none();
        // FHIRsmith lists every RxNorm selection without a text filter in the order of the
        // codes as strings ("2178272" before "316072"); see `stored_rank`.
        let rxnorm_code_order = self.parity.expansion_order && self.config.js_order.code_text;
        if whole
            && !rxnorm_code_order
            && let Some(listed) = self.listed_set()?
        {
            crate::trace::annotate("plan", || "whole system: the listed concepts".into());
            let limit = if active_only { self.active } else { self.total } as Id;
            let mut listed = listed;
            listed.retain(|id| *id <= limit);
            let total = listed.len();
            let ids = listed.iter().skip(offset).take(count).collect();
            return Ok((total, ids));
        }
        if whole && self.walk.is_some() {
            crate::trace::annotate("plan", || "whole edition: the stored walk".into());
            // ix_order: `walk`, and `active` where the active concepts are not its prefix
            // (a walk that reaches exactly the active concepts has them as its prefix:
            // ix.ix_order.walk.reached)
            let active_walk = active_only && self.walk != Some(self.active);
            let total = if active_walk {
                self.active
            } else {
                self.walk.unwrap_or(self.total)
            };
            let len = count.min(total.saturating_sub(offset));
            let has_active = self.t1.active_order;
            let name = if active_walk && has_active {
                "active"
            } else {
                "walk"
            };
            return Ok((total, self.order_blocks(name, offset, len)?));
        }
        // The implicit whole-system SNOMED ValueSet carries wildcard ECL. Match
        // this exact unrestricted clause before compiling its all-concept bitmap.
        let unrestricted = filters.is_empty()
            || (self.config.snomed_grammar
                && matches!(filters,[f] if f["property"]=="constraint" && f["op"]=="=" && f["value"]=="*"));
        if unrestricted && let Some(text) = text {
            let _traced = crate::trace::span(crate::trace::Kind::Set, Some(&self.system), || {
                format!("rank every concept matching the text '{text}'")
            });
            if partial {
                return self.ranked_ids_ordered(text, lang, None, active_only, ordered);
            }
            return self.ranked_page_within(text, lang, None, active_only, offset, count);
        }
        if let Some(text) = text {
            let _traced = crate::trace::span(crate::trace::Kind::Set, Some(&self.system), || {
                format!("rank the concepts of the filters matching the text '{text}'")
            });
            let scope = self.text_scope(filters)?;
            let scope = scope.as_ref().map(|s| s as &dyn selection::IdScope);
            if partial {
                return self.ranked_ids_ordered(text, lang, scope, active_only, ordered);
            }
            return self.ranked_page_within(text, lang, scope, active_only, offset, count);
        }
        let mut result: Option<std::sync::Arc<Set>> = None;
        let mut closures = Vec::new();
        // concept is-not-a / not-in beside another filter: the concepts they leave out are
        // taken from the others' selection (a complement of the whole edition is not built)
        let mut negated = Vec::new();
        let positives = filters
            .iter()
            .filter(|f| !self.expressions_filter(f) && negated_concept_filter(f).is_none())
            .count();
        for f in filters.iter().filter(|f| !self.expressions_filter(f)) {
            self.check_control()?;
            if positives > 0
                && let Some(positive) = negated_concept_filter(f)
            {
                negated.push(self.cached_filter(&positive)?);
                continue;
            }
            if let Some((root, include_self, size)) = self.closure_filter(f)? {
                closures.push((size, root, include_self, f));
                continue;
            }
            let set = self.cached_filter(f)?;
            result = Some(match result {
                None => set,
                Some(prior) => {
                    let traced =
                        crate::trace::span(crate::trace::Kind::Set, Some(&self.system), || {
                            format!("and: {} ∩ {}", prior.len(), set.len())
                        });
                    let both = std::sync::Arc::new(prior.as_ref() & set.as_ref());
                    traced.card(both.len());
                    both
                }
            });
        }
        // A stored closure larger than the selection so far is probed for each selected
        // concept. Only a smaller one is worth expanding into a set of its own.
        closures.sort_by_key(|(size, ..)| *size);
        for (size, root, include_self, f) in closures {
            self.check_control()?;
            result = Some(match result {
                Some(prior) if prior.len() < size => {
                    let traced =
                        crate::trace::span(crate::trace::Kind::Set, Some(&self.system), || {
                            format!(
                                "probe {} selected concepts against a stored closure of {size}",
                                prior.len()
                            )
                        });
                    let kept = std::sync::Arc::new(self.with_descendants(root, |blob| {
                        let blob =
                            blob.ok_or_else(|| EditionError::storage("Missing hierarchy closure"))?;
                        let mut kept = Set::new();
                        for id in prior.iter() {
                            if if id == root {
                                include_self
                            } else {
                                bitmap::contains_validated(blob, id)
                                    .map_err(EditionError::storage)?
                            } {
                                kept.insert(id);
                            }
                        }
                        Ok(kept)
                    })?);
                    traced.card(kept.len());
                    kept
                }
                Some(prior) => {
                    std::sync::Arc::new(prior.as_ref() & self.cached_filter(f)?.as_ref())
                }
                None => self.cached_filter(f)?,
            });
        }
        for left_out in negated {
            if let Some(prior) = &mut result {
                let traced =
                    crate::trace::span(crate::trace::Kind::Set, Some(&self.system), || {
                        format!("not: {} − {}", prior.len(), left_out.len())
                    });
                *prior = std::sync::Arc::new(prior.as_ref() - left_out.as_ref());
                traced.card(prior.len());
            }
        }
        let mut selected = match result {
            // (see `domain_ids` in filter_codes_of)
            Some(set) => self.within_listed(std::sync::Arc::unwrap_or_clone(set))?,
            None => self.listed_set()?.unwrap_or_else(|| self.universe()),
        };
        if active_only {
            selected.retain(|id| (*id as usize) <= self.active);
        }
        let total = selected.len();
        if offset >= total || count == 0 {
            return Ok((total, vec![]));
        }
        let ordering = crate::trace::span(crate::trace::Kind::Set, Some(&self.system), || {
            format!("order {total} selected concepts, keep {offset}..+{count}")
        });
        let mut ids: Vec<_> = selected.into_iter().collect();
        if self.walk.is_some() {
            if whole {
                let active = self.active as Id;
                ids = self
                    .order_slice("walk", 0, self.total)?
                    .into_iter()
                    .filter(|i| *i <= active)
                    .collect();
            } else {
                // A filter's own order (is-a: the concept first; child-of: release order;
                // generalizes: ancestors level by level; ECL: its own). With
                // compatibility.isAListsFocusFirst an include of several filters is listed in
                // its first filter's order, the others only deciding which concepts stay, as
                // FHIRsmith walks the first filter's set and checks the rest
                // (tx/workers/expand.js: `fset[0]`, `passesFilters(.., 1)`); otherwise several
                // filters are listed in the system order.
                let ordered_by = if self.self_first() {
                    &filters[..filters.len().min(1)]
                } else {
                    filters
                };
                let mut first = None;
                let mut ecl_order = None;
                let mut is_ecl = false;
                if self.self_first()
                    && let [f] = ordered_by
                {
                    if f["op"] == "is-a" {
                        first = self.id(f["value"].as_str().unwrap_or(""))?;
                    }
                    if f["property"] == "constraint" {
                        is_ecl = f[WALK_ORDER] != true;
                        first = ecl::self_first(self, f["value"].as_str().unwrap_or(""))?;
                        ecl_order = Some(ecl::order(self, f["value"].as_str().unwrap_or(""))?)
                            .filter(ecl::EclOrder::is_more_than_first);
                    }
                }
                self.check_control()?;
                let special = self.clause_order(ordered_by)?;
                // The included root, then concepts a clause ranks, then ascending concept
                // order. With `fhirsmith_expansion_order` every SNOMED CT filter selection is
                // listed that way at every size: FHIRsmith keeps a hierarchy sorted
                // (tx/cs/cs-snomed.js filterIsA) and collects attribute, module and status
                // selections by walking the concepts in that order (#ensurePopulated).
                // ECL `constraint` selections always keep numeric-SCTID rank order even above
                // 4,096 concepts (matching both classic cs-snomed.js and sqlite-v2 engine.js),
                // using linear-time partial selection so only the returned page is sorted.
                // Without the setting, non-ECL broad selections keep stored order, which is
                // already the selection's ascending ID order, and need only their slice and
                // the root.
                let concept_order =
                    (self.parity.expansion_order || is_ecl) && self.config.js_order.concept_rank;
                ordering.note(
                    "order",
                    if self.system != LOINC
                        && !concept_order
                        && total > 4096
                        && special.is_empty()
                        && ecl_order.is_none()
                    {
                        "stored concept order (no sort above 4,096)"
                    } else {
                        "sorted by stored rank (only the page)"
                    },
                );
                if self.system != LOINC
                    && !concept_order
                    && total > 4096
                    && special.is_empty()
                    && ecl_order.is_none()
                {
                    if let Some(pos) = first.and_then(|id| ids.binary_search(&id).ok()) {
                        ids[..=pos].rotate_right(1);
                    }
                    return Ok((
                        total,
                        ids[offset..offset + count.min(total - offset)].to_vec(),
                    ));
                }
                // Only the page is sorted; the rest is partitioned around it in linear time.
                // (a file without a stored rank, expansionOrder "ids": concept id order)
                let rank = self.stored_rank()?;
                // (each id's key computed once: `special` is a hash map; the id breaks ties)
                let mut keyed: Vec<_> = ids
                    .into_iter()
                    .map(|id| {
                        let (segment, at) = match &ecl_order {
                            Some(order) => order.key(id),
                            None => (
                                u32::from(Some(id) != first),
                                if special.is_empty() {
                                    usize::MAX
                                } else {
                                    special.get(&id).copied().unwrap_or(usize::MAX)
                                },
                            ),
                        };
                        (
                            segment,
                            at,
                            rank.get(id as usize).copied().unwrap_or(id),
                            id,
                        )
                    })
                    .collect();
                let end = offset + count.min(total - offset);
                if end < keyed.len() {
                    keyed.select_nth_unstable(end);
                    keyed.truncate(end);
                }
                if offset > 0 && offset < keyed.len() {
                    keyed.select_nth_unstable(offset);
                }
                keyed.drain(..offset.min(keyed.len()));
                keyed.sort_unstable();
                return Ok((total, keyed.into_iter().map(|k| k.3).collect()));
            }
        }
        if rxnorm_code_order {
            let rank = self.stored_rank()?;
            let key = |id: &Id| rank.get(*id as usize).copied().unwrap_or(Id::MAX);
            let end = offset + count.min(total - offset);
            if end < ids.len() {
                ids.select_nth_unstable_by_key(end, key);
                ids.truncate(end);
            }
            if offset > 0 {
                ids.select_nth_unstable_by_key(offset, key);
            }
            ids.drain(..offset);
            ids.sort_unstable_by_key(key);
            return Ok((total, ids));
        }
        ids.truncate(offset + count.min(total - offset));
        ids.drain(..offset);
        Ok((total, ids))
    }
}

#[cfg(test)]
mod tests {
    use super::super::Edition;
    use super::super::format1::test_file;
    use rusqlite::params;

    #[test]
    fn usual_whole_walk_uses_stored_walk_for_explicit_closure_editions() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("loinc-closure-walk.db");
        let codes = [
            "LP100001-9",
            "LP100003-5",
            "100000-9",
            "100001-7",
            "100002-5",
        ];
        // Concepts 1..=4 active, concept 5 inactive; raw concept ids put LP* first, while
        // ix_order.walk puts numeric LOINC terms before parts ([3, 4, 5, 1, 2]).
        let db = test_file::create(
            &path,
            "http://loinc.org",
            5,
            4,
            |id| codes[(id - 1) as usize].to_owned(),
            |id| Some(format!("Concept {id}")),
            &[("order", r#"{"expansion":["stored"]}"#)],
        );
        // Explicit closure property (ancestor = 2) referenced by hierarchy property (parent = 1).
        db.execute(
            "INSERT INTO property(id,cs_id,code,shape,subsumption,closure_from) VALUES(1,1,'parent','link',1,2)",
            [],
        )
        .unwrap();
        db.execute(
            "INSERT INTO property(id,cs_id,code,shape,subsumption) VALUES(2,1,'ancestor','link',0)",
            [],
        )
        .unwrap();
        let walk_bytes: Vec<u8> = [3u32, 4, 5, 1, 2]
            .into_iter()
            .flat_map(u32::to_le_bytes)
            .collect();
        db.execute(
            "UPDATE ix_order SET data=?1 WHERE name='walk' AND block=0",
            params![walk_bytes],
        )
        .unwrap();
        drop(db);

        // Parity mode (`fhirsmith_expansion_order = true`): `usual_whole_page` must follow
        // `ix_order.walk` (matching tx/sqlite-v2/provider.js `_roots`), not raw concept ids.
        let mut ed = Edition::open(&path).unwrap();
        ed.parity.expansion_order = true;
        assert_eq!(
            ed.usual_whole_page(false, 0, 3).unwrap(),
            Some((
                5,
                vec![
                    "100000-9".to_owned(),
                    "100001-7".to_owned(),
                    "100002-5".to_owned(),
                ]
            ))
        );
        assert_eq!(
            ed.usual_whole_page(false, 1, 2).unwrap(),
            Some((5, vec!["100001-7".to_owned(), "100002-5".to_owned()]))
        );
        assert_eq!(
            ed.usual_whole_page(true, 0, 4).unwrap(),
            Some((
                4,
                vec![
                    "100000-9".to_owned(),
                    "100001-7".to_owned(),
                    "LP100001-9".to_owned(),
                    "LP100003-5".to_owned(),
                ]
            ))
        );

        // Default mode (`fhirsmith_expansion_order = false`): `usual_whole_page` declines and
        // `page` already reads `ix_order.walk`.
        ed.parity.expansion_order = false;
        assert_eq!(ed.usual_whole_page(false, 0, 3).unwrap(), None);
        assert_eq!(
            ed.page(&[], false, None, 0, 3).unwrap(),
            (
                5,
                vec![
                    "100000-9".to_owned(),
                    "100001-7".to_owned(),
                    "100002-5".to_owned(),
                ]
            )
        );

        drop(ed);

        // Without `ix_order.walk`, explicit-closure editions fall back to `ix_order.ids`.
        let db = rusqlite::Connection::open(&path).unwrap();
        db.execute("DELETE FROM ix_order WHERE name='walk'", [])
            .unwrap();
        let ids_bytes: Vec<u8> = [4u32, 3, 2, 1, 5]
            .into_iter()
            .flat_map(u32::to_le_bytes)
            .collect();
        db.execute(
            "INSERT INTO ix_order VALUES('ids',0,?1)",
            params![ids_bytes],
        )
        .unwrap();
        drop(db);

        let mut ed_ids = Edition::open(&path).unwrap();
        ed_ids.parity.expansion_order = true;
        assert_eq!(
            ed_ids.usual_whole_page(false, 0, 3).unwrap(),
            Some((
                5,
                vec![
                    "100001-7".to_owned(),
                    "100000-9".to_owned(),
                    "LP100003-5".to_owned(),
                ]
            ))
        );
    }
}
