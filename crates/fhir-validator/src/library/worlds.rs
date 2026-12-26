//! Contexts for choices of packages, kept for the next content that needs the same ones.
//!
//! Own texts: Java has no library of packages.

use super::room::{Keeper, Need, Place, Room};
use super::{links::{self, Link}, Base, Choice, Library, Wanted, Wishes};
use crate::context::Context;
use crate::convert::{xml, Release};
use crate::element::Format;
use crate::formats::map_loader;
use crate::json::{self, Node};
use crate::online::fetcher::{latest_packages, standard_packages};
use crate::online::packages::Packages;
use crate::package::{root_properties, Package};
use crate::terminology::Shared;
use crate::timezone::TimeZone;
use crate::validator::{typed, EarlyReading};
use crate::version;
use std::cell::Cell;
use std::collections::hash_map::Entry;
use std::collections::{BTreeSet, HashMap, HashSet};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};

/// Everything that content is validated with, but for a terminology server.
pub struct World {
    /// The version of FHIR and the guides.
    pub choice: Choice,
    pub context: Arc<Context>,
    pub shared: Arc<Shared>,
    /// Where the packages in the context came from. Without a network it has no others.
    pub packages: Arc<Packages>,
    /// The context without [`Always::definitions`].
    bare: Arc<Context>,
}

impl World {
    /// For packages that were not chosen from a library.
    pub fn new(choice: Choice, context: Context, packages: Arc<Packages>) -> World {
        let names = context.packages().map(|p| p.vid()).collect();
        let context = Arc::new(context);
        World { choice, bare: context.clone(), context, shared: Arc::new(Shared::of(names)), packages }
    }

    /// Whether it has a definition, perhaps with a version, or can make it from those of another version of FHIR.
    pub fn has(&self, reference: &str) -> bool {
        self.context.fetch_any_raw(reference).is_some() || self.context.xver().matches(reference)
    }

    /// The same definitions without anything that was worked out from them, which grows with what the content asks
    /// for.
    pub fn renewed(&self) -> World {
        World {
            choice: self.choice.clone(),
            context: Arc::new(self.context.renewed()),
            shared: Arc::new(self.shared.renewed()),
            packages: self.packages.clone(),
            bare: self.bare.clone(),
        }
    }
}

/// Where a context is, so that whoever needs it while it is made waits for it.
#[derive(Default)]
struct Slot {
    world: Mutex<Option<Arc<World>>>,
    used: AtomicU64,
}

/// The first says which locks agree about names: with another one the same guides can depend on other packages.
type Key = (u64, String, Vec<String>);

/// Takes away the place of a context that is not finished, also when making it panics: everyone else would wait for it, or
/// look for it again and again. Whoever waits finds out as soon as the lock on the place is free, and begins anew.
struct Unfinished<'a>(&'a Kept, Option<&'a Key>);

impl Drop for Unfinished<'_> {
    fn drop(&mut self) {
        if let Some(key) = self.1 {
            self.0.slots().remove(key);
        }
    }
}

/// Whether contexts with guides are made from it. They share its packages, so dropping it frees little while they are there,
/// and all requests need it.
fn is_base(key: &Key) -> bool {
    key.2.is_empty()
}

/// The contexts that are kept. One that nobody uses can be dropped at any time.
struct Kept {
    slots: Mutex<HashMap<Key, Arc<Slot>>>,
    library: Arc<Library>,
}

impl Kept {
    fn slots(&self) -> MutexGuard<'_, HashMap<Key, Arc<Slot>>> {
        self.slots.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Notes that a context is needed now, if it is there. Returns the time.
    fn touch(&self, key: &Key, now: u64) -> u64 {
        if let Some(slot) = self.slots().get(key) {
            slot.used.store(now, Ordering::Relaxed);
        }
        now
    }

    /// Whether a context is there, or is being made.
    fn has(&self, key: &Key) -> bool {
        let slot = self.slots().get(key).cloned();
        slot.is_some_and(|s| s.world.try_lock().map_or(true, |w| w.is_some()))
    }

    /// The contexts that are not being made.
    fn worlds(&self) -> Vec<Arc<World>> {
        self.slots().values().filter_map(|s| s.world.try_lock().ok()?.clone()).collect()
    }
}

impl Keeper for Kept {
    fn oldest(&self, spared: &[u64]) -> Option<(bool, u64)> {
        let slots = self.slots();
        let is_idle = |s: &Arc<Slot>| s.world.try_lock().is_ok_and(|w| w.as_ref().is_some_and(|w| Arc::strong_count(w) == 1));
        let idle = slots.iter().filter(|(_, s)| is_idle(s)).map(|(k, s)| (is_base(k), s.used.load(Ordering::Relaxed)));
        idle.filter(|(_, used)| !spared.contains(used)).min()
    }

    fn drop_one(&self, used: u64) {
        let mut slots = self.slots();
        let Some(key) = slots.iter().find(|(_, s)| s.used.load(Ordering::Relaxed) == used).map(|(k, _)| k.clone()) else { return };
        let Some(world) = slots[&key].world.try_lock().ok().and_then(|mut w| w.take_if(|w| Arc::strong_count(w) == 1)) else { return };
        slots.remove(&key);
        drop(slots);
        // The next time it is known how much was read of these packages.
        world.context.used_packages().for_each(|p| self.library.learn_size(&p));
    }

    fn size(&self) -> (usize, usize) {
        let worlds = self.worlds();
        let mut packages: Vec<Arc<Package>> = worlds.iter().flat_map(|w| w.context.used_packages()).collect();
        packages.sort_by_key(|p| Arc::as_ptr(p) as usize);
        packages.dedup_by_key(|p| Arc::as_ptr(p) as usize);
        let own: usize = worlds.iter().map(|w| w.context.derived_size() + w.shared.size()).sum();
        (worlds.len(), own + packages.iter().map(|p| p.size()).sum::<usize>())
    }
}

/// What every context has besides the packages.
#[derive(Clone, Default)]
pub struct Always {
    /// Packages to load in place of those that Java always loads.
    pub load: Option<Vec<String>>,
    /// For dates that have none.
    pub time_zone: TimeZone,
    /// Files with definitions that do not come from a package, and that replace those that do: names and content.
    pub definitions: Vec<(String, String)>,
}

impl Always {
    /// The beginning of every context, whether its packages are chosen or not. What concerns all packages, such as a
    /// time zone, has to be set here, before any other package is loaded.
    pub fn begin(&self, core: Arc<Package>) -> Context {
        let mut context = Context::new(core);
        context.time_zone = self.time_zone;
        context
    }
}

/// Makes a definition from a file available, which was written for a version of FHIR. Anything else is ignored. As in
/// Java, a definition that its typed parsers refuse is an error. Returns whether it is one.
pub fn add_definition(context: &mut Context, name: &str, text: &str, version: &str) -> Result<bool, String> {
    let resource = read_one(context, context, name, text, version)?;
    resource.map_or(Ok(false), |r| context.add_definition_of(r, version).map(|()| true))
}

/// The same for one that was named to be loaded, and not to be validated. An ImplementationGuide does more then. `other`
/// knows the types of `version` if that is not the context's.
pub fn add_named_definition(context: &mut Context, other: Option<&Context>, name: &str, text: &str, version: &str) -> Result<bool, String> {
    let resource = read_one(context, other.unwrap_or(context), name, text, version)?;
    resource.map_or(Ok(false), |r| context.add_named_definition_of(r, version).map(|()| true))
}

fn read_one(context: &Context, types: &Context, name: &str, text: &str, version: &str) -> Result<Option<Node>, String> {
    if name.ends_with(MAP) || name.ends_with(".txt") {
        return read_map(name, text, version).map(Some);
    }
    // Some definitions get their URL from an extension.
    let is_one = |kind: Option<&str>, url: Option<&str>| url.is_some() || matches!(kind, Some("NamingSystem" | "Basic"));
    let is_definition = |n: &Node| is_one(n.str_at("resourceType"), n.str_at("url"));
    // Definitions that are loaded can be for any type, and may have nothing to read others with. So this only looks at the outline.
    let is_other = || match name.contains(".json") {
        true => json::parse(text).is_ok_and(|n| !is_definition(&n)),
        false => xml::outline(text).is_ok_and(|(kind, url)| context.fetch_type(&kind).is_some() && !is_one(Some(&kind), url.as_deref())),
    };
    // Most files are no definitions, and are large at times. The typed parsers take much longer to find that out.
    let may_be_none = name.contains(".json") && root_properties(text.as_bytes(), &["url"], &[]).is_empty();
    if may_be_none && context.read_definition(name, text).is_ok_and(|n| is_surely_no_definition(&n)) {
        return Ok(None);
    }
    match typed::read_definition(types, text, !name.contains(".json")) {
        Ok(found) => Ok(Some(found).filter(is_definition)),
        // Whoever wants to know what is wrong with something else asks `check_resource`.
        Err(_) if is_other() => Ok(None),
        Err(e) => Err(format!("{name}: {e}")),
    }
}

/// Whether no parser can find a definition in this: it has one type, which is another one, and nothing by the name of `url`.
fn is_surely_no_definition(node: &Node) -> bool {
    let Some(root) = node.as_object() else { return false };
    let is_other = |t: &str| !t.is_empty() && t.bytes().all(|b| b.is_ascii_alphabetic()) && !matches!(t, "NamingSystem" | "Basic");
    let mut types = root.props.iter().filter(|p| p.name == "resourceType");
    types.next().and_then(|p| p.value.as_str()).is_some_and(is_other) && types.next().is_none() && root.props.iter().all(|p| p.name != "url")
}

/// The ending of names of definitions that are in the mapping language. A text can be one as well.
pub const MAP: &str = ".fml";

/// A StructureMap in the mapping language.
fn read_map(name: &str, text: &str, version: &str) -> Result<Node, String> {
    match Release::of(version) {
        Some(release) if release > Release::R3 => map_loader::load(text, release),
        _ => Err(format!("Unsupported format for {name}")),
    }
}

/// Whether Java's typed parsers read something that is no definition, and what they say if not.
pub fn check_resource(context: &Context, name: &str, text: &str) -> Result<(), String> {
    typed::read_definition(context, text, !name.contains(".json")).map(|_| ())
}

/// Makes contexts, and keeps them as long as there is room.
pub struct Worlds {
    pub library: Arc<Library>,
    pub always: Always,
    pub room: Arc<Room>,
    kept: Arc<Kept>,
    edition: u64,
}

/// What a context takes besides its packages.
const FOR_CONTEXT: usize = 48 << 20;

impl Worlds {
    pub fn new(library: Arc<Library>, always: Always, room: Arc<Room>) -> Worlds {
        let kept = Arc::new(Kept { slots: Mutex::default(), library: library.clone() });
        let keeper: Arc<dyn Keeper> = kept.clone();
        room.add_keeper(Arc::downgrade(&keeper));
        Worlds { library, always, room, kept, edition: 0 }
    }

    /// The same with another library, which keeps its contexts in the same place. If `edition` is the same, no name may stand
    /// for something else than before.
    pub fn with(&self, library: Arc<Library>, edition: u64) -> Worlds {
        Worlds { library, always: self.always.clone(), room: self.room.clone(), kept: self.kept.clone(), edition }
    }

    pub(super) fn edition(&self) -> u64 {
        self.edition
    }

    fn key_of(&self, choice: &Choice) -> Key {
        (self.edition, choice.fhir.clone(), choice.guides.clone())
    }

    /// Chooses packages from the library ([`Library::choose`]). This may wait as [`Worlds::get`]. If there is only one piece of content and it needs
    /// no guide, what was read of it can be validated.
    /// `wishes` gets the names of packages that would be used if they were there.
    pub fn choose(&self, wanted: &Wanted, default: &str, place: &Place, wishes: &Wishes) -> Result<(Choice, Option<EarlyReading>), String> {
        let bases = Bases { worlds: self, place, reading: Cell::default() };
        let choice = self.library.choose(wanted, default, &bases, wishes)?;
        let is_base = choice.guides.is_empty() && wanted.contents.len() == 1;
        Ok((choice, bases.reading.take().filter(|_| is_base)))
    }

    pub(super) fn has(&self, fhir: &str, reference: &str, place: &Place) -> Result<bool, String> {
        if !self.library.has_version(fhir) {
            return Ok(false);
        }
        let world = self.get(&Choice { fhir: fhir.into(), ..Choice::default() }, place)?;
        Ok(world.has(reference))
    }

    /// The context for a choice. It is made if there is none, once, even if several ask at the same time. This may wait until
    /// there is room for it, so whoever calls it must hold no other context. Others may wait for it as well, so it has no budget.
    pub fn get(&self, choice: &Choice, place: &Place) -> Result<Arc<World>, String> {
        crate::budget::apart(|| self.get_in_turn(choice, place))
    }

    fn get_in_turn(&self, choice: &Choice, place: &Place) -> Result<Arc<World>, String> {
        let key = self.key_of(choice);
        let base = (self.edition, choice.fhir.clone(), Vec::new());
        loop {
            let is_made = Cell::new(false);
            place.wait_for(&|| {
                // Neither this context nor the one that it is made from is dropped to make room for it.
                let spared = [&base, &key].map(|k| self.kept.touch(k, self.room.now()));
                is_made.set(!self.kept.has(&key));
                let new = if is_made.get() { self.expected(choice, !self.kept.has(&base)) } else { 0 };
                Need { new, spared, is_large: false }
            })?;
            if let Some(world) = self.get_now(choice, is_made.get(), place)? {
                return Ok(world);
            }
        }
    }

    /// The context, if it is there or is being made, or if it is to be made. There has to be room for that.
    fn get_now(&self, choice: &Choice, may_make: bool, place: &Place) -> Result<Option<Arc<World>>, String> {
        let key = self.key_of(choice);
        let slot = match self.kept.slots().entry(key.clone()) {
            Entry::Occupied(e) => e.get().clone(),
            Entry::Vacant(e) if may_make => e.insert(Arc::new(Slot { used: AtomicU64::new(self.room.now()), ..Slot::default() })).clone(),
            Entry::Vacant(_) => return Ok(None),
        };
        // Who makes it has room already, and waits for nobody.
        let mut world = slot.world.lock().unwrap_or_else(|e| e.into_inner());
        let is_kept = || self.kept.slots().get(&key).is_some_and(|s| Arc::ptr_eq(s, &slot));
        if world.is_some() || !may_make || !is_kept() {
            return Ok(world.clone());
        }
        let mut unfinished = Unfinished(&self.kept, Some(&key));
        let made = Arc::new(place.making(|| self.make(choice, place))?);
        unfinished.1 = None;
        *world = Some(made.clone());
        Ok(Some(made))
    }

    /// About how much it takes to make a context, with or without the one for its version of FHIR.
    fn expected(&self, choice: &Choice, with_base: bool) -> usize {
        let mut names: Vec<String> = Vec::new();
        if with_base {
            names.extend(version::core_package(&choice.fhir).map(str::to_string));
            names.extend(match &self.always.load {
                Some(names) => names.clone(),
                None => always_loaded(&choice.fhir).map(str::to_string).collect(),
            });
        }
        names.extend(choice.guides.iter().cloned());
        self.library.expected_size(&names) + FOR_CONTEXT * (1 + usize::from(with_base))
    }

    fn make(&self, choice: &Choice, place: &Place) -> Result<World, String> {
        #[cfg(test)]
        tests::PANICS.take().then(|| panic!("as a test"));
        let find = |name: &str| self.library.package(name);
        if choice.guides.is_empty() {
            return self.finish(choice, self.base(&choice.fhir, &find)?, None);
        }
        let base = Choice { fhir: choice.fhir.clone(), ..Choice::default() };
        let base = loop {
            // Another request may have made it, and it may have been dropped since.
            if let Some(base) = self.get_now(&base, true, place)? {
                break base;
            }
        };
        let mut context = (*base.bare).clone();
        for guide in &choice.guides {
            context.load_guide(guide, &find).map_err(|e| {
                self.library.note_unusable(&choice.fhir, guide);
                format!("{guide} cannot be used: {e}")
            })?;
        }
        self.finish(choice, context, Some(base))
    }

    /// The core package and what is always loaded with it, in Java's order.
    fn base(&self, fhir: &str, find: &dyn Fn(&str) -> Result<Arc<Package>, String>) -> Result<Context, String> {
        let core = version::core_package(fhir).ok_or_else(|| format!("FHIR version {fhir} is not supported here"))?;
        let mut context = self.always.begin(find(core)?);
        match &self.always.load {
            Some(names) => {
                for name in names {
                    context.load_package(find(name)?, false);
                }
            }
            None => {
                for name in always_loaded(fhir) {
                    context.load_guide(name, find)?;
                }
            }
        }
        Ok(context)
    }

    fn finish(&self, choice: &Choice, context: Context, base: Option<Arc<World>>) -> Result<World, String> {
        // As for fixed packages, before the files that are to be validated are added.
        context.note_all_made();
        let bare = Arc::new(context);
        let mut context = bare.clone();
        if !self.always.definitions.is_empty() {
            let mut more = (*bare).clone();
            for (name, text) in &self.always.definitions {
                // One that cannot be loaded is reported when it is validated.
                let _ = add_named_definition(&mut more, None, name, text, &choice.fhir);
            }
            context = Arc::new(more);
        }
        let used: Vec<Arc<Package>> = context.used_packages().collect();
        let names: HashSet<String> = used.iter().map(|p| p.info.vid()).collect();
        let vids: Vec<String> = used.iter().map(|p| p.info.vid()).collect();
        let packages = self.library.only(vids.iter().map(String::as_str).zip(used));
        let shared = match &base {
            Some(b) => Shared::over(b.shared.clone(), names),
            None => Shared::of(names),
        };
        Ok(World { choice: choice.clone(), context, bare, shared: Arc::new(shared), packages: Arc::new(packages) })
    }

    /// How many contexts are kept, and their size as it is estimated.
    pub fn state(&self) -> (usize, usize) {
        self.kept.size()
    }

    /// Replaces a context by one that has forgotten what it worked out, if that has become too much.
    pub fn renew(&self, world: &Arc<World>, most: usize) {
        if world.context.derived_size() + world.shared.size() <= most {
            return;
        }
        let Some(slot) = self.kept.slots().get(&self.key_of(&world.choice)).cloned() else { return };
        let mut now = slot.world.lock().unwrap_or_else(|e| e.into_inner());
        if now.as_ref().is_some_and(|w| Arc::ptr_eq(w, world)) {
            *now = Some(Arc::new(world.renewed()));
        }
    }
}

/// What is loaded besides the core package if nothing else is asked for, in Java's order.
fn always_loaded(fhir: &str) -> impl Iterator<Item = &'static str> {
    std::iter::once("hl7.fhir.xver-extensions#0.1.0").chain(standard_packages(fhir)).chain(latest_packages(fhir))
}

/// The contexts without guides.
struct Bases<'a> {
    worlds: &'a Worlds,
    place: &'a Place,
    /// The content whose links were looked for last.
    reading: Cell<Option<EarlyReading>>,
}

impl Base for Bases<'_> {
    fn has(&self, fhir: &str, url: &str) -> Result<bool, String> {
        self.worlds.has(fhir, url, self.place)
    }

    fn links(&self, fhir: &str, content: &[u8], format: Format) -> Result<BTreeSet<Link>, String> {
        if !self.worlds.library.has_version(fhir) {
            return Ok(BTreeSet::new());
        }
        let world = self.worlds.get(&Choice { fhir: fhir.into(), ..Choice::default() }, self.place)?;
        // Content that cannot be read links to nothing: that is for the validation to say.
        let Some(reading) = EarlyReading::of(&world.context, content, format) else { return Ok(BTreeSet::new()) };
        let links = links::of(&world.context, &reading);
        self.reading.set(Some(reading));
        Ok(links)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::package::Lock;
    use crate::package::store::Store;
    use std::panic::{catch_unwind, AssertUnwindSafe};
    use std::sync::mpsc;
    use std::time::Duration;

    thread_local! {
        /// Whether the next context that this thread makes is to panic.
        pub static PANICS: Cell<bool> = const { Cell::new(false) };
    }

    #[test]
    fn a_panic_leaves_no_place_that_others_wait_for() {
        let (say, hear) = mpsc::channel();
        // On a thread of its own, as this would never end.
        std::thread::spawn(move || {
            let library = Library::new(Lock::default(), Store::new("/nowhere"), None);
            let worlds = Worlds::new(Arc::new(library), Always::default(), Room::new(1 << 30, None));
            let get = |choice: &Choice| worlds.get(choice, &worlds.room.enter(0, Arc::default()).unwrap());
            for guides in [Vec::new(), vec!["a#1".to_string()]] {
                let choice = Choice { fhir: "4.0.1".into(), guides, ..Choice::default() };
                PANICS.set(true);
                assert!(catch_unwind(AssertUnwindSafe(|| get(&choice))).is_err());
                assert!(worlds.kept.slots().is_empty());
                // Nothing is in the lock.
                say.send(get(&choice).is_err()).unwrap();
            }
        });
        for _ in 0..2 {
            assert_eq!(hear.recv_timeout(Duration::from_secs(60)), Ok(true));
        }
    }

    #[test]
    fn sees_what_is_surely_no_definition() {
        let is_none = |text| is_surely_no_definition(&crate::json::parse(text).unwrap());
        assert!(is_none(r#"{"resourceType":"Bundle","entry":[{"resource":{"resourceType":"ValueSet","url":"a"}}]}"#));
        for text in [
            r#"{"resourceType":"ValueSet","url":"a"}"#,
            r#"{"resourceType":"ValueSet","url":["a"]}"#,
            r#"{"resourceType":"NamingSystem"}"#,
            r#"{"resourceType":"Basic "}"#,
            r#"{"resourceType":["Bundle"]}"#,
            r#"{"id":"a"}"#,
            "[]",
        ] {
            assert!(!is_none(text), "{text}");
        }
    }
}
