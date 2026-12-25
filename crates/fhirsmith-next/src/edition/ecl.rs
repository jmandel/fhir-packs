//! ECL over the persisted SNOMED hierarchy, relationships and reference sets.
//!
//! An expression is compiled by the standalone `ecl_compile` crate to a portable ValueSet
//! (includes and excludes of SNOMED CT with standard filters, combined through contained value
//! sets; docs/ecl.md), and that value set is what this module evaluates: the union of the includes,
//! less the excludes; an include the intersection of its concepts, filters and imported value
//! sets. The filters are the standard ones (`concept =`, `is-a`, `descendent-of`, `child-of`,
//! `generalizes`) and `constraint`, whose value is the smallest ECL the standard filters cannot
//! say; that is evaluated here (`fragment`), each sub-expression inside it again compiled and
//! evaluated as a value set. The same evaluation answers a `constraint` filter, an implicit
//! `?fhir_vs=ecl/` value set, an MRCM range and a compiled value set itself.
mod meta;
mod refine;
use super::{Edition, EditionError, Id, Result, Set, absorb, err, sql_array};
use ecl_compile::ast::{CmpOp, ConceptFilter, EqOp, Expr, FilterBlock, Focus, HierOp, IdSet, Sub};
use refine::Plan;
pub(super) use refine::{LinkCsrCell, Relation, relations_sql};
use rusqlite::params;
use serde_json::Value;
use std::collections::HashMap;

/// A compiled expression: the ValueSet and where its contained value sets are.
pub(super) struct Tree {
    vs: Value,
    contained: HashMap<String, usize>,
}

fn list<'a>(v: &'a Value, key: &str) -> &'a [Value] {
    v[key].as_array().map_or(&[], Vec::as_slice)
}
fn text<'a>(v: &'a Value, key: &str) -> &'a str {
    v[key].as_str().unwrap_or("")
}

fn compile_error(e: ecl_compile::Error) -> EditionError {
    match e.kind {
        ecl_compile::ErrorKind::Unsupported => {
            EditionError::Unsupported(format!("Unsupported ECL: {e}"))
        }
        _ => EditionError::Unsupported(e.to_string()),
    }
}

impl Tree {
    pub(super) fn compile(expression: &str) -> Result<Tree> {
        let vs = ecl_compile::compile(expression).map_err(compile_error)?;
        Ok(Self::of(vs))
    }
    fn of_ast(e: &Expr) -> Result<Tree> {
        Ok(Self::of(
            ecl_compile::compile_ast(e).map_err(compile_error)?,
        ))
    }
    /// A compiled value set (as `compile` makes, or one read back).
    pub(super) fn of(vs: Value) -> Tree {
        let contained = list(&vs, "contained")
            .iter()
            .enumerate()
            .filter_map(|(i, c)| c["id"].as_str().map(|id| (id.to_owned(), i)))
            .collect();
        Tree { vs, contained }
    }
    fn root(&self) -> &Value {
        &self.vs["compose"]
    }
    /// The compose of a contained value set, by `#id`.
    fn reference(&self, r: &str) -> Result<&Value> {
        let i = r
            .strip_prefix('#')
            .and_then(|id| self.contained.get(id))
            .ok_or_else(|| {
                EditionError::Unsupported(format!(
                    "The ECL value set has no contained value set {r}"
                ))
            })?;
        Ok(&self.vs["contained"][*i]["compose"])
    }
    /// Whether the value set is that one `constraint` filter (the compiler leaves it whole).
    fn is_constraint(&self, value: &str) -> bool {
        self.contained.is_empty()
            && self.root().get("exclude").is_none()
            && matches!(list(self.root(), "include"), [inc]
                if inc.get("concept").is_none() && inc.get("valueSet").is_none()
                && matches!(list(inc, "filter"), [f] if f["property"] == "constraint" && f["value"] == value))
    }
    /// The filters of an include, those that select concepts and those that narrow them.
    fn parts(inc: &Value) -> (Vec<&Value>, Vec<&Value>) {
        list(inc, "filter").iter().partition(|f| !narrows(f))
    }
}

/// Whether a filter narrows the concepts the rest of its include selects, rather than
/// selecting concepts itself: the `constraint` of a refinement, description or concept filter
/// on every concept (`* : ...`, `* {{ ... }}`, as the compiler writes them). It is evaluated
/// on what the rest selects, and it does not decide the order.
fn narrows(f: &Value) -> bool {
    f["property"] == "constraint"
        && f["value"]
            .as_str()
            .is_some_and(|v| v.starts_with("* :") || v.starts_with("* {{"))
}

fn is_sctid(s: &str) -> bool {
    !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit())
}

/// The evaluator's name for a constraint operator.
fn hierarchy_op(op: HierOp) -> &'static str {
    match op {
        HierOp::DescendantOf => "<",
        HierOp::DescendantOrSelfOf => "<<",
        HierOp::ChildOf => "<!",
        HierOp::ChildOrSelfOf => "<<!",
        HierOp::AncestorOf => ">",
        HierOp::AncestorOrSelfOf => ">>",
        HierOp::ParentOf => ">!",
        HierOp::ParentOrSelfOf => ">>!",
        HierOp::Top => "!!>",
        HierOp::Bottom => "!!<",
    }
}

/// A sub-expression of nothing but its focus.
fn plain(focus: Focus) -> Sub {
    Sub {
        op: None,
        focus,
        filters: vec![],
        history: None,
    }
}
fn is_plain(s: &Sub) -> bool {
    s.op.is_none() && s.filters.is_empty() && s.history.is_none()
}

/// One evaluation of a tree over an edition: each contained value set evaluated once.
pub(super) struct Eval<'a> {
    ed: &'a Edition,
    tree: &'a Tree,
    memo: HashMap<String, std::rc::Rc<Set>>,
}

impl<'a> Eval<'a> {
    fn new(ed: &'a Edition, tree: &'a Tree) -> Self {
        Eval {
            ed,
            tree,
            memo: HashMap::new(),
        }
    }

    fn concept(&self, code: &str) -> Result<Id> {
        self.ed.id(code)?.ok_or_else(|| {
            EditionError::Unsupported(format!("The SNOMED CT Concept {code} is not known"))
        })
    }

    /// A contained value set's concepts (memoized).
    fn reference(&mut self, r: &str) -> Result<std::rc::Rc<Set>> {
        if let Some(s) = self.memo.get(r) {
            return Ok(s.clone());
        }
        let tree = self.tree;
        let set = std::rc::Rc::new(self.compose(tree.reference(r)?, None)?);
        self.memo.insert(r.to_owned(), set.clone());
        Ok(set)
    }

    /// A compose's concepts; `within`: only those of this set are needed.
    fn compose(&mut self, c: &Value, within: Option<&Set>) -> Result<Set> {
        let mut out = Set::new();
        let includes = list(c, "include");
        let mut seen: Vec<&Value> = Vec::new();
        for inc in includes {
            if includes.len() > 1 && seen.contains(&inc) {
                continue;
            }
            if includes.len() > 1 {
                seen.push(inc);
            }
            let s = self.include(inc, within)?;
            if out.is_empty() {
                out = s;
            } else {
                absorb(&mut out, s);
            }
        }
        let excludes = list(c, "exclude");
        if !excludes.is_empty() && !out.is_empty() {
            let mut gone = Set::new();
            seen.clear();
            for e in excludes {
                if excludes.len() > 1 && seen.contains(&e) {
                    continue;
                }
                if excludes.len() > 1 {
                    seen.push(e);
                }
                absorb(&mut gone, self.include(e, Some(&out))?);
            }
            out = &out - &gone;
        }
        Ok(out)
    }

    /// An include's concepts: what its concepts, selecting filters and imported value sets all
    /// hold, then narrowed by its other filters.
    fn include(&mut self, inc: &Value, within: Option<&Set>) -> Result<Set> {
        self.ed.check_control()?;
        let (select, narrow) = Tree::parts(inc);
        let mut acc: Option<Set> = None;
        let meet = |acc: Option<Set>, s: Set| -> Set {
            match acc {
                None => match within {
                    Some(w) => &s & w,
                    None => s,
                },
                Some(a) => &a & &s,
            }
        };
        if let Some(concepts) = inc["concept"].as_array() {
            let mut s = Vec::new();
            for c in concepts {
                s.extend(self.ed.id(text(c, "code"))?);
            }
            acc = Some(meet(acc, s.into_iter().collect()));
        }
        // (descendant filters last, the smallest closure first, each later one tested against
        // what the include holds by then rather than read whole)
        let mut closures = vec![];
        for f in select {
            match self.ed.closure_filter(f)? {
                Some(c) => closures.push(c),
                None => {
                    let s = self.leaf(f)?;
                    acc = Some(meet(acc, s));
                }
            }
        }
        closures.sort_by_key(|c| c.2);
        closures.dedup();
        for (root, inclusive, size) in closures {
            let held = acc
                .take()
                .or_else(|| within.filter(|w| w.len() <= size).cloned());
            acc = Some(match held {
                // (a few codes are tested against the closure; else it is read and intersected)
                Some(held) if held.len().saturating_mul(16) < size => {
                    self.ed.with_descendants(root, |blob| {
                        let mut out = Set::new();
                        for id in held {
                            let below = match blob {
                                Some(d) => super::bitmap::contains_validated(d, id)
                                    .map_err(EditionError::storage)?,
                                None => false,
                            };
                            if below || (inclusive && id == root) {
                                out.insert(id);
                            }
                        }
                        Ok(out)
                    })?
                }
                held => {
                    let s = hierarchy(
                        self.ed,
                        if inclusive { "<<" } else { "<" },
                        [root].into_iter().collect(),
                        false,
                    )?;
                    match held {
                        Some(h) => &h & &s,
                        None => meet(None, s),
                    }
                }
            });
        }
        for r in list(inc, "valueSet") {
            let r = r
                .as_str()
                .ok_or_else(|| EditionError::unsupported("A value set import must be a string"))?;
            let s = match self.memo.get(r) {
                Some(s) => (**s).clone(),
                None if acc.is_some() || within.is_some() => {
                    let tree = self.tree;
                    self.compose(tree.reference(r)?, acc.as_ref().or(within))?
                }
                None => (*self.reference(r)?).clone(),
            };
            acc = Some(meet(acc, s));
        }
        let mut seen_narrow: std::collections::HashSet<&str> = std::collections::HashSet::new();
        for f in &narrow {
            let val = text(f, "value");
            if narrow.len() > 1 && !seen_narrow.insert(val) {
                continue;
            }
            let s = self.fragment(val, acc.as_ref().or(within))?;
            acc = Some(s);
        }
        Ok(match acc {
            Some(s) => s,
            None => match within {
                Some(w) => w.clone(),
                None => self.ed.universe(),
            },
        })
    }

    /// The concepts a selecting filter selects.
    fn leaf(&mut self, f: &Value) -> Result<Set> {
        let ed = self.ed;
        let (p, op, v) = (text(f, "property"), text(f, "op"), text(f, "value"));
        let one = |code: &str| -> Result<Set> { Ok([self.concept(code)?].into_iter().collect()) };
        match (p, op) {
            ("concept", "=") => one(v),
            ("concept", "is-a") => hierarchy(ed, "<<", one(v)?, false),
            ("concept", "descendent-of") => hierarchy(ed, "<", one(v)?, false),
            ("concept", "child-of") => hierarchy(ed, "<!", one(v)?, false),
            // (SNOMED CT's `generalizes` leaves out the concept itself, as FHIRsmith's does;
            // the compiled value sets say the same either way)
            ("concept", "generalizes") => hierarchy(ed, ">", one(v)?, false),
            ("constraint", "=") => self.fragment(v, None),
            _ => Err(EditionError::Unsupported(format!(
                "Unsupported ECL value set filter {p} {op} {v}"
            ))),
        }
    }

    /// A `constraint` filter's concepts (among `within` when given): the value set it compiles
    /// to when the compiler takes it apart, else the construct it is.
    fn fragment(&mut self, v: &str, within: Option<&Set>) -> Result<Set> {
        let e = ecl_compile::parse(v).map_err(compile_error)?;
        let tree = Tree::of_ast(&e)?;
        if !tree.is_constraint(v) {
            return Eval::new(self.ed, &tree).compose(tree.root(), within);
        }
        self.construct(&e, within)
    }

    /// The concepts of an expression the standard filters cannot say (among `within`).
    fn construct(&mut self, e: &Expr, within: Option<&Set>) -> Result<Set> {
        let ed = self.ed;
        let keep = |s: Set| match within {
            Some(w) => &s & w,
            None => s,
        };
        match e {
            Expr::Refined(s, r) if s.focus == Focus::Wildcard && is_plain(s) => {
                Plan::of(self, r)?.select_among(ed, within)
            }
            Expr::Dotted(s, names) => {
                let mut focus = self.set(&Expr::Sub(s.clone()))?;
                for name in names {
                    let attributes = self.attribute_names(name)?;
                    focus = ed.sql_dot_targets(&focus, attributes.as_ref())?;
                }
                Ok(keep(focus))
            }
            Expr::Sub(s) if s.history.is_some() => {
                let base = self.set(&Expr::Sub(Sub {
                    history: None,
                    ..s.clone()
                }))?;
                Ok(keep(meta::history(
                    self,
                    base,
                    s.history.as_ref().unwrap(),
                )?))
            }
            Expr::Sub(s)
                if !s.filters.is_empty() && s.op.is_none() && s.focus == Focus::Wildcard =>
            {
                let mut out: Option<Set> = None;
                let mut seen_blocks: Vec<&FilterBlock> = Vec::new();
                for block in &s.filters {
                    if out.as_ref().is_some_and(Set::is_empty) {
                        break;
                    }
                    if seen_blocks.contains(&block) {
                        continue;
                    }
                    seen_blocks.push(block);
                    let w = out.as_ref().or(within);
                    out = Some(match block {
                        FilterBlock::Description(d) => {
                            meta::Descriptions::of(self, d)?.select(ed, w)?
                        }
                        FilterBlock::Concept(c) => {
                            let mut acc: Option<Set> = None;
                            for f in c {
                                if acc.as_ref().is_some_and(Set::is_empty) {
                                    break;
                                }
                                acc = Some(self.concept_filter(f, acc.as_ref().or(w))?);
                            }
                            acc.unwrap_or_default()
                        }
                    });
                }
                Ok(out.unwrap_or_default())
            }
            Expr::Sub(s) if s.filters.is_empty() && s.op.is_some() => {
                let (set, all) = self.operand(&s.focus)?;
                Ok(keep(hierarchy(ed, hierarchy_op(s.op.unwrap()), set, all)?))
            }
            Expr::Sub(s) if is_plain(s) => match &s.focus {
                Focus::MemberOf { .. } => Ok(keep(meta::members(self, &s.focus, within)?)),
                Focus::Alt(a) => Ok(keep(alternate(ed, &format!("{}#{}", a.scheme, a.code))?)),
                _ => Ok(keep(self.set(e)?)),
            },
            _ => Ok(keep(self.set(e)?)),
        }
    }

    /// The concepts of a sub-expression, compiled and evaluated as its own value set.
    pub(super) fn set(&mut self, e: &Expr) -> Result<Set> {
        if let Expr::Sub(s) = e
            && is_plain(s)
        {
            match &s.focus {
                Focus::Wildcard => return Ok(self.ed.universe()),
                Focus::Concept(c) => return Ok([self.concept(c)?].into_iter().collect()),
                _ => {}
            }
        }
        let tree = Tree::of_ast(e)?;
        Eval::new(self.ed, &tree).compose(tree.root(), None)
    }

    /// A focus as an operand: its concepts, and whether it is every concept (`*`).
    pub(super) fn operand(&mut self, f: &Focus) -> Result<(Set, bool)> {
        Ok(match f {
            Focus::Wildcard => (self.ed.universe(), true),
            f => (self.set(&Expr::Sub(plain(f.clone())))?, false),
        })
    }

    /// The concepts of an `IdSet` (ids or a sub-expression).
    pub(super) fn id_set(&mut self, s: &IdSet) -> Result<Set> {
        match s {
            IdSet::Ids(ids) => {
                let mut out = Vec::new();
                for i in ids {
                    out.extend(self.ed.id(i)?);
                }
                Ok(out.into_iter().collect())
            }
            IdSet::Sub(s) => self.set(&Expr::Sub((**s).clone())),
        }
    }

    /// A `{{ C ... }}` conjunct's concepts among `within` (all when None).
    fn concept_filter(&mut self, f: &ConceptFilter, within: Option<&Set>) -> Result<Set> {
        let ed = self.ed;
        let candidates = |ed: &Edition| match within {
            Some(w) => w.clone(),
            None => ed.universe(),
        };
        Ok(match f {
            // (active concepts have the ids up to `active`)
            ConceptFilter::Active(a) => match within {
                Some(w) => w
                    .iter()
                    .filter(|id| (*id <= ed.active as Id) == *a)
                    .collect(),
                None if *a => (1..=ed.active as Id).collect(),
                None => (ed.active as Id + 1..=ed.total as Id).collect(),
            },
            ConceptFilter::Module(op, ids) | ConceptFilter::DefinitionStatusId(op, ids) => {
                let property = if matches!(f, ConceptFilter::Module(..)) {
                    "moduleId"
                } else {
                    "definitionStatusId"
                };
                let targets = self.id_set(ids)?;
                let holders = link_holders_among(ed, property, &targets, within)?;
                match op {
                    EqOp::Eq => holders,
                    EqOp::Ne => &candidates(ed) - &holders,
                }
            }
            ConceptFilter::EffectiveTime(op, times) => {
                let mut out = Set::new();
                let prefix = match op {
                    CmpOp::Eq | CmpOp::Ne => "=",
                    other => other.text(),
                };
                for t in times {
                    absorb(&mut out, meta::effective_time(ed, prefix, t, within)?);
                }
                if *op == CmpOp::Ne {
                    &candidates(ed) - &out
                } else {
                    out
                }
            }
        })
    }

    /// The attribute ids an attribute name names (None: any attribute, `*`).
    pub(super) fn attribute_names(
        &mut self,
        name: &Sub,
    ) -> Result<Option<std::collections::HashSet<i64>>> {
        let ed = self.ed;
        if is_plain(name) {
            match &name.focus {
                Focus::Wildcard => return Ok(None),
                Focus::Concept(c) => {
                    return Ok(Some(ed.props.get(c).map(|p| p.0).into_iter().collect()));
                }
                _ => {}
            }
        }
        let ids = self.set(&Expr::Sub(name.clone()))?;
        let mut names = std::collections::HashSet::new();
        for (code, (pid, _)) in ed.props.iter() {
            if is_sctid(code) && ed.id(code)?.is_some_and(|c| ids.contains(&c)) {
                names.insert(*pid);
            }
        }
        Ok(Some(names))
    }
}

/// The concepts with an active link of `property` (`moduleId`, `definitionStatusId`) to one of
/// `targets`.
fn link_holders(ed: &Edition, property: &str, targets: &Set) -> Result<Set> {
    let Some((pid, _)) = ed.props.get(property) else {
        return Ok(Set::new());
    };
    let mut out = Set::new();
    for t in targets {
        ed.check_control()?;
        absorb(&mut out, ed.posting(5, *pid, &t)?);
    }
    Ok(out)
}

/// `link_holders` among `within`: for few candidates, their links are read.
fn link_holders_among(
    ed: &Edition,
    property: &str,
    targets: &Set,
    within: Option<&Set>,
) -> Result<Set> {
    let Some(w) = within.filter(|w| w.len() <= 20_000) else {
        let holders = link_holders(ed, property, targets)?;
        return Ok(match within {
            Some(w) => &holders & w,
            None => holders,
        });
    };
    let Some((pid, _)) = ed.props.get(property) else {
        return Ok(Set::new());
    };
    let mut stmt = ed
        .db
        .prepare_cached("SELECT subject_id,target_id FROM link WHERE subject_id IN rarray(?1) AND property_id=?2 AND active=1")
        .map_err(err)?;
    let mut rows = stmt.query((sql_array(w.iter()), pid)).map_err(err)?;
    let mut out = Vec::new();
    while let Some(r) = rows.next().map_err(err)? {
        let (s, t): (Id, Id) = (r.get(0).map_err(err)?, r.get(1).map_err(err)?);
        if targets.contains(&t) {
            out.push(s);
        }
    }
    Ok(out.into_iter().collect())
}

fn alternate(ed: &Edition, text: &str) -> Result<Set> {
    use rusqlite::OptionalExtension;
    let Some((scheme, code)) = text.split_once('#') else {
        return Err(EditionError::unsupported("Invalid alternate identifier"));
    };
    // (a scheme by the name its identifier row is reported under: `LOINC` for the scheme
    // reported as `loinc`)
    let named = ed.catalog().by_id.values().find_map(|p| {
        (p.shape == super::format1::Shape::Identifier && p.name().eq_ignore_ascii_case(scheme))
            .then_some(p.concept_id?)
    });
    let named = match named {
        Some(id) => ed.codes_of(&[id])?.into_iter().next(),
        None => None,
    };
    let scheme = named.as_deref().unwrap_or(scheme);
    let found: Option<Id> = ed.db.query_row("SELECT a.subject_id FROM identifier a JOIN property sp ON sp.id=a.property_id AND sp.shape='identifier' JOIN concept s ON s.id=sp.concept_id WHERE s.code=? AND a.value=? ORDER BY a.subject_id LIMIT 1",params![scheme,ed.identifier_value(code)],|r|r.get(0)).optional().map_err(err)?;
    Ok([found.ok_or_else(|| {
        EditionError::Unsupported(format!("Unknown alternate identifier {text}"))
    })?]
    .into_iter()
    .collect())
}

struct EclBudgetGuard<'a> {
    ed: &'a Edition,
    prev: Option<(crate::clock::Instant, std::time::Duration)>,
}

impl<'a> EclBudgetGuard<'a> {
    fn enter(ed: &'a Edition) -> Self {
        let prev = ed.ecl_deadline.get();
        if prev.is_none()
            && let Some(limit) = ed.ecl_time_limit.get()
        {
            ed.ecl_deadline
                .set(Some((crate::clock::Instant::now() + limit, limit)));
            ed.install_progress_handler();
        }
        Self { ed, prev }
    }
}

impl Drop for EclBudgetGuard<'_> {
    fn drop(&mut self) {
        if self.prev.is_none() && self.ed.ecl_deadline.get().is_some() {
            self.ed.ecl_deadline.set(None);
            self.ed.install_progress_handler();
        }
    }
}

/// The concepts of an ECL expression.
pub(super) fn evaluate(ed: &Edition, expression: &str) -> Result<Set> {
    let _guard = EclBudgetGuard::enter(ed);
    let tree = Tree::compile(expression)?;
    ed.ecl_result_for(
        Some(expression),
        ed.check_control()
            .and_then(|()| Eval::new(ed, &tree).compose(tree.root(), None)),
    )
}

#[cfg(test)]
pub(super) fn evaluate_tree(ed: &Edition, tree: &Tree) -> Result<Set> {
    let _guard = EclBudgetGuard::enter(ed);
    ed.ecl_result_for(
        None,
        ed.check_control()
            .and_then(|()| Eval::new(ed, tree).compose(tree.root(), None)),
    )
}

impl Edition {
    /// Whether an expression compiles and names only what the edition has (concepts,
    /// attributes, reference sets of concepts, alternate identifiers, data the file holds).
    pub(crate) fn check_ecl(&self, text: &str) -> Result<()> {
        let _guard = EclBudgetGuard::enter(self);
        let parsed = ecl_compile::parse(text).map_err(compile_error)?;
        self.ecl_result_for(
            Some(text),
            self.check_control().and_then(|()| check(self, &parsed)),
        )
    }

    pub(super) fn ecl_result<T>(&self, result: Result<T>) -> Result<T> {
        self.ecl_result_for(None, result)
    }

    pub(super) fn ecl_result_for<T>(&self, expr: Option<&str>, result: Result<T>) -> Result<T> {
        result.map_err(|e| match e {
            EditionError::Timeout(_)
            | EditionError::TooCostly(_)
            | EditionError::OutOfMemory(_) => {
                if let Some((ecl_t, ecl_budget)) = self.ecl_deadline.get()
                    && crate::clock::Instant::now() >= ecl_t
                {
                    let seconds = (ecl_budget.as_secs_f64() * 10.0).round() / 10.0;
                    let seconds_str = if (seconds - seconds.round()).abs() < 1e-6 {
                        format!("{}", seconds.round() as u64)
                    } else {
                        format!("{seconds:.1}")
                    };
                    let snippet = match expr {
                        Some(t) if t.chars().count() > 200 => {
                            let head: String = t.chars().take(200).collect();
                            format!("{head}...")
                        }
                        Some(t) => t.to_owned(),
                        None => String::new(),
                    };
                    return EditionError::EclTimeLimit(
                        crate::engine::translate_message(
                            None,
                            "ECL_TOO_COSTLY_TIME",
                            &[&seconds_str, &snippet],
                        )
                        .unwrap_or_else(|| {
                            format!(
                                "The ECL expression took too long to evaluate (>{seconds_str}sec): '{snippet}'"
                            )
                        }),
                    );
                }
                let seconds = self
                    .control
                    .borrow()
                    .as_ref()
                    .map_or(0, |(_, _, budget)| budget.as_secs_f64().round() as u64);
                EditionError::EclInterrupted(
                    crate::engine::translate_message(
                        None,
                        "REQUEST_TOO_COSTLY_TIME",
                        &[&seconds.to_string()],
                    )
                    .unwrap(),
                )
            }
            other => other,
        })
    }
}

/// The checks of `check_ecl`, in the order the expression is written.
fn check(ed: &Edition, e: &Expr) -> Result<()> {
    // (a field selection of rows is refused by the compiler)
    ecl_compile::compile_ast(e).map_err(compile_error)?;
    meta::check_expr(ed, e)
}
/// The order FHIRsmith lists an ECL result in (sqlite-v2 engine.js `_eclOrdered`): an AND in
/// its right operand's (its left's when the right is `*`), a MINUS, a refinement or a filter
/// in its left operand's, an OR in its left operand's for the codes the left selects and then
/// in its right operand's for the rest; `<< X` lists X first, `<<! X` X and then its children
/// in release order, `<! X` its children in release order; anything else, and the rest after
/// those, in the system order. (Read from the expression as written.)
pub(super) enum EclOrder {
    /// these first, in this order; the rest in the system order
    Prefix(std::collections::HashMap<Id, usize>),
    /// the operands of an OR: a code in the order of the first operand that holds it (of the
    /// last one when no earlier one does), each operand's codes after the earlier operands'
    Parts {
        parts: Vec<EclOrder>,
        /// the first operand (but the last) holding each code
        part_of: std::collections::HashMap<Id, u32>,
        /// each operand's first segment
        base: Vec<u32>,
    },
}

impl EclOrder {
    fn segments(&self) -> u32 {
        match self {
            EclOrder::Prefix(_) => 1,
            EclOrder::Parts { parts, base, .. } => base
                .last()
                .copied()
                .unwrap_or(0)
                .saturating_add(parts.last().map_or(0, EclOrder::segments)),
        }
    }
    /// A code's place: its part of the result, then its place among the codes listed first
    /// there (`usize::MAX`: in the system order after them).
    pub(super) fn key(&self, id: Id) -> (u32, usize) {
        match self {
            EclOrder::Prefix(first) => (0, first.get(&id).copied().unwrap_or(usize::MAX)),
            EclOrder::Parts {
                parts,
                part_of,
                base,
            } => {
                let i = part_of.get(&id).map_or(parts.len() - 1, |i| *i as usize);
                let (segment, at) = parts[i].key(id);
                (base[i] + segment, at)
            }
        }
    }
    /// Whether the order is more than one code first and the rest in the system order.
    pub(super) fn is_more_than_first(&self) -> bool {
        !matches!(self, EclOrder::Prefix(first) if first.len() <= 1)
    }
}

fn is_all(e: &Expr) -> bool {
    match e {
        Expr::Sub(s) if s.filters.is_empty() && s.history.is_none() => match (s.op, &s.focus) {
            (
                None
                | Some(
                    HierOp::DescendantOrSelfOf
                    | HierOp::AncestorOrSelfOf
                    | HierOp::ChildOrSelfOf
                    | HierOp::ParentOrSelfOf,
                ),
                Focus::Wildcard,
            ) => true,
            (None, Focus::Nested(inner)) => is_all(inner),
            _ => false,
        },
        Expr::Or(items) => items.iter().any(is_all),
        _ => false,
    }
}

pub(super) fn order(ed: &Edition, expression: &str) -> Result<EclOrder> {
    fn prefix(ids: impl IntoIterator<Item = Id>) -> EclOrder {
        let mut first = std::collections::HashMap::new();
        for id in ids {
            let at = first.len();
            first.entry(id).or_insert(at);
        }
        EclOrder::Prefix(first)
    }
    fn children(ed: &Edition, code: &str) -> Result<Vec<Id>> {
        let ranks = ed.clause_order(&[
            serde_json::json!({"property": "concept", "op": "child-of", "value": code}),
        ])?;
        let mut ids: Vec<_> = ranks.into_iter().collect();
        ids.sort_by_key(|(_, at)| *at);
        Ok(ids.into_iter().map(|(id, _)| id).collect())
    }
    fn parents(ed: &Edition, id: Id) -> Result<Vec<Id>> {
        ed.parents_in_order(id)
    }
    fn ancestors(ed: &Edition, id: Id) -> Result<Vec<Id>> {
        ed.ancestors_in_order(id)
    }
    // (FHIRsmith's order is that of the expression as written, so it is read from the syntax:
    // the sets an OR splits by are evaluated as value sets)
    fn of(ev: &mut Eval, e: &Expr) -> Result<EclOrder> {
        ev.ed.check_control()?;
        Ok(match e {
            Expr::And(items) => match items.iter().rev().find(|i| !is_all(i)) {
                Some(i) => of(ev, i)?,
                None => prefix([]),
            },
            Expr::Or(items) => {
                // cs-snomed.js _eclUnion / _evalDisjunction: any operand that is the wildcard
                // collapses the disjunction to the wildcard (system order).
                if items.iter().any(is_all) {
                    return Ok(prefix([]));
                }
                // Duplicate operands never change ordering because the first occurrence already
                // claims every member in `part_of`.
                let mut unique: Vec<&Expr> = Vec::with_capacity(items.len());
                for item in items {
                    if !unique.contains(&item) {
                        unique.push(item);
                    }
                }
                if unique.len() == 1 {
                    return of(ev, unique[0]);
                }
                let mut parts = Vec::with_capacity(unique.len());
                let mut part_of = std::collections::HashMap::new();
                let mut base = Vec::with_capacity(unique.len());
                let mut next: u32 = 0;
                for (i, item) in unique.iter().enumerate() {
                    let order = of(ev, item)?;
                    if i + 1 < unique.len() {
                        for id in ev.set(item)? {
                            part_of.entry(id).or_insert(i as u32);
                        }
                    }
                    base.push(next);
                    next = next.saturating_add(order.segments());
                    parts.push(order);
                }
                EclOrder::Parts {
                    parts,
                    part_of,
                    base,
                }
            }
            Expr::Minus(a, _) => of(ev, a)?,
            Expr::Refined(s, _) => of(ev, &Expr::Sub(s.clone()))?,
            // (a dotted expression is a set of attribute values, listed in the system order:
            // sqlite-v2 compile.js makes it `propOf`, which engine.js orders as any set)
            Expr::Dotted(..) => prefix([]),
            Expr::Sub(s) if s.history.is_some() => {
                // cs-snomed.js `_applyHistorySupplement` (`base.concat([...added])`) and
                // sqlite-v2 `engine.js` `_eclOrdered` (`case 'history'`): base concepts stay
                // first in their own order, followed by added history concepts in system order.
                let base_expr = Expr::Sub(Sub {
                    history: None,
                    ..s.clone()
                });
                if is_all(&base_expr) {
                    prefix([])
                } else {
                    let base_order = of(ev, &base_expr)?;
                    let mut part_of = std::collections::HashMap::new();
                    for id in ev.set(&base_expr)? {
                        part_of.insert(id, 0u32);
                    }
                    let next = base_order.segments();
                    EclOrder::Parts {
                        parts: vec![base_order, prefix([])],
                        part_of,
                        base: vec![0, next],
                    }
                }
            }
            Expr::Sub(s) if !s.filters.is_empty() => of(
                ev,
                &Expr::Sub(Sub {
                    filters: vec![],
                    ..s.clone()
                }),
            )?,
            Expr::Sub(s) => match (s.op, &s.focus) {
                (Some(HierOp::DescendantOrSelfOf), Focus::Concept(c)) => prefix(ev.ed.id(c)?),
                (Some(HierOp::ChildOrSelfOf), Focus::Concept(c)) => {
                    prefix(ev.ed.id(c)?.into_iter().chain(children(ev.ed, c)?))
                }
                (Some(HierOp::ChildOf), Focus::Concept(c)) => prefix(children(ev.ed, c)?),
                (Some(HierOp::ParentOf), Focus::Concept(c)) => match ev.ed.id(c)? {
                    Some(id) => prefix(parents(ev.ed, id)?),
                    None => prefix([]),
                },
                (Some(HierOp::ParentOrSelfOf), Focus::Concept(c)) => match ev.ed.id(c)? {
                    Some(id) => prefix(std::iter::once(id).chain(parents(ev.ed, id)?)),
                    None => prefix([]),
                },
                (Some(HierOp::AncestorOf), Focus::Concept(c)) => match ev.ed.id(c)? {
                    Some(id) => prefix(ancestors(ev.ed, id)?),
                    None => prefix([]),
                },
                (Some(HierOp::AncestorOrSelfOf), Focus::Concept(c)) => match ev.ed.id(c)? {
                    Some(id) => prefix(std::iter::once(id).chain(ancestors(ev.ed, id)?)),
                    None => prefix([]),
                },
                (None, Focus::Nested(e)) => of(ev, e)?,
                _ => prefix([]),
            },
        })
    }
    let tree = Tree::compile(expression)?;
    let mut ev = Eval::new(ed, &tree);
    of(
        &mut ev,
        &ecl_compile::parse(expression).map_err(compile_error)?,
    )
}

/// The concept FHIRsmith lists first: the X of `<< X` when that gives the order (an AND's
/// last operand's, a MINUS's, refinement's or filter's base's).
pub(super) fn self_first(ed: &Edition, expression: &str) -> Result<Option<Id>> {
    fn first(ed: &Edition, e: &Expr) -> Result<Option<Id>> {
        match e {
            Expr::And(items) => match items.iter().rev().find(|i| !is_all(i)) {
                Some(i) => first(ed, i),
                None => Ok(None),
            },
            Expr::Minus(a, _) => first(ed, a),
            Expr::Refined(s, _) => first(ed, &Expr::Sub(s.clone())),
            Expr::Sub(s) => match (s.op, &s.focus) {
                (Some(HierOp::DescendantOrSelfOf), Focus::Concept(c)) => ed.id(c),
                (None, Focus::Nested(e)) if s.filters.is_empty() => first(ed, e),
                (_, _) if !s.filters.is_empty() => first(
                    ed,
                    &Expr::Sub(Sub {
                        filters: vec![],
                        ..s.clone()
                    }),
                ),
                _ => Ok(None),
            },
            _ => Ok(None),
        }
    }
    first(ed, &ecl_compile::parse(expression).map_err(compile_error)?)
}

/// The code and whether it is included when an expression is exactly `<< code` or `< code`.
pub(crate) fn single_hierarchy(expression: &str) -> Option<(String, bool)> {
    let tree = Tree::compile(expression).ok()?;
    if !tree.contained.is_empty() {
        return None;
    }
    match list(tree.root(), "include") {
        [inc] if tree.root().get("exclude").is_none() => match list(inc, "filter") {
            [f] if f["property"] == "concept" => match text(f, "op") {
                "is-a" => Some((text(f, "value").to_owned(), true)),
                "descendent-of" => Some((text(f, "value").to_owned(), false)),
                _ => None,
            },
            _ => None,
        },
        _ => None,
    }
}

/// Use stored hierarchy membership through the value set's unions, intersections and
/// exclusions. Other parts keep their exact evaluation.
pub(super) fn text_scope(
    ed: &Edition,
    filter: &serde_json::Value,
) -> Result<super::selection::Selection> {
    use super::selection::Selection;
    fn hierarchy_of(ed: &Edition, inc: &Value) -> Result<Option<Selection>> {
        if inc.get("valueSet").is_some() || inc.get("concept").is_some() {
            return Ok(None);
        }
        if let [f] = list(inc, "filter")
            && f["property"] == "concept"
            && matches!(text(f, "op"), "is-a" | "descendent-of")
        {
            let code = text(f, "value");
            let root = ed.id(code)?.ok_or_else(|| {
                EditionError::Unsupported(format!("The SNOMED CT Concept {code} is not known"))
            })?;
            return Ok(Some(ed.hierarchy_scope(root, f["op"] == "is-a", true)?));
        }
        Ok(None)
    }
    fn of_include(ev: &mut Eval, inc: &Value) -> Result<Selection> {
        ev.ed.check_control()?;
        if let Some(s) = hierarchy_of(ev.ed, inc)? {
            return Ok(s);
        }
        // (an intersection of value sets alone, each its own scope)
        if inc.get("filter").is_none()
            && inc.get("concept").is_none()
            && !list(inc, "valueSet").is_empty()
        {
            let mut out: Option<Selection> = None;
            for r in list(inc, "valueSet") {
                let tree = ev.tree;
                let s = of_compose(ev, tree.reference(r.as_str().unwrap_or(""))?)?;
                out = Some(match out {
                    None => s,
                    Some(a) => a.and(s),
                });
            }
            return Ok(out.unwrap());
        }
        Ok(Selection::Members(std::sync::Arc::new(
            ev.include(inc, None)?,
        )))
    }
    fn of_compose(ev: &mut Eval, c: &Value) -> Result<Selection> {
        let mut out: Option<Selection> = None;
        for inc in list(c, "include") {
            let s = of_include(ev, inc)?;
            out = Some(match out {
                None => s,
                Some(a) => Selection::Or(Box::new(a), Box::new(s)),
            });
        }
        let mut out = out.unwrap_or_else(|| Selection::Members(std::sync::Arc::new(Set::new())));
        for e in list(c, "exclude") {
            let s = of_include(ev, e)?;
            out = Selection::Minus(Box::new(out), Box::new(s));
        }
        Ok(out)
    }
    let tree = Tree::compile(
        filter["value"]
            .as_str()
            .ok_or_else(|| EditionError::unsupported("Missing filter.value"))?,
    )?;
    let root = tree.root();
    let mut ev = Eval::new(ed, &tree);
    // A value set of one include that is not a hierarchy is the whole filter: its set is the
    // filter's (the request's reuse of filter sets applies).
    if let [inc] = list(root, "include")
        && root.get("exclude").is_none()
        && hierarchy_of(ed, inc)?.is_none()
        && !(inc.get("filter").is_none()
            && inc.get("concept").is_none()
            && !list(inc, "valueSet").is_empty())
    {
        return Ok(Selection::Members(ed.cached_filter(filter)?));
    }
    of_compose(&mut ev, root)
}

/// Whether a post-coordinated expression (its focus concepts and relations) is in what an ECL
/// expression selects, for the parts of ECL an expression can be tested against: `*`,
/// hierarchies below concepts or sets, refinements and their combinations; anything else does
/// not hold it.
pub(super) fn matches_expression(
    ed: &Edition,
    expression: &str,
    focus: &[String],
    rels: &[Relation],
) -> Result<bool> {
    fn below(ed: &Edition, ids: Set, all: bool, focus: &[String]) -> Result<bool> {
        if focus.is_empty() {
            return Ok(false);
        }
        let ids = hierarchy(ed, "<<", ids, all)?;
        Ok(focus
            .iter()
            .map(|c| ed.id(c))
            .collect::<Result<Vec<_>>>()?
            .iter()
            .all(|id| id.is_some_and(|id| ids.contains(&id))))
    }
    fn of_compose(ev: &mut Eval, c: &Value, focus: &[String], rels: &[Relation]) -> Result<bool> {
        let mut any = false;
        for inc in list(c, "include") {
            if of_include(ev, inc, focus, rels)? {
                any = true;
                break;
            }
        }
        if !any {
            return Ok(false);
        }
        for e in list(c, "exclude") {
            if of_include(ev, e, focus, rels)? {
                return Ok(false);
            }
        }
        Ok(true)
    }
    fn of_include(ev: &mut Eval, inc: &Value, focus: &[String], rels: &[Relation]) -> Result<bool> {
        if inc.get("concept").is_some() {
            return Ok(false);
        }
        for f in list(inc, "filter") {
            let (p, op, v) = (text(f, "property"), text(f, "op"), text(f, "value"));
            let held = match (p, op) {
                ("concept", "is-a" | "descendent-of") => {
                    below(ev.ed, [ev.concept(v)?].into_iter().collect(), false, focus)?
                }
                ("constraint", _) => match ecl_compile::parse(v).map_err(compile_error)? {
                    Expr::Refined(s, r) if s.focus == Focus::Wildcard && is_plain(&s) => {
                        Plan::of(ev, &r)?.matches(rels, None)
                    }
                    Expr::Sub(s)
                        if s.filters.is_empty()
                            && s.history.is_none()
                            && matches!(
                                s.op,
                                Some(HierOp::DescendantOf | HierOp::DescendantOrSelfOf)
                            ) =>
                    {
                        let (set, all) = ev.operand(&s.focus)?;
                        below(ev.ed, set, all, focus)?
                    }
                    _ => false,
                },
                _ => false,
            };
            if !held {
                return Ok(false);
            }
        }
        for r in list(inc, "valueSet") {
            let tree = ev.tree;
            if !of_compose(ev, tree.reference(r.as_str().unwrap_or(""))?, focus, rels)? {
                return Ok(false);
            }
        }
        Ok(true)
    }
    let tree = Tree::compile(expression)?;
    let mut ev = Eval::new(ed, &tree);
    of_compose(&mut ev, tree.root(), focus, rels)
}

/// The concepts in the relation `op` (an ECL constraint operator, `^` member of) to `ids`
/// (`all`: `ids` is every concept, `*`).
fn hierarchy(ed: &Edition, op: &str, ids: Set, all: bool) -> Result<Set> {
    if op == "^" {
        let mut out = Set::new();
        if all {
            out = ed.all_refset_members()?;
        } else {
            for id in ids {
                absorb(&mut out, ed.refset_members(id)?);
            }
        }
        return Ok(out);
    }
    let pid = ed.props["116680003"].0;
    let down = op.starts_with('<');
    let direct = op.ends_with('!');
    let incl = op.starts_with("<<") || op.starts_with(">>");
    if all {
        // (of every concept: those with a parent, those with a child, from the postings)
        let has_parent = || ed.posting(6, pid, &0);
        let has_child = || -> Result<Set> {
            let mut stmt = ed
                .db
                .prepare_cached(
                    "SELECT CAST(value AS INTEGER) FROM ix_set WHERE kind=4 AND property_id=0",
                )
                .map_err(err)?;
            stmt.query_map([], |r| r.get::<_, Id>(0))
                .map_err(err)?
                .collect::<rusqlite::Result<Set>>()
                .map_err(err)
        };
        return Ok(match op {
            "<" | "<!" => has_parent()?,
            ">" | ">!" => has_child()?,
            "!!>" => &ids - &has_parent()?,
            "!!<" => &ids - &has_child()?,
            _ => ids,
        });
    }
    let extremum = op.starts_with("!!");
    if extremum {
        return extreme(ed, pid, op == "!!>", ids);
    }
    if down && !direct && !all && ids.len() <= 256 {
        let mut out = if incl { ids.clone() } else { Set::new() };
        for id in ids {
            ed.check_control()?;
            absorb(&mut out, ed.posting(4, 0, &id)?);
        }
        return Ok(out);
    }
    // Traverse once for the whole operand, including polyhierarchy. A recursive
    // UNION terminates on repeated ancestors without multiplying paths.
    let (src, dst, table) = if down {
        ("target_id", "subject_id", "ix_in")
    } else {
        ("subject_id", "target_id", "link")
    };
    let q = if direct {
        format!(
            "SELECT DISTINCT {dst} FROM {table} WHERE property_id=?2 AND active=1 AND {src} IN rarray(?1)"
        )
    } else {
        format!(
            "WITH RECURSIVE seed(x) AS (SELECT value FROM rarray(?1)), reach(x) AS (
            SELECT {dst} FROM {table} WHERE property_id=?2 AND active=1 AND {src} IN seed
            UNION SELECT l.{dst} FROM {table} l JOIN reach r ON l.{src}=r.x
             WHERE l.property_id=?2 AND l.active=1) SELECT x FROM reach"
        )
    };
    let mut q = ed.db.prepare_cached(&q).map_err(err)?;
    let mut rows = q.query((sql_array(ids.iter()), pid)).map_err(err)?;
    // (in traversal order: sorted once)
    let mut out = Vec::new();
    while let Some(r) = rows.next().map_err(err)? {
        out.push(r.get(0).map_err(err)?);
    }
    if incl {
        out.extend(ids)
    }
    Ok(out.into_iter().collect())
}

/// The top (`top`) or bottom of a set: its members with no ancestor in it, or no descendant
/// in it, read from the active is-a links upward from the members (a member is below another
/// when the other is one of its ancestors).
fn extreme(ed: &Edition, pid: i64, top: bool, ids: Set) -> Result<Set> {
    let mut parents: HashMap<Id, Vec<Id>> = HashMap::new();
    let mut seen: std::collections::HashSet<Id> = ids.iter().collect();
    let mut frontier: Vec<Id> = ids.iter().collect();
    let mut stmt = ed
        .db
        .prepare_cached("SELECT subject_id,target_id FROM link WHERE subject_id IN rarray(?1) AND property_id=?2 AND active=1")
        .map_err(err)?;
    while !frontier.is_empty() {
        let mut next = vec![];
        for chunk in frontier.chunks(1000) {
            ed.check_control()?;
            let mut rows = stmt
                .query((sql_array(chunk.iter().copied()), pid))
                .map_err(err)?;
            while let Some(r) = rows.next().map_err(err)? {
                let (child, parent): (Id, Id) = (r.get(0).map_err(err)?, r.get(1).map_err(err)?);
                parents.entry(child).or_default().push(parent);
                if seen.insert(parent) {
                    next.push(parent);
                }
            }
        }
        frontier = next;
    }
    if !top {
        // (the members that are an ancestor of another)
        let mut above = std::collections::HashSet::new();
        let mut stack: Vec<Id> = ids
            .iter()
            .flat_map(|i| parents.get(&i).cloned().unwrap_or_default())
            .collect();
        while let Some(x) = stack.pop() {
            if above.insert(x) {
                stack.extend(parents.get(&x).cloned().unwrap_or_default());
            }
        }
        return Ok(ids.into_iter().filter(|i| !above.contains(i)).collect());
    }
    // (whether a concept has an ancestor among the members, worked out once per concept)
    let mut memo: HashMap<Id, bool> = HashMap::new();
    fn below(
        x: Id,
        ids: &Set,
        parents: &HashMap<Id, Vec<Id>>,
        memo: &mut HashMap<Id, bool>,
    ) -> bool {
        if let Some(b) = memo.get(&x) {
            return *b;
        }
        memo.insert(x, false);
        let b = parents.get(&x).is_some_and(|ps| {
            ps.iter()
                .any(|p| ids.contains(p) || below(*p, ids, parents, memo))
        });
        memo.insert(x, b);
        b
    }
    Ok(ids
        .iter()
        .filter(|i| !below(*i, &ids, &parents, &mut memo))
        .collect())
}

pub(super) use refine::{Relation as ExpressionRelation, Target as ExpressionTarget};
pub(super) fn focus_relations(ed: &Edition, focus: &[String]) -> Result<Vec<Relation>> {
    let ids = focus
        .iter()
        .map(|c| ed.id(c))
        .collect::<Result<Vec<_>>>()?
        .into_iter()
        .flatten()
        .collect();
    let mut out = vec![];
    refine::each(ed, &ids, false, |_, rels| {
        out.extend_from_slice(rels);
        Ok(())
    })?;
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_edition() -> Edition {
        let dir = crate::edition::test_fixtures_dir();
        Edition::open(&dir.join("sct-test-20250909-lo.db")).unwrap()
    }

    #[test]
    #[ignore = "requires the SNOMED test edition"]
    fn interrupted_ecl_does_not_poison_a_subsequent_request() {
        let mut ed = test_edition();
        let cancelled = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(true));
        ed.set_control(
            crate::clock::Instant::now() + std::time::Duration::from_secs(30),
            cancelled,
        );
        let filter = serde_json::json!({"property":"constraint","op":"=","value":"<< 404684003"});
        let error: crate::TxError = ed.cached_filter(&filter).unwrap_err().into();
        assert_eq!(error.status, 422);
        assert_eq!(error.code, "too-costly");
        assert!(error.has_message_id("REQUEST_TOO_COSTLY_TIME"));
        // Exercise a recoverable memory failure without exhausting the host.
        let oom = rusqlite::Error::SqliteFailure(
            rusqlite::ffi::Error::new(rusqlite::ffi::SQLITE_NOMEM),
            None,
        );
        let error: crate::TxError = ed.ecl_result::<()>(Err(oom.into())).unwrap_err().into();
        assert_eq!(error.status, 422);
        assert!(error.has_message_id("REQUEST_TOO_COSTLY_TIME"));
        assert!(ed.release_request());
        assert!(!ed.cached_filter(&filter).unwrap().is_empty());
    }

    fn sql_set(ed: &Edition, sql: &str) -> Set {
        let mut stmt = ed.db.prepare(sql).unwrap();
        stmt.query_map([], |r| r.get::<_, Id>(0))
            .unwrap()
            .collect::<rusqlite::Result<Set>>()
            .unwrap()
    }

    /// What the compiled value set selects, read back from its JSON, is what the expression
    /// selects; equal spellings select the same.
    #[test]
    #[ignore = "requires the pinned SNOMED CT test edition"]
    fn a_compiled_value_set_evaluates_as_its_expression() {
        let ed = test_edition();
        for group in [
            &[
                "< 10200004",
                "descendantOf 10200004 |Liver structure|",
                "<10200004",
            ][..],
            &[
                "<<! 10200004",
                "childOrSelfOf 10200004",
                "10200004 OR <! 10200004",
            ],
            &[">>! 39607008", "39607008 OR >! 39607008"],
            &["> 39607008", ">> 39607008 MINUS 39607008"],
            &[
                "< 64572001 : 363698007 = << 10200004",
                "< 64572001 : 363698007 = (<< 10200004)",
            ],
            &["^ 734139008", "memberOf 734139008", "^ (734139008)"],
            &[
                "<< 64572001 {{ C definitionStatus = primitive }}",
                "<< 64572001 {{ C definitionStatusId = 900000000000074008 }}",
                "<< 64572001 MINUS (<< 64572001 {{ C definitionStatus = defined }})",
            ],
            &[
                "<< 64572001 {{ C active = true }}",
                "<< 64572001 {{ C active != false }}",
            ],
        ] {
            let first = evaluate(&ed, group[0]).unwrap();
            assert!(!first.is_empty(), "{}", group[0]);
            for other in &group[1..] {
                assert_eq!(
                    evaluate(&ed, other).unwrap(),
                    first,
                    "{} vs {other}",
                    group[0]
                );
            }
            let vs = ecl_compile::compile(group[0]).unwrap();
            let back: Value = serde_json::from_str(&vs.to_string()).unwrap();
            assert_eq!(evaluate_tree(&ed, &Tree::of(back)).unwrap(), first);
        }
    }

    /// The new member, field and description filters select what the rows say.
    #[test]
    #[ignore = "requires the pinned SNOMED CT test edition"]
    fn member_and_description_filters_select_what_the_rows_say() {
        let ed = test_edition();
        let rel = |code: &str| -> i64 {
            ed.db
                .query_row(
                    "SELECT id FROM property WHERE code=? AND shape='record'",
                    [code],
                    |r| r.get(0),
                )
                .unwrap()
        };
        let assoc = rel("734139008");
        let total = ed.total;
        assert_eq!(
            evaluate(&ed, "^ [targetComponentId] 734139008").unwrap(),
            sql_set(
                &ed,
                &format!(
                    "SELECT DISTINCT target_id FROM record WHERE relation_id={assoc} AND active=1 AND subject_id<={total} AND target_id<={total}"
                )
            )
        );
        let target: Id = ed
            .db
            .query_row(&format!("SELECT target_id FROM record WHERE relation_id={assoc} AND active=1 AND target_id IS NOT NULL LIMIT 1"), [], |r| r.get(0))
            .unwrap();
        let code = ed.node_codes(&[target]).unwrap()[&target].clone();
        assert_eq!(
            evaluate(
                &ed,
                &format!("^ 734139008 {{{{ M targetComponentId = {code} }}}}")
            )
            .unwrap(),
            sql_set(
                &ed,
                &format!(
                    "SELECT subject_id FROM record WHERE relation_id={assoc} AND active=1 AND target_id={target}"
                )
            )
        );
        assert_eq!(
            evaluate(
                &ed,
                &format!("^ 734139008 {{{{ M targetComponentId != {code} }}}}")
            )
            .unwrap(),
            sql_set(
                &ed,
                &format!(
                    "SELECT subject_id FROM record WHERE relation_id={assoc} AND active=1 AND (target_id IS NULL OR target_id!={target})"
                )
            )
        );
        assert_eq!(
            evaluate(&ed, "^ 734139008 {{ M active = false }}").unwrap(),
            sql_set(
                &ed,
                &format!("SELECT subject_id FROM record WHERE relation_id={assoc} AND active=0")
            )
        );
        let map = rel("1000901000003102");
        assert_eq!(
            evaluate(&ed, "^ 1000901000003102 {{ M mapTarget = wild:\"Y*\" }}").unwrap(),
            sql_set(
                &ed,
                &format!(
                    "SELECT subject_id FROM record WHERE relation_id={map} AND active=1 AND fields LIKE '%\"Y%'"
                )
            )
        );
        assert!(
            evaluate(&ed, "^ [mapTarget] 1000901000003102")
                .unwrap_err()
                .contains("not concepts")
        );
        // a dialect: the descriptions of the GB language reference set that it prefers
        let gb = rel("900000000000508004");
        let preferred = ed.id("900000000000548007").unwrap().unwrap();
        assert_eq!(
            evaluate(&ed, "<< 10200004 {{ dialect = en-gb (prefer) }}").unwrap(),
            &evaluate(&ed, "<< 10200004").unwrap()
                & &sql_set(
                    &ed,
                    &format!(
                        "SELECT i.concept_id FROM item i JOIN record r ON r.subject_id=i.id AND r.relation_id={gb} AND r.active=1 AND r.target_id={preferred} WHERE i.active=1 AND (i.kind=0 OR i.use_id IS NOT NULL)"
                    )
                )
        );
        // a description id
        let (desc, concept): (i64, Id) = ed
            .db
            .query_row("SELECT external_id, concept_id FROM item WHERE external_id IS NOT NULL AND active=1 AND kind=0 LIMIT 1", [], |r| Ok((r.get(0)?, r.get(1)?)))
            .unwrap();
        assert_eq!(
            evaluate(&ed, &format!("* {{{{ id = {desc} }}}}")).unwrap(),
            [concept].into_iter().collect()
        );
        // what the files do not hold is refused, as unsupported
        assert!(
            ed.check_ecl("<< 10200004 {{ D moduleId = 900000000000207008 }}")
                .unwrap_err()
                .starts_with("Unsupported ECL")
        );
    }
}
