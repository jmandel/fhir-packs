//! Invariants that a structure defines or repeats.

use crate::validator::nulls::null_pointer;
use super::super::super::node::El;
use super::super::super::path::Path;
use super::super::super::report::Messages;
use super::super::super::{Result, Structure, Validator};
use super::elements::Elements;
use super::{Checking, Subject};
use crate::definitions::{ext::IMPOSE_PROFILE, extension_text, Constraint, SdKind, StructureDefinition};
use crate::fhirpath::types::{ProfiledType, Status, TypeDetails};
use crate::fhirpath::Checked;
use crate::{hint, rule, tree, warning};
use std::collections::HashMap;
use std::rc::Rc;

const LOGICAL_CONTAINER: &str = "http://hl7.org/fhir/tools/StructureDefinition/logical-container";
const FHIR_TYPE: &str = "http://hl7.org/fhir/StructureDefinition/structuredefinition-fhir-type";

/// Where an invariant was first seen in a list of elements.
pub struct Known {
    path: String,
    expression: Option<String>,
}

pub type KnownInvariants = HashMap<String, Known>;

fn some(text: Option<String>) -> Option<String> {
    text.filter(|t| !t.is_empty())
}

/// Whether a canonical is this profile, with its version or without one.
fn names_profile(source: &str, s: &Subject) -> bool {
    let Some(url) = &s.url else { return false };
    source == url || s.version.as_ref().is_some_and(|v| source == format!("{url}|{v}"))
}

fn is_imposed(source: &str, sd: &StructureDefinition) -> bool {
    let split = |c: &str| {
        let (url, version) = c.split_once('|').unwrap_or((c, ""));
        (url.to_string(), Some(version.to_string()).filter(|v| !v.is_empty()))
    };
    let (url, version) = split(source);
    // Here Java wants a canonical, and nothing else that has a text.
    let extensions = sd.source.list("extension").iter().filter(|e| e.str_at("url").is_some_and(|u| IMPOSE_PROFILE.contains(&u)));
    let stated = extensions.filter_map(|e| tree::choice(e, "value").filter(|v| v.type_name == "canonical")?.text());
    stated.map(split).any(|(u, v)| {
        u == url && (version.is_none() || v.is_none() || v == version)
    })
}

fn find<'a>(sd: &'a StructureDefinition, key: &str) -> Option<&'a Constraint> {
    let elements = sd.elements_or_none().iter().chain(sd.differential.iter());
    elements.flat_map(|e| &e.constraints).find(|c| c.key == key)
}

impl Validator {
    #[allow(clippy::too_many_arguments)]
    pub(super) fn check_constraint(
        &self,
        m: &mut Messages,
        s: &Subject,
        elements: &Elements,
        element: &El,
        invariant: &El,
        path: &Rc<Path>,
        known: &mut KnownInvariants,
    ) -> Result<bool> {
        let key = some(invariant.text("key"));
        let expression = invariant.text("expression");
        let source = invariant.text("source");
        if !warning!(m, "informational", path, key.is_some(), "ED_INVARIANT_NO_KEY") {
            return Ok(true);
        }
        let key = key.unwrap_or_default();
        let stated = some(expression.clone());
        // From R5, an invariant of the definitions covers this.
        let fits = stated.is_some() || self.is_r5_plus();
        if !hint!(m, "informational", path, fits, "ED_INVARIANT_NO_EXPRESSION", &key) {
            return Ok(true);
        }
        let place = element.text("path").unwrap_or_default();
        let own = || Known { path: place, expression: expression.clone() };
        if !elements.is_snapshot {
            return self.check_stated_constraint(m, s, &key, expression.as_deref(), source.as_deref(), path, known, own);
        }
        let Some(expression) = &stated else { return Ok(true) };
        let mut ok = true;
        match known.get(&key) {
            // The same invariant can be on many elements.
            Some(first) => {
                let same = first.expression.as_ref() == Some(expression) || key == "ele-1";
                let id = "ED_INVARIANT_EXPRESSION_CONFLICT";
                ok = rule!(m, "invalid", path, same, id, &key, expression, first.expression.as_ref());
            }
            None => {
                known.insert(key.clone(), own());
            }
        }
        if source.as_deref().is_none_or(|src| src.is_empty() || Some(src) == s.url.as_deref()) {
            ok &= self.check_expression(m, s, elements, element, invariant, &key, expression, path)?;
        }
        Ok(ok)
    }

    /// Checks an invariant in a differential, where its source and key matter.
    #[allow(clippy::too_many_arguments)]
    fn check_stated_constraint(
        &self,
        m: &mut Messages,
        s: &Subject,
        key: &str,
        expression: Option<&str>,
        source: Option<&str>,
        path: &Rc<Path>,
        known: &mut KnownInvariants,
        own: impl FnOnce() -> Known,
    ) -> Result<bool> {
        let foreign = source.filter(|src| !names_profile(src, s));
        // An invariant can be repeated from a profile that this one imposes.
        let imposed = foreign.filter(|src| is_imposed(src, &s.sd));
        let id = "ED_INVARIANT_DIFF_NO_SOURCE";
        let fits = foreign.is_none() || imposed.is_some();
        if !rule!(m, "invalid", path, fits, id, key, source, s.url.as_deref()) {
            return Ok(false);
        }
        let mut ok = true;
        if let Some(source) = imposed {
            ok &= self.check_imposed_constraint(m, key, expression, source, path);
        }
        let equals = "String.equals(Object)";
        if let Some((from, wanted)) = self.constraint_in_base(&s.base, key) {
            let Some(wanted) = wanted else {
                let call = "org.hl7.fhir.validation.instance.type.StructureDefinitionValidator$SourcedInvariant.getInv()";
                return Err(null_pointer(equals, &format!("the return value of \"{call}\"")));
            };
            let id = "ED_INVARIANT_KEY_ALREADY_USED";
            if !rule!(m, "invalid", path, Some(wanted.as_str()) == expression, id, key, from, &wanted) {
                return Ok(false);
            }
        }
        match (known.get(key), expression) {
            (None, _) => {
                known.insert(key.to_string(), own());
            }
            (Some(_), None) => return Err(null_pointer(equals, "\"expression\"")),
            (Some(first), Some(e)) => {
                let same = first.expression.as_deref() == Some(e);
                let id = "ED_INVARIANT_KEY_ALREADY_USED";
                ok &= rule!(m, "invalid", path, same, id, key, &first.path, first.expression.as_ref());
            }
        }
        Ok(ok)
    }

    fn check_imposed_constraint(
        &self,
        m: &mut Messages,
        key: &str,
        expression: Option<&str>,
        source: &str,
        path: &Rc<Path>,
    ) -> bool {
        let Some(sd) = self.structure(Some(source)) else {
            warning!(m, "not-found", path, false, "ED_INVARIANT_IMPOSE_NOT_FOUND", key, source);
            return true;
        };
        let Some(original) = find(&sd, key) else {
            return rule!(m, "invalid", path, false, "ED_INVARIANT_IMPOSE_NOT_DEFINED", key, source);
        };
        let (Some(e), Some(wanted)) = (expression.filter(|e| !e.is_empty()), &original.expression) else {
            return true;
        };
        rule!(m, "invalid", path, e == wanted, "ED_INVARIANT_IMPOSE_DIFFERENT", key, source, wanted, e)
    }

    /// The expression of an invariant in the base or in any type, and what defines it.
    // JAVA-BUG(key-of-another-resource): right would be to look only in the bases and in the types used.
    fn constraint_in_base(&self, base: &Structure, key: &str) -> Option<(String, Option<String>)> {
        let own = base.elements_or_none().iter().flat_map(|e| &e.constraints).find(|c| c.key == key);
        if let Some(c) = own {
            return Some((base.versioned_url(), c.expression.clone()));
        }
        self.context.note_all_made();
        let mut state = self.state.borrow_mut();
        let all = state.type_constraints.get_or_insert_with(|| {
            let mut all = HashMap::new();
            for t in self.context.specializations() {
                if !t.outline.is_specialization || t.outline.kind == SdKind::Logical {
                    continue;
                }
                let mut add = |url: &str, key: &str, expression: &Option<String>| {
                    if !all.contains_key(key) {
                        all.insert(key.to_string(), (url.to_string(), expression.clone()));
                    }
                };
                if let Some(known) = self.context.known_invariants(t) {
                    let url = t.outline.versioned_url();
                    known.iter().for_each(|(key, expression)| add(&url, key, expression));
                    continue;
                }
                let found = self.context.fetch_structure(&t.outline.url, None).or_else(|| self.context.definition_of(t));
                let Some(sd) = found else { continue };
                let url = sd.versioned_url();
                sd.elements_or_none().iter().flat_map(|e| &e.constraints).for_each(|c| add(&url, &c.key, &c.expression));
            }
            all
        });
        all.get(key).cloned()
    }

    /// Checks the expression of an invariant against the types of its element.
    #[allow(clippy::too_many_arguments)]
    fn check_expression(
        &self,
        m: &mut Messages,
        s: &Subject,
        elements: &Elements,
        element: &El,
        invariant: &El,
        key: &str,
        expression: &str,
        path: &Rc<Path>,
    ) -> Result<bool> {
        let checked = self.type_check(s, elements, element, expression);
        match self.unless_fatal(checked)? {
            Ok(checked) => {
                for w in checked.warnings {
                    self.warn_text(m, path, w.id, format!("{key}: {}", w.message));
                }
                Ok(true)
            }
            Err(e) => Ok(match element_id(&path.literal(), invariant) {
                None => rule!(m, "invalid", path, false, "ED_INVARIANT_EXPRESSION_ERROR", key, expression, e),
                Some(id) => {
                    let text = "ED_INVARIANT_EXPRESSION_ERROR_WITH_ID";
                    rule!(m, "invalid", path, false, text, key, expression, e, id)
                }
            }),
        }
    }

    fn type_check(&self, s: &Subject, elements: &Elements, element: &El, expression: &str) -> Result<Checked> {
        let url = s.url.as_deref().unwrap_or_default();
        let types_of = |e: &El| self.types_of_element(elements, e, s.stated_type.as_deref(), url);
        let mut expression = expression.to_string();
        let mut types = types_of(element)?;
        let mut place = element.clone();
        // An element without types is reached from the first one above that has some.
        while types.is_empty() {
            let Some(parent) = elements.parent(&place) else { break };
            let (path, above) = (place.text("path").unwrap_or_default(), parent.text("path").unwrap_or_default());
            expression = format!("{}.all({expression})", &path[above.len() + 1..]);
            types = types_of(&parent)?;
            place = parent;
        }
        if types.is_empty() {
            types.add_name(&elements.list[0].text("path").unwrap_or_default());
        }
        let root = s.stated_type.as_deref().unwrap_or_default();
        let resource = match self.context.is_resource_name(root) {
            true => root.to_string(),
            false => match self.context.type_stated(s.stated_type.as_deref()).map_err(super::Failure::Exception)? {
                Some(sd) if sd.kind == SdKind::Resource => root.to_string(),
                Some(sd) if sd.kind == SdKind::Logical => {
                    extension_text(&sd.source, &[LOGICAL_CONTAINER]).unwrap_or(root).to_string()
                }
                _ => "DomainResource".into(),
            },
        };
        let host = Checking { has_context: true };
        let e = self.engine.parse(&expression, &host)?;
        Ok(self.engine.check_types(&e, Some("Resource"), Some(&resource), types, false, &host)?)
    }

    /// The types that an element has, for checking expressions about it. `type_name` and `url` are
    /// what the root of the list defines.
    pub(super) fn types_of_element(
        &self,
        elements: &Elements,
        element: &El,
        type_name: Option<&str>,
        url: &str,
    ) -> Result<TypeDetails> {
        let mut types = TypeDetails::new(Status::Singleton, &[]);
        let path = element.text("path");
        if let Some(name) = path.as_ref().filter(|p| !p.contains('.')) {
            let type_name = type_name.ok_or_else(|| null_pointer("String.equals(Object)", "\"profileType\""))?;
            if type_name != name && !type_name.ends_with(&format!("/{name}")) {
                let text = format!("Error: this should not happen: '{name}' vs '{type_name}'?");
                return Err(super::Failure::Fatal(text));
            }
            types.add(ProfiledType { profiles: vec![url.to_string()], ..ProfiledType::new(type_name) });
            return Ok(types);
        }
        for t in element.children_named("type") {
            let code = t.text("code");
            let mut code = code.ok_or_else(|| null_pointer("String.startsWith(String)", "\"t\""))?;
            if code.starts_with("http://hl7.org/fhirpath") {
                let call = "org.hl7.fhir.services.elementmodel.Element.getExtensionValue(String[])";
                let value = t.extension(FHIR_TYPE).and_then(|e| e.child("value"));
                let value = value.ok_or_else(|| {
                    null_pointer("org.hl7.fhir.model.Base.primitiveValue()", &format!("the return value of \"{call}\""))
                })?;
                let Some(name) = value.primitive_value() else { continue };
                code = name;
            }
            let is_abstract = self.fetch_named_type(&code).is_some_and(|sd| sd.is_abstract);
            if is_abstract && elements.has_children(element) {
                let owner = type_name.filter(|t| crate::definitions::is_absolute_url(t)).unwrap_or(url);
                types.add_name(&format!("{owner}#{}", path.as_deref().unwrap_or("null")));
            } else {
                types.add_name(&code);
            }
        }
        Ok(types)
    }
}

/// The element that a place is in, if the structure is not inside something else.
fn element_id(path: &str, el: &El) -> Option<String> {
    let mut path = path;
    let mut el = Some(el.clone());
    while let Some(e) = el {
        if path.ends_with(']') {
            path = &path[..path.rfind('[')?];
        }
        match path {
            "StructureDefinition.snapshot.element" | "StructureDefinition.differential.element" => {
                return e.first_text(&["id", "path"]);
            }
            "SearchParameter" => return e.text("code"),
            _ => path = path.rsplit_once('.')?.0,
        }
        el = e.parent();
    }
    None
}
