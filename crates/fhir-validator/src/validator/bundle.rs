//! Finding resources in bundles, and ids inside resources.

use super::node::El;
use super::path::Path;
use super::report::Messages;
use super::text::{is_absolute_url, is_valid_id, java_list};
use super::{Result, Validator};
use crate::element::Special;
use crate::fhirpath::regex::Pattern;
use crate::terminology::java;
use crate::xhtml::{self, XhtmlNode};
use crate::{hint, i18n, rule, warning};
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::LazyLock;

/// Entries of a bundle by the ways to refer to them.
#[derive(Default)]
pub struct BundleIndex {
    pub entries: Vec<El>,
    by_full_url: HashMap<String, Vec<usize>>,
    by_type_and_id: HashMap<String, Vec<usize>>,
}

impl BundleIndex {
    fn build(validator: &Validator, bundle: &El) -> BundleIndex {
        let mut index = BundleIndex::default();
        for (i, entry) in bundle.children_named("entry").into_iter().enumerate() {
            let url = entry.text("fullUrl");
            let add = |map: &mut HashMap<String, Vec<usize>>, key| map.entry(key).or_default().push(i);
            if let Some(url) = &url {
                add(&mut index.by_full_url, url.clone());
            }
            if let Some(resource) = entry.child("resource") {
                let name = resource.fhir_type(&validator.context);
                let local = resource.text("id").map(|id| format!("{name}/{id}"));
                let version = resource.child("meta").and_then(|m| m.text("versionId"));
                if let Some(local) = &local {
                    add(&mut index.by_type_and_id, local.clone());
                }
                if let (Some(url), Some(v)) = (&url, &version) {
                    add(&mut index.by_full_url, format!("{url}/_history/{v}"));
                }
                if let (Some(local), Some(v)) = (&local, &version) {
                    add(&mut index.by_type_and_id, format!("{local}/_history/{v}"));
                }
            }
            index.entries.push(entry);
        }
        index
    }

    /// Indexes of entries with this `fullUrl`, or `url/_history/version`.
    pub fn with_full_url(&self, url: &str) -> &[usize] {
        self.by_full_url.get(url).map_or(&[], |v| v)
    }

    /// Indexes of entries with a resource of this type and id, such as `Patient/1`.
    pub fn with_type_and_id(&self, local: &str) -> &[usize] {
        self.by_type_and_id.get(local).map_or(&[], |v| v)
    }

    /// The entry that an element is in.
    pub fn entry_of(&self, el: &El) -> Option<El> {
        std::iter::once(el.clone()).chain(el.ancestors()).find(|e| self.entries.contains(e))
    }

    fn resource(&self, entries: &[usize]) -> Option<(usize, El)> {
        entries.iter().find_map(|i| Some((*i, self.entries[*i].child("resource")?)))
    }
}

/// A resource in a bundle, with its entry.
pub struct Found {
    pub index: usize,
    pub entry: El,
    pub resource: El,
}

/// A place that an id or anchor marks.
#[derive(Clone)]
pub struct Target {
    pub path: String,
    /// The element with the id, unless it is in narrative.
    pub element: Option<El>,
    /// An `a` element with a name rather than an id.
    is_anchor: bool,
}

/// How references in the narrative and elsewhere can be resolved.
pub enum Resolved {
    Entry(El),
    Unresolved,
}

impl Validator {
    pub fn is_bundle(&self, el: &El) -> bool {
        el.fhir_type(&self.context) == "Bundle"
    }

    pub fn bundle_index(&self, bundle: &El) -> Rc<BundleIndex> {
        if let Some(index) = self.state.borrow().bundles.get(&bundle.key()) {
            return index.clone();
        }
        let index = Rc::new(BundleIndex::build(self, bundle));
        self.keep(|state| drop(state.bundles.insert(bundle.key(), index.clone())));
        index
    }

    /// The resource with this full URL, or type and id, if `el` is a bundle that has it.
    pub fn find_in_bundle(&self, el: &El, url: &str) -> Option<El> {
        if !self.is_bundle(el) {
            return None;
        }
        let index = self.bundle_index(el);
        let by_url = index.resource(index.with_full_url(url));
        let by_id = index.resource(index.with_type_and_id(url));
        by_url.into_iter().chain(by_id).min_by_key(|(i, _)| *i).map(|(_, r)| r)
    }

    /// What a Reference points to, if it is in a bundle that has the target.
    pub fn target_in_bundle(&self, reference: &El) -> Option<El> {
        if reference.fhir_type(&self.context) != "Reference" {
            return None;
        }
        if let Some(known) = self.state.borrow().bundle_targets.get(&reference.key()) {
            return known.clone();
        }
        let found = self.find_target(reference);
        self.keep(|state| drop(state.bundle_targets.insert(reference.key(), found.clone())));
        found
    }

    fn find_target(&self, reference: &El) -> Option<El> {
        let url = reference.text("reference").filter(|r| !r.is_empty())?;
        let is_entry = |e: &El| {
            e.name == "resource" && e.parent().is_some_and(|p| p.name == "entry") && !self.is_bundle(e)
        };
        // Only references directly in an entry's resource are resolved this way.
        let resource = reference.ancestors().find(is_entry)?;
        let full_url = resource.parent()?.text("fullUrl");
        let bundles = resource.ancestors().filter(|e| self.is_bundle(e));
        for bundle in bundles {
            if let Resolved::Entry(e) = self.resolve_entry(&bundle, &url, full_url.as_deref(), &resource, None) {
                return e.child("resource");
            }
        }
        None
    }

    /// Finds the entry that a reference points to. Problems are reported once for each `source`.
    pub fn resolve_entry(
        &self,
        bundle: &El,
        reference: &str,
        full_url: Option<&str>,
        from: &El,
        report: Option<EntryReport>,
    ) -> Resolved {
        let index = self.bundle_index(bundle);
        let (url, fragment) = match reference.split_once('#') {
            Some((url, f)) => (url, Some(f)),
            None => (reference, None),
        };
        let entry = |i: usize| Resolved::Entry(index.entries[i].clone());
        if is_absolute_url(url) {
            return match index.with_full_url(url) {
                [] => {
                    let is_known = self.terminology.has_any(url)
                        || self.restful_type(url).is_some() && self.is_canonical_type(type_before_last(url));
                    if let Some(mut r) = report.filter(|_| !is_known) {
                        r.not_found(self, url);
                    }
                    Resolved::Unresolved
                }
                [one] => {
                    if let (Some(f), Some(mut r)) = (fragment, report) {
                        let count = self.count_ids(&index.entries[*one], f);
                        r.fragment(self, url, f, count);
                    }
                    entry(*one)
                }
                many => {
                    if let Some(mut r) = report {
                        r.multiple(self, url, many.len());
                    }
                    Resolved::Unresolved
                }
            };
        }
        let name = from.fhir_type(&self.context);
        let own = format!("{name}/{}", from.id_text().unwrap_or_else(|| "null".into()));
        let base = full_url.filter(|u| self.restful_type(u).is_some()).and_then(|u| u.strip_suffix(&own));
        let absolute = base.map(|b| format!("{b}{url}"));
        match absolute.as_ref().map_or(&[][..], |a| index.with_full_url(a)) {
            [one] => return entry(*one),
            [] => {}
            many => {
                if let Some(mut r) = report {
                    r.multiple(self, url, many.len());
                }
                return Resolved::Unresolved;
            }
        }
        let parts = java::split(url, '/');
        let [t, id, ..] = parts[..] else { return Resolved::Unresolved };
        if !self.context.is_resource_name(t) {
            return Resolved::Unresolved;
        }
        let similar = index.with_type_and_id(&format!("{t}/{id}"));
        if let ([one], false) = (similar, self.is_r4_plus()) {
            return entry(*one);
        }
        if let Some(mut r) = report {
            if similar.is_empty() {
                r.not_found(self, url);
            } else {
                let mut urls: Vec<String> = similar
                    .iter()
                    .map(|i| index.entries[*i].text("fullUrl").unwrap_or_else(|| "<missing>".into()))
                    .collect();
                urls.sort();
                urls.dedup();
                r.apparent(self, url, absolute.as_deref(), full_url, similar.len(), &urls.join(","));
            }
        }
        Resolved::Unresolved
    }

    /// The type in a RESTful URL such as `http://server/Patient/1`, if it is one.
    pub fn restful_type(&self, url: &str) -> Option<String> {
        // Java's expression, with any letters in place of the names of all types.
        const URL: &str = r"((http|https):\/\/([A-Za-z0-9\\\.\:\%\$\-_]*\/)*?)?([A-Za-z]+)\/[A-Za-z0-9\-\.]{1,64}(\/_history\/[A-Za-z0-9\-\.]{1,64})?";
        static PATTERN: LazyLock<Pattern> = LazyLock::new(|| Pattern::new(URL).expect("a valid pattern"));
        let mut segments = url.rsplit('/');
        let name = match (segments.next(), segments.next()?) {
            (_, "_history") => segments.nth(1)?,
            (_, name) => name,
        };
        (self.context.is_resource_name(name) && PATTERN.matches(url) == Ok(true)).then(|| name.to_string())
    }

    /// Looks for the target of a reference in a bundle, as the rules for bundles define it.
    #[allow(clippy::too_many_arguments)]
    pub fn reference_in_bundle(
        &self,
        m: &mut Messages,
        bundle: &El,
        reference: &str,
        full_url: Option<&str>,
        path: &str,
        type_code: Option<&str>,
        ok: &mut bool,
    ) -> Option<Found> {
        let is_transaction = matches!(type_code, Some("transaction" | "batch"));
        let mut version = String::new();
        let mut stated_type = None;
        let absolute = if reference.starts_with("http:") || reference.starts_with("urn:") || is_absolute_url(reference) {
            match reference.split_once("/_history/") {
                Some((url, v)) => {
                    version = v.to_string();
                    Some(url.to_string())
                }
                None => Some(reference.to_string()),
            }
        } else if let Some(full_url) = full_url {
            let slashes = reference.matches('/').count();
            if slashes != 1 && slashes != 3 {
                if is_transaction {
                    rule!(m, "invalid", path, self.is_search_url(reference), "Reference_REF_Format1", reference);
                } else {
                    rule!(m, "invalid", path, false, "Reference_REF_Format2", reference);
                }
                return None;
            }
            if self.restful_type(full_url).is_some() {
                // What is before the type and the id.
                let base = full_url.rmatch_indices('/').nth(1).map_or("", |(at, _)| &full_url[..=at]);
                let local = match reference.split_once("/_history/") {
                    Some((local, v)) => {
                        version = v.to_string();
                        stated_type = local.split('/').next().map(str::to_string);
                        local
                    }
                    None => reference,
                };
                Some(format!("{base}{local}"))
            } else {
                hint!(m, "informational", path, false, "REFERENCE_REF_REL_UNSOLVEABLE", reference);
                None
            }
        } else {
            // JAVA-BUG(entry-without-a-full-url): `transaction` and `batch` are missing here.
            let exempt = matches!(type_code, Some("batch-response" | "transaction-response"))
                || path.starts_with("Bundle.signature");
            rule!(m, "required", path, exempt, "Bundle_BUNDLE_FullUrl_Missing");
            return None;
        };

        let index = self.bundle_index(bundle);
        let key = absolute.as_ref().map(|a| match version.as_str() {
            "" => a.clone(),
            v => format!("{a}/_history/{v}"),
        });
        let mut found: Option<Found> = None;
        for i in key.as_ref().map_or(&[][..], |k| index.with_full_url(k)) {
            let entry = index.entries[*i].clone();
            if let Some(resource) = entry.child("resource") {
                rule!(m, "forbidden", path, found.is_none(), "Bundle_BUNDLE_MultipleMatches", reference);
                found = Some(Found { index: *i, entry, resource });
            }
        }
        if let (None, Some(url), false) = (&found, &absolute, version.is_empty()) {
            for i in index.with_full_url(url) {
                if let Some(r) = index.entries[*i].child("resource") {
                    let versioned = r.child("meta").and_then(|m| m.text("versionId")).is_some();
                    warning!(m, "required", path, versioned, "Bundle_BUNDLE_FullUrl_NeedVersion", url);
                }
            }
        }
        match (&found, &stated_type) {
            (Some(f), Some(t)) => {
                let actual = f.resource.fhir_type(&self.context);
                *ok &= rule!(m, "required", path, actual == *t, "Reference_REF_ResourceType", reference, &actual);
            }
            (None, _) => {
                let is_urn = reference.starts_with("urn");
                warning!(m, "required", path, !is_urn, "Bundle_BUNDLE_Not_Local", reference);
                if !is_absolute_url(reference) {
                    self.report_similar(m, &index, reference, absolute.as_deref(), full_url, path);
                }
            }
            _ => {}
        }
        found
    }

    /// Mentions entries that a reference may have been meant to point to.
    fn report_similar(
        &self,
        m: &mut Messages,
        index: &BundleIndex,
        reference: &str,
        absolute: Option<&str>,
        full_url: Option<&str>,
        path: &str,
    ) {
        let mut parts = reference.split('/');
        let (Some(t), Some(id)) = (parts.next(), parts.next()) else { return };
        if !self.context.is_resource_name(t) || !is_valid_id(id) {
            return;
        }
        let similar = index.with_type_and_id(&format!("{t}/{id}"));
        let single = similar.len() <= 1;
        let target = absolute.unwrap_or(reference);
        warning!(m, "required", path, single, "BUNDLE_POSSSIBLE_MATCHES", reference, target);
        for i in similar {
            let own = index.entries[*i].text("fullUrl");
            match (absolute, own) {
                (None, _) => {
                    let id = "BUNDLE_BUNDLE_POSSIBLE_MATCH_NOT_RESTFUL";
                    warning!(m, "required", path, false, id, *i, reference, full_url);
                }
                (Some(a), None) => {
                    warning!(m, "required", path, false, "BUNDLE_BUNDLE_POSSIBLE_MATCH_NO_FU", *i, reference, a);
                }
                (Some(a), Some(own)) => {
                    let id = "BUNDLE_BUNDLE_POSSIBLE_MATCH_WRONG_FU";
                    warning!(m, "required", path, false, id, *i, reference, own, a);
                }
            }
        }
    }

    /// Whether this is a search such as `Patient?identifier=x`.
    pub fn is_search_url(&self, reference: &str) -> bool {
        let Some((name, query)) = reference.split_once('?') else { return false };
        // JAVA-BUG(equals-sign-in-a-conditional-reference): the values are decoded before they are looked at. Right
        // would be to look at them as they are written.
        let pairs = super::text::query_pairs(query);
        let valid = |(name, value): &(Vec<u8>, Option<Vec<u8>>)| {
            name.first().is_some_and(|b| *b == b'_' || b.is_ascii_alphabetic())
                && name.iter().all(|b| b.is_ascii_alphanumeric() || b"_-.:".contains(b))
                && value.as_ref().is_some_and(|v| !v.iter().any(|b| b"=&".contains(b)))
        };
        self.context.is_resource_name(name) && !pairs.is_empty() && pairs.iter().all(valid)
    }

    // ---- ids

    fn targets(&self, el: &El) -> Rc<HashMap<String, Vec<Target>>> {
        if let Some(t) = self.state.borrow().targets.get(&el.key()) {
            return t.clone();
        }
        let mut found = HashMap::new();
        index_ids(&mut found, el, "");
        let found = Rc::new(found);
        self.state.borrow_mut().targets.insert(el.key(), found.clone());
        found
    }

    /// The places in an element that have this id or anchor name.
    pub fn find_targets(&self, el: &El, id: &str) -> Vec<Target> {
        let targets = self.targets(el);
        let found = targets.get(id).or_else(|| targets.get(&super::text::percent_decode(id)));
        found.cloned().unwrap_or_default()
    }

    /// How many elements have this id, in content or narrative.
    pub fn count_ids(&self, el: &El, id: &str) -> usize {
        self.find_targets(el, id).iter().filter(|t| !t.is_anchor).count()
    }

    /// Counts targets in a resource or, if there are none, in the bundles around it. `refs` gets
    /// their paths.
    pub fn count_targets(&self, el: &El, id: &str, path: &str, refs: &mut Vec<String>) -> usize {
        let found = self.find_targets(el, id);
        refs.extend(found.iter().map(|t| format!("{path}{}", t.path)));
        if !found.is_empty() {
            return found.len();
        }
        let mut count = 0;
        for bundle in el.ancestors().filter(|e| self.is_bundle(e)) {
            let found = self.find_targets(&bundle, id);
            refs.extend(found.iter().map(|t| format!("{path}/..{}", t.path)));
            count += found.len();
        }
        count
    }

    // ---- references

    /// Asks the application for a resource, once.
    pub fn fetch(&self, url: &str) -> Result<Option<El>> {
        if let Some(found) = self.state.borrow().fetched.get(url) {
            return Ok(Some(found.clone()));
        }
        let Some(fetcher) = &self.fetcher else { return Ok(None) };
        let tree = fetcher.fetch(&self.context, url)?;
        Ok(tree.map(|tree| {
            let mut state = self.state.borrow_mut();
            state.trees.push(tree.clone());
            let el = El::root(tree);
            state.fetched.insert(url.to_string(), el.clone());
            el
        }))
    }

    /// The bundle that a nested resource is an entry of.
    pub fn holding_bundle(&self, resource: &El) -> Option<El> {
        resource.parent()?.parent().filter(|b| self.is_bundle(b))
    }

    /// Whether this is a resource in an entry of a bundle.
    pub fn is_entry(&self, el: &El) -> bool {
        el.special == Some(Special::BundleEntry)
    }
}

/// What Java takes for the type in the URL of a resource: the last part but one, even if that is `_history`.
fn type_before_last(url: &str) -> &str {
    url.trim_end_matches('/').rsplit('/').nth(1).unwrap_or_default()
}

/// Where and how to report problems with a reference between entries.
pub struct EntryReport<'a> {
    pub messages: &'a mut Messages,
    pub path: &'a Path,
    /// What the reference is for, in messages.
    pub name: &'a str,
    pub source: &'a El,
    pub is_warning: bool,
    /// The reference is a link in a narrative.
    pub is_link: bool,
}

impl EntryReport<'_> {
    fn is_first(&self, v: &Validator) -> bool {
        // JAVA-BUG(said-once-in-a-trial): this also counts if the messages are thrown away. Right would be to forget it
        // with them.
        v.state.borrow_mut().bundle_errors.insert(self.source.key())
    }

    fn hint_or_error(&mut self, is_error: bool, id: &str, args: &[i18n::Arg]) {
        use crate::message::Severity;
        let severity = if is_error { Severity::Error } else { Severity::Information };
        self.messages.report(severity, "not-found", self.path.into(), id, args);
    }

    fn not_found(&mut self, v: &Validator, url: &str) {
        if self.is_first(v) {
            let args = [url.into(), self.name.into()];
            self.hint_or_error(!self.is_warning, "Bundle_BUNDLE_Entry_NotFound", &args);
        }
    }

    fn fragment(&mut self, v: &Validator, url: &str, fragment: &str, count: usize) {
        if count == 1 {
            return;
        }
        self.is_first(v);
        if count == 0 {
            let args = [url.into(), fragment.into(), self.name.into()];
            self.hint_or_error(self.is_link, "BUNDLE_BUNDLE_ENTRY_NOTFOUND_FRAGMENT", &args);
        } else {
            let id = "BUNDLE_BUNDLE_ENTRY_FOUND_MULTIPLE_FRAGMENT";
            rule!(self.messages, "invalid", self.path, false, id, count, url, fragment, self.name);
        }
    }

    fn multiple(&mut self, v: &Validator, url: &str, count: usize) {
        if self.is_first(v) {
            let id = "BUNDLE_BUNDLE_ENTRY_FOUND_MULTIPLE";
            rule!(self.messages, "invalid", self.path, false, id, count, url, self.name);
        }
    }

    fn apparent(
        &mut self,
        v: &Validator,
        url: &str,
        absolute: Option<&str>,
        full_url: Option<&str>,
        count: usize,
        urls: &str,
    ) {
        if !self.is_first(v) {
            return;
        }
        let (m, path) = (&mut *self.messages, self.path);
        match absolute {
            None => {
                let id = "BUNDLE_BUNDLE_ENTRY_NOTFOUND_CANNOT";
                crate::rule_plural!(m, "invalid", path, false, count, id, url, self.name, urls, full_url);
            }
            Some(a) => {
                let id = "BUNDLE_BUNDLE_ENTRY_NOTFOUND_APPARENT";
                crate::rule_plural!(m, "invalid", path, false, count, id, url, self.name, a, urls);
            }
        }
    }
}

fn index_ids(found: &mut HashMap<String, Vec<Target>>, el: &El, path: &str) {
    if let Some(id) = el.id_text() {
        let target = Target { path: format!("{path}/id"), element: Some(el.clone()), is_anchor: false };
        found.entry(id).or_default().push(target);
    }
    if let Some(x) = &el.xhtml {
        index_xhtml_ids(found, x, &format!("{path}/"));
    }
    for child in el.all_children() {
        index_ids(found, &child, &format!("{path}/{}", child.name));
    }
}

fn index_xhtml_ids(found: &mut HashMap<String, Vec<Target>>, x: &XhtmlNode, path: &str) {
    if x.kind != xhtml::Kind::Element {
        return;
    }
    let mut add = |id: &str, step: &str, is_anchor| {
        let target = Target { path: format!("{path}{step}"), element: None, is_anchor };
        found.entry(id.to_string()).or_default().push(target);
    };
    if let Some(id) = x.attribute("id") {
        add(id, "@id", false);
    }
    // JAVA-BUG(anchor-with-id-and-name): right would be to count a name only if the id is another one.
    if let Some(name) = x.attribute("name").filter(|_| x.name == "a") {
        add(name, "@name", true);
    }
    // How many there are of each, and how many have been seen.
    let mut counts: HashMap<&str, (usize, usize)> = HashMap::new();
    x.children.iter().for_each(|c| counts.entry(step(c)).or_default().0 += 1);
    for child in &x.children {
        let name = step(child);
        let (total, seen) = counts.get_mut(name).unwrap();
        let index = if *total > 1 { format!("[{seen}]") } else { String::new() };
        *seen += 1;
        index_xhtml_ids(found, child, &format!("{path}{name}{index}/"));
    }
}

fn step(n: &XhtmlNode) -> &str {
    match n.kind {
        xhtml::Kind::Element => &n.name,
        xhtml::Kind::Text => "text()",
        _ => "comment()",
    }
}

/// A set of types for a message.
pub fn type_list(types: Vec<String>) -> String {
    java_list(&crate::fhirpath::text::hash_order(types))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn takes_the_part_before_the_last_for_the_type() {
        assert_eq!(type_before_last("http://a.org/fhir/ValueSet/a"), "ValueSet");
        assert_eq!(type_before_last("http://a.org/fhir/ValueSet/a/_history/1"), "_history");
    }
}
