//! The terminology side of a validator run: finds code systems and value sets, and decides whether
//! a question is answered from stored answers, locally, or by a server.

use crate::characters::JavaText;
use crate::context::{is_for_all, is_refused, Context, Resource};
use crate::json::Node;
use crate::learned::{Learned, View};
use crate::message::Severity;
use crate::package::{PackageInfo, Unread};
use crate::terminology::cache::{self, Answer, Properties, Token};
use crate::terminology::content::{self, Digest};
use crate::terminology::checker::{Checker, TRY_THE_SERVER};
use crate::compose::compose;
use crate::terminology::expander::Expander;
use crate::terminology::failure::Failure;
use crate::terminology::java::JavaSet;
use crate::terminology::model::{
    Canonical,
    boolean, remove, set, string, versioned, CodeSystem, CodeableConcept, Coding, Content,
    Include, Rule, Value, ValueSet, CONCEPT_SIZE,
};
use crate::terminology::options::ValidationOptions;
use crate::terminology::parameters::{Content as ParameterContent, Parameter, Parameters};
use crate::terminology::process::wrap_include;
use crate::terminology::result::{
    issues_of, Definition, ErrorClass, ExpansionOutcome, Issue, ValidationResult,
};
use crate::terminology::server::{Operation, Request, Route, Server, ServerError, NO_VALUE_SET};
use crate::terminology::{implicit, java, subsumption};
use crate::{msg, tree, version};
use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};

/// A server must pass at least this version of the terminology tests to be sent batches.
pub const BATCH_VERSION: &str = "1.7.8";
/// Expansions stop at this many codes.
const EXPANSION_LIMIT: i64 = 1000;
/// Stands for an imported value set that cannot be found, when choosing a server.
const UNRESOLVED: &str = "--unknown--";
/// How many value sets may lead from one to the next, as each has its checker or expansion inside that of the one before.
pub(super) const MAX_IMPORTS: usize = 2000;

/// Why a question has no answer at all.
/// What Java says when it takes a resource without a package for one with.
const NO_PACKAGE: &str = "Cannot invoke \"org.hl7.fhir.model.core.PackageInformation.getVID()\" because the return value of \"org.hl7.fhir.standalone.context.CanonicalResourceManager$CachedCanonicalResource.getPackageInfo()\" is null";

#[derive(Debug, Clone, PartialEq)]
pub enum TerminologyError {
    /// The run replays recorded answers, and has none for this question. See
    /// [`ServerError::NotRecorded`].
    NotRecorded(String),
    /// Java fails with an exception, which some callers catch.
    Fatal(String),
    /// Java fails with an `Error`, which it does not catch.
    Uncaught(String),
}

/// Java's exception for a value set that the server knows by its URL, but nobody here.
const NO_CONTENT: &str = "Cannot invoke \"org.hl7.fhir.model.core.ValueSet.getIdBase()\" because the return value of \"org.hl7.fhir.standalone.terminology.utilities.TerminologyCache$SourcedValueSet.getVs()\" is null";

impl TerminologyError {
    fn skip_no_content<T>(self) -> Answered<Option<T>> {
        match self {
            TerminologyError::Fatal(text) if text == NO_CONTENT => Ok(None),
            other => Err(other),
        }
    }

    pub fn text(&self) -> &str {
        match self {
            TerminologyError::NotRecorded(s) | TerminologyError::Fatal(s) | TerminologyError::Uncaught(s) => s,
        }
    }
}

impl std::fmt::Display for TerminologyError {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        match self {
            // Own text: about a file of recorded answers.
            TerminologyError::NotRecorded(s) => write!(f, "no recorded answer to {s}"),
            TerminologyError::Fatal(s) | TerminologyError::Uncaught(s) => f.write_str(s),
        }
    }
}

type Answered<T> = Result<T, TerminologyError>;

/// Parsed code systems and value sets. They do not change, so many runs can share them.
#[derive(Default)]
pub struct Shared {
    code_systems: Mutex<HashMap<usize, (Arc<Node>, Arc<CodeSystem>)>>,
    value_sets: Mutex<HashMap<usize, (Arc<Node>, Arc<ValueSet>)>>,
    /// Code systems with supplements, by the addresses of all of them.
    merged: Mutex<HashMap<Vec<usize>, (Vec<Arc<CodeSystem>>, Arc<CodeSystem>)>>,
    /// Another one that may know more, and the packages whose resources belong here if not there. What belongs
    /// nowhere, such as what a terminology server had, is kept by the one that was asked.
    base: Option<Arc<Shared>>,
    packages: HashSet<String>,
    size: AtomicUsize,
}

impl Shared {
    /// For contexts with these packages.
    pub fn of(packages: HashSet<String>) -> Shared {
        Shared { packages, ..Shared::default() }
    }

    /// For contexts that have more than those of `base`.
    pub fn over(base: Arc<Shared>, packages: HashSet<String>) -> Shared {
        Shared { base: Some(base), ..Shared::of(packages) }
    }

    /// The same without what was read.
    pub fn renewed(&self) -> Shared {
        Shared { base: self.base.clone(), ..Shared::of(self.packages.clone()) }
    }

    /// The memory for what was read, roughly.
    pub fn size(&self) -> usize {
        self.size.load(Ordering::Relaxed)
    }

    fn levels(&self) -> impl Iterator<Item = &Shared> {
        std::iter::successors(Some(self), |s| s.base.as_deref())
    }

    /// Where to keep something that is made from resources of these packages: the lowest level that has them all.
    fn level_for(&self, packages: &[Option<&PackageInfo>]) -> &Shared {
        let has = |s: &&Shared| packages.iter().all(|p| p.is_some_and(|p| s.packages.contains(&p.vid())));
        self.levels().filter(has).last().unwrap_or(self)
    }
}

/// Whether and where codes of a system can be validated.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct SystemSupport {
    pub supported: bool,
    /// `internal`, or the server's address.
    pub server: Option<String>,
    pub test_version: Option<String>,
    pub reason: Option<String>,
}

impl SystemSupport {
    pub fn is_server_side(&self) -> bool {
        self.server.is_some()
    }
}

#[derive(Debug, Clone, Default)]
pub struct ExpansionOptions {
    pub cache_ok: bool,
    pub hierarchical: bool,
    /// For an expansion by URL: 0 only checks that it can be expanded.
    pub max_count: i64,
    pub incomplete_ok: bool,
    pub language: Option<String>,
}

/// An answer, and whether who asks again gets just what the first one got.
#[derive(Clone)]
struct Kept {
    answer: Answer,
    is_whole: bool,
}

/// What several files have learned about codes, for those after them.
#[derive(Default)]
pub struct LearnedCodes {
    answers: Arc<Learned<Token, Kept>>,
    unsupported: Arc<Learned<String, ()>>,
}

#[derive(Default)]
struct State {
    /// Answers of this run. Java keeps them, and answers a repeated question with a copy that has
    /// lost some details.
    answers: View<Token, Kept>,
    /// Intra-run answers observed after a missing-evidence gap; cleared on retry.
    provisional: HashMap<Token, Answer>,
    /// Systems the server has said it does not know.
    unsupported: View<String, ()>,
    /// The value sets that were found on servers, by `find_key`, and where. Others can have the same URL and version.
    sources: HashMap<usize, (Arc<Node>, String)>,
    implicit: HashMap<String, Arc<ValueSet>>,
    /// The value sets of `was_expanded_early`, by `url|version`.
    expanded_early: Option<Arc<HashSet<String>>>,
    /// The bindings that `expand_for_snapshots` has seen, as old and new value set.
    expanded_for: HashSet<(String, String)>,
    /// The definitions that go with a question about a value set or a code system, by the generation of the context and the
    /// digest of what is asked about.
    sent_with: HashMap<(usize, Digest), Option<Digest>>,
    /// The server that has to be asked about a system could not be reached.
    given_up: bool,
}

/// Looks elsewhere for a code system that is not loaded, and adds the package that has it to the context.
/// Java's context does so by itself if it has a locator, as that of the command line has.
pub trait Locator: Send + Sync {
    fn locate(&self, context: &Context, url: &str);
}

pub struct Terminology {
    context: Arc<Context>,
    /// Where to look for code systems besides the context.
    pub locator: Option<Arc<dyn Locator>>,
    /// Whether all snapshots that are missing were made before anything is validated, as Java's command line does. An
    /// application that uses its engine makes them when they are needed.
    pub is_prepared: bool,
    server: Arc<dyn Server>,
    shared: Arc<Shared>,
    parameters: Parameters,
    /// The parameters as part of cache keys.
    parameters_json: String,
    state: Arc<Mutex<State>>,
}

fn find_key<T>(node: &Arc<T>) -> usize {
    Arc::as_ptr(node) as *const () as usize
}

/// Code systems that are always left to a server, because local definitions of them are not usable.
pub fn is_server_side(system: &str) -> bool {
    matches!(
        system,
        "http://hl7.org/fhir/sid/cvx"
            | "http://loinc.org"
            | "http://snomed.info/sct"
            | "http://www.nlm.nih.gov/research/umls/rxnorm"
            | "http://www.ama-assn.org/go/cpt"
            | "http://hl7.org/fhir/ndfrt"
            | "http://hl7.org/fhir/sid/ndc"
            | "http://hl7.org/fhir/sid/icd-10"
            | "http://hl7.org/fhir/sid/icd-9-cm"
            | "http://hl7.org/fhir/sid/icd-10-cm"
    )
}

/// Code systems for which a warning about an unknown definition would say nothing.
pub(crate) const SERVER_SYSTEMS: [&str; 15] = [
    "http://fdasis.nlm.nih.gov",
    "http://hl7.org/fhir/sid/ndc",
    "http://loinc.org",
    "http://snomed.info/sct",
    "http://unitsofmeasure.org",
    "http://unstats.un.org/unsd/methods/m49/m49.htm",
    "http://varnomen.hgvs.org",
    "http://www.nlm.nih.gov/research/umls/rxnorm",
    "https://www.usps.com/",
    "urn:ietf:bcp:13",
    "urn:ietf:bcp:47",
    "urn:ietf:rfc:3986",
    "urn:iso:std:iso:3166",
    "urn:iso:std:iso:4217",
    "urn:oid:1.2.36.1.2001.1005.17",
];

impl Terminology {
    /// `parameters` apply to every request; see [`Parameters::standard`].
    pub fn new(
        context: Arc<Context>,
        server: Arc<dyn Server>,
        shared: Arc<Shared>,
        parameters: Parameters,
    ) -> Terminology {
        let parameters_json = compose(&parameters.to_node(), "Parameters");
        let state = Arc::default();
        Terminology { context, locator: None, is_prepared: false, server, shared, parameters, parameters_json, state }
    }

    /// The same once more, for the next validator. Without a server, both know what either learns, as when Java validates
    /// several files with one context. With one, Java's answers would depend on what was asked for the files before: which
    /// systems the server did not know, when it was away, and what it was sent. So here each content begins without answers,
    /// and only what the server says to the same request is used again.
    pub fn for_next(&self) -> Terminology {
        if !self.server.is_available() {
            return self.again();
        }
        self.server.begin_next();
        self.apart()
    }

    fn again(&self) -> Terminology {
        Terminology {
            context: self.context.clone(),
            locator: self.locator.clone(),
            is_prepared: self.is_prepared,
            server: self.server.clone(),
            shared: self.shared.clone(),
            parameters: self.parameters.clone(),
            parameters_json: self.parameters_json.clone(),
            state: self.state.clone(),
        }
    }

    /// The same once more, but knowing nothing yet.
    pub fn apart(&self) -> Terminology {
        Terminology { state: Arc::default(), ..self.again() }
    }

    /// The same for a file that is validated before it is certain what those before it teach. This many are accepted, and
    /// it knows what they have learned. Only for when no server is asked: a server has a memory of its own.
    pub fn after(&self, context: Arc<Context>, learned: &LearnedCodes, accepted: usize) -> Terminology {
        let answers = View::after(&learned.answers, accepted);
        let unsupported = View::after(&learned.unsupported, accepted);
        let state = Arc::new(Mutex::new(State { answers, unsupported, ..State::default() }));
        Terminology { context, state, ..self.again() }
    }

    /// Whether a file that was accepted since this one was begun has learned what would have changed an answer here.
    pub fn is_outdated(&self) -> bool {
        let state = self.known();
        let is_same = |now: &Kept, found: Option<&Kept>, own: Option<&Kept>| match (found, own) {
            (Some(found), _) => found.answer.is_same(&now.answer),
            (None, Some(own)) => own.is_whole && own.answer.is_same(&now.answer),
            (None, None) => false,
        };
        state.answers.is_outdated(is_same) || state.unsupported.is_outdated(|_, found, _| found.is_some())
    }

    /// Adds what this file has learned to that of those before it, which are all accepted.
    pub fn accept(&self, file: usize) {
        let mut state = self.known();
        state.answers.accept(file);
        state.unsupported.accept(file);
    }

    /// What it knows, also if a validation has panicked.
    fn known(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Takes over what an earlier one learned, as when Java goes on with the same context after adding
    /// definitions to it.
    pub fn resume(&self, earlier: &Terminology) {
        let earlier = earlier.state.lock().unwrap();
        let mut state = self.state.lock().unwrap();
        state.answers.resume(&earlier.answers);
        state.unsupported.resume(&earlier.unsupported);
    }

    pub fn shared_context(&self) -> Arc<Context> {
        self.context.clone()
    }

    pub fn context(&self) -> &Context {
        &self.context
    }

    pub fn parameters(&self) -> &Parameters {
        &self.parameters
    }

    pub fn fhir_version(&self) -> &str {
        &self.context.version
    }

    /// Whether there is no server to ask.
    pub fn is_offline(&self) -> bool {
        !self.server.is_available() || self.state.lock().unwrap().given_up
    }

    pub(super) fn is_known_to_registry(&self, canonical: &str) -> bool {
        self.server.is_known_to_registry(canonical)
    }

    pub(super) fn prefers_server(&self, system: &str) -> bool {
        SERVER_SYSTEMS.contains(&system) || self.server.declaration(system).is_some()
    }

    pub(super) fn java_error(&self, message: String) -> Failure {
        Failure::Abort(TerminologyError::Uncaught(message))
    }

    // ---- finding code systems and value sets

    fn read_code_system(&self, resource: &Resource, unread: Option<Unread>) -> Arc<CodeSystem> {
        let key = find_key(&resource.node);
        if let Some(cs) = self.shared.levels().find_map(|s| Some(s.code_systems.lock().unwrap().get(&key)?.1.clone())) {
            return cs;
        }
        let cs = Arc::new(CodeSystem::read_part(resource, unread));
        let entry = (resource.node.clone(), cs.clone());
        let level = self.shared.level_for(&[resource.package.as_deref()]);
        level.size.fetch_add((1 + cs.concepts.count_read()) * CONCEPT_SIZE, Ordering::Relaxed);
        level.code_systems.lock().unwrap().insert(key, entry);
        cs
    }

    /// Reads a value set, or returns it if it has been read before.
    pub fn read_value_set(&self, resource: &Resource) -> Arc<ValueSet> {
        let key = find_key(&resource.node);
        if let Some(vs) = self.shared.levels().find_map(|s| Some(s.value_sets.lock().unwrap().get(&key)?.1.clone())) {
            return vs;
        }
        let vs = Arc::new(ValueSet::read(resource));
        let entry = (resource.node.clone(), vs.clone());
        let level = self.shared.level_for(&[resource.package.as_deref()]);
        level.size.fetch_add(10 * CONCEPT_SIZE, Ordering::Relaxed);
        level.value_sets.lock().unwrap().insert(key, entry);
        vs
    }

    /// Finds a resource among those loaded and those found on a server. The flag tells which.
    fn fetch(
        &self,
        resource_type: &'static str,
        reference: &str,
        version: Option<&str>,
        package: Option<&PackageInfo>,
    ) -> Option<(Resource, bool)> {
        let full = match version {
            Some(v) => format!("{reference}|{v}"),
            None => reference.to_string(),
        };
        let found = self.context.fetch_resource(resource_type, &full, package)?;
        let is_from_server = self.context.is_found(&found.node);
        Some((found, is_from_server))
    }

    /// A code system that is a resource of its own.
    pub fn fetch_plain_code_system(
        &self,
        system: &str,
        rule: Rule,
        version: Option<&str>,
        referrer: Option<&ValueSet>,
    ) -> Option<Arc<CodeSystem>> {
        if let Some(id) = system.strip_prefix('#') {
            let mut containers = referrer.into_iter().flat_map(|r| [Some(&r.node), r.container.as_ref()]);
            return containers.find_map(|c| self.contained_code_system(c?, id));
        }
        let package = package_for(rule, referrer);
        let (resource, unread) = self.context.code_system(&versioned(system, version), package)?;
        let from_server = self.context.is_found(&resource.node);
        let cs = self.read_code_system(&resource, unread);
        if from_server && !cs.from_server {
            let mut own = CodeSystem::read(&resource);
            own.from_server = true;
            return Some(Arc::new(own));
        }
        Some(cs)
    }

    /// A code system, or another resource that can serve as one.
    pub fn fetch_code_system(
        &self,
        system: &str,
        rule: Rule,
        version: Option<&str>,
        referrer: Option<&ValueSet>,
    ) -> Option<Arc<CodeSystem>> {
        if let Some(cs) = self.fetch_plain_code_system(system, rule, version, referrer) {
            return Some(cs);
        }
        if let Some(locator) = &self.locator {
            locator.locate(&self.context, system);
            if let Some(cs) = self.fetch_plain_code_system(system, rule, version, referrer) {
                return Some(cs);
            }
        }
        let reference = versioned(system, version);
        let (kind, resource) = self.context.fetch_any_raw(&reference)?;
        // Java looks for a resource of any type here, for which it makes no snapshot: there are no elements unless the
        // structure came with one, or was needed as a structure before.
        let structure = if kind == "StructureDefinition" { self.context.structure_so_far(&reference) } else { None };
        let elements = structure.as_ref().map_or(&[][..], |sd| sd.elements_or_none());
        implicit::code_system(kind, &resource, elements).map(Arc::new)
    }

    pub(super) fn contained_code_system(&self, container: &Arc<Node>, id: &str) -> Option<Arc<CodeSystem>> {
        let node = find_contained(container, "CodeSystem", id)?;
        Some(Arc::new(CodeSystem::read(&Resource { node: Arc::new(node.clone()), package: None })))
    }

    /// Every version of a code system, oldest first, including supplements that use its URL.
    /// Java fails with an `Error` if the URL has a version in it.
    pub(super) fn code_system_versions(&self, url: &str) -> Answered<Vec<Arc<CodeSystem>>> {
        self.versions_of(url, |url| self.context.code_system_versions(url))
    }

    /// Those of [`Self::code_system_versions`] that are supplements. The others can be large, and are not read for this.
    pub(super) fn supplement_versions(&self, url: &str) -> Answered<Vec<Arc<CodeSystem>>> {
        self.versions_of(url, |url| self.context.supplement_versions(url))
    }

    fn versions_of(&self, url: &str, find: impl Fn(&str) -> Vec<(Resource, Option<Unread>)>) -> Answered<Vec<Arc<CodeSystem>>> {
        if url.starts_with('#') {
            return Ok(Vec::new());
        }
        if url.contains('|') {
            // JAVA-BUG(supplement-with-a-bar): a supplement can have such a URL, and nothing has looked at that before.
            // Right would be an unknown code system.
            return Err(TerminologyError::Uncaught(format!(
                "at fetchResourceVersions, but a version is found in the uri - should not happen ('{url}')"
            )));
        }
        let url = url.split('#').next().unwrap_or(url);
        Ok(find(url).into_iter().map(|(r, unread)| self.read_code_system(&r, unread)).collect())
    }

    /// Any resource with this URL, and its type.
    pub fn fetch_any(&self, reference: &str) -> Option<(String, Resource)> {
        self.or_found(self.context.fetch_any(reference), reference)
    }

    /// Whether there is one. This makes no snapshot in Java.
    pub fn has_any(&self, reference: &str) -> bool {
        self.or_found(self.context.fetch_any_raw(reference), reference).is_some()
    }

    fn or_found(&self, loaded: Option<(&str, Resource)>, reference: &str) -> Option<(String, Resource)> {
        loaded.map(|(k, r)| (k.to_string(), r)).or_else(|| {
            let kinds = ["ValueSet", "CodeSystem"];
            // Java looks for any type by the URL without its version, so an id that looks like both is not found.
            let url = reference.rsplit_once('|').map_or(reference, |(url, _)| url);
            let kinds = kinds.into_iter().filter(|k| self.context.has(k, url));
            let mut found = kinds.filter_map(|k| Some((k.to_string(), self.fetch(k, reference, None, None)?.0)));
            found.next()
        })
    }

    /// Code systems that are not resources: absolute URIs, or the elements of a structure.
    pub(super) fn special_code_system(&self, system: &str, version: Option<&str>) -> Option<Arc<CodeSystem>> {
        if system == "urn:ietf:rfc:3986" {
            let mut cs = CodeSystem { any_uri: true, ..CodeSystem::default() };
            cs.meta.resource_type = "CodeSystem";
            cs.meta.url = Some(system.to_string());
            cs.content = Some(Content::Complete);
            return Some(Arc::new(cs));
        }
        if !java::is_absolute_url(system) {
            return None;
        }
        let reference = versioned(system, version);
        let sd = self.context.fetch_resource("StructureDefinition", &reference, None)?;
        let elements = self.context.fetch_structure(&reference, None)?;
        Some(Arc::new(implicit::code_system_of_elements(&sd, elements.elements_or_none())))
    }

    /// Supplements for `url` and for `url|version`. Those from the package of the code system are
    /// preferred if there are any.
    ///
    /// Java fails if the code system is from a package, and a supplement for its version is not: it asks for the
    /// package of the supplement without looking whether there is one.
    fn supplements(&self, url: &str, version: Option<&str>, package: Option<&PackageInfo>) -> Result<Vec<Arc<CodeSystem>>, String> {
        let mut all = Vec::new();
        if let Some(v) = version {
            all.extend(self.context.supplements(&format!("{url}|{v}")));
        }
        // JAVA-BUG(supplement-from-a-file): a supplement for this version of a code system from a package is asked for
        // its own package, also if it comes from a file and has none. Right would be to take it.
        if package.is_some() && all.iter().any(|(r, _)| r.package.is_none()) {
            return Err(NO_PACKAGE.into());
        }
        all.extend(self.context.supplements(url));
        if let Some(p) = package {
            let own = |(r, _): &(Resource, Option<Unread>)| r.package.as_ref().is_none_or(|q| q.vid() == p.vid());
            if all.iter().any(own) {
                all.retain(own);
            }
        }
        Ok(all.into_iter().map(|(r, unread)| self.read_code_system(&r, unread)).collect())
    }

    fn supplements_of(&self, cs: &CodeSystem) -> Result<Vec<Arc<CodeSystem>>, String> {
        self.supplements(cs.url(), cs.version(), cs.meta.package.as_deref())
    }

    pub(super) fn merge(&self, cs: &Arc<CodeSystem>, supplements: &[Arc<CodeSystem>]) -> Arc<CodeSystem> {
        let parts: Vec<Arc<CodeSystem>> = std::iter::once(cs).chain(supplements).cloned().collect();
        let key: Vec<usize> = parts.iter().map(find_key).collect();
        if let Some(merged) = self.shared.levels().find_map(|s| Some(s.merged.lock().unwrap().get(&key)?.1.clone())) {
            return merged;
        }
        let merged = Arc::new(cs.with_supplements(supplements));
        let packages: Vec<Option<&PackageInfo>> = parts.iter().map(|p| p.meta.package.as_deref()).collect();
        let level = self.shared.level_for(&packages);
        level.size.fetch_add((1 + merged.concepts.len()) * CONCEPT_SIZE, Ordering::Relaxed);
        if !is_refused() {
            level.merged.lock().unwrap().insert(key, (parts, merged.clone()));
        }
        merged
    }

    /// A code system with global supplements, and those among `specified` that apply to it.
    pub fn fetch_supplemented(
        &self,
        system: &str,
        rule: Rule,
        version: Option<&str>,
        specified: &[String],
        referrer: Option<&ValueSet>,
    ) -> Result<Option<Arc<CodeSystem>>, Failure> {
        let Some(cs) = self.fetch_code_system(system, rule, version, referrer) else { return Ok(None) };
        let cs = self.not_a_supplement(cs, system, version)?;
        let mut candidates = self.supplements_of(&cs).map_err(Failure::Other)?;
        // One asked for by version is a candidate wherever it comes from.
        for s in specified.iter().filter(|s| s.contains('|')) {
            if candidates.iter().any(|c| c.versioned_url() == **s) {
                continue;
            }
            let found = self.fetch_plain_code_system(s, Rule::Default, None, None);
            candidates.extend(found.filter(|c| c.versioned_url() == *s && c.supplements_system(&cs)));
        }
        let asked = |c: &Arc<CodeSystem>| {
            specified.iter().any(|s| *s == c.versioned_url() || Some(s) == c.meta.url.as_ref())
        };
        candidates.retain(|c| c.is_global_supplement() || asked(c));
        let chosen = one_version_each(candidates, specified).map_err(Failure::Other)?;
        Ok(Some(if chosen.is_empty() { cs } else { self.merge(&cs, &chosen) }))
    }

    /// If a supplement has the URL of the code system, finds the code system itself.
    fn not_a_supplement(&self, cs: Arc<CodeSystem>, system: &str, version: Option<&str>) -> Answered<Arc<CodeSystem>> {
        if !cs.is_supplement() || cs.url() != system {
            return Ok(cs);
        }
        let wanted = |c: &Arc<CodeSystem>| {
            !c.is_supplement()
                && version.is_none_or(|w| {
                    c.version().is_some_and(|v| {
                        v == w
                            || (version::is_semver_with_wildcards(w)
                                && version::is_semver(v)
                                && version::matches(w, v))
                    })
                })
        };
        Ok(self.code_system_versions(system)?.into_iter().filter(wanted).last().unwrap_or(cs))
    }

    /// A value set that is loaded. `#id` refers to one contained in the referrer.
    pub fn fetch_value_set(
        &self,
        reference: &str,
        rule: Rule,
        version: Option<&str>,
        referrer: Option<&ValueSet>,
    ) -> Option<Arc<ValueSet>> {
        if let Some(id) = reference.strip_prefix('#') {
            let mut containers = referrer.into_iter().flat_map(|r| [Some(&r.node), r.container.as_ref()]);
            return containers.find_map(|c| Some(within(c?, id, contained_value_set(c?, id)?)));
        }
        let package = package_for(rule, referrer);
        let (resource, _) = self.fetch("ValueSet", reference, version, package)?;
        Some(self.read_value_set(&resource))
    }

    /// The value set with this id contained in a profile, for a binding there. If it has no URL, messages say `null`.
    pub fn contained_value_set(&self, container: &Arc<Node>, id: &str) -> Option<Arc<ValueSet>> {
        Some(within(container, id, find_contained(container, "ValueSet", id)?.clone()))
    }

    /// Finds a value set among those loaded, those defined by their URL, and on the server. One that a server knows, but
    /// nobody here, is not found: Java stops there the first time, and has none the next time.
    pub fn find_value_set(
        &self,
        reference: &str,
        rule: Rule,
        referrer: Option<&ValueSet>,
    ) -> Answered<Option<Arc<ValueSet>>> {
        match self.fetch_value_set(reference, rule, None, referrer) {
            Some(vs) => Ok(Some(vs)),
            None => self.find_value_set_elsewhere(reference).or_else(TerminologyError::skip_no_content),
        }
    }

    /// The same for a reference from any resource, which came from `package`.
    pub fn find_value_set_for(
        &self,
        reference: &str,
        rule: Rule,
        version: Option<&str>,
        package: Option<&PackageInfo>,
    ) -> Answered<Option<Arc<ValueSet>>> {
        self.find_value_set_or_fail(reference, rule, version, package).or_else(TerminologyError::skip_no_content)
    }

    /// The same where a message has the text of Java's exception for a value set that only a server knows.
    pub fn find_value_set_or_fail(
        &self,
        reference: &str,
        rule: Rule,
        version: Option<&str>,
        package: Option<&PackageInfo>,
    ) -> Answered<Option<Arc<ValueSet>>> {
        let package = package.filter(|_| rule != Rule::Latest);
        match self.fetch("ValueSet", reference, version, package) {
            Some((resource, _)) => Ok(Some(self.read_value_set(&resource))),
            None => self.find_value_set_elsewhere(&versioned(reference, version)),
        }
    }

    fn find_value_set_elsewhere(&self, reference: &str) -> Answered<Option<Arc<ValueSet>>> {
        if let Some(vs) = self.state.lock().unwrap().implicit.get(reference) {
            return Ok(Some(vs.clone()));
        }
        if let Some(vs) = implicit::value_set(reference, &self.parameters) {
            let vs = Arc::new(vs);
            self.state.lock().unwrap().implicit.insert(reference.to_string(), vs.clone());
            return Ok(Some(vs));
        }
        let found = self.find_on_server("ValueSet", reference)?;
        Ok(found.map(|r| self.read_value_set(&r)))
    }

    pub fn find_value_set_on_server(&self, reference: &str) -> Answered<Option<Resource>> {
        self.find_on_server("ValueSet", reference)
    }

    /// Finds a code system among those loaded, then on the server. Java never uses the content of
    /// one from a server to validate codes.
    pub fn find_code_system(
        &self,
        system: &str,
        rule: Rule,
        version: Option<&str>,
    ) -> Answered<Option<Arc<CodeSystem>>> {
        if let Some(cs) = self.fetch_plain_code_system(system, rule, version, None) {
            return Ok(Some(cs));
        }
        self.find_on_server("CodeSystem", &versioned(system, version))?;
        Ok(self.fetch_plain_code_system(system, rule, version, None))
    }

    fn find_on_server(&self, resource_type: &'static str, canonical: &str) -> Answered<Option<Resource>> {
        // What takes the place of a refused definition would stay in the context.
        if is_refused() {
            return Ok(None);
        }
        let (source, node) = match self.server.find(resource_type, canonical) {
            Ok(Some((source, Some(node)))) => (source, node),
            Ok(None) | Err(ServerError::Failed { .. }) => return Ok(None),
            Ok(Some((_, None))) => {
                // JAVA-BUG(implicit-value-set-with-ecl): a value set that the server knows by its URL, but nobody here
                // (one with ECL), counts as found and is null, and the text of the exception stands in some messages.
                // Right would be to go on without its content, and to ask the server about its codes.
                return Err(TerminologyError::Fatal(NO_CONTENT.into()));
            }
            Err(ServerError::NotRecorded(what)) => return Err(TerminologyError::NotRecorded(what)),
        };
        if resource_type == "ValueSet" {
            self.state.lock().unwrap().sources.insert(find_key(&node), (node.clone(), source));
        }
        // From now on it is found like any other resource.
        self.context.add_found(node.clone());
        Ok(Some(Resource { node, package: None }))
    }

    /// Whether codes from a system can be validated, and by whom.
    pub fn system_support(&self, system: &str, version: Option<&str>) -> SystemSupport {
        let full = versioned(system, version);
        let internal = SystemSupport {
            supported: true,
            server: Some("internal".into()),
            test_version: Some("1.9.0".into()),
            reason: None,
        };
        let registered = || self.context.registered_system(&full).map(|(r, unread)| self.read_code_system(&r, unread));
        if self.context.has("CodeSystem", &full)
            && registered().is_some_and(|cs| cs.content != Some(Content::NotPresent))
        {
            return internal;
        }
        if self.fetch_code_system(system, Rule::Default, version, None).is_some_and(|cs| cs.is_usable()) {
            return internal;
        }
        let example = ["http://example.org", "http://acme.com", "http://hl7.org/fhir/valueset-"];
        if example.iter().any(|e| system.starts_with(e)) || self.is_offline() {
            return SystemSupport::default();
        }
        let Ok(server) = self.server.choose(&Route { systems: &[full.clone()], ..Route::default() }) else {
            // From here on Java runs as if it had no server.
            self.state.lock().unwrap().given_up = true;
            return SystemSupport::default();
        };
        let supported = self.server.declaration_by(&server, &full).is_some();
        SystemSupport {
            supported,
            test_version: self.server.test_version(&server),
            server: Some(server),
            reason: (!supported).then(|| "The server does not support this code system".into()),
        }
    }

    // ---- validating codes

    /// The key for an answer about these. In a folder it has to tell all definitions that a server is sent: a later run may have
    /// others of the same URL and version.
    fn complete(&self, token: Token, vs: Option<&ValueSet>, systems: &[Option<&str>]) -> Token {
        if !self.server.keeps_for_later() {
            return token;
        }
        let token = match vs {
            Some(vs) => self.with_sent(token, vs.digest(), |p| self.add_dependents(p, vs, None)),
            None => token,
        };
        systems.iter().flatten().fold(token, |t, s| {
            let key = content::of_node(&string(*s));
            self.with_sent(t, &key, |p| self.add_code_system(p, Some(s), Rule::Default, None, None))
        })
    }

    fn with_sent(&self, token: Token, key: &Digest, add: impl Fn(&mut Parameters) -> Result<(), String>) -> Token {
        let key = (self.context.generation(), *key);
        let known = self.state.lock().unwrap().sent_with.get(&key).copied();
        let sent = known.unwrap_or_else(|| {
            let mut parameters = Parameters::default();
            // If this fails, there is no request, and no answer to keep.
            let _ = add(&mut parameters);
            let nodes: Vec<&Node> = parameters.iter().filter_map(|p| if let ParameterContent::Resource(n) = &p.content { Some(&**n) } else { None }).collect();
            let digest = (!nodes.is_empty()).then(|| content::of_all(nodes));
            self.state.lock().unwrap().sent_with.insert(key, digest);
            digest
        });
        match sent {
            Some(d) => token.with(&d),
            None => token,
        }
    }

    /// Retain proven answers, discarding transient routing, provisional, and unsupported-system state.
    pub fn reset_incomplete_run(&self) {
        let mut state = self.state.lock().unwrap();
        let answers = std::mem::take(&mut state.answers);
        *state = State { answers, ..State::default() };
    }

    fn stored(&self, token: &Token) -> Option<Answer> {
        let own = {
            let mut state = self.state.lock().unwrap();
            if let Some(answer) = state.provisional.get(token) {
                return Some(answer.clone());
            }
            state.answers.get(token)
        };
        own.map(|k| k.answer).or_else(|| self.server.stored(token))
    }

    /// Keeps an answer for this run. Those of a server are for later ones as well, except that it was away.
    fn store(&self, token: Token, answer: Answer, by_server: bool) {
        self.keep(token, Kept { answer, is_whole: true }, by_server);
    }

    fn keep(&self, token: Token, kept: Kept, by_server: bool) {
        if !self.server.keeps_answers() || is_refused() {
            return;
        }
        if self.server.gap_epoch() != 0 {
            self.state.lock().unwrap().provisional.insert(token, kept.answer);
            return;
        }
        if by_server {
            self.server.keep(&token, &kept.answer);
        }
        let (len, capacity) = self.state.lock().unwrap().answers.room();
        crate::budget::look_for_table::<(Token, Kept)>(len, capacity);
        self.state.lock().unwrap().answers.insert(token, kept);
    }

    fn stored_validation(&self, token: &Token) -> Option<ValidationResult> {
        match self.stored(token)? {
            Answer::Validation(v) => Some(v.from_cache()),
            _ => None,
        }
    }

    fn store_validation(&self, token: Token, result: &ValidationResult, by_server: bool) {
        let (answer, is_whole) = (Answer::Validation(Arc::new(result.from_cache())), result.is_kept_whole());
        self.keep(token, Kept { answer, is_whole }, by_server);
    }

    /// Validates a code of a known system, optionally in a value set. Unlike those of
    /// [`Terminology::validate_coding`], the paths in the issues are relative to the code. (Java's
    /// `validateCode(options, system, version, code, display)` is `validate_coding` without a value
    /// set.)
    pub fn validate_code(
        &self,
        options: &ValidationOptions,
        code: &Coding,
        vs: Option<&Arc<ValueSet>>,
    ) -> Answered<ValidationResult> {
        // Java marks the paths of this form of request, and then removes the mark.
        let mut result = self.validate_coding_at(options, "$", code, vs, Some(&[]))?;
        result.trim_path("$");
        Ok(result)
    }

    /// Validates the value of a `code` element, whose system comes from the value set.
    pub fn validate_plain_code(
        &self,
        options: &ValidationOptions,
        code: &str,
        vs: Option<&Arc<ValueSet>>,
    ) -> Answered<ValidationResult> {
        let mut options = options.copy();
        options.guess_system = true;
        self.validate_coding(&options, &Coding::new(None, None, Some(code)), vs)
    }

    pub fn validate_coding(
        &self,
        options: &ValidationOptions,
        code: &Coding,
        vs: Option<&Arc<ValueSet>>,
    ) -> Answered<ValidationResult> {
        self.validate_coding_at(options, "Coding", code, vs, Some(&[]))
    }

    /// `containers` are the resources around the coding, for code systems contained in them.
    pub fn validate_coding_in(
        &self,
        options: &ValidationOptions,
        code: &Coding,
        vs: Option<&Arc<ValueSet>>,
        containers: &[Arc<Node>],
    ) -> Answered<ValidationResult> {
        self.validate_coding_at(options, "Coding", code, vs, Some(containers))
    }

    fn validate_coding_at(
        &self,
        options: &ValidationOptions,
        path: &str,
        code: &Coding,
        vs: Option<&Arc<ValueSet>>,
        containers: Option<&[Arc<Node>]>,
    ) -> Answered<ValidationResult> {
        vs.map_or(Ok(()), |v| v.check_systems()).map_err(TerminologyError::Fatal)?;
        let token = cache::coding_token(options, code, vs.map(|v| &**v), &self.parameters_json, path, containers);
        let token = self.complete(token, vs.map(|v| &**v), &[code.system.as_deref()]);
        let vs = vs.map(|v| v.once_asked_for(true));
        let vs = vs.as_ref();
        let system = code.system.as_deref();
        let key = system.map(|s| versioned(s, code.version.as_deref()));
        if let Some(result) = self.stored_validation(&token) {
            self.note_unsupported(&result, code);
            return Ok(result);
        }
        let mut local = Local::default();
        if options.use_client {
            let to_server = options.use_server && self.server.is_connected();
            let attempt = || {
                let vs = vs.cloned();
                let mut checker =
                    Checker::new(self, options, vs, containers, Vec::new(), true, to_server)
                        .map_err(|e| (e, JavaSet::new()))?;
                checker.unknown_systems = Some(JavaSet::new());
                checker.set_source();
                if system.is_some_and(is_server_side) {
                    return Ok((None, JavaSet::new()));
                }
                let code = Coding { reported: false, ..code.clone() };
                let result = checker.validate_coding(path, code);
                let unknown = checker.unknown_systems.unwrap_or_default();
                match result {
                    Ok(r) => Ok((Some(r), unknown)),
                    Err(e) => Err((e, unknown)),
                }
            };
            match attempt() {
                Ok((Some(result), _)) => {
                    self.store_validation(token, &result, false);
                    return Ok(result);
                }
                Ok((None, _)) => {}
                Err((failure, unknown)) => {
                    local.unknown_systems = unknown;
                    if let Some(refused) = local.note(failure, true)? {
                        return Ok(refused);
                    }
                }
            }
        }
        let (error, warning) = (local.error.clone(), local.warning.clone());
        let failed = local.failed;
        let null = || "null".to_string();
        if !self.server.is_connected() {
            if failed && error.is_some() {
                let mut unknown = None;
                let (severity, class) = if !local.unknown_systems.is_empty() {
                    unknown = Some(std::mem::take(&mut local.unknown_systems));
                    (Severity::Error, ErrorClass::CodeSystemUnsupported)
                } else if local.class == Some(ErrorClass::InternalError) {
                    (Severity::Fatal, ErrorClass::InternalError)
                } else if error.as_deref() == Some("No_Service") {
                    (Severity::Error, ErrorClass::NoService)
                } else {
                    (Severity::Error, ErrorClass::Unknown)
                };
                let message = error.unwrap_or_else(null);
                let mut r = ValidationResult::error(severity, message, Some(class), local.issues);
                r.unknown_systems = unknown;
                return Ok(r);
            }
            if let Some(w) = warning {
                return Ok(blocked(Severity::Warning, Some(w), local.issues));
            }
        }
        let give_up = |local: Local| match local.warning {
            Some(w) => blocked(Severity::Warning, Some(w), local.issues),
            None => blocked(Severity::Error, local.error, local.issues),
        };
        if !options.use_server {
            return Ok(give_up(local));
        }
        if options.use_client && (error.is_some() || warning.is_some()) {
            let other = system.and_then(|s| self.fetch_any(s)).filter(|(k, _)| k != "CodeSystem");
            if other.is_some() {
                return Ok(give_up(local));
            }
        }
        // JAVA-BUG(unknown-system-only-once): a system that the server did not know is not asked about again, and only
        // the first of its messages is given again. Right would be to keep all of them. Between files ours forgets it.
        if key.as_ref().is_some_and(|k| self.state.lock().unwrap().unsupported.get(k).is_some()) {
            if let (None, Some(w)) = (vs, &warning) {
                return Ok(unknown_system_warning(w));
            }
            let id = "UNKNOWN_CODESYSTEM";
            let text = msg!(id, system);
            let issue = Issue::new(Severity::Error, "not-found", text.clone()).tx("not-found");
            crate::budget::push(&mut local.issues, issue.at(Some(format!("{path}.system"))));
            let class = Some(ErrorClass::CodeSystemUnsupported);
            return Ok(ValidationResult::error(Severity::Error, text, class, local.issues));
        }
        if self.is_offline() {
            let id = "Error_validating_code_running_without_terminology_services";
            let text = msg!(id, code.code.clone(), system);
            let class = Some(ErrorClass::NoService);
            return Ok(ValidationResult::error(Severity::Error, text, class, local.issues));
        }

        let mut systems = self.relevant_systems(vs.map(|v| &**v))?;
        see_system(&mut systems, code);
        let server = self.choose(&systems, vs, false, language_of(options))?;
        vs.map_or(Ok(()), |v| v.check_operators()).map_err(TerminologyError::Fatal)?;
        let mut parameters = Parameters::default();
        if options.guess_system {
            parameters.add("inferSystem", Value::boolean(true));
            if let Some(c) = &code.code {
                parameters.add("code", Value::code(c));
            }
        } else {
            parameters.add("coding", Value::new("Coding", code.to_send(self.server.is_older(&server))));
        }
        add_options(options, &mut parameters);
        let mut is_lasting = true;
        let mut r = match self.ask_to_validate(vs, parameters, options, &systems, &token, &server) {
            Ok(r) => r,
            Err(ServerError::NotRecorded(what)) => {
                // Java records every answer but one: that the server does not know a system that is
                // unknown here too. It then goes by the local answer.
                let Some(w) = warning.filter(|_| error.is_none()) else {
                    return Err(TerminologyError::NotRecorded(what));
                };
                let class = Some(ErrorClass::CodeSystemUnsupported);
                self.note_unsupported(&ValidationResult::error(Severity::Error, "", class, Vec::new()), code);
                return Ok(unknown_system_warning(&w));
            }
            Err(e @ ServerError::Failed { .. }) => {
                is_lasting = !e.is_passing();
                ValidationResult::error(Severity::Error, e.message(), Some(ErrorClass::ServerError), Vec::new())
            }
        };
        let unsupported = r.error_class == Some(ErrorClass::CodeSystemUnsupported);
        if !r.is_ok() && unsupported && error.as_deref().is_some_and(|e| e != TRY_THE_SERVER) {
            let message = error.clone().unwrap_or_default();
            r = ValidationResult::error(Severity::Error, message, local.class, Vec::new());
        }
        if !r.is_ok() {
            let answer = r.message().unwrap_or_else(null);
            if let Some(e) = &error {
                r.diagnostics = Some(format!("Local Error: {}. Server Error: {answer}", e.java_trim()));
            } else if let (true, Some(w), Some(k)) = (unsupported, &warning, &key) {
                if r.unknown_systems.as_ref().is_some_and(|u| u.contains(k)) {
                    // The server does not know the system either, so the local answer stands.
                    self.note_unsupported(&r, code);
                    return Ok(unknown_system_warning(w));
                }
            }
        }
        self.note_unsupported(&r, code);
        self.store_validation(token, &r, is_lasting);
        Ok(r)
    }

    /// Validates a CodeableConcept: one valid coding is enough. Marks codings that have been
    /// reported to have no system.
    pub fn validate_concept(
        &self,
        options: &ValidationOptions,
        code: &mut CodeableConcept,
        vs: Option<&Arc<ValueSet>>,
    ) -> Answered<ValidationResult> {
        vs.map_or(Ok(()), |v| v.check_systems()).map_err(TerminologyError::Fatal)?;
        let token = cache::concept_token(options, code, vs.map(|v| &**v), &self.parameters_json);
        // Java knows a value set without a version by its codes only, so for another one with the same codes it has this answer.
        if let Some((_, answer)) = code.asked.iter().find(|(question, _)| *question == token.request) {
            return Ok(answer.clone());
        }
        let question = token.request.clone();
        let answer = self.validate_concept_by(token, options, code, vs)?;
        if self.server.keeps_answers() {
            code.asked.push((question, answer.from_cache()));
        }
        Ok(answer)
    }

    fn validate_concept_by(
        &self,
        token: Token,
        options: &ValidationOptions,
        code: &mut CodeableConcept,
        vs: Option<&Arc<ValueSet>>,
    ) -> Answered<ValidationResult> {
        let systems: Vec<_> = code.codings.iter().map(|c| c.system.as_deref()).collect();
        let token = self.complete(token, vs.map(|v| &**v), &systems);
        let vs = vs.map(|v| v.once_asked_for(false));
        let vs = vs.as_ref();
        if let Some(result) = self.stored_validation(&token) {
            return Ok(result);
        }
        let mut local = Local::default();
        let mut marks = false;
        if options.use_client {
            let to_server = options.use_server && self.server.is_connected();
            let made = Checker::new(self, options, vs.cloned(), None, Vec::new(), false, to_server);
            let (result, unknown) = match made {
                Err(e) => (Err(e), JavaSet::new()),
                Ok(mut checker) => {
                    checker.unknown_systems = Some(JavaSet::new());
                    checker.set_source();
                    let marked = |c: &CodeableConcept| c.codings.iter().filter(|c| c.reported).count();
                    let before = marked(code);
                    let result = checker.validate_concept("CodeableConcept", code);
                    marks = marked(code) != before;
                    (result, checker.unknown_systems.unwrap_or_default())
                }
            };
            match result {
                Ok(result) => {
                    // Who gets a kept answer does not find the marks.
                    let is_whole = !marks && result.is_kept_whole();
                    self.keep(token, Kept { answer: Answer::Validation(Arc::new(result.from_cache())), is_whole }, false);
                    return Ok(result);
                }
                Err(failure) => {
                    local.unknown_systems = unknown;
                    if let Some(refused) = local.note(failure, false)? {
                        return Ok(refused);
                    }
                }
            }
        }
        if !self.server.is_connected() {
            if let Some(e) = local.error {
                let (severity, class) = if !local.unknown_systems.is_empty() {
                    (Severity::Error, ErrorClass::CodeSystemUnsupported)
                } else if local.class == Some(ErrorClass::InternalError) {
                    (Severity::Fatal, ErrorClass::InternalError)
                } else {
                    (Severity::Error, ErrorClass::Unknown)
                };
                let mut r = ValidationResult::error(severity, e, Some(class), local.issues);
                let unknown = local.unknown_systems;
                r.unknown_systems = (!unknown.is_empty()).then_some(unknown);
                return Ok(r);
            }
            if let Some(w) = local.warning {
                return Ok(blocked(Severity::Warning, Some(w), local.issues));
            }
        }
        if !options.use_server {
            let text = "Unable to validate code without using server";
            let class = Some(ErrorClass::BlockedByOptions);
            return Ok(ValidationResult::error(Severity::Warning, text, class, Vec::new()));
        }
        if self.is_offline() {
            let text = "Error validating code: running without terminology services";
            let class = Some(ErrorClass::NoService);
            return Ok(ValidationResult::error(Severity::Error, text, class, Vec::new()));
        }
        let mut systems = self.relevant_systems(vs.map(|v| &**v))?;
        for c in &code.codings {
            see_system(&mut systems, c);
        }
        let server = self.choose(&systems, vs, false, language_of(options))?;
        vs.map_or(Ok(()), |v| v.check_operators()).map_err(TerminologyError::Fatal)?;
        let mut parameters = Parameters::default();
        parameters.add("codeableConcept", Value::new("CodeableConcept", code.to_send(self.server.is_older(&server))));
        add_options(options, &mut parameters);
        let mut is_lasting = true;
        let r = match self.ask_to_validate(vs, parameters, options, &systems, &token, &server) {
            Ok(r) => r,
            Err(ServerError::NotRecorded(what)) => return Err(TerminologyError::NotRecorded(what)),
            Err(e @ ServerError::Failed { .. }) => {
                is_lasting = !e.is_passing();
                let message = e.message().to_string();
                let issues = vec![Issue::new(Severity::Error, "exception", message.clone())];
                let mut r = ValidationResult::from_issues(Some(Severity::Error), Some(message), issues);
                r.error_class = Some(ErrorClass::ServerError);
                r
            }
        };
        self.store_validation(token, &r, is_lasting);
        Ok(r)
    }

    /// Validates several codings with one request for those that need a server.
    pub fn validate_batch(
        &self,
        options: &ValidationOptions,
        codes: &[Coding],
        vs: Option<&Arc<ValueSet>>,
    ) -> Answered<Vec<ValidationResult>> {
        let set = vs.map(|v| &**v);
        set.map_or(Ok(()), |v| v.check_systems()).map_err(TerminologyError::Fatal)?;
        let tokens: Vec<Token> = codes
            .iter()
            .map(|c| {
                let token = cache::coding_token(options, c, set, &self.parameters_json, "Coding", None);
                self.complete(token, set, &[c.system.as_deref()])
            })
            .collect();
        let mut results: Vec<Option<ValidationResult>> =
            tokens.iter().map(|t| self.stored_validation(t)).collect();
        let to_server = options.use_server && self.server.is_connected();
        if options.use_client {
            for (i, code) in codes.iter().enumerate() {
                if results[i].is_some() {
                    continue;
                }
                let made = Checker::new(self, options, vs.cloned(), None, Vec::new(), false, to_server);
                let result = made.and_then(|mut checker| {
                    checker.set_source();
                    checker.validate_coding("Coding", Coding { reported: false, ..code.clone() })
                });
                results[i] = match result {
                    Ok(r) => {
                        self.store_validation(tokens[i].clone(), &r, false);
                        Some(r)
                    }
                    Err(Failure::Abort(e)) => return Err(e),
                    Err(Failure::Checker { .. }) if to_server => None,
                    // Any other failure gets the answer the code would get by itself.
                    Err(_) => Some(self.validate_coding_at(options, "Coding", code, vs, None)?),
                };
            }
        }
        let mut open = Vec::new();
        for (i, code) in codes.iter().enumerate() {
                if results[i].is_some() {
                    continue;
                }
            let system = code.system.as_deref();
            let key = system.map(|s| versioned(s, code.version.as_deref()));
            let known = |k: &String| self.state.lock().unwrap().unsupported.get(k).is_some();
            results[i] = if !options.use_server {
                Some(blocked(Severity::Warning, None, Vec::new()))
            } else if key.as_ref().is_some_and(known) {
                let text = msg!("UNKNOWN_CODESYSTEM", system);
                let issue = Issue::new(Severity::Error, "not-found", text.clone()).tx("not-found");
                let issues = vec![issue.at(Some("Coding.system".into()))];
                let class = Some(ErrorClass::CodeSystemUnsupported);
                Some(ValidationResult::error(Severity::Error, text, class, issues))
            } else if self.is_offline() {
                let id = "Error_validating_code_running_without_terminology_services";
                let text = msg!(id, code.code.clone(), system);
                let class = Some(ErrorClass::NoService);
                Some(ValidationResult::error(Severity::Error, text, class, Vec::new()))
            } else {
                open.push(i);
                None
            };
        }
        if !open.is_empty() {
            self.ask_batch(options, codes, vs, &tokens, &open, &mut results)?;
        }
        Ok(results.into_iter().map(|r| r.expect("every code has a result by now")).collect())
    }

    fn ask_batch(
        &self,
        options: &ValidationOptions,
        codes: &[Coding],
        vs: Option<&Arc<ValueSet>>,
        tokens: &[Token],
        open: &[usize],
        results: &mut [Option<ValidationResult>],
    ) -> Answered<()> {
        let mut systems = self.relevant_systems(vs.map(|v| &**v))?;
        let mut batch = Parameters::default();
        if let Some(url) = vs.and_then(|v| v.meta.url.as_deref()) {
            batch.add("url", Value::string(url));
        }
        for i in open {
            let code = &codes[*i];
            let mut one = Parameters::default();
            if options.guess_system {
                one.add("inferSystem", Value::boolean(true));
                one.add("code", Value::code(code.code.as_deref().unwrap_or_default()));
            } else {
                one.add("coding", Value::new("Coding", code.to_node()));
            }
            for p in self.parameters.iter() {
                if !one.has(&p.name) {
                    one.0.push(p.clone());
                }
            }
            add_options(options, &mut one);
            batch.add_resource("validation", Arc::new(one.to_node()));
            // Java names the system both without and with its version.
            if let Some(s) = &code.system {
                systems.add(s.clone());
            }
            see_system(&mut systems, code);
        }
        let operation = match vs {
            Some(_) => Operation::BatchValidateInValueSet,
            None => Operation::BatchValidateInCodeSystem,
        };
        let server = self.choose(&systems, vs, false, language_of(options))?;
        let systems: Vec<String> = systems.iter().map(str::to_string).collect();
        let reply = self.server.ask_validation(&Request {
            server: &server,
            operation,
            parameters: &batch.to_node(),
            value_set: None,
            systems: &systems,
            token: Some(&tokens[open[0]]),
        });
        let fatal = |e| Err(TerminologyError::Fatal(e));
        let reply = match reply {
            Ok(Some(r)) => r,
            Ok(None) => {
                // Separate undecided batch members from decisive siblings.
                for &i in open {
                    results[i] = Some(self.validate_code(options, &codes[i], vs)?);
                }
                return Ok(());
            }
            Err(ServerError::NotRecorded(what)) => return Err(TerminologyError::NotRecorded(what)),
            Err(ServerError::Failed { message, .. }) => return fatal(message),
        };
        let answers = reply.body.list("parameter").iter();
        let answers: Vec<&Node> =
            answers.filter(|p| p.str_at("name") == Some("validation")).collect();
        if answers.len() != open.len() {
            let id = "TX_SERVER_BATCH_RESPONSE_SIZE";
            return fatal(msg!(id, &reply.address, answers.len(), open.len()));
        }
        for (n, (i, answer)) in open.iter().zip(answers).enumerate() {
            let body = answer.get("resource").filter(|r| !is_without_content(r));
            let Some(body) = body.filter(|b| b.str_at("resourceType") == Some("Parameters")) else {
                let issues = match body.filter(|b| b.str_at("resourceType") == Some("OperationOutcome")) {
                    Some(outcome) => issues_of(outcome).map_err(TerminologyError::Fatal)?,
                    None => Vec::new(),
                };
                let texts: Vec<String> = issues.iter().map(|i| format!("{}: {}", i.severity.code(), i.text())).collect();
                // As BaseWorkerContext.getResponseText has it.
                let text = if texts.is_empty() { "Todo".into() } else { texts.join(", ") };
                results[*i] = Some(ValidationResult::error(Severity::Error, text, None, Vec::new()));
                continue;
            };
            check_batch_answer(&reply.address, n, &codes[*i], body)?;
            let r = read_validation(body, None, &reply.address).map_err(TerminologyError::Fatal)?;
            self.store_validation(tokens[*i].clone(), &r, true);
            results[*i] = Some(r);
        }
        Ok(())
    }

    /// Remembers that the server does not know a system, so as not to ask again.
    fn note_unsupported(&self, result: &ValidationResult, code: &Coding) {
        let unsupported = result.error_class == Some(ErrorClass::CodeSystemUnsupported);
        let Some(system) = code.system.as_deref().filter(|_| unsupported) else { return };
        if code.version.is_none() && self.fetch_code_system(system, Rule::Default, None, None).is_none() {
            self.state.lock().unwrap().unsupported.insert(system.to_string(), ());
        }
    }

    // ---- requests to a server

    /// The code systems a value set uses, directly or through imports.
    fn relevant_systems(&self, vs: Option<&ValueSet>) -> Answered<JavaSet> {
        let mut systems = JavaSet::new();
        if let Some(vs) = vs {
            self.see_systems(&mut systems, vs, &mut HashSet::new(), 0)?;
        }
        Ok(systems)
    }

    /// `seen` has the value sets that need no second look. Java follows one that includes itself until its stack is full.
    fn see_systems(&self, systems: &mut JavaSet, vs: &ValueSet, seen: &mut HashSet<usize>, depth: usize) -> Answered<()> {
        if depth > MAX_IMPORTS {
            return Err(too_many_imports(vs));
        }
        for i in vs.includes().iter().chain(vs.excludes()) {
            if let Some(s) = &i.system {
                systems.add(versioned(s, i.version.as_deref()));
            }
            for r in &i.value_sets {
                let Some(url) = &r.url else {
                    systems.add(UNRESOLVED);
                    continue;
                };
                if let Some(vs) = self.find_value_set(url, i.rule.clone().map_err(TerminologyError::Fatal)?, None)? {
                    if seen.insert(Arc::as_ptr(&vs) as usize) {
                        self.see_systems(systems, &vs, seen, depth + 1)?;
                    }
                    continue;
                }
                let known = ["http://snomed.info/sct", "http://loinc.org"];
                let known = known.into_iter().find(|s| url.starts_with(s));
                systems.add(known.unwrap_or(UNRESOLVED));
            }
        }
        Ok(())
    }

    fn ask_to_validate(
        &self,
        vs: Option<&Arc<ValueSet>>,
        parameters: Parameters,
        options: &ValidationOptions,
        systems: &JavaSet,
        token: &Token,
        server: &str,
    ) -> Result<ValidationResult, ServerError> {
        self.expand_for_snapshots(server);
        let failed = |message| ServerError::Failed { message, status: None, outcome: None };
        let parameters = self.validation_parameters(vs, parameters, options, systems, server).map_err(failed)?;
        let systems: Vec<String> = systems.iter().map(str::to_string).collect();
        let Some(reply) = self.server.ask_validation(&Request {
            server,
            operation: match vs {
                Some(_) => Operation::ValidateCodeInValueSet,
                None => Operation::ValidateCodeInCodeSystem,
            },
            parameters: &parameters.to_node(),
            value_set: vs.map(|v| v.versioned_url()),
            systems: &systems,
            token: Some(token),
        })? else {
            return Ok(ValidationResult::error(Severity::Warning, "Offline terminology evidence incomplete", Some(ErrorClass::NoService), Vec::new()));
        };
        read_validation(&reply.body, vs.map(|v| v.url()), &reply.address).map_err(failed)
    }

    /// The server for a question about these systems.
    fn choose(
        &self,
        systems: &JavaSet,
        vs: Option<&Arc<ValueSet>>,
        expand: bool,
        language: Option<&str>,
    ) -> Answered<String> {
        let systems: Vec<String> = systems.iter().map(str::to_string).collect();
        self.server.choose(&self.route(&systems, vs, expand, language)).map_err(TerminologyError::Fatal)
    }

    fn route<'a>(
        &self,
        systems: &'a [String],
        vs: Option<&'a Arc<ValueSet>>,
        expand: bool,
        language: Option<&'a str>,
    ) -> Route<'a> {
        let source = vs.and_then(|v| Some(self.state.lock().unwrap().sources.get(&find_key(&v.node))?.1.clone()));
        Route { systems, value_set: vs.map(|v| &**v), source, expand, language }
    }

    /// Adds the value set, and whatever else the server may not have, to a request.
    fn validation_parameters(
        &self,
        vs: Option<&Arc<ValueSet>>,
        mut parameters: Parameters,
        options: &ValidationOptions,
        systems: &JavaSet,
        server: &str,
    ) -> Result<Parameters, String> {
        if let Some(vs) = vs {
            if options.value_set_as_url || vs.sent_by_url {
                parameters.add("url", Value::uri(vs.url()));
            } else if vs.compose.is_some() && vs.expansion.is_some() {
                let mut n = (*vs.node).clone();
                remove(&mut n, "expansion");
                let sent = as_sent(&vs.meta, &Arc::new(n));
                parameters.add_resource("valueSet", sent.clone());
                if !self.server.has_kept(server, &sent) {
                    // JAVA-BUG(value-set-loses-its-package): the copy that is made to remove the expansion does not know
                    // its package, so what it imports is not looked for among the packages that this one depends on.
                    // Right would be to copy the package too.
                    let copy = ValueSet::from_node(vs.node.clone(), None);
                    self.add_dependents(&mut parameters, &copy, Some(server))?;
                    return self.with_settings(parameters, options, systems, server);
                }
            } else {
                parameters.add_resource("valueSet", as_sent(&vs.meta, &vs.node));
            }
            self.add_dependents(&mut parameters, vs, Some(server))?;
        }
        self.with_settings(parameters, options, systems, server)
    }

    /// Adds the code systems and what this context always sends.
    fn with_settings(
        &self,
        mut parameters: Parameters,
        options: &ValidationOptions,
        systems: &JavaSet,
        server: &str,
    ) -> Result<Parameters, String> {
        for s in systems.iter() {
            self.add_code_system(&mut parameters, Some(s), Rule::Default, None, Some(server))?;
        }
        let mut default_language = None;
        for p in self.parameters.iter() {
            if p.name == "defaultDisplayLanguage" {
                default_language = p.text().map(str::to_string);
            } else if p.name == "displayLanguage" && parameters.has("displayLanguage") {
                if let Some(v) = p.value() {
                    parameters.set("displayLanguage", v.clone());
                }
            } else if !parameters.iter().any(|t| t.replaces(p)) {
                parameters.0.push(p.clone());
            }
        }
        if let Some(l) = default_language.filter(|_| !parameters.has("displayLanguage")) {
            parameters.add("displayLanguage", Value::code(&l));
        }
        if options.display_warnings {
            parameters.add("mode", Value::string("lenient-display-validation"));
        }
        parameters.add("diagnostics", Value::boolean(true));
        Ok(parameters)
    }

    /// Adds what a value set refers to: supplements, other value sets, and code systems, but not those that the server has.
    fn add_dependents(&self, parameters: &mut Parameters, vs: &ValueSet, server: Option<&str>) -> Result<(), String> {
        for s in &vs.supplements {
            if let Some(cs) = self.fetch_plain_code_system(&s.url, s.rule.clone()?, None, None) {
                self.add_resource(parameters, &cs);
            }
        }
        for i in vs.includes().iter().chain(vs.excludes()) {
            for r in &i.value_sets {
                let Some(url) = &r.url else { continue };
                let imported = self.fetch_value_set(url, r.rule.clone()?, None, Some(vs));
                let Some(imported) = imported.filter(|v| !v.sent_by_url) else { continue };
                if !has_resource(parameters, &imported.versioned_url()) {
                    parameters.add_resource("tx-resource", as_sent(&imported.meta, &imported.node));
                    self.add_dependents(parameters, &imported, server)?;
                }
            }
            self.add_code_system(parameters, i.system.as_deref(), i.rule.clone()?, Some(vs), server)?;
        }
        Ok(())
    }

    fn add_code_system(
        &self,
        parameters: &mut Parameters,
        system: Option<&str>,
        rule: Rule,
        referrer: Option<&ValueSet>,
        server: Option<&str>,
    ) -> Result<(), String> {
        let Some(system) = system else { return Ok(()) };
        if let Some(cs) = self.fetch_plain_code_system(system, rule, None, referrer) {
            if cs.is_usable() && !server.is_some_and(|s| self.server_has(s, &cs)) {
                self.add_resource(parameters, &cs);
            }
            for s in self.supplements_of(&cs)? {
                self.add_resource(parameters, &s);
            }
        }
        // Again by the reference itself: the version may be one we do not have.
        for s in self.supplements(system, None, None)? {
            self.add_resource(parameters, &s);
        }
        if system.contains('!') {
            return Ok(());
        }
        let fixes = ["system-version", "force-system-version", "default-system-version"];
        let is_fixed = |p: &&Parameter| fixes.contains(&&*p.name);
        let fixed = parameters.iter().filter(is_fixed).filter_map(Parameter::text);
        let fixed = { fixed }.find(|t| t.starts_with(system)).map(str::to_string);
        if let Some(f) = fixed {
            for s in self.supplements(&f, None, None)? {
                self.add_resource(parameters, &s);
            }
        }
        Ok(())
    }

    fn add_resource(&self, parameters: &mut Parameters, cs: &CodeSystem) {
        if cs.node.is_none() || cs.from_server || has_resource(parameters, &cs.versioned_url()) {
            return;
        }
        if let Some(node) = cs.whole() {
            parameters.add_resource("tx-resource", as_sent(&cs.meta, &node));
        }
    }

    /// Whether the server lists this version of a code system from a package.
    fn server_has(&self, server: &str, cs: &CodeSystem) -> bool {
        cs.version().is_some()
            && cs.meta.package.is_some()
            && self
                .server
                .declaration_by(server, &cs.versioned_url())
                .is_some_and(|d| d.content.as_deref() != Some("example"))
    }

    // ---- expansion

    /// Expands a value set, with the limit Java sets for itself unless the parameters give one.
    pub fn expand(&self, options: &ExpansionOptions, vs: &Arc<ValueSet>) -> Answered<ExpansionOutcome> {
        self.expand_with(options, vs, &self.parameters, false)
    }

    /// Expands a value set to at most `count` codes.
    pub fn expand_to(
        &self,
        options: &ExpansionOptions,
        vs: &Arc<ValueSet>,
        count: i64,
    ) -> Answered<ExpansionOutcome> {
        let mut parameters = self.parameters.clone();
        parameters.add("count", Value::integer(count));
        self.expand_with(options, vs, &parameters, false)
    }

    pub fn expand_with(
        &self,
        options: &ExpansionOptions,
        vs: &Arc<ValueSet>,
        request: &Parameters,
        no_limits: bool,
    ) -> Answered<ExpansionOutcome> {
        let mut parameters = self.parameters.clone();
        for p in request.iter() {
            let replaced = parameters.0.iter_mut().find(|t| p.replaces(t));
            match replaced.filter(|_| !Parameter::repeats(&p.name)) {
                Some(t) => t.content = p.content.clone(),
                None => parameters.0.push(p.clone()),
            }
        }
        parameters.set("_limit", Value::integer(10000));
        parameters.set("_incomplete", Value::boolean(true));
        if let Some(l) = &options.language {
            parameters.set("displayLanguage", Value::code(l));
        }
        if vs.meta.url.is_none() {
            if vs.expansion.is_some() {
                let value_set = Some(vs.clone());
                return Ok(ExpansionOutcome { value_set, ..Default::default() });
            }
            return Err(TerminologyError::Uncaught(msg!("no_value_set")));
        }
        let vs = &vs.once_asked_for(false);
        if !no_limits && !parameters.has("count") {
            parameters.add("count", Value::integer(EXPANSION_LIMIT));
            parameters.add("offset", Value::integer(0));
        }
        parameters.set("excludeNested", Value::boolean(!options.hierarchical));
        if options.incomplete_ok {
            parameters.set("incomplete-ok", Value::boolean(true));
        }
        let json = compose(&parameters.to_node(), "Parameters");
        let language = options.language.as_deref();
        if let Err(e) = vs.check_systems() {
            return Ok(ExpansionOutcome { error: Some(e), ..Default::default() });
        }
        let token = self.complete(cache::expansion_token(vs, options.hierarchical, language, Some(&json)), Some(vs), &[]);
        if options.cache_ok {
            if let Some(Answer::Expansion(e)) = self.stored(&token) {
                return Ok((*e).clone());
            }
        }
        if let Some(server) = self.server_for_whole(vs)? {
            return self.expand_on_server(&server, vs, parameters, token, None);
        }

        let mut expander = Expander::new(self, Vec::new());
        let mut outcome = expander.expand(vs, &parameters)?;
        if outcome.value_set.is_some() {
            outcome.source = Some(expander.source());
            self.store(token, Answer::Expansion(Arc::new(outcome.clone())), false);
            return Ok(outcome);
        }
        let settled = matches!(
            outcome.error_class,
            Some(ErrorClass::InternalError | ErrorClass::ValueSetUnknown)
        );
        if settled || self.is_offline() || outcome.from_server {
            return Ok(outcome);
        }
        let server = self.choose(&self.relevant_systems(Some(vs))?, Some(vs), true, None)?;
        self.expand_on_server(&server, vs, parameters, token, Some(outcome))
    }

    /// The server to send the whole value set to instead of asking about its includes one by one: if it
    /// excludes codes only a server has, or includes nothing else, and one server can do it all.
    fn server_for_whole(&self, vs: &Arc<ValueSet>) -> Answered<Option<String>> {
        if self.is_offline() || vs.includes().is_empty() {
            return Ok(None);
        }
        let server_side = |i: &Include| {
            i.system.as_deref().is_some_and(|s| {
                let version = i.version.as_deref();
                is_server_side(s)
                    || !self
                        .fetch_code_system(s, i.rule.clone().unwrap_or_default(), version, Some(vs))
                        .is_some_and(|cs| cs.is_usable())
            })
        };
        let whole = |i: &Include| i.value_sets.is_empty() && server_side(i);
        let chosen = vs.excludes().iter().any(server_side) || vs.includes().iter().all(whole);
        if !chosen {
            return Ok(None);
        }
        // An import that cannot be found leaves no server that can do it all.
        let systems = self.relevant_systems(Some(vs))?;
        if systems.contains(UNRESOLVED) || systems.is_empty() {
            return Ok(None);
        }
        let systems: Vec<String> = systems.iter().map(str::to_string).collect();
        Ok(self.server.choose_single(&self.route(&systems, Some(vs), true, None)))
    }

    fn expand_on_server(
        &self,
        server: &str,
        vs: &Arc<ValueSet>,
        mut parameters: Parameters,
        token: Token,
        local: Option<ExpansionOutcome>,
    ) -> Answered<ExpansionOutcome> {
        if let Err(e) = vs.check_operators() {
            return Ok(ExpansionOutcome { error: Some(e), ..Default::default() });
        }
        if self.expand_for_snapshots(server) {
            if let Some(Answer::Expansion(known)) = self.stored(&token) {
                return Ok((*known).clone());
            }
        }
        let systems = self.relevant_systems(Some(vs))?;
        let mut ready = Ok(());
        if vs.sent_by_url {
            parameters.set("url", Value::uri(vs.url()));
        } else {
            ready = self.add_dependents(&mut parameters, vs, Some(server));
            parameters.add_resource("valueSet", as_sent(&vs.meta, &vs.node));
        }
        if ready.is_ok() && self.was_expanded_early(server, vs) {
            // JAVA-BUG(value-set-on-an-stu3-server): the client for STU3 cannot ask for a value set by its URL alone, and
            // is told to when the server has it already. Right would be to send the URL, or the value set again.
            ready = Err(NO_VALUE_SET.into());
        }
        let ready = ready.map_err(|message| ServerError::Failed { message, status: None, outcome: None });
        let mut is_lasting = true;
        let outcome = match ready.and_then(|()| self.ask_to_expand(server, &parameters, &systems, &token)) {
            Ok(mut n) => {
                if n.0.str_at("url").is_none() {
                    set(&mut n.0, "url", string(vs.url()));
                }
                expanded(n)
            }
            Err(ServerError::NotRecorded(what)) => return Err(TerminologyError::NotRecorded(what)),
            Err(e) => {
                is_lasting = !e.is_passing();
                let ServerError::Failed { message, status, outcome } = e else { unreachable!("see above") };
                let mut class = expansion_error_class(status, outcome.as_ref());
                match local {
                    Some(l) => {
                        if class == ErrorClass::Unknown {
                            class = l.error_class.unwrap_or(class);
                        }
                        let error = l.error.as_deref().unwrap_or("null");
                        let text = format!("{error} (and {message})");
                        ExpansionOutcome::failed(text, class, Vec::new(), false)
                    }
                    None => ExpansionOutcome::failed(message, class, Vec::new(), true),
                }
            }
        };
        self.store(token, Answer::Expansion(Arc::new(outcome.clone())), is_lasting);
        Ok(outcome)
    }

    /// Whether Java has asked an STU3 server for this expansion before it validates anything, when it
    /// makes the snapshots that are missing. It does not find the answer again, since it adds the
    /// language to the parameters after that, and then its client fails to ask by URL.
    fn was_expanded_early(&self, server: &str, vs: &ValueSet) -> bool {
        if !self.is_prepared || !self.fhir_version().starts_with("3.0") || !self.server.keeps_resources(server) {
            return false;
        }
        let known = self.state.lock().unwrap().expanded_early.clone();
        let early = known.unwrap_or_else(|| {
            let made = self.context.structures_at_first().filter_map(|s| self.context.completed(s).generated.clone());
            let urls = made.flat_map(|g| g.unchecked.clone()).flat_map(|u| [u.base, u.derived]);
            let sets = urls.filter_map(|u| self.fetch_value_set(&u, Rule::Default, None, None));
            let early: Arc<HashSet<String>> = Arc::new(sets.map(|v| v.versioned_url()).collect());
            if is_for_all() {
                self.state.lock().unwrap().expanded_early = Some(early.clone());
            }
            early
        });
        early.contains(&vs.versioned_url())
    }

    /// Without that, Java makes a snapshot when it is needed, and asks for the value sets of its replaced bindings then. So
    /// it has an answer for later, when an STU3 server that was sent such a value set can no longer be asked for it.
    /// Returns whether there was anything to ask.
    fn expand_for_snapshots(&self, server: &str) -> bool {
        if self.is_prepared || !self.fhir_version().starts_with("3.0") || !self.server.keeps_resources(server) {
            return false;
        }
        let mut has_asked = false;
        let options = ExpansionOptions { cache_ok: true, ..ExpansionOptions::default() };
        let has_codes = |url: &str| {
            let vs = self.fetch_value_set(url, Rule::Default, None, None)?;
            self.expand(&options, &vs).ok()?.value_set
        };
        for b in self.context.unchecked_bindings() {
            if self.state.lock().unwrap().expanded_for.insert((b.base.clone(), b.derived.clone())) {
                // What fails here is only noted in the log by Java.
                let _ = has_codes(&b.base).and_then(|_| has_codes(&b.derived));
                has_asked = true;
            }
        }
        has_asked
    }

    fn ask_to_expand(
        &self,
        server: &str,
        parameters: &Parameters,
        systems: &JavaSet,
        token: &Token,
    ) -> Result<(Node, String), ServerError> {
        let systems: Vec<String> = systems.iter().map(str::to_string).collect();
        let reply = self.server.ask(&Request {
            server,
            operation: Operation::Expand,
            parameters: &parameters.to_node(),
            value_set: None,
            systems: &systems,
            token: Some(token),
        })?;
        Ok((reply.body, reply.address))
    }

    /// Expands one include of a value set on the server.
    pub(super) fn expand_include(
        &self,
        include: &Include,
        hierarchical: bool,
        no_inactive: bool,
    ) -> Answered<ExpansionOutcome> {
        let mut vs = wrap_include(None, None, &include.node, &[]);
        let mut node = (*vs.node).clone();
        if let Some(mut c) = node.get("compose").cloned() {
            set(&mut c, "inactive", boolean(!no_inactive));
            set(&mut node, "compose", c);
        }
        vs = ValueSet::from_node(Arc::new(node), None);
        let token = self.complete(cache::expansion_token(&vs, hierarchical, None, None), Some(&vs), &[]);
        if let Some(Answer::Expansion(e)) = self.stored(&token) {
            return Ok((*e).clone());
        }
        if self.is_offline() {
            let class = ErrorClass::InternalError;
            return Ok(ExpansionOutcome::failed("No server available", class, Vec::new(), true));
        }
        let systems = self.relevant_systems(Some(&vs))?;
        let server = self.choose(&systems, None, true, None)?;
        vs.check_operators().map_err(TerminologyError::Fatal)?;
        let mut parameters = self.parameters.clone();
        parameters.set("includeDefinition", Value::boolean(false));
        parameters.set("excludeNested", Value::boolean(!hierarchical));
        let first = self.add_dependents(&mut parameters, &vs, Some(&server));
        parameters.add("count", Value::integer(EXPANSION_LIMIT));
        parameters.add("offset", Value::integer(0));
        let ready = first.and_then(|()| self.add_dependents(&mut parameters, &vs, Some(&server)));
        let ready = ready.map_err(|message| ServerError::Failed { message, status: None, outcome: None });
        parameters.add_resource("valueSet", as_sent(&vs.meta, &vs.node));
        let mut is_lasting = true;
        let outcome = match ready.and_then(|()| self.ask_to_expand(&server, &parameters, &systems, &token)) {
            Ok(n) => expanded(n),
            Err(ServerError::NotRecorded(what)) => return Err(TerminologyError::NotRecorded(what)),
            Err(e) => {
                is_lasting = !e.is_passing();
                let ServerError::Failed { message, status, outcome } = e else { unreachable!("see above") };
                let class = expansion_error_class(status, outcome.as_ref());
                ExpansionOutcome::failed(message, class, Vec::new(), true)
            }
        };
        self.store(token, Answer::Expansion(Arc::new(outcome.clone())), is_lasting);
        Ok(outcome)
    }

    /// Expands a value set that is not at hand, by its URL.
    pub fn expand_url(&self, options: &ExpansionOptions, url: &str) -> Answered<ExpansionOutcome> {
        if self.is_offline() {
            let id = "Error_expanding_ValueSet_running_without_terminology_services";
            return Ok(ExpansionOutcome::failed(msg!(id), ErrorClass::NoService, Vec::new(), false));
        }
        let mut parameters = self.parameters.clone();
        parameters.add("count", Value::integer(options.max_count));
        parameters.add("url", Value::uri(url));
        parameters.set("_limit", Value::integer(10000));
        parameters.set("_incomplete", Value::boolean(true));
        let json = compose(&parameters.to_node(), "Parameters");
        let language = options.language.as_deref();
        let token = cache::expansion_by_url_token(url, options.hierarchical, language, Some(&json));
        if options.cache_ok {
            if let Some(Answer::Expansion(e)) = self.stored(&token) {
                return Ok((*e).clone());
            }
        }
        parameters.set("excludeNested", Value::boolean(!options.hierarchical));
        let server = match self.server.choose_for(url) {
            Ok(s) => s,
            Err((message, class)) => {
                let outcome = ExpansionOutcome::failed(message, class, Vec::new(), true);
                self.store(token, Answer::Expansion(Arc::new(outcome.clone())), class != ErrorClass::ServerError);
                return Ok(outcome);
            }
        };
        let mut is_lasting = true;
        let outcome = match self.ask_to_expand(&server, &parameters, &JavaSet::new(), &token) {
            Ok(mut n) => {
                if n.0.str_at("url").is_none() {
                    set(&mut n.0, "url", string(url));
                }
                expanded(n)
            }
            Err(ServerError::NotRecorded(what)) => return Err(TerminologyError::NotRecorded(what)),
            Err(e) => {
                is_lasting = !e.is_passing();
                let ServerError::Failed { message, status, outcome } = e else { unreachable!("see above") };
                let class = expansion_error_class(status, outcome.as_ref());
                ExpansionOutcome::failed(message, class, Vec::new(), true)
            }
        };
        self.store(token, Answer::Expansion(Arc::new(outcome.clone())), is_lasting);
        Ok(outcome)
    }

    // ---- other questions

    /// Whether one concept includes another; `None` if that is not known.
    pub fn subsumes(
        &self,
        options: &ValidationOptions,
        parent: &Coding,
        child: &Coding,
    ) -> Answered<Option<bool>> {
        let (Some(a), Some(b)) = (&parent.system, &child.system) else { return Ok(None) };
        let token = cache::subsumes_token(options, parent, child, &self.parameters_json);
        let token = self.complete(token, None, &[Some(a), Some(b)]);
        if let Some(Answer::Subsumes(s)) = self.stored(&token) {
            return Ok(Some(s));
        }
        if options.use_client {
            if let Ok(relation) = subsumption::relation(self, parent, child, "codingA", "codingB") {
                let subsumes = relation.is_subsuming();
                self.store(token, Answer::Subsumes(subsumes), true);
                return Ok(Some(subsumes));
            }
        }
        let unsupported = |s: &String| self.state.lock().unwrap().unsupported.get(s).is_some();
        if self.is_offline() || !options.use_server || unsupported(a) || unsupported(b) {
            return Ok(None);
        }
        let mut parameters = Parameters::default();
        parameters.add("codingA", Value::new("Coding", parent.to_node()));
        parameters.add("codingB", Value::new("Coding", child.to_node()));
        let systems: JavaSet = [a, b].into_iter().cloned().collect();
        let server = self.choose(&systems, None, false, None)?;
        let systems: Vec<String> = systems.iter().map(str::to_string).collect();
        let reply = self.server.ask(&Request {
            server: &server,
            operation: Operation::Subsumes,
            parameters: &parameters.to_node(),
            value_set: None,
            systems: &systems,
            token: Some(&token),
        });
        let reply = match reply {
            Ok(r) => Parameters::read(&r.body),
            Err(ServerError::NotRecorded(what)) => return Err(TerminologyError::NotRecorded(what)),
            Err(ServerError::Failed { .. }) => return Ok(None),
        };
        let subsumes = reply.text("outcome").map(|o| matches!(o, "equivalent" | "subsumes"));
        if let Some(s) = subsumes {
            self.store(token, Answer::Subsumes(s), true);
        }
        Ok(subsumes)
    }

    /// Asks the server for properties of a concept; `None` if nothing is known.
    pub fn lookup_properties(
        &self,
        options: &ValidationOptions,
        system: &str,
        version: Option<&str>,
        code: &str,
        properties: &[&str],
    ) -> Answered<Option<Properties>> {
        let mut names: Vec<&str> = properties.to_vec();
        names.sort_by(|a, b| java::compare(a, b));
        names.dedup();
        if names.is_empty() {
            return Ok(None);
        }
        let token = self.complete(cache::lookup_token(system, version, code, &names), None, &[Some(system)]);
        if let Some(Answer::Properties(p)) = self.stored(&token) {
            return Ok(p);
        }
        let unsupported = self.state.lock().unwrap().unsupported.get(&system.to_string()).is_some();
        if self.is_offline() || !options.use_server || unsupported {
            return Ok(None);
        }
        let mut parameters = Parameters::default();
        parameters.add("system", Value::uri(system));
        if let Some(v) = version {
            parameters.add("version", Value::string(v));
        }
        parameters.add("code", Value::code(code));
        for p in &names {
            parameters.add("property", Value::code(p));
        }
        let systems = [system.to_string()];
        let route = Route { systems: &systems, ..Route::default() };
        let server = self.server.choose(&route).map_err(TerminologyError::Fatal)?;
        let reply = self.server.ask(&Request {
            server: &server,
            operation: Operation::Lookup,
            parameters: &parameters.to_node(),
            value_set: None,
            systems: &systems,
            token: Some(&token),
        });
        let (result, lasting) = match reply {
            Ok(r) => (Some(read_properties(&r.body, &names)), true),
            Err(ServerError::NotRecorded(what)) => return Err(TerminologyError::NotRecorded(what)),
            // A refusal means that the code is not known. Any other failure says nothing about the code, but
            // either way it is not asked again in this run.
            Err(ServerError::Failed { status, .. }) => (None, status.is_some_and(|s| (400..500).contains(&s))),
        };
        self.store(token, Answer::Properties(result.clone()), lasting);
        Ok(result)
    }
}

/// How an attempt to answer locally ended.
#[derive(Default)]
struct Local {
    failed: bool,
    error: Option<String>,
    warning: Option<String>,
    class: Option<ErrorClass>,
    issues: Vec<Issue>,
    unknown_systems: JavaSet,
}

impl Local {
    /// Returns a result if the request was refused outright.
    fn note(&mut self, failure: Failure, single: bool) -> Answered<Option<ValidationResult>> {
        self.failed = true;
        match failure {
            Failure::Abort(e) => return Err(e),
            Failure::Refused { message, class, issue_type, message_id, code, diagnostics } => {
                let mut issue = Issue::new(Severity::Error, issue_type, message.clone()).tx(code);
                issue.message_id = message_id.map(str::to_string);
                issue.diagnostics = diagnostics;
                let r = ValidationResult::error(Severity::Fatal, message, Some(class), vec![issue]);
                return Ok(Some(r));
            }
            Failure::Checker { message, issues, class, warning } => {
                let unsupported = single && class == Some(ErrorClass::CodeSystemUnsupported);
                if warning || unsupported {
                    self.warning = Some(message);
                } else {
                    self.error = Some(message);
                }
                self.issues = issues;
                self.class = class;
            }
            other => {
                self.error = other.message().map(str::to_string);
                self.class = single.then_some(ErrorClass::Unknown);
            }
        }
        Ok(None)
    }
}

/// The package that decides how a reference resolves.
fn package_for(rule: Rule, referrer: Option<&ValueSet>) -> Option<&PackageInfo> {
    referrer.filter(|_| rule != Rule::Latest)?.meta.package.as_deref()
}

fn find_contained<'n>(container: &'n Node, resource_type: &str, id: &str) -> Option<&'n Node> {
    container.list("contained").iter().find(|r| {
        r.str_at("resourceType") == Some(resource_type) && r.str_at("id") == Some(id)
    })
}

/// One version of each supplement: the one asked for by version, or else the latest.
fn one_version_each(supplements: Vec<Arc<CodeSystem>>, specified: &[String]) -> Result<Vec<Arc<CodeSystem>>, String> {
    let asked = |s: &CodeSystem| s.version().is_some() && specified.contains(&s.versioned_url());
    let mut chosen: Vec<Arc<CodeSystem>> = Vec::new();
    for s in supplements {
        let Some(old) = chosen.iter_mut().find(|c| c.meta.url == s.meta.url) else {
            chosen.push(s);
            continue;
        };
        if !asked(old) && (asked(&s) || java::compare_versions(s.version(), old.version())?.is_gt()) {
            *old = s;
        }
    }
    Ok(chosen)
}

fn see_system(systems: &mut JavaSet, code: &Coding) {
    if let Some(s) = &code.system {
        systems.add(versioned(s, code.version.as_deref()));
    }
}

/// Java drops the narrative of a resource when it loads it from a package.
fn as_sent(meta: &Canonical, node: &Arc<Node>) -> Arc<Node> {
    if meta.package.is_none() || node.get("text").is_none() {
        return node.clone();
    }
    let mut n = (**node).clone();
    remove(&mut n, "text");
    Arc::new(n)
}

fn has_resource(parameters: &Parameters, versioned_url: &str) -> bool {
    parameters.named("tx-resource").any(|p| match &p.content {
        ParameterContent::Resource(r) => {
            versioned(r.str_at("url").unwrap_or("null"), r.str_at("version")) == versioned_url
        }
        _ => false,
    })
}

fn add_options(options: &ValidationOptions, parameters: &mut Parameters) {
    if let Some(l) = options.languages.as_ref().filter(|_| options.has_languages()) {
        parameters.add("displayLanguage", Value::string(&l.to_parameter()));
    }
    for (name, value) in [
        ("valueset-membership-only", options.membership_only),
        ("lenient-display-validation", options.display_warnings),
        ("default-to-latest-version", options.version_flexible),
    ] {
        if value {
            parameters.add(name, Value::boolean(true));
        }
    }
}

fn language_of(options: &ValidationOptions) -> Option<&str> {
    options.languages.as_ref().map(|l| l.source.as_str()).filter(|l| !l.is_empty())
}

/// The code was not validated, because the server may not be used.
fn blocked(severity: Severity, why: Option<String>, issues: Vec<Issue>) -> ValidationResult {
    let text = msg!("Unable_to_validate_code_without_using_server", why);
    ValidationResult::error(severity, text, Some(ErrorClass::BlockedByOptions), issues)
}

fn unknown_system_warning(warning: &str) -> ValidationResult {
    let mut r = ValidationResult::error(Severity::Warning, warning, None, Vec::new());
    r.diagnostics = Some(format!("Local Warning: {}. Server Error: {warning}", warning.java_trim()));
    r
}

fn expanded((body, address): (Node, String)) -> ExpansionOutcome {
    let host = address.split_once("://").map_or(&*address, |(_, rest)| rest);
    let host = host.split(['/', ':']).next().unwrap_or(host).to_string();
    let value_set = Some(Arc::new(ValueSet::from_node(Arc::new(body), None)));
    ExpansionOutcome { value_set, source: Some(host), ..Default::default() }
}

/// What kind of failure an unsuccessful `$expand` is.
fn expansion_error_class(status: Option<u16>, outcome: Option<&Node>) -> ErrorClass {
    match status {
        Some(0 | 408 | 429 | 502 | 503 | 504) => return ErrorClass::ServerError,
        Some(401 | 403 | 407) => return ErrorClass::NoService,
        Some(500..) => return ErrorClass::InternalError,
        _ => {}
    }
    let Some(outcome) = outcome else {
        return if status.is_some() { ErrorClass::Unknown } else { ErrorClass::InternalError };
    };
    let class = |i: &Node| match i.str_at("code")? {
        "too-costly" => Some(ErrorClass::TooCostly),
        "transient" | "lock-error" | "timeout" | "throttled" => Some(ErrorClass::ServerError),
        _ => None,
    };
    outcome.list("issue").iter().find_map(class).unwrap_or(ErrorClass::Unknown)
}

/// Answers in a batch are matched to requests by position, so they must agree on the code.
fn check_batch_answer(address: &str, index: usize, code: &Coding, body: &Node) -> Answered<()> {
    let answer = Parameters::read(body);
    let (system, c) = (answer.text("system"), answer.text("code"));
    let wrong_code = c.is_some() && c != code.code.as_deref();
    let wrong_system = system.is_some() && code.system.is_some() && system != code.system.as_deref();
    if !wrong_code && !wrong_system {
        return Ok(());
    }
    let given = format!(
        "{}{}",
        system.map(|s| format!("{s}#")).unwrap_or_default(),
        c.unwrap_or("null")
    );
    let null = |s: &Option<String>| s.clone().unwrap_or_else(|| "null".into());
    let wanted = format!("{}#{}", null(&code.system), null(&code.code));
    let id = "TX_SERVER_BATCH_RESPONSE_MISMATCH";
    Err(TerminologyError::Fatal(msg!(id, address, index, given, wanted)))
}

/// Whether Java's parser gives no resource for one, since there is nothing in it.
fn is_without_content(resource: &Node) -> bool {
    resource.as_object().is_none_or(|o| o.props.iter().all(|p| p.name == "resourceType" || tree::is_empty(&p.value)))
}

/// What Java says when an answer is a resource of another type than the one it takes it for.
fn cast_error(resource: &str, wanted: &str) -> String {
    let class = |name: &str| format!("org.hl7.fhir.model.core.{name}");
    crate::message::cast_error(&class(resource), &class(wanted))
}

/// Reads the response to `$validate-code`.
fn read_validation(body: &Node, vs: Option<&str>, server: &str) -> Result<ValidationResult, String> {
    let mut ok = false;
    let mut message: Option<String> = None;
    let (mut display, mut system, mut code, mut version) = (None, None, None, None);
    let (mut inactive, mut status, mut diagnostics) = (false, None, None);
    let mut issues: Vec<Issue> = Vec::new();
    let mut unknown = JavaSet::new();
    let mut class = Some(ErrorClass::Unknown);
    for p in body.list("parameter") {
        let value = tree::choice(p, "value");
        let resource = p.get("resource").filter(|r| !is_without_content(r));
        if value.is_none() && resource.is_none() {
            continue;
        }
        let Some(name) = p.get("name").and_then(Node::primitive_text).filter(|n| !n.is_empty()) else {
            let part = "the return value of \"org.hl7.fhir.model.core.Parameters$ParametersParameterComponent.getName()\"";
            return Err(format!("Cannot invoke \"String.equals(Object)\" because {part} is null"));
        };
        let Some(value) = value else {
            let Some(resource) = resource.filter(|_| name == "issues") else { continue };
            match resource.str_at("resourceType") {
                Some("OperationOutcome") => {}
                other => return Err(cast_error(other.unwrap_or_default(), "OperationOutcome")),
            }
            let unread = |e| format!("Error parsing response message from {server}: {e}");
            for mut i in issues_of(resource).map_err(unread)? {
                i.server.get_or_insert_with(|| server.to_string());
                crate::budget::push(&mut issues, i);
            }
            continue;
        };
        // What the name says decides the type that Java takes the value for.
        let as_type = |fits: bool, wanted: &str| match fits {
            true => Ok(value.text().map(str::to_string)),
            false => Err(crate::message::cast_error(&value.java_class(), &format!("org.hl7.fhir.model.core.{wanted}"))),
        };
        let as_primitive = || as_type(value.is_primitive(), "PrimitiveType");
        match name {
            "result" => match as_type(value.type_name == "boolean", "BooleanType")? {
                Some(text) => ok = text == "true",
                None => return Err(crate::terminology::model::NO_FLAG.into()),
            },
            "message" => message = value.text().map(str::to_string),
            "display" => display = value.text().map(str::to_string),
            "system" => system = as_primitive()?,
            "version" => version = as_primitive()?,
            "code" => code = as_primitive()?,
            "diagnostics" => diagnostics = as_primitive()?,
            "inactive" => inactive = as_primitive()?.as_deref() == Some("true"),
            "status" => status = as_primitive()?,
            "x-caused-by-unknown-system" => match as_primitive()?.unwrap_or_default().split_once('|') {
                Some((s, v)) => {
                    class = Some(ErrorClass::CodeSystemUnsupportedVersion);
                    system = Some(s.to_string());
                    version = Some(v.to_string());
                }
                None => {
                    class = Some(ErrorClass::CodeSystemUnsupported);
                    as_primitive()?.map(|s| unknown.add(s));
                }
            },
            "x-unknown-system" => {
                as_primitive()?.map(|s| unknown.add(s));
            }
            "cause" => {
                let text = as_type(matches!(value.type_name, "string" | "code" | "markdown"), "StringType")?;
                class = match text.as_deref().unwrap_or_default() {
                    "unknown" => Some(ErrorClass::Unknown),
                    "not-found" => Some(ErrorClass::CodeSystemUnsupported),
                    "not-supported" => Some(ErrorClass::ResourceUnsupported),
                    other if other.is_empty() || super::result::issue_type(other).is_some() => None,
                    // Java goes on when it does not know the code.
                    _ => class,
                }
            }
            _ => {
                let Some(state) = name.strip_prefix("warning-") else { continue };
                let known = ["withdrawn", "deprecated", "retired", "experimental", "draft"];
                if !known.contains(&state) {
                    continue;
                }
                let missing = "Cannot invoke \"String.contains(java.lang.CharSequence)\" because \"msg\" is null";
                let text = as_primitive()?.ok_or(missing)?;
                let suffix = if vs.is_some() { "_SRC" } else { "" };
                let id = format!("MSG_{}{suffix}", state.to_uppercase());
                let kind = if text.contains("/CodeSystem") {
                    "CodeSystem"
                } else if text.contains("/ValueSet") {
                    "ValueSet"
                } else {
                    "item"
                };
                let text = msg!(&id, text, vs, kind);
                crate::budget::push(&mut issues, Issue::new(Severity::Information, "business-rule", text));
            }
        }
    }
    if !ok && message.is_none() {
        let texts = |errors: bool| -> JavaSet {
            let relevant = issues.iter().filter(|i| !errors || i.is_error());
            relevant.filter_map(|i| i.text.clone()).collect()
        };
        let mut found = texts(true);
        if found.is_empty() {
            found = texts(false);
        }
        message = (!found.is_empty()).then(|| found.sorted().join("; "));
    }
    let definition = |display: &Option<String>| {
        Some(Definition { code: code.clone(), display: display.clone(), definition: None })
    };
    let mut r = if !ok {
        let message = message.unwrap_or_else(|| "The server did not return an error message".into());
        let mut r = ValidationResult::error(Severity::Error, message, class, Vec::new());
        if code.is_some() {
            r.definition = definition(&display);
            r.preferred_display = display;
        }
        r.system = system;
        r.version = version;
        r
    } else {
        let mut r = ValidationResult {
            system,
            version,
            definition: definition(&display),
            preferred_display: display,
            ..Default::default()
        };
        if message.is_some() {
            r.severity = Some(Severity::Warning);
            r.set_message(message);
        }
        r
    };
    r.issues = issues;
    r.set_status(inactive, status);
    r.unknown_systems = Some(unknown);
    r.server = Some(server.to_string());
    r.diagnostics = diagnostics;
    Ok(r)
}

/// Reads the properties and active designations of a `$lookup`.
fn read_properties(body: &Node, wanted: &[&str]) -> Properties {
    let mut result: Properties = Vec::new();
    let mut add = |name: String, value: String| match result.iter_mut().find(|(n, _)| *n == name) {
        Some((_, values)) => values.push(value),
        None => result.push((name, vec![value])),
    };
    for p in body.list("parameter") {
        let part = |name: &str| {
            let parts = p.list("part").iter().filter(|x| x.str_at("name") == Some(name));
            parts.filter_map(|x| Value::read(x, "value")).last()
        };
        let text = |v: Value| match v.coding() {
            Some(c) => c.code,
            None => v.text().map(str::to_string),
        };
        match p.str_at("name") {
            Some("property") => {
                let name = part("code").and_then(text).filter(|n| wanted.contains(&&**n));
                if let (Some(n), Some(v)) = (name, part("value").and_then(text)) {
                    add(n, v);
                }
            }
            Some("designation") if wanted.contains(&"designation") => {
                let usage = part("use").and_then(|v| v.coding()?.code).unwrap_or_default();
                let active = part("status").and_then(text).as_deref() != Some("inactive");
                if let Some(v) = part("value").and_then(text).filter(|_| active) {
                    add(format!("designation:{usage}"), v);
                }
            }
            _ => {}
        }
    }
    result
}

/// A value set that is contained in a resource.
fn within(container: &Arc<Node>, id: &str, node: Node) -> Arc<ValueSet> {
    let mut vs = ValueSet::from_node(Arc::new(node), None);
    vs.container = Some(container.clone());
    vs.contained_as = container.str_at("url").map(|u| format!("{u}#{id}"));
    Arc::new(vs)
}

/// Why no more is followed.
pub(super) fn too_many_imports(vs: &ValueSet) -> TerminologyError {
    // Own text: a chain that long fills the stack of Java.
    TerminologyError::Uncaught(format!("{} imports too many others", vs.versioned_url()))
}

/// The value set with this id contained in a resource, with a URL if it has none.
pub fn contained_value_set(container: &Node, id: &str) -> Option<Node> {
    let mut node = find_contained(container, "ValueSet", id)?.clone();
    if node.str_at("url").is_none() {
        // Java makes up a random URL. This one is the same every time.
        let text = compose(&node, "ValueSet");
        set(&mut node, "url", string(format!("urn:uuid:{}", java::name_uuid(text.as_bytes()))));
    }
    Some(node)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::terminology::model::{array, object};

    #[test]
    fn classifies_failed_expansions_like_java() {
        use ErrorClass::*;
        for (statuses, class) in [
            (&[401, 403, 407][..], NoService),
            (&[0, 408, 429, 502, 503, 504], ServerError),
            (&[500], InternalError),
            (&[400, 404, 422], Unknown),
        ] {
            for s in statuses {
                assert_eq!(expansion_error_class(Some(*s), None), class, "{s}");
            }
        }
        for (code, class) in [
            ("transient", ServerError),
            ("throttled", ServerError),
            ("too-costly", TooCostly),
            ("not-found", Unknown),
        ] {
            let issue = object([("severity", string("error")), ("code", string(code))]);
            let outcome = object([("issue", array(vec![issue]))]);
            assert_eq!(expansion_error_class(Some(422), Some(&outcome)), class, "{code}");
        }
    }

    #[test]
    fn takes_the_parameters_of_an_answer_for_the_types_that_java_does() {
        let read = |parameters: &str| {
            let body = format!(r#"{{"resourceType":"Parameters","parameter":[{parameters}]}}"#);
            read_validation(&crate::json::parse(&body).unwrap(), None, "http://s")
        };
        let error = |parameters: &str| read(parameters).unwrap_err();
        let good = r#"{"name":"result","valueBoolean":true}"#;
        assert!(read(good).unwrap().is_ok() && read(r#"{},{"name":"result","valueBoolean":true}"#).unwrap().is_ok());
        assert!(read(r#"{"name":5,"valueString":"x"},{"name":"result","valueBoolean":true}"#).unwrap().is_ok());
        assert!(error(r#"{"name":"result","valueString":"true"}"#).starts_with(
            "class org.hl7.fhir.model.core.StringType cannot be cast to class org.hl7.fhir.model.core.BooleanType ("
        ));
        assert_eq!(error(r#"{"name":"result","_valueBoolean":{"id":"x"}}"#), crate::terminology::model::NO_FLAG);
        assert!(error(r#"{"name":"system","valueCoding":{"code":"x"}}"#).contains(" class org.hl7.fhir.model.core.PrimitiveType ("));
        assert!(error(r#"{"name":"cause","valueUri":"not-found"}"#).contains(" class org.hl7.fhir.model.core.StringType ("));
        assert!(error(r#"{"valueString":"x"}"#).contains("ParametersParameterComponent.getName()"));
        assert!(error(r#"{"name":"issues","resource":{"resourceType":"Patient","active":true}}"#).contains(" class org.hl7.fhir.model.core.OperationOutcome ("));
        let issue = |code: &str| format!(r#"{{"name":"issues","resource":{{"resourceType":"OperationOutcome","issue":[{{"severity":"{code}","code":"invalid"}}]}}}}"#);
        assert_eq!(error(&issue("bad")), "Error parsing response message from http://s: Unknown IssueSeverity code 'bad'");
        assert_eq!(read(&format!("{good},{}", issue("error"))).unwrap().issues.len(), 1);
        // With a value as well, the resource does not count.
        let both = issue("error").replace(r#""name":"issues","#, r#""name":"issues","valueString":"x","#);
        assert!(read(&format!("{good},{both}")).unwrap().issues.is_empty());
        let class = |cause: &str| read(&format!(r#"{{"name":"result","valueBoolean":false}},{{"name":"cause","valueCode":"{cause}"}}"#)).unwrap().error_class;
        assert_eq!(["not-found", "invalid", "nonsense"].map(class), [Some(ErrorClass::CodeSystemUnsupported), None, Some(ErrorClass::Unknown)]);
    }
}
