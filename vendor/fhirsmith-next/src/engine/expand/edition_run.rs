//! Native-edition set algebra over edition-local `u32` IDs:
//! 1. Adjacent filter includes of one edition, with the excludes of that edition (including
//!    same-edition excluded ValueSet imports as `IdBits`), paged directly as local IDs (`page_ids`).
//! 2. End-to-end `EditionIds` / `EditionPredicate` composition across imported ValueSets, wide
//!    unions, wide intersections, diamond import DAGs, `system + valueSet` intersections, and
//!    same-edition excludes (`direct_compose`, `clause_edition_ids`, `import_size_fast`).
//!
//! Any other compose (annotations, non-edition systems, supplements, mixed editions, or errors)
//! falls back cleanly to the `Vec<Member>` path with identical semantics.
use super::*;
use crate::edition::Id;
use crate::edition::typed::{EditionIdentity, EditionPage, IdBits, IdPredicate};

pub(super) struct Run {
    /// how many includes from `start` the page covers
    pub len: usize,
    pub page: crate::Page,
}

pub(super) struct IdRun {
    /// how many includes from `start` the page covers
    pub len: usize,
    pub page: EditionPage,
}

/// An exact, ordered, deduplicated selection of concept IDs from one native edition
/// (no explicit annotations, stored declarations, or custom per-member views).
pub(super) struct EditionIds {
    pub identity: EditionIdentity,
    pub system: String,
    pub version: String,
    pub ids: Rc<Vec<Id>>,
    pub closed: bool,
    #[allow(dead_code)]
    pub ends: Vec<(usize, bool)>,
}

/// An exact unordered membership predicate over local IDs of one native edition
/// (matching `Node::accepts` for codes of `(identity.path, system, version)`).
pub(super) struct EditionPredicate {
    pub identity: EditionIdentity,
    pub system: String,
    pub version: String,
    pub pred: IdPredicate,
}

/// Excludes the run's codes are tested against: filter-only or whole excludes of its own
/// edition, filter-only or whole excludes of other editions of its system (`foreign`: the
/// version and filters), and codes excluded by code (`codes`: the codes excludes list, and
/// the codes excluded value sets expand to).
struct Excludes<'a> {
    own: Vec<&'a [Value]>,
    foreign: Vec<(&'a str, &'a [Value])>,
    codes: Vec<String>,
    /// an exclude lists codes or names value sets (the per-include path took such a
    /// compose: `page`'s `walk_whole`)
    by_code: bool,
}

/// Whether an exclude of `system` (`version`) that lists codes holds exactly the codes it
/// lists as written: no alias stands for a code and codes are compared case-sensitively
/// (`Clause::accepts`).
fn by_code(n: &Node, system: &str, version: &str) -> bool {
    n.view.case_sensitive(system, ver(version))
        && !n
            .view
            .edition_config(system, version)
            .is_some_and(|e| e.has_aliases())
}

/// Whether a value set or one it imports keeps only active codes (`Node::accepts` decides
/// that in the edition of the code asked about, an expansion in its own edition).
fn any_active(node: &Node, visited: &mut HashSet<NodeId>) -> bool {
    if !visited.insert(node.id) {
        return false;
    }
    node.active
        || node
            .includes
            .iter()
            .chain(&node.excludes)
            .flat_map(|c| &c.imports)
            .any(|child| any_active(child, visited))
}

/// Same-edition `IdBits` for a value-set exclude (`e.system.is_none()`): intersects each
/// imported value set's `EditionPredicate` directly in local IDs without materializing code
/// strings or running `concept_ids`.
fn excluded_import_bits(
    n: &Node,
    e: &Clause,
    target: &EditionIdentity,
    system: &str,
    version: &str,
    missing: &MissingListed,
) -> Tx<Option<IdBits>> {
    if n.versions_match
        || version.is_empty()
        || !e.filters.is_empty()
        || !e.concepts.is_empty()
        || e.imports.is_empty()
    {
        return Ok(None);
    }
    let mut combined: Option<IdBits> = None;
    for child in &e.imports {
        let Some(pred) = imported_predicate(child, missing)? else {
            return Ok(None);
        };
        if pred.identity.path != target.path
            || pred.system != system
            || (!pred.version.is_empty() && pred.version != version)
        {
            return Ok(None);
        }
        let bits = pred
            .pred
            .to_bits(target.edition_total)
            .map_err(TxError::from)?;
        match &mut combined {
            None => combined = Some(bits),
            Some(existing) => existing.intersect_with(&bits),
        }
    }
    Ok(combined)
}

/// The codes of `system` that an exclude of value sets (`e`, no system) takes from a run of
/// `version`: those every imported value set expands to, of that system and of that version
/// or none (`Node::accepts` of each import, as `Node::excluded` asks it). Each value set is
/// expanded once for the request (`MissingListed::imported`). None where membership is not
/// what the expansion lists: versions matched, a run without a version, an active-only
/// value set, a stored expansion that is not closed, or an expansion that fails.
fn excluded_import_codes(
    n: &Node,
    e: &Clause,
    system: &str,
    version: &str,
    missing: &MissingListed,
) -> Tx<Option<Vec<String>>> {
    if n.versions_match
        || version.is_empty()
        || !e.filters.is_empty()
        || !e.concepts.is_empty()
        || !by_code(n, system, version)
        || !by_code(n, system, "")
    {
        return Ok(None);
    }
    let mut codes: Option<HashSet<String>> = None;
    for child in &e.imports {
        if child.stored.is_some() && !child.closed {
            return Ok(None);
        }
        if any_active(child, &mut HashSet::new()) {
            return Ok(None);
        }
        let Ok(selection) = imported_keys(child, None, false, missing) else {
            return Ok(None);
        };
        n.view.check()?;
        let held = selection
            .members
            .iter()
            .filter(|m| {
                m.key.system == system && (m.key.version.is_empty() || m.key.version == version)
            })
            .map(|m| m.key.code.as_str());
        codes = Some(match codes {
            None => held.map(str::to_owned).collect(),
            Some(before) => {
                let held: HashSet<&str> = held.collect();
                before
                    .into_iter()
                    .filter(|c| held.contains(c.as_str()))
                    .collect()
            }
        });
    }
    Ok(codes.map(|c| c.into_iter().collect()))
}

/// The run of includes from `start` that select from one system and version by filters
/// alone, and the excludes that can hold its codes, when every other clause that can hold
/// them is an include before the run (whose codes are in `seen`), an exclude of an edition
/// of the system by filters, whole or by listed codes, or an exclude of value sets. None
/// otherwise.
fn plan<'a>(
    n: &'a Node,
    includes: &[&'a Clause],
    start: usize,
    missing: &MissingListed,
) -> Tx<Option<(usize, Excludes<'a>)>> {
    let first = includes[start];
    let Some(s) = first.system.as_ref() else {
        return Ok(None);
    };
    if !first.resolved() || !n.view.uses_native_edition(s, &first.version) || n.view.is_validation()
    {
        return Ok(None);
    }
    let plain = |c: &Clause| {
        c.system.as_ref() == Some(s)
            && c.version == first.version
            && c.resolved()
            && c.concepts.is_empty()
            && c.imports.is_empty()
            && c.filters.fhir_only().is_some()
    };
    let len = includes[start..].iter().take_while(|c| plain(c)).count();
    // (an include after the run that can hold these codes would need them as repeats)
    if includes[start + len..]
        .iter()
        .any(|c| can_repeat(n, c, s, &first.version))
    {
        return Ok(None);
    }
    let Ok(edition) = n.view.version(s, ver(&first.version)) else {
        return Ok(None);
    };
    let mut excludes = Excludes {
        own: Vec::new(),
        foreign: Vec::new(),
        codes: Vec::new(),
        by_code: false,
    };
    for e in &n.excludes {
        if !e.resolved() {
            return Ok(None);
        }
        let Some(es) = &e.system else {
            // a value set exclude: the codes its value sets expand to (FHIRsmith
            // tx/workers/expand.js excludeValueSet), not their membership, which differs
            // where a value set takes a whole system (SNOMED CT lists active codes only)
            match excluded_import_codes(n, e, s, &first.version, missing)? {
                Some(codes) => {
                    excludes.by_code = true;
                    excludes.codes.extend(codes);
                    continue;
                }
                None => return Ok(None),
            }
        };
        if es != s {
            continue;
        }
        // an exclude of another version of the system does not apply to these codes,
        // unless the compose says versions match (`Clause::accepts`, `Node::excluded`)
        if !n.versions_match
            && !(first.version.is_empty() || e.version.is_empty() || first.version == e.version)
        {
            continue;
        }
        let (true, Some(fhir)) = (e.imports.is_empty(), e.filters.fhir_only()) else {
            return Ok(None);
        };
        if !e.concepts.is_empty() {
            // listed codes exclude those codes, whatever edition lists them
            if !fhir.is_empty() || !by_code(n, s, &first.version) || !by_code(n, s, &e.version) {
                return Ok(None);
            }
            excludes.by_code = true;
            excludes.codes.extend(e.concepts.listed().iter().cloned());
            continue;
        }
        let Ok(other) = n.view.version(s, ver(&e.version)) else {
            return Ok(None);
        };
        if other == edition {
            // (no filter: every code of the edition)
            excludes.own.push(fhir);
        } else if n.view.uses_native_edition(s, &e.version) {
            excludes.foreign.push((e.version.as_str(), fhir));
        } else {
            return Ok(None);
        }
    }
    // (a single include without excludes or repeats is paged by `page` already, when no
    // exclude names its system: one of another version, which does not apply to it, still
    // sends `direct` to the per-include path)
    if excludes.own.is_empty()
        && excludes.foreign.is_empty()
        && excludes.codes.is_empty()
        && len < 2
        && !includes[..start]
            .iter()
            .any(|c| can_repeat(n, c, s, &first.version))
        && !n.excludes.iter().any(|e| can_contain(e, s))
    {
        return Ok(None);
    }
    Ok(Some((len, excludes)))
}

/// The page of the run from `start` as edition-local IDs, or None to take the per-include
/// path. `seen`: the identities of the codes earlier includes supplied.
#[allow(clippy::too_many_arguments)]
pub(super) fn page_ids(
    n: &Node,
    includes: &[&Clause],
    start: usize,
    active: bool,
    seen: &KeySet,
    missing: &MissingListed,
    offset: usize,
    count: usize,
) -> Tx<Option<IdRun>> {
    let Some((len, excludes)) = plan(n, includes, start, missing)? else {
        return Ok(None);
    };
    let first = includes[start];
    let s = first.system.as_ref().unwrap();
    let clauses: Vec<&[Value]> = includes[start..start + len]
        .iter()
        .map(|c| {
            c.filters
                .fhir_only()
                .expect("the run takes includes of ordinary filters only")
        })
        .collect();
    // (the identities of the codes kept: when versions match or `doing_version` is false,
    // `Node::identity` clears `k.version`, so any code an earlier include took from `s`
    // matches regardless of `first.version`)
    let prior: Vec<String> = seen
        .iter()
        .filter(|k| {
            &k.system == s && (n.versions_match || !n.doing_version || k.version == first.version)
        })
        .map(|k| k.code.clone())
        .collect();
    let _span = crate::trace::span(crate::trace::Kind::Set, Some(s), || {
        format!(
            "union of {len} selections less {} excludes and {} codes, as concept ids",
            excludes.own.len() + excludes.foreign.len(),
            excludes.codes.len()
        )
    });
    match n.view.page_union_excluding_ids(
        s,
        ver(&first.version),
        &clauses,
        &excludes.own,
        &excludes.foreign,
        &excludes.codes,
        // A whole-system include is walked from its roots where the per-include path walks
        // it (`clause_keys`), for the composes that path took before excludes of other
        // editions, listed codes and value sets came here; without them the run keeps the
        // edition's own page order, as it always has (the two orders differ when another
        // version is named elsewhere).
        (!excludes.foreign.is_empty() || excludes.by_code) && !provider_selects(n),
        active || n.active,
        &prior,
        offset,
        count,
    ) {
        Ok(Some(page)) => Ok(Some(IdRun { len, page })),
        // (the per-include path reports what fails, as it always has)
        Ok(None) | Err(_) => Ok(None),
    }
}

/// Partial-compose run (`page` returning code strings directly when earlier includes
/// already populated `members`).
#[allow(clippy::too_many_arguments)]
pub(super) fn page(
    n: &Node,
    includes: &[&Clause],
    start: usize,
    active: bool,
    seen: &KeySet,
    missing: &MissingListed,
    offset: usize,
    count: usize,
) -> Tx<Option<Run>> {
    let Some((len, excludes)) = plan(n, includes, start, missing)? else {
        return Ok(None);
    };
    let first = includes[start];
    let s = first.system.as_ref().unwrap();
    let clauses: Vec<&[Value]> = includes[start..start + len]
        .iter()
        .map(|c| {
            c.filters
                .fhir_only()
                .expect("the run takes includes of ordinary filters only")
        })
        .collect();
    let prior: Vec<String> = seen
        .iter()
        .filter(|k| {
            &k.system == s && (n.versions_match || !n.doing_version || k.version == first.version)
        })
        .map(|k| k.code.clone())
        .collect();
    match n.view.page_union_excluding(
        s,
        ver(&first.version),
        &clauses,
        &excludes.own,
        &excludes.foreign,
        &excludes.codes,
        (!excludes.foreign.is_empty() || excludes.by_code) && !provider_selects(n),
        active || n.active,
        &prior,
        offset,
        count,
    ) {
        Ok(Some(page)) => Ok(Some(Run { len, page })),
        Ok(None) | Err(_) => Ok(None),
    }
}

/// Memoized unordered membership predicate for an imported `Node` (exact match to
/// `Node::accepts` for codes of the node's single native edition).
pub(super) fn imported_predicate(
    node: &Node,
    missing: &MissingListed,
) -> Tx<Option<Rc<EditionPredicate>>> {
    let key = node.id;
    if let Some(found) = missing.imported_preds.borrow().get(&key) {
        return found.clone();
    }
    let computed = node_predicate(node, missing).map(|opt| opt.map(Rc::new));
    missing
        .imported_preds
        .borrow_mut()
        .insert(key, computed.clone());
    computed
}

/// Memoized ordered `EditionIds` for an imported `Node` (for `text.is_none()`).
pub(super) fn imported_edition_ids(
    node: &Node,
    active: bool,
    missing: &MissingListed,
) -> Tx<Option<Rc<EditionIds>>> {
    let key = (node.id, active);
    if let Some(found) = missing.imported_ids.borrow().get(&key) {
        crate::trace::count("importsReusedInRequest");
        return found.clone();
    }
    let computed = node_edition_ids(node, active, missing);
    missing
        .imported_ids
        .borrow_mut()
        .insert(key, computed.clone());
    computed
}

/// Fast import size check: single native filter leaves use O(1) `page_ids(..., 0, 0)`,
/// and single-edition composite imports use memoized `EditionIds` (never converting to
/// `String` codes). Returns `Ok(None)` when the node needs the general `imported_keys` path.
pub(super) fn import_size_fast(
    node: &Node,
    active: bool,
    missing: &MissingListed,
) -> Tx<Option<usize>> {
    if node.stored.is_none()
        && node.excludes.is_empty()
        && let [only] = &node.includes[..]
        && let Some(system) = &only.system
        && only.concepts.is_empty()
        && only.imports.is_empty()
        && let Some(fhir) = only.filters.fhir_only()
        && only.resolved()
        && let Some(p) = node
            .view
            .page_ids(
                system,
                ver(&only.version),
                fhir,
                active || node.active,
                None,
                0,
                0,
            )
            .map_err(|e| only.locate(e))?
    {
        return Ok(Some(p.total));
    }
    Ok(imported_edition_ids(node, active, missing)?.map(|ed| ed.ids.len()))
}

/// Exact `IdBits` for an exclude clause `e` of `n` relative to `(target, sys, version)`.
/// - `Ok(None)`: cannot represent in same-edition IDs (caller falls back to `Vec<Member>`).
/// - `Ok(Some(None))`: excludes zero concepts of `(sys, version)`.
/// - `Ok(Some(Some(bits)))`: exact excluded IDs in `target`.
fn exclude_clause_bits(
    n: &Node,
    e: &Clause,
    target: &EditionIdentity,
    sys: &str,
    version: &str,
    missing: &MissingListed,
) -> Tx<Option<Option<IdBits>>> {
    if !e.resolved() {
        return Ok(None);
    }
    let Some(es) = &e.system else {
        // ValueSet-only exclude
        if !e.filters.is_empty() || !e.concepts.is_empty() || e.imports.is_empty() {
            return Ok(None);
        }
        return match excluded_import_bits(n, e, target, sys, version, missing)? {
            Some(bits) => Ok(Some(Some(bits))),
            None => Ok(None),
        };
    };
    if es != sys {
        return Ok(Some(None));
    }
    if !n.versions_match && !(version.is_empty() || e.version.is_empty() || version == e.version) {
        return Ok(Some(None));
    }
    let Some(eid) = n.view.native_edition_identity(es, ver(&e.version))? else {
        return Ok(None);
    };
    if eid.path != target.path {
        return Ok(None);
    }
    let (fhir, ext) = e.filters.split();
    let mut bits = if !e.concepts.is_empty() {
        let listed: Vec<String> = e.concepts.listed().iter().cloned().collect();
        let Some(b) = n
            .view
            .edition_listed_id_bits(es, ver(&e.version), &listed, false)?
        else {
            return Ok(None);
        };
        if !fhir.is_empty() {
            let Some(fp) = n
                .view
                .edition_filter_predicate(es, ver(&e.version), fhir, false)?
            else {
                return Ok(None);
            };
            let fb = fp.to_bits(target.edition_total).map_err(TxError::from)?;
            let mut b = b;
            b.intersect_with(&fb);
            b
        } else {
            b
        }
    } else {
        let Some(fp) = n
            .view
            .edition_filter_predicate(es, ver(&e.version), fhir, false)?
        else {
            return Ok(None);
        };
        fp.to_bits(target.edition_total).map_err(TxError::from)?
    };
    if !ext.is_empty() {
        for ef in ext {
            let ResolvedExt::Edition { path, ids } =
                ef.resolve(&n.view, es, ver(&e.version), Some(missing))?
            else {
                return Ok(None);
            };
            if path != target.path {
                return Ok(None);
            }
            let eb = IdPredicate::Set {
                set: std::sync::Arc::new((*ids).clone()),
                max_id: target.edition_total as Id,
            }
            .to_bits(target.edition_total)
            .map_err(TxError::from)?;
            bits.intersect_with(&eb);
        }
    }
    for child in &e.imports {
        let Some(cp) = imported_predicate(child, missing)? else {
            return Ok(None);
        };
        if cp.identity.path != target.path
            || cp.system != sys
            || (!cp.version.is_empty() && !version.is_empty() && cp.version != version)
        {
            return Ok(None);
        }
        let cb = cp
            .pred
            .to_bits(target.edition_total)
            .map_err(TxError::from)?;
        bits.intersect_with(&cb);
    }
    Ok(Some(Some(bits)))
}

fn node_predicate(node: &Node, missing: &MissingListed) -> Tx<Option<EditionPredicate>> {
    if node.stored.is_some()
        || node.includes.is_empty()
        || node.view.is_validation()
        || !node.deferred.is_empty()
    {
        return Ok(None);
    }
    node.view.check()?;
    // Fast path 1: single native filter leaf with no excludes (O(1) closure blob probe!)
    if node.excludes.is_empty()
        && let [c] = node.includes.as_slice()
        && c.resolved()
        && c.concepts.is_empty()
        && c.imports.is_empty()
        && let Some(fhir) = c.filters.fhir_only()
        && let Some(s) = &c.system
    {
        let Some(identity) = node.view.native_edition_identity(s, ver(&c.version))? else {
            return Ok(None);
        };
        let Some(pred) =
            node.view
                .edition_filter_predicate(s, ver(&c.version), fhir, node.active)?
        else {
            return Ok(None);
        };
        return Ok(Some(EditionPredicate {
            identity,
            system: s.clone(),
            version: c.version.clone(),
            pred,
        }));
    }
    // Fast path 2: single pass-through import with no excludes (zero-copy!)
    if node.excludes.is_empty()
        && let [c] = node.includes.as_slice()
        && c.system.is_none()
        && c.concepts.is_empty()
        && let [child] = c.imports.as_slice()
    {
        let Some(cp) = imported_predicate(child, missing)? else {
            return Ok(None);
        };
        let bits = cp
            .pred
            .to_bits(cp.identity.edition_total)
            .map_err(TxError::from)?;
        let max_id = cp.identity.edition_total as Id;
        return Ok(Some(EditionPredicate {
            identity: cp.identity.clone(),
            system: cp.system.clone(),
            version: cp.version.clone(),
            pred: IdPredicate::Bits { bits, max_id },
        }));
    }
    // General single-edition compose (unions, intersections, diamonds, excludes)
    let mut target: Option<(EditionIdentity, String, String)> = None;
    let mut combined: Option<IdBits> = None;
    for c in &node.includes {
        if !c.resolved() {
            return Ok(None);
        }
        let mut clause_bits: Option<IdBits> = None;
        let (fhir, ext) = c.filters.split();
        if let Some(s) = &c.system {
            let Some(identity) = node.view.native_edition_identity(s, ver(&c.version))? else {
                return Ok(None);
            };
            match &target {
                None => target = Some((identity.clone(), s.clone(), c.version.clone())),
                Some((tid, ts, tv)) if tid.path == identity.path && ts == s && tv == &c.version => {
                }
                _ => return Ok(None),
            }
            if !c.concepts.is_empty() {
                let listed: Vec<String> = c.concepts.listed().iter().cloned().collect();
                let Some(mut b) =
                    node.view
                        .edition_listed_id_bits(s, ver(&c.version), &listed, node.active)?
                else {
                    return Ok(None);
                };
                if !fhir.is_empty() {
                    let Some(fp) = node.view.edition_filter_predicate(
                        s,
                        ver(&c.version),
                        fhir,
                        node.active,
                    )?
                    else {
                        return Ok(None);
                    };
                    let fb = fp.to_bits(identity.edition_total).map_err(TxError::from)?;
                    b.intersect_with(&fb);
                }
                clause_bits = Some(b);
            } else {
                let Some(fp) =
                    node.view
                        .edition_filter_predicate(s, ver(&c.version), fhir, node.active)?
                else {
                    return Ok(None);
                };
                clause_bits = Some(fp.to_bits(identity.edition_total).map_err(TxError::from)?);
            }
            if !ext.is_empty() {
                for ef in ext {
                    let ResolvedExt::Edition { path, ids } =
                        ef.resolve(&node.view, s, ver(&c.version), Some(missing))?
                    else {
                        return Ok(None);
                    };
                    if path != identity.path {
                        return Ok(None);
                    }
                    let eb = IdPredicate::Set {
                        set: std::sync::Arc::new((*ids).clone()),
                        max_id: if node.active {
                            identity.edition_active as Id
                        } else {
                            identity.edition_total as Id
                        },
                    }
                    .to_bits(identity.edition_total)
                    .map_err(TxError::from)?;
                    match &mut clause_bits {
                        None => clause_bits = Some(eb),
                        Some(b) => b.intersect_with(&eb),
                    }
                }
            }
        }
        for child in &c.imports {
            let Some(cp) = imported_predicate(child, missing)? else {
                return Ok(None);
            };
            match &target {
                None => {
                    target = Some((cp.identity.clone(), cp.system.clone(), cp.version.clone()));
                }
                Some((tid, ts, tv))
                    if tid.path == cp.identity.path && ts == &cp.system && tv == &cp.version => {}
                _ => return Ok(None),
            }
            let cb = cp
                .pred
                .to_bits(cp.identity.edition_total)
                .map_err(TxError::from)?;
            match &mut clause_bits {
                None => clause_bits = Some(cb),
                Some(b) => b.intersect_with(&cb),
            }
        }
        if let Some(cb) = clause_bits {
            match &mut combined {
                None => combined = Some(cb),
                Some(all) => all.union_with(&cb),
            }
        }
    }
    let (Some((target_id, target_sys, target_ver)), Some(mut combined)) = (target, combined) else {
        return Ok(None);
    };
    for e in &node.excludes {
        match exclude_clause_bits(node, e, &target_id, &target_sys, &target_ver, missing)? {
            None => return Ok(None),
            Some(None) => {}
            Some(Some(excl)) => combined.subtract_with(&excl),
        }
    }
    let max_id = target_id.edition_total as Id;
    Ok(Some(EditionPredicate {
        identity: target_id,
        system: target_sys,
        version: target_ver,
        pred: IdPredicate::Bits {
            bits: combined,
            max_id,
        },
    }))
}

/// Static closedness of `clause` without enumerating codes (`Ok(None)` if indeterminate).
fn clause_static_closed(node: &Node, c: &Clause) -> Tx<Option<bool>> {
    if !c.resolved() {
        return Ok(None);
    }
    if !c.concepts.is_empty() {
        return Ok(Some(true));
    }
    if !c.imports.is_empty() {
        let Some(s) = &c.system else {
            return Ok(Some(true));
        };
        return closed_by_filters(node, c, s);
    }
    let Some(s) = &c.system else {
        return Ok(None);
    };
    closed_by_filters(node, c, s)
}

/// Whether a clause's own filters leave its selection closed: extended filters alone select
/// from a closed set; otherwise the ordinary filters decide.
fn closed_by_filters(node: &Node, c: &Clause, s: &str) -> Tx<Option<bool>> {
    match c.filters.plan() {
        FilterPlan::Extended { fhir: [], .. } => Ok(Some(true)),
        FilterPlan::Whole => node
            .view
            .edition_selection_closed_fast(s, ver(&c.version), &[]),
        FilterPlan::Fhir(fhir) | FilterPlan::Extended { fhir, .. } => node
            .view
            .edition_selection_closed_fast(s, ver(&c.version), fhir),
    }
}

/// Static closedness of `node` (matching `Selection::closed` from `keys()`) without
/// enumerating codes.
fn node_static_closed(node: &Node) -> Tx<Option<bool>> {
    if node.stored.is_some() {
        return Ok(Some(node.closed));
    }
    if !node.deferred.is_empty() {
        return Ok(None);
    }
    let mut closed = true;
    for c in node.ordered_includes() {
        let Some(cl) = clause_static_closed(node, c)? else {
            return Ok(None);
        };
        closed &= cl;
    }
    closed &= excludes_closed(node)?;
    Ok(Some(closed))
}

/// Whether `node` or any import inside it contains a whole-system include (`filters.is_empty()`),
/// where enumeration (`page`: active-only for SNOMED CT) differs from `Node::accepts`.
fn has_whole_system_include(node: &Node, visited: &mut HashSet<NodeId>) -> bool {
    if !visited.insert(node.id) {
        return false;
    }
    if node.stored.is_some() {
        return true;
    }
    node.includes.iter().any(|c| {
        (c.system.is_some() && !c.has_filters() && c.concepts.is_empty())
            || c.imports
                .iter()
                .any(|child| has_whole_system_include(child, visited))
    })
}

/// Whether `child` is a single resolved native filter leaf whose filters and `IMPORT_LIMIT`
/// were already validated by `import_size_fast` (so it cannot error on membership test).
fn is_validated_native_leaf(child: &Node) -> bool {
    child.stored.is_none()
        && child.excludes.is_empty()
        && child.deferred.is_empty()
        && matches!(
            child.includes.as_slice(),
            [only] if only.resolved()
                && only.concepts.is_empty()
                && only.imports.is_empty()
                && only.filters.fhir_only().is_some()
                && only.system.as_deref().is_some_and(|s| {
                    child.view.uses_native_edition(s, &only.version)
                        && child.view.expansion_limit(s, &only.version) == 0
                })
        )
}

/// Run the exact `EXPAND_POLICY.import_limit` refusal check over `c.imports` (when `text.is_none()`).
/// Returns `Ok(true)` if all imports passed and are `EditionIds`-compatible, `Ok(false)` if
/// any import needs the fallback path, or `Err(too_costly)` if an import exceeds `import_limit`.
fn check_clause_imports_limit(
    c: &Clause,
    import_active: bool,
    missing: &MissingListed,
) -> Tx<bool> {
    for child in &c.imports {
        check_import_budget(child, import_active, None).map_err(|e| c.locate(e))?;
        match import_size_fast(child, import_active, missing) {
            Ok(Some(size)) => {
                check_import_budget(child, import_active, Some(size)).map_err(|e| c.locate(e))?;
            }
            // Defer non-edition nodes and errors to the general `clause_keys` path.
            Ok(None) | Err(_) => return Ok(false),
        }
    }
    Ok(true)
}

/// Evaluate one include clause `c` of `n` (with `text == None`) as ordered `EditionIds`.
/// Returns `Ok(None)` when the clause cannot stay purely in one native edition's ID space.
pub(super) fn clause_edition_ids(
    n: &Node,
    c: &Clause,
    active: bool,
    missing: &MissingListed,
) -> Tx<Option<Rc<EditionIds>>> {
    if !c.resolved() || !c.concepts.is_empty() || n.view.is_validation() {
        return Ok(None);
    }
    let import_active = active;
    let eff_active = active || n.active;
    if !c.imports.is_empty() && !check_clause_imports_limit(c, import_active, missing)? {
        return Ok(None);
    }
    // Pure native system clause (no imports, no concepts)
    if c.imports.is_empty() {
        let Some(s) = &c.system else {
            return Ok(None);
        };
        let Some(identity) = n.view.native_edition_identity(s, ver(&c.version))? else {
            return Ok(None);
        };
        let (fhir, ext) = c.filters.split();
        if !ext.is_empty() {
            let mut seed: Option<crate::edition::Set> = None;
            for ef in ext {
                let ResolvedExt::Edition { path, ids } =
                    ef.resolve(&n.view, s, ver(&c.version), Some(missing))?
                else {
                    return Ok(None);
                };
                if path != identity.path {
                    return Ok(None);
                }
                seed = Some(match seed {
                    None => (*ids).clone(),
                    Some(existing) => &existing & ids.as_ref(),
                });
            }
            let ed_set = seed.unwrap_or_default();
            let Some(p) = n
                .view
                .page_ids_within(
                    s,
                    ver(&c.version),
                    &ed_set,
                    fhir,
                    eff_active,
                    None,
                    0,
                    EXPAND_POLICY.max_walk_keys + 1,
                )
                .map_err(|e| c.locate(e))?
            else {
                return Ok(None);
            };
            check_walk(p.total)?;
            return Ok(Some(Rc::new(EditionIds {
                identity,
                system: s.clone(),
                version: c.version.clone(),
                ids: Rc::new(p.ids),
                closed: p.closed,
                ends: vec![],
            })));
        }
        let usual = if fhir.is_empty() && !provider_selects(n) {
            n.view
                .usual_whole_page_ids(
                    s,
                    ver(&c.version),
                    eff_active,
                    0,
                    EXPAND_POLICY.max_walk_keys + 1,
                )
                .map_err(|e| c.locate(e))?
        } else {
            None
        };
        let p = match usual {
            Some(p) => p,
            None => match n
                .view
                .page_ids(
                    s,
                    ver(&c.version),
                    fhir,
                    eff_active,
                    None,
                    0,
                    EXPAND_POLICY.max_walk_keys + 1,
                )
                .map_err(|e| c.locate(e))?
            {
                Some(p) => p,
                None => return Ok(None),
            },
        };
        check_walk(p.total)?;
        return Ok(Some(Rc::new(EditionIds {
            identity,
            system: s.clone(),
            version: c.version.clone(),
            ids: Rc::new(p.ids),
            closed: p.closed,
            ends: vec![],
        })));
    }
    // Single-import pass-through (zero-copy `Rc<Vec<Id>>`!)
    if c.system.is_none()
        && let [only] = c.imports.as_slice()
    {
        let Some(child_ids) = imported_edition_ids(only, import_active, missing)? else {
            return Ok(None);
        };
        if child_ids.closed {
            return Ok(Some(child_ids));
        }
        return Ok(Some(Rc::new(EditionIds {
            identity: child_ids.identity.clone(),
            system: child_ids.system.clone(),
            version: child_ids.version.clone(),
            ids: child_ids.ids.clone(),
            closed: true,
            ends: vec![],
        })));
    }
    // General intersection (`valueSet` + optional `system` + optional `filters`)
    let Some(fhir) = c.filters.fhir_only() else {
        return Ok(None);
    };
    let mut import_closed = Vec::with_capacity(c.imports.len());
    for child in &c.imports {
        let Some(cl) = node_static_closed(child)? else {
            return Ok(None);
        };
        import_closed.push(cl);
    }
    let mut driver_import: Option<usize> = import_closed.iter().position(|&cl| cl).or(Some(0));
    if driver_import.is_some_and(|i| !import_closed[i])
        && let Some(s) = &c.system
        && n.view
            .edition_selection_closed_fast(s, ver(&c.version), fhir)?
            == Some(true)
    {
        driver_import = None;
    }
    let driver: Rc<EditionIds> = match driver_import {
        Some(idx) => {
            let Some(d) = imported_edition_ids(&c.imports[idx], import_active, missing)? else {
                return Ok(None);
            };
            d
        }
        None => {
            let Some(s) = &c.system else {
                return Ok(None);
            };
            let Some(identity) = n.view.native_edition_identity(s, ver(&c.version))? else {
                return Ok(None);
            };
            let usual = if fhir.is_empty() && !provider_selects(n) {
                n.view
                    .usual_whole_page_ids(
                        s,
                        ver(&c.version),
                        eff_active,
                        0,
                        EXPAND_POLICY.max_walk_keys + 1,
                    )
                    .map_err(|e| c.locate(e))?
            } else {
                None
            };
            let p = match usual {
                Some(p) => p,
                None => match n
                    .view
                    .page_ids(
                        s,
                        ver(&c.version),
                        fhir,
                        eff_active,
                        None,
                        0,
                        EXPAND_POLICY.max_walk_keys + 1,
                    )
                    .map_err(|e| c.locate(e))?
                {
                    Some(p) => p,
                    None => return Ok(None),
                },
            };
            check_walk(p.total)?;
            Rc::new(EditionIds {
                identity,
                system: s.clone(),
                version: c.version.clone(),
                ids: Rc::new(p.ids),
                closed: p.closed,
                ends: vec![],
            })
        }
    };
    let final_closed = match &c.system {
        Some(s) if driver_import.is_some() => {
            let Some(cl) = n
                .view
                .edition_selection_closed_fast(s, ver(&c.version), fhir)
                .map_err(|e| c.locate(e))?
            else {
                return Ok(None);
            };
            cl
        }
        Some(_) => driver.closed,
        None => true,
    };
    let mut candidates: Vec<Id> = (*driver.ids).clone();
    // Apply include's own system & filters once as a bitmap / predicate (not per code!)
    if driver_import.is_some()
        && let Some(s) = &c.system
    {
        if s != &driver.system || (!driver.version.is_empty() && c.version != driver.version) {
            candidates.clear();
        } else if !fhir.is_empty() {
            let Some(sys_id) = n.view.native_edition_identity(s, ver(&c.version))? else {
                return Ok(None);
            };
            if sys_id.path != driver.identity.path {
                return Ok(None);
            }
            let Some(sys_pred) = n
                .view
                .edition_filter_predicate(s, ver(&c.version), fhir, false)
                .map_err(|e| c.locate(e))?
            else {
                return Ok(None);
            };
            if candidates.len() > 1024 {
                let bits = sys_pred
                    .to_bits(driver.identity.edition_total)
                    .map_err(TxError::from)?;
                candidates.retain(|&id| bits.get(id));
            } else {
                let mut kept = Vec::with_capacity(candidates.len());
                for (i, id) in candidates.into_iter().enumerate() {
                    if i % 256 == 0 {
                        n.view.check()?;
                    }
                    if sys_pred.accepts(id).map_err(TxError::from)? {
                        kept.push(id);
                    }
                }
                candidates = kept;
            }
        }
    }
    // Apply every non-driver import as an unordered `EditionPredicate`, short-circuiting
    // once `candidates` is empty if all remaining imports are already-validated native leaves.
    for (j, child) in c.imports.iter().enumerate() {
        if Some(j) == driver_import {
            continue;
        }
        if candidates.is_empty() && is_validated_native_leaf(child) {
            continue;
        }
        let Some(pred) = imported_predicate(child, missing)? else {
            return Ok(None);
        };
        if candidates.is_empty() {
            continue;
        }
        if pred.system != driver.system
            || (!pred.version.is_empty()
                && !driver.version.is_empty()
                && pred.version != driver.version)
        {
            candidates.clear();
            continue;
        }
        if pred.identity.path != driver.identity.path {
            return Ok(None);
        }
        if candidates.len() > 1024 {
            let bits = pred
                .pred
                .to_bits(driver.identity.edition_total)
                .map_err(TxError::from)?;
            candidates.retain(|&id| bits.get(id));
        } else {
            let mut kept = Vec::with_capacity(candidates.len());
            for (i, id) in candidates.into_iter().enumerate() {
                if i % 256 == 0 {
                    n.view.check()?;
                }
                if pred.pred.accepts(id).map_err(TxError::from)? {
                    kept.push(id);
                }
            }
            candidates = kept;
        }
    }
    // Preserve exact `SYSTEM_ORDER_LIMIT` (4,096) system-order sorting for `system + valueSet`
    if driver_import.is_some()
        && candidates.len() > 1
        && let Some(s) = &c.system
        && !fhir.is_empty()
        && let Ok(Some(size)) = n
            .view
            .page_ids(s, ver(&c.version), fhir, eff_active, None, 0, 0)
        && size.total <= EXPAND_POLICY.system_order_limit
        && let Some(order) = n
            .view
            .page_ids(
                s,
                ver(&c.version),
                fhir,
                eff_active,
                None,
                0,
                size.total + 1,
            )
            .map_err(|e| c.locate(e))?
    {
        let rank: HashMap<Id, usize> = order
            .ids
            .iter()
            .enumerate()
            .map(|(i, &id)| (id, i))
            .collect();
        candidates.sort_by_key(|id| rank.get(id).copied().unwrap_or(usize::MAX));
    }
    // Compose's own `inactive = false` filters codes taken from an import of `c.system`
    if driver_import.is_some() && c.system.is_some() && eff_active && !import_active {
        let max_active = driver.identity.edition_active;
        candidates.retain(|&id| (id as usize) <= max_active);
    }
    Ok(Some(Rc::new(EditionIds {
        identity: driver.identity.clone(),
        system: driver.system.clone(),
        version: driver.version.clone(),
        ids: Rc::new(candidates),
        closed: final_closed,
        ends: vec![],
    })))
}

/// Evaluate an entire `Node` (typically an imported ValueSet) as ordered `EditionIds`.
fn node_edition_ids(
    node: &Node,
    active: bool,
    missing: &MissingListed,
) -> Tx<Option<Rc<EditionIds>>> {
    if node.stored.is_some()
        || node.includes.is_empty()
        || node.view.is_validation()
        || !node.deferred.is_empty()
    {
        return Ok(None);
    }
    node.view.check()?;
    check_excluded_imports(node, None, active, missing)?;
    // Single include, no excludes: zero-copy pass-through
    if node.excludes.is_empty()
        && let [only] = node.includes.as_slice()
    {
        let Some(ed) = clause_edition_ids(node, only, active, missing)? else {
            return Ok(None);
        };
        check_walk(ed.ids.len())?;
        return Ok(Some(ed));
    }
    let mut target: Option<(EditionIdentity, String, String)> = None;
    let mut seen: Option<IdBits> = None;
    let mut excluded: Option<IdBits> = None;
    let mut out: Vec<Id> = Vec::new();
    let mut ends: Vec<(usize, bool)> = Vec::new();
    let mut closed = true;
    for c in node.ordered_includes() {
        node.view.check()?;
        let Some(ced) = clause_edition_ids(node, c, active, missing)? else {
            return Ok(None);
        };
        match &target {
            None => {
                let tid = ced.identity.clone();
                let ts = ced.system.clone();
                let tv = ced.version.clone();
                if !node.excludes.is_empty() {
                    let mut excl_bits = IdBits::new(tid.edition_total);
                    let mut any_excl = false;
                    for e in &node.excludes {
                        match exclude_clause_bits(node, e, &tid, &ts, &tv, missing)? {
                            None => return Ok(None),
                            Some(None) => {}
                            Some(Some(b)) => {
                                excl_bits.union_with(&b);
                                any_excl = true;
                            }
                        }
                    }
                    if any_excl {
                        excluded = Some(excl_bits);
                    }
                }
                seen = Some(IdBits::new(tid.edition_total));
                target = Some((tid, ts, tv));
            }
            Some((tid, ts, tv))
                if tid.path == ced.identity.path && ts == &ced.system && tv == &ced.version => {}
            _ => return Ok(None),
        }
        let seen_bits = seen.as_mut().unwrap();
        for (i, &id) in ced.ids.iter().enumerate() {
            if i % 4096 == 0 {
                node.view.check()?;
            }
            if !seen_bits.insert(id) || excluded.as_ref().is_some_and(|e| e.get(id)) {
                continue;
            }
            check_walk(out.len() + 1)?;
            out.push(id);
        }
        closed &= ced.closed;
        ends.push((out.len(), closed));
    }
    let Some((identity, system, version)) = target else {
        return Ok(None);
    };
    closed &= excludes_closed(node)?;
    Ok(Some(Rc::new(EditionIds {
        identity,
        system,
        version,
        ids: Rc::new(out),
        closed,
        ends,
    })))
}

/// Try to page a pure single-import pass-through chain (`root -> v1 -> ... -> leaf_filter`)
/// directly at the leaf (`offset..offset+count`) without sorting all IDs of the leaf.
fn direct_passthrough_chain(
    n: &Node,
    offset: usize,
    count: usize,
    active: bool,
    missing: &MissingListed,
) -> Tx<Option<(Selection, usize)>> {
    if !n.excludes.is_empty() {
        return Ok(None);
    }
    let [root_clause] = n.includes.as_slice() else {
        return Ok(None);
    };
    if root_clause.system.is_some() || !root_clause.concepts.is_empty() {
        return Ok(None);
    }
    let [first_child] = root_clause.imports.as_slice() else {
        return Ok(None);
    };
    // Walk down the pass-through chain while verifying each hop is a pure single-import.
    let mut hops: Vec<(&Clause, &Node)> = vec![(root_clause, first_child)];
    let mut cur: &Node = first_child;
    loop {
        if cur.stored.is_some()
            || !cur.excludes.is_empty()
            || !cur.deferred.is_empty()
            || cur.includes.len() != 1
        {
            return Ok(None);
        }
        let c = &cur.includes[0];
        if !c.concepts.is_empty() {
            return Ok(None);
        }
        if c.system.is_none() && c.imports.len() == 1 {
            let next = &c.imports[0];
            hops.push((c, next));
            cur = next;
        } else if let Some(s) = &c.system
            && c.imports.is_empty()
            && let Some(fhir) = c.filters.fhir_only()
            && c.resolved()
        {
            // Reached the single native filter leaf!
            let Some(root_id) = n.view.native_edition_identity(s, ver(&c.version))? else {
                return Ok(None);
            };
            let Some(leaf_id) = cur.view.native_edition_identity(s, ver(&c.version))? else {
                return Ok(None);
            };
            if root_id.path != leaf_id.path {
                return Ok(None);
            }
            // Check `whole_system` outermost-first, then `IMPORT_LIMIT` on the innermost
            // imported value set (matching recursive `import_size` refusal naming).
            let leaf_active = active || cur.active;
            let leaf_count = match cur
                .view
                .page_ids(s, ver(&c.version), fhir, leaf_active, None, 0, 0)
                .map_err(|e| c.locate(e))?
            {
                Some(p) => p.total,
                None => return Ok(None),
            };
            for (clause, child) in &hops {
                check_import_budget(child, active, None).map_err(|e| clause.locate(e))?;
            }
            let (clause, child) = hops.last().unwrap();
            check_import_budget(child, active, Some(leaf_count)).map_err(|e| clause.locate(e))?;
            // Page only `offset..offset+count` directly from the leaf edition!
            let usual = if fhir.is_empty() && !provider_selects(cur) {
                cur.view
                    .usual_whole_page_ids(s, ver(&c.version), leaf_active, offset, count)
                    .map_err(|e| c.locate(e))?
            } else {
                None
            };
            let p = match usual {
                Some(p) => p,
                None => match cur
                    .view
                    .page_ids(s, ver(&c.version), fhir, leaf_active, None, offset, count)
                    .map_err(|e| c.locate(e))?
                {
                    Some(p) => p,
                    None => return Ok(None),
                },
            };
            let _ = missing;
            let total = p.total;
            return Ok(Some((
                Selection {
                    members: vec![],
                    edition_rows: Some(EditionPageRows {
                        system: s.clone(),
                        version: c.version.clone(),
                        ids: p.ids,
                    }),
                    // Root clause has `system: None`, so its expansion is always closed.
                    closed: true,
                    ends: vec![(total, true)],
                    touched_systems: if total > 0 {
                        vec![(s.clone(), c.version.clone())]
                    } else {
                        vec![]
                    },
                },
                total,
            )));
        } else {
            return Ok(None);
        }
    }
}

/// Where an include of `direct_compose` takes its codes from, as far as that is known
/// without listing them.
#[derive(Clone)]
enum Source<'a> {
    /// `clause_edition_ids` gives nothing for it
    Declines,
    Unknown,
    /// the file and system of the one native edition it lists
    Edition(std::path::PathBuf, &'a str),
}

/// Imported value sets' `Source`s, each found once (an import graph can reach one by many
/// paths).
type Sources<'a> = HashMap<NodeId, Source<'a>>;

/// A root include's `Source`: a system include's edition, or that of the value set a
/// single-import include passes through. Only what `direct_compose` itself declines is
/// `Declines`; what lies inside an imported value set is at most `Unknown`, since a page
/// already full can take such an include without listing it.
fn clause_source<'a>(n: &Node, c: &'a Clause, known: &mut Sources<'a>) -> Tx<Source<'a>> {
    if !c.resolved() || !c.concepts.is_empty() {
        return Ok(Source::Declines);
    }
    if c.imports.is_empty() {
        let Some(s) = &c.system else {
            return Ok(Source::Declines);
        };
        return Ok(match n.view.native_edition_identity(s, ver(&c.version))? {
            Some(identity) => Source::Edition(identity.path, s),
            None => Source::Declines,
        });
    }
    if c.system.is_none()
        && let [only] = c.imports.as_slice()
    {
        return node_source(only, known);
    }
    Ok(Source::Unknown)
}

/// An imported value set's `Source`: the edition its includes share, `Declines` when two of
/// them list different editions (`node_edition_ids` declines it).
fn node_source<'a>(node: &'a Node, known: &mut Sources<'a>) -> Tx<Source<'a>> {
    let key = node.id;
    if let Some(found) = known.get(&key) {
        return Ok(found.clone());
    }
    // (a value set met again while it is being decided adds nothing)
    known.insert(key, Source::Unknown);
    let mut shared: Option<(std::path::PathBuf, &str)> = None;
    let mut found = Source::Unknown;
    for c in &node.includes {
        if let Source::Edition(path, system) = clause_source(node, c, known)? {
            match &shared {
                None => shared = Some((path, system)),
                Some((p, s)) if *p == path && *s == system => {}
                Some(_) => {
                    found = Source::Declines;
                    break;
                }
            }
        }
    }
    if let (Source::Unknown, Some((path, system))) = (&found, shared) {
        found = Source::Edition(path, system);
    }
    known.insert(key, found.clone());
    Ok(found)
}

/// End-to-end single-edition `EditionIds` composition for root `$expand` composes that
/// include imported ValueSets (wide unions, wide intersections, diamonds, `system + valueSet`,
/// chains, and same-edition excludes). Returns `Ok(None)` to fall back to `direct()`'s
/// per-include loop for mixed editions, supplements, annotations, or non-edition providers.
pub(super) fn direct_compose(
    n: &Node,
    offset: usize,
    count: usize,
    active: bool,
    text: Option<&str>,
    missing: &MissingListed,
) -> Tx<Option<(Selection, usize)>> {
    if text.is_some()
        || n.stored.is_some()
        || n.includes.is_empty()
        || n.view.is_validation()
        || !n.includes.iter().any(|c| !c.imports.is_empty())
    {
        return Ok(None);
    }
    if let Some(hit) = direct_passthrough_chain(n, offset, count, active, missing)? {
        return Ok(Some(hit));
    }
    // (decline before listing any include when one of them can never be listed here, or two
    // take codes from different editions: the loop below would list the others in full first)
    let mut source: Option<(std::path::PathBuf, &str)> = None;
    let mut known = Sources::new();
    for c in &n.includes {
        match clause_source(n, c, &mut known)? {
            Source::Declines => return Ok(None),
            Source::Unknown => {}
            Source::Edition(path, system) => match &source {
                None => source = Some((path, system)),
                Some((p, s)) if *p == path && *s == system => {}
                Some(_) => return Ok(None),
            },
        }
    }
    let includes = n.ordered_includes();
    let mut target: Option<(EditionIdentity, String, String)> = None;
    let mut seen: Option<IdBits> = None;
    let mut excluded: Option<IdBits> = None;
    let mut page_ids: Vec<Id> = Vec::with_capacity(count.min(4096));
    let mut total = 0usize;
    let mut closed = true;
    let mut ends: Vec<(usize, bool)> = Vec::with_capacity(includes.len());

    for c in includes {
        n.view.check()?;
        // Post-page-full fast path: when the page is already full and the remaining include
        // is a single-import (no whole-system SNOMED leaf, not an edition with unlisted concepts: its
        // predicate is not kept within it, `filter_predicate`), count newly-set bits
        // directly from its unordered `EditionPredicate` without sorting or allocating `Vec<Id>`.
        if page_ids.len() == count
            && let Some((tid, ts, tv)) = &target
            && !tid.unlisted
            && c.resolved()
            && c.system.is_none()
            && c.concepts.is_empty()
            && let [only] = c.imports.as_slice()
            && is_validated_native_leaf(only)
            && !has_whole_system_include(only, &mut HashSet::new())
        {
            if !check_clause_imports_limit(c, active, missing)? {
                return Ok(None);
            }
            if let Some(pred) = imported_predicate(only, missing)?
                && pred.identity.path == tid.path
                && pred.system == *ts
                && pred.version == *tv
            {
                let limit = if active {
                    tid.edition_active as Id
                } else {
                    tid.edition_total as Id
                };
                let added = pred
                    .pred
                    .union_excluding_count_new(seen.as_mut().unwrap(), excluded.as_ref(), limit)
                    .map_err(TxError::from)?;
                total += added;
                check_walk(total)?;
                // Imports-only clause is always closed (`closed &= true`).
                ends.push((total, closed));
                continue;
            }
        }
        // (an include too costly to list here is left to the per-include path, which pages an
        // include no other include can repeat codes of without listing it)
        let ced = match clause_edition_ids(n, c, active, missing) {
            Err(e) if e.code == "too-costly" => return Ok(None),
            ced => ced?,
        };
        let Some(ced) = ced else {
            return Ok(None);
        };
        match &target {
            None => {
                let tid = ced.identity.clone();
                let ts = ced.system.clone();
                let tv = ced.version.clone();
                if !n.excludes.is_empty() {
                    let mut excl_bits = IdBits::new(tid.edition_total);
                    let mut any_excl = false;
                    for e in &n.excludes {
                        match exclude_clause_bits(n, e, &tid, &ts, &tv, missing)? {
                            None => return Ok(None),
                            Some(None) => {}
                            Some(Some(b)) => {
                                excl_bits.union_with(&b);
                                any_excl = true;
                            }
                        }
                    }
                    if any_excl {
                        excluded = Some(excl_bits);
                    }
                }
                seen = Some(IdBits::new(tid.edition_total));
                target = Some((tid, ts, tv));
            }
            Some((tid, ts, tv))
                if tid.path == ced.identity.path && ts == &ced.system && tv == &ced.version => {}
            _ => return Ok(None),
        }
        let seen_bits = seen.as_mut().unwrap();
        for (i, &id) in ced.ids.iter().enumerate() {
            if i % 4096 == 0 {
                n.view.check()?;
            }
            if !seen_bits.insert(id) || excluded.as_ref().is_some_and(|e| e.get(id)) {
                continue;
            }
            check_walk(total + 1)?;
            if total >= offset && page_ids.len() < count {
                page_ids.push(id);
            }
            total += 1;
        }
        closed &= ced.closed;
        ends.push((total, closed));
    }
    let Some((_, system, version)) = target else {
        return Ok(None);
    };
    Ok(Some((
        Selection {
            members: vec![],
            edition_rows: Some(EditionPageRows {
                system: system.clone(),
                version: version.clone(),
                ids: page_ids,
            }),
            closed,
            ends,
            touched_systems: if total > 0 {
                vec![(system, version)]
            } else {
                vec![]
            },
        },
        total,
    )))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Catalog;
    use std::collections::{BTreeMap, BTreeSet};
    use std::path::Path;
    use std::sync::Arc;

    fn make_synthetic_edition(path: &Path) {
        make_synthetic_edition_of(path, crate::edition::LOINC);
    }

    fn make_synthetic_edition_of(path: &Path, uri: &str) {
        let db = crate::edition::typed::create_test_edition(
            path,
            uri,
            90,
            80,
            |id| format!("L{id:03}"),
            |id| Some(format!("Term {id}")),
            &[],
        );
        db.execute_batch(
            "INSERT INTO property(id,cs_id,code,shape,fhir_type,subject_kind) VALUES
                (1,1,'CLASS','literal','string','concept'),
                (2,1,'SCALE_TYP','literal','string','concept');",
        )
        .unwrap();
        let mut ins = db
            .prepare("INSERT INTO literal(subject_id,property_id,group_id,value,active) VALUES(?1,?2,0,?3,1)")
            .unwrap();
        for id in 1u32..=90 {
            let class = match id % 4 {
                0 => "A",
                1 => "B",
                2 => "C",
                _ => "D",
            };
            ins.execute(rusqlite::params![id, 1, class]).unwrap();
            let part = if id % 3 == 0 { "P1" } else { "P2" };
            ins.execute(rusqlite::params![id, 2, part]).unwrap();
            // Add an extra overlapping class on multiples of 6 so sets overlap.
            if id % 6 == 0 {
                ins.execute(rusqlite::params![id, 1, "B"]).unwrap();
            }
        }
        drop(ins);
        index_literals(&db);
    }

    /// The edition's literal value sets (`ix_set` kind 5), which its filters read: without
    /// them every `property = value` filter selects nothing.
    fn index_literals(db: &rusqlite::Connection) {
        // (the filter rows: every property, and the concept, by every operator)
        db.execute_batch(
            r#"INSERT INTO filter(code,operators,reads)
                 SELECT code,'["=","in","not-in","exists","regex"]',json_quote(code) FROM property
                 WHERE shape IN ('literal','link') AND code NOT IN (SELECT code FROM filter WHERE code IS NOT NULL);
               INSERT INTO filter(code,operators,reads)
                 SELECT c,'["=","in","not-in","is-a","is-not-a","descendent-of","descendent-leaf","child-of","generalizes"]','"concept"'
                 FROM (SELECT 'concept' AS c UNION SELECT 'code') WHERE c NOT IN (SELECT code FROM filter WHERE code IS NOT NULL);"#,
        )
        .unwrap();
        db.execute("DELETE FROM ix_set WHERE kind=5", []).unwrap();
        let mut sets: BTreeMap<(i64, String), Vec<u16>> = BTreeMap::new();
        let mut stmt = db
            .prepare("SELECT property_id,value,subject_id FROM literal ORDER BY subject_id")
            .unwrap();
        let rows = stmt
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
            .unwrap();
        for row in rows {
            let (property, value, id): (i64, String, u16) = row.unwrap();
            sets.entry((property, value)).or_default().push(id);
        }
        for ((property, value), ids) in sets {
            // (a Roaring bitmap of one array container)
            let mut blob = Vec::new();
            blob.extend(12346u32.to_le_bytes());
            blob.extend(1u32.to_le_bytes());
            blob.extend(0u16.to_le_bytes());
            blob.extend((ids.len() as u16 - 1).to_le_bytes());
            blob.extend(16u32.to_le_bytes());
            for id in &ids {
                blob.extend(id.to_le_bytes());
            }
            db.execute(
                "INSERT INTO ix_set VALUES(5,?1,2,?2,?3,?4)",
                rusqlite::params![property, value, ids.len(), blob],
            )
            .unwrap();
        }
    }

    fn vs(url: &str, compose: Value) -> Value {
        json!({
            "resourceType": "ValueSet",
            "url": url,
            "version": "1",
            "status": "active",
            "compose": compose,
        })
    }

    fn prop_filter(prop: &str, val: &str) -> Value {
        json!({"property": prop, "op": "=", "value": val})
    }

    #[test]
    fn edition_ids_compose_unions_intersections_diamonds_excludes_and_ordering() {
        let dir = tempfile::tempdir().unwrap();
        let db_path = dir.path().join("loinc-synth.db");
        make_synthetic_edition(&db_path);

        let sys = crate::edition::LOINC;
        let resources = vec![
            vs(
                "urn:vs:a",
                json!({"include": [{"system": sys, "filter": [prop_filter("CLASS", "A")]}]}),
            ),
            vs(
                "urn:vs:b",
                json!({"include": [{"system": sys, "filter": [prop_filter("CLASS", "B")]}]}),
            ),
            vs(
                "urn:vs:c",
                json!({"include": [{"system": sys, "filter": [prop_filter("CLASS", "C")]}]}),
            ),
            vs(
                "urn:vs:p1",
                json!({"include": [{"system": sys, "filter": [prop_filter("SCALE_TYP", "P1")]}]}),
            ),
            // Pass-through chain: chain2 -> chain1 -> urn:vs:a
            vs(
                "urn:vs:chain1",
                json!({"include": [{"valueSet": ["urn:vs:a"]}]}),
            ),
            vs(
                "urn:vs:chain2",
                json!({"include": [{"valueSet": ["urn:vs:chain1"]}]}),
            ),
            // 3-level diamond DAG
            vs(
                "urn:vs:d1-0",
                json!({"include": [{"valueSet": ["urn:vs:a"]}, {"valueSet": ["urn:vs:b"]}]}),
            ),
            vs(
                "urn:vs:d1-1",
                json!({"include": [{"valueSet": ["urn:vs:a"]}, {"valueSet": ["urn:vs:b"]}]}),
            ),
            vs(
                "urn:vs:d2-0",
                json!({"include": [{"valueSet": ["urn:vs:d1-0"]}, {"valueSet": ["urn:vs:d1-1"]}]}),
            ),
            vs(
                "urn:vs:d2-1",
                json!({"include": [{"valueSet": ["urn:vs:d1-0"]}, {"valueSet": ["urn:vs:d1-1"]}]}),
            ),
            // Wide union (3 imports)
            vs(
                "urn:vs:union",
                json!({"include": [{"valueSet": ["urn:vs:a"]}, {"valueSet": ["urn:vs:b"]}, {"valueSet": ["urn:vs:c"]}]}),
            ),
            // Intersection of two imports
            vs(
                "urn:vs:intersect",
                json!({"include": [{"valueSet": ["urn:vs:b", "urn:vs:p1"]}]}),
            ),
            // Disjoint intersection (short-circuits empty)
            vs(
                "urn:vs:intersect-empty",
                json!({"include": [{"valueSet": ["urn:vs:a", "urn:vs:c"]}]}),
            ),
            // system + filter + valueSet intersection
            vs(
                "urn:vs:sys-and-import",
                json!({"include": [{"system": sys, "filter": [prop_filter("SCALE_TYP", "P1")], "valueSet": ["urn:vs:chain1"]}]}),
            ),
            // Diamond root
            vs(
                "urn:vs:diamond",
                json!({"include": [{"valueSet": ["urn:vs:d2-0"]}, {"valueSet": ["urn:vs:d2-1"]}]}),
            ),
            // Union minus excluded imported ValueSet
            vs(
                "urn:vs:union-excl-import",
                json!({
                    "include": [{"valueSet": ["urn:vs:a"]}, {"valueSet": ["urn:vs:b"]}],
                    "exclude": [{"valueSet": ["urn:vs:p1"]}]
                }),
            ),
            // Filter include minus excluded imported ValueSet (`edition_run::page_ids`)
            vs(
                "urn:vs:filter-excl-import",
                json!({
                    "include": [{"system": sys, "filter": [prop_filter("CLASS", "B")]}],
                    "exclude": [{"valueSet": ["urn:vs:p1"]}]
                }),
            ),
        ];

        let catalog = Arc::new(Catalog::load(vec![db_path], resources).unwrap());
        let cases = [
            "urn:vs:chain2",
            "urn:vs:union",
            "urn:vs:intersect",
            "urn:vs:intersect-empty",
            "urn:vs:sys-and-import",
            "urn:vs:diamond",
            "urn:vs:union-excl-import",
            "urn:vs:filter-excl-import",
        ];

        for url in cases {
            for active in [false, true] {
                for (offset, count) in [(0usize, 5usize), (3, 7), (0, 100), (0, 0)] {
                    let _scope = crate::edition::typed::RequestScope::start(false);
                    let params = parameters(vec![
                        part("url", "valueUri", url),
                        part("offset", "valueInteger", offset as i64),
                        part("count", "valueInteger", count as i64),
                        part("activeOnly", "valueBoolean", active),
                    ]);
                    let view = catalog.view(vec![], &params).for_expansion();
                    let (_, node) = root(&view, &params, false).unwrap();
                    let mut missing = MissingListed::default();
                    missing.collect(&node, &mut HashSet::new()).unwrap();

                    // Reference from `keys()` (Vec<Member>)
                    let expected = keys(&node, None, active, &missing).unwrap();
                    let expected_codes: Vec<&str> = expected
                        .members
                        .iter()
                        .skip(offset)
                        .take(count)
                        .map(|m| m.key.code.as_str())
                        .collect();

                    // Direct (`EditionIds`) path via `expand()` (Value & FlatPage)
                    let mut flat_slot: Option<FlatPage> = None;
                    let expanded_val = expand(&view, &params, None).unwrap();
                    let expanded_flat = expand(&view, &params, Some(&mut flat_slot)).unwrap();
                    let got_codes: Vec<&str> = list(&expanded_val["expansion"], "contains")
                        .iter()
                        .map(|r| r["code"].as_str().unwrap())
                        .collect();
                    assert_eq!(
                        got_codes, expected_codes,
                        "mismatch for url={url} active={active} offset={offset} count={count}"
                    );
                    if !url.contains("excl-import") {
                        assert_eq!(
                            expanded_val["expansion"]["total"].as_u64(),
                            Some(expected.members.len() as u64),
                            "total mismatch for url={url} active={active}"
                        );
                    }
                    // Verify FlatPage::EditionDisplays serializes byte-identically to Value.
                    if let Some(fp) = flat_slot {
                        let flat_contains = serde_json::to_string(&fp).unwrap();
                        let val_contains =
                            serde_json::to_string(&expanded_val["expansion"]["contains"]).unwrap();
                        assert_eq!(
                            flat_contains, val_contains,
                            "flat wire bytes differ for url={url} active={active} offset={offset} count={count}"
                        );
                        assert!(expanded_flat["expansion"]["contains"].is_null());
                    }
                }
            }
        }
    }

    /// Composes of imported value sets checked against each clause's members read from the
    /// edition files with plain SQL (not through the server's own selection code): imports
    /// of two editions of a system and of another system, a supplement in force, excludes of
    /// another version, of listed codes and of value sets, and whole-system imports.
    #[test]
    fn edition_ids_composes_match_sql_membership() {
        type Members = BTreeSet<(String, String)>;
        let dir = tempfile::tempdir().unwrap();
        let (v1, v2, other) = (
            dir.path().join("classes-v1.db"),
            dir.path().join("classes-v2.db"),
            dir.path().join("other.db"),
        );
        let sys = "urn:test:classes";
        make_synthetic_edition_of(&v1, sys);
        make_synthetic_edition_of(&v2, sys);
        rusqlite::Connection::open(&v1)
            .unwrap()
            .execute("UPDATE code_system SET version='1.0'", [])
            .unwrap();
        // (the second edition: version 2.0, and concepts 1-10 of another class)
        let db = rusqlite::Connection::open(&v2).unwrap();
        db.execute_batch(
            "UPDATE code_system SET version='2.0';
             DELETE FROM literal WHERE property_id=1 AND subject_id<=10;
             INSERT INTO literal(subject_id,property_id,group_id,value,active) SELECT id,1,0,'E',1 FROM concept WHERE id<=10;",
        )
        .unwrap();
        index_literals(&db);
        drop(db);
        crate::edition::typed::create_test_edition(
            &other,
            "urn:test:other",
            12,
            10,
            |id| format!("O{id:02}"),
            |id| Some(format!("Other {id}")),
            &[],
        );
        // the members of CLASS = `class` (any class when None), as SQL reads them
        let sql = |path: &Path, class: Option<&str>, active: bool| -> Members {
            let db = rusqlite::Connection::open(path).unwrap();
            let mut stmt = db
                .prepare(
                    "SELECT s.version,c.code FROM concept c JOIN code_system s ON s.cs_id=c.cs_id WHERE (?1 IS NULL OR EXISTS(SELECT 1 FROM literal l
                       WHERE l.subject_id=c.id AND l.property_id=1 AND l.value=?1))
                       AND (c.active=1 OR NOT ?2)",
                )
                .unwrap();
            stmt.query_map(rusqlite::params![class, active], |r| {
                Ok((r.get(0)?, r.get(1)?))
            })
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap()
        };
        let class = |version: &str, c: &str| json!({"system": sys, "version": version, "filter": [prop_filter("CLASS", c)]});
        let resources = vec![
            vs("urn:vs:a1", json!({"include": [class("1.0", "A")]})),
            vs("urn:vs:b1", json!({"include": [class("1.0", "B")]})),
            vs("urn:vs:b2", json!({"include": [class("2.0", "B")]})),
            vs("urn:vs:e2", json!({"include": [class("2.0", "E")]})),
            vs(
                "urn:vs:whole1",
                json!({"include": [{"system": sys, "version": "1.0"}]}),
            ),
            vs(
                "urn:vs:other",
                json!({"include": [{"system": "urn:test:other"}]}),
            ),
            json!({"resourceType": "CodeSystem", "url": "urn:cs:names", "version": "1",
                "status": "active", "content": "supplement", "supplements": format!("{sys}|1.0"),
                "concept": [{"code": "L004", "designation": [{"language": "fr", "value": "Terme"}]}]}),
        ];
        let catalog = Arc::new(
            Catalog::load(vec![v1.clone(), v2.clone(), other.clone()], resources).unwrap(),
        );
        let union = |sets: &[&Members]| -> Members {
            sets.iter().flat_map(|s| s.iter().cloned()).collect()
        };
        for active in [false, true] {
            let (a1, b1) = (sql(&v1, Some("A"), active), sql(&v1, Some("B"), active));
            let e2 = sql(&v2, Some("E"), active);
            let (whole1, other_all) = (sql(&v1, None, active), sql(&other, None, active));
            let listed: Members = ["L004", "L008", "L012"]
                .map(|c| ("1.0".to_owned(), c.to_owned()))
                .into();
            // (name, compose, other parameters, members, whether the total is given: an
            // exclude of value sets leaves it out, as 9173fc0 does)
            let cases: Vec<(&str, Value, Vec<Value>, Members, bool)> = vec![
                (
                    "imports of one edition",
                    json!({"include": [{"valueSet": ["urn:vs:a1"]}, {"valueSet": ["urn:vs:b1"]}]}),
                    vec![],
                    union(&[&a1, &b1]),
                    true,
                ),
                (
                    "imports of another system",
                    json!({"include": [{"valueSet": ["urn:vs:a1"]}, {"valueSet": ["urn:vs:other"]}]}),
                    vec![],
                    union(&[&a1, &other_all]),
                    true,
                ),
                (
                    "an import and a system of another edition",
                    json!({"include": [{"valueSet": ["urn:vs:a1"]}, {"system": "urn:test:other"}]}),
                    vec![],
                    union(&[&a1, &other_all]),
                    true,
                ),
                (
                    "imports of two editions",
                    json!({"include": [{"valueSet": ["urn:vs:a1"]}, {"valueSet": ["urn:vs:e2"]}]}),
                    vec![],
                    union(&[&a1, &e2]),
                    true,
                ),
                (
                    "imports with a supplement in force",
                    json!({"include": [{"valueSet": ["urn:vs:a1"]}, {"valueSet": ["urn:vs:b1"]}]}),
                    vec![part("useSupplement", "valueCanonical", "urn:cs:names|1")],
                    union(&[&a1, &b1]),
                    true,
                ),
                (
                    "an exclude of another version",
                    json!({"include": [{"valueSet": ["urn:vs:a1"]}, {"valueSet": ["urn:vs:b1"]}],
                        "exclude": [class("2.0", "B")]}),
                    vec![],
                    union(&[&a1, &b1]),
                    true,
                ),
                (
                    "an exclude of its own version",
                    json!({"include": [{"valueSet": ["urn:vs:a1"]}, {"valueSet": ["urn:vs:b1"]}],
                        "exclude": [class("1.0", "B")]}),
                    vec![],
                    a1.difference(&b1).cloned().collect(),
                    true,
                ),
                (
                    "imports less an imported value set",
                    json!({"include": [{"valueSet": ["urn:vs:a1"]}, {"valueSet": ["urn:vs:b1"]}],
                        "exclude": [{"valueSet": ["urn:vs:a1"]}]}),
                    vec![],
                    b1.difference(&a1).cloned().collect(),
                    false,
                ),
                (
                    "a filter less an imported value set",
                    json!({"include": [class("1.0", "B")], "exclude": [{"valueSet": ["urn:vs:a1"]}]}),
                    vec![],
                    b1.difference(&a1).cloned().collect(),
                    false,
                ),
                (
                    "an exclude of a value set of another version",
                    json!({"include": [{"valueSet": ["urn:vs:b1"]}],
                        "exclude": [{"valueSet": ["urn:vs:b2"]}]}),
                    vec![],
                    b1.clone(),
                    false,
                ),
                (
                    "an exclude of listed codes",
                    json!({"include": [{"valueSet": ["urn:vs:a1"]}, {"valueSet": ["urn:vs:b1"]}],
                        "exclude": [{"system": sys, "version": "1.0",
                            "concept": [{"code": "L004"}, {"code": "L008"}, {"code": "L012"}]}]}),
                    vec![],
                    union(&[&a1, &b1]).difference(&listed).cloned().collect(),
                    true,
                ),
                (
                    "a whole-system import less an imported value set",
                    json!({"include": [{"valueSet": ["urn:vs:whole1"]}],
                        "exclude": [{"valueSet": ["urn:vs:a1"]}]}),
                    vec![],
                    whole1.difference(&a1).cloned().collect(),
                    false,
                ),
                (
                    "a whole-system import and a filter",
                    json!({"include": [{"valueSet": ["urn:vs:whole1"]}, class("1.0", "B")]}),
                    vec![],
                    whole1.clone(),
                    true,
                ),
            ];
            for (name, compose, extra, expected, has_total) in cases {
                let _scope = crate::edition::typed::RequestScope::start(false);
                let mut p = vec![
                    json!({"name": "valueSet", "resource": vs("urn:vs:root", compose)}),
                    part("count", "valueInteger", 1000),
                    part("activeOnly", "valueBoolean", active),
                ];
                p.extend(extra);
                let params = parameters(p);
                let view = catalog.view(vec![], &params).for_expansion();
                let out = expand(&view, &params, None).unwrap();
                let got: Vec<(String, String)> = list(&out["expansion"], "contains")
                    .iter()
                    .map(|r| {
                        let version = r["version"].as_str().unwrap_or_default();
                        (version.to_owned(), r["code"].as_str().unwrap().to_owned())
                    })
                    .collect();
                // (rows name their version only where the expansion has codes of two)
                let expected: Members = if got.iter().any(|(version, _)| !version.is_empty()) {
                    expected
                } else {
                    expected
                        .into_iter()
                        .map(|(_, code)| (String::new(), code))
                        .collect()
                };
                assert_eq!(got.len(), expected.len(), "{name} active={active}: {got:?}");
                assert_eq!(
                    got.into_iter().collect::<BTreeSet<_>>(),
                    expected,
                    "{name} active={active}"
                );
                assert_eq!(
                    out["expansion"]["total"].as_u64(),
                    has_total.then_some(expected.len() as u64),
                    "{name} active={active}"
                );
            }
        }
    }

    #[test]
    fn listed_include_followed_by_edition_filter_deduplicates_when_not_doing_version() {
        // Task 266 Bug P2 (hl7-eu/base-r5, FHIR R5 core ValueSet/body-site):
        // include[0] lists explicit concepts from a native edition, followed by include[1]
        // filtering the same edition (`doing_version == false`). `Node::identity` clears
        // `k.version` in `seen`, so `edition_run::page` must include `!n.doing_version` when
        // collecting `prior` codes; otherwise overlapping concepts are emitted twice.
        let dir = tempfile::tempdir().unwrap();
        let sys = "urn:test:r5-body-site";
        let ed = dir.path().join("ed1.db");
        make_synthetic_edition_of(&ed, sys);
        let vs_body_site = vs(
            "urn:vs:body-site-like",
            json!({
                "include": [
                    {
                        "system": sys,
                        "concept": [{"code": "L002"}, {"code": "L004"}]
                    },
                    {
                        "system": sys,
                        "filter": [prop_filter("CLASS", "A")]
                    }
                ]
            }),
        );
        let catalog = Arc::new(Catalog::load(vec![ed], vec![vs_body_site]).unwrap());
        let _scope = crate::edition::typed::RequestScope::start(false);
        let params = parameters(vec![
            part("url", "valueUri", "urn:vs:body-site-like"),
            part("count", "valueInteger", 100),
            part("offset", "valueInteger", 0),
        ]);
        let view = catalog.view(vec![], &params).for_expansion();
        let out = expand(&view, &params, None).unwrap();
        let codes: Vec<&str> = list(&out["expansion"], "contains")
            .iter()
            .map(|r| r["code"].as_str().unwrap())
            .collect();
        let unique: BTreeSet<&str> = codes.iter().copied().collect();
        assert_eq!(
            codes.len(),
            unique.len(),
            "duplicate codes in paged expansion: {codes:?}"
        );
        assert_eq!(&codes[..2], &["L002", "L004"]);
        assert!(
            codes.len() > 2,
            "expected filter include codes too: {codes:?}"
        );
    }

    #[test]
    #[ignore = "requires pinned International SNOMED edition"]
    fn edition_ids_matches_keys_on_snomed_and_large_page() {
        let dir = crate::edition::test_fixtures_dir();
        let sct_path = dir.join("sct-intl-20250201-lo.db");
        let sct = crate::edition::SCT;
        let isa = |code: &str| json!({"property": "concept", "op": "is-a", "value": code});

        let resources = vec![
            vs(
                "urn:sct:ev",
                json!({"include": [{"system": sct, "filter": [isa("272379006")]}]}),
            ),
            vs(
                "urn:sct:obs",
                json!({"include": [{"system": sct, "filter": [isa("363787002")]}]}),
            ),
            vs(
                "urn:sct:dis",
                json!({"include": [{"system": sct, "filter": [isa("64572001")]}]}),
            ),
            vs(
                "urn:sct:dis1",
                json!({"include": [{"valueSet": ["urn:sct:dis"]}]}),
            ),
            vs(
                "urn:sct:find",
                json!({"include": [{"system": sct, "filter": [isa("404684003")]}]}),
            ),
            vs(
                "urn:sct:find1",
                json!({"include": [{"valueSet": ["urn:sct:find"]}]}),
            ),
            vs(
                "urn:sct:find2",
                json!({"include": [{"valueSet": ["urn:sct:find1"]}]}),
            ),
            // Wide union + diamond
            vs(
                "urn:sct:d1-0",
                json!({"include": [{"valueSet": ["urn:sct:ev"]}, {"valueSet": ["urn:sct:obs"]}]}),
            ),
            vs(
                "urn:sct:d1-1",
                json!({"include": [{"valueSet": ["urn:sct:ev"]}, {"valueSet": ["urn:sct:obs"]}]}),
            ),
            vs(
                "urn:sct:diamond",
                json!({"include": [{"valueSet": ["urn:sct:d1-0"]}, {"valueSet": ["urn:sct:d1-1"]}]}),
            ),
            // system + valueSet intersection
            vs(
                "urn:sct:dis-and-mi",
                json!({"include": [{"system": sct, "filter": [isa("22298006")], "valueSet": ["urn:sct:dis1"]}]}),
            ),
            // Wide intersection (disjoint)
            vs(
                "urn:sct:intersect-empty",
                json!({"include": [{"valueSet": ["urn:sct:ev", "urn:sct:obs"]}]}),
            ),
            // Filter minus imported ValueSet
            vs(
                "urn:sct:root-excl-ev",
                json!({
                    "include": [{"system": sct, "filter": [isa("138875005")]}],
                    "exclude": [{"valueSet": ["urn:sct:ev"]}]
                }),
            ),
            // Too-costly chain: innermost `urn:sct:find|1` must be named in the error
            vs(
                "urn:sct:too-big-chain",
                json!({"include": [{"valueSet": ["urn:sct:find2"]}]}),
            ),
        ];

        for fhirsmith_order in [false, true] {
            let catalog = Arc::new(
                Catalog::load(vec![sct_path.clone()], resources.clone())
                    .unwrap()
                    .with_fhirsmith_expansion_order(fhirsmith_order),
            );

            // 1. Check diamond, system+valueSet, disjoint intersection, filter-minus-import
            for url in [
                "urn:sct:diamond",
                "urn:sct:dis-and-mi",
                "urn:sct:intersect-empty",
                "urn:sct:root-excl-ev",
            ] {
                let _scope = crate::edition::typed::RequestScope::start(false);
                let params = parameters(vec![
                    part("url", "valueUri", url),
                    part("count", "valueInteger", 15),
                ]);
                let view = catalog.view(vec![], &params).for_expansion();
                let mut flat_slot: Option<FlatPage> = None;
                let expanded_val = expand(&view, &params, None).unwrap();
                let _expanded_flat = expand(&view, &params, Some(&mut flat_slot)).unwrap();
                if let Some(fp) = flat_slot {
                    assert_eq!(
                        serde_json::to_string(&fp).unwrap(),
                        serde_json::to_string(&expanded_val["expansion"]["contains"]).unwrap(),
                        "flat vs value mismatch for {url} order={fhirsmith_order}"
                    );
                }
            }

            // 2. Innermost-hop IMPORT_LIMIT refusal in pass-through chain
            {
                let _scope = crate::edition::typed::RequestScope::start(false);
                let params = parameters(vec![
                    part("url", "valueUri", "urn:sct:too-big-chain"),
                    part("count", "valueInteger", 10),
                ]);
                let view = catalog.view(vec![], &params).for_expansion();
                let err = expand(&view, &params, None).unwrap_err();
                assert_eq!(err.code, "too-costly");
                assert!(
                    err.message.contains("urn:sct:find|1"),
                    "expected innermost value set in error, got: {}",
                    err.message
                );
            }

            // 3. >16k page ID hydration (20,000 rows > KEPT_ROWS = 16,384)
            {
                let _scope = crate::edition::typed::RequestScope::start(false);
                let params = parameters(vec![
                    part("url", "valueUri", "urn:sct:find"),
                    part("count", "valueInteger", 20_000),
                    part("__Too-Costly-Threshold", "valueInteger", 100_000),
                ]);
                let view = catalog.view(vec![], &params).for_expansion();
                let mut flat_slot: Option<FlatPage> = None;
                let expanded_val = expand(&view, &params, None).unwrap();
                let _expanded_flat = expand(&view, &params, Some(&mut flat_slot)).unwrap();
                let rows = list(&expanded_val["expansion"], "contains");
                assert_eq!(rows.len(), 20_000);
                if let Some(fp) = flat_slot {
                    assert_eq!(
                        serde_json::to_string(&fp).unwrap(),
                        serde_json::to_string(&expanded_val["expansion"]["contains"]).unwrap(),
                        ">16k page flat vs value mismatch order={fhirsmith_order}"
                    );
                }
            }
        }
    }
}
