//! Validating an element and its children against a definition.

use super::children::Child;
use super::node::El;
use super::path::Path;
use super::report::Messages;
use super::scope::Scope;
use super::text::{is_absolute_url, uncapitalize};
use super::{Children, Definition, Failure, Result, Structure, Validator};
use crate::definitions::{ext, type_url, unclear_code_in_use, ElementDefinition, SdKind, TypeRef, NULL};
use crate::element::Special;
use crate::{hint, msg, rule, warning_plural};
use crate::message::ValidationMessage;
use std::cell::Cell;
use std::rc::Rc;
use std::sync::Arc;

const CONTENT_PROFILE: &[&str] = &["http://hl7.org/fhir/StructureDefinition/contentReferenceProfile"];
const PROFILE_STYLE: &[&str] = &["http://hl7.org/fhir/tools/StructureDefinition/type-profile-style"];
pub const CDA_ROOT: &str = "http://hl7.org/cda/stds/core";

/// An element to validate, and what is known about it from its surroundings.
#[derive(Clone)]
pub struct Visit<'a> {
    pub scope: &'a Scope,
    pub resource: El,
    pub el: El,
    pub path: Rc<Path>,
    /// Its type, which is known unless that has been reported as a problem.
    pub type_name: Option<String>,
    /// It is a Coding whose CodeableConcept has been checked.
    pub in_concept: bool,
    pub check_display: bool,
    /// URL of the extension it is, or is in.
    pub extension: Option<String>,
}

impl<'a> Visit<'a> {
    pub fn of_resource(scope: &'a Scope, el: &El, path: &Rc<Path>, type_name: &str) -> Visit<'a> {
        Visit {
            scope,
            resource: el.clone(),
            el: el.clone(),
            path: path.clone(),
            type_name: Some(type_name.to_string()),
            in_concept: false,
            check_display: true,
            extension: None,
        }
    }
}

/// What the content of an element tells its children.
struct Outlook {
    is_concept: bool,
    check_display: bool,
    extension: Option<String>,
    /// The element is done, except for what the profile says about its children.
    is_validated: bool,
}

/// The type a child has according to its definition.
#[derive(Default)]
struct ChildType {
    name: Option<String>,
    /// Profiles of the type, some with the id of the element that is meant.
    profiles: Vec<String>,
    /// For a content reference, the definition it refers to.
    referenced: Option<Definition>,
}

/// Elements in elements, counted on through references: the target of one is validated where the reference is. Java's stack is
/// full after 400 to 800 resources that refer to each other in a chain, and ours, of 256 MB, after about 35,000.
const MAX_LEVELS: usize = 5000;

pub(super) struct Level<'a>(&'a Cell<usize>);

impl<'a> Level<'a> {
    pub(super) fn one_more(count: &'a Cell<usize>) -> Level<'a> {
        count.set(count.get() + 1);
        Level(count)
    }
}

impl Drop for Level<'_> {
    fn drop(&mut self) {
        self.0.set(self.0.get() - 1);
    }
}

impl Validator {
    pub(super) fn validate_element(
        &self,
        visit: &Visit,
        m: &mut Messages,
        profile: &Structure,
        definition: &Definition,
    ) -> Result<bool> {
        if visit.el.tree.is_unread(visit.el.id) {
            return Ok(true);
        }
        let against = || format!("{}#{}", profile.versioned_url(), definition.shown_id());
        self.go_on_after(m, &visit.path, against, |m| self.validate_content(visit, m, profile, definition))
    }

    fn validate_content(
        &self,
        visit: &Visit,
        m: &mut Messages,
        profile: &Structure,
        definition: &Definition,
    ) -> Result<bool> {
        crate::budget::look();
        self.check_deadline()?;
        let _level = self.go_deeper()?;
        let (el, path) = (&visit.el, &visit.path);
        let mut ok = true;
        // JAVA-BUG(id-with-a-space): the id of an element may have no spaces, which is not checked.
        if let Some(id) = el.id_text().filter(|id| !id.is_empty()) {
            let ids = path.ids();
            let known = ids.borrow().get(&id).cloned();
            ok &= rule!(m, "business-rule", (el, path.literal()), known.is_none_or(|k| k == *el), "DUPLICATE_ID", &id);
            if !path.is_reset_point() {
                ids.borrow_mut().insert(id, el.clone());
            }
        }
        if definition.path == "StructureDefinition.snapshot" {
            path.reset_ids();
        }
        // `check_templates` asks about the first definition of a structure.
        if profile.root_or_none().is_some_and(|first| Arc::ptr_eq(first, definition)) || !definition.path.contains('.') {
            crate::budget::insert(&mut self.state.borrow_mut().validated, (el.key(), Arc::as_ptr(definition) as usize));
        }
        ok &= self.check_definition_values(m, &path.literal(), el, definition, profile, definition.shown_id())?;

        let Some(definitions) = self.definitions_of_children(visit, profile, definition)? else {
            return Ok(false); // the lack of a type is reported elsewhere
        };
        let mut children = self.list_children(el, path);
        let problems =
            self.assign_children(visit.scope, m, profile, el, path, &definitions, &mut children, &mut ok)?;
        self.note_slices(profile, &children);
        ok &= self.check_cardinalities(m, profile, el, path, &definitions, &children, &problems)?;
        for child in &children {
            ok &= self.check_child(visit, m, profile, definition, child)?;
        }
        ok &= self.check_invariants(visit.scope, m, &path.literal(), profile, definition, &visit.resource, el)?;
        if definition.has_extension(CONTENT_PROFILE) {
            let reference = definition.extension_text(CONTENT_PROFILE);
            ok &= self.check_content_profile(visit, m, profile, definition, reference)?;
        }
        if !definition.path.contains('.') && profile_style(profile) == Some("cda") {
            ok &= self.check_templates(visit, m)?;
        }
        Ok(ok)
    }

    /// One more level, until what is given back is dropped.
    fn go_deeper(&self) -> Result<Level<'_>> {
        if self.level.get() >= MAX_LEVELS {
            // Own text: the stack of Java is full long before.
            return Err(Failure::Stop(format!("The content leads more than {MAX_LEVELS} levels deep, from one reference to the next")));
        }
        Ok(Level::one_more(&self.level))
    }

    /// Checks a fixed value or a pattern.
    pub(super) fn check_definition_values(
        &self,
        m: &mut Messages,
        path: &str,
        el: &El,
        definition: &ElementDefinition,
        profile: &Structure,
        id: &str,
    ) -> Result<bool> {
        let mut ok = true;
        for (value, is_pattern) in [(definition.fixed(), false), (definition.pattern(), true)] {
            if let Some(value) = value {
                let source = profile.versioned_url();
                let context = format!("{source}#{id}");
                let fixed = super::fixed::Fixed { source: &source, is_pattern, context: &context };
                let name = definition.slice_name.as_deref();
                ok &= self.check_fixed(m, path, Some(el), Some(value), &fixed, name, None)?;
            }
        }
        Ok(ok)
    }

    /// Definitions of children, from the element's definition and from its type.
    fn definitions_of_children(
        &self,
        visit: &Visit,
        profile: &Structure,
        definition: &Definition,
    ) -> Result<Option<Rc<Children>>> {
        let own = self.children(profile, definition, false)?;
        if !own.list.is_empty() && definition.types.len() <= 1 {
            return Ok(Some(own));
        }
        let Some(type_name) = &visit.type_name else { return Ok(None) };
        let sd = self
            .type_definition(type_name, Some(profile))
            .ok_or_else(|| Failure::from(msg!("Unable_to_resolve_actual_type_", type_name)))?;
        let root = sd.root_or_fail()?.clone();
        let of_type = self.children(&sd, &root, false)?;
        if own.list.is_empty() {
            return Ok(Some(of_type));
        }
        let mut list = own.list.clone();
        for d in &of_type.list {
            let step = d.path.get(type_name.len()..).unwrap_or_default();
            if !own.list.iter().any(|o| o.path.strip_prefix(definition.path.as_str()) == Some(step)) {
                list.push(d.clone());
            }
        }
        Ok(Some(Rc::new(Children { source: of_type.source.clone(), list })))
    }

    /// Remembers which slices children are in, for FHIRPath's `slice()`.
    fn note_slices(&self, profile: &Structure, children: &[Child]) {
        let mut state = self.state.borrow_mut();
        for child in children.iter().filter(|c| c.slice.is_some()) {
            if let Some(definition) = &child.definition {
                let slices = state.slices.entry(child.el.key()).or_default();
                slices.push((profile.versioned_url(), definition.clone()));
            }
        }
    }

    /// A definition can say that an element also has to conform to an element of a profile.
    fn check_content_profile(
        &self,
        visit: &Visit,
        m: &mut Messages,
        profile: &Structure,
        definition: &Definition,
        reference: Option<&str>,
    ) -> Result<bool> {
        let (path, versioned) = (&visit.path, profile.versioned_url());
        let parts = reference.and_then(|r| r.split_once('#')).filter(|(url, id)| !url.is_empty() && !id.is_empty());
        let Some((url, id)) = parts else {
            let code = "CONTENT_REFERENCE_PROFILE_INVALID";
            return Ok(rule!(m, "invalid", path, false, code, reference, definition.shown_id(), versioned));
        };
        let target = match url == profile.url || url == versioned {
            true => Some(profile.clone()),
            false => self.find_profile(url, Some(profile)),
        };
        let Some(sd) = target else {
            let code = "CONTENT_REFERENCE_PROFILE_UNKNOWN_PROFILE";
            return Ok(rule!(m, "not-found", path, false, code, reference, definition.shown_id(), versioned, url));
        };
        let Some(element) = sd.element_by_id(id).cloned() else {
            let code = "CONTENT_REFERENCE_PROFILE_UNKNOWN_ELEMENT";
            let args = (definition.shown_id(), sd.versioned_url());
            return Ok(rule!(m, "not-found", path, false, code, reference, args.0, versioned, id, args.1));
        };
        let key = |d: &Definition| (visit.el.key(), Arc::as_ptr(d) as usize);
        let added = self.state.borrow_mut().content_references.insert(key(definition));
        let active = self.state.borrow().content_references.contains(&key(&element));
        let result = if active { Ok(true) } else { self.validate_element(visit, m, &sd, &element) };
        if added {
            self.state.borrow_mut().content_references.remove(&key(definition));
        }
        result
    }

    /// Validates a child against its definition, and if it is in a slice against what the profile
    /// says about all slices.
    fn check_child(
        &self,
        visit: &Visit,
        m: &mut Messages,
        profile: &Structure,
        parent: &Definition,
        child: &Child,
    ) -> Result<bool> {
        let mut ok = true;
        if child.el.tree.is_unread(child.el.id) {
            return Ok(true);
        }
        if let Some(definition) = &child.definition {
            for definition in [Some(definition), child.slice.as_ref()].into_iter().flatten() {
                let against = || format!("{}#{}", profile.versioned_url(), definition.shown_id());
                let check = |m: &mut Messages| self.check_child_by(visit, m, profile, parent, child, definition);
                ok &= self.go_on_after(m, child.place(), against, check)?;
            }
        }
        Ok(ok)
    }

    /// Remembers what a definition says about using an element.
    fn note_support(&self, profile: &Structure, child: &Child, definition: &ElementDefinition) {
        let must = definition.must_support || child.slice.as_ref().is_some_and(|s| s.must_support);
        let mut state = self.state.borrow_mut();
        let key = child.el.key();
        if must {
            state.supported.insert(key, true);
        } else if !state.supported.contains_key(&key) && !profile.elements_or_none().iter().any(|e| e.must_support) {
            state.supported.insert(key, false);
        }
        if definition.fixed().is_some() || definition.pattern().is_some() {
            state.given.insert(key);
        }
    }

    /// Hints at elements that are used although no profile says that they must be supported.
    pub(super) fn hint_unsupported(&self, m: &mut Messages, el: &El, path: &Rc<Path>) {
        // Java takes off the name and one more character.
        let inside = |name: &str| {
            let end = el.path.len().saturating_sub(name.len() + 1);
            el.path.get(..end).is_some_and(|p| p.contains('.'))
        };
        if matches!(&*el.name, "id" | "text") && !inside(&el.name) {
            return;
        }
        let (supported, given) = {
            let state = self.state.borrow();
            (state.supported.get(&el.key()).copied(), state.given.contains(&el.key()))
        };
        if given {
            return;
        }
        if el.path.contains('.') {
            let structure = el.property.structure.versioned_url();
            hint!(m, "informational", path, supported.is_some(), "MustSupport_VAL_MustSupport", &el.name, structure);
            if supported != Some(true) {
                return;
            }
        }
        let (mut before, mut count) = (String::new(), 0);
        for child in el.all_children() {
            count = if child.name == before { count + 1 } else { 1 };
            before = child.name.clone();
            let place = path.push(&self.context, child.clone(), Some(count), None, None);
            self.hint_unsupported(m, &child, &place);
        }
    }

    fn check_child_by(
        &self,
        visit: &Visit,
        m: &mut Messages,
        profile: &Structure,
        parent: &Definition,
        child: &Child,
        definition: &Definition,
    ) -> Result<bool> {
        let mut ok = true;
        let main = child.definition.as_ref().unwrap_or(definition);
        if self.settings.hint_about_unsupported {
            self.note_support(profile, child, main);
        }
        let mut found = self.type_of_child(visit, m, profile, child, definition, &mut ok)?;
        let mut definition = definition.clone();
        if let Some(path) = found.name.as_ref().and_then(|t| t.strip_prefix('@')) {
            let element = profile.elements_or_none().iter().find(|e| e.path == path).cloned();
            definition = element.ok_or_else(|| Failure::from(format!("no element {path}")))?;
            found.name = None;
        }
        let count = child.count.or((main.base_max.as_deref() == Some("*")).then_some(0));
        let type_root = match &found.name {
            None => found.referenced.clone(),
            Some(name) => self.type_root(name, &definition, profile)?,
        };
        let (el, context) = (&child.el, &self.context);
        let path = visit.path.push(context, el.clone(), count, Some(definition.clone()), type_root.as_deref());
        // The two paths can differ: when a choice of types is given twice, that of the child has an
        // index (`value[1].ofType(string)`), and the literal one the name as it is
        // (`valueString[1]`). Java only asserts that they are the same, and goes on: messages about
        // the value of the child have the path of the child, invariants and what is inside it the
        // literal one.

        let invariants = found.referenced.as_ref().unwrap_or(&definition);
        ok &= self.check_invariants(visit.scope, m, &path.literal(), profile, invariants, &visit.resource, el)?;
        let mut outlook = Outlook { is_concept: false, check_display: true, extension: None, is_validated: false };
        let here = Visit {
            el: el.clone(),
            path: path.clone(),
            type_name: found.name.clone(),
            in_concept: false,
            check_display: true,
            extension: None,
            ..visit.clone()
        };
        match &found.name {
            Some(name) => {
                ok &= self.check_by_type(visit, m, profile, parent, child, &definition, name, &path, &mut outlook)?
            }
            None => ok &= self.validate_element(&here, m, profile, &definition)?,
        }
        let here = Visit {
            in_concept: outlook.is_concept,
            check_display: outlook.check_display,
            extension: outlook.extension.clone(),
            ..here
        };
        ok &= self.apply_type_profiles(&here, m, profile, child, &definition, &found, &outlook)?;
        Ok(ok)
    }

    /// Works out the type of a child, and checks that it is what the definition says.
    fn type_of_child(
        &self,
        visit: &Visit,
        m: &mut Messages,
        profile: &Structure,
        child: &Child,
        definition: &Definition,
        ok: &mut bool,
    ) -> Result<ChildType> {
        let types = &definition.types;
        let el = &child.el;
        let clear = |t: &TypeRef| match unclear_code_in_use(&t.source) {
            Some((text, true)) => Err(Failure::Fatal(text)),
            Some((text, false)) => Err(Failure::Exception(text)),
            None => Ok(()),
        };
        types.first().map_or(Ok(()), clear)?;
        let first = types.first().map(|t| t.code.as_str());
        let is_abstract = matches!(first, Some("Element" | "BackboneElement"));
        let is_choice = types.len() > 1 || first == Some("*");
        let is_cda_choice = profile.url.starts_with(CDA_ROOT) && el.rare.explicit_type.is_some();
        let mut found = ChildType::default();
        if let (Some(code), false, false, false) = (first, is_choice, is_abstract, is_cda_choice) {
            found.name = self.check_declared_type(visit, m, profile, child, definition, code, ok);
            found.profiles.extend(with_value(&types[0].profiles).cloned());
        } else if first == Some("*") && types.len() == 1 {
            // The name should end in [x], but Java cuts off the last three characters whatever they are.
            let start = definition.tail().chars().count().saturating_sub(3);
            let suffix = el.name.char_indices().nth(start).map_or("", |(at, _)| &el.name[at..]);
            let primitive = self.context.is_primitive(suffix);
            found.name = Some(if primitive { uncapitalize(suffix) } else { suffix.to_string() });
            found.profiles.extend(with_value(&types[0].profiles).cloned());
        } else if types.len() > 1 || is_cda_choice {
            let is_named = !is_cda_choice && !is_typed_by_attribute(definition) && !el.is_resource(&self.context);
            if is_named {
                types.iter().try_for_each(clear)?;
            }
            self.chosen_type(m, visit, child, definition, is_cda_choice, &mut found, ok);
        } else if let Some(reference) = definition.stated_reference() {
            let target = profile.elements_or_none().iter().find(|e| reference.strip_prefix('#') == Some(&e.id));
            found.referenced = target.cloned();
        } else if is_abstract {
            if let Some(url) = with_value(&types[0].profiles[..types[0].profiles.len().min(1)]).next() {
                found.profiles.push(match types[0].profile_extension(0, ext::PROFILE_ELEMENT) {
                    Some(id) => format!("{url}#{id}"),
                    None => url.clone(),
                });
            }
        }
        Ok(found)
    }

    /// Compares the child's type with the only one that is declared.
    #[allow(clippy::too_many_arguments)]
    fn check_declared_type(
        &self,
        visit: &Visit,
        m: &mut Messages,
        profile: &Structure,
        child: &Child,
        definition: &ElementDefinition,
        code: &str,
        ok: &mut bool,
    ) -> Option<String> {
        // A type without a code is none, but no content has it.
        let is_unknown = definition.types.first().is_some_and(TypeRef::is_unknown);
        let shown = if is_unknown { NULL } else { code };
        let declared = is_absolute_url(code).then(|| self.fetch_type(code)).flatten();
        let name = declared.as_ref().map_or(code, |sd| sd.simple_type());
        let actual = child.el.fhir_type(&self.context);
        if actual == code {
            return Some(actual).filter(|_| !is_unknown);
        }
        let is_abstract = self.fetch_type(code).is_some_and(|sd| sd.is_abstract);
        let id = "Extension_PROF_Type";
        let at = (&visit.el, &child.path);
        let versioned = profile.versioned_url();
        if definition.path.ends_with("[x]") {
            if visit.extension.as_deref().is_some_and(|u| !super::text::is_absolute(u)) {
                *ok &= rule!(m, "structure", at, false, id, versioned, shown, &actual);
            } else if !is_abstract && profile.type_name != "Extension" {
                *ok &= rule!(m, "structure", at, actual == name, id, versioned, shown, &actual);
            }
        } else if !is_abstract {
            // R4 definitions disagree about whether element ids are strings.
            let ids = |t: &str| t == "string" || t == "id";
            let same = actual == name || (ids(code) && ids(&actual));
            *ok &= rule!(m, "structure", at, same, id, versioned, shown, &actual);
        } else if !self.is_resource_type(code) {
            return Some(actual);
        }
        Some(code.to_string()).filter(|_| !is_unknown)
    }

    /// Whether this is the name of a resource type.
    pub(super) fn is_resource_type(&self, name: &str) -> bool {
        self.fetch_type(name).is_some_and(|sd| sd.kind == SdKind::Resource)
    }

    #[allow(clippy::too_many_arguments)]
    fn chosen_type(
        &self,
        m: &mut Messages,
        visit: &Visit,
        child: &Child,
        definition: &ElementDefinition,
        is_cda: bool,
        found: &mut ChildType,
        ok: &mut bool,
    ) {
        let el = &child.el;
        if is_cda {
            found.name = el.rare.explicit_type.clone();
        } else if is_typed_by_attribute(definition) || el.is_resource(&self.context) {
            found.name = el.type_name.clone().or_else(|| Some(el.fhir_type(&self.context)).filter(|t| !t.is_empty()));
        } else {
            let base = definition.tail().strip_suffix("[x]").unwrap_or_default();
            let suffix = el.name.strip_prefix(base).unwrap_or_default();
            for t in &definition.types {
                if super::text::capitalize(&t.code) == suffix {
                    found.name = Some(t.code.clone());
                    if t.code != "Reference" {
                        // JAVA-BUG(first-profile-of-a-type): only the first profile of the type counts. Right would be
                        // all of them, as for an element with one type.
                        found.profiles.extend(with_value(&t.profiles[..t.profiles.len().min(1)]).cloned());
                    }
                }
            }
        }
        if found.name.is_none() {
            // JAVA-BUG(value-instead-of-a-reference): right would be an error, unless all types are references.
            if definition.types.first().is_some_and(|t| t.code == "Reference") {
                found.name = Some("Reference".into());
            } else {
                let codes: Vec<&str> = definition.types.iter().map(|t| t.code.as_str()).filter(|c| !c.is_empty()).collect();
                let id = "Validation_VAL_Profile_NoType";
                *ok &= rule!(m, "structure", (el, visit.path.literal()), false, id, &el.name, codes.join(", "));
            }
        }
    }

    /// The first element of the definition of the child's type.
    fn type_root(&self, name: &str, definition: &ElementDefinition, profile: &Structure) -> Result<Option<Definition>> {
        for t in &definition.types {
            let Some(sd) = self.find_profile(&type_url(&t.code), Some(profile)) else { continue };
            if (sd.type_name == name || sd.url == name) && !sd.lacks_snapshot() {
                return Ok(sd.root_or_none().cloned());
            }
            if let Some(actual) = self.fetch_type(name) {
                for a in self.lineage(actual.clone()) {
                    if Arc::ptr_eq(&a?, &sd) {
                        return Ok(actual.root_or_none().cloned());
                    }
                }
            }
        }
        Ok(None)
    }

    /// Checks that depend on the type of a child.
    #[allow(clippy::too_many_arguments)]
    fn check_by_type(
        &self,
        visit: &Visit,
        m: &mut Messages,
        profile: &Structure,
        parent: &Definition,
        child: &Child,
        definition: &Definition,
        name: &str,
        path: &Rc<Path>,
        outlook: &mut Outlook,
    ) -> Result<bool> {
        let (el, step, scope) = (&child.el, &child.path, visit.scope);
        if self.context.is_primitive(name) {
            return self.check_primitive(scope, m, step, name, definition, el, profile, path, &visit.path);
        }
        let mut ok = self.check_definition_values(m, step, el, definition, profile, parent.shown_id())?;
        ok &= match name {
            "Identifier" => self.check_identifier(m, step, el),
            "Coding" => {
                let (in_concept, display) = (visit.in_concept, visit.check_display);
                self.check_coding(m, step, el, profile, definition, in_concept, display, path)?
            }
            // JAVA-BUG(units-of-a-duration): `Age`, `Count`, `Distance` and `Duration` are missing here.
            "Quantity" => self.check_quantity(m, step, el, profile, definition, path)?,
            "Attachment" => self.check_attachment(m, step, el, definition, path)?,
            // JAVA-BUG(binding-of-a-codeable-reference): `CodeableReference` is missing here.
            "CodeableConcept" => {
                outlook.is_concept = true;
                let (ok, display) = self.check_concept(m, step, el, profile, definition, path)?;
                outlook.check_display = display;
                ok
            }
            "Narrative" => self.check_narrative(m, step, el, &visit.resource, profile, definition, path)?,
            "Reference" => self.check_reference(scope, m, step, el, profile, definition, path)?,
            "Extension" => self.check_extension_child(visit, m, profile, child, definition, path, outlook)?,
            _ if name == "Resource" || self.is_resource_type(name) => {
                outlook.is_validated = true;
                let id = self.id_rule(&visit.el, child.definition.as_ref().unwrap_or(definition), step)?;
                self.validate_nested(scope, m, el, definition, path, step, id, profile)?
            }
            _ if is_absolute_url(name) => {
                let (ok, is_concept) =
                    self.check_cda_type(visit, m, profile, definition, &child.el, step, name, path)?;
                outlook.is_concept |= is_concept;
                ok
            }
            _ => true,
        };
        Ok(ok)
    }

    #[allow(clippy::too_many_arguments)]
    fn check_extension_child(
        &self,
        visit: &Visit,
        m: &mut Messages,
        profile: &Structure,
        child: &Child,
        definition: &Definition,
        path: &Rc<Path>,
        outlook: &mut Outlook,
    ) -> Result<bool> {
        let step = child.path.as_str();
        let url = child.el.child("url");
        if !rule!(m, "invalid", step, url.is_some(), "Extension_EXT_Url_NotFound") {
            return Ok(false);
        }
        outlook.extension = url.and_then(|u| u.primitive_value());
        let url = outlook.extension.clone().unwrap_or_default();
        let is_complete = visit.extension.is_some() || is_absolute_url(&url);
        if !rule!(m, "invalid", step, !url.is_empty(), "Extension_EXT_Url_NotFound")
            || !rule!(m, "invalid", step, is_complete, "Extension_EXT_URL_Absolute")
        {
            return Ok(false);
        }
        self.check_extension(visit, m, step, &child.el, definition, profile, path, &url)
    }

    /// Validates a child against the definition of its type, or the profiles given for it, and
    /// then against what this profile says about its children.
    #[allow(clippy::too_many_arguments)]
    fn apply_type_profiles(
        &self,
        here: &Visit,
        m: &mut Messages,
        profile: &Structure,
        child: &Child,
        definition: &Definition,
        found: &ChildType,
        outlook: &Outlook,
    ) -> Result<bool> {
        let mut ok = true;
        let at = || (&child.el, &child.path);
        let mut is_validated = outlook.is_validated;
        let (sd, element) = match found.profiles.as_slice() {
            [] => {
                let Some(name) = &found.name else { return Ok(ok) };
                let sd = self.profile_for_type(name, definition, profile)?;
                ok &= rule!(m, "structure", at(), sd.is_some(), "Validation_VAL_NoType", name);
                (sd, None)
            }
            [reference] => {
                let (url, element) = split_reference(reference);
                let sd = self.find_profile(url, Some(profile));
                ok &= rule!(m, "structure", at(), sd.is_some(), "Validation_VAL_Unknown_Profile", reference);
                (sd, element)
            }
            _ => {
                is_validated = true;
                let (sd, element) = self.check_profile_choice(here, m, profile, child, &found.profiles, &mut ok)?;
                (sd, element)
            }
        };
        let Some(sd) = sd else { return Ok(ok) };
        if sd.lacks_snapshot() {
            let parent = here.path.parent.clone().unwrap_or_else(|| here.path.clone());
            rule!(m, "invalid", &parent, false, "SNAPSHOT_IS_EMPTY", sd.versioned_url());
            return Ok(ok);
        }
        let is_entry = matches!(
            child.el.special,
            Some(Special::BundleEntry | Special::BundleOutcome | Special::Parameter)
        );
        let resource = if is_entry { child.el.clone() } else { here.resource.clone() };
        if !is_validated {
            if is_entry {
                here.path.reset_ids();
            }
            let visit = Visit { resource: resource.clone(), ..here.clone() };
            ok &= self.validate_element(&visit, m, &sd, &element_of(&sd, element)?)?;
        }
        if has_own_children(profile, definition) {
            let scope = match child.el.special {
                _ if is_entry => Some(here.scope.for_entry(child.el.clone(), None)),
                Some(Special::Contained) => Some(here.scope.for_contained(child.el.clone())),
                _ => None,
            };
            if let Some(scope) = &scope {
                self.note_resource(scope);
            }
            let resource = if scope.is_some() { child.el.clone() } else { resource };
            let visit = Visit { scope: scope.as_ref().unwrap_or(here.scope), resource, ..here.clone() };
            ok &= self.validate_element(&visit, m, profile, definition)?;
        }
        Ok(ok)
    }

    /// The structure to use for a type, given the types that the definition allows.
    fn profile_for_type(&self, name: &str, definition: &ElementDefinition, source: &Structure) -> Result<Option<Structure>> {
        for t in &definition.types {
            let Some(sd) = self.find_profile(&type_url(&t.code), Some(source)) else { continue };
            let sd = sd.for_content();
            if (sd.type_tail() == name || sd.url == name) && !sd.lacks_snapshot() {
                return Ok(Some(sd));
            }
            if sd.is_abstract || sd.url.starts_with(CDA_ROOT) {
                let Some(actual) = self.fetch_type(name) else { return Ok(None) };
                for a in self.lineage(actual.clone()) {
                    if a?.base.as_deref().and_then(|b| b.split('|').next()) == Some(&sd.url) {
                        return Ok(Some(actual));
                    }
                }
            }
        }
        Ok(None)
    }

    /// Validates against several profiles, one of which has to match. As in Java, gives the last
    /// one, whose rules about children are checked in any case.
    fn check_profile_choice<'p>(
        &self,
        here: &Visit,
        m: &mut Messages,
        profile: &Structure,
        child: &Child,
        profiles: &'p [String],
        ok: &mut bool,
    ) -> Result<(Option<Structure>, Option<&'p str>)> {
        let at = || (&child.el, &child.path);
        let (mut good, mut bad) = (Vec::new(), Vec::new());
        let mut last = (None, None);
        for reference in profiles {
            let (_, element) = split_reference(reference);
            let sd = self.find_profile(reference, Some(profile));
            last = (sd.clone(), element);
            if !rule!(m, "structure", at(), sd.is_some(), "Validation_VAL_Unknown_Profile", reference) {
                *ok = false;
                continue;
            }
            let Some(sd) = sd else { continue };
            let id = "Validation_VAL_Profile_NoSnapshot";
            if !rule!(m, "structure", at(), !sd.lacks_snapshot(), id, reference) {
                *ok = false;
                continue;
            }
            let mut own = m.fork();
            self.validate_element(here, &mut own, &sd, &element_of(&sd, element)?)?;
            let list = if own.has_errors() { &mut bad } else { &mut good };
            // Java has one place for each.
            list.retain(|t: &Tried| t.0 != *reference);
            list.push((reference.clone(), sd, own.list.into_vec()));
        }
        match good.len() {
            1 => m.list.extend(good.remove(0).2),
            0 => {
                let mut sorted = profiles.to_vec();
                sorted.sort();
                let id = "Validation_VAL_Profile_NoMatch";
                *ok &= rule!(m, "structure", at(), false, id, sorted.join(", "));
                // Java looks up each of them once more, and goes on with one of these, which has a snapshot.
                last.0 = bad.first().map(|t| t.1.clone()).or(last.0);
                m.list.extend(self.explained(bad));
            }
            n => {
                let mut names: Vec<String> = good.iter().map(|g| g.0.clone()).collect();
                names.sort();
                let id = "Validation_VAL_Profile_MultipleMatches";
                warning_plural!(m, "structure", at(), false, n, id, names.join(", "));
                last.0 = good.first().map(|t| t.1.clone()).or(last.0);
                m.list.extend(self.explained(good));
            }
        }
        Ok(last)
    }
}

fn is_typed_by_attribute(definition: &ElementDefinition) -> bool {
    definition.representation.iter().any(|r| r == "typeAttr")
}

/// The profiles of a type, without those that have no value.
fn with_value(profiles: &[String]) -> impl Iterator<Item = &String> {
    profiles.iter().filter(|p| *p != NULL)
}

pub(super) type Tried = (String, Structure, Vec<ValidationMessage>);

impl Validator {
    /// The messages from several profiles, each with the profile it is about.
    pub(super) fn explained(&self, tried: Vec<Tried>) -> Vec<ValidationMessage> {
        let urls = crate::fhirpath::text::hash_order(tried.iter().map(|t| t.0.clone()).collect());
        let ordered = urls.iter().filter_map(|url| tried.iter().find(|t| t.0 == *url));
        let mut all: Vec<ValidationMessage> = Vec::new();
        for (_, sd, list) in ordered {
            let name = sd.source.get("name").and_then(|n| n.primitive_text()).unwrap_or(NULL);
            let note = format!(" (validating against {} [{name}])", sd.versioned_url());
            for x in list {
                let mut x = x.clone();
                match x.shared {
                    // JAVA-BUG(message-changed-afterwards): the note is added to a message that may also be among those
                    // from before, which then changes there too. Right would be to add it to a copy.
                    Some(id) => self.state.borrow_mut().annotate(id, &note),
                    None => x.text += &note,
                }
                all.push(x);
            }
        }
        self.add_notes(&mut all);
        all
    }
}

fn split_reference(reference: &str) -> (&str, Option<&str>) {
    reference.split_once('#').map_or((reference, None), |(url, id)| (url, Some(id)))
}

fn element_of(sd: &Structure, id: Option<&str>) -> Result<Definition> {
    let found = match id {
        None => sd.root_or_none(),
        Some(id) => sd.element_by_id(id),
    };
    found.cloned().ok_or_else(|| msg!("Unable_to_find_element_with_id_", id).into())
}

/// Whether the profile describes children of the element rather than leaving them to its type.
fn has_own_children(profile: &Structure, definition: &ElementDefinition) -> bool {
    let next = profile.index_of(definition).map_or(0, |i| i + 1);
    let next = profile.elements_or_none().get(next);
    next.is_some_and(|n| n.path != definition.path && n.path.starts_with(&definition.path))
}

fn profile_style(sd: &Structure) -> Option<&str> {
    crate::definitions::extension_text(&sd.source, PROFILE_STYLE)
}
