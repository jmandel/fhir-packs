//! `StructureDefinitionValidator`: the rules for profiles, extensions, types and logical models.

mod binding;
mod compliance;
mod constraints;
mod elements;
mod fixed_codes;
pub(crate) mod generate;
mod limits;
mod load;
mod loinc;
pub(super) mod navigator;
mod obligation;
mod snomed;
mod types;
pub(super) mod versions;


use crate::chain::try_chain;
use crate::context;
use crate::convert::Release;
use crate::resolution::Rule;
use crate::validator::nulls::null_pointer;
use super::super::node::El;
use super::super::path::Path;
use super::super::report::Messages;
use super::super::{Failure, Result, Structure, Validator};
use crate::definitions::{ext, ElementDefinition, SdKind, StructureDefinition};
use crate::fhirpath::host::{ConstantMode, Host};
use crate::fhirpath::TypeDetails;
use crate::{hint, rule, tree, version, warning};
use elements::Elements;
use navigator::Navigator;
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;

const EXTENSION: &str = "http://hl7.org/fhir/StructureDefinition/Extension";
const COMPLIES_WITH: &str = "http://hl7.org/fhir/StructureDefinition/structuredefinition-compliesWithProfile";
const VERSION_USE: &str = "http://hl7.org/fhir/StructureDefinition/version-specific-use";

/// The structure being validated.
struct Subject<'a> {
    el: &'a El,
    /// As the snapshot generator left it. There is no snapshot if it failed, or is not needed.
    sd: Structure,
    base: Structure,
    url: Option<String>,
    version: Option<String>,
    /// The type as it is stated, which is a URL for logical models.
    stated_type: Option<String>,
    logical: bool,
    constraint: bool,
    experimental: bool,
}

/// `sd.toString()`
fn display(sd: &StructureDefinition) -> String {
    format!("StructureDefinition[{}]", sd.versioned_url())
}

/// The first element at a path, which may lack the `[x]` of a choice.
fn element_by_path<'a>(sd: &'a StructureDefinition, path: &str) -> Option<&'a Arc<ElementDefinition>> {
    sd.elements_or_none().iter().find(|e| e.path == path || e.path.strip_suffix("[x]") == Some(path))
}

/// The primitive values of all extensions with a URL.
fn extension_values<'a>(sd: &'a StructureDefinition, urls: &[&str]) -> Vec<&'a str> {
    let extensions = sd.source.list("extension").iter();
    let named = extensions.filter(|e| e.str_at("url").is_some_and(|u| urls.contains(&u)));
    named.filter_map(|e| tree::choice(e, "value")?.text()).collect()
}

fn read_flag(sd: Option<&Structure>, urls: &[&str]) -> bool {
    sd.is_some_and(|sd| tree::is_flagged(&sd.source, urls))
}

/// For checking expressions in definitions. `has_context` is whether Java passes a context, which
/// lets the application resolve names.
pub(super) struct Checking {
    pub has_context: bool,
}

impl Host for Checking {
    fn has_context(&self) -> bool {
        self.has_context
    }

    fn constant_type(&self, _: &str, _: ConstantMode) -> crate::fhirpath::Result<Option<TypeDetails>> {
        Ok(None)
    }

    fn function(&self, name: &str) -> Option<(usize, usize)> {
        super::super::host::Functions.function(name)
    }

    fn check_function(&self, name: &str, focus: &TypeDetails, _: &[TypeDetails]) -> crate::fhirpath::Result<TypeDetails> {
        Ok(super::super::host::returned(name, focus))
    }
}

impl Validator {
    /// The structure with a canonical URL, whatever refers to it.
    pub(super) fn structure(&self, url: Option<&str>) -> Option<Structure> {
        self.context.fetch_structure(url?, None)
    }

    /// What it is based on, without regard to its package. Java refuses some rules for finding it.
    pub(super) fn structure_base(&self, sd: &StructureDefinition) -> Result<Option<Structure>> {
        Rule::stated_of(&sd.source, "baseDefinition")?;
        Ok(self.structure(sd.base.as_deref()))
    }

    pub(super) fn check_structure_definition(&self, m: &mut Messages, el: &El, path: &Rc<Path>) -> Result<bool> {
        let mut ok = true;
        if el.has_child("baseDefinition") {
            ok &= self.check_circular_base(m, el, path)?;
        }
        let at = path.literal();
        let mut sd = None;
        let mut base = None;
        let prepared = context::if_clear(|| self.prepare(m, el, path, &mut ok, &mut sd, &mut base));
        if let Err(e) = self.unless_fatal(prepared)? {
            ok &= rule!(m, "exception", &*at, false, "ERROR_GENERATING_SNAPSHOT", e);
        }
        let (Some(sd), Some(base)) = (sd, base) else { return Ok(ok) };
        let subject = Subject {
            el,
            url: el.text("url"),
            version: el.text("version"),
            stated_type: el.text("type"),
            logical: el.text("kind").as_deref() == Some("logical"),
            constraint: el.text("derivation").as_deref() == Some("constraint"),
            experimental: el.text("experimental").as_deref() == Some("true"),
            sd,
            base,
        };
        let checked = context::if_clear(|| self.check_content(m, &subject, path, &mut ok));
        if let Err(e) = self.unless_fatal(checked)? {
            ok &= rule!(m, "exception", &*at, false, "ERROR_PROCESSING_SNAPSHOT", e);
        }
        Ok(ok)
    }

    /// For `catch (Exception e)`: gives the message of an exception, but passes on an `Error`.
    fn unless_fatal<T>(&self, r: Result<T>) -> Result<std::result::Result<T, String>> {
        match r {
            Err(Failure::Fatal(e)) => Err(Failure::Fatal(e)),
            r => Ok(self.caught(r)),
        }
    }

    fn check_circular_base(&self, m: &mut Messages, el: &El, path: &Rc<Path>) -> Result<bool> {
        let url = el.text("url");
        let mut last = url.clone();
        let mut base = el.text("baseDefinition");
        for sd in try_chain(self.structure(base.as_deref()), |sd| self.structure_base(sd)) {
            let sd = sd?;
            let Some(url) = &url else {
                // JAVA-BUG(profile-without-a-url): a definition without a URL is compared with those that it is based on,
                // which ends the validation. Right would be to compare nothing.
                return Err(null_pointer("String.equals(Object)", "\"url\""));
            };
            if *url == sd.url {
                return Ok(rule!(m, "unknown", path, false, "SD_CIRCULAR_DEFINITION", url, last));
            }
            last = base;
            base = sd.base.clone();
        }
        Ok(true)
    }

    /// Reads the structure, and compares it with its base. Generates the snapshot of a profile, to
    /// report what the generator says.
    fn prepare(
        &self,
        m: &mut Messages,
        el: &El,
        path: &Rc<Path>,
        ok: &mut bool,
        structure: &mut Option<Structure>,
        base: &mut Option<Structure>,
    ) -> Result<()> {
        let at = path.literal();
        let at = &*at;
        let sd = structure.insert(Arc::new(self.load_definition(el)?)).clone();
        *ok &= self.check_extension_contexts(m, el, path)?;
        // For Java an element with extensions alone is there too.
        let has = |name: &str| {
            sd.source.str_at(name).is_some_and(|t| !t.is_empty())
                || tree::extra(&sd.source, name).is_some_and(|e| !tree::is_empty(e))
        };
        let (has_base, has_derivation) = (has("baseDefinition"), has("derivation"));
        if !matches!(sd.url.strip_prefix(crate::definitions::FHIR_SD), Some("Base" | "Element" | "Resource")) {
            *ok &= rule!(m, "required", at, has_base && has_derivation, "SD_MUST_HAVE_BASE_AND_DERIVATION", self.stated(&sd, "url"));
        }
        let supplied = sd.elements_or_none().len();
        let mut bare = (*sd).clone();
        bare.set_elements(Arc::default());
        let sd = structure.insert(Arc::new(bare)).clone();
        // An empty text is a type for Java here, though not one that the structure "has".
        let has_no_type = sd.source.str_at("type").is_none();
        if sd.kind == SdKind::Logical && has_no_type {
            return Err(null_pointer("String.contains(java.lang.CharSequence)", "\"t\""));
        }
        *base = self.structure_base(&sd)?;
        let what = "StructureDefinition, so can't check the differential";
        let id = "Unable_to_find_base__for_";
        warning!(m, "not-found", at, base.is_some(), id, sd.source.str_at("baseDefinition"), what);
        let Some(base) = base.clone() else { return Ok(()) };

        if rule!(m, "not-found", at, has_derivation, "SD_MUST_HAVE_DERIVATION", self.stated(&sd, "url")) {
            self.check_type_parameter(m, at, &base, &sd)?;
            let kind = sd.source.str_at("kind").filter(|k| !k.is_empty());
            let base_kind = base.source.str_at("kind").filter(|k| !k.is_empty());
            let (Some(kind), Some(_)) = (kind, base_kind) else {
                let call = "org.hl7.fhir.model.core.StructureDefinition$StructureDefinitionKind.toCode()";
                return Err(null_pointer(call, "the return value of \"org.hl7.fhir.model.core.StructureDefinition.getKind()\""));
            };
            let fits = base.is_abstract || Some(kind) == base_kind;
            let id = "SD_CONSTRAINED_KIND_NO_MATCH";
            *ok &= rule!(m, "not-found", at, fits, id, kind, base_kind, &base.type_name, &base.url);
            let stated = self.stated(&sd, "type");
            let same_type = !sd.type_name.is_empty() && sd.type_name == base.type_name;
            let type_name = Some(sd.type_name.as_str()).filter(|t| !t.is_empty());
            if has_no_type && has("type") {
                let what = "the return value of \"org.hl7.fhir.model.core.StructureDefinition.getType()\"";
                return Err(null_pointer("String.equals(Object)", what));
            }
            if sd.constraint {
                let id = "SD_CONSTRAINED_TYPE_NO_MATCH";
                *ok &= rule!(m, "not-found", at, same_type, id, stated, self.stated(&base, "type"));
                let done = self.generate_snapshot(m, at, &base, &sd, ok, structure)?;
                let now = done.elements_or_none().len();
                *structure = Some(Arc::new(done));
                if supplied > 0 && self.settings.check_snapshots {
                    *ok &= rule!(m, "not-found", at, supplied == now, "SNAPSHOT_EXISTING_PROBLEM", supplied, now);
                }
            } else {
                let differs = type_name.is_some() && !same_type;
                let id = "SD_SPECIALIZED_TYPE_MATCHES";
                *ok &= rule!(m, "not-found", at, differs, id, stated, self.stated(&base, "type"));
            }
        } else {
            *ok = false;
        }
        if el.text("derivation").as_deref() == Some("constraint") {
            let (kind, base_kind) = (el.text("kind"), base.source.str_at("kind"));
            let same = kind.as_deref() == base_kind;
            *ok &= rule!(m, "not-found", at, same, "SD_DERIVATION_KIND_MISMATCH", base_kind, kind);
        }
        let experimental = el.text("experimental").as_deref() == Some("true");
        let fits = !base.experimental || experimental;
        warning!(m, "business-rule", at, fits, "SD_BASE_EXPERIMENTAL", sd.base.as_deref());
        Ok(())
    }

    /// What a structure says it has, such as its type. Up to R4, the converters leave out an empty text.
    fn stated<'s>(&self, sd: &'s Structure, name: &str) -> Option<&'s str> {
        let is_kept = |t: &&str| !t.is_empty() || Release::of(&self.context.version).is_none_or(|r| r > Release::R4);
        sd.source.str_at(name).filter(is_kept)
    }

    /// The type as it begins the paths of the elements, if there is one.
    fn stated_simple_type<'s>(&self, sd: &'s Structure) -> Option<&'s str> {
        Some(sd.simple_type()).filter(|t| !t.is_empty() || self.stated(sd, "type").is_some())
    }

    /// The type parameters of a structure and its base, if they are given as plain values.
    fn check_type_parameter(&self, m: &mut Messages, at: &str, base: &Structure, sd: &Structure) -> Result<bool> {
        let read = |sd: &Structure| tree::text_at_top(sd.source.list("extension"), types::TYPE_PARAMETER).map(str::to_string);
        let Some(of_base) = read(base) else { return Ok(true) };
        let (base_url, url) = (base.versioned_url(), sd.versioned_url());
        let stated = sd.has_extension(&[types::TYPE_PARAMETER]);
        if !rule!(m, "invalid", at, stated, "SD_TYPE_PARAMETER_MISSING", &base_url, &of_base, &url) {
            return Ok(false);
        }
        let own = read(sd);
        let find = |name: &str| self.fetch_type(name);
        let (wanted, actual) = (find(&of_base), own.as_deref().and_then(find));
        let id = "SD_TYPE_PARAMETER_UNKNOWN";
        let known = rule!(m, "invalid", at, wanted.is_some(), id, &base_url, &of_base)
            && rule!(m, "invalid", at, actual.is_some(), id, &url, own.as_deref());
        let (Some(wanted), Some(actual)) = (wanted.filter(|_| known), actual) else { return Ok(false) };
        let derived = self.is_based_on(actual, &wanted)?;
        let id = "SD_TYPE_PARAMETER_INVALID";
        Ok(rule!(m, "invalid", at, derived, id, base_url, of_base, url, own))
    }

    pub(super) fn is_based_on(&self, sd: Structure, wanted: &Structure) -> Result<bool> {
        for sd in try_chain(Some(sd), |sd| self.structure_base(sd)) {
            let sd = sd?;
            if sd.url == wanted.url && sd.version == wanted.version {
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// Everything that needs the structure and its base.
    fn check_content(&self, m: &mut Messages, s: &Subject, path: &Rc<Path>, ok: &mut bool) -> Result<()> {
        let at = path.literal();
        let at = &*at;
        if s.el.text("abstract").as_deref() == Some("true") {
            if let Some(url) = &s.url {
                let has_descendant = self.context.is_base(url);
                let id = "SD_DERIVATION_NO_CONCRETE";
                warning!(m, "not-found", at, has_descendant, id, self.stated_simple_type(&s.sd));
            }
        }
        let differentials = s.el.children_named("differential");
        let snapshots = s.el.children_named("snapshot");
        let push = |el: &El| path.push(&self.context, el.clone(), None, None, None);
        let mut by_id = HashMap::new();
        for list in &differentials {
            let elements = Elements::of_differential(list, !snapshots.is_empty());
            *ok &= self.check_elements(m, s, &elements, &push(list))?;
            for e in elements.list {
                e.text("id").map(|id| by_id.insert(id, e));
            }
        }
        for list in &snapshots {
            let elements = Elements::of_snapshot(list, &by_id);
            *ok &= self.check_elements(m, s, &elements, &push(list))?;
        }
        if let Some(list) = snapshots.first().or(differentials.first()) {
            *ok &= self.check_possible_values(m, &s.sd, &push(list))?;
        }
        if s.constraint && !s.sd.lacks_snapshot() {
            if s.sd.type_name == "Observation" {
                self.check_loinc_profile(m, &s.sd, at)?;
            }
            *ok &= self.check_snomed_profile(m, &s.sd, at)?;
        }
        *ok &= self.check_obligations(m, s, path, &differentials)?;
        for (i, invariant) in s.el.children_named("contextInvariant").iter().enumerate() {
            let place = path.push(&self.context, invariant.clone(), Some(i), None, None);
            *ok &= self.check_context_invariant(m, s, invariant, &place)?;
        }
        if s.stated_type.as_deref() == Some("Extension") {
            *ok &= check_extension_url(m, s, at);
        }
        self.check_compliance(m, s, at, ok)
    }

    // ---- extension contexts

    fn check_extension_contexts(&self, m: &mut Messages, el: &El, path: &Rc<Path>) -> Result<bool> {
        let mut ok = true;
        let type_name = el.text("type");
        let is_extension = type_name.as_deref() == Some("Extension");
        for (i, c) in el.children_named("context").iter().enumerate() {
            let place = path.push(&self.context, c.clone(), Some(i), None, None);
            let at = &*place.literal();
            if !is_extension {
                // A type with a name of its own in JSON can be used like an extension.
                let ok_here = has_json_name(el);
                ok &= rule!(m, "invalid", at, ok_here, "SD_NO_CONTEXT_WHEN_NOT_EXTENSION", &type_name);
                continue;
            }
            let (kind, value) = match self.is_r4_plus() {
                true => (c.text("type"), c.text("expression")),
                false => (el.text("contextType"), c.primitive_value()),
            };
            if kind.as_deref() == Some("element") {
                ok &= self.check_context_element(m, &place, c, value.as_deref())?;
            }
            let id = el.text("id");
            match (kind.as_deref(), &value) {
                (Some("element"), Some(v)) if v == "Element" => {
                    warning!(m, "business-rule", at, false, "SD_CONTEXT_SHOULD_NOT_BE_ELEMENT", v, id);
                }
                (Some("fhirpath"), Some(v)) => {
                    let plain = self.is_element_path(v);
                    warning!(m, "business-rule", at, !plain, "SD_CONTEXT_SHOULD_NOT_BE_FHIRPATH", v, id);
                }
                (Some("fhirpath"), None) => {
                    return Err(null_pointer("String.contains(java.lang.CharSequence)", "\"cv\""));
                }
                _ => {}
            }
        }
        for c in el.children_named("contextInvariant") {
            // JAVA-BUG(place-in-a-list): these are not counted, so every message has the place of the first. Right
            // would be the place of each.
            let place = path.push(&self.context, c, Some(0), None, None).literal();
            let id = "SD_NO_CONTEXT_INV_WHEN_NOT_EXTENSION";
            ok &= rule!(m, "invalid", &*place, is_extension, id, &type_name);
        }
        Ok(ok)
    }

    fn is_element_path(&self, path: &str) -> bool {
        let name = path.split('.').next().unwrap_or(path);
        self.fetch_type(name).is_some_and(|sd| element_by_path(&sd, path).is_some())
    }

    /// Checks that an element exists in each version of FHIR that the context applies to.
    fn check_context_element(&self, m: &mut Messages, place: &Rc<Path>, el: &El, path: Option<&str>) -> Result<bool> {
        let at = &*place.literal();
        let own = version::maj_min(&self.context.version);
        let (limits, mut ok) = versions::Limits::of(m, el, place, false);
        let or_own = |v: Option<String>| v.unwrap_or_else(|| self.context.version.clone());
        let list = versions::published(Some(&or_own(limits.start)), Some(&or_own(limits.end)))?;
        for v in &list {
            let context = match own.as_deref() == Some(v) {
                true => self.context.clone(),
                false => self.context_of_version(v)?,
            };
            // Java reports whatever goes wrong here as an element that does not exist.
            let found = path.is_some_and(|p| find_context_element(&context, p).unwrap_or(false));
            let id = match list.len() {
                1 => "SD_CONTEXT_SHOULD_ELEMENT_NOT_FOUND",
                _ => "SD_CONTEXT_SHOULD_ELEMENT_NOT_FOUND_VER",
            };
            ok &= rule!(m, "invalid", at, found, id, path, &context.version);
        }
        Ok(ok)
    }

    pub(super) fn context_of_version(&self, v: &str) -> Result<Arc<crate::context::Context>> {
        match &self.packages {
            Some(p) => p.core(v).map_err(|e| match e {
                crate::validator::Failure::Missing(what) => self.missing(what),
                e => e,
            }),
            // Own text: says what is not implemented.
            None => Err(self.missing(format!("definitions of FHIR {v}"))),
        }
    }

    fn check_context_invariant(&self, m: &mut Messages, s: &Subject, el: &El, path: &Rc<Path>) -> Result<bool> {
        let Some(expression) = el.value.clone().filter(|e| !e.is_empty()) else { return Ok(true) };
        let contexts = s.el.children_named("context");
        let mut types: Vec<Option<String>> = Vec::new();
        for c in &contexts {
            match c.text("type").as_deref() {
                Some("element") => types.push(c.text("expression")),
                // Java looks for children that do not exist.
                Some("extension") => types.push(None),
                Some(_) => {}
                None => return Err(null_pointer("String.hashCode()", "\"<local5>\"")),
            }
        }
        if types.is_empty() {
            let part = |c: &El, name: &str| c.text(name).unwrap_or_else(|| "null".into());
            let list: Vec<String> =
                contexts.iter().map(|c| format!("{}={}", part(c, "type"), part(c, "expression"))).collect();
            let id = "UNABLE_TO_DETERMINE_TYPE_CONTEXT_INV";
            hint!(m, "informational", path, false, id, list.join(", "));
            return Ok(true);
        }
        let host = Checking { has_context: true };
        let checked = self.engine.parse(&expression, &host).and_then(|e| {
            let types: Vec<Option<&str>> = types.iter().map(Option::as_deref).collect();
            self.engine.check_on(&e, Some("Resource"), Some("DomainResource"), &types, &host)
        });
        match self.caught(checked) {
            Ok(checked) => {
                for w in checked.warnings {
                    self.warn_text(m, path, w.id, w.message);
                }
                Ok(true)
            }
            Err(e) => {
                Ok(rule!(m, "invalid", path, false, "ED_CONTEXT_INVARIANT_EXPRESSION_ERROR", expression, e))
            }
        }
    }

    /// Passes on a warning of the type checker.
    pub(super) fn warn_text(&self, m: &mut Messages, path: &Rc<Path>, id: &str, text: String) {
        if !m.is_suppressed(&path.literal(), &text, &[]) {
            m.record(crate::message::Severity::Warning, "business-rule", path.into(), Some(id), text);
        }
    }
}

fn has_json_name(el: &El) -> bool {
    let first = |list: &str| el.child(list)?.children_named("element").into_iter().next();
    let root = first("snapshot").or_else(|| first("differential"));
    root.is_some_and(|e| e.any_extension(ext::JSON_NAME).is_some())
}

/// Walks to an element given as `Type.path`, or `url#Type.path`. Fails if there are no definitions
/// to walk through.
// JAVA-BUG(context-with-a-slice): right would be to walk by ids, so that a slice is found.
fn find_context_element(context: &crate::context::Context, path: &str) -> std::result::Result<bool, String> {
    let (url, mut steps) = match path.split_once('#') {
        Some((url, steps)) => (url.to_string(), steps.to_string()),
        None => (crate::definitions::type_url(path.split('.').next().unwrap_or(path)), path.to_string()),
    };
    let mut sd = context.fetch_structure(&url, None);
    // Interfaces that were not properly defined before R6, and a resource that has their elements.
    for (name, stand_in) in [("CanonicalResource", "CodeSystem"), ("MetadataResource", "PlanDefinition")] {
        if sd.is_none() && url == crate::definitions::type_url(name) {
            sd = context.fetch_structure(&crate::definitions::type_url(stand_in), None);
            steps = steps.replace(name, stand_in);
        }
    }
    let Some(sd) = sd else { return Ok(false) };
    let mut place = Some(Navigator::new(&sd)?);
    for step in steps.trim_end_matches('.').split('.').skip(1) {
        place = match place {
            Some(p) => p.child(context, step)?,
            None => return Ok(false),
        };
    }
    Ok(place.is_some())
}

/// An extension's URL is fixed in its definition.
fn check_extension_url(m: &mut Messages, s: &Subject, at: &str) -> bool {
    let (Some(url), Some(EXTENSION)) = (&s.url, s.el.text("baseDefinition").as_deref()) else { return true };
    // JAVA-BUG(url-of-an-extension-in-the-snapshot): right would be to look into the snapshot if there is no
    // differential.
    let elements = s.el.child("differential").map(|d| d.children_named("element")).unwrap_or_default();
    let element = elements.iter().find(|e| e.text("path").as_deref() == Some("Extension.url"));
    let fixed = element.and_then(|e| e.text("fixed"));
    rule!(m, "invalid", at, fixed.is_some(), "SD_EXTENSION_URL_MISSING", url)
        && rule!(m, "invalid", at, fixed.as_ref() == Some(url), "SD_EXTENSION_URL_MISMATCH", url, fixed)
}
