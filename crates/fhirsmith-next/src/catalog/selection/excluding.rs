//! `page_union` with the excludes of the same edition applied as sets of local IDs.
use super::*;

impl View {
    /// A page of the ordered, de-duplicated union of several filter-only selections of one
    /// native edition (as `page_union`), less the codes that filter-only excludes of the same
    /// edition select (as `matches_many` decides them), the codes filter-only or whole
    /// excludes of other editions of the system select (`foreign`, by the codes the editions
    /// share), the codes in `codes` (excluded by code) and the codes in `prior` (codes an
    /// earlier include of this edition supplied). None when a selection or an exclude needs
    /// more than the edition itself; the caller then combines complete selections.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn page_union_excluding(
        &self,
        sys: &str,
        v: Option<&str>,
        clauses: &[&[Value]],
        excludes: &[&[Value]],
        foreign: &[(&str, &[Value])],
        codes: &[String],
        walk_whole: bool,
        active_only: bool,
        prior: &[String],
        offset: usize,
        count: usize,
    ) -> Result<Option<Page>, TxError> {
        self.check()?;
        let version = self.version(sys, v)?;
        let v = nonempty(&version);
        let Some(source) = self.specialized(sys, v) else {
            return Ok(None);
        };
        let layers = self.layers(sys, &version);
        let mut native = Vec::with_capacity(clauses.len());
        let mut closed = true;
        for filters in clauses {
            let (own, extra) = self.split_filters(sys, v, filters, &layers)?;
            if !extra.is_empty() {
                return Ok(None);
            }
            closed &= edition_selection_closed(Some(source), filters, (&own, &[]), None);
            native.push(own);
        }
        let mut native_excludes = Vec::with_capacity(excludes.len());
        for filters in excludes {
            let (own, extra) = self.split_filters(sys, v, filters, &layers)?;
            if !extra.is_empty() {
                return Ok(None);
            }
            native_excludes.push(own);
        }
        let native: Vec<&[Value]> = native.iter().map(Vec::as_slice).collect();
        let native_excludes: Vec<&[Value]> = native_excludes.iter().map(Vec::as_slice).collect();
        let edition = self.edition(source)?;
        // Excludes of other editions of the system: the concepts each selects there, as
        // this edition's IDs by the codes the two editions share (`id_map`), each edition's
        // excludes decided together.
        let mut translated: Option<crate::edition::Bits> = None;
        let mut by_version: Vec<(String, Vec<&[Value]>)> = Vec::new();
        for (other_version, filters) in foreign {
            let other_version = self.version(sys, nonempty(other_version))?;
            match by_version.iter_mut().find(|(v, _)| *v == other_version) {
                Some((_, list)) => list.push(filters),
                None => by_version.push((other_version, vec![filters])),
            }
        }
        for (other_version, lists) in &by_version {
            let ov = nonempty(other_version);
            let Some(other) = self.specialized(sys, ov) else {
                return Ok(None);
            };
            let other_layers = self.layers(sys, other_version);
            let mut own_lists = Vec::with_capacity(lists.len());
            for filters in lists {
                let (own, extra) = self.split_filters(sys, ov, filters, &other_layers)?;
                if !extra.is_empty() {
                    return Ok(None);
                }
                own_lists.push(own);
            }
            let own_lists: Vec<&[Value]> = own_lists.iter().map(Vec::as_slice).collect();
            let other_edition = self.edition(other)?;
            let Some(exclusion) = other_edition.exclusion(&own_lists).map_err(TxError::from)?
            else {
                return Ok(None);
            };
            let Some(map) = self.id_map(source, other, &edition, &other_edition)? else {
                return Ok(None);
            };
            let bits = edition.foreign_exclusion(&exclusion, &map);
            match &mut translated {
                Some(t) => t.union_with(&bits),
                None => translated = Some(bits),
            }
        }
        let Some(p) = edition
            .union_page_excluding(
                &native,
                &native_excludes,
                codes,
                active_only,
                prior,
                translated.as_ref(),
                walk_whole,
                offset,
                count,
            )
            .map_err(TxError::from)?
        else {
            return Ok(None);
        };
        Ok(Some(Page {
            total: p.total,
            codes: p.codes,
            closed,
        }))
    }
    /// `page_union_excluding` returning edition-local IDs.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn page_union_excluding_ids(
        &self,
        sys: &str,
        v: Option<&str>,
        clauses: &[&[Value]],
        excludes: &[&[Value]],
        foreign: &[(&str, &[Value])],
        codes: &[String],
        walk_whole: bool,
        active_only: bool,
        prior: &[String],
        offset: usize,
        count: usize,
    ) -> Result<Option<crate::edition::typed::EditionPage>, TxError> {
        self.check()?;
        let version = self.version(sys, v)?;
        let v = nonempty(&version);
        let Some(source) = self.specialized(sys, v) else {
            return Ok(None);
        };
        let layers = self.layers(sys, &version);
        let mut native = Vec::with_capacity(clauses.len());
        let mut closed = true;
        for filters in clauses {
            let (own, extra) = self.split_filters(sys, v, filters, &layers)?;
            if !extra.is_empty() {
                return Ok(None);
            }
            closed &= edition_selection_closed(Some(source), filters, (&own, &[]), None);
            native.push(own);
        }
        let mut native_excludes = Vec::with_capacity(excludes.len());
        for filters in excludes {
            let (own, extra) = self.split_filters(sys, v, filters, &layers)?;
            if !extra.is_empty() {
                return Ok(None);
            }
            native_excludes.push(own);
        }
        let native: Vec<&[Value]> = native.iter().map(Vec::as_slice).collect();
        let native_excludes: Vec<&[Value]> = native_excludes.iter().map(Vec::as_slice).collect();
        let edition = self.edition(source)?;
        let mut translated: Option<crate::edition::Bits> = None;
        let mut by_version: Vec<(String, Vec<&[Value]>)> = Vec::new();
        for (other_version, filters) in foreign {
            let other_version = self.version(sys, nonempty(other_version))?;
            match by_version.iter_mut().find(|(v, _)| *v == other_version) {
                Some((_, list)) => list.push(filters),
                None => by_version.push((other_version, vec![filters])),
            }
        }
        for (other_version, lists) in &by_version {
            let ov = nonempty(other_version);
            let Some(other) = self.specialized(sys, ov) else {
                return Ok(None);
            };
            let other_layers = self.layers(sys, other_version);
            let mut own_lists = Vec::with_capacity(lists.len());
            for filters in lists {
                let (own, extra) = self.split_filters(sys, ov, filters, &other_layers)?;
                if !extra.is_empty() {
                    return Ok(None);
                }
                own_lists.push(own);
            }
            let own_lists: Vec<&[Value]> = own_lists.iter().map(Vec::as_slice).collect();
            let other_edition = self.edition(other)?;
            let Some(exclusion) = other_edition.exclusion(&own_lists).map_err(TxError::from)?
            else {
                return Ok(None);
            };
            let Some(map) = self.id_map(source, other, &edition, &other_edition)? else {
                return Ok(None);
            };
            let bits = edition.foreign_exclusion(&exclusion, &map);
            match &mut translated {
                Some(t) => t.union_with(&bits),
                None => translated = Some(bits),
            }
        }
        let Some((total, ids)) = edition
            .union_page_excluding_ids(
                &native,
                &native_excludes,
                codes,
                active_only,
                prior,
                translated.as_ref(),
                walk_whole,
                offset,
                count,
            )
            .map_err(TxError::from)?
        else {
            return Ok(None);
        };
        Ok(Some(crate::edition::typed::EditionPage {
            total,
            ids,
            closed,
        }))
    }
    /// The ID map from edition `from` to `to` of one code system (`Edition::id_map`), built
    /// on first use and kept for the catalog generation (`Readers::id_map`).
    fn id_map(
        &self,
        from: &Source,
        to: &Source,
        from_edition: &Edition,
        to_edition: &Edition,
    ) -> Result<Option<std::sync::Arc<Vec<u32>>>, TxError> {
        let _span = crate::trace::span(crate::trace::Kind::Set, None, || {
            "map the concept IDs of one edition to another's by code".to_owned()
        });
        self.catalog
            .readers
            .id_map(&from.path, &to.path, || from_edition.id_map(to_edition))
            .map_err(TxError::from)
    }
}
