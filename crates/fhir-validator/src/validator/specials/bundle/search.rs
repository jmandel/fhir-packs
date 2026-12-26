//! Results of a search.

use crate::terminology::java;
use crate::validator::node::El;
use crate::validator::path::Path;
use crate::validator::report::Messages;
use crate::validator::text::java_list;
use crate::validator::Validator;
use crate::{hint, rule, warning};
use std::rc::Rc;

/// What entries can be, going by the search that the self link describes.
struct Search {
    has_self: bool,
    /// Resource types asked for. Empty if that is not known.
    types: Vec<String>,
}

impl Search {
    fn allows(&self, name: &str) -> bool {
        self.types.iter().any(|t| t == name)
    }
}

fn mode(entry: &El) -> Option<String> {
    entry.child("search")?.text("mode")
}

/// A place in a bundle, with the position of the bundle itself.
fn within<'a>(bundle: &'a El, path: &Path) -> (&'a El, Rc<str>) {
    (bundle, path.literal())
}

impl Validator {
    pub(super) fn check_search_set(
        &self,
        m: &mut Messages,
        bundle: &El,
        path: &Rc<Path>,
        entries: &[El],
    ) -> bool {
        let links = bundle.children_named("link");
        let own = links.iter().find(|l| l.text("relation").as_deref() == Some("self"));
        let types = own.and_then(|l| l.text("url")).map(|url| types_searched(&url, |n| self.context.is_resource_name(n)))
            .unwrap_or_default();
        let search = Search { has_self: own.is_some(), types };
        let at = || within(bundle, path);
        if !search.has_self {
            warning!(m, "invalid", at(), false, "BUNDLE_SEARCH_NOSELF");
        } else {
            hint!(m, "invalid", at(), !search.types.is_empty(), "BUNDLE_SEARCH_SELF_NOT_UNDERSTOOD");
        }
        if entries.iter().any(|e| mode(e).is_some()) {
            return self.check_entries_with_mode(m, bundle, path, entries, &search);
        }
        let mut ok = true;
        let mut doubtful = false;
        let mut only: Option<String> = None;
        for (i, entry) in entries.iter().enumerate() {
            let path = self.child_of(path, entry, Some(i));
            ok &= self.check_entry_without_mode(m, bundle, &path, entry, &search, &mut only, &mut doubtful);
        }
        // Resources that are all of the type asked for need no mode to tell what they are.
        warning!(m, "invalid", at(), !doubtful, "BUNDLE_SEARCH_NO_MODE");
        ok
    }

    #[allow(clippy::too_many_arguments)]
    fn check_entry_without_mode(
        &self,
        m: &mut Messages,
        bundle: &El,
        path: &Rc<Path>,
        entry: &El,
        search: &Search,
        only: &mut Option<String>,
        doubtful: &mut bool,
    ) -> bool {
        let resource = entry.child("resource");
        let at = within(bundle, path);
        let present = rule!(m, "invalid", at, resource.is_some(), "BUNDLE_SEARCH_ENTRY_NO_RESOURCE");
        let Some(resource) = resource.filter(|_| present) else { return false };
        let inner = self.child_of(path, &resource, None);
        let at = || within(bundle, &inner);
        let name = resource.fhir_type(&self.context);
        let is_outcome = name == "OperationOutcome";
        let has_id = resource.text("id").is_some();
        if !search.types.is_empty() && !search.allows(&name) {
            *doubtful = true;
            let id = "BUNDLE_SEARCH_ENTRY_WRONG_RESOURCE_TYPE_NO_MODE";
            warning!(m, "invalid", within(bundle, path), false, id, name, java_list(&search.types));
            return true;
        }
        if search.types.is_empty() {
            *doubtful = true;
            hint!(m, "invalid", at(), !search.has_self, "BUNDLE_SEARCH_ENTRY_TYPE_NOT_SURE");
        }
        warning!(m, "invalid", at(), has_id || is_outcome, "BUNDLE_SEARCH_ENTRY_NO_RESOURCE_ID");
        if !search.types.is_empty() && !is_outcome {
            *doubtful |= only.get_or_insert_with(|| name.clone()) != &name;
        }
        true
    }

    fn check_entries_with_mode(
        &self,
        m: &mut Messages,
        bundle: &El,
        path: &Rc<Path>,
        entries: &[El],
        search: &Search,
    ) -> bool {
        let mut ok = true;
        for (i, entry) in entries.iter().enumerate() {
            let path = self.child_of(path, entry, Some(i));
            let mode = mode(entry);
            let resource = entry.child("resource");
            let at = || within(bundle, &path);
            warning!(m, "invalid", at(), mode.is_some(), "BUNDLE_SEARCH_NO_MODE");
            ok &= rule!(m, "invalid", at(), resource.is_some(), "BUNDLE_SEARCH_ENTRY_NO_RESOURCE");
            let (Some(resource), Some(mode)) = (resource, mode) else { continue };
            let path = self.child_of(&path, &resource, None);
            let at = || within(bundle, &path);
            let name = resource.fhir_type(&self.context);
            if matches!(mode.as_str(), "match" | "include") {
                let has_id = resource.text("id").is_some();
                ok &= rule!(m, "invalid", at(), has_id, "BUNDLE_SEARCH_ENTRY_NO_RESOURCE_ID");
                if mode == "match" {
                    let fits = search.types.is_empty() || search.allows(&name);
                    let id = "BUNDLE_SEARCH_ENTRY_WRONG_RESOURCE_TYPE_MODE";
                    ok &= rule!(m, "invalid", at(), fits, id, name, java_list(&search.types));
                }
            } else {
                let id = "BUNDLE_SEARCH_ENTRY_WRONG_RESOURCE_TYPE_OUTCOME";
                ok &= rule!(m, "invalid", at(), name == "OperationOutcome", id, name);
            }
        }
        ok
    }
}

/// The resource types that a search such as `http://server/Patient?x=y` or `/?_type=A,B` is for.
fn types_searched(url: &str, is_resource: impl Fn(&str) -> bool) -> Vec<String> {
    let (address, query) = match url.split_once('?') {
        Some((a, q)) => (a, Some(q)),
        None => (url, None),
    };
    // JAVA-BUG(comma-in-a-self-link): the parameters are not decoded. Right would be to do so.
    // Java finds nothing at all to look at in an address that is only slashes.
    let Some(last) = java::split(address, '/').last().copied() else { return Vec::new() };
    if is_resource(last) {
        return vec![last.to_string()];
    }
    let lists = query.into_iter().flat_map(|q| q.split('&')).filter_map(|p| p.strip_prefix("_type="));
    lists.flat_map(|l| java::split(l, ',')).map(str::to_string).collect()
}

#[cfg(test)]
mod tests {
    #[test]
    fn finds_the_types_that_a_search_is_for() {
        let types = |url| super::types_searched(url, |n| n == "Patient" || n == "List");
        assert_eq!(types("http://a.b/fhir/Patient?_id=1&_type=List"), ["Patient"]);
        assert_eq!(types("http://a.b/fhir?x=1&_type=List,Patient"), ["List", "Patient"]);
        assert_eq!(types("Patient/"), ["Patient"]);
        assert_eq!(types("?_type="), [""]);
        assert!(types("/?_type=List").is_empty() && types("http://a.b/fhir").is_empty());
        assert!(types("http://a.b/Patient/_search?x=1").is_empty());
    }
}
