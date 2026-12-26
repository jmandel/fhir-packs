//! A library of packages: any number of guides in any number of versions, of which each piece of content gets the ones
//! that it needs, and no others.
//!
//! A [`Lock`] says what is in the library, and a [`Store`] has the content. A guide that has nothing to do with some
//! content cannot change its results, because it is not there when that is validated. See `docs/PACKAGES.md`.
//!
//! Own texts: Java has no library of packages.

pub mod claims;
pub mod directory;
pub mod editions;
pub mod refresh;
mod index;
pub mod links;
mod names;
mod room;
pub mod stock;
mod worlds;

pub use claims::Claims;
pub use names::{Guide, Profile};
pub use room::{Place, Room, Serving, Use, NO_ROOM};
pub use worlds::{add_definition, add_named_definition, check_resource, Always, World, Worlds, MAP};

use crate::element::Format;
use crate::online::access::Access;
use crate::online::packages::{is_possible, split, Packages};
use crate::package::{Lock, Locked, Package, Store};
use crate::version::{self, compare_resource_versions};
use directory::Directory;
use index::Index;
use links::Link;
use std::cell::RefCell;
use std::cmp::Ordering;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, Weak};
use std::time::{Duration, Instant};

/// More guides than this are not used for one piece of content: each costs time and memory. It is told which ones those are.
pub const MOST_GUIDES: usize = 32;
/// What an error says if a guide is asked for that is not there, before the guide's name.
pub const NO_GUIDE: &str = "The library has no guide ";
/// Threads that read packages which have no index yet.
const READERS: usize = 4;

type Slot = Arc<Mutex<Weak<Package>>>;

/// What is in the packages of one lock. It never changes: with more packages there is a new library, which shares what is open.
pub struct Library {
    lock: Lock,
    store: Store,
    /// Finds the content of a package in the store, or downloads it.
    source: Packages,
    opened: Arc<Opened>,
    catalog: OnceLock<Result<Catalog, String>>,
    guides: OnceLock<Result<Vec<Guide>, String>>,
    /// What else can be had, if packages are fetched.
    directory: Option<Arc<Directory>>,
    absent: Arc<Absent>,
}

/// Packages that are open, for all states of a library.
#[derive(Default)]
struct Opened {
    /// Those that something uses at the moment, by name and digest.
    packages: Mutex<HashMap<String, Slot>>,
    /// What packages took that were open before, roughly, by name.
    sizes: Mutex<HashMap<String, usize>>,
}

/// The digest of the text of a lock, as a file of it has.
pub fn digest_of(lock: &Lock) -> String {
    crate::package::digest(lock.text().as_bytes())
}

fn slot_name(vid: &str, locked: &Locked) -> String {
    format!("{vid} {}", locked.digest)
}

impl Opened {
    fn slots(&self) -> MutexGuard<'_, HashMap<String, Slot>> {
        self.packages.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn sizes(&self) -> MutexGuard<'_, HashMap<String, usize>> {
        self.sizes.lock().unwrap_or_else(|e| e.into_inner())
    }
}

/// Why a package that is asked for is not there.
#[derive(Debug, Clone, PartialEq)]
pub enum Why {
    /// The servers do not know it.
    Unknown,
    /// It could not be had, which may be different soon.
    Failed,
    /// It is there, and of no use here, for this reason.
    Unusable(String),
}

/// That a server does not know a package is believed for this time, and a failure at most.
const LONGEST: Duration = Duration::from_secs(60 * 60);
/// More names than this are not remembered.
const MOST_ABSENT: usize = 10_000;
/// After the first failure. Then it is twice as long each time: a package can lack something that nobody will ever publish.
const SHORTEST: Duration = Duration::from_secs(60);

struct Absence {
    why: Why,
    until: Instant,
    /// How long that was.
    time: Duration,
}

/// Names of packages that cannot be had, and of guides that no context can be made with, and until when that is believed.
#[derive(Default)]
pub struct Absent(Mutex<HashMap<String, Absence>>);

impl Absent {
    fn all(&self) -> MutexGuard<'_, HashMap<String, Absence>> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn why(&self, name: &str) -> Option<Why> {
        self.all().get(name).filter(|a| Instant::now() < a.until).map(|a| a.why.clone())
    }

    /// How long until one of these is tried again.
    fn left(&self, names: &[String]) -> Duration {
        let all = self.all();
        names.iter().filter_map(|n| Some(all.get(n)?.until.saturating_duration_since(Instant::now()))).min().unwrap_or(SHORTEST)
    }

    fn add(&self, name: &str, why: Why) {
        let now = Instant::now();
        let mut all = self.all();
        // Whoever sends content chooses what is looked for. A failure is remembered longer, to know that it is not the first.
        all.retain(|_, a| now < a.until + if a.why == Why::Failed { LONGEST } else { Duration::ZERO });
        if all.len() >= MOST_ABSENT {
            all.clear();
        }
        let time = match (&why, all.get(name)) {
            (Why::Unknown | Why::Unusable(_), _) => LONGEST,
            (_, Some(before)) if before.why == Why::Failed => (before.time * 2).min(LONGEST),
            _ => SHORTEST,
        };
        all.insert(name.into(), Absence { why, until: now + time, time });
    }
}

/// What a choice would have needed besides what is there.
#[derive(Default)]
pub struct Wishes {
    /// Names of packages that would have to be fetched, and what for.
    names: RefCell<BTreeSet<(Weight, String)>>,
    /// Definitions whose guide is known, but could not be fetched, and names of such guides. With the time until it may be
    /// fetched, if that is only because of a limit.
    not_fetched: RefCell<BTreeMap<String, Option<Duration>>>,
    /// Packages that may not be fetched for this content now, and for how long.
    held_back: BTreeMap<String, Duration>,
    /// Guides that would have been asked, but are of no use, and why.
    unusable: RefCell<BTreeSet<String>>,
}

impl Wishes {
    fn add(&self, weight: Weight, name: &str) {
        self.names.borrow_mut().insert((weight, name.into()));
    }

    /// `name` is the package that would have it.
    fn add_failed(&self, what: &str, name: &str) {
        self.not_fetched.borrow_mut().insert(what.into(), self.held_back.get(name).copied());
    }

    /// Why a package is not there, or not for this content.
    fn why(&self, absent: &Absent, name: &str) -> Option<Why> {
        if self.held_back.contains_key(name) { Some(Why::Failed) } else { absent.why(name) }
    }

    fn add_unusable(&self, name: &str, why: &str) {
        self.unusable.borrow_mut().insert(format!("{name}: {why}"));
    }

    fn not_fetched(&self) -> Vec<String> {
        self.not_fetched.borrow().keys().cloned().collect()
    }

    /// How long until something can be fetched that a limit holds back.
    fn again(&self) -> Option<Duration> {
        self.not_fetched.borrow().values().flatten().min().copied()
    }

    /// Those that matter most. What they bring may make the others superfluous.
    fn first(&self) -> Vec<String> {
        let all = self.names.borrow();
        let most = all.first().map(|(w, _)| *w);
        all.iter().filter(|(w, _)| Some(*w) == most).map(|(_, n)| n.clone()).collect()
    }
}

/// What all packages define.
struct Catalog {
    /// By `id#version`, in that order.
    packages: Vec<(String, Arc<Index>)>,
    /// Definitions as package and place in its index, in the order of their URLs.
    by_url: Vec<(u32, u32)>,
}

/// What decides which packages are used.
#[derive(Debug, Clone, Default)]
pub struct Wanted<'a> {
    /// The version of FHIR, if it is stated, such as `4.0.1`.
    pub fhir: Option<String>,
    /// Guides that are asked for: `id`, `id#version`, or the canonical URL of a guide.
    pub guides: Vec<String>,
    /// Guides, as `id#version`, that are used whatever is asked for, if they are for the version of FHIR.
    pub always: Vec<String>,
    /// Canonical URLs of profiles, perhaps with a version.
    pub profiles: Vec<String>,
    pub extensions: BTreeSet<String>,
    /// Content whose links to definitions count as well, unless guides are asked for.
    pub contents: Vec<(&'a [u8], Format)>,
    /// A version of FHIR that content names in passing. It takes the place of the default.
    pub likely: Option<String>,
    /// The digest of the lock of an earlier state that is to be used.
    pub edition: Option<String>,
    /// Whatever tells visitors apart. The limit for fetching counts by it.
    pub visitor: Option<String>,
}

// Why a guide is not there now. These are for everybody.
const NOT_DOWNLOADED: &str = "the guide could not be downloaded";
const NO_LIST: &str = "the list of all guides could not be downloaded";
const LIMIT_REACHED: &str = "the limit of new guides for this hour is reached";

fn not_now(url: &str, why: &str) -> String {
    format!("{url}: {why}")
}

/// Which packages are used, and what the library does not have.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Choice {
    /// The full version of FHIR, such as `4.0.1`.
    pub fhir: String,
    /// `id#version` of the guides, sorted. What they depend on is not listed.
    pub guides: Vec<String>,
    pub missing: Vec<String>,
    /// The same, but there is a guide for it that could not be fetched now, as `URL: WHY`.
    pub not_fetched: Vec<String>,
    /// How long until such a guide can be fetched, if only a limit is in the way.
    pub again: Option<Duration>,
    /// Guides that may have what is missing and cannot be used here, as `NAME: WHY`.
    pub unusable: Vec<String>,
    /// Guides that would have been too many.
    pub left_out: Vec<String>,
}

/// The packages that are always there, which depend on the version of FHIR.
pub trait Base {
    /// Whether they have a definition.
    fn has(&self, fhir: &str, url: &str) -> Result<bool, String>;
    /// What content links to, read with their types.
    fn links(&self, fhir: &str, content: &[u8], format: Format) -> Result<BTreeSet<Link>, String>;
}

/// How much a reference counts, the first most.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Weight {
    /// A profile. Nothing is checked against it without its guide.
    Profile,
    Extension,
    /// Any other definition that content links to.
    Link,
}

/// A package that defines what is looked for.
#[derive(Clone, Copy)]
struct Candidate<'a> {
    vid: &'a str,
    /// The URL belongs to the package's own guide, and is not a copy.
    is_own: bool,
}

/// What a reference is looked for with.
#[derive(Clone, Copy)]
struct Search<'a> {
    /// The version of FHIR, such as `4.0`, if it is certain.
    release: Option<&'a str>,
    weight: Weight,
    wishes: &'a Wishes,
}

impl Search<'_> {
    fn fits(&self, index: &Index) -> bool {
        self.release.is_none_or(|r| index.fhir.iter().any(|f| f == r))
    }
}

fn not_usable(guide: &str, why: &str) -> String {
    format!("The guide {guide} cannot be used here: {why}")
}

fn is_release(vid: &str) -> bool {
    let version = split(vid).1.unwrap_or_default();
    version::is_semver(version) && !version.contains('-')
}

impl Candidate<'_> {
    /// The best one is the greatest.
    fn compare(&self, other: &Candidate) -> Ordering {
        let version = |c: &Candidate| split(c.vid).1.map(str::to_string);
        let by_version = compare_resource_versions(version(self).as_deref(), version(other).as_deref());
        self.is_own.cmp(&other.is_own)
            .then(is_release(self.vid).cmp(&is_release(other.vid)))
            .then(by_version)
            // Two packages with the same URL and version: any rule will do, if it is always the same.
            .then_with(|| other.vid.cmp(self.vid))
    }
}

fn best<'a>(all: impl Iterator<Item = Candidate<'a>>) -> Option<Candidate<'a>> {
    all.max_by(|a, b| a.compare(b))
}

/// Whether a text can be the version of a package. It becomes part of a name.
fn is_version(text: &str) -> bool {
    text.len() <= 64 && text.starts_with(|c: char| c.is_ascii_alphanumeric()) && text.chars().all(|c| c.is_ascii_alphanumeric() || "._-+".contains(c))
}

/// Whether a version is the one that a reference means. `1.2` and `1.x` leave parts of it open; `1.2.0` is exact, though
/// Java would then also take another `1.2` if that is all it has.
fn fits(wanted: &str, version: &str) -> bool {
    let is_short = wanted.matches('.').count() == 1 && version::maj_min(wanted).is_some();
    version == wanted
        || (is_short && version::maj_min(wanted) == version::maj_min(version))
        || version::matches(wanted, version)
}

/// What Java loads by itself, in one version or another. It is never chosen as a guide.
pub fn is_basic(vid: &str) -> bool {
    let id = split(vid).0;
    let of_family = |f: &str| id == f || id.strip_prefix(f).is_some_and(|r| r.starts_with(".r") && r.len() <= 4);
    version::is_core_package(id)
        || id == "hl7.fhir.xver-extensions"
        || of_family("hl7.terminology")
        || of_family("hl7.fhir.uv.extensions")
}

impl Library {
    /// The packages of a lock. With `access`, what the store does not have is downloaded.
    pub fn new(lock: Lock, store: Store, access: Option<Access>) -> Library {
        let source = Packages::locked(lock.clone(), store.clone(), access);
        Library { lock, store, source, opened: Arc::default(), catalog: OnceLock::new(), guides: OnceLock::new(), directory: None, absent: Arc::default() }
    }

    /// The same library with another lock. What is known about the packages that both have is not read again.
    fn with(&self, lock: Lock, access: Option<Access>) -> Result<Library, String> {
        let mut new = Library::new(lock, self.store.clone(), access);
        new.opened = self.opened.clone();
        new.directory = self.directory.clone();
        new.absent = self.absent.clone();
        let old = self.catalog()?;
        let read = |vid: &str, digest: &str| {
            let is_same = self.lock.packages.get(vid).is_some_and(|l| l.digest == digest);
            let known = old.get(vid).filter(|_| is_same).cloned();
            Ok((vid.to_string(), known.map_or_else(|| new.index(vid, digest).map(Arc::new), Ok)?))
        };
        let all = crate::budget::apart(|| new.for_all(read))?;
        let _ = new.catalog.set(Ok(Catalog::new(all)));
        Ok(new)
    }

    pub fn lock(&self) -> &Lock {
        &self.lock
    }

    /// All packages of the package servers, if guides are fetched and the list is there.
    pub fn directory(&self) -> Option<&Arc<Directory>> {
        self.directory.as_ref()
    }

    /// A package by any name that the lock has. While something uses it, everyone gets the same one.
    pub fn package(&self, name: &str) -> Result<Arc<Package>, String> {
        let (vid, locked) = self.lock.get(name).ok_or_else(|| format!("{name} is not in the lock"))?;
        let slot = self.opened.slots().entry(slot_name(vid, locked)).or_default().clone();
        // Whoever comes second waits for the first, and need not read it again.
        let mut known = slot.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(p) = known.upgrade() {
            return Ok(p);
        }
        let package = Arc::new(self.source.read_locked(vid)?);
        *known = Arc::downgrade(&package);
        Ok(package)
    }

    /// Remembers what a package takes with all that was read from it until now.
    fn learn_size(&self, package: &Package) {
        self.opened.sizes().insert(package.info.vid(), package.size());
    }

    /// About how much more memory it takes to have these packages with all that they depend on.
    fn expected_size(&self, names: &[String]) -> usize {
        let vids: Vec<String> = names.iter().filter_map(|n| Some(self.lock.get(n)?.0.to_string())).collect();
        let Ok(all) = self.closure(vids.iter()) else { return 0 };
        let size = |vid: &String| {
            let slot = self.lock.get(vid).and_then(|(vid, p)| self.opened.slots().get(&slot_name(vid, p)).cloned());
            // Who reads it at the moment expects it already.
            if slot.is_some_and(|s| s.try_lock().map_or(true, |p| p.strong_count() > 0)) {
                return 0;
            }
            let from_file = || self.lock.get(vid).and_then(|(_, p)| self.store.expected_size(&p.digest)).unwrap_or(0);
            *self.opened.sizes().entry(vid.clone()).or_insert_with(from_file)
        };
        all.iter().map(size).sum()
    }

    /// The packages of a context, as a source of packages that has no others: content cannot reach what was not
    /// chosen for it.
    fn only<'a>(&self, used: impl Iterator<Item = (&'a str, Arc<Package>)>) -> Packages {
        let mut lock = Lock::default();
        let mut open = HashMap::new();
        for (vid, package) in used {
            if let Some((_, locked)) = self.lock.get(vid) {
                lock.packages.insert(vid.into(), locked.clone());
                open.insert(vid.to_string(), package);
            }
        }
        lock.names = self.lock.names.iter().filter(|(_, v)| lock.packages.contains_key(*v)).map(|(n, v)| (n.clone(), v.clone())).collect();
        Packages::locked(lock, self.store.clone(), None).holding(open)
    }

    /// Whether there are the definitions of a version of FHIR.
    pub fn has_version(&self, fhir: &str) -> bool {
        version::core_package(fhir).is_some_and(|p| self.lock.get(p).is_some())
    }

    /// Reads what the packages define, unless this was done before. The first time for a package, it takes as long as
    /// reading the package; after that its index is in the store, if that can be written to.
    pub fn prepare(&self) -> Result<usize, String> {
        self.catalog().map(|c| c.packages.len())
    }

    fn catalog(&self) -> Result<&Catalog, String> {
        let read = || {
            let all = self.for_all(|vid, digest| self.index(vid, digest).map(|i| (vid.to_string(), Arc::new(i))))?;
            Ok(Catalog::new(all))
        };
        let read = || crate::budget::apart(read);
        self.catalog.get_or_init(read).as_ref().map_err(Clone::clone)
    }

    /// Does something for all packages, with several threads. Gives the results in the order of the lock.
    fn for_all<T: Send>(&self, work: impl Fn(&str, &str) -> Result<T, String> + Sync) -> Result<Vec<T>, String> {
        let all: Vec<(&str, &str)> = self.lock.packages().map(|(vid, p)| (vid, p.digest.as_str())).collect();
        let queue = Mutex::new(all.iter().enumerate());
        let done = Mutex::new(Vec::new());
        crate::budget::check_none();
        std::thread::scope(|scope| {
            for _ in 0..READERS.min(all.len()) {
                let read = || loop {
                    let next = queue.lock().unwrap().next();
                    let Some((i, (vid, digest))) = next else { break };
                    let result = work(vid, digest);
                    done.lock().unwrap().push((i, result));
                };
                let builder = std::thread::Builder::new().stack_size(16 << 20);
                builder.spawn_scoped(scope, read).expect("a thread for reading packages");
            }
        });
        let mut done = done.into_inner().unwrap();
        done.sort_by_key(|d| d.0);
        let (mut results, mut problems) = (Vec::new(), Vec::new());
        for (_, result) in done {
            match result {
                Ok(r) => results.push(r),
                Err(e) => problems.push(e),
            }
        }
        if problems.is_empty() { Ok(results) } else { Err(format!("The library is not complete:\n{}", problems.join("\n"))) }
    }

    /// Makes what the store does not have yet to open packages fast, for all of the lock. Otherwise the first who uses a
    /// package does that.
    pub fn prepare_texts(&self) -> Result<(), String> {
        let make = |vid: &str, digest: &str| {
            if self.store.prepared(digest).is_none() {
                // One that is no package has nothing to prepare.
                let _ = self.source.read_locked(vid);
            }
            Ok(())
        };
        self.for_all(make).map(drop)
    }

    fn index(&self, vid: &str, digest: &str) -> Result<Index, String> {
        if let Some(index) = self.store.derived(index::FOLDER, digest).and_then(|t| Index::read(&t)) {
            // The index stands for a package that is there, or can be fetched again.
            if self.store.has(digest) || self.source.has_access() {
                return Ok(index);
            }
        }
        // Not through `package`: there may be hundreds, and nobody uses them yet.
        let index = match self.source.read_locked(vid) {
            Ok(package) => Index::of(&package),
            // One that is no package has nothing. If somebody asks for it, they learn why.
            Err(_) => self.source.content(vid).map(|_| Index::default())?,
        };
        self.store.keep_derived(index::FOLDER, digest, &index.write());
        Ok(index)
    }

    /// `id#version` of the guide that a name stands for, preferably one for this version of FHIR.
    pub fn find_guide(&self, name: &str, fhir: &str) -> Result<String, String> {
        self.guide(name, fhir, false, &Wishes::default())
    }

    /// `id#version` of the guide that would be chosen for a definition alone.
    pub fn guide_with(&self, url: &str, fhir: &str) -> Result<Option<String>, String> {
        let release = version::maj_min(fhir);
        let search = Search { release: release.as_deref(), weight: Weight::Profile, wishes: &Wishes::default() };
        Ok(self.find(url, search)?.map(|c| c.vid.to_string()))
    }

    // ---- choosing

    /// Chooses packages. `default` is the version of FHIR if nothing else decides. The order of what is wanted decides nothing.
    ///
    /// - A guide that is asked for is used, and so is the version that a reference states.
    /// - Any other reference gets the newest release that defines it, unless another chosen guide depends on a version that does.
    ///   Guides that only a link brings in do not decide the version of a guide for a profile or an extension.
    /// `wishes` gets the names of packages that would be used if they were there.
    pub fn choose(&self, wanted: &Wanted, default: &str, base: &dyn Base, wishes: &Wishes) -> Result<Choice, String> {
        let default = wanted.likely.as_deref().unwrap_or(default);
        let (mut guides, mut asked) = (BTreeSet::new(), Vec::new());
        let mut fhir = wanted.fhir.clone();
        for g in &wanted.guides {
            let vid = self.guide(g, fhir.as_deref().unwrap_or(default), fhir.is_some(), wishes)?;
            if fhir.is_none() {
                fhir = self.release_of(&vid, default)?;
            }
            asked.push((g, vid.clone()));
            guides.insert(vid);
        }
        if guides.len() > MOST_GUIDES {
            return Err(format!("This asks for {} guides, and at most {MOST_GUIDES} are used at once", guides.len()));
        }
        if fhir.is_none() {
            fhir = self.release_by_profiles(&wanted.profiles, default, base, wishes)?;
        }
        let fhir = fhir.unwrap_or_else(|| default.into());
        let release = version::maj_min(&fhir).unwrap_or_default();
        for (name, vid) in asked {
            match self.why_not(&release, &vid) {
                None | Some(Why::Unknown) => {}
                Some(Why::Unusable(why)) => return Err(not_usable(name, &why)),
                Some(Why::Failed) => {
                    wishes.add_failed(name, name);
                    return Err(format!("The guide {name} cannot be read now"));
                }
            }
        }
        for vid in &wanted.always {
            if fhir == default || self.catalog()?.get(vid).is_some_and(|i| i.fhir.contains(&release)) {
                match self.why_not(&release, vid) {
                    Some(Why::Unusable(why)) => wishes.add_unusable(vid, &why),
                    _ => _ = guides.insert(vid.clone()),
                }
            }
        }

        let search = Search { release: Some(&release), weight: Weight::Link, wishes };
        let open = self.open_references(wanted, &fhir, base, search)?;
        let mut order: Vec<(bool, Weight, String)> =
            self.guides_for(&open, &guides, search)?.into_iter().map(|(g, w)| (!guides.contains(&g), w, g)).collect();
        order.sort();
        let mut left_out: Vec<String> = order.split_off(order.len().min(MOST_GUIDES)).into_iter().map(|(.., g)| g).collect();
        left_out.sort();
        let guides: BTreeSet<String> = order.into_iter().map(|(.., g)| g).collect();
        let there = self.closure(guides.iter())?;
        let mut missing = Vec::new();
        for url in open.into_keys() {
            if !self.define(&there, &url)? && (left_out.is_empty() || !self.find(&url, search)?.is_some_and(|c| left_out.iter().any(|l| l == c.vid))) {
                missing.push(url);
            }
        }
        let failed = wishes.not_fetched.borrow();
        let (later, missing): (Vec<String>, _) = missing.into_iter().partition(|u| failed.contains_key(u));
        let again = later.iter().filter_map(|u| failed[u]).min();
        let not_fetched = later.iter().map(|u| not_now(u, if failed[u].is_some() { LIMIT_REACHED } else { NOT_DOWNLOADED })).collect();
        let unusable = wishes.unusable.borrow().iter().cloned().collect();
        Ok(Choice { fhir, guides: guides.into_iter().collect(), missing, not_fetched, again, unusable, left_out })
    }

    /// Everything that is wanted and not in what is always there.
    fn open_references(&self, wanted: &Wanted, fhir: &str, base: &dyn Base, search: Search) -> Result<BTreeMap<String, Weight>, String> {
        let mut all: BTreeMap<String, Weight> = BTreeMap::new();
        for (content, format) in wanted.contents.iter().filter(|_| wanted.guides.is_empty()) {
            for Link { url, version } in base.links(fhir, content, *format)? {
                let full = version.map(|v| format!("{url}|{v}"));
                let is_known = |u: &str| Ok::<_, String>(base.has(fhir, u)? || self.find(u, search)?.is_some());
                let url = match full {
                    Some(full) if is_known(&full)? => full,
                    _ => url,
                };
                all.insert(url, Weight::Link);
            }
        }
        all.extend(wanted.extensions.iter().map(|u| (u.clone(), Weight::Extension)));
        all.extend(wanted.profiles.iter().map(|u| (u.clone(), Weight::Profile)));
        let mut open = BTreeMap::new();
        for (url, weight) in all {
            if !base.has(fhir, &url)? {
                open.insert(url, weight);
            }
        }
        Ok(open)
    }

    /// The guides for references, besides those that are used anyway, and how much each counts. Whatever the library has is found then.
    /// Links come after everything else, so they never change which guides there are for profiles and extensions.
    fn guides_for(&self, open: &BTreeMap<String, Weight>, asked: &BTreeSet<String>, search: Search) -> Result<BTreeMap<String, Weight>, String> {
        let mut chosen: BTreeMap<String, Weight> = asked.iter().map(|g| (g.clone(), Weight::Profile)).collect();
        let (links, others): (Vec<_>, Vec<_>) = open.iter().map(|(u, w)| (u.as_str(), *w)).partition(|(_, w)| *w == Weight::Link);
        self.add_guides(&others, search, &mut chosen)?;
        self.add_guides(&links, search, &mut chosen)?;
        Ok(chosen)
    }

    /// Adds guides for some references to those that were chosen before, which stay.
    fn add_guides(&self, open: &[(&str, Weight)], search: Search, chosen: &mut BTreeMap<String, Weight>) -> Result<(), String> {
        // What has a version comes first, and stays.
        for (url, weight) in open.iter().filter(|(u, _)| u.contains('|')) {
            self.add_for(url, Search { weight: *weight, ..search }, chosen)?;
        }
        let fixed: BTreeSet<String> = chosen.keys().cloned().collect();
        let there = self.closure(fixed.iter())?;
        // Then the newest for all others.
        let mut newest: BTreeMap<String, (Weight, Vec<&str>)> = BTreeMap::new();
        for (url, weight) in open {
            if self.define(&there, url)? {
                continue;
            }
            if let Some(c) = self.find(url, Search { weight: *weight, ..search })? {
                let (most, urls) = newest.entry(c.vid.to_string()).or_insert((*weight, Vec::new()));
                *most = (*weight).min(*most);
                urls.push(url);
            }
        }
        chosen.extend(newest.iter().map(|(vid, (weight, _))| (vid.clone(), *weight)));
        // If other chosen guides need packages that define the same, those take the place of the newest: first for extensions.
        let mut order: Vec<_> = newest.iter().collect();
        order.sort_by(|a, b| b.1.0.cmp(&a.1.0));
        for (vid, (_, urls)) in order {
            let mut others = self.dependencies(chosen.keys().filter(|g| *g != vid))?;
            others.extend(fixed.iter().cloned());
            if urls.iter().try_fold(true, |all, u| Ok::<_, String>(all && self.define(&others, u)?))? {
                chosen.remove(vid);
            }
        }
        // It may have been needed only by one that was replaced itself.
        for (url, weight) in open {
            self.add_for(url, Search { weight: *weight, ..search }, chosen)?;
        }
        Ok(())
    }

    /// Adds the best package for a reference, unless one is there that defines it.
    fn add_for(&self, url: &str, search: Search, chosen: &mut BTreeMap<String, Weight>) -> Result<(), String> {
        if !self.define(&self.closure(chosen.keys())?, url)? {
            if let Some(c) = self.find(url, search)? {
                chosen.insert(c.vid.to_string(), search.weight);
            }
        }
        Ok(())
    }

    /// Whether some of these packages define something.
    fn define(&self, packages: &BTreeSet<String>, url: &str) -> Result<bool, String> {
        Ok(!packages.is_empty() && self.catalog()?.candidates(url).any(|(vid, ..)| packages.contains(vid)))
    }

    /// Guides with everything that they depend on, as far as it is in the library.
    fn closure<'g>(&self, guides: impl Iterator<Item = &'g String> + Clone) -> Result<BTreeSet<String>, String> {
        let mut all = self.dependencies(guides.clone())?;
        all.extend(guides.cloned());
        Ok(all)
    }

    /// Everything that some guides depend on, which can be one of them.
    fn dependencies<'g>(&self, guides: impl Iterator<Item = &'g String>) -> Result<BTreeSet<String>, String> {
        let catalog = self.catalog()?;
        let mut all = BTreeSet::new();
        let mut next: Vec<String> = guides.cloned().collect();
        while let Some(vid) = next.pop() {
            for d in catalog.get(&vid).iter().flat_map(|i| &i.dependencies) {
                if let Some((found, _)) = self.lock.get(d) {
                    if all.insert(found.to_string()) {
                        next.push(found.to_string());
                    }
                }
            }
        }
        Ok(all)
    }

    /// The best package for a canonical URL and a version of FHIR.
    fn find(&self, reference: &str, search: Search) -> Result<Option<Candidate<'_>>, String> {
        let all = self.catalog()?.candidates(reference).filter(|(_, i, _)| search.fits(i));
        let mut all: Vec<_> = all.filter(|(vid, ..)| !self.is_fetched(vid)).map(|(vid, _, is_own)| Candidate { vid, is_own }).collect();
        while let Some(c) = best(all.iter().copied()) {
            match search.release.and_then(|r| self.why_not(r, c.vid)) {
                Some(Why::Unusable(why)) => search.wishes.add_unusable(c.vid, &why),
                Some(Why::Failed) => {
                    search.wishes.add_failed(reference, c.vid);
                    return Ok(None);
                }
                _ => return Ok(Some(c)),
            }
            all.retain(|other| other.vid != c.vid);
        }
        self.find_fetched(reference, search)
    }

    /// Why a guide that is there cannot be used with this version of FHIR, such as `4.0`. That is known once somebody needed it.
    fn why_not(&self, release: &str, vid: &str) -> Option<Why> {
        self.absent.why(&self.trouble_name(release, vid)?)
    }

    fn trouble_name(&self, release: &str, vid: &str) -> Option<String> {
        self.lock.packages.get(vid).map(|p| format!("{release} {}", slot_name(vid, p)))
    }

    /// Notes that no context can be made with a guide. From then on it counts as one that is not there.
    fn note_unusable(&self, fhir: &str, vid: &str) {
        let name = version::maj_min(fhir).and_then(|r| self.trouble_name(&r, vid));
        if let Some(name) = name {
            self.absent.add(&name, self.trouble_with(vid));
        }
    }

    /// Whether one of these guides was found to be of no use since they were chosen.
    fn has_unusable(&self, choice: &Choice) -> bool {
        let release = version::maj_min(&choice.fhir).unwrap_or_default();
        choice.guides.iter().any(|g| self.why_not(&release, g).is_some())
    }

    /// What is wrong with a guide that cannot be loaded, in words that are for everybody.
    fn trouble_with(&self, vid: &str) -> Why {
        let own = vid.to_string();
        let (Ok(all), Ok(catalog)) = (self.closure(std::iter::once(&own)), self.catalog()) else { return Why::Failed };
        let named = |name: &str, what: &str| Why::Unusable(if name == vid { what.into() } else { format!("needs {name} ({what})") });
        for name in &all {
            if self.lock.packages.get(name).is_some_and(|p| !self.store.has(&p.digest)) {
                return if self.source.has_access() { Why::Failed } else { named(name, "not in the store") };
            }
        }
        let dependencies = |name: &String| catalog.get(name).map_or(&[][..], |i| &i.dependencies);
        let is_lacking = |d: &&String| self.lock.get(d).is_none() && !version::is_core_package(d);
        if let Some(name) = all.iter().flat_map(dependencies).find(is_lacking) {
            return named(name, "not in the library");
        }
        let faulty = all.iter().filter(|n| *n != vid).find(|n| self.package(n).is_err());
        named(faulty.map_or(vid, |n| n), "faulty")
    }

    /// Whether a package came for the content of somebody. Then it only counts for who asks for it.
    fn is_fetched(&self, vid: &str) -> bool {
        self.lock.packages.get(vid).is_some_and(|p| p.fetched)
    }

    /// The same among the packages that were fetched. Only the guide that owns the address counts, so that it makes no
    /// difference what else others have asked for.
    fn find_fetched(&self, reference: &str, search: Search) -> Result<Option<Candidate<'_>>, String> {
        let catalog = self.catalog()?;
        for name in self.names_for(reference, search.release)? {
            match self.lock.get(&name) {
                Some((vid, _)) => {
                    if catalog.candidates(reference).any(|(v, i, _)| v == vid && search.fits(i)) {
                        match search.release.and_then(|r| self.why_not(r, vid)) {
                            Some(Why::Unusable(why)) => search.wishes.add_unusable(&name, &why),
                            Some(Why::Failed) => {
                                search.wishes.add_failed(reference, &name);
                                return Ok(None);
                            }
                            _ => return Ok(Some(Candidate { vid, is_own: true })),
                        }
                    }
                }
                None if self.directory.is_none() => {}
                None => match search.wishes.why(&self.absent, &name) {
                    Some(Why::Unknown) => {}
                    Some(Why::Unusable(why)) => search.wishes.add_unusable(&name, &why),
                    // Another guide would only do for as long as this one cannot be had.
                    Some(Why::Failed) => {
                        search.wishes.add_failed(reference, &name);
                        return Ok(None);
                    }
                    None => {
                        search.wishes.add(search.weight, &name);
                        return Ok(None);
                    }
                },
            }
        }
        Ok(None)
    }

    /// Names of the packages that can have a definition, the best one first.
    fn names_for(&self, reference: &str, release: Option<&str>) -> Result<Vec<String>, String> {
        let (url, version) = reference.split_once('|').map_or((reference, None), |(u, v)| (u, Some(v)));
        let ids: Vec<String> = match &self.directory {
            Some(d) => d.owners(url, release).into_iter().map(|p| p.id.clone()).collect(),
            // Without a list, as for an earlier state, what was fetched is all there is.
            None => {
                let mut ids: Vec<&str> = self.catalog()?.candidates(url).filter(|(vid, _, own)| *own && self.is_fetched(vid)).map(|(vid, ..)| split(vid).0).collect();
                ids.sort_by_key(|id| (id.len(), *id));
                ids.dedup();
                ids.into_iter().map(str::to_string).collect()
            }
        };
        let version = version.map(|v| v.split('#').next().unwrap_or(v)).filter(|v| is_version(v));
        // Definitions can have versions of their own. The latest package may have just this one.
        Ok(ids.into_iter().flat_map(|id| version.map(|v| format!("{id}#{v}")).into_iter().chain([id])).collect())
    }

    /// Packages that these guides need and that the store does not have any more.
    fn deleted(&self, guides: &[String]) -> Result<Vec<String>, String> {
        let is_there = |vid: &String| self.lock.packages.get(vid).is_none_or(|p| self.store.has(&p.digest));
        Ok(self.closure(guides.iter())?.into_iter().filter(|vid| !is_there(vid)).collect())
    }

    /// Whether a name needs no fetching: the lock knows it, and the store has the package. No name means the list of all packages.
    fn is_there(&self, name: &str) -> bool {
        match name.is_empty() {
            true => self.directory.is_some(),
            false => self.lock.get(name).is_some_and(|(_, p)| self.store.has(&p.digest)),
        }
    }

    /// Notes that these guides and what they depend on were used now.
    fn note_used(&self, guides: &[String]) -> Result<(), String> {
        for vid in self.closure(guides.iter())? {
            if let Some(p) = self.lock.packages.get(&vid).filter(|p| p.fetched) {
                self.store.note_used(&p.digest);
            }
        }
        Ok(())
    }

    /// The guide that is asked for by name.
    fn guide(&self, name: &str, fhir: &str, is_fixed: bool, wishes: &Wishes) -> Result<String, String> {
        let catalog = self.catalog()?;
        let absent = || format!("{NO_GUIDE}{name}");
        let known = self.lock.get(name).map(|(vid, _)| vid.to_string());
        // What a name was found to stand for when somebody needed it does not count before what was there already.
        if let Some(vid) = known.as_ref().filter(|v| *v == name || !self.is_fetched(v)) {
            return Ok(vid.clone());
        }
        let release = version::maj_min(fhir).unwrap_or_default();
        let (wanted, version) = split(name);
        let (url, version) = wanted.split_once('|').map_or((wanted, version), |(u, v)| (u, Some(v)));
        let is_url = url.starts_with("http://") || url.starts_with("https://");
        let search = |fixed: bool| {
            let all = catalog.packages.iter().filter(|(vid, i)| {
                let (id, own) = split(vid);
                !self.is_fetched(vid) && (if is_url { i.canonical.as_deref() == Some(url) } else { id == url })
                    && version.is_none_or(|w| own.is_some_and(|v| fits(w, v)))
                    && (!fixed || i.fhir.contains(&release))
            });
            best(all.map(|(vid, _)| Candidate { vid, is_own: true })).map(|c| c.vid.to_string())
        };
        // One for the version of FHIR that would be used is better, but another one can still decide it.
        if let Some(vid) = search(true).or_else(|| if is_fixed { None } else { search(false) }) {
            return Ok(vid);
        }
        let Some(directory) = &self.directory else { return known.ok_or_else(absent) };
        let ids = match is_url {
            true => {
                let fitting = directory.with_canonical(url, Some(&release));
                let all = if fitting.is_empty() && !is_fixed { directory.with_canonical(url, None) } else { fitting };
                all.into_iter().map(|p| p.id.clone()).collect()
            }
            false => vec![url.to_string()],
        };
        for id in ids {
            let name = version.map_or(id.clone(), |v| format!("{id}#{v}"));
            // Names that are asked for are kept for some time, and written to the log.
            if !is_possible(&name) {
                continue;
            }
            match self.lock.get(&name) {
                Some((vid, _)) => return Ok(vid.to_string()),
                None => match wishes.why(&self.absent, &name) {
                    Some(Why::Unknown) => {}
                    Some(Why::Unusable(why)) => return Err(not_usable(&name, &why)),
                    Some(Why::Failed) => {
                        wishes.add_failed(&name, &name);
                        break;
                    }
                    None => {
                        wishes.add(Weight::Profile, &name);
                        break;
                    }
                },
            }
        }
        Err(absent())
    }

    /// The full version of FHIR that a guide is for, unless it can be used with the default.
    fn release_of(&self, vid: &str, default: &str) -> Result<Option<String>, String> {
        let index = self.catalog()?.get(vid);
        let release = version::maj_min(default).unwrap_or_default();
        let own = index.filter(|i| !i.fhir.contains(&release)).and_then(|i| i.fhir.iter().find_map(|v| full_version(v)));
        Ok(Some(own.unwrap_or(default).to_string()))
    }

    /// If the default version lacks some of the profiles that the library has, the version that has all of them decides, if there is one.
    fn release_by_profiles(&self, profiles: &[String], default: &str, base: &dyn Base, wishes: &Wishes) -> Result<Option<String>, String> {
        let any = Search { release: None, weight: Weight::Profile, wishes };
        let has = |url: &str, fhir: &str| {
            let release = version::maj_min(fhir);
            Ok::<_, String>(base.has(fhir, url)? || self.find(url, Search { release: release.as_deref(), ..any })?.is_some())
        };
        let (mut known, mut others) = (Vec::new(), Vec::new());
        for url in profiles.iter().collect::<BTreeSet<_>>() {
            if has(url, default)? {
                known.push(url);
            } else if let Some(c) = self.find(url, any)? {
                known.push(url);
                others.extend(self.release_of(c.vid, default)?);
            }
        }
        // Those of the best guides for each come first.
        if !others.is_empty() {
            others.extend(["6.0", "5.0", "4.3", "4.0", "3.0"].into_iter().filter_map(full_version).map(str::to_string));
        }
        for fhir in others.into_iter().filter(|f| f != default) {
            if known.iter().try_fold(true, |all, u| Ok::<_, String>(all && has(u, &fhir)?))? {
                return Ok(Some(fhir));
            }
        }
        Ok(None)
    }
}

/// The version of the core package, for a version such as `4.0`.
pub fn full_version(release: &str) -> Option<&'static str> {
    Some(match release {
        "3.0" => "3.0.2",
        "4.0" => "4.0.1",
        "4.3" => "4.3.0",
        "5.0" => "5.0.0",
        "6.0" => "6.0.0-snapshot1",
        _ => return None,
    })
}

impl Catalog {
    fn new(mut packages: Vec<(String, Arc<Index>)>) -> Catalog {
        packages.sort_by(|a, b| a.0.cmp(&b.0));
        let mut by_url: Vec<(u32, u32)> = Vec::new();
        for (p, (vid, index)) in packages.iter().enumerate() {
            if !is_basic(vid) {
                by_url.extend(index.entries().map(|(at, ..)| (p as u32, at as u32)));
            }
        }
        let url = |&(p, at): &(u32, u32)| packages[p as usize].1.entry(at as usize).0;
        by_url.sort_by(|a, b| url(a).cmp(url(b)).then(a.cmp(b)));
        by_url.shrink_to_fit();
        Catalog { packages, by_url }
    }

    fn get(&self, vid: &str) -> Option<&Arc<Index>> {
        let at = self.packages.binary_search_by(|(v, _)| v.as_str().cmp(vid)).ok()?;
        Some(&self.packages[at].1)
    }

    /// The packages that define a canonical URL, in the version that the reference has, if any. The flag tells
    /// whether the URL is one of the package's own guide.
    fn candidates<'c>(&'c self, reference: &str) -> impl Iterator<Item = (&'c str, &'c Index, bool)> {
        let (url, wanted) = reference.split_once('|').map_or((reference, None), |(u, v)| (u, Some(v)));
        let url = url.split('#').next().unwrap_or(url).to_string();
        let wanted = wanted.map(|w| w.split('#').next().unwrap_or(w).to_string());
        let entry = |&(p, at): &(u32, u32)| self.packages[p as usize].1.entry(at as usize);
        let start = self.by_url.partition_point(|e| entry(e).0 < url.as_str());
        let end = start + self.by_url[start..].partition_point(|e| entry(e).0 == url.as_str());
        self.by_url[start..end].iter().filter_map(move |e| {
            let (found, version) = entry(e);
            let fits = wanted.as_deref().is_none_or(|w| version.is_some_and(|v| fits(w, v)));
            let (vid, index) = &self.packages[e.0 as usize];
            let own = index.canonical.as_deref().is_some_and(|c| found.strip_prefix(c).is_some_and(|r| r.starts_with('/')));
            fits.then_some((vid.as_str(), &**index, own))
        })
    }
}

#[cfg(test)]
mod tests;
