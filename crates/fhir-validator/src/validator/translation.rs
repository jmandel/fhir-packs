//! Checking that the codings of a concept agree, according to the concept maps at hand.

use super::path::Path;
use super::report::Messages;
use super::{Result, Validator};
use crate::json::Node;
use crate::terminology::model::{versioned_url, CodeableConcept, Coding, Contains, Rule};
use crate::terminology::ExpansionOptions;
use crate::{hint_plural, version, warning_plural};
use std::collections::{BTreeSet, HashMap};
use std::rc::Rc;
use std::sync::Arc;

/// A group of a concept map.
pub struct Group {
    map: Arc<Node>,
    /// The map's URL and version.
    url: String,
    index: usize,
}

impl Group {
    fn node(&self) -> &Node {
        &self.map.list("group")[self.index]
    }

    fn end(&self, name: &str) -> &str {
        self.node().str_at(name).unwrap_or_default()
    }
}

/// What the maps say, by the system they map from.
pub type Groups = HashMap<String, Vec<Group>>;

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Denied,
    NoMap,
    Other,
}

impl Kind {
    fn message(self) -> &'static str {
        match self {
            Kind::Denied => "TRANSLATION_WARNING_DENIED",
            Kind::NoMap => "TRANSLATION_WARNING_NOMAP",
            Kind::Other => "TRANSLATION_WARNING_OTHER",
        }
    }
}

#[derive(PartialEq)]
struct Finding {
    kind: Kind,
    source: String,
    others: Vec<String>,
    detail: String,
}

struct Target {
    code: String,
    is_related: bool,
}

fn unversioned(canonical: &str) -> &str {
    canonical.split('|').next().unwrap_or(canonical)
}

fn is_whole(c: &Coding) -> bool {
    let has = |v: &Option<String>| v.as_ref().is_some_and(|v| !v.is_empty());
    has(&c.system) && has(&c.code)
}

fn matches(c: &Coding, canonical: &str) -> bool {
    let system = c.system.as_deref().unwrap_or_default();
    match canonical.split_once('|') {
        _ if canonical == system => true,
        Some((s, v)) => s == system && c.version.as_deref().is_some_and(|own| version::matches_general(v, own)),
        None => false,
    }
}

fn describe(c: &Coding) -> String {
    let system = c.system.as_deref().unwrap_or_default();
    let version = c.version.as_ref().map(|v| format!("|{v}")).unwrap_or_default();
    format!("{system}{version}#{}", c.code.as_deref().unwrap_or_default())
}

/// Whether a text has a token that is not part of a longer one.
fn names(text: &str, token: &str) -> bool {
    let continues = |i: usize| {
        let b = text.as_bytes();
        let next = b.get(i + 1);
        match b[i] {
            c if c.is_ascii_alphanumeric() || b"-_|#/%".contains(&c) => true,
            b'.' | b':' => next.is_some_and(|c| c.is_ascii_alphanumeric() || *c == b'/'),
            _ => false,
        }
    };
    text.match_indices(token).any(|(i, _)| {
        let end = i + token.len();
        (i == 0 || !continues(i - 1)) && (end == text.len() || !continues(end))
    })
}

impl Validator {
    pub(super) fn check_translations(&self, m: &mut Messages, path: &Rc<Path>, concept: &CodeableConcept) -> Result<()> {
        let _apart = m.apart(true);
        if concept.codings.len() < 2 {
            return Ok(());
        }
        let groups = self.map_groups();
        let mut findings: Vec<(Finding, BTreeSet<String>)> = Vec::new();
        for (i, source) in concept.codings.iter().enumerate().filter(|(_, c)| is_whole(c)) {
            let system = source.system.as_deref().unwrap_or_default();
            for group in groups.get(system).into_iter().flatten().filter(|g| matches(source, g.end("source"))) {
                let others = concept.codings.iter().enumerate().filter(|(j, c)| *j != i && is_whole(c));
                let fitting = others.map(|(_, c)| c).filter(|c| matches(c, group.end("target")));
                let candidates: Vec<&Coding> = fitting.collect();
                if !candidates.is_empty() {
                    for finding in self.compare_with_map(source, &candidates, group)? {
                        match findings.iter_mut().find(|(f, _)| *f == finding) {
                            Some((_, maps)) => maps.insert(group.url.clone()),
                            None => {
                                findings.push((finding, BTreeSet::from([group.url.clone()])));
                                true
                            }
                        };
                    }
                }
            }
        }
        for (f, mut maps) in findings {
            maps.retain(|url| !already_said(m, &path.literal(), &f, url));
            if maps.is_empty() {
                continue;
            }
            let (count, id) = (maps.len(), f.kind.message());
            let maps = maps.into_iter().collect::<Vec<_>>().join(", ");
            let other = f.others.join(", ");
            if f.kind == Kind::Other {
                hint_plural!(m, "business-rule", path, false, count, id, f.source, other, maps, f.detail);
            } else {
                warning_plural!(m, "business-rule", path, false, count, id, f.source, other, maps, f.detail);
            }
        }
        Ok(())
    }

    fn map_groups(&self) -> Rc<Groups> {
        if let Some(groups) = &self.state.borrow().map_groups {
            return groups.clone();
        }
        let mut groups = Groups::new();
        for r in self.context.resources("ConceptMap") {
            let url = versioned_url(&r.node);
            for (index, g) in r.node.list("group").iter().enumerate() {
                if let (Some(source), Some(_)) = (g.str_at("source"), g.str_at("target")) {
                    let group = Group { map: r.node.clone(), url: url.clone(), index };
                    groups.entry(unversioned(source).to_string()).or_default().push(group);
                }
            }
        }
        let groups = Rc::new(groups);
        self.keep(|state| state.map_groups = Some(groups.clone()));
        groups
    }

    fn compare_with_map(&self, source: &Coding, candidates: &[&Coding], group: &Group) -> Result<Vec<Finding>> {
        let code = source.code.as_deref().unwrap_or_default();
        let mut no_map = false;
        let mut targets = Vec::new();
        let elements = self.elements_for(group, code)?;
        for e in &elements {
            no_map |= e.get("noMap").and_then(Node::as_bool) == Some(true);
            for t in e.list("target") {
                self.add_targets(&mut targets, group, t)?;
            }
        }
        if let Some(unmapped) = group.node().get("unmapped").filter(|_| elements.is_empty()) {
            match unmapped.str_at("mode") {
                Some("use-source-code") => {
                    targets.push(Target { code: code.to_string(), is_related: is_related(unmapped) })
                }
                Some("fixed") => self.add_targets(&mut targets, group, unmapped)?,
                _ => {}
            }
        }
        let says = |c: &Coding, related: bool| {
            targets.iter().any(|t| t.is_related == related && Some(&t.code) == c.code.as_ref())
        };
        let finding = |kind, others: Vec<String>, detail: &str| Finding {
            kind,
            source: describe(source),
            others,
            detail: detail.to_string(),
        };
        let mut found = Vec::new();
        for c in candidates.iter().filter(|c| says(c, false) && !says(c, true)) {
            found.push(finding(Kind::Denied, vec![describe(c)], ""));
        }
        if candidates.iter().any(|c| says(c, true)) {
            return Ok(found);
        }
        let mut mapped: Vec<&str> = targets.iter().filter(|t| t.is_related).map(|t| t.code.as_str()).collect();
        if no_map {
            let others = candidates.iter().map(|c| describe(c)).collect();
            found.push(finding(Kind::NoMap, others, group.end("target")));
        } else if !mapped.is_empty() {
            mapped.sort();
            mapped.dedup();
            for c in candidates.iter().filter(|c| !says(c, false)) {
                found.push(finding(Kind::Other, vec![describe(c)], &mapped.join(", ")));
            }
        }
        Ok(found)
    }

    /// What a group says about a code, directly or through a value set.
    fn elements_for<'g>(&self, group: &'g Group, code: &str) -> Result<Vec<&'g Node>> {
        let mut found = Vec::new();
        for e in group.node().list("element") {
            let matches = match (e.str_at("code"), e.str_at("valueSet")) {
                (Some(c), _) => c == code,
                (None, Some(vs)) => self.codes_of(vs, group.end("source"))?.iter().any(|c| c == code),
                _ => false,
            };
            if matches {
                found.push(e);
            }
        }
        Ok(found)
    }

    fn add_targets(&self, targets: &mut Vec<Target>, group: &Group, target: &Node) -> Result<()> {
        let is_related = is_related(target);
        if let Some(code) = target.str_at("code") {
            targets.push(Target { code: code.to_string(), is_related });
        } else if let Some(vs) = target.str_at("valueSet") {
            let codes = self.codes_of(vs, group.end("target"))?;
            targets.extend(codes.into_iter().map(|code| Target { code, is_related }));
        }
        Ok(())
    }

    /// The codes of a value set that are from a system.
    fn codes_of(&self, value_set: &str, system: &str) -> Result<Vec<String>> {
        let options = ExpansionOptions {
            cache_ok: true,
            hierarchical: false,
            max_count: 1000,
            incomplete_ok: false,
            language: None,
        };
        let expanded = match self.terminology.find_value_set(value_set, Rule::Default, None)? {
            Some(vs) => self.terminology.expand(&options, &vs)?,
            None => self.terminology.expand_url(&options, value_set)?,
        };
        let mut codes = Vec::new();
        if let Some(vs) = expanded.value_set.as_ref().filter(|_| expanded.is_ok()) {
            let list = vs.expansion.as_ref().map_or(&[][..], |e| &e.contains);
            add_codes(&mut codes, list, unversioned(system));
        }
        Ok(codes)
    }
}

fn add_codes(codes: &mut Vec<String>, list: &[Contains], system: &str) {
    for c in list {
        if c.system.as_deref().is_none_or(|s| s == system) {
            codes.extend(c.code.clone());
        }
        add_codes(codes, &c.contains, system);
    }
}

fn is_related(target: &Node) -> bool {
    target.str_at("relationship") != Some("not-related-to")
}

/// Whether the terminology server has reported the same.
fn already_said(m: &Messages, location: &str, f: &Finding, url: &str) -> bool {
    m.list.iter().any(|x| {
        x.terminology
            && x.message_id.as_deref().is_some_and(|id| id.starts_with(f.kind.message()))
            && x.location.as_deref() == Some(location)
            && [&f.source, url].iter().all(|t| names(&x.text, t))
            && f.others.iter().all(|o| names(&x.text, o))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tokens_are_whole() {
        assert!(names("maps http://a.org#1 to b", "http://a.org#1") && names("is x#1.", "x#1"));
        assert!(!names("is x#1.2", "x#1") && !names("is x#12", "x#1") && !names("is ax#1", "x#1"));
    }
}
