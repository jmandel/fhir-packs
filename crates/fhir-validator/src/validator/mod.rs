//! Validates parsed content, as in Java's `InstanceValidator`.
//!
//! A [`Validator`] serves one piece of content at a time, and keeps some of Java's memory between
//! runs, such as which deprecated definitions it has already mentioned. Checks return whether the
//! content is valid as far as they looked, which decides what is checked next, and an `Err` where
//! Java throws an exception. Anything not implemented is recorded with [`Validator::missing`], and
//! makes the whole run fail, whatever happens to the error on the way.

pub mod advisor;
pub mod bundle;
mod cda;
pub mod canonical;
mod coded;
mod children;
mod contained;
mod early;
mod element;
mod ends;
mod extension;
mod fixed;
mod fixes;
mod guides;
mod host;
mod invariants;
pub mod markdown;
mod matchetype;
mod measures;
mod messages;
mod narrative;
mod nulls;
pub mod node;
pub mod path;
pub mod report;
pub mod reference;
pub mod requests;
mod resource;
pub mod scope;
pub mod settings;
mod sha1;
pub mod text;
mod slicing;
pub mod source;
mod specials;
pub(crate) use specials::civil;
pub use early::EarlyReading;
pub use specials::typed;
pub mod standalone;
#[cfg(test)]
mod tests;
mod translation;
mod uris;
pub(crate) mod urls;
mod values;

use crate::chain::try_chain;
use crate::context::{self, Context};
use crate::resolution::Rule;
use crate::convert;
use crate::definitions::{type_url, ElementDefinition, StructureDefinition, TypeRef};
use crate::element::Tree;
use crate::fhirpath::{self, Engine, Expression};
use crate::formats::web::{NoWeb, Web};
use crate::json::Node;
use crate::message::ValidationMessage;
use crate::package::PackageInfo;
use crate::terminology::{Terminology, TerminologyError};
use crate::{msg, version, warning};
use advisor::{Advisor, Fetcher, Files, NoFiles, Packages};
use node::{ByElement, El};
use path::Path;
use messages::List;
use report::{Messages, Place, Shared};
use scope::Scope;
use settings::Settings;
use std::cell::{Cell, RefCell};
use std::collections::{BTreeSet, HashMap, HashSet};
use std::rc::Rc;
use std::sync::Arc;
use std::time::Instant;

pub type Structure = Arc<StructureDefinition>;
pub type Definition = Arc<ElementDefinition>;

/// Why a check could not be completed.
#[derive(Debug, Clone, PartialEq)]
pub enum Failure {
    /// Java throws an exception with this message. Some callers catch it and report it.
    Exception(String),
    /// Java throws an exception of this class with this message, for the few places that mention the class.
    Thrown(&'static str, String),
    /// Java throws an `Error` with this message, which ends the validation.
    Fatal(String),
    /// Nothing in between may go on: the time is up, there are too many messages, a definition is refused, or the content leads too
    /// deep. See `ends.rs`.
    Stop(String),
    /// Something that is not implemented. This is never a statement about the content.
    Missing(String),
}

pub type Result<T> = std::result::Result<T, Failure>;

impl Failure {
    pub fn text(&self) -> &str {
        match self {
            Failure::Exception(s) | Failure::Thrown(_, s) | Failure::Fatal(s) | Failure::Stop(s) | Failure::Missing(s) => s,
        }
    }

    /// An exception of the Java machine, such as `NullPointerException`, and none of the validator's own. Many places
    /// catch only the latter, and the others end the validation of the file.
    pub fn is_of_the_machine(&self) -> bool {
        matches!(self, Failure::Exception(s) if crate::message::is_of_the_machine(s))
    }
}

/// How the texts of `java.lang.Error` begin that content can lead to. Java's harness for a single file gives them like any other,
/// but in the command line they end the program at once, while an exception is reported, and the run ends in order.
const ERRORS: [&str; 43] = [
    "Attempt to read a single element when",
    "Attempt to replace element name for a non-choice type",
    "Bundle Rule refers to invalid resource ",
    "Bundle Rules ",
    "Cannot have more than one ",
    "Can't have children on an element with a polymorphic type",
    "ContentReference doesn't contain a #",
    "Differential walks into '",
    "Don't use setValue() for xhtml",
    "Duplicate slice",
    "Element = null: ",
    "Element id = null: ",
    "Error in profile ",
    "Error: there are two mandatory elements in ",
    "Error: this should not happen: ",
    "Illegal content reference '",
    "Internal error - type not known",
    "Internal recursion detection: ",
    "Level limit reached @ ",
    "No Rule",
    "Not done yet",
    "Not handled yet (sortElements",
    "Not supported yet",
    "Programming logic error",
    "This conversion is not supported.",
    "This should never happen",
    "This situation is not yet handled (",
    "Type on first ",
    "Unable to find path ",
    "Unable to read extension ",
    "Unable to resolve profile",
    "Unable to resolve systems but no reason why",
    "Unable to resolve the content reference ",
    "Unhandled template",
    "Unknown xml type '",
    "Unknown Type in content reference '",
    "Unrecognised name ",
    "Unrecognised property ",
    "Unrecognized extension context ",
    "at fetchResourceVersions, but a version is found in the uri",
    "element footnoteRef not handled yet", // Java's text: CDANarrativeFormat, with the name of the element in it
    "not done yet",
    "types == 0, and no children found on ",
];

/// Whether Java throws an `Error` with this text, which ends its command line at once. In the models of the other versions
/// a value of a wrong type is an exception.
pub fn ends_java(text: &str, version: &str) -> bool {
    // JAVA-BUG(value-of-a-wrong-type): the models of R4 and R4B throw an `Error` for a value of a type that is not
    // allowed, which nothing catches, and those of the other versions an exception. Right would be an exception, and to
    // leave out the definition.
    // For R4, Java puts a value into an extension of the model of R5 where that has no such type.
    let is_exception = version.starts_with("4.0") && text.starts_with("Not the right type for Extension.value[x]: ");
    let is_wrong_type = version.starts_with("4.") && text.starts_with("Not the right type for ") && !is_exception;
    let is_wrong_path = text.starts_with("The element ") && text.contains(" doesn't have the right path (should start with ");
    let is_wrong_reference = text.starts_with("Unable to resolve ") && text.contains('#') && text.contains(" on ");
    is_wrong_type || is_wrong_path || is_wrong_reference || ERRORS.iter().chain([&context::UNREADABLE]).any(|e| text.starts_with(e)) || text.ends_with(" is not a list, so can't add an element")
}

impl From<String> for Failure {
    fn from(message: String) -> Failure {
        Failure::Exception(message)
    }
}

/// Converts a resource of `version` to the form of R6.
fn to_current(node: Node, version: &str) -> Result<Node> {
    convert::to_current(node, version).map_err(|e| if e == convert::UNSUPPORTED { Failure::Fatal(e) } else { Failure::Exception(e) })
}

impl From<fhirpath::Error> for Failure {
    fn from(e: fhirpath::Error) -> Failure {
        match e.message.strip_prefix("Not implemented: ") {
            Some(what) => Failure::Missing(format!("FHIRPath: {what}")),
            None => Failure::Exception(e.message),
        }
    }
}

impl From<TerminologyError> for Failure {
    fn from(e: TerminologyError) -> Failure {
        match e {
            // Own text: about a file of recorded answers.
            TerminologyError::NotRecorded(what) => Failure::Missing(format!("a recorded terminology answer ({what})")),
            TerminologyError::Fatal(s) => Failure::Exception(s),
            TerminologyError::Uncaught(s) => Failure::Fatal(s),
        }
    }
}

/// The definitions of an element's children, and the structure they come from.
pub struct Children {
    pub source: Structure,
    pub list: Vec<Definition>,
}

/// What Java keeps on the validator, or as user data on elements and definitions.
#[derive(Default)]
struct State {
    /// Unimplemented things that came up.
    missing: Vec<String>,
    /// What was said about faults, see `ends.rs`.
    caught: Vec<(report::Place, String)>,
    /// When to stop, and whether that has happened.
    #[cfg_attr(target_arch = "wasm32", allow(dead_code))]
    deadline: Option<Instant>,
    is_late: bool,
    /// Profiles that the content claims and that had to be asked for, or why there is none. Kept between runs.
    claimed: HashMap<String, std::result::Result<Option<crate::context::Resource>, String>>,
    /// Resources that references were resolved to outside the content.
    fetched: HashMap<String, El>,
    /// Outcomes by element and profile.
    outcomes: ByElement<HashMap<String, Vec<ValidationMessage>>>,
    /// Warnings that a required binding of the same element makes redundant.
    tracked: HashMap<node::Key, Vec<ValidationMessage>>,
    withdrawn: Vec<ValidationMessage>,
    /// Whether it was said that the registry of additional resources could not be read. Kept between runs.
    registry_unread: bool,
    /// What the fetcher says about additional resources. Kept between runs.
    registry: Option<Rc<Option<BTreeSet<String>>>>,
    /// Definitions whose status has been mentioned. Kept between runs.
    mentioned: HashSet<String>,
    /// The expansions of required value sets that `memberOf` needed, by the address of the definition and the value set.
    listings: HashMap<(usize, Option<String>), Rc<coded::Listing>>,
    /// Invariants that elements fulfil, by the numbers of those, and what was said about the others. Large content has
    /// hundreds of thousands of the first.
    fulfilled: HashSet<(node::Key, u32)>,
    failed: HashMap<(node::Key, u32), Vec<ValidationMessage>>,
    /// The numbers of invariants, by expression and severity.
    numbers: HashMap<(String, Option<String>), u32>,
    /// Ids that a resource's references and links point to.
    internal_refs: ByElement<BTreeSet<String>>,
    /// Definitions that matched, by profile URL, with their slices.
    slices: ByElement<Vec<(String, Definition)>>,
    contained_seen: HashSet<node::Key>,
    /// Columns and conditions of views whose path cannot be parsed.
    unreadable_paths: HashSet<node::Key>,
    /// Extensions whose contexts were corrected, by URL and version, and how often.
    corrected: HashMap<String, usize>,
    /// Whether an element must be supported by some profile, or, as `false`, is in one that says so of nothing.
    supported: ByElement<bool>,
    /// Elements for which a profile gives a value.
    given: HashSet<node::Key>,
    /// The definitions of CDA that elements have been validated against.
    validated: HashSet<(node::Key, usize)>,
    content_references: HashSet<(node::Key, usize)>,
    /// The elements that references to content lead to, while the children of one are looked for.
    followed: Vec<usize>,
    /// Keeps fetched and converted content alive, so that keys stay unique.
    trees: Vec<Arc<Tree>>,
    expressions: HashMap<String, Rc<Expression>>,
    /// By the address of the slice, which is kept so that nothing else gets it.
    slice_expressions: HashMap<usize, (Definition, Rc<Expression>)>,
    /// By the addresses of the structure and the element, which are kept as well.
    children: HashMap<(usize, usize, bool), (Structure, Definition, Rc<Children>)>,
    /// By the names of the structure and the element. What was looked for first counts, and only within a file.
    named_children: HashMap<(String, bool), Rc<Children>>,
    profiles: HashMap<(String, Option<usize>), Option<Structure>>,
    /// The generation of the context that `profiles` are from.
    generation: usize,
    /// What expressions can find in a questionnaire. Kept between runs.
    questionnaire: Option<Structure>,
    /// What `%profile` stands for in an expression, with the profile that it was made of.
    profile_object: Option<(Structure, Arc<crate::fhirpath::item::Object>)>,
    bundles: ByElement<Rc<bundle::BundleIndex>>,
    /// The first contained resource with each id, and which one it is, by the container.
    contained: ByElement<Rc<HashMap<String, (usize, El)>>>,
    /// What references in bundles point to.
    bundle_targets: ByElement<Option<El>>,
    /// References whose problems have been reported.
    bundle_errors: HashSet<node::Key>,
    narratives: ByElement<narrative::Checked>,
    /// Code systems by their OIDs.
    identified: HashMap<String, Rc<Vec<cda::Identified>>>,
    /// The number of messages that have been marked as shared.
    shared: usize,
    /// What was added to the text of shared messages after they were made.
    notes: HashMap<usize, String>,
    /// How often one was added.
    noted: usize,
    map_groups: Option<Rc<translation::Groups>>,
    /// What is known about the groups of maps, by the map. One can be validated more than once.
    map_memory: HashMap<node::Key, specials::MapMemory>,
    /// Base64 content that has been checked.
    base64_seen: HashSet<node::Key>,
    /// Regular expressions of types, by name. Kept between runs.
    type_patterns: HashMap<String, Option<String>>,
    /// The invariants of all types: which structure has each, and its expression. Kept between runs.
    type_constraints: Option<HashMap<String, (String, Option<String>)>>,
    /// Ids and anchors, by the element they were looked for in.
    targets: ByElement<Rc<HashMap<String, Vec<bundle::Target>>>>,
}

impl State {
    /// The number of an invariant. The same expression can be there with another severity.
    fn number(&mut self, expression: &str, severity: &Option<String>) -> u32 {
        let next = self.numbers.len() as u32;
        *self.numbers.entry((expression.to_string(), severity.clone())).or_insert(next)
    }

    /// Adds to a message wherever it is.
    fn annotate(&mut self, id: usize, note: &str) {
        self.noted += 1;
        *self.notes.entry(id).or_default() += note;
    }

    /// What was added to a message elsewhere, and is not in its text yet.
    fn note(&self, m: &ValidationMessage) -> Option<&str> {
        let note = m.shared.and_then(|id| self.notes.get(&id))?;
        Some(&note[m.noted..]).filter(|n| !n.is_empty())
    }

    fn add_note(&self, m: &mut ValidationMessage) {
        if let Some(note) = self.note(m) {
            m.noted += note.len();
            m.text += note;
        }
    }
}

pub struct Validator {
    pub context: Arc<Context>,
    pub engine: Engine,
    pub terminology: Terminology,
    pub settings: Settings,
    pub fetcher: Option<Box<dyn Fetcher>>,
    pub packages: Option<Arc<dyn Packages>>,
    /// For content that refers to the web, such as health cards. By default there is no access.
    pub web: Box<dyn Web>,
    /// For content that names files of this machine. By default there are none.
    pub files: Box<dyn Files>,
    shared: Rc<Shared>,
    state: RefCell<State>,
    /// What parts of expressions come to.
    kept: fhirpath::Kept,
    /// How deep the element is that is being validated.
    level: Cell<usize>,
    /// How many checks are being made, one in the other: see `ends.rs`.
    checks: Cell<usize>,
}

/// Whether the element after this one is in it.
fn walks_into(sd: &Structure, element: &ElementDefinition) -> bool {
    let next = sd.elements_or_none().get(sd.index_of(element).map_or(0, |i| i + 1));
    next.is_some_and(|n| n.path.starts_with(&element.path))
}

impl Validator {
    pub fn new(
        context: Arc<Context>,
        terminology: Terminology,
        settings: Settings,
        advisor: Rc<dyn Advisor>,
        fetcher: Option<Box<dyn Fetcher>>,
    ) -> Validator {
        let mut engine = Engine::new(context.clone());
        engine.settings.zone = context.time_zone;
        engine.settings.implicit_string_conversion = settings.implicit_string_conversion;
        engine.settings.types_ignore_case = settings.types_ignore_case;
        // Whatever this thread did before is done.
        context::take_refusal();
        let shared = Rc::new(Shared { profile: RefCell::new(None), advisor, level: settings.level, apart: Cell::default(), unread: RefCell::default() });
        let (web, files, state) = (Box::new(NoWeb), Box::new(NoFiles), RefCell::default());
        Validator { context, engine, terminology, settings, fetcher, packages: None, web, files, shared, state, kept: fhirpath::Kept::default(), level: Cell::default(), checks: Cell::default() }
    }

    pub fn advisor(&self) -> &dyn Advisor {
        &*self.shared.advisor
    }

    /// An empty message list.
    pub fn messages(&self) -> Messages {
        Messages::new(self.shared.clone())
    }

    /// Records that something needed is not implemented, and gives the error to stop with.
    pub fn missing(&self, what: impl Into<String>) -> Failure {
        let what = what.into();
        self.state.borrow_mut().missing.push(what.clone());
        Failure::Missing(what)
    }

    /// For places where Java catches exceptions: gives the message of the exception.
    pub fn caught<T, E: Into<Failure>>(&self, r: std::result::Result<T, E>) -> std::result::Result<T, String> {
        r.map_err(|e| match e.into() {
            Failure::Exception(s) | Failure::Thrown(_, s) | Failure::Fatal(s) | Failure::Stop(s) => s,
            Failure::Missing(s) => {
                self.state.borrow_mut().missing.push(s.clone());
                s
            }
        })
    }

    /// Validates content against the definition of its type, or against `profiles` and those they
    /// impose. `messages` are those of the parser. Fails if anything needed is not implemented.
    pub fn validate(
        &self,
        tree: Arc<Tree>,
        messages: Vec<ValidationMessage>,
        profiles: &[Structure],
    ) -> std::result::Result<Vec<ValidationMessage>, String> {
        let root = El::root(tree);
        self.clear(&root);
        context::forget_refused();
        self.shared.unread.replace(report::Unread::of(&root.tree));
        #[cfg(not(target_arch = "wasm32"))]
        {
            self.state.borrow_mut().deadline = self.settings.timeout.as_ref().and_then(|(t, _)| Instant::now().checked_add(*t));
        }
        let mut m = self.messages();
        let from_parser = messages.len();
        m.list = messages.into();
        if let Some((most, _)) = &self.settings.max_messages {
            m.most = *most;
        }
        let result = self.validate_root(&mut m, &root, profiles);
        if let Some(refusal) = self.refusal() {
            return Err(format!("exception: {refusal}"));
        }
        let missing = self.state.borrow().missing.first().cloned();
        let mut withdrawn = std::mem::take(&mut self.state.borrow_mut().withdrawn);
        self.add_notes(&mut withdrawn);
        self.add_notes_to(&mut m.list);
        if let (None, true, Some((time, source))) = (&missing, self.state.borrow().is_late, &self.settings.timeout) {
            let text = msg!("VALIDATION_TIMEOUT_EXCEEDED", time.as_millis() as usize, source);
            m.record(crate::message::Severity::Warning, "processing", Place::from((&root, root.name.as_str())), None, text);
            return Ok(m.list.into_vec());
        }
        match (missing, result) {
            (Some(what), _) | (_, Err(Failure::Missing(what))) => Err(what),
            // With too many messages, Java has stopped before it came to what fails.
            (_, Err(_)) if self.limit(&mut m, &root, from_parser) => Ok(m.list.into_vec()),
            (_, Err(e)) => Err(format!("exception: {}", e.text())),
            (_, Ok(())) => {
                if !self.limit(&mut m, &root, from_parser) {
                    m.withdraw(&withdrawn);
                }
                Ok(m.list.into_vec())
            }
        }
    }

    /// Why Java would have ended by now: what it says about a definition that was needed, and that its parser refuses, or that is there twice.
    pub fn refusal(&self) -> Option<String> {
        let refusal = context::take_refusal()?;
        // What this validator has kept may lack something for the same reason.
        self.state.take();
        Some(self.reason_of(&refusal))
    }

    fn reason_of(&self, refusal: &context::Refusal) -> String {
        let version = refusal.fhir_version();
        if version.is_none_or(|v| v == self.context.version) {
            return refusal.text(Some(&self.context));
        }
        let types = self.packages.as_ref().and_then(|p| p.core(version?).ok());
        refusal.text(types.as_deref())
    }

    pub fn reset_report(&self) {
        self.state.borrow_mut().mentioned.clear();
    }

    fn clear(&self, root: &El) {
        let mut state = self.state.borrow_mut();
        self.kept.clear();
        let old = std::mem::take(&mut *state);
        state.mentioned = old.mentioned;
        (state.registry_unread, state.registry) = (old.registry_unread, old.registry);
        state.claimed = old.claimed;
        (state.expressions, state.slice_expressions) = (old.expressions, old.slice_expressions);
        (state.profiles, state.generation) = (old.profiles, old.generation);
        state.type_patterns = old.type_patterns;
        state.type_constraints = old.type_constraints;
        state.questionnaire = old.questionnaire;
        state.trees.push(root.tree.clone());
        let name = format!("{}/{}", root.fhir_type(&self.context), root.id_text().unwrap_or("null".into()));
        state.fetched.insert(name, root.clone());
    }

    fn validate_root(&self, m: &mut Messages, root: &El, profiles: &[Structure]) -> Result<()> {
        let path = Path::new(&self.context, root.clone(), self.settings.language.clone());
        let id = self.settings.resource_id;
        m.go_on()?;
        if profiles.is_empty() {
            path.reset_ids();
            self.validate_resource(Scope::new(root.clone()), m, root, None, id, &path, false, false)?;
        } else {
            for profile in self.with_imposed(m, root, &path, profiles)? {
                path.reset_ids();
                let scope = Scope::new(root.clone());
                self.validate_resource(scope, m, root, Some(profile), id, &path, false, false)?;
            }
        }
        self.tell_of_faults(m);
        // JAVA-BUG(hint-about-must-support): right would be to look at the profiles in `meta.profile` too, and to name
        // the profile in the hint.
        if self.settings.hint_about_unsupported && !profiles.is_empty() {
            self.hint_unsupported(m, root, &path);
        }
        Ok(())
    }

    /// Marks messages that are kept for later, which Java then has as the same objects in several lists.
    fn share(&self, messages: &mut List) {
        let mut state = self.state.borrow_mut();
        for shared in messages.shared().filter(|shared| shared.is_none()) {
            state.shared += 1;
            *shared = Some(state.shared);
        }
    }

    /// Brings messages up to date to which something was added elsewhere.
    pub(super) fn add_notes(&self, messages: &mut [ValidationMessage]) {
        let state = self.state.borrow();
        for m in messages.iter_mut().filter(|_| !state.notes.is_empty()) {
            state.add_note(m);
        }
    }

    pub(super) fn add_notes_to(&self, messages: &mut List) {
        let state = self.state.borrow();
        if !state.notes.is_empty() {
            messages.update_new(state.noted, |m| state.note(m).is_some(), |m| state.add_note(m));
        }
    }

    /// Fails if there is no use in going on: the time for this validation is up, or a definition that it needed is refused.
    fn check_deadline(&self) -> Result<()> {
        if context::is_refused() {
            // Own text: the limits of the server.
            return Err(Failure::Stop("a definition is refused".into()));
        }
        #[cfg(target_arch = "wasm32")]
        {
            return Ok(());
        }
        #[cfg(not(target_arch = "wasm32"))]
        {
            let mut state = self.state.borrow_mut();
            let Some(deadline) = state.deadline else { return Ok(()) };
            state.is_late |= Instant::now() > deadline;
            match state.is_late {
                // Own text: a message with the words of Java takes its place.
                true => Err(Failure::Stop("the time is up".into())),
                false => Ok(()),
            }
        }
    }

    /// Adds the profiles that the given ones impose.
    fn with_imposed(&self, m: &mut Messages, root: &El, path: &Rc<Path>, profiles: &[Structure]) -> Result<Vec<Structure>> {
        let mut all = profiles.to_vec();
        let mut next = 0;
        while let Some(sd) = all.get(next).cloned() {
            next += 1;
            for value in imposed(&sd) {
                let value = value.ok_or_else(|| {
                    nulls::null_result("org.hl7.fhir.model.core.DataType.primitiveValue()", "org.hl7.fhir.model.core.Extension.getValue()")
                })?;
                let url = value.text();
                let rule = value.extra.map_or(Ok(Rule::Default), Rule::stated)?;
                match url.and_then(|u| self.find_profile(u, rule.from(&sd))) {
                    None => {
                        let id = "VALIDATION_VAL_PROFILE_DEPENDS_NOT_RESOLVED";
                        warning!(m, "business-rule", (root, path.literal()), false, id, url, sd.versioned_url());
                    }
                    Some(dep) if !all.iter().any(|p| Arc::ptr_eq(p, &dep)) => all.push(dep),
                    Some(_) => {}
                }
            }
        }
        Ok(all)
    }

    /// Java stops when there are too many messages, and says so in place of the last; what it would withdraw at
    /// the end is then still there. Messages of the parser are never cut off. Tells whether there were too many.
    fn limit(&self, m: &mut Messages, root: &El, from_parser: usize) -> bool {
        let Some((most, source)) = &self.settings.max_messages else { return false };
        if m.list.len() <= *most {
            return false;
        }
        let list = m.list.change();
        list.truncate(if from_parser > *most { from_parser } else { *most });
        let text = msg!("VALIDATION_MAX_MESSAGES_EXCEEDED", *most, source);
        let at = Some(root.name.to_string());
        let note = ValidationMessage::new(crate::message::Severity::Warning, "processing", (root.line, root.col), at, text);
        // JAVA-BUG(limit-that-hides-the-error): an error can be among what is left out, and then the result is a
        // success. Right would be to keep the last message, and to make the note an error.
        list.pop();
        list.push(note);
        true
    }

    // ---- definitions

    /// Finds a structure by canonical URL or type name, as a definition refers to it.
    pub fn find_profile(&self, reference: &str, source: Option<&StructureDefinition>) -> Option<Structure> {
        let package = source.and_then(|s| s.package.as_ref()).filter(|p| !version::is_core_package(&p.id));
        self.find_profile_from(reference, package)
    }

    /// As [`Validator::find_profile`], for a reference from anything in a package.
    pub fn find_profile_from(&self, reference: &str, package: Option<&Arc<PackageInfo>>) -> Option<Structure> {
        let reference = reference.split('#').next().unwrap_or(reference);
        let key = (reference.to_string(), package.map(|p| Arc::as_ptr(p) as usize));
        self.notice_growth();
        if let Some(found) = self.state.borrow().profiles.get(&key) {
            return found.clone();
        }
        let found = self.context.fetch_profile(reference, package.map(|p| &**p));
        if found.is_none() {
            // Java leaves out the version here, whatever it is.
            let bare = reference.split('|').next().unwrap_or(reference);
            if let Some(sd) = self.context.xver().extension(bare) {
                return Some(self.copy_of_extension(sd));
            }
        }
        if let Some(sd) = &found {
            if !sd.has_snapshot() && sd.generated.is_none() {
                self.missing("snapshot generation");
            }
        }
        self.keep(|state| drop(state.profiles.insert(key, found.clone())));
        found
    }

    /// Forgets what was found, and above all what was not, if definitions were loaded since.
    fn notice_growth(&self) {
        let generation = self.context.generation();
        let mut state = self.state.borrow_mut();
        if state.generation != generation {
            state.generation = generation;
            state.profiles.clear();
        }
    }

    /// Java makes the definition of an extension for another version again whenever it looks for one. Children are kept
    /// by name, so those of an earlier copy can be looked for in a later one, which does not have them.
    fn copy_of_extension(&self, sd: Structure) -> Structure {
        if self.context.use_cross_version_packages {
            return sd;
        }
        let snapshot = sd.elements_or_none().iter().map(|e| Arc::new(e.as_ref().clone())).collect();
        Arc::new(sd.with_elements(snapshot))
    }

    pub fn fetch_type(&self, name: &str) -> Option<Structure> {
        self.context.fetch_type(name)
    }

    /// The same for a name that content states. An empty one is not that of a definition without a type.
    pub fn fetch_named_type(&self, name: &str) -> Option<Structure> {
        self.context.fetch_type_stated(Some(name))
    }

    /// The definition of a type, as an element of `source` refers to it.
    pub fn type_definition(&self, name: &str, source: Option<&StructureDefinition>) -> Option<Structure> {
        self.find_profile(&type_url(name), source)
    }

    /// The structure this one is based on.
    pub fn base_of(&self, sd: &StructureDefinition) -> Result<Option<Structure>> {
        let Some(base) = &sd.base else { return Ok(None) };
        Ok(self.find_profile(base, sd.source_for_base()?))
    }

    /// The profiles that a type names and that are known.
    fn all_profiles(&self, named_by: &TypeRef, urls: &[String], sd: &Structure) -> Result<Vec<Structure>> {
        let found = urls.iter().map(|u| Ok(self.find_profile(u, named_by.source_for(u, sd)?)));
        found.filter_map(Result::transpose).collect()
    }

    /// The definition of a type and those it is based on, nearest first.
    fn lineage_of(&self, type_name: &str) -> impl Iterator<Item = Result<Structure>> + '_ {
        try_chain(self.fetch_type(type_name), |sd| self.base_of(sd))
    }

    /// The structure and those it is based on, nearest first.
    pub fn lineage(&self, sd: Structure) -> impl Iterator<Item = Result<Structure>> + '_ {
        try_chain(Some(sd), |sd| self.base_of(sd))
    }

    /// Definitions of an element's children in a structure. If there are none and `into_type`, those
    /// of its type.
    ///
    /// Java keeps what it found by the names of the structure and the element, so two copies of a profile get
    /// what was found first. The element may come from another structure, as a reference to content can lead to
    /// the base definition; Java finds no children for it here, unless an element with the same id was looked up
    /// before. What a reference leads to is only kept for its target.
    pub fn children(&self, sd: &Structure, element: &Definition, into_type: bool) -> Result<Rc<Children>> {
        let key = (Arc::as_ptr(sd) as usize, Arc::as_ptr(element) as usize, into_type);
        if let Some((_, _, found)) = self.state.borrow().children.get(&key) {
            return Ok(found.clone());
        }
        // JAVA-BUG(children-of-a-content-reference): what is found is kept by the names of the profile and the element,
        // so what a reference to content leads to depends on what was looked up before. Right would be the children of
        // the target, always.
        // JAVA-BUG(definition-loaded-twice): two copies of a profile have the same names, so one gets the children of the
        // other, which are not found in it. Right would be to keep them for the copy.
        let name = (format!("{}#{}", sd.versioned_url(), element.id_or_path()), into_type);
        let known = self.state.borrow().named_children.get(&name).cloned();
        let found = match known {
            Some(found) => found,
            None => self.find_children(sd, element, into_type)?,
        };
        let is_reference = element.stated_reference().is_some() && !walks_into(sd, element);
        self.keep(|state| {
            if !is_reference {
                // For a reference, Java only keeps what the element that it leads to has.
                state.named_children.insert(name, found.clone());
            }
            // There can be any number of copies of an extension for another version.
            if self.context.xver().version_of(sd).is_none() {
                state.children.insert(key, (sd.clone(), element.clone(), found.clone()));
            }
        });
        Ok(found)
    }

    fn find_children(&self, sd: &Structure, element: &Definition, into_type: bool) -> Result<Rc<Children>> {
        let index = sd.index_of(element);
        if let Some(reference) = element.stated_reference().filter(|_| !walks_into(sd, element)) {
            return self.referenced_children(sd, element, reference);
        }
        let list = index.map(|i| sd.children(i)).unwrap_or_default();
        Ok(if !list.is_empty() || !into_type {
            Rc::new(Children { source: sd.clone(), list })
        } else {
            let source = self.type_for_children(sd, element)?;
            let root = source.root_or_none().cloned();
            let root = root.ok_or_else(|| Failure::from(msg!("SNAPSHOT_IS_EMPTY", source.versioned_url())))?;
            let list = self.children(&source, &root, false)?.list.clone();
            Rc::new(Children { source, list })
        })
    }

    fn referenced_children(&self, sd: &Structure, element: &Definition, reference: &str) -> Result<Rc<Children>> {
        let unusable = || format!("unable to process contentReference '{reference}' on element '{}'", element.id);
        let (url, id) = reference.split_once('#').ok_or_else(unusable)?;
        let source = match url {
            "" => sd.clone(),
            url => self.find_profile(url, Some(sd)).map(StructureDefinition::for_content).ok_or_else(unusable)?,
        };
        let target = source.element_by_id(id).cloned();
        let id = "Unable_to_resolve_name_reference__at_path_";
        let target = target.ok_or_else(|| msg!(id, reference, &element.path))?;
        let place = Arc::as_ptr(&target) as usize;
        if self.state.borrow().followed.contains(&place) {
            // Java follows them until its stack is full.
            // Own text: Java follows them until its stack is full.
            return Err(Failure::Fatal(format!("the contentReference '{reference}' leads back to itself")));
        }
        self.state.borrow_mut().followed.push(place);
        let found = self.children(&source, &target, true);
        self.state.borrow_mut().followed.pop();
        found
    }

    fn type_for_children(&self, sd: &Structure, element: &Definition) -> Result<Structure> {
        let on = |what: &str| format!("No defined children and {what} on element '{}'", element.id);
        match element.types.as_slice() {
            [] => Err(on("no type information").into()),
            [t] => match t.profiles.as_slice() {
                [] => self
                    .fetch_type(&t.code)
                    .ok_or_else(|| on(&format!("unknown type '{}'", element.type_summary())).into()),
                [p] => self
                    .find_profile(p, t.source_for(p, sd)?)
                    .ok_or_else(|| on(&format!("unknown type profile '{}'", element.type_summary())).into()),
                _ => Err(on(&format!("multiple possible type profiles '{}'", element.type_summary())).into()),
            },
            _ => self.fetch_type("Element").ok_or_else(|| self.missing("the type Element")),
        }
    }

    /// Parses an expression once.
    pub fn parse(&self, source: &str) -> Result<Rc<Expression>> {
        if let Some(e) = self.state.borrow().expressions.get(source) {
            return Ok(e.clone());
        }
        let e = Rc::new(self.engine.parse(source, &host::Functions)?);
        self.state.borrow_mut().expressions.insert(source.to_string(), e.clone());
        Ok(e)
    }

    /// Notes that something inside a resource refers to `id`, or to the resource itself.
    pub fn note_internal_reference(&self, resource: &El, id: &str) {
        let mut state = self.state.borrow_mut();
        state.internal_refs.entry(resource.key()).or_default().insert(id.to_string());
    }

    /// Whether R5 rules or later apply.
    pub fn is_r5_plus(&self) -> bool {
        is_version_from(&self.context.version, 5)
    }

    pub fn is_r4_plus(&self) -> bool {
        is_version_from(&self.context.version, 4)
    }
}

fn is_version_from(version: &str, major: u32) -> bool {
    version.split('.').next().and_then(|v| v.parse::<u32>().ok()).is_some_and(|v| v >= major)
}

/// URLs of the profiles that a profile imposes.
pub fn imposed(sd: &StructureDefinition) -> Vec<Option<crate::tree::Choice<'_>>> {
    let extensions = sd.source.list("extension").iter();
    let imposing = extensions.filter(|e| {
        e.str_at("url").is_some_and(|u| crate::definitions::ext::IMPOSE_PROFILE.contains(&u))
    });
    imposing.map(|e| crate::tree::stated_choice(e, "value")).collect()
}
