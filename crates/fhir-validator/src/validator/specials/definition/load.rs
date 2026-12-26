//! Reading the structure being validated into the form that definitions have.
//!
//! Java writes the content out as JSON and reads it with a typed parser, which
//! stops at codes and other values that it cannot represent.

use super::super::super::node::El;
use super::super::typed;
use super::super::super::{to_current, Result, Validator};
use crate::convert::{with_java_exponents, Release};
use crate::definitions::StructureDefinition;

impl Validator {
    pub(super) fn load_definition(&self, el: &El) -> Result<StructureDefinition> {
        let version = &self.context.version;
        let release = Release::of(version).unwrap_or(Release::R6);
        // Java has a parser for each version up to R4, and that of R6 for the rest.
        let parser = if release > Release::R4 { Release::R6 } else { release };
        typed::check(el, &self.context, parser)?;
        let mut node = el.to_node(&self.context, Some(parser));
        if release <= Release::R4 {
            node = to_current(node, version)?;
        } else {
            // That parser refuses the values of choices that its model does not have, and so does the conversion for a package.
            if release < Release::R6 {
                to_current(node.clone(), version).map(drop).or_else(|e| if e.text().starts_with("Not the right type for ") { Err(e) } else { Ok(()) })?;
            }
            with_java_exponents(&mut node);
        }
        Ok(StructureDefinition::read(node, None))
    }
}
