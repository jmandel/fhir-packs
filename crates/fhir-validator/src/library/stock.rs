//! A library that can change while requests are answered: packages are fetched for content, and what names stand for is asked
//! again now and then. Each request works with one state from its beginning to its end. See `docs/PACKAGES.md`.
//!
//! Own texts: Java has no library of packages.

use super::directory::Directory;
use super::refresh::moves;
use super::editions::{Edition, Editions};
use super::{digest_of, fits, not_now, NO_LIST, Absent, Always, Choice, Library, Place, Why, Wanted, Wishes, World, Worlds};
use crate::online::access::Access;
use crate::online::packages::{newest, split, Packages, Versions};
use crate::package::{Lock, Sizes};
use crate::validator::EarlyReading;
use std::collections::{BTreeMap, HashMap, VecDeque};
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, RwLock};
use std::time::{Duration, Instant, SystemTime};

/// Stands among names for the list of all packages, as no package can be called that.
const DIRECTORY: &str = "";
/// Limits for visitors are for this time.
const WINDOW: Duration = Duration::from_secs(60 * 60);
/// Files that were used in this time are not deleted: a request may be about to open them, or wait for others that go with them.
const IN_USE: Duration = Duration::from_secs(10 * 60);
/// So many packages that a guide depends on are fetched at the same time.
const AT_ONCE: usize = 3;
/// So many earlier states are kept open.
const EARLIER: usize = 4;

/// A guide for all content.
#[derive(Debug, Clone, PartialEq)]
pub struct Fixed {
    /// As it was asked for.
    pub name: String,
    /// `id#version`
    pub vid: String,
}

/// What is in the library at some moment.
pub struct State {
    pub worlds: Worlds,
    pub always: Vec<Fixed>,
    /// Of the text of the lock.
    pub digest: String,
    /// When its names were asked for, if they are asked for at all.
    pub refreshed: Option<SystemTime>,
}

impl State {
    pub fn new(worlds: Worlds, always: Vec<Fixed>, refreshed: Option<SystemTime>) -> State {
        let digest = digest_of(worlds.library.lock());
        State { worlds, always, digest, refreshed }
    }

    pub fn library(&self) -> &Arc<Library> {
        &self.worlds.library
    }

    /// With another lock, other files that everyone gets, and other guides.
    pub fn with_more(&self, lock: Lock, access: Option<Access>, files: Always, always: Vec<Fixed>) -> Result<State, String> {
        let library = self.library().with(lock, access)?;
        Ok(State::new(Worlds::new(Arc::new(library), files, self.worlds.room.clone()), always, self.refreshed))
    }

    /// The guides for all content, as `id#version`.
    pub fn fixed(&self) -> Vec<String> {
        self.always.iter().map(|g| g.vid.clone()).collect()
    }
}

/// How much is fetched for content.
#[derive(Debug, Clone, PartialEq)]
pub struct Limits {
    /// How long a request waits.
    pub patience: Duration,
    /// How many requests wait at once. Others are told to come back.
    pub waiting: usize,
    /// Guides in an hour for one visitor, and for all.
    pub for_visitor: usize,
    pub for_all: usize,
    pub unpacked: Sizes,
    /// Bytes on disk.
    pub store: Option<u64>,
}

/// Where packages are fetched, and what is on its way.
struct Fetching {
    access: Access,
    limits: Limits,
    say: fn(&str),
    queue: Mutex<Queue>,
    done: Condvar,
}

#[derive(Default)]
struct Queue {
    names: VecDeque<String>,
    /// What the thread works on.
    now: Option<String>,
    has_thread: bool,
    waiting: usize,
    /// When something was asked for, by visitor.
    visits: HashMap<Option<String>, VecDeque<Instant>>,
    /// When, for all together. A name that no server knows does not count here: otherwise a few visitors could use up what all others may have.
    taken: VecDeque<Instant>,
}

impl Queue {
    fn has(&self, name: &str) -> bool {
        self.now.as_deref() == Some(name) || self.names.iter().any(|n| n == name)
    }

    /// How long until this visitor may have another package, if it is too soon.
    fn too_soon(&mut self, visitor: &Option<String>, limits: &Limits) -> Option<Duration> {
        let now = Instant::now();
        self.visits.retain(|_, times| {
            times.retain(|t| now.duration_since(*t) < WINDOW);
            !times.is_empty()
        });
        let left = |t: &Instant| WINDOW.saturating_sub(now.duration_since(*t));
        let most = if visitor.is_some() { limits.for_visitor } else { limits.for_all };
        if let Some(own) = self.visits.get(visitor).filter(|v| v.len() >= most) {
            return own.front().map(left);
        }
        self.taken.retain(|t| now.duration_since(*t) < WINDOW);
        (self.taken.len() >= limits.for_all).then(|| self.taken.front().map_or(WINDOW, left))
    }

    fn take(&mut self, visitor: &Option<String>) {
        let now = Instant::now();
        self.visits.entry(visitor.clone()).or_default().push_back(now);
        self.taken.push_back(now);
    }
}

/// Why there are no packages for some content.
#[derive(Debug)]
pub enum Unchosen {
    Failed(String),
    /// These guides are on their way. It makes sense to ask again after this time.
    Fetching { guides: Vec<String>, after: Duration },
    /// These guides were asked for by name, and too many were fetched for this visitor, or for all.
    TooMany { guides: Vec<String>, after: Duration },
    /// This guide was asked for by name, and could not be fetched now.
    NotFetched { guides: Vec<String>, after: Duration },
}

impl From<String> for Unchosen {
    fn from(text: String) -> Unchosen {
        Unchosen::Failed(text)
    }
}

impl std::fmt::Display for Unchosen {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        match self {
            Unchosen::Failed(text) => f.write_str(text),
            Unchosen::Fetching { guides, after } if guides.is_empty() => {
                write!(f, "The list of all guides is being fetched. Ask again in {} seconds", after.as_secs())
            }
            Unchosen::Fetching { guides, after } => {
                write!(f, "Being fetched: {}. Ask again in {} seconds", guides.join(", "), after.as_secs())
            }
            Unchosen::TooMany { guides, after } => {
                let minutes = after.as_secs().div_ceil(60);
                write!(f, "So many guides were fetched in the last hour that these have to wait: {}. Ask again in {minutes} minutes", guides.join(", "))
            }
            Unchosen::NotFetched { guides, after } => {
                write!(f, "Could not be fetched now: {}. Ask again in {} seconds", guides.join(", "), whole_seconds(*after))
            }
        }
    }
}

/// At least one.
pub fn whole_seconds(time: Duration) -> u64 {
    time.as_millis().div_ceil(1000).max(1) as u64
}

/// What was chosen, and from which state.
pub struct Found {
    pub state: Arc<State>,
    pub choice: Choice,
    pub reading: Option<EarlyReading>,
    /// The context for it, if the library has that version of FHIR.
    pub world: Option<Arc<World>>,
    /// Guides that this content had to wait for, as `id#version`.
    pub fetched: Vec<String>,
}

pub struct Stock {
    now: RwLock<Arc<State>>,
    /// Held by whoever makes the next state from the present one.
    changing: Mutex<()>,
    fetching: Option<Fetching>,
    editions: Option<Mutex<Editions>>,
    earlier: Mutex<Vec<Arc<State>>>,
    /// Since when names could not be asked for.
    failing_since: Mutex<Option<SystemTime>>,
}

fn held<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|e| e.into_inner())
}

impl Stock {
    pub fn new(state: State) -> Stock {
        let (changing, earlier, failing_since) = Default::default();
        Stock { now: RwLock::new(Arc::new(state)), changing, fetching: None, editions: None, earlier, failing_since }
    }

    /// Writes down each state, and goes on with the last one of those that began with the same lock.
    pub fn keeping(self, editions: Editions) -> Result<Stock, String> {
        let state = self.now();
        if let Some(Edition { lock, refreshed }) = editions.last() {
            let library = state.library().with(lock, None)?;
            self.set(State::new(state.worlds.with(Arc::new(library), 0), state.always.clone(), Some(refreshed)));
        }
        Ok(Stock { editions: Some(Mutex::new(editions)), ..self })
    }

    /// Fetches what content refers to and the library does not have. `say` gets a line for the log about each package. Without a
    /// `directory`, it is fetched when it is needed.
    pub fn fetching(self, access: Access, limits: Limits, directory: Option<Directory>, say: fn(&str)) -> Result<Stock, String> {
        let state = self.now();
        let mut library = state.library().with(state.library().lock().clone(), Some(access.clone()))?;
        library.directory = directory.map(Arc::new);
        self.set(State::new(state.worlds.with(Arc::new(library), 0), state.always.clone(), state.refreshed));
        let fetching = Fetching { access, limits, say, queue: Mutex::default(), done: Condvar::new() };
        Ok(Stock { fetching: Some(fetching), ..self })
    }

    pub fn now(&self) -> Arc<State> {
        self.now.read().unwrap_or_else(|e| e.into_inner()).clone()
    }

    fn set(&self, state: State) {
        *self.now.write().unwrap_or_else(|e| e.into_inner()) = Arc::new(state);
    }

    /// Makes the next state from the present one. Others that want this wait.
    pub fn change(&self, make: impl FnOnce(&State) -> Result<State, String>) -> Result<(), String> {
        let _only = held(&self.changing);
        self.set(make(&self.now())?);
        Ok(())
    }

    /// The present state, or an earlier one by the digest of its lock.
    pub fn state(&self, digest: Option<&str>) -> Result<Arc<State>, String> {
        let now = self.now();
        let Some(digest) = digest.filter(|d| *d != now.digest) else { return Ok(now) };
        if let Some(known) = held(&self.earlier).iter().find(|s| s.digest == digest) {
            return Ok(known.clone());
        }
        let edition = self.editions.as_ref().and_then(|e| held(e).find(digest));
        let edition = edition.ok_or_else(|| format!("The library has no edition sha256:{digest}"))?;
        let access = self.fetching.as_ref().map(|f| f.access.clone());
        let mut library = now.library().with(edition.lock, access)?;
        // What was not there then is not looked for.
        library.directory = None;
        // The first digits of a digest are as good as any other number.
        let number = u64::from_str_radix(&digest[..16], 16).unwrap_or(1) | 1;
        let state = Arc::new(State::new(now.worlds.with(Arc::new(library), number), now.always.clone(), Some(edition.refreshed)));
        let mut earlier = held(&self.earlier);
        earlier.truncate(EARLIER - 1);
        earlier.insert(0, state.clone());
        Ok(state)
    }

    /// Chooses packages for content ([`Library::choose`]), and has those fetched that are missing.
    pub fn choose(self: &Arc<Stock>, wanted: &Wanted, default: &str, place: &Place) -> Result<Found, Unchosen> {
        let begun = Instant::now();
        let (mut names, mut held_back): (Vec<String>, BTreeMap<String, Duration>) = Default::default();
        loop {
            let state = self.state(wanted.edition.as_deref())?;
            let wanted = Wanted { always: state.fixed(), ..wanted.clone() };
            let wishes = Wishes { held_back: held_back.clone(), ..Wishes::default() };
            let mut chosen = state.worlds.choose(&wanted, default, place, &wishes);
            if let Some(fetching) = self.fetching.as_ref().filter(|_| wanted.edition.is_none()) {
                let library = state.library();
                let mut next = wishes.first();
                if let (Ok((choice, _)), true) = (&chosen, next.is_empty()) {
                    next = library.deleted(&choice.guides)?;
                    // Most of the time it is there again. If not, the packages say why they cannot be used.
                    next.retain(|vid| library.absent.why(vid).is_none());
                }
                if library.directory.is_none() && next.is_empty() {
                    let lacks_something = chosen.as_ref().map_or(true, |(c, _)| !c.missing.is_empty());
                    match library.absent.why(DIRECTORY) {
                        None if lacks_something => next.push(DIRECTORY.into()),
                        None => {}
                        // Then nobody knows whether there are guides for what is missing.
                        Some(_) => chosen = chosen.map(|(c, r)| {
                            (Choice { not_fetched: c.missing.iter().map(|u| not_now(u, NO_LIST)).collect(), missing: Vec::new(), ..c }, r)
                        }),
                    }
                }
                if !next.is_empty() {
                    // What this request holds is for others while it waits.
                    held_back.extend(place.aside(|| crate::budget::apart(|| self.wait_for(fetching, &next, &wanted.visitor, begun)))?);
                    names.extend(next);
                    continue;
                }
                if chosen.is_err() && !wishes.not_fetched().is_empty() {
                    let guides = wishes.not_fetched();
                    if let Some(after) = wishes.again() {
                        return Err(Unchosen::TooMany { guides, after });
                    }
                    return Err(Unchosen::NotFetched { after: library.absent.left(&guides), guides });
                }
            }
            let (choice, reading) = chosen?;
            let world = match state.library().has_version(&choice.fhir).then(|| state.worlds.get(&choice, place)).transpose() {
                Ok(world) => world,
                // It is chosen again, without the guide that is of no use.
                Err(e) if state.library().has_unusable(&choice) => {
                    state.worlds.room.say(&e);
                    continue;
                }
                Err(e) => return Err(e.into()),
            };
            let mut fetched: Vec<String> = names.iter().filter_map(|n| Some(state.library().lock().get(n)?.0.to_string())).collect();
            fetched.sort();
            fetched.dedup();
            if self.fetching.as_ref().is_some_and(|f| f.limits.store.is_some()) {
                state.library().note_used(&choice.guides)?;
            }
            return Ok(Found { state, choice, reading, world, fetched });
        }
    }

    /// Waits until these packages are there, or are known not to be. `begun` is when the request began to. Returns those that a limit
    /// holds back, and for how long.
    fn wait_for(self: &Arc<Stock>, fetching: &Fetching, names: &[String], visitor: &Option<String>, begun: Instant) -> Result<Vec<(String, Duration)>, Unchosen> {
        let limits = &fetching.limits;
        let guides = || names.iter().filter(|n| *n != DIRECTORY).cloned().collect::<Vec<_>>();
        let mut queue = held(&fetching.queue);
        // Whatever leaves the queue is in this state, or absent.
        let library = self.now().library().clone();
        let mut held_back = Vec::new();
        for name in names {
            if queue.has(name) || library.absent.why(name).is_some() || library.is_there(name) {
                continue;
            }
            if *name != DIRECTORY && library.lock().get(name).is_none() {
                if let Some(after) = queue.too_soon(visitor, limits) {
                    held_back.push((name.clone(), after));
                    continue;
                }
                queue.take(visitor);
            }
            queue.names.push_back(name.clone());
        }
        if !queue.names.is_empty() && !queue.has_thread {
            queue.has_thread = true;
            let stock = self.clone();
            let thread = std::thread::Builder::new().name("packages".into()).stack_size(64 << 20);
            if let Err(e) = thread.spawn(move || stock.work()) {
                queue.has_thread = false;
                queue.names.clear();
                return Err(Unchosen::Failed(format!("No thread can be started: {e}")));
            }
        }
        let is_full = queue.waiting >= limits.waiting;
        queue.waiting += 1;
        let mut result = Ok(held_back);
        while names.iter().any(|n| queue.has(n)) {
            let left = limits.patience.saturating_sub(begun.elapsed());
            if is_full || left.is_zero() {
                result = Err(Unchosen::Fetching { guides: guides(), after: Duration::from_secs(5) });
                break;
            }
            queue = fetching.done.wait_timeout(queue, left).unwrap_or_else(|e| e.into_inner()).0;
        }
        queue.waiting -= 1;
        result
    }

    /// Fetches what is in the queue, one after the other.
    fn work(&self) {
        let Some(fetching) = &self.fetching else { return };
        loop {
            let mut queue = held(&fetching.queue);
            queue.now = queue.names.pop_front();
            fetching.done.notify_all();
            let Some(name) = queue.now.clone() else {
                queue.has_thread = false;
                return;
            };
            drop(queue);
            let begun = Instant::now();
            let result = catch_unwind(AssertUnwindSafe(|| self.fetch(fetching, &name)));
            let result = result.unwrap_or_else(|_| Err((Why::Failed, "it cannot be read".into())));
            let shown = if name == DIRECTORY { "the list of all packages" } else { &name };
            match result {
                Ok(what) => (fetching.say)(&format!("Fetched {shown}{what} in {} ms", begun.elapsed().as_millis())),
                Err((why, text)) => {
                    (fetching.say)(&format!("Not fetched: {shown}: {text}"));
                    if why == Why::Unknown {
                        held(&fetching.queue).taken.pop_back();
                    }
                    self.now().library().absent.add(&name, why);
                }
            }
        }
    }

    /// Fetches one package with what it depends on, and makes the state that has it.
    fn fetch(&self, fetching: &Fetching, name: &str) -> Result<String, (Why, String)> {
        let failed = |e: String| (Why::Failed, e);
        let _only = held(&self.changing);
        let state = self.now();
        // Unpacking takes memory that contexts nobody uses can give.
        let _place = state.worlds.room.enter_beside();
        let library = state.library();
        let online = || Packages::online(fetching.access.clone()).with_limit(fetching.limits.unpacked);
        let next = |library: Library| State::new(state.worlds.with(Arc::new(library), state.worlds.edition()), state.always.clone(), state.refreshed);
        if name == DIRECTORY {
            let mut new = library.with(library.lock().clone(), Some(fetching.access.clone())).map_err(failed)?;
            new.directory = Some(Arc::new(online().directory().map_err(failed)?));
            self.set(next(new));
            return Ok(String::new());
        }
        if let Some(limit) = fetching.limits.store {
            self.make_room(library, limit);
        }
        if let Some((vid, _)) = library.lock().get(name) {
            return library.source.content(vid).map(|_| " again".into()).map_err(failed);
        }
        let before = library.lock();
        let packages = online().recording(before.clone(), library.store.clone());
        let vid = find(&packages, name)?;
        packages.load_all(&vid, AT_ONCE).map_err(|e| (reason(&packages, &vid), e))?;
        let mut lock = packages.lock().unwrap_or_default();
        if vid != name {
            lock.names.insert(name.into(), vid.clone());
        }
        lock.packages.iter_mut().filter(|(vid, _)| !before.packages.contains_key(*vid)).for_each(|(_, p)| p.fetched = true);
        if lock.get(name).is_none() {
            return Err((Why::Failed, "the package has another name than the server says".into()));
        }
        let new = library.with(lock, Some(fetching.access.clone())).map_err(failed)?;
        if let Some(editions) = &self.editions {
            let refreshed = state.refreshed.unwrap_or_else(SystemTime::now);
            held(editions).add(before, new.lock(), refreshed).unwrap_or_else(|e| (fetching.say)(&e));
        }
        self.set(next(new));
        Ok(if vid == name { String::new() } else { format!(", which is {vid},") })
    }

    /// Deletes packages that were fetched and not used for the longest time, until the store has less than this, if there are enough. The lock still
    /// has them, so that they can be fetched again.
    fn make_room(&self, library: &Library, most: u64) {
        let files = library.store.files();
        let mut size: u64 = files.iter().map(|f| f.size).sum();
        let by_digest: HashMap<&str, (&str, bool)> =
            library.lock().packages().map(|(vid, p)| (p.digest.as_str(), (split(vid).1.unwrap_or_default(), p.fetched))).collect();
        // A build may be gone from its server.
        let can_go = |digest: &str| by_digest.get(digest).is_none_or(|(version, is_fetched)| *is_fetched && !version.starts_with("current") && *version != "dev");
        let is_old = |used: &SystemTime| used.elapsed().is_ok_and(|t| t > IN_USE);
        let mut old: Vec<_> = files.iter().filter(|f| can_go(&f.digest) && is_old(&f.used)).collect();
        old.sort_by_key(|f| (by_digest.contains_key(f.digest.as_str()), f.used));
        for file in old {
            if size <= most {
                break;
            }
            library.store.delete(&file.digest);
            size -= file.size;
        }
    }

    /// Begins the next edition. Requests that run finish with what they have. `default` is the version of FHIR for names of guides.
    pub fn renew(&self, mut lock: Lock, directory: Directory, date: SystemTime, default: &str) -> Result<(), String> {
        let _only = held(&self.changing);
        let before = self.now();
        // What was fetched while the new edition was made. Names without a version are asked for again.
        let old = before.library().lock();
        for (vid, p) in old.packages.iter().filter(|(vid, p)| p.fetched && !moves(vid)) {
            lock.packages.entry(vid.clone()).or_insert_with(|| p.clone());
        }
        for (name, vid) in old.names.iter().filter(|(n, _)| split(n).1.is_some()) {
            if lock.packages.contains_key(vid) && !lock.packages.contains_key(name) {
                lock.names.entry(name.clone()).or_insert_with(|| vid.clone());
            }
        }
        let is_same = *old == lock;
        let mut library = before.library().with(lock, self.fetching.as_ref().map(|f| f.access.clone()))?;
        library.directory = self.fetching.as_ref().map(|_| Arc::new(directory));
        library.absent = Arc::<Absent>::default();
        let mut always = before.always.clone();
        for guide in always.iter_mut().filter(|g| moves(&g.name) && g.name != g.vid) {
            guide.vid = library.find_guide(&guide.name, default)?;
        }
        if let Some(editions) = &self.editions {
            let mut editions = held(editions);
            // Answers have named the state that a server started with, and nothing may have been written down until now.
            if !is_same && editions.find(&before.digest).is_none() {
                editions.begin(old, before.refreshed.unwrap_or(SystemTime::UNIX_EPOCH))?;
            }
            if is_same { editions.confirm(library.lock(), date) } else { editions.begin(library.lock(), date) }?;
        }
        // Even numbers are for these, and odd ones for earlier states.
        let number = before.worlds.edition() + if is_same { 0 } else { 2 };
        self.set(State::new(before.worlds.with(Arc::new(library), number), always, Some(date)));
        self.failed(None);
        Ok(())
    }

    /// Notes that names could not be asked for, or that it works again.
    pub fn failed(&self, since: Option<SystemTime>) {
        let mut failing = held(&self.failing_since);
        *failing = since.map(|now| failing.unwrap_or(now));
    }

    pub fn failing_since(&self) -> Option<SystemTime> {
        *held(&self.failing_since)
    }
}

/// Why this package could not be loaded with all that it depends on.
fn reason(packages: &Packages, vid: &str) -> Why {
    if let Some((other, why)) = packages.unusable() {
        return Why::Unusable(if other == vid { why.into() } else { format!("needs {other} ({why})") });
    }
    match packages.lacking() {
        Some(name) if matches!(find(packages, &name), Err((Why::Unknown, _))) => Why::Unusable(format!("needs {name} (on no package server)")),
        _ => Why::Failed,
    }
}

/// The version of a package that a name stands for, as `id#version`, by what the servers have.
fn find(packages: &Packages, name: &str) -> Result<String, (Why, String)> {
    let (id, wanted) = split(name);
    if wanted.is_some_and(|v| v == "current" || v == "dev" || v.starts_with("current$")) {
        return Ok(name.into());
    }
    let versions = match packages.listed(id) {
        Versions::Known(versions) => versions,
        Versions::Unknown => return Err((Why::Unknown, "no package server knows it".into())),
        Versions::NoAnswer(problem) => return Err((Why::Failed, problem)),
    };
    let fitting: Vec<String> = versions.into_iter().filter(|v| wanted.is_none_or(|w| fits(w, v))).collect();
    let version = newest(&fitting).ok_or((Why::Unknown, "there is no such version".to_string()))?;
    Ok(format!("{id}#{version}"))
}
