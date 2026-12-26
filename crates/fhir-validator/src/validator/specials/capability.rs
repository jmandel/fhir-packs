//! CapabilityStatement.

use crate::validator::specials::resolution_rule;
use crate::rule;
use crate::validator::node::El;
use crate::validator::path::Path;
use crate::validator::report::Messages;
use crate::validator::{Result, Validator};

impl Validator {
    /// Checks that search parameters have the type that their definitions give them.
    pub(super) fn check_capability_statement(&self, m: &mut Messages, el: &El, path: &Path) -> Result<bool> {
        let mut ok = true;
        for (i, rest) in el.children_named("rest").iter().enumerate() {
            for (j, resource) in rest.children_named("resource").iter().enumerate() {
                for (k, parameter) in resource.children_named("searchParam").iter().enumerate() {
                    let url = parameter.text("definition").filter(|u| !u.is_empty());
                    let Some(url) = url else { continue };
                    resolution_rule(parameter.child("definition").as_ref())?;
                    let Some(found) = self.context.fetch_resource("SearchParameter", &url, None) else { continue };
                    let text = |name: &str| found.node.str_at(name);
                    let versioned = match (text("url"), text("version")) {
                        (Some(u), Some(v)) => format!("{u}|{v}"),
                        (u, _) => u.unwrap_or_default().to_string(),
                    };
                    let (defined, stated) = (text("type"), parameter.text("type"));
                    let at = format!("{}.rest[{i}].resource[{j}].searchParam[{k}]", path.literal());
                    let id = "CapabalityStatement_CS_SP_WrongType";
                    let same = defined == stated.as_deref();
                    ok &= rule!(m, "invalid", (parameter, at), same, id, versioned, defined, stated);
                }
            }
        }
        Ok(ok)
    }
}
