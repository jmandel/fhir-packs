use super::*;
use crate::catalog::CandidateOrder;

/// With a short explicit input, point probes can replace a full enumeration.
/// The first closed input still owns row order, annotations, and the projection view.
pub(super) struct Intersection<'a> {
    list: &'a Node,
    listed: &'a Clause,
    predicate: &'a Node,
    filtered: &'a Clause,
    /// `filtered`'s filters, all ordinary
    fhir: &'a [Value],
    system: &'a str,
    traversal: Option<std::sync::Arc<crate::Indexed>>,
}

fn leaf(node: &Node) -> Option<&Clause> {
    let [clause] = node.includes.as_slice() else {
        return None;
    };
    (node.stored.is_none() && node.excludes.is_empty() && clause.imports.is_empty())
        .then_some(clause)
}

pub(super) fn plan(outer: &Clause) -> Option<Intersection<'_>> {
    let [first, second] = outer.imports.as_slice() else {
        return None;
    };
    if outer.system.is_some() {
        return None;
    }
    let (a, b) = (leaf(first)?, leaf(second)?);
    let list_first = !a.concepts.is_empty();
    let (list, listed, predicate, filtered) = if list_first {
        (first, a, second, b)
    } else {
        (second, b, first, a)
    };
    let system = listed.system.as_deref()?;
    // This is a cost cutoff. Larger inputs still use the ordinary intersection.
    if !(1..=256).contains(&listed.concepts.len())
        || listed.has_filters()
        || !filtered.concepts.is_empty()
        || filtered.system.as_deref() != Some(system)
        || filtered.version != listed.version
    {
        return None;
    }
    let fhir = filtered.filters.fhir_only()?;
    let order = predicate
        .view
        .candidate_order(system, &filtered.version, fhir)?;
    let traversal = match order {
        CandidateOrder::Traversal(base) if !list_first => {
            // The explicit predicate can also accept case-folded spellings. Its
            // raw set of codes is an exact restriction only for case-sensitive systems.
            if !list.view.case_sensitive(system, ver(&listed.version)) {
                return None;
            }
            Some(base)
        }
        _ => None,
    };
    Some(Intersection {
        list,
        listed,
        predicate,
        filtered,
        fhir,
        system,
        traversal,
    })
}

impl Intersection<'_> {
    pub(super) fn execute(&self, active: bool, missing: &MissingListed) -> Tx<Selection> {
        let version = ver(&self.filtered.version);
        let view = &self.predicate.view;
        if let Some(base) = self.traversal.as_deref() {
            // Retain provider order, evaluating hierarchy membership only for
            // listed candidates. Later imports contribute no display annotations.
            let mut positions: Vec<_> = self
                .listed
                .concepts
                .listed()
                .iter()
                .filter_map(|code| base.traversal_position(code))
                .collect();
            positions.sort_unstable();
            base.prefetch(&positions);
            let mut members = Vec::with_capacity(positions.len());
            let source = Rc::new(view.clone());
            for pos in positions {
                view.check()?;
                let code = &base.order()[pos];
                let fact = base.fact_at(pos).expect("a listed position is a concept");
                let fact: &serde_json::Value = &fact;
                if ((active || self.predicate.active) && crate::indexed::inactive(fact))
                    || !base.matches(fact, &self.fhir[0], false)?
                {
                    continue;
                }
                let key = Key {
                    system: self.system.into(),
                    version: self.filtered.version.clone(),
                    code: code.clone(),
                };
                if self.list.accepts(&key)? {
                    members.push(Member {
                        key,
                        annotation: None,
                        stored_declarations: None,
                        source: Some(source.clone()),
                        with_version: false,
                        stored_index: None,
                    });
                }
            }
            return Ok(Selection {
                members,
                edition_rows: None,
                closed: true,
                ends: vec![],
                ..Default::default()
            });
        }

        let candidates = keys(self.list, None, active, missing)?;
        let codes: Vec<_> = candidates
            .members
            .iter()
            .map(|m| m.key.code.as_str())
            .collect();
        let hits = view.probe_candidates(self.system, version, self.fhir, &codes)?;
        let mut members = Vec::with_capacity(candidates.members.len());
        for member in candidates.members {
            let code = &member.key.code;
            if hits.contains(code)
                && (!self.predicate.active
                    || view
                        .fact(self.system, version, code)?
                        .is_some_and(|fact| !fact.is_inactive()))
            {
                members.push(member);
            }
        }
        Ok(Selection {
            members,
            edition_rows: None,
            closed: true,
            ends: vec![],
            ..Default::default()
        })
    }
}
