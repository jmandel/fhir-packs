//! Validates codes against the code systems and value sets at hand (Java's `ValueSetValidator`).
//!
//! The order in which issues are added, and which lists they end up in, follow Java: a result
//! sometimes shares its list of issues with the check that made it, and sometimes has a copy that
//! later issues do not reach.

use crate::characters::JavaText;
use crate::fhirpath::regex;
use crate::json::Node;
use crate::message::Severity;
use crate::terminology::failure::{rule_of, Failure};
use crate::terminology::java::{self, is_absolute_url, JavaSet};
use crate::terminology::model::{
    stated,
    extension, extension_text, url, CodeSystem,
    CodeableConcept, Coding, Concept, Contains, Content, Designation, Filter, Import, Include,
    ReservedDisplay, Rule, Value, ValueSet, VersionAlgorithm,
};
use crate::terminology::options::{check_language_tag, ValidationOptions};
use crate::terminology::parameters::Parameters;
use crate::terminology::process::{
    fail_with_issue, present_versions, refuse, semver_matches, wrap_include, AlternateCodes, Process,
};
use crate::terminology::result::{Definition, ErrorClass, Issue, ValidationResult};
use crate::terminology::service::Terminology;
use crate::terminology::stored;
use crate::timezone::TimeZone;
use crate::{i18n, msg, version};
use std::borrow::Cow;
use std::cell::{Cell, RefCell};
use std::cmp::Ordering;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::rc::Rc;
use std::sync::Arc;

/// The message for questions that only a server can answer.
pub const TRY_THE_SERVER: &str = "The local terminology server cannot handle this request";

const NOT_IN_VALUE_SET: &str = "None_of_the_provided_codes_are_in_the_value_set";
const NOT_IN_VALUE_SET_ONE: &str = "None_of_the_provided_codes_are_in_the_value_set_one";

type Outcome<T> = Result<T, Failure>;

/// What has been found out so far.
#[derive(Default)]
struct Info {
    issues: Vec<Issue>,
    error: Option<ErrorClass>,
    found_version: Option<String>,
    from_fragment: bool,
}

impl Info {
    fn has_text(&self, text: &str) -> bool {
        crate::budget::look_for(self.issues.len() * size_of::<Issue>());
        self.issues.iter().any(|i| i.text.as_deref() == Some(text))
    }
}

/// Why the system of a plain code could not be inferred.
struct InferenceProblem {
    code: &'static str,
    message: String,
    id: &'static str,
}

impl InferenceProblem {
    fn new(id: &'static str, message: String) -> InferenceProblem {
        InferenceProblem { code: "cannot-infer", message, id }
    }
}

type Inferred = Vec<(String, Option<String>)>;

/// What the checkers of one request know together: a value set can be imported in more ways than there are value sets.
/// Java goes all of them, and what it says can differ with the way. So the first ones are gone here too, and after those
/// each value set is asked once.
#[derive(Default)]
struct Shared {
    asked: Cell<usize>,
    answers: RefCell<HashMap<(usize, Option<String>), Option<bool>>>,
}

/// So many times value sets are asked as Java asks them.
const WAYS_LIKE_JAVA: usize = 2000;

/// The answer to one question about the value sets that a value set imports.
trait Answer: Sized {
    /// What is kept of it for the next time, unless it ends the search.
    fn keep(&self) -> Option<Option<bool>>;
    fn again(kept: Option<bool>) -> Self;
}

impl Answer for Option<bool> {
    fn keep(&self) -> Option<Option<bool>> {
        Some(*self)
    }
    fn again(kept: Option<bool>) -> Option<bool> {
        kept
    }
}

impl Answer for bool {
    fn keep(&self) -> Option<Option<bool>> {
        Some(Some(*self))
    }
    fn again(kept: Option<bool>) -> bool {
        kept == Some(true)
    }
}

/// A count, of which the same is not counted again.
impl Answer for usize {
    fn keep(&self) -> Option<Option<bool>> {
        Some(None)
    }
    fn again(_: Option<bool>) -> usize {
        0
    }
}

impl Answer for Option<ListedDisplay> {
    fn keep(&self) -> Option<Option<bool>> {
        self.is_none().then_some(None)
    }
    fn again(_: Option<bool>) -> Option<ListedDisplay> {
        None
    }
}

/// The language of a value set, and the display and designations that it gives for a code.
type ListedDisplay = (Option<String>, Option<String>, Vec<Designation>);

pub struct Checker<'a> {
    process: Process<'a>,
    vs: Option<Arc<ValueSet>>,
    options: ValidationOptions,
    parameters: &'a Parameters,
    /// Resources that contain the coding, for code systems contained in them. Java only looks for
    /// these when validating a single coding.
    containers: Option<&'a [Arc<Node>]>,
    contained_systems: Vec<Arc<CodeSystem>>,
    inner: HashMap<String, Checker<'a>>,
    shared: Rc<Shared>,
    /// Absent in a check of an imported value set.
    pub unknown_systems: Option<JavaSet>,
    unknown_system_error: Option<ErrorClass>,
    /// Whether a server can be asked when the answer is not known here.
    throw_to_server: bool,
    /// Required supplements for code systems only the server has.
    server_supplements: Vec<String>,
    checked_versions: HashSet<String>,
    uses_expansion: bool,
}

/// The message for a version of a system of which none can be used.
fn no_version(system: &str, version: &str) -> String {
    let is_none_known = !crate::context::is_a_version_refused(system);
    msg!(if is_none_known { "UNKNOWN_CODESYSTEM_VERSION_NONE" } else { "UNKNOWN_CODESYSTEM_VERSION_UNK" }, system, version)
}

fn text(s: &Option<String>) -> Option<&str> {
    s.as_deref()
}

fn at(path: &str, element: &str) -> Option<String> {
    let whole = if path.is_empty() { element.to_string() } else { format!("{path}.{element}") };
    Some(whole)
}

fn at_version_or(path: &str, element: &str) -> Option<String> {
    if path.is_empty() { Some("version".into()) } else { at(path, element) }
}

/// What a method call on an absent object reports.
fn null_pointer(call: &str, field: &str) -> Failure {
    Failure::Other(format!("Cannot invoke \"{call}\" because \"this.{field}\" is null"))
}

impl Shared {
    /// The next question is another one.
    fn begin(&self) {
        self.answers.borrow_mut().clear();
    }
}

impl<'a> Checker<'a> {
    pub fn new(
        tx: &'a Terminology,
        options: &ValidationOptions,
        vs: Option<Arc<ValueSet>>,
        containers: Option<&'a [Arc<Node>]>,
        contexts: Vec<Arc<str>>,
        single_coding: bool,
        throw_to_server: bool,
    ) -> Outcome<Checker<'a>> {
        let mut options = options.copy();
        let mut process = Process::new(tx, contexts);
        if single_coding {
            options.english_ok = true;
            for s in tx.parameters().named("useSupplement").filter_map(|p| p.text()) {
                process.needs_supplement(s);
            }
        }
        let mut checker = Checker {
            process,
            vs,
            options,
            parameters: tx.parameters(),
            containers,
            contained_systems: Vec::new(),
            inner: HashMap::new(),
            shared: Rc::default(),
            unknown_systems: None,
            unknown_system_error: None,
            throw_to_server,
            server_supplements: Vec::new(),
            checked_versions: HashSet::new(),
            uses_expansion: false,
        };
        checker.analyse()?;
        Ok(checker)
    }

    pub fn set_source(&mut self) {
        self.process.source = self.options.source.clone();
    }

    fn tx(&self) -> &'a Terminology {
        self.process.tx
    }

    fn analyse(&mut self) -> Outcome<()> {
        if let Some(vs) = self.vs.clone() {
            let stored = self.process.uses_stored_expansion(&vs, self.tx().is_offline());
            self.process.check_value_set(&vs, stored)?;
            if stored {
                let active = self.options.active_only;
                let problem = stored::problem(&self.process, &vs, self.parameters, active, false)?;
                if let Some(stored::Problem(id, args)) = problem {
                    return Err(refuse_stored(id, &stored::label(&vs), args));
                }
            }
            self.uses_expansion = stored;
            self.process.see_context(&vs)?;
            for s in &vs.supplements {
                self.process.needs_supplement(&s.url);
            }
            if !self.process.required_supplements.is_empty() {
                for i in vs.includes().iter().chain(vs.excludes()) {
                    self.check_code_system_resolves(i)?;
                }
            }
        }
        self.process.alternates.see(self.parameters, self.vs.as_deref()).map_err(Failure::Other)?;
        if let (Some(containers), Some(vs)) = (self.containers, &self.vs) {
            let named = vs.includes().iter().chain(vs.excludes());
            for reference in named.filter_map(|i| i.contained_system.as_deref()) {
                let Some(id) = reference.strip_prefix('#') else {
                    let message = format!("Not done yet #2: {reference}");
                    return Err(self.tx().java_error(message));
                };
                let tx = self.tx();
                let found = containers.iter().filter_map(|c| tx.contained_code_system(c, id));
                self.contained_systems.extend(found);
            }
        }
        Ok(())
    }

    /// Finds out whether the supplements the value set needs are available for this include.
    fn check_code_system_resolves(&mut self, i: &Include) -> Outcome<()> {
        let Some(system) = text(&i.system) else { return Ok(()) };
        let latest = self.tx().fetch_code_system(system, rule_of(&i.system_rule)?, None, None);
        let algorithm = algorithm_of(&latest);
        let (version, rule) = self.stated_version(Some(system), text(&i.version))?;
        let vs = self.vs.clone();
        let cs = self.resolve(system, text(&version), rule, vs.as_deref())?;
        if !cs.as_ref().is_some_and(|c| c.is_usable()) {
            let known = self.supplements_for(system, text(&version));
            self.server_supplements.extend(known);
        }
        match cs {
            Some(cs) => self.check_version(None, system, cs.version(), algorithm, None),
            None => Ok(()),
        }
    }

    // ---- a CodeableConcept

    pub fn validate_concept(&mut self, path: &str, code: &mut CodeableConcept) -> Outcome<ValidationResult> {
        let mut result = self.check_concept(path, code)?;
        self.process.add_misnamed_supplement_issues(&mut result.issues);
        Ok(result)
    }

    fn check_concept(&mut self, path: &str, code: &mut CodeableConcept) -> Outcome<ValidationResult> {
        self.apply_value_set_options()?;
        let mut info = Info::default();
        if self.throw_to_server {
            self.check_load(&mut info)?;
        }
        let vs = self.vs.clone();
        let mut valid = CodeableConcept::default();
        // The issues about codings whose code system is not known, as positions in `info`.
        let mut unresolved: BTreeMap<usize, std::ops::Range<usize>> = BTreeMap::new();
        let mut results: BTreeMap<usize, ValidationResult> = BTreeMap::new();
        if !self.options.membership_only {
            for (i, c) in code.codings.iter_mut().enumerate() {
                crate::budget::look();
                let cpath = format!("{path}.coding[{i}]");
                // JAVA-BUG(coding-checked-twice): a coding without a system is marked when it is reported, and is treated
                // as one with a system when it is checked again. Right would be the same warning each time.
                if c.system.is_none() && !c.reported {
                    c.reported = true;
                    let id = no_system_id(c);
                    let issue = Issue::new(Severity::Warning, "invalid", msg!(id));
                    crate::budget::push(&mut info.issues, issue.at(Some(cpath)).tx("invalid-data").id(id));
                    continue;
                }
                self.check_listed_codes(c)?;
                let (result, unknown) = self.check_one_of(path, &cpath, c, &mut valid, &mut info)?;
                let start = info.issues.len();
                crate::budget::extend(&mut info.issues, result.issues.iter().cloned());
                if unknown {
                    unresolved.insert(i, start..info.issues.len());
                }
                if !result.is_ok() && !result.message_is_in_issues() {
                    let text = result.message().unwrap_or_else(|| "null".into());
                    let issue = if result.error_class == Some(ErrorClass::CodeSystemUnsupported) {
                        Issue::new(Severity::Warning, "not-found", text).tx("not-found")
                    } else {
                        let severity = result.severity.unwrap_or(Severity::Error);
                        Issue::new(severity, "code-invalid", text).tx("invalid-code")
                    };
                    let server = result.server.clone();
                    crate::budget::push(&mut info.issues, Issue { server, ..issue.at(Some(cpath)) });
                }
                results.insert(i, result);
            }
        }

        let mut found: Option<(usize, Coding)> = None;
        let mut matched: BTreeSet<usize> = BTreeSet::new();
        let mut result = Some(false);
        if let Some(vs) = &vs {
            for (i, c) in code.codings.iter().enumerate() {
                crate::budget::look();
                let cpath = format!("{path}.coding[{i}]");
                let version = text(&c.version);
                let member = match text(&c.code) {
                    Some(code) => {
                        let (system, display) = (text(&c.system), text(&c.display));
                        self.shared.begin();
                        self.contains(&cpath, system, version, version, code, display, &mut info)?
                    }
                    // The missing code is reported already.
                    None => Some(false),
                };
                if member.is_none() && result == Some(false) {
                    result = None;
                } else if member == Some(true) {
                    result = Some(true);
                    matched.insert(i);
                    let versioned = Coding { version: info.found_version.clone(), ..c.clone() };
                    if found.is_none() {
                        found = Some((i, versioned.clone()));
                    }
                    if !self.options.membership_only {
                        valid.codings.push(bare(&versioned));
                    }
                }
                if info.from_fragment {
                    let versioned = Coding { version: info.found_version.clone(), ..c.clone() };
                    valid.codings.push(bare(&versioned));
                }
                if member != Some(true) && !info.from_fragment {
                    let same = |a: &Option<String>, b: &Option<String>| a.is_none() || a == b;
                    valid.codings.retain(|v| {
                        !(same(&c.system, &v.system)
                            && same(&c.version, &v.version)
                            && same(&c.code, &v.code))
                    });
                }
                if member == Some(false) && c.code.is_some() && !info.from_fragment {
                    let id = NOT_IN_VALUE_SET_ONE;
                    let text = msg!(id, None::<String>, vs.versioned_url(), describe(c));
                    let issue = Issue::new(Severity::Information, "code-invalid", text);
                    crate::budget::push(&mut info.issues, issue.at(at(&cpath, "code")).tx("this-code-not-in-vs").id(id));
                }
            }
            if result == Some(false) && !info.from_fragment {
                let id = "TX_GENERAL_CC_ERROR_MESSAGE";
                let text = msg!(id, vs.versioned_url());
                crate::budget::push(&mut info.issues, Issue::new(Severity::Error, "code-invalid", text).tx("not-in-vs").id(id));
            }
        }
        if !valid.codings.is_empty() {
            valid.text = code.text.clone();
        }

        // One coding is enough: a coding whose system is not known does not undo what another
        // coding shows, so its errors become warnings.
        let ok = |r: &ValidationResult| r.is_ok();
        let good: BTreeSet<usize> = match &vs {
            Some(_) => matched.clone(),
            None => results.iter().filter(|(_, r)| ok(r)).map(|(i, _)| *i).collect(),
        };
        for (i, range) in unresolved.iter().filter(|(i, _)| !good.is_empty() && !good.contains(i)) {
            let id = "UNKNOWN_CODESYSTEM_CODING_NOT_CHECKED";
            let c = &code.codings[*i];
            let text = msg!(id, versioned_system(c));
            for issue in info.issues[range.clone()].iter_mut().filter(|i| i.severity == Severity::Error) {
                issue.severity = Severity::Warning;
                if vs.is_some() {
                    issue.text = Some(text.clone());
                    issue.message_id = Some(id.to_string());
                }
            }
        }

        self.check_supplements()?;
        let status_of = |r: ValidationResult, i: Option<usize>| match i.and_then(|i| results.get(&i)) {
            Some(f) if f.inactive => r.with_status(true, f.status.clone()),
            _ => r,
        };
        let concept = |v: CodeableConcept| (!v.is_empty()).then_some(v);
        let position = found.as_ref().map(|(i, _)| *i);
        if info.issues.iter().any(Issue::is_error) {
            let severity = Some(Severity::Error);
            let mut r = ValidationResult::from_issues(
                severity,
                invalid_data_message(&info.issues),
                std::mem::take(&mut info.issues),
            );
            if let Some((_, c)) = &found {
                let display = self.lookup_display(c)?;
                r.definition = Some(Definition::new(text(&c.code), text(&display)));
                r.system = c.system.clone();
                r.version = c.version.clone();
                r.preferred_display = display;
            } else if info.found_version.is_some() && path != "CodeableConcept" {
                r.version = info.found_version.clone();
            }
            let only_unknown = vs.is_none()
                && !unresolved.is_empty()
                && results.iter().all(|(i, r)| r.is_ok() || unresolved.contains_key(i));
            r.error_class = info
                .error
                .or(self.unknown_system_error)
                .or(only_unknown.then_some(ErrorClass::CodeSystemUnsupported));
            r.unknown_systems = self.unknown_systems.clone();
            r.codeable_concept = concept(valid);
            return Ok(status_of(r, position));
        }
        let Some(result) = result else {
            return Ok(ValidationResult::from_issues(Some(Severity::Warning), None, info.issues));
        };
        if found.is_none() && vs.is_some() {
            let mut r = ValidationResult::from_issues(Some(Severity::Warning), None, info.issues);
            r.codeable_concept = concept(valid);
            return Ok(r);
        }
        if !info.issues.is_empty() {
            let messages = summary(&info.issues);
            let severity;
            let (c, display, position) = match &found {
                Some((i, c)) => {
                    severity = Severity::Warning;
                    (c.clone(), self.lookup_display(c)?, Some(*i))
                }
                None => {
                    severity = info.issues.iter().map(|i| i.severity).min().unwrap_or(Severity::Information);
                    let Some(c) = valid.codings.first() else {
                        return Ok(ValidationResult::from_issues(Some(severity), None, info.issues));
                    };
                    let first = results.iter().find(|(_, r)| r.is_ok()).map(|(i, _)| *i);
                    (c.clone(), c.display.clone(), first)
                }
            };
            let definition = Definition::new(text(&c.code), text(&display));
            let mut r = ValidationResult::found(text(&c.system), text(&c.version), Some(definition), display);
            r.severity = Some(severity);
            for m in messages {
                r.add_message(Some(m));
            }
            r.mine_issues(&info.issues);
            r.issues = info.issues;
            r.codeable_concept = concept(valid);
            return Ok(status_of(r, position));
        }
        if !result {
            let Some(c) = valid.codings.first() else {
                let message = "This should never happen: no result, no value set, no coding";
                return Err(self.tx().java_error(message.into()));
            };
            let definition = Definition::new(text(&c.code), text(&c.display));
            let mut r = ValidationResult::found(
                text(&c.system),
                text(&c.version),
                Some(definition),
                c.display.clone(),
            );
            r.codeable_concept = concept(valid);
            return Ok(r);
        }
        let (i, c) = found.expect("a true result has a coding");
        let display = self.lookup_display(&c)?;
        let concept_found = Concept { display: display.clone(), ..Concept::default() };
        let preferred = self.preferred_display(&concept_found, None);
        let definition = Definition::new(text(&c.code), text(&display));
        let mut r = ValidationResult::found(text(&c.system), text(&c.version), Some(definition), preferred);
        r.codeable_concept = concept(valid);
        Ok(status_of(r, Some(i)))
    }

    /// Validates one coding of a CodeableConcept in its code system. Also returns whether its code
    /// system could not be found.
    fn check_one_of(
        &mut self,
        path: &str,
        cpath: &str,
        c: &Coding,
        valid: &mut CodeableConcept,
        info: &mut Info,
    ) -> Outcome<(ValidationResult, bool)> {
        let vs = self.vs.clone();
        let system = text(&c.system);
        let cversion = text(&c.version);
        let working = match &vs {
            Some(_) => self.version_from_value_set(system, cversion, text(&c.code), text(&c.display))?,
            None => c.version.clone(),
        };
        let latest = system.and_then(|s| self.tx().fetch_code_system(s, Rule::Default, None, None));
        let algorithm = algorithm_of(&latest);
        let (stated, rule) = self.stated_version(system, cversion)?;
        let version = stated.clone().or(working.clone());
        let cs = match system {
            Some(s) => self.resolve(s, text(&version), rule, vs.as_deref())?,
            None => None,
        };
        let name = system.unwrap_or("null");
        if let Some(cs) = &cs {
            let pinned = vs.as_ref().and(text(&working));
            let located = version_stated(algorithm, cs.version(), pinned, cversion);
            let place = located.then_some(cpath);
            self.check_version(place, name, cs.version(), algorithm, Some(&mut info.issues))?;
        }
        if let Some(cs) = cs.as_ref().filter(|cs| {
            matches!(cs.content, Some(Content::Complete | Content::Supplement | Content::Fragment))
        }) {
            if cs.content == Some(Content::Supplement) || cs.is_supplement() {
                let id = "CODESYSTEM_CS_NO_SUPPLEMENT";
                let text = msg!(id, cs.versioned_url());
                let issue = Issue::new(Severity::Error, "not-found", text.clone());
                let issue = issue.at(at(cpath, "system")).tx("invalid-data").id(id);
                let r = ValidationResult::from_issues(Some(Severity::Error), Some(text), vec![issue]);
                return Ok((r, false));
            }
            self.process.check_canonical(&mut info.issues, &cs.meta, vs.as_ref().map(|v| &v.meta))?;
            check_version_needed(&mut info.issues, cpath, c, cs);
            return Ok((self.check_code(cpath, c, cs, Some(valid), info)?, false));
        }
        // The code system cannot answer here.
        if c.code.is_none() && !c.hollow_code && (cs.is_some() || !self.is_another_resource(system)) {
            if let Some(cs) = &cs {
                self.process.check_canonical(&mut info.issues, &cs.meta, vs.as_ref().map(|v| &v.meta))?;
                check_version_needed(&mut info.issues, cpath, c, cs);
            }
            let (s, v) = match &cs {
                Some(cs) => (cs.url(), cs.version()),
                None => (name, cversion),
            };
            return Ok((no_code_provided(cpath, s, v), false));
        }
        if cs.is_none() && self.uses_expansion && !self.is_another_resource(system) {
            let mut r = ValidationResult::found(system, text(&version), None, None);
            if self.is_in_expansion(c) {
                r.definition = Some(Definition::new(text(&c.code), text(&c.display)));
                r.preferred_display = c.display.clone();
                valid.codings.push(Coding { version, ..bare(c) }.with_display(text(&c.display)));
            }
            return Ok((r, false));
        }
        if self.tx().is_offline() {
            let (id, message) = if let Some(v) = cversion.filter(|v| !v.is_empty()) {
                self.unknown_version(name, v)?
            } else if let Some(v) = &stated {
                // Only here: listing versions fails if the system itself has a version in it.
                let known = self.code_system_versions(name)?;
                self.see_unknown(&format!("{name}|{v}"))?;
                let message = if known.is_empty() {
                    no_version(name, v)
                } else {
                    msg!("UNKNOWN_CODESYSTEM_VERSION", name, v, present_versions(&known))
                };
                ("UNKNOWN_CODESYSTEM_VERSION", message)
            } else {
                self.see_unknown(name)?;
                // JAVA-BUG(code-system-without-its-codes): the code system may be there without its codes. Right would
                // be to say that.
                ("UNKNOWN_CODESYSTEM", msg!("UNKNOWN_CODESYSTEM", name, None::<String>))
            };
            let issue = Issue::new(Severity::Error, "not-found", message.clone());
            let issue = issue.at(at(cpath, "system")).tx("not-found").id(id);
            let mut r = ValidationResult::from_issues(Some(Severity::Error), Some(message), vec![issue]);
            r.unknown_systems = self.unknown_systems.clone();
            return Ok((r, cs.is_none()));
        }
        let mut options = self.options.copy();
        options.use_client = false;
        let mut r = self.tx().validate_coding(&options, c, None)?;
        if r.is_ok() {
            valid.codings.push(
                Coding::new(text(&r.system), text(&r.version), r.code()).with_display(r.display()),
            );
        }
        for i in &mut r.issues {
            if i.severity == Severity::Error && i.is_tx("not-found") {
                i.severity = Severity::Warning;
                r.severity = Some(Severity::Warning);
            }
            for e in &mut i.expressions {
                // Java leaves the coding itself as it is.
                if let Some(rest) = e.strip_prefix("Coding.") {
                    *e = format!("{cpath}.{rest}");
                }
            }
        }
        if r.inactive {
            let status = r.status.clone().unwrap_or_else(|| "inactive".into());
            let id = "INACTIVE_CONCEPT_FOUND";
            let text = msg!(id, status, c.code.clone());
            let issue = Issue::new(Severity::Warning, "business-rule", text).at(Some(path.into()));
            let server = r.server.clone();
            crate::budget::push(&mut r.issues, Issue { server, ..issue.tx("code-comment").id(id) });
            r.mine_own_issues();
        }
        Ok((r, false))
    }

    /// Counts the questions that would go to the server one by one. If there are several, it is
    /// better to send the whole value set.
    fn check_load(&mut self, info: &mut Info) -> Outcome<()> {
        self.shared.begin();
        if self.server_load(info)? > 2 {
            return Err(Failure::Checker {
                message: "This value set is better processed on the server for performance reasons".into(),
                issues: Vec::new(),
                class: None,
                warning: true,
            });
        }
        Ok(())
    }

    fn server_load(&mut self, info: &mut Info) -> Outcome<usize> {
        let Some(vs) = self.vs.clone() else { return Ok(0) };
        let mut count = 0;
        for i in vs.includes().iter().chain(vs.excludes()) {
            for r in &i.value_sets {
                count += self.with_import(r, Some(info), |inner, info| {
                    inner.server_load(info.expect("given above"))
                })?;
            }
            if let Some(system) = &i.system {
                let cs = self.resolve(system, text(&i.version), rule_of(&i.rule)?, Some(&vs))?;
                count += !cs.is_some_and(|cs| cs.is_usable()) as usize;
            }
        }
        Ok(count)
    }

    // ---- a Coding

    pub fn validate_coding(&mut self, path: &str, code: Coding) -> Outcome<ValidationResult> {
        let mut result = self.check_coding(path, code)?;
        self.process.add_misnamed_supplement_issues(&mut result.issues);
        Ok(result)
    }

    fn check_coding(&mut self, path: &str, mut code: Coding) -> Outcome<ValidationResult> {
        self.apply_value_set_options()?;
        let vs = self.vs.clone();
        let vs_meta = vs.as_ref().map(|v| &v.meta);
        let mut info = Info::default();
        if let Some(m) = vs_meta {
            self.process.check_canonical(&mut info.issues, m, Some(m))?;
        }
        let mut warning: Option<String> = None;
        let mut unknown_version: Option<String> = None;
        let mut result: Option<ValidationResult> = None;
        // Whether the result's issues are the ones in `info`.
        let mut shared = false;
        let (in_expansion, in_include);
        let mut system = code.system.clone();
        if self.options.membership_only {
            self.check_listed_codes(&code)?;
            in_expansion = self.is_in_expansion(&code);
            in_include = self.is_listed(&code);
        } else {
            if system.is_none() && code.display.is_none() && self.options.guess_system {
                match self.infer_system(&code)? {
                    Ok((s, v)) => {
                        system = Some(s.clone());
                        code.system = Some(s);
                        code.version = v;
                    }
                    Err(problems) => return self.not_inferred(path, &code, problems, info.issues),
                }
            }
            let Some(name) = system.clone() else {
                // JAVA-BUG(required-without-a-system): right would be an error if there is a value set.
                let result = Some(no_system(path, &code));
                return self.finish_coding(
                    path, code, None, info, result, false, warning, unknown_version, false, false,
                );
            };
            if !is_absolute_url(&name) {
                let id = "Terminology_TX_System_Relative";
                let issue = Issue::new(Severity::Error, "invalid", msg!(id));
                crate::budget::push(&mut info.issues, issue.at(at(path, "system")).tx("invalid-data").id(id));
            }
            self.check_listed_codes(&code)?;
            in_expansion = self.is_in_expansion(&code);
            in_include = self.is_listed(&code);
            let cversion = code.version.clone();
            let (ccode, cdisplay) = (code.code.clone(), code.display.clone());
            let working = match &vs {
                Some(_) => self.version_from_value_set(
                    Some(&name), text(&cversion), text(&ccode), text(&cdisplay),
                )?,
                None => cversion.clone(),
            };
            let latest = self.tx().fetch_code_system(&name, Rule::Default, None, None);
            let algorithm = algorithm_of(&latest);
            let wv = self.agreed_version(
                path, Some(&name), Rule::Default, text(&working), text(&cversion), &mut info.issues, algorithm,
            )?;
            let cs = self.resolve(&name, text(&wv), Rule::Default, vs.as_deref())?;
            let answers = |cs: &Arc<CodeSystem>| {
                matches!(cs.content, Some(Content::Complete | Content::Supplement | Content::Fragment))
            };
            if code.code.is_none()
                && !code.hollow_code
                && !cs.as_ref().is_some_and(answers)
                && (cs.is_some() || !self.is_another_resource(Some(&name)))
            {
                if let Some(cs) = &cs {
                    self.process.check_canonical(&mut info.issues, &cs.meta, vs_meta)?;
                    check_version_needed(&mut info.issues, path, &code, cs);
                }
                let (s, v) = match &cs {
                    Some(cs) => (cs.url(), cs.version()),
                    None => (&*name, text(&cversion)),
                };
                let mut r = no_code_provided(path, s, v);
                info.issues.append(&mut r.issues);
                r.issues = info.issues;
                return Ok(r);
            }
            if let Some(cs) = &cs {
                self.process.check_canonical(&mut info.issues, &cs.meta, vs_meta)?;
                check_version_needed(&mut info.issues, path, &code, cs);
            } else {
                let (id, kind) = self.why_unknown(&name, text(&wv), &mut warning)?;
                if id == "UNKNOWN_CODESYSTEM" && wv.is_none() && !self.uses_expansion {
                    self.see_unknown(&name)?;
                    unknown_version = cversion
                        .as_ref()
                        .map(|v| no_version(&name, v));
                }
                let known_by_expansion = kind == "not-found" && self.uses_expansion;
                if !known_by_expansion && !in_expansion {
                    let message = warning.clone().unwrap_or_default();
                    let code = if kind == "not-found" { "not-found" } else { "invalid-data" };
                    let issue = Issue::new(Severity::Error, kind, message.clone());
                    crate::budget::push(&mut info.issues, issue.at(at(path, "system")).tx(code).id(id));
                    let issues = crate::budget::copy(&info.issues);
                    if vs.is_none() {
                        let class = Some(ErrorClass::CodeSystemUnsupported);
                        return Err(Failure::Checker { message, issues, class, warning: false });
                    }
                    let mut r =
                        ValidationResult::from_issues(Some(Severity::Warning), Some(message), issues);
                    r.version = cversion.clone();
                    result = Some(r);
                }
            }
            if let Some(cs) = &cs {
                if let Some(r) = self.is_a_supplement(path, &name, cs)? {
                    return Ok(r);
                }
                // JAVA-BUG(supplemented-system-without-content): a code system that does not say what its content is
                // fails here, and all its codes count as wrong. Right would be to treat it as complete, or an error that
                // says what is missing.
                if cs.content.is_none() {
                    return Err(Failure::Other(
                        "Cannot invoke \"org.hl7.fhir.model.core.Enumerations$CodeSystemContentMode.ordinal()\" because \
                         the return value of \"org.hl7.fhir.model.core.CodeSystem.getContent()\" is null"
                            .into(),
                    ));
                }
                if cs.content != Some(Content::Complete) {
                    let message = incomplete_message(&name, cs);
                    warning = Some(message.clone());
                    let give_up = |class, warning| {
                        Err(Failure::Checker { message, issues: Vec::new(), class, warning })
                    };
                    // JAVA-BUG(list-of-codes-without-the-code-system): right would be to look first whether the value
                    // set lists its codes.
                    if cs.content == Some(Content::NotPresent) {
                        return give_up(Some(ErrorClass::CodeSystemUnsupported), false);
                    }
                    if !self.options.example_ok && !in_expansion && cs.content != Some(Content::Fragment) {
                        return give_up(None, true);
                    }
                }
                let example_ok = self.options.example_ok && cs.content == Some(Content::Example);
                if !cs.is_usable() && !example_ok {
                    let listed = vs.as_ref().filter(|_| in_include).and_then(|v| listed_in(v, &code));
                    if let Some(listed) = listed {
                        let display = self.preferred_listed_display(listed);
                        let definition = Definition::new(Some(&listed.code), text(&display));
                        let mut r =
                            ValidationResult::found(Some(&name), cs.version(), Some(definition), display);
                        r.add_message(Some(format!(
                            "Resolved system {name}, but the definition is not complete, so assuming \
                             value set include is correct"
                        )));
                        return Ok(r);
                    }
                    let content = cs.content.map_or("null", Content::code);
                    return Err(Failure::Other(format!(
                        "Unable to evaluate based on code system with status = {content}"
                    )));
                }
                let mut r = self.check_code(path, &code, cs, None, &mut info)?;
                info.issues.append(&mut r.issues);
                shared = true;
                result = Some(r);
            } else if in_expansion && self.uses_expansion {
                let expansion = vs.as_ref().and_then(|v| v.expansion.as_ref());
                for s in expansion.into_iter().flat_map(|e| e.parameter("used-supplement")) {
                    self.process.see_supplement(s);
                }
                let definition = Definition::new(text(&ccode), text(&cdisplay));
                let mut r = ValidationResult::found(
                    Some(&name), text(&wv), Some(definition), cdisplay.clone(),
                );
                if !self.tx().prefers_server(&name) {
                    let why = warning.as_deref().unwrap_or("null");
                    r.add_message(Some(format!(
                        "Code System unknown, so assuming value set expansion is correct ({why})"
                    )));
                }
                result = Some(r);
            } else if !self.uses_expansion && self.throw_to_server {
                return Err(Failure::Other(TRY_THE_SERVER.into()));
            }
        }
        self.finish_coding(
            path, code, system, info, result, shared, warning, unknown_version, in_expansion, in_include,
        )
    }

    /// Checks membership of the value set, once the code itself has been checked.
    #[allow(clippy::too_many_arguments)]
    fn finish_coding(
        &mut self,
        path: &str,
        code: Coding,
        system: Option<String>,
        mut info: Info,
        mut result: Option<ValidationResult>,
        mut shared: bool,
        warning: Option<String>,
        unknown_version: Option<String>,
        in_expansion: bool,
        in_include: bool,
    ) -> Outcome<ValidationResult> {
        let vs = self.vs.clone();
        let (system, cversion) = (text(&system), text(&code.version));
        let (ccode, cdisplay) = (text(&code.code), text(&code.display));
        let implied = match &vs {
            Some(_) => self.version_from_value_set(system, cversion, ccode, cdisplay)?,
            None => code.version.clone(),
        };
        let latest = system.and_then(|s| self.tx().fetch_code_system(s, Rule::Default, None, None));
        let algorithm = algorithm_of(&latest);
        let wv = self.agreed_version(
            path, system, Rule::Default, text(&implied), cversion, &mut info.issues, algorithm,
        )?;
        self.check_supplements()?;

        if let (Some(vs), Some(ccode)) = (&vs, ccode) {
            let id = NOT_IN_VALUE_SET;
            let named = |name: String| i18n::format_plural(1, id, &[name.into(), format!("'{code}'").into()]);
            if result.as_ref().is_none_or(ValidationResult::is_ok) {
                self.shared.begin();
                let member = self.contains(path, system, text(&wv), cversion, ccode, cdisplay, &mut info)?;
                if member == Some(true) {
                    result.get_or_insert_with(|| {
                        ValidationResult::found(system, text(&wv), None, None)
                    });
                } else {
                    let mut r = match result.take() {
                        Some(mut r) => {
                            r.mine_issues(&info.issues);
                            r
                        }
                        None => ValidationResult::from_issues(None, None, crate::budget::copy(&info.issues)),
                    };
                    if info.error.is_some() {
                        r.error_class = info.error;
                    }
                    let excluded = info
                        .issues
                        .iter()
                        .any(|i| i.message_id.as_deref() == Some("STATUS_CODE_WARNING_CODE"));
                    if member.is_none() {
                        // Not known, for reasons already given.
                    } else if excluded || (!in_expansion && !in_include) {
                        if !info.from_fragment {
                            let name = vs.meta.url.as_ref().map(|_| vs.versioned_url());
                            let text = named(name.unwrap_or_else(|| "(unidentified)".into()));
                            r.add_message(Some(text.clone()));
                            r.severity = Some(Severity::Error);
                            let issue = Issue::new(Severity::Error, "code-invalid", text);
                            let issue = issue.at(at(path, "code")).tx("not-in-vs");
                            let target = if shared { &mut info.issues } else { &mut r.issues };
                            crate::budget::push(target, issue.id(NOT_IN_VALUE_SET_ONE));
                            let more = self.invalid_value_set_issues(vs)?;
                            add_with_messages(&mut r, shared.then_some(&mut info.issues), more);
                            r.unknown_systems = self.unknown_systems.clone();
                        }
                    } else if let Some(w) = &warning {
                        let id = "Code_found_in_expansion_however_";
                        let text = msg!(id, w);
                        let issue = Issue::new(Severity::Warning, "exception", text.clone());
                        let issue = issue.at(Some(path.into())).tx("vs-invalid").id(id);
                        r = ValidationResult::from_issues(Some(Severity::Warning), Some(text), vec![issue]);
                        shared = false;
                    } else {
                        let place = if in_expansion { "expansion" } else { "include" };
                        let message = r.message().unwrap_or_else(|| "null".into());
                        // JAVA-BUG(listed-code-that-is-taken-away): the code is listed, but the value set takes it away
                        // itself, by an exclude or by a second condition. Right would be the error above.
                        let text = format!("Code found in {place}, however: {message}");
                        r.set_message(Some(text.clone()));
                        let issue = Issue::new(Severity::Warning, "exception", text);
                        let issue = issue.at(Some(path.into())).tx("vs-invalid");
                        add_with_messages(&mut r, shared.then_some(&mut info.issues), vec![issue]);
                    }
                    result = Some(r);
                }
            } else if let Some(r) = &mut result {
                let text = named(vs.versioned_url());
                r.add_message(Some(text.clone()));
                let issue = Issue::new(Severity::Error, "code-invalid", text);
                let issue = issue.at(at(path, "code")).tx("not-in-vs").id(NOT_IN_VALUE_SET_ONE);
                let mut more = vec![issue];
                more.extend(self.invalid_value_set_issues(vs)?);
                add_with_messages(r, shared.then_some(&mut info.issues), more);
            }
        }

        let Some(mut r) = result else {
            return Err(Failure::Other(
                "Cannot read field \"definition\" because \"validationResult\" is null".into(),
            ));
        };
        if r.is_ok() {
            apply_issues(&mut r, &info.issues);
        }
        if shared {
            r.issues = info.issues;
        }
        if self.unknown_systems.is_some() {
            r.unknown_systems = self.unknown_systems.clone();
            if self.unknown_system_error.is_some() {
                r.error_class = self.unknown_system_error;
            }
        }
        r.add_message(unknown_version);
        Ok(r)
    }

    fn not_inferred(
        &self,
        path: &str,
        code: &Coding,
        problems: Vec<InferenceProblem>,
        mut issues: Vec<Issue>,
    ) -> Outcome<ValidationResult> {
        if let [only] = problems.as_slice() {
            let name = self.vs.as_ref().map(|v| v.versioned_url());
            let args = [name.into(), format!("'{code}'").into()];
            let text = i18n::format_plural(1, NOT_IN_VALUE_SET, &args);
            let place = Some("code".to_string());
            let issue = Issue::new(Severity::Error, "code-invalid", text.clone()).at(place.clone());
            crate::budget::push(&mut issues, issue.tx("not-in-vs").id(NOT_IN_VALUE_SET_ONE));
            let issue = Issue::new(Severity::Error, "not-found", only.message.clone()).at(place);
            crate::budget::push(&mut issues, issue.tx(only.code).id(only.id));
            let mut r = ValidationResult { severity: Some(Severity::Error), ..Default::default() };
            r.add_message(Some(only.message.clone()));
            r.add_message(Some(text));
            r.mine_issues(&issues);
            r.issues = issues;
            return Ok(r);
        }
        if problems.is_empty() {
            let message = "Unable to resolve systems but no reason why".to_string();
            return Err(self.tx().java_error(message));
        }
        let all: Vec<&str> = problems.iter().map(|p| &*p.message).collect();
        let mut r = ValidationResult { severity: Some(Severity::Error), ..Default::default() };
        r.add_message(Some(all.join("; ")));
        for p in &problems {
            let issue = Issue::new(Severity::Error, "unknown", p.message.clone());
            crate::budget::push(&mut r.issues, issue.at(Some(path.to_string())).tx(p.code).id(p.id));
        }
        Ok(r)
    }

    /// Says why there is no code system for a system: the message id and issue type.
    fn why_unknown(
        &mut self,
        system: &str,
        version: Option<&str>,
        warning: &mut Option<String>,
    ) -> Outcome<(&'static str, &'static str)> {
        if self.tx().fetch_value_set(system, Rule::Default, None, None).is_some() {
            let id = "Terminology_TX_System_ValueSet2";
            *warning = Some(msg!(id, system));
            return Ok((id, "invalid"));
        }
        if let Some((kind, _)) = self.tx().fetch_any(system).filter(|(k, _)| k != "CodeSystem") {
            let id = "TERMINOLOGY_TX_SYSTEM_OTHER_RESOURCE";
            *warning = Some(msg!(id, system, kind));
            return Ok((id, "invalid"));
        }
        let Some(v) = version else {
            *warning = Some(msg!("UNKNOWN_CODESYSTEM", system));
            return Ok(("UNKNOWN_CODESYSTEM", "not-found"));
        };
        let (id, message) = self.unknown_version(system, v)?;
        *warning = Some(message);
        Ok((id, "not-found"))
    }

    /// The message for a version that is not here, noting the system or version as unknown.
    fn unknown_version(&mut self, system: &str, version: &str) -> Outcome<(&'static str, String)> {
        let versions = self.code_system_versions(system)?;
        if versions.is_empty() {
            self.see_unknown(system)?;
            let id = "UNKNOWN_CODESYSTEM_VERSION_NONE";
            return Ok((id, no_version(system, version)));
        }
        self.unknown_system_error = Some(ErrorClass::CodeSystemUnsupported);
        self.see_unknown(&format!("{system}|{version}"))?;
        let id = "UNKNOWN_CODESYSTEM_VERSION";
        Ok((id, msg!(id, system, version, present_versions(&versions))))
    }

    /// Java has no place to note this for the codes of a batch, and fails. It then checks the code by
    /// itself.
    fn see_unknown(&mut self, system: &str) -> Outcome<()> {
        let unknown = self.unknown_systems.as_mut();
        unknown.ok_or_else(|| null_pointer("java.util.Set.add(Object)", "unknownSystems"))?.add(system);
        Ok(())
    }

    /// A supplement is not a code system to take codes from.
    fn is_a_supplement(
        &mut self,
        path: &str,
        system: &str,
        cs: &CodeSystem,
    ) -> Outcome<Option<ValidationResult>> {
        if !cs.is_supplement() && cs.content != Some(Content::Supplement) {
            return Ok(None);
        }
        let id = "CODESYSTEM_CS_NO_SUPPLEMENT";
        let text = msg!(id, cs.versioned_url());
        let issue = Issue::new(Severity::Error, "invalid", text.clone());
        let issue = issue.at(at(path, "system")).tx("invalid-data").id(id);
        let error = Some(Severity::Error);
        let is_misnamed = cs.is_misnamed_supplement().map_err(Failure::Other)?;
        let Some(v) = cs.shown_version().filter(|_| is_misnamed) else {
            return Ok(Some(ValidationResult::from_issues(error, Some(text), vec![issue])));
        };
        let (id, message) = self.unknown_version(system, v)?;
        let unknown = Issue::new(Severity::Error, "not-found", message);
        let unknown = unknown.at(at(path, "system")).tx("not-found").id(id);
        let mut r = ValidationResult::from_issues(error, None, vec![unknown, issue]);
        r.system = Some(system.to_string());
        r.version = cs.version().map(str::to_string);
        r.unknown_systems = self.unknown_systems.clone();
        r.error_class = self.unknown_system_error.or(Some(ErrorClass::CodeSystemUnsupported));
        Ok(Some(r))
    }

    /// If the value set names codes that its code systems do not have, that may be why a code is
    /// not in it.
    fn invalid_value_set_issues(&mut self, vs: &ValueSet) -> Outcome<Vec<Issue>> {
        let mut issues = Vec::new();
        for i in vs.includes() {
            let Some(system) = &i.system else { continue };
            let cs = self.resolve(system, text(&i.version), rule_of(&i.rule)?, Some(vs))?;
            let Some(cs) = cs.filter(|cs| cs.content == Some(Content::Complete)) else { continue };
            let known = |c: &str| -> Outcome<bool> {
                let found = cs.find_or_alternate(c);
                if cs.blank_code().is_some_and(|b| found.is_none_or(|f| b < f)) {
                    return Err(concept_without_code("equals(Object)"));
                }
                Ok(found.is_some() || cs.check_case().map(|_| cs.find_any_case(c).is_some())?)
            };
            let mut reasons = Vec::new();
            // Those of a list with nothing but empty elements count here, too.
            for stated in i.node.list("concept").iter().map(|c| c.get("code").and_then(Node::primitive_text)) {
                let code = stated.unwrap_or_default();
                let listed = cs.find_listed(code).map_err(Failure::Other)?.is_some();
                if listed || known(code)? || cs.is_reserved(code) {
                    continue;
                }
                let id = "VALUESET_INVALID_INCLUDE_UNKNOWN_CODE";
                reasons.push(msg!(id, stated, cs.versioned_url()));
            }
            for f in &i.filters {
                let Some(v) = &f.value else { continue };
                let names_code = matches!(&*f.property, "concept" | "code")
                    && matches!(
                        &*f.op,
                        "=" | "is-a" | "descendent-of" | "child-of" | "descendent-leaf" | "generalizes"
                    );
                if names_code && !known(v)? {
                    let id = "VALUESET_INVALID_FILTER_UNKNOWN_CODE";
                    reasons.push(msg!(id, &f.property, stated(&f.op), v, cs.versioned_url()));
                }
            }
            for reason in reasons {
                let id = "VALUESET_INVALID_FOR_VALIDATION";
                let text = msg!(id, vs.versioned_url(), reason);
                crate::budget::push(&mut issues, Issue::new(Severity::Error, "invalid", text).tx("vs-invalid").id(id));
            }
        }
        Ok(issues)
    }

    // ---- code systems and their versions

    /// The code system for a system, with the supplements that apply.
    fn resolve(
        &mut self,
        system: &str,
        wanted: Option<&str>,
        rule: Rule,
        referrer: Option<&ValueSet>,
    ) -> Outcome<Option<Arc<CodeSystem>>> {
        self.process.note_misnamed_supplements(system)?;
        for cs in &self.contained_systems {
            let same = cs.url() == system;
            if same && match (wanted, cs.version()) {
                (Some(w), Some(v)) => semver_matches(w, v)?,
                _ => true,
            } {
                self.process.check_code_system(cs)?;
                return Ok(Some(cs.clone()));
            }
        }
        let tx = self.tx();
        let specified = &self.process.required_supplements;
        let found = tx
            .fetch_supplemented(system, rule, wanted, specified, referrer)?
            .or_else(|| tx.special_code_system(system, wanted))
            .or_else(|| tx.fetch_plain_code_system(system, rule, wanted, referrer));
        let Some(cs) = found else { return Ok(None) };
        for s in &cs.merged {
            self.process.see_supplement(&s.versioned_url());
        }
        let cs = self.process.merge_required_supplements(cs);
        self.process.check_code_system(&cs)?;
        Ok(Some(cs))
    }

    /// Required supplements that are here, for this code system.
    fn supplements_for(&self, system: &str, version: Option<&str>) -> Vec<String> {
        let versioned = crate::terminology::model::versioned(system, version);
        let applies = |s: &&String| {
            let cs = self.tx().fetch_plain_code_system(s, Rule::Default, None, None);
            let target = cs.and_then(|cs| cs.supplements.clone());
            target.is_some_and(|t| t == system || t == versioned)
        };
        self.process.required_supplements.iter().filter(applies).cloned().collect()
    }

    fn code_system_versions(&self, system: &str) -> Outcome<Vec<String>> {
        let contained = self.contained_systems.iter().filter(|c| c.url() == system);
        // An element without a value is a version too, which is shown as nothing.
        let stated = |c: &Arc<CodeSystem>| {
            c.version().map(str::to_string).or(c.meta.version_is_blank.then(String::new))
        };
        let contained = contained.filter_map(stated);
        let known = self.tx().code_system_versions(system)?;
        let known = known.iter().filter(|c| !c.is_supplement()).filter_map(stated);
        let set: JavaSet = contained.chain(known).collect();
        Ok(set.iter().map(str::to_string).collect())
    }

    /// The version to use, from the reference, the parameters, or the value set, and the rule for
    /// resolving it.
    fn stated_version(&self, system: Option<&str>, version: Option<&str>) -> Outcome<(Option<String>, Rule)> {
        let mut result = version.map(str::to_string);
        let mut rule = Rule::Default;
        let Some(system) = system else { return Ok((result, rule)) };
        let one_of = |name: &str, id: &str| -> Outcome<Option<String>> {
            let mut versions = self.parameters.versions(name, system);
            let Some(first) = versions.next() else { return Ok(None) };
            match versions.find(|v| *v != first) {
                Some(other) => {
                    let text = msg!(id, system, first, other);
                    Err(refuse("exception", Some("version-error"), None, id, text))
                }
                None => Ok(Some(first.to_string())),
            }
        };
        if let Some(v) = one_of("force-system-version", "SYSTEM_VERSION_MULTIPLE_OVERRIDE")? {
            result = Some(v);
        }
        if result.as_ref().is_none_or(String::is_empty) {
            if let Some(v) = one_of("system-version", "SYSTEM_VERSION_MULTIPLE_DEFAULT")? {
                result = Some(v);
            }
        }
        if let (None, Some(vs)) = (&result, &self.vs) {
            let includes = || vs.includes().iter().filter(|i| i.is_for(system));
            let mut versions = includes().filter_map(|i| i.version.as_deref());
            if let Some(first) = versions.next() {
                if versions.all(|v| v == first) {
                    result = Some(first.to_string());
                    rule = includes().find(|i| i.version.is_some()).map_or(Ok(rule), |i| rule_of(&i.rule))?;
                }
            } else if let Some(last) = includes().last() {
                rule = rule_of(&last.rule)?;
            }
        }
        Ok((result, rule))
    }

    /// The version to use when both the value set and the coding may state one. Adds issues if they
    /// do not agree.
    #[allow(clippy::too_many_arguments)]
    fn agreed_version(
        &mut self,
        path: &str,
        system: Option<&str>,
        rule: Rule,
        of_set: Option<&str>,
        of_coding: Option<&str>,
        issues: &mut Vec<Issue>,
        algorithm: VersionAlgorithm,
    ) -> Outcome<Option<String>> {
        let (mut result, _) = self.stated_version(system, of_set)?;
        let Some(coding) = of_coding.filter(|v| !v.is_empty()) else { return Ok(result) };
        let mut referrer = self.vs.clone();
        if is_more_detailed(algorithm, text(&result), Some(coding))? {
            result = Some(coding.to_string());
            referrer = None;
        }
        let null = |s: Option<&str>| s.unwrap_or("null").to_string();
        let name = null(system);
        let key = format!("{name}^{}^{}^{coding}", null(text(&result)), null(of_set));
        if !self.checked_versions.insert(key) {
            return Ok(result);
        }
        let tx = self.tx();
        let cs = system.and_then(|s| {
            tx.fetch_plain_code_system(s, rule, text(&result), referrer.as_deref())
        });
        let mismatch = |severity, id: &str, text| {
            let issue = Issue::new(severity, "invalid", text).at(at_version_or(path, "version"));
            issue.tx("vs-invalid").id(id)
        };
        let set = of_set.unwrap_or("");
        let Some(cs) = cs else {
            if let Some(r) = result.as_ref().filter(|r| *r != coding) {
                let id = "VALUESET_VALUE_MISMATCH";
                crate::budget::push(issues, mismatch(Severity::Error, id, msg!(id, name, r, coding)));
            }
            return Ok(result);
        };
        let located = version_stated(algorithm, cs.version(), of_set, Some(coding));
        self.check_version(located.then_some(path), &name, cs.version(), algorithm, Some(issues))?;
        if cs.version() == Some(coding) || is_more_detailed(algorithm, Some(coding), cs.version())? {
            return Ok(result);
        }
        match &result {
            None => {
                if cs.version().is_some() || cs.version_needed {
                    let id = "VALUESET_VALUE_MISMATCH_DEFAULT";
                    let severity = if cs.version_needed { Severity::Error } else { Severity::Warning };
                    let text = msg!(id, &name, cs.version(), set, coding);
                    crate::budget::push(issues, mismatch(severity, id, text));
                }
            }
            Some(r) if Some(&**r) != of_set => {
                let id = "VALUESET_VALUE_MISMATCH_CHANGED";
                crate::budget::push(issues, mismatch(Severity::Error, id, msg!(id, &name, r, set, coding)));
            }
            _ if set != coding => {
                let id = "VALUESET_VALUE_MISMATCH";
                crate::budget::push(issues, mismatch(Severity::Error, id, msg!(id, &name, set, coding)));
            }
            _ => {}
        }
        if tx.fetch_code_system(&name, Rule::Default, Some(coding), referrer.as_deref()).is_some() {
            return Ok(result);
        }
        let known = tx.code_system_versions(&name)?;
        let versioned = format!("{name}|{coding}");
        let Some(unknown) = &mut self.unknown_systems else {
            return Err(null_pointer("java.util.Set.contains(Object)", "unknownSystems"));
        };
        if unknown.add(versioned) {
            self.unknown_system_error = Some(ErrorClass::CodeSystemUnsupported);
            let (id, text) = if known.is_empty() {
                ("UNKNOWN_CODESYSTEM", msg!("UNKNOWN_CODESYSTEM", &name, coding))
            } else {
                // Several packages can have the same version.
                let versions: JavaSet = known.iter().filter_map(|c| c.version()).collect();
                let id = "UNKNOWN_CODESYSTEM_VERSION";
                (id, msg!(id, &name, coding, present_versions(&versions.sorted())))
            };
            let issue = Issue::new(Severity::Error, "not-found", text);
            crate::budget::push(issues, issue.at(at_version_or(path, "system")).tx("not-found").id(id));
        }
        Ok(result)
    }

    // JAVA-BUG(version-behind-an-import): only the includes of the value set itself are looked at. Right would be to
    // follow the included value sets.
    /// The version of a system the value set uses for this code: the latest that has it.
    fn version_from_value_set(
        &self,
        system: Option<&str>,
        version: Option<&str>,
        code: Option<&str>,
        display: Option<&str>,
    ) -> Outcome<Option<String>> {
        let Some(vs) = &self.vs else { return Ok(None) };
        if version.is_some() && vs.includes().iter().any(|i| text(&i.version) == version) {
            return Ok(version.map(str::to_string));
        }
        let Some(system) = system else { return Ok(None) };
        let mut latest: Option<&str> = None;
        let mut having: Vec<&str> = Vec::new();
        for i in vs.includes().iter().filter(|i| i.is_for(system)) {
            let Some(v) = text(&i.version) else { continue };
            if match latest {
                Some(l) => is_this_or_later(l, v)?,
                None => true,
            } {
                latest = Some(v);
            }
            let cs = self.tx().fetch_code_system(system, Rule::Default, Some(v), None);
            let Some(cs) = cs else { continue };
            if code.is_none() && !cs.concepts.is_empty() {
                // JAVA-BUG(coding-without-a-code): looking for a coding without a code fails, and then the server is
                // asked if there is one. Right would be only the message that there is no code.
                let text = "Cannot invoke \"String.equals(Object)\" because \"code\" is null";
                return Err(Failure::Other(text.into()));
            }
            let Some(c) = code.and_then(|c| cs.find(c)).map(|i| &cs.concepts[i]) else { continue };
            let listed = i.concepts.is_empty() || code.is_some_and(|c| i.listed(c).is_some());
            if listed && has_display(c, display) {
                having.push(v);
            }
        }
        java::sort_by(&mut having, |a, b| java::compare_versions(Some(a), Some(b)).map(Ordering::reverse)).map_err(Failure::Other)?;
        Ok(having.first().copied().or(latest).map(str::to_string))
    }

    /// Applies `check-system-version`. `path` is given if the request states the version.
    fn check_version(
        &self,
        path: Option<&str>,
        system: &str,
        version: Option<&str>,
        _algorithm: VersionAlgorithm,
        mut issues: Option<&mut Vec<Issue>>,
    ) -> Outcome<()> {
        for wanted in self.parameters.versions("check-system-version", system) {
            if self.process.version_matches(system, version, wanted)? {
                continue;
            }
            let id = "VALUESET_VERSION_CHECK";
            let text = msg!(id, system, version, wanted);
            let Some(issues) = &mut issues else {
                let class = ErrorClass::Processing;
                return Err(fail_with_issue("exception", Some("version-error"), None, id, text, class));
            };
            if !issues.iter().any(|i| i.text.as_ref() == Some(&text)) {
                let place = path.and_then(|p| at_version_or(p, "version"));
                let issue = Issue::new(Severity::Error, "exception", text).at(place);
                crate::budget::push(issues, issue.tx("version-error").id(id));
            }
        }
        Ok(())
    }

    /// Fails if a supplement the request needs has not been used.
    fn check_supplements(&mut self) -> Outcome<()> {
        if self.throw_to_server {
            for s in std::mem::take(&mut self.server_supplements) {
                self.process.see_supplement(&s);
                self.server_supplements.push(s);
            }
        }
        let missing = self.process.missing_supplements();
        if missing.is_empty() {
            return Ok(());
        }
        let elsewhere = |s: &String| {
            self.tx().is_known_to_registry(s)
                && self.tx().fetch_plain_code_system(s, Rule::Default, None, None).is_none()
        };
        if self.throw_to_server && missing.iter().any(elsewhere) {
            return Err(Failure::Other(TRY_THE_SERVER.into()));
        }
        let id = "VALUESET_SUPPLEMENT_MISSING";
        Err(Failure::Refused {
            message: i18n::format_plural(missing.len(), id, &[missing.join(", ").into()]),
            class: ErrorClass::BusinessRule,
            issue_type: "not-found",
            message_id: Some(id),
            code: "not-found",
            diagnostics: None,
        })
    }

    /// Applies the settings the value set has for itself.
    fn apply_value_set_options(&mut self) -> Outcome<()> {
        if let Some(vs) = &self.vs {
            for (name, value) in vs.compose.iter().flat_map(|c| c.parameters()) {
                if let Some(l) = value.text().filter(|_| name == "displayLanguage") {
                    self.options.set_languages(l);
                }
            }
            if let Some(l) = vs.meta.language.as_ref().filter(|_| !self.options.has_languages()) {
                self.options.add_language(l);
            }
        }
        let Some(languages) = &self.options.languages else { return Ok(()) };
        for l in &languages.list {
            if let Err(e) = check_language_tag(&l.code) {
                return Err(Failure::Refused {
                    message: msg!("INVALID_DISPLAY_NAME", &languages.source),
                    class: ErrorClass::Processing,
                    issue_type: "processing",
                    message_id: Some("INVALID_DISPLAY_NAME"),
                    code: "invalid-display",
                    diagnostics: Some(e),
                });
            }
        }
        Ok(())
    }

    fn is_another_resource(&self, system: Option<&str>) -> bool {
        system.is_some_and(|s| {
            self.tx().fetch_value_set(s, Rule::Default, None, None).is_some()
                || self.tx().fetch_any(s).is_some_and(|(kind, _)| kind != "CodeSystem")
        })
    }

    // ---- one code in its code system

    fn check_code(
        &mut self,
        path: &str,
        code: &Coding,
        cs: &CodeSystem,
        valid: Option<&mut CodeableConcept>,
        info: &mut Info,
    ) -> Outcome<ValidationResult> {
        let Some(ccode) = text(&code.code) else {
            return Ok(no_code_provided(path, cs.url(), cs.version()));
        };
        let own = if cs.any_uri {
            is_absolute_url(ccode).then(|| Concept {
                display: Some(code.display.clone().unwrap_or_else(|| ccode.to_string())),
                ..Concept::new(ccode)
            })
        } else {
            None
        };
        cs.check_case()?;
        let listed = if cs.any_uri { None } else { cs.find_code(ccode) };
        let concept: Option<Cow<Concept>> = match (own, listed) {
            (Some(c), _) => Some(Cow::Owned(c)),
            (None, Some(i)) => Some(Cow::Borrowed(&cs.concepts[i])),
            _ => self
                .national_identifier(ccode, cs)?
                .or_else(|| cs.reserved_concept(ccode).filter(|_| !cs.any_uri))
                .map(Cow::Owned),
        };
        let Some(concept) = concept else {
            return Ok(unknown_code(path, ccode, cs));
        };
        let own_code = concept.code.as_deref().unwrap_or("null");
        if own_code != ccode {
            // JAVA-BUG(alternate-code-by-case): this is also said of an alternate code. Right would be to say it only
            // if the two differ by case.
            let id = "CODE_CASE_DIFFERENCE";
            let text = msg!(id, ccode, own_code, cs.versioned_url());
            let issue = Issue::new(Severity::Information, "business-rule", text);
            crate::budget::push(&mut info.issues, issue.at(at(path, "code")).tx("code-rule").id(id));
        }
        let preferred = self.preferred_display(&concept, Some(cs));
        if let Some(v) = valid {
            let coding = Coding::new(cs.meta.url.as_deref(), cs.version(), Some(own_code));
            v.codings.push(coding.with_display(text(&preferred)));
        }
        let definition = || {
            Some(Definition {
                code: concept.code.clone(),
                display: concept.display.clone(),
                definition: concept.definition.clone(),
            })
        };
        let inactive = cs.is_inactive(&concept).map_err(Failure::Other)?;
        let status = cs.status(&concept, self.tx().context().time_zone).map_err(Failure::Other)?;
        if cs.is_abstract(&concept).map_err(Failure::Other)? && self.options.no_abstract {
            let id = "ABSTRACT_CODE_NOT_ALLOWED";
            let issue = Issue::new(Severity::Error, "business-rule", msg!(id, cs.url(), ccode));
            let issues = vec![issue.at(at(path, "code")).tx("code-rule").id(id)];
            let mut r = ValidationResult::from_issues(Some(Severity::Error), None, issues);
            r.version = cs.version().map(str::to_string);
            r.definition = definition();
            return Ok(r);
        }
        let status_message = if inactive {
            Some(if status.as_deref() == Some("retired") {
                msg!("INACTIVE_CONCEPT_FOUND_ADD", "retired", own_code, "inactive")
            } else {
                msg!("INACTIVE_CONCEPT_FOUND", "inactive", own_code, "")
            })
        } else {
            let deprecated = status.as_ref().filter(|s| s.eq_ignore_ascii_case("deprecated"));
            deprecated.map(|s| msg!("DEPRECATED_CONCEPT_FOUND", s, own_code))
        };
        if let Some(m) = &status_message {
            let id = if inactive { "INACTIVE_CONCEPT_FOUND" } else { "DEPRECATED_CONCEPT_FOUND" };
            let issue = Issue::new(Severity::Warning, "business-rule", m.clone());
            crate::budget::push(&mut info.issues, issue.at(Some(path.to_string())).tx("code-comment").id(id));
        }
        let found = || {
            let system = text(&code.system);
            let r = ValidationResult::found(system, cs.version(), definition(), preferred.clone());
            r.with_status(inactive, status.clone())
        };
        let Some(display) = text(&code.display) else {
            let mut r = found();
            if let Some(m) = status_message {
                r.severity = Some(Severity::Warning);
                r.add_message(Some(m));
            }
            return Ok(r);
        };

        // Displays that would have been right, as they are listed in messages.
        let mut choices: Vec<String> = Vec::new();
        let mut spacing_differs = false;
        let mut in_default_language = false;
        let same = |d: &str| java::eq_ignore_case(display, d);
        let with_language = |d: &str, l: &Option<String>| match l {
            Some(l) => format!("'{d}' ({l})"),
            None => format!("'{d}'"),
        };
        if let Some(d) = &concept.display {
            if self.accepts_language(text(&cs.meta.language)) {
                choices.push(with_language(d, &cs.meta.language));
                if same(d) {
                    return Ok(found());
                }
                spacing_differs = java::normalize(display) == java::normalize(d);
            } else {
                in_default_language = same(d);
            }
        } else if concept.display_is_blank && self.accepts_language(text(&cs.meta.language)) {
            choices.push(with_language("null", &cs.meta.language));
        }
        let disputed = |severity, issue_severity, text: String, id: &str, code: &str| {
            let mut r = found();
            let issue = Issue::new(issue_severity, "invalid", text.clone());
            let issues = vec![issue.at(at(path, "display")).tx(code).id(id)];
            r.severity = Some(severity);
            r.add_message(Some(text));
            r.mine_issues(&issues);
            r.issues = issues;
            r
        };
        let lenient = self.options.display_warnings;
        // The result only becomes an error through its issues.
        let result_severity = if lenient { Severity::Warning } else { Severity::Information };
        let issue_severity = if lenient { Severity::Warning } else { Severity::Error };
        for d in &concept.designations {
            let value = d.value.as_deref().unwrap_or("null");
            if !self.accepts_language(text(&d.language)) {
                let default = d.language.is_none() || d.language == cs.meta.language;
                in_default_language = in_default_language || (default && same(value));
                continue;
            }
            choices.push(with_language(value, &d.language));
            if same(value) {
                let Some(status) = extension_text(&d.extensions, url::STANDARDS_STATUS) else {
                    return Ok(found());
                };
                let id = "INACTIVE_DISPLAY_FOUND";
                let current = concept.designations.iter().filter(|d| {
                    self.accepts_language(text(&d.language))
                        && extension(&d.extensions, url::STANDARDS_STATUS).is_none()
                });
                let mut current: Vec<String> = concept
                    .display
                    .iter()
                    .cloned()
                    .chain(current.filter_map(|d| d.value.clone()))
                    .collect();
                current.sort_by(|a, b| java::compare(a, b));
                let args = [display.into(), own_code.into(), current.join(", ").into(), status.into()];
                let text = i18n::format_plural(current.len(), id, &args);
                return Ok(disputed(result_severity, issue_severity, text, id, "display-comment"));
            }
            if java::eq_ignore_case(&java::normalize(display), &java::normalize(value)) {
                spacing_differs = true;
            }
        }
        if self.options.value_set_displays {
            let listed = match text(&code.system) {
                Some(s) => {
                    self.shared.begin();
                    self.listed_display(s, ccode)?
                }
                None => None,
            };
            if let Some((language, own, designations)) = listed {
                if let Some(d) = own.filter(|_| self.accepts_language(text(&language))) {
                    choices.push(format!("'{d}'"));
                    if same(&d) {
                        return Ok(found());
                    }
                }
                for d in designations.iter().filter(|d| self.accepts_language(text(&d.language))) {
                    let value = d.value.as_deref().unwrap_or("null");
                    choices.push(format!("'{value}'"));
                    if same(value) {
                        return Ok(found());
                    }
                }
            }
        }
        let languages = self.options.language_summary();
        let system = code.system.clone();
        if !choices.is_empty() {
            let known = if spacing_differs {
                "Display_Name_WS_for__should_be_one_of__instead_of"
            } else {
                "Display_Name_for__should_be_one_of__instead_of"
            };
            let (id, severities) = match concept.reserved {
                Some(ReservedDisplay::Default) => {
                    ("Display_Name_Not_Fixed_use_Supplement", (Severity::Information, Severity::Information))
                }
                Some(ReservedDisplay::Referenced) => (known, (Severity::Warning, Severity::Warning)),
                // JAVA-BUG(display-of-a-code-without-one): right would be to say nothing if there is no name to compare
                // with.
                _ if !has_any_display(&concept) => {
                    ("NO_KNOWN_DISPLAY", (result_severity, issue_severity))
                }
                _ => (known, (result_severity, issue_severity)),
            };
            let list = java::join_with_last(&choices, ", ", " or ");
            let args = [system.into(), ccode.into(), list.into(), display.into(), languages.into()];
            let text = i18n::format_plural(choices.len(), id, &args);
            return Ok(disputed(severities.0, severities.1, text, id, "invalid-display"));
        }
        if in_default_language {
            let id = "NO_VALID_DISPLAY_FOUND_NONE_FOR_LANG_OK";
            let text = msg!(id, "", system, ccode, languages, display);
            let info = Severity::Information;
            return Ok(disputed(info, info, text, id, "invalid-display"));
        }
        if preferred.as_deref() != Some(display) {
            let id = "NO_VALID_DISPLAY_FOUND_NONE_FOR_LANG_ERR";
            let text = msg!(id, display, system, ccode, languages, preferred.clone());
            let mut r = disputed(Severity::Error, issue_severity, text, id, "invalid-display");
            r.preferred_display = concept.display.clone();
            r.display_error_only = true;
            return Ok(r);
        }
        let id = "NO_VALID_DISPLAY_FOUND";
        let count = self.options.languages.as_ref().map_or(0, |l| l.list.len());
        let args = [system.into(), ccode.into(), display.into(), languages.into()];
        let text = i18n::format_plural(count, id, &args);
        let mut r = disputed(Severity::Warning, Severity::Warning, text, id, "invalid-display");
        r.preferred_display = concept.display.clone();
        Ok(r)
    }

    /// `NNxxx` in v2-0203 is a national identifier for the country `xxx`.
    fn national_identifier(&self, code: &str, cs: &CodeSystem) -> Outcome<Option<Concept>> {
        let country = code.strip_prefix("NN").filter(|_| code.encode_utf16().count() > 3);
        let applies = cs.url() == "http://terminology.hl7.org/CodeSystem/v2-0203";
        let Some(country) = country.filter(|_| applies) else { return Ok(None) };
        let coding = Coding::new(Some("urn:iso:std:iso:3166"), None, Some(country));
        let r = self.tx().validate_coding(&ValidationOptions::default(), &coding, None)?;
        Ok(r.is_ok().then(|| Concept {
            display: Some(format!("National Identifier for {}", r.display().unwrap_or("null"))),
            ..Concept::new(code)
        }))
    }

    /// The display and designations the value set gives for a code, and their language.
    fn listed_display(
        &mut self,
        system: &str,
        code: &str,
    ) -> Outcome<Option<ListedDisplay>> {
        let Some(vs) = self.vs.clone() else { return Ok(None) };
        let language = vs.meta.language.clone();
        if let Some(c) = vs.contains().iter().find(|c| c.is(system, code)) {
            return Ok(Some((language, c.display.clone(), c.designations.clone())));
        }
        for i in vs.includes() {
            // Java goes through the entries, and fails at one without a code.
            let passed = i.node.list("concept").iter().map(|c| c.str_at("code").filter(|c| !c.is_empty()));
            if i.is_for(system) && passed.take_while(|c| *c != Some(code)).any(|c| c.is_none()) {
                return Err(entry_without_code("equals(Object)"));
            }
            if let Some(c) = i.listed(code).filter(|_| i.is_for(system)) {
                let display = c.display.clone().or(c.display_is_blank.then(|| "null".into()));
                return Ok(Some((language, display, c.designations.clone())));
            }
            for r in &i.value_sets {
                let found = self.with_import(r, None, |inner, _| inner.listed_display(system, code))?;
                if found.is_some() {
                    return Ok(found);
                }
            }
        }
        Ok(None)
    }

    fn accepts_language(&self, language: Option<&str>) -> bool {
        let Some(languages) = self.options.languages.as_ref().filter(|_| self.options.has_languages())
        else {
            return true;
        };
        languages.accepts(language)
            || (language.is_none()
                && (self.options.english_ok || self.options.language_summary().contains("en")))
    }

    fn preferred_display(&self, c: &Concept, cs: Option<&CodeSystem>) -> Option<String> {
        let language = cs.and_then(|cs| cs.meta.language.as_deref());
        self.prefer(c.display.clone(), &c.designations, language, cs.is_some())
    }

    fn preferred_listed_display(&self, c: &crate::terminology::model::ListedConcept) -> Option<String> {
        let language = self.vs.as_ref().and_then(|v| v.meta.language.as_deref());
        self.prefer(c.display.clone(), &c.designations, language, true)
    }

    /// The display in the language asked for, if there is one.
    fn prefer(
        &self,
        display: Option<String>,
        designations: &[Designation],
        language: Option<&str>,
        has_source: bool,
    ) -> Option<String> {
        let Some(languages) = self.options.languages.as_ref().filter(|_| self.options.has_languages())
        else {
            return display;
        };
        if has_source && languages.accepts(language) {
            return display;
        }
        if language.is_none() && self.options.language_summary().contains("en") {
            return display;
        }
        let accepted = || designations.iter().filter(|d| languages.accepts(text(&d.language)));
        let plain = accepted().find(|d| d.usage.is_none());
        match plain.or_else(|| accepted().next()) {
            Some(d) => d.value.clone(),
            None => display,
        }
    }

    fn lookup_display(&mut self, c: &Coding) -> Outcome<Option<String>> {
        let (Some(system), Some(code)) = (&c.system, &c.code) else { return Ok(None) };
        let vs = self.vs.clone();
        let cs = self.resolve(system, text(&c.version), Rule::Default, vs.as_deref())?;
        let Some(cs) = cs else { return Ok(None) };
        let concept = cs.find_or_alternate(code).map(|i| &cs.concepts[i]);
        Ok(concept.and_then(|c| self.preferred_display(c, Some(&cs))))
    }

    // ---- the system of a plain code

    fn infer_system(
        &mut self,
        code: &Coding,
    ) -> Outcome<Result<(String, Option<String>), Vec<InferenceProblem>>> {
        let (mut found, mut problems) = (Inferred::new(), Vec::new());
        let is_looked_for = self.vs.as_ref().is_some_and(|vs| match vs.compose.is_none() || self.uses_expansion {
            true => !vs.contains().is_empty(),
            false => !vs.includes().is_empty(),
        });
        if text(&code.code).is_none() && is_looked_for {
            // JAVA-BUG(null-pointer-as-message): looking for a code that is empty ends in a null pointer, whose text
            // becomes the message. Right would be to say that there is no code.
            let message = "Cannot invoke \"String.toString()\" because \"code\" is null";
            return Err(Failure::Other(message.into()));
        }
        let code = text(&code.code).unwrap_or("null").to_string();
        self.shared.begin();
        if !self.scan(&code, &mut found, &mut problems)? {
            return Ok(Err(problems));
        }
        let name = self.vs.as_ref().map(|v| v.versioned_url());
        match found.as_slice() {
            [] => {
                let id = "UNABLE_TO_INFER_CODESYSTEM";
                problems.push(InferenceProblem::new(id, msg!(id, code, name)));
                Ok(Err(problems))
            }
            [only] => Ok(Ok(only.clone())),
            _ => {
                let id = "Unable_to_resolve_system__value_set_has_multiple_matches";
                let full = |(s, v): &(String, Option<String>)| {
                    crate::terminology::model::versioned(s, v.as_deref())
                };
                let systems: JavaSet = found.iter().map(full).collect();
                let list = systems.sorted().join(",");
                problems.push(InferenceProblem::new(id, msg!(id, code, name, list)));
                Ok(Err(problems))
            }
        }
    }

    fn scan(
        &mut self,
        code: &str,
        found: &mut Inferred,
        problems: &mut Vec<InferenceProblem>,
    ) -> Outcome<bool> {
        let Some(vs) = self.vs.clone() else {
            return Err(null_pointer("org.hl7.fhir.model.core.ValueSet.hasCompose()", "valueset"));
        };
        if vs.compose.is_none() || self.uses_expansion {
            systems_with(vs.contains(), code, found)?;
            return Ok(true);
        }
        if vs.includes().iter().all(|i| crate::tree::is_empty(&i.node)) && vs.contains().is_empty() {
            let id = "Unable_to_resolve_system__value_set_has_no_includes_or_expansion";
            problems.push(InferenceProblem::new(id, msg!(id, code, vs.versioned_url())));
        }
        for (position, i) in vs.includes().iter().enumerate() {
            if self.scan_include(&vs, code, found, problems, position, i)? {
                return Ok(true);
            }
        }
        Ok(true)
    }

    /// Returns whether to stop looking.
    fn scan_include(
        &mut self,
        vs: &Arc<ValueSet>,
        code: &str,
        found: &mut Inferred,
        problems: &mut Vec<InferenceProblem>,
        position: usize,
        i: &Include,
    ) -> Outcome<bool> {
        crate::budget::look();
        for r in &i.value_sets {
            if !self.with_import(r, None, |inner, _| inner.scan(code, found, problems))? {
                return Ok(false);
            }
        }
        let Some(system) = &i.system else {
            if i.value_sets.is_empty() {
                let id = "Unable_to_resolve_system__value_set_has_include_with_no_system";
                let text = msg!(id, code, vs.versioned_url(), position);
                problems.push(InferenceProblem::new(id, text));
            }
            return Ok(false);
        };
        let add = |found: &mut Inferred| {
            let entry = (system.clone(), i.version.clone());
            if !found.contains(&entry) {
                found.push(entry);
            }
        };
        let is_color = system == "http://hl7.org/fhir/color-rgb";
        self.check_system_known(vs, code, i, is_color)?;
        let filtered = i.has_filter();
        if filtered {
            let options = ValidationOptions { guess_system: false, ..self.options.copy() };
            let coding = Coding::new(Some(system), None, Some(code));
            let set = i.alone();
            if !self.tx().validate_coding(&options, &coding, Some(&set))?.is_ok() {
                return Ok(false);
            }
            add(found);
        }
        if is_color {
            let digits = code.strip_prefix('#').filter(|c| c.len() == 6);
            if digits.is_some_and(|c| c.bytes().all(|b| b.is_ascii_hexdigit())) {
                add(found);
            }
            return Ok(false);
        }
        let cs = self.resolve(system, text(&i.version), rule_of(&i.rule)?, Some(vs))?;
        if let Some(cs) = cs.filter(|cs| cs.content == Some(Content::Complete)) {
            cs.check_case()?;
            let matches = |c: &str| {
                if cs.is_case_sensitive() { c == code } else { java::eq_ignore_case(c, code) }
            };
            let known = if i.concepts.is_empty() {
                cs.find_code(code).is_some()
            } else {
                i.check_codes(cs.is_case_sensitive()).map_err(Failure::Other)?;
                i.concepts.iter().any(|c| matches(&c.code))
            };
            if known {
                add(found);
            }
        } else if !i.concepts.is_empty() {
            i.check_codes(true).map_err(Failure::Other)?;
            if i.listed(code).is_some() {
                add(found);
            }
        } else if system == "urn:ietf:bcp:13"
            && matches!(code, "xml" | "json" | "ttl")
            && !self.tx().fhir_version().starts_with("6.0")
        {
            // Before R6 these were codes for formats.
            add(found);
            return Ok(true);
        } else {
            let options =
                ValidationOptions { use_client: false, guess_system: true, ..self.options.copy() };
            let coding = Coding::new(None, None, Some(code));
            let set = i.alone();
            let r = self.tx().validate_coding(&options, &coding, Some(&set))?;
            if r.is_ok() {
                add(found);
            } else if r.is_no_service() {
                return Err(Failure::Service("No_Service".into(), None));
            }
        }
        Ok(false)
    }

    /// A system can only be inferred if every code system the code might be from is known.
    fn check_system_known(
        &mut self,
        vs: &Arc<ValueSet>,
        code: &str,
        i: &Include,
        is_color: bool,
    ) -> Outcome<()> {
        let Some(system) = &i.system else { return Ok(()) };
        if !self.tx().is_offline() || is_color || system == "urn:ietf:bcp:13" {
            return Ok(());
        }
        if self.resolve(system, text(&i.version), rule_of(&i.rule)?, Some(vs))?.is_some() {
            return Ok(());
        }
        // JAVA-BUG(currency-without-a-server): without a class for this error, the code counts as wrong. Right would be
        // `CodeSystemUnsupported`, which gives a warning.
        let id = "UNABLE_TO_INFER_CODESYSTEM_UNKNOWN_SYSTEM";
        let system = crate::terminology::model::versioned(system, text(&i.version));
        let text = msg!(id, code, vs.versioned_url(), system);
        Err(refuse("not-found", Some("not-found"), None, id, text))
    }

    // ---- membership of the value set

    fn check_listed_codes(&self, code: &Coding) -> Outcome<()> {
        let Some(vs) = &self.vs else { return Ok(()) };
        vs.check_listed_codes(text(&code.system), text(&code.code), self.uses_expansion).map_err(Failure::Other)
    }

    fn is_in_expansion(&self, code: &Coding) -> bool {
        let (Some(vs), Some(system), Some(code)) = (&self.vs, &code.system, &code.code) else {
            return false;
        };
        self.uses_expansion && find_contains(vs.contains(), system, code).is_some()
    }

    fn is_listed(&self, code: &Coding) -> bool {
        let (Some(vs), Some(system), Some(c)) = (&self.vs, &code.system, &code.code) else {
            return false;
        };
        let lists = |i: &Include| i.is_for(system) && i.listed(c).is_some();
        !self.uses_expansion && !vs.excludes().iter().any(lists) && vs.includes().iter().any(lists)
    }

    /// Whether the value set has a code; `None` if that cannot be known.
    #[allow(clippy::too_many_arguments)]
    fn contains(
        &mut self,
        path: &str,
        system: Option<&str>,
        version: Option<&str>,
        instance_version: Option<&str>,
        code: &str,
        display: Option<&str>,
        info: &mut Info,
    ) -> Outcome<Option<bool>> {
        let Some(vs) = self.vs.clone() else { return Ok(None) };
        self.process.check_canonical(&mut info.issues, &vs.meta, Some(&vs.meta))?;
        if self.uses_expansion {
            let found = system.and_then(|s| find_contains(vs.contains(), s, code));
            let active_only = self.options.active_only || vs.excludes_inactive();
            if found.is_some_and(|c| c.inactive && active_only) {
                crate::budget::push(&mut info.issues, not_active(path, code));
                return Ok(Some(false));
            }
            return Ok(Some(found.is_some()));
        }
        let Some(compose) = &vs.compose else { return Ok(Some(false)) };
        let mut chosen = None;
        if let (None, Some(system)) = (instance_version, system) {
            let versions = compose.includes.iter().filter(|i| i.is_for(system));
            let versions: JavaSet = versions.filter_map(|i| i.version.clone()).collect();
            if !versions.is_empty() {
                chosen = self.applicable_version(&versions, system, code, display)?;
            }
        }
        let applies = |i: &Include| chosen.is_none() || i.version == chosen;
        let mut result = Some(false);
        let mut position = 0;
        for i in compose.includes.iter().filter(|i| applies(i)) {
            // An include with another version is not used if there is one with this version.
            let its_match = compose.includes.iter().any(|o| {
                i.system.is_some() && o.system == i.system && o.version.as_deref() == version
            });
            let usable = version.is_none()
                || i.system.is_none()
                || i.version.as_deref() == version
                || !its_match;
            if !usable {
                continue;
            }
            let only = compose.includes.len() == 1;
            let place = format!("ValueSet.compose.include[{position}]");
            let member = self.in_include(
                path, i, position, system, instance_version, code, display, only, info, &place, false,
                version,
            )?;
            position += 1;
            if member.is_none() && result == Some(false) {
                result = None;
            } else if member == Some(true) {
                result = Some(true);
                break;
            }
        }
        let mut position = 0;
        for i in compose.excludes.iter().filter(|i| applies(i)) {
            let only = compose.excludes.len() == 1;
            let place = format!("ValueSet.compose.exclude[{position}]");
            let index = compose.includes.len() + position;
            let member = self.in_include(
                path, i, index, system, instance_version, code, display, only, info, &place, true, version,
            )?;
            position += 1;
            if member.is_none() && result == Some(false) {
                result = None;
            } else if member == Some(true) {
                result = Some(false);
            }
        }
        Ok(result)
    }

    /// Picks the version, of those the value set uses, that has the code: the latest one.
    fn applicable_version(
        &mut self,
        versions: &JavaSet,
        system: &str,
        code: &str,
        display: Option<&str>,
    ) -> Outcome<Option<String>> {
        let mut having: Vec<&str> = Vec::new();
        for v in versions.iter() {
            let Some(cs) = self.resolve(system, Some(v), Rule::Default, None)? else { continue };
            if cs.find(code).is_some_and(|i| has_display(&cs.concepts[i], display)) {
                having.push(v);
            }
        }
        if having.len() == versions.len() {
            return Ok(None);
        }
        let mut candidates = if having.is_empty() { versions.iter().collect() } else { having };
        java::sort_by(&mut candidates, |a, b| java::compare_versions(Some(a), Some(b)).map(Ordering::reverse)).map_err(Failure::Other)?;
        Ok(candidates.first().map(|v| v.to_string()))
    }

    #[allow(clippy::too_many_arguments)]
    fn in_include(
        &mut self,
        path: &str,
        i: &Include,
        position: usize,
        system: Option<&str>,
        instance_version: Option<&str>,
        code: &str,
        display: Option<&str>,
        only: bool,
        info: &mut Info,
        place: &str,
        excluding: bool,
        version: Option<&str>,
    ) -> Outcome<Option<bool>> {
        crate::budget::look();
        let vs = self.vs.clone().expect("only called with a value set");
        if let [first, rest @ ..] = i.value_sets.as_slice() {
            let imported = |c: &mut Checker<'a>, r: &Import, info: &mut Info| {
                c.with_import(r, Some(info), |inner, info| {
                    let info = info.expect("given above");
                    inner.contains(path, system, version, instance_version, code, display, info)
                })
            };
            let member = if vs.unions_imports() {
                for r in &i.value_sets {
                    let member = imported(self, r, info)?;
                    if member.ok_or_else(unboxed)? {
                        return Ok(Some(true));
                    }
                }
                false
            } else {
                // JAVA-BUG(unknown-import-hides-other-includes): a value set that is not there makes `with_import` add
                // an error, which stays there if a later include has the code. Right would be to take it away then.
                let Some(mut member) = imported(self, first, info)? else { return Ok(None) };
                for r in rest {
                    member = member && imported(self, r, info)?.ok_or_else(unboxed)?;
                }
                member
            };
            if !member {
                return Ok(Some(false));
            }
        }
        let Some(own) = &i.system else { return Ok(Some(true)) };
        if only && system.is_none() {
            // Here entries count that say nothing at all, unlike where Java asks whether there are any.
            for c in i.node.list("concept") {
                match c.str_at("code").filter(|c| !c.is_empty()) {
                    None => return Err(entry_without_code("equals(Object)")),
                    Some(listed) if listed == code => return Ok(Some(true)),
                    Some(_) => {}
                }
            }
        }
        if system != Some(own) {
            return Ok(Some(false));
        }
        let latest = self.tx().fetch_code_system(own, Rule::Default, None, None);
        let algorithm = algorithm_of(&latest);
        let actual = self.agreed_version(
            path, Some(own), rule_of(&i.rule)?, text(&i.version), instance_version, &mut info.issues, algorithm,
        )?;
        let cs = self.resolve(own, text(&actual), Rule::Default, Some(&vs))?;
        let Some(cs) = cs.filter(|cs| cs.is_usable()) else {
            return self.not_known_here(&vs, path, i, position, own, text(&actual), code, info);
        };
        info.found_version = cs.version().map(str::to_string);
        let located = version_stated(algorithm, cs.version(), text(&i.version), instance_version);
        self.check_version(
            located.then_some(path), own, cs.version(), algorithm, Some(&mut info.issues),
        )?;
        self.process.check_canonical(&mut info.issues, &cs.meta, Some(&vs.meta))?;
        cs.check_case()?;
        let own_form = cs.own_form(code);
        if (vs.excludes_inactive() || self.options.active_only) && !excluding {
            // A code that is not there counts as inactive.
            let is_inactive = cs.find(own_form).map(|i| cs.is_inactive(&cs.concepts[i])).transpose();
            if is_inactive.map_err(Failure::Other)?.unwrap_or(true) {
                crate::budget::push(&mut info.issues, not_active(path, code));
                return Ok(Some(false));
            }
        }
        if cs.content == Some(Content::Fragment) {
            // JAVA-BUG(fragment-hides-the-value-set): no code of a fragment is said to be missing in the value set.
            // Right would be to do this only if the code is not in the fragment, and the include has neither a list nor
            // a filter.
            info.from_fragment = true;
        }
        for (n, f) in i.filters.iter().enumerate().filter(|_| i.has_filter()) {
            if !self.passes(&cs, &format!("{place}.filter[{n}]"), f, own_form)? {
                return Ok(Some(false));
            }
        }
        let reserved = !i.has_filter() && !cs.any_uri && cs.is_reserved(code);
        if !(has_code(&cs, code, &AlternateCodes::all())? || reserved) || i.concepts.is_empty() {
            // Alternate codes only count if they were asked for.
            return Ok(Some(has_code(&cs, code, &self.process.alternates)? || reserved));
        }
        let ignore_case = !cs.is_case_sensitive();
        // Java fails at a concept without a code, if it gets there.
        let listed = i.concepts.iter().find(|c| {
            c.code.is_empty()
                || c.code == code || c.code == own_form || (ignore_case && java::eq_ignore_case(&c.code, code))
        });
        let Some(c) = listed else { return Ok(Some(false)) };
        if c.code.is_empty() {
            return Err(entry_without_code("equals(Object)"));
        }
        let status = extension_text(&c.extensions, url::STANDARDS_STATUS);
        let status = status.filter(|s| matches!(&**s, "withdrawn" | "deprecated")).or_else(|| {
            extension(&c.extensions, url::VALUESET_DEPRECATED).map(|_| "deprecated".to_string())
        });
        if let Some(s) = status.filter(|_| !excluding) {
            let id = "CONCEPT_DEPRECATED_IN_VALUESET";
            let text = msg!(id, cs.url(), &c.code, s, vs.versioned_url());
            let issue = Issue::new(Severity::Warning, "business-rule", text);
            crate::budget::push(&mut info.issues, issue.at(at(path, "code")).tx("code-comment").id(id));
        }
        Ok(Some(true))
    }

    /// Membership of an include whose code system is not here: asks the server if there is one.
    #[allow(clippy::too_many_arguments)]
    fn not_known_here(
        &mut self,
        vs: &ValueSet,
        path: &str,
        i: &Include,
        position: usize,
        system: &str,
        version: Option<&str>,
        code: &str,
        info: &mut Info,
    ) -> Outcome<Option<bool>> {
        if !self.throw_to_server {
            info.error = Some(ErrorClass::CodeSystemUnsupported);
            if let Some(unknown) = &mut self.unknown_systems {
                unknown.add(crate::terminology::model::versioned(system, version));
            }
            let versions = self.code_system_versions(system)?;
            if !versions.is_empty() {
                let id = "UNKNOWN_CODESYSTEM_VERSION";
                let text = msg!(id, system, version, present_versions(&versions));
                if !info.has_text(&text) {
                    let issue = Issue::new(Severity::Error, "not-found", text);
                    crate::budget::push(&mut info.issues, issue.at(at_version_or(path, "system")).tx("not-found").id(id));
                }
            }
            return Ok(None);
        }
        let supplements = self.supplements_for(system, version);
        for s in &supplements {
            self.process.see_supplement(s);
        }
        let url = format!("{}--{position}", vs.url());
        let set = wrap_include(Some(&url), text(&vs.meta.version), &i.node, &supplements);
        let options = ValidationOptions { use_client: false, ..self.options.copy() };
        let coding = Coding::new(Some(system), None, Some(code));
        let r = self.tx().validate_coding(&options, &coding, Some(&Arc::new(set)))?;
        match r.error_class {
            Some(ErrorClass::CodeSystemUnsupported) => {
                let reported = info.issues.iter().any(|i| {
                    i.is_tx("not-found") && i.text.as_ref().is_some_and(|t| t.contains(system))
                });
                if !reported {
                    let id = "UNKNOWN_CODESYSTEM";
                    let issue = Issue::new(Severity::Warning, "unknown", msg!(id, system));
                    crate::budget::push(&mut info.issues, issue.at(Some(path.to_string())).tx("not-found").id(id));
                    // The server does not know the system either, so take a listed code as it is.
                    if i.listed(code).is_some() {
                        return Ok(Some(true));
                    }
                }
                info.error = Some(ErrorClass::CodeSystemUnsupported);
                Ok(None)
            }
            Some(ErrorClass::Unknown | ErrorClass::ResourceUnsupported) => Ok(Some(false)),
            Some(ErrorClass::NoService) => Err(Failure::NoService(None)),
            _ => Ok(Some(r.is_ok())),
        }
    }

    /// Runs a check on a value set this one imports.
    fn with_import<T: Answer>(
        &mut self,
        reference: &Import,
        mut info: Option<&mut Info>,
        check: impl FnOnce(&mut Checker<'a>, Option<&mut Info>) -> Outcome<T>,
    ) -> Outcome<T> {
        crate::budget::look();
        let missing = || Failure::Other("Cannot invoke \"String.contains(java.lang.CharSequence)\" because \"value\" is null".into());
        let name = self.parameters.pin_value_set(reference.url.as_deref().ok_or_else(missing)?);
        let made = self.inner.remove(&name);
        let vs = match &made {
            Some(inner) => inner.vs.clone(),
            None => self.tx().find_value_set(&name, rule_of(&reference.rule)?, self.vs.as_deref())?,
        };
        let shared = self.shared.clone();
        shared.asked.set(shared.asked.get() + 1);
        let key = vs.as_ref().filter(|_| shared.asked.get() > WAYS_LIKE_JAVA).map(|vs| {
            let id = vs.identity();
            (id.0, id.1.map(str::to_string))
        });
        if let Some(kept) = key.as_ref().and_then(|key| shared.answers.borrow().get(key).copied()) {
            if let Some(inner) = made {
                self.inner.insert(name, inner);
            }
            return Ok(T::again(kept));
        }
        let mut inner = match made {
            Some(inner) => inner,
            None => {
                if let (None, Some(info)) = (&vs, &mut info) {
                    let id = "Unable_to_resolve_value_Set_";
                    let issue = Issue::new(Severity::Error, "not-found", msg!(id, &name));
                    crate::budget::push(&mut info.issues, issue.tx("not-found").id(id));
                }
                let mut inner = Checker::new(
                    self.tx(),
                    &self.options,
                    vs,
                    self.containers,
                    self.process.contexts.clone(),
                    true,
                    self.throw_to_server,
                )?;
                inner.shared = shared.clone();
                inner
            }
        };
        let result = check(&mut inner, info);
        if let (Some(key), Ok(answer)) = (key, &result) {
            if let Some(kept) = answer.keep() {
                shared.answers.borrow_mut().insert(key, kept);
            }
        }
        self.inner.insert(name, inner);
        result
    }

    // ---- filters

    fn passes(&self, cs: &CodeSystem, place: &str, f: &Filter, code: &str) -> Outcome<bool> {
        let Some(value) = &f.value else {
            f.has_op_for("toCode").map_err(Failure::Other)?;
            let id = "UNABLE_TO_HANDLE_SYSTEM_FILTER_WITH_NO_VALUE";
            let text = msg!(id, cs.url(), f.shown_property(), stated(&f.op));
            return Err(refuse("invalid", Some("vs-invalid"), Some(place.into()), id, text));
        };
        let own = || -> Outcome<bool> {
            Ok(property_value(cs, code, &f.property)?.and_then(Value::text) == Some(value))
        };
        match (&*f.property, &*f.op) {
            ("concept", "is-a") => Ok(self.is_under(cs, value, code, false)),
            // JAVA-BUG(ancestors-of-a-code): there is no case for `generalizes`.
            ("concept", "is-not-a") => Ok(!self.is_under(cs, value, code, false)),
            ("concept", "descendent-of") => Ok(self.is_under(cs, value, code, true)),
            ("concept", "child-of") => Ok(self.is_child(cs, value, code)),
            // JAVA-BUG(filter-on-the-code-itself): Java looks for a property with the name `concept` or `code`. Right
            // would be to compare the code.
            ("concept" | "code", "=") => own(),
            ("concept" | "code", "in") => Ok(is_in_list(cs, value, code)),
            ("concept" | "code", "not-in") => Ok(!is_in_list(cs, value, code)),
            ("concept", _) => {
                f.has_op_for("ordinal").map_err(Failure::Other)?;
                let id = "Unable_to_handle_system__concept_filter_with_op__";
                Err(Failure::Other(msg!(id, cs.url(), op_name(&f.op))))
            }
            ("code", "regex") => matches_safely(code, value),
            _ => filter_property(cs, f, value, code, self.tx().context().time_zone),
        }
    }

    fn is_under(&self, cs: &CodeSystem, root: &str, code: &str, exclude_root: bool) -> bool {
        if !exclude_root && code == root {
            return true;
        }
        let Some(root) = self.find_for_filter(cs, root) else { return false };
        let matches = |c: &Concept| same_code(cs, c, code);
        if matches(&cs.concepts[root]) {
            return !exclude_root;
        }
        let mut seen = HashSet::from([root]);
        let mut queue: Vec<usize> = cs.children(root).collect();
        while let Some(i) = queue.pop() {
            if seen.insert(i) {
                let c = &cs.concepts[i];
                if matches(c) || self.process.alternates.include(c, code) {
                    return true;
                }
                queue.extend(cs.children(i));
            }
        }
        false
    }

    fn is_child(&self, cs: &CodeSystem, parent: &str, code: &str) -> bool {
        self.find_for_filter(cs, parent).is_some_and(|p| {
            cs.children(p).any(|i| {
                let c = &cs.concepts[i];
                same_code(cs, c, code) || self.process.alternates.include(c, code)
            })
        })
    }

    /// The concept a filter names, by its code or an alternate code that was asked for.
    fn find_for_filter(&self, cs: &CodeSystem, code: &str) -> Option<usize> {
        let ignore_case = cs.find_any_case(code);
        let exact = cs.find(code);
        let by_code = [exact, ignore_case].into_iter().flatten().min();
        let alternate = cs.find_or_alternate(code);
        let alternate = alternate.filter(|i| self.process.alternates.include(&cs.concepts[*i], code));
        [by_code, alternate].into_iter().flatten().min()
    }
}

// ---- filters on properties

/// Java prints the name of its enumeration constant here, not the code.
pub fn op_name(op: &str) -> String {
    match op {
        "=" => "EQUAL".into(),
        "is-a" => "ISA".into(),
        "is-not-a" => "ISNOTA".into(),
        "descendent-of" => "DESCENDENTOF".into(),
        "" => "null".into(),
        op => op.replace('-', "").to_uppercase(),
    }
}

fn is_in_list(cs: &CodeSystem, list: &str, code: &str) -> bool {
    java::split(list, ',').into_iter().any(|v| cs.own_form(v.java_trim()) == code)
}

/// Whether a value matches a regular expression, with `timeout` for one that takes too long.
fn matches_or(value: &str, expression: &str, timeout: impl Fn() -> String) -> Outcome<bool> {
    java::regex_matches(value, expression).map_err(|e| match e {
        regex::Error::Timeout => Failure::Other(timeout()),
        other => Failure::Other(other.to_string()),
    })
}

fn matches_safely(value: &str, expression: &str) -> Outcome<bool> {
    matches_or(value, expression, || msg!("REGEX_MATCH_TIMED_OUT", expression))
}

/// As above, with the message Java has for filters on properties.
pub fn matches_expression(value: &str, expression: &str) -> Outcome<bool> {
    matches_or(value, expression, || too_long(expression))
}

pub fn too_long(expression: &str) -> String {
    format!("The regex filter '{expression}' took too long to evaluate")
}

/// Whether `[system]#[code]` or `[system]|[version]#[code]` names a coding.
pub fn coding_text(c: &Coding, like: &str) -> String {
    let part = |s: &Option<String>| s.clone().unwrap_or_else(|| "null".into());
    if like.contains('|') {
        format!("{}|{}#{}", part(&c.system), part(&c.version), part(&c.code))
    } else {
        format!("{}#{}", part(&c.system), part(&c.code))
    }
}

/// The value of a property that has a meaning whether or not the code system declares it.
pub fn known_property(cs: &CodeSystem, c: &Concept, name: &str, zone: TimeZone) -> Result<Option<String>, Failure> {
    Ok(match name {
        "notSelectable" => cs.not_selectable_property(c).map_err(Failure::Other)?.and_then(|v| v.text().map(str::to_string)),
        "status" => cs.status(c, zone).map_err(Failure::Other)?,
        "inactive" => Some(cs.is_inactive(c).map_err(Failure::Other)?.to_string()),
        "deprecated" => Some(cs.is_deprecated(c, false, zone).map_err(Failure::Other)?.to_string()),
        _ => None,
    })
}

pub fn is_known_property(cs: &CodeSystem, name: &str) -> Result<bool, Failure> {
    let is_known = matches!(name, "notSelectable" | "status" | "inactive" | "deprecated");
    Ok(is_known && !cs.redefines(name).map_err(Failure::Other)?)
}

/// Whether a filter on such a property selects a concept with this value; `None` if the operator
/// is not supported.
pub fn selects(op: &str, wanted: &str, value: Option<&str>) -> Outcome<Option<bool>> {
    let listed = |v: &str| java::split(wanted, ',').into_iter().any(|w| w.java_trim() == v);
    Ok(Some(match op {
        "=" => value == Some(wanted),
        "in" => value.is_some_and(listed),
        "not-in" => !value.is_some_and(listed),
        "exists" => exists(wanted, value.is_some()),
        "regex" => match value {
            Some(v) => matches_expression(v, wanted)?,
            None => false,
        },
        _ => return Ok(None),
    }))
}

pub fn exists(wanted: &str, has_value: bool) -> bool {
    match wanted {
        "true" => has_value,
        "false" => !has_value,
        _ => false,
    }
}

/// The value a concept has for a property. Java does not expect that there is no such concept.
fn property_value<'c>(cs: &'c CodeSystem, code: &str, name: &str) -> Outcome<Option<&'c Value>> {
    if cs.find(code).is_none() {
        let call = "org.hl7.fhir.model.core.CodeSystem$ConceptDefinitionComponent.getPropertyList()";
        let text = format!("Cannot invoke \"{call}\" because \"concept\" is null");
        return Err(Failure::Other(text));
    }
    cs.property_value(code, name).map_err(Failure::Other)
}

fn filter_property(cs: &CodeSystem, f: &Filter, wanted: &str, code: &str, zone: TimeZone) -> Outcome<bool> {
    let bad_op = || {
        let id = "UNABLE_TO_HANDLE_SYSTEM__PROPERTY_FILTER_WITH_OP__";
        Failure::Other(msg!(id, cs.url(), op_name(&f.op)))
    };
    if is_known_property(cs, &f.property)? {
        let concept = cs.find(code).map(|i| &cs.concepts[i]);
        let value = concept.map_or(Ok(None), |c| known_property(cs, c, &f.property, zone))?;
        let selected = selects(&f.op, wanted, value.as_deref())?.ok_or_else(bad_op)?;
        return Ok(concept.is_some() && selected);
    }
    f.has_property().map_err(Failure::Other)?;
    if !cs.defines_property(&f.property).map_err(Failure::Other)? && !cs.redefines(&f.property).map_err(Failure::Other)? {
        f.has_op_for("toCode").map_err(Failure::Other)?;
        let id = "Unable_to_handle_system__filter_with_property__";
        return Err(Failure::Other(msg!(id, cs.url(), &f.property, stated(&f.op))));
    }
    f.has_op_for("ordinal").map_err(Failure::Other)?;
    if !matches!(&*f.op, "=" | "exists" | "regex" | "in" | "not-in") {
        return Err(bad_op());
    }
    // JAVA-BUG(filter-with-several-values): only the first value of the property counts. Right would be to look at all
    // of them.
    let value = property_value(cs, code, &f.property)?;
    let coding = value.and_then(Value::coding);
    let text = value.and_then(Value::text);
    let listed = |t: &str| java::split(wanted, ',').into_iter().any(|w| w.java_trim() == t);
    Ok(match (&*f.op, coding) {
        ("=", Some(c)) => coding_text(&c, wanted) == wanted,
        ("=", None) => text == Some(wanted),
        ("exists", _) => exists(wanted, value.is_some()),
        ("regex", Some(c)) => matches_expression(&coding_text(&c, wanted), wanted)?,
        ("regex", None) => match text {
            Some(t) => matches_safely(t, wanted)?,
            None => false,
        },
        ("in", _) => text.is_some_and(listed),
        _ => !text.is_some_and(listed),
    })
}

// ---- helpers

fn algorithm_of(cs: &Option<Arc<CodeSystem>>) -> VersionAlgorithm {
    cs.as_ref().map_or(VersionAlgorithm::Unknown, |c| c.version_algorithm)
}

/// Whether a version says the same as `criteria`, and more.
fn is_more_detailed(
    algorithm: VersionAlgorithm,
    criteria: Option<&str>,
    candidate: Option<&str>,
) -> Outcome<bool> {
    let (Some(criteria), Some(candidate)) = (criteria, candidate) else { return Ok(false) };
    let algorithm = match algorithm {
        VersionAlgorithm::Unknown => VersionAlgorithm::guess(candidate),
        a => a,
    };
    if algorithm == VersionAlgorithm::SemVer {
        return Ok(version::is_semver_with_wildcards(criteria)
            && version::is_semver(candidate)
            && semver_matches(criteria, candidate)?);
    }
    Ok(candidate.starts_with(criteria))
}

/// Java compares versions here only if they are semantic, and fails if they are not.
fn is_this_or_later(criteria: &str, candidate: &str) -> Outcome<bool> {
    let (criteria, candidate) = (version::fix_special(criteria), version::fix_special(candidate));
    if !version::is_semver_with_wildcards(criteria) {
        // Java's text: VersionUtilities, with its quote.
        return Err(Failure::Other(format!("Invalid criteria version: '{criteria}\"")));
    }
    if !version::is_semver(candidate) {
        // Java's text: VersionUtilities, with its quote.
        return Err(Failure::Other(format!("Invalid candidate version: '{candidate}'")));
    }
    Ok(java::is_this_or_later(criteria, candidate))
}

/// Whether the request states the version of the code system that is used.
fn version_stated(
    algorithm: VersionAlgorithm,
    used: Option<&str>,
    of_set: Option<&str>,
    of_coding: Option<&str>,
) -> bool {
    let present = |v: Option<&'_ str>| v.is_some_and(|v| !v.is_empty());
    present(of_set)
        || (present(of_coding)
            && used.is_some()
            && (of_coding == used
                || is_more_detailed(algorithm, of_coding, used).unwrap_or(false)))
}

fn check_version_needed(issues: &mut Vec<Issue>, path: &str, code: &Coding, cs: &CodeSystem) {
    if cs.version_needed && text(&code.version).is_none_or(str::is_empty) {
        let id = "CODESYSTEM_VERSION_NEEDED";
        let issue = Issue::new(Severity::Warning, "business-rule", msg!(id, cs.url()));
        crate::budget::push(issues, issue.at(at_version_or(path, "version")).tx("invalid-data").id(id));
    }
}

fn same_code(cs: &CodeSystem, c: &Concept, code: &str) -> bool {
    c.code.as_deref().is_some_and(|own| {
        own == code || (!cs.is_case_sensitive() && java::eq_ignore_case(own, code))
    })
}

fn has_code(cs: &CodeSystem, code: &str, alternates: &AlternateCodes) -> Outcome<bool> {
    if cs.any_uri {
        return Ok(is_absolute_url(code));
    }
    let (found, call) = match cs.is_case_sensitive() {
        false => (cs.find_any_case(code), "equalsIgnoreCase(String)"),
        true => {
            let alternate = cs.find_or_alternate(code).filter(|i| alternates.include(&cs.concepts[*i], code));
            ([cs.find(code), alternate].into_iter().flatten().min(), "equals(Object)")
        }
    };
    // Java goes through the concepts in order, and fails at one without a code.
    if cs.without_code().is_some_and(|w| found.is_none_or(|f| w < f)) {
        return Err(concept_without_code(call));
    }
    Ok(found.is_some())
}

pub(super) fn concept_without_code(call: &str) -> Failure {
    let source = "org.hl7.fhir.model.core.CodeSystem$ConceptDefinitionComponent.getCode()";
    Failure::Other(format!("Cannot invoke \"String.{call}\" because the return value of \"{source}\" is null"))
}

fn has_display(c: &Concept, display: Option<&str>) -> bool {
    let Some(d) = display else { return true };
    text(&c.display) == Some(d) || c.designations.iter().any(|x| text(&x.value) == Some(d))
}

/// Whether the concept has a display of its own, or a designation that serves as one.
fn has_any_display(c: &Concept) -> bool {
    c.display.is_some()
        || c.display_is_blank
        || c.designations.iter().any(|d| match &d.usage {
            None => true,
            Some(u) => {
                u.is("http://terminology.hl7.org/CodeSystem/designation-usage", "display")
                    || u.is(
                        "http://terminology.hl7.org/CodeSystem/hl7TermMaintInfra",
                        "preferredForLanguage",
                    )
                    || u.is("http://snomed.info/sct", "900000000000548007")
            }
        })
}

fn find_contains<'c>(list: &'c [Contains], system: &str, code: &str) -> Option<&'c Contains> {
    list.iter().find_map(|c| {
        if c.is(system, code) { Some(c) } else { find_contains(&c.contains, system, code) }
    })
}

fn listed_in<'v>(vs: &'v ValueSet, code: &Coding) -> Option<&'v crate::terminology::model::ListedConcept> {
    let (system, code) = (text(&code.system)?, text(&code.code)?);
    vs.includes().iter().filter(|i| i.is_for(system)).find_map(|i| i.listed(code))
}

fn systems_with(list: &[Contains], code: &str, found: &mut Inferred) -> Outcome<()> {
    for c in list {
        let Some(own) = &c.code else {
            // JAVA-BUG(group-without-a-code-in-an-expansion): groups that have no code are not expected, and the code
            // is then refused. Right would be to look inside them.
            let call = "org.hl7.fhir.model.core.ValueSet$ValueSetExpansionContainsComponent.getCode()";
            return Err(Failure::Other(format!(
                "Cannot invoke \"String.equals(Object)\" because the return value of \"{call}\" is null"
            )));
        };
        let entry = (c.system.clone().unwrap_or_else(|| "null".into()), c.version.clone());
        if own == code && !found.contains(&entry) {
            found.push(entry);
        }
        systems_with(&c.contains, code, found)?;
    }
    Ok(())
}

/// Java compares the code of an entry that has none.
fn entry_without_code(call: &str) -> Failure {
    let source = "the return value of \"org.hl7.fhir.model.core.ValueSet$ConceptReferenceComponent.getCode()\"";
    Failure::Other(format!("Cannot invoke \"String.{call}\" because {source} is null"))
}

fn bare(c: &Coding) -> Coding {
    Coding::new(text(&c.system), text(&c.version), text(&c.code))
}

fn versioned_system(c: &Coding) -> String {
    crate::terminology::model::versioned(text(&c.system).unwrap_or("null"), text(&c.version))
}

/// How a coding is named when it is not in the value set.
fn describe(c: &Coding) -> String {
    let system = c.system.as_ref().map(|_| versioned_system(c)).unwrap_or_default();
    let display = c.display.as_ref().map(|d| format!(" ('{d}')")).unwrap_or_default();
    format!("'{system}#{}{display}'", text(&c.code).unwrap_or("null"))
}

fn no_system_id(c: &Coding) -> &'static str {
    if c.code.is_some() {
        "Coding_has_no_system__cannot_validate"
    } else {
        "Coding_has_no_system_or_code__cannot_validate"
    }
}

fn no_system(path: &str, code: &Coding) -> ValidationResult {
    let id = no_system_id(code);
    let mut r = ValidationResult { severity: Some(Severity::Warning), ..Default::default() };
    r.add_message(Some(msg!(id)));
    // JAVA-BUG(coding-checked-twice): as in the check of a concept: the second time the issue is left out.
    if !code.reported {
        let issue = Issue::new(Severity::Warning, "invalid", msg!(id));
        crate::budget::push(&mut r.issues, issue.at(Some(path.to_string())).tx("invalid-data").id(id));
    }
    r
}

fn no_code_provided(path: &str, system: &str, version: Option<&str>) -> ValidationResult {
    let id = if version.is_some() { "NO_CODE_PROVIDED_VERSION" } else { "NO_CODE_PROVIDED" };
    let text = msg!(id, system, version);
    let issue = Issue::new(Severity::Warning, "invalid", text.clone());
    let issues = vec![issue.at(Some(path.to_string())).tx("invalid-data").id(id)];
    ValidationResult::from_issues(Some(Severity::Warning), Some(text), issues)
}

fn unknown_code(path: &str, code: &str, cs: &CodeSystem) -> ValidationResult {
    let fragment = cs.content == Some(Content::Fragment);
    let id = match (fragment, cs.shown_version()) {
        (true, Some(_)) => "UNKNOWN_CODE_IN_FRAGMENT",
        (true, None) => "UNKNOWN_CODE_IN_FRAGMENT_NO_VERSION",
        (false, Some(_)) => "Unknown_Code_in_Version",
        (false, None) => "Unknown_Code_in",
    };
    let text = match cs.shown_version() {
        Some(v) => msg!(id, code, cs.url(), v),
        None => msg!(id, code, cs.url()),
    };
    let severity = if fragment { Severity::Warning } else { Severity::Error };
    let issue = Issue::new(severity, "code-invalid", text).at(at(path, "code"));
    let issue = Issue { not_in_message: fragment, ..issue.tx("invalid-code").id(id) };
    let mut r = ValidationResult::from_issues(Some(severity), None, vec![issue]);
    if fragment {
        r.version = cs.version().map(str::to_string);
    }
    r
}

fn not_active(path: &str, code: &str) -> Issue {
    let id = "STATUS_CODE_WARNING_CODE";
    let issue = Issue::new(Severity::Error, "business-rule", msg!(id, "not active", code));
    issue.at(at(path, "code")).tx("code-rule").id(id)
}

fn incomplete_message(system: &str, cs: &CodeSystem) -> String {
    let version = cs.shown_version().map(|v| format!(" (v{v})")).unwrap_or_default();
    let why = match cs.content {
        Some(Content::Example) => "only has example content".to_string(),
        Some(Content::Fragment) => "is only a fragment".into(),
        Some(Content::NotPresent) => "doesn't include any codes".into(),
        Some(Content::Supplement) => {
            format!(" is for a supplement to {}", cs.supplements.as_deref().filter(|s| !s.is_empty()).unwrap_or("null"))
        }
        _ => String::new(),
    };
    format!(
        "Resolved system {system}{version}, but the definition {why}, so the code has not been validated"
    )
}

/// The texts of codings that could not even be looked at, which belong in the message.
fn invalid_data_message(issues: &[Issue]) -> Option<String> {
    let relevant = issues.iter().filter(|i| i.severity == Severity::Warning && i.is_tx("invalid-data"));
    let texts: Vec<&str> = relevant.map(Issue::text).collect();
    (!texts.is_empty()).then(|| texts.join("; "))
}

/// The texts that explain an outcome: errors and warnings, or if there are none, the rest.
fn summary(issues: &[Issue]) -> Vec<String> {
    let texts = |f: fn(&Issue) -> bool| -> Vec<String> {
        issues.iter().filter(|i| f(i)).map(|i| i.text().to_string()).collect()
    };
    let serious = texts(|i| i.severity != Severity::Information);
    if serious.is_empty() { texts(|i| !i.is_tx("this-code-not-in-vs")) } else { serious }
}

/// Adds issues to a result, or to the list it shares, and the texts of all its errors to its
/// message.
fn add_with_messages(r: &mut ValidationResult, shared: Option<&mut Vec<Issue>>, more: Vec<Issue>) {
    for i in more.iter().filter(|i| i.message_id.as_deref() == Some("VALUESET_INVALID_FOR_VALIDATION")) {
        r.add_message(i.text.clone());
    }
    match shared {
        Some(issues) => {
            crate::budget::extend(issues, more);
            r.mine_issues(issues);
        }
        None => {
            crate::budget::extend(&mut r.issues, more);
            r.mine_own_issues();
        }
    }
}

/// An otherwise valid code fails if there are errors, and takes its message from some warnings.
fn apply_issues(r: &mut ValidationResult, issues: &[Issue]) {
    let errors = issues.iter().filter(|i| i.severity == Severity::Error);
    let errors: Vec<&str> = errors.map(Issue::text).collect();
    if !errors.is_empty() {
        r.severity = Some(Severity::Error);
        r.set_message(Some(errors.join("; ")));
        return;
    }
    let notable = issues.iter().filter(|i| {
        matches!(i.message_id.as_deref(), Some("INACTIVE_CONCEPT_FOUND" | "CODESYSTEM_VERSION_NEEDED"))
    });
    let notable: Vec<&Issue> = notable.collect();
    if notable.is_empty() {
        return;
    }
    let texts: Vec<&str> = notable.iter().map(|i| i.text()).collect();
    r.set_message(Some(texts.join("; ")));
    let warning = notable.iter().any(|i| i.severity == Severity::Warning);
    let severity = if warning { Severity::Warning } else { Severity::Information };
    if r.severity.is_none_or(|s| s > severity) {
        r.severity = Some(severity);
    }
}

fn refuse_stored(id: &'static str, label: &str, args: Vec<String>) -> Failure {
    let mut all: Vec<i18n::Arg> = vec![label.into()];
    all.extend(args.into_iter().map(i18n::Arg::from));
    refuse("not-supported", Some("vs-invalid"), None, id, i18n::format(id, &all))
}

/// Java fails when it treats an unknown answer about a second import as a yes or no.
fn unboxed() -> Failure {
    // Java's text: ValueSetValidator, the signature in the text of the null pointer.
    let import = "org.hl7.fhir.standalone.terminology.validation.ValueSetValidator.inImport(String, String, String, org.hl7.fhir.model.core.Element, String, String, String, String, org.hl7.fhir.standalone.terminology.validation.ValidationProcessInfo)";
    Failure::Other(format!(
        "Cannot invoke \"java.lang.Boolean.booleanValue()\" because the return value of \"{import}\" is null"
    ))
}
