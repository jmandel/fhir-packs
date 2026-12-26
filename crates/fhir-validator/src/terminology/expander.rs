//! Expands value sets from the code systems at hand (Java's `ValueSetExpander`). Includes from code
//! systems that only a server has are expanded there one by one.

use crate::characters::JavaText;
use crate::fhirpath::regex;
use crate::json::Node;
use crate::message::Severity;
use crate::terminology::checker::{
    coding_text, exists, is_known_property, known_property, matches_expression, op_name, selects,
    too_long,
};
use crate::terminology::failure::{rule_of, Failure};
use crate::terminology::java::{self, is_absolute_url};
use crate::terminology::model::{
    stated,
    count_contains, extension, extension_text, extension_value, make_extension, object, remove, set,
    set_list, string, url, Canonical, CodeSystem, Compose, Concept, ConceptProperty, Contains,
    Content, Designation, Expansion, Filter, Import, Include, PropertyDefinition, Use, Value,
    ValueSet,
};
use crate::terminology::options::{languages_match, Languages};
use crate::terminology::parameters::{Parameter, Parameters};
use crate::terminology::process::{
    fail_with_issue, present_versions, refuse, status_note, Process,
};
use crate::terminology::result::{ErrorClass, ExpansionOutcome, Issue};
use crate::terminology::service::{is_server_side, Terminology, TerminologyError};
use crate::terminology::stored;
use crate::timezone::TimeZone;
use crate::{i18n, msg};
use std::cell::RefCell;
use std::cmp::Ordering;
use std::collections::hash_map::DefaultHasher;
use std::collections::{HashMap, HashSet};
use std::hash::{Hash, Hasher};
use std::rc::Rc;
use std::sync::Arc;

/// Without a count or an offset, an expansion with more codes than this is refused.
const MAX_SIZE: usize = 1000;
/// Deep enough to mean all descendants.
const ALL: usize = usize::MAX;

/// Deeper than this, an expansion has its codes one after the other. Java's stack is full before that.
const DEEPEST: usize = 10_000;

type Outcome<T> = Result<T, Failure>;

const EXTENSION: &str = "http://hl7.org/fhir/StructureDefinition/";

/// The codes selected so far, for the value set or for one filter of an include.
struct Selection {
    codes: Vec<usize>,
    roots: Vec<usize>,
    keys: HashSet<String>,
    root_keys: HashSet<String>,
    excluded: HashSet<String>,
    excluded_systems: HashSet<String>,
    can_be_hierarchy: bool,
}

impl Selection {
    fn new() -> Selection {
        Selection {
            codes: Vec::new(),
            roots: Vec::new(),
            keys: HashSet::new(),
            root_keys: HashSet::new(),
            excluded: HashSet::new(),
            excluded_systems: HashSet::new(),
            can_be_hierarchy: true,
        }
    }
}

/// The value set itself is the first selection.
const MAIN: usize = 0;

struct Entry {
    code: Contains,
    children: Vec<usize>,
}

/// A code about to be added, with what is known about it.
#[derive(Clone, Copy)]
struct Candidate<'c> {
    system: Option<&'c str>,
    version: Option<&'c str>,
    code: &'c str,
    /// The concept has no code. Java shows it as `null`.
    lacks_code: bool,
    display: Option<&'c str>,
    display_language: Option<&'c str>,
    parent: Option<usize>,
    designations: Option<&'c [Designation]>,
    is_abstract: bool,
    inactive: bool,
    deprecated: bool,
    /// Copied from another expansion, so what that does not say is not known.
    copied: bool,
    status: Option<&'c str>,
    /// Properties of the concept, and the code system that defines them.
    properties: &'c [ConceptProperty],
    cs: Option<&'c CodeSystem>,
    /// Properties from another expansion, and its definitions of them.
    copied_properties: &'c [ConceptProperty],
    definitions: &'c [PropertyDefinition],
    /// Extensions of the concept in its code system, and in the value set.
    extensions: &'c [Node],
    listed_extensions: &'c [Node],
}

/// Which concepts of a code system to take.
#[derive(Clone, Copy)]
enum Pick<'f> {
    All,
    NotListed(&'f str),
    Known(&'f Filter),
    Property(&'f Filter, &'f str),
    Expression(&'f str),
}

/// Who the codes are for: where they go, and what limits them.
#[derive(Clone, Copy)]
struct Scope<'s> {
    selection: usize,
    imports: &'s [Arc<ValueSet>],
    /// Selections of the other filters of the include, which must have the code too.
    others: Option<&'s [usize]>,
    no_inactive: bool,
    /// Leave out this concept and its descendants.
    except: Option<&'s str>,
}

/// A `designation` parameter: a language, or the use of a designation.
struct Wanted {
    system: Option<String>,
    code: String,
}

impl Wanted {
    fn is_language(&self, language: Option<&str>) -> bool {
        self.system.as_deref().is_none_or(|s| s == "urn:ietf:bcp:47")
            && language == Some(&self.code)
    }

    fn is_use(&self, u: &Use) -> bool {
        let system = self.system.as_deref();
        system.is_none_or(|s| u.system() == Some(s)) && u.code() == Some(&self.code)
    }
}

pub struct Expander<'a> {
    process: Process<'a>,
    is_original: bool,
    errors: Vec<String>,
    entries: Vec<Entry>,
    selections: Vec<Selection>,
    expansion: Expansion,
    /// The parameters of the expansion again, to find them by what they say: it has those of all that it imports.
    said: HashMap<u64, Vec<Arc<(String, Value)>>>,
    /// What the value sets that are imported gave, for all expanders of one request.
    imported: Rc<RefCell<HashMap<(usize, Option<String>), Vec<Imported>>>>,
    focus: Canonical,
    offset: Option<i64>,
    count: Option<i64>,
    no_content: bool,
    /// Codes a server counted but did not send.
    extra_count: i64,
    incomplete_systems: Vec<String>,
    no_total: bool,
    /// Versions of the code systems used, by URL.
    used_versions: Option<HashMap<String, String>>,
    ignore_versions: bool,
    ignore_versions_set: bool,
    exclude_systems_by_code: bool,
    include_abstract: bool,
    report_versions: bool,
    languages: Option<Languages>,
    designations: Vec<Wanted>,
    sources: Vec<String>,
}

fn text(s: &Option<String>) -> Option<&str> {
    s.as_deref()
}

/// The expansion of an imported value set.
#[derive(Clone)]
struct Imported {
    /// Keeps the identity from being given to another.
    #[allow(dead_code)]
    of: Arc<ValueSet>,
    parameters: Parameters,
    outcome: ExpansionOutcome,
    errors: Vec<String>,
    sources: Vec<String>,
    report_versions: bool,
}

/// With so many different parameters a value set can be imported in one expansion. They differ where the value sets on the
/// way add their own, and there can be more ways than anyone can go.
const MOST_VARIANTS: usize = 1000;

/// The same for a parameter with the same value.
fn mark_of(name: &str, value: &Value) -> u64 {
    let mut hasher = DefaultHasher::new();
    (name, &value.kind, value.text()).hash(&mut hasher);
    hasher.finish()
}

impl<'a> Expander<'a> {
    /// The time zone of dates that state none.
    fn zone(&self) -> TimeZone {
        self.process.tx.context().time_zone
    }

    pub fn new(tx: &'a Terminology, contexts: Vec<Arc<str>>) -> Expander<'a> {
        Expander {
            is_original: contexts.is_empty(),
            process: Process::new(tx, contexts),
            errors: Vec::new(),
            entries: Vec::new(),
            selections: vec![Selection::new()],
            expansion: Expansion::default(),
            said: HashMap::new(),
            imported: Rc::default(),
            focus: Canonical::default(),
            offset: None,
            count: None,
            no_content: false,
            extra_count: 0,
            incomplete_systems: Vec::new(),
            no_total: false,
            used_versions: None,
            ignore_versions: false,
            ignore_versions_set: false,
            exclude_systems_by_code: false,
            include_abstract: true,
            report_versions: false,
            languages: None,
            designations: Vec::new(),
            sources: Vec::new(),
        }
    }

    /// Where the codes came from.
    pub fn source(&self) -> String {
        if self.sources.is_empty() {
            return "internal".into();
        }
        let mut sources = self.sources.clone();
        sources.sort();
        sources.join(", ")
    }

    pub fn expand(
        &mut self,
        vs: &Arc<ValueSet>,
        parameters: &Parameters,
    ) -> Result<ExpansionOutcome, TerminologyError> {
        match self.expand_nested(vs, parameters) {
            Ok(outcome) => Ok(outcome),
            Err(Failure::Abort(e)) => Err(e),
            Err(other) => Err(TerminologyError::Fatal(other.message().unwrap_or("null").to_string())),
        }
    }

    /// Only a refusal in an imported value set, or something Java does not catch, is an error.
    fn expand_nested(&mut self, vs: &Arc<ValueSet>, parameters: &Parameters) -> Outcome<ExpansionOutcome> {
        self.errors.clear();
        let result = self.process.see_context(vs).and_then(|_| self.expand_all(vs, parameters));
        let failure = match result {
            Ok(outcome) => return Ok(outcome),
            Err(f) => f,
        };
        let errors = self.errors.clone();
        let message = failure.message().unwrap_or("null").to_string();
        let failed = |class, from_server| ExpansionOutcome::failed(message.clone(), class, errors, from_server);
        let outcome = match failure {
            Failure::Abort(_) => return Err(failure),
            Failure::NoService(_) => failed(ErrorClass::NoService, false),
            Failure::Provider(_) => failed(ErrorClass::InternalError, false),
            Failure::Refused { class, message_id, code, .. } => {
                if !self.is_original {
                    return Err(failure);
                }
                ExpansionOutcome { message_id, code: Some(code), ..failed(class, false) }
            }
            Failure::TooCostly(_) => ExpansionOutcome {
                message_id: Some("VALUESET_TOO_COSTLY"),
                code: Some("too-costly"),
                ..failed(ErrorClass::TooCostly, false)
            },
            Failure::UnknownValueSet(_) => failed(ErrorClass::ValueSetUnknown, false),
            Failure::Checker { mut issues, .. } => {
                self.process.add_misnamed_supplement_issues(&mut issues);
                ExpansionOutcome { issues: Some(issues), ..failed(ErrorClass::Unknown, false) }
            }
            Failure::Service(_, Some(outcome)) => return Ok(*outcome),
            Failure::Service(_, None) => failed(ErrorClass::Unknown, true),
            Failure::Other(_) => failed(ErrorClass::Unknown, false),
        };
        // Java shares the list of errors with the outcome, which adds its own.
        self.errors = outcome.all_errors.clone();
        Ok(outcome)
    }

    fn fail(&mut self, message: String) -> Failure {
        self.errors.push(message.clone());
        Failure::Other(message)
    }

    fn fail_service(&mut self, message: String, outcome: Option<ExpansionOutcome>) -> Failure {
        self.errors.push(message.clone());
        Failure::Service(message, outcome.map(Box::new))
    }

    fn expand_all(&mut self, vs: &Arc<ValueSet>, given: &Parameters) -> Outcome<ExpansionOutcome> {
        let tx = self.process.tx;
        self.process.alternates.see(given, Some(vs)).map_err(Failure::Other)?;
        let use_stored = self.process.uses_stored_expansion(vs, tx.is_offline());
        self.process.check_value_set(vs, use_stored)?;
        self.focus = vs.meta.clone();
        self.note_status(&vs.meta)?;
        let parameters = with_own_parameters(vs, given);
        for p in parameters.iter() {
            self.see_parameter(p)?;
        }
        let parameters = with_own_properties(vs, parameters);
        for s in &vs.supplements {
            self.process.needs_supplement(&s.url);
        }
        if let (None, Some(l)) = (&self.languages, &vs.meta.language) {
            self.languages = Some(Languages::new(l, true));
        }
        if use_stored {
            if let Some(stored::Problem(id, args)) =
                stored::problem(&self.process, vs, &parameters, false, true)?
            {
                let mut all: Vec<i18n::Arg> = vec![stored::label(vs).into()];
                all.extend(args.into_iter().map(i18n::Arg::from));
                let text = i18n::format(id, &all);
                return Err(refuse("not-supported", Some("vs-invalid"), None, id, text));
            }
            self.take_stored(vs, &parameters);
        } else if let Some(compose) = &vs.compose {
            self.take_compose(vs, compose, &parameters)?;
        }

        let paged = self.offset.unwrap_or(0) + self.count.unwrap_or(0) != 0;
        let main = &self.selections[MAIN];
        let count = self.count.unwrap_or(0);
        if main.codes.len() > MAX_SIZE && !paged {
            let (name, size) = (self.focus.versioned_url(), main.codes.len().to_string());
            let limit = MAX_SIZE.to_string();
            let message = if self.no_total {
                msg!("VALUESET_TOO_COSTLY", name, format!(">{limit}"))
            } else {
                msg!("VALUESET_TOO_COSTLY_COUNT", name, limit, size)
            };
            self.errors.push(message.clone());
            return Err(Failure::TooCostly(message));
        }
        let mut contains: Vec<Contains> = if main.can_be_hierarchy && (count == 0 || count > main.codes.len() as i64) {
            main.roots.iter().map(|i| self.build(*i)).collect()
        } else {
            let abstract_ok = |c: &&Contains| self.include_abstract || !c.is_abstract;
            let codes = main.codes.iter().map(|i| &self.entries[*i].code).filter(abstract_ok);
            let offset = self.offset.unwrap_or(0).max(0) as usize;
            let limit = if count == 0 { ALL } else { count as usize };
            codes.skip(offset).take(limit).cloned().collect()
        };
        if self.no_content {
            contains.clear();
        }
        let mut used = HashSet::new();
        properties_used(&contains, &mut used);
        self.expansion.properties.retain(|p| p.code.as_ref().is_some_and(|c| used.contains(c)));
        if !self.report_versions {
            strip_versions(&mut contains);
        }
        self.expansion.contains = contains;
        self.expansion.offset = self.offset;
        if !self.no_total {
            self.expansion.total = Some(self.selections[MAIN].codes.len() as i64 + self.extra_count);
        }

        let missing = self.process.missing_supplements();
        if !missing.is_empty() {
            let id = "VALUESET_SUPPLEMENT_MISSING";
            let text = i18n::format_plural(missing.len(), id, &[missing.join(", ").into()]);
            let issue = Issue::new(Severity::Error, "business-rule", text.clone()).tx("not-found");
            let mut issues = vec![issue.id(id)];
            self.process.add_misnamed_supplement_issues(&mut issues);
            let class = ErrorClass::BusinessRule;
            let outcome = ExpansionOutcome::failed(text, class, self.errors.clone(), false);
            self.errors = outcome.all_errors.clone();
            return Ok(ExpansionOutcome { issues: Some(issues), ..outcome });
        }
        let value_set = Some(Arc::new(self.result(vs, &parameters)));
        Ok(ExpansionOutcome { value_set, ..Default::default() })
    }

    /// The value set with its expansion.
    fn result(&mut self, vs: &ValueSet, parameters: &Parameters) -> ValueSet {
        let mut n = (*vs.node).clone();
        for name in ["id", "expansion"] {
            remove(&mut n, name);
        }
        let issues = self.process.misnamed_supplement_issues();
        if !issues.is_empty() {
            let mut contained = n.list("contained").to_vec();
            let taken = |id: &str| contained.iter().any(|c| c.str_at("id") == Some(id));
            let id = (1..).map(|i| format!("oo{i}")).find(|id| !taken(id)).expect("some are free");
            let mut outcome = crate::terminology::result::outcome_node(&issues);
            set(&mut outcome, "id", string(&id));
            contained.push(outcome);
            set_list(&mut n, "contained", contained);
            let reference = object([("reference", string(format!("#{id}")))]);
            let value = Value::new("Reference", reference);
            self.expansion.extensions.push(make_extension(url::EXPANSION_ISSUE, &value));
        }
        if !parameters.is_true("includeDefinition") {
            let details = [
                "compose", "extension", "publisher", "description", "purpose", "contact",
                "copyright", "text",
            ];
            for name in details {
                remove(&mut n, name);
            }
        }
        // Who imports it takes the codes, and has no use for the JSON.
        if self.is_original {
            set(&mut n, "expansion", self.expansion.to_node());
        }
        let mut result = ValueSet::from_node(Arc::new(n), None);
        // As built, with all that JSON leaves out.
        result.expansion = Some(self.expansion.clone());
        result
    }

    fn build(&self, i: usize) -> Contains {
        let e = &self.entries[i];
        Contains { contains: e.children.iter().map(|c| self.build(*c)).collect(), ..e.code.clone() }
    }

    // ---- parameters

    fn has_parameter(&self, name: &str, value: &Value) -> bool {
        self.said.get(&mark_of(name, value)).is_some_and(|same| same.iter().any(|p| p.0 == name && p.1 == *value))
    }

    fn echo(&mut self, name: &str, value: Value) {
        self.add_parameter(Arc::new((name.to_string(), value)));
    }

    fn add_parameter(&mut self, p: Arc<(String, Value)>) {
        self.said.entry(mark_of(&p.0, &p.1)).or_default().push(p.clone());
        self.expansion.parameters.push(p);
    }

    fn echo_once(&mut self, name: &str, value: Value) {
        if !self.has_parameter(name, &value) {
            self.echo(name, value);
        }
    }

    fn see_parameter(&mut self, p: &Parameter) -> Outcome<()> {
        let Some(value) = p.value() else { return Ok(()) };
        let Some(content) = value.text() else { return Ok(()) };
        let name = p.name.as_str();
        let single = matches!(
            name,
            "includeDesignations" | "excludeNested" | "excludeNotForUI" | "activeOnly" | "offset"
                | "count" | "filter" | "versionsMatch" | "displayLanguage"
        );
        if single {
            self.expansion.parameters.retain(|p| p.0 != name);
            self.said.values_mut().for_each(|same| same.retain(|p| p.0 != name));
        }
        match name {
            "default-valueset-version" => {
                let known = self.expansion.parameter(name).any(|v| v == content);
                if !known {
                    self.echo(name, Value::uri(content));
                }
            }
            "includeDesignations" | "excludeNested" | "excludeNotForUI" | "activeOnly" | "offset"
            | "count" => {
                let canonical = value.kind == "Canonical";
                self.echo(name, if canonical { Value::uri(content) } else { value.clone() });
            }
            "filter" => self.echo(name, Value::string(content)),
            "versionsMatch" => {
                self.ignore_versions = content == "true";
                self.ignore_versions_set = true;
                if self.ignore_versions {
                    self.echo(name, Value::boolean(true));
                }
            }
            "displayLanguage" => {
                let languages = Languages::new(content, true);
                self.echo(name, Value::code(&languages.to_parameter()));
                self.languages = Some(languages);
            }
            "designation" => {
                let parts = java::split(content, '|');
                let wanted = match parts.as_slice() {
                    [code] if !code.is_empty() => Wanted { system: None, code: code.to_string() },
                    [system, code] if is_absolute_url(system) && !code.is_empty() => {
                        Wanted { system: Some(system.to_string()), code: code.to_string() }
                    }
                    _ => {
                        let text = format!("Unable to understand designation parameter {content}");
                        return Err(Failure::NoService(Some(text)));
                    }
                };
                self.designations.push(wanted);
                self.echo(name, Value::string(content));
            }
            "useSupplement" => self.process.needs_supplement(content),
            _ => {}
        }
        let number = || content.parse::<i64>().unwrap_or(0);
        if name == "offset" && value.kind == "Integer" {
            self.offset = Some(number().max(0));
        }
        if name == "count" {
            self.count = Some(number().max(0));
            self.no_content = self.no_content || number() == 0;
        }
        Ok(())
    }

    /// Notes the status of a resource in the parameters of the expansion.
    fn note_status(&mut self, resource: &Canonical) -> Result<(), Failure> {
        let Some(status) = status_note(resource, Some(&self.focus))? else { return Ok(()) };
        let (name, url) = (format!("warning-{status}"), resource.versioned_url());
        if !self.expansion.parameter(&name).any(|v| v == url) {
            self.echo(&name, Value::uri(&url));
        }
        Ok(())
    }

    // ---- a stored expansion

    fn take_stored(&mut self, vs: &ValueSet, parameters: &Parameters) {
        let Some(e) = &vs.expansion else { return };
        self.report_versions = true;
        let own: Vec<String> = self.expansion.parameters.iter().map(|p| p.0.clone()).collect();
        for (name, value) in e.parameters.iter().map(|p| &**p) {
            let requested = matches!(&**name, "count" | "offset" | "filter") || own.contains(name);
            if !requested {
                self.echo(name, value.clone());
            }
            if let Some(s) = value.text().filter(|_| name == "used-supplement") {
                self.process.see_supplement(s);
                self.see_supplement(s);
            }
        }
        self.expansion.extensions.extend(e.extensions.iter().cloned());
        self.expansion.properties.extend(e.properties.iter().cloned());
        let nested = parameters.is_true("excludeNested") || self.offset.unwrap_or(0) != 0;
        self.selections[MAIN].can_be_hierarchy = !nested;
        self.include_abstract = !parameters.is_true("excludeNotForUI");
        self.add_stored(&e.contains, None, parameters);
    }

    fn add_stored(&mut self, list: &[Contains], parent: Option<usize>, parameters: &Parameters) {
        for c in list {
            let mut under = parent;
            let passes = c.has_code
                && !(parameters.is_true("activeOnly") && c.inactive)
                && !(parameters.is_true("excludeNotForUI") && c.is_abstract)
                && stored::stored_code_passes(parameters.text("filter"), c);
            if passes {
                let key = self.key(text(&c.system), text(&c.version), c.code.as_deref().unwrap_or("null"));
                if self.selections[MAIN].keys.contains(&key) {
                    self.selections[MAIN].can_be_hierarchy = false;
                } else {
                    let code = Contains { contains: Vec::new(), ..c.clone() };
                    under = Some(self.add_entry(MAIN, key, code, parent));
                }
            }
            self.add_stored(&c.contains, under, parameters);
        }
    }

    fn add_entry(&mut self, to: usize, key: String, code: Contains, parent: Option<usize>) -> usize {
        let i = self.entries.len();
        self.entries.push(Entry { code, children: Vec::new() });
        let selection = &mut self.selections[to];
        if selection.keys.insert(key.clone()) {
            selection.codes.push(i);
        } else {
            selection.can_be_hierarchy = false;
        }
        match parent.filter(|_| selection.can_be_hierarchy) {
            Some(p) => self.entries[p].children.push(i),
            None => {
                if selection.root_keys.insert(key) {
                    selection.roots.push(i);
                }
            }
        }
        i
    }

    // ---- the compose

    fn take_compose(&mut self, vs: &Arc<ValueSet>, compose: &Compose, parameters: &Parameters) -> Outcome<()> {
        // Versions are only given if the value set uses more than one of a system.
        let mut seen: HashMap<Option<&str>, Option<&str>> = HashMap::new();
        self.report_versions = compose.excludes.iter().chain(&compose.includes).any(|i| {
            let version = text(&i.version);
            *seen.entry(text(&i.system)).or_insert(version) != version
        });
        self.see_version_mismatch(compose)?;
        for (n, i) in compose.excludes.iter().enumerate() {
            // Java calls these includes too.
            self.exclude(vs, i, parameters, &format!("ValueSet.compose.include[{n}]"))?;
        }
        let main = &mut self.selections[MAIN];
        main.can_be_hierarchy = !parameters.is_true("excludeNested")
            && main.excluded.is_empty()
            && main.excluded_systems.is_empty()
            && self.offset.unwrap_or(0) == 0;
        self.include_abstract = !parameters.is_true("excludeNotForUI");
        let no_inactive = match compose.inactive {
            Some(i) => !i,
            None if compose.includes.is_empty() => false,
            None => parameters.flag("activeOnly").map_err(Failure::Other)?,
        };
        let mut includes: Vec<&Include> = compose.includes.iter().collect();
        java::sort_by(&mut includes, |a, b| {
            let same = a.system.is_some() && a.system == b.system;
            if same && a.has_version && b.has_version {
                java::compare_versions(text(&a.version), text(&b.version)).map(Ordering::reverse)
            } else {
                Ok(Ordering::Equal)
            }
        })
        .map_err(Failure::Other)?;
        for (n, i) in includes.into_iter().enumerate() {
            if n > 0 {
                self.selections[MAIN].can_be_hierarchy = false;
            }
            self.include(vs, i, parameters, no_inactive, &format!("ValueSet.compose.include[{n}]"))?;
        }
        Ok(())
    }

    /// If everything is from one system, and what is excluded is from other versions than what is
    /// included, codes are compared without their versions.
    fn see_version_mismatch(&mut self, compose: &Compose) -> Outcome<()> {
        let (Some(first), false) = (compose.includes.first(), compose.excludes.is_empty()) else { return Ok(()) };
        if self.ignore_versions {
            return Ok(());
        }
        let same = |i: &Include| i.system.is_some() && i.system == first.system && i.has_version;
        let mut excluded = compose.excludes.iter();
        if excluded.any(|e| e.has_version && e.version.is_none()) {
            // JAVA-BUG(null-pointer-as-message): a version that is only an id or extensions is asked for its text. Right would
            // be to take it for none.
            let call = "Cannot invoke \"String.equals(Object)\" because the return value of";
            let source = "org.hl7.fhir.model.core.ValueSet$ConceptSetComponent.getVersion()";
            return Err(Failure::Other(format!("{call} \"{source}\" is null")));
        }
        let overlap = compose.includes.iter().any(|i| {
            compose.excludes.iter().any(|e| e.has_version && e.version == i.version)
        });
        if compose.all().all(same) && !overlap {
            self.exclude_systems_by_code = true;
            if !self.ignore_versions_set {
                self.ignore_versions = true;
                self.echo("versionsMatch", Value::boolean(true));
            }
        }
        Ok(())
    }

    fn check_modifiers(&self, i: &Include, place: &str) -> Outcome<()> {
        let filters = i.node.list("filter").iter().enumerate();
        let filters = filters.map(|(n, f)| (f, format!("{place}.filter[{n}]")));
        for (n, place) in std::iter::once((&i.node, place.to_string())).chain(filters) {
            let mut urls: Vec<&str> = Vec::new();
            for m in n.list("modifierExtension") {
                let u = m.str_at("url").unwrap_or("null");
                if !urls.contains(&u) {
                    urls.push(u);
                }
            }
            if !urls.is_empty() {
                let id = "VALUESET_MODIFIER_EXTENSION_UNKNOWN";
                let text = msg!(id, self.focus.versioned_url(), &place, urls.join(", "));
                return Err(refuse("business-rule", Some("vs-invalid"), Some(place), id, text));
            }
        }
        Ok(())
    }

    fn include(
        &mut self,
        vs: &Arc<ValueSet>,
        i: &Include,
        parameters: &Parameters,
        no_inactive: bool,
        place: &str,
    ) -> Outcome<()> {
        let tx = self.process.tx;
        self.check_modifiers(i, place)?;
        let hierarchical = self.selections[MAIN].can_be_hierarchy;
        let mut imports = Vec::new();
        for r in &i.value_sets {
            imports.push(self.import(vs, r, parameters, no_inactive)?);
        }
        let scope = |imports| Scope { selection: MAIN, imports, others: None, no_inactive, except: None };
        let Some(system) = &i.system else {
            self.check_hollow_system(i, "String.hashCode()", "<local1>")?;
            let Some((base, rest)) = imports.split_first() else { return Ok(()) };
            self.note_status(&base.meta)?;
            self.process.check_value_set(base, true)?;
            if let Some(e) = &base.expansion {
                self.copy_codes(&scope(rest), base, e, &e.contains, None, parameters)?;
            }
            return Ok(());
        };
        if self.incomplete_systems.contains(&i.system_and_version()) {
            self.no_total = true;
        }
        self.process.note_misnamed_supplements(system)?;
        let version = self.choose_version(system, text(&i.version), parameters)?;
        let supplements = self.process.required_supplements.clone();
        let cs = tx.fetch_supplemented(system, rule_of(&i.rule)?, text(&version), &supplements, Some(vs))?;
        let cs = match cs {
            Some(cs) if cs.is_misnamed_supplement().map_err(Failure::Other)? => None,
            cs => cs,
        };
        if let Some(cs) = &cs {
            self.check_version(system, cs.version(), parameters)?;
        }
        if cs.is_none() && self.knows_it_is_offline() {
            return Err(self.unknown_system(system, text(&version)));
        }
        let Some(mut cs) = cs.filter(|cs| cs.is_usable() && !is_server_side(system)) else {
            return self.include_from_server(vs, i, system, parameters, hierarchical, &scope(&imports));
        };
        for s in cs.merged.clone() {
            self.see_supplement(&s.versioned_url());
        }
        cs = self.process.merge_required_supplements(cs);
        self.include_locally(vs, i, system, &cs, parameters, &scope(&imports), place)
    }

    /// A supplement that has been used is no longer required.
    fn see_supplement(&mut self, reference: &str) {
        let base = reference.split('|').next().unwrap_or(reference);
        for used in [reference, base] {
            let required = &mut self.process.required_supplements;
            if let Some(i) = required.iter().position(|r| r == used) {
                required.remove(i);
            }
        }
    }

    /// Whether it says that there is no server, and does not try to use one.
    fn knows_it_is_offline(&self) -> bool {
        // JAVA-BUG(offline-in-an-imported-value-set): only the first expander knows. Right would be that all do.
        self.is_original && self.process.tx.is_offline()
    }

    /// Java's fault for an include whose system is only an id or extensions. Java goes on as if it had one.
    fn check_hollow_system(&self, i: &Include, call: &str, name: &str) -> Outcome<()> {
        if !i.hollow_system {
            return Ok(());
        }
        if self.knows_it_is_offline() {
            return Err(self.unknown_system("null", None));
        }
        // JAVA-BUG(null-pointer-as-message): this message. Right would be to take such a system for none.
        Err(Failure::Other(format!("Cannot invoke \"{call}\" because \"{name}\" is null")))
    }

    fn unknown_system(&self, system: &str, version: Option<&str>) -> Failure {
        let (id, text) = match version {
            None => ("UNKNOWN_CODESYSTEM_EXP", msg!("UNKNOWN_CODESYSTEM_EXP", system)),
            Some(v) => {
                let known = match self.process.tx.code_system_versions(system) {
                    Ok(known) => known,
                    Err(e) => return Failure::Abort(e),
                };
                let known: Vec<_> = known.iter().filter(|c| !c.is_supplement()).collect();
                if known.is_empty() {
                    let id = "UNKNOWN_CODESYSTEM_VERSION_EXP_NONE";
                    (id, msg!(id, system, v))
                } else {
                    let versions: Vec<&str> = known.iter().filter_map(|c| c.version()).collect();
                    let id = "UNKNOWN_CODESYSTEM_VERSION_EXP";
                    (id, msg!(id, system, v, present_versions(&versions)))
                }
            }
        };
        fail_with_issue("not-found", Some("not-found"), None, id, text, ErrorClass::Processing)
    }

    fn choose_version(
        &mut self,
        system: &str,
        version: Option<&str>,
        parameters: &Parameters,
    ) -> Outcome<Option<String>> {
        let mut result = version.map(str::to_string);
        for (name, id) in [
            ("force-system-version", "SYSTEM_VERSION_MULTIPLE_OVERRIDE"),
            ("system-version", "SYSTEM_VERSION_MULTIPLE_DEFAULT"),
        ] {
            if name == "system-version" && result.as_ref().is_some_and(|r| !r.is_empty()) {
                break;
            }
            let mut versions = parameters.versions(name, system);
            let Some(first) = versions.next() else { continue };
            if let Some(other) = versions.find(|v| *v != first) {
                let text = msg!(id, system, first, other);
                let class = ErrorClass::Processing;
                return Err(fail_with_issue("exception", Some("version-error"), None, id, text, class));
            }
            result = Some(first.to_string());
            let rule = format!("{system}|{first}");
            if !self.expansion.parameter(name).any(|v| v == rule) {
                self.echo(name, Value::uri(&rule));
            }
        }
        Ok(result)
    }

    fn check_version(
        &mut self,
        system: &str,
        version: Option<&str>,
        parameters: &Parameters,
    ) -> Outcome<()> {
        let name = "check-system-version";
        let mut version = version.map(str::to_string);
        for wanted in parameters.versions(name, system) {
            let Some(v) = version.as_deref().filter(|v| !v.is_empty()) else {
                version = Some(wanted.to_string());
                let rule = format!("{system}|{wanted}");
                if !self.expansion.parameter(name).any(|v| v == rule) {
                    self.echo(name, Value::uri(&rule));
                }
                continue;
            };
            if !self.process.version_matches(system, Some(v), wanted)? {
                let id = "VALUESET_VERSION_CHECK";
                let text = msg!(id, system, v, wanted);
                let class = ErrorClass::Processing;
                return Err(fail_with_issue("exception", Some("version-error"), None, id, text, class));
            }
        }
        Ok(())
    }

    // ---- imports

    /// Expands an imported value set.
    fn import(
        &mut self,
        vs: &Arc<ValueSet>,
        reference: &Import,
        parameters: &Parameters,
        no_inactive: bool,
    ) -> Outcome<Arc<ValueSet>> {
        let imported = self.find_import(vs, reference, parameters, "")?;
        self.note_status(&imported.meta)?;
        let mut own = parameters.clone();
        own.0.retain(|p| !matches!(&*p.name, "offset" | "count"));
        if no_inactive {
            own.add("activeOnly", Value::boolean(true));
        }
        let outcome = self.expand_import(&imported, own)?;
        let name = imported.url();
        if let Some(error) = &outcome.error {
            self.add_errors(&outcome.all_errors);
            let issues = outcome.issues.clone().unwrap_or_default();
            if issues.iter().any(|i| stored::is_refusal(i.message_id.as_deref())) {
                let class = Some(ErrorClass::InternalError);
                return Err(Failure::Checker { message: error.clone(), issues, class, warning: false });
            }
            let text = msg!("VS_EXP_IMPORT_ERROR", name, error);
            self.errors.push(text.clone());
            return Err(if outcome.error_class == Some(ErrorClass::ValueSetUnknown) {
                Failure::UnknownValueSet(text)
            } else {
                Failure::Other(text)
            });
        }
        let Some(result) = outcome.value_set else {
            return Err(self.fail(msg!("VS_EXP_IMPORT_FAIL", name)));
        };
        self.note_import(&imported);
        let none = Expansion::default();
        let e = result.expansion.as_ref().unwrap_or(&none);
        for x in e.extensions.iter().filter(|x| stored::is_too_costly(x)) {
            let is_flag = extension_value(x).is_some_and(|v| v.kind == "Boolean");
            let x = if is_flag {
                let value = Value::new("Canonical", string(reference.url.as_deref().unwrap_or_default()));
                make_extension(url::TOO_COSTLY, &value)
            } else {
                x.clone()
            };
            self.expansion.extensions.push(x);
        }
        if e.total.is_none() {
            self.no_total = true;
        }
        for p in &e.parameters {
            if !self.has_parameter(&p.0, &p.1) {
                self.add_parameter(p.clone());
            }
        }
        if vs.unions_imports() {
            self.copy_plainly(&e.contains);
        }
        // Several value sets are being combined, so the result has no hierarchy.
        self.selections[MAIN].can_be_hierarchy = false;
        Ok(result)
    }

    /// Expands a value set for this one, once for all that import it.
    fn expand_import(&mut self, vs: &Arc<ValueSet>, parameters: Parameters) -> Outcome<ExpansionOutcome> {
        crate::budget::look();
        let id = vs.identity();
        let key = (id.0, id.1.map(str::to_string));
        let known = |all: &HashMap<_, Vec<Imported>>| all.get(&key)?.iter().find(|i| i.parameters == parameters).cloned();
        let known = known(&self.imported.borrow());
        let done = match known {
            Some(done) => done,
            None => {
                let mut inner = Expander::new(self.process.tx, self.process.contexts.clone());
                inner.is_original = false;
                inner.imported = self.imported.clone();
                let outcome = inner.expand_nested(vs, &parameters);
                let Expander { errors, sources, report_versions, .. } = inner;
                // Java's expanders share one list of errors, which each of them clears first.
                self.errors = errors.clone();
                let outcome = outcome?;
                let done = Imported { of: vs.clone(), parameters, outcome, errors, sources, report_versions };
                if done.outcome.value_set.is_some() {
                    // One that fails, also for a circle, ends the whole expansion.
                    let mut all = self.imported.borrow_mut();
                    let same = all.entry(key).or_default();
                    if same.len() >= MOST_VARIANTS {
                        let url = vs.versioned_url();
                        // Own text: Java goes through all of them.
                        return Err(Failure::Other(format!("{url} is imported with too many different parameters")));
                    }
                    same.push(done.clone());
                }
                done
            }
        };
        self.errors = done.errors;
        self.report_versions = self.report_versions || done.report_versions;
        self.add_sources(&done.sources);
        Ok(done.outcome)
    }

    fn import_to_exclude(
        &mut self,
        vs: &Arc<ValueSet>,
        reference: &Import,
        parameters: &Parameters,
    ) -> Outcome<Arc<ValueSet>> {
        let imported = self.find_import(vs, reference, parameters, "_X")?;
        self.note_status(&imported.meta)?;
        let outcome = self.expand_import(&imported, parameters.clone())?;
        let name = imported.url();
        if let Some(error) = &outcome.error {
            self.add_errors(&outcome.all_errors);
            return Err(self.fail(msg!("VS_EXP_IMPORT_ERROR_X", name, error)));
        }
        let Some(result) = outcome.value_set else {
            return Err(self.fail(msg!("VS_EXP_IMPORT_FAIL_X", name)));
        };
        self.note_import(&imported);
        let extensions = result.expansion.as_ref().map_or(&[][..], |e| &e.extensions);
        if extensions.iter().any(stored::is_too_costly) {
            // Java has no message for this.
            return Err(self.fail("null".into()));
        }
        Ok(result)
    }

    /// `suffix` distinguishes the messages about exclusions.
    fn find_import(
        &mut self,
        vs: &Arc<ValueSet>,
        reference: &Import,
        parameters: &Parameters,
        suffix: &str,
    ) -> Outcome<Arc<ValueSet>> {
        let tx = self.process.tx;
        let Some(url) = &reference.url else {
            return Err(self.fail(msg!(&format!("VS_EXP_IMPORT_NULL{suffix}"))));
        };
        let full = parameters.pin_value_set(url);
        if let Some(found) = tx.find_value_set(&full, rule_of(&reference.rule)?, Some(vs))? {
            return Ok(found);
        }
        let version = full.strip_prefix(url).and_then(|r| r.strip_prefix('|'));
        let is_system = tx.fetch_plain_code_system(&full, rule_of(&reference.rule)?, None, Some(vs)).is_some();
        let kind = if is_system { "CS" } else { "UNK" };
        let pinned = if version.is_some() { "_PINNED" } else { "" };
        let text = msg!(&format!("VS_EXP_IMPORT_{kind}{pinned}{suffix}"), url, version);
        self.errors.push(text.clone());
        Err(if suffix.is_empty() { Failure::UnknownValueSet(text) } else { Failure::Other(text) })
    }

    fn note_import(&mut self, vs: &ValueSet) {
        if vs.container.is_none() {
            self.echo_once("used-valueset", Value::uri(&vs.versioned_url()));
        }
    }

    fn add_errors(&mut self, errors: &[String]) {
        for e in errors {
            if !self.errors.contains(e) {
                self.errors.push(e.clone());
            }
        }
    }

    fn add_sources(&mut self, sources: &[String]) {
        for s in sources {
            if !self.sources.contains(s) {
                self.sources.push(s.clone());
            }
        }
    }

    /// Adds the codes of an imported value set as they are.
    fn copy_plainly(&mut self, list: &[Contains]) {
        for c in list {
            let key = self.key(text(&c.system), None, c.code.as_deref().unwrap_or("null"));
            let main = &self.selections[MAIN];
            if !main.keys.contains(&key) && !main.excluded.contains(&key) {
                let i = self.entries.len();
                let code = Contains {
                    version: None,
                    has_code: c.code.is_some(),
                    hollow_code: None,
                    denied: [!c.is_abstract, !c.inactive],
                    properties: Vec::new(),
                    extensions: Vec::new(),
                    contains: Vec::new(),
                    ..c.clone()
                };
                self.entries.push(Entry { code, children: Vec::new() });
                self.selections[MAIN].codes.push(i);
                self.selections[MAIN].keys.insert(key);
            }
            self.copy_plainly(&c.contains);
        }
    }

    /// Adds the codes of an imported value set that pass this include's other conditions.
    fn copy_codes(
        &mut self,
        scope: &Scope,
        source: &ValueSet,
        expansion: &Expansion,
        list: &[Contains],
        parent: Option<usize>,
        parameters: &Parameters,
    ) -> Outcome<()> {
        let language = text(&source.meta.language).or_else(|| expansion.parameter("displayLanguage").next());
        for c in list {
            let status = copied_status(expansion, c);
            let definition = definition_property(extension_text(&c.extensions, url::CONCEPT_DEFINITION));
            let system = text(&c.system);
            let version = c.version.clone().or_else(|| self.used_version(system?));
            let added = self.add(scope, parameters, Candidate {
                version: text(&version),
                display_language: language,
                parent,
                designations: (!c.designations.is_empty()).then_some(&c.designations),
                status: status.as_deref(),
                properties: &definition,
                definitions: &expansion.properties,
                ..copied(c)
            })?;
            self.copy_codes(scope, source, expansion, &c.contains, added, parameters)?;
        }
        Ok(())
    }

    /// An expansion only gives versions if they differ, but lists what it used. Java looks that up
    /// when it first needs a version, and never again.
    fn used_version(&mut self, system: &str) -> Option<String> {
        let expansion = &self.expansion;
        let versions = self.used_versions.get_or_insert_with(|| {
            let used = expansion.parameter("used-codesystem").filter_map(|u| u.split_once('|'));
            used.map(|(s, v)| (s.to_string(), v.to_string())).collect()
        });
        versions.get(system).cloned()
    }

    // ---- includes that only a server can expand

    #[allow(clippy::too_many_arguments)]
    fn include_from_server(
        &mut self,
        vs: &ValueSet,
        i: &Include,
        system: &str,
        parameters: &Parameters,
        hierarchical: bool,
        scope: &Scope,
    ) -> Outcome<()> {
        if system == "http://hl7.org/fhir/color-rgb" {
            let text = "There are 16777216 colors, so the full list of colors is not displayed";
            return Err(Failure::Provider(text.into()));
        }
        let outcome = self.process.tx.expand_include(i, hierarchical, scope.no_inactive)?;
        if let Some(e) = &outcome.error {
            let message = format!("Unable to expand imported value set: {e}");
            return Err(self.fail_service(message, Some(outcome)));
        }
        let Some(result) = &outcome.value_set else {
            let call = "org.hl7.fhir.model.core.ValueSet.hasUserData(String)";
            return Err(Failure::Other(format!("Cannot invoke \"{call}\" because \"vs\" is null")));
        };
        self.add_sources(outcome.source.as_slice());
        if result.meta.url.is_some() {
            self.echo_once("used-valueset", Value::uri(&result.versioned_url()));
        }
        let e = result.expansion.clone().unwrap_or_default();
        match e.total {
            Some(t) => {
                self.extra_count += t - count_contains(&e.contains) as i64;
                self.incomplete_systems.push(i.system_and_version());
            }
            None => self.no_total = true,
        }
        for (name, value) in e.parameters.iter().map(|p| &**p) {
            // The rest are only what was asked for.
            if name.starts_with("used-") || name.starts_with("warning-") || name == "version" {
                self.echo_once(name, value.clone());
            }
        }
        for x in &e.extensions {
            let url = x.str_at("url").unwrap_or_default();
            let known = extension(&self.expansion.extensions, url).is_some();
            if matches!(url, url::TOO_COSTLY | url::UNCLOSED) && !known {
                self.expansion.extensions.push(x.clone());
            }
        }
        let language = text(&result.meta.language).or_else(|| e.parameter("displayLanguage").next());
        let definitions = vs.expansion.as_ref().map_or(&[][..], |e| &e.properties);
        for c in &e.contains {
            self.add_from_server(scope, &e, c, None, language, definitions, parameters)?;
        }
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    fn add_from_server(
        &mut self,
        scope: &Scope,
        expansion: &Expansion,
        c: &Contains,
        parent: Option<usize>,
        language: Option<&str>,
        definitions: &[PropertyDefinition],
        parameters: &Parameters,
    ) -> Outcome<()> {
        let status = copied_status(expansion, c);
        let definition = definition_property(extension_text(&c.extensions, url::CONCEPT_DEFINITION));
        let used = || {
            let prefix = format!("{}|", c.system.as_deref()?);
            let mut used = expansion.parameter("used-codesystem").filter_map(|u| u.strip_prefix(&prefix));
            used.next().filter(|_| used.next().is_none()).map(str::to_string)
        };
        let version = c.version.clone().or_else(used);
        let alternates: Vec<String> =
            self.process.alternates.of(&c.properties).map(str::to_string).collect();
        let mut first = None;
        let own = c.code.clone().unwrap_or_else(|| "null".into());
        for code in std::iter::once(&own).chain(&alternates) {
            let added = self.add(scope, parameters, Candidate {
                code,
                version: text(&version),
                display_language: language,
                parent,
                designations: Some(&c.designations),
                status: status.as_deref(),
                properties: &definition,
                definitions,
                ..copied(c)
            })?;
            first = first.or(added);
        }
        for child in &c.contains {
            self.add_from_server(scope, expansion, child, first, language, definitions, parameters)?;
        }
        Ok(())
    }

    // ---- includes from a code system at hand

    #[allow(clippy::too_many_arguments)]
    fn include_locally(
        &mut self,
        vs: &Arc<ValueSet>,
        i: &Include,
        system: &str,
        cs: &CodeSystem,
        parameters: &Parameters,
        scope: &Scope,
        place: &str,
    ) -> Outcome<()> {
        self.note_status(&cs.meta)?;
        self.process.check_code_system(cs)?;
        self.echo_once("used-codesystem", Value::uri(&cs.versioned_url()));
        for s in &cs.merged {
            self.echo_once("used-supplement", Value::uri(&s.versioned_url()));
        }
        if self.selections[MAIN].excluded_systems.contains(cs.url()) {
            return Ok(());
        }
        let concepts = i.concepts_to_expand();
        if concepts.is_empty() && i.filters.is_empty() {
            self.add_trees(scope, cs, system, cs.roots(), Pick::All, ALL, parameters)?;
            if cs.content == Some(Content::Fragment) {
                self.note_fragment(cs);
            }
            if cs.has_reserved_spaces() {
                self.note_unclosed(format!(
                    "The code system '{}' reserves code spaces for users to define their own codes, \
                     and those codes are not in the expansion",
                    cs.url()
                ));
            }
        }
        if !concepts.is_empty() {
            self.selections[MAIN].can_be_hierarchy = false;
        }
        for c in concepts.iter() {
            let mut code = c.code.as_str();
            let mut found = cs.find_listed(code).map_err(Failure::Other)?;
            // Java goes through the concepts in order, and fails at such a one.
            if cs.blank_code().is_some_and(|b| found.is_none_or(|f| b < f)) {
                return Err(super::checker::concept_without_code("equals(Object)"));
            }
            if found.is_none() {
                cs.check_case()?;
                found = cs.find_any_case(code);
                if let Some(own) = found.and_then(|f| cs.concepts[f].code.as_deref()) {
                    code = own;
                }
            }
            let reserved = if found.is_none() { cs.reserved_concept(code) } else { None };
            let Some(concept) = found.map(|f| &cs.concepts[f]).or(reserved.as_ref()) else {
                if cs.content == Some(Content::Fragment) {
                    self.note_fragment(cs);
                    continue;
                }
                let id = "VALUESET_EXPANSION_INCLUDE_UNKNOWN_CODE_ERROR";
                return Err(unknown_code(id, msg!(id, c.shown_code(), cs.versioned_url())));
            };
            let is_abstract = cs.is_abstract(concept).map_err(Failure::Other)?;
            if is_abstract && !self.include_abstract {
                continue;
            }
            let mut designations = with_language(cs, &concept.designations);
            designations.extend(c.designations.iter().cloned());
            for d in &mut designations {
                d.additional.clear();
            }
            let language = if c.display.is_some() { &vs.meta.language } else { &cs.meta.language };
            let status = cs.status(concept, self.zone()).map_err(Failure::Other)?;
            let properties = concept_properties(concept);
            self.add(scope, parameters, Candidate {
                system: Some(system),
                version: cs.version(),
                code,
                display: text(&c.display).or(text(&concept.display)),
                display_language: text(language),
                designations: Some(&designations),
                is_abstract,
                inactive: cs.is_inactive(concept).map_err(Failure::Other)?,
                status: status.as_deref(),
                properties: &properties,
                cs: Some(cs),
                extensions: &concept.extensions,
                listed_extensions: &c.extensions,
                ..Candidate::default()
            })?;
        }
        if let [first, rest @ ..] = i.filters.as_slice() {
            if !rest.is_empty() {
                self.selections[MAIN].can_be_hierarchy = false;
            }
            if cs.content == Some(Content::Fragment) {
                self.note_fragment(cs);
            }
            let mut others = Vec::new();
            for (n, f) in rest.iter().enumerate() {
                let selection = self.selections.len();
                self.selections.push(Selection::new());
                others.push(selection);
                let place = format!("{place}.filter[{}]", n + 1);
                let own = Scope { selection, ..*scope };
                self.filter(&own, i, system, cs, f, false, parameters, &place)?;
            }
            let own = Scope { others: Some(&others), ..*scope };
            self.filter(&own, i, system, cs, first, false, parameters, &format!("{place}.filter[0]"))?;
        }
        Ok(())
    }

    fn note_fragment(&mut self, cs: &CodeSystem) {
        let url = cs.versioned_url();
        if self.expansion.parameter("used-fragment").any(|u| u == url) {
            return;
        }
        self.echo("used-fragment", Value::uri(&url));
        self.note_unclosed(format!(
            "This extension is based on a fragment of the code system {}",
            cs.url()
        ));
    }

    fn note_unclosed(&mut self, why: String) {
        if extension(&self.expansion.extensions, url::UNCLOSED).is_none() {
            let extensions = &mut self.expansion.extensions;
            extensions.push(make_extension(url::UNCLOSED, &Value::boolean(true)));
            extensions.push(make_extension(url::UNCLOSED_REASON, &Value::string(&why)));
        }
    }

    /// Adds or excludes the codes a filter selects.
    #[allow(clippy::too_many_arguments)]
    fn filter(
        &mut self,
        scope: &Scope,
        i: &Include,
        system: &str,
        cs: &CodeSystem,
        f: &Filter,
        exclude: bool,
        parameters: &Parameters,
        place: &str,
    ) -> Outcome<()> {
        let Some(value) = &f.value else {
            f.has_op_for("toCode").map_err(Failure::Other)?;
            let id = "UNABLE_TO_HANDLE_SYSTEM_FILTER_WITH_NO_VALUE";
            let text = msg!(id, cs.url(), f.shown_property(), stated(&f.op));
            return Err(refuse("invalid", Some("vs-invalid"), Some(place.into()), id, text));
        };
        let (property, op) = (&*f.property, &*f.op);
        let is_code = matches!(property, "concept" | "code");
        // The code may be written in another case than the code system has it.
        let named = |v: &str| match cs.find(v) {
            None => cs.check_case().map(|_| cs.find_any_case(v)),
            found => Ok(found),
        };
        let mut starts: Vec<usize> = cs.roots().to_vec();
        let mut pick = Pick::All;
        let mut depth = ALL;
        let mut own = *scope;
        // Exclusions are by the version stated, except for a few kinds of filter.
        let mut version = i.version.as_deref();
        match (property, op) {
            (_, "is-a") if is_code => match named(value)? {
                Some(c) => starts = vec![c],
                None => return Err(self.unknown_filter_code(system, cs, f, value, exclude)),
            },
            ("concept", "is-not-a") => match named(value)? {
                Some(c) => own.except = cs.concepts[c].code.as_deref(),
                None => {
                    let message = format!("Code '{value}' not found in system '{system}'");
                    return Err(self.fail_service(message, None));
                }
            },
            ("concept", "descendent-of" | "child-of") => match named(value)? {
                Some(c) => {
                    starts = cs.children(c).collect();
                    depth = if op == "child-of" { 0 } else { ALL };
                }
                None => return Err(self.unknown_filter_code(system, cs, f, value, exclude)),
            },
            (_, "in") if is_code => {
                self.selections[MAIN].can_be_hierarchy = false;
                for v in java::split(value, ',') {
                    if let Some(c) = named(v.java_trim())? {
                        self.add_one(scope, i, system, cs, c, exclude, parameters)?;
                    }
                }
                return Ok(());
            }
            (_, "not-in") if is_code => {
                self.selections[MAIN].can_be_hierarchy = false;
                pick = Pick::NotListed(value);
            }
            ("display", "=") => {
                self.selections[MAIN].can_be_hierarchy = false;
                let c = named(value)?.filter(|c| {
                    let display = cs.concepts[*c].display.as_deref().unwrap_or("");
                    !display.is_blank() && !value.is_blank() && display.contains(&**value)
                });
                return match c {
                    Some(c) => self.add_one(scope, i, system, cs, c, exclude, parameters),
                    None => Ok(()),
                };
            }
            _ if is_known_property(cs, property)? => {
                pick = Pick::Known(f);
                version = cs.version();
            }
            _ if f.lacks_property => f.has_property().map_err(Failure::Other)?,
            _ if cs.defines_property(property).map_err(Failure::Other)? || cs.redefines(property).map_err(Failure::Other)? => {
                let definition = cs.property_definition(property).map_err(Failure::Other)?.and_then(|p| p.code.as_deref());
                pick = Pick::Property(f, definition.unwrap_or(property));
            }
            ("code", "regex") => {
                pick = Pick::Expression(value);
                version = cs.version();
            }
            _ => {
                let name = self.focus.versioned_url();
                return Err(self.fail(msg!("VS_EXP_FILTER_UNK", name, property, op_name(op))));
            }
        }
        match exclude {
            true => self.exclude_trees(&own, cs, system, version, &starts, pick, depth),
            false => self.add_trees(&own, cs, system, &starts, pick, depth, parameters),
        }
    }

    fn unknown_filter_code(
        &mut self,
        system: &str,
        cs: &CodeSystem,
        f: &Filter,
        value: &str,
        exclude: bool,
    ) -> Failure {
        if !exclude && cs.content == Some(Content::Complete) {
            let id = "VALUESET_EXPANSION_FILTER_UNKNOWN_CODE_ERROR";
            return unknown_code(id, msg!(id, &f.property, stated(&f.op), value, cs.versioned_url()));
        }
        self.fail_service(format!("Code '{value}' not found in system '{system}'"), None)
    }

    /// Adds or excludes a single concept.
    #[allow(clippy::too_many_arguments)]
    fn add_one(
        &mut self,
        scope: &Scope,
        i: &Include,
        system: &str,
        cs: &CodeSystem,
        position: usize,
        exclude: bool,
        parameters: &Parameters,
    ) -> Outcome<()> {
        let concept = &cs.concepts[position];
        let own = concept.code.clone().unwrap_or_default();
        if !self.passes_others(scope, cs, &own) {
            return Ok(());
        }
        let alternates: Vec<String> =
            self.process.alternates.of(&concept.properties).map(str::to_string).collect();
        for code in std::iter::once(&own).chain(&alternates) {
            if exclude {
                self.exclude_code(scope.selection, Some(system), text(&i.version), code);
                continue;
            }
            let version = text(&i.version);
            let candidate = Candidate { code, version, deprecated: false, ..Candidate::default() };
            self.add_concept(scope, cs, system, concept, candidate, parameters)?;
        }
        Ok(())
    }

    fn add_concept(
        &mut self,
        scope: &Scope,
        cs: &CodeSystem,
        system: &str,
        concept: &Concept,
        candidate: Candidate,
        parameters: &Parameters,
    ) -> Outcome<Option<usize>> {
        let designations = with_language(cs, &concept.designations);
        let properties = concept_properties(concept);
        let status = cs.status(concept, self.zone()).map_err(Failure::Other)?;
        self.add(scope, parameters, Candidate {
            system: Some(system),
            display: text(&concept.display),
            display_language: text(&cs.meta.language),
            designations: Some(&designations),
            is_abstract: cs.is_abstract(concept).map_err(Failure::Other)?,
            inactive: cs.is_inactive(concept).map_err(Failure::Other)?,
            status: status.as_deref(),
            properties: &properties,
            cs: Some(cs),
            extensions: &concept.extensions,
            ..candidate
        })
    }

    /// Adds concepts and their descendants, as far as they are picked. Whoever writes a code system says what the parents
    /// of a concept are, so they can be many, in a circle or very deep: a concept is only seen again while that can still
    /// change something, and nothing here calls itself.
    #[allow(clippy::too_many_arguments)]
    fn add_trees(
        &mut self,
        scope: &Scope,
        cs: &CodeSystem,
        system: &str,
        starts: &[usize],
        pick: Pick,
        depth: usize,
        parameters: &Parameters,
    ) -> Outcome<()> {
        let mut times_seen = vec![0u8; cs.concepts.len()];
        let mut left: Vec<(usize, Option<usize>, usize)> = starts.iter().rev().map(|c| (*c, None, 0)).collect();
        while let Some((position, parent, level)) = left.pop() {
            crate::budget::look();
            // The second time, the first code that is there already ends the hierarchy. If there is none, all is as before.
            match times_seen[position] {
                0 => {}
                1 if self.selections[scope.selection].can_be_hierarchy => {}
                _ => continue,
            }
            times_seen[position] += 1;
            if level > DEEPEST {
                self.selections[scope.selection].can_be_hierarchy = false;
            }
            let concept = &cs.concepts[position];
            let own = concept.code.as_deref().unwrap_or("null");
            if scope.except == Some(own) {
                continue;
            }
            cs.check_concept(concept, self.zone()).map_err(Failure::Other)?;
            let mut first = None;
            let wanted = (self.include_abstract || !cs.is_abstract(concept).map_err(Failure::Other)?)
                && self.picks(cs, concept, pick)?
                && self.passes_others(scope, cs, own);
            if wanted {
                let alternates: Vec<String> = self.process.alternates.of(&concept.properties).map(str::to_string).collect();
                let deprecated = cs.is_deprecated(concept, false, self.zone()).map_err(Failure::Other)?;
                for (n, code) in std::iter::once(own).chain(alternates.iter().map(|a| &**a)).enumerate() {
                    let version = cs.version();
                    let lacks_code = n == 0 && concept.code.is_none();
                    let candidate = Candidate { code, lacks_code, version, parent, deprecated, ..Candidate::default() };
                    let added = self.add_concept(scope, cs, system, concept, candidate, parameters)?;
                    first = first.or(added);
                }
            }
            if level < depth {
                let at = left.len();
                left.extend(cs.children(position).map(|child| (child, first, level + 1)));
                left[at..].reverse();
            }
        }
        Ok(())
    }

    fn picks(&mut self, cs: &CodeSystem, c: &Concept, pick: Pick) -> Outcome<bool> {
        let code = c.code.as_deref().unwrap_or("null");
        let unsupported = |op: &str| format!("not supported yet: {op}");
        match pick {
            Pick::All => Ok(true),
            Pick::NotListed(list) => cs.check_case().map(|_| !java::split(list, ',').into_iter().any(|v| {
                v.java_trim() == code || (!cs.is_case_sensitive() && java::eq_ignore_case(v.java_trim(), code))
            })),
            Pick::Known(f) => {
                let value = known_property(cs, c, &f.property, self.zone())?;
                let wanted = f.value.as_deref().unwrap_or("");
                match selects(&f.op, wanted, value.as_deref())? {
                    Some(s) => Ok(s),
                    None => {
                        f.has_op_for("toCode").map_err(Failure::Other)?;
                        Err(self.fail(unsupported(&f.op)))
                    }
                }
            }
            Pick::Property(f, name) => {
                let wanted = f.value.as_deref().unwrap_or("");
                let values: Vec<&ConceptProperty> = c.properties.iter().filter(|p| p.is(name)).collect();
                if f.op == "exists" {
                    return Ok(exists(wanted, !values.is_empty()));
                }
                if values.is_empty() {
                    return Ok(f.op == "not-in");
                }
                // One matching value is enough, but none may be excluded.
                let mut matched = f.op == "not-in";
                for p in values {
                    if p.value.is_some() {
                        f.has_op_for("ordinal").map_err(Failure::Other)?;
                    }
                    let matches = self.matches(p, &f.op, wanted)?;
                    if f.op == "not-in" {
                        matched = matched && matches;
                    } else {
                        matched = matched || matches;
                    }
                }
                Ok(matched)
            }
            Pick::Expression(expression) => {
                java::regex_matches(code, expression).map_err(|e| match e {
                    regex::Error::Timeout => {
                        let why = too_long(expression);
                        self.fail_filter(format!("{why} against code '{code}'"))
                    }
                    e => self.fail(format!(
                        "Error evaluating the regex filter '{expression}' against code '{code}': {e}"
                    )),
                })
            }
        }
    }

    /// A filter that would take too long is refused.
    fn fail_filter(&mut self, message: String) -> Failure {
        self.errors.push(message.clone());
        Failure::Refused {
            message,
            class: ErrorClass::Unknown,
            issue_type: "unknown",
            message_id: None,
            code: "invalid-data",
            diagnostics: None,
        }
    }

    fn matches(&mut self, p: &ConceptProperty, op: &str, wanted: &str) -> Outcome<bool> {
        if p.value.is_none() {
            let source = "org.hl7.fhir.model.core.CodeSystem$ConceptPropertyComponent.getValue()";
            let null = format!("Cannot invoke \"org.hl7.fhir.model.core.DataType.fhirType()\" because the return value of \"{source}\" is null");
            return Err(Failure::Other(null));
        }
        let coding = p.value.as_ref().and_then(Value::coding);
        let names = |v: &str| match &coding {
            Some(c) => coding_text(c, v) == v,
            None => p.text() == Some(v.java_trim()),
        };
        let listed = || java::split(wanted, ',').into_iter().any(names);
        Ok(match op {
            "=" if coding.is_none() => p.text() == Some(wanted),
            "=" => names(wanted),
            "in" => listed(),
            "not-in" => !listed(),
            "regex" => match &coding {
                Some(c) => matches_expression(&coding_text(c, wanted), wanted)?,
                None => match java::regex_matches(p.text().unwrap_or("null"), wanted) {
                    Ok(m) => m,
                    Err(regex::Error::Timeout) => return Err(self.fail_filter(too_long(wanted))),
                    Err(e) => return Err(Failure::Other(e.to_string())),
                },
            },
            _ => return Err(self.fail(format!("not supported yet: {op}"))),
        })
    }

    /// Whether the other filters of an include select this code too.
    fn passes_others(&self, scope: &Scope, cs: &CodeSystem, code: &str) -> bool {
        let Some(others) = scope.others else { return true };
        let key = self.key(cs.meta.url.as_deref(), cs.version(), code);
        others.iter().all(|o| self.selections[*o].keys.contains(&key))
    }

    // ---- exclusions

    fn exclude(
        &mut self,
        vs: &Arc<ValueSet>,
        i: &Include,
        parameters: &Parameters,
        place: &str,
    ) -> Outcome<()> {
        let tx = self.process.tx;
        self.check_modifiers(i, place)?;
        let concepts = i.concepts_to_expand();
        let everything = concepts.is_empty() && i.filters.is_empty() && i.value_sets.is_empty();
        if let Some(s) = i.system.as_ref().filter(|_| everything && !self.exclude_systems_by_code) {
            self.selections[MAIN].excluded_systems.insert(s.clone());
            return Ok(());
        }
        if i.hollow_system && everything && !self.exclude_systems_by_code {
            return Ok(());
        }
        let mut imports = Vec::new();
        for r in &i.value_sets {
            imports.push(self.import_to_exclude(vs, r, parameters)?);
        }
        let Some(system) = &i.system else {
            self.check_hollow_system(i, "String.lastIndexOf(int)", "system")?;
            return self.exclude_import(&imports);
        };
        if self.incomplete_systems.contains(&i.system_and_version()) {
            self.no_total = true;
        }
        let version = text(&i.version);
        let cs = tx.fetch_supplemented(system, rule_of(&i.rule)?, version, &[], Some(vs))?;
        if let Some(cs) = &cs {
            self.process.check_code_system(cs)?;
        }
        if cs.is_none() && self.knows_it_is_offline() {
            return Err(self.unknown_system(system, None));
        }
        let Some(cs) = cs.filter(|cs| cs.is_usable() && !is_server_side(system)) else {
            let outcome = tx.expand_include(i, false, false)?;
            let Some(result) = &outcome.value_set else {
                let error = outcome.error.as_deref().unwrap_or("null");
                return Err(self.fail_service(format!("Error Expanding ValueSet: {error}"), None));
            };
            self.add_sources(outcome.source.as_slice());
            if let Some(e) = &result.expansion {
                for c in &e.contains {
                    self.exclude_imported(e, c);
                }
            }
            return Ok(());
        };
        self.echo_once("used-codesystem", Value::uri(&cs.versioned_url()));
        let scope =
            Scope { selection: MAIN, imports: &[], others: Some(&[]), no_inactive: false, except: None };
        if everything {
            self.exclude_trees(&scope, &cs, cs.url(), cs.version(), cs.roots(), Pick::All, ALL)?;
        } else if concepts.is_empty() && i.filters.is_empty() {
            self.exclude_import(&imports)?;
            imports.remove(0);
        }
        for c in concepts.iter() {
            if imports.is_empty() || self.imports_have(&imports, Some(system), version, &c.code)? {
                cs.check_case()?;
                let own = cs.own_form(&c.code).to_string();
                self.exclude_code(MAIN, Some(system), cs.version(), &own);
            }
        }
        if let [first, rest @ ..] = i.filters.as_slice() {
            if cs.content == Some(Content::Fragment) {
                self.note_fragment(&cs);
            }
            let mut others = Vec::new();
            for (n, f) in rest.iter().enumerate() {
                let selection = self.selections.len();
                self.selections.push(Selection::new());
                others.push(selection);
                let own = Scope { selection, others: None, ..scope };
                let place = format!("{place}.filter[{}]", n + 1);
                self.filter(&own, i, system, &cs, f, true, parameters, &place)?;
            }
            let own = Scope { imports: &imports, others: Some(&others), ..scope };
            self.filter(&own, i, system, &cs, first, true, parameters, &format!("{place}.filter[0]"))?;
        }
        Ok(())
    }

    /// Excludes the codes that are in the first imported value set, and in none of the others.
    // JAVA-BUG(two-value-sets-in-an-exclude): right would be those that are in all of them.
    fn exclude_import(&mut self, imports: &[Arc<ValueSet>]) -> Outcome<()> {
        let Some((base, rest)) = imports.split_first() else { return Ok(()) };
        self.note_status(&base.meta)?;
        self.process.check_value_set(base, true)?;
        let Some(e) = &base.expansion else { return Ok(()) };
        self.exclude_all(e, &e.contains, rest)
    }

    fn exclude_all(&mut self, source: &Expansion, list: &[Contains], others: &[Arc<ValueSet>]) -> Result<(), Failure> {
        for c in list {
            let code = c.code.as_deref().unwrap_or("null");
            if others.is_empty()
                || !self.imports_have(others, text(&c.system), text(&c.version), code)?
            {
                self.exclude_imported(source, c);
            }
            self.exclude_all(source, &c.contains, others)?;
        }
        Ok(())
    }

    /// Excludes a code from another expansion. That only gives versions if they differ, so without
    /// one the code is excluded in every version the expansion used.
    fn exclude_imported(&mut self, source: &Expansion, c: &Contains) {
        let code = c.code.as_deref().unwrap_or("null");
        let mut versions: Vec<Option<&str>> = Vec::new();
        if let (None, Some(s)) = (&c.version, &c.system) {
            let used = source.parameter("used-codesystem");
            versions.extend(used.filter_map(|u| u.strip_prefix(&**s)?.strip_prefix('|')).map(Some));
        }
        if versions.is_empty() {
            versions.push(text(&c.version));
        }
        for v in versions {
            self.exclude_code(MAIN, text(&c.system), v, code);
        }
    }

    fn exclude_code(&mut self, from: usize, system: Option<&str>, version: Option<&str>, code: &str) {
        let key = self.key(system, version, code);
        self.selections[from].excluded.insert(key);
    }

    #[allow(clippy::too_many_arguments)]
    fn exclude_trees(
        &mut self,
        scope: &Scope,
        cs: &CodeSystem,
        system: &str,
        version: Option<&str>,
        starts: &[usize],
        pick: Pick,
        depth: usize,
    ) -> Outcome<()> {
        let mut is_seen = vec![false; cs.concepts.len()];
        let mut left: Vec<(usize, usize)> = starts.iter().rev().map(|c| (*c, 0)).collect();
        while let Some((position, level)) = left.pop() {
            crate::budget::look();
            if std::mem::replace(&mut is_seen[position], true) {
                continue;
            }
            let concept = &cs.concepts[position];
            let own = concept.code.as_deref().unwrap_or("null");
            if scope.except == Some(own) {
                continue;
            }
            let wanted = (self.include_abstract || !cs.is_abstract(concept).map_err(Failure::Other)?)
                && self.picks(cs, concept, pick)?
                && self.passes_others(scope, cs, own);
            if wanted {
                let alternates: Vec<String> = self.process.alternates.of(&concept.properties).map(str::to_string).collect();
                for code in std::iter::once(own).chain(alternates.iter().map(|a| &**a)) {
                    if scope.imports.is_empty() || self.imports_have(scope.imports, Some(system), version, code)? {
                        self.exclude_code(scope.selection, Some(system), cs.version(), code);
                    }
                }
            }
            if level < depth {
                let at = left.len();
                left.extend(cs.children(position).map(|child| (child, level + 1)));
                left[at..].reverse();
            }
        }
        Ok(())
    }

    fn imports_have(
        &mut self,
        imports: &[Arc<ValueSet>],
        system: Option<&str>,
        version: Option<&str>,
        code: &str,
    ) -> Result<bool, Failure> {
        fn has(list: &[Contains], system: &str, version: Option<&str>, code: &str) -> bool {
            list.iter().any(|c| {
                let same_version =
                    version.is_none() || c.version.is_none() || version == c.version.as_deref();
                (same_version && c.is(system, code)) || has(&c.contains, system, version, code)
            })
        }
        let Some(system) = system else { return Ok(false) };
        for vs in imports {
            self.note_status(&vs.meta)?;
            if has(vs.contains(), system, version, code) {
                return Ok(true);
            }
        }
        Ok(false)
    }

    // ---- adding a code

    fn key(&self, system: Option<&str>, version: Option<&str>, code: &str) -> String {
        let system = system.unwrap_or("null");
        if self.ignore_versions {
            format!("{system}#{code}")
        } else {
            format!("{system}|{}#{code}", version.unwrap_or("null"))
        }
    }

    /// Adds a code unless something rules it out, and returns where it went.
    fn add(&mut self, scope: &Scope, parameters: &Parameters, c: Candidate) -> Outcome<Option<usize>> {
        crate::budget::look();
        if !scope.imports.is_empty() && !self.imports_have(scope.imports, c.system, c.version, c.code)? {
            return Ok(None);
        }
        if scope.no_inactive && c.inactive {
            return Ok(None);
        }
        let mut n = Contains {
            system: c.system.map(str::to_string),
            version: c.version.map(str::to_string),
            code: (!c.lacks_code).then(|| c.code.to_string()),
            has_code: !c.lacks_code,
            is_abstract: c.is_abstract,
            inactive: c.inactive,
            ..Contains::default()
        };
        self.add_status(&mut n, &c);
        self.add_details(&mut n, &c);
        let mut designations = c.designations.map(<[Designation]>::to_vec);
        let preferred = self.add_display(&mut n, &c, &mut designations);
        if parameters.is_true("includeDesignations") {
            let all = designations.iter().flatten().enumerate();
            for (_, d) in all.filter(|(i, _)| Some(*i) != preferred) {
                let useful = (d.language.is_some() || d.usage.is_some()) && d.value.is_some();
                if useful && self.wants(d) {
                    n.designations.push(Designation {
                        language: d.language.as_ref().map(|l| l.java_trim().to_string()),
                        usage: d.usage.clone(),
                        additional: Vec::new(),
                        value: d.value.as_ref().map(|v| v.java_trim().to_string()),
                        extensions: copy_extensions(
                            &d.extensions,
                            &["coding-sctdescid", "structuredefinition-standards-status"],
                        ),
                        unknown_language: false,
                    });
                }
            }
        }
        self.add_properties(&mut n, &c, parameters)?;

        if parameters.has("filter") {
            let mut names: Vec<&str> = Vec::new();
            names.extend(n.display.as_deref());
            names.extend(c.display);
            names.extend(designations.iter().flatten().filter_map(|d| d.value.as_deref()));
            if !stored::passes_filter(parameters.text("filter"), Some(c.code), names) {
                return Ok(None);
            }
        }
        let key = self.key(c.system, c.version, c.code);
        if self.selections[scope.selection].excluded.contains(&key) {
            return Ok(None);
        }
        Ok(Some(self.add_entry(scope.selection, key, n, c.parent)))
    }

    fn add_status(&mut self, n: &mut Contains, c: &Candidate) {
        const NAME: &str = "status";
        let uri = format!("{}{NAME}", url::CONCEPT_PROPERTIES);
        let status = c.status.filter(|s| !s.is_empty());
        if c.inactive {
            // A server that knows a concept is inactive says why, or just that it is.
            if !c.copied || status.is_some() {
                let value = Value::code(status.unwrap_or("inactive"));
                self.set_property(n, &uri, NAME, value);
            }
        } else if let Some(s) = status.filter(|s| s.to_lowercase() != "active") {
            self.set_property(n, &uri, NAME, Value::code(s));
        } else if c.deprecated {
            n.properties.push(ConceptProperty::new(NAME, Value::code("deprecated")));
            if !self.expansion.properties.iter().any(|p| text(&p.code) == Some(NAME)) {
                let definition = PropertyDefinition { code: Some(NAME.into()), uri: Some(uri) };
                self.expansion.properties.push(definition);
            }
        }
    }

    /// Adds properties and extensions that come from extensions. What the value set says replaces
    /// what the code system says.
    fn add_details(&mut self, n: &mut Contains, c: &Candidate) {
        let decimal = |v: Value| match &*v.kind {
            "Decimal" => Some(v),
            "Integer" => Some(Value::new("Decimal", v.node)),
            _ => None,
        };
        let details: [(&str, &str, &str, &str, bool); 3] = [
            ("codesystem-label", "valueset-label", "label", "label", false),
            ("codesystem-conceptOrder", "valueset-conceptOrder", "order", "order", true),
            ("itemWeight", "itemWeight", "itemWeight", "weight", false),
        ];
        for (own, listed, name, code, is_number) in details {
            for (extensions, from) in [(c.extensions, own), (c.listed_extensions, listed)] {
                let Some(x) = extension(extensions, &format!("{EXTENSION}{from}")) else { continue };
                let value = extension_value(x);
                let value = if is_number { value.and_then(decimal) } else { value };
                let uri = format!("{}{name}", url::CONCEPT_PROPERTIES);
                if let Some(v) = value {
                    self.set_property(n, &uri, code, v);
                }
            }
        }
        n.extensions = copy_extensions(
            c.extensions,
            &["coding-sctdescid", "rendering-style", "rendering-xhtml", "codesystem-alternate"],
        );
        n.extensions.extend(copy_extensions(
            c.listed_extensions,
            &[
                "valueset-supplement",
                "valueset-deprecated",
                "valueset-concept-definition",
                "structuredefinition-standards-status",
                "coding-sctdescid",
                "rendering-style",
                "rendering-xhtml",
            ],
        ));
    }

    /// Picks the display for the languages asked for. Returns the position of the designation that
    /// provides it.
    fn add_display(
        &self,
        n: &mut Contains,
        c: &Candidate,
        designations: &mut Option<Vec<Designation>>,
    ) -> Option<usize> {
        let Some(languages) = &self.languages else {
            n.display = c.display.map(str::to_string);
            return None;
        };
        // The code's own display comes first, so it wins over others in the same language.
        let list = designations.get_or_insert_with(Vec::new);
        let usage = Use::new("http://terminology.hl7.org/CodeSystem/hl7TermMaintInfra", "preferredForLanguage");
        list.insert(0, Designation {
            language: c.display_language.map(str::to_string),
            value: c.display.map(str::to_string),
            usage: Some(usage),
            ..Designation::default()
        });
        let preferred = preferred_designation(languages, list);
        n.display = preferred.and_then(|i| list[i].value.clone());
        let english = matches!(&*languages.source, "en" | "en-US");
        if n.display.is_none() && (languages.includes(c.display_language) || english) {
            n.display = c.display.map(str::to_string);
        }
        preferred
    }

    fn wants(&self, d: &Designation) -> bool {
        self.designations.is_empty()
            || self.designations.iter().any(|w| {
                d.usage.as_ref().is_some_and(|u| w.is_use(u))
                    || w.is_language(d.language.as_deref())
                    || d.additional.iter().any(|a| w.is_use(a))
            })
    }

    fn add_properties(&mut self, n: &mut Contains, c: &Candidate, parameters: &Parameters) -> Outcome<()> {
        let definition_uri = || format!("{}definition", url::CONCEPT_PROPERTIES);
        for wanted in parameters.named("property").filter_map(Parameter::text) {
            let is_wanted = |p: &&ConceptProperty| wanted == "*" || p.is(wanted);
            for p in c.properties.iter().filter(is_wanted) {
                let Some(code) = &p.code else { continue };
                let Some(cs) = c.cs else {
                    let call = "org.hl7.fhir.model.core.CodeSystem.getProperty(String)";
                    let text = format!("Cannot invoke \"{call}\" because \"cs\" is null");
                    return Err(Failure::Other(text));
                };
                let uri = cs.property(code).map_err(Failure::Other)?.and_then(|d| d.uri.clone());
                let uri = uri.or_else(|| (code == "definition").then(definition_uri));
                self.add_property(n, uri.as_deref(), code, p);
            }
            for p in c.copied_properties.iter().filter(is_wanted) {
                let Some(code) = &p.code else { continue };
                let defined = c.definitions.iter().filter(|d| text(&d.code) == Some(code)).last();
                let uri = defined.and_then(|d| d.uri.clone());
                let uri = uri.or_else(|| (code == "definition").then(definition_uri));
                self.add_property(n, uri.as_deref(), code, p);
            }
        }
        Ok(())
    }

    /// Declares a property in the expansion, and returns the code it has there.
    fn define_property(&mut self, uri: Option<&str>, code: &str) -> String {
        let all = &mut self.expansion.properties;
        if let Some(p) = all.iter().find(|p| p.uri.is_some() && text(&p.uri) == uri) {
            return p.code.clone().unwrap_or_default();
        }
        match all.iter_mut().find(|p| text(&p.code) == Some(code)) {
            Some(p) => p.uri = uri.map(str::to_string).or(p.uri.take()),
            None => {
                let uri = uri.map(str::to_string);
                all.push(PropertyDefinition { code: Some(code.to_string()), uri });
            }
        }
        code.to_string()
    }

    /// Sets the only value of a property.
    fn set_property(&mut self, n: &mut Contains, uri: &str, code: &str, value: Value) {
        let code = self.define_property(Some(uri), code);
        match n.properties.iter_mut().find(|p| p.is(&code)) {
            Some(p) => p.value = Some(value),
            None => n.properties.push(ConceptProperty::new(&code, value)),
        }
    }

    /// Adds a value of a property that may have several.
    fn add_property(&mut self, n: &mut Contains, uri: Option<&str>, code: &str, source: &ConceptProperty) {
        let code = self.define_property(uri, code);
        let extensions = source.extensions.iter().filter(|e| {
            matches!(e.str_at("url"), Some(url::ALTERNATE_USE | url::ALTERNATE_STATUS))
        });
        let same = |p: &&mut ConceptProperty| p.is(&code) && p.value.is_some() && p.value == source.value;
        if let Some(p) = n.properties.iter_mut().find(same) {
            p.extensions.extend(extensions.cloned());
            return;
        }
        n.properties.push(ConceptProperty {
            code: Some(code),
            value: source.value.clone(),
            extensions: extensions.cloned().collect(),
        });
    }
}

impl Default for Candidate<'_> {
    fn default() -> Self {
        Candidate {
            system: None,
            version: None,
            code: "null",
            lacks_code: false,
            display: None,
            display_language: None,
            parent: None,
            designations: None,
            is_abstract: false,
            inactive: false,
            deprecated: false,
            copied: false,
            status: None,
            properties: &[],
            cs: None,
            copied_properties: &[],
            definitions: &[],
            extensions: &[],
            listed_extensions: &[],
        }
    }
}

/// A code from another expansion.
fn copied(c: &Contains) -> Candidate<'_> {
    Candidate {
        system: text(&c.system),
        code: c.code.as_deref().unwrap_or("null"),
        display: text(&c.display),
        is_abstract: c.is_abstract,
        inactive: c.inactive,
        copied: true,
        copied_properties: &c.properties,
        listed_extensions: &c.extensions,
        ..Candidate::default()
    }
}

/// The status another expansion gives for a code.
fn copied_status(e: &Expansion, c: &Contains) -> Option<String> {
    let uri = format!("{}status", url::CONCEPT_PROPERTIES);
    let by_uri = e.properties.iter().rev().find(|p| p.uri.as_deref() == Some(&uri));
    let by_code = || e.properties.iter().rev().find(|p| text(&p.code) == Some("status"));
    let definition = by_uri.or_else(by_code);
    let value = definition.and_then(|d| {
        c.properties.iter().find(|p| p.code.is_some() && p.code == d.code)?.text().map(str::to_string)
    });
    value.or_else(|| extension_text(&c.extensions, url::STANDARDS_STATUS))
}

/// A definition counts as a property.
fn definition_property(definition: Option<String>) -> Vec<ConceptProperty> {
    let definition = definition.filter(|d| !d.is_empty());
    definition.map(|d| ConceptProperty::new("definition", Value::string(&d))).into_iter().collect()
}

fn concept_properties(c: &Concept) -> Vec<ConceptProperty> {
    let mut all = definition_property(c.definition.clone());
    all.extend(c.properties.iter().cloned());
    all
}

/// Designations without a language are in that of the code system.
fn with_language(cs: &CodeSystem, designations: &[Designation]) -> Vec<Designation> {
    let mut all = designations.to_vec();
    for d in all.iter_mut().filter(|d| d.language.is_none() && !d.unknown_language) {
        d.language = cs.meta.language.clone();
    }
    all
}

fn copy_extensions(extensions: &[Node], names: &[&str]) -> Vec<Node> {
    let wanted = |e: &&Node| {
        let name = e.str_at("url").and_then(|u| u.strip_prefix(EXTENSION));
        name.is_some_and(|n| names.contains(&n))
    };
    extensions.iter().filter(wanted).cloned().collect()
}

/// The designation that best serves as display. Languages are tried in order of preference; for
/// each, exact matches come before partial ones, and displays before other designations.
fn preferred_designation(languages: &Languages, list: &[Designation]) -> Option<usize> {
    let is_display = |d: &Designation, or_plain: bool| match &d.usage {
        None => or_plain,
        Some(u) => {
            u.is("http://terminology.hl7.org/CodeSystem/hl7TermMaintInfra", "preferredForLanguage")
                || u.is("http://terminology.hl7.org/CodeSystem/designation-usage", "display")
        }
    };
    languages.list.iter().filter(|l| l.weight > 0.0).find_map(|l| {
        let wanted = Some(l.code.as_str());
        let exact = |d: &Designation| text(&d.language) == wanted;
        let general = |d: &Designation| languages_match(wanted, text(&d.language));
        let specific = |d: &Designation| languages_match(text(&d.language), wanted);
        let find = |f: &dyn Fn(&Designation) -> bool| list.iter().position(f);
        find(&|d| is_display(d, false) && exact(d))
            .or_else(|| find(&|d| is_display(d, false) && general(d)))
            .or_else(|| find(&|d| is_display(d, false) && specific(d)))
            .or_else(|| find(&|d| is_display(d, true) && exact(d)))
            .or_else(|| find(&|d| is_display(d, true) && specific(d)))
            .or_else(|| find(&|d| is_display(d, true) && general(d)))
            .or_else(|| find(&exact))
            .or_else(|| find(&specific))
            .or_else(|| find(&general))
    })
}

/// The parameters with those the value set declares for itself, unless the request replaces them.
fn with_own_parameters(vs: &ValueSet, given: &Parameters) -> Parameters {
    let mut all = given.clone();
    for (name, value) in vs.compose.iter().flat_map(|c| c.parameters()) {
        let mut own = Parameters::default();
        own.add(&name, value);
        if !given.iter().any(|p| p.replaces(&own.0[0])) {
            all.0.append(&mut own.0);
        }
    }
    all
}

/// The properties the value set asks for, if the request asks for none.
fn with_own_properties(vs: &ValueSet, mut parameters: Parameters) -> Parameters {
    if !parameters.has("property") {
        for p in vs.compose.iter().flat_map(|c| &c.properties) {
            parameters.add("property", Value::string(p));
        }
    }
    parameters
}

fn unknown_code(id: &str, text: String) -> Failure {
    let class = ErrorClass::Processing;
    fail_with_issue("code-invalid", Some("invalid-code"), None, id, text, class)
}

fn properties_used(list: &[Contains], used: &mut HashSet<String>) {
    for c in list {
        used.extend(c.properties.iter().filter_map(|p| p.code.clone()));
        properties_used(&c.contains, used);
    }
}

fn strip_versions(list: &mut [Contains]) {
    for c in list {
        c.version = None;
        strip_versions(&mut c.contains);
    }
}
