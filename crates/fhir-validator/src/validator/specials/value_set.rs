//! Checks of value sets, as in Java's `ValueSetValidator`: what the compose includes. Filters and
//! expansions have modules of their own.

use super::typed;
use super::system_checkers::SystemChecker;
use crate::characters::JavaText;
use crate::context::Context;
use crate::convert::Release;
use crate::json::Node;
use crate::message::{Severity, ValidationMessage};
use crate::terminology::java::JavaSet;
use crate::resolution::METHOD;
use crate::terminology::model::{versioned, Canonical, CodeSystem, Coding, Content, Rule, ValueSet};
use crate::terminology::{
    java, ErrorClass, ExpansionOptions, SystemSupport, TerminologyError, ValidationOptions, ValidationResult,
    BATCH_VERSION,
};
use crate::validator::advisor::SpecialRule;
use crate::validator::node::El;
use crate::validator::path::Path;
use crate::validator::report::{Messages, Place};
use crate::validator::{Failure, Result, Validator};
use crate::{hint, rule, tree, version, warning};
use std::cell::OnceCell;
use std::rc::Rc;
use std::sync::Arc;

const PARAMETER: &str = "http://hl7.org/fhir/tools/StructureDefinition/valueset-parameter";
const EXPANSION_PARAMETER: [&str; 2] = [
    "http://hl7.org/fhir/StructureDefinition/valueset-expansion-parameter",
    "http://hl7.org/fhir/tools/StructureDefinition/valueset-expansion-parameter",
];
/// A batch is sent when it has more codes than this.
pub(super) const BATCH_SIZE: usize = 300;

/// The value set with its elements in the order of Java's model. What is empty is left out, but for what a message can show:
/// the version of a system, the codes that are listed, and the properties of filters.
fn in_order(node: &Node) -> Node {
    fn keep(from: &Node, to: &mut Node, name: &str) {
        if from.str_at(name) == Some("") {
            tree::set(to, name, tree::string(""));
        }
    }
    let mut out = crate::model::arrange(node);
    let Some(compose) = node.get("compose") else { return out };
    for name in ["include", "exclude"] {
        for (i, from) in compose.list(name).iter().enumerate() {
            let to = tree::get_mut(&mut out, "compose").map(|c| tree::list_mut(c, name)).and_then(|l| l.get_mut(i));
            let Some(to) = to else { continue };
            if from.str_at("system").is_some() {
                keep(from, to, "version");
            }
            for (list, name) in [("concept", "code"), ("filter", "property")] {
                for (i, from) in from.list(list).iter().enumerate().filter(|(_, n)| n.str_at(name) == Some("")) {
                    tree::list_mut(to, list).get_mut(i).into_iter().for_each(|to| keep(from, to, name));
                }
            }
        }
    }
    out
}

/// A parameter that the value set declares, for expressions in filters.
pub(super) struct Declaration {
    el: El,
    /// Java has no name for one without documentation.
    pub(super) name: Option<String>,
    pub(super) used: bool,
}

/// The value set being checked.
pub(super) struct Subject<'a> {
    pub(super) el: &'a El,
    /// Whether it can be read as a value set. Some are too broken.
    is_readable: bool,
    set: OnceCell<Arc<ValueSet>>,
}

impl Subject<'_> {
    /// The value set, if it can be read. It is only made for those who need it, as it takes as much memory as the content.
    pub(super) fn set(&self, context: &Context) -> Option<&Arc<ValueSet>> {
        // Java reads it with the model of the latest version, and if it cannot, does without.
        let read = || Arc::new(ValueSet::from_node(Arc::new(in_order(&self.el.to_node(context, Some(Release::R6)))), None));
        self.is_readable.then(|| self.set.get_or_init(read))
    }
}

/// An include or exclude, and the code system it is from.
pub(super) struct Source<'a> {
    pub(super) path: &'a Rc<Path>,
    pub(super) system: &'a str,
    pub(super) version: Option<&'a str>,
}

impl Source<'_> {
    fn coding(&self, code: Option<&str>, display: Option<&str>) -> Coding {
        Coding::new(Some(self.system), self.version, code).with_display(display)
    }
}

/// The rule for choosing a version that an element states about a reference.
pub(in crate::validator) fn resolution_rule(el: Option<&El>) -> Result<Rule> {
    Ok(Rule::from_code(el.and_then(|e| e.extension_text(METHOD)).as_deref())?)
}

pub(super) fn is_expansion_parameter(extension: &El) -> bool {
    extension.text("url").is_some_and(|u| EXPANSION_PARAMETER.contains(&u.as_str()))
}

/// Code systems that have many versions as a matter of course.
pub(super) fn has_many_versions(system: &str) -> bool {
    matches!(system, "http://snomed.info/sct" | "http://loinc.org")
}

fn is_example(url: &str) -> bool {
    ["example.org", "acme.com", "acme.org", "example.com", "example.net"]
        .iter()
        .any(|d| url.contains(&format!("{d}/")) || url.ends_with(d))
        || url.starts_with("urn:oid:1.3.6.1.4.1.32473.")
        || url.starts_with("urn:oid:2.999.")
}

impl Validator {
    /// Moves to a child that Java does not describe further.
    pub(super) fn step(&self, path: &Rc<Path>, el: &El, index: Option<usize>) -> Rc<Path> {
        path.push(&self.context, el.clone(), index, None, None)
    }

    /// The settings for asking about codes, with a language if the content has one.
    pub(super) fn options_in(&self, language: Option<&str>) -> ValidationOptions {
        let options = self.settings.terminology.clone();
        match language {
            Some(l) => options.with_language(l),
            None => options,
        }
    }

    pub(super) fn check_value_set(&self, m: &mut Messages, el: &El, path: &Rc<Path>) -> Result<bool> {
        let mut ok = true;
        if !self.context.version.starts_with("1.0") {
            let mut declared = Vec::new();
            let extensions = el.extensions(PARAMETER);
            for (i, e) in extensions.iter().enumerate() {
                declared.extend(self.read_declaration(m, e, &self.step(path, e, Some(i))));
            }
            let subject = Subject { el, is_readable: typed::check(el, &self.context, Release::R6).is_ok(), set: OnceCell::new() };
            let composes = el.children_named("compose");
            for (i, compose) in composes.iter().enumerate() {
                let path = self.step(path, compose, (composes.len() > 1).then_some(i));
                ok &= self.check_compose(m, &subject, compose, &path, &mut declared)?;
            }
            for d in &declared {
                // JAVA-BUG(parameters-of-a-value-set): this is the index after the last one, for all of them.
                let at = self.step(path, &d.el, Some(extensions.len()));
                warning!(m, "business-rule", &at, d.used, "VALUESET_PARAMETER_NOT_USED", d.name.clone());
            }
            let expansions = el.children_named("expansion");
            for (i, expansion) in expansions.iter().enumerate() {
                let path = self.step(path, expansion, (expansions.len() > 1).then_some(i));
                ok &= self.check_expansion(m, &subject, expansion, &path)?;
            }
        }
        if !path.is_contained() && self.advisor().applies(SpecialRule::ValueSetMetadata, &path.literal()) {
            ok &= self.check_shareable(m, el, path, "VALUESET", &[]);
        }
        Ok(ok)
    }

    fn read_declaration(&self, m: &mut Messages, el: &El, path: &Rc<Path>) -> Option<Declaration> {
        let name = el.extension_text("name")?;
        let documented = el.has_extension("documentation");
        let hidden = name.starts_with("p-");
        if !documented {
            warning!(m, "business-rule", path, hidden, "VALUESET_PARAMETER_NO_DOCO", &name);
        }
        hint!(m, "business-rule", path, hidden, "VALUESET_PARAMETER_NAME_WARNING", &name);
        // JAVA-BUG(parameters-of-a-value-set): right would be to keep the name of each, and to look at it only for the
        // hint.
        Some(Declaration { el: el.clone(), name: documented.then_some(name), used: false })
    }

    fn check_compose(
        &self,
        m: &mut Messages,
        subject: &Subject,
        compose: &El,
        path: &Rc<Path>,
        declared: &mut [Declaration],
    ) -> Result<bool> {
        for (i, e) in compose.children_named("extension").iter().enumerate() {
            let Some(name) = Some(e).filter(|e| is_expansion_parameter(e)).and_then(|e| e.extension_text("name"))
            else {
                continue;
            };
            let harmless = !super::value_set_expansion::changes_membership(&name);
            let id = "VALUESET_COMPOSE_PARAMETER_AFFECTS_MEMBERSHIP";
            warning!(m, "business-rule", &self.step(path, e, Some(i)), harmless, id, name);
        }
        let mut ok = true;
        for kind in ["include", "exclude"] {
            for (i, include) in compose.children_named(kind).iter().enumerate() {
                ok &= self.check_include(m, subject, include, &self.step(path, include, Some(i)), declared)?;
            }
        }
        Ok(ok)
    }

    fn check_include(
        &self,
        m: &mut Messages,
        subject: &Subject,
        include: &El,
        path: &Rc<Path>,
        declared: &mut [Declaration],
    ) -> Result<bool> {
        let mut ok = true;
        let (mut system, version) = (include.text("system"), include.text("version"));
        if let Some((url, v)) = system.as_deref().and_then(|s| s.split_once('|')) {
            ok &= check_version_in_system(m, path, url, v, version.as_deref());
            system = Some(url.to_string());
        }
        let literal = path.literal();
        if self.advisor().applies(SpecialRule::ValueSetImport, &literal) {
            self.check_imports(m, include, path)?;
        }
        let (concepts, filters) = (include.children_named("concept"), include.children_named("filter"));
        let is_given = system.is_some();
        let system = system.unwrap_or_default();
        let source = Source { path, system: &system, version: version.as_deref() };
        if is_given {
            ok &= self.check_system_reference(m, subject, include, &source)?;
        }
        if system.is_empty() {
            let bare = concepts.is_empty() && filters.is_empty();
            warning!(m, "business-rule", path, bare, "VALUESET_NO_SYSTEM_WARNING");
            return Ok(ok);
        }
        let mut checker = SystemChecker::new(Some(&system), self.is_r5_plus(), |s| {
            self.terminology.fetch_code_system(s, Rule::Default, None, None)
        });
        let rule = resolution_rule(Some(include))?;
        let cs = match self.terminology.fetch_code_system(&system, rule, version.as_deref(), None) {
            Some(cs) => Some(cs),
            None => self.terminology.find_code_system(&system, rule, version.as_deref())?,
        };
        let checks_codes = match &cs {
            Some(cs) => check_content(self, m, &source, cs, &mut ok),
            None => self.explain_unknown_system(m, &source, rule, &mut ok)?,
        };
        if self.advisor().applies(SpecialRule::ValueSetSystem, &literal) {
            if checks_codes && !self.settings.no_terminology_checks {
                ok &= self.check_concepts(m, subject, &source, &concepts, &mut checker)?;
            }
            for (i, filter) in filters.iter().enumerate() {
                let path = self.step(path, filter, Some(i));
                ok &= self.check_filter(m, &source, filter, &path, cs.is_some(), &checker, declared)?;
            }
        }
        checker.finish(m, include, path);
        Ok(ok)
    }

    fn check_imports(&self, m: &mut Messages, include: &El, path: &Rc<Path>) -> Result<()> {
        let imports = include.children_named("valueSet");
        for (i, import) in imports.iter().enumerate() {
            let url = import.value.as_deref();
            let is_known = match url {
                None => false,
                Some(url) => {
                    let rule = resolution_rule(Some(import))?;
                    // One that cannot be found might still be known to a server, unless it is contained.
                    let options = ExpansionOptions { cache_ok: true, ..Default::default() };
                    self.terminology.find_value_set(url, rule, None)?.is_some()
                        || (!url.starts_with('#') && self.terminology.expand_url(&options, url)?.is_ok())
                }
            };
            if is_known {
                continue;
            }
            let at = self.step(path, import, Some(i)).literal();
            match url.and_then(|u| self.terminology.fetch_any(u)) {
                Some((kind, _)) => {
                    warning!(m, "business-rule", &*at, false, "VALUESET_REFERENCE_INVALID_TYPE", url, kind)
                }
                None => warning!(m, "business-rule", &*at, false, "VALUESET_REFERENCE_UNKNOWN", url),
            };
        }
        let one = imports.len() <= 1;
        warning!(m, "informational", path, one, "VALUESET_IMPORT_UNION_INTERSECTION");
        Ok(())
    }

    /// Checks how the code system is named.
    fn check_system_reference(
        &self,
        m: &mut Messages,
        subject: &Subject,
        include: &El,
        s: &Source,
    ) -> Result<bool> {
        let mut ok = true;
        let contained = s.system.strip_prefix('#');
        let id = match contained {
            Some(_) => "VALUESET_INCLUDE_SYSTEM_ABSOLUTE_FRAG",
            None => "VALUESET_INCLUDE_SYSTEM_ABSOLUTE",
        };
        rule!(m, "invalid", s.path, java::is_absolute_url(s.system), id, s.system);
        if let Some(wanted) = contained {
            ok = false;
            let mut found = 0;
            let resources = subject.el.children_named("contained");
            for c in resources.iter().filter(|c| c.id_text().as_deref() == Some(wanted)) {
                let kind = c.fhir_type(&self.context);
                let is_system = kind == "CodeSystem";
                if rule!(m, "invalid", s.path, is_system, "VALUESET_INCLUDE_CS_NOT_CS", s.system, kind)
                    && (s.version.is_none() || s.version == c.text("version").as_deref())
                {
                    found += 1;
                }
            }
            let what = if s.version.is_some() { "CSVER" } else { "CS" };
            let how_many = if found == 0 { "NOT" } else { "MULTI" };
            let id = format!("VALUESET_INCLUDE_{what}_{how_many}_FOUND");
            rule!(m, "invalid", s.path, found == 1, &id, s.system, s.version);
        }
        let rule = resolution_rule(Some(include))?;
        if s.version.is_none() && rule != Rule::Latest && !has_many_versions(s.system) {
            if let Some(cs) = self.terminology.fetch_code_system(s.system, rule, None, None) {
                let at = format!("{}.system", s.path.literal());
                self.warn_of_versions(m, Place::from(at.as_str()), s.system, cs.version());
            }
        }
        Ok(ok)
    }

    /// Warns that a reference without a version could mean several.
    pub(super) fn warn_of_versions(&self, m: &mut Messages, at: Place, url: &str, version: Option<&str>) {
        let Some(fetcher) = &self.fetcher else { return };
        let versions = fetcher.canonical_versions(&self.context, url);
        // Java counts all that it found, but lists each version once.
        let count = versions.len();
        let versions: JavaSet = versions.into_iter().collect();
        let id = "TYPE_SPECIFIC_CHECKS_DT_CANONICAL_MULTIPLE_POSSIBLE_VERSIONS";
        warning!(m, "invalid", at, count <= 1, id, url, version, versions.sorted().join(", "));
    }

    /// Looks for what the reference to an unknown code system might mean. Gives whether it is still
    /// worth asking about its codes.
    fn explain_unknown_system(&self, m: &mut Messages, s: &Source, rule: Rule, ok: &mut bool) -> Result<bool> {
        if s.system.starts_with("urn:oid:") {
            let resources = self.context.identified("CodeSystem", s.system);
            let found: Vec<Canonical> =
                resources.map(|r| Canonical::read("CodeSystem", &r.node, r.package.clone())).collect();
            match found.as_slice() {
                [] => {}
                [one] => {
                    let id = "VALUESET_INCLUDE_WRONG_CS_OID";
                    *ok &= rule!(m, "invalid", s.path, false, id, s.system, one.url.as_deref());
                }
                several => {
                    let urls: Vec<String> = several.iter().map(Canonical::versioned_url).collect();
                    let id = "VALUESET_INCLUDE_WRONG_CS_OID_PLURAL";
                    *ok &= rule!(m, "invalid", s.path, false, id, s.system, urls.join(","));
                }
            }
        }
        let Some(vs) = self.terminology.find_value_set_for(s.system, rule, s.version, None)? else { return Ok(true) };
        let systems = vs.includes().iter().chain(vs.excludes());
        let systems = systems.filter_map(|i| Some(versioned(i.system.as_deref()?, i.version.as_deref())));
        let systems: JavaSet = systems.collect();
        *ok &= match systems.sorted().as_slice() {
            [] => rule!(m, "invalid", s.path, false, "VALUESET_INCLUDE_WRONG_VS", s.system),
            [one] => rule!(m, "invalid", s.path, false, "VALUESET_INCLUDE_WRONG_VS_HINT", s.system, *one),
            many => rule!(m, "invalid", s.path, false, "VALUESET_INCLUDE_WRONG_VS_MANY", s.system, many.join(", ")),
        };
        Ok(false)
    }

    // ---- listed concepts

    fn check_concepts(
        &self,
        m: &mut Messages,
        subject: &Subject,
        s: &Source,
        concepts: &[El],
        checker: &mut SystemChecker,
    ) -> Result<bool> {
        let (limit, count) = (self.settings.code_system_limit, concepts.len());
        let code = "business-rule";
        if limit > 0 && count > limit {
            hint!(m, code, s.path, false, "VALUESET_INC_TOO_MANY_CODES", count, limit);
            return Ok(true);
        }
        if self.terminology.is_offline() {
            hint!(m, code, s.path, false, "VALUESET_INC_NO_SERVER", count);
            return Ok(true);
        }
        if count > 1 {
            let support = self.terminology.system_support(s.system, s.version);
            if !support.supported {
                hint!(m, code, s.path, false, "VALUESET_INC_CS_NO_SUPPORT", support.server, s.system);
                return Ok(true);
            }
            let has_batches = support.test_version.as_deref().is_some_and(|v| java::is_this_or_later(BATCH_VERSION, v));
            if !hint!(m, code, s.path, has_batches, "VALUESET_INC_NO_BATCH_ON_SERVER", support.server) {
                return Ok(true);
            }
        }
        let mut batch = Vec::new();
        let result = self.check_codes(m, subject, s, concepts, checker, &mut batch);
        match (result, batch.first()) {
            // Java catches exceptions, and reports them for the first code that waits for an answer.
            (Err(Failure::Exception(e) | Failure::Thrown(_, e)), Some((first, _))) => Ok(rule!(m, "exception", &*first.literal(), false, &e)),
            (result, _) => result,
        }
    }

    fn check_codes(
        &self,
        m: &mut Messages,
        subject: &Subject,
        s: &Source,
        concepts: &[El],
        checker: &mut SystemChecker,
        batch: &mut Vec<(Rc<Path>, Coding)>,
    ) -> Result<bool> {
        for (i, concept) in concepts.iter().enumerate() {
            let path = self.step(s.path, concept, Some(i));
            let (code, display) = (concept.text("code"), concept.text("display"));
            checker.see(display.as_deref());
            let coding = s.coding(code.as_deref(), display.as_deref());
            if i == 0 {
                // This one tells whether it is worth asking about the others.
                if !self.check_first_concept(m, subject, s, &path, concept, &coding)? {
                    return Ok(true);
                }
                continue;
            }
            batch.push((path, coding));
            if batch.len() > BATCH_SIZE {
                if !self.check_batch(m, subject, s, batch)? {
                    return Ok(false);
                }
                batch.clear();
            }
        }
        self.check_batch(m, subject, s, batch)
    }

    /// Options for codes of the value set. `source` is what messages about the code refer to.
    pub(super) fn listed_options(&self, path: &Path, source: Option<&ValueSet>) -> ValidationOptions {
        let mut options = self.settings.terminology.clone().with_language(&self.working_language(path));
        options.example_ok = true;
        options.display_warnings = true;
        options.source = source.map(|vs| Arc::new(Canonical::read("ValueSet", &vs.node, None)));
        options
    }

    /// Gives whether the code system can be used to check codes.
    fn check_first_concept(
        &self,
        m: &mut Messages,
        subject: &Subject,
        s: &Source,
        path: &Rc<Path>,
        concept: &El,
        coding: &Coding,
    ) -> Result<bool> {
        // Java leaves the value set out if there is a version.
        let source = if s.version.is_none() { subject.set(&self.context).map(|vs| &**vs) } else { None };
        let a = self.terminology.validate_coding(&self.listed_options(path, source), coding, None)?;
        let (kind, literal, message) = ("business-rule", s.path.literal(), a.message());
        if a.error_class == Some(ErrorClass::CodeSystemUnsupported) {
            if let Some(v) = s.version {
                let system = format!("{}#{v}", s.system);
                warning!(m, kind, &*literal, false, "VALUESET_UNC_SYSTEM_WARNING_VER", system, message);
            } else if !is_example(s.system) {
                warning!(m, kind, &*literal, false, "VALUESET_UNC_SYSTEM_WARNING", s.system, message);
            } else if self.settings.allow_examples {
                hint!(m, kind, &*literal, false, "VALUESET_EXAMPLE_SYSTEM_HINT", s.system);
            } else {
                rule!(m, kind, &*literal, false, "VALUESET_EXAMPLE_SYSTEM_ERROR", s.system);
            }
            return Ok(false);
        }
        // An empty code or display is shown as such here, but not in a batch.
        let (code, display) = (concept.text("code"), concept.text("display"));
        report_invalid(m, s, path, code.as_deref(), &a, Severity::Error);
        if !a.issues.is_empty() {
            report_issues(m, s, path, display.as_deref(), &a);
        } else if let Some(text) = message {
            hint!(m, kind, path, false, &text);
        }
        Ok(true)
    }

    fn check_batch(
        &self,
        m: &mut Messages,
        subject: &Subject,
        s: &Source,
        batch: &[(Rc<Path>, Coding)],
    ) -> Result<bool> {
        let Some((first, _)) = batch.first() else { return Ok(true) };
        let support = self.terminology.system_support(s.system, s.version);
        if !self.check_batch_support(m, s.path, &support, &versioned(s.system, s.version)) {
            return Ok(true);
        }
        let options = self.listed_options(s.path, subject.set(&self.context).map(|vs| &**vs));
        let codings: Vec<Coding> = batch.iter().map(|(_, c)| c.clone()).collect();
        let answers = match self.terminology.validate_batch(&options, &codings, None) {
            Err(TerminologyError::Fatal(e)) => return Ok(rule!(m, "exception", &*first.literal(), false, &e)),
            r => r?,
        };
        // Java compares the URL with a status here, so that these are nearly always errors.
        // JAVA-BUG(retired-by-its-url): right would be to ask for the status, which is `retired`.
        let is_retired = subject.el.text("url").as_deref() == Some("retired");
        let severity = if is_retired { Severity::Warning } else { Severity::Error };
        for ((path, coding), a) in batch.iter().zip(&answers) {
            report_invalid(m, s, path, coding.code.as_deref(), a, severity);
            report_issues(m, s, path, coding.display.as_deref(), a);
        }
        Ok(true)
    }

    /// Says why codes cannot be checked together, if they cannot.
    pub(super) fn check_batch_support(
        &self,
        m: &mut Messages,
        path: &Rc<Path>,
        support: &SystemSupport,
        system: &str,
    ) -> bool {
        let Some(server) = &support.server else {
            let id = match self.terminology.is_offline() {
                true => "VALUESET_TXVER_BATCH_NO_SERVICE",
                false => "VALUESET_TXVER_BATCH_NO_SERVER",
            };
            return warning!(m, "not-supported", path, false, id, system);
        };
        let passed = support.test_version.as_deref();
        // Unlike elsewhere, the patch version does not matter.
        let least = version::maj_min(BATCH_VERSION).unwrap_or_default();
        let own = passed.and_then(version::maj_min);
        let is_enough = own.is_some_and(|v| java::is_this_or_later(&least, &v));
        let id = "VALUESET_TXVER_BATCH_NOT_SUPPORTED";
        warning!(m, "not-supported", path, is_enough, id, passed.unwrap_or("Not Known"), system, server)
    }
}

/// `system` with a version in it: that belongs in the version.
fn check_version_in_system(m: &mut Messages, path: &Rc<Path>, url: &str, v: &str, version: Option<&str>) -> bool {
    let code = "business-rule";
    if v.is_blank() {
        warning!(m, code, path, false, "VALUESET_REFERENCE_INVALID_TYPE_NO_VERSION_0", url);
        return true;
    }
    match version {
        None => rule!(m, code, path, false, "VALUESET_REFERENCE_INVALID_TYPE_NO_VERSION_1", v),
        Some(o) if o != v => rule!(m, code, path, false, "VALUESET_REFERENCE_INVALID_TYPE_NO_VERSION_2", v, o),
        Some(_) => rule!(m, code, path, false, "VALUESET_REFERENCE_INVALID_TYPE_NO_VERSION_3", v),
    }
}

/// Reports what the code system leaves out. Gives whether its codes can be checked.
fn check_content(v: &Validator, m: &mut Messages, s: &Source, cs: &CodeSystem, ok: &mut bool) -> bool {
    let id = |what: &str| format!("VALUESET_INCLUDE_{}_{what}", if s.version.is_some() { "CSVER" } else { "CS" });
    let content = cs.content.map_or("null", Content::code);
    match cs.content {
        Some(Content::Fragment) => {
            hint!(m, "invalid", s.path, false, &id("CONTENT"), s.system, content, s.version);
        }
        Some(Content::Supplement) => {
            *ok = false;
            rule!(m, "invalid", s.path, false, &id("SUPPLEMENT"), s.system, cs.supplements.as_deref().filter(|s| !s.is_empty()), s.version);
            return false;
        }
        Some(Content::NotPresent) => {
            // A server may have the content.
            let on_server = v.terminology.system_support(cs.url(), cs.version()).is_server_side();
            warning!(m, "invalid", s.path, on_server, &id("CONTENT"), s.system, content, s.version);
            return on_server;
        }
        None | Some(Content::Example) => {
            warning!(m, "invalid", s.path, false, &id("CONTENT"), s.system, content, s.version);
        }
        Some(_) => {}
    }
    true
}

fn report_invalid(
    m: &mut Messages,
    s: &Source,
    path: &Rc<Path>,
    code: Option<&str>,
    a: &ValidationResult,
    severity: Severity,
) {
    let (kind, message) = ("business-rule", a.message());
    match s.version {
        None => {
            let id = "VALUESET_INCLUDE_INVALID_CONCEPT_CODE";
            crate::check_as!(severity, m, kind, path, a.is_ok(), id, s.system, code, message)
        }
        Some(v) => {
            let id = "VALUESET_INCLUDE_INVALID_CONCEPT_CODE_VER";
            crate::check_as!(severity, m, kind, path, a.is_ok(), id, s.system, v, code, message)
        }
    };
}

/// Reports the issues of an answer, except that the code is not valid, which has been said.
fn report_issues(m: &mut Messages, s: &Source, path: &Rc<Path>, display: Option<&str>, a: &ValidationResult) {
    for issue in &a.issues {
        if issue.is_tx("invalid-code") {
            continue;
        }
        if issue.is_tx("invalid-display") {
            let id = match s.version {
                None => "VALUESET_CODE_CONCEPT_HINT",
                Some(_) => "VALUESET_CODE_CONCEPT_HINT_VER",
            };
            hint!(m, "informational", path, false, id, display, s.system, s.version, issue.text.clone());
            continue;
        }
        let mut place = Place::from(path);
        if let Some((_, rest)) = issue.expressions.first().and_then(|e| e.split_once('.')) {
            place.path = format!("{}.{rest}", place.path);
        }
        let position = (place.line, place.col);
        let text = issue.text().to_string();
        let mut message = ValidationMessage::new(issue.severity, issue.code, position, Some(place.path), text);
        message.terminology = true;
        message.server = issue.server.clone();
        message.message_id = issue.message_id.clone();
        m.push(message);
    }
}
