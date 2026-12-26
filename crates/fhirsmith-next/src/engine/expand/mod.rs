use super::*;
use crate::fact::{Designation, Extensions, Fact, PropValue, Property, Text};

mod cpt;
mod edition_run;
mod intersection;
mod missing;
mod properties;
mod sort;
mod wire;

use cpt::{cpt_walk, involves_cpt};
pub(super) use missing::MissingListed;
use missing::{attach_issues, imported_keys, push_before_property_declarations, take_imported};
pub(super) use wire::FlatPage;
use wire::{WireDesignation, WireProp, WireRow, nest_wire_rows, normalize_json_decimal};
/// Expansion resource limits governing walk materialization, imported ValueSet sizing,
/// paging walk distance, and system-order sorting.
#[derive(Clone, Copy, Debug)]
pub(super) struct ExpandPolicy {
    /// Ceiling for materialized keys in listed codes, intersections, and duplicate sets.
    /// Native disjoint pages and unions of native filter selections of one edition read
    /// only their page and have no bound.
    pub max_walk_keys: usize,
    /// Maximum codes built for an imported value set (`INTERNAL_DEFAULT_LIMIT`).
    pub import_limit: usize,
    /// Maximum codes walked to reach a page (`walkLimit: INTERNAL_DEFAULT_LIMIT x WALK_LIMIT_FACTOR`).
    pub walk_limit: usize,
    /// Largest filtered selection of an include's code system listed to order codes an import gave it.
    pub system_order_limit: usize,
}

impl Default for ExpandPolicy {
    fn default() -> Self {
        EXPAND_POLICY
    }
}

pub(super) const EXPAND_POLICY: ExpandPolicy = ExpandPolicy {
    max_walk_keys: 600_000,
    import_limit: 100_000,
    walk_limit: 1_000_000,
    system_order_limit: 4_096,
};

fn check_walk(count: usize) -> Tx<()> {
    if count > EXPAND_POLICY.max_walk_keys {
        Err(TxError::new(
            422,
            "too-costly",
            format!(
                "Composition requires materializing more than {} keys",
                EXPAND_POLICY.max_walk_keys
            ),
        ))
    } else {
        Ok(())
    }
}

fn too_costly_import_error(message: String) -> TxError {
    TxError::new(422, "too-costly", message).with_terminology("too-costly", "VALUESET_TOO_COSTLY")
}

/// Enforce `EXPAND_POLICY.import_limit` on an imported ValueSet node: first refuses
/// unindexed whole-system imports, then refuses when `known_size` exceeds the import limit.
/// Pass `known_size: None` to perform only the whole-system refusal check.
pub(super) fn check_import_budget(node: &Node, active: bool, known_size: Option<usize>) -> Tx<()> {
    let too_costly = TooCostly {
        node,
        id: None,
        limit: EXPAND_POLICY.import_limit,
        active,
        ui: false,
    };
    if let Some(message) = too_costly.whole_system() {
        return Err(too_costly_import_error(message));
    }
    if known_size.is_some_and(|size| size > EXPAND_POLICY.import_limit) {
        return Err(too_costly_import_error(
            too_costly.produce(too_costly.versioned()),
        ));
    }
    Ok(())
}
#[derive(Clone)]
struct EditionPageRows {
    system: String,
    version: String,
    ids: Vec<crate::edition::Id>,
}

#[derive(Clone, Default)]
struct Selection {
    members: Vec<Member>,
    /// When the entire page comes from one native edition with no explicit annotations or
    /// custom per-member views, keep its local IDs here and hydrate directly without a
    /// code-string round-trip or `KEPT_ROWS` cliff.
    edition_rows: Option<EditionPageRows>,
    closed: bool,
    /// For a selection walked include by include (`keys`, `direct`): how many codes the walk
    /// has seen after each of `Node::ordered_includes`, and whether the includes so far are
    /// closed; otherwise empty.
    ends: Vec<(usize, bool)>,
    /// `(system, version)` pairs that contributed at least one code during selection (even if
    /// skipped by `offset`/`count`), so non-global supplements on those systems are reported.
    touched_systems: Vec<(String, String)>,
}

impl Selection {
    fn row_len(&self) -> usize {
        self.edition_rows
            .as_ref()
            .map_or(self.members.len(), |r| r.ids.len())
    }
}

/// How many codes an imported value set has: a single selection of one code system is counted
/// by the code system, anything else by its keys.
/// How many codes an imported value set has, and its selection when that was made to
/// count them (the walk reuses it).
/// Expanded values of a nested ValueSet referenced by an extended VCL filter (`of` or
/// set-valued property `in`/`not-in`).
pub(super) enum ExtNodeValues {
    EditionIds(crate::edition::Set),
    Members(Vec<(String, String)>),
}

/// Evaluate a nested ValueSet `node` for an extended VCL filter, enforcing `EXPAND_POLICY.import_limit`,
/// whole-system refusal, and cancellation checks. Keeps same-edition selections in `u32` IDs.
pub(super) fn eval_node_for_ext_filter(
    node: &Node,
    target_edition: Option<&crate::edition::typed::EditionIdentity>,
    _missing: Option<&MissingListed>,
) -> Tx<ExtNodeValues> {
    node.view.check()?;
    // Evaluate the nested filter ValueSet with its own `MissingListed` so unknown listed codes
    // inside `PropIn` / `Of` targets are omitted cleanly (matching JS, which does not fail with
    // 422 or leak `#oo1` warnings from filter-target ValueSets into the outer expansion).
    let mut local_missing = MissingListed::default();
    local_missing.collect(node, &mut HashSet::new())?;
    let missing = &local_missing;
    check_import_budget(node, false, None)?;
    if let Some(fast_size) = edition_run::import_size_fast(node, false, missing)? {
        check_import_budget(node, false, Some(fast_size))?;
        if let Some(target_ed) = target_edition
            && let Some(ed) = edition_run::imported_edition_ids(node, false, missing)?
            && ed.identity.path == target_ed.path
        {
            return Ok(ExtNodeValues::EditionIds(ed.ids.iter().copied().collect()));
        }
    }
    let (size, selected) = import_size(node, false, missing)?;
    check_import_budget(node, false, Some(size))?;
    let sel = match selected {
        Some(s) => s,
        None => imported_keys(node, None, false, missing)?,
    };
    check_import_budget(node, false, Some(sel.members.len()))?;
    Ok(ExtNodeValues::Members(
        sel.members
            .iter()
            .map(|m| (m.key.system.clone(), m.key.code.clone()))
            .collect(),
    ))
}

fn import_size(
    node: &Node,
    active: bool,
    missing: &MissingListed,
) -> Tx<(usize, Option<Rc<Selection>>)> {
    if let Some(total) = edition_run::import_size_fast(node, active, missing)? {
        return Ok((total, None));
    }
    if node.stored.is_none()
        && node.excludes.is_empty()
        && let [only] = &node.includes[..]
        && let Some(system) = &only.system
        && only.concepts.is_empty()
        && only.imports.is_empty()
        && let Some(fhir) = only.filters.fhir_only()
    {
        let total = node
            .view
            .page(
                system,
                ver(&only.version),
                fhir,
                active || node.active,
                None,
                0,
                0,
            )
            .map_err(|e| only.locate(e))?
            .total;
        return Ok((total, None));
    }
    let selected = imported_keys(node, None, active, missing)?;
    Ok((selected.members.len(), Some(selected)))
}
/// FHIRsmith expands a value set an exclude names as it expands an imported one, up to its
/// internal limit of 100,000 codes (tx/workers/expand.js excludeCodes, expandValueSet), and
/// before the includes: an excluded value set of more codes is refused as too costly. (With
/// a text filter the import is not counted, as for an include.)
fn check_excluded_imports(
    node: &Node,
    text: Option<&str>,
    active: bool,
    missing: &MissingListed,
) -> Tx<()> {
    if text.is_some() || node.stored.is_some() {
        return Ok(());
    }
    for child in node.excludes.iter().flat_map(|e| &e.imports) {
        check_import_budget(child, active, None)?;
        match import_size(child, active, missing) {
            Ok((size, _)) => check_import_budget(child, active, Some(size))?,
            // (a value set it imports is too costly: FHIRsmith refuses that one)
            Err(e) if e.code == "too-costly" => return Err(e),
            // (an import that cannot be counted is left to the walk to report)
            _ => {}
        }
    }
    Ok(())
}
fn keys(node: &Node, text: Option<&str>, active: bool, missing: &MissingListed) -> Tx<Selection> {
    let mut has_duplicate = false;
    keys_tracking(node, text, active, missing, &mut has_duplicate)
}
fn keys_tracking(
    node: &Node,
    text: Option<&str>,
    active: bool,
    missing: &MissingListed,
    has_duplicate: &mut bool,
) -> Tx<Selection> {
    node.view.check()?;
    check_excluded_imports(node, text, active, missing)?;
    if let Some(rows) = &node.stored {
        let mut members = rows.clone();
        if text.is_some() || active {
            filter_rows(node, &mut members, text, active)?
        }
        return Ok(Selection {
            members,
            edition_rows: None,
            closed: node.closed,
            ends: vec![],
            ..Default::default()
        });
    }
    let mut seen = KeySet::default();
    let mut members = Vec::new();
    let mut ends = vec![];
    let mut closed = true;
    let mut touched_systems: Vec<(String, String)> = vec![];
    for c in node.ordered_includes() {
        let part = crate::trace::span(crate::trace::Kind::Part, c.system.as_deref(), || {
            format!("include[{}]", c.index())
        });
        let before = members.len();
        let selected = clause_keys(node, c, text, active, missing)?;
        let source = Rc::new(node.view.clone());
        closed &= selected.closed;
        let merge = crate::trace::span(crate::trace::Kind::Set, None, || {
            format!(
                "drop repeats and excluded codes from {} candidates ({} excludes)",
                selected.members.len(),
                node.excludes.len()
            )
        });
        let excluded =
            node.excluded_many(&selected.members.iter().map(|m| &m.key).collect::<Vec<_>>())?;
        for (i, mut m) in selected.members.into_iter().enumerate() {
            if i % 256 == 0 {
                node.view.check()?
            }
            let identity = node.identity(&m.key);
            if excluded
                .as_ref()
                .map_or_else(|| node.excluded(&m.key), |e| Ok(e[i]))?
            {
                continue;
            }
            if seen.contains(&identity) {
                *has_duplicate = true;
                continue;
            }
            check_walk(seen.len() + 1)?;
            seen.insert(identity);
            if !touched_systems
                .iter()
                .any(|(s, v)| s == &m.key.system && v == &m.key.version)
            {
                touched_systems.push((m.key.system.clone(), m.key.version.clone()));
            }
            if m.source.is_none() {
                m.source = Some(source.clone())
            }
            if node.doing_version {
                m.with_version = true;
            }
            members.push(m);
        }
        drop(merge);
        part.note("codesAdded", members.len() - before);
        ends.push((members.len(), closed));
    }
    closed &= excludes_closed(node)?;
    Ok(Selection {
        members,
        edition_rows: None,
        closed,
        ends,
        touched_systems,
    })
}

/// Whether the excludes of a compose leave it closed: an exclude whose filters select an open
/// part of an edition (an open SNOMED CT selection, a CPT `modified = true`) opens the
/// expansion, whatever its includes say, as FHIRsmith `excludeCodes` marks it.
fn excludes_closed(n: &Node) -> Tx<bool> {
    // (an exclude's `of` / property-in-value-set filters only narrow what it removes, so
    // the ordinary filters decide, task 188C)
    fn excluded_by(e: &Clause) -> &[Value] {
        match e.filters.plan() {
            FilterPlan::Whole => &[],
            FilterPlan::Fhir(fhir) | FilterPlan::Extended { fhir, .. } => fhir,
        }
    }
    for e in &n.excludes {
        if let Some(s) = &e.system
            && !n
                .view
                .exclusion_closed(s, ver(&e.version), excluded_by(e))?
        {
            return Ok(false);
        }
    }
    Ok(true)
}

/// Whether `f` is a `concept`/`code` `child-of` filter (tx/cs/cs-cs.js `_handleConceptFilter`).
fn child_of_anchor(fhir: &[Value]) -> Option<&str> {
    let first = fhir.first()?;
    (matches!(field(first, "property"), Some("concept" | "code"))
        && field(first, "op") == Some("child-of"))
    .then(|| field(first, "value"))
    .flatten()
}

/// Reorder a non-native CodeSystem resource's `child-of` results into FHIRsmith's
/// `getChildren()` order (Pass 2 `parent`/`child` property edges before Pass 3 nested concepts).
fn reorder_child_of(
    view: &View,
    system: &str,
    version: &str,
    fhir: &[Value],
    text: Option<&str>,
    codes: &mut Vec<String>,
) -> Tx<()> {
    if text.is_some() || view.has_native_edition(system, version) || codes.len() <= 1 {
        return Ok(());
    }
    let Some(anchor) = child_of_anchor(fhir) else {
        return Ok(());
    };
    let Some(anchor_fact) = view.fact(system, ver(version), anchor)? else {
        return Ok(());
    };
    let remaining: HashSet<&str> = codes.iter().map(String::as_str).collect();
    let mut ordered = Vec::with_capacity(codes.len());
    let mut placed = HashSet::new();
    for prop in anchor_fact.properties() {
        if prop.code() == Some("child")
            && prop.derived()
            && let Some(child) = prop.value_code()
            && remaining.contains(child)
            && placed.insert(child.to_owned())
        {
            ordered.push(child.to_owned());
        }
    }
    for code in codes.iter() {
        if placed.insert(code.clone()) {
            ordered.push(code.clone());
        }
    }
    *codes = ordered;
    Ok(())
}

/// tx/workers/expand.js:1442-1448: whole-system UCUM expands the `ucum-common` special
/// enumeration ValueSet, carrying each listed concept's `display` as an include-concept
/// annotation so `includeDesignations=true` emits its `preferredForLanguage` designation.
/// What [`vs_display_swap`] needs to know of a row besides its member and facts.
struct VsDisplaySwap<'a> {
    /// whether the display chosen is the code system's (not the value set's own, a
    /// designation the include gives, a stored row's or STU3's)
    candidate: bool,
    native: bool,
    listed_display_language: Option<&'a Option<String>>,
    cs_display: Option<&'a str>,
}

/// FHIRsmith d7681bf9, fd98355a, d634e342 (tx/workers/expand.js includeCode,
/// `#sameDisplayLanguage`, listDisplaysFromIncludeConcept): whether the display the value set
/// gives for a code (`compose.include.concept.display`) takes the place of the code system's
/// display, which it does when both are in the same language (a display with no language is
/// in the code system's default language: a code system resource's language, else `en`) and
/// the value set's display is not already one of the code system's displays in the value set's
/// language. `Some(designation)`: it does, and the code system's display is returned as this
/// designation (use SNOMED CT `900000000000549004`, acceptable; its language), or `Some(None)`
/// where the two are the same text.
fn vs_display_swap(
    view: &View,
    node: &Node,
    m: &Member,
    f: &Fact,
    a: &Value,
    row: VsDisplaySwap,
) -> Tx<Option<Option<Designation>>> {
    let (Some(cs_display), Some(vs_display)) = (row.cs_display, field(a, "display")) else {
        return Ok(None);
    };
    if !row.candidate || vs_display.is_empty() {
        return Ok(None);
    }
    let ucum = m.key.system == crate::procedural::UCUM;
    // the language of the code system's display designation
    let cs_language: Option<String> = if ucum && f.localized_designation.is_none() {
        Some("en".into())
    } else if let Some(d) = &f.localized_designation {
        d.language().filter(|l| !l.is_empty()).map(str::to_owned)
    } else if let Some(listed) = row.listed_display_language {
        listed.clone()
    } else if let Some(base) = &f.base_language {
        base.as_deref().filter(|l| !l.is_empty()).map(str::to_owned)
    } else if row.native {
        Some(
            view.edition_default_language(&m.key.system, ver(&m.key.version))?
                .filter(|l| !l.is_empty())
                .unwrap_or_else(|| "en".into()),
        )
    } else {
        Some("en".into())
    };
    let vs_language = node.language.as_deref().filter(|l| !l.is_empty());
    // (listDisplaysFromIncludeConcept: not added where a display of the same text, language
    // and use is there already)
    if vs_language.unwrap_or("") == cs_language.as_deref().unwrap_or("") && vs_display == cs_display
    {
        return Ok(None);
    }
    let default = f.base_language().filter(|l| !l.is_empty()).unwrap_or("en");
    if vs_language.unwrap_or(default) != cs_language.as_deref().unwrap_or(default) {
        return Ok(None);
    }
    if vs_display == cs_display {
        return Ok(Some(None));
    }
    let mut d = Designation::new(Text::copy(cs_display));
    d.set_use(acceptable_use());
    if let Some(language) = cs_language {
        d.set_language(language);
    }
    Ok(Some(Some(d)))
}

/// SNOMED CT `900000000000549004` (acceptable), with no display, as FHIRsmith's
/// `DesignationUse.ACCEPTABLE` (tx/library/designations.js).
fn acceptable_use() -> std::sync::Arc<crate::fact::Coding> {
    static USE: std::sync::LazyLock<std::sync::Arc<crate::fact::Coding>> =
        std::sync::LazyLock::new(|| {
            std::sync::Arc::new(
                crate::fact::Coding::new()
                    .with_system("http://snomed.info/sct")
                    .with_code("900000000000549004"),
            )
        });
    USE.clone()
}

/// The concepts of the value set a grammar-based code system enumerates when expanded whole
/// (FHIRsmith `specialEnumeration`: UCUM's common units, cs-ucum.js; BCP-47's THO Languages,
/// cs-lang.js), by code: their displays are the value set's (expand.js includeCode).
fn ucum_common_annotations(
    view: &View,
    system: &str,
    fhir: &[Value],
    ext_empty: bool,
) -> HashMap<String, Value> {
    let source = match system {
        crate::procedural::UCUM => crate::procedural::UCUM_COMMON,
        crate::procedural::LANG => crate::procedural::LANG_COMMON,
        _ => return HashMap::new(),
    };
    if !fhir.is_empty() || !ext_empty {
        return HashMap::new();
    }
    view.resolve("ValueSet", source, None)
        .map(|common| {
            list(&common["compose"], "include")
                .iter()
                .filter(|inc| field(inc, "system") == Some(system))
                .flat_map(|inc| list(inc, "concept"))
                .filter_map(|concept| Some((field(concept, "code")?.to_owned(), concept)))
                // (a code listed twice: its first entry, as the expansion of the value set
                // keeps it: `/[HPF]` "per high power field", then "per hpf")
                .fold(HashMap::new(), |mut annotations, (code, concept)| {
                    annotations.entry(code).or_insert_with(|| concept.clone());
                    annotations
                })
        })
        .unwrap_or_default()
}

fn clause_keys(
    n: &Node,
    c: &Clause,
    text: Option<&str>,
    active: bool,
    missing: &MissingListed,
) -> Tx<Selection> {
    clause_keys_unlocated(n, c, text, active, missing).map_err(|e| c.locate(e))
}
fn clause_keys_unlocated(
    n: &Node,
    c: &Clause,
    text: Option<&str>,
    active: bool,
    missing: &MissingListed,
) -> Tx<Selection> {
    if text.is_none()
        && !c.imports.is_empty()
        && c.concepts.is_empty()
        && let Some(ed) = edition_run::clause_edition_ids(n, c, active, missing)?
    {
        let codes = n
            .view
            .edition_codes_of(&ed.system, ver(&ed.version), &ed.ids)?;
        let members = codes
            .into_iter()
            .map(|code| {
                Member::plain(Key {
                    system: ed.system.clone(),
                    version: ed.version.clone(),
                    code,
                })
            })
            .collect();
        return Ok(Selection {
            members,
            edition_rows: None,
            closed: ed.closed,
            ends: vec![],
            ..Default::default()
        });
    }
    // `active` is the request's activeOnly (inherited by every import); the compose's own
    // `inactive = false` (`n.active`) applies to the codes this include takes from its code
    // system, not to an imported value set, which FHIRsmith expands on its own with its own
    // compose (tx/workers/expand.js includeCodes / importValueSet, excludeInactives(source)).
    let import_active = active;
    let active = active || n.active;
    // The include's ordinary filters, and its `of` / property-in-value-set filters, which
    // are applied beside them (by the edition seed below, else code by code).
    let (fhir, ext) = c.filters.split();
    // FHIRsmith expands an imported value set on its own, up to its internal limit of
    // 100,000 codes (tx/workers/expand.js expandValueSet, INTERNAL_DEFAULT_LIMIT): an import
    // of more codes is refused as too costly, whatever the paging, a whole system, a filtered
    // selection or an import of an import (a text filter narrows the imported expansion
    // first).
    let mut counted: Vec<Option<Rc<Selection>>> = Vec::new();
    for child in c.imports.iter().filter(|_| text.is_none()) {
        check_import_budget(child, import_active, None)?;
        // (an import that cannot be counted is left to the walk to report)
        let counting = crate::trace::span(crate::trace::Kind::Set, None, || {
            format!(
                "count import {} (limit {})",
                child.canonical.as_deref().unwrap_or("(value set)"),
                EXPAND_POLICY.import_limit
            )
        });
        let size = import_size(child, import_active, missing);
        // (an import of this clause alone, counted by its selection: the walk below moves
        // that selection, no copy; a failure stays recorded)
        if Rc::strong_count(child) == 1 && matches!(size, Ok((_, Some(_)))) {
            let key = (child.id, None, import_active);
            missing.imported.borrow_mut().remove(&key);
        }
        if let Ok((n, _)) = &size {
            counting.card(*n);
        }
        drop(counting);
        let (size, selected) = size.map_or((None, None), |(n, s)| (Some(n), s));
        check_import_budget(child, import_active, size)?;
        counted.push(selected);
    }
    if text.is_none()
        && let Some(plan) = intersection::plan(c)
    {
        return plan.execute(import_active, missing);
    }
    let mut driver = None;
    let mut driver_import = None;
    let mut ext_applied_by_driver = false;
    let key = |code: String| Key {
        system: c.system.clone().unwrap_or_default(),
        version: c.version.clone(),
        code,
    };
    if !c.concepts.is_empty() {
        check_walk(c.concepts.len())?;
        let rows = c
            .concepts
            .iter()
            .map(|v| {
                Ok(Member {
                    key: key(field(v, "code")
                        .ok_or_else(|| invalid("Missing explicit concept code"))?
                        .into()),
                    annotation: Some(v.clone().into()),
                    stored_declarations: None,
                    source: None,
                    with_version: false,
                    stored_index: None,
                })
            })
            .collect::<Tx<Vec<_>>>()?;
        // A listed code must still exist in its bound edition, including
        // grammar-generated codes. Resolve in chunks before deduplication.
        let resolving = crate::trace::span(crate::trace::Kind::Sql, c.system.as_deref(), || {
            format!("resolve {} listed codes", rows.len())
        });
        let mut resolved = vec![];
        let system = c.system.as_deref().unwrap();
        if n.view.uses_native_edition(system, &c.version) {
            let rows = rows.into_iter().filter(|m| !missing.codes.contains(&m.key));
            if n.view
                .edition_config(system, &c.version)
                .is_some_and(|e| e.has_aliases())
            {
                // An alias in the compose is answered with the code it stands for.
                let rows: Vec<Member> = rows.collect();
                for chunk in rows.chunks(512) {
                    let codes: Vec<_> = chunk.iter().map(|m| m.key.code.clone()).collect();
                    let found = n.view.probe_codes(system, ver(&c.version), &codes)?;
                    resolved.extend(chunk.iter().map(|m| {
                        let mut m = m.clone();
                        if let Some(code) = found.get(&m.key.code) {
                            m.key.code = code.clone();
                        }
                        m
                    }));
                }
            } else {
                resolved.extend(rows);
            }
        } else {
            // (the codes `MissingListed::collect` probed already are not probed again)
            let probed = missing.probed.get(&c.id);
            for chunk in rows.chunks(512) {
                let probing;
                let found = match probed {
                    Some(found) => found,
                    None => {
                        let codes: Vec<_> = chunk.iter().map(|m| m.key.code.clone()).collect();
                        probing = n.view.probe_codes(
                            c.system.as_deref().unwrap(),
                            ver(&c.version),
                            &codes,
                        )?;
                        &probing
                    }
                };
                for m in chunk {
                    let Some(code) = found.get(&m.key.code) else {
                        // Left out, with a warning (MissingListed::collect).
                        if missing.codes.contains(&m.key) {
                            continue;
                        }
                        if !n
                            .view
                            .can_decide_code_absence(&m.key.system, ver(&m.key.version))
                        {
                            return Err(unsupported(format!(
                                "Incomplete CodeSystem '{}' cannot establish whether '{}' exists",
                                m.key.system, m.key.code
                            )));
                        }
                        return Err(TxError::new(
                        422,
                        "code-invalid",
                        format!("The value set includes the code '{}', which is not in the code system '{}{}', so the value set can't be expanded", m.key.code,m.key.system,if m.key.version.is_empty(){String::new()}else{format!("|{}",m.key.version)}),
                    ).with_terminology("invalid-code","VALUESET_EXPANSION_INCLUDE_UNKNOWN_CODE_ERROR"));
                    };
                    let mut m = m.clone();
                    m.key.code = code.clone();
                    resolved.push(m);
                }
            }
        }
        resolving.card(resolved.len());
        drop(resolving);
        driver = Some(Selection {
            members: resolved,
            edition_rows: None,
            closed: true,
            ends: vec![],
            ..Default::default()
        });
    } else {
        let mut failure = None;
        for (i, child) in c.imports.iter().enumerate() {
            let import = crate::trace::span(crate::trace::Kind::Vs, None, || {
                format!(
                    "import {}",
                    child.canonical.as_deref().unwrap_or("(value set)")
                )
            });
            // (the selection made to count the import, with the same arguments, when there
            // is one)
            let selected = match counted.get_mut(i).and_then(Option::take) {
                Some(s) => Ok(Rc::unwrap_or_clone(s)),
                None => take_imported(child, text, import_active, missing),
            };
            if let Ok(s) = &selected {
                import.note("codes", s.members.len());
            }
            drop(import);
            match selected {
                Ok(s) if s.closed => {
                    driver = Some(s);
                    driver_import = Some(i);
                    break;
                }
                Ok(s) if driver.is_none() => {
                    driver = Some(s);
                    driver_import = Some(i)
                }
                Ok(_) => {}
                Err(e) if e.code == "not-supported" => failure = Some(e),
                Err(e) => return Err(e),
            }
        }
        let usual = if driver.is_none()
            && fhir.is_empty()
            && ext.is_empty()
            && text.is_none()
            && let Some(system) = &c.system
            && !provider_selects(n)
        {
            n.view.usual_whole_page(
                system,
                ver(&c.version),
                active,
                0,
                EXPAND_POLICY.max_walk_keys + 1,
            )?
        } else {
            None
        };
        // Extended VCL filters on a native edition: intersect their resolved ID sets and page
        // directly within that seed (avoiding a full-edition scan).
        let ext_edition_driver = if usual.is_none()
            && driver.as_ref().is_none_or(|s| !s.closed)
            && !ext.is_empty()
            && let Some(system) = &c.system
        {
            let mut seed: Option<(std::path::PathBuf, crate::edition::Set)> = None;
            let mut all_edition = true;
            for ef in ext {
                match ef.resolve(&n.view, system, ver(&c.version), Some(missing))? {
                    ResolvedExt::Edition { path, ids } => match &mut seed {
                        None => seed = Some((path, (*ids).clone())),
                        Some((p, existing)) if *p == path => {
                            *existing = &*existing & ids.as_ref();
                        }
                        _ => {
                            all_edition = false;
                            break;
                        }
                    },
                    ResolvedExt::Codes { .. } => {
                        all_edition = false;
                    }
                }
            }
            if all_edition
                && let Some((_, ed_set)) = seed
                && let Some(p) = n.view.page_ids_within(
                    system,
                    ver(&c.version),
                    &ed_set,
                    fhir,
                    active,
                    text,
                    0,
                    EXPAND_POLICY.max_walk_keys + 1,
                )?
            {
                check_walk(p.total)?;
                let codes = n.view.edition_codes_of(system, ver(&c.version), &p.ids)?;
                Some(Selection {
                    members: codes
                        .into_iter()
                        .map(|code| Member::plain(key(code)))
                        .collect(),
                    edition_rows: None,
                    closed: p.closed,
                    ends: vec![],
                    ..Default::default()
                })
            } else {
                None
            }
        } else {
            None
        };
        if let Some(p) = usual {
            check_walk(p.total)?;
            driver_import = None;
            driver = Some(Selection {
                members: p
                    .codes
                    .into_iter()
                    .map(|code| Member::plain(key(code)))
                    .collect(),
                edition_rows: None,
                closed: p.closed,
                ends: vec![],
                ..Default::default()
            });
        } else if let Some(sel) = ext_edition_driver {
            driver_import = None;
            ext_applied_by_driver = true;
            driver = Some(sel);
        } else if driver.as_ref().is_none_or(|s| !s.closed)
            && let Some(system) = &c.system
        {
            match n.view.page(
                system,
                ver(&c.version),
                fhir,
                active,
                text,
                0,
                EXPAND_POLICY.max_walk_keys + 1,
            ) {
                Ok(mut p) if driver.is_none() || p.closed => {
                    check_walk(p.total)?;
                    driver_import = None;
                    reorder_child_of(&n.view, system, &c.version, fhir, text, &mut p.codes)?;
                    let annotations =
                        ucum_common_annotations(&n.view, system, fhir, ext.is_empty());
                    driver = Some(Selection {
                        members: p
                            .codes
                            .into_iter()
                            .map(|code| {
                                let annotation = annotations.get(&code).cloned().map(Into::into);
                                Member {
                                    key: key(code),
                                    annotation,
                                    stored_declarations: None,
                                    source: None,
                                    with_version: false,
                                    stored_index: None,
                                }
                            })
                            .collect(),
                        edition_rows: None,
                        closed: p.closed,
                        ends: vec![],
                        ..Default::default()
                    });
                }
                Ok(_) => {}
                Err(e) if driver.is_some() && e.code == "not-supported" => {}
                Err(e) => return Err(e),
            }
        }
        if driver.is_none() {
            return Err(failure.unwrap_or_else(|| unsupported("Clause has no enumerable source")));
        }
    }
    // Resolve extended filters upfront so unknown properties or invalid nested value sets are
    // reported even if another filter or import yielded zero candidates.
    if !ext_applied_by_driver
        && !ext.is_empty()
        && let Some(s) = &c.system
    {
        for ef in ext {
            ef.resolve(&n.view, s, ver(&c.version), Some(missing))?;
        }
    }
    let mut selection = driver.unwrap();
    // FHIRsmith decides closedness by the include's own system and filters: an imported
    // value set, open or not, leaves the importing expansion closed (tx/workers/expand.js
    // expandValueSet: only an expansion marked `questionnaire-extensions#closed` opens it).
    if !c.imports.is_empty() {
        selection.closed = match &c.system {
            Some(system) if driver_import.is_some() => {
                if !ext.is_empty() && fhir.is_empty() {
                    true
                } else {
                    n.view
                        .page(system, ver(&c.version), fhir, active, text, 0, 0)?
                        .closed
                }
            }
            Some(_) => selection.closed,
            None => true,
        };
    }
    let native_driver = c.system.is_some() && c.concepts.is_empty() && driver_import.is_none();
    let checking = crate::trace::span(crate::trace::Kind::Set, c.system.as_deref(), || {
        format!(
            "test {} candidates against the include's filters and other imports",
            selection.members.len()
        )
    });
    let mut passed = Vec::new();
    'member: for (i, m) in selection.members.into_iter().enumerate() {
        if i % 256 == 0 {
            n.view.check()?
        }
        if !native_driver && let Some(s) = &c.system {
            if s != &m.key.system || (!m.key.version.is_empty() && c.version != m.key.version) {
                continue;
            }
            if !fhir.is_empty() && !n.view.matches(s, ver(&c.version), &m.key.code, fhir)? {
                continue;
            }
        }
        if !ext_applied_by_driver
            && !ext.is_empty()
            && let Some(s) = &c.system
            && !c.ext_filters_accept(&n.view, s, ver(&c.version), &m.key.code, Some(missing))?
        {
            continue;
        }
        for (j, child) in c.imports.iter().enumerate() {
            if Some(j) != driver_import && !child.accepts(&m.key)? {
                continue 'member;
            }
        }
        passed.push(m);
    }
    checking.card(passed.len());
    drop(checking);
    // FHIRsmith walks an include's own code system, with its filters, and tests each code
    // against the value sets the include names (tx/workers/expand.js includeCodes): the
    // codes come in the code system's order. Taken from an import, they are put in it when
    // the filtered selection is small enough to list.
    if driver_import.is_some()
        && passed.len() > 1
        && let Some(system) = &c.system
        && !fhir.is_empty()
        && let Ok(size) = n
            .view
            .page(system, ver(&c.version), fhir, active, text, 0, 0)
        && size.total <= EXPAND_POLICY.system_order_limit
    {
        let order = n.view.page(
            system,
            ver(&c.version),
            fhir,
            active,
            text,
            0,
            size.total + 1,
        )?;
        let rank: HashMap<&str, usize> = order
            .codes
            .iter()
            .enumerate()
            .map(|(i, code)| (code.as_str(), i))
            .collect();
        passed.sort_by_key(|m| rank.get(m.key.code.as_str()).copied().unwrap_or(usize::MAX));
    }
    selection.members = passed;
    // Native sources already applied both predicates. Explicit annotations can introduce text matches.
    if !native_driver && driver_import.is_none() && (active || text.is_some()) {
        filter_rows(n, &mut selection.members, text, active)?
    } else if driver_import.is_some() && c.system.is_some() && active && !import_active {
        // codes of this include's code system, taken from an import: the compose's
        // `inactive = false` still leaves out the inactive ones (the import did not)
        filter_rows(n, &mut selection.members, None, true)?
    }
    Ok(selection)
}

fn fact_groups(view: &View, rows: &[Member]) -> Tx<HashMap<Key, Fact>> {
    fact_groups_masked(view, rows, false, &[], &[], false, false)
}
/// Projected expansion facts pushed into native editions via `FactMask`.
fn fact_groups_masked(
    view: &View,
    rows: &[Member],
    show_des: bool,
    selectors: &[&str],
    props: &[String],
    has_uri_selector: bool,
    nested: bool,
) -> Tx<HashMap<Key, Fact>> {
    fact_groups_with(view, rows, |bound, system, version, chunk| {
        bound.expansion_facts_masked(
            system,
            version,
            chunk,
            show_des,
            selectors,
            props,
            has_uri_selector,
            nested,
        )
    })
}
/// `fact_groups_masked` for a single-edition page chunk with already-known local concept IDs.
#[allow(clippy::too_many_arguments)]
fn edition_facts_by_code(
    view: &View,
    rows: &[Member],
    ids: &[crate::edition::Id],
    show_des: bool,
    selectors: &[&str],
    props: &[String],
    has_uri_selector: bool,
    nested: bool,
) -> Tx<HashMap<String, Fact>> {
    let Some(first) = rows.first() else {
        return Ok(HashMap::new());
    };
    let system = first.key.system.as_str();
    let version = first.key.version.as_str();
    let codes: Vec<String> = rows.iter().map(|m| m.key.code.clone()).collect();
    view.check()?;
    match view.expansion_facts_masked_by_ids(
        system,
        ver(version),
        &codes,
        ids,
        show_des,
        selectors,
        props,
        has_uri_selector,
        nested,
    ) {
        Err(e) if e.status == 404 => Ok(HashMap::new()),
        result => result,
    }
}

/// Facts that give each row's status only (`View::status_facts`).
fn status_groups(view: &View, rows: &[Member]) -> Tx<HashMap<Key, Fact>> {
    fact_groups_with(view, rows, |bound, system, version, chunk| {
        bound.status_facts(system, version, chunk)
    })
}
/// The facts `read` gives the rows' codes, by the view each row is bound to, its system
/// and its version.
fn fact_groups_with(
    view: &View,
    rows: &[Member],
    read: impl Fn(&View, &str, Option<&str>, &[String]) -> Tx<HashMap<String, Fact>>,
) -> Tx<HashMap<Key, Fact>> {
    let mut groups: HashMap<(usize, &str, &str), (&View, Vec<String>)> = HashMap::new();
    for m in rows {
        if m.is_stored() {
            continue;
        }
        let bound = m.source.as_deref().unwrap_or(view);
        groups
            .entry((bound as *const View as usize, &m.key.system, &m.key.version))
            .or_insert_with(|| (bound, Vec::new()))
            .1
            .push(m.key.code.clone());
    }
    let mut facts = HashMap::new();
    for ((_, system, version), (bound, codes)) in groups {
        for chunk in codes.chunks(512) {
            bound.check()?;
            let group = match read(bound, system, ver(version), chunk) {
                Ok(facts) => facts,
                // A complete stored expansion carries its own display and
                // designations even when the underlying edition is unavailable.
                Err(e) if e.status == 404 => continue,
                Err(e) => return Err(e),
            };
            for (code, fact) in group {
                facts.insert(
                    Key {
                        system: system.into(),
                        version: version.into(),
                        code,
                    },
                    fact,
                );
            }
        }
    }
    Ok(facts)
}
fn filter_rows(node: &Node, rows: &mut Vec<Member>, text: Option<&str>, active: bool) -> Tx<()> {
    let traced = crate::trace::span(crate::trace::Kind::Set, None, || {
        format!(
            "test {} rows for {}",
            rows.len(),
            match text {
                Some(q) => format!("text '{q}'"),
                None => "activity".into(),
            }
        )
    });
    let out = filter_rows_inner(node, rows, text, active);
    traced.card(rows.len());
    out
}

fn filter_rows_inner(
    node: &Node,
    rows: &mut Vec<Member>,
    text: Option<&str>,
    active: bool,
) -> Tx<()> {
    let mut text_matches = vec![true; rows.len()];
    if let Some(query) = text {
        let mut groups: HashMap<(&str, &str), Vec<usize>> = HashMap::new();
        for (i, m) in rows.iter().enumerate() {
            groups
                .entry((&m.key.system, &m.key.version))
                .or_default()
                .push(i);
        }
        // Stored expansions may contain unresolved codes. Their raw code can
        // match even when the native provider cannot select it.
        // Likewise, on STU3 (`!VersionUtilities.isR4Plus`), an explicit
        // `compose.include.concept.display` clears prior provider displays/designations
        // (`tx/workers/expand.js:302-309`, `listDisplaysFromIncludeConcept`), so only the
        // raw code (`filter.passesCode`) and the listed concept's own display/designations
        // take part in text filtering.
        let r3_listed = node.stored.is_none() && node.view.release == crate::release::Release::R3;
        let code_query = (node.stored.is_some() || r3_listed)
            .then(|| crate::text_search::Query::new(query, "en"));
        for ((system, version), indexes) in groups {
            let mut native_codes = Vec::new();
            let mut r3_overridden = Vec::with_capacity(indexes.len());
            for &i in &indexes {
                let overridden = r3_listed
                    && rows[i]
                        .annotation
                        .as_ref()
                        .and_then(|a| field(a, "display"))
                        .is_some_and(|d| !d.is_empty());
                r3_overridden.push(overridden);
                if !overridden {
                    native_codes.push(rows[i].key.code.clone());
                }
            }
            let native_hits = if native_codes.is_empty() {
                HashSet::new()
            } else {
                node.view
                    .listed_text_hits(system, ver(version), &native_codes, query)?
            };
            let annotation_matches = node.view.listed_annotation_matcher(
                system,
                ver(version),
                query,
                node.language.as_deref(),
            )?;
            for (i, overridden) in indexes.into_iter().zip(r3_overridden) {
                if i % 256 == 0 {
                    node.view.check()?;
                }
                let code = &rows[i].key.code;
                text_matches[i] = (!overridden && native_hits.contains(code))
                    || ((node.stored.is_some() || overridden)
                        && code_query.as_ref().is_some_and(|q| q.code_rank(code) > 0.0))
                    || rows[i]
                        .annotation
                        .as_deref()
                        .is_some_and(&annotation_matches);
            }
        }
    }
    let mut result = Vec::new();
    for (chunk, matches) in rows.chunks(512).zip(text_matches.chunks(512)) {
        node.view.check()?;
        // (only a row's status is read here: `View::status_facts`, which reads the
        // full facts wherever an edition property could decide the status)
        let facts = if active {
            status_groups(&node.view, chunk)?
        } else {
            HashMap::new()
        };
        for (m, matched) in chunk.iter().zip(matches) {
            if !matched {
                continue;
            }
            let annotation = m.annotation.as_deref().unwrap_or(&Value::Null);
            if active
                && (annotation["inactive"] == true
                    || facts.get(&m.key).is_some_and(Fact::is_inactive))
            {
                continue;
            }
            result.push(m.clone());
        }
    }
    *rows = result;
    Ok(())
}

fn number(params: &Value, name: &str, default: usize) -> Tx<usize> {
    match arg(params, name) {
        None => Ok(default),
        Some(v) => v
            .as_u64()
            .and_then(|x| usize::try_from(x).ok())
            .or_else(|| {
                v.as_f64()
                    .is_some_and(|f| f == 0.0 && f.is_sign_negative())
                    .then_some(0)
            })
            .or_else(|| v.as_str()?.parse().ok())
            .ok_or_else(|| invalid(format!("{name} must be a non-negative integer"))),
    }
}

// A native segment can be skipped or sought directly only when no other
// include or exclude can affect its survivor count. Imported selections
// expose their system domains recursively without enumerating the import.
fn can_contain(c: &Clause, system: &str) -> bool {
    // (each imported value set decided once: an import graph can reach one by many paths)
    fn clause(c: &Clause, system: &str, known: &mut HashMap<NodeId, bool>) -> bool {
        if c.system.as_ref().is_some_and(|s| s != system) {
            return false;
        }
        c.imports.iter().all(|n| node(n, system, known))
    }
    fn node(n: &Node, system: &str, known: &mut HashMap<NodeId, bool>) -> bool {
        if let Some(&k) = known.get(&n.id) {
            return k;
        }
        let k = if let Some(rows) = &n.stored {
            rows.iter().any(|m| m.key.system == system)
        } else {
            n.includes
                .iter()
                .any(|nested| clause(nested, system, known))
        };
        known.insert(n.id, k);
        k
    }
    clause(c, system, &mut HashMap::new())
}

/// Whether clause `c` of `n` can give a code whose identity (`Node::identity`) is that of a
/// code of `system` and `version` an include of `n` gives: an include of another version
/// of the system gives other codes unless the compose says versions match; an include
/// that takes codes from value sets gives them with the versions those value sets give.
fn can_repeat(n: &Node, c: &Clause, system: &str, version: &str) -> bool {
    type Known = HashMap<NodeId, bool>;
    fn clause(c: &Clause, system: &str, version: Option<&str>, known: &mut Known) -> bool {
        if c.system.as_ref().is_some_and(|s| s != system) {
            return false;
        }
        let mut imports = || c.imports.iter().all(|n| node(n, system, version, known));
        match (&c.system, version) {
            (_, None) => imports(),
            (Some(_), Some(v)) if c.imports.is_empty() => c.version == v,
            // (codes of the include's system from its value sets: those without a version
            // or of the include's version)
            (Some(_), Some(v)) => (c.version == v || v.is_empty()) && imports(),
            (None, Some(_)) => imports(),
        }
    }
    // (each imported value set decided once: an import graph can reach one by many paths)
    fn node(n: &Node, system: &str, version: Option<&str>, known: &mut Known) -> bool {
        if let Some(&k) = known.get(&n.id) {
            return k;
        }
        let k = if let Some(rows) = &n.stored {
            rows.iter()
                .any(|m| m.key.system == system && version.is_none_or(|v| m.key.version == v))
        } else {
            n.includes
                .iter()
                .any(|nested| clause(nested, system, version, known))
        };
        known.insert(n.id, k);
        k
    }
    clause(
        c,
        system,
        (!n.versions_match).then_some(version),
        &mut HashMap::new(),
    )
}

// An explicit selection can use edition-bound member
// ordinals. The same downstream hydration and projection handle the page.
fn direct_list(
    n: &Node,
    offset: usize,
    count: usize,
    text: Option<&str>,
    missing: &mut MissingListed,
    stop: Option<usize>,
) -> Tx<Option<(Selection, usize)>> {
    let [c] = n.includes.as_slice() else {
        return Ok(None);
    };
    if n.stored.is_some()
        || !n.excludes.is_empty()
        || !c.imports.is_empty()
        || c.has_filters()
        || !n.unknown_codes.is_empty()
    {
        return Ok(None);
    }
    let Some(system) = &c.system else {
        return Ok(None);
    };
    let part = crate::trace::span(crate::trace::Kind::Part, Some(system), || {
        format!("include[{}]: {} listed codes", c.index(), c.concepts.len())
    });
    let looked = crate::trace::span(crate::trace::Kind::Set, Some(system), || {
        format!("find the {} listed codes in the edition", c.concepts.len())
    });
    let Some(index) = n.view.listed_ordinals(
        c.concepts.resource(),
        system,
        &c.version,
        &c.concepts,
        c.concepts.clause(),
    )?
    else {
        return Ok(None);
    };
    let code = |ordinal: usize| field(&c.concepts[ordinal], "code").unwrap();
    let key = |ordinal: usize| Key {
        system: system.clone(),
        version: c.version.clone(),
        code: code(ordinal).into(),
    };
    if looked.is_on() {
        looked.card(index.present.len());
        looked.note("missing", index.missing.len());
    }
    drop(looked);
    // Match FHIRsmith `expand.js` `#checkLimit`: when paging (`count > 0`, no text filter)
    // and `index.present.len() > stop`, the loop stops before adding the `(stop + 1)`-th
    // valid code (`index.present[stop]`), so unknown codes listed after that ordinal are not
    // emitted as `VALUESET_EXPANSION_INCLUDE_UNKNOWN_CODE` warnings.
    let missing_cutoff = stop
        .filter(|_| text.is_none() && count > 0)
        .and_then(|lim| index.present.get(lim).copied());
    for ordinal in index.missing.iter().copied() {
        if missing_cutoff.is_some_and(|cut| ordinal > cut) {
            break;
        }
        missing.listed(&n.view, key(ordinal), c.index())?;
    }
    let member = |ordinal: usize| Member {
        key: key(ordinal),
        annotation: Some(c.concepts[ordinal].clone().into()),
        stored_declarations: None,
        source: None,
        with_version: false,
        stored_index: None,
    };
    let mut total = index.present.len();
    let mut members = Vec::new();
    let searched = text.filter(|_| total != 0).map(|query| {
        crate::trace::span(crate::trace::Kind::Set, Some(system), || {
            format!("text filter '{query}' over {total} listed codes")
        })
    });
    if let Some(query) = text.filter(|_| total != 0) {
        let ordinals = {
            let codes: Vec<_> = index.present.iter().map(|&i| code(i).to_owned()).collect();
            let version = ver(&c.version);
            let native_hits = n.view.listed_text_hits(system, version, &codes, query)?;
            let annotation_matches =
                n.view
                    .listed_annotation_matcher(system, version, query, n.language.as_deref())?;
            let mut ordinals = Vec::new();
            for (i, &ordinal) in index.present.iter().enumerate() {
                if i % 256 == 0 {
                    n.view.check()?;
                }
                if native_hits.contains(&codes[i]) || annotation_matches(&c.concepts[ordinal]) {
                    ordinals.push(ordinal);
                }
            }
            ordinals
        };
        total = ordinals.len();
        if let Some(s) = &searched {
            s.card(total);
        }
        members.extend(ordinals.iter().skip(offset).take(count).map(|&i| member(i)));
    } else {
        members.extend(
            index
                .present
                .iter()
                .copied()
                .skip(offset)
                .take(count)
                .map(member),
        );
    }
    drop(searched);
    if part.is_on() {
        part.note("codesAdded", members.len());
        part.note("total", total);
    }
    Ok(Some((
        Selection {
            members,
            edition_rows: None,
            closed: true,
            ends: vec![],
            touched_systems: if total > 0 {
                vec![(system.to_owned(), c.version.clone())]
            } else {
                vec![]
            },
        },
        total,
    )))
}

/// `stop`: for a paged walk, how many codes it sees before it stops in an include once its
/// page is full (`expand_value_set`: `reached`); includes after that one are not walked.
#[allow(clippy::too_many_arguments)]
fn direct(
    n: &Node,
    offset: usize,
    count: usize,
    active: bool,
    text: Option<&str>,
    missing: &mut MissingListed,
    missing_collected: &mut bool,
    stop: Option<usize>,
    has_duplicate: &mut bool,
) -> Tx<Option<(Selection, usize)>> {
    if n.stored.is_some() {
        return Ok(None);
    }
    let ensure_missing = |missing: &mut MissingListed, collected: &mut bool| -> Tx<()> {
        if !*collected {
            missing.collect(n, &mut HashSet::new())?;
            *collected = true;
        }
        Ok(())
    };
    let reached_stop =
        |total: usize, row_len: usize| stop.is_some_and(|st| total >= st && row_len >= count);
    check_excluded_imports(n, text, active, missing)?;
    let includes = n.ordered_includes();
    // When `stop` is active and the leading include is a filter-only non-import clause, let
    // the leading-include fast paths run first so a huge leading filter (e.g. SNOMED `is-a`)
    // can stop at `stop` without materializing subsequent imported ValueSets or probing them.
    let leading_can_early_stop = stop.is_some()
        && includes.first().is_some_and(|c| {
            c.system.is_some()
                && c.concepts.is_empty()
                && c.imports.is_empty()
                && c.filters.fhir_only().is_some()
        });
    if !leading_can_early_stop {
        ensure_missing(missing, missing_collected)?;
        if let Some(hit) = edition_run::direct_compose(n, offset, count, active, text, missing)? {
            return Ok(Some(hit));
        }
    }
    let mut total = 0usize;
    let mut closed = true;
    let mut members = vec![];
    let mut seen = KeySet::default();
    let mut ends = vec![];
    let mut touched_systems: Vec<(String, String)> = vec![];
    let mut record_touched = |sys: &str, ver: &str| {
        if !touched_systems.iter().any(|(s, v)| s == sys && v == ver) {
            touched_systems.push((sys.to_owned(), ver.to_owned()));
        }
    };
    let mut i = 0;
    while i < includes.len() {
        let c = includes[i];
        i += 1;
        n.view.check()?;
        if !c.concepts.is_empty()
            || !c.imports.is_empty()
            || c.system.as_deref() == Some(crate::procedural::UCUM)
        {
            ensure_missing(missing, missing_collected)?;
        }
        let run = if text.is_none() {
            native_run(n, &includes, i - 1)
        } else {
            0
        };
        let part = crate::trace::span(crate::trace::Kind::Part, c.system.as_deref(), || {
            if run > 1 {
                format!(
                    "include[{}..{}]: one edition, combined",
                    c.index(),
                    c.index() + run - 1
                )
            } else {
                format!("include[{}]", c.index())
            }
        });
        let before = (total, members.len());
        if run > 1 {
            // Adjacent filter selections of one edition share no member with any other
            // clause. The edition combines them and reads only this page's rows.
            let s = c.system.as_ref().unwrap();
            let clauses: Vec<&[Value]> = includes[i - 1..i - 1 + run]
                .iter()
                .map(|c| {
                    c.filters
                        .fhir_only()
                        .expect("native_run takes includes of ordinary filters only")
                })
                .collect();
            if i == 1
                && (run == includes.len() || stop.is_some())
                && let Some(p) = n.view.page_union_ids(
                    s,
                    ver(&c.version),
                    &clauses,
                    active || n.active,
                    offset,
                    count,
                )?
            {
                if run == includes.len() || reached_stop(p.total, p.ids.len()) {
                    if part.is_on() {
                        part.note("codesAdded", p.ids.len());
                        part.note("total", p.total);
                    }
                    let total = p.total;
                    return Ok(Some((
                        Selection {
                            members: vec![],
                            edition_rows: Some(EditionPageRows {
                                system: s.clone(),
                                version: c.version.clone(),
                                ids: p.ids,
                            }),
                            closed: p.closed,
                            ends: vec![(total, p.closed); run],
                            touched_systems: if total > 0 {
                                vec![(s.clone(), c.version.clone())]
                            } else {
                                vec![]
                            },
                        },
                        total,
                    )));
                }
                let codes = n.view.edition_codes_of(s, ver(&c.version), &p.ids)?;
                total = total
                    .checked_add(p.total)
                    .ok_or_else(|| unsupported("Expansion count exceeds platform range"))?;
                if p.total > 0 {
                    record_touched(s, &c.version);
                }
                closed &= p.closed;
                members.extend(codes.into_iter().map(|code| {
                    Member::plain(Key {
                        system: s.clone(),
                        version: c.version.clone(),
                        code,
                    })
                }));
                i += run - 1;
                ends.extend(std::iter::repeat_n((total, closed), run));
                if part.is_on() {
                    part.note("codesAdded", members.len() - before.1);
                    part.note("total", total - before.0);
                }
                continue;
            }
            if let Some(p) = n.view.page_union(
                s,
                ver(&c.version),
                &clauses,
                active || n.active,
                offset.saturating_sub(total),
                count.saturating_sub(members.len()),
            )? {
                total = total
                    .checked_add(p.total)
                    .ok_or_else(|| unsupported("Expansion count exceeds platform range"))?;
                if p.total > 0 {
                    record_touched(s, &c.version);
                }
                closed &= p.closed;
                members.extend(p.codes.into_iter().map(|code| {
                    Member::plain(Key {
                        system: s.clone(),
                        version: c.version.clone(),
                        code,
                    })
                }));
                i += run - 1;
                ends.extend(std::iter::repeat_n((total, closed), run));
                if part.is_on() {
                    part.note("codesAdded", members.len() - before.1);
                    part.note("total", total - before.0);
                }
                if reached_stop(total, members.len()) {
                    break;
                }
                continue;
            }
        }
        if text.is_none()
            && i == 1
            && let Some(r) =
                edition_run::page_ids(n, &includes, 0, active, &seen, missing, offset, count)?
        {
            let s = c.system.as_ref().unwrap();
            if r.len == includes.len() || reached_stop(r.page.total, r.page.ids.len()) {
                if part.is_on() {
                    part.note("codesAdded", r.page.ids.len());
                    part.note("total", r.page.total);
                }
                let total = r.page.total;
                return Ok(Some((
                    Selection {
                        members: vec![],
                        edition_rows: Some(EditionPageRows {
                            system: s.clone(),
                            version: c.version.clone(),
                            ids: r.page.ids,
                        }),
                        closed: r.page.closed,
                        ends: vec![(total, r.page.closed); r.len],
                        touched_systems: if total > 0 {
                            vec![(s.clone(), c.version.clone())]
                        } else {
                            vec![]
                        },
                    },
                    total,
                )));
            }
            let codes = n.view.edition_codes_of(s, ver(&c.version), &r.page.ids)?;
            total = total
                .checked_add(r.page.total)
                .ok_or_else(|| unsupported("Expansion count exceeds platform range"))?;
            if r.page.total > 0 {
                record_touched(s, &c.version);
            }
            closed &= r.page.closed;
            members.extend(codes.into_iter().map(|code| {
                Member::plain(Key {
                    system: s.clone(),
                    version: c.version.clone(),
                    code,
                })
            }));
            i += r.len - 1;
            ends.extend(std::iter::repeat_n((total, closed), r.len));
            if part.is_on() {
                part.note("codesAdded", members.len() - before.1);
                part.note("total", total - before.0);
            }
            continue;
        }
        if text.is_none()
            && i > 1
            && let Some(r) = edition_run::page(
                n,
                &includes,
                i - 1,
                active,
                &seen,
                missing,
                offset.saturating_sub(total),
                count.saturating_sub(members.len()),
            )?
        {
            let s = c.system.as_ref().unwrap();
            total = total
                .checked_add(r.page.total)
                .ok_or_else(|| unsupported("Expansion count exceeds platform range"))?;
            if r.page.total > 0 {
                record_touched(s, &c.version);
            }
            closed &= r.page.closed;
            members.extend(r.page.codes.into_iter().map(|code| {
                Member::plain(Key {
                    system: s.clone(),
                    version: c.version.clone(),
                    code,
                })
            }));
            i += r.len - 1;
            // (one system and version: the includes of the run report alike)
            ends.extend(std::iter::repeat_n((total, closed), r.len));
            if part.is_on() {
                part.note("codesAdded", members.len() - before.1);
                part.note("total", total - before.0);
            }
            if reached_stop(total, members.len()) {
                break;
            }
            continue;
        }
        let i = i - 1;
        let (start, remaining) = (
            offset.saturating_sub(total),
            count.saturating_sub(members.len()),
        );
        // A whole-system include that no earlier include or exclude can share codes with,
        // followed only by lists of codes, in a paged walk: when its own page fills the page
        // and its size reaches `stop`, the walk ends in it and the codes later includes
        // repeat need not be known.
        if let Some(stop) = stop
            && let Some(s) = &c.system
            && c.concepts.is_empty()
            && c.imports.is_empty()
            && !c.has_filters()
            && text.is_none()
            && !provider_selects(n)
            && !n.excludes.iter().any(|e| can_contain(e, s))
            && !includes[..i]
                .iter()
                .any(|e| can_repeat(n, e, s, &c.version))
            && includes[i + 1..]
                .iter()
                .all(|e| !e.has_filters() && e.imports.is_empty() && !e.concepts.is_empty())
            // (its size first: a walk that does not end here takes the general path)
            && let Some(size) = n
                .view
                .usual_whole_page(s, ver(&c.version), active || n.active, 0, 0)?
                .map(|p| p.total)
            && total.saturating_add(size) >= stop
            && members.len() + remaining.min(size.saturating_sub(start)) >= count
            && seen.len() + size <= EXPAND_POLICY.max_walk_keys
            && let Some(p) = n.view.usual_whole_page(
                s,
                ver(&c.version),
                active || n.active,
                start,
                remaining,
            )?
            && p.total == size
            && members.len() + p.codes.len() >= count
        {
            total += p.total;
            closed &= p.closed;
            members.extend(p.codes.into_iter().map(|code| {
                Member::plain(Key {
                    system: s.clone(),
                    version: c.version.clone(),
                    code,
                })
            }));
            if part.is_on() {
                part.note("codesAdded", members.len() - before.1);
                part.note("total", total - before.0);
            }
            if total > before.0 {
                record_touched(s, &c.version);
            }
            ends.push((total, closed));
            return Ok(Some((
                Selection {
                    members,
                    edition_rows: None,
                    closed,
                    ends,
                    touched_systems,
                },
                total,
            )));
        }
        let mut handled_by_page = false;
        if let Some(s) = &c.system
            && c.concepts.is_empty()
            && c.imports.is_empty()
            && let Some(fhir) = c.filters.fhir_only()
            && !n.excludes.iter().any(|e| can_contain(e, s))
            && !includes[..i]
                .iter()
                .any(|e| can_repeat(n, e, s, &c.version))
        {
            let later_repeats = includes[i + 1..]
                .iter()
                .any(|e| can_repeat(n, e, s, &c.version));
            if !later_repeats || stop.is_some() {
                let start = offset.saturating_sub(total);
                let remaining = count.saturating_sub(members.len());
                // Leading native edition page: keep edition-local IDs directly for hydration
                // when this is the sole include or stops at `stop` (avoiding `KEPT_ROWS`
                // overflow and `concept_ids` scans).
                if i == 0 && (includes.len() == 1 || stop.is_some()) {
                    let usual_ids = if fhir.is_empty() && text.is_none() && !provider_selects(n) {
                        n.view.usual_whole_page_ids(
                            s,
                            ver(&c.version),
                            active || n.active,
                            start,
                            remaining,
                        )?
                    } else {
                        None
                    };
                    let ids_page = match usual_ids {
                        Some(p) => Some(p),
                        None => n
                            .view
                            .page_ids(
                                s,
                                ver(&c.version),
                                fhir,
                                active || n.active,
                                text,
                                start,
                                remaining,
                            )
                            .map_err(|e| {
                                if e.code == "not-supported"
                                    && s == crate::procedural::MIME
                                    && fhir.is_empty()
                                {
                                    TxError::new(
                                        422,
                                        "not-supported",
                                        format!(
                                            "The code system '{s}' cannot be expanded because its codes cannot be iterated or enumerated in any meaningful sense"
                                        ),
                                    )
                                    .with_terminology("not-supported", "CODESYSTEM_NOT_ENUMERABLE")
                                } else {
                                    c.locate(e)
                                }
                            })?,
                    };
                    if let Some(p) = ids_page {
                        let page_total = if includes.len() == 1
                            && count == 0
                            && n.excludes.is_empty()
                            && fhir.is_empty()
                            && text.is_none()
                        {
                            n.view
                                .whole_system_count_all(s, ver(&c.version), active || n.active)?
                                .unwrap_or(p.total)
                        } else {
                            p.total
                        };
                        if includes.len() == 1 || reached_stop(page_total, p.ids.len()) {
                            if part.is_on() {
                                part.note("codesAdded", p.ids.len());
                                part.note("total", page_total);
                            }
                            return Ok(Some((
                                Selection {
                                    members: vec![],
                                    edition_rows: Some(EditionPageRows {
                                        system: s.clone(),
                                        version: c.version.clone(),
                                        ids: p.ids,
                                    }),
                                    closed: p.closed,
                                    ends: vec![(page_total, p.closed)],
                                    touched_systems: if page_total > 0 {
                                        vec![(s.clone(), c.version.clone())]
                                    } else {
                                        vec![]
                                    },
                                },
                                page_total,
                            )));
                        }
                        if !later_repeats {
                            let codes = n.view.edition_codes_of(s, ver(&c.version), &p.ids)?;
                            total = total.checked_add(page_total).ok_or_else(|| {
                                unsupported("Expansion count exceeds platform range")
                            })?;
                            if page_total > 0 {
                                record_touched(s, &c.version);
                            }
                            closed &= p.closed;
                            members.extend(codes.into_iter().map(|code| {
                                Member::plain(Key {
                                    system: s.clone(),
                                    version: c.version.clone(),
                                    code,
                                })
                            }));
                            handled_by_page = true;
                        }
                    }
                }
                if !handled_by_page
                    && !(i == 0 && later_repeats && n.view.has_native_edition(s, &c.version))
                {
                    let usual = if fhir.is_empty() && text.is_none() && !provider_selects(n) {
                        n.view.usual_whole_page(
                            s,
                            ver(&c.version),
                            active || n.active,
                            start,
                            remaining,
                        )?
                    } else {
                        None
                    };
                    let needs_child_reorder = text.is_none()
                        && !n.view.has_native_edition(s, &c.version)
                        && child_of_anchor(fhir).is_some();
                    let mut p = if let Some(p) = usual {
                        p
                    } else {
                        let (page_start, page_limit) = if needs_child_reorder {
                            (0, EXPAND_POLICY.max_walk_keys + 1)
                        } else {
                            (start, remaining)
                        };
                        n.view
                            .page(
                                s,
                                ver(&c.version),
                                fhir,
                                active || n.active,
                                text,
                                page_start,
                                page_limit,
                            )
                            .map_err(|e| {
                                if e.code == "not-supported"
                                    && s == crate::procedural::MIME
                                    && fhir.is_empty()
                                {
                                    TxError::new(
                                        422,
                                        "not-supported",
                                        format!(
                                            "The code system '{s}' cannot be expanded because its codes cannot be iterated or enumerated in any meaningful sense"
                                        ),
                                    )
                                    .with_terminology("not-supported", "CODESYSTEM_NOT_ENUMERABLE")
                                } else {
                                    c.locate(e)
                                }
                            })?
                    };
                    if needs_child_reorder {
                        reorder_child_of(&n.view, s, &c.version, fhir, text, &mut p.codes)?;
                        p.codes = p.codes.into_iter().skip(start).take(remaining).collect();
                    }
                    let next_total = total
                        .checked_add(p.total)
                        .ok_or_else(|| unsupported("Expansion count exceeds platform range"))?;
                    if !later_repeats || reached_stop(next_total, members.len() + p.codes.len()) {
                        total = next_total;
                        if p.total > 0 {
                            record_touched(s, &c.version);
                        }
                        closed &= p.closed;
                        let annotations = ucum_common_annotations(&n.view, s, fhir, true);
                        members.extend(p.codes.into_iter().map(|code| {
                            let annotation = annotations.get(&code).cloned().map(Into::into);
                            Member {
                                key: Key {
                                    system: s.clone(),
                                    version: c.version.clone(),
                                    code,
                                },
                                annotation,
                                stored_declarations: None,
                                source: None,
                                with_version: false,
                                stored_index: None,
                            }
                        }));
                        handled_by_page = true;
                    }
                }
            }
        }
        if !handled_by_page {
            ensure_missing(missing, missing_collected)?;
            let selected = clause_keys(n, c, text, active, missing)?;
            closed &= selected.closed;
            let excluded =
                n.excluded_many(&selected.members.iter().map(|m| &m.key).collect::<Vec<_>>())?;
            let _merge = crate::trace::span(crate::trace::Kind::Set, None, || {
                format!(
                    "drop repeats and excluded codes from {} candidates ({} excludes)",
                    selected.members.len(),
                    n.excludes.len()
                )
            });
            for (ord, m) in selected.members.into_iter().enumerate() {
                if ord % 256 == 0 {
                    n.view.check()?
                }
                let identity = n.identity(&m.key);
                if excluded
                    .as_ref()
                    .map_or_else(|| n.excluded(&m.key), |e| Ok(e[ord]))?
                {
                    continue;
                }
                if seen.contains(&identity) {
                    *has_duplicate = true;
                    continue;
                }
                check_walk(seen.len() + 1)?;
                seen.insert(identity);
                record_touched(&m.key.system, &m.key.version);
                if total >= offset && members.len() < count {
                    members.push(m)
                }
                total += 1;
                if reached_stop(total, members.len()) {
                    break;
                }
            }
        }
        if part.is_on() {
            part.note("codesAdded", members.len() - before.1);
            part.note("total", total - before.0);
        }
        ends.push((total, closed));
        if reached_stop(total, members.len()) {
            break;
        }
    }
    if !reached_stop(total, members.len()) {
        ensure_missing(missing, missing_collected)?;
    }
    Ok(Some((
        Selection {
            members,
            edition_rows: None,
            closed,
            ends,
            touched_systems,
        },
        total,
    )))
}

/// Whether FHIRsmith hands the whole compose to the code system provider (tx/workers/expand.js
/// scanValueSet `isSimple`, processCodes): every include and exclude names the same system and
/// version, imports no value set and lists no codes. Otherwise a whole-system include is walked
/// from its roots (`usual_whole_page`).
fn provider_selects(n: &Node) -> bool {
    let mut clauses = n
        .includes
        .iter()
        .chain(&n.excludes)
        .chain(n.dropped.iter().map(|(_, _, c)| c));
    let Some(first) = clauses.next() else {
        return false;
    };
    n.deferred.is_empty()
        && first.system.is_some()
        && first.imports.is_empty()
        && first.concepts.is_empty()
        && clauses.all(|c| {
            c.system == first.system
                && c.version == first.version
                && c.imports.is_empty()
                && c.concepts.is_empty()
        })
}

// The number of adjacent includes from `start` that select from one system and version by
// filters alone, when no include outside them and no exclude can contain that system.
/// Whether an include walks its code system with no ordinary filter, for the code systems
/// whose walk does not evaluate `of` / property-in-value-set (CPT's whole walk, the UCUM and
/// BCP-47 grammar notice; task 188C): an extended filter alone leaves it walking everything.
fn walks_unfiltered(c: &Clause) -> bool {
    match c.filters.plan() {
        FilterPlan::Whole => true,
        FilterPlan::Fhir(_) => false,
        FilterPlan::Extended { fhir, .. } => fhir.is_empty(),
    }
}

fn native_run(n: &Node, includes: &[&Clause], start: usize) -> usize {
    let first = includes[start];
    let Some(s) = &first.system else {
        return 0;
    };
    let plain = |c: &Clause| {
        c.system.as_ref() == Some(s)
            && c.version == first.version
            && c.concepts.is_empty()
            && c.imports.is_empty()
            && c.filters.fhir_only().is_some()
    };
    let run = includes[start..].iter().take_while(|c| plain(c)).count();
    if run < 2
        || n.excludes.iter().any(|e| can_contain(e, s))
        || includes
            .iter()
            .enumerate()
            .any(|(j, e)| !(start..start + run).contains(&j) && can_repeat(n, e, s, &first.version))
    {
        return 0;
    }
    run
}

fn standard_extension(ext: &Value) -> Option<&str> {
    field(ext, "url")?.strip_prefix("http://hl7.org/fhir/StructureDefinition/")
}

/// A designation as FHIRsmith writes one into an expansion (tx/library/designations.js
/// asObject): language, use, value and the extensions it keeps; R5's `additionalUse` is not
/// among them.
fn designation_extensions(d: &mut Value) {
    if let Some(fields) = d.as_object_mut() {
        fields.remove("additionalUse");
    }
    if let Some(extensions) = d.get_mut("extension").and_then(Value::as_array_mut) {
        extensions.retain(|e| {
            matches!(
                standard_extension(e),
                Some(
                    "coding-sctdescid"
                        | "rendering-style"
                        | "rendering-xhtml"
                        | "structuredefinition-standards-status"
                        | "codesystem-alternate"
                )
            )
        });
        if extensions.is_empty() {
            d.as_object_mut().unwrap().remove("extension");
        }
    }
}

type ConceptExtensionsResult = (
    Vec<Value>,
    Vec<Value>,
    Vec<(&'static str, &'static str, Value)>,
);

/// extensions of it (`provider`: a fact) and the value set's (`annotation`).
/// Returns `(carried_extensions, stored_decoded_properties, standard_ext_properties)` where
/// each standard extension-derived property carries its `(code, canonical_uri, property_value)`.
fn concept_extensions(
    provider: &impl Extensions,
    annotation: &Value,
    stored: bool,
) -> ConceptExtensionsResult {
    let mut exts = if stored {
        list(annotation, "extension").to_vec()
    } else {
        vec![]
    };
    let mut properties: Vec<(&'static str, &'static str, Value)> = vec![];
    for (source, from_valueset) in [
        (provider.extensions(), false),
        (annotation.extensions(), true),
    ] {
        if stored && from_valueset {
            continue;
        }
        for ext in source {
            let Some(name) = standard_extension(ext) else {
                continue;
            };
            let mapped = match (name, from_valueset) {
                ("codesystem-label", false) | ("valueset-label", true) => Some((
                    "label",
                    "http://hl7.org/fhir/concept-properties#label",
                    "valueString",
                )),
                ("codesystem-conceptOrder", false) | ("valueset-conceptOrder", true) => Some((
                    "order",
                    "http://hl7.org/fhir/concept-properties#order",
                    "valueDecimal",
                )),
                ("itemWeight", _) => Some((
                    "weight",
                    "http://hl7.org/fhir/concept-properties#itemWeight",
                    "valueDecimal",
                )),
                ("structuredefinition-standards-status", false) => Some((
                    "status",
                    "http://hl7.org/fhir/concept-properties#status",
                    "valueCode",
                )),
                _ => None,
            };
            if let Some((code, uri, kind)) = mapped {
                if let Some((_, value)) = typed(ext) {
                    let value = if kind == "valueDecimal" {
                        normalize_json_decimal(value)
                    } else {
                        value.clone()
                    };
                    let prop = json!({"code":code,(kind):value});
                    if let Some((_, _, old)) = properties.iter_mut().find(|(k, _, _)| *k == code) {
                        *old = prop;
                    } else {
                        properties.push((code, uri, prop));
                    }
                }
            } else if matches!(
                (name, from_valueset),
                (
                    "coding-sctdescid" | "rendering-style" | "rendering-xhtml",
                    _
                ) | ("codesystem-alternate", false)
                    | (
                        "valueset-supplement"
                            | "valueset-deprecated"
                            | "structuredefinition-standards-status"
                            | "valueset-concept-definition",
                        true
                    )
            ) && !exts.contains(ext)
            {
                exts.push(ext.clone());
            }
        }
    }
    let mut decoded = Vec::new();
    exts.retain(|ext| {
        if ext["url"] == PROPERTY_VALUE {
            decoded.push(crate::release::decode_extension(ext));
            false
        } else {
            true
        }
    });
    // Emit standard extension-derived properties in upstream JS `#addDetails` order:
    // label, order, weight, then standards-status.
    properties.sort_by_key(|(k, _, _)| match *k {
        "label" => 0,
        "order" => 1,
        "weight" => 2,
        "status" => 3,
        _ => 4,
    });
    (exts, decoded, properties)
}

fn release_warning(resource: &Value, source: &Value) -> Option<&'static str> {
    let reference = standards_status(resource);
    let origin = standards_status(source);
    match reference {
        Some("deprecated") => (origin != reference).then_some("warning-deprecated"),
        Some("withdrawn") => (origin != reference).then_some("warning-withdrawn"),
        _ if resource["status"] == "retired" => {
            (origin != Some("withdrawn")).then_some("warning-retired")
        }
        _ if resource["experimental"] == true => {
            (source["experimental"] != true).then_some("warning-experimental")
        }
        _ if resource["status"] == "draft" || reference == Some("draft") => {
            (source["status"] != "draft" && origin != Some("draft")).then_some("warning-draft")
        }
        _ => None,
    }
}

/// Adds `item` to `list` unless it is already there.
fn push_new<T: PartialEq>(list: &mut Vec<T>, item: T) {
    if !list.contains(&item) {
        list.push(item);
    }
}

fn add_warning(out: &mut Vec<Value>, url: &str, resource: &Value, source: &Value) {
    if !url.is_empty()
        && let Some(name) = release_warning(resource, source)
    {
        let entry = part(name, "valueUri", url);
        push_new(out, entry);
    }
}

fn requested_props(vs: &Value, p: &Value, release: crate::release::Release) -> Vec<String> {
    let mut out = Vec::new();
    let mut push_unique = |s: &str| {
        if !out.iter().any(|x| x == s) {
            out.push(s.to_owned());
        }
    };
    for s in values(p, "property").filter_map(Value::as_str) {
        push_unique(s);
    }
    for s in list(&vs["compose"], "property")
        .iter()
        .filter_map(Value::as_str)
    {
        push_unique(s);
    }
    // tx/xversion/xv-valueset.js `valueSetToR5` only unpacks the R4/R3 backport extension
    // on non-R5 releases; R5/R6 carry `compose.property` directly.
    if release.is_legacy() {
        for s in list(&vs["compose"], "extension")
            .iter()
            .filter(|e| field(e, "url").is_some_and(|u| u.ends_with("ValueSet.compose.property")))
            .filter_map(|e| typed(e)?.1.as_str())
        {
            push_unique(s);
        }
    }
    out
}

/// The stored tree rebuilt from the original occurrence order, of the rows returned: a row
/// left out (by `activeOnly`, `excludeNotForUI`, a text filter), or with no code, is not
/// there, and the rows under it move up to its parent (tx/workers/expand.js handleStored).
fn stored_hierarchy(
    source: &[Value],
    rows: &mut HashMap<usize, Value>,
    next_member: &mut usize,
) -> Vec<Value> {
    fn walk(
        source: &[Value],
        rows: &mut HashMap<usize, Value>,
        next_member: &mut usize,
        depth: usize,
    ) -> Vec<Value> {
        if depth > 128 {
            return Vec::new();
        }
        let mut result = Vec::new();
        for original in source {
            let projected = if field(original, "code").is_some() {
                let index = *next_member;
                *next_member += 1;
                rows.remove(&index)
            } else {
                None
            };
            let children = walk(list(original, "contains"), rows, next_member, depth + 1);
            if let Some(mut row) = projected {
                if !children.is_empty() {
                    row["contains"] = children.into();
                }
                result.push(row);
            } else {
                result.extend(children);
            }
        }
        result
    }
    walk(source, rows, next_member, 0)
}

// FHIRsmith's wording for an expansion over the limit (tx/workers/expand.js checkSource,
// #checkLimit, importValueSetItem). With no text filter, an include of a whole code system
// larger than the limit is refused before any code is read: the message names the value set
// with its version, and states the size when that include is the whole expansion. Otherwise
// the refusal comes from the include whose codes reach the limit: an import names the value
// set with its version, any other include names it without.
struct TooCostly<'a> {
    node: &'a Node,
    id: Option<&'a str>,
    limit: usize,
    active: bool,
    ui: bool,
}

impl TooCostly<'_> {
    fn versioned(&self) -> Option<&str> {
        self.node.canonical.as_deref().or(self.id)
    }

    fn plain(&self) -> Option<&str> {
        match self.node.canonical.as_deref() {
            Some(vs) => Some(vs.split('|').next().unwrap_or(vs)),
            None => self.id,
        }
    }

    fn produce(&self, name: Option<&str>) -> String {
        let limit = self.limit;
        match name {
            Some(name) => {
                format!("The value set '{name}' expansion has too many codes to produce (>{limit})")
            }
            None => format!(
                "The expansion of the value set in the request has too many codes to produce (>{limit})"
            ),
        }
    }

    fn display(&self, total: usize) -> String {
        match self.versioned() {
            Some(vs) => format!(
                "The value set '{vs}' expansion has {total} codes, which is too many to display ({})",
                self.limit
            ),
            None => self.produce(None),
        }
    }

    // The refusal FHIRsmith makes before reading any code, when there is no text filter.
    fn whole_system(&self) -> Option<String> {
        let n = self.node;
        if n.stored.is_some() {
            return None;
        }
        n.includes.iter().chain(&n.excludes).find_map(|c| {
            let s = c.system.as_ref()?;
            if !(c.concepts.is_empty() && c.whole_system(n)) {
                return None;
            }
            let size = n
                .view
                // (the whole system: the implicit value set's `constraint = *` counted as
                // FHIRsmith counts its include of the system)
                .page(s, ver(&c.version), &[], false, None, 0, 0)
                .ok()
                .filter(|size| size.total > self.limit)?;
            // (an edition is handed the compose and counts the selection, open or not:
            // tx/workers/expand.js processCodes)
            let exact = n.includes.len() == 1
                && n.excludes.is_empty()
                && !self.active
                && !n.active
                && !self.ui
                && (size.closed || n.view.uses_native_edition(s, &c.version));
            Some(if exact {
                self.display(size.total)
            } else {
                self.produce(self.versioned())
            })
        })
    }

    // The refusal once the expansion is known to be over the limit.
    fn message(
        &self,
        text: Option<&str>,
        missing: &MissingListed,
        exact_total: Option<usize>,
    ) -> Tx<String> {
        let n = self.node;
        if n.stored.is_some() {
            return Ok(match exact_total {
                Some(total) if text.is_none() => self.display(total),
                _ => self.produce(self.plain()),
            });
        }
        if text.is_none()
            && let Some(message) = self.whole_system()
        {
            return Ok(message);
        }
        // Which include takes the count over the limit decides only whether the message
        // names the value set with its version (an include of value sets alone). With
        // includes that are filter selections or whole systems only, the walk has already
        // selected (and so checked) each of them: the count is not repeated.
        if n.includes
            .iter()
            .all(|c| c.system.is_some() && c.concepts.is_empty() && c.imports.is_empty())
            && !involves_cpt(n)
        {
            return Ok(self.produce(self.plain()));
        }
        let active = self.active || n.active;
        let mut seen = KeySet::default();
        let mut total = 0usize;
        let includes = n.ordered_includes();
        for (i, c) in includes.iter().copied().enumerate() {
            n.view.check()?;
            // A selection no other clause can overlap is counted without reading its codes.
            if let Some(s) = &c.system
                && c.concepts.is_empty()
                && c.imports.is_empty()
                && let Some(fhir) = c.filters.fhir_only()
                && !n.excludes.iter().any(|e| can_contain(e, s))
                && !includes
                    .iter()
                    .enumerate()
                    .any(|(j, e)| i != j && can_repeat(n, e, s, &c.version))
            {
                total += n
                    .view
                    .page(s, ver(&c.version), fhir, active, text, 0, 0)
                    .map_err(|e| c.locate(e))?
                    .total;
            } else {
                for m in clause_keys(n, c, text, self.active, missing)?.members {
                    if total + seen.len() > self.limit {
                        break;
                    }
                    let identity = n.identity(&m.key);
                    if !seen.contains(&identity) && !n.excluded(&m.key)? {
                        seen.insert(identity);
                    }
                }
            }
            if total + seen.len() > self.limit {
                let import = c.system.is_none() && !c.imports.is_empty();
                return Ok(self.produce(if import {
                    self.versioned()
                } else {
                    self.plain()
                }));
            }
        }
        Ok(self.produce(self.plain()))
    }
}

/// The expansion parameters that report what the expansion of `n` used, in FHIRsmith's
/// order (tx/workers/expand.js handleCompose): first what `checkSource` adds for each include
/// and exclude (`used-fragment`), and a `versionsMatch` inferred from the compose
/// (checkForExclusionVersionSpecialCase); then the excludes and then the includes, each
/// adding the status warning and `used-codesystem` of its code system, then for each value
/// set it imports the status warning and `used-valueset`; an include of value sets alone then
/// copies the parameters of the first one's own expansion (importValueSet: the others only
/// test membership, and an include with a system or an exclude copies none). The version
/// rules applied (worker.foundParameters, recorded by checkSource in compose order: an
/// include's value set pins, then its code system's rule) close an imported value set's
/// list; those of `n` itself are returned, as the caller places them after `used-supplement`.
/// An imported value set's own language is its display language when the request and the
/// value sets above it gave none (worker.js seeValueSet), and its expansion echoes it.
/// `reached`: how many of `n.ordered_includes()` a paged walk reached before it stopped
/// (None: all); an include it did not reach reports nothing.
#[allow(clippy::too_many_arguments)]
fn report_used(
    n: &Node,
    source: &Value,
    out: &mut Vec<Value>,
    own_params: &HashSet<String>,
    language_set: bool,
    seen: &mut HashSet<NodeId>,
    reached: Option<usize>,
    fragment_systems: &mut Vec<String>,
) -> Vec<Value> {
    let mut rules = vec![];
    if !seen.insert(n.id) {
        return rules;
    }
    let mut language_set = language_set;
    for parameter in list(n.stored_expansion(), "parameter") {
        let Some(name) = field(parameter, "name") else {
            continue;
        };
        if typed(parameter).is_some() && !own_params.contains(name) {
            if name == "displayLanguage" {
                language_set = true;
            }
            push_new(out, parameter.clone());
        }
    }
    if !language_set && let Some(language) = &n.language {
        push_new(out, part("displayLanguage", "valueCode", language.as_str()));
        language_set = true;
    }
    let clause_url = |c: &Clause, s: &str| {
        if c.version.is_empty() {
            s.to_owned()
        } else {
            format!("{}|{}", s, c.version)
        }
    };
    // checkSource, in compose order: includes, then excludes
    for key in ["include", "exclude"] {
        for c in n.clauses_in_compose_order(key) {
            for child in &c.imports {
                if let Some(url) = &child.canonical
                    && let Some((name, binding)) =
                        n.import_version_defaults.iter().find(|(_, b)| b == url)
                {
                    push_new(&mut rules, part(name, "valueUri", binding.as_str()));
                }
            }
            let Some(s) = &c.system else { continue };
            if let Some((name, criterion)) = &c.applied_version_rule {
                push_new(
                    &mut rules,
                    part(name, "valueUri", format!("{s}|{criterion}")),
                );
            }
            let url = clause_url(c, s);
            if let Some(meta) = n.view.release_metadata("CodeSystem", s, ver(&c.version))
                && meta["content"] == "fragment"
                && !n.view.can_decide_code_absence(s, ver(&c.version))
            {
                push_new(out, part("used-fragment", "valueUri", url.as_str()));
                fragment_systems.push(s.to_owned());
            }
        }
    }
    // a pin of a value set not reached by the walk above (it is still recorded)
    for (name, binding) in &n.import_version_defaults {
        push_new(&mut rules, part(name, "valueUri", binding.as_str()));
    }
    if n.versions_match && !n.versions_match_asked {
        push_new(out, part("versionsMatch", "valueBoolean", true));
    }
    let walked: Option<Vec<&Clause>> =
        reached.map(|r| n.ordered_includes().into_iter().take(r).collect());
    for c in n.reported_clauses() {
        let excluded = n.excludes.iter().any(|e| e.id == c.id)
            || n.dropped
                .iter()
                .any(|(k, _, d)| *k == "exclude" && d.id == c.id);
        if let (Some(walked), Some(r)) = (&walked, reached)
            && !excluded
            && !walked.iter().any(|w| w.id == c.id)
            && !n
                .dropped
                .iter()
                .any(|(_, position, d)| d.id == c.id && *position < r)
        {
            continue;
        }
        if let Some(s) = &c.system {
            let url = clause_url(c, s);
            // (an excluded code system is checked as a resource it is not, and never warns)
            if !excluded
                && let Some(meta) = n.view.release_metadata("CodeSystem", s, ver(&c.version))
            {
                add_warning(out, &url, &meta, source);
            }
            push_new(out, part("used-codesystem", "valueUri", url.as_str()));
        }
        for child in &c.imports {
            if let Some(url) = &child.canonical {
                if let Some(meta) = child.view.value_set_metadata(url, None) {
                    add_warning(out, url, &meta, source);
                }
                push_new(out, part("used-valueset", "valueUri", url.as_str()));
            }
        }
        if c.system.is_none()
            && !excluded
            && let Some(first) = c.imports.first()
        {
            let child_source = first
                .canonical
                .as_ref()
                .and_then(|url| first.view.value_set_metadata(url, None))
                .map(|meta| json!({ "status": meta["status"] }))
                .unwrap_or_else(|| source.clone());
            let child_rules = report_used(
                first,
                &child_source,
                out,
                own_params,
                language_set,
                seen,
                None,
                fragment_systems,
            );
            for rule in child_rules {
                push_new(out, rule);
            }
        }
    }
    rules
}

/// The members a user may select (`excludeNotForUI`): not abstract, however they came to be
/// in the value set: the whole code system, a filter, a list of codes, an imported value set
/// or a stored expansion (FHIRsmith tx/workers/expand.js `#passesStatus`, importValueSet of
/// an expansion made with the same parameters, handleStored).
fn selectable(node: &Node, members: Vec<Member>) -> Tx<Vec<Member>> {
    let mut selectable = Vec::new();
    for chunk in members.chunks(256) {
        let facts = fact_groups(&node.view, chunk)?;
        selectable.extend(
            chunk
                .iter()
                .filter(|m| {
                    !m.annotation.as_deref().is_some_and(abstract_code)
                        && !facts.get(&m.key).is_some_and(Fact::is_abstract)
                })
                .cloned(),
        );
    }
    Ok(selectable)
}

/// Whether the value set includes all of an installed edition of `system` that has a
/// grammar, so that the expansion is open: an include with no concept list and no filters;
/// what it imports does not matter (an imported value set leaves the expansion closed). A
/// filter that leaves the expansion open (CPT `modified = true`) gives no reason, as in
/// FHIRsmith (tx/workers/expand.js includeCodes adds the reason for a whole code system only).
fn contains_open_grammar(n: &Node, system: &str) -> bool {
    n.stored.is_none()
        && n.includes.iter().any(|c| {
            c.concepts.is_empty()
                && c.system.as_deref() == Some(system)
                && n.view.uses_native_edition(system, &c.version)
                && !c.has_filters()
        })
}

pub(super) fn expand(view: &View, p: &Value, flat: Option<&mut Option<FlatPage>>) -> Tx<Value> {
    let traced = crate::trace::span(crate::trace::Kind::Vs, None, || {
        format!(
            "expand {}",
            string(p, "url").unwrap_or("(inline value set)")
        )
    });
    let out = expand_traced(view, p, flat);
    if traced.is_on()
        && let Ok(vs) = &out
    {
        traced.note("codes", list(&vs["expansion"], "contains").len());
        traced.note("total", vs["expansion"]["total"].clone());
    }
    out
}

fn expand_traced(view: &View, p: &Value, flat: Option<&mut Option<FlatPage>>) -> Tx<Value> {
    validate::check_display_language(view, p)?;
    let warnings = same_url_supplement_issues(view, p);
    if warnings.is_empty() {
        return expand_value_set(view, p, flat);
    }
    match expand_value_set(view, p, flat) {
        Ok(mut vs) => {
            attach_issues(&mut vs, warnings)?;
            Ok(vs)
        }
        Err(e) => Err(e.with_issues(warnings)),
    }
}

struct ExpandRequest {
    view: View,
    vs: Definition,
    node: Rc<Node>,
    merged_params: Option<(Value, Value)>,
    offset: usize,
    unpaged: bool,
    limit: usize,
    raw_count: Option<usize>,
    requested_count: bool,
    count: usize,
    paging: bool,
    active: bool,
    ui: bool,
    cpt: bool,
}

impl ExpandRequest {
    fn params<'a>(&'a self, orig: &'a Value) -> &'a Value {
        self.merged_params.as_ref().map_or(orig, |(m, _)| m)
    }

    fn text<'a>(&'a self, orig: &'a Value) -> Option<&'a str> {
        string(self.params(orig), "filter").filter(|s| !s.trim().is_empty())
    }
}

fn parse_request(view: &View, p: &Value) -> Tx<ExpandRequest> {
    let view = view.for_expansion();
    let compiling = crate::trace::span(crate::trace::Kind::Sql, None, || {
        "compile compose: resolve the value set, its imports and code systems".into()
    });
    let (vs, node) = root(&view, p, false)?;
    if compiling.is_on() {
        compiling.note("includes", node.includes.len());
        compiling.note("excludes", node.excludes.len());
    }
    drop(compiling);
    let merged_params = compose::merge_expansion_parameters(&vs, p);
    let (p, view) = match &merged_params {
        Some((merged, delta)) => {
            validate::check_display_language(&view, merged)?;
            (merged, view.with_params(delta))
        }
        None => (p, view),
    };
    let offset = number(p, "offset", 0)?;
    // Publisher uses -1 for an unpaged expansion, still subject to the server limit.
    let unpaged =
        arg(p, "count").is_some_and(|v| v.as_i64() == Some(-1) || v.as_str() == Some("-1"));
    // FHIRsmith tx/tx.js externalLimit: 10,000 codes, or what the X-Too-Costly-Threshold header
    // asks for up to 100,000. The `limit` parameter can only lower it.
    let server_limit = number(p, "__Too-Costly-Threshold", 10000)?.min(100_000);
    let limit = match number(p, "limit", 0)? {
        0 => server_limit,
        n => n.min(server_limit),
    };
    let text = string(p, "filter").filter(|s| !s.trim().is_empty());
    let raw_count = (arg(p, "count").is_some() && !unpaged)
        .then(|| number(p, "count", 0))
        .transpose()?;
    // A count above the limit does not ask for a page, nor with a text filter does a count
    // that ends past the limit (FHIRsmith tx/workers/expand.js #pageFits): the expansion is
    // returned whole from the offset when it is within the limit and refused as too costly
    // when it is not, as when no count is given.
    let requested_count = raw_count
        .is_some_and(|c| c <= limit && (text.is_none() || c.saturating_add(offset) <= limit));
    let count = if requested_count {
        raw_count.unwrap_or(0)
    } else {
        limit.saturating_add(1)
    };
    // Only a paged walk (a count, no text filter) can stop before an include whose code
    // system is not available (see Node::deferred).
    let paging = requested_count && count > 0 && text.is_none();
    if !paging && let Some((_, e)) = node.deferred.first() {
        return Err(e.clone());
    }
    let active = flag(p, "activeOnly");
    let ui = flag(p, "excludeNotForUI");
    let too_costly = TooCostly {
        node: &node,
        id: field(&vs, "id"),
        limit,
        active,
        ui,
    };
    let refused = |message| {
        TxError::new(422, "too-costly", message)
            .with_terminology("too-costly", "VALUESET_TOO_COSTLY")
    };
    if !requested_count
        && text.is_none()
        && !flag(p, "__closed-only")
        && let Some(message) = too_costly.whole_system()
    {
        return Err(refused(message));
    }
    let cpt = involves_cpt(&node);
    // a text filter on an include that is not a list of codes, of an edition without text
    // search (no meta `search`, 4.4), is refused
    // (a whole include that selects nothing was dropped: `compile`)
    let dropped = node.dropped.iter().filter(|(key, ..)| *key == "include");
    let unsearchable = node
        .includes
        .iter()
        .chain(dropped.map(|(.., c)| c))
        .find_map(|c| {
            let system = c.system.as_deref()?;
            let no_search = (node.view.uses_native_edition(system, &c.version)
                && node
                    .view
                    .edition_config(system, &c.version)
                    .is_some_and(|cfg| cfg.reading.search.is_none()))
                || (matches!(
                    system,
                    crate::procedural::LANG | "http://unitsofmeasure.org"
                ) && c.has_filters());
            (no_search && c.concepts.is_empty() && c.imports.is_empty()).then_some(system)
        });
    if text.is_some()
        && let Some(system) = unsearchable
    {
        return Err(TxError::new(
            422,
            "not-supported",
            format!("Text search is not supported for the code system '{system}'"),
        )
        .with_terminology("not-supported", "TEXT_SEARCH_NOT_SUPPORTED"));
    }
    // expansionLimits.wholeSystem `refuse`: whole-system iteration is refused (OMOP, cs-omop.js
    // `iterator`, PR `#492` `a2fcfb4b` -> typed 422 `too-costly` `CODESYSTEM_TOO_LARGE_TO_ITERATE`),
    // checked after TEXT_SEARCH_NOT_SUPPORTED (tx/workers/expand.js:1290-1340).
    let whole_refused = node.includes.iter().find_map(|c| {
        let s = c.system.as_deref()?;
        let cfg = node
            .view
            .edition_config(s, &c.version)
            .filter(|_| node.view.uses_native_edition(s, &c.version))?;
        (cfg.reading.expansion_limits.whole_system == crate::edition::reading::WholeSystem::Refuse
            && c.concepts.is_empty()
            && c.imports.is_empty()
            && !c.has_filters())
        .then_some(s)
    });
    if let Some(system) = whole_refused
        && !(count == 0 && node.excludes.is_empty() && node.includes.len() == 1)
    {
        return Err(TxError::new(
            422,
            "too-costly",
            format!("The code system '{system}' is too large to iterate"),
        )
        .with_terminology("too-costly", "CODESYSTEM_TOO_LARGE_TO_ITERATE"));
    }
    Ok(ExpandRequest {
        view,
        vs,
        node,
        merged_params,
        offset,
        unpaged,
        limit,
        raw_count,
        requested_count,
        count,
        paging,
        active,
        ui,
        cpt,
    })
}

struct SelectedPage {
    page: Selection,
    walked: usize,
    total: usize,
    missing: MissingListed,
    cap_cut: Option<(String, usize)>,
    has_duplicate: bool,
    reached: Option<usize>,
}

fn select_page(req: &ExpandRequest, orig_p: &Value) -> Tx<SelectedPage> {
    let p = req.params(orig_p);
    let text = req.text(orig_p);
    let ExpandRequest {
        vs,
        node,
        offset,
        limit,
        raw_count,
        requested_count,
        count,
        paging,
        active,
        ui,
        cpt,
        ..
    } = req;
    let (offset, limit, raw_count, requested_count, count, paging, active, ui, cpt) = (
        *offset,
        *limit,
        *raw_count,
        *requested_count,
        *count,
        *paging,
        *active,
        *ui,
        *cpt,
    );
    let too_costly = TooCostly {
        node,
        id: field(vs, "id"),
        limit,
        active,
        ui,
    };
    let refused = |message| {
        TxError::new(422, "too-costly", message)
            .with_terminology("too-costly", "VALUESET_TOO_COSTLY")
    };
    let stop = paging.then(|| offset.saturating_add(count).max(limit));
    let mut missing = MissingListed::default();
    let indexed = if ui || active || node.active || cpt {
        None
    } else {
        direct_list(node, offset, count, text, &mut missing, stop)?
    };
    let can_defer_missing = indexed.is_none()
        && !cpt
        && !ui
        && stop.is_some()
        && node.stored.is_none()
        && node.unknown_codes.is_empty()
        && node.excludes.iter().all(|e| e.imports.is_empty())
        && node.ordered_includes().first().is_some_and(|c| {
            c.system.is_some()
                && c.concepts.is_empty()
                && c.imports.is_empty()
                && c.system.as_deref() != Some(crate::procedural::UCUM)
        });
    let mut missing_collected = false;
    let missing_valid_limit = (text.is_none()
        && !active
        && !ui
        && !cpt
        && count > 0
        && node.ordered_includes().iter().all(|c| {
            c.system.is_some()
                && !c.concepts.is_empty()
                && c.filters.is_empty()
                && c.imports.is_empty()
        }))
    .then_some(stop)
    .flatten();
    if indexed.is_none() && !can_defer_missing {
        missing.collect_with_limit(node, &mut HashSet::new(), missing_valid_limit)?;
        missing_collected = true;
    }
    let mut cap_cut = None;
    let mut has_duplicate = false;
    let (mut page, total) = if cpt {
        crate::trace::annotate("path", || "CPT walk".into());
        let walk = cpt_walk(
            node,
            text,
            active,
            &missing,
            (requested_count && count > 0).then(|| offset.saturating_add(count)),
            (!ui).then_some(stop).flatten(),
            requested_count && count == 0,
        )?;
        has_duplicate = walk.has_duplicate;
        cap_cut = walk.cut.then_some(walk.limited.clone()).flatten();
        let mut page = walk.selection;
        let walked = if ui {
            page.members = selectable(node, page.members)?;
            page.members.len()
        } else {
            walk.walked
        };
        page.members = page.members.into_iter().skip(offset).take(count).collect();
        (page, (walked, walk.total))
    } else if let Some((page, total)) = indexed {
        crate::trace::annotate("path", || "listed codes by stored ordinals".into());
        (page, (total, total))
    } else if !ui
        && let Some((page, total)) = direct(
            node,
            offset,
            count,
            active,
            text,
            &mut missing,
            &mut missing_collected,
            stop,
            &mut has_duplicate,
        )?
    {
        crate::trace::annotate("path", || "one page per include".into());
        (page, (total, total))
    } else {
        if !missing_collected {
            missing.collect(node, &mut HashSet::new())?;
        }
        crate::trace::annotate("path", || {
            "every member of every include, then the page".into()
        });
        let mut s = keys_tracking(node, text, active, &missing, &mut has_duplicate)?;

        if ui {
            s.members = selectable(node, s.members)?;
        }
        let total = s.members.len();
        s.members = s.members.into_iter().skip(offset).take(count).collect();
        (s, (total, total))
    };
    page.closed &= excludes_closed(node)?;
    // `walked`: how many codes the walk sees, which the response limit applies to (for CPT,
    // fewer than the total: see `cpt_walk`).
    let (walked, total) = total;
    // Only counting (count=0), FHIRsmith walks a compose with no whole-system include up to
    // its walk limit, and refuses one that has more codes (tx/workers/expand.js #checkLimit,
    // the walkLimit check of a compose handed to the provider); a whole-system include is
    // counted without a walk.
    if requested_count
        && count == 0
        && walked > EXPAND_POLICY.walk_limit
        && !cpt
        && !node.includes.iter().any(|c| c.whole_system(node))
    {
        let walk = TooCostly {
            limit: EXPAND_POLICY.walk_limit,
            ..too_costly
        };
        return Err(refused(walk.produce(walk.plain())));
    }
    // Paged walk limit (tx/workers/expand.js #walk + handleCompose:2188):
    // `this.paging = this.count > 0 && this.offset >= 0 && filter.isNull` uses raw `count`;
    // once at least one code is walked before the page (offset > 0), refuse if
    // walked_before_page + raw_count exceeds WALK_LIMIT.
    // Single-edition composes delegated to a native SQLite provider (`processSelection` /
    // `handlesSelecting`, expand.js:1316) set `this.paging = false; this.providerPaged = true`
    // and page directly without walking.
    let provider_paged = node.stored.is_none()
        && !node.includes.is_empty()
        && node.includes[0].system.as_deref().is_some_and(|sys| {
            let ver = node.includes[0].version.as_str();
            node.view.edition_config(sys, ver).is_some()
                && node.includes.iter().chain(&node.excludes).all(|c| {
                    c.imports.is_empty()
                        && c.system.as_deref() == Some(sys)
                        && c.version.as_str() == ver
                })
        });
    if let Some(rc) = raw_count
        && rc > 0
        && text.is_none()
        && !provider_paged
        && offset > 0
        && walked > 0
        && walked.min(offset).saturating_add(rc) > EXPAND_POLICY.walk_limit
    {
        let walk_limit = EXPAND_POLICY.walk_limit;
        let msg = match too_costly.versioned() {
            Some(label) => format!(
                "The value set '{label}' can't be paged to offset {offset} with count {rc}: the server walks at most {walk_limit} codes to reach a page"
            ),
            None => format!(
                "The value set in the request can't be paged to offset {offset} with count {rc}: the server walks at most {walk_limit} codes to reach a page"
            ),
        };
        return Err(TxError::new(422, "too-costly", msg)
            .with_terminology("too-costly", "VALUESET_TOO_COSTLY_PAGE"));
    }
    // $translate's own request for a scope it can list in full; not a client parameter.
    if !page.closed && flag(p, "__closed-only") {
        return Err(unsupported(
            "Requested complete expansion includes an open selection",
        ));
    }
    // The limit is on the whole expansion, whatever the offset.
    if !requested_count && walked > limit {
        let message = too_costly.message(text, &missing, page.closed.then_some(total))?;
        return Err(refused(message));
    }
    // FHIRsmith checks required supplements after the compose walk, and a paged walk that
    // stops once its page is full never reaches the check (tx/workers/expand.js
    // #finishIfPageFilled, #walkFinishesAfterPage): it stops when the provider vouches for
    // the size of the one selection walked, or when the codes seen reach the response limit.
    let one_selection = match (&node.includes[..], node.excludes.is_empty()) {
        ([only], true) => {
            only.system.is_some()
                && only.imports.is_empty()
                && only.concepts.is_empty()
                && only.filters.len() <= 1
                && !active
                && !node.active
                && text.is_none()
                && node.deferred.is_empty()
        }
        _ => false,
    };
    // (CPT gives no size: its walk runs on.)
    let walk_stops_at_page = requested_count
        && count > 0
        && page.row_len() >= count
        && ((one_selection && !cpt) || walked >= limit);
    // How many includes FHIRsmith's paged walk reaches: it stops in the include where the
    // codes it has seen reach the page's end and the response limit (None: it reaches all).
    let reached = (paging && page.row_len() >= count)
        .then(|| {
            let stop = offset.saturating_add(count).max(limit);
            page.ends
                .iter()
                .position(|&(seen, _)| seen >= stop)
                .map(|i| i + 1)
        })
        .flatten();
    // (an include the walk does not reach does not open the expansion)
    if let Some(r) = reached
        && let Some(&(_, closed)) = page.ends.get(r - 1)
    {
        page.closed = closed && excludes_closed(node)?;
    }
    if let Some((_, e)) = node
        .deferred
        .iter()
        .find(|(position, _)| reached.is_none_or(|r| *position < r))
    {
        return Err(e.clone());
    }
    // For a stored expansion, `stored_expansion::refusal` has already verified all required
    // supplements against `stored.parameter`'s `used-supplement` (tx/workers/expand.js:2295-2300).
    if !walk_stops_at_page && node.stored.is_none() {
        required_supplements(node)?;
    }
    Ok(SelectedPage {
        page,
        walked,
        total,
        missing,
        cap_cut,
        has_duplicate,
        reached,
    })
}

struct HydrateConfig<'a> {
    view: &'a View,
    node: &'a Node,
    props: &'a [String],
    has_uri_selector: bool,
    effective_named_tags: Option<&'a [&'a str]>,
    strict_prefs: Option<&'a crate::LanguagePreferences<'a>>,
    hierarchy: bool,
    versions_vary: bool,
    walked: &'a HashSet<&'a str>,
    whole: &'a HashSet<&'a str>,
    show_des: bool,
    selectors: &'a [&'a str],
    sort_prop: Option<&'a str>,
    requested: properties::Ranks<'a>,
    want_definition: bool,
    need_normal_form: bool,
    need_normal_form_terse: bool,
    stream_rows: bool,
}

struct HydrateState<'a> {
    declarations: Vec<Value>,
    declared: HashMap<String, Option<String>>,
    used_properties: HashSet<String>,
    contains: Vec<Value>,
    wire_rows: Vec<WireRow>,
    parents: HashMap<usize, usize>,
    stored_rows: HashMap<usize, Value>,
    provider_indices: HashMap<Key, usize>,
    used_supplements: Vec<Value>,
    sort_props: Option<Vec<sort::PropKey>>,
    referenced_for: HashSet<(&'a str, &'a str)>,
    projection: properties::Projection<'a>,
}

/// Single-edition pages already have a common system and version. Keep the
/// reader's code map rather than rebuilding those strings on every key.
enum ChunkFacts {
    Edition(HashMap<String, Fact>),
    Mixed(HashMap<Key, Fact>),
}

/// Yield one fact per position, including missing rows. The reader returns at
/// most one fact per requested key, so a full map guarantees unique keys.
fn aligned_facts<'a, K: Eq + std::hash::Hash + 'a>(
    keys: impl ExactSizeIterator<Item = &'a K> + Clone,
    mut facts: HashMap<K, Fact>,
) -> impl Iterator<Item = Fact> {
    let mut repeated = HashSet::new();
    if facts.len() < keys.len() {
        let mut seen = HashSet::with_capacity(keys.len());
        for key in keys.clone() {
            if !seen.insert(key) {
                repeated.insert(key);
            }
        }
    }
    keys.map(move |key| {
        if repeated.contains(key) {
            facts.get(key).cloned()
        } else {
            facts.remove(key)
        }
        .unwrap_or_default()
    })
}

fn hydrate_rows<'a>(
    cfg: &HydrateConfig<'a>,
    state: &mut HydrateState<'a>,
    members: &'a [Member],
    page_ids: Option<&[crate::edition::Id]>,
) -> Tx<()> {
    let node = cfg.node;
    let hierarchy = cfg.hierarchy;
    let show_des = cfg.show_des;
    let selectors = cfg.selectors;
    let props = cfg.props;
    let has_uri_selector = cfg.has_uri_selector;
    let need_normal_form = cfg.need_normal_form;
    let need_normal_form_terse = cfg.need_normal_form_terse;
    for (chunk_idx, chunk) in members.chunks(512).enumerate() {
        let reading = crate::trace::span(crate::trace::Kind::Rows, None, || {
            format!("read facts of {} codes", chunk.len())
        });
        // (rows of a native edition that never nests (`compatibility.expansionNeverNests`:
        // SNOMED CT, LOINC) or has no hierarchy (RxNorm) are not nested by their parent)
        let nested = hierarchy
            && (node.stored.is_some()
                || chunk
                    .iter()
                    .any(|m| !node.view.rows_never_nest(&m.key.system, &m.key.version)));
        let facts = match page_ids {
            Some(all_ids) => ChunkFacts::Edition(edition_facts_by_code(
                &node.view,
                chunk,
                &all_ids[chunk_idx * 512..chunk_idx * 512 + chunk.len()],
                show_des,
                selectors,
                props,
                has_uri_selector,
                nested,
            )?),
            None => ChunkFacts::Mixed(fact_groups_masked(
                &node.view,
                chunk,
                show_des,
                selectors,
                props,
                has_uri_selector,
                nested,
            )?),
        };
        // Batched SNOMED CT normal forms (only when requested by name) and LOINC lookup
        // mappings (only when `*` or a map key is requested): one query per chunk instead of
        // per-code lookups.
        let mut sct_normal_forms: HashMap<Key, (Option<String>, Option<String>)> = HashMap::new();
        if need_normal_form || need_normal_form_terse {
            let mut groups: HashMap<(usize, &str), (&View, Vec<String>)> = HashMap::new();
            for m in chunk {
                let bound = m.source.as_deref().unwrap_or(&node.view);
                if bound.snomed_grammar(&m.key.system) {
                    groups
                        .entry((bound as *const View as usize, m.key.version.as_str()))
                        .or_insert_with(|| (bound, Vec::new()))
                        .1
                        .push(m.key.code.clone());
                }
            }
            for ((_, version), (bound, codes)) in groups {
                let forms = match bound.snomed_normal_forms(
                    ver(version),
                    &codes,
                    need_normal_form,
                    need_normal_form_terse,
                ) {
                    Ok(f) => f,
                    Err(e) if e.status == 404 => continue,
                    Err(e) => return Err(e),
                };
                for (code, pair) in forms {
                    sct_normal_forms.insert(
                        Key {
                            system: crate::edition::SCT.into(),
                            version: version.into(),
                            code,
                        },
                        pair,
                    );
                }
            }
        }
        drop(reading);
        let emit = |(m, fact)| build_row(cfg, state, m, fact, &sct_normal_forms);
        match facts {
            ChunkFacts::Edition(rows) => {
                let keys = chunk.iter().map(|m| &m.key.code);
                chunk
                    .iter()
                    .zip(aligned_facts(keys, rows))
                    .try_for_each(emit)?;
            }
            ChunkFacts::Mixed(rows) => {
                let keys = chunk.iter().map(|m| &m.key);
                chunk
                    .iter()
                    .zip(aligned_facts(keys, rows))
                    .try_for_each(emit)?;
            }
        }
    }
    Ok(())
}

fn build_row<'a>(
    cfg: &HydrateConfig<'a>,
    state: &mut HydrateState<'a>,
    m: &'a Member,
    mut fact: Fact,
    sct_normal_forms: &HashMap<Key, (Option<String>, Option<String>)>,
) -> Tx<()> {
    let HydrateConfig {
        view,
        node,
        effective_named_tags,
        strict_prefs,
        hierarchy,
        versions_vary,
        walked,
        whole,
        show_des,
        selectors,
        stream_rows,
        ..
    } = *cfg;
    let HydrateState {
        used_supplements,
        referenced_for,
        ..
    } = state;
    // When a code system resource concept has no base `display` (only designations) and
    // neither supplements nor displayLanguage triggered `apply_facts`, pick its display
    // from its designations via `preferred_designation` (tx/library/designations.js).
    if fact.display.is_none()
        && fact.localized_designation.is_none()
        && fact.base_language.is_some()
        && strict_prefs.is_none()
    {
        let base = fact.base_language().filter(|l| !l.is_empty());
        // `flat_rows` omits designations when `show_des == false` and `langs` is empty;
        // fetch the full fact only for the rare concept whose base display is absent.
        let fallback_designations: Vec<Designation> = if fact.designations().is_empty() {
            m.source
                .as_deref()
                .unwrap_or(&node.view)
                .fact(&m.key.system, ver(&m.key.version), &m.key.code)?
                .and_then(|full| full.designations)
                .unwrap_or_default()
        } else {
            vec![]
        };
        let pool = if fact.designations().is_empty() {
            fallback_designations.as_slice()
        } else {
            fact.designations()
        };
        if !pool.is_empty() {
            let candidates: Vec<_> = pool
                .iter()
                .map(|d| crate::indexed::Candidate::of(d, base))
                .collect();
            if let Some(idx) = crate::indexed::preferred_designation(&candidates, &[] as &[&str]) {
                let selected = pool[idx].clone();
                fact.display = selected.value_text().cloned();
                fact.localized_designation = Some(selected);
            }
        }
    } else if let Some(prefs) = strict_prefs
        && fact.base_display.is_none()
        && let Some(loc) = fact.localized_designation.as_ref()
        && let Some(loc_lang) = loc.language().filter(|l| !l.is_empty())
        && !prefs.matches_any(loc_lang)
    {
        fact.display = None;
        fact.localized_designation = None;
    }
    // (a flat row of a code system resource notes it: its designations are not copied)
    let explicit_preference = match fact.explicit_preference {
        Some(noted) => noted,
        None => fact
            .designations()
            .iter()
            .any(|d| crate::catalog::explicit_preference(d, fact.display())),
    };
    // the language of the code system's display designation, where its designations say it
    // (an internal provider's `preferredForLanguage` display, or for native editions like
    // SNOMED CT whose items carry `en` while `code_system.default_language` is `en-US`,
    // the matching designation's own language; see `vs_display_swap`)
    let listed_display_language: Option<Option<String>> = fact.display().and_then(|display| {
        let mut all = fact
            .expansion_designations
            .as_deref()
            .into_iter()
            .flatten()
            .chain(fact.designations());
        all.clone()
            .find(|d| d.use_code() == Some("preferredForLanguage") && d.value() == Some(display))
            .or_else(|| {
                all.find(|d| {
                    d.value() == Some(display)
                        && d.language().is_some_and(|l| !l.is_empty())
                        && d.use_code() != Some("900000000000003001")
                })
            })
            .map(|d| d.language().filter(|l| !l.is_empty()).map(str::to_owned))
    });
    // the designations a row lists, moved out of its facts (nothing below reads them
    // there): the code system's own, and those a supplement added after them
    let (native_designations, additional) = if !show_des {
        (vec![], vec![])
    } else if let Some(mut listed) = fact.expansion_designations.take() {
        // `catalog.rs` reverses UCUM's `[code, analysis]` pair into `[analysis, code]`
        // assuming `code` will be dropped as the display; when a supplement localizes
        // `display`, both remain and JS (`cs-ucum.js` `designations()`) lists `code`
        // before `analysis`. Keeping `[code, analysis]` works in both cases because
        // `removed_pref` drops `code` when `display == code`.
        if m.key.system == crate::procedural::UCUM
            && listed.len() >= 2
            && listed[1].value() == Some(m.key.code.as_str())
        {
            listed.swap(0, 1);
        }
        let base = fact.native_designation_count.unwrap_or(0);
        let mut all = fact.designations.take().unwrap_or_default();
        let additional = all.split_off(base.min(all.len()));
        (listed, additional)
    } else {
        (fact.designations.take().unwrap_or_default(), vec![])
    };
    let f = &fact;
    // FHIRsmith reports every supplement in use that is not global for the code
    // system of each code it includes, whether or not the supplement has the code,
    // BEFORE per-concept display/designation supplements are added
    // (tx/workers/expand.js includeCodeAndDescendants:2080 / includeCode:433
    // cs.listSupplements(false) before preferredDesignation / designations at 541-555).
    if node.stored.is_none()
        && !m.is_stored()
        && referenced_for.insert((m.key.system.as_str(), m.key.version.as_str()))
    {
        for supplement in node
            .view
            .referenced_supplements(&m.key.system, ver(&m.key.version))
        {
            let supplement = Value::String(supplement);
            if !used_supplements.contains(&supplement) {
                used_supplements.push(supplement)
            }
        }
    }
    for supplement in &f.used_supplements {
        let supplement = Value::from(supplement);
        if !used_supplements.contains(&supplement) {
            used_supplements.push(supplement)
        }
    }
    let a = m.annotation.as_deref().unwrap_or(&Value::Null);
    let is_stored = m.is_stored();
    // A code of a stored expansion, the value set's own or one it imports, keeps the
    // version its row states, or the row above it of the same system states
    // (tx/workers/expand.js handleStored, importValueSetItem: the rows as stored)
    let version = ((versions_vary || m.with_version || is_stored) && !m.key.version.is_empty())
        .then(|| m.key.version.clone());
    let mut stored_extras = Vec::new();
    if !view.release.is_legacy() && is_stored {
        for key in [
            "id",
            "_system",
            "_version",
            "_code",
            "_display",
            "_inactive",
            "_abstract",
            "modifierExtension",
        ] {
            if let Some(value) = a.get(key) {
                stored_extras.push((key, value.clone()));
            }
        }
    }
    let native = node.view.has_native_edition(&m.key.system, &m.key.version);
    let procedural = matches!(
        m.key.system.as_str(),
        crate::procedural::UCUM | crate::procedural::MIME | crate::procedural::LANG
    );
    let provider_display = !is_stored
        && (native
            || procedural
            || explicit_preference
            || f.base_display.is_some()
            || f.display.is_some());
    let include_pick = effective_named_tags
        .filter(|ranges| {
            !ranges.is_empty()
                && !is_stored
                && !native
                && !procedural
                && f.localized_designation.is_none()
        })
        .and_then(|ranges| {
            let wanted = |tag: &str| {
                ranges
                    .iter()
                    .any(|t| crate::indexed::language_matches(tag, t))
            };
            let base = f.base_language().unwrap_or("en");
            if wanted(base) {
                return None;
            }
            list(a, "designation")
                .iter()
                .find(|d| field(d, "language").is_some_and(wanted))
                .and_then(|d| field(d, "value"))
        });
    // tx/workers/expand.js:302-309 (`listDisplaysFromIncludeConcept`): on STU3
    // (`!VersionUtilities.isR4Plus`), an explicit `compose.include.concept.display`
    // clears prior provider displays/designations and becomes the sole base display.
    let r3_override_display =
        !is_stored && view.release == crate::release::Release::R3 && field(a, "display").is_some();
    let preferred = if is_stored {
        field(a, "display")
    } else if r3_override_display {
        include_pick.or_else(|| field(a, "display"))
    } else if m.key.system == crate::procedural::UCUM && f.localized_designation.is_none() {
        Some(m.key.code.as_str())
    } else if let Some(pick) = include_pick {
        Some(pick)
    } else if provider_display {
        f.display().or_else(|| field(a, "display"))
    } else {
        field(a, "display").or_else(|| f.display())
    };
    let withheld_base = !is_stored
        && f.localized_designation.is_none()
        && f.base_language()
            .is_some_and(|base| strict_prefs.is_some_and(|prefs| !prefs.matches_any(base)));
    // FHIRsmith d7681bf9, fd98355a, d634e342 (tx/workers/expand.js includeCode): a display the
    // value set gives for the code is the display in the expansion, in place of the code
    // system's display in the same language, and the code system's display is returned as a
    // designation (use: SNOMED CT acceptable) - except where the code system's displays are
    // only advisory (UCUM)
    let ucum = m.key.system == crate::procedural::UCUM;
    let cs_display = preferred;
    let swap = vs_display_swap(
        view,
        node,
        m,
        f,
        a,
        VsDisplaySwap {
            candidate: !is_stored
                && !r3_override_display
                && include_pick.is_none()
                && !withheld_base
                && ((ucum && f.localized_designation.is_none())
                    || (provider_display && f.display().is_some())),
            native,
            listed_display_language: listed_display_language.as_ref(),
            cs_display,
        },
    )?;
    let preferred = match &swap {
        Some(_) => field(a, "display"),
        None => preferred,
    };
    let row_display: Option<Text> = preferred.filter(|_| !withheld_base).map(|s| {
        if !is_stored && f.display() == Some(s) {
            f.display.clone().unwrap()
        } else {
            Text::copy(s)
        }
    });
    let row_inactive = a["inactive"] == true || (!is_stored && f.is_inactive());
    let row_abstract = a["abstract"] == true || (!is_stored && f.is_abstract());
    let mut row_designations: Vec<WireDesignation> = Vec::new();
    if let Some(Some(acceptable)) = &swap
        && !ucum
    {
        row_designations.push(WireDesignation::Typed(acceptable.clone()));
    }
    if is_stored {
        // a stored row keeps its designations verbatim, regardless of includeDesignations
        // or designation selectors (tx/workers/expand.js handleStored)
        row_designations.extend(
            list(a, "designation").iter().map(|d| {
                WireDesignation::Value(stored_expansion::designation_for(view.release, d))
            }),
        );
    } else if show_des {
        let compatibility = view
            .edition_config(&m.key.system, &m.key.version)
            .map(|c| &c.reading.compatibility);
        // (UCUM and BCP-47: their providers;
        // compatibility.expansionKeepsRepeatedDesignations)
        let keep_native_dups = matches!(
            m.key.system.as_str(),
            crate::procedural::UCUM | crate::procedural::LANG
        ) || compatibility
            .is_some_and(|c| c.expansion_keeps_repeated_designations);
        let push_typed = |ds: &mut Vec<WireDesignation>, mut d: Designation, allow_dup: bool| {
            if !selectors.is_empty()
                && !selectors
                    .iter()
                    .any(|s| crate::indexed::designation_matches(&d, s))
            {
                return;
            }
            if d.cpt_kind().is_some() {
                d.remove_cpt_kind();
            }
            let wd = if d.has_extra() {
                let mut v = d.to_value();
                designation_extensions(&mut v);
                WireDesignation::Value(v)
            } else {
                WireDesignation::Typed(d)
            };
            if allow_dup || !ds.contains(&wd) {
                ds.push(wd);
            }
        };
        if !r3_override_display {
            if let (Some(base), Some(language)) = (
                f.base_display
                    .as_deref()
                    .or_else(|| withheld_base.then_some(preferred).flatten())
                    .or_else(|| include_pick.and(f.display())),
                &f.base_language,
            ) && (f.localized_designation.is_some() || withheld_base || include_pick.is_some())
            {
                let mut d = Designation::new(Text::copy(base));
                d.set_use(crate::fact::preferred_for_language());
                if let Some(language) = language.as_deref().filter(|l| !l.is_empty()) {
                    d.set_language(Text::copy(language));
                }
                push_typed(&mut row_designations, d, keep_native_dups);
            } else if view
                .edition_config(&m.key.system, &m.key.version)
                .is_some_and(|c| !c.display_relations.is_empty())
                && f.localized_designation.is_some()
                && let Some(base) = f.base_display.as_deref()
            {
                let mut d = Designation::new(Text::copy(base));
                d.set_use(crate::fact::preferred_for_language());
                let display_lang = f
                    .other("_displayLanguage")
                    .and_then(Value::as_str)
                    .filter(|l| !l.is_empty())
                    .map(str::to_owned);
                if let Some(language) = match display_lang {
                    Some(l) => Some(l),
                    None => view
                        .edition_default_language(&m.key.system, ver(&m.key.version))?
                        .filter(|l| !l.is_empty()),
                } {
                    d.set_language(language);
                }
                push_typed(&mut row_designations, d, keep_native_dups);
            }
            // (the code system's display: the designation that is the display, or that a
            // value set's display took the place of, is not listed again - unless the code
            // system's displays are only advisory (UCUM), when they are all listed, whatever
            // their text: the display is the value set's)
            let display = if swap.is_some() && ucum {
                None
            } else if swap.is_some() {
                cs_display
            } else {
                row_display.as_deref()
            };
            let mut removed_pref = false;
            // (an edition's row none of whose designations is preferredForLanguage: the
            // preferred designation is the first (tx/library/designations.js
            // preferredDesignation, `designations[0]`), left out where it is the display
            // without a use (`t !== pref`); UNII, whose names are its designations)
            let first_is_preferred = native
                && f.localized_designation.is_none()
                && !native_designations.is_empty()
                && !native_designations
                    .iter()
                    .any(|d| d.use_code() == Some("preferredForLanguage"));
            for (at, d) in native_designations
                .into_iter()
                .chain(additional)
                .enumerate()
            {
                if f.localized_designation.as_ref() == Some(&d) && d.value() == display {
                    continue;
                }
                if at == 0 && first_is_preferred && d.use_().is_none() && d.value() == display {
                    removed_pref = true;
                    continue;
                }
                if !removed_pref
                    && d.use_code() == Some("preferredForLanguage")
                    && d.value() == display
                    && provider_display
                    && f.localized_designation.is_none()
                {
                    removed_pref = true;
                    continue;
                }
                push_typed(&mut row_designations, d, keep_native_dups);
            }
            // PR `#492` (`a8d5dc28`, `listDisplaysFromIncludeConcept`): avoid emitting a
            // duplicate `preferredForLanguage` designation when a FHIR CodeSystem's base
            // display (with no CodeSystem.language) already carries the exact same text.
            if provider_display
                && swap.is_none()
                && let Some(display) = field(a, "display")
                && !(!native
                    && !procedural
                    && matches!(
                        f.base_language.as_ref().map(|l| l.as_deref()),
                        Some(None | Some(""))
                    )
                    && f.base_display.as_deref().or_else(|| f.display()) == Some(display.trim()))
            {
                let mut d = Designation::empty();
                d.set_use(crate::fact::preferred_for_language());
                d.set_value(Text::copy(display.trim()));
                push_typed(&mut row_designations, d, false);
            }
        } else if include_pick.is_some()
            && let Some(display) = field(a, "display")
        {
            let mut d = Designation::empty();
            d.set_use(crate::fact::preferred_for_language());
            d.set_value(Text::copy(display.trim()));
            push_typed(&mut row_designations, d, false);
        }
        let mut picked = include_pick;
        for mut d in list(a, "designation").iter().cloned() {
            if picked.is_some() && field(&d, "value") == picked {
                picked = None;
                continue;
            }
            if let Some(text) = field(&d, "value") {
                d["value"] = text.trim().into();
            }
            if let Some(fields) = d.as_object_mut() {
                fields.remove("_cptKind");
            }
            designation_extensions(&mut d);
            if selectors.is_empty()
                || selectors
                    .iter()
                    .any(|s| crate::indexed::designation_matches(&d, s))
            {
                let wd = WireDesignation::Value(d);
                if !row_designations.contains(&wd) {
                    row_designations.push(wd);
                }
            }
        }
    }
    let (exts, properties) = properties::project(cfg, state, m, f, native, sct_normal_forms)?;
    let HydrateState {
        contains,
        wire_rows,
        parents,
        stored_rows,
        provider_indices,
        ..
    } = state;
    let wire_row = WireRow {
        system: m.key.system.clone(),
        code: m.key.code.clone(),
        version,
        stored_extras,
        display: row_display,
        inactive: row_inactive,
        abstract_: row_abstract,
        designations: row_designations,
        properties,
        extensions: exts,
        contains: Vec::new(),
    };
    if hierarchy {
        let position = if stream_rows {
            wire_rows.len()
        } else {
            contains.len()
        };
        if node.stored.is_some() {
            let index = m.stored_index.expect("stored member occurrence");
            stored_rows.insert(index, wire_row.into_value(view.release));
            return Ok(());
        } else if !(native && view.rows_never_nest(&m.key.system, &m.key.version)) {
            let tree_only = !native && whole.contains(m.key.system.as_str());
            let walked_from = tree_only
                .then(|| view.resource_walk_parent(&m.key.system, ver(&m.key.version), &m.key.code))
                .flatten();
            let filtered = !native && walked.contains(m.key.system.as_str());
            let first = || {
                filtered
                    .then(|| view.resource_parent(&m.key.system, ver(&m.key.version), &m.key.code))
                    .flatten()
            };
            if let Some(parent) = match walked_from {
                Some(from) => from,
                None => first().or_else(|| {
                    f.properties()
                        .iter()
                        .find(|p| p.code() == Some("parent") && (!tree_only || p.hierarchy()))
                        .and_then(Property::value_code)
                        .map(str::to_owned)
                }),
            } {
                let parent_key = Key {
                    code: parent.clone(),
                    ..m.key.clone()
                };
                if let Some(&index) = provider_indices.get(&parent_key) {
                    parents.insert(position, index);
                } else if tree_only {
                    // Whole-system tree walk (`expand.js` `includeCodeAndDescendants`):
                    // when an intermediate ancestor is omitted (e.g., by `activeOnly` or
                    // `excludeNotForUI`), its descendants nest under the nearest included
                    // ancestor.
                    let mut visited_anc = HashSet::new();
                    visited_anc.insert(m.key.code.clone());
                    let mut cur = parent;
                    while visited_anc.insert(cur.clone()) {
                        let next = match view.resource_walk_parent(
                            &m.key.system,
                            ver(&m.key.version),
                            &cur,
                        ) {
                            Some(p) => p,
                            None => view.resource_parent(&m.key.system, ver(&m.key.version), &cur),
                        };
                        let Some(next) = next else {
                            break;
                        };
                        let anc_key = Key {
                            code: next.clone(),
                            ..m.key.clone()
                        };
                        if let Some(&index) = provider_indices.get(&anc_key) {
                            parents.insert(position, index);
                            break;
                        }
                        cur = next;
                    }
                }
            }
            provider_indices.insert(m.key.clone(), position);
        }
    }
    if stream_rows {
        wire_rows.push(wire_row);
    } else {
        contains.push(wire_row.into_value(view.release));
    }
    Ok(())
}

fn stamp_expansion(vs: &mut Value) {
    if let Some(exp) = vs.get_mut("expansion").and_then(Value::as_object_mut) {
        exp.insert(
            "identifier".into(),
            Value::String(format!("urn:uuid:{}", crate::clock::uuid())),
        );
        exp.insert(
            "timestamp".into(),
            Value::String(crate::clock::utc_now().to_rfc3339()),
        );
    }
}

/// Append a 32-byte SHA-256 digest as 64 lowercase hex characters without allocation.
fn write_digest_hex(out: &mut String, digest: &[u8; 32]) {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    out.reserve(64);
    for &b in digest {
        out.push(HEX[(b >> 4) as usize] as char);
        out.push(HEX[(b & 0x0f) as usize] as char);
    }
}

/// Encode an `Arc<Indexed>` resource's identity into `out`:
/// - client-supplied / session (`is_extra`): exact SHA-256 content digest (`d:<hex>`)
/// - immutable installed catalog resource (`is_installed_resource`): pointer (`p:<addr>`)
/// - anything else (e.g., remote OCL resource): returns `false` (bypass cache).
fn write_indexed_identity(
    view: &View,
    arc: &std::sync::Arc<crate::Indexed>,
    out: &mut String,
) -> bool {
    use std::fmt::Write as _;
    use std::sync::Arc;
    if view.is_extra(arc) {
        out.push_str("d:");
        write_digest_hex(out, &arc.content_digest());
        true
    } else if view.is_installed_resource(arc) {
        let _ = write!(out, "p:{:#x}", Arc::as_ptr(arc) as usize);
        true
    } else {
        false
    }
}

/// Encode a compiled `Definition`'s identity into `out`:
/// - `Catalog`: installed pointer (`p:`) or exact content digest (`d:`) for supplied/session resources
/// - `Inline`: exact SHA-256 content digest (`i:`) over the full JSON resource
/// - `Implicit`: deterministic SHA-256 (`m:`) over all fields except the wall-clock `date`.
fn write_definition_identity(view: &View, def: &Definition, out: &mut String) -> bool {
    match def {
        Definition::Catalog(arc, _) => write_indexed_identity(view, arc, out),
        Definition::Inline(val) => {
            if view.used_remote() {
                return false;
            }
            out.push_str("i:");
            write_digest_hex(out, &crate::indexed::json_digest(val).0);
            true
        }
        Definition::Implicit(val) => {
            if view.used_remote() {
                return false;
            }
            let digest = if let Some(obj) = val.as_object() {
                let mut stripped = serde_json::Map::with_capacity(obj.len());
                for (k, v) in obj {
                    if k != "date" {
                        stripped.insert(k.clone(), v.clone());
                    }
                }
                crate::indexed::json_digest(&Value::Object(stripped)).0
            } else {
                crate::indexed::json_digest(val).0
            };
            out.push_str("m:");
            write_digest_hex(out, &digest);
            true
        }
    }
}

/// Build a canonical cross-session cache key for this `$expand` request, covering both
/// installed-catalog ValueSets and client-supplied inline `valueSet` / `tx-resource` /
/// session expansions.
///
/// Soundness invariants:
/// - Every referenced installed resource is keyed by its immutable pointer (`p:<addr>`) + catalog pointer.
/// - Every referenced client-supplied / session / inline resource (root VS, imported VS,
///   referenced CS, active supplement, or `ucum-common`/`Languages` override) is keyed by its
///   exact SHA-256 content digest (`d:<hex>` / `i:<hex>`), reusing precomputed `Indexed` upload
///   digests in O(1) when available.
/// - Bypasses on: `__closed-only`, deferred errors, same-URL supplements, unindexed
///   (`example`/`not-present`) referenced CodeSystems, HGVS/OCL/remote systems, extended VCL
///   filters, stored expansions with extra resources, and unknown resource parameters.
fn expansion_cache_key(req: &ExpandRequest, orig_p: &Value) -> Option<String> {
    use crate::catalog::{CodeSystemSource, ResourceRef};
    use std::fmt::Write as _;
    use std::sync::Arc;

    for item in list(orig_p, "parameter") {
        if item.get("resource").is_some()
            && !matches!(
                field(item, "name"),
                Some("valueSet" | "tx-resource" | "codeSystem" | "conceptMap")
            )
        {
            return None;
        }
    }
    let p = req.params(orig_p);
    if flag(p, "__closed-only")
        || !req.node.deferred.is_empty()
        || req.view.has_same_url_supplements()
        || req.view.used_remote()
        || req.node.view.used_remote()
    {
        return None;
    }

    let mut key = String::with_capacity(384);
    let _ = write!(
        key,
        "r={:?}|cat={:#x}|par={:?}",
        req.view.release,
        req.view.catalog() as *const crate::Catalog as usize,
        req.view.parity(),
    );

    fn walk_node(node: &Node, visited: &mut HashSet<NodeId>, key: &mut String) -> bool {
        if !visited.insert(node.id) {
            let _ = write!(key, "|ref={}", node.id.0);
            return true;
        }
        if !node.deferred.is_empty() || node.view.used_remote() {
            return false;
        }
        if node.stored.is_some() && node.view.rest_has_extra() {
            return false;
        }
        let _ = write!(
            key,
            "|n(id={},c={},vm={},vma={},dv={},act={},st={},lang={})",
            node.id.0,
            node.canonical.as_deref().unwrap_or(""),
            node.versions_match as u8,
            node.versions_match_asked as u8,
            node.doing_version as u8,
            node.active as u8,
            node.stored.is_some() as u8,
            node.language.as_deref().unwrap_or(""),
        );
        key.push_str("@def=");
        if !write_definition_identity(&node.view, &node.definition, key) {
            return false;
        }
        if let Some(canon) = &node.canonical {
            match node.view.value_set_handle(canon, None) {
                Ok(Some(r)) => {
                    if !node
                        .definition
                        .resource()
                        .is_some_and(|def| Arc::ptr_eq(def, &r))
                    {
                        key.push_str("@meta=");
                        if !write_indexed_identity(&node.view, &r, key) {
                            return false;
                        }
                    }
                }
                Ok(None) => {}
                Err(_) => return false,
            }
        }
        for req_supp in node.view.requested_supplements() {
            let _ = write!(key, ",rs={req_supp}");
        }
        for (rule, binding) in &node.import_version_defaults {
            let _ = write!(key, ",ivd={rule}:{binding}");
        }
        let walk_clause = |c: &Clause, visited: &mut HashSet<NodeId>, key: &mut String| -> bool {
            if c.filters.fhir_only().is_none() {
                return false;
            }
            if let Some(sys) = &c.system {
                if sys == crate::hgvs::HGVS || node.view.has_unindexed_cs(sys, ver(&c.version)) {
                    return false;
                }
                match node.view.code_system_source(sys, ver(&c.version)) {
                    Ok(CodeSystemSource::Edition(addr)) => {
                        let _ = write!(key, "|cs=ed:{addr:#x}:{sys}|{}", c.version);
                    }
                    Ok(CodeSystemSource::Indexed(arc)) => {
                        key.push_str("|cs=");
                        if !write_indexed_identity(&node.view, &arc, key) {
                            return false;
                        }
                        let _ = write!(key, ":{sys}|{}", c.version);
                        if let Some(ResourceRef::Indexed(meta_arc)) =
                            node.view
                                .release_metadata("CodeSystem", sys, ver(&c.version))
                            && !Arc::ptr_eq(&meta_arc, &arc)
                        {
                            return false;
                        }
                    }
                    Ok(CodeSystemSource::None) => {
                        if !matches!(
                            sys.as_str(),
                            crate::procedural::UCUM
                                | crate::procedural::LANG
                                | crate::procedural::MIME
                                | crate::procedural::URI
                                | crate::procedural::ICF
                        ) {
                            return false;
                        }
                        if sys == crate::procedural::UCUM {
                            match node
                                .view
                                .value_set_handle(crate::procedural::UCUM_COMMON, None)
                            {
                                Ok(Some(r)) => {
                                    key.push_str("|uc=");
                                    if !write_indexed_identity(&node.view, &r, key) {
                                        return false;
                                    }
                                }
                                Ok(None) => {}
                                Err(_) => return false,
                            }
                        }
                        if sys == crate::procedural::LANG {
                            match node
                                .view
                                .value_set_handle(crate::procedural::LANG_COMMON, None)
                            {
                                Ok(Some(r)) => {
                                    key.push_str("|lc=");
                                    if !write_indexed_identity(&node.view, &r, key) {
                                        return false;
                                    }
                                }
                                Ok(None) => {}
                                Err(_) => return false,
                            }
                        }
                        let _ = write!(key, "|cs=proc:{sys}|{}", c.version);
                    }
                    Err(_) => return false,
                }
                if let Some((rule, crit)) = &c.applied_version_rule {
                    let _ = write!(key, ";vr={rule}:{crit}");
                }
                for supp_arc in node.view.layer_arcs(sys, &c.version) {
                    key.push_str(";sp=");
                    if !write_indexed_identity(&node.view, &supp_arc, key) {
                        return false;
                    }
                }
            }
            for child in &c.imports {
                if !walk_node(child, visited, key) {
                    return false;
                }
            }
            true
        };
        key.push_str("|inc[");
        for c in &node.includes {
            if !walk_clause(c, visited, key) {
                return false;
            }
        }
        key.push_str("]|exc[");
        for c in &node.excludes {
            if !walk_clause(c, visited, key) {
                return false;
            }
        }
        key.push_str("]|drp[");
        for (kind, pos, c) in &node.dropped {
            let _ = write!(key, "{kind}:{pos}:");
            if !walk_clause(c, visited, key) {
                return false;
            }
        }
        key.push(']');
        true
    }

    if !walk_node(&req.node, &mut HashSet::new(), &mut key) {
        return None;
    }
    if req.view.used_remote() || req.node.view.used_remote() {
        return None;
    }

    let _ = write!(
        key,
        "|off={}:{}|unp={}|rc={:?}|lim={}|reqsup={}|langs={:?}",
        arg(p, "offset").is_some() as u8,
        req.offset,
        req.unpaged as u8,
        req.raw_count,
        req.limit,
        req.view.has_required_supplements() as u8,
        req.view.requested_langs(),
    );

    for &(name, _) in crate::parameter_policy::EXPANSION_ECHO {
        let vals: Vec<&Value> = values(p, name).collect();
        if !vals.is_empty() {
            let _ = write!(key, "|{name}=");
            for v in vals {
                let _ = write!(key, "{v},");
            }
        }
    }
    for name in [
        "property",
        "sort",
        "useSupplement",
        "versionsMatch",
        "limitedExpansion",
        "_incomplete",
        "defaultDisplayLanguage",
        "__Accept-Language",
        "__Content-Language",
        "__Too-Costly-Threshold",
    ] {
        let vals: Vec<&Value> = values(p, name).collect();
        if !vals.is_empty() {
            let _ = write!(key, "|{name}=");
            for v in vals {
                let _ = write!(key, "{v},");
            }
        }
    }
    Some(key)
}

fn expand_value_set(view: &View, p: &Value, flat: Option<&mut Option<FlatPage>>) -> Tx<Value> {
    let req = parse_request(view, p)?;
    let cache_key = expansion_cache_key(&req, p);
    if let Some(key) = cache_key.as_deref()
        && let Some(cached) = req.view.catalog().reuse().get_expansion(key)
    {
        crate::trace::annotate("path", || "cached full expansion".into());
        for stmt in &cached.statements {
            crate::client_statements::note(stmt);
        }
        let mut vs = (*cached.value).clone();
        stamp_expansion(&mut vs);
        return Ok(vs);
    }
    let statement_recorder = crate::client_statements::Recorder::start();
    let selected = select_page(&req, p)?;
    let p = req.params(p);
    let text = req.text(p);
    let view = &req.view;
    let vs = &req.vs;
    let node = &req.node;
    let ExpandRequest {
        offset,
        unpaged,
        limit,
        requested_count,
        count,
        ..
    } = req;
    let SelectedPage {
        mut page,
        walked,
        total,
        missing,
        cap_cut,
        has_duplicate,
        reached,
    } = selected;
    let mut exp = json!({"identifier":format!("urn:uuid:{}",crate::clock::uuid()),"timestamp":crate::clock::utc_now().to_rfc3339(),"total":total});
    // FHIRsmith reports a total for a paged expansion only while the codes its walk sees are
    // within the response limit or the page is not full (tx/workers/expand.js
    // #finishIfPageFilled and the total rule before #walkFinishesAfterPage).
    if requested_count && count > 0 && page.row_len() >= count && walked >= limit {
        exp.as_object_mut().unwrap().remove("total");
    }
    // An unclosed stored expansion omits `total` (tx/workers/expand.js:2284, 2618-2624:
    // `handleStored` sets `notClosed.value = true` without setting `this.totalStatus = 'set'`).
    if node.stored.is_some() && !page.closed {
        exp.as_object_mut().unwrap().remove("total");
    }
    // A text filter over an include of a whole code system: FHIRsmith walks the matches
    // only as far as the page when `count > 0` and reports no total; unpaged or `count = 0`,
    // all matches are counted (tx/workers/expand.js:1538, A9). Matches are always added with
    // `parent = null` (flat, never nested: expand.js:1572).
    // The implicit value set of all of SNOMED CT is a whole-system include too (its
    // constraint filter is this server's own, see compose::resolve_implicit).
    let all_snomed = field(vs, "name") == Some("ALLSNOMEDCT")
        && vs["url"]
            .as_str()
            .is_some_and(|url| url.starts_with("http://snomed.info/") && url.ends_with("?fhir_vs"));
    let whole_system_text_filter = text.is_some()
        && node.includes.iter().any(|c| {
            c.system.is_some() && c.concepts.is_empty() && (!c.has_filters() || all_snomed)
        });
    if whole_system_text_filter && requested_count && count > 0 {
        exp.as_object_mut().unwrap().remove("total");
    }
    // An exclude of value sets alone (no system) leaves the expansion without a total, also
    // for count = 0 (tx/workers/expand.js excludeCodes: `noTotal()`); one that also names a
    // system does not (tx-ecosystem exclude/exclude-combo).
    if node.stored.is_none()
        && node
            .excludes
            .iter()
            .any(|c| c.system.is_none() && !c.imports.is_empty())
    {
        exp.as_object_mut().unwrap().remove("total");
    }
    if arg(p, "offset").is_some() {
        exp["offset"] = offset.into()
    }
    let mut applied = vec![];
    // FHIRsmith compares each resource with the value set being expanded through a wrapper
    // that exposes its `status` only (tx/workers/expand.js checkCanonicalStatus), so the
    // value set's own standards status and `experimental` flag never suppress a warning, and
    // a withdrawn, deprecated or experimental value set is itself reported, after the
    // boolean echoes and before offset and count. The official `deprecated/withdrawn` case
    // expects the warning for a withdrawn value set.
    let origin = json!({ "status": vs["status"] });
    for &(n, carrier) in crate::parameter_policy::EXPANSION_ECHO {
        if n == "offset"
            && let Some(url) = &node.canonical
        {
            add_warning(&mut applied, url, vs, &origin);
        }
        if n == "count" && unpaged {
            continue;
        }
        // (an asked-for versionsMatch is echoed after excludeNested; an inferred one with the
        // compose, see report_used)
        if n == "activeOnly" && node.versions_match && node.versions_match_asked {
            applied.push(part("versionsMatch", "valueBoolean", true));
        }
        if n == "displayLanguage" {
            // (as the languages read: sorted by quality, languages.js asParameter)
            if let Some(language) = value_set_display_language(vs, p) {
                applied.push(part(
                    n,
                    "valueCode",
                    super::messages::as_parameter(language),
                ));
            }
            continue;
        }
        for v in values(p, n) {
            // FHIRsmith echoes the text filter lowercased (tx/library/designations.js
            // SearchFilterText).
            // A filter of no words is none, and not echoed (SearchFilterText isNull).
            match v.as_str().filter(|_| n == "filter") {
                Some(text) if text.trim().is_empty() => {}
                Some(text) => applied.push(part(n, carrier, text.to_lowercase())),
                None => applied.push(part(n, carrier, v.clone())),
            }
        }
    }
    // FHIRsmith echoes the version rules it applied after `used-supplement`, once the page
    // is built (tx/workers/expand.js: worker.foundParameters); see below.
    let mut own_params: HashSet<String> = ["count", "offset", "filter"]
        .into_iter()
        .map(str::to_owned)
        .collect();
    for param in &applied {
        if let Some(name) = field(param, "name") {
            own_params.insert(name.to_owned());
        }
    }
    let mut fragment_systems = Vec::new();
    let rules = report_used(
        node,
        &origin,
        &mut applied,
        &own_params,
        value_set_display_language(vs, p).is_some(),
        &mut HashSet::new(),
        reached,
        &mut fragment_systems,
    );
    let based_on_fragment = !fragment_systems.is_empty();
    let mut grammar_reasons = Vec::new();
    // one reason for each fragment code system (joined into one extension below)
    for system in &fragment_systems {
        push_new(
            &mut grammar_reasons,
            format!("This extension is based on a fragment of the code system {system}"),
        );
    }
    if !page.closed {
        for clause in &node.includes {
            if !clause.concepts.is_empty() || !clause.imports.is_empty() {
                continue;
            }
            let (system, source) = match clause.system.as_deref() {
                Some(crate::procedural::UCUM) => (
                    crate::procedural::UCUM,
                    "http://hl7.org/fhir/ValueSet/ucum-common",
                ),
                Some(crate::procedural::LANG) => (
                    crate::procedural::LANG,
                    "http://terminology.hl7.org/ValueSet/Languages",
                ),
                _ => continue,
            };
            let reason = format!(
                "The code System '{system}' has a grammar and so has infinite members. This extension is based on {source}"
            );
            push_new(&mut grammar_reasons, reason);
            if walks_unfiltered(clause) {
                exp.as_object_mut().unwrap().remove("total");
                if let Some(common) = node.view.resolve("ValueSet", source, None) {
                    let url = match field(&common, "version") {
                        Some(v) => format!("{source}|{v}"),
                        None => source.to_owned(),
                    };
                    add_warning(&mut applied, &url, &common, &origin);
                }
            }
        }
    }
    if !applied.is_empty() {
        exp["parameter"] = applied.into()
    }
    let props = requested_props(vs, p, view.release);
    // FHIRsmith `$expand` matches requested `property` parameters strictly by property code
    // (`cp.code === pn` in `tx/workers/expand.js`), never by property URI.
    let has_uri_selector = false;
    let effective_display_language = value_set_display_language(vs, p);
    let effective_display_prefs =
        effective_display_language.map(crate::LanguagePreferences::parse_raw);
    let effective_named_tags = effective_display_prefs
        .as_ref()
        .map(crate::LanguagePreferences::active_named_tags);
    let strict_prefs = effective_display_prefs.as_ref().filter(|prefs| {
        prefs
            .ranges()
            .iter()
            .any(|&(tag, q)| tag == "*" && q == 0.0)
    });
    let mut declarations = vec![];
    let mut declared: HashMap<String, Option<String>> = HashMap::new();
    // the property codes the returned codes carry: a stored expansion's declarations of any
    // other are dropped (tx/workers/expand.js #pruneUnusedPropertyDeclarations)
    let used_properties: HashSet<String> = HashSet::new();
    let contains = vec![];
    // includes of fragments only are nested as a complete code system is (they are open
    // only as fragments)
    let fragments_only = based_on_fragment
        && node.includes.iter().all(|c| {
            c.system.as_deref().is_some_and(|s| {
                view.release_metadata(
                    "CodeSystem",
                    s,
                    (!c.version.is_empty()).then_some(&*c.version),
                )
                .is_some_and(|m| m["content"] == "fragment")
            })
        });
    let hierarchy = !flag(p, "excludeNested")
        && offset == 0
        && !whole_system_text_filter
        && (page.closed || node.stored.is_some() || fragments_only)
        // (FHIRsmith lists an expansion without a total flat)
        && exp.get("total").is_some()
        && (!requested_count || count > total)
        && if node.stored.is_some() {
            // A flat, fully coded input already has its final row order.
            list(node.stored_expansion(), "contains")
                .iter()
                .any(|row| !list(row, "contains").is_empty() || field(row, "code").is_none())
        } else {
            // FHIRsmith nests unless an include or exclude lists concepts, imports value sets,
            // has two or more filters, or encounters a duplicate code across includes
            // (tx/workers/expand.js includeCodes, excludeCodes, includeCode `canBeHierarchy`);
            // a text filter does not matter
            !has_duplicate
                && node.includes.iter().chain(&node.excludes).all(|c| {
                    c.concepts.is_empty() && c.imports.is_empty() && c.filters.len() <= 1
                })
                // nor when a code is added twice (includeCode: already in the map), as a code
                // system version included whole and included again does
                && !node.includes.iter().enumerate().any(|(i, a)| {
                    a.system.is_some()
                        && node.includes.iter().enumerate().any(|(j, b)| {
                            i != j
                                && a.system == b.system
                                && a.version == b.version
                                && !a.has_filters()
                                && a.concepts.is_empty()
                        })
                })
        };
    // (from the compose as written: an exclude left out because its code system is not
    // available still names a version, tx/workers/expand.js `doingVersion`; per-ValueSet
    // `doing_version` is computed in compose.rs, and imported rows from a child ValueSet
    // with `doing_version=true` carry `_withVersion` on their annotation)
    let versions_vary = node.doing_version;
    let parents = HashMap::new();
    // the systems FHIRsmith selects by filters alone (each include has filters and lists no
    // codes): a code it adds nests under the concept's first parent in the hierarchy, a THO
    // code system's `subsumedBy` among them, when that parent is already in the expansion
    // (tx/workers/expand.js includeCodes `cs.parent(c)`, cs-cs.js `parent`: getParents()[0]);
    // a whole system lists its concept tree as written
    let walked: HashSet<&str> = node
        .includes
        .iter()
        .filter_map(|c| c.system.as_deref())
        .filter(|s| {
            node.includes
                .iter()
                .filter(|c| c.system.as_deref() == Some(*s))
                .all(|c| c.has_filters() && c.concepts.is_empty())
        })
        .collect();
    // (the systems included whole: listed as the code system resource nests its concepts,
    // cs-cs.js, not by a `parent` property of their own)
    let whole: HashSet<&str> = node
        .includes
        .iter()
        .filter_map(|c| c.system.as_deref())
        .filter(|s| {
            node.includes
                .iter()
                .filter(|c| c.system.as_deref() == Some(*s))
                .all(|c| !c.has_filters())
        })
        .collect();
    let stored_rows = HashMap::new();
    let provider_indices = HashMap::new();
    let mut extensions = vec![];
    // (a stored expansion's extensions are carried over, in either release:
    // tx/workers/expand.js handleStored)
    if node.stored.is_some() {
        extensions.extend(
            list(&vs["expansion"], "extension")
                .iter()
                .filter(|e| {
                    e["url"] != PROPERTY_DECL
                        && !field(e, "url").is_some_and(|v| {
                            v.ends_with("valueset-unclosed")
                                || v.ends_with("valueset-unclosed-reason")
                        })
                })
                .cloned(),
        );
    }
    if node.stored.is_some() {
        for declaration in list(&vs["expansion"], "property").iter().cloned().chain(
            list(&vs["expansion"], "extension")
                .iter()
                .filter(|e| e["url"] == PROPERTY_DECL)
                .map(crate::release::decode_extension),
        ) {
            if let Some(code) = field(&declaration, "code") {
                declared.insert(code.into(), field(&declaration, "uri").map(str::to_owned));
                declarations.push(declaration);
            }
        }
    }
    let used_supplements = view.selection_supplements();
    if !page.closed || based_on_fragment {
        // (an expansion drawn from a fragment is not closed, whatever it lists: expand.js)
        extensions.push(json!({"url":"http://hl7.org/fhir/StructureDefinition/valueset-unclosed","valueBoolean":true}));
    }
    // (FHIRsmith gives no reason when a text filter narrows SNOMED CT.)
    if !page.closed && all_snomed && text.is_none() {
        grammar_reasons.push(format!(
            "The code System '{}' has a grammar and so has infinite members",
            crate::edition::SCT
        ));
    }
    // (SNOMED CT, then the CPT grammar's systems, then the other open grammars')
    let cpt_editions = node.view.grammar_systems(|c| c.cpt_grammar);
    let open_editions = node.view.grammar_systems(|c| c.open_grammar);
    for system in [crate::edition::SCT]
        .into_iter()
        .chain(cpt_editions.iter().map(String::as_str))
        .chain(open_editions.iter().map(String::as_str))
    {
        let reason =
            format!("The code System '{system}' has a grammar and so has infinite members");
        // FHIRsmith omits valueset-unclosed-reason for any open-grammar system narrowed by a
        // text filter (tx/workers/expand.js:1335-1340).
        if grammar_reasons.contains(&reason) || text.is_some() {
            continue;
        }
        if !page.closed && contains_open_grammar(node, system) {
            grammar_reasons.push(reason);
        }
    }
    // one valueset-unclosed-reason, the different reasons joined (tx/workers/expand.js
    // #singleUnclosed)
    if !grammar_reasons.is_empty() {
        extensions.push(json!({"url":"http://hl7.org/fhir/StructureDefinition/valueset-unclosed-reason","valueString":grammar_reasons.join("; ")}));
    }
    // FHIRsmith lists designations only with includeDesignations; `designation` selectors
    // narrow that list and ask for nothing by themselves.
    let show_des = flag(p, "includeDesignations");
    let selectors: Vec<_> = values(p, "designation").filter_map(Value::as_str).collect();
    // Only a request that names `sort` reads anything for it.
    let sort = string(p, "sort");
    let sort_prop = sort.and_then(|s| s.strip_prefix('-').unwrap_or(s).strip_prefix("prop:"));
    // A stored hierarchy is rebuilt in its own order below, away from the order keys are read in.
    let sort_props = (sort_prop.is_some() && !(hierarchy && node.stored.is_some())).then(Vec::new);
    let referenced_for = HashSet::new();
    let building = crate::trace::span(crate::trace::Kind::Rows, None, || {
        format!("build {} expansion rows", page.row_len())
    });
    let mut wire_rows: Vec<WireRow> = Vec::new();
    let mut flat_slot = flat;
    let wire_flat = if let Some(flat) = flat_slot.as_deref_mut()
        && !show_des
        && props.is_empty()
        && sort.is_none()
        && node.stored.is_none()
    {
        if let Some(er) = page.edition_rows.as_ref()
            && !er.ids.is_empty()
            && (!hierarchy || node.view.rows_never_nest(&er.system, &er.version))
            && let Some(rows) = node.view.mapped_expansion_codes_and_displays(
                &er.system,
                ver(&er.version),
                &er.ids,
            )?
        {
            let er = page.edition_rows.take().unwrap();
            *flat = Some(FlatPage::EditionDisplays {
                system: er.system,
                version: er.version,
                rows,
                versions_vary,
            });
            true
        } else if let Some(displays) = mapped_page(&node.view, &page.members, hierarchy)? {
            *flat = Some(FlatPage::Displays {
                members: std::mem::take(&mut page.members),
                displays,
                versions_vary,
            });
            true
        } else {
            false
        }
    } else {
        false
    };
    let page_ids: Option<Vec<crate::edition::Id>> =
        if !wire_flat && let Some(er) = page.edition_rows.take() {
            let codes = node
                .view
                .edition_codes_of(&er.system, ver(&er.version), &er.ids)?;
            let aligned = codes.len() == er.ids.len();
            page.members = codes
                .into_iter()
                .map(|code| {
                    Member::plain(Key {
                        system: er.system.clone(),
                        version: er.version.clone(),
                        code,
                    })
                })
                .collect();
            aligned.then_some(er.ids)
        } else {
            None
        };
    let requested = properties::ranks(&props);
    let want_definition = props.iter().any(|p| p == "definition");
    let need_normal_form = props.iter().any(|s| s == "normalForm");
    let need_normal_form_terse = props.iter().any(|s| s == "normalFormTerse");
    let stream_rows = flat_slot.is_some() && !wire_flat && node.stored.is_none() && sort.is_none();
    if stream_rows {
        wire_rows.reserve(page.members.len());
    }

    let mut state = HydrateState {
        declarations,
        declared,
        used_properties,
        contains,
        wire_rows,
        parents,
        stored_rows,
        provider_indices,
        used_supplements,
        sort_props,
        referenced_for,
        projection: properties::Projection::default(),
    };
    {
        let cfg = HydrateConfig {
            view,
            node,
            props: &props,
            has_uri_selector,
            effective_named_tags: effective_named_tags.as_deref(),
            strict_prefs,
            hierarchy,
            versions_vary,
            walked: &walked,
            whole: &whole,
            show_des,
            selectors: &selectors,
            sort_prop,
            requested,
            want_definition,
            need_normal_form,
            need_normal_form_terse,
            stream_rows,
        };
        hydrate_rows(&cfg, &mut state, &page.members, page_ids.as_deref())?;
    }
    let HydrateState {
        mut declarations,
        used_properties,
        mut contains,
        mut wire_rows,
        parents,
        mut stored_rows,
        mut used_supplements,
        sort_props,
        mut referenced_for,
        ..
    } = state;
    drop(building);
    // PR `#492` (`f0d1494f`, `tx/workers/expand.js:1431,1938`): report non-global supplements
    // for every code system referenced by a reported include or exclude clause (and recursively
    // imported include ValueSets), even when the expansion is empty/filtered or `offset >= total`.
    if node.stored.is_none() {
        for (sys, ver_str) in &page.touched_systems {
            if referenced_for.insert((sys.as_str(), ver_str.as_str())) {
                for supplement in node.view.referenced_supplements(sys, ver(ver_str)) {
                    let supplement = Value::String(supplement);
                    if !used_supplements.contains(&supplement) {
                        used_supplements.push(supplement);
                    }
                }
            }
        }
        let mut seen = HashSet::new();
        collect_clause_supplements(
            node,
            reached,
            &mut seen,
            &mut referenced_for,
            &mut used_supplements,
        );
    }
    let found = used_supplements
        .into_iter()
        .map(|supplement| part("used-supplement", "valueUri", supplement))
        .chain(rules);
    for param in found {
        if exp["parameter"].is_null() {
            exp["parameter"] = json!([])
        }
        let params = exp["parameter"].as_array_mut().unwrap();
        push_new(params, param);
    }
    if node.stored.is_some() {
        declarations.retain(|d| field(d, "code").is_some_and(|c| used_properties.contains(c)));
    }
    view.release
        .write_properties(&mut exp, &mut extensions, declarations, true);
    if !extensions.is_empty() {
        exp["extension"] = extensions.into()
    }
    if node.stored.is_some() && hierarchy {
        contains = stored_hierarchy(
            list(node.stored_expansion(), "contains"),
            &mut stored_rows,
            &mut 0,
        );
    }
    if stream_rows {
        if !parents.is_empty() {
            wire_rows = nest_wire_rows(wire_rows, &parents);
        }
        if !wire_rows.is_empty() {
            *flat_slot.as_deref_mut().unwrap() = Some(FlatPage::Rows {
                rows: wire_rows,
                release: view.release,
            });
            exp["contains"] = Value::Null;
        }
    } else {
        if !parents.is_empty() {
            contains = nest_under_parents(contains, &parents);
        }
        if let Some(sort) = sort {
            sort::sort(&mut contains, sort, sort_props)?;
        }
        if wire_flat {
            // Reserve the same key position before issue reporting can append extensions.
            // WireResponse streams the typed page at this entry.
            exp["contains"] = Value::Null;
        } else if !contains.is_empty() {
            exp["contains"] = contains.into()
        }
    }
    let mut vs = returned_elements(view, vs, p);
    vs["expansion"] = exp;
    missing.attach(&mut vs)?;
    if let Some((system, limit)) = cap_cut {
        let message = format!(
            "Only {limit} codes from the code system '{system}' can be listed in an expansion (by agreement with its publisher), so this expansion doesn't list all the codes asked for"
        );
        attach_issues(
            &mut vs,
            vec![validate::issue(
                "warning",
                "business-rule",
                "business-rule",
                "VALUESET_EXPANSION_CODESYSTEM_LIMITED",
                &message,
                None,
            )],
        )?;
    }
    // FHIRsmith marks an expansion open at the end (tx/workers/expand.js:2325) unless a reason
    // was given with it during the walk (a whole code system), so expansion-issue comes first
    // when there is no valueset-unclosed-reason.
    if let Some(extensions) = vs["expansion"]
        .get_mut("extension")
        .and_then(Value::as_array_mut)
    {
        let url = |e: &Value, suffix: &str| field(e, "url").is_some_and(|u| u.ends_with(suffix));
        if extensions.iter().any(|e| url(e, "/expansion-issue"))
            && !extensions
                .iter()
                .any(|e| url(e, "/valueset-unclosed-reason"))
            && let Some(open) = extensions.iter().position(|e| url(e, "/valueset-unclosed"))
        {
            let unclosed = extensions.remove(open);
            push_before_property_declarations(extensions, unclosed);
        }
    }
    if let Some(key) = cache_key
        && view.catalog().reuse().expansions.is_enabled()
        && !crate::trace::cold()
    {
        let cached_vs = if let Some(Some(fp)) = flat_slot.as_deref() {
            serde_json::to_value(fp).ok().map(|contains| {
                let mut full = vs.clone();
                full["expansion"]["contains"] = contains;
                full
            })
        } else {
            Some(vs.clone())
        };
        if let Some(cached_vs) = cached_vs {
            let approx_bytes = crate::reuse::approx_json_bytes(&cached_vs);
            let recorded_statements = statement_recorder.finish();
            view.catalog().reuse().store_expansion(
                key,
                cached_vs,
                approx_bytes,
                recorded_statements,
            );
        }
    }
    Ok(vs)
}

/// Collects non-global supplements for every code system referenced by a reported include
/// or exclude clause (mirroring `report_used` and `tx/workers/expand.js:1431,1938` `f0d1494f`).
fn collect_clause_supplements<'a>(
    n: &'a Node,
    reached: Option<usize>,
    seen: &mut HashSet<NodeId>,
    referenced_for: &mut HashSet<(&'a str, &'a str)>,
    used_supplements: &mut Vec<Value>,
) {
    if n.stored.is_some() || !seen.insert(n.id) {
        return;
    }
    let walked: Option<Vec<&Clause>> =
        reached.map(|r| n.ordered_includes().into_iter().take(r).collect());
    for c in n.reported_clauses() {
        let excluded = n.excludes.iter().any(|e| e.id == c.id)
            || n.dropped
                .iter()
                .any(|(k, _, d)| *k == "exclude" && d.id == c.id);
        if let (Some(walked), Some(r)) = (&walked, reached)
            && !excluded
            && !walked.iter().any(|w| w.id == c.id)
            && !n
                .dropped
                .iter()
                .any(|(_, position, d)| d.id == c.id && *position < r)
        {
            continue;
        }
        if let Some(sys) = &c.system
            && referenced_for.insert((sys.as_str(), c.version.as_str()))
        {
            for supplement in n.view.referenced_supplements(sys, ver(&c.version)) {
                let supplement = Value::String(supplement);
                if !used_supplements.contains(&supplement) {
                    used_supplements.push(supplement);
                }
            }
        }
        if !excluded {
            for child in &c.imports {
                collect_clause_supplements(child, None, seen, referenced_for, used_supplements);
            }
        }
    }
}

fn mapped_page(
    view: &View,
    members: &[Member],
    hierarchy: bool,
) -> Tx<Option<crate::edition::MappedDisplays>> {
    let Some(first) = members.first() else {
        return Ok(None);
    };
    let Key {
        system, version, ..
    } = &first.key;
    // (native rows that never nest: `View::rows_never_nest`)
    if (hierarchy && !view.rows_never_nest(system, version))
        || members.iter().any(|m| {
            m.annotation.is_some()
                || m.is_stored()
                || m.source.is_some()
                || m.key.system != *system
                || m.key.version != *version
        })
    {
        return Ok(None);
    }
    view.mapped_expansion_displays(
        system,
        ver(version),
        members.iter().map(|m| m.key.code.as_str()),
    )
}

/// materialized merely to be removed.
fn returned_elements(view: &View, vs: &Value, p: &Value) -> Value {
    let include_definition = flag(p, "includeDefinition");
    let keep = |key: &str| {
        key != "id"
            && key != "expansion"
            && (include_definition
                || !matches!(
                    key,
                    "compose"
                        | "purpose"
                        | "description"
                        | "contact"
                        | "copyright"
                        | "publisher"
                        | "extension"
                        | "text"
                        | "contained"
                ))
    };
    let deferred = &vs[compose::IMPLICIT_DESCRIPTION];
    let mut vs = Value::Object(
        vs.as_object()
            .unwrap()
            .iter()
            .filter(|(key, _)| keep(key) && *key != compose::IMPLICIT_DESCRIPTION)
            .map(|(k, v)| match k.as_str() {
                "description" if !deferred.is_null() => {
                    (k.clone(), compose::implicit_description(view, deferred))
                }
                _ => (k.clone(), v.clone()),
            })
            .collect(),
    );
    if view.release.is_legacy()
        && let Some(compose) = vs.get_mut("compose")
    {
        crate::release::compose_from_r5_for(compose, view.release);
    }
    vs
}

/// The rows nested as `contains` of their parents: `parents` maps a row's position to its
/// parent's. Only parents preceding the child in provider order are linked, which also
/// keeps a cyclic relationship in supplied resources from forming a cycle.
fn nest_under_parents(rows: Vec<Value>, parents: &HashMap<usize, usize>) -> Vec<Value> {
    let mut children: HashMap<usize, Vec<Value>> = HashMap::new();
    let mut roots = vec![];
    for (idx, mut row) in rows.into_iter().enumerate().rev() {
        if let Some(mut nested) = children.remove(&idx) {
            nested.reverse();
            row["contains"] = nested.into()
        }
        if let Some(&p) = parents.get(&idx) {
            children.entry(p).or_default().push(row)
        } else {
            roots.push(row)
        }
    }
    roots.reverse();
    roots
}

#[test]
fn aligned_facts_preserve_order_duplicates_and_gaps() {
    let fact = |display| Fact {
        display: Some(Text::Static(display)),
        ..Default::default()
    };
    let rows = HashMap::from([(1, fact("first")), (2, fact("second"))]);
    let labels: Vec<_> = aligned_facts([2, 3, 1, 2].iter(), rows)
        .map(|f| f.display().map(str::to_owned))
        .collect();
    assert_eq!(
        labels,
        [
            Some("second".into()),
            None,
            Some("first".into()),
            Some("second".into())
        ]
    );
}

#[cfg(test)]
mod perf_expand_tests {
    use super::*;
    use crate::Catalog;
    use serde_json::json;
    use std::path::Path;
    use std::sync::Arc;

    fn make_edition(path: &Path, uri: &str, version: &str, total: usize) {
        let _ = std::fs::remove_file(path);
        let db = rusqlite::Connection::open(path).unwrap();
        db.execute_batch(
            "PRAGMA user_version = 1;
             CREATE TABLE code_system(cs_id INTEGER PRIMARY KEY,uri TEXT NOT NULL,version TEXT NOT NULL,
               name,title,description,release_date,content TEXT NOT NULL,case_sensitive,hierarchy_meaning,
               default_language,compositional,served INTEGER NOT NULL,concept_count INTEGER NOT NULL,
               active_count INTEGER NOT NULL,resource);
             CREATE TABLE meta(key TEXT PRIMARY KEY,value TEXT NOT NULL) WITHOUT ROWID;
             CREATE TABLE concept(id INTEGER PRIMARY KEY,cs_id INTEGER NOT NULL,code TEXT NOT NULL,
               active INTEGER NOT NULL,display TEXT);
             CREATE UNIQUE INDEX concept_code ON concept(cs_id,code);
             CREATE TABLE item(id INTEGER PRIMARY KEY,concept_id INTEGER NOT NULL,kind INTEGER NOT NULL,
               external_id,cs_id INTEGER NOT NULL,language,use_id,text TEXT NOT NULL,active INTEGER NOT NULL,
               preferred INTEGER NOT NULL DEFAULT 0,rank INTEGER);
             CREATE INDEX item_concept ON item(concept_id);
             CREATE TABLE item_use(use_id INTEGER PRIMARY KEY,system,code TEXT NOT NULL,display,role,
               as_property,language_display_rank);
             CREATE TABLE property(id INTEGER PRIMARY KEY,cs_id INTEGER NOT NULL,code TEXT NOT NULL,fhir_code,
               also_asked_as,uri,display,concept_id,shape TEXT NOT NULL,role,fhir_type,subject_kind,
               subsumption INTEGER NOT NULL DEFAULT 0,closure_from,refinable INTEGER NOT NULL DEFAULT 0,
               wildcard INTEGER NOT NULL DEFAULT 0,inverse_of,by_target INTEGER NOT NULL DEFAULT 0,
               by_subject INTEGER NOT NULL DEFAULT 0,ordered INTEGER NOT NULL DEFAULT 0,
               lookup TEXT NOT NULL DEFAULT 'default',expansion TEXT NOT NULL DEFAULT 'asked',lookup_rank,
               expansion_rank,true_value,presentation,value_system,internal INTEGER NOT NULL DEFAULT 0,
               alias_parameter,alias_extension,alias_literals,fields,UNIQUE(cs_id,code));
             CREATE TABLE filter(id INTEGER PRIMARY KEY,code,code_pattern,code_any_case INTEGER NOT NULL DEFAULT 0,
               description,operators TEXT NOT NULL,reads TEXT NOT NULL,allowed_values,value_prefix,
               value_case TEXT NOT NULL DEFAULT 'any',value_as_display INTEGER NOT NULL DEFAULT 0,where_literal,
               then_link);
             CREATE TABLE property_member(parent_id,child_id,PRIMARY KEY(parent_id,child_id)) WITHOUT ROWID;
             CREATE TABLE link(subject_id,property_id,group_id,target_id,active,seq,
               PRIMARY KEY(subject_id,property_id,group_id,target_id,active)) WITHOUT ROWID;
             CREATE TABLE literal(subject_id,property_id,group_id,value NOT NULL,active,seq,
               PRIMARY KEY(subject_id,property_id,group_id,value,active)) WITHOUT ROWID;
             CREATE TABLE identifier(property_id,value TEXT NOT NULL,subject_id,resolves INTEGER NOT NULL DEFAULT 0,
               PRIMARY KEY(property_id,value,subject_id)) WITHOUT ROWID;
             CREATE INDEX identifier_code ON identifier(value) WHERE resolves>0;
             CREATE TABLE record(relation_id,subject_id,seq,target_id,active,fields,
               PRIMARY KEY(relation_id,subject_id,seq)) WITHOUT ROWID;
             CREATE TABLE value_label(property_id,value,display,PRIMARY KEY(property_id,value)) WITHOUT ROWID;
             CREATE TABLE mapping(concept_id,property_id,system,version,code,display,relationship,
               PRIMARY KEY(concept_id,system,code)) WITHOUT ROWID;
             CREATE TABLE resource(type,id,url,version,json,PRIMARY KEY(type,id)) WITHOUT ROWID;
             CREATE TABLE node_extra(id INTEGER PRIMARY KEY,json TEXT NOT NULL);
             CREATE TABLE ix_set(kind,property_id,value_kind,value,card,data BLOB,
               PRIMARY KEY(kind,property_id,value,value_kind)) WITHOUT ROWID;
             CREATE TABLE ix_in(target_id,property_id,active,group_id,seq,subject_id,
               PRIMARY KEY(target_id,property_id,active,group_id,seq,subject_id)) WITHOUT ROWID;
             CREATE TABLE ix_by_subject(subject_id,property_id,value,
               PRIMARY KEY(subject_id,property_id,value)) WITHOUT ROWID;
             CREATE TABLE ix_order(name,block,data BLOB,PRIMARY KEY(name,block)) WITHOUT ROWID;
             CREATE TABLE ix_key(name,key,id,PRIMARY KEY(name,key,id)) WITHOUT ROWID;
             CREATE TABLE ix_word(lang TEXT NOT NULL,word TEXT NOT NULL,stem TEXT NOT NULL,ids BLOB NOT NULL,
               PRIMARY KEY(lang,word)) WITHOUT ROWID;
             CREATE VIRTUAL TABLE ix_text_display USING fts5(text,tokenize='trigram',content='');
             CREATE VIRTUAL TABLE ix_text_item USING fts5(text,tokenize='trigram',content='');",
        )
        .unwrap();
        let n = total as u32;
        db.execute(
            "INSERT INTO code_system VALUES(1,?1,?2,'PerfEdition',NULL,NULL,NULL,'complete',1,NULL,'en',1,1,?3,?3,?4)",
            rusqlite::params![
                uri,
                version,
                n,
                json!({"resourceType": "CodeSystem", "url": uri, "version": version}).to_string()
            ],
        )
        .unwrap();
        db.execute("INSERT INTO meta VALUES('format','tx-terminology/1')", [])
            .unwrap();
        db.execute(
            "INSERT INTO meta VALUES('complete','true'),('requires','[\"identifier-text\",\"fhir-reading\"]')",
            [],
        )
        .unwrap();
        for id in 1..=n {
            let code = format!("E{id:03}");
            let disp = format!("Edition code {id}");
            db.execute(
                "INSERT INTO concept VALUES(?1,1,?2,1,?3)",
                rusqlite::params![id, code, disp],
            )
            .unwrap();
            db.execute(
                "INSERT INTO item(id,concept_id,kind,cs_id,language,text,active,preferred) VALUES(?1,?2,0,1,'en',?3,1,0)",
                rusqlite::params![n + id, id, disp],
            )
            .unwrap();
        }
        let walk: Vec<u8> = (1..=n).flat_map(u32::to_le_bytes).collect();
        db.execute("INSERT INTO ix_order VALUES('walk',0,?1)", [walk])
            .unwrap();
        let mut blob = Vec::new();
        blob.extend(12346u32.to_le_bytes());
        blob.extend(1u32.to_le_bytes());
        blob.extend(0u16.to_le_bytes());
        blob.extend(((n - 1) as u16).to_le_bytes());
        blob.extend(16u32.to_le_bytes());
        for id in 1..=n {
            blob.extend((id as u16).to_le_bytes());
        }
        for kind in [1u32, 2, 3] {
            db.execute(
                "INSERT INTO ix_set VALUES(?1,0,0,0,?2,?3)",
                rusqlite::params![kind, n, blob],
            )
            .unwrap();
        }
        db.execute(
            "INSERT INTO ix_text_display(rowid,text) SELECT id,display FROM concept",
            [],
        )
        .unwrap();
    }

    #[test]
    fn direct_early_stops_after_leading_edition_page_skipping_unreached_imports_supplements_and_missing()
     {
        let dir = std::env::temp_dir().join(format!(
            "fhirsmith-perf21-direct-stop-{}",
            std::process::id()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let ed_path = dir.join("ed.db");
        let ed_uri = "http://example.org/CodeSystem/perf-ed";
        let trailing_uri = "http://example.org/CodeSystem/perf-trailing";
        let trailing_supp_uri = "http://example.org/CodeSystem/perf-trailing-supp";
        let unknown_uri = "http://example.org/CodeSystem/perf-unknown";
        make_edition(&ed_path, ed_uri, "1.0", 12);

        let resources = vec![
            json!({
                "resourceType": "CodeSystem",
                "url": trailing_uri,
                "version": "1.0",
                "status": "active",
                "content": "complete",
                "concept": [{"code": "T1", "display": "Trailing 1"}]
            }),
            json!({
                "resourceType": "CodeSystem",
                "url": trailing_supp_uri,
                "version": "1.0",
                "status": "active",
                "content": "supplement",
                "supplements": trailing_uri,
                "concept": [{"code": "T1", "display": "Trailing 1 supp"}]
            }),
            json!({
                "resourceType": "ValueSet",
                "url": "http://example.org/ValueSet/trailing-import",
                "version": "1.0",
                "status": "active",
                "extension": [{
                    "url": "http://hl7.org/fhir/StructureDefinition/valueset-supplement",
                    "valueCanonical": trailing_supp_uri
                }],
                "compose": {
                    "include": [{
                        "system": trailing_uri,
                        "concept": [
                            {"code": "T1"},
                            {"code": "NO_SUCH_CODE"}
                        ]
                    }]
                }
            }),
            // Include[0]: native edition with 12 codes + exclude of 1 code (hits edition_run::page_ids)
            // Include[1]: imported VS with supplement + unknown code
            // Include[2]: deferred unknown system
            json!({
                "resourceType": "ValueSet",
                "url": "http://example.org/ValueSet/perf21-edition-run",
                "version": "1.0",
                "status": "active",
                "compose": {
                    "include": [
                        {"system": ed_uri},
                        {"valueSet": ["http://example.org/ValueSet/trailing-import"]},
                        {"system": unknown_uri}
                    ],
                    "exclude": [
                        {"system": ed_uri, "concept": [{"code": "E012"}]}
                    ]
                }
            }),
            // Overlapping later include of the SAME edition (later_repeats = true)
            json!({
                "resourceType": "ValueSet",
                "url": "http://example.org/ValueSet/perf21-overlapping",
                "version": "1.0",
                "status": "active",
                "compose": {
                    "include": [
                        {"system": ed_uri},
                        {"system": ed_uri, "concept": [{"code": "E001"}, {"code": "GHOST"}]},
                        {"valueSet": ["http://example.org/ValueSet/trailing-import"]}
                    ]
                }
            }),
        ];

        let catalog = Arc::new(Catalog::load(vec![ed_path], resources).unwrap());

        // 1. edition_run::page_ids early stop: count=3, limit=5 (11 codes >= 5)
        //    Must stop at include[0], omit total, return 3 codes, NOT report trailing_supp_uri
        //    or trailing_uri, NOT emit unknown-code warnings from unreached import, and NOT fail
        //    on deferred unknown_uri.
        {
            let _scope = crate::edition::typed::RequestScope::start(false);
            let params = parameters(vec![
                part(
                    "url",
                    "valueUri",
                    "http://example.org/ValueSet/perf21-edition-run",
                ),
                part("count", "valueInteger", 3),
                part("offset", "valueInteger", 0),
                part("limit", "valueInteger", 5),
            ]);
            let view = catalog.view(vec![], &params).for_expansion();
            let expanded = expand(&view, &params, None).unwrap();
            let exp = &expanded["expansion"];
            assert!(exp.get("total").is_none());
            let contains = list(exp, "contains");
            assert_eq!(contains.len(), 3);
            assert_eq!(contains[0]["code"], "E001");
            assert_eq!(contains[2]["code"], "E003");
            let used_cs: Vec<&str> = list(exp, "parameter")
                .iter()
                .filter(|p| p["name"] == "used-codesystem")
                .filter_map(|p| p["valueUri"].as_str())
                .collect();
            assert_eq!(used_cs, vec![format!("{ed_uri}|1.0")]);
            assert!(
                !list(exp, "parameter")
                    .iter()
                    .any(|p| p["name"] == "used-supplement"),
                "must not report supplement from unreached include[1]: {exp}"
            );
            assert!(
                expanded.get("contained").is_none(),
                "must not emit missing-code warnings from unreached include[1]: {expanded}"
            );
        }

        // 2. When limit=50 (> 11 codes), walk reaches include[2] (unknown_uri) and fails 422.
        {
            let _scope = crate::edition::typed::RequestScope::start(false);
            let params = parameters(vec![
                part(
                    "url",
                    "valueUri",
                    "http://example.org/ValueSet/perf21-edition-run",
                ),
                part("count", "valueInteger", 3),
                part("offset", "valueInteger", 0),
                part("limit", "valueInteger", 50),
            ]);
            let view = catalog.view(vec![], &params).for_expansion();
            let err = expand(&view, &params, None).unwrap_err();
            assert_eq!(err.status, 422);
            assert!(err.message.contains(unknown_uri));
        }

        // 3. Overlapping later include of the same edition (`later_repeats = true`):
        //    count=3, limit=5 (12 codes >= 5) must stop at include[0] via edition page_ids
        //    without walking include[1] or include[2].
        {
            let _scope = crate::edition::typed::RequestScope::start(false);
            let params = parameters(vec![
                part(
                    "url",
                    "valueUri",
                    "http://example.org/ValueSet/perf21-overlapping",
                ),
                part("count", "valueInteger", 3),
                part("offset", "valueInteger", 0),
                part("limit", "valueInteger", 5),
            ]);
            let view = catalog.view(vec![], &params).for_expansion();
            let expanded = expand(&view, &params, None).unwrap();
            let exp = &expanded["expansion"];
            assert!(exp.get("total").is_none());
            assert_eq!(list(exp, "contains").len(), 3);
            assert!(
                !list(exp, "parameter")
                    .iter()
                    .any(|p| p["name"] == "used-supplement"),
                "must not report supplement from unreached include[2]"
            );
            assert!(
                expanded.get("contained").is_none(),
                "must not emit unknown-code warning from unreached include[1]"
            );
        }

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn cross_session_expansion_cache_hits_stamps_fresh_identity_and_respects_shadowing() {
        let cs_url = "http://example.org/CodeSystem/cache-cs";
        let vs_url = "http://example.org/ValueSet/cache-vs";
        let installed = vec![
            json!({
                "resourceType": "CodeSystem",
                "url": cs_url,
                "version": "1.0",
                "status": "active",
                "content": "complete",
                "concept": [
                    {"code": "A", "display": "Alpha", "designation": [{"language": "fr", "value": "Alpha-FR"}]},
                    {"code": "B", "display": "Beta", "designation": [{"language": "fr", "value": "Beta-FR"}]}
                ]
            }),
            json!({
                "resourceType": "ValueSet",
                "url": vs_url,
                "version": "1.0",
                "status": "active",
                "compose": {"include": [{"system": cs_url}]}
            }),
        ];
        let catalog = Arc::new(Catalog::load(vec![], installed).unwrap());
        let params = parameters(vec![part("url", "valueUri", vs_url)]);

        // 1. Cold expand with `flat_slot` (streaming path) populates cache with real `contains`
        let mut flat_slot: Option<FlatPage> = None;
        let first = {
            let view = catalog.view(vec![], &params).for_expansion();
            expand(&view, &params, Some(&mut flat_slot)).unwrap()
        };
        assert_eq!(catalog.reuse().expansions.misses(), 1);
        assert_eq!(catalog.reuse().expansions.stores(), 1);
        assert_eq!(catalog.reuse().expansions.hits(), 0);

        // 2. Second expand from another session carrying unrelated extra resources hits cache
        //    and stamps a fresh UUID identifier + timestamp.
        let unrelated = json!({
            "resourceType": "CodeSystem",
            "url": "http://example.org/CodeSystem/unrelated",
            "version": "1.0",
            "status": "active",
            "content": "complete",
            "concept": [{"code": "U", "display": "Unrelated"}]
        });
        let second = {
            let view = catalog.view(vec![unrelated], &params).for_expansion();
            expand(&view, &params, None).unwrap()
        };
        assert_eq!(catalog.reuse().expansions.hits(), 1);
        assert_eq!(list(&second["expansion"], "contains").len(), 2);
        assert_eq!(second["expansion"]["contains"][0]["display"], "Alpha");
        assert_ne!(
            first["expansion"]["identifier"], second["expansion"]["identifier"],
            "cache hit must stamp a fresh UUID identifier"
        );
        assert!(
            second["expansion"]["timestamp"]
                .as_str()
                .is_some_and(|t| !t.is_empty())
        );

        // 3. Session ValueSet shadowing `vs_url` must bypass cache and return shadowed codes.
        let shadowed_vs = json!({
            "resourceType": "ValueSet",
            "url": vs_url,
            "version": "1.0",
            "status": "active",
            "compose": {"include": [{"system": cs_url, "concept": [{"code": "B"}]}]}
        });
        let hits_before = catalog.reuse().expansions.hits();
        let shadowed = {
            let view = catalog.view(vec![shadowed_vs], &params).for_expansion();
            expand(&view, &params, None).unwrap()
        };
        assert_eq!(catalog.reuse().expansions.hits(), hits_before);
        assert_eq!(list(&shadowed["expansion"], "contains").len(), 1);
        assert_eq!(shadowed["expansion"]["contains"][0]["code"], "B");

        // 4. Session CodeSystem shadowing `cs_url` must bypass cache.
        let shadowed_cs = json!({
            "resourceType": "CodeSystem",
            "url": cs_url,
            "version": "1.0",
            "status": "active",
            "content": "complete",
            "concept": [{"code": "A", "display": "Session Alpha"}]
        });
        let shadowed_by_cs = {
            let view = catalog.view(vec![shadowed_cs], &params).for_expansion();
            expand(&view, &params, None).unwrap()
        };
        assert_eq!(catalog.reuse().expansions.hits(), hits_before);
        assert_eq!(
            shadowed_by_cs["expansion"]["contains"][0]["display"],
            "Session Alpha"
        );

        // 5. Session global supplement targeting `cs_url` must bypass cache.
        let session_supp = json!({
            "resourceType": "CodeSystem",
            "url": "http://example.org/CodeSystem/session-supp",
            "version": "1.0",
            "status": "active",
            "content": "supplement",
            "supplements": cs_url,
            "extension": [
                {"url": "http://hl7.org/fhir/StructureDefinition/codesystem-supplement-type", "valueCode": "lang-pack"},
                {"url": "http://hl7.org/fhir/StructureDefinition/codesystem-supplement-global", "valueBoolean": true}
            ],
            "concept": [{"code": "A", "designation": [{"language": "de", "value": "Alpha-DE"}]}]
        });
        let de_params = parameters(vec![
            part("url", "valueUri", vs_url),
            part("displayLanguage", "valueCode", "de"),
        ]);
        // Prime cache for de without supplement first
        let de_plain = {
            let view = catalog.view(vec![], &de_params).for_expansion();
            expand(&view, &de_params, None).unwrap()
        };
        assert_eq!(de_plain["expansion"]["contains"][0]["display"], "Alpha");
        let hits_before_supp = catalog.reuse().expansions.hits();
        let de_supp = {
            let view = catalog.view(vec![session_supp], &de_params).for_expansion();
            expand(&view, &de_params, None).unwrap()
        };
        assert_eq!(catalog.reuse().expansions.hits(), hits_before_supp);
        assert_eq!(de_supp["expansion"]["contains"][0]["display"], "Alpha-DE");

        // 6. Inline `valueSet` parameter does not collide with the installed ValueSet's cache entry.
        let inline_params = parameters(vec![json!({
            "name": "valueSet",
            "resource": {
                "resourceType": "ValueSet",
                "url": vs_url,
                "version": "1.0",
                "status": "active",
                "compose": {"include": [{"system": cs_url, "concept": [{"code": "A"}]}]}
            }
        })]);
        let hits_before_inline = catalog.reuse().expansions.hits();
        let inline_out = {
            let view = catalog.view(vec![], &inline_params).for_expansion();
            expand(&view, &inline_params, None).unwrap()
        };
        assert_eq!(catalog.reuse().expansions.hits(), hits_before_inline);
        assert_eq!(list(&inline_out["expansion"], "contains").len(), 1);

        // 7. Distinct echo parameters (`excludeNested=false` vs omitted) do not collide.
        let explicit_false = parameters(vec![
            part("url", "valueUri", vs_url),
            part("excludeNested", "valueBoolean", false),
        ]);
        let out_false = {
            let view = catalog.view(vec![], &explicit_false).for_expansion();
            expand(&view, &explicit_false, None).unwrap()
        };
        assert!(
            list(&out_false["expansion"], "parameter")
                .iter()
                .any(|p| p["name"] == "excludeNested" && p["valueBoolean"] == false)
        );
        assert!(
            !list(&second["expansion"], "parameter")
                .iter()
                .any(|p| p["name"] == "excludeNested")
        );

        // 8. Errors are never cached.
        let err_params = parameters(vec![part(
            "url",
            "valueUri",
            "http://example.org/ValueSet/missing",
        )]);
        let stores_before_err = catalog.reuse().expansions.stores();
        let view = catalog.view(vec![], &err_params).for_expansion();
        assert!(expand(&view, &err_params, None).is_err());
        assert_eq!(catalog.reuse().expansions.stores(), stores_before_err);

        // 9. `expansions=off` bypasses cache and still returns identical answer.
        catalog.reuse().configure("expansions=off").unwrap();
        let hits_before_off = catalog.reuse().expansions.hits();
        let bypassed_before_off = catalog.reuse().expansions.bypassed();
        let uncached = {
            let view = catalog.view(vec![], &params).for_expansion();
            expand(&view, &params, None).unwrap()
        };
        assert_eq!(catalog.reuse().expansions.hits(), hits_before_off);
        assert_eq!(
            catalog.reuse().expansions.bypassed(),
            bypassed_before_off + 1
        );
        assert_eq!(
            uncached["expansion"]["contains"],
            second["expansion"]["contains"]
        );
    }

    #[test]
    fn inline_value_set_and_tx_resource_expansion_cache_soundness() {
        let installed_cs_url = "http://example.org/CodeSystem/installed-cs";
        let tx_cs_url = "http://example.org/CodeSystem/tx-cs";
        let tx_import_vs_url = "http://example.org/ValueSet/tx-import-vs";
        let tx_supp_url = "http://example.org/CodeSystem/tx-supp";
        let inline_vs_url = "http://example.org/ValueSet/inline-vs";

        let installed = vec![json!({
            "resourceType": "CodeSystem",
            "url": installed_cs_url,
            "version": "1.0",
            "status": "active",
            "content": "complete",
            "concept": [
                {"code": "A", "display": "Alpha"},
                {"code": "B", "display": "Beta"},
                {"code": "C", "display": "Gamma"}
            ]
        })];
        let catalog = Arc::new(Catalog::load(vec![], installed).unwrap());

        let make_inline_vs = |version: &str, concepts: Value| {
            json!({
                "resourceType": "ValueSet",
                "url": inline_vs_url,
                "version": version,
                "status": "active",
                "compose": {
                    "include": [{
                        "system": installed_cs_url,
                        "concept": concepts
                    }]
                }
            })
        };

        // 1. Repeated inline-ValueSet `$expand` hits cache and stamps fresh UUID + timestamp.
        let inline_vs_v1 = make_inline_vs(
            "1.0",
            json!([
                {"code": "A", "display": "Inline Alpha"},
                {"code": "B", "display": "Inline Beta"}
            ]),
        );
        let p_inline_v1 = parameters(vec![json!({
            "name": "valueSet",
            "resource": inline_vs_v1
        })]);
        let mut flat_slot: Option<FlatPage> = None;
        let first = {
            let view = catalog.view(vec![], &p_inline_v1).for_expansion();
            expand(&view, &p_inline_v1, Some(&mut flat_slot)).unwrap()
        };
        assert_eq!(catalog.reuse().expansions.misses(), 1);
        assert_eq!(catalog.reuse().expansions.stores(), 1);
        assert_eq!(catalog.reuse().expansions.hits(), 0);

        let second = {
            let view = catalog.view(vec![], &p_inline_v1).for_expansion();
            expand(&view, &p_inline_v1, None).unwrap()
        };
        assert_eq!(catalog.reuse().expansions.hits(), 1);
        assert_eq!(list(&second["expansion"], "contains").len(), 2);
        assert_eq!(
            second["expansion"]["contains"][0]["display"],
            "Inline Alpha"
        );
        assert_ne!(
            first["expansion"]["identifier"], second["expansion"]["identifier"],
            "inline ValueSet cache hit must stamp fresh UUID identifier"
        );
        assert!(
            second["expansion"]["timestamp"]
                .as_str()
                .is_some_and(|t| !t.is_empty())
        );

        // 1b. Unrelated `tx-resource` does not pollute or invalidate cache key.
        let p_with_unrelated = parameters(vec![
            json!({"name": "valueSet", "resource": inline_vs_v1}),
            json!({
                "name": "tx-resource",
                "resource": {
                    "resourceType": "CodeSystem",
                    "url": "http://example.org/CodeSystem/completely-unrelated",
                    "version": "9.9",
                    "status": "active",
                    "content": "complete",
                    "concept": [{"code": "U", "display": "Unused"}]
                }
            }),
        ]);
        let with_unrelated = {
            let view = catalog.view(vec![], &p_with_unrelated).for_expansion();
            expand(&view, &p_with_unrelated, None).unwrap()
        };
        assert_eq!(catalog.reuse().expansions.hits(), 2);
        assert_eq!(
            with_unrelated["expansion"]["contains"],
            second["expansion"]["contains"]
        );

        // 2. Mutating a single concept code in the inline ValueSet produces a cache MISS.
        let inline_vs_code_mut = make_inline_vs(
            "1.0",
            json!([
                {"code": "A", "display": "Inline Alpha"},
                {"code": "C", "display": "Inline Gamma"}
            ]),
        );
        let p_code_mut = parameters(vec![
            json!({"name": "valueSet", "resource": inline_vs_code_mut}),
        ]);
        let hits_before = catalog.reuse().expansions.hits();
        let out_code_mut = {
            let view = catalog.view(vec![], &p_code_mut).for_expansion();
            expand(&view, &p_code_mut, None).unwrap()
        };
        assert_eq!(catalog.reuse().expansions.hits(), hits_before);
        assert_eq!(out_code_mut["expansion"]["contains"][1]["code"], "C");

        // 3. Mutating a single concept display in the inline ValueSet produces a cache MISS.
        let inline_vs_disp_mut = make_inline_vs(
            "1.0",
            json!([
                {"code": "A", "display": "Mutated Alpha"},
                {"code": "B", "display": "Inline Beta"}
            ]),
        );
        let p_disp_mut = parameters(vec![
            json!({"name": "valueSet", "resource": inline_vs_disp_mut}),
        ]);
        let hits_before = catalog.reuse().expansions.hits();
        let out_disp_mut = {
            let view = catalog.view(vec![], &p_disp_mut).for_expansion();
            expand(&view, &p_disp_mut, None).unwrap()
        };
        assert_eq!(catalog.reuse().expansions.hits(), hits_before);
        assert_eq!(
            out_disp_mut["expansion"]["contains"][0]["display"],
            "Mutated Alpha"
        );

        // 4. Mutating the inline ValueSet's `version` produces a cache MISS.
        let inline_vs_ver_mut = make_inline_vs(
            "2.0",
            json!([
                {"code": "A", "display": "Inline Alpha"},
                {"code": "B", "display": "Inline Beta"}
            ]),
        );
        let p_ver_mut = parameters(vec![
            json!({"name": "valueSet", "resource": inline_vs_ver_mut}),
        ]);
        let hits_before = catalog.reuse().expansions.hits();
        let out_ver_mut = {
            let view = catalog.view(vec![], &p_ver_mut).for_expansion();
            expand(&view, &p_ver_mut, None).unwrap()
        };
        assert_eq!(catalog.reuse().expansions.hits(), hits_before);
        assert_eq!(out_ver_mut["version"], "2.0");

        // 5. Inline ValueSet + accompanying `tx-resource` CodeSystem & imported `tx-resource` ValueSet:
        //    identical repeat HITS; mutating either `tx-resource` MISSES.
        let make_tx_cs = |disp: &str| {
            json!({
                "resourceType": "CodeSystem",
                "url": tx_cs_url,
                "version": "1.0",
                "status": "active",
                "content": "complete",
                "concept": [
                    {"code": "X", "display": disp},
                    {"code": "Y", "display": "Yankee"}
                ]
            })
        };
        let make_tx_import_vs = |code: &str| {
            json!({
                "resourceType": "ValueSet",
                "url": tx_import_vs_url,
                "version": "1.0",
                "status": "active",
                "compose": {
                    "include": [{"system": tx_cs_url, "concept": [{"code": code}]}]
                }
            })
        };
        let root_importing_vs = json!({
            "resourceType": "ValueSet",
            "url": "http://example.org/ValueSet/root-importing",
            "version": "1.0",
            "status": "active",
            "compose": {
                "include": [{"valueSet": [tx_import_vs_url]}]
            }
        });
        let p_tx_1 = parameters(vec![
            json!({"name": "valueSet", "resource": root_importing_vs}),
            json!({"name": "tx-resource", "resource": make_tx_cs("Xray-v1")}),
            json!({"name": "tx-resource", "resource": make_tx_import_vs("X")}),
        ]);
        let hits_before = catalog.reuse().expansions.hits();
        let out_tx_1 = {
            let view = catalog.view(vec![], &p_tx_1).for_expansion();
            expand(&view, &p_tx_1, None).unwrap()
        };
        assert_eq!(catalog.reuse().expansions.hits(), hits_before);
        assert_eq!(out_tx_1["expansion"]["contains"][0]["display"], "Xray-v1");

        // Identical repeat hits cache!
        let out_tx_1_repeat = {
            let view = catalog.view(vec![], &p_tx_1).for_expansion();
            expand(&view, &p_tx_1, None).unwrap()
        };
        assert_eq!(catalog.reuse().expansions.hits(), hits_before + 1);
        assert_ne!(
            out_tx_1["expansion"]["identifier"],
            out_tx_1_repeat["expansion"]["identifier"]
        );

        // Mutating the accompanying `tx-resource` CodeSystem's display -> MISS!
        let p_tx_cs_mut = parameters(vec![
            json!({"name": "valueSet", "resource": root_importing_vs}),
            json!({"name": "tx-resource", "resource": make_tx_cs("Xray-v2")}),
            json!({"name": "tx-resource", "resource": make_tx_import_vs("X")}),
        ]);
        let hits_before = catalog.reuse().expansions.hits();
        let out_tx_cs_mut = {
            let view = catalog.view(vec![], &p_tx_cs_mut).for_expansion();
            expand(&view, &p_tx_cs_mut, None).unwrap()
        };
        assert_eq!(catalog.reuse().expansions.hits(), hits_before);
        assert_eq!(
            out_tx_cs_mut["expansion"]["contains"][0]["display"],
            "Xray-v2"
        );

        // Mutating the imported `tx-resource` ValueSet -> MISS!
        let p_tx_vs_mut = parameters(vec![
            json!({"name": "valueSet", "resource": root_importing_vs}),
            json!({"name": "tx-resource", "resource": make_tx_cs("Xray-v1")}),
            json!({"name": "tx-resource", "resource": make_tx_import_vs("Y")}),
        ]);
        let hits_before = catalog.reuse().expansions.hits();
        let out_tx_vs_mut = {
            let view = catalog.view(vec![], &p_tx_vs_mut).for_expansion();
            expand(&view, &p_tx_vs_mut, None).unwrap()
        };
        assert_eq!(catalog.reuse().expansions.hits(), hits_before);
        assert_eq!(out_tx_vs_mut["expansion"]["contains"][0]["code"], "Y");

        // 6. Session / `tx-resource` supplement: identical repeat HITS; mutating a designation MISSES;
        //    removing a requested supplement MISSES and returns 422 (never cached).
        let make_supp = |fr_label: &str| {
            json!({
                "resourceType": "CodeSystem",
                "url": tx_supp_url,
                "version": "1.0",
                "status": "active",
                "content": "supplement",
                "supplements": installed_cs_url,
                "concept": [{
                    "code": "A",
                    "designation": [{"language": "fr", "value": fr_label}]
                }]
            })
        };
        let p_supp = parameters(vec![
            json!({"name": "valueSet", "resource": make_inline_vs("1.0", json!([{"code": "A"}]))}),
            part("useSupplement", "valueCanonical", tx_supp_url),
            part("displayLanguage", "valueCode", "fr"),
        ]);
        let hits_before = catalog.reuse().expansions.hits();
        let out_supp_1 = {
            let view = catalog
                .view(vec![make_supp("Alpha-FR-1")], &p_supp)
                .for_expansion();
            expand(&view, &p_supp, None).unwrap()
        };
        assert_eq!(catalog.reuse().expansions.hits(), hits_before);
        assert_eq!(
            out_supp_1["expansion"]["contains"][0]["display"],
            "Alpha-FR-1"
        );
        // Repeat with same session supplement -> HIT!
        let _out_supp_1_repeat = {
            let view = catalog
                .view(vec![make_supp("Alpha-FR-1")], &p_supp)
                .for_expansion();
            expand(&view, &p_supp, None).unwrap()
        };
        assert_eq!(catalog.reuse().expansions.hits(), hits_before + 1);
        // Mutated session supplement -> MISS!
        let out_supp_2 = {
            let view = catalog
                .view(vec![make_supp("Alpha-FR-2")], &p_supp)
                .for_expansion();
            expand(&view, &p_supp, None).unwrap()
        };
        assert_eq!(catalog.reuse().expansions.hits(), hits_before + 1);
        assert_eq!(
            out_supp_2["expansion"]["contains"][0]["display"],
            "Alpha-FR-2"
        );
        // Missing required supplement -> MISS & 422 error!
        let stores_before = catalog.reuse().expansions.stores();
        let view_no_supp = catalog.view(vec![], &p_supp).for_expansion();
        assert!(expand(&view_no_supp, &p_supp, None).is_err());
        assert_eq!(catalog.reuse().expansions.stores(), stores_before);

        // 7. Works with `upload_index=off` (lazy `Indexed::content_digest()` path).
        catalog.reuse().configure("upload_index=off").unwrap();
        let hits_before = catalog.reuse().expansions.hits();
        let out_no_upload_idx = {
            let view = catalog.view(vec![], &p_inline_v1).for_expansion();
            expand(&view, &p_inline_v1, None).unwrap()
        };
        assert_eq!(
            catalog.reuse().expansions.hits(),
            hits_before + 1,
            "lazy content_digest must match upload_index digest for identical inline ValueSet"
        );
        assert_eq!(
            out_no_upload_idx["expansion"]["contains"],
            second["expansion"]["contains"]
        );
        catalog.reuse().configure("upload_index=on").unwrap();

        // 8. `_trace=cold` bypasses cache cleanly (neither hits nor stores).
        {
            let _scope = crate::trace::scope();
            crate::trace::begin(
                crate::trace::Mode::Cold,
                crate::clock::Instant::now(),
                "POST",
                "/ValueSet/$expand",
                "/ValueSet/$expand?_trace=cold",
            );
            let hits_before = catalog.reuse().expansions.hits();
            let stores_before = catalog.reuse().expansions.stores();
            let bypassed_before = catalog.reuse().expansions.bypassed();
            let cold_out = {
                let view = catalog.view(vec![], &p_inline_v1).for_expansion();
                expand(&view, &p_inline_v1, None).unwrap()
            };
            assert_eq!(catalog.reuse().expansions.hits(), hits_before);
            assert_eq!(catalog.reuse().expansions.stores(), stores_before);
            assert_eq!(catalog.reuse().expansions.bypassed(), bypassed_before + 1);
            assert_eq!(
                cold_out["expansion"]["contains"],
                second["expansion"]["contains"]
            );
        }

        // 9. `FHIRSMITH_ANSWER_REUSE=expansions=off` bypasses cache cleanly.
        catalog.reuse().configure("expansions=off").unwrap();
        let hits_before = catalog.reuse().expansions.hits();
        let bypassed_before = catalog.reuse().expansions.bypassed();
        let off_out = {
            let view = catalog.view(vec![], &p_inline_v1).for_expansion();
            expand(&view, &p_inline_v1, None).unwrap()
        };
        assert_eq!(catalog.reuse().expansions.hits(), hits_before);
        assert_eq!(catalog.reuse().expansions.bypassed(), bypassed_before + 1);
        assert_eq!(
            off_out["expansion"]["contains"],
            second["expansion"]["contains"]
        );
    }

    #[test]
    fn streaming_json_digest_matches_compact_serialization_and_indexed_content_digest() {
        use sha2::Digest;

        let concepts: Vec<Value> = (0..1000)
            .map(|i| {
                json!({
                    "code": format!("CODE-{i:04}"),
                    "display": format!("Concept {i} — café 日本語")
                })
            })
            .collect();
        let vs = json!({
            "resourceType": "ValueSet",
            "url": "http://example.org/ValueSet/digest-test",
            "version": "1.0",
            "status": "active",
            "compose": {
                "include": [{
                    "system": "http://example.org/CodeSystem/digest-cs",
                    "concept": concepts
                }]
            }
        });
        let raw = serde_json::to_vec(&vs).unwrap();
        let expected: [u8; 32] = sha2::Sha256::digest(&raw).into();
        let (actual, len) = crate::indexed::json_digest(&vs);
        assert_eq!(actual, expected);
        assert_eq!(len, raw.len());

        // Packed uploaded CodeSystem must also produce the exact full-resource digest lazily.
        let cs = json!({
            "resourceType": "CodeSystem",
            "url": "http://example.org/CodeSystem/digest-cs",
            "version": "1.0",
            "status": "active",
            "content": "complete",
            "concept": concepts
        });
        let cs_expected = crate::indexed::json_digest(&cs).0;
        let uploaded_cs = crate::Indexed::upload(cs);
        assert_eq!(uploaded_cs.content_digest(), cs_expected);
    }
}
