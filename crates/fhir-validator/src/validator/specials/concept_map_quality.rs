//! Checks of what a concept map claims: whether its mappings are consistent with each other, with the
//! hierarchies of the code systems, and with a map in the other direction.

use super::concept_map::{is_server_side_only, membership, Scope, System};
use crate::json::Node;
use crate::terminology::model::{versioned, versioned_url, CodeSystem, Coding, Content, Rule};
use crate::terminology::ValidationOptions;
use crate::validator::node::El;
use crate::validator::path::Path;
use crate::validator::report::Messages;
use crate::validator::{Failure, Result, Validator};
use crate::{hint, tree, warning};
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::sync::Arc;

const EQUIVALENT: &str = "equivalent";
const NARROWER: &str = "source-is-narrower-than-target";
const BROADER: &str = "source-is-broader-than-target";
const RELATED: &str = "related-to";
const UNRELATED: &str = "not-related-to";

struct Target {
    code: String,
    relationship: String,
    /// It depends on something, so that the simple rules do not apply.
    is_conditional: bool,
    path: Rc<Path>,
}

impl Target {
    fn is_equivalent(&self) -> bool {
        self.relationship == EQUIVALENT && !self.is_conditional
    }
}

struct Row {
    code: String,
    no_map: bool,
    path: Rc<Path>,
    targets: Vec<Target>,
}

/// The mappings of a group.
pub(super) struct Mappings {
    path: Rc<Path>,
    source: Option<System>,
    target: Option<System>,
    // JAVA-BUG(code-for-the-rest): right would be to check the code of `unmapped`, too.
    has_unmapped: bool,
    rows: Vec<Row>,
}

type Scopes<'a> = (Option<&'a Scope>, Option<&'a Scope>);

/// The current name for a relationship. Before R5 they described the target.
fn current(relationship: &str) -> Option<&'static str> {
    Some(match relationship {
        "equal" | "equivalent" => EQUIVALENT,
        "wider" | "subsumes" => NARROWER,
        "narrower" | "specializes" => BROADER,
        "relatedto" | "inexact" => RELATED,
        "disjoint" => UNRELATED,
        _ => return None,
    })
}

fn inverse(relationship: &str) -> &str {
    match relationship {
        NARROWER => BROADER,
        BROADER => NARROWER,
        r => r,
    }
}

/// Whether two relationships in opposite directions can both hold.
fn agree(forward: &str, back: &str) -> bool {
    if forward == RELATED || back == RELATED {
        return forward != UNRELATED && back != UNRELATED;
    }
    inverse(forward) == back
}

fn split(canonical: &str) -> (&str, Option<&str>) {
    canonical.split_once('|').map_or((canonical, None), |(u, v)| (u, Some(v)))
}

impl Mappings {
    pub(super) fn read(
        v: &Validator,
        group: &El,
        path: &Rc<Path>,
        source: Option<System>,
        target: Option<System>,
    ) -> Mappings {
        let is_r5 = v.is_r5_plus();
        let mut rows = Vec::new();
        for (i, e) in group.children_named("element").iter().enumerate() {
            let Some(code) = e.text("code") else { continue };
            let path = v.step(path, e, Some(i));
            let mut no_map = e.text("noMap").as_deref() == Some("true");
            let mut targets = Vec::new();
            for (i, t) in e.children_named("target").iter().enumerate() {
                let given = t.text(if is_r5 { "relationship" } else { "equivalence" });
                let code = t.text("code");
                if !is_r5 && given.as_deref() == Some("unmatched") && code.is_none() {
                    no_map = true;
                    continue;
                }
                let relationship = match is_r5 {
                    true => given,
                    false => given.as_deref().and_then(current).map(str::to_string),
                };
                let (Some(code), Some(relationship)) = (code, relationship) else { continue };
                let is_conditional = t.has_child("dependsOn") || t.has_child("product");
                targets.push(Target { code, relationship, is_conditional, path: v.step(&path, t, Some(i)) });
            }
            rows.push(Row { code, no_map, path, targets });
        }
        Mappings { path: path.clone(), source, target, has_unmapped: group.has_child("unmapped"), rows }
    }

    /// The code systems of both sides.
    fn systems(&self) -> Option<(&System, &System)> {
        Some((self.source.as_ref()?, self.target.as_ref()?))
    }

    /// The first source code that is equivalent to each target code.
    fn equivalent_sources(&self) -> HashMap<&str, &str> {
        let mut found = HashMap::new();
        for row in &self.rows {
            for t in row.targets.iter().filter(|t| t.is_equivalent()) {
                found.entry(t.code.as_str()).or_insert(row.code.as_str());
            }
        }
        found
    }

    /// Whether a group of another map goes the other way. If only versions tell the direction, both
    /// have to state them.
    fn is_reversed_by(&self, source: &System, target: &System, group: &Node) -> bool {
        let strict = source.url == target.url && versions_differ(source, target);
        let is = |system: &System, name: &str| {
            let Some((url, version)) = group.str_at(name).map(split) else { return false };
            url == system.url
                && match (system.version.as_deref(), version) {
                    (Some(a), Some(b)) => a == b,
                    _ => !strict,
                }
        };
        is(target, "source") && is(source, "target")
    }
}

fn versions_differ(a: &System, b: &System) -> bool {
    a.version.is_some() && b.version.is_some() && a.version != b.version
}

/// Whether the scope of another map is this one.
fn is_same_scope(scope: Option<&Scope>, map: &Node, name: &str) -> bool {
    let other = tree::choice(map, name).and_then(|c| c.text());
    match (scope, other.map(split)) {
        (None, other) => other.is_none(),
        (Some(_), None) => false,
        (Some(s), Some((url, version))) => {
            s.url == url && (version.is_none() || s.version.is_none() || s.version.as_deref() == version)
        }
    }
}

/// Something that has to hold in the hierarchy of a code system.
struct Claim<'a> {
    system: &'a System,
    is_local: bool,
    parent: &'a str,
    child: &'a str,
    path: &'a Rc<Path>,
    id: &'static str,
    /// The two equivalent codes, the other one, and the relationship.
    codes: [&'a str; 4],
}

impl Validator {
    pub(super) fn check_mapping_quality(
        &self,
        m: &mut Messages,
        el: &El,
        path: &Rc<Path>,
        options: &ValidationOptions,
        all: &[Mappings],
        scopes: Scopes,
    ) -> Result<()> {
        all.iter().for_each(|g| check_equivalents(m, g));
        self.check_hierarchies(m, path, options, all)?;
        self.check_coverage(m, options, all, scopes.0)?;
        let url = el.text("url");
        for g in all {
            let Some((source, target)) = g.systems() else { continue };
            if check_direction(m, g, source, target, scopes) {
                self.check_reverse(m, g, source, target, url.as_deref(), scopes);
            }
        }
        Ok(())
    }

    /// The code system, if its content is at hand.
    fn local_system(&self, system: &System) -> Option<Arc<CodeSystem>> {
        let found = system.defined.clone().or_else(|| {
            self.terminology.fetch_code_system(&system.url, Rule::Default, system.version.as_deref(), None)
        });
        found.filter(|cs| !is_server_side_only(cs) && cs.content != Some(Content::NotPresent))
    }

    /// If two codes are equivalent, a code that is broader or narrower than one is so for the other.
    fn check_hierarchies(
        &self,
        m: &mut Messages,
        path: &Rc<Path>,
        options: &ValidationOptions,
        all: &[Mappings],
    ) -> Result<()> {
        // A hierarchy that is not said to be of some other kind is taken to be one of meaning.
        let has_subsumption = |system: &System| {
            let cs = self.local_system(system);
            let meaning = cs.as_ref().and_then(|cs| cs.hierarchy_meaning.as_deref());
            (matches!(meaning, None | Some("is-a")), cs.is_some())
        };
        let mut claims = Vec::new();
        for g in all {
            let source = g.source.as_ref().map(|s| (s, has_subsumption(s))).filter(|(_, (has, _))| *has);
            let target = g.target.as_ref().map(|s| (s, has_subsumption(s))).filter(|(_, (has, _))| *has);
            let equivalent = g.equivalent_sources();
            for row in &g.rows {
                let first = row.targets.iter().find(|t| t.is_equivalent()).map(|t| t.code.as_str());
                for t in row.targets.iter().filter(|t| !t.is_conditional) {
                    let is_narrower = t.relationship == NARROWER;
                    if !is_narrower && t.relationship != BROADER {
                        continue;
                    }
                    let (code, path, relationship) = (row.code.as_str(), &t.path, t.relationship.as_str());
                    let other = equivalent.get(t.code.as_str()).copied().filter(|a| *a != code);
                    if let (Some((system, (_, is_local))), Some(other)) = (source, other) {
                        let (parent, child) = if is_narrower { (other, code) } else { (code, other) };
                        let id = "CONCEPTMAP_QUALITY_SOURCE_SUBSUMPTION";
                        let codes = [other, &t.code, code, relationship];
                        claims.push(Claim { system, is_local, parent, child, path, id, codes });
                    }
                    let other = first.filter(|b| *b != t.code);
                    if let (Some((system, (_, is_local))), Some(other)) = (target, other) {
                        let (parent, child) =
                            if is_narrower { (t.code.as_str(), other) } else { (other, t.code.as_str()) };
                        let id = "CONCEPTMAP_QUALITY_TARGET_SUBSUMPTION";
                        let codes = [code, other, &t.code, relationship];
                        claims.push(Claim { system, is_local, parent, child, path, id, codes });
                    }
                }
            }
        }
        if claims.is_empty() || self.settings.no_terminology_checks {
            return Ok(());
        }
        let limit = self.settings.code_system_limit;
        if limit > 0 && claims.len() > limit {
            hint!(m, "informational", path, false, "CONCEPTMAP_QUALITY_TOO_MANY_CHECKS", claims.len(), limit);
            return Ok(());
        }
        // What cannot be told here cannot be told by a server either.
        let mut local = options.copy();
        local.use_server = false;
        let mut known: HashMap<(String, &str, &str), Option<bool>> = HashMap::new();
        for c in &claims {
            let version = c.system.version.as_deref();
            let key = (versioned(&c.system.url, version), c.parent, c.child);
            let holds = match known.get(&key) {
                Some(h) => *h,
                None => {
                    let options = if c.is_local { &local } else { options };
                    let (parent, child): (Coding, Coding) = (c.system.coding(c.parent), c.system.coding(c.child));
                    let holds = self.terminology.subsumes(options, &parent, &child)?;
                    known.insert(key, holds);
                    holds
                }
            };
            let [a, b, other, relationship] = c.codes;
            let (fine, id) = (holds != Some(false), c.id);
            warning!(m, "business-rule", c.path, fine, id, a, b, other, relationship, c.parent, c.child);
        }
        Ok(())
    }

    /// Looks for codes in the scope of the map that it does not mention.
    fn check_coverage(
        &self,
        m: &mut Messages,
        options: &ValidationOptions,
        all: &[Mappings],
        scope: Option<&Scope>,
    ) -> Result<()> {
        let Some(vs) = scope.and_then(|s| s.set.as_ref()) else { return Ok(()) };
        if self.settings.no_terminology_checks {
            return Ok(());
        }
        let source = |g: &Mappings| {
            let cs = g.source.as_ref()?.defined.clone()?;
            (cs.content == Some(Content::Complete)).then_some(cs)
        };
        let groups: Vec<(&Mappings, Arc<CodeSystem>)> = all.iter().filter_map(|g| Some((g, source(g)?))).collect();
        let options = membership(options);
        let limit = self.settings.code_system_limit;
        let mut done = HashSet::new();
        for (g, cs) in &groups {
            let url = cs.versioned_url();
            if !done.insert(url.clone()) {
                continue;
            }
            let same = || groups.iter().filter(|(_, other)| other.versioned_url() == url).map(|(g, _)| *g);
            if same().any(|g| g.has_unmapped) || (limit > 0 && cs.concepts.len() > limit) {
                continue;
            }
            let covered: HashSet<&str> = same().flat_map(|g| &g.rows).map(|r| r.code.as_str()).collect();
            let Some(system) = &g.source else { continue };
            for c in cs.concepts.iter() {
                if c.code.as_deref().is_some_and(|c| covered.contains(c)) {
                    continue; // before its properties are looked up, which can fail
                }
                if cs.is_abstract(c).map_err(Failure::Exception)? || cs.is_inactive(c).map_err(Failure::Exception)? {
                    continue;
                }
                let Some(code) = c.code.as_deref() else { continue };
                let a = self.terminology.validate_code(&options, &system.coding(code), Some(vs))?;
                let id = "CONCEPTMAP_QUALITY_SCOPE_UNMAPPED";
                hint!(m, "informational", &g.path, !a.is_ok(), id, code, vs.versioned_url());
            }
        }
        Ok(())
    }

    /// Compares the mappings with those of a map in the other direction, if there is one.
    fn check_reverse(
        &self,
        m: &mut Messages,
        g: &Mappings,
        source: &System,
        target: &System,
        url: Option<&str>,
        scopes: Scopes,
    ) {
        let is_reverse = |n: &Node| {
            (url.is_none() || n.str_at("url") != url)
                && n.list("group").iter().any(|x| g.is_reversed_by(source, target, x))
                && is_same_scope(scopes.0, n, "targetScope")
                && is_same_scope(scopes.1, n, "sourceScope")
        };
        let maps: Vec<Arc<Node>> =
            self.context.resources("ConceptMap").map(|r| r.node).filter(|n| is_reverse(n)).collect();
        let name = |n: &Arc<Node>| versioned_url(n);
        let [reverse] = maps.as_slice() else {
            let names = maps.iter().map(name).collect::<Vec<_>>().join(", ");
            hint!(m, "informational", &g.path, maps.is_empty(), "CONCEPTMAP_QUALITY_REVERSE_MULTIPLE", names);
            return;
        };
        let reverse_url = name(reverse);
        // Their source, their target and the relationship.
        let mut entries: Vec<(Option<&str>, &str, &str)> = Vec::new();
        let mut no_maps = HashSet::new();
        for group in reverse.list("group").iter().filter(|x| g.is_reversed_by(source, target, x)) {
            for e in group.list("element") {
                if !tree::has(e, "code") {
                    continue;
                }
                // One that is there without a value takes part as `null`.
                let code = e.str_at("code");
                if e.get("noMap").and_then(Node::as_bool) == Some(true) {
                    no_maps.extend(code);
                }
                for t in e.list("target") {
                    let is_conditional = !t.list("dependsOn").is_empty() || !t.list("product").is_empty();
                    if let (Some(to), Some(r), false) = (t.str_at("code"), t.str_at("relationship"), is_conditional) {
                        entries.push((code, to, r));
                    }
                }
            }
        }
        let mut by_target: HashMap<&str, Vec<(Option<&str>, &str)>> = HashMap::new();
        for (from, to, r) in &entries {
            by_target.entry(to).or_default().push((*from, r));
        }
        let kind = "business-rule";
        for row in &g.rows {
            let back = by_target.get(row.code.as_str()).map_or(&[][..], |v| v);
            for (from, r) in back.iter().filter(|(_, r)| row.no_map && matches!(*r, EQUIVALENT | BROADER)) {
                let id = "CONCEPTMAP_QUALITY_NOMAP_REVERSE";
                warning!(m, kind, &row.path, false, id, &row.code, &reverse_url, *from, *r, inverse(r));
            }
            for t in row.targets.iter().filter(|t| !t.is_conditional) {
                let (code, to, r) = (&row.code, &t.code, t.relationship.as_str());
                let back = back.iter().filter(|(from, _)| *from == Some(to)).map(|(_, r)| *r);
                let back: Vec<&str> = back.collect();
                let id = "CONCEPTMAP_QUALITY_REVERSE_INCONSISTENT";
                for theirs in &back {
                    let fine = agree(r, theirs);
                    warning!(m, kind, &t.path, fine, id, code, to, r, inverse(r), &reverse_url, *theirs);
                }
                if !back.is_empty() {
                    continue;
                }
                if no_maps.contains(to.as_str()) && matches!(r, EQUIVALENT | BROADER) {
                    warning!(m, kind, &t.path, false, id, code, to, r, inverse(r), &reverse_url, "noMap");
                } else {
                    let id = "CONCEPTMAP_QUALITY_REVERSE_MISSING";
                    hint!(m, "informational", &t.path, r != EQUIVALENT, id, code, to, r, &reverse_url);
                }
            }
        }
    }
}

/// Finds codes that are equivalent to more than one other.
fn check_equivalents(m: &mut Messages, g: &Mappings) {
    let sources = g.equivalent_sources();
    for row in &g.rows {
        let mut first: Option<&str> = None;
        for t in row.targets.iter().filter(|t| t.is_equivalent()) {
            let other = *first.get_or_insert(&t.code);
            let id = "CONCEPTMAP_QUALITY_EQUIVALENT_TARGETS";
            warning!(m, "business-rule", &t.path, other == t.code, id, &row.code, other, &t.code);
            let other = sources.get(t.code.as_str()).copied().unwrap_or(&row.code);
            let id = "CONCEPTMAP_QUALITY_EQUIVALENT_SOURCES";
            warning!(m, "business-rule", &t.path, other == row.code, id, other, &row.code, &t.code);
        }
    }
}

/// A map from a code system to itself has to say which way it goes, by versions or scopes.
fn check_direction(m: &mut Messages, g: &Mappings, source: &System, target: &System, scopes: Scopes) -> bool {
    if source.url != target.url {
        return true;
    }
    let differ = |(a, b): (&Scope, &Scope)| (&a.url, &a.version) != (&b.url, &b.version);
    let has_direction = versions_differ(source, target) || scopes.0.zip(scopes.1).is_some_and(differ);
    let id = "CONCEPTMAP_QUALITY_SAME_SYSTEM_UNDIRECTED";
    warning!(m, "business-rule", &g.path, has_direction, id, &source.url)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn relationships_have_opposites() {
        assert_eq!((current("wider"), current("unmatched")), (Some(NARROWER), None));
        assert!(agree(NARROWER, BROADER) && agree(EQUIVALENT, EQUIVALENT) && agree(RELATED, BROADER));
        assert!(!agree(NARROWER, NARROWER) && !agree(RELATED, UNRELATED) && agree(UNRELATED, UNRELATED));
    }
}
