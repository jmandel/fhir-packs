//! What FHIRPath expressions can ask the validator.

use super::node::El;
use super::path::Path;
use super::scope::Scope;
use super::settings::IdRule;
use super::{Failure, Validator};
use crate::element::Special;
use crate::fhirpath::host::{CodeProblem, CodeResult, Coded, ConstantMode, Identifier};
use crate::fhirpath::types::Status;
use crate::compose::compose;
use crate::fhirpath::item::Object;
use crate::fhirpath::{Error, Host, Item, Kept, Result, TypeDetails};
use crate::element::Format;
use crate::msg;
use crate::terminology::model::{CodeableConcept, Coding};
use crate::terminology::{ErrorClass, ValidationOptions, ValidationResult};
use std::sync::Arc;

/// The functions that the validator adds to FHIRPath.
fn arity(name: &str) -> Option<(usize, usize)> {
    match name {
        "slice" => Some((2, 2)),
        "getResourceKey" => Some((0, 0)),
        "getReferenceKey" => Some((0, 1)),
        _ => None,
    }
}

/// What these functions return.
pub fn returned(name: &str, focus: &TypeDetails) -> TypeDetails {
    match name {
        "slice" => focus.clone(),
        _ => TypeDetails::new(Status::Singleton, &["string"]),
    }
}

/// For expressions without content: knows which functions there are, and that nobody knows a constant.
pub struct Functions;

impl Host for Functions {
    fn function(&self, name: &str) -> Option<(usize, usize)> {
        arity(name)
    }

    fn constant_type(&self, _: &str, _: ConstantMode) -> Result<Option<TypeDetails>> {
        Ok(None)
    }

    fn check_function(&self, name: &str, focus: &TypeDetails, _: &[TypeDetails]) -> Result<TypeDetails> {
        Ok(returned(name, focus))
    }
}

/// For evaluating expressions on content.
pub struct ScopeHost<'a> {
    pub validator: &'a Validator,
    pub scope: &'a Scope,
}

impl ScopeHost<'_> {
    /// Turns a failure into the engine's kind of error, after recording what is not implemented.
    fn caught<T>(&self, r: super::Result<T>) -> Result<T> {
        self.validator.caught(r).map_err(Error::new)
    }

    fn slice(&self, focus: &[Item], parameters: &[Vec<Item>]) -> Result<Vec<Item>> {
        let model = &self.validator.engine.model;
        let [definition, name] = parameters else { return Ok(Vec::new()) };
        let profile = match definition.as_slice() {
            [] => self.scope.profile.clone(),
            // Only `%profile` is one.
            [item @ Item::Object(_)] if item.type_name(model) == "StructureDefinition" => self.scope.profile.clone(),
            [item] => item.text(model).and_then(|url| self.validator.find_profile(&url, None)),
            _ => return Ok(Vec::new()),
        };
        let [name] = name.as_slice() else { return Ok(Vec::new()) };
        let name = name.text(model).unwrap_or_default();
        let Some(profile) = profile else { return Ok(Vec::new()) };
        let url = profile.versioned_url();
        let state = self.validator.state.borrow();
        let in_slice = |item: &&Item| {
            let key = item.as_element().map(|e| El { tree: e.tree.clone(), id: e.id }.key());
            let slices = key.and_then(|k| state.slices.get(&k));
            slices.is_some_and(|s| s.iter().any(|(p, d)| *p == url && d.slice_name.as_deref() == Some(&*name)))
        };
        Ok(focus.iter().filter(in_slice).cloned().collect())
    }
}

impl ScopeHost<'_> {
    /// The current profile as content. It is asked for again for each element that has the constraint.
    fn profile(&self) -> Option<Arc<Object>> {
        let (v, profile) = (self.validator, self.scope.profile.as_ref()?);
        if let Some((_, object)) = v.state.borrow().profile_object.as_ref().filter(|(of, _)| Arc::ptr_eq(of, profile)) {
            return Some(object.clone());
        }
        let object = Object::resource(Arc::new(profile.to_node()), &v.engine.model)?;
        v.keep(|state| state.profile_object = Some((profile.clone(), object.clone())));
        Some(object)
    }

    /// The element that is asked about. A definition becomes one: written, and read again as content.
    fn as_content(&self, item: &Item) -> Result<El> {
        let written = match item {
            Item::Element(e) => return Ok(El { tree: e.tree.clone(), id: e.id }),
            Item::Object(o) if item.is_resource(&self.validator.engine.model) => o.node().map(|n| compose(n, "")),
            _ => None,
        };
        let id = "Not_done_yet_ValidatorHostServicesconformsToProfile_when_item_is_not_an_element";
        let written = written.ok_or_else(|| Error::new(msg!(id)))?;
        let (tree, _) = self.validator.parse_source(written, Format::Json, None).map_err(Error::new)?;
        let tree = tree.ok_or_else(|| Error::new(msg!(id)))?;
        self.validator.keep(|state| state.trees.push(tree.clone()));
        Ok(El::root(tree))
    }

    fn conforms_to_profile(&self, el: &El, profile: super::Structure, url: &str) -> Result<bool> {
        let (v, el) = (self.validator, el.clone());
        let (root, grouping) = (self.scope.root.clone(), self.scope.grouping.clone());
        let scope = match el.special {
            Some(Special::Contained) => Scope::within(el.clone(), root, grouping),
            Some(_) => Scope::within(el.clone(), el.clone(), grouping.or(Some(root))),
            None => Scope::new(el.clone()),
        };
        let path = Path::new(&v.context, el.clone(), v.settings.language.clone());
        let mut m = v.messages();
        let checked =
            v.validate_resource(scope, &mut m, &el, Some(profile), IdRule::Optional, &path, false, false);
        self.caught(checked)?;
        let failed = m.has_errors();
        if let (true, Some(records)) = (failed, &self.scope.slice_records) {
            let relevant = m.list.into_iter().filter(|m| m.severity.is_error() || m.slicing_hint);
            let mut records = records.borrow_mut();
            records.retain(|(u, _)| u != url);
            records.push((url.to_string(), relevant.collect::<Vec<_>>().into()));
        }
        Ok(!failed)
    }
}

impl Host for ScopeHost<'_> {
    fn kept(&self) -> Option<&Kept> {
        // Whether something could not be read shows only when it is looked for.
        Some(&self.validator.kept).filter(|_| self.scope.root.tree.unread.is_empty())
    }

    fn has_context(&self) -> bool {
        true
    }

    fn constant(&self, name: &str, mode: ConstantMode) -> Result<Vec<Item>> {
        if name == "profile" && mode == ConstantMode::Explicit && self.scope.profile.is_some() {
            return Ok(self.profile().map(Item::Object).into_iter().collect());
        }
        Ok(Vec::new())
    }

    fn constant_type(&self, _name: &str, _mode: ConstantMode) -> Result<Option<TypeDetails>> {
        Ok(None)
    }

    fn function(&self, name: &str) -> Option<(usize, usize)> {
        arity(name)
    }

    fn check_function(&self, name: &str, focus: &TypeDetails, _: &[TypeDetails]) -> Result<TypeDetails> {
        Ok(returned(name, focus))
    }

    fn execute_function(&self, name: &str, focus: &[Item], parameters: &[Vec<Item>]) -> Result<Vec<Item>> {
        let model = &self.validator.engine.model;
        match (name, focus) {
            ("slice", _) => self.slice(focus, parameters),
            ("getResourceKey", [item]) => {
                let id = item.id(model).unwrap_or_else(|| "null".into());
                Ok(vec![Item::key(Some(format!("{}/{id}", item.type_name(model))))])
            }
            ("getReferenceKey", [item]) => {
                let key = if item.type_name(model) == "Reference" {
                    item.child_text(model, "reference")
                } else if item.is_primitive(model) {
                    item.text(model).map(|t| t.to_string())
                } else {
                    let name = item.type_name(model);
                    return Err(Error::new(format!("Unable to generate a reference key based on a {name}")));
                };
                Ok(vec![Item::key(key)])
            }
            _ => Ok(Vec::new()),
        }
    }

    fn resolve_reference(&self, url: Option<&str>, _: Option<&Identifier>, from: &Item) -> Result<Option<Item>> {
        let Some(url) = url else { return Ok(None) };
        let v = self.validator;
        let from = from.as_element().map(|e| El { tree: e.tree.clone(), id: e.id });
        if let Some(target) = from.and_then(|f| v.target_in_bundle(&f)) {
            return Ok(Some(target.item()));
        }
        let root = std::iter::once(self.scope.root.clone()).chain(self.scope.root.ancestors());
        for el in std::iter::once(self.scope.resource.clone()).chain(root) {
            if let Some(found) = v.find_in_bundle(&el, url) {
                return Ok(Some(found.item()));
            }
        }
        Ok(self.caught(v.fetch(url))?.map(|el| el.item()))
    }

    fn containing_resource(&self, item: &Item) -> Option<Item> {
        let e = item.as_element()?;
        let el = El { tree: e.tree.clone(), id: e.id };
        let context = &self.validator.context;
        let mut all = std::iter::once(el.clone()).chain(el.ancestors());
        Some(all.find(|e| e.is_resource(context) && !e.is_contained())?.item())
    }

    fn conforms_to(&self, item: &Item, url: &str) -> Result<bool> {
        let v = self.validator;
        if let Some(profile) = v.find_profile(url, None) {
            return self.conforms_to_profile(&self.as_content(item)?, profile, url);
        }
        let Some(guide) = v.find_guide(url) else {
            return Err(Error::new(msg!("Unable_to_resolve_", url)));
        };
        // A guide says something only about resources.
        if item.as_element().is_none() && !item.is_resource(&v.engine.model) {
            return Ok(true);
        }
        let el = self.as_content(item)?;
        let mut ok = true;
        for profile in self.caught(v.profiles_for(guide, &el))? {
            ok &= self.conforms_to_profile(&el, profile, url)?;
        }
        Ok(ok)
    }

    fn coding_of_code(&self, item: &Item) -> Result<Option<crate::fhirpath::host::Coding>> {
        let Some(e) = item.as_element() else { return Ok(None) };
        self.caught(self.validator.coding_of_code(&El { tree: e.tree.clone(), id: e.id }))
    }

    fn has_value_set(&self, url: &str) -> Result<bool> {
        if let (Some(id), Some(profile)) = (url.strip_prefix('#'), &self.scope.profile) {
            let contained = profile.source.list("contained").iter().find(|c| c.str_at("id") == Some(id));
            return match contained.and_then(|c| c.str_at("resourceType")) {
                None => Ok(false),
                Some("ValueSet") => Ok(true),
                Some(t) => Err(Error::new(msg!("Reference__refers_to_a__not_a_ValueSet", url, t))),
            };
        }
        Ok(self.caught(self.validator.find_value_set_or_fail(url, None))?.is_some())
    }

    fn validate_code(&self, code: &Coded, value_set: &str) -> Result<Option<CodeResult>> {
        let v = self.validator;
        let source = self.scope.profile.as_ref().filter(|_| value_set.starts_with('#'));
        let Some(vs) = self.caught(v.find_value_set_or_fail(value_set, source))? else { return Ok(None) };
        let options = ValidationOptions::default();
        let coding = |c: &crate::fhirpath::host::Coding| {
            Coding::new(c.system.as_deref(), c.version.as_deref(), c.code.as_deref())
                .with_display(c.display.as_deref())
                .with_written(c.written.clone())
                .with_hollow_code(c.hollow_code)
        };
        let answer = match code {
            Coded::Code(c) => v.terminology.validate_plain_code(&options, c, Some(&vs)),
            Coded::Coding(c) => v.terminology.validate_coding(&options, &coding(c), Some(&vs)),
            Coded::Concept { codings, text } => {
                // Here a display without text is still a display, and not a valid one. A version without text is
                // one that no code system has.
                let whole = |c: &crate::fhirpath::host::Coding| {
                    Coding { display: c.display.clone(), version: c.version.clone(), ..coding(c) }
                };
                let codings = codings.iter().map(whole).collect();
                let mut concept = CodeableConcept::new(codings, text.clone());
                v.terminology.validate_concept(&options, &mut concept, Some(&vs))
            }
        };
        Ok(Some(code_result(&self.caught(answer.map_err(Failure::from))?)))
    }
}

fn code_result(r: &ValidationResult) -> CodeResult {
    let problem = |c: ErrorClass| match c {
        ErrorClass::BlockedByOptions => CodeProblem::BlockedByOptions,
        c if c.is_infrastructure() => CodeProblem::Infrastructure,
        ErrorClass::CodeSystemUnsupported | ErrorClass::CodeSystemUnsupportedVersion => CodeProblem::CodeSystemUnsupported,
        ErrorClass::InternalError => CodeProblem::InternalError,
        ErrorClass::TooCostly => CodeProblem::TooCostly,
        ErrorClass::ValueSetUnknown => CodeProblem::ValueSetUnknown,
        _ => CodeProblem::Other,
    };
    CodeResult {
        ok: r.is_ok(),
        problem: r.error_class.map(problem),
        message: r.message(),
        has_unknown_systems: r.unknown_systems.as_ref().is_some_and(|s| !s.is_empty()),
    }
}
