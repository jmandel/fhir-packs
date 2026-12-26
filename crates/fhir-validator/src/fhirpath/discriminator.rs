//! Follows a slicing discriminator through definitions instead of content: given an element of a
//! profile and an expression in the subset that discriminators can use, finds the element that has
//! the fixed value, binding or type that tells the slices apart.

use super::engine::{fail, fail_plural, Engine};
use super::error::Result;
use super::model::{code_url, Structure};
use super::node::{Constant, Expression, Id, Kind};
use crate::chain::try_chain;
use crate::definitions::{ElementDefinition, StructureDefinition, TypeRef};
use crate::i18n::format_plural;
use crate::msg;
use crate::resolution::Rule;
use std::sync::Arc;

pub type Element = Arc<ElementDefinition>;

/// What Java throws if the URL of an `extension()` is no constant, as in `extension(url='http://...')`. That is no exception
/// of its own, so the validation of the file ends.
const NO_CONSTANT: &str = r#"Cannot invoke "org.hl7.fhir.model.Base.primitiveValue()" because the return value of "org.hl7.fhir.services.fhirpath.ExpressionNode.getConstant()" is null"#;

/// What this needs from profile handling, which snapshot generation also uses.
pub trait Profiles {
    /// The children of an element, following content references, and into its type if `chase_types`.
    fn children(&self, sd: &Structure, element: &Element, chase_types: bool) -> Result<Vec<Element>>;

    /// The slices of a sliced element.
    fn slices(&self, sd: &Structure, element: &Element) -> Result<Vec<Element>>;
}

/// An element that may have been narrowed to one of its types.
#[derive(Debug, Clone)]
pub struct Typed {
    pub element: Element,
    pub type_code: Option<String>,
}

impl Typed {
    pub fn new(element: Element) -> Typed {
        Typed { element, type_code: None }
    }

    pub fn types(&self) -> Vec<&TypeRef> {
        let wanted = self.type_code.as_deref();
        let types = self.element.types.iter();
        types.filter(|t| wanted.is_none_or(|w| w == t.raw_code)).collect()
    }

    pub fn has_type(&self, code: &str) -> bool {
        match &self.type_code {
            Some(own) => own == code,
            None => self.element.types.iter().any(|t| t.raw_code == code),
        }
    }
}

/// How Java prints a list of canonical URLs.
fn show_list(urls: &[String]) -> String {
    let all: Vec<String> = urls.iter().map(|u| format!("CanonicalType[{u}]")).collect();
    format!("[{}]", all.join(", "))
}

fn is_sliced(element: &ElementDefinition) -> bool {
    element.source.get("slicing").is_some()
}

fn tail_matches(element: &ElementDefinition, name: &str) -> bool {
    let tail = element.tail();
    if let Some((stem, _)) = name.split_once('[') {
        return tail.starts_with(stem);
    }
    let typed = match element.types.as_slice() {
        [only] if !only.raw_code.is_empty() => element.path.to_uppercase().ends_with(&only.raw_code.to_uppercase()),
        _ => false,
    };
    tail == name || (typed || tail.ends_with("[x]")) && tail.starts_with(name)
}

struct Walk<'a> {
    engine: &'a Engine,
    e: &'a Expression,
    profiles: &'a dyn Profiles,
    /// Leaves out `.reference` before `resolve()`, since the targets are defined on the Reference.
    stay_on_references: bool,
}

impl Engine {
    /// Gives nothing if an `ofType()` in the expression rules the element out.
    pub fn evaluate_definition(
        &self,
        e: &Expression,
        profile: &Structure,
        element: Typed,
        source: &StructureDefinition,
        stay_on_references: bool,
        profiles: &dyn Profiles,
    ) -> Result<Option<Typed>> {
        let walk = Walk { engine: self, e, profiles, stay_on_references };
        crate::context::if_clear(|| walk.step(e.root, profile, element, &source.url))
    }
}

impl Walk<'_> {
    fn step(
        &self,
        id: Id,
        profile: &Structure,
        element: Typed,
        source: &str,
    ) -> Result<Option<Typed>> {
        let mut sd = profile.clone();
        let node = &self.e[id];
        let mut element = element;
        let focus = match &node.kind {
            Kind::Name(name) => self.name(id, name, &mut element, &mut sd)?,
            Kind::Function { name, .. } => match name.as_str() {
                "resolve" => Some(self.resolve(id, &element, &mut sd)?),
                "extension" => Some(self.extension(id, &element, &mut sd)?),
                "ofType" => match self.of_type(id, &element)? {
                    Some(found) => Some(found),
                    None => return Ok(None),
                },
                other => {
                    let name = "FHIRPATH_DISCRIMINATOR_BAD_NAME";
                    // An indexer has no name.
                    let other = if other.is_empty() { "null" } else { other };
                    return Err(self.engine.error(name, msg!(name, other), self.e, id));
                }
            },
            Kind::Group(_) => {
                let text = self.e.text(id);
                return Err(fail!(
                    self.engine,
                    self.e,
                    id,
                    "FHIRPATH_DISCRIMINATOR_BAD_SYNTAX_GROUP",
                    text
                ));
            }
            Kind::Constant(_) => {
                return Err(fail!(
                    self.engine,
                    self.e,
                    id,
                    "FHIRPATH_DISCRIMINATOR_BAD_SYNTAX_CONST"
                ));
            }
            Kind::Unary => None,
        };
        let Some(focus) = focus else {
            let name = "FHIRPATH_DISCRIMINATOR_CANT_FIND";
            let text = self.e.text(id);
            let message = msg!(name, text, source, element.element.shown_id(), &profile.url);
            return Err(self.engine.error(name, message, self.e, id));
        };
        let mut next = node.inner;
        if let Some(inner) = next.filter(|_| self.stay_on_references && focus.has_type("Reference")) {
            if self.e[inner].is_name("reference") {
                next = self.e[inner].inner;
            }
        }
        match next {
            None => Ok(Some(focus)),
            Some(next) => self.step(next, &sd, focus, &profile.url),
        }
    }

    fn name(
        &self,
        id: Id,
        name: &str,
        element: &mut Typed,
        sd: &mut Structure,
    ) -> Result<Option<Typed>> {
        if is_sliced(&element.element) {
            let min = |ed: &Element| ed.source.get("min").and_then(|m| m.primitive_text()?.parse().ok());
            let mandatory = |ed: &Element| min(ed).is_some_and(|m: i64| m > 0);
            let slices = self.profiles.slices(sd, &element.element)?;
            let Some(slice) = slices.into_iter().find(mandatory) else {
                let own = element.element.shown_id();
                let name = "FHIRPATH_DISCRIMINATOR_NAME_ALREADY_SLICED";
                return Err(self.engine.error(name, msg!(name, own), self.e, id));
            };
            *element = Typed::new(slice);
        }
        if name == "$this" {
            return Ok(Some(element.clone()));
        }
        let mut children = self.profiles.children(sd, &element.element, false)?;
        if children.is_empty() {
            let own = &element.element;
            let Some(found) = self.structure_of_type(id, element)? else {
                let profiles = own.types.first().map_or(&[][..], |t| &t.profiles);
                return Err(self.not_found(id, profiles, &own.id));
            };
            *sd = found;
            if let Some(root) = sd.root_or_none() {
                children = self.profiles.children(sd, root, false)?;
            }
        }
        let mut wanted = children.into_iter().filter(|c| tail_matches(c, name) && !is_sliced(c));
        Ok(wanted.next().map(Typed::new))
    }

    fn not_found(&self, id: Id, urls: &[String], element: &str) -> super::Error {
        let name = "FHIRPATH_RESOLVE_DISCRIMINATOR_CANT_FIND";
        self.engine.error(name, msg!(name, show_list(urls), element), self.e, id)
    }

    fn structure_of_type(&self, id: Id, element: &Typed) -> Result<Option<Structure>> {
        let own = element.element.shown_id();
        let types = element.types();
        let [only] = types.as_slice() else {
            let count = types.len();
            if count == 0 {
                return Err(fail!(self.engine, self.e, id, "FHIRPATH_DISCRIMINATOR_NOTYPE", own));
            }
            let name = "FHIRPATH_DISCRIMINATOR_MULTIPLE_TYPES";
            let message = format_plural(count, name, &[own.into()]);
            return Err(self.engine.error_plural(name, count, message, self.e, id));
        };
        match only.profiles.as_slice() {
            [] => self.find_profile(&code_url(&only.raw_code), None),
            [profile] => {
                Rule::stated_at(&only.source, "profile", 0).map_err(super::Error::new)?;
                self.find_profile(profile, None)
            }
            // JAVA-BUG(slice-of-two-extensions): right would be to evaluate the discriminator for each of the profiles.
            many => {
                let count = many.len();
                Err(fail_plural!(
                    self.engine,
                    self.e,
                    id,
                    count,
                    "FHIRPATH_DISCRIMINATOR_MULTIPLE_PROFILES",
                    own
                ))
            }
        }
    }

    fn resolve(&self, id: Id, element: &Typed, sd: &mut Structure) -> Result<Typed> {
        let own = element.element.shown_id();
        let types = element.types();
        let only = match types.as_slice() {
            [] => {
                let name = "FHIRPATH_DISCRIMINATOR_RESOLVE_NO_TYPE";
                return Err(self.engine.error(name, msg!(name, own), self.e, id));
            }
            [only] => only,
            many => {
                let count = many.len();
                return Err(fail_plural!(
                    self.engine,
                    self.e,
                    id,
                    count,
                    "FHIRPATH_DISCRIMINATOR_RESOLVE_MULTIPLE_TYPES",
                    own
                ));
            }
        };
        match only.target_profiles.as_slice() {
            _ if !matches!(only.raw_code.as_str(), "Reference" | "canonical" | "CodeableReference") => {
                let name = "FHIRPATH_DISCRIMINATOR_RESOLVE_NOT_REFERENCE";
                let code = format!("{})", element.element.types[0].raw_code);
                Err(self.engine.error(name, msg!(name, own, code), self.e, id))
            }
            // It does not say to what (Java crashes there).
            [] => Err(self.not_found(id, &[], own)),
            [target] => {
                let source = only.source_for(target, sd).map_err(super::Error::new)?;
                let found = self.find_profile(target, source)?;
                let found = found.ok_or_else(|| self.not_found(id, &only.target_profiles, own))?;
                *sd = found;
                Ok(Typed::new(sd.root_or_empty()))
            }
            many => {
                let count = many.len();
                Err(fail_plural!(
                    self.engine,
                    self.e,
                    id,
                    count,
                    "FHIRPATH_RESOLVE_DISCRIMINATOR_NO_TARGET",
                    own
                ))
            }
        }
    }

    fn extension(&self, id: Id, element: &Typed, sd: &mut Structure) -> Result<Typed> {
        let url = match self.e[id].parameters().first().map(|p| &self.e[*p].kind) {
            Some(Kind::Constant(constant)) if !matches!(constant, Constant::Empty) => constant.text(),
            // JAVA-BUG(extension-url-by-name): the parameter of `extension()` is taken for a constant, so `extension(url
            // = '...')` ends the validation. Right would be an error about the discriminator.
            _ => return Err(super::Error::new(NO_CONSTANT)),
        };
        for child in self.profiles.children(sd, &element.element, true)? {
            if !child.path.ends_with(".extension") || !child.has_slice_name() {
                continue;
            }
            let named = child.types.first().and_then(|t| Some((t, t.profiles.first()?)));
            let found = named.map(|(t, p)| self.extension_definition(t, p, sd)).transpose()?;
            let Some(found) = found.flatten() else { continue };
            if url.as_ref() == Some(&found.url) {
                if self.profiles.children(sd, &child, false)?.is_empty() {
                    *sd = found;
                }
                return Ok(Typed::new(child));
            }
        }
        let name = "FHIRPATH_DISCRIMINATOR_CANT_FIND_EXTENSION";
        let message = msg!(name, self.e.text(id), url.as_deref().unwrap_or("null"), element.element.shown_id(), &sd.url);
        Err(self.engine.error(name, message, self.e, id))
    }

    /// The definition of an extension, going back from any profiles on it.
    fn extension_definition(&self, named_by: &TypeRef, url: &str, source: &Structure) -> Result<Option<Structure>> {
        let is_base = |b: &str| b.split('|').next() == Some(&code_url("Extension"));
        let source = named_by.source_for(url, source).map_err(super::Error::new)?;
        let found = self.find_profile(url, source)?;
        for sd in try_chain(found, |sd| self.engine.model.base_of(sd)) {
            let sd = sd.map_err(super::Error::new)?;
            if sd.base.as_deref().is_some_and(is_base) {
                return Ok(Some(sd));
            }
        }
        Ok(None)
    }

    /// Fails for an extension for another version whose snapshot cannot be made, as Java makes it on the spot.
    fn find_profile(&self, url: &str, source: Option<&StructureDefinition>) -> Result<Option<Structure>> {
        let model = &self.engine.model;
        let Some(found) = model.find_profile(url, source) else { return Ok(None) };
        let why = found.generated.as_ref().filter(|_| model.is_for_other_version(&found.url));
        match why.and_then(|g| g.error.clone()) {
            Some(error) => Err(super::Error::new(error)),
            None => Ok(Some(found)),
        }
    }

    /// Narrows an element to a type; nothing if it cannot have that type.
    fn of_type(&self, id: Id, element: &Typed) -> Result<Option<Typed>> {
        let own = element.element.shown_id();
        if element.element.types.is_empty() {
            return Err(fail!(self.engine, self.e, id, "FHIRPATH_DISCRIMINATOR_TYPE_NONE", own));
        }
        let types = element.types();
        if types.iter().any(|t| t.raw_code.is_empty()) {
            return Err(fail!(self.engine, self.e, id, "FHIRPATH_DISCRIMINATOR_NO_CODE", own));
        }
        let wanted = self.e[id].parameters().first().and_then(|p| self.e[*p].name());
        let wanted = wanted.unwrap_or("null");
        if !types.iter().any(|t| t.raw_code == wanted) {
            return Ok(None);
        }
        if types.len() == 1 {
            return Ok(Some(element.clone()));
        }
        Ok(Some(Typed { type_code: Some(wanted.to_string()), ..element.clone() }))
    }
}
