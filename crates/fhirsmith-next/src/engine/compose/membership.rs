//! Compiled ValueSet `Node` and `Clause` membership evaluation, memoization, and invalid-definition reporting.
use super::super::*;
use super::{Clause, Definition, FilterPlan, Key, Member, Node, NodeId, StoredSlot, ver};

/// Per-traversal memoization table for `Node::membership` over diamond DAGs.
/// Keyed by `(NodeId, k.version)` so version rebinding inside `excluded_written` stays exact.
#[derive(Default)]
pub(in crate::engine) struct AcceptsMemo<'a> {
    nodes: HashMap<NodeId, Vec<(String, Membership)>>,
    known: Option<(&'a View, &'a Key, &'a crate::fact::Fact)>,
}

impl<'a> AcceptsMemo<'a> {
    pub(in crate::engine) fn with_fact(
        view: &'a View,
        key: &'a Key,
        fact: &'a crate::fact::Fact,
    ) -> Self {
        Self {
            known: Some((view, key, fact)),
            ..Self::default()
        }
    }

    fn fact(&self, view: &View, k: &Key) -> Option<&crate::fact::Fact> {
        let (source, key, fact) = self.known?;
        (key == k && source.same_validation_supplements(view)).then_some(fact)
    }

    pub(in crate::engine) fn get(&self, id: NodeId, version: &str) -> Option<Membership> {
        self.nodes
            .get(&id)?
            .iter()
            .find(|(v, _)| v == version)
            .map(|(_, hit)| *hit)
    }
}

/// Keep the first matching include for display and normalization. Stored
/// expansions have their own annotation index and no matching compose clause.
#[derive(Clone, Copy)]
pub(in crate::engine) enum Membership {
    Member(usize),
    Stored,
    Excluded(usize),
    Absent,
}

impl Membership {
    pub(in crate::engine) fn accepted(self) -> bool {
        matches!(self, Self::Member(_) | Self::Stored)
    }
}

/// A reason a validation finds a value set invalid (`Node::invalid_definition`).
pub(in crate::engine) enum InvalidReason {
    /// A filter's message (each message once, the first time it comes)
    Message(String),
    /// Each code the include lists that its code system lacks.
    Listed {
        definition: Definition,
        key: &'static str,
        index: usize,
        system: String,
        /// the include's version, and the version the view resolves it to
        version: String,
        resolved: String,
        url: String,
        bound: String,
    },
}

impl Node {
    /// The messages of `invalid_definition`, in order, the listed codes looked up now.
    pub(in crate::engine) fn invalid_messages(&self) -> Tx<Vec<String>> {
        let view = &self.view;
        let mut out = Vec::new();
        // (the filters' messages given so far: a listed code's message is never one)
        let mut filters: HashSet<&str> = HashSet::new();
        for reason in &self.invalid_definition {
            if let InvalidReason::Message(message) = reason {
                if filters.insert(message) {
                    out.push(message.clone());
                }
                continue;
            }
            let InvalidReason::Listed {
                definition,
                key,
                index,
                system,
                version,
                resolved,
                url,
                bound,
            } = reason
            else {
                continue;
            };
            let not_in_system = |code: &str| {
                format!(
                    "The value set '{url}' is not valid: The value set includes the code '{code}', which is not in the code system '{bound}'"
                )
            };
            let concepts = list(&list(&definition["compose"], key)[*index], "concept");
            let listed = view.listed_ordinals(
                definition.resource(),
                system,
                resolved,
                concepts,
                (key, *index),
            )?;
            if let Some(listed) = listed {
                for &ordinal in &listed.missing {
                    if let Some(code) = field(&concepts[ordinal], "code") {
                        out.push(not_in_system(code));
                    }
                }
            } else {
                for chunk in concepts.chunks(512) {
                    let codes: Vec<_> = chunk
                        .iter()
                        .filter_map(|v| field(v, "code").map(str::to_owned))
                        .collect();
                    let found = view.probe_codes(system, ver(version), &codes)?;
                    for code in codes.iter().filter(|c| !found.contains_key(*c)) {
                        out.push(not_in_system(code));
                    }
                }
            }
        }
        Ok(out)
    }
}

impl Node {
    /// The includes (`key` "include") or excludes as the compose lists them, with those left
    /// out (`dropped`) in their places.
    pub fn clauses_in_compose_order(&self, key: &str) -> Vec<&Clause> {
        let kept = if key == "include" {
            &self.includes
        } else {
            &self.excludes
        };
        let mut out = vec![];
        for position in 0..=kept.len() {
            out.extend(
                self.dropped
                    .iter()
                    .filter(|(k, p, _)| *k == key && *p == position)
                    .map(|(_, _, c)| c),
            );
            out.extend(kept.get(position));
        }
        out
    }
    /// The excludes, then the includes, in compose order, with those dropped because a
    /// filter names an unknown code in their place: what an expansion reports as used
    /// (`used-codesystem`, `used-valueset`, the version rules it applied). FHIRsmith
    /// processes the excludes first (tx/workers/expand.js), and neighbouring includes of one
    /// code system newest version first (`ordered_includes`).
    pub fn reported_clauses(&self) -> Vec<&Clause> {
        let mut out = self.clauses_in_compose_order("exclude");
        let mut includes = self.clauses_in_compose_order("include");
        newest_first(&mut includes);
        out.extend(includes);
        out
    }
    /// A compiled target can serve many codings. Preserve first-seen order
    /// for inference, and never use exclusions to choose a coding's version.
    pub fn included_editions(&self) -> &[(String, String)] {
        self.included_editions.get_or_init(|| {
            let mut editions = Vec::new();
            self.editions(&mut editions, false);
            editions.into_boxed_slice()
        })
    }

    pub fn editions(&self, out: &mut Vec<(String, String)>, include_exclusions: bool) {
        self.walk_editions(out, include_exclusions, &mut HashSet::new())
    }
    fn walk_editions(
        &self,
        out: &mut Vec<(String, String)>,
        include_exclusions: bool,
        seen: &mut HashSet<NodeId>,
    ) {
        if !seen.insert(self.id) {
            return;
        }
        if let Some(rows) = &self.stored {
            for m in rows {
                if !out
                    .iter()
                    .any(|(s, v)| s == &m.key.system && v == &m.key.version)
                {
                    out.push((m.key.system.clone(), m.key.version.clone()));
                }
            }
        }
        for c in self
            .includes
            .iter()
            .chain(self.excludes.iter().filter(|_| include_exclusions))
        {
            if let Some(s) = &c.system {
                let pair = (s.clone(), c.version.clone());
                if !out.contains(&pair) {
                    out.push(pair)
                }
            }
            for child in &c.imports {
                child.walk_editions(out, include_exclusions, seen)
            }
            for ef in c.filters.ext() {
                if let Some(child) = ef.child_node() {
                    child.walk_editions(out, include_exclusions, seen);
                }
            }
        }
    }
    /// Looks up the first stored-expansion member matching `(system, code)` and optional `version`
    /// using a lazily populated `OnceCell` hash index (O(1) amortized after first lookup).
    pub(in crate::engine) fn find_stored(
        &self,
        system: &str,
        code: &str,
        version: Option<&str>,
    ) -> Option<&Member> {
        let rows = self.stored.as_deref()?;
        let index = self.stored_index.get_or_init(|| {
            let mut map: HashMap<String, StoredSlot> = HashMap::with_capacity(rows.len());
            for (i, m) in rows.iter().enumerate() {
                match map.entry(m.key.code.clone()) {
                    std::collections::hash_map::Entry::Vacant(e) => {
                        e.insert(StoredSlot::One(i));
                    }
                    std::collections::hash_map::Entry::Occupied(mut e) => match e.get_mut() {
                        StoredSlot::One(first) => {
                            let f = *first;
                            *e.get_mut() = StoredSlot::Many(vec![f, i]);
                        }
                        StoredSlot::Many(vec) => vec.push(i),
                    },
                }
            }
            map
        });
        let matches = |i: usize| {
            let m = &rows[i];
            m.key.system == system
                && version.is_none_or(|v| m.key.version.is_empty() || m.key.version == v)
        };
        match index.get(code)? {
            StoredSlot::One(i) => matches(*i).then(|| &rows[*i]),
            StoredSlot::Many(indices) => indices
                .iter()
                .copied()
                .find(|&i| matches(i))
                .map(|i| &rows[i]),
        }
    }
    pub fn excluded(&self, k: &Key) -> Tx<bool> {
        self.excluded_written(k, None)
    }
    /// `excluded`, with the code as the coding wrote it when that is not `k`'s (see
    /// `accepts_written`).
    fn excluded_written(&self, k: &Key, written: Option<&str>) -> Tx<bool> {
        self.excluded_written_memo(k, written, &mut AcceptsMemo::default())
    }
    fn excluded_written_memo(
        &self,
        k: &Key,
        written: Option<&str>,
        memo: &mut AcceptsMemo,
    ) -> Tx<bool> {
        for clause in &self.excludes {
            let mut rebound;
            let ignore_version =
                self.versions_match || (!self.view.is_validation() && !self.doing_version);
            let key = if ignore_version
                && clause.system.as_deref() == Some(k.system.as_str())
                && clause.version != k.version
            {
                rebound = k.clone();
                rebound.version.clone_from(&clause.version);
                &rebound
            } else {
                k
            };
            // Only validation retains unresolved excludes. A default edition selected
            // for an unversioned include does not prove that an unavailable exclusion
            // is irrelevant. Explicit partitions (e.g. Swiss and Estonian SNOMED) and
            // versionsMatch=false can still rule it out by version before lookup.
            if let (Some(s), false) = (&clause.system, clause.resolved()) {
                let (_, message, id) = super::validate::unknown_system_diagnostic(
                    &self.view,
                    s,
                    clause.declared_version.as_deref(),
                );
                let refused =
                    TxError::new(422, "not-found", message).with_terminology("not-found", id);
                if id != "UNKNOWN_CODESYSTEM_VERSION"
                    || *s != k.system
                    || (!self.versions_match_asked
                        && self.includes.iter().any(|include| {
                            include.system.as_ref() == Some(s) && include.declared_version.is_none()
                        }))
                {
                    return Err(refused);
                }
                match clause.accepts_written_memo(&self.view, key, written, memo) {
                    Err(e) if e.status == 404 => return Err(refused),
                    Ok(true) => return Ok(true),
                    other => {
                        other?;
                    }
                }
                continue;
            }
            if clause.accepts_written_memo(&self.view, key, written, memo)? {
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// `excluded` for many keys at once, when every exclude is a whole installed edition (a
    /// system and version, no filter, concept or imported value set): a key is excluded when
    /// its code is in that edition. The codes are first looked for 1,024 at a time, and only
    /// the ones not found in an edition whose probe does not decide (`View::probe_decides`)
    /// are checked one by one, as `excluded` checks them. None for any
    /// other compose: check each key with `excluded`. (A whole US Edition minus the
    /// International Edition checked some 370,000 codes with a full concept lookup each.)
    pub fn excluded_many(&self, keys: &[&Key]) -> Tx<Option<Vec<bool>>> {
        let edition = |c: &Clause| {
            c.resolved()
                && c.concepts.is_empty()
                && c.imports.is_empty()
                && c.filters.fhir_only().is_some()
                && c.system
                    .as_deref()
                    .is_some_and(|s| self.view.has_native_edition(s, &c.version))
        };
        if self.excludes.is_empty()
            || self.view.is_validation()
            || !self.excludes.iter().all(edition)
        {
            return Ok(None);
        }
        let mut out = vec![false; keys.len()];
        // An exclude of an edition with filters: `accepts` is `matches` with the clause's
        // version, so the keys it can hold are tested in bulk and need no second check. A
        // whole edition whose lookup finds only what its probe finds (`probe_decides`)
        // holds none of the codes the probe does not find either.
        let mut decided = vec![true; keys.len()];
        for clause in self.excludes.iter().filter(|c| c.filters.is_empty()) {
            let system = clause.system.as_deref().unwrap();
            if self.view.probe_decides(system, ver(&clause.version))? {
                continue;
            }
            for (i, k) in keys.iter().enumerate() {
                decided[i] &= k.system != system;
            }
        }
        // (every exclude has ordinary filters at most: `edition` above)
        for (clause, filters) in self.excludes.iter().filter_map(|c| {
            c.filters
                .fhir_only()
                .filter(|f| !f.is_empty())
                .map(|f| (c, f))
        }) {
            let system = clause.system.as_deref().unwrap();
            let candidates: Vec<usize> = (0..keys.len())
                .filter(|&i| {
                    let k = keys[i];
                    !out[i]
                        && k.system == system
                        && (self.versions_match
                            || !self.doing_version
                            || k.version.is_empty()
                            || clause.version.is_empty()
                            || k.version == clause.version)
                })
                .collect();
            for chunk in candidates.chunks(1024) {
                self.view.check()?;
                let codes: Vec<String> = chunk.iter().map(|&i| keys[i].code.clone()).collect();
                let hits = self
                    .view
                    .matches_many(system, ver(&clause.version), &codes, filters)?;
                for (&i, hit) in chunk.iter().zip(hits) {
                    out[i] = hit;
                }
            }
        }
        for clause in self.excludes.iter().filter(|c| c.filters.is_empty()) {
            let system = clause.system.as_deref().unwrap();
            // the keys of this clause's system and version, as `excluded` binds them
            let candidates: Vec<usize> = (0..keys.len())
                .filter(|&i| {
                    let k = keys[i];
                    !out[i]
                        && k.system == system
                        && (self.versions_match
                            || !self.doing_version
                            || k.version.is_empty()
                            || clause.version.is_empty()
                            || k.version == clause.version)
                })
                .collect();
            for chunk in candidates.chunks(1024) {
                self.view.check()?;
                let codes: Vec<String> = chunk.iter().map(|&i| keys[i].code.clone()).collect();
                let found = self
                    .view
                    .probe_codes(system, ver(&clause.version), &codes)?;
                for &i in chunk {
                    out[i] = found.contains_key(&keys[i].code);
                }
            }
        }
        for (i, k) in keys.iter().enumerate() {
            if !out[i] && !decided[i] {
                if i % 256 == 0 {
                    self.view.check()?;
                }
                out[i] = self.excluded(k)?;
            }
        }
        Ok(Some(out))
    }

    pub fn identity(&self, key: &Key) -> Key {
        let mut identity = key.clone();
        if self.versions_match || !self.doing_version {
            identity.version.clear();
        }
        identity
    }

    pub fn ordered_includes(&self) -> Vec<&Clause> {
        let mut clauses: Vec<_> = self.includes.iter().collect();
        newest_first(&mut clauses);
        clauses
    }

    /// Whether the code is a member. A compose's `inactive = false` drops the inactive codes
    /// its includes take from a code system, and only those: an imported value set is
    /// checked with its own compose (FHIRsmith tx/workers/validate.js: excludeInactives() is
    /// the checker's own value set's, and an include naming only value sets passes the code
    /// to their checkers).
    pub fn accepts(&self, k: &Key) -> Tx<bool> {
        Ok(self
            .membership(k, None, &mut AcceptsMemo::default())?
            .accepted())
    }

    pub(in crate::engine) fn accepts_import(
        &self,
        k: &Key,
        written: Option<&str>,
        memo: &mut AcceptsMemo,
    ) -> Tx<bool> {
        if let Some(hit) = memo.get(self.id, &k.version) {
            return Ok(hit.accepted());
        }
        // An imported, detached expansion needs the same point evidence as
        // direct validation. Mixed compose sets can have an index on just
        // one large explicit list alongside other systems and filters. The
        // full compiled compose remains authoritative for those sets.
        let detached = self.definition.resource()
            .and_then(|r| r.listed.as_deref())
            .filter(|set| set.clauses.iter().all(|c| c.origin == 2));
        let hit = if let Some(set) = detached {
            let (hits, _) = super::listed::point(set, &k.system, ver(&k.version), &k.code)?;
            if hits.is_empty() {
                Membership::Absent
            } else {
                Membership::Stored
            }
        } else {
            self.membership(k, written, memo)?
        };
        memo.nodes
            .entry(self.id)
            .or_default()
            .push((k.version.clone(), hit));
        Ok(hit.accepted())
    }

    /// Check both the canonical key and its written form for listed concepts.
    /// Retain the reason for rejection so validation never has to replay the includes.
    pub(in crate::engine) fn membership(
        &self,
        k: &Key,
        written: Option<&str>,
        memo: &mut AcceptsMemo,
    ) -> Tx<Membership> {
        if self.stored.is_some() {
            if self
                .find_stored(&k.system, &k.code, Some(k.version.as_str()))
                .is_some()
            {
                return Ok(Membership::Stored);
            }
            return if self.closed {
                Ok(Membership::Absent)
            } else {
                Err(unsupported(
                    "Stored expansion cannot establish non-membership",
                ))
            };
        }
        let mut active = None;
        let mut first = None;
        // Union is existential. Defer unsupported predicates until every
        // alternative failed. Exclusions below still require proof.
        let mut undecided = None;
        for (index, clause) in self.includes.iter().enumerate() {
            match clause.accepts_written_memo(&self.view, k, written, memo) {
                Ok(true) => {}
                Ok(false) => continue,
                Err(e) if e.code == "not-supported" => {
                    undecided.get_or_insert(e);
                    continue;
                }
                Err(e) => return Err(e),
            }
            // Display lookup has always used the first matching clause, even
            // if an inactive code then needs a system-less import to pass.
            let winner = *first.get_or_insert(index);
            if self.active && clause.system.is_some() {
                if active.is_none() {
                    active = Some(match memo.fact(&self.view, k) {
                        Some(fact) => !fact.is_inactive(),
                        None => self
                            .view
                            .fact(&k.system, ver(&k.version), &k.code)?
                            .is_some_and(|fact| !fact.is_inactive()),
                    });
                }
                if active == Some(false) {
                    continue;
                }
            }
            return Ok(if self.excluded_written_memo(k, written, memo)? {
                Membership::Excluded(winner)
            } else {
                Membership::Member(winner)
            });
        }
        undecided.map_or(Ok(Membership::Absent), Err)
    }
}
impl Clause {
    /// The error with the clause's filters named where its selection left a placeholder
    /// (`CLAUSE_FILTER`): FHIRsmith names an include's filters by its index, an exclude's
    /// by `ValueSet.compose.exclude` alone (tx/workers/expand.js includeCodes and
    /// excludeCodes, `#supplementFilterConcepts`).
    pub fn locate(&self, e: TxError) -> TxError {
        if e.expression() != Some(crate::CLAUSE_FILTER) {
            return e;
        }
        let path = if self.concepts.kind == "include" {
            format!("ValueSet.compose.include[{}].filter", self.concepts.clause)
        } else {
            "ValueSet.compose.exclude.filter".to_owned()
        };
        e.with_expression(path)
    }
    /// Whether the clause carries any standard or extended VCL filter.
    pub fn has_filters(&self) -> bool {
        !self.filters.is_empty()
    }
    /// Whether the clause of `node` selects its whole code system: no filter and no concepts,
    /// or the `constraint = *` the implicit value set of all of SNOMED CT is read as
    /// (FHIRsmith's include of the system alone, sqlite-v2/snomed.js _knownValueSet; a value
    /// set's own ECL `*` is a filter).
    pub fn whole_system(&self, node: &Node) -> bool {
        let implicit = node
            .canonical
            .as_deref()
            .is_some_and(|url| url.split('|').next().unwrap_or(url).ends_with("?fhir_vs"));
        let unfiltered = match self.filters.plan() {
            FilterPlan::Whole => true,
            FilterPlan::Fhir(fhir) => {
                implicit
                    && self
                        .system
                        .as_deref()
                        .is_some_and(|s| node.view.snomed_grammar(s))
                    && matches!(fhir, [f]
                        if f["property"] == "constraint" && f["op"] == "=" && f["value"] == "*")
            }
            FilterPlan::Extended { .. } => false,
        };
        unfiltered && self.concepts.lists_none() && self.imports.is_empty()
    }
    /// Its position in the compose's include (or exclude) list.
    pub fn index(&self) -> usize {
        self.concepts.clause
    }
    /// Its code system and version were found.
    pub fn resolved(&self) -> bool {
        self.unresolved.is_none()
    }
    pub(in crate::engine) fn ext_filters_accept(
        &self,
        view: &View,
        s: &str,
        version: Option<&str>,
        code: &str,
        missing: Option<&super::expand::MissingListed>,
    ) -> Tx<bool> {
        for ef in self.filters.ext() {
            match ef.resolve(view, s, version, missing)? {
                ResolvedExt::Edition { path, ids } => {
                    if !view.edition_set_contains(s, version, &path, &ids, code)? {
                        return Ok(false);
                    }
                }
                ResolvedExt::Codes { set, negated } => {
                    let lookup = if view.case_sensitive(s, version) {
                        std::borrow::Cow::Borrowed(code)
                    } else {
                        view.canonical_indexed_code(s, version, code)
                            .map(std::borrow::Cow::Owned)
                            .unwrap_or(std::borrow::Cow::Borrowed(code))
                    };
                    if set.contains(lookup.as_ref()) == negated {
                        return Ok(false);
                    }
                }
            }
        }
        Ok(true)
    }
    pub fn accepts(&self, view: &View, k: &Key) -> Tx<bool> {
        self.accepts_written(view, k, None)
    }
    /// Whether this clause's own `system` / `concept` / `filter` constraints accept `k`,
    /// before checking any `valueSet` imports (`validate.js:875-899`).
    pub fn accepts_local(
        &self,
        view: &View,
        k: &Key,
        written: Option<&str>,
        memo: &AcceptsMemo,
    ) -> Tx<bool> {
        let Some(s) = &self.system else {
            return Ok(true);
        };
        if s != &k.system {
            return Ok(false);
        }
        let mut version = ver(&self.version);
        if !k.version.is_empty() && version.is_some_and(|v| v != k.version) {
            // A validation can bind a versionless include to the edition
            // selected for this coding. Expansion uses its compiled edition.
            if view.is_validation()
                && self
                    .declared_version
                    .as_deref()
                    .is_none_or(|criteria| view.version_matches(s, criteria, &k.version))
            {
                version = Some(&k.version);
            } else {
                return Ok(false);
            }
        }
        if let Some(e) = &self.unresolved {
            return Err(e.clone());
        }
        if !self.concepts.is_empty()
            && !self.concepts.lists(&k.code)
            && !written.is_some_and(|w| self.concepts.lists(w))
            && !self.concepts.lists_alias_of(view, s, version, &k.code)?
            && !(!view.case_sensitive(s, version) && self.concepts.lists_ignore_ascii_case(&k.code))
        {
            return Ok(false);
        }
        // A default edition or a rebound exclusion may differ from the coding.
        let known = || version == ver(&k.version) && memo.fact(view, k).is_some();
        match self.filters.plan() {
            FilterPlan::Whole => {
                if self.concepts.is_empty()
                    && self.imports.is_empty()
                    && !known()
                    && view.fact(s, version, &k.code)?.is_none()
                    && !(view.is_validation()
                        && view
                            .release_metadata("CodeSystem", s, version)
                            .is_some_and(|cs| {
                                matches!(
                                    cs["content"].as_str(),
                                    Some("fragment" | "example" | "not-present")
                                )
                            }))
                {
                    return Ok(false);
                }
            }
            FilterPlan::Fhir(fhir) => {
                if !view.matches(s, version, &k.code, fhir)? {
                    return Ok(false);
                }
            }
            FilterPlan::Extended { fhir, .. } => {
                if !fhir.is_empty() && !view.matches(s, version, &k.code, fhir)? {
                    return Ok(false);
                }
                // Ensure the code exists in `(s, version)` before accepting a negated set.
                if (!known() && view.fact(s, version, &k.code)?.is_none())
                    || !self.ext_filters_accept(view, s, version, &k.code, None)?
                {
                    return Ok(false);
                }
            }
        }
        Ok(true)
    }
    /// `accepts`, a listed code being also the code as the coding wrote it (`written`, see
    /// `Node::membership`).
    pub fn accepts_written(&self, view: &View, k: &Key, written: Option<&str>) -> Tx<bool> {
        self.accepts_written_memo(view, k, written, &mut AcceptsMemo::default())
    }
    pub(in crate::engine) fn accepts_written_memo(
        &self,
        view: &View,
        k: &Key,
        written: Option<&str>,
        memo: &mut AcceptsMemo,
    ) -> Tx<bool> {
        if !self.accepts_local(view, k, written, memo)? {
            return Ok(false);
        }
        for n in &self.imports {
            if !n.accepts_import(k, written, memo)? {
                return Ok(false);
            }
        }
        Ok(true)
    }
}

/// Neighbouring includes of one code system that each name a version are processed newest
/// version first (FHIRsmith's order).
pub(super) fn newest_first(clauses: &mut [&Clause]) {
    for group in clauses.chunk_by_mut(|a, b| {
        a.system == b.system && a.declared_version.is_some() && b.declared_version.is_some()
    }) {
        if group.len() > 1 && group[0].system.is_some() {
            group.sort_by_cached_key(|clause| {
                std::cmp::Reverse(crate::catalog::version_key(&clause.version))
            });
        }
    }
}

/// Whether a filter on `concept` or `code` names a code the code system does not have (the
/// value, or for `in` any code of its list: validate.js `filterNamesUnknownCode`, expand.js
/// `filterConceptCodes`).
pub(super) fn names_unknown_code(view: &View, sys: &str, version: Option<&str>, f: &Value) -> bool {
    if field(f, "property") == Some("code")
        && view
            .edition_config(sys, version.unwrap_or_default())
            .is_some_and(|c| c.cpt_grammar)
    {
        return false;
    }
    super::ordinary_concept_codes(f).is_some_and(|codes| {
        codes
            .iter()
            .any(|c| view.fact(sys, version, c).ok().flatten().is_none())
    })
}
