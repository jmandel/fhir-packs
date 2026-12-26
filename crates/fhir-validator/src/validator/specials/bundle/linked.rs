//! Whether the entries of a document or message are linked to its first entry.

use crate::validator::bundle::{EntryReport, Resolved};
use crate::validator::node::El;
use crate::validator::path::Path;
use crate::validator::report::{Messages, Place};
use crate::validator::Validator;
use crate::i18n::Arg;
use crate::{hint, message::Severity};
use std::collections::HashMap;
use std::rc::Rc;

const NARRATIVE_LINK: &str = "http://hl7.org/fhir/StructureDefinition/narrativeLink";

/// An entry with a resource, and the others that it refers to.
struct Entry {
    index: usize,
    entry: El,
    resource: El,
    targets: Vec<usize>,
}

/// A reference or link, and where it is.
struct Link {
    url: String,
    source: El,
    in_narrative: bool,
}

impl Validator {
    /// Checks that every entry is reachable from the first one, following references either way.
    pub(super) fn check_linked(
        &self,
        m: &mut Messages,
        bundle: &El,
        path: &Rc<Path>,
        entries: &[El],
        is_message: bool,
    ) -> bool {
        let list = self.linked_entries(m, bundle, path, entries);
        let mut visited = vec![false; list.len()];
        if !list.is_empty() {
            visit(&list, &mut visited, 0);
        }
        self.visit_stylesheets(bundle, &list, &mut visited);
        let place = |e: &Entry| Place::from((&e.entry, path.literal_with(&[&format!("entry[{}]", e.index)])));
        loop {
            let mut found = false;
            for (i, e) in list.iter().enumerate() {
                if visited[i] || !e.targets.iter().any(|t| visited[*t]) {
                    continue;
                }
                if e.resource.fhir_type(&self.context) != "Provenance" {
                    let (severity, code, id) = if is_message {
                        (Severity::Information, "informational", "BUNDLE_BUNDLE_ENTRY_REVERSE_MSG")
                    } else if self.is_r5_plus() {
                        (Severity::Information, "informational", "BUNDLE_BUNDLE_ENTRY_REVERSE_R5")
                    } else {
                        (Severity::Warning, "invalid", "BUNDLE_BUNDLE_ENTRY_REVERSE_R4")
                    };
                    self.report_entry(m, severity, code, place(e), id, e);
                }
                found = true;
                visit(&list, &mut visited, i);
            }
            if !found {
                break;
            }
        }
        let mut ok = true;
        for (i, e) in list.iter().enumerate() {
            if visited[i] || self.is_signing_provenance(&e.resource) {
                continue;
            }
            let (severity, id) = match is_message {
                true => (Severity::Warning, "Bundle_BUNDLE_Entry_Orphan_MESSAGE"),
                false => (Severity::Error, "Bundle_BUNDLE_Entry_Orphan_DOCUMENT"),
            };
            self.report_entry(m, severity, "informational", place(e), id, e);
            ok &= is_message;
        }
        ok
    }

    fn linked_entries(&self, m: &mut Messages, bundle: &El, path: &Rc<Path>, entries: &[El]) -> Vec<Entry> {
        let with_resource = |(index, e): (usize, &El)| {
            Some(Entry { index, resource: e.child("resource")?, entry: e.clone(), targets: Vec::new() })
        };
        let mut list: Vec<Entry> = entries.iter().enumerate().filter_map(with_resource).collect();
        let numbers: HashMap<_, usize> = list.iter().enumerate().map(|(i, e)| (e.entry.key(), i)).collect();
        for (i, e) in list.iter_mut().enumerate() {
            let full_url = e.entry.text("fullUrl");
            let mut links = Vec::new();
            self.find_links(&e.entry, &mut links);
            for link in links {
                let report = EntryReport {
                    messages: m,
                    path,
                    name: &link.source.path,
                    source: &link.source,
                    is_warning: true,
                    is_link: link.in_narrative,
                };
                let target = self.resolve_entry(bundle, &link.url, full_url.as_deref(), &e.resource, Some(report));
                if let Resolved::Entry(target) = target {
                    e.targets.extend(numbers.get(&target.key()).filter(|t| **t != i));
                }
            }
        }
        list
    }

    /// References and URLs in an element, each once, without looking into bundles inside it.
    fn find_links(&self, el: &El, found: &mut Vec<Link>) {
        for child in el.all_children() {
            let kind = child.fhir_type(&self.context);
            let url = match kind.as_str() {
                "Reference" => child.text("reference"),
                "url" | "uri" if !is_plain_uri(&child) => child.primitive_value(),
                _ => None,
            };
            if let Some(url) = url.filter(|u| !u.starts_with('#') && !found.iter().any(|l| l.url == *u)) {
                let in_narrative = kind != "Reference"
                    && el.name == "extension"
                    && el.text("url").as_deref() == Some(NARRATIVE_LINK);
                found.push(Link { url, source: child.clone(), in_narrative });
            }
            if kind != "Bundle" {
                self.find_links(&child, found);
            }
        }
    }

    /// A stylesheet that is in the bundle is used by it.
    fn visit_stylesheets(&self, bundle: &El, list: &[Entry], visited: &mut [bool]) {
        let index = self.bundle_index(bundle);
        for link in bundle.children_named("link") {
            if link.text("relation").as_deref() != Some("stylesheet") {
                continue;
            }
            let Some(url) = link.text("url") else { continue };
            let numbers = index.with_type_and_id(&url).iter();
            if let Some(i) = numbers.filter_map(|n| list.iter().position(|e| e.index == *n)).next() {
                visited[i] = true;
            }
        }
    }

    /// Reports something about an entry, which is named by its full URL if it has one.
    fn report_entry(&self, m: &mut Messages, severity: Severity, code: &'static str, at: Place, id: &str, e: &Entry) {
        let args: Vec<Arg> = match e.entry.text("fullUrl") {
            Some(url) => vec![format!("'{url}'").into()],
            None => {
                let name = e.resource.fhir_type(&self.context);
                let label = e.resource.id_text().map_or_else(|| name.clone(), |id| format!("{name}/{id}"));
                vec![e.index.into(), label.into()]
            }
        };
        match args.len() {
            1 => m.report(severity, code, at, id, &args),
            _ => m.report(severity, code, at, &format!("{id}_NO_FU"), &args),
        }
    }

    /// Whether this is a Provenance that signs the bundle it is in.
    pub(super) fn is_signing_provenance(&self, resource: &El) -> bool {
        resource.fhir_type(&self.context) == "Provenance"
            && resource.children_named("target").iter().any(|t| t.text("reference").as_deref() == Some("#/"))
    }

    /// Says which entries signatures leave out.
    pub(super) fn note_unsigned_entry(&self, m: &mut Messages, path: &Path, index: usize, entry: &El, signed: bool) {
        let label = match entry.text("fullUrl") {
            Some(url) => format!("'{url}'"),
            None => {
                let id = entry.child("resource").and_then(|r| r.id_text());
                format!("#{index} (Provenance/{})", id.as_deref().unwrap_or("null"))
            }
        };
        let id = match signed {
            true => "BUNDLE_SIGNATURE_ENTRY_NOT_COVERED",
            false => "BUNDLE_SIGNATURE_ENTRY_NOT_COVERED_UNSIGNED",
        };
        let at = path.literal_with(&[&format!("entry[{index}]")]);
        hint!(m, "informational", (entry, at), false, id, label);
    }
}

/// Marks an entry and all that it leads to.
fn visit(list: &[Entry], visited: &mut [bool], start: usize) {
    let mut pending = vec![start];
    while let Some(i) = pending.pop() {
        let is_new = !std::mem::replace(&mut visited[i], true);
        if is_new {
            pending.extend(&list[i].targets);
        }
    }
}

/// Whether a URI is an identifier or address rather than a link.
fn is_plain_uri(el: &El) -> bool {
    el.name == "system"
        || matches!(
            el.property.definition.path.as_str(),
            "Bundle.entry.fullUrl" | "Coding.system" | "Identifier.system" | "Meta.profile" | "Extension.url"
                | "Quantity.system" | "MessageHeader.source.endpoint" | "MessageHeader.destination.endpoint"
                | "Endpoint.address"
        )
}
