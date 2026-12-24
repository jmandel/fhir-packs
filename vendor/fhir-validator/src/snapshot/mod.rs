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
pub mod xver;

use crate::context::{Context, Resource};
use crate::definitions::{Generated, StructureDefinition, NULL};
use crate::json::Node;
use crate::message::Severity;
use crate::msg;
use crate::package::PackageInfo;
use crate::tree;
use element::El;
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;

pub use engine::{known_characteristics, type_characteristics};
pub use lookup::Children;

/// Something the generator has to say about a profile.
#[derive(Debug, Clone, PartialEq)]
pub struct Message {
    pub severity: Severity,
    /// FHIR `issue-type` code.
    pub code: &'static str,
    /// Where in the structure definition, usually as a path into it.
    pub location: String,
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
    /// Finds a value set that is not among the loaded resources, on a server.
    fn find(&self, url: &str) -> Option<Resource>;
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
    let session = Session::new(context);
    let raw = Arc::new(structure.clone());
    let base = session.base_of(&raw)?;
    session.finish(generate_from(&session, &base, &raw, options, terminology))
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
    let done = session.finish(generate_from(&session, base, &raw, options, terminology));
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
            engine.report(Severity::Error, "exception", "", text)?;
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

/// Structures whose snapshots are being generated, from the outermost in. Profiles may refer to
/// each other, so generation has to notice when it comes back to one it has started.
pub(crate) struct Session<'c> {
    context: &'c Context,
    /// The structure that this is about, if it is not one of the context.
    given: Option<&'c StructureDefinition>,
    active: RefCell<Vec<Rc<Active>>>,
    /// Structures that need a snapshot of their base first.
    waiting: RefCell<Vec<Arc<StructureDefinition>>>,
    /// Bases that are made again on the way.
    remade: RefCell<Vec<Arc<StructureDefinition>>>,
    /// For each of those that wait, what a failure leaves.
    left: RefCell<Vec<Left>>,
    /// The message of the first `Error` that Java throws, which ends everything.
    fatal: RefCell<Option<String>>,
    /// Bases that failed when they were made again, by their differentials and by whether names were corrected, with the
    /// reasons. Each member of a long chain would find that out for all that follow.
    failed: RefCell<HashMap<(usize, bool), (Arc<StructureDefinition>, String)>>,
    /// How often something failed because it is at work already. That depends on who asks.
    collisions: Cell<usize>,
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
        }
    }

    /// Notes that Java throws an `Error` here rather than an exception.
    fn fatal(&self, text: String) -> String {
        self.fatal.borrow_mut().get_or_insert_with(|| text.clone());
        text
    }

    fn finish(&self, result: Result<StructureDefinition, String>) -> Result<StructureDefinition, Error> {
        match self.fatal.take() {
            Some(text) => Err(Error::Fatal(text)),
            None => result.map_err(Error::Exception),
        }
    }

    fn active(&self, raw: &Arc<StructureDefinition>) -> Option<Rc<Active>> {
        self.active.borrow().iter().find(|a| Arc::ptr_eq(&a.raw, raw)).cloned()
    }

    fn partial(&self, active: &Active) -> Found {
        let mut sd = active.raw.as_ref().clone();
        let elements = active.elements.borrow();
        sd.snapshot = Arc::new(elements.iter().map(|e| e.into_definition()).collect());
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
        Ok(Found { sd: self.with_snapshot(raw), partial: false })
    }

    /// As `complete`, but returns an unfinished structure instead of failing.
    fn complete_or_partial(&self, raw: Arc<StructureDefinition>) -> Found {
        if let Some(active) = self.active(&raw) {
            if !active.elements.borrow().is_empty() {
                active.usable.set(true);
            }
            return self.partial(&active);
        }
        Found { sd: self.with_snapshot(raw), partial: false }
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
        if let Some(done) = self.context.generated(&raw) {
            return done;
        }
        let failed = |error, left: Left| {
            let mut failed = raw.as_ref().clone();
            failed.snapshot = Arc::default();
            failed.source = left.extended.unwrap_or(failed.source);
            failed.generated =
                Some(Arc::new(Generated { error: Some(error), is_removed: left.has_begun, ..Generated::default() }));
            failed
        };
        if let Err(error) = self.check_not_waiting(&raw) {
            return Arc::new(failed(error, Left::default()));
        }
        self.waiting.borrow_mut().push(raw.clone());
        self.left.borrow_mut().push(Left::default());
        let (result, needed) = self.context.noting(|| self.generate_missing(&raw));
        self.waiting.borrow_mut().pop();
        let left = self.left.borrow_mut().pop().unwrap_or_default();
        let done = Arc::new(result.unwrap_or_else(|error| failed(error, left)));
        self.context.set_generated(raw, done, needed)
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
        if !waiting.last().map(|w| w.as_ref()).or(self.given).is_some_and(|w| w.url == raw.url && w.version == raw.version) {
            return;
        }
        if let Some(last) = self.left.borrow_mut().last_mut() {
            note(last);
        }
    }

    /// Notes that something failed because it is at work already.
    fn note_collision(&self) {
        self.collisions.set(self.collisions.get() + 1);
    }

    /// Makes a base again, unless that has failed before and would fail in the same way. The snapshots that this needs are
    /// those that the base has needed itself, so they are noted already.
    fn remake(
        &self,
        base: &Arc<StructureDefinition>,
        fix_slice_names: bool,
        make: impl FnOnce() -> Result<StructureDefinition, String>,
    ) -> Result<StructureDefinition, String> {
        let key = (Arc::as_ptr(&base.differential) as usize, fix_slice_names);
        if let Some((_, error)) = self.failed.borrow().get(&key) {
            return Err(error.clone());
        }
        let before = self.collisions.get();
        self.remade.borrow_mut().push(base.clone());
        let made = make();
        self.remade.borrow_mut().pop();
        if let (Err(error), true) = (&made, before == self.collisions.get()) {
            self.failed.borrow_mut().insert(key, (base.clone(), error.clone()));
        }
        made
    }

    /// Fails for a structure that has itself among its bases. Java runs out of stack.
    fn check_not_waiting(&self, sd: &StructureDefinition) -> Result<(), String> {
        // Copies share the differential; another structure may well have the same URL.
        let same = |w: &Arc<StructureDefinition>| Arc::ptr_eq(&w.differential, &sd.differential);
        match self.waiting.borrow().iter().any(same) || self.remade.borrow().iter().any(same) {
            true => {
                self.note_collision();
                Err(format!("{} is based on itself", sd.versioned_url()))
            }
            false => Ok(()),
        }
    }

    fn base_of(&self, raw: &Arc<StructureDefinition>) -> Result<Arc<StructureDefinition>, String> {
        let Some(base_url) = &raw.base else {
            // Java looks for the one without a name, if there is an id or an extension in its place.
            if tree::has(&raw.source, "baseDefinition") {
                return Err(msg!("Profile___base__could_not_be_resolved", &raw.name, &raw.url, NULL));
            }
            return Err(msg!("Profile___has_no_base_and_no_snapshot", &raw.name, &raw.url));
        };
        let base = self.fetch(base_url, raw.package.as_deref())?.ok_or_else(|| {
            msg!("Profile___base__could_not_be_resolved", &raw.name, &raw.url, base_url)
        })?;
        Ok(base.sd)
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
                let (name, url) = (&raw.name, &raw.url);
                msg!("Profile___element__Error_generating_snapshot_", name, url, Some(&m.location).filter(|l| !l.is_empty()), &m.text)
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

    /// `ProfileUtilities.findProfile`: also knows extensions for elements of other versions.
    fn find_profile(
        &self,
        url: &str,
        source: Option<&PackageInfo>,
    ) -> Result<Option<Found>, String> {
        let url = url.split('#').next().unwrap_or(url);
        let source = source.filter(|p| !crate::version::is_core_package(&p.id));
        if let Some(found) = self.fetch(url, source)? {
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
}

/// Where a structure's pages are. Packages do not say, but Java makes links in them absolute, unlike
/// in what does not come from a package.
fn web_url(sd: &StructureDefinition) -> Option<String> {
    sd.package.as_ref().map(|_| String::new())
}

/// Published snapshots that were made by a faulty generator.
pub(crate) fn is_faulty(url: &str) -> bool {
    url == "http://hl7.org/fhir/uv/sdc/StructureDefinition/sdc-questionnaireresponse"
}

fn needs_regeneration(sd: &StructureDefinition) -> bool {
    is_faulty(&sd.url) && sd.generated.is_none()
}
