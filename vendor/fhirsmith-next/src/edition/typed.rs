//! Experimental edition-bound execution contract. Local IDs must never be used
//! outside the immutable source which allocated them. The view above this module
//! owns overlay, import, version, procedural/open and wire-format semantics.
use super::{Edition, Id, Result, Set, ecl, err, sql_array};
use rusqlite::OptionalExtension;
use serde_json::Value;
use std::{borrow::Cow, cell::RefCell, collections::HashMap};

#[derive(Clone, Copy)]
pub(crate) enum Projection {
    Validation,
    Full,
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Core<'a> {
    pub id: Id,
    pub code: Cow<'a, str>,
    pub display: Option<Cow<'a, str>>,
    pub definition: Option<Cow<'a, str>>,
    pub active: bool,
}

#[derive(Default)]
struct Request {
    ids: HashMap<String, HashMap<String, Id>>,
    /// The display and activity of the concepts the last SQLite `codes` read of this request
    /// returned, by file, in its order: a flat page of those concepts reads them from here
    /// (`Provider::take_read_rows`), not with a second statement. Within one request only.
    rows: Option<(String, Vec<Id>, Vec<ReadRow>)>,
    report: Option<[usize; 15]>,
}

/// A concept's display and activity as `codes` read them.
type ReadRow = (Option<String>, bool);

/// The most concepts `codes` keeps the display of for the request (as `remember`'s bound).
const KEPT_ROWS: usize = 16384;

thread_local! { static REQUEST: RefCell<Option<Request>> = const { RefCell::new(None) }; }

pub struct RequestScope;
impl RequestScope {
    pub fn start(diagnostics: bool) -> Self {
        REQUEST.with_borrow_mut(|s| {
            *s = Some(Request {
                report: diagnostics.then_some([0; 15]),
                ..Default::default()
            })
        });
        Self
    }
    pub fn report(&self) -> Option<String> {
        REQUEST.with_borrow(|slot| {
            slot.as_ref()?.report.map(|r| {
                [
                    "resolve",
                    "codes",
                    "core",
                    "reuse",
                    "hierarchy",
                    "membership",
                    "window",
                    "relations",
                    "sql_fallback",
                    "flat_sql",
                    "posting_sql",
                    "dot_sql",
                    "ranked_hit",
                    "ranked_build",
                    "ranked_join",
                ]
                .iter()
                .zip(r)
                .map(|(k, v)| format!("{k}={v}"))
                .collect::<Vec<_>>()
                .join(",")
            })
        })
    }
}
impl Drop for RequestScope {
    fn drop(&mut self) {
        REQUEST.with_borrow_mut(|s| *s = None);
    }
}

pub(super) fn mark(index: usize, n: usize) {
    REQUEST.with_borrow_mut(|s| {
        if let Some(r) = s.as_mut().and_then(|x| x.report.as_mut()) {
            r[index] += n;
        }
    });
}
pub(crate) struct Provider<'a>(pub &'a Edition);

impl<'a> Provider<'a> {
    // Pooled readers of the same immutable file share identities inside this request.
    pub(super) fn with_known<T>(&self, f: impl FnOnce(Option<&HashMap<String, Id>>) -> T) -> T {
        let scope = self.0.db.path();
        REQUEST.with_borrow(|request| f(scope.and_then(|scope| request.as_ref()?.ids.get(scope))))
    }

    fn known(&self, code: &str) -> Option<Id> {
        self.with_known(|ids| ids?.get(code).copied())
    }

    /// Unlike resolve, this never returns an alias ID.
    pub(super) fn canonical_id(&self, code: &str) -> Result<Option<Id>> {
        if let Some(id) = self.known(code)
            && !self.0.config.aliases
        {
            return Ok(Some(id));
        }
        self.0.plain_id(code)
    }
    fn remember(&self, records: impl Iterator<Item = (String, Id)>) {
        let Some(scope) = self.0.db.path() else {
            return;
        };
        REQUEST.with_borrow_mut(|s| {
            let Some(req) = s.as_mut() else { return };
            if !req.ids.contains_key(scope) {
                req.ids.insert(scope.into(), HashMap::new());
            }
            let ids = req.ids.get_mut(scope).unwrap();
            let remaining = 16384_usize.saturating_sub(ids.len());
            ids.extend(records.take(remaining));
        });
    }
    pub fn resolve(&self, code: &str) -> Result<Option<Id>> {
        mark(0, 1);
        if let Some(id) = self.known(code) {
            mark(3, 1);
            self.0.note_content();
            return Ok(Some(id));
        }
        let mut id = self.0.plain_id(code)?;
        if id.is_none() && self.0.config.aliases {
            id = {
                // an identifier accepted as a code (resolves 1 or 2); the lowest resolves,
                // then property, then subject
                self.0
                    .db
                    .prepare_cached("SELECT subject_id FROM identifier WHERE value=? AND resolves>0 ORDER BY resolves,property_id,subject_id LIMIT 1")
                    .map_err(err)?
                    .query_row([self.0.identifier_value(code)], |r| r.get(0))
                    .optional()
                    .map_err(err)?
            };
        }
        if let Some(id) = id {
            self.0.note_content();
            self.remember(std::iter::once_with(|| (code.into(), id)));
        }
        Ok(id)
    }
    // Rows absent from the edition are omitted. Preserve input order and repeats.
    pub fn codes(&self, ids: &[Id]) -> Result<Vec<String>> {
        mark(1, 1);
        if ids.is_empty() {
            return Ok(Vec::new());
        }
        let _traced = crate::trace::span(crate::trace::Kind::Rows, Some(&self.0.system), || {
            format!("read the codes of {} concepts", ids.len())
        });
        let keep = ids.len() <= KEPT_ROWS;
        let sql = if keep {
            "SELECT c.code,c.id,c.display,c.active FROM rarray(?) j CROSS JOIN concept c ON c.id=j.value"
        } else {
            "SELECT c.code,c.id FROM rarray(?) j CROSS JOIN concept c ON c.id=j.value"
        };
        // (read in id order, which follows the file's b-tree, then put in the order asked:
        // a page in rank order touches the table's pages at random otherwise)
        let mut sorted = ids.to_vec();
        sorted.sort_unstable();
        sorted.dedup();
        let mut read: Vec<(Id, String, Option<String>, bool)> = Vec::with_capacity(sorted.len());
        let mut stmt = self.0.db.prepare_cached(sql).map_err(err)?;
        let mut rows = stmt.query([sql_array(sorted)]).map_err(err)?;
        while let Some(r) = rows.next().map_err(err)? {
            read.push((
                r.get::<_, Id>(1).map_err(err)?,
                r.get::<_, String>(0).map_err(err)?,
                if keep {
                    r.get::<_, Option<String>>(2).map_err(err)?
                } else {
                    None
                },
                keep && r.get::<_, bool>(3).map_err(err)?,
            ));
        }
        drop(rows);
        let mut pairs = Vec::with_capacity(ids.len());
        let mut kept = Vec::with_capacity(if keep { ids.len() } else { 0 });
        for id in ids {
            // (absent ids are omitted; repeats kept)
            if let Ok(at) = read.binary_search_by_key(id, |r| r.0) {
                let (id, code, display, active) = &read[at];
                pairs.push((code.clone(), *id));
                if keep {
                    kept.push((display.clone(), *active));
                }
            }
        }
        if !pairs.is_empty() {
            self.0.note_content();
        }
        self.remember(pairs.iter().cloned());
        if keep && let Some(scope) = self.0.db.path() {
            let read: Vec<Id> = pairs.iter().map(|(_, id)| *id).collect();
            REQUEST.with_borrow_mut(|s| {
                if let Some(req) = s.as_mut() {
                    req.rows = Some((scope.into(), read, kept));
                }
            });
        }
        Ok(pairs.into_iter().map(|(code, _)| code).collect())
    }
    /// The display and activity of each of `ids` when the request's last SQLite `codes` read
    /// of this file returned exactly these concepts in this order (taken: read once).
    pub(super) fn take_read_rows(&self, ids: &[Id]) -> Option<Vec<ReadRow>> {
        let scope = self.0.db.path()?;
        REQUEST.with_borrow_mut(|s| {
            let req = s.as_mut()?;
            let (file, read, _) = req.rows.as_ref()?;
            if file != scope || read.as_slice() != ids {
                return None;
            }
            req.rows.take().map(|(_, _, rows)| rows)
        })
    }
    // A set read: order is unspecified; recover page order from the selection.
    pub fn core(&self, codes: &[String], project: Projection) -> Result<Vec<Core<'a>>> {
        mark(2, 1);
        let known: Option<Vec<Id>> =
            self.with_known(|known| codes.iter().map(|code| known?.get(code).copied()).collect());
        let by_id = known.is_some();
        let values = if let Some(ids) = known {
            mark(3, ids.len());
            sql_array(ids)
        } else {
            sql_array(codes.iter().cloned())
        };
        let sql = self.0.sql_owned(// the definition a concept shows: its kind 1 item with preferred = 1
            format!(
                "SELECT c.id,c.code,c.display,{},c.active FROM concept c WHERE {} IN rarray(?)",
                match project {
                    Projection::Full => "(SELECT d.text FROM item d WHERE d.concept_id=c.id AND d.kind=1 AND d.preferred=1 LIMIT 1)",
                    Projection::Validation => "NULL",
                },
                if by_id { "c.id" } else { "c.cs_id={cs} AND c.code" },
            ));
        let mut stmt = self.0.db.prepare_cached(&sql).map_err(err)?;
        let rows = stmt
            .query_map([values], |r| {
                Ok(Core {
                    id: r.get(0)?,
                    code: Cow::Owned(r.get(1)?),
                    display: r.get::<_, Option<String>>(2)?.map(Cow::Owned),
                    definition: r.get::<_, Option<String>>(3)?.map(Cow::Owned),
                    active: r.get(4)?,
                })
            })
            .map_err(err)?
            .collect::<rusqlite::Result<Vec<_>>>()
            .map_err(err)?;
        if !rows.is_empty() {
            self.0.note_content();
        }
        if !by_id {
            self.remember(rows.iter().map(|r| (r.code.to_string(), r.id)));
        }
        Ok(rows)
    }
    /// `core` directly by local IDs, avoiding the `KEPT_ROWS` memo ceiling and secondary
    /// code-index lookups on large single-edition pages.
    pub fn core_by_ids(&self, ids: &[Id], project: Projection) -> Result<Vec<Core<'a>>> {
        mark(2, 1);
        if ids.is_empty() {
            return Ok(Vec::new());
        }
        mark(3, ids.len());
        let mut sorted = ids.to_vec();
        sorted.sort_unstable();
        sorted.dedup();
        let sql = match project {
            Projection::Full => {
                "SELECT c.id,c.code,c.display,(SELECT d.text FROM item d WHERE d.concept_id=c.id AND d.kind=1 AND d.preferred=1 LIMIT 1),c.active FROM rarray(?) j CROSS JOIN concept c ON c.id=j.value"
            }
            Projection::Validation => {
                "SELECT c.id,c.code,c.display,NULL,c.active FROM rarray(?) j CROSS JOIN concept c ON c.id=j.value"
            }
        };
        let mut stmt = self.0.db.prepare_cached(sql).map_err(err)?;
        let rows = stmt
            .query_map([sql_array(sorted)], |r| {
                Ok(Core {
                    id: r.get(0)?,
                    code: Cow::Owned(r.get(1)?),
                    display: r.get::<_, Option<String>>(2)?.map(Cow::Owned),
                    definition: r.get::<_, Option<String>>(3)?.map(Cow::Owned),
                    active: r.get(4)?,
                })
            })
            .map_err(err)?
            .collect::<rusqlite::Result<Vec<_>>>()
            .map_err(err)?;
        if !rows.is_empty() {
            self.0.note_content();
        }
        Ok(rows)
    }
    pub fn hierarchy(&self, parent: Id, child: Id) -> Result<bool> {
        mark(4, 1);
        self.0.sql_descendant_contains(parent, child)
    }
    pub fn membership(&self, code: &str, filters: &[Value], point: bool) -> Result<bool> {
        mark(5, 1);
        self.0.sql_matches_native(code, filters, point)
    }
    pub fn window(
        &self,
        filters: &[Value],
        active: bool,
        text: Option<&str>,
        offset: usize,
        count: usize,
        lang: Option<&str>,
    ) -> Result<(usize, Vec<String>)> {
        mark(6, 1);
        self.0.check_filters(filters)?;
        // cs-snomed.js: `expressions = true/false` is a validation modifier with filterSize 0;
        // expanding a ValueSet whose only filter is `expressions` enumerates 0 concepts.
        if !filters.is_empty() && filters.iter().all(|f| self.0.expressions_filter(f)) {
            return Ok((0, Vec::new()));
        }
        let concepts = if let Some((total, ids)) = self
            .0
            .sql_posting_window(filters, active, text, offset, count)?
        {
            (total, self.codes(&ids)?)
        } else {
            self.0
                .sql_page_in_language(filters, active, text, offset, count, lang)?
        };
        match self.0.alias_listing(filters)? {
            None => Ok(concepts),
            Some(aliases) => self.0.alias_window(
                concepts,
                aliases.as_deref(),
                active,
                text,
                offset,
                count,
                lang,
            ),
        }
    }
    // One selection in page order as local IDs, for combining selections of
    // the same edition before any row is read. None: the edition has no ID order.
    pub fn window_ids(&self, filters: &[Value], active: bool) -> Result<Option<(usize, Vec<Id>)>> {
        mark(6, 1);
        self.0.check_filters(filters)?;
        if !filters.is_empty() && filters.iter().all(|f| self.0.expressions_filter(f)) {
            return Ok(Some((0, Vec::new())));
        }
        // Aliases have no ID of their own.
        if self.0.alias_listing(filters)?.is_some() {
            return Ok(None);
        }
        if let Some(page) = self
            .0
            .sql_posting_window(filters, active, None, 0, usize::MAX)?
        {
            return Ok(Some(page));
        }
        self.0
            .sql_page_ids(filters, active, None, 0, usize::MAX, None)
            .map(Some)
    }
    /// One page of a selection as local IDs (`window` without converting IDs to codes).
    /// Returns `Ok(None)` for alias listings.
    pub fn window_ids_page(
        &self,
        filters: &[Value],
        active: bool,
        text: Option<&str>,
        offset: usize,
        count: usize,
        lang: Option<&str>,
    ) -> Result<Option<(usize, Vec<Id>)>> {
        self.0.check_filters(filters)?;
        if !filters.is_empty() && filters.iter().all(|f| self.0.expressions_filter(f)) {
            return Ok(Some((0, Vec::new())));
        }
        if self.0.alias_listing(filters)?.is_some() {
            return Ok(None);
        }
        mark(6, 1);
        let text = text.filter(|s| !s.is_empty());
        if count == 0
            && text.is_none()
            && let Some(total) = self.0.filter_count_fast(filters, active)?
        {
            return Ok(Some((total, Vec::new())));
        }
        if let Some(page) = self
            .0
            .sql_posting_window(filters, active, text, offset, count)?
        {
            return Ok(Some(page));
        }
        self.0.check_control()?;
        self.0
            .sql_page_ids(filters, active, text, offset, count, lang)
            .map(Some)
    }
    // Grouped relations include typed literal targets and directed ID targets.
    // The callback receives every requested ID once, including empty groups.
    pub(super) fn relationships(
        &self,
        ids: &Set,
        reverse: bool,
        visit: impl FnMut(Id, &[ecl::Relation]) -> Result<()>,
    ) -> Result<()> {
        mark(7, 1);
        ecl::relations_sql(self.0, ids, reverse, visit)
    }
    pub(crate) fn relationships_count(&self, ids: &Set, reverse: bool) -> Result<usize> {
        let mut total = 0usize;
        self.relationships(ids, reverse, |_, rels| {
            total += rels.len();
            Ok(())
        })?;
        Ok(total)
    }
}
pub(super) fn fallback() {
    mark(8, 1);
}

/// One page of a native edition selection kept in edition-local concept IDs.
pub(crate) struct EditionPage {
    pub total: usize,
    pub ids: Vec<Id>,
    pub closed: bool,
}

/// Immutable identity and bounds of a native edition file for same-edition set algebra.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct EditionIdentity {
    pub path: std::path::PathBuf,
    pub edition_total: usize,
    pub edition_active: usize,
    /// The file has unlisted concepts (conceptStatus `unlisted`): a selection leaves them out.
    pub unlisted: bool,
}

/// A page's codes and displays in page order, read from SQLite in one sorted B-tree pass.
pub(crate) struct MappedCodeDisplays(pub(super) Vec<(String, Option<String>)>);

impl MappedCodeDisplays {
    pub(crate) fn len(&self) -> usize {
        self.0.len()
    }
    pub(crate) fn iter(&self) -> impl ExactSizeIterator<Item = (&str, Option<&str>)> {
        self.0.iter().map(|(c, d)| (c.as_str(), d.as_deref()))
    }
}

/// Dense bitmap of edition-local concept IDs with word-level set algebra.
#[derive(Clone)]
pub(crate) struct IdBits(Vec<u64>);

impl IdBits {
    pub(crate) fn new(total: usize) -> Self {
        Self(vec![0; total / 64 + 1])
    }
    pub(crate) fn all(max_id: Id) -> Self {
        let mut b = Self::new(max_id as usize);
        if max_id >= 1 {
            b.insert_range(1, max_id);
        }
        b
    }
    #[inline]
    pub(crate) fn get(&self, id: Id) -> bool {
        self.0
            .get(id as usize / 64)
            .is_some_and(|w| w & (1u64 << (id % 64)) != 0)
    }
    #[inline]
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
    pub(crate) fn truncate_above(&mut self, max_id: Id) {
        let keep_word = max_id as usize / 64;
        if keep_word >= self.0.len() {
            return;
        }
        let bit = max_id as usize % 64;
        self.0[keep_word] &= u64::MAX >> (63 - bit);
        for w in &mut self.0[keep_word + 1..] {
            *w = 0;
        }
    }
    pub(crate) fn union_with(&mut self, other: &IdBits) {
        if self.0.len() < other.0.len() {
            self.0.resize(other.0.len(), 0);
        }
        for (w, o) in self.0.iter_mut().zip(&other.0) {
            *w |= o;
        }
    }
    pub(crate) fn intersect_with(&mut self, other: &IdBits) {
        for (i, w) in self.0.iter_mut().enumerate() {
            *w &= other.0.get(i).copied().unwrap_or(0);
        }
    }
    pub(crate) fn subtract_with(&mut self, other: &IdBits) {
        for (w, o) in self.0.iter_mut().zip(&other.0) {
            *w &= !o;
        }
    }
    /// Unions `added` into `self`, ignoring bits in `excluded` and above `max_id`,
    /// returning how many newly-set non-excluded bits were added.
    pub(crate) fn union_excluding_count_new(
        &mut self,
        added: &IdBits,
        excluded: Option<&IdBits>,
        max_id: Id,
    ) -> usize {
        let last_word = (max_id as usize / 64).min(added.0.len().saturating_sub(1));
        if added.0.is_empty() || max_id == 0 {
            return 0;
        }
        if self.0.len() <= last_word {
            self.0.resize(last_word + 1, 0);
        }
        let last_mask = if last_word == max_id as usize / 64 {
            u64::MAX >> (63 - (max_id as usize % 64))
        } else {
            u64::MAX
        };
        let mut count = 0usize;
        for i in 0..=last_word {
            let a = if i == last_word {
                added.0[i] & last_mask
            } else {
                added.0[i]
            };
            if a == 0 {
                continue;
            }
            let e = excluded.and_then(|ex| ex.0.get(i).copied()).unwrap_or(0);
            let w = &mut self.0[i];
            let fresh = a & !*w & !e;
            *w |= a;
            count += fresh.count_ones() as usize;
        }
        count
    }
    /// Inserts `lo..=hi` into `self`, ignoring bits in `excluded`, returning how many
    /// newly-set non-excluded bits were added.
    pub(crate) fn insert_range_excluding_count_new(
        &mut self,
        lo: Id,
        hi: Id,
        excluded: Option<&IdBits>,
    ) -> usize {
        if lo > hi {
            return 0;
        }
        let (first, last) = (lo as usize / 64, hi as usize / 64);
        if last >= self.0.len() {
            self.0.resize(last + 1, 0);
        }
        let low_mask = |bit: usize| u64::MAX << bit;
        let high_mask = |bit: usize| u64::MAX >> (63 - bit);
        let mut count = 0usize;
        if first == last {
            let mask = low_mask(lo as usize % 64) & high_mask(hi as usize % 64);
            let e = excluded
                .and_then(|ex| ex.0.get(first).copied())
                .unwrap_or(0);
            let w = &mut self.0[first];
            count += (mask & !*w & !e).count_ones() as usize;
            *w |= mask;
            return count;
        }
        {
            let mask = low_mask(lo as usize % 64);
            let e = excluded
                .and_then(|ex| ex.0.get(first).copied())
                .unwrap_or(0);
            let w = &mut self.0[first];
            count += (mask & !*w & !e).count_ones() as usize;
            *w |= mask;
        }
        for wi in first + 1..last {
            let e = excluded.and_then(|ex| ex.0.get(wi).copied()).unwrap_or(0);
            let w = &mut self.0[wi];
            count += (!*w & !e).count_ones() as usize;
            *w = u64::MAX;
        }
        {
            let mask = high_mask(hi as usize % 64);
            let e = excluded.and_then(|ex| ex.0.get(last).copied()).unwrap_or(0);
            let w = &mut self.0[last];
            count += (mask & !*w & !e).count_ones() as usize;
            *w |= mask;
        }
        count
    }
    pub(crate) fn from_excluding_bits(bits: &super::Bits, total: usize) -> Self {
        let mut out = Self::new(total);
        for id in 1..=total as Id {
            if bits.get(id) {
                out.insert(id);
            }
        }
        out
    }
}

/// Unordered membership predicate over local IDs of one edition.
pub(crate) enum IdPredicate {
    All {
        max_id: Id,
    },
    Closure {
        root: Id,
        inclusive: bool,
        data: Vec<u8>,
        max_id: Id,
    },
    Bits {
        bits: IdBits,
        max_id: Id,
    },
    Set {
        set: std::sync::Arc<Set>,
        max_id: Id,
    },
}

impl IdPredicate {
    #[inline]
    pub(crate) fn accepts(&self, id: Id) -> Result<bool> {
        match self {
            Self::All { max_id } => Ok(id >= 1 && id <= *max_id),
            Self::Closure {
                root,
                inclusive,
                data,
                max_id,
            } => {
                if id == 0 || id > *max_id {
                    return Ok(false);
                }
                if id == *root {
                    Ok(*inclusive)
                } else {
                    super::bitmap::contains_validated(data, id)
                        .map_err(super::EditionError::storage)
                }
            }
            Self::Bits { bits, max_id } => Ok(id <= *max_id && bits.get(id)),
            Self::Set { set, max_id } => Ok(id <= *max_id && set.contains(&id)),
        }
    }
    pub(crate) fn add_to_bits(&self, out: &mut IdBits) -> Result<()> {
        match self {
            Self::All { max_id } => {
                if *max_id >= 1 {
                    out.insert_range(1, *max_id);
                }
            }
            Self::Closure {
                root,
                inclusive,
                data,
                max_id,
            } => {
                let limit = *max_id;
                let root = *root;
                let inclusive = *inclusive;
                super::bitmap::ranges(data, |lo, hi| {
                    let hi = hi.min(limit);
                    if lo > hi {
                        return;
                    }
                    if !inclusive && (lo..=hi).contains(&root) {
                        if lo < root {
                            out.insert_range(lo, root - 1);
                        }
                        if root < hi {
                            out.insert_range(root + 1, hi);
                        }
                    } else {
                        out.insert_range(lo, hi);
                    }
                })
                .map_err(super::EditionError::storage)?;
                if inclusive && root >= 1 && root <= limit {
                    out.insert(root);
                }
            }
            Self::Bits { bits, max_id } => {
                let mut copy = bits.clone();
                copy.truncate_above(*max_id);
                out.union_with(&copy);
            }
            Self::Set { set, max_id } => {
                for id in set.iter() {
                    if id > *max_id {
                        break;
                    }
                    out.insert(id);
                }
            }
        }
        Ok(())
    }
    pub(crate) fn to_bits(&self, total: usize) -> Result<IdBits> {
        match self {
            Self::All { max_id } => Ok(IdBits::all(*max_id)),
            Self::Bits { bits, max_id } => {
                let mut copy = bits.clone();
                copy.truncate_above(*max_id);
                Ok(copy)
            }
            _ => {
                let mut out = IdBits::new(total);
                self.add_to_bits(&mut out)?;
                Ok(out)
            }
        }
    }
    /// Unions every ID accepted by `self` (and `<= limit`) into `seen`, ignoring bits in
    /// `excluded`, returning how many newly-set non-excluded bits were added.
    pub(crate) fn union_excluding_count_new(
        &self,
        seen: &mut IdBits,
        excluded: Option<&IdBits>,
        limit: Id,
    ) -> Result<usize> {
        match self {
            Self::All { max_id } => {
                let hi = (*max_id).min(limit);
                Ok(if hi >= 1 {
                    seen.insert_range_excluding_count_new(1, hi, excluded)
                } else {
                    0
                })
            }
            Self::Closure {
                root,
                inclusive,
                data,
                max_id,
            } => {
                let eff_max = (*max_id).min(limit);
                let root = *root;
                let inclusive = *inclusive;
                let mut count = 0usize;
                super::bitmap::ranges(data, |lo, hi| {
                    let hi = hi.min(eff_max);
                    if lo > hi {
                        return;
                    }
                    if !inclusive && (lo..=hi).contains(&root) {
                        if lo < root {
                            count += seen.insert_range_excluding_count_new(lo, root - 1, excluded);
                        }
                        if root < hi {
                            count += seen.insert_range_excluding_count_new(root + 1, hi, excluded);
                        }
                    } else {
                        count += seen.insert_range_excluding_count_new(lo, hi, excluded);
                    }
                })
                .map_err(super::EditionError::storage)?;
                if inclusive && root >= 1 && root <= eff_max {
                    let is_excl = excluded.is_some_and(|e| e.get(root));
                    if seen.insert(root) && !is_excl {
                        count += 1;
                    }
                }
                Ok(count)
            }
            Self::Bits { bits, max_id } => {
                Ok(seen.union_excluding_count_new(bits, excluded, (*max_id).min(limit)))
            }
            Self::Set { set, max_id } => {
                let eff_max = (*max_id).min(limit);
                let mut count = 0usize;
                for id in set.iter() {
                    if id > eff_max {
                        break;
                    }
                    let is_excl = excluded.is_some_and(|e| e.get(id));
                    if seen.insert(id) && !is_excl {
                        count += 1;
                    }
                }
                Ok(count)
            }
        }
    }
}

#[cfg(test)]
#[allow(clippy::too_many_arguments)]
pub(crate) fn create_test_edition(
    path: &std::path::Path,
    uri: &str,
    total: u32,
    active: u32,
    code: impl Fn(u32) -> String,
    display: impl Fn(u32) -> Option<String>,
    behaviour: &[(&str, &str)],
) -> rusqlite::Connection {
    super::format1::test_file::create(path, uri, total, active, code, display, behaviour)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bulk_reads_preserve_id_order_and_text_codes() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("bulk.db");
        let db = super::super::format1::test_file::create(
            &path,
            super::super::SCT,
            3,
            2,
            |id| ["001", "1", "quoted \" code"][id as usize - 1].to_owned(),
            |id| (id == 1).then(|| "First".to_owned()),
            &[("grammar", "\"snomed\"")],
        );
        db.execute_batch(
            "INSERT INTO item VALUES
               (4,1,1,123,1,NULL,NULL,'Definition',1,1,NULL),
               (5,2,0,NULL,1,NULL,NULL,'No source ID',1,0,NULL);",
        )
        .unwrap();
        drop(db);
        let edition = Edition::open(&path).unwrap();
        let provider = Provider(&edition);
        let _scope = RequestScope::start(false);
        let codes = ["quoted \" code".to_owned(), "001".to_owned()];
        for _ in 0..2 {
            let rows = provider.core(&codes, Projection::Full).unwrap();
            assert_eq!(rows.len(), 2);
            let first = rows.iter().find(|r| r.id == 1).unwrap();
            assert_eq!(first.code, "001");
            assert_eq!(first.definition.as_deref(), Some("Definition"));
            let retired = rows.iter().find(|r| r.id == 3).unwrap();
            assert!(!retired.active);
            assert_eq!(retired.display, None);
        }
        assert_eq!(
            provider.codes(&[3, 99, 1, 2, 3]).unwrap(),
            ["quoted \" code", "001", "1", "quoted \" code"],
        );
        assert!(provider.codes(&[]).unwrap().is_empty());
        assert!(
            provider
                .core(&[], Projection::Validation)
                .unwrap()
                .is_empty()
        );
        assert_eq!(
            edition.node_codes(&[5, 4, 1, 99, 4]).unwrap(),
            HashMap::from([(1, "001".to_owned()), (4, "123".to_owned())]),
        );
        let mut paged = vec!["missing".to_owned(); 512];
        paged.extend(codes);
        let expansion = edition.flat_expansion(&paged).unwrap().unwrap();
        assert_eq!(expansion.len(), 2);
        assert_eq!(expansion["001"].1.display(), Some("First"));
        assert!(expansion["quoted \" code"].1.display.is_none());
    }

    #[test]
    fn id_bits_set_algebra_and_counts() {
        let mut a = IdBits::new(300);
        a.insert_range(1, 130);
        a.insert(200);
        let mut b = IdBits::new(300);
        b.insert_range(100, 220);
        let mut excl = IdBits::new(300);
        excl.insert_range(120, 140);
        excl.insert(205);

        let mut seen = a.clone();
        let added = seen.union_excluding_count_new(&b, Some(&excl), 210);
        // b in 100..=210 minus a (100..=130, 200) minus excl (120..=140, 205):
        // 141..=199 (59) + 201..=204 (4) + 206..=210 (5) = 68
        assert_eq!(added, 68);
        assert!(seen.get(141));
        assert!(!seen.get(211));

        let mut inter = a.clone();
        inter.intersect_with(&b);
        assert!(inter.get(100));
        assert!(inter.get(130));
        assert!(inter.get(200));
        assert!(!inter.get(99));
        assert!(!inter.get(131));

        inter.subtract_with(&excl);
        assert!(inter.get(119));
        assert!(!inter.get(120));
        assert!(inter.get(200));
    }

    #[test]
    fn large_page_id_hydration_bypasses_kept_rows_cliff() {
        // Build an edition with > KEPT_ROWS (16,384) active concepts + 1 inactive concept.
        let active_n: usize = KEPT_ROWS + 616; // 17,000 active concepts
        let total_n: usize = active_n + 1;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("large17k.db");
        let db = super::super::format1::test_file::create(
            &path,
            super::super::SCT,
            0,
            0,
            |_| String::new(),
            |_| None,
            &[("grammar", "\"snomed\"")],
        );
        db.execute_batch("PRAGMA synchronous = OFF; BEGIN;")
            .unwrap();
        db.execute(
            "UPDATE code_system SET concept_count=?1, active_count=?2 WHERE cs_id=1",
            rusqlite::params![total_n as u32, active_n as u32],
        )
        .unwrap();
        {
            let mut ins = db
                .prepare("INSERT INTO concept VALUES(?1,1,?2,?3,?4)")
                .unwrap();
            for id in 1..=total_n as u32 {
                ins.execute(rusqlite::params![
                    id,
                    format!("C{id:06}"),
                    id <= active_n as u32,
                    format!("Concept {id}"),
                ])
                .unwrap();
            }
        }
        let walk: Vec<u8> = (1..=total_n as u32).flat_map(u32::to_le_bytes).collect();
        for (n, block) in walk.chunks(4096).enumerate() {
            db.execute(
                "INSERT INTO ix_order VALUES('walk',?1,?2)",
                rusqlite::params![n, block],
            )
            .unwrap();
        }
        db.execute_batch("COMMIT;").unwrap();
        drop(db);
        let edition = Edition::open(&path).unwrap();
        let _scope = RequestScope::start(false);

        // Request all 17,000 active IDs in non-ID (reversed) page order.
        let ids: Vec<Id> = (1..=active_n as Id).rev().collect();
        let mapped = edition
            .mapped_expansion_codes_and_displays(&ids)
            .unwrap()
            .expect("all active concepts should hydrate via flat ID path");
        assert_eq!(mapped.len(), active_n);
        let first = mapped.iter().next().unwrap();
        assert_eq!(first, ("C017000", Some("Concept 17000")));
        let last = mapped.iter().last().unwrap();
        assert_eq!(last, ("C000001", Some("Concept 1")));

        // Including the inactive concept declines the flat display path cleanly.
        let with_inactive = vec![1, total_n as Id];
        assert!(
            edition
                .mapped_expansion_codes_and_displays(&with_inactive)
                .unwrap()
                .is_none()
        );

        // Non-flat ID hydration (`bulk_flat_expansion_by_ids` and `facts_masked_by_ids`)
        // above KEPT_ROWS produces identical results without code-index scans.
        let codes: Vec<String> = ids.iter().map(|id| format!("C{id:06}")).collect();
        let flat_facts = edition
            .bulk_flat_expansion_by_ids(&codes, &ids)
            .unwrap()
            .unwrap();
        assert_eq!(flat_facts.len(), active_n);
        assert_eq!(flat_facts["C017000"].display(), Some("Concept 17000"));
        assert_eq!(flat_facts["C000001"].display(), Some("Concept 1"));

        let mask = crate::fact::FactMask {
            definition: false,
            designations: crate::fact::DesignationMask::None,
            properties: crate::fact::PropertyMask::None,
            property_parts: false,
        };
        let by_ids = edition.facts_masked_by_ids(&codes, &ids, &mask).unwrap();
        assert_eq!(by_ids.len(), active_n);
        assert_eq!(by_ids["C016500"].display(), Some("Concept 16500"));
        assert_eq!(by_ids["C000042"].display(), Some("Concept 42"));
    }
}
