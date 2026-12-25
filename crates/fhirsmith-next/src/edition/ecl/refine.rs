use super::*;
use ecl_compile::ast::{Comparison, Refinement, SearchTerm};
use std::{collections::HashSet, sync::Arc};
type Card = (usize, usize);

/// Minimum candidate count before lazily building the in-memory `LinkCsr` for an edition
/// that has not built it yet. Once built, every eligible refinement uses it regardless of
/// candidate count.
const CSR_BUILD_THRESHOLD: usize = 512;

#[derive(Clone, Copy, Debug)]
struct CsrEdge {
    prop_idx: u16,
    group: u16,
    target: Id,
}

const _: () = assert!(std::mem::size_of::<CsrEdge>() == 8);

#[derive(Clone, Debug)]
struct CsrLitEdge {
    prop_idx: u16,
    group: u16,
    target: Target,
    num: Option<f64>,
}

/// Compact read-only Compressed Sparse Row graph over active refinable concept links
/// (`link` table, `active = 1`, `property_id` in `Catalog::refinable_links()`) and
/// active refinable literals (`literal` table, `active = 1`, `property_id` in
/// `Catalog::refinable_literals()`).
///
/// Within each concept's slice, edges are sorted by `group` so grouped ECL refinements
/// scan contiguous role groups in a single linear pass without allocating per-concept
/// relation or group vectors.
pub(crate) struct LinkCsr {
    offsets: Box<[u32]>,
    edges: Box<[CsrEdge]>,
    prop_to_idx: HashMap<i64, u16>,
    /// Sorted unique concept IDs that hold at least one active refinable literal.
    lit_subjects: Box<[Id]>,
    lit_offsets: Box<[u32]>,
    lit_edges: Box<[CsrLitEdge]>,
    lit_prop_to_idx: HashMap<i64, u16>,
}

impl LinkCsr {
    #[inline]
    fn edges_of(&self, id: Id) -> &[CsrEdge] {
        let i = id as usize;
        if i + 1 >= self.offsets.len() {
            return &[];
        }
        let start = self.offsets[i] as usize;
        let end = self.offsets[i + 1] as usize;
        &self.edges[start..end]
    }

    #[inline]
    fn lit_edges_of(&self, id: Id) -> &[CsrLitEdge] {
        if self.lit_subjects.is_empty() {
            return &[];
        }
        match self.lit_subjects.binary_search(&id) {
            Ok(i) => {
                let start = self.lit_offsets[i] as usize;
                let end = self.lit_offsets[i + 1] as usize;
                &self.lit_edges[start..end]
            }
            Err(_) => &[],
        }
    }

    #[cfg(test)]
    fn memory_bytes(&self) -> usize {
        std::mem::size_of_val(self)
            + std::mem::size_of_val(&*self.offsets)
            + std::mem::size_of_val(&*self.edges)
            + self.prop_to_idx.capacity()
                * (std::mem::size_of::<i64>() + std::mem::size_of::<u16>() + 1)
            + std::mem::size_of_val(&*self.lit_subjects)
            + std::mem::size_of_val(&*self.lit_offsets)
            + std::mem::size_of_val(&*self.lit_edges)
            + self
                .lit_edges
                .iter()
                .map(|e| match &e.target {
                    Target::Number(s) | Target::Text(s) => s.capacity(),
                    _ => 0,
                })
                .sum::<usize>()
            + self.lit_prop_to_idx.capacity()
                * (std::mem::size_of::<i64>() + std::mem::size_of::<u16>() + 1)
    }

    fn build(ed: &Edition) -> Result<Option<Arc<Self>>> {
        let props = ed.catalog().refinable_links();
        let lit_props = ed.catalog().refinable_literals();
        if props.len() >= u16::MAX as usize || lit_props.len() >= u16::MAX as usize {
            return Ok(None);
        }

        let max_allowed_subj = (ed.total as u64).max(65_536).saturating_mul(2);
        let (offsets, edges, prop_to_idx) = if props.is_empty() {
            (Vec::new(), Vec::new(), HashMap::new())
        } else {
            let min_pid = props[0];
            let max_pid = *props.last().unwrap();
            let mut prop_to_idx = HashMap::with_capacity(props.len());
            for (i, &pid) in props.iter().enumerate() {
                prop_to_idx.insert(pid, i as u16);
            }
            // Direct lookup table when refinable property IDs lie in a small span (SNOMED CT: ~133).
            let dense_prop: Option<Vec<u16>> = max_pid
                .checked_sub(min_pid)
                .and_then(|span| usize::try_from(span).ok())
                .filter(|&span| span < 4096)
                .map(|span| {
                    let mut table = vec![u16::MAX; span + 1];
                    for (i, &pid) in props.iter().enumerate() {
                        table[(pid - min_pid) as usize] = i as u16;
                    }
                    table
                });

            let mut stmt = ed
                .db
                .prepare_cached(
                    "SELECT subject_id, property_id, group_id, target_id FROM link WHERE active=1 AND property_id>=?1 AND property_id<=?2 ORDER BY subject_id",
                )
                .map_err(err)?;
            let mut rows = stmt.query(params![min_pid, max_pid]).map_err(err)?;

            let mut offsets: Vec<u32> =
                Vec::with_capacity(ed.active.min(ed.total).saturating_add(2));
            offsets.push(0);
            let mut edges: Vec<CsrEdge> = Vec::with_capacity(ed.active.saturating_mul(2));
            let mut prev_subj: usize = 0;
            let mut seen_any = false;
            let mut scanned = 0usize;

            while let Some(row) = rows.next().map_err(err)? {
                scanned += 1;
                if scanned.is_multiple_of(65_536) {
                    ed.check_control()?;
                }
                let pid: i64 = row.get(1).map_err(err)?;
                let prop_idx = match &dense_prop {
                    Some(table) => {
                        let idx = table[(pid - min_pid) as usize];
                        if idx == u16::MAX {
                            continue;
                        }
                        idx
                    }
                    None => match prop_to_idx.get(&pid) {
                        Some(&idx) => idx,
                        None => continue,
                    },
                };
                let subject_raw: i64 = row.get(0).map_err(err)?;
                let group_raw: i64 = row.get(2).map_err(err)?;
                let target_raw: i64 = row.get(3).map_err(err)?;

                let (Ok(subj_u32), Ok(group), Ok(target)) = (
                    u32::try_from(subject_raw),
                    u16::try_from(group_raw),
                    u32::try_from(target_raw),
                ) else {
                    return Ok(None);
                };
                if (subj_u32 as u64) > max_allowed_subj {
                    return Ok(None);
                }
                let subj = subj_u32 as usize;
                if seen_any && subj < prev_subj {
                    return Ok(None);
                }
                if edges.len() >= u32::MAX as usize {
                    return Ok(None);
                }
                if !seen_any || subj != prev_subj {
                    if seen_any {
                        let start = offsets[prev_subj] as usize;
                        let end = edges.len();
                        if end - start > 1 {
                            edges[start..end].sort_unstable_by_key(|e| e.group);
                        }
                    }
                    let pos = edges.len() as u32;
                    while offsets.len() <= subj {
                        offsets.push(pos);
                    }
                    prev_subj = subj;
                    seen_any = true;
                }
                edges.push(CsrEdge {
                    prop_idx,
                    group,
                    target,
                });
            }
            if seen_any {
                let start = offsets[prev_subj] as usize;
                let end = edges.len();
                if end - start > 1 {
                    edges[start..end].sort_unstable_by_key(|e| e.group);
                }
                offsets.push(edges.len() as u32);
            } else {
                offsets.clear();
            }
            (offsets, edges, prop_to_idx)
        };

        let (lit_subjects, lit_offsets, lit_edges, lit_prop_to_idx) = if lit_props.is_empty() {
            (Vec::new(), Vec::new(), Vec::new(), HashMap::new())
        } else {
            let mut lit_prop_to_idx = HashMap::with_capacity(lit_props.len());
            let mut lit_prop_types: Vec<&str> = Vec::with_capacity(lit_props.len());
            for (i, &pid) in lit_props.iter().enumerate() {
                lit_prop_to_idx.insert(pid, i as u16);
                let ftype = ed
                    .catalog()
                    .by_id
                    .get(&pid)
                    .and_then(|p| p.fhir_type.as_deref())
                    .unwrap_or("string");
                lit_prop_types.push(ftype);
            }
            // Prefer driving from `ix_set` kind=6 (`has` postings) when every refinable literal
            // property has a posting: SNOMED CT has only ~16k concepts with concrete values out
            // of ~550k concepts in `literal`, avoiding a full scan of `literal`.
            let has_count: i64 = ed
                .db
                .prepare_cached(&format!(
                    "SELECT count(*) FROM ix_set WHERE kind=6 AND property_id IN ({})",
                    ed.refinable_literal_list()
                ))
                .map_err(err)?
                .query_row([], |r| r.get(0))
                .map_err(err)?;
            let mut lit_holders = Set::new();
            let drive_by_postings = has_count as usize == lit_props.len();
            if drive_by_postings {
                for &pid in &lit_props {
                    crate::edition::absorb(&mut lit_holders, ed.posting(6, pid, &0)?);
                }
            }
            let mut lit_subjects: Vec<Id> = Vec::new();
            let mut lit_offsets: Vec<u32> = Vec::new();
            let mut lit_edges: Vec<CsrLitEdge> = Vec::new();
            if !drive_by_postings || !lit_holders.is_empty() {
                let sql = if drive_by_postings {
                    format!(
                        "SELECT l.subject_id, l.property_id, l.group_id, cast(l.value as text) \
                         FROM rarray(?1) j CROSS JOIN literal l ON l.subject_id=j.value \
                         WHERE l.active=1 AND l.property_id IN ({})",
                        ed.refinable_literal_list()
                    )
                } else {
                    format!(
                        "SELECT l.subject_id, l.property_id, l.group_id, cast(l.value as text) \
                         FROM literal l \
                         WHERE l.active=1 AND l.property_id IN ({}) ORDER BY l.subject_id",
                        ed.refinable_literal_list()
                    )
                };
                let mut stmt = ed.db.prepare_cached(&sql).map_err(err)?;
                let mut rows = if drive_by_postings {
                    stmt.query([sql_array(lit_holders.iter())])
                } else {
                    stmt.query([])
                }
                .map_err(err)?;
                let mut scanned = 0usize;
                while let Some(row) = rows.next().map_err(err)? {
                    scanned += 1;
                    if scanned.is_multiple_of(16_384) {
                        ed.check_control()?;
                    }
                    let subject_raw: i64 = row.get(0).map_err(err)?;
                    let pid: i64 = row.get(1).map_err(err)?;
                    let group_raw: i64 = row.get(2).map_err(err)?;
                    let Some(&prop_idx) = lit_prop_to_idx.get(&pid) else {
                        continue;
                    };
                    let (Ok(subj), Ok(group)) =
                        (u32::try_from(subject_raw), u16::try_from(group_raw))
                    else {
                        return Ok(None);
                    };
                    if lit_edges.len() >= u32::MAX as usize {
                        return Ok(None);
                    }
                    let raw: String = row.get(3).map_err(err)?;
                    let (target, num) = match lit_prop_types[prop_idx as usize] {
                        "integer" | "decimal" => {
                            let parsed = raw.parse::<f64>().ok();
                            (Target::Number(raw), parsed)
                        }
                        "boolean" => (
                            Target::Bool(raw == "true" || raw.parse::<f64>() == Ok(1.0)),
                            None,
                        ),
                        _ => (Target::Text(raw), None),
                    };
                    if lit_subjects.last().copied() != Some(subj) {
                        if let Some(&prev) = lit_subjects.last() {
                            if subj < prev {
                                return Ok(None);
                            }
                            let start = *lit_offsets.last().unwrap() as usize;
                            let end = lit_edges.len();
                            if end - start > 1 {
                                lit_edges[start..end].sort_unstable_by_key(|e| e.group);
                            }
                        }
                        lit_subjects.push(subj);
                        lit_offsets.push(lit_edges.len() as u32);
                    }
                    lit_edges.push(CsrLitEdge {
                        prop_idx,
                        group,
                        target,
                        num,
                    });
                }
                if !lit_subjects.is_empty() {
                    let start = *lit_offsets.last().unwrap() as usize;
                    let end = lit_edges.len();
                    if end - start > 1 {
                        lit_edges[start..end].sort_unstable_by_key(|e| e.group);
                    }
                    lit_offsets.push(lit_edges.len() as u32);
                }
            }
            (lit_subjects, lit_offsets, lit_edges, lit_prop_to_idx)
        };

        Ok(Some(Arc::new(Self {
            offsets: offsets.into_boxed_slice(),
            edges: edges.into_boxed_slice(),
            prop_to_idx,
            lit_subjects: lit_subjects.into_boxed_slice(),
            lit_offsets: lit_offsets.into_boxed_slice(),
            lit_edges: lit_edges.into_boxed_slice(),
            lit_prop_to_idx,
        })))
    }
}

/// An edition's `LinkCsr`, shared by all its readers: `built` once a build has finished
/// (None: the edition cannot have one), `building` held by the one request building it.
#[derive(Default)]
pub(crate) struct LinkCsrCell {
    built: std::sync::OnceLock<Option<Arc<LinkCsr>>>,
    building: std::sync::Mutex<()>,
}

/// The edition's `LinkCsr`, built by this request when it has enough candidates and no other
/// request is building it. None sends the refinement to the SQL path: below the threshold,
/// while another request builds (it neither waits for that build nor builds a second copy),
/// and for an edition that cannot have one. A build this request's deadline or cancellation
/// stops is not kept; the next request starts it again.
fn get_or_build_csr(ed: &Edition, candidates_len: usize) -> Result<Option<&Arc<LinkCsr>>> {
    let cell = &ed.shared.link_csr;
    if let Some(slot) = cell.built.get() {
        return Ok(slot.as_ref());
    }
    if candidates_len < CSR_BUILD_THRESHOLD {
        return Ok(None);
    }
    let Ok(_building) = cell.building.try_lock() else {
        return Ok(None);
    };
    if cell.built.get().is_none() {
        let built = LinkCsr::build(ed)?;
        let _ = cell.built.set(built);
    }
    Ok(cell.built.get().and_then(|s| s.as_ref()))
}

enum PropFilter {
    Any,
    None,
    One(u16),
    Bits([u64; 4]),
    Set(Vec<u16>),
}

impl PropFilter {
    fn compile(names: Option<&HashSet<i64>>, prop_to_idx: &HashMap<i64, u16>) -> Self {
        let Some(ns) = names else {
            return Self::Any;
        };
        let mut idxs: Vec<u16> = ns
            .iter()
            .filter_map(|pid| prop_to_idx.get(pid).copied())
            .collect();
        idxs.sort_unstable();
        idxs.dedup();
        match idxs.as_slice() {
            [] => Self::None,
            [p] => Self::One(*p),
            _ if idxs.last().is_some_and(|&max| max < 256) => {
                let mut words = [0u64; 4];
                for p in idxs {
                    words[(p >> 6) as usize] |= 1u64 << (p & 63);
                }
                Self::Bits(words)
            }
            _ => Self::Set(idxs),
        }
    }

    #[inline]
    fn matches(&self, prop_idx: u16) -> bool {
        match self {
            Self::Any => true,
            Self::None => false,
            Self::One(p) => *p == prop_idx,
            Self::Bits(words) => {
                let word = (prop_idx >> 6) as usize;
                word < 4 && (words[word] & (1u64 << (prop_idx & 63))) != 0
            }
            Self::Set(v) => v.binary_search(&prop_idx).is_ok(),
        }
    }
}

enum CsrPlan<'a> {
    Attr {
        min: usize,
        max: usize,
        props: PropFilter,
        negated: bool,
        targets: Option<&'a Set>,
    },
    LitAttr {
        min: usize,
        max: usize,
        props: PropFilter,
        op: &'a str,
        test: &'a Test,
    },
    Group {
        min: usize,
        max: usize,
        inner: Box<Self>,
    },
    Compound {
        a: Box<Self>,
        or: bool,
        b: Box<Self>,
    },
}

impl<'a> CsrPlan<'a> {
    fn compile(plan: &'a Plan, csr: &LinkCsr) -> Self {
        match plan {
            Plan::Attr((min, max), false, names, op, Test::Ids(targets)) => Self::Attr {
                min: *min,
                max: *max,
                props: PropFilter::compile(names.as_ref(), &csr.prop_to_idx),
                negated: op == "!=",
                targets: targets.as_ref(),
            },
            Plan::Attr((min, max), false, names, op, test) => Self::LitAttr {
                min: *min,
                max: *max,
                props: PropFilter::compile(names.as_ref(), &csr.lit_prop_to_idx),
                op: op.as_str(),
                test,
            },
            Plan::Group((min, max), inner) => Self::Group {
                min: *min,
                max: *max,
                inner: Box::new(Self::compile(inner, csr)),
            },
            Plan::Compound(a, or, b) => Self::Compound {
                a: Box::new(Self::compile(a, csr)),
                or: *or,
                b: Box::new(Self::compile(b, csr)),
            },
            Plan::Attr(_, true, ..) => unreachable!("can_use_csr excludes reverse tests"),
        }
    }

    fn matches<'b>(
        &self,
        all_links: &[CsrEdge],
        link_slice: &[CsrEdge],
        all_lits: &'b [CsrLitEdge],
        lit_slice: &'b [CsrLitEdge],
        seen: &mut Vec<(u16, Id)>,
        seen_lit: &mut Vec<(u16, &'b Target)>,
    ) -> bool {
        match self {
            Self::Group { min, max, inner } => {
                let mut count = 0usize;
                let mut li = 0;
                while li < all_links.len() && all_links[li].group == 0 {
                    li += 1;
                }
                if all_lits.is_empty() {
                    while li < all_links.len() {
                        let g = all_links[li].group;
                        let start = li;
                        li += 1;
                        while li < all_links.len() && all_links[li].group == g {
                            li += 1;
                        }
                        if inner.matches(
                            all_links,
                            &all_links[start..li],
                            all_lits,
                            &[],
                            seen,
                            seen_lit,
                        ) {
                            count += 1;
                            if *max == usize::MAX && count >= *min {
                                return true;
                            }
                            if count > *max {
                                return false;
                            }
                        }
                    }
                    return (*min..=*max).contains(&count);
                }
                let mut ki = 0;
                while ki < all_lits.len() && all_lits[ki].group == 0 {
                    ki += 1;
                }
                while li < all_links.len() || ki < all_lits.len() {
                    let lg = all_links.get(li).map_or(u16::MAX, |e| e.group);
                    let kg = all_lits.get(ki).map_or(u16::MAX, |e| e.group);
                    let g = lg.min(kg);
                    let l_start = li;
                    while li < all_links.len() && all_links[li].group == g {
                        li += 1;
                    }
                    let k_start = ki;
                    while ki < all_lits.len() && all_lits[ki].group == g {
                        ki += 1;
                    }
                    if inner.matches(
                        all_links,
                        &all_links[l_start..li],
                        all_lits,
                        &all_lits[k_start..ki],
                        seen,
                        seen_lit,
                    ) {
                        count += 1;
                        if *max == usize::MAX && count >= *min {
                            return true;
                        }
                        if count > *max {
                            return false;
                        }
                    }
                }
                (*min..=*max).contains(&count)
            }
            Self::Compound { a, or, b } => {
                if *or {
                    a.matches(all_links, link_slice, all_lits, lit_slice, seen, seen_lit)
                        || b.matches(all_links, link_slice, all_lits, lit_slice, seen, seen_lit)
                } else {
                    a.matches(all_links, link_slice, all_lits, lit_slice, seen, seen_lit)
                        && b.matches(all_links, link_slice, all_lits, lit_slice, seen, seen_lit)
                }
            }
            Self::Attr {
                min,
                max,
                props,
                negated,
                targets,
            } => {
                if matches!(props, PropFilter::None) {
                    return (*min..=*max).contains(&0);
                }
                // `link` has PRIMARY KEY (subject_id, property_id, group_id, target_id, active),
                // so for a single property_id every (group, target) pair is already unique.
                if matches!(props, PropFilter::One(_)) {
                    let mut count = 0usize;
                    for e in link_slice {
                        if !props.matches(e.prop_idx) {
                            continue;
                        }
                        let eq = targets.is_none_or(|ids| ids.contains(&e.target));
                        if eq != *negated {
                            count += 1;
                            if *max == usize::MAX && count >= *min {
                                return true;
                            }
                            if count > *max {
                                return false;
                            }
                        }
                    }
                    return (*min..=*max).contains(&count);
                }
                seen.clear();
                for e in link_slice {
                    if !props.matches(e.prop_idx) {
                        continue;
                    }
                    let eq = targets.is_none_or(|ids| ids.contains(&e.target));
                    if eq != *negated {
                        if *min == 1 && *max == usize::MAX {
                            return true;
                        }
                        seen.push((e.group, e.target));
                    }
                }
                if seen.len() > 1 {
                    seen.sort_unstable();
                    seen.dedup();
                }
                (*min..=*max).contains(&seen.len())
            }
            Self::LitAttr {
                min,
                max,
                props,
                op,
                test,
            } => {
                if matches!(props, PropFilter::None) {
                    return (*min..=*max).contains(&0);
                }
                let negated = *op == "!=";
                seen_lit.clear();
                for e in lit_slice {
                    if !props.matches(e.prop_idx) {
                        continue;
                    }
                    let eq = match (test, &e.target) {
                        (Test::Number(n), Target::Number(_)) => {
                            let Some(v) = e.num else { continue };
                            compare_number(op, v, *n)
                        }
                        (Test::Strings(tests), Target::Text(v)) => tests.holds(v),
                        (Test::Bool(b), Target::Bool(v)) => b == v,
                        _ => continue,
                    };
                    if eq != negated {
                        if *min == 1 && *max == usize::MAX {
                            return true;
                        }
                        seen_lit.push((e.group, &e.target));
                    }
                }
                if seen_lit.len() > 1 {
                    seen_lit.sort_unstable();
                    seen_lit.dedup();
                }
                (*min..=*max).contains(&seen_lit.len())
            }
        }
    }
}
#[derive(Clone, Debug, Eq, PartialEq, Hash, Ord, PartialOrd)]
pub(in crate::edition) enum Target {
    Id(Id),
    Number(String),
    Text(String),
    Bool(bool),
}
#[derive(Clone, Debug)]
pub(in crate::edition) struct Relation {
    pub(in crate::edition) name: i64,
    pub(in crate::edition) group: i64,
    pub(in crate::edition) target: Target,
    pub(in crate::edition) reverse: bool,
}
pub(super) enum Test {
    Ids(Option<Set>),
    Number(f64),
    /// any of the strings: exact `match:` values or `wild:` patterns compiled into one RegexSet
    Strings(StringTests),
    Bool(bool),
}
pub(super) struct StringTests {
    equals: Vec<String>,
    wilds: Option<regex::RegexSet>,
}
impl StringTests {
    pub(super) fn holds(&self, v: &str) -> bool {
        self.equals.iter().any(|s| s == v) || self.wilds.as_ref().is_some_and(|re| re.is_match(v))
    }
    pub(super) fn single_equal(&self) -> Option<&str> {
        if self.wilds.is_none() && self.equals.len() == 1 {
            Some(&self.equals[0])
        } else {
            None
        }
    }
}
/// A `wild:` pattern (`*` any characters, `\*` and `\\` a literal star and backslash) as a
/// regular expression pattern string matching the whole value, with `flags`.
/// Collapses consecutive unescaped `*` so repeated wildcards cannot explode NFA states.
pub(super) fn wild_regex_pattern(pattern: &str, flags: &str) -> String {
    let mut re = format!("(?{flags})^");
    let mut chars = pattern.chars();
    let mut prev_star = false;
    while let Some(c) = chars.next() {
        match c {
            '*' => {
                if !prev_star {
                    re.push_str(".*");
                    prev_star = true;
                }
            }
            '\\' => {
                prev_star = false;
                match chars.next() {
                    Some(e) => re.push_str(&regex::escape(&e.to_string())),
                    None => re.push_str(&regex::escape("\\")),
                }
            }
            c => {
                prev_star = false;
                re.push_str(&regex::escape(&c.to_string()));
            }
        }
    }
    re.push('$');
    re
}
/// The string tests of search terms: deduplicated `match:` values and a single `RegexSet`
/// over all deduplicated `wild:` patterns.
pub(super) fn string_tests(terms: &[SearchTerm], flags: &str) -> Result<StringTests> {
    let mut equals = Vec::new();
    let mut seen_eq = HashSet::new();
    let mut wild_patterns = Vec::new();
    let mut seen_wild = HashSet::new();
    for t in terms {
        match t {
            SearchTerm::Wild(w) => {
                let pat = wild_regex_pattern(w, flags);
                if seen_wild.insert(pat.clone()) {
                    wild_patterns.push(pat);
                }
            }
            SearchTerm::Match(m) => {
                if seen_eq.insert(m.as_str()) {
                    equals.push(m.clone());
                }
            }
        }
    }
    let wilds = if wild_patterns.is_empty() {
        None
    } else {
        Some(
            regex::RegexSetBuilder::new(&wild_patterns)
                .size_limit(1 << 20)
                .build()
                .map_err(EditionError::unsupported)?,
        )
    };
    Ok(StringTests { equals, wilds })
}
pub(super) enum Plan {
    Attr(Card, bool, Option<HashSet<i64>>, String, Test),
    Group(Card, Box<Self>),
    Compound(Box<Self>, bool, Box<Self>),
}
fn card(c: &ecl_compile::ast::Card) -> Card {
    (c.min as usize, c.max.map_or(usize::MAX, |m| m as usize))
}
impl Plan {
    /// The plan of a refinement.
    pub(super) fn of(ev: &mut Eval, r: &Refinement) -> Result<Self> {
        let chain = |ev: &mut Eval, items: &[Refinement], or: bool| -> Result<Self> {
            let mut it = items.iter();
            let mut out = Self::of(
                ev,
                it.next()
                    .ok_or_else(|| EditionError::unsupported("An empty ECL refinement"))?,
            )?;
            for i in it {
                out = Self::Compound(Box::new(out), or, Box::new(Self::of(ev, i)?));
            }
            Ok(out)
        };
        Ok(match r {
            Refinement::And(items) => chain(ev, items, false)?,
            Refinement::Or(items) => chain(ev, items, true)?,
            // `{ attribute = value }` of one attribute and no cardinalities is that attribute
            // condition, in any group, the ungrouped (is-a among them) too (sqlite-v2
            // compile.js eclGroup: a single part is `propIn`)
            Refinement::Group(c, inner)
                if card(c) == (1, usize::MAX)
                    && matches!(&**inner, Refinement::Attr(a)
                        if !a.reverse
                            && card(&a.card) == (1, usize::MAX)
                            && matches!(a.cmp, Comparison::Expr(ecl_compile::ast::EqOp::Eq, _))) =>
            {
                Self::of(ev, inner)?
            }
            Refinement::Group(c, inner) => Self::Group(card(c), Box::new(Self::of(ev, inner)?)),
            Refinement::Attr(a) => {
                let (op, test) = match &a.cmp {
                    Comparison::Expr(op, value) => (
                        op.text(),
                        if is_plain(value) && value.focus == Focus::Wildcard {
                            Test::Ids(None)
                        } else {
                            Test::Ids(Some(ev.set(&Expr::Sub(value.clone()))?))
                        },
                    ),
                    Comparison::Number(op, n) => (
                        op.text(),
                        Test::Number(n.parse::<f64>().ok().filter(|v| v.is_finite()).ok_or_else(
                            || EditionError::unsupported("Invalid numeric ECL literal"),
                        )?),
                    ),
                    Comparison::String(op, terms) => {
                        (op.text(), Test::Strings(string_tests(terms, "i")?))
                    }
                    Comparison::Boolean(op, b) => (op.text(), Test::Bool(*b)),
                };
                let names = ev.attribute_names(&a.name)?;
                Self::Attr(card(&a.card), a.reverse, names, op.to_owned(), test)
            }
        })
    }
    /// Every attribute `matches` reads, when each condition names its attributes and no
    /// group is counted (a group counts every grouped relation): the relations of other
    /// attributes cannot change its answer, so they need not be read.
    fn names(&self) -> Option<HashSet<i64>> {
        match self {
            Self::Attr(_, _, Some(ns), _, _) => Some(ns.clone()),
            // (a group counts the role groups its refinement holds in: when that needs a
            // relation of its attributes, a group without one is not counted)
            Self::Group(_, r) if r.needs_named() => r.names(),
            Self::Attr(_, _, None, _, _) | Self::Group(..) => None,
            Self::Compound(a, _, b) => {
                let mut ns = a.names()?;
                ns.extend(b.names()?);
                Some(ns)
            }
        }
    }
    /// Whether a group's relations can satisfy this only with a relation of an attribute it
    /// names (an attribute condition met only by a match, `[1..]` or more).
    fn needs_named(&self) -> bool {
        match self {
            Self::Attr((min, _), false, Some(_), _, _) => *min >= 1,
            Self::Attr(..) | Self::Group(..) => false,
            Self::Compound(a, false, b) => a.needs_named() || b.needs_named(),
            Self::Compound(a, true, b) => a.needs_named() && b.needs_named(),
        }
    }
    fn reversed(&self) -> bool {
        match self {
            Self::Attr(_, v, _, _, _) => *v,
            Self::Group(_, r) => r.reversed(),
            Self::Compound(a, _, b) => a.reversed() || b.reversed(),
        }
    }
    fn has_only_id_tests(&self) -> bool {
        match self {
            Self::Attr(_, _, _, _, Test::Ids(_)) => true,
            Self::Attr(..) => false,
            Self::Group(_, r) => r.has_only_id_tests(),
            Self::Compound(a, _, b) => a.has_only_id_tests() && b.has_only_id_tests(),
        }
    }
    /// Whether a role group containing zero concept-link relations can never satisfy `self`.
    fn needs_link(&self) -> bool {
        match self {
            Self::Attr((min, _), false, _, _, Test::Ids(_)) => *min >= 1,
            Self::Attr(..) | Self::Group(..) => false,
            Self::Compound(a, false, b) => a.needs_link() || b.needs_link(),
            Self::Compound(a, true, b) => a.needs_link() && b.needs_link(),
        }
    }
    /// Whether any `Group` in `self` could count a role group that holds only literal rows.
    fn may_count_literal_group(&self) -> bool {
        match self {
            Self::Group(_, r) => !r.needs_link() || r.may_count_literal_group(),
            Self::Compound(a, _, b) => a.may_count_literal_group() || b.may_count_literal_group(),
            Self::Attr(..) => false,
        }
    }
    /// Whether an attribute condition outside any group names every attribute (`*`).
    fn ungrouped_wildcard(&self) -> bool {
        match self {
            Self::Attr(_, _, names, _, _) => names.is_none(),
            Self::Group(..) => false,
            Self::Compound(a, _, b) => a.ungrouped_wildcard() || b.ungrouped_wildcard(),
        }
    }
    /// Whether any `Attr` in `self` explicitly names `pid` (even inside a `Group` whose
    /// `needs_named()` is false).
    fn mentions_prop(&self, pid: i64) -> bool {
        match self {
            Self::Attr(_, _, Some(ns), _, _) => ns.contains(&pid),
            Self::Attr(_, _, None, _, _) => false,
            Self::Group(_, r) => r.mentions_prop(pid),
            Self::Compound(a, _, b) => a.mentions_prop(pid) || b.mentions_prop(pid),
        }
    }
    /// Whether `self` can be evaluated directly on `LinkCsr` with exact equivalence to
    /// `each_of` + `Plan::matches`.
    fn can_use_csr(&self, ed: &Edition) -> bool {
        if self.reversed() {
            return false;
        }
        // (a wildcard outside a group names is-a too when it is refinable, and `LinkCsr`
        // holds no is-a edge; inside a group it cannot count is-a, which is ungrouped)
        if self.ungrouped_wildcard() && ed.wildcard_link_list() != ed.refinable_link_list() {
            return false;
        }
        // `relations_sql_of` includes `116680003` (is-a) when an attribute explicitly names
        // it even though `Catalog::refinable_links()` omits subsumption properties.
        if let Some(isa) = ed.props.get("116680003").map(|p| p.0) {
            let isa_in_refinable = ed.catalog().by_id.get(&isa).is_some_and(|p| {
                p.refinable
                    && !p.subsumption
                    && matches!(
                        p.shape,
                        crate::edition::format1::Shape::Link | crate::edition::format1::Shape::Both
                    )
            });
            if !isa_in_refinable && self.mentions_prop(isa) {
                return false;
            }
        }
        true
    }
    fn eval_csr(&self, ed: &Edition, csr: &LinkCsr, candidates: &Set) -> Result<Set> {
        let plan = CsrPlan::compile(self, csr);
        let read_lits = !csr.lit_subjects.is_empty()
            && (!self.has_only_id_tests() || self.may_count_literal_group());
        let mut out = Set::new();
        let mut seen = Vec::new();
        let mut seen_lit = Vec::new();
        for (n, id) in candidates.iter().enumerate() {
            if n.is_multiple_of(4096) {
                ed.check_control()?;
            }
            let edges = csr.edges_of(id);
            let lits = if read_lits { csr.lit_edges_of(id) } else { &[] };
            if plan.matches(edges, edges, lits, lits, &mut seen, &mut seen_lit) {
                out.insert(id);
            }
        }
        Ok(out)
    }
    pub(super) fn matches(&self, rels: &[Relation], group: Option<i64>) -> bool {
        match self {
            Self::Group((min, max), r) => {
                // (a concept's few relations: sorted and deduplicated, not hashed)
                let mut groups: Vec<i64> = rels
                    .iter()
                    .filter(|r| !r.reverse && r.group > 0)
                    .map(|r| r.group)
                    .collect();
                groups.sort_unstable();
                groups.dedup();
                let count = groups
                    .into_iter()
                    .filter(|g| r.matches(rels, Some(*g)))
                    .count();
                (*min..=*max).contains(&count)
            }
            Self::Compound(a, or, b) => {
                if *or {
                    a.matches(rels, group) || b.matches(rels, group)
                } else {
                    a.matches(rels, group) && b.matches(rels, group)
                }
            }
            Self::Attr((min, max), rev, names, op, test) => {
                let mut seen = Vec::new();
                for r in rels {
                    if r.reverse != *rev
                        || group.is_some_and(|g| g != r.group)
                        || names.as_ref().is_some_and(|ns| !ns.contains(&r.name))
                    {
                        continue;
                    }
                    let eq = match (test, &r.target) {
                        (Test::Ids(ids), Target::Id(t)) => {
                            ids.as_ref().is_none_or(|ids| ids.contains(t))
                        }
                        (Test::Number(n), Target::Number(v)) => {
                            let Ok(v) = v.parse::<f64>() else { continue };
                            compare_number(op, v, *n)
                        }
                        (Test::Strings(tests), Target::Text(v)) => tests.holds(v),
                        (Test::Bool(b), Target::Bool(v)) => b == v,
                        _ => continue,
                    };
                    if eq != (op == "!=") {
                        if *min == 1 && *max == usize::MAX {
                            return true;
                        }
                        seen.push((r.group, &r.target));
                    }
                }
                seen.sort_unstable();
                seen.dedup();
                (*min..=*max).contains(&seen.len())
            }
        }
    }
    /// The concepts satisfying a refinement read from postings or link targets alone, when it
    /// is one those answer (`candidates`: how many concepts it is asked about).
    fn hits(&self, ed: &Edition, candidates: usize) -> Result<Option<Set>> {
        // `attribute = *`: the concepts with a link of the attribute (its `has` postings)
        if let Self::Attr((1, usize::MAX), false, Some(ns), op, Test::Ids(None)) = self
            && op == "="
            && candidates > 20_000
            && concept_properties(ed, ns).count() == ns.len()
        {
            return Ok(Some(has_link(ed, ns)?));
        }
        // `R attribute = sources`: the targets of the attribute's links from the sources
        if let Self::Attr((1, usize::MAX), true, Some(ns), op, Test::Ids(Some(sources))) = self
            && op == "="
            && sources.len() <= 10_000
            && (candidates > 5_000
                || links_fewer_than(ed, "link", "subject_id", sources, candidates * 4)?)
        {
            // (is-a too when named: `R 116680003 = X` is X's parents)
            return Ok(Some(ed.sql_dot_targets(sources, Some(ns))?));
        }
        // `* = targets`, a few targets: the wildcard attributes' `attribute = target` postings,
        // one statement (the same subjects as the refinable links read below; a value with
        // tens of thousands of inbound links is a few dozen postings)
        if let Self::Attr((1, usize::MAX), false, None, op, Test::Ids(Some(targets))) = self
            && op == "="
            && targets.len() <= 16
        {
            let mut stmt = ed
                .db
                .prepare_cached(&format!(
                    "SELECT s.data FROM rarray(?1) j CROSS JOIN ix_set s ON s.kind=5 AND s.value=j.value AND s.value_kind=1 WHERE s.property_id IN ({})",
                    ed.wildcard_link_list()
                ))
                .map_err(err)?;
            let mut rows = stmt.query([sql_array(targets.iter())]).map_err(err)?;
            let mut hits = Set::new();
            while let Some(r) = rows.next().map_err(err)? {
                let blob = r
                    .get_ref(0)
                    .map_err(err)?
                    .as_blob()
                    .map_err(EditionError::storage)?;
                crate::edition::absorb(
                    &mut hits,
                    Set::decode_bounded(blob, ed.total as Id).map_err(EditionError::storage)?,
                );
            }
            return Ok(Some(hits));
        }
        // `* = targets`: the subjects of the wildcard attributes' links to the targets
        if let Self::Attr((1, usize::MAX), false, None, op, Test::Ids(Some(targets))) = self
            && op == "="
            && targets.len() <= 10_000
            && (candidates > 5_000
                || links_fewer_than(ed, "ix_in", "target_id", targets, candidates * 4)?)
        {
            let mut stmt = ed
                .db
                .prepare_cached(&ed.sql_owned(format!(
                    "SELECT l.subject_id FROM ix_in l WHERE l.target_id IN rarray(?) AND l.active=1 AND +l.property_id IN ({})",
                    ed.wildcard_link_list()
                )))
                .map_err(err)?;
            let mut rows = stmt.query([sql_array(targets.iter())]).map_err(err)?;
            let mut hits = Vec::new();
            while let Some(row) = rows.next().map_err(err)? {
                hits.push(row.get(0).map_err(err)?);
            }
            return Ok(Some(hits.into_iter().collect()));
        }
        // A broad inequality need not build a whole edition's relationship index.
        // Prefer the existing CSR path once another refinement has paid for it.
        if let Self::Attr((1, usize::MAX), false, Some(ns), op, Test::Ids(Some(targets))) = self
            && op == "!="
            && ns.len() == 1
            && candidates >= CSR_BUILD_THRESHOLD
            && !matches!(ed.shared.link_csr.built.get(), Some(Some(_)))
        {
            return unequal_link_subjects(ed, *ns.iter().next().unwrap(), targets);
        }
        // Indexed existential concept relations avoid fetching every relationship
        // of every candidate for the most common ECL refinement (unless the candidates are
        // fewer than the targets: then their relations are read).
        if let Self::Attr((1, usize::MAX), false, Some(ns), op, Test::Ids(Some(targets))) = self
            && op == "="
            && ns.len() == 1
            && (targets.len() <= 256 || targets.len() <= candidates)
        {
            let pid = *ns.iter().next().unwrap();
            // Concrete postings and concept postings share a numeric storage
            // representation. A concept expression can match only concept edges.
            if !ed
                .props
                .values()
                .any(|(id, kind)| *id == pid && kind == "concept")
            {
                return Ok(Some(Set::new()));
            }
            let mut hits = Set::new();
            if targets.len() <= 256 {
                for t in targets {
                    crate::edition::absorb(&mut hits, ed.posting(5, pid, &t)?);
                }
            } else {
                let mut stmt=ed.db.prepare_cached(ed.sql("SELECT l.subject_id FROM ix_in l WHERE l.target_id IN rarray(?) AND l.property_id=+? AND l.active=1")).map_err(err)?;
                let mut rows = stmt.query((sql_array(targets.iter()), pid)).map_err(err)?;
                // (collected, sorted and built at once: no tree insert per link)
                let mut subjects: Vec<Id> = Vec::new();
                while let Some(row) = rows.next().map_err(err)? {
                    subjects.push(row.get(0).map_err(err)?);
                }
                subjects.sort_unstable();
                subjects.dedup();
                hits = subjects.into_iter().collect();
            }
            return Ok(Some(hits));
        }
        Ok(None)
    }
    /// The concepts among `within` (all when None) that satisfy the refinement.
    pub(super) fn select_among(&self, ed: &Edition, within: Option<&Set>) -> Result<Set> {
        match within {
            Some(w) => self.select(ed, w),
            None => match self.hits(ed, usize::MAX)? {
                Some(h) => Ok(h),
                None => self.select(ed, &ed.universe()),
            },
        }
    }
    pub(super) fn select(&self, ed: &Edition, ids: &Set) -> Result<Set> {
        if let Some(h) = self.hits(ed, ids.len())? {
            return Ok(&h & ids);
        }
        // A refinement every concept without a qualifying link satisfies (`[0..n]`): only
        // the concepts a posting says may have one are read; the others are kept unread.
        if let Some(holders) = self.zero_bound(ed)? {
            let read = ids & &holders;
            let mut out = ids - &holders;
            if self.can_use_csr(ed)
                && let Some(csr) = get_or_build_csr(ed, read.len())?
            {
                crate::edition::absorb(&mut out, self.eval_csr(ed, csr, &read)?);
                return Ok(out);
            }
            each_of(ed, &read, false, self.names().as_ref(), |id, rels| {
                if self.matches(rels, None) {
                    out.insert(id);
                }
                Ok(())
            })?;
            return Ok(out);
        }
        // Only the candidates that can match are read: those the indexed existential
        // attributes allow (a superset of the matches).
        let narrowed = match self.bound(ed, ids.len())? {
            Some(bound) if bound.len() < ids.len() => Some(ids & &bound),
            Some(_) | None => None,
        };
        let candidates = narrowed.as_ref().unwrap_or(ids);
        if self.can_use_csr(ed)
            && let Some(csr) = get_or_build_csr(ed, candidates.len())?
        {
            return self.eval_csr(ed, csr, candidates);
        }
        let mut out = Set::new();
        each_of(
            ed,
            candidates,
            self.reversed(),
            self.names().as_ref(),
            |id, rels| {
                if self.matches(rels, None) {
                    out.insert(id);
                }
                Ok(())
            },
        )?;
        Ok(out)
    }
}
impl Plan {
    /// A set holding every concept that can satisfy this refinement, from the stored
    /// postings of its existential `attribute = concepts` conditions; None when no
    /// condition bounds it. A concept outside the set has no active link the condition
    /// needs, so `matches` rejects it whatever its other relations. `candidates`: how many
    /// concepts it is asked about.
    fn bound(&self, ed: &Edition, candidates: usize) -> Result<Option<Set>> {
        Ok(match self {
            // (more values, though far fewer than the candidates: their postings in one
            // statement per attribute. A posting per value costs about what a candidate's
            // relations do (several rows), so with fewer than eight candidates a value the
            // candidates' relations are read instead: 3,300 candidates of 1,106 values took
            // 7.1 ms by postings, 4.3 by relations; 129,000 of 514, 7.4 against 213)
            Self::Attr((min, _), false, Some(ns), op, Test::Ids(Some(targets)))
                if *min >= 1
                    && op == "="
                    && targets.len() > 256
                    && targets.len() <= 200_000
                    && targets.len().saturating_mul(8) <= candidates =>
            {
                let mut hits = Set::new();
                for pid in concept_properties(ed, ns) {
                    ed.check_control()?;
                    crate::edition::absorb(&mut hits, postings_of(ed, pid, targets)?);
                }
                Some(hits)
            }
            Self::Attr((min, _), false, Some(ns), op, Test::Ids(Some(targets)))
                if *min >= 1 && op == "=" && targets.len() <= 256 =>
            {
                let mut hits = Set::new();
                for pid in ns {
                    // (only concept edges can match a concept expression)
                    if ed
                        .props
                        .values()
                        .any(|(id, kind)| id == pid && kind == "concept")
                    {
                        for t in targets {
                            ed.check_control()?;
                            crate::edition::absorb(&mut hits, ed.posting(5, *pid, &t)?);
                        }
                    }
                }
                Some(hits)
            }
            // (`!=` and `= *`: a concept needs a link of the attribute at all)
            Self::Attr((min, _), false, Some(ns), op, Test::Ids(targets))
                if *min >= 1 && (op == "!=" || targets.is_none()) =>
            {
                Some(has_link(ed, ns)?)
            }
            // `attribute op #n`: a concept needs a value the comparison accepts
            Self::Attr((min, _), false, Some(ns), op, Test::Number(n)) if *min >= 1 => {
                numeric_holders(ed, ns, |v| compare_number(op, v, *n) != (op == "!="))?
            }
            // `R attribute = concepts`: a concept needs to be the target of such a link
            Self::Attr((min, _), true, Some(ns), _, Test::Ids(_)) if *min >= 1 => {
                let mut targets = Vec::new();
                for pid in concept_properties(ed, ns) {
                    ed.check_control()?;
                    let mut stmt = ed
                        .db
                        .prepare_cached("SELECT CAST(value AS INTEGER) FROM ix_set WHERE kind=5 AND property_id=? AND value_kind=1")
                        .map_err(err)?;
                    let mut rows = stmt.query([pid]).map_err(err)?;
                    while let Some(row) = rows.next().map_err(err)? {
                        targets.push(row.get(0).map_err(err)?);
                    }
                }
                Some(targets.into_iter().collect())
            }
            Self::Group((min, _), r) if *min >= 1 => r.bound(ed, candidates)?,
            Self::Compound(a, false, b) => {
                match (a.bound(ed, candidates)?, b.bound(ed, candidates)?) {
                    (Some(x), Some(y)) => Some(&x & &y),
                    (x, None) => x,
                    (None, y) => y,
                }
            }
            Self::Compound(a, true, b) => {
                match (a.bound(ed, candidates)?, b.bound(ed, candidates)?) {
                    (Some(mut x), Some(y)) => {
                        crate::edition::absorb(&mut x, y);
                        Some(x)
                    }
                    _ => None,
                }
            }
            _ => None,
        })
    }
}
impl Plan {
    /// For an attribute condition of cardinality `[0..n]` alone: a set holding every concept
    /// with a link that the condition counts (by the stored postings: `attribute = value`
    /// for `=`, `has attribute` for `!=` and `= *`). A concept outside it has no such link, so `matches`
    /// counts none and accepts it. None for any other refinement.
    fn zero_bound(&self, ed: &Edition) -> Result<Option<Set>> {
        let Self::Attr((0, _), false, Some(ns), op, Test::Ids(targets)) = self else {
            return Ok(None);
        };
        Ok(match (op.as_str(), targets) {
            ("=", Some(targets)) if targets.len() <= 256 => {
                let mut hits = Set::new();
                for pid in concept_properties(ed, ns) {
                    for t in targets {
                        ed.check_control()?;
                        crate::edition::absorb(&mut hits, ed.posting(5, pid, &t)?);
                    }
                }
                Some(hits)
            }
            // (`= *` counts every link of the attribute, `!=` any link to another value)
            ("!=", _) | ("=", None) => Some(has_link(ed, ns)?),
            _ => None,
        })
    }
}
/// At least one active link must point outside `targets`. A subject linked both
/// inside and outside qualifies, so subtracting equality from all holders is wrong.
/// Cap the scan and decoded memberships separately. On either limit, discard the
/// partial result and let the ordinary candidate-based evaluator do the work.
fn unequal_link_subjects(ed: &Edition, pid: i64, targets: &Set) -> Result<Option<Set>> {
    use crate::edition::{bitmap, format1::Shape};
    let Some(property) = ed.catalog().by_id.get(&pid) else {
        return Ok(None);
    };
    if property.shape != Shape::Link
        || !property.refinable
        || property.subsumption
        || property.inverse_of.is_some()
        || ed.catalog().closure == Some(pid)
    {
        return Ok(None);
    }
    const MAX_VALUES: usize = 256;
    const MAX_MEMBERSHIPS: usize = 65_536;
    let mut stmt = ed
        .db
        .prepare_cached(
            "SELECT value, data FROM ix_set WHERE kind=5 AND property_id=?1 AND value_kind=1",
        )
        .map_err(err)?;
    let mut rows = stmt.query([pid]).map_err(err)?;
    // Collect once. Repeated unions copy the growing set for sparse postings.
    let mut subjects = Vec::new();
    let mut values = 0usize;
    ed.check_control()?;
    while let Some(row) = rows.next().map_err(err)? {
        values += 1;
        if values > MAX_VALUES {
            return Ok(None);
        }
        if values.is_multiple_of(32) {
            ed.check_control()?;
        }
        if targets.contains(&row.get::<_, Id>(0).map_err(err)?) {
            continue;
        }
        let data = row
            .get_ref(1)
            .map_err(err)?
            .as_blob()
            .map_err(EditionError::storage)?;
        let count = bitmap::declared_cardinality(data).map_err(EditionError::storage)?;
        if subjects.len() + count > MAX_MEMBERSHIPS {
            return Ok(None);
        }
        bitmap::checked_ranges_bounded(
            data,
            ed.total as Id,
            || ed.check_control(),
            |lo, hi| subjects.extend(lo..=hi),
        )?;
    }
    Ok(Some(subjects.into_iter().collect()))
}

/// The attribute ids of `ns` whose values are concepts (only their links can match a
/// concept expression; a concrete value is never counted by one).
fn concept_properties<'a>(ed: &'a Edition, ns: &'a HashSet<i64>) -> impl Iterator<Item = i64> + 'a {
    ns.iter().copied().filter(|pid| {
        ed.props
            .values()
            .any(|(id, kind)| id == pid && kind == "concept")
    })
}
/// `value op n` for a numeric attribute value (`=` for any other operator, as `!=` is
/// counted by negating it).
fn compare_number(op: &str, value: f64, n: f64) -> bool {
    match op {
        "<" => value < n,
        "<=" => value <= n,
        ">" => value > n,
        ">=" => value >= n,
        _ => value == n,
    }
}
/// Every concept with an active value of one of the attributes that `accepts`, from the
/// stored value postings of the literal attributes (a link has no numeric value; their
/// values read as the relations read them: `relations_sql`); None when an attribute may
/// hold values without such postings (one of both shapes, or one the catalog lacks).
fn numeric_holders(
    ed: &Edition,
    ns: &HashSet<i64>,
    accepts: impl Fn(f64) -> bool,
) -> Result<Option<Set>> {
    use crate::edition::format1::Shape;
    let mut hits = Set::new();
    for pid in ns {
        match ed.catalog().by_id.get(pid).map(|p| p.shape) {
            Some(Shape::Literal) => {}
            Some(Shape::Link) => continue,
            _ => return Ok(None),
        }
        ed.check_control()?;
        let mut stmt = ed
            .db
            .prepare_cached("SELECT cast(value AS text),data FROM ix_set WHERE kind=5 AND property_id=? AND value_kind=2")
            .map_err(err)?;
        let mut rows = stmt.query([pid]).map_err(err)?;
        while let Some(row) = rows.next().map_err(err)? {
            let value: String = row.get(0).map_err(err)?;
            if value.parse::<f64>().is_ok_and(&accepts) {
                let data = row.get_ref(1).map_err(err)?;
                let set = Set::decode_bounded(
                    data.as_blob().map_err(EditionError::storage)?,
                    ed.total as Id,
                )
                .map_err(EditionError::storage)?;
                crate::edition::absorb(&mut hits, set);
            }
        }
    }
    Ok(Some(hits))
}
/// Whether the concepts have fewer than `limit` links (by `column` of `table`): then reading
/// those is cheaper than reading the candidates' own.
fn links_fewer_than(
    ed: &Edition,
    table: &str,
    column: &str,
    ids: &Set,
    limit: usize,
) -> Result<bool> {
    let n: i64 = ed
        .db
        .prepare_cached(&format!(
            "SELECT count(*) FROM (SELECT 1 FROM {table} WHERE {column} IN rarray(?1) LIMIT ?2)"
        ))
        .map_err(err)?
        .query_row((sql_array(ids.iter()), limit as i64), |r| r.get(0))
        .map_err(err)?;
    Ok((n as usize) < limit)
}
/// The concepts with a link of attribute `pid` to any of `targets`: the union of the
/// attribute's stored `attribute = value` postings of those values, read in one statement (a
/// union property's postings are its members', as `Edition::posting` reads them).
fn postings_of(ed: &Edition, pid: i64, targets: &Set) -> Result<Set> {
    if ed
        .catalog()
        .by_id
        .get(&pid)
        .is_some_and(|p| !p.members.is_empty())
    {
        let mut hits = Set::new();
        for t in targets {
            ed.check_control()?;
            crate::edition::absorb(&mut hits, ed.posting(5, pid, &t)?);
        }
        return Ok(hits);
    }
    let vk = ed.catalog().value_kind(5, pid);
    let mut stmt = ed
        .db
        .prepare_cached("SELECT s.data FROM rarray(?2) j CROSS JOIN ix_set s ON s.kind=5 AND s.property_id=?1 AND s.value=j.value AND s.value_kind=?3")
        .map_err(err)?;
    let mut rows = stmt
        .query((pid, sql_array(targets.iter()), vk))
        .map_err(err)?;
    let mut hits = Set::new();
    let mut n = 0usize;
    while let Some(r) = rows.next().map_err(err)? {
        n += 1;
        if n.is_multiple_of(1024) {
            ed.check_control()?;
        }
        let blob = r
            .get_ref(0)
            .map_err(err)?
            .as_blob()
            .map_err(EditionError::storage)?;
        crate::edition::absorb(
            &mut hits,
            Set::decode_bounded(blob, ed.total as Id).map_err(EditionError::storage)?,
        );
    }
    Ok(hits)
}
/// Every concept with an active link of one of the attributes (their `has` postings).
fn has_link(ed: &Edition, ns: &HashSet<i64>) -> Result<Set> {
    let mut hits = Set::new();
    for pid in concept_properties(ed, ns) {
        ed.check_control()?;
        crate::edition::absorb(&mut hits, ed.posting(6, pid, &0)?);
    }
    Ok(hits)
}
pub(super) fn each(
    ed: &Edition,
    ids: &Set,
    reverse: bool,
    visit: impl FnMut(Id, &[Relation]) -> Result<()>,
) -> Result<()> {
    crate::edition::typed::Provider(ed).relationships(ids, reverse, visit)
}
/// `each`, reading only the relations of the attributes `names` (all with None).
fn each_of(
    ed: &Edition,
    ids: &Set,
    reverse: bool,
    names: Option<&HashSet<i64>>,
    visit: impl FnMut(Id, &[Relation]) -> Result<()>,
) -> Result<()> {
    match names {
        None => each(ed, ids, reverse, visit),
        Some(ns) => relations_sql_of(ed, ids, reverse, Some(ns), visit),
    }
}
pub(in crate::edition) fn relations_sql(
    ed: &Edition,
    ids: &Set,
    reverse: bool,
    visit: impl FnMut(Id, &[Relation]) -> Result<()>,
) -> Result<()> {
    relations_sql_of(ed, ids, reverse, None, visit)
}
/// The refinable relations of each of `ids` (with `reverse`, also those it is the target of),
/// only of the attributes `names` when given.
fn relations_sql_of(
    ed: &Edition,
    ids: &Set,
    reverse: bool,
    names: Option<&HashSet<i64>>,
    mut visit: impl FnMut(Id, &[Relation]) -> Result<()>,
) -> Result<()> {
    // (the properties among `names`, as SQL lists, each kind of relation from its list: the
    // links from those a wildcard names, is-a among them in either direction; None: no
    // such property)
    let only = |list: &str| -> Option<String> {
        let Some(ns) = names else {
            return Some(format!("+l.property_id IN ({list})"));
        };
        let mut kept: Vec<i64> = list
            .split(',')
            .filter_map(|p| p.trim().parse().ok())
            .filter(|p| ns.contains(p))
            .collect();
        // (is-a, when an attribute name names it, even where the catalog does not mark it
        // refinable)
        let hierarchy = ed.props.get("116680003").map(|p| p.0);
        if std::ptr::eq(list, ed.wildcard_link_list())
            && let Some(isa) = hierarchy.filter(|h| ns.contains(h) && !kept.contains(h))
        {
            kept.push(isa);
        }
        kept.sort_unstable();
        (!kept.is_empty()).then(|| {
            let kept: Vec<String> = kept.iter().map(i64::to_string).collect();
            format!("l.property_id IN ({})", kept.join(","))
        })
    };
    let links_out = only(ed.wildcard_link_list());
    let links_in = links_out.clone();
    let literals = only(ed.refinable_literal_list());
    // One statement per kind of relation, each driven by the keys in order (`rarray` outer:
    // CROSS JOIN keeps it so), so its rows arrive grouped by concept in key order and are
    // merged as they stream: one buffer of relations, no map of them.
    let mut statements = Vec::new();
    for inbound in [false, true].into_iter().take(if reverse { 2 } else { 1 }) {
        let Some(links) = (if inbound { &links_in } else { &links_out }) else {
            continue;
        };
        let (src, dst, table) = if inbound {
            ("target_id", "subject_id", "ix_in")
        } else {
            ("subject_id", "target_id", "link")
        };
        // (the keys drive the join, so the property list is the second column of
        // the key searched: `src IN rarray(?)` would read every relation of a key)
        let sql = format!(
            "SELECT l.{src},l.property_id,l.group_id,l.{dst} FROM rarray(?) j CROSS JOIN {table} l ON l.{src}=j.value WHERE l.active=1 AND {links}"
        );
        statements.push((ed.db.prepare_cached(&sql).map_err(err)?, Some(inbound)));
    }
    if let Some(literals) = &literals {
        let sql = ed.sql_owned(format!("SELECT l.subject_id,l.property_id,l.group_id,cast(l.value as text),coalesce(p.fhir_type,'string') FROM rarray(?) j CROSS JOIN literal l ON l.subject_id=j.value CROSS JOIN property p ON p.id=l.property_id WHERE l.active=1 AND {literals}"));
        statements.push((ed.db.prepare_cached(&sql).map_err(err)?, None));
    }
    let relation = |r: &rusqlite::Row, inbound: Option<bool>| -> Result<(Id, Relation)> {
        let target = match inbound {
            Some(_) => Target::Id(r.get(3).map_err(err)?),
            None => {
                let raw: String = r.get(3).map_err(err)?;
                match r
                    .get_ref(4)
                    .map_err(err)?
                    .as_str()
                    .map_err(EditionError::storage)?
                {
                    "integer" | "decimal" => Target::Number(raw),
                    "boolean" => Target::Bool(raw == "true" || raw.parse::<f64>() == Ok(1.0)),
                    _ => Target::Text(raw),
                }
            }
        };
        Ok((
            r.get(0).map_err(err)?,
            Relation {
                name: r.get(1).map_err(err)?,
                group: r.get(2).map_err(err)?,
                target,
                reverse: inbound == Some(true),
            },
        ))
    };
    let mut chunk = Vec::with_capacity(ids.len().min(4096));
    let mut ids = ids.iter();
    let mut rels: Vec<Relation> = Vec::new();
    loop {
        chunk.clear();
        chunk.extend(ids.by_ref().take(4096));
        if chunk.is_empty() {
            break;
        }
        ed.check_control()?;
        let keys = sql_array(chunk.iter().copied());
        let mut streams = Vec::with_capacity(statements.len());
        for (stmt, inbound) in &mut statements {
            let mut rows = stmt.query([&keys]).map_err(err)?;
            let first = match rows.next().map_err(err)? {
                Some(r) => Some(relation(r, *inbound)?),
                None => None,
            };
            streams.push((rows, *inbound, first));
        }
        for (n, id) in chunk.iter().enumerate() {
            if n.is_multiple_of(1024) {
                ed.check_control()?;
            }
            rels.clear();
            for (rows, inbound, next) in &mut streams {
                while let Some((subject, _)) = next {
                    if *subject != *id {
                        if *subject < *id {
                            return Err(EditionError::storage("relations read out of key order"));
                        }
                        break;
                    }
                    let (_, r) = next.take().expect("peeked");
                    rels.push(r);
                    *next = match rows.next().map_err(err)? {
                        Some(r) => Some(relation(r, *inbound)?),
                        None => None,
                    };
                }
            }
            visit(*id, &rels)?
        }
        if streams.iter().any(|(_, _, next)| next.is_some()) {
            return Err(EditionError::storage("relations read out of key order"));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Is-a is an attribute like the others, in either direction and under `*`: `R 116680003
    /// = X` and `R * = X` find X's parents, `* = X` its children, `X . *` its parents
    /// (FHIRsmith 66b25c2e, tx/sqlite-v2/engine/compile.js `eclAttrIds`; formerly
    /// UPSTREAM-BUG-010).
    #[test]
    fn is_a_is_an_attribute_in_either_direction() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("reverse-is-a.db");
        let codes = ["138875005", "48176007", "371145003"];
        let db = crate::edition::format1::test_file::create(
            &path,
            "http://snomed.info/sct",
            3,
            3,
            |id| codes[id as usize - 1].to_owned(),
            |_| None,
            &[("grammar", "\"snomed\"")],
        );
        // 48176007 (2) is a 138875005 (1); is-a is refinable, as the SNOMED CT files have it
        db.execute_batch(
            "
            INSERT INTO property(id,cs_id,code,shape,subject_kind,subsumption,refinable,by_target)
              VALUES(1,1,'116680003','link','concept',1,1,1);
            INSERT INTO link VALUES(2,1,0,1,1,0);
            INSERT INTO ix_in VALUES(1,1,1,0,0,2);
            INSERT INTO ix_set VALUES(5,1,1,1,1,X'3A3000000100000000000000100000000200');
        ",
        )
        .unwrap();
        drop(db);
        let ed = Edition::open(&path).unwrap();
        let set = |ids: &[Id]| ids.iter().copied().collect::<Set>();
        for (query, expected) in [
            ("* : R 116680003 = 48176007", set(&[1])),
            ("* : R * = 48176007", set(&[1])),
            ("* : [1..1] R * = 48176007", set(&[1])),
            ("* : * = 138875005", set(&[2])),
            ("* : [1..1] * = 138875005", set(&[2])),
            ("48176007 . *", set(&[1])),
            // (a group of one attribute condition is that condition: sqlite-v2 eclGroup)
            ("* : { * = 138875005 }", set(&[2])),
        ] {
            assert_eq!(
                super::super::evaluate(&ed, query).unwrap(),
                expected,
                "{query}"
            );
        }
    }

    #[test]
    fn concrete_value_does_not_match_concept_ordinal() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("typed-ecl.db");
        let codes = ["371145003", "48176007", "138875005"];
        let db = crate::edition::format1::test_file::create(
            &path,
            "http://snomed.info/sct",
            3,
            3,
            |id| codes[id as usize - 1].to_owned(),
            |_| None,
            &[("grammar", "\"snomed\"")],
        );
        // Both typed attributes have the same value in their kind-5 sets: a decimal 2.0
        // (value kind 2, literal) and node 2 (value kind 1).
        db.execute_batch("
            INSERT INTO property(id,cs_id,code,shape,fhir_type,subject_kind,refinable,by_target) VALUES
              (1,1,'1142135004','literal','decimal','concept',1,0),
              (2,1,'363702006','link',NULL,'concept',1,1);
            INSERT INTO literal(subject_id,property_id,group_id,value,active) VALUES(1,1,1,2.0,1);
            INSERT INTO link VALUES(1,2,1,2,1,0);
            INSERT INTO ix_in VALUES(2,2,1,1,0,1);
            INSERT INTO ix_set VALUES(5,1,2,2.0,1,X'3A3000000100000000000000100000000100'),
                                     (5,2,1,2,1,X'3A3000000100000000000000100000000100');
        ").unwrap();
        drop(db);
        let ed = Edition::open(&path).unwrap();
        for (query, expected) in [
            ("371145003 : 1142135004 = 48176007", false),
            ("371145003 : 1142135004 = (138875005 OR 48176007)", false),
            ("371145003 : 1142135004 = #2", true),
            ("371145003 : 1142135004 = #3", false),
            ("371145003 : 363702006 = 48176007", true),
            ("371145003 : 363702006 = #2", false),
        ] {
            let hits = super::super::evaluate(&ed, query).unwrap();
            assert_eq!(hits.contains(&1), expected, "{query}");
        }
        let source = [1].into_iter().collect();
        let target = [2].into_iter().collect();
        assert_eq!(ed.sql_dot_targets(&source, None).unwrap(), target);
        assert_eq!(
            ed.sql_dot_targets(&source, Some(&HashSet::from([2])))
                .unwrap(),
            target,
        );
        assert!(
            ed.sql_dot_targets(&source, Some(&HashSet::new()))
                .unwrap()
                .is_empty()
        );
        assert_eq!(
            super::super::evaluate(&ed, "371145003 {{ C active = true }}").unwrap(),
            source,
        );
        assert!(
            super::super::evaluate(&ed, "(371145003 MINUS 371145003) {{ C active = true }}",)
                .unwrap()
                .is_empty()
        );
    }

    /// The targets of named attributes read from their postings are the targets of the
    /// sources' links.
    #[test]
    #[ignore = "requires pinned International SNOMED edition"]
    fn dot_targets_by_postings_equal_by_links() {
        let dir = crate::edition::test_fixtures_dir();
        let ed = Edition::open(&dir.join("sct-intl-20250201-lo.db")).unwrap();
        let attr = |code: &str| ed.props[code].0;
        let mut by_postings = 0;
        for (focus, names) in [
            ("<< 404684003", &["363698007"][..]),
            ("<< 404684003", &["363698007", "116676008"]),
            ("<< 71388002", &["405813007"]),
            ("<< 373873005", &["127489000"]),
            ("<< 64572001", &["116676008"]),
            ("<< 22298006", &["363698007"]),
            ("<< 138875005", &["246075003"]),
        ] {
            let source = super::super::evaluate(&ed, focus).unwrap();
            let names: HashSet<i64> = names.iter().map(|c| attr(c)).collect();
            let expected = ed.dot_targets_by_links(&source, Some(&names)).unwrap();
            if let Some(targets) = ed.dot_targets_by_postings(&source, &names).unwrap() {
                by_postings += 1;
                assert_eq!(targets, expected, "{focus} {names:?}");
            }
            assert_eq!(ed.sql_dot_targets(&source, Some(&names)).unwrap(), expected);
        }
        assert!(by_postings >= 3, "{by_postings}");
    }

    /// `select` (with its postings bounds) keeps exactly the candidates that reading every
    /// candidate's relations and testing them keeps.
    #[test]
    #[ignore = "requires pinned International SNOMED edition"]
    fn bounded_selections_match_reading_every_candidate() {
        let dir = crate::edition::test_fixtures_dir();
        let ed = Edition::open(&dir.join("sct-intl-20250201-lo.db")).unwrap();
        for query in [
            "<< 404684003 : [0..0] 363698007 = << 39057004",
            "<< 404684003 : [0..1] 363698007 = << 39057004",
            "<< 404684003 : [0..0] 363698007 != << 39057004",
            "<< 404684003 : [0..2] 116676008 != << 49755003",
            "<< 404684003 : 363698007 != << 39057004",
            "<< 404684003 : [2..*] 363698007 != << 123037004",
            "<< 404684003 : R 42752001 = *",
            "<< 404684003 : [2..*] R 42752001 = *",
            "<< 404684003 : [0..0] << 363698007 = << 39057004",
            "< 404684003 : [0..0] 363698007 != *",
            "<< 404684003 : 363698007 = << 39057004",
            "< 763158003 : 1142135004 = #500",
            "< 763158003 : 1142135004 >= #500",
            "< 763158003 : 1142135004 < #0.5",
            "< 763158003 : 1142135004 != #1",
            "< 763158003 : [2..*] 1142135004 = #1",
            "< 763158003 : [2..*] 762949000 = *",
            "< 763158003 : 762949000 = *",
            "< 763158003 : [1..1] 762949000 = *",
            "< 105590001 : R 762949000 = < 763158003",
            "< 105590001 : [2..*] R 762949000 = < 763158003",
            "< 105590001 : R 762949000 != < 763158003",
            "< 763158003 : { 1142135004 = #500, 762949000 = * }",
            "<< 119270007 : * = 255399007",
            "<< 404684003 : * = (39607008 OR 182353008)",
            "< 404684003 : { [0..0] 363698007 = 20837000, 116676008 = << 3898006 }",
            "<< 284003005 : { 116676008 = << 1240414004 }",
        ] {
            let (focus, _) = query.split_once(" : ").unwrap();
            let candidates = super::super::evaluate(&ed, focus).unwrap();
            let tree = super::super::Tree::compile(query).unwrap();
            let mut ev = super::super::Eval::new(&ed, &tree);
            let Expr::Refined(_, r) = ecl_compile::parse(query).unwrap() else {
                panic!("{query}")
            };
            let plan = Plan::of(&mut ev, &r).unwrap();
            let mut expected = Set::new();
            each(&ed, &candidates, plan.reversed(), |id, rels| {
                if plan.matches(rels, None) {
                    expected.insert(id);
                }
                Ok(())
            })
            .unwrap();
            assert_eq!(plan.select(&ed, &candidates).unwrap(), expected, "{query}");
            assert_eq!(
                super::super::evaluate(&ed, query).unwrap(),
                expected,
                "{query}"
            );
        }
    }

    /// The relations of named attributes are read by (concept, attribute) key, not by reading
    /// every relation of each concept and dropping the others (task 163: a grouped wildcard
    /// refinement read about three times the rows it kept). Counted in SQLite VM steps (a
    /// progress callback every 64), the same each run.
    #[test]
    #[ignore = "requires the pinned SNOMED CT International 20260701 fixture"]
    fn named_relations_are_read_by_concept_and_attribute() {
        let dir = crate::edition::test_fixtures_dir();
        let mut ed = Edition::open(&dir.join("sct-intl-20260701-lo.db")).unwrap();
        let candidates: Set = super::super::evaluate(&ed, "< 64572001")
            .unwrap()
            .iter()
            .take(4096)
            .collect();
        let names: HashSet<i64> = ["363698007", "116676008"]
            .iter()
            .map(|code| ed.props.get(*code).unwrap().0)
            .collect();
        let steps = std::sync::Arc::new(std::sync::atomic::AtomicU64::new(0));
        let counted = steps.clone();
        ed.db
            .progress_handler(
                64,
                Some(move || {
                    counted.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    false
                }),
            )
            .unwrap();
        let mut read = 0;
        relations_sql_of(&ed, &candidates, false, Some(&names), |_, rels| {
            read += rels.len();
            Ok(())
        })
        .unwrap();
        let new = steps.swap(0, std::sync::atomic::Ordering::Relaxed);
        // the earlier statement: the concept as the only key, the attributes a filter
        let list: Vec<String> = names.iter().map(i64::to_string).collect();
        let mut old = ed
            .db
            .prepare(&format!(
                "SELECT l.subject_id,l.property_id,l.group_id,l.target_id FROM link l WHERE l.subject_id IN rarray(?) AND l.active=1 AND l.property_id IN ({})",
                list.join(",")
            ))
            .unwrap();
        let mut old_rows = 0;
        for chunk in candidates.iter().collect::<Vec<_>>().chunks(512) {
            let mut rows = old.query([sql_array(chunk.iter().copied())]).unwrap();
            while rows.next().unwrap().is_some() {
                old_rows += 1;
            }
        }
        let before = steps.load(std::sync::atomic::Ordering::Relaxed);
        drop(old);
        ed.db.progress_handler(0, None::<fn() -> bool>).unwrap();
        eprintln!("{read} relations: {new} x64 VM steps, the earlier statement {before} x64");
        assert_eq!(read, old_rows);
        assert!(read > 100, "{read}");
        assert!(new * 2 <= before, "{new} against {before}");
    }

    fn roaring_small(ids: &[u16]) -> Vec<u8> {
        let mut b = Vec::with_capacity(16 + ids.len() * 2);
        b.extend_from_slice(&12346u32.to_le_bytes());
        b.extend_from_slice(&1u32.to_le_bytes());
        b.extend_from_slice(&0u16.to_le_bytes());
        b.extend_from_slice(&((ids.len() - 1) as u16).to_le_bytes());
        b.extend_from_slice(&16u32.to_le_bytes());
        for &id in ids {
            b.extend_from_slice(&id.to_le_bytes());
        }
        b
    }

    fn populate_test_postings(db: &rusqlite::Connection) {
        let mut has_map: HashMap<i64, Vec<u16>> = HashMap::new();
        let mut val_map: HashMap<(i64, i64), Vec<u16>> = HashMap::new();
        let mut stmt = db
            .prepare("SELECT subject_id, property_id, target_id FROM link WHERE active=1")
            .unwrap();
        let mut rows = stmt.query([]).unwrap();
        while let Some(r) = rows.next().unwrap() {
            let s: u16 = r.get::<_, u32>(0).unwrap() as u16;
            let p: i64 = r.get(1).unwrap();
            let t: i64 = r.get(2).unwrap();
            has_map.entry(p).or_default().push(s);
            val_map.entry((p, t)).or_default().push(s);
        }
        drop(rows);
        drop(stmt);
        for (p, mut ids) in has_map {
            ids.sort_unstable();
            ids.dedup();
            db.execute(
                "INSERT INTO ix_set VALUES(6,?,0,0,?,?)",
                params![p, ids.len() as i64, roaring_small(&ids)],
            )
            .unwrap();
        }
        for ((p, t), mut ids) in val_map {
            ids.sort_unstable();
            ids.dedup();
            db.execute(
                "INSERT INTO ix_set VALUES(5,?,1,?,?,?)",
                params![p, t, ids.len() as i64, roaring_small(&ids)],
            )
            .unwrap();
        }
        let mut lit_map: HashMap<(i64, String), Vec<u16>> = HashMap::new();
        let mut stmt = db
            .prepare(
                "SELECT subject_id, property_id, cast(value as text) FROM literal WHERE active=1",
            )
            .unwrap();
        let mut rows = stmt.query([]).unwrap();
        while let Some(r) = rows.next().unwrap() {
            let s: u16 = r.get::<_, u32>(0).unwrap() as u16;
            let p: i64 = r.get(1).unwrap();
            let v: String = r.get(2).unwrap();
            lit_map.entry((p, v)).or_default().push(s);
        }
        drop(rows);
        drop(stmt);
        for ((p, v), mut ids) in lit_map {
            ids.sort_unstable();
            ids.dedup();
            db.execute(
                "INSERT INTO ix_set VALUES(5,?,2,?,?,?)",
                params![p, v, ids.len() as i64, roaring_small(&ids)],
            )
            .unwrap();
        }
    }

    #[test]
    fn csr_matches_sql_on_synthetic_grouped_cardinality_wildcard_and_negation() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("csr-ecl.db");
        let codes = [
            "100001", "100002", "100003", "100004", "100005", "100006", "100007", "100008",
        ];
        let db = crate::edition::format1::test_file::create(
            &path,
            "http://snomed.info/sct",
            codes.len() as u32,
            codes.len() as u32,
            |id| codes[id as usize - 1].to_owned(),
            |_| None,
            &[("grammar", "\"snomed\"")],
        );
        // Properties:
        //  1: 116680003 (subsumption is-a)
        //  2: 363698007 (finding site, refinable link)
        //  3: 116676008 (associated morphology, refinable link)
        //  4: 246075003 (causative agent, refinable link)
        //  5: 1142135004 (concrete decimal, refinable literal)
        db.execute_batch(
            "
            INSERT INTO property(id,cs_id,code,shape,fhir_type,subject_kind,subsumption,refinable,by_target) VALUES
              (1,1,'116680003','link',NULL,'concept',1,1,1),
              (2,1,'363698007','link',NULL,'concept',0,1,1),
              (3,1,'116676008','link',NULL,'concept',0,1,1),
              (4,1,'246075003','link',NULL,'concept',0,1,1),
              (5,1,'1142135004','literal','decimal','concept',0,1,0);
            -- concept 1: ungrouped site=6, group 1 has site=6 & morph=7, group 2 has site=8 & morph=7, inactive link ignored
            INSERT INTO link VALUES
              (1,1,0,8,1,0),
              (1,2,0,6,1,0),
              (1,2,1,6,1,0),
              (1,3,1,7,1,0),
              (1,2,2,8,1,0),
              (1,3,2,7,1,0),
              (1,4,1,6,0,0);
            -- concept 2: group 1 has site=6, group 2 has morph=7 (never together in same group), plus two different attrs to same (group=0, target=6)
            INSERT INTO link VALUES
              (2,2,1,6,1,0),
              (2,3,2,7,1,0),
              (2,2,0,6,1,0),
              (2,4,0,6,1,0);
            -- concept 3: group 1 has site=6 & site=8 (two distinct sites in same group), group 2 has only literal
            INSERT INTO link VALUES
              (3,2,1,6,1,0),
              (3,2,1,8,1,0);
            INSERT INTO literal(subject_id,property_id,group_id,value,active) VALUES
              (3,5,2,10.0,1);
            -- concept 4: only ungrouped links (site=7, morph=8)
            INSERT INTO link VALUES
              (4,2,0,7,1,0),
              (4,3,0,8,1,0);
            -- concept 5: group 1 has only a literal (tests literal-only group fallback!)
            INSERT INTO literal(subject_id,property_id,group_id,value,active) VALUES
              (5,5,1,5.0,1);
            -- concept 6: no links at all
            ",
        )
        .unwrap();
        populate_test_postings(&db);
        drop(db);

        let ed = Edition::open(&path).unwrap();
        let csr = LinkCsr::build(&ed).unwrap().expect("CSR builds");
        let candidates = ed.universe();

        // Subjects 1 and 3 link to both 6 and 8. A link to 6 does not disqualify
        // them. Subject 2 has only links to 6, and 5 has no matching property.
        let unequal = |pid, targets: &[Id]| {
            unequal_link_subjects(&ed, pid, &targets.iter().copied().collect()).unwrap()
        };
        assert_eq!(unequal(2, &[6]), Some(Set::from([1, 3, 4])));
        assert_eq!(unequal(2, &[6, 7, 8]), Some(Set::new()));
        assert_eq!(unequal(2, &[]), Some(Set::from([1, 2, 3, 4])));
        assert_eq!(unequal(4, &[7]), Some(Set::from([2]))); // inactive link ignored
        assert_eq!(unequal(1, &[7]), None); // hierarchy
        assert_eq!(unequal(5, &[6]), None); // literal

        for query in [
            "* : { 363698007 = *, 116676008 = * }",
            "* : [2..*] { 363698007 = *, 116676008 = * }",
            "* : [1..1] { 363698007 = *, 116676008 = * }",
            "* : [0..0] { 363698007 = *, 116676008 = * }",
            "* : [2..*] 363698007 = *",
            "* : [1..2] 363698007 = *",
            "* : [0..1] 363698007 = *",
            "* : [0..0] 363698007 = *",
            "* : 363698007 != 100006",
            "* : [0..0] 363698007 != 100006",
            "* : [0..0] 363698007 != *",
            "* : { [0..0] 363698007 = 100008, 116676008 = 100007 }",
            "* : { 363698007 = 100006 OR 246075003 = 100006 }",
            "* : [2..*] * = 100006",
            "* : [1..1] * = 100006",
            "* : { [2..*] 363698007 = * }",
            "* : { * = * }",
            "* : 363698007 = *, 116676008 = *",
            "* : 363698007 = 100007 OR 116676008 = 100007",
            // Multi-attribute dedup on same (group, target): concept 2 has (prop 2, g=0, t=6) and (prop 4, g=0, t=6)
            "* : [2..*] (363698007 OR 246075003) = 100006",
            "* : [1..1] (363698007 OR 246075003) = 100006",
            // Fallback cases (must still match SQLite via `plan.select`):
            "* : { [0..0] 363698007 = 100006 }",
            "* : 116680003 = 100008",
            "* : 1142135004 = #10",
        ] {
            let tree = super::super::Tree::compile(query).unwrap();
            let mut ev = super::super::Eval::new(&ed, &tree);
            let Expr::Refined(_, r) = ecl_compile::parse(query).unwrap() else {
                panic!("{query}")
            };
            let plan = Plan::of(&mut ev, &r).unwrap();
            let mut expected = Set::new();
            each_of(
                &ed,
                &candidates,
                plan.reversed(),
                plan.names().as_ref(),
                |id, rels| {
                    if plan.matches(rels, None) {
                        expected.insert(id);
                    }
                    Ok(())
                },
            )
            .unwrap();
            if plan.can_use_csr(&ed) {
                let got_csr = plan.eval_csr(&ed, &csr, &candidates).unwrap();
                assert_eq!(got_csr, expected, "CSR mismatch for {query}");
            }
            // Force CSR into edition slot and verify full `plan.select` matches too.
            let _ = ed.shared.link_csr.built.set(Some(csr.clone()));
            assert_eq!(
                plan.select(&ed, &candidates).unwrap(),
                expected,
                "select mismatch for {query}"
            );
        }
    }

    #[test]
    fn unequal_postings_fall_back_without_partial_answers() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("inequality.db");
        let db = crate::edition::format1::test_file::create(
            &path,
            "http://snomed.info/sct",
            600,
            600,
            |id| format!("100{id}"),
            |_| None,
            &[("grammar", "\"snomed\"")],
        );
        db.execute_batch(
            "
            INSERT INTO property(id,cs_id,code,shape,subject_kind,refinable,by_target)
              VALUES(1,1,'363698007','link','concept',1,1);
            INSERT INTO link SELECT id,1,0,id,1,0 FROM concept;
        ",
        )
        .unwrap();
        populate_test_postings(&db);
        drop(db);
        let ed = Edition::open(&path).unwrap();
        let plan = Plan::Attr(
            (1, usize::MAX),
            false,
            Some(HashSet::from([1])),
            "!=".into(),
            Test::Ids(Some(Set::from([1]))),
        );
        assert!(plan.hits(&ed, 600).unwrap().is_none());
        assert_eq!(
            plan.select(&ed, &ed.universe()).unwrap(),
            Set::from_range(2, 600)
        );
        assert!(matches!(ed.shared.link_csr.built.get(), Some(Some(_))));
        ed.set_control(
            crate::clock::Instant::now(),
            Arc::new(std::sync::atomic::AtomicBool::new(true)),
        );
        assert!(unequal_link_subjects(&ed, 1, &Set::new()).is_err());
    }

    #[test]
    fn csr_falls_back_cleanly_when_group_id_exceeds_u16() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("csr-big-group.db");
        let db = crate::edition::format1::test_file::create(
            &path,
            "http://snomed.info/sct",
            3,
            3,
            |id| format!("100{id}"),
            |_| None,
            &[("grammar", "\"snomed\"")],
        );
        db.execute_batch(
            "
            INSERT INTO property(id,cs_id,code,shape,fhir_type,subject_kind,subsumption,refinable,by_target) VALUES
              (1,1,'363698007','link',NULL,'concept',0,1,1);
            INSERT INTO link VALUES (1,1,70000,2,1,0);
            ",
        )
        .unwrap();
        populate_test_postings(&db);
        drop(db);
        let ed = Edition::open(&path).unwrap();
        assert!(LinkCsr::build(&ed).unwrap().is_none());
        let got = super::super::evaluate(&ed, "* : { 363698007 = * }").unwrap();
        assert_eq!(got, [1].into_iter().collect());
    }

    /// Readers of one edition share one CSR build: a request that finds another building it
    /// takes the SQL path rather than building a second copy, and every reader sees the
    /// finished one.
    #[test]
    fn readers_share_one_csr_build() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("csr-shared.db");
        let db = crate::edition::format1::test_file::create(
            &path,
            "http://snomed.info/sct",
            3,
            3,
            |id| format!("100{id}"),
            |_| None,
            &[("grammar", "\"snomed\"")],
        );
        db.execute_batch(
            "
            INSERT INTO property(id,cs_id,code,shape,fhir_type,subject_kind,subsumption,refinable,by_target) VALUES
              (1,1,'363698007','link',NULL,'concept',0,1,1);
            INSERT INTO link VALUES (1,1,0,2,1,0);
            ",
        )
        .unwrap();
        populate_test_postings(&db);
        drop(db);
        let first = Edition::open(&path).unwrap();
        let mut second = Edition::open(&path).unwrap();
        second.shared = first.shared.clone();
        {
            // (`first` is building it)
            let _building = first.shared.link_csr.building.lock().unwrap();
            assert!(
                get_or_build_csr(&second, CSR_BUILD_THRESHOLD)
                    .unwrap()
                    .is_none()
            );
            assert!(
                first.shared.link_csr.built.get().is_none(),
                "no second build"
            );
            let got = super::super::evaluate(&second, "* : 363698007 = *").unwrap();
            assert_eq!(got, [1].into_iter().collect());
        }
        // below the threshold nothing is built
        assert!(get_or_build_csr(&second, 1).unwrap().is_none());
        assert!(first.shared.link_csr.built.get().is_none());
        let built = get_or_build_csr(&first, CSR_BUILD_THRESHOLD)
            .unwrap()
            .expect("built")
            .clone();
        let seen = get_or_build_csr(&second, 1).unwrap().expect("shared");
        assert!(Arc::ptr_eq(&built, seen));
    }

    /// CSR matches SQLite `each_of` on SNOMED International across grouped, cardinality,
    /// wildcard, multi-attribute, and negation refinements, and reports build time + footprint.
    #[test]
    #[ignore = "requires the pinned SNOMED CT International 20260701 fixture"]
    fn csr_matches_sql_on_snomed_intl_refinements() {
        let dir = crate::edition::test_fixtures_dir();
        let ed = Edition::open(&dir.join("sct-intl-20260701-lo.db")).unwrap();
        assert!(
            ed.shared.link_csr.built.get().is_none(),
            "CSR must be lazy on open"
        );

        let t0 = crate::clock::Instant::now();
        let csr = LinkCsr::build(&ed).unwrap().expect("SNOMED CSR builds");
        let build_ms = t0.elapsed().as_secs_f64() * 1000.0;
        eprintln!(
            "SNOMED Intl LinkCsr: {} offsets, {} edges, {:.2} MiB, built in {:.1} ms",
            csr.offsets.len(),
            csr.edges.len(),
            csr.memory_bytes() as f64 / (1024.0 * 1024.0),
            build_ms
        );
        assert!(csr.memory_bytes() < 16 * 1024 * 1024);

        let inequality = "< 404684003 : 363713009 != (<< 17621005 OR << 281301001)";
        for query in [
            inequality,
            "< 404684003 : { 363698007 = *, 116676008 = * }",
            "< 64572001 : { 363698007 = *, 116676008 = * }",
            "< 404684003 : [2..*] 363698007 = *",
            "< 404684003 : [1..1] 363698007 = *",
            "< 404684003 : [0..0] 363698007 = << 39057004",
            "< 404684003 : [0..1] 363698007 = << 39057004",
            "< 404684003 : 363698007 != << 39057004",
            "< 404684003 : [2..*] 363698007 != << 123037004",
            "< 404684003 : { [0..0] 363698007 = 20837000, 116676008 = << 3898006 }",
            "< 404684003 : { 363698007 = << 39057004 }",
            "< 404684003 : [2..*] { 363698007 = *, 116676008 = * }",
            // (a group of one attribute condition is that condition: a two-attribute one)
            "< 404684003 : { * = << 39057004, 116676008 = * }",
            "< 404684003 : (363698007 OR 116676008) = *",
            "< 404684003 : [2..*] (363698007 OR 116676008) = *",
        ] {
            let (focus, _) = query.split_once(" : ").unwrap();
            let candidates = super::super::evaluate(&ed, focus).unwrap();
            let tree = super::super::Tree::compile(query).unwrap();
            let mut ev = super::super::Eval::new(&ed, &tree);
            let Expr::Refined(_, r) = ecl_compile::parse(query).unwrap() else {
                panic!("{query}")
            };
            let plan = Plan::of(&mut ev, &r).unwrap();
            assert!(plan.can_use_csr(&ed), "expected CSR-eligible: {query}");

            let mut expected = Set::new();
            each_of(
                &ed,
                &candidates,
                false,
                plan.names().as_ref(),
                |id, rels| {
                    if plan.matches(rels, None) {
                        expected.insert(id);
                    }
                    Ok(())
                },
            )
            .unwrap();
            if query == inequality {
                assert_eq!(plan.select(&ed, &candidates).unwrap(), expected);
                assert!(ed.shared.link_csr.built.get().is_none());
                assert!(plan.hits(&ed, candidates.len()).unwrap().is_some());
                assert!(plan.hits(&ed, 1).unwrap().is_none());
            }
            let t1 = crate::clock::Instant::now();
            let got = plan.eval_csr(&ed, &csr, &candidates).unwrap();
            let csr_ms = t1.elapsed().as_secs_f64() * 1000.0;
            eprintln!("  {query}: {} hits in {csr_ms:.2} ms (CSR)", got.len());
            assert_eq!(got, expected, "{query}");
        }
    }

    /// The cost of the first refinement on an edition (it builds the `LinkCsr`), of later
    /// ones, and of the same refinements on the SQL path the CSR replaced. Prints only.
    /// FHIRSMITH_SCT_EDITION names the edition file (default: the International fixture).
    #[test]
    #[ignore = "measurement on a SNOMED CT edition"]
    fn csr_first_refinement_cost() {
        let path = std::env::var_os("FHIRSMITH_SCT_EDITION")
            .map(std::path::PathBuf::from)
            .unwrap_or_else(|| crate::edition::test_fixtures_dir().join("sct-intl-20260701-lo.db"));
        let queries = [
            "< 404684003 : { 363698007 = *, 116676008 = * }",
            "< 64572001 : 363698007 = << 39057004",
            "< 404684003 : [2..*] 363698007 = *",
        ];
        let ms = |t: crate::clock::Instant| t.elapsed().as_secs_f64() * 1000.0;
        for round in 0..2 {
            let ed = Edition::open(&path).unwrap();
            let t = crate::clock::Instant::now();
            let csr = LinkCsr::build(&ed).unwrap().expect("CSR builds");
            eprintln!(
                "round {round}: build alone {:.0} ms, {} edges, {:.1} MiB",
                ms(t),
                csr.edges.len(),
                csr.memory_bytes() as f64 / (1024.0 * 1024.0)
            );
            drop(csr);
            let ed = Edition::open(&path).unwrap();
            for (i, q) in queries.iter().enumerate() {
                let t = crate::clock::Instant::now();
                let n = super::super::evaluate(&ed, q).unwrap().len();
                eprintln!(
                    "round {round}: CSR path, request {i}: {q}: {n} codes, {:.0} ms",
                    ms(t)
                );
            }
            let t = crate::clock::Instant::now();
            let n = super::super::evaluate(&ed, queries[0]).unwrap().len();
            eprintln!(
                "round {round}: CSR path, request 0 again: {n} codes, {:.0} ms",
                ms(t)
            );
            let sql = Edition::open(&path).unwrap();
            let _ = sql.shared.link_csr.built.set(None);
            for (i, q) in queries.iter().enumerate() {
                let t = crate::clock::Instant::now();
                let n = super::super::evaluate(&sql, q).unwrap().len();
                eprintln!(
                    "round {round}: SQL path, request {i}: {q}: {n} codes, {:.0} ms",
                    ms(t)
                );
            }
        }
        // four first requests at once on readers of one edition: one builds, the others take
        // the SQL path
        let shared = Edition::open(&path).unwrap().shared.clone();
        let barrier = std::sync::Barrier::new(4);
        std::thread::scope(|scope| {
            for reader in 0..4 {
                let (shared, barrier, path) = (shared.clone(), &barrier, &path);
                scope.spawn(move || {
                    let mut ed = Edition::open(path).unwrap();
                    ed.shared = shared;
                    barrier.wait();
                    let t = crate::clock::Instant::now();
                    let n = super::super::evaluate(&ed, queries[0]).unwrap().len();
                    eprintln!("concurrent reader {reader}: {n} codes, {:.0} ms", ms(t));
                });
            }
        });
    }

    #[test]
    fn exact_string_test_is_case_sensitive() {
        let eq = string_tests(&[SearchTerm::Match("XU05D".to_owned())], "i").unwrap();
        assert!(eq.holds("XU05D"));
        assert!(!eq.holds("XU05d"));
        assert!(!eq.holds("xu05d"));
    }
}
