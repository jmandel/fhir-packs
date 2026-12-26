//! Following paths of a map through definitions.

use super::variables::{Place, Variable};
use super::Map;
use crate::chain::{chain, try_chain};
use crate::definitions::{is_absolute_url, type_url, ElementDefinition, StructureDefinition};
use crate::fhirpath::text::ParseNumber;
use crate::validator::node::El;
use crate::validator::nulls::null_pointer;
use crate::validator::path::Path;
use crate::validator::report::Messages;
use crate::validator::{Failure, Result};
use crate::{rule, warning};
use std::rc::Rc;
use std::sync::Arc;

/// In R5, the steps of a path after the first are in extensions.
const SOURCE_ELEMENT: &str = "http://hl7.org/fhir/6.0/StructureDefinition/extension-StructureMap.group.rule.source.element";
const TARGET_ELEMENT: &str = "http://hl7.org/fhir/6.0/StructureDefinition/extension-StructureMap.group.rule.target.element";

fn base_name(e: &ElementDefinition) -> String {
    e.tail().replace("[x]", "")
}

/// Whether two type names or URLs are the same type.
pub fn same_type(a: &str, b: &str) -> bool {
    type_url(a) == type_url(b)
}

/// The direct children of an element, up to its next slice.
fn child_list(sd: &StructureDefinition, element: &ElementDefinition) -> Vec<Arc<ElementDefinition>> {
    // References to elements usually have a URL, and then this finds nothing.
    let reference = element.content_reference.as_deref().and_then(|r| r.get(1..));
    let target = reference.and_then(|r| sd.element_by_id(r)).map_or(element, |t| &**t);
    let id = Some(target.id.as_str()).filter(|i| !i.is_empty());
    let mut capturing = id.is_none();
    let mut found = Vec::new();
    for e in sd.elements_or_none().iter() {
        capturing |= id == Some(e.id.as_str());
        if !capturing {
            continue;
        }
        if id.is_some() && !e.id.is_empty() && id != Some(e.id.as_str()) && e.path == target.path {
            break;
        }
        let tail = e.path.strip_prefix(&target.path).and_then(|t| t.strip_prefix('.'));
        if tail.is_some_and(|t| !t.contains('.')) {
            found.push(e.clone());
        }
    }
    found
}

/// Whether the matches are one element and slices of it.
fn is_one_with_slices(matches: &[Place]) -> bool {
    let first = &matches[0].ed.path;
    matches[1..].iter().all(|m| m.ed.has_slice_name() && m.ed.path == *first)
}

fn multiply(max: i32, by: Option<&str>) -> Result<i32> {
    match by {
        _ if max == i32::MAX => Ok(i32::MAX),
        Some("*") => Ok(i32::MAX),
        Some(n) => {
            let n: i32 = n.parse_number().map_err(|_| Failure::Exception(format!("For input string: \"{n}\"")))?;
            Ok(max.wrapping_mul(n))
        }
        None => Err(Failure::Exception("Cannot parse null string".into())),
    }
}

impl Map<'_> {
    /// The steps of a source's or target's path.
    pub fn steps(&self, el: &El, is_source: bool) -> Vec<El> {
        let mut steps = el.children_named("element");
        if self.v.context.version.starts_with("5.") {
            let url = if is_source { SOURCE_ELEMENT } else { TARGET_ELEMENT };
            steps.extend(el.plain_extensions(url).iter().filter_map(|e| e.child("valueString")));
        }
        steps
    }

    /// Follows a path from a variable. `None` if that is not possible, or if it is not clear where the
    /// path leads, which has then been reported.
    pub fn resolve(
        &self,
        m: &mut Messages,
        steps: &[El],
        path: &Rc<Path>,
        from: &Variable,
        is_source: bool,
    ) -> Result<Option<Variable>> {
        let mut found = from.clone();
        let Some(start) = &from.place else { return Ok(None) };
        let mut whole = start.ed.path.clone();
        let mut names: Vec<String> = Vec::new();
        for (i, step) in steps.iter().enumerate() {
            let name = step.primitive_value().unwrap_or_else(|| "null".into());
            whole += &format!(".{name}");
            names.push(name.clone());
            let at = path.push(&self.v.context, step.clone(), Some(i), None, None);
            let place = found.place.clone().expect("a place");
            let matches = self.elements(&place, found.type_name.as_deref(), &name)?;
            let id = if is_source { "SM_SOURCE_PATH_INVALID" } else { "SM_TARGET_PATH_INVALID" };
            let steps_text = names.join(".");
            if !rule!(m, "invalid", &at, !matches.is_empty(), id, &from.name, &steps_text, &whole) {
                return Ok(None);
            }
            let is_clear = matches.len() == 1 || (!is_source && is_one_with_slices(&matches));
            let ids = || matches.iter().map(|p| p.ed.id.as_str()).collect::<Vec<_>>().join(", ");
            let id = "SM_TARGET_PATH_MULTIPLE_MATCHES";
            if !warning!(m, "invalid", &at, is_clear, id, &from.name, &steps_text, &whole, ids()) {
                return Ok(None);
            }
            let place = matches[0].clone();
            if !is_source && i + 1 < steps.len() {
                // The elements on the way are created, so it has to be clear what they are.
                let types = &place.ed.types;
                let fits = matches!(types.as_slice(), [t] if !self.v.context.is_primitive(&t.code));
                let id = "SM_TARGET_PATH_TYPE_INVALID";
                if !rule!(m, "invalid", &at, fits, id, &whole, place.ed.type_summary()) {
                    return Ok(None);
                }
            }
            let max = if is_source { multiply(found.max, place.ed.max.as_deref())? } else { found.max };
            found.set_type(max, Some(place), None);
        }
        Ok(Some(found))
    }

    /// The elements with a name in an element, or in the definitions of its types.
    fn elements(&self, place: &Place, type_name: Option<&str>, name: &str) -> Result<Vec<Place>> {
        self.go_on_with(Some(place))?;
        let children = child_list(&place.sd, &place.ed);
        if children.is_empty() {
            return self.elements_of_types(&place.ed, type_name, name);
        }
        let mut found = Vec::new();
        for e in children.into_iter().filter(|e| base_name(e) == name) {
            let Some(reference) = &e.content_reference else {
                found.push(Place { sd: place.sd.clone(), ed: e });
                continue;
            };
            let (url, id) = reference.split_once('#').unwrap_or(("", reference));
            let sd = match url {
                url if url.is_empty() || url == place.sd.url => Some(place.sd.clone()),
                url => self.v.structure(Some(url)),
            };
            let sd = sd.ok_or_else(|| Failure::Fatal(format!("Unable to resolve {url}")))?;
            let by_path = |e: &&Arc<ElementDefinition>| e.path == id || e.path.strip_suffix("[x]") == Some(id);
            let target = sd.elements_or_none().iter().find(by_path).or_else(|| sd.element_by_id(id)).cloned();
            let ed = target.ok_or_else(|| Failure::Fatal(format!("Unable to resolve {id} in {url}")))?;
            found.push(Place { sd, ed });
        }
        Ok(found)
    }

    fn elements_of_types(&self, ed: &ElementDefinition, type_name: Option<&str>, name: &str) -> Result<Vec<Place>> {
        let mut found = Vec::new();
        for t in &ed.types {
            let Some(mut sd) = self.fetch_type(&t.code) else { continue };
            // Without a type Java finds a definition that has none itself.
            if let Some(narrower) = self.v.context.fetch_type_stated(type_name) {
                if self.v.is_based_on(narrower.clone(), &sd)? {
                    sd = if self.is_mended { narrower.for_content() } else { narrower };
                }
            }
            if let Some(wanted) = type_name {
                if !same_type(&t.code, wanted) && sd.type_name != wanted {
                    continue;
                }
            }
            let of_type = sd.elements_or_none().iter().filter(|e| e.path.matches('.').count() == 1 && base_name(e) == name);
            found.extend(of_type.map(|e| Place { sd: sd.clone(), ed: e.clone() }));
        }
        Ok(found)
    }

    /// Whether an element can have a type, or one that the type is derived from. Fails if there is no type to compare.
    pub fn has_type(&self, ed: &ElementDefinition, name: Option<&str>) -> Result<bool> {
        for sd in ed.types.iter().filter_map(|t| self.v.fetch_type(&t.code)) {
            let name = name.ok_or_else(|| null_pointer("String.equals(Object)", "\"type\""))?;
            if sd.type_name == name {
                return Ok(true);
            }
            for a in try_chain(self.v.fetch_type(name), |t| self.v.structure_base(t)) {
                if a?.type_name == sd.type_name {
                    return Ok(true);
                }
            }
        }
        Ok(false)
    }

    /// Whether a variable fits what a group's input takes.
    pub fn variable_fits(&self, v: &Variable, wanted: Option<&str>) -> bool {
        let (Some(wanted), Some(place)) = (wanted, &v.place) else { return true };
        if place.sd.url == wanted || place.sd.type_name == wanted || v.type_name.as_deref() == Some(wanted) {
            return true;
        }
        if place.ed.types.iter().any(|t| same_type(wanted, &t.code)) {
            return true;
        }
        let Some(target) = self.v.fetch_type(wanted) else { return false };
        // Looking for no type finds a definition without one, as in Java; which would go round for ever there.
        let own = self.v.context.fetch_type_stated(v.type_name.as_deref());
        chain(own, |sd| self.v.context.fetch_type_stated(sd.base.as_deref())).any(|sd| sd.url == target.url)
    }
}

/// The FHIR name of a type that FHIRPath can give.
pub fn fhir_type_name(uri: &str) -> String {
    match uri.strip_prefix("http://hl7.org/fhirpath/System.") {
        Some("Quantity") => "Quantity".into(),
        Some(name) => crate::fhirpath::text::uncapitalize(name),
        None => uri.to_string(),
    }
}

/// A type name, but not a URL.
pub fn is_plain(name: Option<&str>) -> bool {
    name.is_none_or(|n| !is_absolute_url(n))
}
