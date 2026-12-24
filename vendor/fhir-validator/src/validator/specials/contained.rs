//! Reading resources contained in content as definitions.

use crate::validator::nulls::{null_result, ELEMENT};
use super::typed;
use crate::convert::Release;
use crate::json::Node;
use crate::rule;
use crate::validator::node::El;
use crate::validator::report::Messages;
use crate::validator::{to_current, Result, Validator};
use std::sync::Arc;

impl Validator {
    /// Finds a contained resource and reads it as a definition of this type.
    pub(super) fn load_contained(
        &self,
        m: &mut Messages,
        path: &str,
        container: &El,
        id: &str,
        wanted: &str,
    ) -> Result<Option<Arc<Node>>> {
        let Some(found) = &contained_with(container, Some(id))? else { return Ok(None) };
        let release = Release::of(&self.context.version).unwrap_or(Release::R6);
        // Java does not read contained resources of R4B.
        if release == Release::R4B {
            return Ok(None);
        }
        let model = if release == Release::R5 && wanted == "Measure" { Release::R6 } else { release };
        let node = self.read_contained(found, model)?;
        let actual = node.str_at("resourceType").unwrap_or_default().to_string();
        let class = format!("class org.hl7.fhir.model.core.{wanted}");
        let message = "REFERENCE_REF_WRONGTARGET_LOAD";
        let same = rule!(m, "invalid", (found, path), actual == wanted, message, id, class, actual);
        Ok(same.then(|| Arc::new(node)))
    }

    /// Reads a resource as Java's typed parser for `model` does, and converts it if it is of an older version.
    pub(super) fn read_contained(&self, found: &El, model: Release) -> Result<Node> {
        // Java wraps an error of reading here, with the name of its class.
        let named = |e: String| if e.starts_with("Error parsing JSON source: ") { format!("java.io.IOException: {e}") } else { e };
        typed::check(found, &self.context, model).map_err(named)?;
        let node = found.to_node(&self.context, Some(model));
        if model == Release::R6 {
            return Ok(node);
        }
        to_current(node, &self.context.version)
    }
}

/// The contained resource with an id, or none if no id is given. Java fails if one before it has none.
pub(super) fn contained_with(container: &El, id: Option<&str>) -> Result<Option<El>> {
    for c in container.children_named("contained") {
        let own = c.id_text().ok_or_else(|| null_result("String.equals(Object)", &format!("{ELEMENT}.getIdBase()")))?;
        if Some(own.as_str()) == id {
            return Ok(Some(c));
        }
    }
    Ok(None)
}
