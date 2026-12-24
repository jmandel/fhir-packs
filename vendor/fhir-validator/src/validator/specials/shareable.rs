//! What published terminology resources have to state about themselves.

use crate::validator::node::El;
use crate::validator::path::Path;
use crate::validator::report::Messages;
use crate::validator::Validator;
use crate::{rule, warning};
use std::rc::Rc;

const REQUIRED: [&str; 7] = ["url", "version", "title", "name", "status", "experimental", "description"];

impl Validator {
    /// Checks for the elements that a shareable resource has, when validating for publication. `kind`
    /// starts the ids of the messages, and `more` are elements that this type needs besides the
    /// common ones.
    pub(super) fn check_shareable(
        &self,
        m: &mut Messages,
        el: &El,
        path: &Rc<Path>,
        kind: &str,
        more: &[&str],
    ) -> bool {
        if !self.settings.for_publication {
            return true;
        }
        let at = || (el, path.literal());
        let is_hl7 = is_hl7(el);
        let id = |what: &str| format!("{kind}_SHAREABLE_{what}{}", if is_hl7 { "_HL7" } else { "" });
        let mut ok = true;
        for name in REQUIRED.iter().chain(more) {
            if *name == "name" {
                // This is only recommended.
                warning!(m, "required", at(), el.has_child(name), &id("EXTRA_MISSING"), *name);
            } else if is_hl7 {
                ok &= rule!(m, "required", at(), el.has_child(name), &id("MISSING"), *name);
            } else {
                warning!(m, "required", at(), el.has_child(name), &id("MISSING"), *name);
            }
            if *name == "title" {
                warning!(m, "required", at(), el.has_child("name"), &id("EXTRA_MISSING"), "name");
            }
        }
        ok
    }
}

/// Java's `isHL7`: anything that mentions HL7 in its URL.
pub(super) fn is_hl7(el: &El) -> bool {
    el.text("url").is_some_and(|u| u.contains("hl7"))
}
