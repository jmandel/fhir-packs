//! Description filters (every conjunct of a block on the same description), member filters
//! (on the same reference set row), history supplements, concept effective times, and the
//! checks of what an expression names.
use super::refine::{StringTests, string_tests, wild_regex_pattern};
use super::*;
use crate::edition::Array;
use ecl_compile::ast::{
    DescFilter, DialectTarget, FieldComparison, FieldSelection, History, MemberFilter, Refinement,
    SearchTerm,
};
use rusqlite::ToSql;
use rusqlite::types::Value as Sql;
use std::collections::HashSet;

/// A bound SQL parameter for dynamic description queries: scalar or `rarray`.
#[derive(Clone)]
enum SqlArg {
    Value(Sql),
    Array(Array),
}

impl SqlArg {
    fn as_tosql(&self) -> &dyn ToSql {
        match self {
            Self::Value(v) => v,
            Self::Array(a) => a,
        }
    }
}

type DialectEntry = (Vec<i64>, Option<HashSet<Id>>);

/// One description filter block.
pub(super) struct Descriptions {
    terms: Vec<TermClause>,
    /// Language filters evaluated in Rust (avoids SQL OR-chain expression depth / variable limits).
    /// Each entry is `(negated, lowercase_tags)`.
    language_filters: Vec<(bool, HashSet<String>)>,
    /// SQL conditions on `d` (item), `u` (item_use) and their arguments.
    conditions: Vec<(String, Vec<SqlArg>)>,
    /// Large moduleId target sets evaluated per matched description in Rust (avoids SQL bind limit).
    module_filters: Vec<(i64, bool, Set)>,
    /// Large dialect sets evaluated per matched description in Rust (avoids SQL OR-chain depth).
    dialect_filters: Vec<(bool, Vec<DialectEntry>)>,
    active: Option<bool>,
}

/// One `term = / != (...)` conjunct: disjunctive `wild:` patterns compiled into a single
/// `RegexSet`, plus deduplicated `match:` word-prefix lists split into:
/// - `single_prefixes`: sorted, prefix-free single-word needles matched in O(log C) per word,
/// - `multi_words`: multi-word (or empty) choices tested against the description's words.
struct TermClause {
    negated: bool,
    wilds: Option<regex::RegexSet>,
    /// All original deduplicated word lists (for `term_index_query`).
    words: Vec<Vec<String>>,
    /// Sorted prefix-free single-word needles (no entry is a prefix of another).
    single_prefixes: Vec<String>,
    /// Multi-word (or empty) match choices.
    multi_words: Vec<Vec<String>>,
}

/// Remove redundant longer prefixes from a sorted list of non-empty strings so that no
/// element is a prefix of another. Then `word` starts with some element iff it starts with
/// the largest element `<= word` (`partition_point` in O(log N)).
fn build_prefix_free(mut prefixes: Vec<String>) -> Vec<String> {
    prefixes.sort_unstable();
    prefixes.dedup();
    let mut out: Vec<String> = Vec::with_capacity(prefixes.len());
    for p in prefixes {
        if out.last().is_some_and(|prev| p.starts_with(prev.as_str())) {
            continue;
        }
        out.push(p);
    }
    out
}

#[inline]
fn matches_prefix_free(prefixes: &[String], word: &str) -> bool {
    if prefixes.is_empty() {
        return false;
    }
    let idx = prefixes.partition_point(|p| p.as_str() <= word);
    idx > 0 && word.starts_with(prefixes[idx - 1].as_str())
}

/// Split an ASCII term into lowercase alphanumeric words (matching `crate::indexed::tokens`
/// for ASCII strings) once per description row.
fn ascii_lower_words(term: &str) -> Vec<String> {
    term.as_bytes()
        .split(|b| !b.is_ascii_alphanumeric())
        .filter(|w| !w.is_empty())
        .map(|w| {
            let mut s = String::with_capacity(w.len());
            for &b in w {
                s.push(b.to_ascii_lowercase() as char);
            }
            s
        })
        .collect()
}

/// Maximum total FTS5 query terms emitted by `term_index_query` before falling back to
/// exact Rust matching (prevents huge FTS5 boolean trees).
const MAX_FTS_TERMS: usize = 32;

/// Maximum dialect `OR EXISTS(...)` clauses placed inline in SQL before evaluating in Rust.
const MAX_SQL_DIALECTS: usize = 32;

/// The arguments, then the ID list bound as a typed array when there is one.
fn with_sql_args<'a>(
    args: &'a [SqlArg],
    ids: Option<&'a Array>,
) -> rusqlite::ParamsFromIter<impl Iterator<Item = &'a dyn ToSql>> {
    rusqlite::params_from_iter(
        args.iter()
            .map(SqlArg::as_tosql)
            .chain(ids.map(|ids| ids as &dyn ToSql)),
    )
}

fn with_ids<'a>(
    args: &'a [Sql],
    ids: Option<&'a Array>,
) -> rusqlite::ParamsFromIter<impl Iterator<Item = &'a dyn ToSql>> {
    rusqlite::params_from_iter(
        args.iter()
            .map(|a| a as &dyn ToSql)
            .chain(ids.map(|ids| ids as &dyn ToSql)),
    )
}

/// Whether a description's `language` tag matches any lowercased code in `allowed`
/// (exact case-insensitive match or BCP-47 primary/subtag prefix before `-`).
fn language_matches(lang: &str, allowed: &HashSet<String>) -> bool {
    let lower = lang.to_ascii_lowercase();
    if allowed.contains(&lower) {
        return true;
    }
    for (idx, b) in lower.bytes().enumerate() {
        if b == b'-' && allowed.contains(&lower[..idx]) {
            return true;
        }
    }
    false
}

impl Descriptions {
    pub(super) fn of(ev: &mut Eval, block: &[DescFilter]) -> Result<Self> {
        let ed = ev.ed;
        let mut out = Descriptions {
            terms: vec![],
            language_filters: vec![],
            conditions: vec![],
            module_filters: vec![],
            dialect_filters: vec![],
            active: None,
        };
        let mut seen_terms: HashSet<(bool, Vec<String>, Vec<Vec<String>>)> = HashSet::new();
        for f in block {
            match f {
                DescFilter::Term(op, terms) => {
                    let negated = *op == EqOp::Ne;
                    let mut wild_patterns = Vec::new();
                    let mut seen_wild = HashSet::new();
                    let mut word_lists = Vec::new();
                    let mut seen_words: HashSet<Vec<String>> = HashSet::new();
                    for t in terms {
                        match t {
                            SearchTerm::Wild(w) => {
                                let pat = wild_regex_pattern(w, "is");
                                if seen_wild.insert(pat.clone()) {
                                    wild_patterns.push(pat);
                                }
                            }
                            SearchTerm::Match(m) => {
                                // FHIRsmith (cs-snomed.js _eclTermMatcher, sqlite-v2/engine/compile.js):
                                // search words split on whitespace only, whereas description terms split
                                // on non-alphanumeric characters (so "L-B" is one token and matches no word).
                                let mut uniq = Vec::new();
                                let mut seen_w = HashSet::new();
                                for w in m.to_lowercase().split_whitespace() {
                                    if seen_w.insert(w.to_owned()) {
                                        uniq.push(w.to_owned());
                                    }
                                }
                                if seen_words.insert(uniq.clone()) {
                                    word_lists.push(uniq);
                                }
                            }
                        }
                    }
                    if !seen_terms.insert((negated, wild_patterns.clone(), word_lists.clone())) {
                        continue;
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
                    let mut singles = Vec::new();
                    let mut multi_words = Vec::new();
                    for wl in &word_lists {
                        if wl.len() == 1 {
                            singles.push(wl[0].clone());
                        } else {
                            multi_words.push(wl.clone());
                        }
                    }
                    let single_prefixes = build_prefix_free(singles);
                    out.terms.push(TermClause {
                        negated,
                        wilds,
                        words: word_lists,
                        single_prefixes,
                        multi_words,
                    });
                }
                DescFilter::Language(op, codes) => {
                    let allowed: HashSet<String> =
                        codes.iter().map(|c| c.to_ascii_lowercase()).collect();
                    out.language_filters.push((*op == EqOp::Ne, allowed));
                }
                DescFilter::TypeId(op, ids) => {
                    // Only item_use codes that actually exist in this edition can match `u.code`.
                    // Filtering against the tiny `item_use` table avoids resolving/binding up to
                    // 370k concept codes when `ids` is a broad hierarchy like `<< 138875005`.
                    let target_set = ev.id_set(ids)?;
                    let mut use_stmt = ed
                        .db
                        .prepare_cached("SELECT DISTINCT code FROM item_use")
                        .map_err(err)?;
                    let use_codes: Vec<String> = use_stmt
                        .query_map([], |r| r.get::<_, String>(0))
                        .map_err(err)?
                        .collect::<rusqlite::Result<Vec<_>>>()
                        .map_err(err)?;
                    let mut matched_codes = Vec::new();
                    for code in use_codes {
                        if let Some(id) = ed.id(&code)?
                            && target_set.contains(&id)
                        {
                            matched_codes.push(code);
                        }
                    }
                    let sql = format!(
                        "u.code {}IN rarray(?)",
                        if *op == EqOp::Ne { "NOT " } else { "" },
                    );
                    out.conditions
                        .push((sql, vec![SqlArg::Array(sql_array(matched_codes))]));
                }
                DescFilter::Dialect(op, dialects) => {
                    let cat = ed.catalog();
                    let mut entries: Vec<(Vec<i64>, Option<Vec<Id>>)> = Vec::new();
                    let mut seen_entries: HashSet<(Vec<i64>, Option<Vec<Id>>)> = HashSet::new();
                    for d in dialects {
                        let refsets: Set = match &d.target {
                            DialectTarget::Id(r) => ed.id(r)?.into_iter().collect(),
                            DialectTarget::Sub(s) => ev.set(&Expr::Sub((**s).clone()))?,
                            // (an alias the specification does not list selects nothing, as in
                            // FHIRsmith)
                            DialectTarget::Alias(a) => match ecl_compile::DIALECT_ALIASES
                                .iter()
                                .find(|(alias, _)| alias == a)
                            {
                                Some((_, r)) => ed.id(r)?.into_iter().collect(),
                                None => Set::new(),
                            },
                        };
                        let mut relations: Vec<i64> = refsets
                            .iter()
                            .filter_map(|r| cat.relations.get(&r).copied())
                            .collect();
                        if relations.is_empty() {
                            continue;
                        }
                        relations.sort_unstable();
                        relations.dedup();
                        let acc_ids = if let Some(acc) = &d.acceptability {
                            let mut ids = Vec::new();
                            for a in &acc.0 {
                                if let Some(id) = ed.id(a)? {
                                    ids.push(id);
                                }
                            }
                            ids.sort_unstable();
                            ids.dedup();
                            Some(ids)
                        } else {
                            None
                        };
                        let key = (relations, acc_ids);
                        if seen_entries.insert(key.clone()) {
                            entries.push(key);
                        }
                    }
                    let not = *op == EqOp::Ne;
                    if entries.is_empty() {
                        out.conditions
                            .push((if not { "1" } else { "0" }.to_owned(), vec![]));
                    } else if entries.len() <= MAX_SQL_DIALECTS {
                        let mut any = Vec::with_capacity(entries.len());
                        let mut args = Vec::new();
                        for (relations, acc_ids) in entries {
                            let mut cond =
                                "EXISTS(SELECT 1 FROM record r WHERE r.relation_id IN rarray(?) AND r.subject_id=d.id AND r.active=1".to_owned();
                            args.push(SqlArg::Array(sql_array(relations)));
                            if let Some(ids) = acc_ids {
                                cond.push_str(" AND r.target_id IN rarray(?)");
                                args.push(SqlArg::Array(sql_array(ids)));
                            }
                            cond.push(')');
                            any.push(cond);
                        }
                        let sql = format!("({}) = {}", any.join(" OR "), if not { 0 } else { 1 });
                        out.conditions.push((sql, args));
                    } else {
                        let rust_entries = entries
                            .into_iter()
                            .map(|(rels, acc)| {
                                (rels, acc.map(|v| v.into_iter().collect::<HashSet<Id>>()))
                            })
                            .collect();
                        out.dialect_filters.push((not, rust_entries));
                    }
                }
                DescFilter::Active(a) => out.active = Some(*a),
                DescFilter::Id(op, ids) => {
                    let mut parsed: Vec<i64> =
                        ids.iter().filter_map(|s| s.parse::<i64>().ok()).collect();
                    parsed.sort_unstable();
                    parsed.dedup();
                    let sql = format!(
                        "d.external_id {}IN rarray(?)",
                        if *op == EqOp::Ne { "NOT " } else { "" },
                    );
                    out.conditions
                        .push((sql, vec![SqlArg::Array(sql_array(parsed))]));
                }
                DescFilter::Module(op, ids) => {
                    let Some((pid, _)) = ed.props.get("descModuleId") else {
                        return Err(unsupported_description(f));
                    };
                    let not = *op == EqOp::Ne;
                    let is_wildcard = matches!(
                        ids,
                        IdSet::Sub(s)
                            if s.op.is_none()
                                && s.filters.is_empty()
                                && s.history.is_none()
                                && matches!(s.focus, Focus::Wildcard)
                    );
                    if is_wildcard {
                        out.conditions
                            .push((if not { "0" } else { "1" }.to_owned(), vec![]));
                    } else {
                        let targets = ev.id_set(ids)?;
                        if targets.is_empty() {
                            out.conditions
                                .push((if not { "1" } else { "0" }.to_owned(), vec![]));
                        } else if targets.len() <= 500 {
                            let sql = format!(
                                "EXISTS(SELECT 1 FROM link lm WHERE lm.subject_id=d.id AND lm.property_id=? AND lm.active=1 AND lm.target_id IN rarray(?)) = {}",
                                if not { 0 } else { 1 }
                            );
                            out.conditions.push((
                                sql,
                                vec![
                                    SqlArg::Value(Sql::Integer(*pid)),
                                    SqlArg::Array(sql_array(targets.iter())),
                                ],
                            ));
                        } else {
                            out.module_filters.push((*pid, not, targets));
                        }
                    }
                }
                DescFilter::EffectiveTime(op, times) => {
                    let Some((pid, _)) = ed.props.get("descEffectiveTime") else {
                        return Err(unsupported_description(f));
                    };
                    let mut uniq: Vec<String> = times.clone();
                    uniq.sort_unstable();
                    uniq.dedup();
                    match op {
                        CmpOp::Eq | CmpOp::Ne => {
                            let sql = format!(
                                "EXISTS(SELECT 1 FROM literal lt WHERE lt.subject_id=d.id AND lt.property_id=? AND lt.active=1 AND replace(lt.value,'-','') IN rarray(?)) = {}",
                                if *op == CmpOp::Ne { 0 } else { 1 }
                            );
                            out.conditions.push((
                                sql,
                                vec![
                                    SqlArg::Value(Sql::Integer(*pid)),
                                    SqlArg::Array(sql_array(uniq)),
                                ],
                            ));
                        }
                        CmpOp::Gt | CmpOp::Ge => {
                            if let Some(bound) = uniq.first().cloned() {
                                let sql = format!(
                                    "EXISTS(SELECT 1 FROM literal lt WHERE lt.subject_id=d.id AND lt.property_id=? AND lt.active=1 AND replace(lt.value,'-','') {} ?) = 1",
                                    op.text()
                                );
                                out.conditions.push((
                                    sql,
                                    vec![
                                        SqlArg::Value(Sql::Integer(*pid)),
                                        SqlArg::Value(Sql::Text(bound)),
                                    ],
                                ));
                            } else {
                                out.conditions.push(("0".to_owned(), vec![]));
                            }
                        }
                        CmpOp::Lt | CmpOp::Le => {
                            if let Some(bound) = uniq.last().cloned() {
                                let sql = format!(
                                    "EXISTS(SELECT 1 FROM literal lt WHERE lt.subject_id=d.id AND lt.property_id=? AND lt.active=1 AND replace(lt.value,'-','') {} ?) = 1",
                                    op.text()
                                );
                                out.conditions.push((
                                    sql,
                                    vec![
                                        SqlArg::Value(Sql::Integer(*pid)),
                                        SqlArg::Value(Sql::Text(bound)),
                                    ],
                                ));
                            } else {
                                out.conditions.push(("0".to_owned(), vec![]));
                            }
                        }
                    }
                }
            }
        }
        Ok(out)
    }

    /// The concepts among `within` (all when None) with a description the block accepts.
    pub(super) fn select(&self, ed: &Edition, within: Option<&Set>) -> Result<Set> {
        self.select_by(ed, within, true)
    }

    /// `narrowed`: the descriptions read are those the trigram index finds for the term
    /// filters (`term_index_query`), which selects the same concepts as reading all.
    fn select_by(&self, ed: &Edition, within: Option<&Set>, narrowed: bool) -> Result<Set> {
        if within.is_some_and(Set::is_empty) {
            return Ok(Set::new());
        }
        // the served system's designations (definitions only with a use)
        let mut query = ed.sql_owned("SELECT c.id,d.text,d.id,d.language FROM item d JOIN concept c ON c.id=d.concept_id LEFT JOIN item_use u USING(use_id) WHERE d.cs_id={cs} AND (d.kind=0 OR d.use_id IS NOT NULL)".to_owned());
        let mut args: Vec<SqlArg> = vec![];
        match self.active {
            None => query.push_str(" AND d.active=1"),
            Some(a) => query.push_str(if a {
                " AND d.active=1"
            } else {
                " AND d.active=0"
            }),
        }
        for (sql, a) in &self.conditions {
            query.push_str(" AND ");
            query.push_str(sql);
            args.extend(a.iter().cloned());
        }
        // (the trigram index, unless the candidates are few: then their descriptions are read)
        // (the trigram index, unless the candidates are fewer than the descriptions it finds:
        // then the candidates' descriptions are read)
        let mut needles = self.term_index_query().filter(|_| narrowed);
        if let (Some(n), Some(w)) = (&needles, within)
            && w.len() <= 20_000
        {
            let found: i64 = ed
                .db
                .prepare_cached("SELECT count(*) FROM (SELECT 1 FROM ix_text_item WHERE ix_text_item MATCH ?1 LIMIT ?2)")
                .map_err(err)?
                .query_row(params![n, (w.len() * 4) as i64], |r| r.get(0))
                .map_err(err)?;
            if found as usize >= w.len() * 4 {
                needles = None;
            }
        }
        // the descriptions the index finds are few: their concepts are tested against the
        // candidates as they are read
        let tested = needles.is_some() && within.is_some();
        let mut ids = None;
        if let Some(needles) = needles {
            query.push_str(
                " AND d.id IN (SELECT rowid FROM ix_text_item WHERE ix_text_item MATCH ?)",
            );
            args.push(SqlArg::Value(Sql::Text(needles)));
        } else if let Some(set) = within {
            query.push_str(" AND c.id IN rarray(?)");
            ids = Some(sql_array(set.iter()));
        }
        let mut stmt = ed.db.prepare(&query).map_err(err)?;
        let mut rows = stmt
            .query(with_sql_args(&args, ids.as_ref()))
            .map_err(err)?;
        // (in description order: the set is built once all are read)
        let mut out = Vec::new();
        let mut seen_rows = 0usize;
        while let Some(r) = rows.next().map_err(err)? {
            if seen_rows & 1023 == 0 {
                ed.check_control()?;
            }
            seen_rows += 1;
            let id: Id = r.get(0).map_err(err)?;
            if tested && !within.is_some_and(|w| w.contains(&id)) {
                continue;
            }
            if !self.language_filters.is_empty() {
                let lang = r
                    .get_ref(3)
                    .map_err(err)?
                    .as_str_or_null()
                    .map_err(EditionError::storage)?;
                let Some(lang) = lang else {
                    continue;
                };
                if !self
                    .language_filters
                    .iter()
                    .all(|(not, allowed)| language_matches(lang, allowed) != *not)
                {
                    continue;
                }
            }
            if !self.terms.is_empty() {
                let term: String = r.get(1).map_err(err)?;
                let words = std::cell::OnceCell::new();
                let term_words = || {
                    words.get_or_init(|| {
                        if term.is_ascii() {
                            ascii_lower_words(&term)
                        } else {
                            crate::indexed::tokens(&term)
                        }
                    })
                };
                if !self.terms.iter().all(|clause| {
                    let matched = clause.wilds.as_ref().is_some_and(|re| re.is_match(&term))
                        || (!clause.single_prefixes.is_empty()
                            && term_words()
                                .iter()
                                .any(|w| matches_prefix_free(&clause.single_prefixes, w)))
                        || clause.multi_words.iter().any(|c_words| {
                            if term.is_ascii() && clause.multi_words.len() <= 8 {
                                ascii_words_start_with(&term, c_words)
                            } else {
                                let tw = term_words();
                                c_words.iter().all(|n| tw.iter().any(|w| w.starts_with(n)))
                            }
                        });
                    matched != clause.negated
                }) {
                    continue;
                }
            }
            if !self.module_filters.is_empty() {
                let item_id: i64 = r.get(2).map_err(err)?;
                let mut ok = true;
                for (pid, not, targets) in &self.module_filters {
                    let mut mstmt = ed
                        .db
                        .prepare_cached(
                            "SELECT target_id FROM link WHERE subject_id=?1 AND property_id=?2 AND active=1",
                        )
                        .map_err(err)?;
                    let mut mrows = mstmt.query(params![item_id, pid]).map_err(err)?;
                    let mut matched = false;
                    while let Some(mr) = mrows.next().map_err(err)? {
                        let tid: Id = mr.get(0).map_err(err)?;
                        if targets.contains(&tid) {
                            matched = true;
                            break;
                        }
                    }
                    if matched == *not {
                        ok = false;
                        break;
                    }
                }
                if !ok {
                    continue;
                }
            }
            if !self.dialect_filters.is_empty() {
                let item_id: i64 = r.get(2).map_err(err)?;
                let mut dstmt = ed
                    .db
                    .prepare_cached(
                        "SELECT relation_id,target_id FROM record WHERE subject_id=?1 AND active=1",
                    )
                    .map_err(err)?;
                let mut drows = dstmt.query(params![item_id]).map_err(err)?;
                let mut recs: Vec<(i64, Option<Id>)> = Vec::new();
                while let Some(dr) = drows.next().map_err(err)? {
                    recs.push((dr.get(0).map_err(err)?, dr.get(1).map_err(err)?));
                }
                let ok = self.dialect_filters.iter().all(|(not, entries)| {
                    let matched = entries.iter().any(|(rels, acc)| {
                        recs.iter().any(|(rid, tid)| {
                            rels.binary_search(rid).is_ok()
                                && acc
                                    .as_ref()
                                    .is_none_or(|a| tid.is_some_and(|t| a.contains(&t)))
                        })
                    });
                    matched != *not
                });
                if !ok {
                    continue;
                }
            }
            out.push(id);
        }
        Ok(out.into_iter().collect())
    }

    /// A query of the descriptions' trigram index (`ix_text_item`, ASCII case folded) that
    /// finds every description the term filters can accept, or `None`. It only narrows:
    /// each description it finds is still matched. A term matches a needle when some word
    /// of it, lowercased, begins with the needle; for a needle of ASCII letters and digits
    /// the term then holds the needle as text, ASCII case aside, but for a last `i`, which
    /// U+0130 lowercases to (followed by U+0307) and the index does not fold to, and for
    /// `k`, which the Kelvin sign lowercases to and the index folds to. So each such needle
    /// without a last `i` is asked for when three or more characters are left: a term
    /// filter (`=`) accepts a description having every needle of some choice.
    fn term_index_query(&self) -> Option<String> {
        let mut fields = vec![];
        let mut total_terms = 0usize;
        for clause in &self.terms {
            if clause.negated || clause.wilds.is_some() || clause.words.is_empty() {
                return None;
            }
            let mut alternatives = vec![];
            for c_words in &clause.words {
                let needles: Vec<String> = c_words
                    .iter()
                    .filter(|n| n.bytes().all(|b| b.is_ascii_alphanumeric()))
                    .map(|n| n.strip_suffix('i').map_or(n.clone(), str::to_owned))
                    .filter(|n| n.len() >= 3)
                    .map(|n| format!("\"{n}\""))
                    .collect();
                if needles.is_empty() {
                    return None;
                }
                total_terms += needles.len();
                if total_terms > MAX_FTS_TERMS {
                    return None;
                }
                alternatives.push(format!("({})", needles.join(" AND ")));
            }
            fields.push(format!("({})", alternatives.join(" OR ")));
        }
        (!fields.is_empty()).then(|| fields.join(" AND "))
    }
}

/// For an ASCII term, whether each needle (a word of `tokens`, lowercase) begins some word
/// of `tokens(term)`, without building the words: for ASCII text `tokens` splits at bytes
/// that are not ASCII letters or digits and lowercases ASCII, and no ASCII word begins with
/// a needle that is not ASCII.
fn ascii_words_start_with(term: &str, needles: &[String]) -> bool {
    needles.iter().all(|n| {
        let n = n.as_bytes();
        term.as_bytes()
            .split(|b| !b.is_ascii_alphanumeric())
            .any(|w| w.len() >= n.len() && w[..n.len()].eq_ignore_ascii_case(n))
    })
}

/// The concepts among `within` (all when None) whose effectiveTime compares to `time`
/// (YYYYMMDD) by `op` (`=`, `<`, `<=`, `>`, `>=`).
pub(super) fn effective_time(
    ed: &Edition,
    op: &str,
    time: &str,
    within: Option<&Set>,
) -> Result<Set> {
    let Some((pid, _)) = ed.props.get("effectiveTime") else {
        return Ok(Set::new());
    };
    if within.is_some_and(|w| w.is_empty()) {
        return Ok(Set::new());
    }
    // Fast path: read the precomputed value postings in `ix_set` (typically ~80-350 distinct
    // dates in a SNOMED CT edition) instead of scanning every concept with a correlated
    // `literal` subquery. Skip for tiny candidate sets where direct PK seeks on `literal` are
    // cheaper than decoding all date bitmaps.
    let use_ix = within.is_none_or(|w| w.len() > 256)
        && ed.catalog().by_id.get(pid).is_some_and(|p| {
            p.shape == crate::edition::format1::Shape::Literal
                && p.subject_kind.as_deref() != Some("item")
        })
        && ed
            .db
            .prepare_cached(
                "SELECT EXISTS(SELECT 1 FROM ix_set WHERE kind=5 AND property_id=?1 AND value_kind=2)",
            )
            .map_err(err)?
            .query_row([pid], |r| r.get::<_, bool>(0))
            .map_err(err)?;
    if use_ix {
        let mut stmt = ed
            .db
            .prepare_cached(
                "SELECT cast(value AS text),data FROM ix_set WHERE kind=5 AND property_id=?1 AND value_kind=2",
            )
            .map_err(err)?;
        let mut rows = stmt.query([pid]).map_err(err)?;
        let mut out = Set::new();
        while let Some(row) = rows.next().map_err(err)? {
            ed.check_control()?;
            let raw = row
                .get_ref(0)
                .map_err(err)?
                .as_str()
                .map_err(EditionError::storage)?;
            let matched = if raw.contains('-') {
                let stripped = raw.replace('-', "");
                compare_text(&stripped, op, time)
            } else {
                compare_text(raw, op, time)
            };
            if matched {
                let blob = row
                    .get_ref(1)
                    .map_err(err)?
                    .as_blob()
                    .map_err(EditionError::storage)?;
                absorb(
                    &mut out,
                    Set::decode_bounded(blob, ed.total as Id).map_err(EditionError::storage)?,
                );
            }
        }
        return Ok(match within {
            Some(w) => &out & w,
            None => out,
        });
    }
    if let Some(w) = within {
        let sql = format!(
            "SELECT DISTINCT l.subject_id FROM rarray(?1) j CROSS JOIN literal l ON l.subject_id=j.value WHERE l.property_id=+?2 AND l.active=1 AND replace(l.value,'-','') {op} ?3"
        );
        let mut stmt = ed.db.prepare_cached(&sql).map_err(err)?;
        let rows = stmt
            .query_map((sql_array(w.iter()), pid, time), |r| r.get::<_, Id>(0))
            .map_err(err)?;
        return rows.collect::<rusqlite::Result<Set>>().map_err(err);
    }
    let sql = format!(
        "SELECT c.id FROM concept c WHERE EXISTS(SELECT 1 FROM literal l WHERE l.subject_id=c.id AND l.property_id=+? AND l.active=1 AND replace(l.value,'-','') {op} ?)"
    );
    let args = vec![Sql::Integer(*pid), Sql::Text(time.to_owned())];
    let mut stmt = ed.db.prepare_cached(&sql).map_err(err)?;
    let rows = stmt
        .query_map(with_ids(&args, None), |r| r.get::<_, Id>(0))
        .map_err(err)?;
    rows.collect::<rusqlite::Result<Set>>().map_err(err)
}

fn unsupported_description(f: &DescFilter) -> EditionError {
    let field = if matches!(f, DescFilter::Module(..)) {
        "moduleId"
    } else {
        "effectiveTime"
    };
    EditionError::Unsupported(format!(
        "Unsupported ECL description filter {field}: the edition files hold no description {}",
        if field == "moduleId" {
            "modules"
        } else {
            "effective times"
        }
    ))
}

/// Whether an expression names only what the edition has, in the order it is written: its
/// concepts (focus, attribute names and values, reference sets of concepts), alternate
/// identifiers, and no description module or effective time (the files hold neither).
pub(super) fn check_expr(ed: &Edition, e: &Expr) -> Result<()> {
    fn concept(ed: &Edition, code: &str) -> Result<()> {
        if is_sctid(code) && ed.id(code)?.is_none() {
            return Err(EditionError::Unsupported(format!(
                "The SNOMED CT Concept {code} is not known"
            )));
        }
        Ok(())
    }
    fn refset(ed: &Edition, code: &str) -> Result<()> {
        concept(ed, code)?;
        // a language reference set: its members are descriptions (as upstream reports it)
        if let Some(id) = ed.id(code)?
            && ed.catalog().language.iter().any(|(_, c)| *c == id)
        {
            return Err(EditionError::Unsupported(format!(
                "Unsupported ECL: {}",
                crate::edition::description_members(code, "^")
            )));
        }
        Ok(())
    }
    fn focus(ed: &Edition, f: &Focus) -> Result<()> {
        match f {
            Focus::Concept(c) => concept(ed, c),
            Focus::Wildcard => Ok(()),
            Focus::Alt(a) => alternate(ed, &format!("{}#{}", a.scheme, a.code)).map(|_| ()),
            Focus::Nested(e) => expr(ed, e),
            Focus::MemberOf {
                target, filters, ..
            } => {
                match &**target {
                    Focus::Concept(c) => refset(ed, c)?,
                    other => focus(ed, other)?,
                }
                let target_rel = if let Focus::Concept(c) = &**target {
                    ed.id(c)?
                        .and_then(|id| ed.catalog().relations.get(&id))
                        .and_then(|r| ed.catalog().by_id.get(r))
                        .map(|rel| (c.as_str(), rel))
                } else {
                    None
                };
                for f in filters.iter().flatten() {
                    if let MemberFilter::Field(name, _) = f
                        && !name.eq_ignore_ascii_case("referencedComponentId")
                        && let Some((code, rel)) = target_rel
                        && !rel.fields.iter().any(|x| x.name.eq_ignore_ascii_case(name))
                    {
                        return Err(EditionError::Unsupported(format!(
                            "Unsupported ECL: Reference set {code} has no field named {name}"
                        )));
                    }
                    match f {
                        MemberFilter::Module(_, IdSet::Sub(s)) => sub(ed, s)?,
                        MemberFilter::Field(_, FieldComparison::Expr(_, s)) => sub(ed, s)?,
                        _ => {}
                    }
                }
                Ok(())
            }
        }
    }
    fn sub(ed: &Edition, s: &Sub) -> Result<()> {
        focus(ed, &s.focus)?;
        for b in &s.filters {
            match b {
                FilterBlock::Description(d) => {
                    for f in d {
                        match f {
                            DescFilter::Module(_, ids) => {
                                if !ed.props.contains_key("descModuleId") {
                                    return Err(unsupported_description(f));
                                }
                                match ids {
                                    IdSet::Sub(s) => sub(ed, s)?,
                                    IdSet::Ids(v) => {
                                        for c in v {
                                            concept(ed, c)?;
                                        }
                                    }
                                }
                            }
                            DescFilter::EffectiveTime(..) => {
                                if !ed.props.contains_key("descEffectiveTime") {
                                    return Err(unsupported_description(f));
                                }
                            }
                            DescFilter::TypeId(_, IdSet::Sub(s)) => sub(ed, s)?,
                            DescFilter::Dialect(_, ds) => {
                                for d in ds {
                                    if let DialectTarget::Sub(s) = &d.target {
                                        sub(ed, s)?;
                                    }
                                }
                            }
                            _ => {}
                        }
                    }
                }
                FilterBlock::Concept(c) => {
                    for f in c {
                        if let ConceptFilter::Module(_, IdSet::Sub(s))
                        | ConceptFilter::DefinitionStatusId(_, IdSet::Sub(s)) = f
                        {
                            sub(ed, s)?;
                        }
                    }
                }
            }
        }
        if let Some(History::Subset(e)) = &s.history {
            expr(ed, e)?;
        }
        Ok(())
    }
    fn refinement(ed: &Edition, r: &Refinement) -> Result<()> {
        match r {
            Refinement::Attr(a) => {
                sub(ed, &a.name)?;
                if let ecl_compile::ast::Comparison::Expr(_, v) = &a.cmp {
                    sub(ed, v)?;
                }
                Ok(())
            }
            Refinement::Group(_, r) => refinement(ed, r),
            Refinement::And(v) | Refinement::Or(v) => v.iter().try_for_each(|r| refinement(ed, r)),
        }
    }
    fn expr(ed: &Edition, e: &Expr) -> Result<()> {
        match e {
            Expr::Sub(s) => sub(ed, s),
            Expr::Refined(s, r) => {
                sub(ed, s)?;
                refinement(ed, r)
            }
            Expr::And(v) | Expr::Or(v) => v.iter().try_for_each(|e| expr(ed, e)),
            Expr::Minus(a, b) => {
                expr(ed, a)?;
                expr(ed, b)
            }
            Expr::Dotted(s, names) => {
                sub(ed, s)?;
                names.iter().try_for_each(|n| sub(ed, n))
            }
        }
    }
    expr(ed, e)
}

fn compare_text(a: &str, op: &str, b: &str) -> bool {
    match op {
        "=" => a == b,
        "!=" => a != b,
        "<" => a < b,
        "<=" => a <= b,
        ">" => a > b,
        ">=" => a >= b,
        _ => false,
    }
}
fn compare_number(a: f64, op: &str, b: f64) -> bool {
    match op {
        "=" => a == b,
        "!=" => a != b,
        "<" => a < b,
        "<=" => a <= b,
        ">" => a > b,
        ">=" => a >= b,
        _ => false,
    }
}

/// Pre-resolved location of a refset field within a `record` row.
#[derive(Clone, Copy)]
enum FieldSlot {
    Subject,
    Target { is_component: bool },
    Json { idx: usize, is_component: bool },
    Missing,
}

impl FieldSlot {
    fn json_idx(self) -> Option<usize> {
        match self {
            FieldSlot::Json { idx, .. } => Some(idx),
            _ => None,
        }
    }
    fn needs_fields_json(self) -> bool {
        matches!(self, FieldSlot::Json { .. } | FieldSlot::Target { .. })
    }
}

/// A single raw field value extracted from a `record` row without heap allocation.
#[derive(Clone, Copy)]
enum RawField<'a> {
    Int(i64),
    Json(&'a str),
}

impl<'a> RawField<'a> {
    #[inline]
    fn as_node_id(self) -> Option<Id> {
        match self {
            Self::Int(n) => u32::try_from(n).ok(),
            Self::Json(tok) => {
                if tok.as_bytes().first().is_some_and(u8::is_ascii_digit) {
                    tok.parse::<Id>().ok()
                } else {
                    None
                }
            }
        }
    }

    #[inline]
    fn as_json_i64(self) -> Option<i64> {
        match self {
            Self::Int(n) => Some(n),
            Self::Json(tok) => {
                let first = *tok.as_bytes().first()?;
                if first.is_ascii_digit() || first == b'-' {
                    tok.parse::<i64>().ok()
                } else {
                    None
                }
            }
        }
    }

    fn as_cow_text(self) -> std::borrow::Cow<'a, str> {
        use std::borrow::Cow;
        match self {
            Self::Int(n) => Cow::Owned(n.to_string()),
            Self::Json("null") => Cow::Borrowed(""),
            Self::Json(tok) if tok.len() >= 2 && tok.starts_with('"') && tok.ends_with('"') => {
                let inner = &tok[1..tok.len() - 1];
                if !inner.as_bytes().contains(&b'\\') {
                    Cow::Borrowed(inner)
                } else {
                    Cow::Owned(serde_json::from_str::<String>(tok).unwrap_or_default())
                }
            }
            Self::Json(tok) => Cow::Borrowed(tok),
        }
    }
}

/// Scans top-level element byte spans `(start, end)` of a JSON array into `out` without
/// allocating per row or borrowing `raw` across loop iterations.
/// When `stop_after` is `Some(n)`, scanning stops once `n` elements have been pushed.
fn scan_json_array_slots(
    raw: &str,
    stop_after: Option<usize>,
    out: &mut Vec<(usize, usize)>,
) -> Result<()> {
    out.clear();
    let bytes = raw.as_bytes();
    let mut i = 0;
    while i < bytes.len() && bytes[i].is_ascii_whitespace() {
        i += 1;
    }
    if bytes.get(i) != Some(&b'[') {
        return Err(EditionError::Storage(format!(
            "expected JSON array in record.fields: {raw}"
        )));
    }
    i += 1;
    while i < bytes.len() && bytes[i].is_ascii_whitespace() {
        i += 1;
    }
    if bytes.get(i) == Some(&b']') {
        return Ok(());
    }
    loop {
        if let Some(limit) = stop_after
            && out.len() >= limit
        {
            return Ok(());
        }
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        let start = i;
        if i >= bytes.len() {
            return Err(EditionError::storage(
                "unterminated JSON array in record.fields",
            ));
        }
        let mut depth = 0usize;
        let mut in_str = false;
        while i < bytes.len() {
            let b = bytes[i];
            if in_str {
                if b == b'\\' {
                    i += 2;
                    continue;
                }
                if b == b'"' {
                    in_str = false;
                }
                i += 1;
                continue;
            }
            match b {
                b'"' => in_str = true,
                b'[' | b'{' => depth += 1,
                b']' | b'}' => {
                    if depth == 0 {
                        break;
                    }
                    depth -= 1;
                }
                b',' if depth == 0 => break,
                _ => {}
            }
            i += 1;
        }
        let mut end = i;
        while end > start && bytes[end - 1].is_ascii_whitespace() {
            end -= 1;
        }
        out.push((start, end));
        match bytes.get(i) {
            Some(&b',') => i += 1,
            Some(&b']') => return Ok(()),
            _ => {
                return Err(EditionError::storage(
                    "unterminated JSON array in record.fields",
                ));
            }
        }
    }
}

/// One member filter conjunct, prepared.
enum MemberTest {
    Module(bool, Set),
    Time(String, Vec<i64>),
    Active(bool),
    Concept(String, bool, Set),
    Number(String, String, f64),
    Strings(String, bool, StringTests),
    Boolean(String, bool, bool),
    FieldTime(String, String, Vec<i64>),
}

/// A `MemberTest` compiled against a specific refset's field layout.
enum CompiledMemberTest<'a> {
    Module(FieldSlot, bool, &'a Set),
    Time(FieldSlot, &'a str, &'a [i64]),
    Active(bool),
    Concept(FieldSlot, bool, &'a Set),
    Number(FieldSlot, &'a str, f64),
    Strings(FieldSlot, bool, bool, &'a StringTests),
    Boolean(FieldSlot, bool, bool),
    FieldTime(FieldSlot, &'a str, &'a [i64]),
}

#[inline]
fn read_slot<'a>(
    slot: FieldSlot,
    subject: Id,
    target: Option<i64>,
    has_target: bool,
    raw: &'a str,
    elems: &[(usize, usize)],
) -> Option<RawField<'a>> {
    match slot {
        FieldSlot::Subject => Some(RawField::Int(i64::from(subject))),
        FieldSlot::Target { .. } => match target {
            Some(t) => Some(RawField::Int(t)),
            None => elems.last().map(|&(s, e)| RawField::Json(&raw[s..e])),
        },
        FieldSlot::Json { idx, .. } => {
            let non_target_len = if target.is_none() && has_target {
                elems.len().saturating_sub(1)
            } else {
                elems.len()
            };
            if idx < non_target_len {
                let (s, e) = elems[idx];
                Some(RawField::Json(&raw[s..e]))
            } else {
                Some(RawField::Json("null"))
            }
        }
        FieldSlot::Missing => None,
    }
}

impl CompiledMemberTest<'_> {
    #[inline]
    #[allow(clippy::too_many_arguments)]
    fn holds(
        &self,
        ed: &Edition,
        subject: Id,
        target: Option<i64>,
        active: bool,
        has_target: bool,
        raw: &str,
        elems: &[(usize, usize)],
    ) -> bool {
        match self {
            Self::Active(a) => active == *a,
            Self::Module(slot, not, set) | Self::Concept(slot, not, set) => {
                let m = read_slot(*slot, subject, target, has_target, raw, elems)
                    .and_then(RawField::as_node_id);
                m.is_some_and(|m| set.contains(&m)) != *not
            }
            Self::Time(slot, op, times) => {
                let t = read_slot(*slot, subject, target, has_target, raw, elems)
                    .and_then(RawField::as_json_i64);
                times_hold(t, op, times)
            }
            Self::Number(slot, op, n) => read_slot(*slot, subject, target, has_target, raw, elems)
                .and_then(|v| v.as_cow_text().parse::<f64>().ok())
                .is_some_and(|v| compare_number(v, op, *n)),
            Self::Strings(slot, is_component, not, tests) => {
                let Some(val) = read_slot(*slot, subject, target, has_target, raw, elems) else {
                    return false;
                };
                if *is_component && let Some(n) = val.as_node_id() {
                    let code = ed
                        .node_codes(&[n])
                        .ok()
                        .and_then(|m| m.into_values().next())
                        .unwrap_or_default();
                    return tests.holds(&code) != *not;
                }
                let text = val.as_cow_text();
                tests.holds(&text) != *not
            }
            Self::Boolean(slot, not, b) => {
                read_slot(*slot, subject, target, has_target, raw, elems)
                    .map(|v| matches!(v.as_cow_text().as_ref(), "1" | "true"))
                    .is_some_and(|v| (v == *b) != *not)
            }
            Self::FieldTime(slot, op, times) => {
                let t = read_slot(*slot, subject, target, has_target, raw, elems)
                    .and_then(|v| v.as_cow_text().parse::<i64>().ok());
                times_hold(t, op, times)
            }
        }
    }
}

fn times_hold(t: Option<i64>, op: &str, times: &[i64]) -> bool {
    let Some(t) = t else { return false };
    if op == "!=" {
        return times.iter().all(|x| *x != t);
    }
    times.iter().any(|x| {
        if (0..100_000_000).contains(&t) && (0..100_000_000).contains(x) {
            match op {
                "=" => t == *x,
                "<" => t < *x,
                "<=" => t <= *x,
                ">" => t > *x,
                ">=" => t >= *x,
                _ => false,
            }
        } else {
            compare_text(&format!("{t:08}"), op, &format!("{x:08}"))
        }
    })
}

fn parse_times(v: &[String]) -> Vec<i64> {
    v.iter().filter_map(|t| t.parse().ok()).collect()
}

/// `^ [field] R {{ M ... }}`: the concepts of the reference set rows the member filters
/// accept (each row every block), or the concepts of the field selected.
pub(super) fn members(ev: &mut Eval, f: &Focus, within: Option<&Set>) -> Result<Set> {
    let ed = ev.ed;
    let cat = ed.catalog();
    let Focus::MemberOf {
        fields,
        target,
        filters,
    } = f
    else {
        return Err(EditionError::unsupported("Not a member of focus"));
    };
    if **target == Focus::Wildcard && fields.is_none() && filters.is_empty() {
        return ed.all_refset_members();
    }
    let refsets: Vec<Id> = match &**target {
        Focus::Wildcard => cat.relations.keys().copied().collect(),
        t => ev.operand(t)?.0.into_iter().collect(),
    };
    let mut tests = vec![];
    let mut active_given = false;
    let mut seen_filters: Vec<&MemberFilter> = vec![];
    for f in filters.iter().flatten() {
        if seen_filters.contains(&f) {
            continue;
        }
        seen_filters.push(f);
        tests.push(match f {
            MemberFilter::Module(op, ids) => MemberTest::Module(*op == EqOp::Ne, ev.id_set(ids)?),
            MemberFilter::EffectiveTime(op, times) => {
                MemberTest::Time(op.text().to_owned(), parse_times(times))
            }
            MemberFilter::Active(a) => {
                active_given = true;
                MemberTest::Active(*a)
            }
            MemberFilter::Field(name, cmp) => {
                let name = name.clone();
                match cmp {
                    FieldComparison::Expr(op, s) => {
                        MemberTest::Concept(name, *op == EqOp::Ne, ev.set(&Expr::Sub(s.clone()))?)
                    }
                    FieldComparison::Number(op, n) => MemberTest::Number(
                        name,
                        op.text().to_owned(),
                        n.parse::<f64>()
                            .ok()
                            .filter(|v| v.is_finite())
                            .ok_or_else(|| {
                                EditionError::unsupported("Invalid numeric ECL literal")
                            })?,
                    ),
                    FieldComparison::String(op, t) => {
                        MemberTest::Strings(name, *op == EqOp::Ne, string_tests(t, "i")?)
                    }
                    FieldComparison::Boolean(op, b) => {
                        MemberTest::Boolean(name, *op == EqOp::Ne, *b)
                    }
                    FieldComparison::Time(op, t) => {
                        MemberTest::FieldTime(name, op.text().to_owned(), parse_times(t))
                    }
                }
            }
        });
    }
    let field: Option<&str> = match fields {
        Some(FieldSelection::Names(n)) => n.first().map(String::as_str),
        _ => None,
    };
    let mut result = Set::new();
    // (rows come in record order: their concepts are added once all are read)
    let mut rows_held = Vec::new();
    let mut elems_buf: Vec<(usize, usize)> = Vec::with_capacity(16);
    for refset_id in refsets {
        ed.check_control()?;
        let Some(rel) = cat.relations.get(&refset_id).and_then(|r| cat.by_id.get(r)) else {
            continue;
        };
        if rel.role.as_deref() == Some("language") || rel.subject_kind.as_deref() == Some("item") {
            continue;
        }
        for test in &tests {
            let field_name = match test {
                MemberTest::Concept(n, ..)
                | MemberTest::Number(n, ..)
                | MemberTest::Strings(n, ..)
                | MemberTest::Boolean(n, ..)
                | MemberTest::FieldTime(n, ..) => Some(n.as_str()),
                _ => None,
            };
            if let Some(name) = field_name
                && !name.eq_ignore_ascii_case("referencedComponentId")
                && !rel.fields.iter().any(|x| x.name.eq_ignore_ascii_case(name))
            {
                let refset_code = ed
                    .node_codes(&[refset_id])?
                    .into_values()
                    .next()
                    .unwrap_or_else(|| refset_id.to_string());
                return Err(EditionError::Unsupported(format!(
                    "Unsupported ECL: Reference set {refset_code} has no field named {name}"
                )));
            }
        }
        let resolve_field = |name: &str, allow_subject: bool| -> FieldSlot {
            if allow_subject && name.eq_ignore_ascii_case("referencedComponentId") {
                return FieldSlot::Subject;
            }
            let mut json_idx = 0usize;
            for f in &rel.fields {
                let is_component = matches!(f.ty.as_str(), "c" | "n");
                if f.name.eq_ignore_ascii_case(name) {
                    return if f.target {
                        FieldSlot::Target { is_component }
                    } else {
                        FieldSlot::Json {
                            idx: json_idx,
                            is_component,
                        }
                    };
                }
                if !f.target {
                    json_idx += 1;
                }
            }
            FieldSlot::Missing
        };
        // the field selected, when it is not the referenced component: a concept field
        let selected_slot = match field {
            Some(f) if !f.eq_ignore_ascii_case("referencedComponentId") => {
                let def = rel
                    .fields
                    .iter()
                    .find(|x| x.name.eq_ignore_ascii_case(f))
                    .ok_or_else(|| {
                        EditionError::Unsupported(format!(
                            "Unsupported ECL field selection: the reference set {refset_id} has no field {f}"
                        ))
                    })?;
                if !matches!(def.ty.as_str(), "c" | "n") {
                    return Err(EditionError::Unsupported(format!(
                        "Unsupported ECL field selection: the field {f} holds values that are not concepts, which a value set cannot hold"
                    )));
                }
                Some(resolve_field(&def.name, false))
            }
            _ => None,
        };
        if within.is_some_and(|w| w.is_empty()) && selected_slot.is_none() {
            continue;
        }
        if tests.is_empty() && selected_slot.is_none() {
            absorb(&mut result, ed.refset_members(refset_id)?);
            continue;
        }
        let compiled: Vec<CompiledMemberTest<'_>> = tests
            .iter()
            .map(|t| match t {
                MemberTest::Module(not, set) => {
                    CompiledMemberTest::Module(resolve_field("moduleId", false), *not, set)
                }
                MemberTest::Time(op, times) => {
                    CompiledMemberTest::Time(resolve_field("effectiveTime", false), op, times)
                }
                MemberTest::Active(a) => CompiledMemberTest::Active(*a),
                MemberTest::Concept(name, not, set) => {
                    CompiledMemberTest::Concept(resolve_field(name, true), *not, set)
                }
                MemberTest::Number(name, op, n) => {
                    CompiledMemberTest::Number(resolve_field(name, false), op, *n)
                }
                MemberTest::Strings(name, not, stests) => {
                    let slot = resolve_field(name, false);
                    let is_comp = matches!(
                        slot,
                        FieldSlot::Target { is_component: true }
                            | FieldSlot::Json {
                                is_component: true,
                                ..
                            }
                    );
                    CompiledMemberTest::Strings(slot, is_comp, *not, stests)
                }
                MemberTest::Boolean(name, not, b) => {
                    CompiledMemberTest::Boolean(resolve_field(name, false), *not, *b)
                }
                MemberTest::FieldTime(name, op, times) => {
                    CompiledMemberTest::FieldTime(resolve_field(name, false), op, times)
                }
            })
            .collect();
        let mut max_json_idx: Option<usize> = selected_slot.and_then(FieldSlot::json_idx);
        let mut any_needs_fields = selected_slot.is_some_and(FieldSlot::needs_fields_json);
        for ct in &compiled {
            let slot = match ct {
                CompiledMemberTest::Active(_) => None,
                CompiledMemberTest::Module(s, ..)
                | CompiledMemberTest::Time(s, ..)
                | CompiledMemberTest::Concept(s, ..)
                | CompiledMemberTest::Number(s, ..)
                | CompiledMemberTest::Strings(s, ..)
                | CompiledMemberTest::Boolean(s, ..)
                | CompiledMemberTest::FieldTime(s, ..) => Some(*s),
            };
            if let Some(s) = slot {
                any_needs_fields |= s.needs_fields_json();
                if let Some(idx) = s.json_idx() {
                    max_json_idx = Some(max_json_idx.map_or(idx, |m| m.max(idx)));
                }
            }
        }
        // (rows about concepts: reference sets of descriptions are refused before this; only
        // the rows whose target column is a concept a `target = ...` test names, when there is
        // one: record.target_id)
        let target_name = rel.fields.iter().find(|f| f.target).map(|f| f.name.clone());
        let targets: Option<Vec<i64>> = tests.iter().find_map(|t| match t {
            MemberTest::Concept(name, false, set)
                if target_name
                    .as_deref()
                    .is_some_and(|n| n.eq_ignore_ascii_case(name))
                    && set.len() <= 1000 =>
            {
                Some(set.iter().map(i64::from).collect())
            }
            _ => None,
        });
        // Lossless SQL pre-filter for positive exact ASCII string tests on JSON string fields
        // (e.g. `mapTarget = "XU05D"` on 534k-row CTV3 refset): avoids crossing SQLite FFI for
        // non-matching rows; Rust still verifies the exact field slot on every returned row.
        let mut instr_needles: Vec<String> = Vec::new();
        let mut seen_needles: HashSet<String> = HashSet::new();
        for ct in &compiled {
            if instr_needles.len() >= 16 {
                break;
            }
            if let CompiledMemberTest::Strings(
                FieldSlot::Json {
                    is_component: false,
                    ..
                },
                false,
                false,
                stests,
            ) = ct
                && let Some(s) = stests.single_equal()
                && !s.is_empty()
                && s.bytes()
                    .all(|b| b.is_ascii_graphic() && b != b'"' && b != b'\\')
            {
                let needle = format!("\"{s}\"");
                if seen_needles.insert(needle.clone()) {
                    instr_needles.push(needle);
                }
            }
        }
        let drive_by_within =
            targets.is_none() && selected_slot.is_none() && within.is_some_and(|w| w.len() <= 2048);
        let mut sql = if drive_by_within {
            format!(
                "SELECT r.subject_id,r.target_id,r.active,r.fields FROM rarray(?3) j CROSS JOIN record r ON r.relation_id=?1 AND r.subject_id=j.value WHERE r.subject_id<=?2{}",
                if active_given { "" } else { " AND r.active=1" },
            )
        } else {
            format!(
                "SELECT subject_id,target_id,active,fields FROM record WHERE relation_id=?1 AND subject_id<=?2{}{}",
                if active_given { "" } else { " AND active=1" },
                if targets.is_some() {
                    " AND target_id IN rarray(?3)"
                } else {
                    ""
                }
            )
        };
        let fields_col = if drive_by_within {
            "r.fields"
        } else {
            "fields"
        };
        let base_param = if drive_by_within || targets.is_some() {
            4
        } else {
            3
        };
        for i in 0..instr_needles.len() {
            sql.push_str(&format!(
                " AND instr({fields_col}, ?{}) > 0",
                base_param + i
            ));
        }
        let mut stmt = ed.db.prepare_cached(&sql).map_err(err)?;
        let within_arr = drive_by_within.then(|| sql_array(within.unwrap().iter()));
        let target_arr = targets.as_ref().map(|t| sql_array(t.iter().copied()));
        let rel_id = rel.id;
        let max_subj = ed.total as i64;
        let mut bind: Vec<&dyn ToSql> = Vec::with_capacity(3 + instr_needles.len());
        bind.push(&rel_id);
        bind.push(&max_subj);
        if let Some(arr) = &within_arr {
            bind.push(arr);
        } else if let Some(arr) = &target_arr {
            bind.push(arr);
        }
        for needle in &instr_needles {
            bind.push(needle);
        }
        let mut rows = stmt.query(rusqlite::params_from_iter(bind)).map_err(err)?;
        let has_target = rel.fields.iter().any(|f| f.target);
        let subject_within = if selected_slot.is_none() && !drive_by_within {
            within
        } else {
            None
        };
        let mut seen_rows = 0usize;
        while let Some(r) = rows.next().map_err(err)? {
            seen_rows += 1;
            if seen_rows & 4095 == 0 {
                ed.check_control()?;
            }
            let subject: Id = r.get(0).map_err(err)?;
            if let Some(w) = subject_within
                && !w.contains(&subject)
            {
                continue;
            }
            let target: Option<i64> = r.get(1).map_err(err)?;
            let active: bool = r.get(2).map_err(err)?;
            let tail_in_json = target.is_none() && has_target;
            let need_json = any_needs_fields && (max_json_idx.is_some() || tail_in_json);
            elems_buf.clear();
            let raw = if need_json {
                r.get_ref(3)
                    .map_err(err)?
                    .as_str_or_null()
                    .map_err(EditionError::storage)?
                    .unwrap_or("")
            } else {
                ""
            };
            if need_json && !raw.is_empty() {
                let stop_after = if tail_in_json {
                    None
                } else {
                    max_json_idx.map(|m| m + 1)
                };
                scan_json_array_slots(raw, stop_after, &mut elems_buf)?;
            }
            if compiled
                .iter()
                .all(|t| t.holds(ed, subject, target, active, has_target, raw, &elems_buf))
            {
                match selected_slot {
                    None => rows_held.push(subject),
                    Some(slot) => {
                        if let Some(n) =
                            read_slot(slot, subject, target, has_target, raw, &elems_buf)
                                .and_then(RawField::as_node_id)
                            && n as usize <= ed.total
                        {
                            rows_held.push(n);
                        }
                    }
                }
            }
        }
    }
    result.extend(rows_held);
    Ok(result)
}

/// A history supplement: the concepts of `set`, with the inactive concepts the association
/// reference sets of the profile (or of the subset) associate with them.
pub(super) fn history(ev: &mut Eval, mut set: Set, h: &History) -> Result<Set> {
    let ed = ev.ed;
    let rs: Set = match h {
        History::Min | History::Mod => {
            let codes: &[&str] = if *h == History::Min {
                &["900000000000527005"]
            } else {
                &[
                    "900000000000527005",
                    "900000000000528000",
                    "900000000000526001",
                    "1186924009",
                ]
            };
            codes
                .iter()
                .map(|c| ed.id(c))
                .collect::<Result<Vec<_>>>()?
                .into_iter()
                .flatten()
                .collect()
        }
        History::Default | History::Max => ed.hierarchy("900000000000522004", false)?,
        History::Subset(e) => ev.set(e)?,
    };
    // association reference sets: their target column is targetComponentId
    let cat = ed.catalog();
    let relations: Vec<i64> = rs
        .iter()
        .filter_map(|r| cat.relations.get(&r))
        .filter(|r| {
            cat.by_id[*r]
                .fields
                .iter()
                .find(|f| f.name != "effectiveTime" && f.name != "moduleId")
                .is_some_and(|f| f.target && f.name == "targetComponentId")
        })
        .copied()
        .collect();
    let mut q = ed.db.prepare_cached("SELECT subject_id FROM record WHERE relation_id IN rarray(?1) AND active=1 AND subject_id<=?3 AND target_id IN rarray(?2)").map_err(err)?;
    let mut rows = q
        .query(params![
            sql_array(relations),
            sql_array(set.iter()),
            ed.total as i64
        ])
        .map_err(err)?;
    let mut found = Vec::new();
    while let Some(r) = rows.next().map_err(err)? {
        found.push(r.get(0).map_err(err)?);
    }
    set.extend(found);
    Ok(set)
}

#[cfg(test)]
mod term_tests {
    use super::super::*;
    use super::Descriptions;

    /// Term filters select the same concepts with the descriptions the trigram index finds
    /// as with every description.
    #[test]
    #[ignore = "requires pinned International SNOMED edition"]
    fn narrowed_term_filters_select_as_reading_every_description() {
        let dir = crate::edition::test_fixtures_dir();
        let ed = Edition::open(&dir.join("sct-intl-20250201-lo.db")).unwrap();
        let mut narrowed = 0;
        for query in [
            r#"< 404684003 {{ term = "heart attack" }}"#,
            r#"< 404684003 {{ term = "HEART att" }}"#,
            r#"< 404684003 {{ term = ("myocard" "infarct") }}"#,
            r#"< 404684003 {{ term = "meni", term = "disease" }}"#,
            r#"< 404684003 {{ term = "sjögren" }}"#,
            r#"< 404684003 {{ term = "sjo syndrome" }}"#,
            r#"<< 64572001 {{ term = "type 2", language = en }}"#,
            r#"< 404684003 {{ term = "fracture", active = false }}"#,
            r#"< 404684003 {{ term = "x-ray" }}"#,
            r#"< 404684003 {{ term = "1st" }}"#,
            r#"< 404684003 {{ term = wild:"heart*" }}"#,
            r#"< 404684003 {{ term != "heart" }}"#,
            r#"* {{ term = "Ménière" }}"#,
            r#"* {{ term = "meniere" }}"#,
            r#"* {{ term = "hepatiti" }}"#,
        ] {
            let tree = Tree::compile(query).unwrap();
            let mut ev = Eval::new(&ed, &tree);
            let Expr::Sub(sub) = ecl_compile::parse(query).unwrap() else {
                panic!("{query}")
            };
            let base = match (&sub.focus, sub.op) {
                (Focus::Wildcard, None) => None,
                _ => Some(
                    ev.set(&Expr::Sub(Sub {
                        filters: vec![],
                        ..sub.clone()
                    }))
                    .unwrap(),
                ),
            };
            let FilterBlock::Description(d) = &sub.filters[0] else {
                panic!("{query}")
            };
            let block = Descriptions::of(&mut ev, d).unwrap();
            narrowed += usize::from(block.term_index_query().is_some());
            assert_eq!(
                block.select_by(&ed, base.as_ref(), true).unwrap(),
                block.select_by(&ed, base.as_ref(), false).unwrap(),
                "{query}"
            );
        }
        // 10 of 15 queries narrow via FTS5: "x-ray" is a single hyphenated token matching
        // JS _eclTermMatcher (not split into ["x", "ray"]), so it is not sent to FTS5.
        assert_eq!(narrowed, 10);
    }

    /// The ASCII shortcut answers as matching the words of `tokens`.
    #[test]
    fn ascii_word_prefixes_match_token_prefixes() {
        let terms = [
            "Acute myocardial infarction (disorder)",
            "Heart attack",
            "heart-attack,  HEART ATTACK!",
            "Attack of heart",
            "Heartattack",
            "X-ray 3D_scan of the 2nd rib",
            "",
            "   ",
        ];
        let needles = [
            "heart attack",
            "HEART",
            "att hea",
            "3d",
            "2nd rib",
            "scan",
            "_scan",
            "x ray",
            "ç",
            "rib ö",
        ];
        for term in terms {
            let words = crate::indexed::tokens(term);
            for v in needles {
                let need = crate::indexed::tokens(v);
                let expected = need.iter().all(|n| words.iter().any(|w| w.starts_with(n)));
                assert_eq!(
                    super::ascii_words_start_with(term, &need),
                    expected,
                    "{term:?} {v:?}"
                );
            }
        }
    }

    #[test]
    fn description_module_and_effective_time_filters_select_when_present_and_refuse_when_absent() {
        let dir = tempfile::tempdir().unwrap();
        let make_db = |name: &str, with_desc_meta: bool| -> Edition {
            let path = dir.path().join(name);
            // Concepts:
            // 1: 100001 (Concept A)
            // 2: 100002 (Concept B)
            // 3: 900000000000207008 (Core module)
            // 4: 731000124108 (US module)
            let codes = ["100001", "100002", "900000000000207008", "731000124108"];
            let db = crate::edition::format1::test_file::create(
                &path,
                crate::edition::SCT,
                4,
                4,
                |id| codes[(id - 1) as usize].to_owned(),
                |id| Some(format!("Concept {}", codes[(id - 1) as usize])),
                &[("grammar", "\"snomed\"")],
            );
            db.execute(
                "INSERT INTO property(id,cs_id,code,shape,subsumption,refinable,by_target) VALUES(1,1,'116680003','link',1,1,1)",
                [],
            )
            .unwrap();
            db.execute(
                "INSERT INTO item_use(use_id,system,code,display,role) VALUES(1,'http://snomed.info/sct','900000000000013009','Synonym','synonym')",
                [],
            )
            .unwrap();
            // Item 5 belongs to concept 1 (100001), item 6 belongs to concept 2 (100002)
            db.execute(
                "INSERT INTO item VALUES(5,1,0,500001,1,'en',1,'Alpha term',1,1,0)",
                [],
            )
            .unwrap();
            db.execute(
                "INSERT INTO item VALUES(6,2,0,500002,1,'en',1,'Beta term',1,1,0)",
                [],
            )
            .unwrap();
            if with_desc_meta {
                // Appended after standard properties with subject_kind = 'item', filterable = 0, role = NULL
                db.execute(
                    "INSERT INTO property(id,cs_id,code,shape,subject_kind,refinable,by_target) \
                     VALUES(100,1,'descModuleId','link','item',0,0)",
                    [],
                )
                .unwrap();
                db.execute(
                    "INSERT INTO property(id,cs_id,code,shape,fhir_type,subject_kind,refinable) \
                     VALUES(101,1,'descEffectiveTime','literal','string','item',0)",
                    [],
                )
                .unwrap();
                // Item 5 -> Core module (3), effectiveTime 20230131
                // Item 6 -> US module (4), effectiveTime 20250901
                db.execute("INSERT INTO link VALUES(5,100,0,3,1,NULL)", [])
                    .unwrap();
                db.execute("INSERT INTO link VALUES(6,100,0,4,1,NULL)", [])
                    .unwrap();
                db.execute("INSERT INTO literal(subject_id,property_id,group_id,value,active) VALUES(5,101,0,'20230131',1)", [])
                    .unwrap();
                db.execute("INSERT INTO literal(subject_id,property_id,group_id,value,active) VALUES(6,101,0,'20250901',1)", [])
                    .unwrap();
            }
            drop(db);
            Edition::open(&path).unwrap()
        };

        // Positive case: properties present
        let ed_with = make_db("with_desc_meta.db", true);
        let mod_core = "* {{ D moduleId = 900000000000207008 }}";
        ed_with.check_ecl(mod_core).unwrap();
        assert_eq!(
            evaluate(&ed_with, mod_core).unwrap(),
            [1].into_iter().collect()
        );

        let mod_not_core = "* {{ D moduleId != 900000000000207008 }}";
        assert_eq!(
            evaluate(&ed_with, mod_not_core).unwrap(),
            [2].into_iter().collect()
        );

        let time_eq = "* {{ D effectiveTime = \"20250901\" }}";
        ed_with.check_ecl(time_eq).unwrap();
        assert_eq!(
            evaluate(&ed_with, time_eq).unwrap(),
            [2].into_iter().collect()
        );

        let time_lt = "* {{ D effectiveTime < \"20240101\" }}";
        assert_eq!(
            evaluate(&ed_with, time_lt).unwrap(),
            [1].into_iter().collect()
        );

        let time_ge = "* {{ D effectiveTime >= \"20230131\" }}";
        assert_eq!(
            evaluate(&ed_with, time_ge).unwrap(),
            [1, 2].into_iter().collect()
        );

        // Negative case: properties absent -> refused cleanly with Unsupported ECL
        let ed_without = make_db("without_desc_meta.db", false);
        let err_mod = ed_without.check_ecl(mod_core).unwrap_err();
        assert!(
            err_mod.starts_with("Unsupported ECL") && err_mod.contains("moduleId"),
            "unexpected error: {err_mod}"
        );
        let err_time = ed_without.check_ecl(time_eq).unwrap_err();
        assert!(
            err_time.starts_with("Unsupported ECL") && err_time.contains("effectiveTime"),
            "unexpected error: {err_time}"
        );
    }
}
