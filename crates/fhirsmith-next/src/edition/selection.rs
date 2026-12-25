//! Request-local membership over the IDs of one edition. The seed enumerates a
//! covering set: an AND can drive from its cheaper child, a difference from its
//! left child. The final predicate always checks the exact tree.
use super::{Edition, Id, Result, Set, bitmap, typed};
use serde_json::Value;
use std::sync::Arc;

pub(super) trait IdScope {
    fn seed_bound(&self) -> usize;
    fn visit_seed(&self, visit: &mut dyn FnMut(Id) -> Result<()>) -> Result<()>;
    fn accepts(&self, id: Id) -> Result<bool>;
}

impl IdScope for Set {
    fn seed_bound(&self) -> usize {
        self.len()
    }
    fn visit_seed(&self, visit: &mut dyn FnMut(Id) -> Result<()>) -> Result<()> {
        self.iter().try_for_each(visit)
    }
    fn accepts(&self, id: Id) -> Result<bool> {
        Ok(self.contains(&id))
    }
}

pub(super) enum Selection {
    Members(Arc<Set>),
    Closure {
        root: Id,
        inclusive: bool,
        data: Vec<u8>,
        bound: usize,
    },
    And(Box<Self>, Box<Self>),
    Or(Box<Self>, Box<Self>),
    Minus(Box<Self>, Box<Self>),
}

impl Selection {
    pub(super) fn and(self, other: Self) -> Self {
        if self.seed_bound() <= other.seed_bound() {
            Self::And(Box::new(self), Box::new(other))
        } else {
            Self::And(Box::new(other), Box::new(self))
        }
    }
}

impl IdScope for Selection {
    fn seed_bound(&self) -> usize {
        match self {
            Self::Members(s) => s.len(),
            Self::Closure { bound, .. } => *bound,
            Self::And(a, _) | Self::Minus(a, _) => a.seed_bound(),
            Self::Or(a, b) => a.seed_bound().saturating_add(b.seed_bound()),
        }
    }
    fn visit_seed(&self, visit: &mut dyn FnMut(Id) -> Result<()>) -> Result<()> {
        match self {
            Self::Members(s) => s.visit_seed(visit),
            Self::Closure {
                root,
                inclusive,
                data,
                ..
            } => {
                if *inclusive {
                    visit(*root)?;
                }
                bitmap::try_visit_edition(data, |id| if id == *root { Ok(()) } else { visit(id) })
            }
            Self::And(a, _) | Self::Minus(a, _) => a.visit_seed(visit),
            Self::Or(a, b) => {
                a.visit_seed(visit)?;
                b.visit_seed(visit)
            }
        }
    }
    fn accepts(&self, id: Id) -> Result<bool> {
        Ok(match self {
            Self::Members(s) => s.contains(&id),
            Self::Closure {
                root,
                inclusive,
                data,
                ..
            } => {
                if id == *root {
                    *inclusive
                } else {
                    bitmap::contains_validated(data, id).map_err(super::EditionError::storage)?
                }
            }
            Self::And(a, b) => a.accepts(id)? && b.accepts(id)?,
            Self::Or(a, b) => a.accepts(id)? || b.accepts(id)?,
            Self::Minus(a, b) => a.accepts(id)? && !b.accepts(id)?,
        })
    }
}

impl Edition {
    pub(super) fn hierarchy_scope(
        &self,
        root: Id,
        inclusive: bool,
        keep_stored_root: bool,
    ) -> Result<Selection> {
        self.with_descendants(root, |blob| {
            Ok(match blob {
                // Copy the encoded SQLite value once, releasing its cursor before the text scan.
                // No per-member allocation, retained query state, or fabricated selectivity.
                Some(data) => Selection::Closure {
                    root,
                    inclusive: inclusive
                        || (keep_stored_root
                            && bitmap::contains_validated(data, root)
                                .map_err(super::EditionError::storage)?),
                    bound: bitmap::declared_cardinality(data)
                        .map_err(super::EditionError::storage)?
                        .saturating_add(usize::from(inclusive)),
                    data: data.to_vec(),
                },
                None => Selection::Members(Arc::new(if inclusive {
                    Set::from([root])
                } else {
                    Set::new()
                })),
            })
        })
    }

    pub(super) fn text_scope(&self, filters: &[serde_json::Value]) -> Result<Option<Selection>> {
        let mut result: Option<Selection> = None;
        for f in filters.iter().filter(|f| !self.expressions_filter(f)) {
            self.check_control()?;
            let next =
                if self.config.snomed_grammar && f["property"] == "constraint" && f["op"] == "=" {
                    super::ecl::text_scope(self, f)?
                } else if matches!(f["property"].as_str(), Some("concept" | "code"))
                    && matches!(f["op"].as_str(), Some("is-a" | "descendent-of"))
                    && let Some(root) = f["value"]
                        .as_str()
                        .map(|s| self.id(s))
                        .transpose()?
                        .flatten()
                {
                    self.hierarchy_scope(root, f["op"] == "is-a", false)?
                } else {
                    Selection::Members(self.cached_filter(f)?)
                };
            result = Some(match result {
                None => next,
                Some(prior) => prior.and(next),
            });
        }
        Ok(result)
    }

    pub(crate) fn edition_total(&self) -> usize {
        self.total
    }

    pub(crate) fn edition_active(&self) -> usize {
        self.active
    }

    fn is_wildcard_or_expressions(&self, f: &Value) -> bool {
        (self.config.snomed_grammar
            && f["property"] == "constraint"
            && f["op"] == "="
            && f["value"].as_str().is_some_and(|v| v.trim() == "*"))
            || self.expressions_filter(f)
    }

    /// O(1) count for a single SNOMED CT stored-closure filter (`is-a` / `descendent-of`),
    /// avoiding unpacking into a `Set` or `Vec<Id>` when only the total is needed (`count == 0`).
    pub(crate) fn filter_count_fast(
        &self,
        filters: &[Value],
        active_only: bool,
    ) -> Result<Option<usize>> {
        if !self.config.snomed_grammar {
            return Ok(None);
        }
        let kept: Vec<&Value> = filters
            .iter()
            .filter(|f| !self.expressions_filter(f))
            .collect();
        let [f] = kept.as_slice() else {
            return Ok(None);
        };
        let Some((root, include_self, _)) = self.closure_filter(f)? else {
            return Ok(None);
        };
        let limit = if active_only {
            self.active as Id
        } else {
            Id::MAX
        };
        self.with_descendants(root, |blob| {
            let Some(blob) = blob else {
                return Ok(None);
            };
            if !active_only {
                let card =
                    bitmap::declared_cardinality(blob).map_err(super::EditionError::storage)?;
                let has_root =
                    bitmap::contains_validated(blob, root).map_err(super::EditionError::storage)?;
                let total = match (include_self, has_root) {
                    (true, false) => card + 1,
                    (false, true) => card.saturating_sub(1),
                    _ => card,
                };
                return Ok(Some(total));
            }
            let mut total = 0usize;
            let mut has_root = false;
            bitmap::checked_ranges(
                blob,
                || self.check_control(),
                |lo, hi| {
                    let hi = hi.min(limit);
                    if lo > hi {
                        return;
                    }
                    if (lo..=hi).contains(&root) {
                        has_root = true;
                        if !include_self {
                            total += (u64::from(hi) - u64::from(lo)) as usize;
                            return;
                        }
                    }
                    total += (u64::from(hi) - u64::from(lo) + 1) as usize;
                },
            )?;
            if include_self && !has_root && root <= limit {
                total += 1;
            }
            Ok(Some(total))
        })
    }

    /// One page of a selection as edition-local IDs (without reading `concept.code`).
    pub(crate) fn page_ids_in_language(
        &self,
        filters: &[Value],
        active_only: bool,
        text: Option<&str>,
        offset: usize,
        count: usize,
        lang: Option<&str>,
    ) -> Result<Option<(usize, Vec<Id>)>> {
        typed::Provider(self).window_ids_page(filters, active_only, text, offset, count, lang)
    }

    /// `union_page` returning edition-local IDs instead of converting to code strings.
    pub(crate) fn union_page_ids(
        &self,
        clauses: &[&[Value]],
        active_only: bool,
        offset: usize,
        count: usize,
    ) -> Result<Option<(usize, Vec<Id>)>> {
        let mut seen = typed::IdBits::new(self.total);
        let mut total = 0usize;
        let mut page = Vec::new();
        for filters in clauses {
            self.check_control()?;
            let Some((_, ids)) = typed::Provider(self).window_ids(filters, active_only)? else {
                return Ok(None);
            };
            for id in ids {
                if !seen.insert(id) {
                    continue;
                }
                if total >= offset && page.len() < count {
                    page.push(id);
                }
                total += 1;
            }
        }
        Ok(Some((total, page)))
    }

    /// `union_page_excluding` returning edition-local IDs.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn union_page_excluding_ids(
        &self,
        includes: &[&[Value]],
        excludes: &[&[Value]],
        codes: &[String],
        active_only: bool,
        prior: &[String],
        foreign: Option<&super::Bits>,
        walk_whole: bool,
        offset: usize,
        count: usize,
    ) -> Result<Option<(usize, Vec<Id>)>> {
        let Some(excl) = self.exclusion(excludes)? else {
            return Ok(None);
        };
        let mut listed = Vec::with_capacity(includes.len());
        for filters in includes {
            self.check_filters(filters)?;
            if self.config.has_aliases() && self.has_alias_literal_filter(filters) {
                return Ok(None);
            }
            let covered = excludes.iter().any(|e| {
                e.iter()
                    .filter(|f| !self.is_wildcard_or_expressions(f))
                    .all(|f| filters.contains(f))
            });
            listed.push(!covered);
        }
        if !listed.contains(&true) {
            return Ok(Some((0, Vec::new())));
        }
        let mut excluded = match excl {
            super::excluding::Exclusion::All => return Ok(Some((0, Vec::new()))),
            super::excluding::Exclusion::Some(bits) => {
                typed::IdBits::from_excluding_bits(&bits, self.total)
            }
        };
        if let Some(foreign) = foreign {
            excluded.union_with(&typed::IdBits::from_excluding_bits(foreign, self.total));
        }
        if !codes.is_empty() {
            for id in self.concept_ids(codes)?.into_values() {
                excluded.insert(id);
            }
        }
        let mut seen = typed::IdBits::new(self.total);
        if !prior.is_empty() {
            for id in self.concept_ids(prior)?.into_values() {
                seen.insert(id);
            }
        }
        let mut total = 0usize;
        let mut page = Vec::new();
        for (filters, listed) in includes.iter().zip(listed) {
            self.check_control()?;
            if !listed {
                continue;
            }
            let mut keep = |id: Id| seen.insert(id) && !excluded.get(id);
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
                if !seen.insert(id) || excluded.get(id) {
                    continue;
                }
                if total >= offset && page.len() < count {
                    page.push(id);
                }
                total += 1;
            }
        }
        Ok(Some((total, page)))
    }

    /// Unordered membership predicate over local IDs matching `matches_id` plus optional
    /// `active_only` (`id <= self.active`).
    pub(crate) fn filter_predicate(
        &self,
        filters: &[Value],
        active_only: bool,
    ) -> Result<Option<typed::IdPredicate>> {
        self.check_filters(filters)?;
        if self.has_alias_literal_filter(filters) {
            return Ok(None);
        }
        let max_id = if active_only {
            self.active as Id
        } else {
            self.total as Id
        };
        let kept: Vec<&Value> = filters
            .iter()
            .filter(|f| !self.is_wildcard_or_expressions(f))
            .collect();
        if kept.is_empty() {
            return Ok(Some(typed::IdPredicate::All { max_id }));
        }
        if let [f] = kept.as_slice() {
            if let Some((root, inclusive, _)) = self.closure_filter(f)? {
                let data = self.with_descendants(root, |blob| Ok(blob.map(<[u8]>::to_vec)))?;
                if let Some(data) = data {
                    return Ok(Some(typed::IdPredicate::Closure {
                        root,
                        inclusive,
                        data,
                        max_id,
                    }));
                }
            }
            return Ok(Some(typed::IdPredicate::Set {
                set: self.cached_filter(f)?,
                max_id,
            }));
        }
        let mut sets = kept
            .into_iter()
            .map(|f| self.cached_filter(f))
            .collect::<Result<Vec<_>>>()?;
        sets.sort_by_key(|s| s.len());
        let (first, rest) = sets.split_first().unwrap();
        let mut bits = typed::IdBits::new(self.total);
        for id in first.iter() {
            if id > max_id {
                break;
            }
            if rest.iter().all(|s| s.contains(&id)) {
                bits.insert(id);
            }
        }
        Ok(Some(typed::IdPredicate::Bits { bits, max_id }))
    }

    /// Bitmap of local IDs for listed concept codes (exact spelling, alias-free editions).
    pub(crate) fn listed_id_bits(
        &self,
        codes: &[String],
        active_only: bool,
    ) -> Result<Option<typed::IdBits>> {
        if self.config.aliases {
            return Ok(None);
        }
        let max_id = if active_only {
            self.active as Id
        } else {
            self.total as Id
        };
        let mut bits = typed::IdBits::new(self.total);
        for id in self.concept_ids(codes)?.into_values() {
            if id <= max_id {
                bits.insert(id);
            }
        }
        Ok(Some(bits))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ids(values: &[Id]) -> Selection {
        Selection::Members(Arc::new(values.iter().copied().collect()))
    }

    #[test]
    fn seed_covers_the_exact_intersection_without_enumerating_both_sides() {
        let inclusion = Selection::Or(Box::new(ids(&[1, 2, 3, 4])), Box::new(ids(&[2, 5, 6])));
        let selection = Selection::Minus(
            Box::new(inclusion.and(ids(&[2, 5, 8]))),
            Box::new(ids(&[2])),
        );
        assert_eq!(selection.seed_bound(), 3);
        let mut seed = Vec::new();
        selection
            .visit_seed(&mut |id| {
                seed.push(id);
                Ok(())
            })
            .unwrap();
        assert_eq!(seed, [2, 5, 8]);
        let result: Vec<_> = (1..=9)
            .filter(|id| selection.accepts(*id).unwrap())
            .collect();
        assert_eq!(result, [5]);
    }
}
