//! Bundle, as in Java's `BundleValidator`: links, the first entry of documents and messages, search
//! results, and the URLs of entries.

mod linked;
mod links;
mod search;
mod signature;

use crate::message::{Severity, ValidationMessage};
use crate::validator::bundle::{EntryReport, Resolved};
use crate::validator::node::El;
use crate::validator::path::Path;
use crate::validator::report::Messages;
use crate::validator::scope::Scope;
use crate::validator::text::{is_absolute_url, is_integer};
use crate::validator::{Result, Structure, Validator};
use crate::{msg, rule};
use std::collections::HashMap;
use std::rc::Rc;

/// The first resource of a document or message, whose references have to resolve in the bundle.
struct First<'a> {
    bundle: &'a El,
    resource: &'a El,
    full_url: Option<String>,
}

impl Validator {
    pub(super) fn check_bundle(
        &self,
        scope: &Scope,
        m: &mut Messages,
        bundle: &El,
        path: &Rc<Path>,
    ) -> Result<bool> {
        let kind = bundle.text("type").unwrap_or_default();
        let entries = bundle.children_named("entry");
        let mut ok = self.check_bundle_links(m, bundle, path, &kind, &entries);
        if entries.is_empty() {
            let allowed = !matches!(kind.as_str(), "document" | "message");
            ok &= rule!(m, "invalid", &*path.literal(), allowed, "Bundle_BUNDLE_Entry_NoFirst");
        }
        ok &= match kind.as_str() {
            _ if entries.is_empty() => true,
            "document" => self.check_document_bundle(m, bundle, path, &entries),
            "message" => self.check_message_bundle(m, bundle, path, &entries),
            "searchset" => self.check_search_set(m, bundle, path, &entries),
            _ => true,
        };
        ok &= self.check_bundle_entries(scope, m, path, &kind, &entries)?;
        ok &= self.check_signatures(m, bundle, path, &entries)?;
        Ok(ok)
    }

    // ---- documents and messages

    /// The resource of the first entry, with its path.
    fn first_resource(&self, m: &mut Messages, path: &Rc<Path>, entry: &El) -> Option<(El, Rc<Path>)> {
        let resource = entry.child("resource");
        let at = (entry, path.literal_with(&["entry", ":0"]));
        rule!(m, "invalid", at, resource.is_some(), "Bundle_BUNDLE_Entry_NoFirstResource");
        let resource = resource?;
        let path = self.child_of(path, entry, Some(0));
        let path = self.child_of(&path, &resource, None);
        Some((resource, path))
    }

    fn child_of(&self, path: &Rc<Path>, el: &El, count: Option<usize>) -> Rc<Path> {
        path.push(&self.context, el.clone(), count, None, None)
    }

    fn check_document_bundle(&self, m: &mut Messages, bundle: &El, path: &Rc<Path>, entries: &[El]) -> bool {
        let mut ok = true;
        if let Some((resource, at)) = self.first_resource(m, path, &entries[0]) {
            let is_composition = resource.fhir_type(&self.context) == "Composition";
            ok &= rule!(m, "invalid", &at, is_composition, "Bundle_BUNDLE_Entry_Document");
            if is_composition {
                let first = First { bundle, resource: &resource, full_url: entries[0].text("fullUrl") };
                ok &= self.check_composition(m, &first, &at);
            }
        }
        if !self.is_r4_plus() {
            let date = bundle.child("meta").and_then(|meta| meta.text("lastUpdated"));
            if date.is_none() {
                // Java says this each time it looks at the bundle.
                let (at, text) = (Some(path.literal().to_string()), msg!("Bundle_Document_Date_Missing"));
                m.push(ValidationMessage::new(Severity::Error, "required", (-1, -1), at, text));
                ok = false;
            }
        }
        self.check_linked(m, bundle, path, entries, false) && ok
    }

    fn check_message_bundle(&self, m: &mut Messages, bundle: &El, path: &Rc<Path>, entries: &[El]) -> bool {
        let Some((resource, at)) = self.first_resource(m, path, &entries[0]) else { return true };
        let mut ok = true;
        let is_header = resource.fhir_type(&self.context) == "MessageHeader";
        // JAVA-BUG(errors-that-do-not-count): this does not count against the Bundle. Right would be that it does.
        if rule!(m, "invalid", &at, is_header, "Validation_BUNDLE_Message") {
            let first = First { bundle, resource: &resource, full_url: entries[0].text("fullUrl") };
            for focus in resource.children_named("focus") {
                let at = self.child_of(&at, &focus, None);
                ok &= self.check_entry_reference(m, &first, &focus, "MessageHeader Data", &at);
            }
        }
        self.check_linked(m, bundle, path, entries, true) && ok
    }

    fn check_composition(&self, m: &mut Messages, first: &First, path: &Rc<Path>) -> bool {
        let el = first.resource;
        let mut ok = true;
        // JAVA-BUG(second-subject-of-a-document): Since R5, a composition may have several subjects.
        for (name, repeats) in [("subject", false), ("author", true), ("encounter", false), ("custodian", false)] {
            ok &= self.check_entry_references(m, first, el, path, "Composition", name, repeats);
        }
        for (parent, name, repeats) in [("attester", "party", false), ("event", "detail", true)] {
            for (i, child) in el.children_named(parent).iter().enumerate() {
                let path = self.child_of(path, child, Some(i));
                let title = format!("Composition.{parent}");
                ok &= self.check_entry_references(m, first, child, &path, &title, name, repeats);
            }
        }
        self.check_document_sections(m, first, el, path) && ok
    }

    fn check_document_sections(&self, m: &mut Messages, first: &First, parent: &El, path: &Rc<Path>) -> bool {
        let mut ok = true;
        for (i, section) in parent.children_named("section").iter().enumerate() {
            // Java gives the first two the path that they would have in the parent.
            ok &= self.check_entry_references(m, first, section, path, "Section", "author", true);
            ok &= self.check_entry_references(m, first, section, path, "Section", "focus", false);
            let path = self.child_of(path, section, Some(i));
            for (j, entry) in section.children_named("entry").iter().enumerate() {
                let path = self.child_of(&path, entry, Some(j));
                ok &= self.check_entry_reference(m, first, entry, "Section Entry", &path);
            }
            ok &= self.check_document_sections(m, first, section, &path);
        }
        ok
    }

    /// Checks references in children with this name, or only the first if they do not repeat.
    #[allow(clippy::too_many_arguments)]
    fn check_entry_references(
        &self,
        m: &mut Messages,
        first: &First,
        parent: &El,
        path: &Rc<Path>,
        title: &str,
        name: &str,
        repeats: bool,
    ) -> bool {
        let mut ok = true;
        let limit = if repeats { usize::MAX } else { 1 };
        for (i, el) in parent.children_named(name).iter().take(limit).enumerate() {
            let path = self.child_of(path, el, repeats.then_some(i));
            ok &= self.check_entry_reference(m, first, el, &format!("{title}.{name}"), &path);
        }
        ok
    }

    fn check_entry_reference(&self, m: &mut Messages, first: &First, el: &El, name: &str, path: &Path) -> bool {
        let reference = el.text("reference").filter(|r| !r.is_empty() && !r.starts_with('#'));
        let Some(reference) = reference else { return true };
        let report = EntryReport { messages: m, path, name, source: el, is_warning: false, is_link: false };
        let url = first.full_url.as_deref();
        matches!(
            self.resolve_entry(first.bundle, &reference, url, first.resource, Some(report)),
            Resolved::Entry(_)
        )
    }

    // ---- entries

    fn check_bundle_entries(
        &self,
        scope: &Scope,
        m: &mut Messages,
        path: &Rc<Path>,
        kind: &str,
        entries: &[El],
    ) -> Result<bool> {
        let mut ok = true;
        let mut counts: HashMap<String, usize> = HashMap::new();
        let needs_url = !matches!(kind, "transaction" | "transaction-response" | "batch" | "batch-response");
        for (i, entry) in entries.iter().enumerate() {
            let at = self.child_of(path, entry, Some(i));
            let resource = entry.child("resource");
            ok &= self.check_entry_url(m, entry, resource.as_ref(), &at, needs_url);
            let Some(resource) = resource else { continue };
            let name = resource.fhir_type(&self.context);
            let count = counts.entry(name.clone()).and_modify(|n| *n += 1).or_default();
            let at = self.child_of(&at, &resource, None);
            for (rule, url) in &self.settings.bundle_rules {
                if self.rule_applies(rule, &name, *count, i)? {
                    let profile = self.find_profile(url, None);
                    let profile = profile.ok_or_else(|| msg!("BUNDLE_RULE_PROFILE_UNKNOWN", rule, url))?;
                    ok &= self.check_bundle_rule(scope, m, path, &resource, &profile, &at)?;
                }
            }
            let _within = m.apart(false);
            self.check_specials(scope, m, &resource, &at, true, ok)?;
        }
        Ok(ok)
    }

    fn check_entry_url(
        &self,
        m: &mut Messages,
        entry: &El,
        resource: Option<&El>,
        path: &Path,
        needs_url: bool,
    ) -> bool {
        let mut ok = true;
        let full_url = entry.text("fullUrl");
        let id = resource.and_then(|r| r.text("id"));
        let url = resource.and_then(|r| r.text("url"));
        if let Some(full_url) = full_url.as_deref().filter(|u| !u.is_empty()) {
            if !is_absolute_url(full_url) {
                ok &= rule!(m, "invalid", path, false, "BUNDLE_ENTRY_URL_ABSOLUTE", full_url);
            } else if let Some(r) = resource.filter(|_| self.restful_type(full_url).is_some()) {
                ok &= match &id {
                    None => rule!(m, "invalid", path, false, "BUNDLE_ENTRY_URL_MATCHES_NO_ID", full_url),
                    Some(id) => {
                        let name = r.fhir_type(&self.context);
                        let matches = full_url.ends_with(&format!("/{name}/{id}"));
                        rule!(m, "invalid", path, matches, "BUNDLE_ENTRY_URL_MATCHES_TYPE_ID", full_url, name, id)
                    }
                };
            }
        }
        if let Some(url) = url.filter(|u| full_url.as_ref() == Some(u)) {
            let end = format!("/{}", id.as_deref().unwrap_or("null"));
            let is_old = url.starts_with("http://hl7.org/fhir/v3/") || url.starts_with("http://hl7.org/fhir/v2/");
            // JAVA-BUG(canonical-url-that-is-the-full-url): right would be to ask only whether the URL ends with the
            // id.
            let matches = is_old || (self.restful_type(&url).is_some() && url.ends_with(&end));
            ok &= rule!(m, "invalid", path, matches, "Bundle_BUNDLE_Entry_MismatchIdUrl", url, full_url.clone(), id);
        }
        if !self.context.version.starts_with("1.0") {
            let present = !needs_url || full_url.is_some();
            ok &= rule!(m, "invalid", path, present, "BUNDLE_BUNDLE_ENTRY_FULLURL_REQUIRED");
        }
        ok
    }

    fn check_bundle_rule(
        &self,
        scope: &Scope,
        m: &mut Messages,
        bundle: &Rc<Path>,
        resource: &El,
        profile: &Structure,
        path: &Rc<Path>,
    ) -> Result<bool> {
        if self.settings.crumb_trails {
            let id = "VALIDATION_VAL_PROFILE_SIGNPOST_BUNDLE_PARAM";
            m.signpost_from_here((resource, bundle.literal()).into(), id, &[(&profile.url).into()]);
        }
        bundle.reset_ids();
        let _within = m.apart(false);
        self.start_inner(scope, m, resource, profile, path, false, false)
    }

    /// Whether a rule such as `Patient`, `3` or `Patient:0` is about this entry.
    fn rule_applies(&self, rule: &str, name: &str, nth: usize, index: usize) -> Result<bool> {
        let (kind, number) = match rule.split_once(':') {
            Some((kind, number)) => (Some(kind), Some(number)),
            None if is_integer(rule) => (None, Some(rule)),
            None => (Some(rule), None),
        };
        let given = |s: Option<&'_ str>| s.is_some_and(|s| !s.is_empty());
        if !given(kind) && !given(number) {
            return Err(msg!("BUNDLE_RULE_NONE").into());
        }
        if let Some(kind) = kind.filter(|k| !k.is_empty() && !self.context.is_resource_name(k)) {
            return Err(msg!("BUNDLE_RULE_UNKNOWN", kind).into());
        }
        if let Some(number) = number.filter(|n| !n.is_empty() && !is_integer(n)) {
            return Err(msg!("BUNDLE_RULE_INVALID_INDEX", number).into());
        }
        let is = |n: usize| number.is_none_or(|number| n.to_string() == number);
        Ok(match kind {
            None => is(index),
            Some(kind) => kind == name && is(nth),
        })
    }
}
