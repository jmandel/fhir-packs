//! Derived SNOMED CT minimal normal form builder (`ix_key` `"normalForm"`).
//!
//! Exact port of FHIRsmith's `expressions.js` + `sct-native.js` minimal normal form generation.

use crate::writer::Result;
use rusqlite::Connection;
use std::collections::{HashMap, HashSet, VecDeque};

const MAX_NORMALISATION_DEPTH: usize = 50;

#[derive(Clone, Debug)]
struct NfRefinement {
    name: u32,
    value: NfExpr,
}

#[derive(Clone, Debug)]
struct NfGroup {
    refinements: Vec<NfRefinement>,
}

#[derive(Clone, Debug, Default)]
pub(super) struct NfExpr {
    concepts: Vec<u32>,
    refinements: Vec<NfRefinement>,
    refinement_groups: Vec<NfGroup>,
}

impl NfExpr {
    fn single(cid: u32) -> Self {
        Self {
            concepts: vec![cid],
            refinements: Vec::new(),
            refinement_groups: Vec::new(),
        }
    }

    fn is_simple(&self) -> bool {
        self.concepts.len() == 1 && self.refinements.is_empty() && self.refinement_groups.is_empty()
    }

    fn needs_brackets(&self) -> bool {
        self.concepts.len() > 1
            || !self.refinements.is_empty()
            || !self.refinement_groups.is_empty()
    }

    fn has_concept(&self, cid: u32) -> bool {
        self.concepts.contains(&cid)
    }

    fn has_refinement(&self, r: &NfRefinement) -> bool {
        self.refinements.iter().any(|t| t.matches(r))
    }

    fn has_refinement_group(&self, g: &NfGroup) -> bool {
        self.refinement_groups.iter().any(|t| t.matches(g))
    }

    fn matches(&self, other: &NfExpr) -> bool {
        self.concepts.iter().all(|&c| other.has_concept(c))
            && other.concepts.iter().all(|&c| self.has_concept(c))
            && self.refinements.iter().all(|r| other.has_refinement(r))
            && other.refinements.iter().all(|r| self.has_refinement(r))
            && self
                .refinement_groups
                .iter()
                .all(|g| other.has_refinement_group(g))
            && other
                .refinement_groups
                .iter()
                .all(|g| self.has_refinement_group(g))
    }

    fn merge(&mut self, other: NfExpr) {
        self.concepts.extend(other.concepts);
        self.refinements.extend(other.refinements);
        self.refinement_groups.extend(other.refinement_groups);
    }

    fn canonical(&self, code_by_id: &[String]) -> Self {
        let mut res = NfExpr {
            concepts: self.concepts.clone(),
            refinements: Vec::new(),
            refinement_groups: Vec::with_capacity(
                self.refinement_groups.len() + self.refinements.len(),
            ),
        };
        for g in &self.refinement_groups {
            if !g.refinements.is_empty() {
                res.refinement_groups.push(NfGroup {
                    refinements: g
                        .refinements
                        .iter()
                        .map(|r| NfRefinement {
                            name: r.name,
                            value: r.value.canonical(code_by_id),
                        })
                        .collect(),
                });
            }
        }
        for r in &self.refinements {
            res.refinement_groups.push(NfGroup {
                refinements: vec![NfRefinement {
                    name: r.name,
                    value: r.value.canonical(code_by_id),
                }],
            });
        }
        // Stable lexicographical sort by concept code (matches JS localeCompare on ASCII SCTIDs)
        res.concepts
            .sort_by(|&a, &b| code_by_id[a as usize].cmp(&code_by_id[b as usize]));
        for g in &mut res.refinement_groups {
            g.refinements
                .sort_by(|a, b| code_by_id[a.name as usize].cmp(&code_by_id[b.name as usize]));
        }
        res.refinement_groups.sort_by(|a, b| {
            if a.refinements.is_empty() || b.refinements.is_empty() {
                a.refinements.len().cmp(&b.refinements.len())
            } else {
                code_by_id[a.refinements[0].name as usize]
                    .cmp(&code_by_id[b.refinements[0].name as usize])
            }
        });
        res
    }

    pub(super) fn render_minimal(&self, code_by_id: &[String], out: &mut String) {
        for (i, &c) in self.concepts.iter().enumerate() {
            if i > 0 {
                out.push('+');
            }
            out.push_str(&code_by_id[c as usize]);
        }
        if !self.refinements.is_empty() || !self.refinement_groups.is_empty() {
            out.push(':');
            for (i, r) in self.refinements.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                r.render_minimal(code_by_id, out);
            }
            for (j, g) in self.refinement_groups.iter().enumerate() {
                if j > 0 || !self.refinements.is_empty() {
                    out.push(',');
                }
                out.push('{');
                for (i, r) in g.refinements.iter().enumerate() {
                    if i > 0 {
                        out.push(',');
                    }
                    r.render_minimal(code_by_id, out);
                }
                out.push('}');
            }
        }
    }
}

impl NfRefinement {
    fn matches(&self, other: &NfRefinement) -> bool {
        self.name == other.name && self.value.matches(&other.value)
    }

    fn render_minimal(&self, code_by_id: &[String], out: &mut String) {
        out.push_str(&code_by_id[self.name as usize]);
        out.push('=');
        let bracket = self.value.needs_brackets();
        if bracket {
            out.push('(');
        }
        self.value.render_minimal(code_by_id, out);
        if bracket {
            out.push(')');
        }
    }
}

impl NfGroup {
    fn has_refinement(&self, r: &NfRefinement) -> bool {
        self.refinements.iter().any(|t| t.matches(r))
    }

    fn matches(&self, other: &NfGroup) -> bool {
        self.refinements.iter().all(|r| other.has_refinement(r))
            && other.refinements.iter().all(|r| self.has_refinement(r))
    }
}

#[derive(Clone)]
enum NfCacheEntry {
    Computing,
    Ready(NfExpr),
}

pub(super) struct NormalFormBuilder<'a> {
    code_by_id: &'a [String],
    is_primitive: &'a [bool],
    parents: Vec<Vec<u32>>,
    /// Active defining non-is-a `shape='link'` attributes per concept: `(attr_cid, target_cid, group_id)`
    defs: Vec<Vec<(u32, u32, i32)>>,
    /// Sorted unique active `is-a` ancestors per concept (for O(log k) subsumption).
    ancestors: Vec<Vec<u32>>,
    cache: HashMap<u32, NfCacheEntry>,
}

impl<'a> NormalFormBuilder<'a> {
    pub(super) fn new(
        db: &Connection,
        n: usize,
        is_a_pid: i64,
        prop_attr_cid: &HashMap<i64, u32>,
        code_by_id: &'a [String],
        is_primitive: &'a [bool],
    ) -> Result<Self> {
        let mut parents = vec![Vec::<u32>::new(); n + 1];
        let mut defs = vec![Vec::<(u32, u32, i32)>::new(); n + 1];

        // Read all active concept-to-concept links in exact `link` PK order:
        // (subject_id, property_id, group_id, target_id, active)
        {
            let mut stmt = db
                .prepare(
                    "SELECT subject_id, property_id, group_id, target_id FROM link \
                     WHERE active = 1 AND subject_id <= ?1 AND target_id <= ?1 \
                     ORDER BY subject_id, property_id, group_id, target_id",
                )
                .map_err(|e| e.to_string())?;
            let mut rows = stmt.query([n as i64]).map_err(|e| e.to_string())?;
            while let Some(r) = rows.next().map_err(|e| e.to_string())? {
                let s: u32 = r.get(0).map_err(|e| e.to_string())?;
                let p: i64 = r.get(1).map_err(|e| e.to_string())?;
                let g: i32 = r.get(2).map_err(|e| e.to_string())?;
                let t: u32 = r.get(3).map_err(|e| e.to_string())?;
                if p == is_a_pid {
                    parents[s as usize].push(t);
                } else if let Some(&attr_cid) = prop_attr_cid.get(&p) {
                    defs[s as usize].push((attr_cid, t, g));
                }
            }
        }

        // Compute transitive active `is-a` ancestors top-down (Kahn's topological sort from roots)
        let mut children = vec![Vec::<u32>::new(); n + 1];
        let mut indeg = vec![0usize; n + 1];
        for c in 1..=n {
            indeg[c] = parents[c].len();
            for &p in &parents[c] {
                children[p as usize].push(c as u32);
            }
        }
        let mut queue = VecDeque::new();
        for (c, &deg) in indeg.iter().enumerate().take(n + 1).skip(1) {
            if deg == 0 {
                queue.push_back(c as u32);
            }
        }
        let mut ancestors = vec![Vec::<u32>::new(); n + 1];
        while let Some(node) = queue.pop_front() {
            let ps = &parents[node as usize];
            if !ps.is_empty() {
                let mut anc = Vec::with_capacity(ps.len() * 8);
                for &p in ps {
                    anc.push(p);
                    anc.extend_from_slice(&ancestors[p as usize]);
                }
                anc.sort_unstable();
                anc.dedup();
                ancestors[node as usize] = anc;
            }
            for &kid in &children[node as usize] {
                indeg[kid as usize] -= 1;
                if indeg[kid as usize] == 0 {
                    queue.push_back(kid);
                }
            }
        }

        Ok(Self {
            code_by_id,
            is_primitive,
            parents,
            defs,
            ancestors,
            cache: HashMap::new(),
        })
    }

    #[inline]
    fn subsumes(&self, a: u32, b: u32) -> bool {
        a == b || self.ancestors[b as usize].binary_search(&a).is_ok()
    }

    fn create_defined_expression(
        &self,
        cid: u32,
        exp: &mut NfExpr,
        ancestor: bool,
        visited: &mut HashSet<u32>,
    ) {
        if self.is_primitive[cid as usize] {
            if !exp.has_concept(cid) {
                exp.concepts.push(cid);
            }
            return;
        }
        if !visited.insert(cid) {
            return;
        }
        for &p in &self.parents[cid as usize] {
            self.create_defined_expression(p, exp, true, visited);
        }
        if !ancestor {
            // Preserve insertion order of relationship group numbers (matches JS Map)
            let mut group_order: Vec<i32> = Vec::new();
            let mut groups: HashMap<i32, NfGroup> = HashMap::new();
            for &(rel_type, target, group) in &self.defs[cid as usize] {
                let r = NfRefinement {
                    name: rel_type,
                    value: NfExpr::single(target),
                };
                if group == 0 {
                    if !exp.has_refinement(&r) {
                        exp.refinements.push(r);
                    }
                } else {
                    groups
                        .entry(group)
                        .or_insert_with(|| {
                            group_order.push(group);
                            NfGroup {
                                refinements: Vec::new(),
                            }
                        })
                        .refinements
                        .push(r);
                }
            }
            for gk in group_order {
                let grp = groups.remove(&gk).unwrap();
                if !exp.has_refinement_group(&grp) {
                    exp.refinement_groups.push(grp);
                }
            }
        }
    }

    pub(super) fn create_normal_form(&mut self, cid: u32) -> Result<NfExpr> {
        if let Some(entry) = self.cache.get(&cid) {
            return Ok(match entry {
                NfCacheEntry::Computing => NfExpr::single(cid),
                NfCacheEntry::Ready(e) => e.clone(),
            });
        }
        self.cache.insert(cid, NfCacheEntry::Computing);
        let mut exp = NfExpr::default();
        let mut visited = HashSet::new();
        self.create_defined_expression(cid, &mut exp, false, &mut visited);
        if exp.concepts.is_empty() {
            // Matches JS where rendering empty concepts fails parser validation -> failed++
            self.cache.remove(&cid);
            return Err(format!("concept {cid} expanded to empty focus concepts"));
        }
        let norm = match self.normalise_expression(&exp, 0) {
            Ok(e) => e,
            Err(err) => {
                self.cache.remove(&cid);
                return Err(err);
            }
        };
        self.cache.insert(cid, NfCacheEntry::Ready(norm.clone()));
        Ok(norm)
    }

    fn normalise_expression(&mut self, exp: &NfExpr, depth: usize) -> Result<NfExpr> {
        if depth > MAX_NORMALISATION_DEPTH {
            return Err("normalisation depth exceeded".into());
        }
        let mut work = NfExpr::default();

        for &c in &exp.concepts {
            if self.is_primitive[c as usize] {
                work.concepts.push(c);
                self.add_defining_attributes(c, &mut work, depth)?;
            } else {
                let ex = self.create_normal_form(c)?;
                work.merge(ex);
            }
        }

        for r in &exp.refinements {
            let val = self.normalise_expression(&r.value, depth + 1)?;
            work.refinements.push(NfRefinement {
                name: r.name,
                value: val,
            });
        }

        for g in &exp.refinement_groups {
            let mut refs = Vec::with_capacity(g.refinements.len());
            for r in &g.refinements {
                let val = self.normalise_expression(&r.value, depth + 1)?;
                refs.push(NfRefinement {
                    name: r.name,
                    value: val,
                });
            }
            work.refinement_groups.push(NfGroup { refinements: refs });
        }

        let mut work2 = work.canonical(self.code_by_id);
        self.rationalise_expression(&mut work2, depth)?;
        Ok(work2.canonical(self.code_by_id))
    }

    fn add_defining_attributes(&mut self, cid: u32, work: &mut NfExpr, depth: usize) -> Result<()> {
        let rels = self.defs[cid as usize].clone();
        if rels.is_empty() {
            return Ok(());
        }
        let mut group_order: Vec<i32> = Vec::new();
        let mut groups: HashMap<i32, NfGroup> = HashMap::new();
        for (rel_type, target, group) in rels {
            let val = self.normalise_expression(&NfExpr::single(target), depth + 1)?;
            let r = NfRefinement {
                name: rel_type,
                value: val,
            };
            if group == 0 {
                if !work.has_refinement(&r) {
                    work.refinements.push(r);
                }
            } else {
                groups
                    .entry(group)
                    .or_insert_with(|| {
                        group_order.push(group);
                        NfGroup {
                            refinements: Vec::new(),
                        }
                    })
                    .refinements
                    .push(r);
            }
        }
        for gk in group_order {
            let grp = groups.remove(&gk).unwrap();
            if !work.has_refinement_group(&grp) {
                work.refinement_groups.push(grp);
            }
        }
        Ok(())
    }

    fn rationalise_expression(&mut self, exp: &mut NfExpr, depth: usize) -> Result<()> {
        let mut i = 0;
        while i < exp.concepts.len() {
            let mut j = i + 1;
            while j < exp.concepts.len() {
                let c1 = exp.concepts[i];
                let c2 = exp.concepts[j];
                if self.subsumes(c1, c2) {
                    exp.concepts[i] = c2;
                    exp.concepts.remove(j);
                } else if self.subsumes(c2, c1) {
                    exp.concepts.remove(j);
                } else {
                    j += 1;
                }
            }
            i += 1;
        }

        self.merge_refinements(&mut exp.refinements, depth)?;
        for g in &mut exp.refinement_groups {
            self.merge_refinements(&mut g.refinements, depth)?;
        }

        let mut i = 0;
        while i < exp.refinement_groups.len() {
            let mut j = i + 1;
            while j < exp.refinement_groups.len() {
                if self.merge_groups(&mut exp.refinement_groups, i, j, depth)? {
                    exp.refinement_groups.remove(j);
                } else {
                    j += 1;
                }
            }
            i += 1;
        }
        Ok(())
    }

    fn merge_refinements(&mut self, list: &mut Vec<NfRefinement>, depth: usize) -> Result<()> {
        let mut i = 0;
        while i < list.len() {
            let mut j = i + 1;
            while j < list.len() {
                if list[i].name == list[j].name {
                    let v1 = list[i].value.clone();
                    let v2 = list[j].value.clone();
                    if self.expression_subsumes(&v1, &v2, depth)? {
                        list[i].value = list.remove(j).value;
                    } else if self.expression_subsumes(&v2, &v1, depth)? {
                        list.remove(j);
                    } else {
                        j += 1;
                    }
                } else {
                    j += 1;
                }
            }
            i += 1;
        }
        Ok(())
    }

    fn merge_groups(
        &mut self,
        groups: &mut [NfGroup],
        i: usize,
        j: usize,
        depth: usize,
    ) -> Result<bool> {
        let mut matches: Vec<u32> = Vec::new();
        for r1 in &groups[i].refinements {
            if groups[j].refinements.iter().any(|r2| r2.name == r1.name) {
                matches.push(r1.name);
            }
        }
        if matches.is_empty() {
            return Ok(false);
        }
        let mut targets: Vec<bool> = Vec::with_capacity(matches.len());
        for &name_ref in &matches {
            let Some(v1) = groups[i]
                .refinements
                .iter()
                .find(|r| r.name == name_ref)
                .map(|r| r.value.clone())
            else {
                return Ok(false);
            };
            let Some(v2) = groups[j]
                .refinements
                .iter()
                .find(|r| r.name == name_ref)
                .map(|r| r.value.clone())
            else {
                return Ok(false);
            };
            if self.expression_subsumes(&v1, &v2, depth)? {
                targets.push(true);
            } else if self.expression_subsumes(&v2, &v1, depth)? {
                targets.push(false);
            } else {
                return Ok(false);
            }
        }
        for (k, &name_ref) in matches.iter().enumerate() {
            if targets[k] {
                let v2 = groups[j]
                    .refinements
                    .iter()
                    .find(|r| r.name == name_ref)
                    .unwrap()
                    .value
                    .clone();
                if let Some(r1) = groups[i]
                    .refinements
                    .iter_mut()
                    .find(|r| r.name == name_ref)
                {
                    r1.value = v2;
                }
            }
        }
        let extra: Vec<NfRefinement> = groups[j]
            .refinements
            .iter()
            .filter(|r2| !matches.contains(&r2.name))
            .cloned()
            .collect();
        groups[i].refinements.extend(extra);
        Ok(true)
    }

    fn expression_subsumes(&mut self, a: &NfExpr, b: &NfExpr, depth: usize) -> Result<bool> {
        if a.is_simple() && b.is_simple() {
            return Ok(self.subsumes(a.concepts[0], b.concepts[0]));
        }
        let e1 = self.normalise_expression(a, depth + 1)?;
        let e2 = self.normalise_expression(b, depth + 1)?;
        for &c in &e1.concepts {
            if !e2.concepts.iter().any(|&ct| self.subsumes(c, ct)) {
                return Ok(false);
            }
        }
        for r in &e1.refinement_groups {
            let mut ok = false;
            for rt in &e2.refinement_groups {
                if self.subsumes_group(r, rt, depth + 1)? {
                    ok = true;
                    break;
                }
            }
            if !ok {
                return Ok(false);
            }
        }
        Ok(true)
    }

    fn subsumes_group(&mut self, a: &NfGroup, b: &NfGroup, depth: usize) -> Result<bool> {
        for ref_a in &a.refinements {
            let Some(ref_b) = b.refinements.iter().find(|t| t.name == ref_a.name) else {
                return Ok(false);
            };
            if !self.expression_subsumes(&ref_a.value, &ref_b.value, depth)? {
                return Ok(false);
            }
        }
        Ok(true)
    }
}
