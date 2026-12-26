//! `MappingAssistant`: mappings in a profile and its base may use one identity for different things,
//! or different identities for one.

use crate::characters::JavaText;
use super::element::{raw_text, text, El};
use crate::definitions::StructureDefinition;
use crate::json::Node;
use crate::tree;
use crate::version;
use std::collections::HashMap;

/// What Java says when it trims a map that has an id or extensions, and no value.
pub(super) const NO_MAP: &str = "Cannot invoke \"String.trim()\" because the return value of \"org.hl7.fhir.model.core.ElementDefinition$ElementDefinitionMappingComponent.getMap()\" is null";

const SUPPRESS: &str = "http://hl7.org/fhir/StructureDefinition/elementdefinition-suppress";

pub struct Mappings {
    /// Declarations, those of the profile first, and whether to keep them if unused.
    declared: Vec<(Node, bool)>,
    /// Identities in the base that have another name in the profile, or none.
    renames: HashMap<String, Option<String>>,
    /// Maps with one identity are joined, not listed separately.
    join: bool,
    /// Identities of those that profiles derived from this one will keep if unused.
    pub lasting: Vec<String>,
}

fn is_suppressed(node: &Node) -> bool {
    tree::is_flagged(node, &[SUPPRESS])
}

/// Whether two declarations have the same text here; nothing if one has none. Java asks the first for its value although it
/// may have only an extension.
fn compare(own: &Node, other: &Node, name: &str) -> Result<Option<bool>, String> {
    if !tree::has(own, name) || !tree::has(other, name) {
        return Ok(None);
    }
    let Some(value) = text(own, name) else {
        let getter = format!("get{}{}", name[..1].to_uppercase(), &name[1..]);
        let of = format!("org.hl7.fhir.model.core.StructureDefinition$StructureDefinitionMappingComponent.{getter}()");
        return Err(format!("Cannot invoke \"String.equals(Object)\" because the return value of \"{of}\" is null"));
    };
    Ok(Some(Some(value) == text(other, name)))
}

/// Whether a declaration of the profile and one of its base are for the same mapping.
fn is_match(own: &Node, other: &Node) -> Result<bool, String> {
    if compare(own, other, "uri")? == Some(true) {
        return Ok(true);
    }
    Ok(compare(own, other, "identity")? == Some(true) && compare(own, other, "name")? != Some(false))
}

impl Mappings {
    pub fn new(
        base: &StructureDefinition,
        derived: &StructureDefinition,
        fhir_version: &str,
    ) -> Result<Mappings, String> {
        let own = derived.source.list("mapping");
        let mut declared: Vec<(Node, bool)> =
            own.iter().map(|m| (m.clone(), !is_suppressed(m))).collect();
        let mut renames = HashMap::new();
        for m in base.source.list("mapping") {
            crate::budget::look();
            let identity = text(m, "identity");
            let mut found = None;
            for (i, (md, _)) in declared[..own.len()].iter().enumerate() {
                crate::budget::look();
                if is_match(md, m)? {
                    found = Some(i);
                    break;
                }
            }
            if let Some(i) = found {
                let md = &mut declared[i].0;
                for name in ["name", "uri", "comment"] {
                    if !tree::has(md, name) {
                        tree::copy_element(m, md, name);
                    }
                }
                let to = text(md, "identity");
                if compare(m, md, "identity")? != Some(true) {
                    if let Some(from) = identity {
                        renames.insert(from, to);
                    }
                }
                continue;
            }
            let taken = |n: &str| declared.iter().any(|(d, _)| d.str_at("identity") == Some(n));
            let mut copy = m.clone();
            let identity_of_base = identity.clone();
            if let Some(identity) = identity.filter(|n| taken(n)) {
                let free = (1..).map(|n| format!("{identity}{n}")).find(|n| !taken(n));
                let free = free.expect("some number is free");
                tree::set_text(&mut copy, "identity", &free);
                renames.insert(identity, Some(free));
            }
            let lasting = base.generated.as_ref().is_some_and(|g| {
                identity_of_base.as_ref().is_some_and(|n| g.lasting_mappings.contains(n))
            });
            declared.push((copy, lasting));
        }
        let release = version::maj_min(fhir_version).unwrap_or_default();
        let join = release.starts_with("5.") || release.starts_with("6.");
        Ok(Mappings { declared, renames, join, lasting: Vec::new() })
    }

    fn declaration(&self, identity: &str) -> Option<usize> {
        self.declared.iter().position(|(d, _)| d.str_at("identity") == Some(identity))
    }

    /// Leaves the declarations that are used, that the profile makes itself, or that its base does if
    /// that was generated here too.
    pub fn update(&mut self, source: &mut Node, elements: &[El]) {
        self.lasting = self
            .declared
            .iter()
            .filter(|(_, keep)| *keep)
            .filter_map(|(d, _)| text(d, "identity"))
            .collect();
        for ed in elements {
            crate::budget::look();
            for m in ed.node().list("mapping") {
                if let Some(i) = m.str_at("identity").and_then(|n| self.declaration(n)) {
                    self.declared[i].1 = true;
                }
            }
        }
        let kept: Vec<Node> =
            self.declared.iter().filter(|(_, keep)| *keep).map(|(d, _)| d.clone()).collect();
        tree::remove(source, "mapping");
        if !kept.is_empty() {
            tree::set(source, "mapping", tree::array(kept));
        }
    }

    /// Combines the mappings that a differential states with those inherited.
    pub fn merge(&self, stated: &Node, inherited: &mut Node) -> Result<(), String> {
        let stated = stated.list("mapping");
        let mut merged = Vec::new();
        self.add(&mut merged, stated, true)?;
        let suppressed: Vec<&Node> = stated.iter().filter(|m| is_suppressed(m)).collect();
        let old = inherited.list("mapping");
        let old: Vec<Node> = old.iter().filter_map(|m| self.unsuppressed(m, &suppressed)).collect();
        self.add(&mut merged, &old, false)?;
        tree::remove(inherited, "mapping");
        if !merged.is_empty() {
            tree::set(inherited, "mapping", tree::array(merged));
        }
        // Java trims the maps of the differential, and fails on one that has an extension and no value.
        if stated.iter().any(|m| raw_text(m, "map").is_none() && tree::extra(m, "map").is_some()) {
            return Err(NO_MAP.into());
        }
        Ok(())
    }

    fn new_name(&self, identity: Option<String>) -> Option<String> {
        identity.and_then(|n| self.renames.get(&n).cloned().unwrap_or(Some(n)))
    }

    fn unsuppressed(&self, mapping: &Node, suppressed: &[&Node]) -> Option<Node> {
        crate::budget::look();
        let mut result = mapping.clone();
        for s in suppressed {
            let own = text(&result, "identity");
            let known = self.new_name(own);
            let (Some(map), Some(remove)) = (raw_text(&result, "map"), raw_text(s, "map")) else { continue };
            if text(s, "identity") != known {
                continue;
            }
            let remove = remove.java_trim();
            if map.java_trim() == remove {
                return None;
            }
            let parts = split(&map);
            if parts.len() > 1 && parts.iter().any(|p| p == remove) {
                let left: Vec<String> = parts.into_iter().filter(|p| p != remove).collect();
                tree::set_text(&mut result, "map", &left.join(","));
            }
        }
        Some(result)
    }

    fn add(&self, merged: &mut Vec<Node>, items: &[Node], rename: bool) -> Result<(), String> {
        'items: for item in items {
            crate::budget::look();
            let identity = text(item, "identity");
            let declared = identity.as_ref().and_then(|n| self.declaration(n));
            if is_suppressed(item) || declared.is_some_and(|i| is_suppressed(&self.declared[i].0)) {
                continue;
            }
            let identity = if rename { self.new_name(identity) } else { identity };
            for known in merged.iter_mut() {
                if self.covers(known, identity.as_deref(), item)? {
                    continue 'items;
                }
            }
            let mut item = item.clone();
            match identity {
                Some(identity) => tree::set_text(&mut item, "identity", &identity),
                None => ["identity", "_identity"].iter().for_each(|n| drop(tree::remove(&mut item, n))),
            }
            merged.push(item);
        }
        Ok(())
    }

    /// Whether `known` has this mapping, after adding to it if maps are joined.
    fn covers(&self, known: &mut Node, identity: Option<&str>, item: &Node) -> Result<bool, String> {
        if known.str_at("identity") != identity {
            return Ok(false);
        }
        let (old, new) = (raw_text(known, "map"), raw_text(item, "map"));
        if old == new {
            return Ok(true);
        }
        if !self.join {
            return Ok(false);
        }
        let fail = |call: &str, name: &str| format!("Cannot invoke \"String.{call}\" because \"{name}\" is null");
        let old = old.ok_or_else(|| fail("split(String)", "src"))?;
        let new = new.ok_or_else(|| fail("getBytes(java.nio.charset.Charset)", "text"))?;
        if !old.split(',').any(|p| p == new) {
            let mut parts = split(&old);
            // Repetitions within the new map stay.
            let added = split(&new).into_iter().filter(|p| !parts.contains(p)).collect::<Vec<_>>();
            parts.extend(added);
            tree::set_text(known, "map", &parts.join(","));
        }
        Ok(true)
    }
}

/// The cells of the first line of comma-separated text.
fn split(text: &str) -> Vec<String> {
    let mut cells = Vec::new();
    let mut cell = String::new();
    let mut quoted = false;
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '"' if chars.peek() == Some(&'"') => {
                cell.push('"');
                chars.next();
            }
            '"' => quoted = !quoted,
            '\r' | '\n' if !quoted => break,
            ',' if !quoted => cells.push(std::mem::take(&mut cell).java_trim().to_string()),
            _ => cell.push(c),
        }
    }
    cells.push(cell.java_trim().to_string());
    cells
}

#[test]
fn splits_cells() {
    assert_eq!(split(r#"a, "b,c" ,d"#), ["a", "b,c", "d"]);
}
