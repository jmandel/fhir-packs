//! Deciding which slice an element belongs to.
//!
//! Java turns the discriminators of a slice into a FHIRPath expression, and the slice matches if it
//! holds. The expressions are built as Java does, because messages quote them.

use crate::characters::JavaText;
use super::children::{is_by_profile, slicing_hint};
use super::node::El;
use super::nulls::null_result;
use super::path::Path;
use super::report::{Messages, Place};
use super::scope::Scope;
use super::{Definition, Failure, Result, Structure, Validator};
use crate::definitions::{
    ext, BindingStrength, Discriminator, DiscriminatorKind, ElementDefinition, NULL,
};
use crate::fhirpath::discriminator::{Profiles, Typed};
use crate::fhirpath::node::Expression;
use crate::fhirpath::text::{escape_fhirpath, hash_order, uncapitalize};
use crate::fhirpath::{self, Focus};
use crate::json::Node;
use crate::message::{Explanations, Reason, ValidationMessage};
use crate::tree::{self, Choice};
use crate::{i18n, msg};
use std::fmt::Write;
use std::rc::Rc;
use std::sync::Arc;

/// What a slice's discriminators say about an element.
enum Test {
    Expression(String),
    /// The element's index has to be in this range.
    Position(u64, u64),
}

impl Validator {
    /// Whether an element is in the slice that `slice` defines. If not, says why in `info`.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn slice_matches(
        &self,
        scope: &Scope,
        info: &mut Vec<ValidationMessage>,
        el: &El,
        step: &str,
        sliced: &Definition,
        slices: &[Definition],
        slice: &Definition,
        profile: &Structure,
        path: &Rc<Path>,
        m: &Messages,
    ) -> Result<bool> {
        // JAVA-BUG(default-slice): right would be not to compare the slice `@default`, and to give it what is in none.
        let discriminators = sliced.slicing.as_ref().map_or(&[][..], |s| &s.discriminators);
        // JAVA-BUG(slicing-without-a-discriminator): right would be to say that this slicing cannot be decided.
        if discriminators.is_empty() {
            return Ok(false);
        }
        let key = Arc::as_ptr(slice) as usize;
        let known = self.state.borrow().slice_expressions.get(&key).map(|(_, e)| e.clone());
        let expression = match known {
            Some(e) => e,
            None => {
                let source = match self.slice_test(step, discriminators, slices, slice, profile)? {
                    Test::Expression(e) => e,
                    Test::Position(from, to) => {
                        let index = step.strip_suffix(']').and_then(|s| s.rsplit('[').next()?.parse().ok());
                        return Ok((from..to).contains(&index.unwrap_or(0)));
                    }
                };
                let fixed = super::invariants::fix_expression(&source, None, &self.context.version);
                let parsed = self.caught(self.parse(&fixed)).map_err(|e| {
                    let id = "Problem_processing_expression__in_profile__path__";
                    Failure::from(msg!(id, &source, profile.versioned_url(), step, e))
                })?;
                self.state.borrow_mut().slice_expressions.insert(key, (slice.clone(), parsed.clone()));
                parsed
            }
        };
        let scope = scope.for_slicing();
        if self.evaluate_slicing(&scope, el, step, profile, &expression)? {
            return Ok(true);
        }
        let mut notes = m.fork();
        let critical = is_by_profile(sliced);
        let at = || Place::from((el, step));
        let text = expression.text(expression.root);
        let rest = text.get(8..).unwrap_or_default().java_trim();
        let why = msg!("Does_not_match_slice_", slice.slice_name.as_deref(), rest);
        slicing_hint(&mut notes, "structure", at(), critical, why, Explanations::default(), Reason::Expression(text));
        for (url, messages) in scope.slice_records.iter().flat_map(|r| r.borrow().clone()) {
            let sd = self.find_profile(&url, Some(profile));
            let list = "";
            let reason = msg!("Profile__does_not_match_for__because_of_the_following_profile_issues__", &url, &*path.literal(), list);
            let name = sd.map_or(url, |sd| sd.versioned_url());
            let why = msg!("Details_for__matching_against_Profile_", &*path.literal(), name);
            slicing_hint(&mut notes, "structure", at(), critical, why, messages, Reason::Introduced(reason));
        }
        info.extend(notes.list);
        Ok(false)
    }

    pub(super) fn evaluate_slicing(
        &self,
        scope: &Scope,
        el: &El,
        step: &str,
        profile: &Structure,
        expression: &Expression,
    ) -> Result<bool> {
        let scope = scope.for_profile(profile.clone());
        let host = super::host::ScopeHost { validator: self, scope: &scope };
        let focus = Focus::new(el.item(), scope.resource.item(), scope.root.item());
        let result = self.caught(self.engine.evaluate_to_bool(expression, &focus, &host));
        result.map(|(holds, _)| holds).map_err(|e| {
            let id = "Problem_evaluating_slicing_expression_for_element_in_profile__path__fhirPath___";
            let text = expression.text(expression.root);
            msg!(id, profile.versioned_url(), step, text, e).into()
        })
    }

    fn slice_test(
        &self,
        step: &str,
        discriminators: &[Discriminator],
        slices: &[Definition],
        slice: &Definition,
        profile: &Structure,
    ) -> Result<Test> {
        let mut out = String::from("true");
        let mut any = false;
        let mut paths: Vec<&str> = Vec::new();
        for d in discriminators {
            crate::budget::look();
            let stated = d.path.as_deref().unwrap_or(NULL);
            if !paths.contains(&stated) {
                paths.push(stated);
            }
            let by_profile = d.kind == Some(DiscriminatorKind::Profile);
            let mut found = false;
            let mut discriminator = stated.to_string();
            for criteria in self.criteria(step, slice, d.path.as_deref(), profile, by_profile)? {
                found = true;
                if criteria.prohibited() {
                    let _ = write!(out, " and {discriminator}.empty()");
                } else if d.kind == Some(DiscriminatorKind::Position) {
                    // Here Java prints the list as it is.
                    let shown = super::text::java_list(&hash_order(paths.clone()));
                    let unusable = || no_match(discriminators, &shown, &hash_order(paths.clone()), slice, profile);
                    return position(slices, slice, discriminators.len()).ok_or_else(unusable);
                } else if d.kind == Some(DiscriminatorKind::Type) {
                    self.add_type_test(&mut out, &mut discriminator, &criteria, slice, profile)?;
                } else if by_profile {
                    add_profile_test(&mut out, &discriminator, &criteria, profile)?;
                } else if d.kind == Some(DiscriminatorKind::Exists) {
                    out += &match (criteria.min, criteria.max.as_deref()) {
                        (Some(1..), _) => format!(" and ({discriminator}.exists())"),
                        (_, Some("0")) => format!(" and ({discriminator}.exists().not())"),
                        _ => {
                            let id = "Discriminator__is_based_on_element_existence_but_slice__neither_sets_min1_or_max0";
                            return Err(msg!(id, &discriminator, slice.shown_id()).into());
                        }
                    };
                } else if let Some(fixed) = criteria.fixed() {
                    Builder { out: &mut out, slice }.fixed(&discriminator, &fixed)?;
                } else if let Some(pattern) = criteria.pattern() {
                    Builder { out: &mut out, slice }.pattern(&discriminator, &pattern)?;
                } else if let Some(set) = required_value_set(&criteria) {
                    let _ = write!(out, " and ({discriminator} memberOf '{set}')");
                } else {
                    found = false;
                }
                if found {
                    break;
                }
            }
            any |= found;
        }
        if !any {
            let paths = hash_order(paths);
            return Err(no_match(discriminators, &paths.join("|"), &paths, slice, profile));
        }
        Ok(Test::Expression(out))
    }

    /// Adds the test for a discriminator by type. The `[x]` part of its path is dropped from then on.
    fn add_type_test(
        &self,
        out: &mut String,
        discriminator: &mut String,
        criteria: &ElementDefinition,
        slice: &ElementDefinition,
        profile: &Structure,
    ) -> Result<()> {
        let has_no_types = || -> Failure {
            let id = "Discriminator__is_based_on_type_but_slice__in__has_no_types";
            msg!(id, &*discriminator, slice.shown_id(), profile.versioned_url()).into()
        };
        // JAVA-BUG(slice-by-a-profile-without-a-snapshot): a profile whose snapshot could not be made is taken to have
        // one empty element, whose path is null. Right would be an error that the profile has no snapshot.
        if criteria.path.is_empty() {
            let of = "org.hl7.fhir.model.core.ElementDefinition.getPath()";
            return Err(null_result("String.contains(java.lang.CharSequence)", of));
        }
        if !criteria.path.contains('[') && discriminator.contains('[') {
            discriminator.truncate(discriminator.find('[').unwrap_or_default());
            let last = discriminator.rsplit('.').next().unwrap_or_default().len();
            let name = self.type_in_expression(&criteria.path);
            let _ = write!(out, " and {discriminator} is {}", name.get(last..).unwrap_or_default());
        } else if criteria.types.len() <= 1 {
            let name = match criteria.types.first() {
                Some(t) => self.type_in_expression(&t.code),
                None if !criteria.path.contains('.') => self.type_in_expression(&criteria.path),
                None => return Err(has_no_types()),
            };
            if let Some(i) = discriminator.find('[') {
                discriminator.truncate(i);
            }
            let _ = write!(out, " and {discriminator} is {name}");
        } else {
            let tests = criteria.types.iter().map(|t| format!("{discriminator} is {}", self.type_in_expression(&t.code)));
            let _ = write!(out, " and ({})", tests.collect::<Vec<_>>().join(" or "));
        }
        Ok(())
    }

    /// A type name as FHIRPath needs it.
    fn type_in_expression(&self, name: &str) -> String {
        let tail = name.rsplit('/').next().unwrap_or(name);
        if name.starts_with("http://hl7.org/cda/stds/core/StructureDefinition/") {
            return match tail.contains('-') {
                true => format!("CDA.`{}`", tail.replace('-', "_")),
                false => format!("CDA.{tail}"),
            };
        }
        if super::text::is_absolute_url(name) {
            return tail.to_string();
        }
        let primitive = uncapitalize(name);
        if self.context.is_primitive(&primitive) { primitive } else { name.to_string() }
    }

    /// The definitions that a discriminator points to, in the profile and in those of the slice's
    /// types.
    fn criteria(
        &self,
        _step: &str,
        slice: &Definition,
        stated: Option<&str>,
        profile: &Structure,
        by_profile: bool,
    ) -> Result<Vec<Definition>> {
        let discriminator = stated.unwrap_or_default();
        if discriminator == "value" && slice.fixed().is_some() {
            return Ok(vec![slice.clone()]);
        }
        let mut path = discriminator;
        let mut stop_at_reference = false;
        if by_profile {
            // The profile is stated on the reference, not on its target.
            if path == "resolve()" {
                return Ok(vec![slice.clone()]);
            }
            if let Some(source) = path.strip_suffix(".resolve()") {
                (path, stop_at_reference) = (source, true);
            }
        }
        let path = super::invariants::fix_expression(path, None, &self.context.version);
        let e = self
            .caught(self.parse(&path))
            .map_err(|e| {
                Failure::from(msg!("DISCRIMINATOR_BAD_PATH", e, stated.map_or(NULL, |_| &path)))
            })?;
        let mut found = Vec::new();
        found.extend(self.engine.evaluate_definition(&e, profile, Typed::new(slice.clone()), profile, stop_at_reference, self)?);
        let mut sd = profile.clone();
        for t in &slice.types {
            if let Some(empty) = tree::primitives(&t.source, "profile").first().filter(|_| t.profiles.is_empty()) {
                let shown = format!("CanonicalType[{}]", empty.text().unwrap_or(NULL));
                return Err(Failure::from(msg!("SD_ED_TYPE_PROFILE_UNKNOWN", shown)));
            }
            for (i, url) in t.profiles.iter().enumerate() {
                let next = self.find_profile(url, t.source_for(url, &sd)?);
                sd = next.ok_or_else(|| Failure::from(msg!("SD_ED_TYPE_PROFILE_UNKNOWN", format!("CanonicalType[{url}]"))))?;
                let element = match t.profile_extension(i, ext::PROFILE_ELEMENT) {
                    None => Some(sd.root_or_empty()),
                    Some(id) => sd.element_by_id(id).cloned(),
                };
                let id = t.profile_extension(i, ext::PROFILE_ELEMENT);
                let element = element.ok_or_else(|| {
                    Failure::from(msg!("Unable_to_resolve_element__in_profile_", id, format!("CanonicalType[{url}]")))
                })?;
                found.extend(self.engine.evaluate_definition(&e, &sd, Typed::new(element), profile, stop_at_reference, self)?);
            }
        }
        Ok(found.into_iter().map(|t| t.element).collect())
    }
}

impl Profiles for Validator {
    fn children(&self, sd: &Structure, element: &Definition, chase_types: bool) -> fhirpath::Result<Vec<Definition>> {
        let found = self.caught(Validator::children(self, sd, element, chase_types))?;
        Ok(found.list.to_vec())
    }

    fn slices(&self, sd: &Structure, element: &Definition) -> fhirpath::Result<Vec<Definition>> {
        Ok(sd.index_like(element).map(|i| sd.slices(i)).unwrap_or_default())
    }
}

fn required_value_set(d: &ElementDefinition) -> Option<&str> {
    let b = d.binding.as_ref().filter(|b| b.strength == Some(BindingStrength::Required))?;
    b.value_set.as_deref()
}

fn no_match(discriminators: &[Discriminator], shown: &str, paths: &[&str], slice: &Definition, profile: &Structure) -> Failure {
    let id = "Could_not_match_discriminator_for_slice_in_profile";
    let args = [shown.into(), slice.shown_id().into(), profile.versioned_url().into(), super::text::java_list(paths).into()];
    i18n::format_plural(discriminators.len(), id, &args).into()
}

/// The indexes an element can have if slices are told apart by position. The slices before it have
/// to have a fixed length.
fn position(slices: &[Definition], slice: &Definition, discriminators: usize) -> Option<Test> {
    if discriminators != 1 {
        return None;
    }
    let mut offset = 0;
    for s in slices {
        crate::budget::look();
        if Arc::ptr_eq(s, slice) {
            break;
        }
        if s.max.as_deref() != Some(&s.min().to_string()) {
            return None;
        }
        offset += s.min() as u64;
    }
    let to = slice.max.as_deref().and_then(|m| m.parse::<u64>().ok()).map_or(u64::MAX, |m| offset + m);
    Some(Test::Position(offset, to))
}

fn add_profile_test(
    out: &mut String,
    discriminator: &str,
    criteria: &ElementDefinition,
    profile: &Structure,
) -> Result<()> {
    if criteria.types.is_empty() {
        let id = "Profile_based_discriminators_must_have_a_type__in_profile_";
        return Err(msg!(id, criteria.shown_id(), profile.versioned_url()).into());
    }
    let of_target = discriminator.ends_with(".resolve()") || discriminator == "resolve()";
    let profiles = criteria.types.iter().flat_map(|t| if of_target { &t.target_profiles } else { &t.profiles });
    let tests: Vec<String> = profiles.map(|p| format!("{discriminator}.conformsTo('{p}')")).collect();
    match tests.as_slice() {
        [] => {}
        [test] => *out += &format!(" and {test}"),
        tests => *out += &format!(" and ({})", tests.join(" or ")),
    }
    Ok(())
}

/// Writes tests for fixed values and patterns.
struct Builder<'a> {
    out: &'a mut String,
    slice: &'a ElementDefinition,
}

fn quoted(s: &str) -> String {
    format!("'{}'", escape_fhirpath(s))
}

const NO_EXTENSIONS: &str =
    "Unsupported_CodeableConcept_pattern__extensions_are_not_allowed__for_discriminator_for_slice_";

fn has_extensions(n: &Node) -> bool {
    !n.list("extension").is_empty()
}

impl Builder<'_> {
    fn unsupported(&self, id: &str, discriminator: &str) -> Failure {
        msg!(id, discriminator, &self.slice.id).into()
    }

    fn fixed(&mut self, discriminator: &str, fixed: &Choice) -> Result<()> {
        let text = fixed.text().unwrap_or_default();
        let value = match fixed.type_name {
            "CodeableConcept" | "Identifier" | "Coding" => return self.pattern(discriminator, fixed),
            "string" | "code" | "id" | "markdown" | "uri" | "url" | "canonical" | "oid" | "uuid" => quoted(text),
            "integer" | "positiveInt" | "unsignedInt" | "decimal" | "boolean" => text.to_string(),
            other => {
                let class = super::text::capitalize(other);
                let suffix = if fixed.is_primitive() { "Type" } else { "" };
                let class = format!("org.hl7.fhir.model.core.{class}{suffix}");
                let id = "Unsupported_fixed_value_type_for_discriminator_for_slice__";
                return Err(msg!(id, discriminator, &self.slice.id, class).into());
            }
        };
        let _ = write!(self.out, " and ({value} in {discriminator})");
        Ok(())
    }

    fn pattern(&mut self, discriminator: &str, pattern: &Choice) -> Result<()> {
        let id = "Unsupported_fixed_pattern_type_for_discriminator_for_slice__";
        let unsupported = || Failure::from(msg!(id, discriminator, &self.slice.id, pattern.type_name));
        if pattern.is_primitive() {
            if pattern.extra.is_some_and(has_extensions) {
                return Err(self.unsupported(NO_EXTENSIONS, discriminator));
            }
            let text = pattern.text().unwrap_or("null");
            let plain = matches!(pattern.type_name, "boolean" | "integer" | "positiveInt" | "unsignedInt" | "decimal");
            let value = if plain { text.to_string() } else { quoted(text) };
            let _ = write!(self.out, " and {discriminator}.where(value = {value}).exists()");
            return Ok(());
        }
        let Some(value) = pattern.value else { return Err(unsupported()) };
        if !matches!(pattern.type_name, "CodeableConcept" | "Coding" | "Identifier" | "HumanName" | "Address") {
            return Err(unsupported());
        }
        self.out.push_str(" and ");
        match pattern.type_name {
            "CodeableConcept" => self.concept(discriminator, value),
            "Coding" => self.coding(discriminator, value, "Coding", ""),
            "Identifier" => {
                let id = "Unsupported_Identifier_pattern__extensions_are_not_allowed__for_discriminator_for_slice_";
                if has_extensions(value) {
                    return Err(self.unsupported(id, discriminator));
                }
                let mut tests = self.tests(value, &["system", "value", "use"]);
                if let Some(t) = value.get("type") {
                    let mut own = String::new();
                    Builder { out: &mut own, slice: self.slice }.concept("type", t)?;
                    tests.push(own);
                }
                self.where_all(discriminator, tests, "Identifier")
            }
            "HumanName" => self.parts(
                discriminator,
                value,
                "HumanName",
                &["use", "text", "family"],
                &["given", "prefix", "suffix", "period"],
            ),
            _ => self.parts(
                discriminator,
                value,
                "Address",
                &["use", "type", "text", "city", "district", "state", "postalCode", "country"],
                &["line", "period"],
            ),
        }
    }

    fn tests(&self, value: &Node, names: &[&str]) -> Vec<String> {
        // An element with extensions alone counts for Java too, with an empty text.
        // An empty one does not.
        let text = |name: &str| match value.get(name).and_then(Node::primitive_text) {
            Some(v) if !v.is_empty() => Some(v),
            _ => crate::tree::extra(value, name).filter(|e| !crate::tree::is_empty(e)).map(|_| ""),
        };
        let test = |name: &&str| Some(format!("{name} = {}", quoted(text(name)?)));
        names.iter().filter_map(test).collect()
    }

    fn where_all(&mut self, discriminator: &str, tests: Vec<String>, type_name: &str) -> Result<()> {
        if tests.is_empty() {
            let id = "UNSUPPORTED_IDENTIFIER_PATTERN_NO_PROPERTY_NOT_SUPPORTED_FOR_DISCRIMINATOR_FOR_SLICE";
            return Err(msg!(id, discriminator, &self.slice.id, type_name).into());
        }
        let _ = write!(self.out, "{discriminator}.where({}).exists()", tests.join(" and "));
        Ok(())
    }

    fn parts(
        &mut self,
        discriminator: &str,
        value: &Node,
        type_name: &str,
        supported: &[&str],
        unsupported: &[&str],
    ) -> Result<()> {
        if has_extensions(value) {
            let id = "Unsupported_Identifier_pattern__extensions_are_not_allowed__for_discriminator_for_slice_";
            return Err(self.unsupported(id, discriminator));
        }
        if let Some(name) = unsupported.iter().find(|n| tree::has(value, n)) {
            let id = "UNSUPPORTED_IDENTIFIER_PATTERN_PROPERTY_NOT_SUPPORTED_FOR_DISCRIMINATOR_FOR_SLICE";
            return Err(msg!(id, discriminator, &self.slice.id, type_name, *name).into());
        }
        self.where_all(discriminator, self.tests(value, supported), type_name)
    }

    fn concept(&mut self, discriminator: &str, value: &Node) -> Result<()> {
        if tree::has(value, "text") {
            let id = "Unsupported_CodeableConcept_pattern__using_text__for_discriminator_for_slice_";
            return Err(self.unsupported(id, discriminator));
        }
        let codings = value.list("coding");
        if codings.is_empty() {
            let id = "Unsupported_CodeableConcept_pattern__must_have_at_least_one_coding__for_discriminator_for_slice_";
            return Err(self.unsupported(id, discriminator));
        }
        if has_extensions(value) {
            return Err(self.unsupported(NO_EXTENSIONS, discriminator));
        }
        for (i, c) in codings.iter().enumerate() {
            if i > 0 {
                self.out.push_str(" and ");
            }
            self.coding(discriminator, c, "CodeableConcept", ".coding")?;
        }
        Ok(())
    }

    fn coding(&mut self, discriminator: &str, value: &Node, type_name: &str, step: &str) -> Result<()> {
        if has_extensions(value) {
            return Err(self.unsupported(NO_EXTENSIONS, discriminator));
        }
        let mut tests = self.tests(value, &["system", "version", "code", "display"]);
        if let Some(b) = value.get("userSelected").and_then(Node::primitive_text) {
            tests.push(format!("userSelected = {b}"));
        }
        if tests.is_empty() {
            return self.where_all(discriminator, tests, type_name);
        }
        self.where_all(&format!("{discriminator}{step}"), tests, type_name)
    }
}
