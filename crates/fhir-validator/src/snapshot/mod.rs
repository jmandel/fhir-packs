//! Snapshot generation: applying a profile's differential to the snapshot of its base, as Java's
//! `ProfileUtilities` and the classes around it do.
//!
//! `Context` calls this when a structure without a snapshot is fetched. `generate` does the same
//! for a structure that is not in the context, and returns what the generator had to say.

mod constrain;
mod element;
mod engine;
mod lookup;
mod mappings;
mod markdown;
mod navigator;
mod paths;
mod preprocess;
mod sort;
#[cfg(test)]
mod tests;
mod type_root;
mod values;
pub mod xver;

use crate::context::{if_clear, Context, Needed, Resource};
use crate::definitions::{Generated, StructureDefinition, NULL};
use crate::json::Node;
use crate::message::Severity;
use crate::msg;
use crate::package::PackageInfo;
use crate::resolution::Rule;
use crate::tree;
use element::El;
use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::sync::Arc;

pub use engine::{known_characteristics, type_characteristics};
pub use lookup::Children;
pub(crate) use type_root::compare_values;

/// Something the generator has to say about a profile.
#[derive(Debug, Clone, PartialEq)]
pub struct Message {
    pub severity: Severity,
    /// FHIR `issue-type` code.
    pub code: &'static str,
    /// Where in the structure definition, usually as a path into it. Java has none if it names the place by a URL or an id
    /// that is missing.
    pub location: Option<String>,
    pub text: String,
    /// An error that does not stop the snapshot from being used.
    pub ignorable: bool,
    /// Java's generator says that this one comes from the validator.
    pub in_its_name: bool,
}

/// The replacement of a required binding by another, which has to allow only codes of the first.
#[derive(Debug, Clone, PartialEq)]
pub struct UncheckedBinding {
    /// Where to report problems with the new and the old value set.
    pub location: String,
    pub base_location: String,
    /// Canonical URLs of the value sets.
    pub base: String,
    pub derived: String,
}

/// A code in an expansion, with those below it.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Code {
    pub system: String,
    pub version: Option<String>,
    pub code: String,
    pub contains: Vec<Code>,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Expansion {
    /// The value set is too large to expand; `codes` may be incomplete.
    pub too_costly: bool,
    pub codes: Vec<Code>,
}

impl Expansion {
    fn all(&self) -> Vec<&Code> {
        fn add<'e>(codes: &'e [Code], all: &mut Vec<&'e Code>) {
            for c in codes {
                all.push(c);
                add(&c.contains, all);
            }
        }
        let mut all = Vec::new();
        add(&self.codes, &mut all);
        all
    }
}

/// What the generator needs to compare value sets.
pub trait Terminology {
    /// Finds a value set that is not among the loaded resources, on a server. The error is the text of Java's exception.
    fn find(&self, url: &str) -> Result<Option<Resource>, String>;
    /// `None` if the value set cannot be expanded.
    fn expand(&self, value_set: &Resource) -> Option<Expansion>;
    fn contains(&self, value_set: &Resource, code: &Code) -> bool;
}

/// Which references to unknown profiles are accepted.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum UnknownProfiles {
    #[default]
    All,
    /// Not on extensions.
    NonExtensions,
    None,
}

#[derive(Debug, Clone, Default)]
pub struct Options {
    /// Report slices that need more than their slicer allows as errors.
    pub for_publication: bool,
    /// A type slice alone does not limit the types of the sliced element (R4 and later).
    pub new_slicing: bool,
    /// Correct the names of type slices instead of reporting them.
    pub fix_slice_names: bool,
    /// Stop at the first error message.
    pub fail_on_error: bool,
    pub unknown_profiles: UnknownProfiles,
    /// Put the differential in the order of the base first. Errors in it are reported.
    pub sort: bool,
    /// Base for relative links in the base's markdown.
    pub web_url: Option<String>,
}

/// Why there is no snapshot.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Error {
    /// The differential cannot be applied.
    Exception(String),
    /// Java throws an `Error`, which nothing catches.
    Fatal(String),
}

/// How the texts begin that Java gives with a plain `FHIRException` while it makes a snapshot. The others are of the
/// class `DefinitionException`, also what `Options::fail_on_error` turns into an error.
const PLAIN: [&str; 25] = [
    "Ambiguous type",
    "Attempt to use a snapshot on profile",
    "Did not find single slice",
    "Did not find type root",
    "Error at path",
    "Invalid path",
    "Invalid slicing",
    "No path on element in differential in",
    "No path value on element in differential in",
    "Not handled yet: multiple profiles",
    "Profile resolves to",
    "Reference to invalid extension",
    "Reference to invalid version in extension url",
    "Reference to unknown extension",
    "The path must be",
    "The slice name",
    "Type mismatch",
    "Unable to apply additional base",
    "Unable to determine the type of the element at",
    "Unable to find a type profile that conforms to both",
    "Unable to find additional base",
    "Unable to find base definition for logical model",
    "Unable to find parent path",
    "Unable to resolve profile",
    "Unexpected condition in differential",
];

impl Error {
    /// The class of Java's exception, which its command line shows.
    pub fn class(&self) -> &'static str {
        match self {
            Error::Fatal(_) => "java.lang.Error",
            Error::Exception(t) if t.starts_with("Cannot invoke \"") => "java.lang.NullPointerException",
            Error::Exception(t) if t.starts_with("Index ") => "java.lang.IndexOutOfBoundsException",
            Error::Exception(t) if PLAIN.iter().any(|p| t.starts_with(p)) => "org.hl7.fhir.exceptions.FHIRException",
            Error::Exception(_) => "org.hl7.fhir.exceptions.DefinitionException",
        }
    }

    pub fn text(&self) -> &str {
        match self {
            Error::Exception(text) | Error::Fatal(text) => text,
        }
    }
}

impl From<String> for Error {
    fn from(text: String) -> Error {
        Error::Exception(text)
    }
}

impl From<Error> for String {
    fn from(e: Error) -> String {
        match e {
            Error::Exception(text) | Error::Fatal(text) => text,
        }
    }
}

/// Generates a snapshot for a structure from its differential, whether or not it has one.
///
/// Fails if the differential cannot be applied. Otherwise problems are in the result's `generated`.
pub fn generate(
    context: &Context,
    structure: &StructureDefinition,
    options: &Options,
    terminology: Option<&dyn Terminology>,
) -> Result<StructureDefinition, Error> {
    let session = Session { given: Some(structure), ..Session::new(context) };
    let raw = Arc::new(structure.clone());
    let base = session.base_of(&raw)?;
    session.finish(if_clear(|| generate_from(&session, &base, &raw, options, terminology)))
}

/// As `generate`, from a base that may not be what the context has under that URL.
pub fn generate_with_base(
    context: &Context,
    base: &Arc<StructureDefinition>,
    structure: &StructureDefinition,
    options: &Options,
    terminology: Option<&dyn Terminology>,
) -> Result<StructureDefinition, Error> {
    generate_or_leave(context, base, structure, options, terminology).map_err(|(error, _)| error)
}

/// The same. If it fails, this also gives the structure as Java leaves it, which can have the extensions of its base.
pub(crate) fn generate_or_leave(
    context: &Context,
    base: &Arc<StructureDefinition>,
    structure: &StructureDefinition,
    options: &Options,
    terminology: Option<&dyn Terminology>,
) -> Result<StructureDefinition, (Error, StructureDefinition)> {
    let session = Session { given: Some(structure), ..Session::new(context) };
    session.left.borrow_mut().push(Left::default());
    let raw = Arc::new(structure.clone());
    let done = session.finish(if_clear(|| generate_from(&session, base, &raw, options, terminology)));
    done.map_err(|error| {
        let mut left = structure.clone();
        left.source = session.left.take().pop().and_then(|l| l.extended).unwrap_or(left.source);
        (error, left)
    })
}

/// Puts a differential in the order of the base. Also returns what was wrong with it.
pub fn sort_differential(
    context: &Context,
    base: &Arc<StructureDefinition>,
    structure: &StructureDefinition,
) -> Result<(StructureDefinition, Vec<String>), String> {
    let mut errors = Vec::new();
    let session = Session::new(context);
    let sorted = sort::sort_differential(&session, base, structure, false, &mut errors)?;
    let mut result = structure.clone();
    result.differential = Arc::new(sorted);
    Ok((result, errors))
}

fn generate_from(
    session: &Session,
    base: &Arc<StructureDefinition>,
    raw: &Arc<StructureDefinition>,
    options: &Options,
    terminology: Option<&dyn Terminology>,
) -> Result<StructureDefinition, String> {
    let engine = engine::Engine::new(session, options, terminology);
    let mut raw = raw.clone();
    if options.sort {
        let mut errors = Vec::new();
        let sorted = sort::sort_differential(session, base, &raw, true, &mut errors)?;
        let mut copy = raw.as_ref().clone();
        copy.differential = Arc::new(sorted);
        raw = Arc::new(copy);
        for e in errors {
            let text = format!("Error sorting Differential: {e}");
            engine.report_at(Severity::Error, "exception", None, text)?;
        }
    }
    let mut result = engine.generate(base, &raw, options.web_url.as_deref())?;
    let (messages, unchecked) = (engine.take_messages(), engine.unchecked.take());
    let lasting_mappings =
        result.generated.iter().flat_map(|g| g.lasting_mappings.clone()).collect();
    let generated = Generated { messages, unchecked, lasting_mappings, ..Generated::default() };
    result.generated = Some(Arc::new(generated));
    Ok(result)
}

/// What to do about a type without a name in STU3, or a minimum without a value, for which Java makes no snapshot.
#[derive(Clone, Copy, PartialEq, Default)]
pub(crate) enum Faults {
    #[default]
    Fail,
    /// It has failed for one.
    Met,
    Pass,
}

/// Structures whose snapshots are being generated, from the outermost in. Profiles may refer to
/// each other, so generation has to notice when it comes back to one it has started.
pub(crate) struct Session<'c> {
    context: &'c Context,
    /// The structure that this is about, if it is not one of the context.
    given: Option<&'c StructureDefinition>,
    active: RefCell<Vec<Rc<Active>>>,
    /// Structures that need a snapshot of their base first.
    waiting: RefCell<Pending>,
    /// Bases that are made again on the way.
    remade: RefCell<Pending>,
    /// For each of those that wait, what a failure leaves.
    left: RefCell<Vec<Left>>,
    /// The message of the first `Error` that Java throws, which ends everything there. Here it only ends the definition that has it.
    fatal: RefCell<Option<String>>,
    /// Bases that failed when they were made again, by their differentials and by whether names were corrected, with the
    /// reasons. Each member of a long chain would find that out for all that follow.
    failed: RefCell<HashMap<(usize, bool), (Arc<StructureDefinition>, String)>>,
    /// How often something failed because it is at work already. That depends on who asks.
    collisions: Cell<usize>,
    /// What failed for this reason, by its differential, with all that was at work then. It fails again as long as these
    /// are, and trying each member of a chain again and again would double the work with each of them.
    tried: RefCell<HashMap<usize, Tried>>,
    /// If this is for one after the other of a circle, as Java makes them when it goes through all that is loaded.
    in_turn: Option<&'c Turn>,
    /// How often something at work was needed, or what came out that way. All that is being made then depends on who asks.
    met: Cell<usize>,
    faults: Cell<Faults>,
    /// Snapshots that depend on it, by their differentials. They are right as long as the outermost one is being made.
    own: RefCell<HashMap<usize, Arc<Member>>>,
    /// Everything that depends on it, also what failed.
    circle: RefCell<HashMap<usize, Arc<StructureDefinition>>>,
    /// Nobody has gone through all that is loaded, so in Java what is made for the first who asks is there for everyone.
    /// Our programs always go through all before they validate; Java's harness does not.
    is_first_come: bool,
}

/// Structures, the last one first to be done, with their differentials to find them by: there can be thousands.
#[derive(Default)]
struct Pending {
    list: Vec<Arc<StructureDefinition>>,
    count: HashMap<usize, usize>,
}

impl Pending {
    fn push(&mut self, sd: Arc<StructureDefinition>) {
        *self.count.entry(address(&sd)).or_default() += 1;
        self.list.push(sd);
    }

    fn pop(&mut self) {
        let Some(sd) = self.list.pop() else { return };
        let count = self.count.entry(address(&sd)).or_default();
        *count -= 1;
        if *count == 0 {
            self.count.remove(&address(&sd));
        }
    }

    fn has(&self, address: usize) -> bool {
        self.count.contains_key(&address)
    }
}

struct Member {
    done: Arc<StructureDefinition>,
    /// With itself.
    needed: Needed,
}

/// The members of a circle by their differentials, and what is there of them so far.
#[derive(Default)]
pub(crate) struct Turn {
    pub members: HashSet<usize>,
    pub made: RefCell<HashMap<usize, Arc<StructureDefinition>>>,
}

struct Tried {
    at_work: HashSet<usize>,
    done: Arc<StructureDefinition>,
}

struct Active {
    raw: Arc<StructureDefinition>,
    /// The snapshot so far.
    elements: Rc<RefCell<Vec<El>>>,
    /// Java marks an unfinished structure as done when some lookups find it, and then lets others
    /// use it.
    usable: Cell<bool>,
    /// The engine at work on it, which generates only what it needs itself.
    in_engine: usize,
}

/// So many structures can be based on each other, as the snapshot of each is made while the one before waits.
const MAX_BASES: usize = 5000;

/// Copies of a structure share their differential.
pub(crate) fn address(sd: &Arc<StructureDefinition>) -> usize {
    Arc::as_ptr(&sd.differential) as usize
}

/// A structure found while generating another.
#[derive(Clone)]
pub(crate) struct Found {
    pub sd: Arc<StructureDefinition>,
    /// The snapshot is not finished.
    pub partial: bool,
}

/// What there is of a structure if its generation fails.
#[derive(Default)]
struct Left {
    /// The structure with the extensions of its base. Java adds them first, and leaves them there.
    extended: Option<Node>,
    /// Whether Java has begun with an empty snapshot, which it removes.
    has_begun: bool,
    /// The structure for content.
    mended: Option<Arc<StructureDefinition>>,
}

impl<'c> Session<'c> {
    pub fn new(context: &'c Context) -> Session<'c> {
        Session {
            context,
            given: None,
            active: RefCell::default(),
            waiting: RefCell::default(),
            remade: RefCell::default(),
            left: RefCell::default(),
            fatal: RefCell::default(),
            failed: RefCell::default(),
            collisions: Cell::default(),
            faults: Cell::default(),
            tried: RefCell::default(),
            in_turn: None,
            met: Cell::default(),
            own: RefCell::default(),
            circle: RefCell::default(),
            is_first_come: !context.is_all_made(),
        }
    }

    pub fn in_turn(context: &'c Context, turn: &'c Turn) -> Session<'c> {
        Session { in_turn: Some(turn), ..Session::new(context) }
    }

    /// Notes that Java throws an `Error` here rather than an exception.
    fn fatal(&self, text: String) -> String {
        self.fatal.borrow_mut().get_or_insert_with(|| text.clone());
        text
    }

    fn finish(&self, result: Result<StructureDefinition, String>) -> Result<StructureDefinition, Error> {
        let fatal = self.fatal.take();
        result.map_err(|text| if fatal.as_ref() == Some(&text) { Error::Fatal(text) } else { Error::Exception(text) })
    }

    fn active(&self, raw: &Arc<StructureDefinition>) -> Option<Rc<Active>> {
        self.active.borrow().iter().find(|a| Arc::ptr_eq(&a.raw, raw)).cloned()
    }

    fn partial(&self, active: &Active) -> Found {
        self.note_met();
        let mut sd = active.raw.as_ref().clone();
        let elements = active.elements.borrow();
        sd.set_elements(Arc::new(elements.iter().map(|e| e.into_definition()).collect()));
        Found { sd: Arc::new(sd), partial: true }
    }

    /// The structure with its snapshot. Fails if that is what is being generated.
    fn complete(&self, raw: Arc<StructureDefinition>) -> Result<Found, String> {
        if let Some(active) = self.active(&raw) {
            if active.usable.get() {
                return Ok(self.partial(&active));
            }
            let url = raw.versioned_url();
            self.note_collision();
            return Err(format!(
                "Attempt to fetch the profile {url} while generating the snapshot for it"
            ));
        }
        Ok(Found { sd: self.usable(self.with_snapshot(raw)), partial: false })
    }

    /// A structure that another one needs. The one for content needs those for content.
    fn usable(&self, sd: Arc<StructureDefinition>) -> Arc<StructureDefinition> {
        let can_be_mended = sd.lacks_snapshot() && sd.generated.as_ref().is_some_and(|g| g.mended.is_some());
        if can_be_mended && self.passes_fault() { sd.for_content() } else { sd }
    }

    /// As `complete`, but returns an unfinished structure instead of failing.
    fn complete_or_partial(&self, raw: Arc<StructureDefinition>) -> Found {
        if let Some(active) = self.active(&raw) {
            if !active.elements.borrow().is_empty() {
                active.usable.set(true);
            }
            return self.partial(&active);
        }
        Found { sd: self.usable(self.with_snapshot(raw)), partial: false }
    }

    /// Generates the snapshot if there is none. If that fails there is still none, and `generated`
    /// says why.
    pub fn with_snapshot(&self, raw: Arc<StructureDefinition>) -> Arc<StructureDefinition> {
        if raw.has_snapshot() && !needs_regeneration(&raw) {
            return raw;
        }
        if raw.generated.is_some() {
            return raw;
        }
        if self.given.is_some() && !self.is_first_come && !self.is_idle() {
            // All that is loaded was made, as far as it can be, before Java came to one that is not. So nothing of it is made
            // on behalf of another one here.
            return self.context.completed(raw);
        }
        let is_first = self.is_idle() && self.in_turn.is_none();
        if let Some(done) = self.known(&raw, is_first) {
            return done;
        }
        crate::budget::look_at_once();
        let failed = |error, left: Left| {
            let mut failed = raw.as_ref().clone();
            failed.set_elements(Arc::default());
            failed.source = left.extended.unwrap_or(failed.source);
            let (is_removed, mended) = (left.has_begun, left.mended);
            failed.generated = Some(Arc::new(Generated { error: Some(error), is_removed, mended, ..Generated::default() }));
            failed
        };
        if let Err(error) = self.check_not_waiting(&raw) {
            return Arc::new(failed(error, Left::default()));
        }
        let own = address(&raw);
        let tried = self.tried.borrow().get(&own).filter(|t| t.at_work.is_subset(&self.at_work())).map(|t| t.done.clone());
        if let Some(done) = tried {
            self.note_collision();
            return done;
        }
        if self.waiting.borrow().list.len() >= MAX_BASES {
            // Own text: Java's stack is full after some hundreds.
            return Arc::new(failed(format!("{} is based on too many others", raw.versioned_url()), Left::default()));
        }
        self.waiting.borrow_mut().push(raw.clone());
        self.left.borrow_mut().push(Left::default());
        let (collisions, met) = (self.collisions.get(), self.met.get());
        // Each passes over faults, or not, for itself.
        let faults = self.faults.replace(Faults::Fail);
        let (result, mut needed) = self.context.noting(|| if_clear(|| self.generate_missing(&raw)));
        let mut left = self.left.borrow_mut().last_mut().map(std::mem::take).unwrap_or_default();
        if result.is_err() && self.faults.get() == Faults::Met {
            // If something else is wrong too, content is told that.
            left.mended = Some(self.mended(&raw).unwrap_or_else(|error| Arc::new(failed(error, Left::default()))));
        }
        self.faults.set(faults);
        self.waiting.borrow_mut().pop();
        self.left.borrow_mut().pop();
        let has_collided = self.collisions.get() != collisions;
        let is_made = result.is_ok();
        let mut done = Arc::new(result.unwrap_or_else(|error| failed(error, left)));
        if self.met.get() == met || self.is_first_come && (is_made || !has_collided) {
            if is_made {
                // Those that needed this one may get it now.
                self.tried.borrow_mut().clear();
            }
            return self.context.set_generated(raw, done, needed, false);
        }
        self.circle.borrow_mut().insert(own, raw.clone());
        if is_first && !self.is_first_come {
            if has_collided || !is_made {
                // Whoever goes through all may have got another one of the circle first, and then this one, even if it is
                // the other one that fails.
                let circle: Vec<_> = self.circle.borrow().values().cloned().collect();
                let (turned, more) = self.context.noting(|| self.context.made_in_turn(&raw, &circle));
                if let Some(turned) = turned {
                    (done, needed) = (turned, more);
                }
            }
            self.forget_circle();
            return self.context.set_generated(raw, done, needed, true);
        }
        self.context.note_needed(&needed);
        if has_collided && !is_made {
            // With other ones at work it may be made.
            self.tried.borrow_mut().insert(own, Tried { at_work: self.at_work(), done: done.clone() });
            return done;
        }
        if is_made {
            self.tried.borrow_mut().clear();
        }
        let itself = [Arc::as_ptr(&raw) as usize];
        self.context.note_needed(&itself);
        let needed = needed.iter().copied().chain(itself).collect();
        match self.in_turn.filter(|t| t.members.contains(&own)) {
            Some(turn) => drop(turn.made.borrow_mut().insert(own, done.clone())),
            None => drop(self.own.borrow_mut().insert(own, Arc::new(Member { done: done.clone(), needed }))),
        }
        done
    }

    /// Whether nothing of the context is being made. A structure that is not one of it is in no circle.
    fn is_idle(&self) -> bool {
        self.waiting.borrow().list.is_empty() && self.remade.borrow().list.is_empty()
    }

    /// The structure with the snapshot that was made for it before. One that depends on who asks is known for whoever asks for
    /// it first, and here once it was made here.
    fn known(&self, raw: &Arc<StructureDefinition>, is_first: bool) -> Option<Arc<StructureDefinition>> {
        let address = address(raw);
        let own = self.own.borrow().get(&address).cloned();
        if let Some(member) = own {
            self.note_met();
            self.context.note_needed(&member.needed);
            return Some(member.done.clone());
        }
        let in_turn = self.in_turn.and_then(|t| t.made.borrow().get(&address).cloned());
        if in_turn.is_some() {
            self.note_met();
            return in_turn;
        }
        self.context.generated(raw, is_first || self.is_first_come)
    }

    /// The next one is asked for first again.
    fn forget_circle(&self) {
        self.own.borrow_mut().clear();
        self.circle.borrow_mut().clear();
        self.tried.borrow_mut().clear();
    }

    /// Keeps the structure being generated as it is once the extensions of its base are there.
    fn note_extended(&self, raw: &StructureDefinition, source: &Node) {
        self.note_left(raw, |left| left.extended = Some(source.clone()));
    }

    /// Notes that everything that Java checks before it touches the snapshot was right.
    fn note_begun(&self, raw: &StructureDefinition) {
        self.note_left(raw, |left| left.has_begun = true);
    }

    fn note_left(&self, raw: &StructureDefinition, note: impl FnOnce(&mut Left)) {
        // A base that is made again on the way is not the one.
        let waiting = self.waiting.borrow();
        if !waiting.list.last().map(|w| w.as_ref()).or(self.given).is_some_and(|w| w.url == raw.url && w.version == raw.version) {
            return;
        }
        if let Some(last) = self.left.borrow_mut().last_mut() {
            note(last);
        }
    }

    /// Notes that something failed because it is at work already.
    fn note_collision(&self) {
        self.note_met();
        self.collisions.set(self.collisions.get() + 1);
    }

    fn note_met(&self) {
        self.met.set(self.met.get() + 1);
    }

    /// Makes a base again, unless that has failed before and would fail in the same way. The snapshots that this needs are
    /// those that the base has needed itself, so they are noted already.
    fn remake(
        &self,
        base: &Arc<StructureDefinition>,
        fix_slice_names: bool,
        make: impl FnOnce() -> Result<StructureDefinition, String>,
    ) -> Result<StructureDefinition, String> {
        let key = (address(base), fix_slice_names);
        if let Some((_, error)) = self.failed.borrow().get(&key) {
            return Err(error.clone());
        }
        let met = self.met.get();
        self.remade.borrow_mut().push(base.clone());
        let made = make();
        self.remade.borrow_mut().pop();
        if let (Err(error), true) = (&made, met == self.met.get()) {
            self.failed.borrow_mut().insert(key, (base.clone(), error.clone()));
        }
        made
    }

    /// The structures that are being generated, or wait for that, or are made again.
    fn at_work(&self) -> HashSet<usize> {
        let (waiting, remade, active) = (self.waiting.borrow(), self.remade.borrow(), self.active.borrow());
        waiting.list.iter().chain(&remade.list).chain(active.iter().map(|a| &a.raw)).map(address).collect()
    }

    /// Fails for a structure that has itself among its bases. Java runs out of stack.
    fn check_not_waiting(&self, sd: &Arc<StructureDefinition>) -> Result<(), String> {
        // Copies share the differential; another structure may well have the same URL.
        let own = address(sd);
        if !self.waiting.borrow().has(own) && !self.remade.borrow().has(own) {
            return Ok(());
        }
        self.note_collision();
        // Own text: Java follows them until its stack is full.
        Err(format!("{} is based on itself", sd.versioned_url()))
    }

    fn base_of(&self, raw: &Arc<StructureDefinition>) -> Result<Arc<StructureDefinition>, String> {
        let Some(base_url) = &raw.base else {
            // Java looks for the one without a name, if there is an id or an extension in its place.
            if tree::has(&raw.source, "baseDefinition") {
                return Err(msg!("Profile___base__could_not_be_resolved", raw.shown_name(), raw.shown_url(), NULL));
            }
            return Err(msg!("Profile___has_no_base_and_no_snapshot", raw.shown_name(), raw.shown_url()));
        };
        let rule = Rule::of(&raw.source, "baseDefinition")?;
        let base = self.fetch(base_url, rule.from(raw).and_then(|sd| sd.package.as_deref()))?.ok_or_else(|| {
            msg!("Profile___base__could_not_be_resolved", raw.shown_name(), raw.shown_url(), base_url)
        })?;
        Ok(base.sd)
    }

    /// The structure as content needs it, if it failed for something that Java makes too much of. For content that fault ends
    /// the validation in Java, and ours goes on: `type-without-a-code` and `property-without-a-value` in the ledger.
    fn mended(&self, raw: &Arc<StructureDefinition>) -> Result<Arc<StructureDefinition>, String> {
        let (collisions, met) = (self.collisions.get(), self.met.get());
        self.faults.set(Faults::Pass);
        let made = if_clear(|| self.generate_missing(raw));
        self.collisions.set(collisions);
        self.met.set(met);
        made.map(Arc::new)
    }

    /// Whether to go on after one of the faults that `mended` passes over.
    pub(crate) fn passes_fault(&self) -> bool {
        let passes = self.faults.get() == Faults::Pass;
        if !passes {
            self.faults.set(Faults::Met);
        }
        passes
    }

    fn generate_missing(
        &self,
        raw: &Arc<StructureDefinition>,
    ) -> Result<StructureDefinition, String> {
        let base = self.base_of(raw)?;
        let options = Options {
            fix_slice_names: true,
            sort: base.constraint,
            web_url: web_url(&base),
            ..Options::default()
        };
        let mut result = generate_from(self, &base, raw, &options, None)?;
        let mut generated = Generated::default();
        if let Some(g) = &result.generated {
            generated.messages = g.messages.clone();
            generated.unchecked = g.unchecked.clone();
            generated.lasting_mappings = g.lasting_mappings.clone();
            let failure = g.messages.iter().find(|m| m.severity.is_error() && !m.ignorable);
            generated.error = failure.map(|m| {
                let (name, url) = (raw.shown_name(), raw.shown_url());
                msg!("Profile___element__Error_generating_snapshot_", name, url, m.location.as_ref(), &m.text)
            });
        }
        result.generated = Some(Arc::new(generated));
        Ok(result)
    }

    /// Finds a structure by canonical URL or type name, preferring what `source` depends on.
    fn fetch(&self, url: &str, source: Option<&PackageInfo>) -> Result<Option<Found>, String> {
        self.context.structure_raw(url, source).map(|sd| self.complete(sd)).transpose()
    }

    fn fetch_or_partial(&self, url: &str) -> Option<Found> {
        self.context.structure_raw(url, None).map(|sd| self.complete_or_partial(sd))
    }

    /// As `find_profile`, for a reference with a rule about versions.
    fn find_profile_by(&self, rule: Rule, url: &str, source: &StructureDefinition) -> Result<Option<Found>, String> {
        self.find_profile(url, rule.from(source).and_then(|sd| sd.package.as_deref()))
    }

    /// What a definition is based on.
    fn find_base(&self, sd: &StructureDefinition) -> Result<Option<Found>, String> {
        let Some(base) = &sd.base else { return Ok(None) };
        self.find_profile_by(Rule::of(&sd.source, "baseDefinition")?, base, sd)
    }

    /// `ProfileUtilities.findProfile`: also knows extensions for elements of other versions.
    fn find_profile(
        &self,
        url: &str,
        source: Option<&PackageInfo>,
    ) -> Result<Option<Found>, String> {
        let url = url.split('#').next().unwrap_or(url);
        let source = source.filter(|p| !crate::version::is_core_package(&p.id));
        if let Some(found) = self.context.profile_raw(url, source).map(|sd| self.complete(sd)).transpose()? {
            return Ok(Some(found));
        }
        // An element of another version of FHIR, whatever version of its extension is asked for.
        let url = url.split('|').next().unwrap_or(url);
        if self.context.xver().status(url) != xver::Status::Valid {
            return Ok(None);
        }
        let Some(sd) = self.context.xver().definition(url) else { return Ok(None) };
        let found = self.complete(sd)?;
        // Java makes these on the spot, so what goes wrong there goes wrong here.
        match found.sd.generated.as_ref().and_then(|g| g.error.clone()) {
            Some(error) => Err(error),
            None => Ok(Some(found)),
        }
    }

    fn fetch_type(&self, name: &str) -> Result<Option<Found>, String> {
        self.context.type_raw(name)?.map(|sd| self.complete(sd)).transpose()
    }

    /// The same for a type that may be missing.
    fn fetch_type_stated(&self, name: Option<&str>) -> Result<Option<Found>, String> {
        self.context.type_stated(name)?.map(|sd| self.complete(sd)).transpose()
    }
}

/// Where a structure's pages are. Packages do not say, but Java makes links in them absolute, unlike
/// in what does not come from a package, or has no id there: that is read in another way (`loadFromPackageInt`).
fn web_url(sd: &StructureDefinition) -> Option<String> {
    let has_id = sd.source.str_at("id").is_some_and(|id| !id.is_empty());
    (sd.package.is_some() && has_id).then(String::new)
}

/// Published snapshots that were made by a faulty generator.
pub(crate) fn is_faulty(url: &str) -> bool {
    url == "http://hl7.org/fhir/uv/sdc/StructureDefinition/sdc-questionnaireresponse"
}

fn needs_regeneration(sd: &StructureDefinition) -> bool {
    is_faulty(&sd.url) && sd.generated.is_none()
}
