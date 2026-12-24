//! What FHIRPath expressions can ask the validator.

use super::node::El;
use super::path::Path;
use super::scope::Scope;
use super::settings::IdRule;
use super::{Failure, Validator};
use crate::element::Special;
use crate::fhirpath::host::{CodeProblem, CodeResult, Coded, ConstantMode, Identifier};
use crate::fhirpath::types::Status;
use crate::fhirpath::{Error, Host, Item, Result, TypeDetails};
use crate::msg;
use crate::terminology::model::{CodeableConcept, Coding, Rule};
use crate::terminology::{ErrorClass, ValidationOptions, ValidationResult};

/// The functions that the validator adds to FHIRPath.
fn arity(name: &str) -> Option<(usize, usize)> {
    match name {
        "slice" => Some((2, 2)),
        "getResourceKey" => Some((0, 0)),
        "getReferenceKey" => Some((0, 1)),
        _ => None,
    }
}

/// For parsing expressions: knows which functions there are.
pub struct Functions;

impl Host for Functions {
    fn function(&self, name: &str) -> Option<(usize, usize)> {
        arity(name)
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

    fn missing<T>(&self, what: &str) -> Result<T> {
        Err(Error::new(self.validator.missing(what).text()))
    }

    fn slice(&self, focus: &[Item], parameters: &[Vec<Item>]) -> Result<Vec<Item>> {
        let model = &self.validator.engine.model;
        let [definition, name] = parameters else { return Ok(Vec::new()) };
        let profile = match definition.as_slice() {
            [] => self.scope.profile.clone(),
            [Item::Opaque(_)] => self.scope.profile.clone(),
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
    fn conforms_to_profile(&self, item: &Item, profile: super::Structure, url: &str) -> Result<bool> {
        let v = self.validator;
        let Some(e) = item.as_element() else {
            if matches!(item, Item::Value(_)) {
                let id = "Not_done_yet_ValidatorHostServicesconformsToProfile_when_item_is_not_an_element";
                return Err(Error::new(msg!(id)));
            }
            return self.missing("conformsTo() on a definition");
        };
        let el = El { tree: e.tree.clone(), id: e.id };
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
            records.push((url.to_string(), relevant.collect()));
        }
        Ok(!failed)
    }
}

impl Host for ScopeHost<'_> {
    fn has_context(&self) -> bool {
        true
    }

    fn constant(&self, name: &str, mode: ConstantMode) -> Result<Vec<Item>> {
        if name == "profile" && mode == ConstantMode::Explicit && self.scope.profile.is_some() {
            return Ok(vec![Item::Opaque("StructureDefinition".into())]);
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
        match name {
            "slice" => Ok(focus.clone()),
            _ => Ok(TypeDetails::new(Status::Singleton, &["string"])),
        }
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
            return self.conforms_to_profile(item, profile, url);
        }
        let Some(guide) = v.find_guide(url) else {
            return Err(Error::new(msg!("Unable_to_resolve_", url)));
        };
        let Some(e) = item.as_element() else {
            return self.missing("conformsTo() on something other than content");
        };
        let profiles = self.caught(v.profiles_for(guide, &El { tree: e.tree.clone(), id: e.id }))?;
        let mut ok = true;
        for profile in profiles {
            ok &= self.conforms_to_profile(item, profile, url)?;
        }
        Ok(ok)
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
        Ok(self.caught(self.validator.find_value_set(url, Rule::Default, None))?.is_some())
    }

    fn validate_code(&self, code: &Coded, value_set: &str) -> Result<Option<CodeResult>> {
        let v = self.validator;
        let source = self.scope.profile.as_ref().filter(|_| value_set.starts_with('#'));
        let Some(vs) = self.caught(v.find_value_set(value_set, Rule::Default, source))? else { return Ok(None) };
        let options = ValidationOptions::default();
        let coding = |c: &crate::fhirpath::host::Coding| {
            Coding::new(c.system.as_deref(), c.version.as_deref(), c.code.as_deref())
                .with_display(c.display.as_deref())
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
                let mut concept = CodeableConcept { codings, text: text.clone(), node: None };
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
        ErrorClass::CodeSystemUnsupported => CodeProblem::CodeSystemUnsupported,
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
