//! Missing/unknown listed code tracking, per-request import memoization, and OperationOutcome attachment.
use super::super::*;
use super::{Selection, check_walk, edition_run, keys};
use crate::catalog::UnknownCode;

// Codes an include lists that its code system does not have, and the warnings the
// expansion carries about them and about concept filters naming such codes (noted when
// the compose was compiled, `Node::unknown_codes`). Probes use case-sensitive canonical
// codes. Check each imported node once, including imports used only as predicates. Keep
// warnings in compose order and carry them independently of the requested display page.
// With `errors_for_invalid_codes` (`View::unknown_code`) the first such code fails the
// expansion instead.
#[derive(Default)]
pub(in crate::engine) struct MissingListed {
    pub(super) codes: HashSet<Key>,
    seen: HashSet<String>,
    /// Notes recorded directly via `listed()` outside `collect()` (e.g. single-include fast path).
    direct_notes: Vec<UnknownNote>,
    /// Per-ValueSet warning groups in FHIRsmith `expand.js` order: a node's own unknown codes
    /// first, then groups imported from `exclude` imports, then `include` imports. Each non-empty
    /// deduplicated group becomes its own contained OperationOutcome (`oo1`, `oo2`, ...).
    groups: Vec<Vec<UnknownNote>>,
    /// The codes a listing include of a code system resource or a procedural system lists
    /// that `collect` found, with the code each is (`probe_codes`), by the include's
    /// stable `ClauseId`, where it probed them all: the include's selection reads them here.
    pub(super) probed: HashMap<ClauseId, HashMap<String, String>>,
    /// The selection of each imported value set (by stable `NodeId`), with the text filter
    /// and activeOnly it was walked with, made once for the request: a value set imported
    /// by several (an import graph's diamond, an excluded value set asked about for each
    /// run) is not walked again (`imported_keys`). Failures too, so a chain of imports that
    /// fails is walked once.
    pub(super) imported: std::cell::RefCell<ImportedSelections>,
    /// Memoized ordered `EditionIds` per `(NodeId, activeOnly)` for `text.is_none()`.
    pub(super) imported_ids: std::cell::RefCell<ImportedEditionIds>,
    /// Memoized unordered `EditionPredicate` per `NodeId` (for intersections and excludes).
    pub(super) imported_preds: std::cell::RefCell<ImportedEditionPreds>,
}
type ImportedSelections = HashMap<(NodeId, Option<String>, bool), Tx<Rc<Selection>>>;
type ImportedEditionIds = HashMap<(NodeId, bool), Tx<Option<Rc<edition_run::EditionIds>>>>;
type ImportedEditionPreds = HashMap<NodeId, Tx<Option<Rc<edition_run::EditionPredicate>>>>;
/// `keys` of an imported value set, made once for the request (`MissingListed::imported`).
pub(super) fn imported_keys(
    node: &Node,
    text: Option<&str>,
    active: bool,
    missing: &MissingListed,
) -> Tx<Rc<Selection>> {
    let key = (node.id, text.map(str::to_owned), active);
    if let Some(found) = missing.imported.borrow().get(&key) {
        crate::trace::count("importsReusedInRequest");
        return found.clone();
    }
    let selected = keys(node, text, active, missing).map(Rc::new);
    missing.imported.borrow_mut().insert(key, selected.clone());
    selected
}
/// `imported_keys` of a value set for the walk that takes its codes: moved out of the
/// request's record when no other clause imports it (its node has one owner, so nothing can
/// ask for it again), otherwise a copy.
pub(super) fn take_imported(
    node: &Rc<Node>,
    text: Option<&str>,
    active: bool,
    missing: &MissingListed,
) -> Tx<Selection> {
    if Rc::strong_count(node) == 1 {
        let key = (node.id, text.map(str::to_owned), active);
        let kept = missing.imported.borrow_mut().remove(&key);
        return match kept {
            Some(kept) => kept.map(Rc::unwrap_or_clone),
            None => keys(node, text, active, missing),
        };
    }
    imported_keys(node, text, active, missing).map(Rc::unwrap_or_clone)
}
impl MissingListed {
    fn note(&mut self, note: UnknownNote) {
        if self.seen.insert(note.key.clone()) {
            self.direct_notes.push(note);
        }
    }
    /// A listed code that is not there: an error, or left out with a warning.
    pub(super) fn listed(&mut self, view: &View, key: Key, clause: usize) -> Tx<()> {
        let note = UnknownNote::listed(
            clause,
            &code_system_canonical(&key.system, &key.version),
            &key.code,
        );
        if view.unknown_code(&key.system, ver(&key.version)) == Some(UnknownCode::Error) {
            return Err(note.error());
        }
        if self.codes.insert(key) {
            check_walk(self.codes.len())?;
        }
        self.note(note);
        Ok(())
    }
    pub(super) fn collect(&mut self, node: &Node, visited: &mut HashSet<NodeId>) -> Tx<()> {
        self.collect_with_limit(node, visited, None)
    }
    /// Collect unknown listed codes, optionally stopping once `valid_limit` valid codes
    /// would be exceeded on an unexcluded, unfiltered paged root expansion (matching
    /// FHIRsmith `tx/workers/expand.js` `#checkLimit`, which stops walking once
    /// `fullList.length >= limitCount` and the requested page is already full).
    pub(super) fn collect_with_limit(
        &mut self,
        node: &Node,
        visited: &mut HashSet<NodeId>,
        valid_limit: Option<usize>,
    ) -> Tx<()> {
        let limit = valid_limit.filter(|_| node.excludes.is_empty() && !node.active);
        let groups = self.collect_node(node, visited, limit)?;
        self.groups.extend(groups);
        Ok(())
    }
    fn collect_node(
        &mut self,
        node: &Node,
        visited: &mut HashSet<NodeId>,
        valid_limit: Option<usize>,
    ) -> Tx<Vec<Vec<UnknownNote>>> {
        if node.stored.is_some() || !visited.insert(node.id) {
            return Ok(Vec::new());
        }
        let mut own: Vec<UnknownNote> = Vec::new();
        let mut own_seen: HashSet<String> = HashSet::new();
        let mut push_own = |note: UnknownNote| {
            if own_seen.insert(note.key.clone()) {
                own.push(note);
            }
        };
        let mut imported_groups: Vec<Vec<UnknownNote>> = Vec::new();
        // tx/workers/expand.js:2219-2236 (`handleCompose`): `exclude` clauses are expanded
        // before `include` clauses, so imported OperationOutcomes from `exclude` precede those
        // from `include`.
        for c in &node.excludes {
            for child in &c.imports {
                imported_groups.extend(self.collect_node(child, visited, None)?);
            }
        }
        let mut used_unknown_idx = HashSet::new();
        let mut valid_seen: usize = 0;
        let mut valid_keys: HashSet<(String, String, String)> = HashSet::new();
        'includes: for c in node.ordered_includes() {
            for (idx, n) in node.unknown_codes.iter().enumerate() {
                if n.clause < c.index() && used_unknown_idx.insert(idx) {
                    push_own(n.clone());
                }
            }
            for child in &c.imports {
                imported_groups.extend(self.collect_node(child, visited, None)?);
            }
            if let Some(system) = c.system.as_deref()
                && !c.concepts.is_empty()
                && c.resolved()
                && node.view.unknown_code(system, ver(&c.version)).is_some()
            {
                let native = node.view.uses_native_edition(system, &c.version);
                check_walk(c.concepts.len())?;
                let mut probed = (!native).then(HashMap::new);
                let mut stopped_early = false;
                for chunk in c.concepts.chunks(512) {
                    let codes = chunk
                        .iter()
                        .map(|v| {
                            field(v, "code")
                                .map(str::to_owned)
                                .ok_or_else(|| invalid("Missing explicit concept code"))
                        })
                        .collect::<Tx<Vec<_>>>()?;
                    // A code system resource the probe cannot read is reported by
                    // the selection, in compose order.
                    let found = match node.view.probe_codes(system, ver(&c.version), &codes) {
                        Ok(found) => found,
                        Err(e) if native => return Err(e),
                        Err(_) => {
                            probed = None;
                            break;
                        }
                    };
                    for code in codes {
                        if let Some(canonical_code) = found.get(&code) {
                            if let Some(lim) = valid_limit {
                                let k = (
                                    system.to_owned(),
                                    c.version.clone(),
                                    canonical_code.clone(),
                                );
                                if valid_keys.insert(k) {
                                    if valid_seen >= lim {
                                        stopped_early = true;
                                        break;
                                    }
                                    valid_seen += 1;
                                }
                            }
                            continue;
                        }
                        let key = Key {
                            system: system.into(),
                            version: c.version.clone(),
                            code,
                        };
                        let note = UnknownNote::listed(
                            c.index(),
                            &code_system_canonical(&key.system, &key.version),
                            &key.code,
                        );
                        if node.view.unknown_code(&key.system, ver(&key.version))
                            == Some(UnknownCode::Error)
                        {
                            return Err(note.error());
                        }
                        if self.codes.insert(key) {
                            check_walk(self.codes.len())?;
                        }
                        push_own(note);
                    }
                    if stopped_early {
                        probed = None;
                        break;
                    }
                    if let Some(probed) = probed.as_mut() {
                        probed.extend(found);
                    }
                }
                if let Some(probed) = probed {
                    self.probed.insert(c.id, probed);
                }
                if stopped_early {
                    break 'includes;
                }
            } else if c.system.as_deref() == Some(crate::procedural::UCUM)
                && c.concepts.is_empty()
                && c.filters.is_empty()
                && c.imports.is_empty()
                && c.resolved()
                && node
                    .view
                    .unknown_code(crate::procedural::UCUM, ver(&c.version))
                    .is_some()
                && let Some(common) =
                    node.view
                        .resolve("ValueSet", crate::procedural::UCUM_COMMON, None)
            {
                // tx/workers/expand.js:1442-1448: whole-system UCUM expands the `ucum-common`
                // special enumeration ValueSet as an imported ValueSet, so invalid UCUM codes in
                // R3's `ValueSet-ucum-common.json` emit an imported OperationOutcome warning group.
                let codes = crate::procedural::listed_codes(&common, crate::procedural::UCUM);
                let mut ucum_notes: Vec<UnknownNote> = Vec::new();
                let mut ucum_seen: HashSet<String> = HashSet::new();
                for chunk in codes.chunks(512) {
                    let found =
                        node.view
                            .probe_codes(crate::procedural::UCUM, ver(&c.version), chunk)?;
                    for code in chunk {
                        if found.contains_key(code) {
                            continue;
                        }
                        let key = Key {
                            system: crate::procedural::UCUM.into(),
                            version: c.version.clone(),
                            code: code.clone(),
                        };
                        let note = UnknownNote::listed(
                            c.index(),
                            &code_system_canonical(&key.system, &key.version),
                            &key.code,
                        );
                        if node.view.unknown_code(&key.system, ver(&key.version))
                            == Some(UnknownCode::Error)
                        {
                            return Err(note.error());
                        }
                        if self.codes.insert(key) {
                            check_walk(self.codes.len())?;
                        }
                        if ucum_seen.insert(note.key.clone()) {
                            ucum_notes.push(note);
                        }
                    }
                }
                if !ucum_notes.is_empty() {
                    imported_groups.push(ucum_notes);
                }
            }
        }
        for (idx, n) in node.unknown_codes.iter().enumerate() {
            if used_unknown_idx.insert(idx) {
                push_own(n.clone());
            }
        }
        // tx/workers/expand.js:2608-2623: this ValueSet's own unknown-code warnings form one
        // OperationOutcome, followed by each imported ValueSet's OperationOutcome group(s).
        let mut groups = Vec::new();
        if !own.is_empty() {
            groups.push(own);
        }
        groups.extend(imported_groups);
        Ok(groups)
    }
    pub(super) fn attach(self, vs: &mut Value) -> Tx<()> {
        let mut seen: HashSet<(&'static str, String)> = HashSet::new();
        for group in std::iter::once(self.direct_notes).chain(self.groups) {
            let fresh: Vec<Value> = group
                .into_iter()
                .filter(|n| seen.insert((n.id, n.text.clone())))
                .map(|n| {
                    validate::issue(
                        "warning",
                        "code-invalid",
                        "invalid-code",
                        n.id,
                        &n.text,
                        None,
                    )
                })
                .collect();
            if !fresh.is_empty() {
                attach_issues(vs, fresh)?;
            }
        }
        Ok(())
    }
}

/// Reports issues of an expansion: an OperationOutcome contained in the value set, named by
/// an expansion-issue extension (FHIRsmith tx/workers/expand.js addExpansionIssue).
pub(super) fn attach_issues(vs: &mut Value, issues: Vec<Value>) -> Tx<()> {
    let contained = vs
        .as_object_mut()
        .unwrap()
        .entry("contained")
        .or_insert_with(|| json!([]))
        .as_array_mut()
        .ok_or_else(|| invalid("ValueSet.contained must be an array"))?;
    let ids: HashSet<_> = contained.iter().filter_map(|r| field(r, "id")).collect();
    let id = (1..)
        .map(|n| format!("oo{n}"))
        .find(|id| !ids.contains(id.as_str()))
        .unwrap();
    contained.push(crate::object([
        ("resourceType", "OperationOutcome".into()),
        ("id", id.as_str().into()),
        ("issue", issues.into()),
    ]));
    let reference = json!({"url":"http://hl7.org/fhir/StructureDefinition/expansion-issue",
                               "valueReference":{"reference":format!("#{id}")}});
    let extensions = vs["expansion"]
        .as_object_mut()
        .unwrap()
        .entry("extension")
        .or_insert_with(|| json!([]))
        .as_array_mut()
        .unwrap();
    push_before_property_declarations(extensions, reference);
    Ok(())
}

/// Adds an expansion extension ahead of the R4 form of `expansion.property`
/// (tx/xversion/xv-valueset.js).
pub(super) fn push_before_property_declarations(extensions: &mut Vec<Value>, extension: Value) {
    let at = extensions
        .iter()
        .position(|e| e["url"] == PROPERTY_DECL)
        .unwrap_or(extensions.len());
    extensions.insert(at, extension);
}
