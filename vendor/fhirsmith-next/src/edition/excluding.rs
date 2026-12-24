//! A page of the union of several filter selections of one edition, less the concepts that
//! exclude clauses of the same edition select, combined as sets of local IDs so that only
//! the page's rows are read.
use super::{Edition, Id, Result, typed};
use serde_json::Value;

/// Bits by local ID, growing as needed.
pub(crate) struct Bits(Vec<u64>);
impl Bits {
    pub(crate) fn new(total: usize) -> Self {
        Self(vec![0; total / 64 + 1])
    }
    pub(crate) fn get(&self, id: Id) -> bool {
        self.0
            .get(id as usize / 64)
            .is_some_and(|w| w & (1u64 << (id % 64)) != 0)
    }
    pub(crate) fn union_with(&mut self, other: &Bits) {
        if self.0.len() < other.0.len() {
            self.0.resize(other.0.len(), 0);
        }
        for (w, o) in self.0.iter_mut().zip(&other.0) {
            *w |= o;
        }
    }
    /// Sets the bits of `lo..=hi`.
    pub(crate) fn insert_range(&mut self, lo: Id, hi: Id) {
        if lo > hi {
            return;
        }
        let (first, last) = (lo as usize / 64, hi as usize / 64);
        if last >= self.0.len() {
            self.0.resize(last + 1, 0);
        }
        let low_mask = |bit: usize| u64::MAX << bit;
        let high_mask = |bit: usize| u64::MAX >> (63 - bit);
        if first == last {
            self.0[first] |= low_mask(lo as usize % 64) & high_mask(hi as usize % 64);
            return;
        }
        self.0[first] |= low_mask(lo as usize % 64);
        for w in &mut self.0[first + 1..last] {
            *w = u64::MAX;
        }
        self.0[last] |= high_mask(hi as usize % 64);
    }
    /// Sets the bit; false when it was already set.
    pub(crate) fn insert(&mut self, id: Id) -> bool {
        let word = id as usize / 64;
        if word >= self.0.len() {
            self.0.resize(word + 1, 0);
        }
        let mask = 1u64 << (id % 64);
        let fresh = self.0[word] & mask == 0;
        self.0[word] |= mask;
        fresh
    }
}

pub(crate) struct ExcludingPage {
    /// distinct members left after the excludes
    pub total: usize,
    pub codes: Vec<String>,
}

/// Whether every concept `include` selects is selected by `exclude` too: each filter the
/// exclude keeps (`Edition::exclusion`) is one of the include's own, so a concept of the
/// include is in every one of the exclude's sets.
fn covers(edition: &Edition, exclude: &[Value], include: &[Value]) -> bool {
    edition
        .kept_exclude_filters(exclude)
        .iter()
        .all(|f| include.contains(f))
}

impl Edition {
    /// The ordered union of `includes` (each a filter selection in the order `page` lists
    /// it, without concepts an earlier selection or `prior` already supplied) less every
    /// concept that one of `excludes` selects, where a concept is selected by an exclude as
    /// `matches_native_many` decides it for a concept code (every filter's set holds it;
    /// the ECL wildcard and the `expressions` flag hold every concept), and less the
    /// concepts whose codes are in `codes` (codes excluded by code: listed codes, or the
    /// members of an excluded value set). `prior` are codes an earlier include of this
    /// edition supplied. None where the edition lists a selection without IDs (alias
    /// listings) or decides an exclude code by code (alias literal properties).
    ///
    /// An include whose every concept an exclude selects (`covers`: the exclude's filters
    /// are among the include's) adds nothing and is not listed; when every include is so
    /// covered, or an exclude selects every concept, no set is built at all.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn union_page_excluding(
        &self,
        includes: &[&[Value]],
        excludes: &[&[Value]],
        codes: &[String],
        active_only: bool,
        prior: &[String],
        foreign: Option<&Bits>,
        walk_whole: bool,
        offset: usize,
        count: usize,
    ) -> Result<Option<ExcludingPage>> {
        let excludes = distinct(excludes);
        if !self.excludes_by_sets(&excludes)? {
            return Ok(None);
        }
        let mut listed = Vec::with_capacity(includes.len());
        for filters in includes {
            // (`window_ids` refuses these too, so the caller combines complete selections)
            self.check_filters(filters)?;
            if self.config.has_aliases() && self.has_alias_literal_filter(filters) {
                return Ok(None);
            }
            listed.push(!excludes.iter().any(|e| covers(self, e, filters)));
        }
        let empty = ExcludingPage {
            total: 0,
            codes: vec![],
        };
        if !listed.contains(&true) {
            return Ok(Some(empty));
        }
        let mut excluded = match self.exclusion_checked(&excludes)? {
            Exclusion::All => return Ok(Some(empty)),
            Exclusion::Some(bits) => bits,
        };
        // (excludes of other editions, as this edition's IDs: `Exclusion::translated`)
        if let Some(foreign) = foreign {
            excluded.union_with(foreign);
        }
        if !codes.is_empty() {
            for id in self.concept_ids(codes)?.into_values() {
                if id as usize <= self.total {
                    excluded.insert(id);
                }
            }
        }
        let mut seen = Bits::new(self.total);
        if !prior.is_empty() {
            for id in self.concept_ids(prior)?.into_values() {
                if id as usize <= self.total {
                    seen.insert(id);
                }
            }
        }
        let mut total = 0usize;
        let mut page = Vec::new();
        for (filters, listed) in includes.iter().zip(listed) {
            self.check_control()?;
            if !listed {
                continue;
            }
            // A broad hierarchy (`broad_hierarchy_page`): the concepts left are counted and
            // only the page among them is put in order.
            let mut keep =
                |id: Id| id as usize <= self.total && seen.insert(id) && !excluded.get(id);
            if let Some((left, ids)) = self.broad_hierarchy_page_kept(
                filters,
                active_only,
                &mut keep,
                offset.saturating_sub(total),
                count - page.len(),
            )? {
                total += left;
                page.extend(ids);
                continue;
            }
            // (a whole-system include walked from its roots where the per-include path
            // walks it: `usual_whole_ids`)
            let walked = if filters.is_empty() && walk_whole {
                self.usual_whole_ids(active_only, 0, usize::MAX)?
            } else {
                None
            };
            let Some((_, ids)) = (match walked {
                Some(w) => Some(w),
                None => typed::Provider(self).window_ids(filters, active_only)?,
            }) else {
                return Ok(None);
            };
            for id in ids {
                if id as usize > self.total || !seen.insert(id) || excluded.get(id) {
                    continue;
                }
                if total >= offset && page.len() < count {
                    page.push(id);
                }
                total += 1;
            }
        }
        Ok(Some(ExcludingPage {
            total,
            codes: self.codes(&page)?,
        }))
    }
}

/// The filter lists of `excludes` without repeats (the same filters in the same order):
/// a repeated exclude selects nothing more.
fn distinct<'a>(excludes: &[&'a [Value]]) -> Vec<&'a [Value]> {
    let mut out: Vec<&[Value]> = Vec::with_capacity(excludes.len());
    let mut seen = std::collections::HashSet::new();
    for e in excludes {
        if seen.insert(serde_json::to_string(e).unwrap_or_default()) {
            out.push(e);
        }
    }
    out
}

/// The concepts filter-only excludes of an edition select (`union_page_excluding`).
pub(crate) enum Exclusion {
    /// every concept of the edition
    All,
    Some(Bits),
}

impl Exclusion {
    /// The concepts of edition `a` whose codes this exclusion of edition `b` selects, by
    /// `map` (`id_map(a, b)`: for each ID of `a`, the ID of the same code in `b`, or 0).
    pub(crate) fn translated(&self, map: &[Id], a_total: usize) -> Bits {
        let mut out = Bits::new(a_total);
        for (a, &b) in map.iter().enumerate() {
            if b != 0
                && match self {
                    Exclusion::All => true,
                    Exclusion::Some(bits) => bits.get(b),
                }
            {
                out.insert(a as Id);
            }
        }
        out
    }
}

impl Edition {
    /// The concepts of this edition whose codes `exclusion` of edition `other` selects,
    /// by `map` (`id_map` to `other`).
    pub(crate) fn foreign_exclusion(&self, exclusion: &Exclusion, map: &[Id]) -> Bits {
        exclusion.translated(map, self.total)
    }
    /// The filters of an exclude that narrow what it selects: the ECL wildcard and the
    /// `expressions` flag hold every concept.
    fn kept_exclude_filters<'a>(&self, filters: &'a [Value]) -> Vec<&'a Value> {
        filters
            .iter()
            .filter(|f| {
                !(self.config.snomed_grammar
                    && f["property"] == "constraint"
                    && f["op"] == "="
                    && f["value"].as_str().is_some_and(|v| v.trim() == "*"))
                    && !self.expressions_filter(f)
            })
            .collect()
    }
    /// Whether the excludes can be decided as sets: every filter understood, none on an
    /// alias literal property (decided code by code).
    fn excludes_by_sets(&self, excludes: &[&[Value]]) -> Result<bool> {
        for filters in excludes {
            self.check_filters(filters)?;
            if self.has_alias_literal_filter(filters) {
                return Ok(false);
            }
        }
        Ok(true)
    }
    /// The concepts `excludes` select, as `union_page_excluding` decides them (every
    /// filter's set holds it; the ECL wildcard and the `expressions` flag, and an exclude
    /// with no filter, hold every concept). None where an exclude is decided code by code
    /// (alias literal properties). Each distinct exclude is evaluated once.
    pub(crate) fn exclusion(&self, excludes: &[&[Value]]) -> Result<Option<Exclusion>> {
        let excludes = distinct(excludes);
        if !self.excludes_by_sets(&excludes)? {
            return Ok(None);
        }
        self.exclusion_checked(&excludes).map(Some)
    }
    fn exclusion_checked(&self, excludes: &[&[Value]]) -> Result<Exclusion> {
        let mut excluded = Bits::new(self.total);
        for filters in excludes {
            self.check_control()?;
            let kept = self.kept_exclude_filters(filters);
            if kept.is_empty() {
                return Ok(Exclusion::All);
            }
            // one concept's stored descendant closure (`hierarchy`): its ranges, as bits
            if let [f] = kept.as_slice()
                && let Some((root, with_root, _)) = self.closure_filter(f)?
            {
                self.with_descendants(root, |blob| {
                    if let Some(blob) = blob {
                        super::bitmap::checked_ranges_bounded(
                            blob,
                            self.total as Id,
                            || self.check_control(),
                            |lo, hi| {
                                if !with_root && (lo..=hi).contains(&root) {
                                    excluded.insert_range(lo, root.saturating_sub(1));
                                    if root < hi {
                                        excluded.insert_range(root + 1, hi);
                                    }
                                } else {
                                    excluded.insert_range(lo, hi);
                                }
                            },
                        )?;
                    }
                    Ok(())
                })?;
                if with_root {
                    excluded.insert(root);
                }
                continue;
            }
            let mut sets = kept
                .into_iter()
                .map(|f| self.cached_filter(f))
                .collect::<Result<Vec<_>>>()?;
            sets.sort_by_key(|s| s.len());
            let (first, rest) = sets.split_first().unwrap();
            for id in first.iter() {
                if id as usize <= self.total && rest.iter().all(|s| s.contains(&id)) {
                    excluded.insert(id);
                }
            }
        }
        Ok(Exclusion::Some(excluded))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    /// The page is the selections' own pages joined in order without repeats or codes of
    /// `prior`, each code kept unless an exclude matches it as `matches_native_many` says.
    #[test]
    #[ignore = "requires pinned International SNOMED edition"]
    fn excluding_pages_match_per_code_exclusion() {
        let dir = crate::edition::test_fixtures_dir();
        let f = |property: &str, op: &str, value: &str| serde_json::json!({"property":property,"op":op,"value":value});
        let selections = [
            vec![f("concept", "descendent-of", "64572001")],
            vec![f("concept", "is-a", "404684003")],
            vec![f("116676008", "=", "14799000")],
        ];
        let exclude_sets = [
            vec![],
            vec![vec![f("concept", "is-a", "22253000")]],
            vec![
                vec![
                    f("concept", "is-a", "22253000"),
                    f("116676008", "=", "14799000"),
                ],
                vec![
                    f("concept", "is-a", "64572001"),
                    f("expressions", "=", "false"),
                ],
            ],
            vec![vec![f("constraint", "=", "*")]],
            // a repeated exclude, and one that covers a whole include
            vec![
                vec![f("concept", "is-a", "22253000")],
                vec![f("concept", "is-a", "22253000")],
                vec![f("concept", "is-a", "404684003")],
            ],
        ];
        let clauses: Vec<&[Value]> = selections.iter().map(Vec::as_slice).collect();
        for fhirsmith_order in [false, true] {
            let mut ed = Edition::open(&dir.join("sct-intl-20250201-lo.db")).unwrap();
            ed.parity.expansion_order = fhirsmith_order;
            for excludes in &exclude_sets {
                let excludes: Vec<&[Value]> = excludes.iter().map(Vec::as_slice).collect();
                for (active, by_code) in [(false, false), (true, false), (false, true)] {
                    let mut seen: HashSet<String> = HashSet::new();
                    let mut candidates = Vec::new();
                    for clause in &clauses {
                        let (_, page) = ed.page(clause, active, None, 0, usize::MAX).unwrap();
                        candidates.extend(page);
                    }
                    let prior: Vec<String> = candidates.iter().step_by(97).cloned().collect();
                    seen.extend(prior.iter().cloned());
                    // codes excluded by code, one not in the edition among them
                    let codes: Vec<String> = if by_code {
                        candidates
                            .iter()
                            .skip(5)
                            .step_by(31)
                            .cloned()
                            .chain(["not-a-code".to_owned()])
                            .collect()
                    } else {
                        vec![]
                    };
                    let mut out: Vec<bool> = candidates.iter().map(|c| codes.contains(c)).collect();
                    for e in &excludes {
                        for (i, hit) in ed
                            .matches_native_many(&candidates, e, false)
                            .unwrap()
                            .into_iter()
                            .enumerate()
                        {
                            out[i] |= hit;
                        }
                    }
                    let expected: Vec<String> = candidates
                        .iter()
                        .zip(out)
                        .filter(|(code, excluded)| !excluded && seen.insert((*code).clone()))
                        .map(|(code, _)| code.clone())
                        .collect();
                    let total = expected.len();
                    for (offset, count) in [
                        (0, 17),
                        (total / 2, 23),
                        (total.saturating_sub(3), 10),
                        (total, 5),
                        (0, 0),
                    ] {
                        let p = ed
                            .union_page_excluding(
                                &clauses, &excludes, &codes, active, &prior, None, false, offset,
                                count,
                            )
                            .unwrap()
                            .unwrap();
                        assert_eq!(p.total, total);
                        assert_eq!(
                            p.codes,
                            expected[offset.min(total)..offset.saturating_add(count).min(total)]
                        );
                    }
                }
            }
        }
    }
}
