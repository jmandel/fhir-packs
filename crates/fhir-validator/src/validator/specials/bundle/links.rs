//! Links of a bundle.

use crate::validator::node::El;
use crate::validator::path::Path;
use crate::validator::report::Messages;
use crate::validator::text::is_absolute_url;
use crate::validator::Validator;
use crate::{rule, warning};
use std::rc::Rc;

fn is_paging(relation: &str) -> bool {
    matches!(relation, "first" | "previous" | "next" | "last")
}

impl Validator {
    pub(super) fn check_bundle_links(
        &self,
        m: &mut Messages,
        bundle: &El,
        path: &Rc<Path>,
        kind: &str,
        entries: &[El],
    ) -> bool {
        let mut ok = true;
        let links = bundle.children_named("link");
        for (i, link) in links.iter().enumerate() {
            let path = self.child_of(path, link, Some(i));
            let Some(relation) = link.child("relation") else { continue };
            let name = relation.value.clone().unwrap_or_default();
            let repeats = links[..i].iter().any(|l| l.text("relation").as_deref() == Some(&name));
            let id = "BUNDLE_LINK_SEARCH_NO_DUPLICATES";
            match kind {
                "history" | "searchset" => {
                    if is_paging(&name) || name == "self" {
                        ok &= rule!(m, "invalid", &path, !repeats, id, &name);
                    }
                }
                "document" | "message" | "collection" | "subscription-notification" | "transaction"
                | "transaction-response" | "batch" | "batch-response" => {
                    let at = self.child_of(&path, &relation, None);
                    // JAVA-BUG(link-in-a-collection): right would be a warning, as the specification only says that
                    // these links are not defined here.
                    ok &= rule!(m, "invalid", &at, !is_paging(&name), "BUNDLE_LINK_SEARCH_PROHIBITED", &name);
                    if name == "self" {
                        ok &= rule!(m, "invalid", &at, !repeats, id, &name);
                    }
                    if kind == "document" && name == "stylesheet" {
                        ok &= self.check_stylesheet(m, link, &path, entries);
                    }
                }
                _ => {}
            }
        }
        ok
    }

    fn check_stylesheet(&self, m: &mut Messages, link: &El, path: &Rc<Path>, entries: &[El]) -> bool {
        let Some(el) = link.child("url") else { return true };
        let Some(url) = el.value.as_deref() else { return true };
        let at = self.child_of(path, &el, None);
        if is_absolute_url(url) {
            if url != "https://hl7.org/fhir/fhir.css" {
                let code = "business-rule";
                warning!(m, code, &at, false, "BUNDLE_LINK_STYELSHEET_EXTERNAL");
                warning!(m, code, &at, !url.starts_with("http://"), "BUNDLE_LINK_STYELSHEET_INSECURE");
                warning!(m, code, &at, is_linkable(url), "BUNDLE_LINK_STYELSHEET_LINKABLE");
            }
            return true;
        }
        let is_target = |r: El| {
            let id = r.id_text().unwrap_or_else(|| "null".into());
            format!("{}/{id}", r.fhir_type(&self.context)) == url
        };
        let found = entries.iter().filter_map(|e| e.child("resource")).any(is_target);
        rule!(m, "not-found", &at, found, "BUNDLE_LINK_STYELSHEET_NOT_FOUND")
    }
}

/// `Utilities.isAbsoluteUrlLinkable`
fn is_linkable(url: &str) -> bool {
    url.split_once(':').is_some_and(|(scheme, rest)| {
        matches!(scheme, "http" | "https" | "ftp") && !rest.is_empty() && !rest.contains(' ')
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_web_addresses_are_linkable() {
        assert!(is_linkable("https://a.b/c.css") && is_linkable("ftp:x"));
        assert!(!is_linkable("urn:uuid:1") && !is_linkable("http://a b") && !is_linkable("http:"));
    }
}
