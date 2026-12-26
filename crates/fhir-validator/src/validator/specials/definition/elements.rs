//! Element definitions, in a differential or a snapshot.

use super::super::super::fixed::Fixed;
use super::super::super::node::El;
use super::super::super::path::Path;
use super::super::super::report::Messages;
use super::super::super::text::java_list;
use super::super::super::{Failure, Result, Validator};
use crate::validator::nulls::null_pointer;
use super::constraints::KnownInvariants;
use super::{element_by_path, Checking, Subject};
use crate::definitions::{ext, StructureDefinition};
use crate::fhirpath::text::hash_order;
use crate::snapshot::type_characteristics;
use crate::{context, hint, msg, rule, warning};
use std::collections::HashMap;
use std::rc::Rc;

const MIN_LENGTH: &str = "http://hl7.org/fhir/StructureDefinition/minLength";
const MAX_DECIMALS: &str = "http://hl7.org/fhir/StructureDefinition/maxDecimalPlaces";
const MAX_SIZE: &str = "http://hl7.org/fhir/StructureDefinition/maxSize";
const MUST_SUPPORT: &str = "http://hl7.org/fhir/StructureDefinition/elementdefinition-type-must-support";
const CONTENT_PROFILE: &str = "http://hl7.org/fhir/StructureDefinition/contentReferenceProfile";

/// Constraints that need a type to have some characteristic, and their names in messages.
const LIMITS: [(&str, &str, &str); 7] = [
    ("binding", "can-bind", "Binding"),
    ("maxLength", "has-length", "MaxLength"),
    (MIN_LENGTH, "has-length", "MinLength Extension"),
    ("minValue", "has-range", "MinValue"),
    ("maxValue", "has-range", "MaxValue"),
    (MAX_DECIMALS, "is-continuous", "Max Decimal Places Extension"),
    (MAX_SIZE, "has-size", "Max Size"),
];

/// The elements of a differential or a snapshot.
pub struct Elements<'a> {
    pub is_snapshot: bool,
    has_snapshot: bool,
    pub list: Vec<El>,
    /// Of each in the list; empty if there is none.
    paths: Vec<String>,
    /// Where each is in the list, by the node, and where each path is, in the order of the list.
    places: HashMap<usize, usize>,
    by_path: HashMap<String, Vec<usize>>,
    /// For a snapshot: the elements of the differential by id.
    stated: Option<&'a HashMap<String, El>>,
}

impl<'a> Elements<'a> {
    pub fn of_differential(el: &El, has_snapshot: bool) -> Elements<'static> {
        Elements::new(false, has_snapshot, el, None)
    }

    pub fn of_snapshot(el: &El, stated: &'a HashMap<String, El>) -> Elements<'a> {
        Elements::new(true, true, el, Some(stated))
    }

    fn new(is_snapshot: bool, has_snapshot: bool, el: &El, stated: Option<&'a HashMap<String, El>>) -> Elements<'a> {
        let list = el.children_named("element");
        let paths: Vec<String> = list.iter().map(|e| e.text("path").unwrap_or_default()).collect();
        let places = list.iter().enumerate().map(|(i, e)| (e.id, i)).collect();
        let mut by_path: HashMap<String, Vec<usize>> = HashMap::new();
        for (i, path) in paths.iter().enumerate() {
            by_path.entry(path.clone()).or_default().push(i);
        }
        Elements { is_snapshot, has_snapshot, list, paths, places, by_path, stated }
    }

    fn position(&self, el: &El) -> Option<usize> {
        self.places.get(&el.id).copied()
    }

    /// The closest earlier element that this one is somewhere inside of.
    pub fn parent(&self, el: &El) -> Option<El> {
        let path = el.text("path")?;
        let own = self.position(el)?;
        let last_before = |(dot, _): (usize, &str)| {
            let places = self.by_path.get(&path[..dot])?;
            places[..places.partition_point(|p| *p < own)].last().copied()
        };
        let at = path.match_indices('.').filter_map(last_before).max()?;
        Some(self.list[at].clone())
    }

    /// Whether the list goes on to the content of this element. Its slices are passed over.
    pub fn has_children(&self, el: &El) -> bool {
        let (Some(at), Some(path)) = (self.position(el), el.text("path")) else { return false };
        let mut paths = self.paths[at + 1..].iter();
        paths.find(|p| **p != path).is_some_and(|p| p.strip_prefix(&path).is_some_and(|r| r.starts_with('.')))
    }

    /// The element of the differential with the same id.
    fn stated(&self, el: &El) -> Option<&El> {
        self.stated?.get(&el.text("id")?)
    }
}

/// Whether an element has a property, or an extension if the name is a URL.
fn has(el: &El, name: &str) -> bool {
    if name.starts_with("http") { el.has_extension(name) } else { el.has_child(name) }
}

/// Types in the order that Java's `HashSet` lists them.
fn type_set(types: &[String]) -> String {
    java_list(&hash_order(types.to_vec()))
}

pub(super) fn type_code(el: &El) -> Option<String> {
    let stated = el.any_extension(ext::FHIR_TYPE).and_then(|e| e.child("value"));
    stated.map_or_else(|| el.text("code"), |v| v.primitive_value()).filter(|c| !c.is_empty())
}

fn has_must_support(t: &El) -> bool {
    let marked = |e: &El| e.plain_extensions(MUST_SUPPORT).first().and_then(|e| e.text("value")).as_deref() == Some("true");
    marked(t) || ["profile", "targetProfile"].iter().any(|n| t.children_named(n).iter().any(marked))
}

fn is_type_slicing(slicing: &El) -> bool {
    slicing.children_named("discriminator").iter().any(|d| {
        d.text("type").as_deref() == Some("type") && d.text("path").as_deref() == Some("$this")
    })
}

impl Validator {
    pub(super) fn check_elements(&self, m: &mut Messages, s: &Subject, elements: &Elements, path: &Rc<Path>) -> Result<bool> {
        let mut known = KnownInvariants::new();
        let mut ok = true;
        for (i, element) in elements.list.iter().enumerate() {
            crate::budget::look();
            let place = path.push(&self.context, element.clone(), Some(i), None, None);
            // What Java catches ends the check of the whole definition, with its message for that.
            let mut caught = None;
            let mut check = |m: &mut Messages| self.check_element_definition(m, s, elements, element, &place, &mut known);
            let check = |m: &mut Messages| match context::if_clear(|| check(m)) {
                Err(e @ (Failure::Exception(_) | Failure::Thrown(..))) => {
                    caught = Some(e);
                    Ok(true)
                }
                result => result,
            };
            // Own text: part of the message about a check that broke off, of which Java has none.
            let name = || format!("the rules for the element {}", element.text("id").or_else(|| element.text("path")).unwrap_or_default());
            ok &= self.go_on_after(m, &place, name, check)?;
            if let Some(e) = caught {
                return Err(e);
            }
        }
        Ok(ok)
    }

    fn check_element_definition(
        &self,
        m: &mut Messages,
        s: &Subject,
        elements: &Elements,
        element: &El,
        place: &Rc<Path>,
        known: &mut KnownInvariants,
    ) -> Result<bool> {
        let at = place.literal();
        let at = &*at;
        let is_snapshot = elements.is_snapshot;
        let path = element.text("path");
        let path = path.ok_or_else(|| Failure::Exception("Unable to process Element: no path provided".into()))?;
        let is_root = !path.contains('.');
        let type_name = s.sd.simple_type();
        let mut ok = true;

        let fits = self.stated_simple_type(&s.sd).is_none()
            || path.strip_prefix(type_name).is_some_and(|rest| rest.is_empty() || rest.starts_with('.'));
        ok &= rule!(m, "not-found", at, fits, "SD_PATH_TYPE_MISMATCH", type_name, &path);
        if !is_snapshot {
            let fits = !is_root || !element.has_child("slicing");
            ok &= rule!(m, "invalid", at, fits, "SD_NO_SLICING_ON_ROOT", &path);
        }
        // On an extension, this says what it means if the extension is not there.
        let allowed = path == "Extension" || path.ends_with(".extension");
        let fits = is_snapshot || !s.constraint || !element.has_child("meaningWhenMissing") || allowed;
        ok &= rule!(m, "not-found", at, fits, "SD_ELEMENT_NOT_IN_CONSTRAINT", "meaningWhenMissing", &path);
        if !is_snapshot && is_root {
            ok &= check_root(m, s, element, at, &path)?;
        }
        // The snapshot generator checks the differentials of profiles.
        if !is_root && (is_snapshot || !s.constraint) {
            ok &= self.check_defined_by_type(m, elements, element, at, &path)?;
        }
        if let Some(slicing) = element.child("slicing") {
            ok &= self.check_slicing(m, elements, element, &slicing, place, &path)?;
        }
        if !is_snapshot {
            ok &= self.check_inherited_value(m, s, element, place, &path)?;
        }
        let mut types = Types::default();
        if is_root {
            types.codes.push(path.clone());
            types.add(type_characteristics_by_name(&path));
        }
        ok &= self.check_types(m, s, elements, element, place, &path, &mut types)?;
        ok &= self.check_type_limits(m, s, elements, element, place, &path, &types)?;
        if is_snapshot && element.id_text().is_some_and(|id| id.contains('.')) {
            ok &= self.check_values(m, element, place, &types.codes);
        }
        if element.has_extension(CONTENT_PROFILE) && needs_content_profile_check(elements, element) {
            ok &= self.check_content_profile_reference(m, s, element, place, &path);
        }
        for (i, invariant) in element.children_named("constraint").iter().enumerate() {
            let place = place.push(&self.context, invariant.clone(), Some(i), None, None);
            ok &= self.check_constraint(m, s, elements, element, invariant, &place, known)?;
        }
        if is_snapshot {
            ok &= check_table(m, s, element, place, &path, is_root);
        }
        Ok(ok)
    }

    // ---- types

    #[allow(clippy::too_many_arguments)]
    fn check_types(
        &self,
        m: &mut Messages,
        s: &Subject,
        elements: &Elements,
        element: &El,
        place: &Rc<Path>,
        path: &str,
        types: &mut Types,
    ) -> Result<bool> {
        let at = place.literal();
        let at = &*at;
        let mut ok = true;
        let mut must_support = false;
        for t in element.children_named("type") {
            must_support |= has_must_support(&t);
            let Some(code) = type_code(&t) else {
                if t.has_child("code") && self.is_r4_plus() {
                    ok &= rule!(m, "invalid", at, false, "SD_NO_TYPE_CODE_ON_CODE", path, s.sd.id.as_ref());
                }
                continue;
            };
            if !types.codes.contains(&code) {
                types.codes.push(code.clone());
            }
            if let Some(sd) = self.fetch_named_type(&code) {
                self.check_type_arguments(m, s, at, &t, &code, &sd, path)?;
                let own = type_characteristics(&self.context, &code)?.unwrap_or_default();
                if !t.children_named("targetProfile").is_empty() {
                    let fits = own.iter().any(|c| c == "has-target");
                    let id = "SD_ILLEGAL_CHARACTERISTICS";
                    ok &= rule!(m, "business-rule", at, fits, id, "targetProfile", &code);
                }
                types.add(own.clone());
                if !types.by_code.iter().any(|(c, _)| *c == code) {
                    types.by_code.push((code, own));
                }
            }
            let place = place.push(&self.context, t.clone(), None, None, None);
            ok &= self.check_type_profiles(m, s, &t, &place, path)?;
        }
        if must_support {
            let marked = element.text("mustSupport").as_deref() == Some("true");
            if elements.is_snapshot {
                warning!(m, "exception", at, marked, "SD_NESTED_MUST_SUPPORT_SNAPSHOT", path);
            } else {
                let fits = elements.has_snapshot || marked;
                hint!(m, "exception", at, fits, "SD_NESTED_MUST_SUPPORT_DIFF", path);
            }
        }
        Ok(ok)
    }

    /// Checks constraints that only make sense for some types.
    #[allow(clippy::too_many_arguments)]
    fn check_type_limits(
        &self,
        m: &mut Messages,
        s: &Subject,
        elements: &Elements,
        element: &El,
        place: &Rc<Path>,
        path: &str,
        types: &Types,
    ) -> Result<bool> {
        let at = place.literal();
        let at = &*at;
        let mut ok = true;
        // Older generators copied these into every type slice, so there only what is stated counts.
        let type_slice = elements.is_snapshot && element.has_child("sliceName") && path.ends_with("[x]");
        let stated = elements.stated(element);
        let counts = |name: &str| !type_slice || stated.is_some_and(|e| has(e, name));
        for (name, wanted, label) in LIMITS {
            if !has(element, name) {
                continue;
            }
            if !types.codes.is_empty() && types.known && counts(name) {
                let fits = types.all.iter().any(|c| c == wanted);
                let id = "SD_ILLEGAL_CHARACTERISTICS";
                ok &= rule!(m, "business-rule", at, fits, id, label, type_set(&types.codes));
            }
            if name == "binding" {
                let binding = element.child("binding").expect("a binding");
                let place = place.push(&self.context, binding.clone(), None, None, None);
                ok &= self.check_binding(m, s, elements.is_snapshot, &binding, &place, &types.codes, path, counts(name))?;
            }
        }
        let is_slicer = element.child("slicing").is_some_and(|sl| is_type_slicing(&sl));
        if elements.is_snapshot && is_slicer && types.by_code.len() > 1 {
            let any = elements.stated.is_some_and(|d| !d.is_empty());
            let own = stated.filter(|_| any);
            for (name, wanted, label) in LIMITS {
                if !has(element, name) || (any && !own.is_some_and(|e| has(e, name))) {
                    continue;
                }
                let lacks = types.by_code.iter().filter(|(_, own)| !own.iter().any(|c| c == wanted));
                let lacks: Vec<&str> = lacks.map(|(code, _)| code.as_str()).collect();
                let some = !lacks.is_empty() && lacks.len() < types.by_code.len();
                let id = "SD_TYPE_SLICER_PARTIAL_CONSTRAINT";
                hint!(m, "business-rule", at, !some, id, label, path, lacks.join(", "));
            }
        }
        Ok(ok)
    }

    // ---- children

    /// The content of an element with an abstract type is a new type, so it can be anything.
    /// Otherwise it constrains the type, so it has to be something that the type defines.
    fn check_defined_by_type(&self, m: &mut Messages, elements: &Elements, element: &El, at: &str, path: &str) -> Result<bool> {
        let (above, name) = path.rsplit_once('.').unwrap_or(("", path));
        let parent = elements.parent(element).filter(|p| p.text("path").as_deref() == Some(above));
        let Some(parent) = parent else { return Ok(true) };
        let mut types = Vec::new();
        for t in parent.children_named("type") {
            match type_code(&t).and_then(|c| self.fetch_named_type(&c)) {
                Some(sd) if !sd.is_abstract => types.push(sd),
                _ => return Ok(true),
            }
        }
        let mut missing = Vec::new();
        for sd in &types {
            match self.type_defines(sd, name, 0)? {
                Some(true) => {}
                Some(false) => missing.push(sd.simple_type().to_string()),
                None => {
                    let id = "SD_CHILD_TYPE_UNCHECKABLE";
                    hint!(m, "informational", at, false, id, path, sd.versioned_url());
                }
            }
        }
        let id = "SD_CHILD_NOT_IN_TYPE";
        Ok(rule!(m, "invalid", at, missing.is_empty(), id, path, missing.join(", "), above))
    }

    /// `None` if that cannot be determined.
    fn type_defines(&self, sd: &StructureDefinition, name: &str, depth: usize) -> Result<Option<bool>> {
        if depth > 20 {
            return Ok(None);
        }
        let complete = !sd.lacks_snapshot();
        let list = if complete { sd.elements_or_none() } else { &sd.differential };
        let is_it = |tail: &str| {
            let of_choice = |stem| {
                name.strip_prefix(stem).is_some_and(|rest: &str| rest.starts_with(char::is_uppercase))
            };
            tail == name || tail.strip_suffix("[x]").is_some_and(of_choice)
        };
        let root = list.first().map_or("", |e| e.path.split('.').next().unwrap_or(&e.path));
        if list.first().is_some_and(|e| !e.has_path()) {
            return Err(null_pointer("String.contains(java.lang.CharSequence)", "\"root\""));
        }
        let mut found = false;
        for e in list.iter() {
            if !e.has_path() {
                return Err(null_pointer("String.startsWith(String)", "\"p\""));
            }
            let tail = e.path.strip_prefix(root).and_then(|t| t.strip_prefix('.'));
            if tail.is_some_and(|t| !t.contains('.') && is_it(t)) {
                found = true;
                break;
            }
        }
        if found || complete {
            return Ok(Some(found));
        }
        self.structure_base(sd)?.map_or(Ok(None), |base| self.type_defines(&base, name, depth + 1))
    }

    // ---- slicing

    fn check_slicing(
        &self,
        m: &mut Messages,
        elements: &Elements,
        element: &El,
        slicing: &El,
        place: &Rc<Path>,
        path: &str,
    ) -> Result<bool> {
        let mut ok = true;
        let place = place.push(&self.context, slicing.clone(), None, None, None);
        let type_name = path.split('.').next().unwrap_or(path);
        let sd = self.fetch_type(type_name);
        let definition = sd.as_ref().and_then(|sd| element_by_path(sd, path).cloned());
        if let Some(d) = &definition {
            let fits = d.max.as_deref() != Some("1") || d.path.contains("[x]");
            ok &= rule!(m, "not-found", &place, fits, "SD_PATH_NO_SLICING", path);
        }
        for d in &slicing.children_named("discriminator") {
            // JAVA-BUG(place-in-a-list): discriminators are not counted, so every message has the place of the first.
            // Right would be the place of each.
            let place = place.push(&self.context, d.clone(), Some(0), None, None);
            let kind = d.text("type");
            let current = kind.as_deref() != Some("pattern");
            if self.is_r5_plus() {
                warning!(m, "business-rule", &place, current, "SD_PATH_SLICING_DEPRECATED_R5", kind);
            } else {
                hint!(m, "business-rule", &place, current, "SD_PATH_SLICING_DEPRECATED", kind);
            }
            let (Some(sd), Some(_)) = (&sd, &definition) else { continue };
            let types = self.types_of_element(elements, element, Some(type_name), &sd.url)?;
            if types.is_empty() {
                continue;
            }
            let steps = d.text("path");
            let host = Checking { has_context: false };
            let source = steps.as_deref().unwrap_or_default();
            let checked = self.engine.parse(source, &host).and_then(|e| {
                self.engine.check_types(&e, Some("Resource"), Some(type_name), types, true, &host)
            });
            ok &= match self.caught(checked) {
                Ok(c) => rule!(m, "invalid", &place, !c.types.is_empty(), "SD_PATH_NOT_VALID", steps, path),
                Err(e) => rule!(m, "invalid", &place, false, "SD_PATH_ERROR", steps, path, e),
            };
        }
        Ok(ok)
    }

    // ---- fixed values and patterns

    /// Compares a fixed value or pattern with that of the base.
    fn check_inherited_value(&self, m: &mut Messages, s: &Subject, element: &El, place: &Rc<Path>, path: &str) -> Result<bool> {
        let (fixed, pattern) = (element.child("fixed"), element.child("pattern"));
        if fixed.is_none() && pattern.is_none() {
            return Ok(true);
        }
        // Java looks for the path among the ids, whatever the id of this element.
        let Some(base) = s.base.element_by_id(path) else { return Ok(true) };
        let push = |el: &El| place.push(&self.context, el.clone(), Some(0), None, None);
        if let Some(wanted) = base.fixed() {
            let Some(fixed) = fixed else { return Ok(true) };
            let (own, inherited) = (fixed.fhir_type(&self.context), wanted.type_name);
            let id = "SD_ELEMENT_FIXED_WRONG_TYPE";
            if !rule!(m, "invalid", &push(&fixed), own == inherited, id, &own, inherited) {
                return Ok(false);
            }
            let source = s.base.versioned_url();
            let context = msg!("SD_ELEMENT_REASON_DERIVED", &source);
            let from = Fixed { source: &source, is_pattern: false, context: &context };
            let _within = m.apart(false);
            return self.check_fixed(m, path, Some(&fixed), Some(wanted), &from, Some("fixed"), Some(element));
        }
        if let (Some(pattern), true) = (pattern, base.pattern().is_some()) {
            // JAVA-BUG(pattern-on-a-pattern): the base is asked for a fixed value, which it does not have if it has a
            // pattern. Right would be to compare the two patterns.
            let id = "SD_ELEMENT_PATTERN_NO_FIXED";
            return Ok(rule!(m, "invalid", &push(&pattern), false, id, pattern.fhir_type(&self.context)));
        }
        Ok(true)
    }

    /// Checks the types of values in a snapshot, and whether they make sense if the element repeats.
    fn check_values(&self, m: &mut Messages, element: &El, place: &Rc<Path>, codes: &[String]) -> bool {
        let id = element.id_text().unwrap_or_default();
        let at = place.literal();
        let fits = !codes.is_empty() || element.has_child("contentReference");
        if !rule!(m, "exception", &*at, fits, "SD_NO_TYPES_OR_CONTENTREF", &id) {
            return false;
        }
        let repeats = !matches!(element.text("max").as_deref(), Some("0" | "1"));
        let mut ok = true;
        for name in ["defaultValue", "fixed", "pattern"] {
            let Some(value) = element.child(name) else { continue };
            let at = place.push(&self.context, value.clone(), None, None, None).literal();
            let at = &*at;
            let type_name = value.fhir_type(&self.context);
            let fits = codes.contains(&type_name);
            let list = || type_set(codes);
            ok &= rule!(m, "exception", at, fits, "SD_VALUE_TYPE_IILEGAL", &id, name, &type_name, list());
            if name == "defaultValue" {
                continue;
            }
            hint!(m, "exception", at, !repeats, "SD_VALUE_TYPE_REPEAT_HINT", &id, name);
            if self.context.is_primitive(&type_name) {
                warning!(m, "exception", at, !repeats, "SD_VALUE_TYPE_REPEAT_WARNING_DOTNET", &id, name);
            } else if name == "fixed" {
                warning!(m, "exception", at, false, "SD_VALUE_COMPLEX_FIXED", type_name);
            }
        }
        ok
    }

    /// The value is `canonical#element id`.
    fn check_content_profile_reference(&self, m: &mut Messages, s: &Subject, element: &El, place: &Rc<Path>, path: &str) -> bool {
        let extension = element.extension(CONTENT_PROFILE).expect("the extension");
        // Java looks for its number among the usual extensions, where one that modifies the element is not.
        let index = element.children_named("extension").iter().position(|e| e.id == extension.id);
        let place = place.push(&self.context, extension.clone(), index, None, None);
        let reference = extension.child("value").and_then(|v| v.primitive_value());
        let id = element.text("id").unwrap_or_else(|| path.to_string());
        let own = s.sd.versioned_url();
        let parts = reference.as_deref().and_then(|r| r.split_once('#'));
        let Some((url, target_id)) = parts.filter(|(url, id)| !url.is_empty() && !id.is_empty()) else {
            return rule!(m, "invalid", &place, false, "CONTENT_REFERENCE_PROFILE_INVALID", reference, id, own);
        };
        let is_own = url == s.sd.url || url == own;
        let target = if is_own { Some(s.sd.clone()) } else { self.structure(Some(url)) };
        let Some(target) = target else {
            let text = "CONTENT_REFERENCE_PROFILE_UNKNOWN_PROFILE";
            return rule!(m, "not-found", &place, false, text, &reference, id, own, url);
        };
        if target.lacks_snapshot() {
            return true;
        }
        let found = target.element_by_id(target_id).is_some();
        let text = "CONTENT_REFERENCE_PROFILE_UNKNOWN_ELEMENT";
        rule!(m, "not-found", &place, found, text, &reference, id, own, target_id, target.versioned_url())
    }
}

/// What is known about the types of an element.
#[derive(Default)]
pub(super) struct Types {
    pub codes: Vec<String>,
    /// The characteristics of all types together.
    all: Vec<String>,
    /// Whether any type was found.
    known: bool,
    by_code: Vec<(String, Vec<String>)>,
}

impl Types {
    fn add(&mut self, characteristics: Vec<String>) {
        self.known = true;
        self.all.extend(characteristics);
    }
}

/// For the root of a structure, Java only looks at what it knows about types itself.
fn type_characteristics_by_name(name: &str) -> Vec<String> {
    crate::snapshot::known_characteristics(name).unwrap_or_default().split_whitespace().map(str::to_string).collect()
}

/// Where the differential and the snapshot say the same, the problem is only reported once.
fn needs_content_profile_check(elements: &Elements, element: &El) -> bool {
    let value = |e: &El| e.extension(CONTENT_PROFILE).map(|e| e.text("value"));
    !elements.is_snapshot || elements.stated(element).and_then(value).is_none_or(|v| Some(v) != value(element))
}

/// The root describes the type, not its use in some context, so some properties make no sense.
fn check_root(m: &mut Messages, s: &Subject, element: &El, at: &str, path: &str) -> Result<bool> {
    let is_extension = s.sd.simple_type() == "Extension";
    let mut prohibited = vec!["contentReference", "condition"];
    if !s.logical {
        if !is_extension && !s.constraint {
            prohibited.push("meaningWhenMissing");
        }
        prohibited.push("orderMeaning");
    }
    let mut ok = true;
    for name in prohibited {
        let absent = element.child(name).is_none();
        ok &= rule!(m, "invalid", at, absent, "SD_ROOT_PROHIBITED", name, path);
    }
    let Some(base) = s.base.root_or_none().filter(|_| s.constraint && !is_extension) else { return Ok(ok) };
    // Only a new type can change these.
    for (name, default) in [("isModifier", Some("false")), ("isModifierReason", None), ("isSummary", Some("false"))] {
        let Some(own) = element.child(name) else { continue };
        let inherited = base.source.get(name).and_then(|n| n.primitive_text());
        let value = own.value.clone();
        let same = value.is_some() && value.as_deref() == inherited.or(default);
        let shown = inherited.unwrap_or("(none)");
        ok &= rule!(m, "invalid", at, same, "SD_ROOT_CHANGED", name, path, value, shown);
    }
    Ok(ok)
}

/// The table in the specification that says which properties can be used where.
fn check_table(m: &mut Messages, s: &Subject, element: &El, place: &Rc<Path>, path: &str, is_root: bool) -> bool {
    const ROOT: [&str; 12] = [
        "sliceName", "slicing", "requirements", "nameReference", "defaultValue", "meaningWhenMissing", "fixed",
        "pattern", "example", "minValue", "maxValue", "maxLength",
    ];
    let is_type_only = |n: &&str| !matches!(*n, "meaningWhenMissing" | "maxLength");
    let (mode, required, prohibited): (&str, &[&str], Vec<&str>) = match (s.constraint, is_root) {
        (true, false) => return true,
        (true, true) => ("constraint", &[], ROOT.to_vec()),
        (false, true) => ("specialization", &[], ROOT.into_iter().filter(is_type_only).collect()),
        (false, false) => {
            let prohibited = vec!["sliceName", "fixed", "pattern", "minValue", "maxValue"];
            ("specialization", &["min", "max"], prohibited)
        }
    };
    let mut ok = true;
    // JAVA-BUG(what-a-root-may-not-have): the exact name is looked for, so choices such as `fixedUri` are not noticed.
    // Right would be to look for all names of the choice.
    for name in required {
        let present = !element.children_named(name).is_empty();
        ok &= rule!(m, "exception", place, present, "SD_TABLE_REQUIRED", *name, path, mode);
    }
    for name in prohibited {
        let absent = element.children_named(name).is_empty();
        ok &= rule!(m, "exception", place, absent, "SD_TABLE_PROHIBITED", name, path, mode);
    }
    ok
}
