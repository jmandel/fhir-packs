//! Checking codes against value sets and code systems.

use crate::characters::JavaText;
use super::node::El;
use super::path::Path;
use super::report::{Messages, Place};
use super::text::{is_empty, join_codes};
use super::values::Value;
use super::{urls, Definition, Failure, Result, Structure, Validator};
use crate::definitions::{extension, AdditionalBinding, BindingStrength, StructureDefinition};
use crate::json::Node;
use crate::message::{Severity, ValidationMessage};
use crate::terminology::model::{Canonical, CodeSystem, CodeableConcept, Coding, Content, Rule, ValueSet};
use crate::terminology::result::Issue;
use crate::terminology::parameters::Parameter;
use crate::package::PackageInfo;
use crate::terminology::{is_server_side, ErrorClass, ExpansionOptions, TerminologyError, ValidationOptions, ValidationResult};
use crate::{hint, msg, rule, tree, tx, warning};
use std::cell::{OnceCell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;

const MAX_VALUE_SET: &[&str] = &["http://hl7.org/fhir/StructureDefinition/elementdefinition-maxValueSet"];
const MIME_TYPES: &str = "http://hl7.org/fhir/ValueSet/mimetypes";
const USAGE_TYPES: &str = "http://terminology.hl7.org/CodeSystem/usage-context-type";
/// What a server says when it is asked about the types of FHIRPath.
const SYSTEM_TYPES: &str =
    "Unable to resolve system - value set expansion has no matches for code 'http://hl7.org/fhirpath/System";

/// A code with its system, as content has them.
#[derive(Clone, Copy)]
pub struct Coded<'a> {
    pub code: Option<&'a str>,
    pub system: Option<&'a str>,
    pub version: Option<&'a str>,
    pub display: Option<&'a str>,
}

/// The codes that a definition requires, with the place of each code in the expansion.
pub(super) struct Listing {
    value_set: Option<Arc<ValueSet>>,
    places: OnceCell<HashMap<String, usize>>,
    /// Keeps the definition, so that its address stays its own.
    _of: Arc<StructureDefinition>,
}

/// Why a value set applies.
#[derive(Clone, Copy, PartialEq)]
enum Role {
    Base,
    Maximum,
    Additional,
}

/// A value set that codes have to be in.
struct Target<'a> {
    reference: &'a str,
    set: Option<Arc<ValueSet>>,
    strength: Option<BindingStrength>,
    /// The value set that codes have to be in if they are not in an extensible one.
    maximum: Option<&'a str>,
    role: Role,
    /// When an additional binding applies.
    note: Option<String>,
    /// The definition with the binding, unless it is an additional one.
    definition: Option<&'a Definition>,
}

/// Something to look for in a value set.
enum Question<'a> {
    Code(&'a str),
    Coding(&'a Coding),
    /// The terminology service marks codings whose lack of a system it has reported.
    Concept(&'a RefCell<CodeableConcept>),
}

impl Question<'_> {
    /// How messages name what was looked for.
    fn describe(&self) -> String {
        match self {
            Question::Code(c) => c.to_string(),
            Question::Coding(c) => join_codes(std::slice::from_ref(c)),
            Question::Concept(cc) => join_codes(&cc.borrow().codings.iter().collect::<Vec<_>>()),
        }
    }
}

/// `system#code`, with `null` for what is absent.
fn full_code(system: Option<&str>, code: Option<&str>) -> String {
    format!("{}#{}", system.unwrap_or("null"), code.unwrap_or("null"))
}

/// `Quantity`, `Coding` and so on: an element that has a code, where to report about it, and the
/// profile that applies.
struct Holder<'a> {
    el: &'a El,
    path: &'a str,
    profile: &'a Structure,
    stack: &'a Rc<Path>,
}

impl Holder<'_> {
    fn at(&self) -> Place {
        Place::from((self.el, self.path))
    }
}

fn strength_of(purpose: Option<&str>) -> Option<BindingStrength> {
    match purpose {
        Some("maximum" | "required") => Some(BindingStrength::Required),
        Some("extensible") => Some(BindingStrength::Extensible),
        Some("preferred") => Some(BindingStrength::Preferred),
        _ => None,
    }
}

/// Stands for the definition that has a binding, whose package and content decide what the binding means.
pub(super) fn referrer(sd: &StructureDefinition) -> ValueSet {
    let mut node = tree::object();
    tree::copy_element(&sd.source, &mut node, "url");
    tree::copy_element(&sd.source, &mut node, "contained");
    ValueSet::from_node(Arc::new(node), sd.package.clone())
}

fn because(message: Option<&str>) -> String {
    message.map(|m| format!(" (error message = {m})")).unwrap_or_default()
}

impl Validator {
    // ---- finding value sets

    /// Finds a value set that a profile refers to. `rule` says which version is wanted if the reference
    /// has none.
    pub fn find_value_set(
        &self,
        reference: &str,
        rule: Rule,
        source: Option<&Structure>,
    ) -> Result<Option<Arc<ValueSet>>> {
        self.find_value_set_with(reference, source, |url, package| self.terminology.find_value_set_for(url, rule, None, package))
    }

    /// The same for an expression, whose messages have the text of an exception.
    pub fn find_value_set_or_fail(&self, reference: &str, source: Option<&Structure>) -> Result<Option<Arc<ValueSet>>> {
        let find = |url: &str, package: Option<&_>| self.terminology.find_value_set_or_fail(url, Rule::Default, None, package);
        self.find_value_set_with(reference, source, find)
    }

    fn find_value_set_with(
        &self,
        reference: &str,
        source: Option<&Structure>,
        find: impl Fn(&str, Option<&PackageInfo>) -> std::result::Result<Option<Arc<ValueSet>>, TerminologyError>,
    ) -> Result<Option<Arc<ValueSet>>> {
        let reference = match reference {
            "http://www.rfc-editor.org/bcp/bcp13.txt" => MIME_TYPES,
            r => r,
        };
        if let Some(id) = reference.strip_prefix('#') {
            let Some(sd) = source else { return Ok(None) };
            return Ok(self.terminology.contained_value_set(&Arc::new(sd.source.clone()), id));
        }
        // The definition's package decides which version of the value set is meant.
        let package = source.and_then(|sd| sd.package.as_deref());
        let find = |url: &str| find(url, package);
        let pinned = self.pinned(reference);
        if super::text::is_absolute_url(&pinned) {
            return Ok(find(&pinned)?);
        }
        if let Some(vs) = find(&pinned)? {
            return Ok(Some(vs));
        }
        Ok(find(&self.beside(source.map_or("", |sd| &sd.url), &pinned))?)
    }

    /// What a `code` in the content stands for, by the expansion of the value set that its definition requires. FHIRPath takes
    /// it from there, so that a code is not in a value set that has the same code of another system.
    pub(super) fn coding_of_code(&self, el: &El) -> Result<Option<crate::fhirpath::host::Coding>> {
        let (Some(code), property) = (el.value.as_deref(), &el.property) else { return Ok(None) };
        let binding = property.definition.binding.as_ref().filter(|b| b.strength == Some(BindingStrength::Required));
        let Some(binding) = binding else { return Ok(None) };
        let key = (Arc::as_ptr(&property.structure) as usize, binding.value_set.clone());
        let known = self.state.borrow().listings.get(&key).cloned();
        let listing = match known {
            Some(listing) => listing,
            None => {
                let listing = Rc::new(Listing { value_set: self.required_codes(el)?, places: OnceCell::new(), _of: property.structure.clone() });
                self.state.borrow_mut().listings.insert(key, listing.clone());
                listing
            }
        };
        let Some(vs) = &listing.value_set else { return Ok(None) };
        // The last one counts, if several systems have the code.
        let places = listing.places.get_or_init(|| {
            vs.contains().iter().enumerate().filter_map(|(i, c)| Some((c.code.clone()?, i))).collect()
        });
        let Some(found) = places.get(code).and_then(|i| vs.contains().get(*i)) else { return Ok(None) };
        let (system, code) = (found.system.clone(), Some(code.to_string()));
        let coding = crate::fhirpath::host::Coding { system, code, version: found.version.clone(), display: found.display.clone(), ..Default::default() };
        Ok(Some(coding).filter(|c| c.system.is_some()))
    }

    /// The expansion of the value set that a definition requires, if there is one.
    fn required_codes(&self, el: &El) -> Result<Option<Arc<ValueSet>>> {
        let property = &el.property;
        let Some(binding) = &property.definition.binding else { return Ok(None) };
        let rule = Rule::stated_of(&binding.source, "valueSet")?;
        let find = |url| self.terminology.fetch_value_set(url, rule, None, Some(&referrer(&property.structure)));
        let Some(vs) = binding.value_set.as_deref().and_then(find) else {
            return Err(Failure::Exception(msg!("Unable_to_resolve_value_Set_", &binding.value_set)));
        };
        let options = ExpansionOptions { cache_ok: true, ..ExpansionOptions::default() };
        Ok(self.terminology.expand(&options, &vs)?.value_set)
    }

    /// Resolves a relative reference like `ValueSet/x` against the URL of the profile it is in.
    fn beside(&self, url: &str, reference: &str) -> String {
        let is_type = |name: &str| self.context.fetch_type(name).is_some_and(|sd| sd.kind == crate::definitions::SdKind::Resource);
        let mut base: Vec<&str> = crate::budget::collect(url.trim_end_matches('/').split('/'));
        let type_at = base.len().checked_sub(2);
        let own = reference.split('/').next().unwrap_or_default();
        match type_at.filter(|i| is_type(base[*i]) && is_type(own)) {
            Some(i) => {
                base.truncate(i);
                format!("{}/{reference}", base.join("/"))
            }
            None => reference.to_string(),
        }
    }

    /// The version of a value set that the terminology parameters ask for.
    pub(super) fn pinned(&self, reference: &str) -> String {
        if reference.contains('|') {
            return reference.to_string();
        }
        let defaults = self.terminology.parameters().iter().filter(|p| p.name == "default-valueset-version");
        let versioned = defaults.filter_map(|p| p.text()).find(|t| t.starts_with(&format!("{reference}|")));
        versioned.unwrap_or(reference).to_string()
    }

    fn code_system(&self, url: &str) -> Option<Arc<CodeSystem>> {
        self.terminology.fetch_code_system(url, Rule::Default, None, None)
    }

    fn target<'a>(&self, d: &'a Definition, profile: &Structure, is_simple: bool) -> Result<Option<Target<'a>>> {
        let Some(binding) = &d.binding else { return Ok(None) };
        let Some(reference) = binding.value_set.as_deref() else { return Ok(None) };
        let set = self.find_value_set(reference, Rule::stated_of(&binding.source, "valueSet")?, Some(profile))?;
        let extension = extension(&binding.source, MAX_VALUE_SET);
        let mut maximum = extension.and_then(tree::value_text);
        // For simple values Java takes the first one, and there is none without a value.
        if !is_simple {
            if binding.source.list("extension").iter().filter(|e| e.str_at("url") == Some(MAX_VALUE_SET[0])).count() > 1 {
                // JAVA-BUG(extension-given-twice): an extension that is there twice in the profile ends the validation of
                // the content. Right would be to take the first here, and to report it where the profile is validated.
                return Err(Failure::Exception(format!("Url {} must have only one match", MAX_VALUE_SET[0])));
            }
            maximum = maximum.or(extension.and(Some("null")));
        }
        Ok(Some(Target {
            reference,
            set,
            strength: binding.strength,
            maximum,
            role: Role::Base,
            note: None,
            definition: Some(d),
        }))
    }

    /// An additional binding, if it can be tested and applies to this content.
    // JAVA-BUG(binding-for-any-repeat): right would be to check a binding with `any` once for all repeats.
    fn additional_target<'a>(&self, m: &mut Messages, h: &Holder, b: &'a AdditionalBinding) -> Result<Option<Target<'a>>> {
        let (Some(reference), Some(strength)) = (b.value_set.as_deref(), strength_of(b.purpose.as_deref())) else {
            return Ok(None);
        };
        let Some(note) = self.scope_of(m, h, b, reference) else { return Ok(None) };
        let rule = Rule::stated_of(&b.source, "valueSet")?;
        let set = self.find_value_set(reference, rule, Some(h.profile))?;
        Ok(Some(Target { reference, set, strength: Some(strength), maximum: None, role: Role::Additional, note: Some(note), definition: None }))
    }

    /// The conditions under which an additional binding applies, if they are met.
    fn scope_of(&self, m: &mut Messages, h: &Holder, b: &AdditionalBinding, reference: &str) -> Option<String> {
        if b.usage.is_empty() {
            return Some(String::new());
        }
        let mut ok = true;
        let mut met = Vec::new();
        for usage in &b.usage {
            if self.is_known_usage(usage) || self.content_has_usage(h, usage) {
                let code = usage.get("code").and_then(|c| c.str_at("code"));
                met.push(msg!("BINDING_ADDITIONAL_USAGE", code, display_usage(usage)));
            } else {
                ok = false;
            }
        }
        let note = met.join(", ");
        if ok {
            hint!(m, "informational", h.at(), false, "BINDING_ADDITIONAL_IN_SCOPE", reference, &note);
        }
        ok.then_some(note)
    }

    /// Whether the user said that a usage context applies.
    fn is_known_usage(&self, usage: &Node) -> bool {
        let key = |n: &Node| {
            let code = n.get("code")?;
            Some((code.str_at("system")?.to_string(), code.str_at("code")?.to_string()))
        };
        let codings = |n: &Node| -> Vec<(Option<String>, Option<String>)> {
            let concept = n.get("valueCodeableConcept");
            let text = |c: &Node, name: &str| c.str_at(name).map(str::to_string);
            concept.map_or(&[][..], |c| c.list("coding")).iter().map(|c| (text(c, "system"), text(c, "code"))).collect()
        };
        let wanted = codings(usage);
        let matches = |known: &Node| {
            key(known).is_some() && key(known) == key(usage) && codings(known).iter().any(|c| wanted.contains(c))
        };
        if self.settings.usage_contexts.iter().any(matches) {
            return true;
        }
        let Some(j) = &self.settings.jurisdiction else { return false };
        let is_jurisdiction = matches!(
            j.system.as_deref(),
            Some("urn:iso:std:iso:3166" | "urn:iso:std:iso:3166:-2" | "http://unstats.un.org/unsd/methods/m49/m49.htm")
        );
        is_jurisdiction
            && key(usage) == Some((USAGE_TYPES.to_string(), "jurisdiction".to_string()))
            && wanted.contains(&(j.system.clone(), j.code.clone()))
    }

    /// Whether a usage context that names an element of the profile is met by the content.
    fn content_has_usage(&self, h: &Holder, usage: &Node) -> bool {
        let code = usage.get("code");
        let system = code.and_then(|c| c.str_at("system"));
        let is_profile = |s: &str| s == h.profile.url || s == h.profile.versioned_url();
        let Some(element) = code.and_then(|c| c.str_at("code")).filter(|_| system.is_some_and(is_profile)) else {
            return false;
        };
        let resources = std::iter::successors(Some(h.stack.clone()), |p| p.parent.clone());
        let Some(resource) = resources.map(|p| p.el.clone()).find(|e| e.is_resource(&self.context)) else {
            return false;
        };
        let Some(wanted) = usage.get("valueCodeableConcept") else { return false };
        // As in Java, only the first coding of the usage counts.
        let Some(wanted) = wanted.list("coding").first() else { return false };
        let mut found = Vec::new();
        find_by_path(&mut found, &resource, element);
        let fits = |c: &El| {
            let same = |name: &str| c.text(name).as_deref() == wanted.str_at(name) && c.text(name).is_some();
            same("system") && same("code") && (wanted.str_at("version").is_none() || same("version"))
        };
        found.iter().any(|e| match e.fhir_type(&self.context).as_str() {
            "CodeableConcept" => e.children_named("coding").iter().any(fits),
            "Coding" => fits(e),
            _ => false,
        })
    }

    // ---- asking

    pub(super) fn working_language(&self, path: &Path) -> String {
        let stated = path.language().or_else(|| self.settings.language.clone());
        stated.unwrap_or_else(|| self.settings.locale.clone())
    }

    fn options(&self, path: &Path, source: Option<&StructureDefinition>) -> Result<ValidationOptions> {
        let mut options = self.settings.terminology.clone().with_language(&self.working_language(path));
        options.source = source.map(|sd| {
            Arc::new(Canonical::read("StructureDefinition", &sd.source, sd.package.clone()))
        });
        Ok(options)
    }

    fn ask(
        &self,
        path: &Path,
        question: &Question,
        set: Option<&Arc<ValueSet>>,
        source: Option<&StructureDefinition>,
    ) -> Result<ValidationResult> {
        let mut options = self.options(path, source)?;
        let on_server = |c: &Coding| c.system.as_deref().is_some_and(is_server_side);
        let answer = match question {
            Question::Code(c) => {
                options.source = None;
                self.terminology.validate_plain_code(&options, c, set)?
            }
            Question::Coding(c) => {
                options.use_client = !on_server(c);
                self.terminology.validate_coding(&options, c, set)?
            }
            Question::Concept(cc) => {
                // JAVA-BUG(code-beside-a-snomed-code): without a server, this leaves the other codings unchecked. Right
                // would be to do it only if there is one.
                options.use_client = !cc.borrow().codings.iter().any(on_server);
                self.terminology.validate_concept(&options, &mut cc.borrow_mut(), set)?
            }
        };
        let about_types = answer.issues.iter().any(|i| i.text().starts_with(SYSTEM_TYPES));
        Ok(match about_types {
            true => ValidationResult::found(Some("http://hl7.org/fhirpath/System"), None, None, None),
            false => answer,
        })
    }

    /// Java catches the exceptions of most checks against a value set, and warns with their text. Nothing if there was one.
    fn caught_with<T>(&self, m: &mut Messages, h: &Holder, id: &'static str, done: Result<T>) -> Result<Option<T>> {
        match done {
            Err(Failure::Exception(text)) => {
                warning!(m, "code-invalid", h.at(), false, id, text);
                Ok(None)
            }
            done => done.map(Some),
        }
    }

    /// Reports the issues of an answer, with a severity that depends on the binding.
    fn report_issues(
        &self,
        m: &mut Messages,
        h: &Holder,
        answer: &ValidationResult,
        ignore_cannot_infer: bool,
        strength: Option<BindingStrength>,
    ) -> bool {
        let mut ok = true;
        for issue in &answer.issues {
            let experimental = issue.message_id.as_deref() == Some("MSG_EXPERIMENTAL");
            if issue.is_tx("not-in-vs")
                || issue.is_tx("this-code-not-in-vs")
                || (issue.is_tx("cannot-infer") && ignore_cannot_infer)
                || (experimental && !self.settings.for_publication)
            {
                continue;
            }
            let message = self.message_for(h, issue, strength);
            let path = message.location.clone().unwrap_or_default();
            let id = message.message_id.clone().unwrap_or_default();
            if !m.is_suppressed(&path, &id, &[]) && !m.has(&message) {
                ok &= !message.severity.is_error();
                m.push(message);
            }
        }
        ok
    }

    fn message_for(&self, h: &Holder, issue: &Issue, strength: Option<BindingStrength>) -> ValidationMessage {
        let mut severity = issue.severity;
        let mut text = issue.text().to_string();
        if issue.is_tx("not-found") {
            let is_hl7 = text.contains("http://hl7.org/fhir") || text.contains("http://terminology.hl7.org");
            let strict = self.settings.unknown_systems_are_errors;
            let (level, note) = match strength {
                Some(BindingStrength::Required) if is_hl7 => {
                    (Severity::Error, Some("error because this is a required binding to an HL7 code system"))
                }
                Some(BindingStrength::Required) if strict => {
                    (Severity::Error, Some("error because this is a required binding"))
                }
                _ => (Severity::Warning, None),
            };
            let raise = strength == Some(BindingStrength::Required) && strict && level == Severity::Error;
            if severity < level || (raise && severity != level) {
                severity = level;
                if let Some(note) = note {
                    text = format!("{text} ({note})");
                }
            }
        }
        if issue.is_tx("invalid-display") && self.settings.terminology.display_warnings && severity == Severity::Error {
            severity = Severity::Warning;
        }
        let mut path = h.path.to_string();
        if let Some((_, rest)) = issue.expressions.first().and_then(|e| e.split_once('.')) {
            path = format!("{path}.{rest}");
        }
        let mut message = ValidationMessage::new(severity, issue.code, (h.el.line, h.el.col), Some(path), text);
        message.terminology = true;
        message.server = issue.server.clone();
        message.message_id = issue.message_id.clone();
        message
    }

    /// Withdraws warnings about an element that a stricter binding makes redundant.
    fn withdraw_tracked(&self, el: &El) {
        let mut state = self.state.borrow_mut();
        let gone = state.tracked.remove(&el.key()).unwrap_or_default();
        state.withdrawn.extend(gone);
    }

    fn track(&self, el: &El, m: &mut Messages, message: Option<ValidationMessage>) {
        let Some(mut message) = message else { return };
        let mut state = self.state.borrow_mut();
        // Java keeps the object, to which other text may be added before it is withdrawn.
        if let Some(i) = m.list.find_last(&message, |x| x.same_as(&message)) {
            if m.list[i].shared.is_none() {
                state.shared += 1;
                m.list.update(i, |reported| reported.shared = Some(state.shared));
            }
            message.shared = m.list[i].shared;
        }
        state.tracked.entry(el.key()).or_default().push(message);
    }

    /// Whether a binding is the one that the core definition of the element has.
    fn is_core_binding(&self, profile: &Structure, d: Option<&Definition>) -> bool {
        let Some(d) = d else { return false };
        let type_name = d.path.split('.').next().unwrap_or(&d.path);
        let Some(core) = self.find_profile(type_name, None) else { return false };
        let core = core.elements_or_none().iter().find(|e| e.path == d.path).and_then(|e| e.binding.as_ref());
        let (Some(core), Some(own)) = (core, d.binding.as_ref()) else { return false };
        let resolve = |url: Option<&str>, package| {
            let r = self.context.fetch_resource("ValueSet", url?, package)?;
            Some((r.node.str_at("url").map(str::to_string), r.node.str_at("version").map(str::to_string)))
        };
        let a = resolve(core.value_set.as_deref(), None);
        let b = resolve(own.value_set.as_deref(), profile.package.as_deref());
        core.strength == own.strength && a.is_some() && a == b
    }

    /// Whether to mention that a code is not in a preferred value set.
    fn mentions_preferred(&self, profile: &Structure, t: &Target) -> bool {
        !self.is_core_binding(profile, t.definition) || self.settings.for_publication
    }

    fn describe(&self, t: &Target) -> String {
        describe_set(t.reference, t.set.as_deref(), t.role, t.note.as_deref())
    }

    /// Reports a value set that cannot be found, perhaps because it is a code system.
    fn report_unknown_set(&self, m: &mut Messages, h: &Holder, reference: &str) -> bool {
        let is_system = self.code_system(reference).is_some();
        let id = "Terminology_TX_ValueSet_NotFound_CS";
        if !rule!(m, "code-invalid", h.at(), !is_system, id, reference) {
            return false;
        }
        warning!(m, "code-invalid", h.at(), false, "Terminology_TX_ValueSet_NotFound", reference);
        true
    }

    // ---- plain codes

    /// Checks a primitive with a binding.
    pub(super) fn check_primitive_binding(&self, m: &mut Messages, v: &Value) -> Result<bool> {
        let applies = matches!(v.type_name, "code" | "string" | "uri" | "url" | "canonical");
        if !applies || self.settings.no_terminology_checks {
            return Ok(true);
        }
        let h = Holder { el: v.el, path: v.path, profile: v.profile, stack: v.stack };
        let mut ok = true;
        let mut system = None;
        match self.target(v.definition, v.profile, true)? {
            Some(t) => {
                let answer = self.check_code_in(m, &h, v, &t, None, &mut ok)?;
                system = answer.and_then(|a| a.system);
            }
            None => {
                let name = format!("StructureDefinition[{}]", v.profile.versioned_url());
                let known = v.type_name != "code";
                hint!(m, "code-invalid", h.at(), known, "Terminology_TX_Binding_NoSource", v.path, name);
            }
        }
        for b in v.definition.additional_bindings() {
            let Some(t) = self.additional_target(m, &h, b)? else { continue };
            self.check_code_in(m, &h, v, &t, system.as_deref(), &mut ok)?;
        }
        Ok(ok)
    }

    fn check_code_in(
        &self,
        m: &mut Messages,
        h: &Holder,
        v: &Value,
        t: &Target,
        system: Option<&str>,
        ok: &mut bool,
    ) -> Result<Option<ValidationResult>> {
        let Some(strength) = t.strength else { return Ok(None) };
        if self.is_format_shortcut(v, t.reference) {
            return Ok(None);
        }
        let Some(set) = &t.set else {
            *ok &= self.report_unknown_set(m, h, t.reference);
            return Ok(None);
        };
        let coding = Coding::new(system, None, Some(v.text));
        let answer = match (strength, system) {
            (BindingStrength::Example, _) => None,
            (_, Some(_)) => Some(self.ask(h.stack, &Question::Coding(&coding), Some(set), Some(h.profile))),
            _ => Some(self.ask(h.stack, &Question::Code(v.text), Some(set), None)),
        };
        let answer = match answer {
            // Java catches exceptions for a Coding and a CodeableConcept, and here they end the validation of the file.
            Some(a) => match self.caught_with(m, h, "Terminology_TX_Error_Coding1", a)? {
                Some(a) => Some(a),
                None => return Ok(None),
            },
            None => None,
        };
        let required = strength == BindingStrength::Required;
        if let Some(a) = &answer {
            *ok &= self.report_issues(m, h, a, !required, Some(strength));
        }
        if required {
            self.withdraw_tracked(h.el);
        }
        let Some(a) = answer else { return Ok(None) };
        let (code, at) = ("code-invalid", || h.at());
        let message = a.message();
        if a.is_ok() {
            if let Some(text) = message {
                let (value, code) = (v.text, "informational");
                match a.severity {
                    Some(Severity::Information) => tx!(Information, m, code, at(), "TERMINOLOGY_TX_HINT", value, text),
                    _ => tx!(Warning, m, code, at(), "TERMINOLOGY_TX_WARNING", value, text),
                };
            }
            return Ok(Some(a));
        }
        let why = because(message.as_deref());
        if a.is_no_service() {
            tx!(Information, m, code, at(), "Terminology_TX_NoValid_15", v.text);
        } else if a.error_class == Some(ErrorClass::CodeSystemUnsupported) {
            let text = message.unwrap_or_else(|| "null".into());
            if required && self.settings.unknown_systems_are_errors {
                tx!(Error, m, code, at(), &text);
                *ok = false;
            } else {
                tx!(Warning, m, code, at(), &text);
            }
        } else if required {
            tx!(Error, m, code, at(), "Terminology_TX_NoValid_16", v.text, self.describe(t), why);
            *ok = false;
        } else if strength == BindingStrength::Extensible {
            let is_type = set.meta.url.as_deref() == Some("http://hl7.org/fhir/ValueSet/defined-types")
                && v.text.starts_with("http://hl7.org/fhirpath/System.");
            if let Some(maximum) = t.maximum {
                *ok &= self.check_maximum(m, h, maximum, &Question::Code(v.text))?;
            } else if !self.settings.no_extensible_warnings && !is_type {
                let id = "Terminology_TX_NoValid_17";
                let made = tx!(Warning, m, code, at(), id, v.text, self.describe(t), why);
                self.track(h.el, m, made);
            }
        } else if strength == BindingStrength::Preferred && self.mentions_preferred(h.profile, t) {
            tx!(Information, m, code, at(), "Terminology_TX_NoValid_18", v.text, self.describe(t), why);
        }
        Ok(Some(a))
    }

    /// Before R6, `CapabilityStatement.format` can use the short names of formats.
    fn is_format_shortcut(&self, v: &Value, reference: &str) -> bool {
        let base = v.definition.base_path.as_deref().unwrap_or(&v.definition.path);
        matches!(v.text, "xml" | "json" | "ttl")
            && !self.context.version.starts_with("6.")
            && reference.split('|').next() == Some(MIME_TYPES)
            && base == "CapabilityStatement.format"
    }

    /// Checks codes against the value set that limits an extensible one.
    fn check_maximum(&self, m: &mut Messages, h: &Holder, reference: &str, q: &Question) -> Result<bool> {
        let Some(set) = self.find_value_set(reference, Rule::Default, Some(h.profile))? else {
            return Ok(self.report_unknown_set(m, h, reference));
        };
        let source = (!matches!(q, Question::Code(_))).then_some(&**h.profile);
        let a = self.ask(h.stack, q, Some(&set), source);
        let Some(a) = self.caught_with(m, h, "Terminology_TX_Error_CodeableConcept_Max", a)? else { return Ok(true) };
        let ok = self.report_issues(m, h, &a, false, None);
        if a.is_ok() {
            return Ok(ok);
        }
        let role = if matches!(q, Question::Code(_)) { Role::Base } else { Role::Maximum };
        let name = describe_set(reference, Some(&set), role, None);
        let (code, at, message) = ("code-invalid", h.at(), a.message());
        if a.error_class.is_some_and(ErrorClass::is_infrastructure) {
            match q {
                Question::Concept(_) => tx!(Warning, m, code, at, "Terminology_TX_NoValid_7", name, message),
                _ => tx!(Warning, m, code, at, "Terminology_TX_NoValid_9", name, message, q.describe()),
            };
            return Ok(ok);
        }
        match q {
            Question::Concept(_) => tx!(Error, m, code, at, "Terminology_TX_NoValid_8", name, q.describe()),
            Question::Coding(c) => {
                tx!(Error, m, code, at, "Terminology_TX_NoValid_10", name, c.system.as_deref(), c.code.as_deref())
            }
            Question::Code(c) => {
                tx!(Error, m, code, at, "Terminology_TX_NoValid_11", name, None::<&str>, *c, message)
            }
        };
        Ok(false)
    }

    // ---- codings

    #[allow(clippy::too_many_arguments)]
    pub(super) fn check_coding(
        &self,
        m: &mut Messages,
        path: &str,
        el: &El,
        profile: &Structure,
        definition: &Definition,
        in_concept: bool,
        check_display: bool,
        stack: &Rc<Path>,
    ) -> Result<bool> {
        if in_concept && definition.binding.is_none() {
            return Ok(true);
        }
        let text = |name: &str| el.text(name);
        let (code, system, version, display) = (text("code"), text("system"), text("version"), text("display"));
        if code.is_some() {
            let id = "TERMINOLOGY_TX_SYSTEM_NO_CODE";
            warning!(m, "code-invalid", (el, path), system.is_some(), id);
        }
        let c = Coded {
            code: code.as_deref(),
            system: system.as_deref(),
            version: version.as_deref(),
            display: display.as_deref(),
        };
        self.check_coded_element(m, path, el, profile, definition, in_concept, check_display, stack, &c)
    }

    /// Checks an element with a code and system: a Coding, or a Quantity.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn check_coded_element(
        &self,
        m: &mut Messages,
        path: &str,
        el: &El,
        profile: &Structure,
        definition: &Definition,
        in_concept: bool,
        check_display: bool,
        stack: &Rc<Path>,
        c: &Coded,
    ) -> Result<bool> {
        let (Some(system), Some(code)) = (c.system, c.code) else { return Ok(true) };
        if self.settings.no_terminology_checks {
            return Ok(true);
        }
        let h = Holder { el, path, profile, stack };
        let mut ok = true;
        let mut checked = false;
        if definition.binding.is_some() {
            let coding = read_coding(el);
            let mut check = || {
                match self.target(definition, profile, false)? {
                    Some(t) => ok = self.check_coding_in(m, &h, c, &coding, &t, &mut checked)?,
                    None if !in_concept => {
                        let name = format!("StructureDefinition[{}]", profile.versioned_url());
                        hint!(m, "code-invalid", h.at(), false, "Terminology_TX_Binding_NoSource", path, name);
                    }
                    None => {}
                }
                for b in definition.additional_bindings() {
                    let Some(t) = self.additional_target(m, &h, b)? else { continue };
                    ok &= self.check_coding_in(m, &h, c, &coding, &t, &mut checked)?;
                }
                Ok(())
            };
            let done = check();
            self.caught_with(m, &h, "Terminology_TX_Error_Coding1", done)?;
        }
        if !checked {
            let schemes = ["http:", "https:", "urn:"];
            let valid = schemes.iter().any(|s| system.starts_with(s));
            ok &= rule!(m, "code-invalid", h.at(), valid, "Terminology_TX_System_Relative");
            let is_set = self.context.finds("ValueSet", system);
            ok &= rule!(m, "code-invalid", h.at(), !is_set, "Terminology_TX_System_ValueSet2", system);
            if ok {
                // JAVA-BUG(display-of-a-pinned-version): without the version that the value set asks for, so the
                // display of the latest version counts too.
                // JAVA-BUG(version-that-is-not-there): if the version of the coding is not there, the code is checked
                // against another one. Right would be to leave it at the warning.
                ok = self.check_code(m, &h, system, code, c, check_display)?;
            }
        }
        Ok(ok)
    }

    fn check_coding_in(
        &self,
        m: &mut Messages,
        h: &Holder,
        c: &Coded,
        coding: &Coding,
        t: &Target,
        checked: &mut bool,
    ) -> Result<bool> {
        let Some(set) = &t.set else { return Ok(self.report_unknown_set(m, h, t.reference)) };
        let strength = t.strength;
        if strength == Some(BindingStrength::Example) {
            return Ok(true);
        }
        *checked = true;
        let question = Question::Coding(coding);
        let a = self.ask(h.stack, &question, Some(set), Some(h.profile))?;
        let extensible = strength == Some(BindingStrength::Extensible);
        let required = strength == Some(BindingStrength::Required);
        let preferred = strength == Some(BindingStrength::Preferred);
        let mut ok = self.report_issues(m, h, &a, extensible, strength);
        if required {
            self.withdraw_tracked(h.el);
        }
        let (code, at, message) = ("code-invalid", || h.at(), a.message());
        if a.is_ok() {
            if let Some(text) = message {
                match a.severity {
                    Some(Severity::Information) => tx!(Information, m, code, at(), &text),
                    _ => tx!(Warning, m, code, at(), &text),
                };
            }
            return Ok(ok);
        }
        let full = full_code(c.system, c.code);
        let quiet = self.settings.no_extensible_warnings;
        if a.is_no_service() {
            tx!(Information, m, code, at(), "Terminology_TX_Binding_NoServer", full);
        } else if let Some(class) = a.error_class.filter(|c| !c.is_infrastructure()) {
            if required && matches!(class, ErrorClass::CodeSystemUnsupported | ErrorClass::CodeSystemUnsupportedVersion) {
                ok &= self.report_unknown_system(m, h, &a, c.system.unwrap_or_default(), coding.version.as_deref())?;
            } else if required {
                tx!(Error, m, code, at(), "Terminology_TX_Confirm_4a", self.describe(t), message, full);
                ok = false;
            } else if extensible {
                if let Some(maximum) = t.maximum {
                    self.check_maximum(m, h, maximum, &question)?;
                } else if !quiet {
                    let made = tx!(Warning, m, code, at(), "Terminology_TX_Confirm_5", self.describe(t), full);
                    self.track(h.el, m, made);
                }
            } else if preferred && self.mentions_preferred(h.profile, t) {
                // JAVA-BUG(maximum-of-a-preferred-binding): the maximum value set is not asked here, though it holds
                // for
                // a preferred binding, too.
                tx!(Information, m, code, at(), "Terminology_TX_Confirm_6", self.describe(t), full);
            }
        } else if required {
            let why = because(message.as_deref());
            tx!(Error, m, code, at(), "Terminology_TX_NoValid_12", self.describe(t), why, full);
            ok = false;
        } else if extensible {
            let why = because(message.as_deref());
            if let Some(maximum) = t.maximum {
                ok &= self.check_maximum(m, h, maximum, &question)?;
            } else if !quiet {
                let full = full_code(coding.system.as_deref(), coding.code.as_deref());
                let made = tx!(Warning, m, code, at(), "Terminology_TX_NoValid_13", self.describe(t), why, full);
                self.track(h.el, m, made);
            }
        } else if preferred && self.mentions_preferred(h.profile, t) {
            let why = because(message.as_deref());
            tx!(Information, m, code, at(), "Terminology_TX_NoValid_14", self.describe(t), why, full);
        }
        Ok(ok)
    }

    /// Reports an unknown code system, unless the answer did.
    fn report_unknown_system(
        &self,
        m: &mut Messages,
        h: &Holder,
        a: &ValidationResult,
        system: &str,
        version: Option<&str>,
    ) -> Result<bool> {
        let said = |i: &Issue| {
            matches!(i.message_id.as_deref(), Some("UNKNOWN_CODESYSTEM" | "CODESYSTEM_UNSUPPORTED_VERSION"))
        };
        if a.issues.iter().any(said) {
            return Ok(true);
        }
        let version = match version {
            Some(v) => Some(v),
            None => self.fixed_version(system)?,
        };
        let at = Place::from((h.el, format!("{}.system", h.path)));
        let strict = self.settings.unknown_systems_are_errors;
        let code = "code-invalid";
        match (version, strict) {
            (Some(v), true) => tx!(Error, m, code, at, "UNKNOWN_CODESYSTEM_VERSION_UNK", system, v),
            (None, true) => tx!(Error, m, code, at, "UNKNOWN_CODESYSTEM", system),
            (Some(v), false) => tx!(Warning, m, code, at, "UNKNOWN_CODESYSTEM_VERSION_UNK", system, v),
            (None, false) => tx!(Warning, m, code, at, "UNKNOWN_CODESYSTEM", system),
        };
        Ok(!strict)
    }

    /// The version of a code system that the parameters fix, for a coding without one. Java looks for `|1` where it means
    /// `|`, so it only finds a version that begins with 1, and gives the bar with it.
    fn fixed_version(&self, system: &str) -> Result<Option<&str>> {
        let is_for = |t: &&str| t.strip_prefix(system).is_some_and(|rest| rest.starts_with('|'));
        let all = self.terminology.parameters().iter().filter(|p| matches!(p.name.as_str(), "system-version" | "force-system-version"));
        let Some(fixed) = all.filter_map(Parameter::text).find(is_for) else { return Ok(None) };
        let length = fixed.encode_utf16().count();
        let from = fixed.find("|1").ok_or_else(|| Failure::Exception(format!("begin -1, end {length}, length {length}")))?;
        Ok(Some(&fixed[from..]))
    }

    /// Checks a code against its code system alone.
    fn check_code(
        &self,
        m: &mut Messages,
        h: &Holder,
        system: &str,
        code: &str,
        c: &Coded,
        check_display: bool,
    ) -> Result<bool> {
        let support = self.terminology.system_support(system, c.version);
        let kind = "code-invalid";
        if support.supported {
            let display = c.display.filter(|_| check_display);
            let coding = Coding::new(Some(system), c.version, Some(code)).with_display(display);
            let mut options = self.options(h.stack, None)?;
            options.use_client = self.settings.terminology.use_client;
            let a = self.terminology.validate_coding(&options, &coding, None)?;
            let ok = self.report_issues(m, h, &a, false, None);
            let Some(text) = a.message().filter(|_| !a.message_is_in_issues()) else { return Ok(ok) };
            let id = "Terminology_PassThrough_TX_Message";
            if a.is_ok() {
                tx!(Warning, m, kind, h.at(), id, text, system, code);
                return Ok(ok);
            }
            if a.error_class.is_some_and(ErrorClass::is_infrastructure) || a.severity == Some(Severity::Warning) {
                tx!(Warning, m, kind, h.at(), &text);
            } else if a.severity == Some(Severity::Information) {
                tx!(Information, m, kind, h.at(), &text);
            } else {
                tx!(Error, m, kind, h.at(), id, text, system, code);
                return Ok(false);
            }
            return Ok(ok);
        }
        self.check_unsupported_system(m, h, system, code, c, support.reason.as_deref())
    }

    /// Says what is wrong with a code system that codes cannot be checked against.
    fn check_unsupported_system(
        &self,
        m: &mut Messages,
        h: &Holder,
        system: &str,
        code: &str,
        c: &Coded,
        reason: Option<&str>,
    ) -> Result<bool> {
        const KNOWN: [&str; 5] = [
            "http://loinc.org",
            "http://unitsofmeasure.org",
            "http://hl7.org/fhir/sid/icd-9-cm",
            "http://snomed.info/sct",
            "http://www.nlm.nih.gov/research/umls/rxnorm",
        ];
        let kind = "code-invalid";
        let secure = |s: &str| system.starts_with(s) || system.starts_with(&s.replace("http:", "https:"));
        if secure("http://build.fhir.org") {
            let suggestion = self.suggest_system(system, true);
            return Ok(rule!(m, kind, h.at(), false, "TERMINOLOGY_TX_SYSTEM_WRONG_BUILD", system, suggestion));
        }
        if secure("http://hl7.org/fhir") || secure("http://www.hl7.org/fhir") {
            if urls::is_sid_code_system(system) || system.starts_with("http://hl7.org/fhir/test") {
                return Ok(true);
            }
            if system.ends_with(".html") {
                let suggestion = self.suggest_system(system, false);
                return Ok(rule!(m, kind, h.at(), false, "TERMINOLOGY_TX_SYSTEM_WRONG_HTML", system, suggestion));
            }
            let cs = self.code_system(system);
            if !rule!(m, kind, h.at(), cs.is_some(), "Terminology_TX_System_Unknown", system) {
                return Ok(false);
            }
            let concept = cs.as_ref().and_then(|cs| Some(&cs.concepts[cs.find(code)?]));
            let at = (h.el, format!("{}.system", h.path));
            if !warning!(m, kind, at, concept.is_some(), "UNKNOWN_CODESYSTEM", system, code) {
                return Ok(false);
            }
            let defined = concept.and_then(|c| c.display.as_deref());
            let same = c.display.is_none() || c.display == defined;
            return Ok(warning!(m, kind, h.at(), same, "Terminology_TX_Display_Wrong", defined));
        }
        if self.terminology.is_offline() && KNOWN.contains(&system) {
            let id = "Error_validating_code_running_without_terminology_services";
            tx!(Warning, m, "business-rule", h.at(), id, code, system);
            return Ok(true);
        }
        let extends = |s: &str| s != KNOWN[2] && system.starts_with(s) && system != s;
        if KNOWN.iter().any(|s| extends(s)) {
            return Ok(rule!(m, kind, h.at(), false, "Terminology_TX_System_Invalid", system));
        }
        if is_server_side(system) {
            let id = "TERMINOLOGY_TX_SYSTEM_UNSUPPORTED";
            warning!(m, "business-rule", h.at(), false, id, system, c.version, reason);
            return Ok(true);
        }
        let mut ok = true;
        if self.context.finds("ValueSet", system) {
            ok = rule!(m, kind, h.at(), false, "Terminology_TX_System_ValueSet", system);
        }
        let mut done = false;
        if let Some(rest) = system.strip_prefix("https:").filter(|r| r.len() > 1) {
            let plain = format!("http:{rest}");
            let known = [KNOWN[0], KNOWN[1], KNOWN[3], KNOWN[4]].contains(&plain.as_str());
            if known || self.code_system(&plain).is_some() {
                rule!(m, kind, h.at(), false, "TERMINOLOGY_TX_SYSTEM_HTTPS", system);
                done = true;
            }
        }
        let is_example = system.starts_with("http://example.org") || system.starts_with("https://example.org");
        if is_example && self.settings.allow_examples {
            return Ok(ok);
        }
        match self.code_system(system) {
            None => {
                let at = (h.el, format!("{}.system", h.path));
                hint!(m, "unknown", at, done, "UNKNOWN_CODESYSTEM", system);
            }
            Some(cs) => {
                let package = cs.meta.package.as_ref().map_or("non-package source".into(), |p| p.vid());
                let usable = cs.content != Some(Content::NotPresent);
                let id = "TERMINOLOGY_TX_SYSTEM_NOT_USABLE";
                if hint!(m, "unknown", h.at(), usable, id, system, package) {
                    let id = "Unexpected internal condition - unsupported code system could be supported? (url = {0})";
                    ok = rule!(m, "unknown", h.at(), false, id, cs.versioned_url());
                }
            }
        }
        Ok(ok)
    }

    /// The code system that a page of the specification is about.
    fn suggest_system(&self, page: &str, is_build: bool) -> String {
        let base = "http://hl7.org/fhir/";
        let name = |marker: &str, skip: usize| page.find(marker).map(|i| page[i + skip..].replace(".html", ""));
        // JAVA-BUG(system-of-a-value-set-page): the second is off by two, so it never finds anything. Right would be
        // 10.
        let found = name("/codesystem-", 12).or_else(|| name("/valueset-", 8));
        let found = match found {
            Some(n) => Some(format!("{base}{n}")),
            None if is_build => {
                page.replace("https://", "http://").get(22..).map(|r| format!("{base}{}", r.replace(".html", "")))
            }
            None => None,
        };
        let known = found.filter(|u| self.code_system(u).is_some());
        known.unwrap_or_else(|| "{unable to determine intended url}".into())
    }

    // ---- concepts

    /// Checks a CodeableConcept. Also says whether displays still have to be checked.
    pub(super) fn check_concept(
        &self,
        m: &mut Messages,
        path: &str,
        el: &El,
        profile: &Structure,
        definition: &Definition,
        stack: &Rc<Path>,
    ) -> Result<(bool, bool)> {
        if self.settings.no_terminology_checks {
            return Ok((true, true));
        }
        let h = Holder { el, path, profile, stack };
        let mut codings: Vec<_> = crate::budget::collect(el.children_named("coding").iter().map(read_coding));
        // Java's `hasCoding` ignores those with nothing in them.
        if codings.iter().all(|c| [&c.system, &c.version, &c.code, &c.display].iter().all(|v| v.is_none())) {
            codings.clear();
        }
        let concept = CodeableConcept::new(codings, el.text("text"));
        let concept = RefCell::new(concept);
        let (mut ok, mut check_display, mut checked) = (true, true, false);
        if definition.binding.is_some() {
            let done = self.check_concept_bindings(
                m, path, el, profile, definition, stack, &concept, &mut checked, &mut ok, &mut check_display,
            )?;
            if checked && done {
                self.check_translations(m, stack, &concept.borrow())?;
            }
        }
        if !checked {
            if has_coding(&concept.borrow()) {
                let a = self.ask(stack, &Question::Concept(&concept), None, None);
                let Some(a) = self.caught_with(m, &h, FAULT, a)? else { return Ok((ok, check_display)) };
                ok &= self.report_issues(m, &h, &a, false, None);
            }
            self.check_translations(m, stack, &concept.borrow())?;
        }
        Ok((ok, check_display))
    }

    /// Checks a concept against the binding of a definition and its additional ones. False if a fault ended that.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn check_concept_bindings(
        &self,
        m: &mut Messages,
        path: &str,
        el: &El,
        profile: &Structure,
        definition: &Definition,
        stack: &Rc<Path>,
        concept: &RefCell<CodeableConcept>,
        checked: &mut bool,
        ok: &mut bool,
        check_display: &mut bool,
    ) -> Result<bool> {
        let h = Holder { el, path, profile, stack };
        match self.target(definition, profile, false)? {
            Some(t) => match self.check_concept_in(m, &h, concept, &t, checked, ok, *check_display)? {
                Some(display) => *check_display = display,
                None => return Ok(false),
            },
            None => {
                let name = format!("StructureDefinition[{}]", profile.versioned_url());
                hint!(m, "code-invalid", h.at(), false, "Terminology_TX_Binding_NoSource", path, name);
            }
        }
        for b in definition.additional_bindings() {
            let Some(t) = self.additional_target(m, &h, b)? else { continue };
            match self.check_concept_in(m, &h, concept, &t, checked, ok, *check_display)? {
                Some(display) => *check_display &= display,
                None => return Ok(false),
            }
        }
        Ok(true)
    }

    /// Whether displays still have to be checked, or nothing if a fault ended the check.
    #[allow(clippy::too_many_arguments)]
    fn check_concept_in(
        &self,
        m: &mut Messages,
        h: &Holder,
        concept: &RefCell<CodeableConcept>,
        t: &Target,
        checked: &mut bool,
        ok: &mut bool,
        mut check_display: bool,
    ) -> Result<Option<bool>> {
        let Some(set) = &t.set else {
            *ok &= self.report_unknown_set(m, h, t.reference);
            return Ok(Some(check_display));
        };
        let strength = t.strength;
        let (extensible, required) =
            (strength == Some(BindingStrength::Extensible), strength == Some(BindingStrength::Required));
        let quiet = self.settings.no_extensible_warnings;
        let (code, at) = ("code-invalid", || h.at());
        if !has_coding(&concept.borrow()) {
            if required {
                *ok = rule!(m, code, at(), false, "Terminology_TX_Code_ValueSet", self.describe(t));
            } else if let (true, Some(maximum)) = (extensible, t.maximum) {
                let id = "Terminology_TX_Code_ValueSetMax";
                *ok = rule!(m, code, at(), false, id, maximum, set.versioned_url());
            } else if extensible && !quiet {
                warning!(m, code, at(), false, "Terminology_TX_Code_ValueSet_Ext", self.describe(t));
            }
            return Ok(Some(check_display));
        }
        if strength == Some(BindingStrength::Example) {
            return Ok(Some(check_display));
        }
        if required {
            self.withdraw_tracked(h.el);
        }
        // The answer changes nothing, but asking may make the terminology service give up on its server.
        for c in &concept.borrow().codings {
            let system = c.system.as_deref().filter(|s| !s.is_blank());
            if system.is_some_and(|s| self.terminology.system_support(s, c.version.as_deref()).supported) {
                break;
            }
        }
        *checked = true;
        let question = Question::Concept(concept);
        let a = self.ask(h.stack, &question, Some(set), Some(h.profile));
        let Some(a) = self.caught_with(m, h, FAULT, a)? else { return Ok(None) };
        *ok &= self.report_issues(m, h, &a, false, strength);
        if a.is_ok() {
            match (a.message(), a.trimmed_message()) {
                (None, _) => {
                    if extensible {
                        self.withdraw_tracked(h.el);
                    }
                    check_display = false;
                }
                (Some(all), Some(rest)) => {
                    if a.severity == Some(Severity::Information) {
                        tx!(Information, m, code, at(), &all);
                    } else {
                        check_display = false;
                        tx!(Warning, m, code, at(), &rest);
                    }
                }
                _ => {}
            }
            return Ok(Some(check_display));
        }
        let (name, codes) = (self.describe(t), question.describe());
        let preferred = strength == Some(BindingStrength::Preferred);
        match a.error_class {
            Some(ErrorClass::NoService) => {
                if required || (extensible && t.maximum.is_some()) {
                    tx!(Information, m, code, at(), "TERMINOLOGY_TX_NOSVC_BOUND_REQ", t.reference);
                } else if extensible {
                    tx!(Information, m, code, at(), "TERMINOLOGY_TX_NOSVC_BOUND_EXT", t.reference);
                }
            }
            Some(class) if class.is_infrastructure() => {
                let class = class.name();
                if required {
                    tx!(Warning, m, code, at(), "Terminology_TX_Confirm_1_CC", t.reference, class);
                } else if let (true, Some(maximum)) = (extensible, t.maximum) {
                    *ok &= self.check_maximum(m, h, maximum, &question)?;
                } else if extensible && !quiet {
                    let made = tx!(Warning, m, code, at(), "Terminology_TX_Confirm_2_CC", t.reference, class);
                    self.track(h.el, m, made);
                } else if preferred && self.mentions_preferred(h.profile, t) {
                    tx!(Information, m, code, at(), "Terminology_TX_Confirm_3_CC", t.reference, class);
                }
            }
            Some(ErrorClass::CodeSystemUnsupported) => {}
            _ => {
                if required {
                    // JAVA-BUG(none-of-the-codings): this is also said if a coding is in the value set, and another has
                    // an
                    // error. Right would be to say it only if none is.
                    tx!(Error, m, code, at(), "Terminology_TX_NoValid_1_CC", name, codes);
                    *ok = false;
                } else if extensible {
                    if let Some(maximum) = t.maximum {
                        *ok &= self.check_maximum(m, h, maximum, &question)?;
                    }
                    if !quiet {
                        let made = tx!(Warning, m, code, at(), "Terminology_TX_NoValid_2_CC", name, codes);
                        self.track(h.el, m, made);
                    }
                } else if preferred && self.mentions_preferred(h.profile, t) {
                    tx!(Information, m, code, at(), "Terminology_TX_NoValid_3_CC", name, codes);
                }
            }
        }
        Ok(Some(check_display))
    }
}

/// What Java warns with where the check of a concept ends with a fault.
const FAULT: &str = "Terminology_TX_Error_CodeableConcept";

/// Whether a concept has a coding with something in it.
fn has_coding(concept: &CodeableConcept) -> bool {
    let parts = |c: &Coding| [&c.system, &c.version, &c.code, &c.display].into_iter().any(Option::is_some);
    concept.codings.iter().any(parts)
}

/// A coding with what matters for validation.
fn read_coding(el: &El) -> Coding {
    let (system, version, code) = (el.text("system"), el.text("version"), el.text("code"));
    Coding::new(system.as_deref(), version.as_deref(), code.as_deref()).with_display(el.text("display").as_deref())
}

/// Names a value set in a message, with what it was found to be and why it applies.
fn describe_set(reference: &str, set: Option<&ValueSet>, role: Role, note: Option<&str>) -> String {
    let name = match set {
        None => reference.to_string(),
        Some(vs) => {
            let (url, version) = match reference.rsplit_once('|') {
                Some((u, v)) => (u, Some(v)),
                None => (reference, None),
            };
            let versioned = vs.versioned_url();
            let title = tree::present("ValueSet", &versioned, Some(&vs.node));
            if vs.meta.url.as_deref() == Some(url) && (version.is_none() || version == vs.meta.version.as_deref()) {
                format!("'{title}' ({versioned})")
            } else {
                format!("{reference}(which actually refers to '{title}' ({versioned}))")
            }
        }
    };
    match role {
        Role::Base => name,
        Role::Maximum => msg!("BINDING_MAX", name),
        Role::Additional if is_empty(note) => msg!("BINDING_ADDITIONAL_D", name, note),
        Role::Additional => msg!("BINDING_ADDITIONAL_UC", name, note),
    }
}

/// The value of a UsageContext, in short.
fn display_usage(usage: &Node) -> String {
    let Some(value) = tree::choice(usage, "value") else { return "null".into() };
    let concept = value.value.filter(|_| value.type_name == "CodeableConcept");
    let Some(concept) = concept else { return value.type_name.to_string() };
    let code = concept.list("coding").iter().find_map(|c| c.str_at("code"));
    code.or(concept.str_at("text")).unwrap_or("null").to_string()
}

/// Elements whose path is the given one, which has indexes only where they matter.
fn find_by_path(found: &mut Vec<El>, el: &El, path: &str) {
    // JAVA-BUG(usage-of-an-additional-binding): the path of an element begins at the root of the file, and the wanted one
    // at the type of the resource. Right would be to begin at the resource that the profile is about.
    let (own, wanted): (Vec<&str>, Vec<&str>) = (crate::budget::collect(el.path.split('.')), crate::budget::collect(path.split('.')));
    let same = |(a, b): (&&str, &&str)| {
        if b.contains('[') { a == b } else { a.split('[').next() == Some(*b) }
    };
    if own.len() == wanted.len() && own.iter().zip(&wanted).all(same) {
        found.push(el.clone());
    } else if path.starts_with(&el.path) {
        el.all_children().for_each(|c| find_by_path(found, &c, path));
    }
}
