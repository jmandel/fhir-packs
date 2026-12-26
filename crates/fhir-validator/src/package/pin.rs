//! `CoreVersionPinner`: references within a core package are to the package's own version, whatever
//! else is loaded later.

use super::Entry;
use crate::json::Node;
use crate::tree;
use std::collections::HashMap;

pub struct Pins {
    /// Versions by resource type and URL.
    versions: HashMap<(&'static str, String), String>,
}

const TYPES: [&str; 3] = ["StructureDefinition", "ValueSet", "CodeSystem"];

impl Pins {
    pub fn new(entries: &[Entry]) -> Pins {
        let mut versions = HashMap::new();
        for e in entries {
            let kind = TYPES.iter().find(|t| **t == e.resource_type);
            let (Some(kind), Some(url), Some(version)) = (kind, &e.url, &e.version) else { continue };
            if e.is_license_system() {
                continue;
            }
            // Some references are ids.
            for key in [Some(url), e.id.as_ref()].into_iter().flatten() {
                versions.insert((*kind, key.clone()), version.clone());
            }
        }
        Pins { versions }
    }

    pub(super) fn version(&self, kind: &'static str, url: &str) -> Option<&String> {
        // The terminology in core packages is replaced by that of HL7's terminology package.
        if url.contains('|') || (kind != "StructureDefinition" && url.contains("terminology.hl7.org")) {
            return None;
        }
        let url = url.split('#').next().unwrap_or(url);
        self.versions.get(&(kind, url.to_string()))
    }

    fn pin(&self, node: &mut Node, name: &str, kind: &'static str) {
        let Some(url) = node.str_at(name) else { return };
        if let Some(version) = self.version(kind, url) {
            let pinned = format!("{url}|{version}");
            tree::set_text(node, name, &pinned);
        }
    }

    fn pin_list(&self, node: &mut Node, name: &str, kind: &'static str) {
        let mut items = tree::primitives(node, name);
        let mut changed = false;
        for item in &mut items {
            let version = item.text().and_then(|url| self.version(kind, url));
            if let (Some(version), Some(url)) = (version, item.text()) {
                item.value = Some(tree::string(&format!("{url}|{version}")));
                changed = true;
            }
        }
        if changed {
            tree::set_primitives(node, name, items);
        }
    }

    pub fn apply(&self, node: &mut Node) {
        match node.str_at("resourceType") {
            Some("StructureDefinition") => {
                self.pin(node, "baseDefinition", "StructureDefinition");
                for view in ["snapshot", "differential"] {
                    let view = tree::get_mut(node, view).filter(|v| v.get("element").is_some());
                    if let Some(view) = view {
                        tree::list_mut(view, "element").iter_mut().for_each(|e| self.pin_element(e));
                    }
                }
            }
            Some("ValueSet") => {
                let Some(compose) = tree::get_mut(node, "compose") else { return };
                for list in ["include", "exclude"] {
                    if compose.get(list).is_some() {
                        tree::list_mut(compose, list).iter_mut().for_each(|c| self.pin_set(c));
                    }
                }
            }
            Some("CodeSystem") => {
                self.pin(node, "valueSet", "ValueSet");
                self.pin(node, "supplements", "CodeSystem");
            }
            _ => {}
        }
    }

    fn pin_element(&self, element: &mut Node) {
        if element.get("type").is_some() {
            for t in tree::list_mut(element, "type") {
                self.pin_list(t, "profile", "StructureDefinition");
                self.pin_list(t, "targetProfile", "StructureDefinition");
            }
        }
        self.pin_list(element, "valueAlternatives", "StructureDefinition");
        let Some(binding) = tree::get_mut(element, "binding") else { return };
        self.pin(binding, "valueSet", "ValueSet");
        if binding.get("additional").is_some() {
            for additional in tree::list_mut(binding, "additional") {
                self.pin(additional, "valueSet", "ValueSet");
            }
        }
    }

    fn pin_set(&self, set: &mut Node) {
        self.pin_list(set, "valueSet", "ValueSet");
        if set.get("version").is_none() {
            let version = set.str_at("system").and_then(|s| self.version("CodeSystem", s)).cloned();
            if let Some(version) = version {
                tree::set_text(set, "version", &version);
            }
        }
    }
}
