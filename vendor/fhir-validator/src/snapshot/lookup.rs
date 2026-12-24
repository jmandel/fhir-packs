//! Lookups in finished snapshots that the validator shares with the generator.

use super::Session;
use crate::context::Context;
use crate::definitions::{ElementDefinition, StructureDefinition};
use crate::msg;
use crate::package::PackageInfo;
use std::sync::Arc;

/// Child elements and the structure they are in, which may be that of a type.
#[derive(Debug, Clone)]
pub struct Children {
    pub source: Arc<StructureDefinition>,
    pub list: Vec<Arc<ElementDefinition>>,
}

impl Context {
    /// Finds a profile as `ProfileUtilities.findProfile` does: preferring what `source` depends on,
    /// and including extensions for elements of other versions.
    pub fn find_profile(
        &self,
        url: &str,
        source: Option<&PackageInfo>,
    ) -> Option<Arc<StructureDefinition>> {
        Session::new(self).find_profile(url, source).ok().flatten().map(|f| f.sd)
    }

    /// The direct children of an element (`ProfileUtilities.getChildMap`). A content reference is
    /// followed. If the profile says nothing about the content of the element, `chase_types` gives
    /// the children of its type instead; `type_name` says which one if it has several.
    pub fn child_map(
        &self,
        profile: &Arc<StructureDefinition>,
        element: &ElementDefinition,
        chase_types: bool,
        type_name: Option<&str>,
    ) -> Result<Children, String> {
        self.child_map_after(profile, element, chase_types, type_name, &mut Vec::new())
    }

    /// The same after references to content have led here from other elements.
    fn child_map_after(
        &self,
        profile: &Arc<StructureDefinition>,
        element: &ElementDefinition,
        chase_types: bool,
        type_name: Option<&str>,
        before: &mut Vec<*const ElementDefinition>,
    ) -> Result<Children, String> {
        let elements = &profile.snapshot;
        let same_id = || elements.iter().position(|e| !e.id.is_empty() && e.id == element.id);
        // Java looks after its place, and at the first element if it has none.
        let index = profile.index_of(element).or_else(same_id);
        let walks_in = elements.get(index.map_or(0, |i| i + 1)).is_some_and(|e| e.path.starts_with(&element.path));
        if let Some(reference) = element.content_reference.as_ref().filter(|_| !walks_in) {
            return self.referenced_children(profile, element, reference, before);
        }
        let list = index.map(|i| profile.children(i)).unwrap_or_default();
        if !list.is_empty() || !chase_types {
            return Ok(Children { source: profile.clone(), list });
        }
        let id = &element.id;
        let summary = element.type_summary();
        let fail = |what: &str| format!("No defined children and {what} '{summary}' on element '{id}'");
        let source = match (type_name, element.types.as_slice()) {
            (Some(name), _) => {
                self.fetch_type(name).ok_or_else(|| format!("Unknown type '{name}' on element '{id}'"))
            }
            (None, []) => {
                Err(format!("No defined children and no type information on element '{id}'"))
            }
            // Profiles that do not choose a type can still constrain extensions.
            (None, [_, _, ..]) => {
                self.fetch_type("Element").ok_or_else(|| fail("unknown type"))
            }
            (None, [only]) => match only.profiles.as_slice() {
                [] => self.fetch_type(&only.code).ok_or_else(|| fail("unknown type")),
                [url] => {
                    let found = self.find_profile(url, profile.package.as_deref());
                    found.ok_or_else(|| fail("unknown type profile"))
                }
                _ => Err(fail("multiple possible type profiles")),
            },
        }?;
        if source.snapshot.is_empty() {
            return Err(source.generated.as_ref().and_then(|g| g.error.clone()).unwrap_or_else(|| {
                format!("{} has no snapshot", source.versioned_url())
            }));
        }
        let list = source.children(0);
        Ok(Children { source, list })
    }

    fn referenced_children(
        &self,
        profile: &Arc<StructureDefinition>,
        element: &ElementDefinition,
        reference: &str,
        before: &mut Vec<*const ElementDefinition>,
    ) -> Result<Children, String> {
        let fail = || {
            let id = &element.id;
            format!("unable to process contentReference '{reference}' on element '{id}'")
        };
        let (url, id) = reference.split_once('#').ok_or_else(fail)?;
        let source = match url {
            "" => profile.clone(),
            _ => self.find_profile(url, profile.package.as_deref()).ok_or_else(fail)?,
        };
        let Some(target) = source.element_by_id(id).cloned() else {
            let id = "Unable_to_resolve_name_reference__at_path_";
            return Err(msg!(id, reference, &element.path));
        };
        if before.contains(&Arc::as_ptr(&target)) {
            return Err(format!("the contentReference '{reference}' leads back to itself"));
        }
        before.push(Arc::as_ptr(&target));
        self.child_map_after(&source, &target, true, None, before)
    }

    /// An element of a type by its path, such as `("Patient", "Patient.name")`.
    pub fn element_for_path(
        &self,
        type_name: &str,
        path: &str,
    ) -> Option<(Arc<StructureDefinition>, Arc<ElementDefinition>)> {
        let sd = self.fetch_type(type_name)?;
        let choice = format!("{path}[x]");
        let element = sd.snapshot.iter().find(|e| e.path == path || e.path == choice)?.clone();
        Some((sd, element))
    }
}
