//! Packages by id and by canonical URL: Java's `FilesystemPackageCacheManager`, `PackageClient` and
//! `CIBuildClient`.
//!
//! There are two ways to use them:
//!
//! - [`Packages::new`] and [`Packages::online`] find out what a name stands for as Java does: from a folder that
//!   the application names, and from the package servers. The folder is only read. It may be one of Java's,
//!   with the packages unpacked in folders named `ID#VERSION`, or have files named `ID#VERSION.tgz`. What is
//!   downloaded is kept in memory.
//! - [`Packages::locked`] takes the names from a [`Lock`] and the content from a [`Store`]. Nothing else counts, so
//!   that the results stay the same.
//!
//! [`Packages::recording`] leads from the first to the second: it notes what was found, and stores it.
//!
//! Own texts: Java has no lock, no tape and no switch for the network.

use super::access::{Access, Fetched, Server};
#[cfg(feature = "http-client")]
use super::client::TOO_LONG;
#[cfg(not(feature = "http-client"))]
const TOO_LONG: &str = "The response is larger than";
use super::http::Error;
use super::terminology::read_json;
use super::url::join;
use crate::context::Context;
use crate::json::{self, Kind, Node};
use crate::library::directory::Directory;
use crate::package::archive::{Archive, Sizes, TOO_LARGE};
use crate::package::store::digest;
use crate::package::{Cache, Lock, Locked, Package, PackageInfo, Store};
use crate::validator::{self, advisor};
use crate::version::{self, compare_resource_versions};
use std::collections::{BTreeSet, HashMap, VecDeque};
use std::panic::AssertUnwindSafe;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex, OnceLock};
use std::time::{Duration, Instant};

const PRIMARY_SERVER: &str = "https://packages2.fhir.org/packages";
const SECONDARY_SERVER: &str = "https://packages.fhir.org";
const BUILD_SERVER: &str = "https://build.fhir.org";
const EXTENSIONS_OF_OTHER_VERSIONS: &str = "hl7.fhir.xver-extensions";
/// What servers list is asked for again after this time.
const LISTS_FRESH: Duration = Duration::from_secs(60 * 60);
/// Threads that read the manifests of packages.
const READERS: usize = 8;

type Result<T> = std::result::Result<T, String>;

pub struct Packages {
    /// Where the packages at hand come from, for messages.
    place: String,
    /// In reverse order of names, so that the first of an id is usually the latest. This is what the folder had
    /// in the beginning, or the lock has, and what was downloaded since.
    cached: Mutex<Vec<Arc<Cached>>>,
    pins: Option<Pins>,
    /// Without it, only what is at hand can be found.
    access: Option<Access>,
    servers: Vec<PackageServer>,
    build_server: String,
    /// The list of the build server, or that there was none. Java keeps that too, for an hour.
    builds: Mutex<Option<(Instant, Option<Arc<Builds>>)>>,
    /// Whether this serves requests that have nothing to do with each other.
    is_shared: bool,
    loaded: Mutex<HashMap<String, Arc<Package>>>,
    /// Makes it faster to read packages from the folder.
    cache: Option<Cache>,
    /// The versions that servers have, by server and package. Java asks each time. That there was no answer is not kept,
    /// because a server of ours lives long.
    versions: Mutex<HashMap<(String, String), (Instant, Vec<String>)>>,
    /// Definitions of other versions of FHIR, by package.
    cores: Mutex<HashMap<&'static str, Arc<Context>>>,
    /// How large what is downloaded may be without compression.
    sizes: Sizes,
    /// Held while something is unpacked, so that only one large package is in memory at a time.
    unpacking: Mutex<()>,
    unusable: Mutex<Option<(String, &'static str)>>,
    lacking: Mutex<Option<String>>,
}

/// What the package servers say about the versions of a package.
#[derive(Debug, PartialEq)]
pub enum Versions {
    Known(Vec<String>),
    /// All of them have answered, and none knows it.
    Unknown,
    /// Some have not answered, for this reason, and the others do not know it.
    NoAnswer(String),
}

#[derive(Debug, Clone)]
struct PackageServer {
    url: String,
    /// The registry of npm says elsewhere where a package is.
    is_npm: bool,
}

/// What the build server has.
#[derive(Default)]
struct Builds {
    /// Canonical URL of the guide and package id, in the order of the list.
    guides: Vec<(String, String)>,
    /// Where a package is built.
    addresses: HashMap<String, String>,
}

/// Names that have been decided.
struct Pins {
    lock: Mutex<Lock>,
    store: Store,
    /// Whether names that the lock does not have are looked for, and added.
    grows: bool,
}

/// A package at hand.
struct Cached {
    id: String,
    version: String,
    place: Place,
    /// The id in the manifest, and the canonical URL.
    names: OnceLock<Option<(String, Option<String>)>>,
}

enum Place {
    File(PathBuf),
    Folder(PathBuf),
    /// Downloaded in this run.
    Memory(Arc<Package>),
    /// In the store, as the lock says.
    Locked,
}

impl Cached {
    fn new(id: &str, version: &str, place: Place) -> Cached {
        Cached { id: id.into(), version: version.into(), place, names: OnceLock::new() }
    }

    fn vid(&self) -> String {
        format!("{}#{}", self.id, self.version)
    }

    fn names(&self) -> Option<&(String, Option<String>)> {
        let read = || {
            let info = match &self.place {
                Place::File(path) | Place::Folder(path) => manifest(path)?,
                Place::Memory(package) => package.info.clone(),
                Place::Locked => return None,
            };
            Some((info.id, info.canonical))
        };
        self.names.get_or_init(read).as_ref()
    }

    /// Takes the names from the package that was read, so that its file is not read again for them.
    fn note_names(&self, package: &Package) {
        let names = Some((package.info.id.clone(), package.info.canonical.clone()));
        debug_assert_eq!(self.names(), names.as_ref());
        let _ = self.names.set(names);
    }

    fn canonical(&self) -> Option<&str> {
        self.names()?.1.as_deref()
    }
}

/// Reads the manifests of packages. In many files they are far from the start, so this takes several threads.
fn read_names(packages: &[Arc<Cached>], threads: usize) {
    let unread: Vec<&Arc<Cached>> = packages.iter().filter(|c| c.names.get().is_none()).collect();
    let next = AtomicUsize::new(0);
    let read = || while let Some(c) = unread.get(next.fetch_add(1, Ordering::Relaxed)) {
        c.names();
    };
    crate::budget::apart(|| {
        std::thread::scope(|scope| {
            for _ in 1..threads.min(unread.len()) {
                scope.spawn(read);
            }
            read();
        });
    });
}

/// What is at the address of a guide that no server of packages knows.
pub enum Published {
    Package(Package),
    /// One resource.
    Definition { is_xml: bool, text: String },
}

/// The file of a package, and where it came from.
struct Download {
    url: String,
    data: Vec<u8>,
}

fn sort(cached: &mut [Arc<Cached>]) {
    cached.sort_by(|a, b| (&b.id, &b.version).cmp(&(&a.id, &a.version)));
}

/// The packages in a folder.
fn read_folder(folder: &Path) -> Vec<Arc<Cached>> {
    let files = std::fs::read_dir(folder).into_iter().flatten().flatten();
    let read = |f: std::fs::DirEntry| {
        let name = f.file_name().into_string().ok()?;
        let is_folder = f.path().is_dir();
        let vid = if is_folder { &name } else { name.strip_suffix(".tgz")? };
        let (id, version) = vid.split_once('#')?;
        let place = if is_folder { Place::Folder(f.path()) } else { Place::File(f.path()) };
        Some(Arc::new(Cached::new(&id.replace('$', "/"), version, place)))
    };
    files.filter_map(read).collect()
}

fn read_lock(lock: &Lock) -> Vec<Arc<Cached>> {
    let read = |(vid, p): (&str, &Locked)| {
        let (id, version) = split(vid);
        let c = Cached::new(id, version.unwrap_or_default(), Place::Locked);
        let _ = c.names.set(Some((p.id.clone().unwrap_or(id.into()), p.canonical.clone())));
        Arc::new(c)
    };
    lock.packages().map(read).collect()
}

fn no_alias(id: &str) -> &str {
    id.split_once("@npm:").map_or(id, |(_, id)| id)
}

/// Splits `id#version`.
pub fn split(reference: &str) -> (&str, Option<&str>) {
    reference.split_once('#').map_or((reference, None), |(id, v)| (id, Some(v)))
}

/// Whether there can be a package with this name, perhaps with a version. No server takes one with more than 214 characters.
pub(crate) fn is_possible(name: &str) -> bool {
    name.len() <= 300 && check_id(split(name).0).is_ok()
}

/// Whether a name can be that of a package: it becomes part of file names and URLs.
fn check_id(id: &str) -> Result<()> {
    let part = |s: &str| !s.is_empty() && s.chars().all(|c| c.is_ascii_alphanumeric() || "_-".contains(c));
    let dotted = |s: &str| s.split('.').all(part);
    let valid = match id.strip_prefix('@') {
        Some(scoped) => scoped.split_once('/').is_some_and(|(s, n)| dotted(s) && dotted(n)),
        None => dotted(id),
    };
    if valid { Ok(()) } else { Err(format!("Illegal package id '{id}'")) }
}

fn check_version(version: &str, id: &str) -> Result<()> {
    let branch = |b: &str| {
        b.starts_with(|c: char| c.is_ascii_alphanumeric())
            && b.chars().all(|c| c.is_ascii_alphanumeric() || "._-".contains(c))
    };
    let valid = matches!(version, "current" | "dev")
        || version.strip_prefix("current$").is_some_and(branch)
        || version::is_semver(version);
    match valid && !version.contains(['/', '\\']) {
        true => Ok(()),
        false => Err(format!(
            "Cannot add package {id} to the package cache - the version '{version}' is illegal - must be a valid SemVer, or 'current', 'current$branch' or 'dev'"
        )),
    }
}

/// Java adds this to addresses, so that nothing on the way answers from a cache.
fn milliseconds() -> u128 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis())
}

/// What a package depends on, while it is looked for.
#[derive(Default)]
struct Needs {
    known: BTreeSet<String>,
    exact: VecDeque<String>,
    /// Names that can stand for more than one version.
    open: BTreeSet<String>,
    loading: usize,
    problem: Option<String>,
}

impl Needs {
    fn add(&mut self, info: &PackageInfo) {
        for name in info.dependencies.iter().filter(|d| !version::is_core_package(d)) {
            if self.known.insert(name.clone()) {
                match split(name).1 {
                    Some(v) if version::is_semver(v) && v.matches('.').count() > 1 => self.exact.push_back(name.clone()),
                    _ => drop(self.open.insert(name.clone())),
                }
            }
        }
    }
}

fn needs_list(version: &str) -> bool {
    version::is_semver_with_wildcards(version) && !version::is_semver(version)
}

/// The latest of these versions, whatever their status.
fn latest(versions: &[String], fits: impl Fn(&str) -> bool) -> Option<String> {
    let known = versions.iter().filter(|v| version::is_semver(v) && fits(v));
    known.max_by(|a, b| compare_resource_versions(Some(a), Some(b))).cloned()
}

impl Packages {
    /// Finds packages in this folder, which has to exist, and with `access` on the package servers. Nothing is
    /// written to the folder.
    pub fn new(folder: impl Into<PathBuf>, access: Option<Access>) -> Result<Packages> {
        let folder = folder.into();
        if !folder.is_dir() {
            return Err(format!("The folder '{}' could not be found", folder.display()));
        }
        Ok(Packages::with(read_folder(&folder), format!("not in {}", folder.display()), access))
    }

    /// Finds packages on the package servers only.
    pub fn online(access: Access) -> Packages {
        Packages::with(Vec::new(), "not at hand".into(), Some(access))
    }

    /// Uses the packages of a lock and no others. What the store does not have is downloaded if there is `access`,
    /// and has to be what the lock says.
    pub fn locked(lock: Lock, store: Store, access: Option<Access>) -> Packages {
        let packages = Packages::with(read_lock(&lock), "not in the lock".into(), access);
        Packages { pins: Some(Pins { lock: Mutex::new(lock), store, grows: false }), ..packages }
    }

    /// Notes what names stand for, and puts the packages into the store. What `lock` has already is not looked for
    /// again. [`Packages::lock`] has the result.
    pub fn recording(self, lock: Lock, store: Store) -> Packages {
        let mut cached = read_lock(&lock);
        for c in self.cached.into_inner().unwrap() {
            if !cached.iter().any(|l| l.vid() == c.vid()) {
                cached.push(c);
            }
        }
        sort(&mut cached);
        Packages { cached: Mutex::new(cached), pins: Some(Pins { lock: Mutex::new(lock), store, grows: true }), ..self }
    }

    fn with(mut cached: Vec<Arc<Cached>>, place: String, access: Option<Access>) -> Packages {
        let mut servers = Vec::new();
        if let Some(a) = &access {
            let kind = |s: &Server| matches!(s.kind.as_deref(), Some("fhir-package" | "npm-package"));
            for s in a.settings.servers.iter().filter(|s| kind(s)) {
                servers.push(PackageServer { url: s.url.clone(), is_npm: s.kind.as_deref() == Some("npm-package") });
            }
            if !a.settings.ignore_default_package_servers {
                for url in [PRIMARY_SERVER, SECONDARY_SERVER] {
                    servers.push(PackageServer { url: url.into(), is_npm: false });
                }
            }
        }
        sort(&mut cached);
        Packages {
            place,
            cached: Mutex::new(cached),
            pins: None,
            access,
            servers,
            build_server: BUILD_SERVER.into(),
            builds: Mutex::default(),
            is_shared: false,
            loaded: Mutex::default(),
            cache: None,
            versions: Mutex::default(),
            cores: Mutex::default(),
            sizes: Sizes::default(),
            unpacking: Mutex::default(),
            unusable: Mutex::default(),
            lacking: Mutex::default(),
        }
    }

    /// Refuses packages that are larger than this without compression.
    pub fn with_limit(self, sizes: Sizes) -> Packages {
        Packages { sizes, ..self }
    }

    /// A package that was found and cannot be used, whenever it is asked for, and what it is.
    pub fn unusable(&self) -> Option<(String, &'static str)> {
        self.unusable.lock().unwrap().clone()
    }

    /// What [`load_all`](Packages::load_all) did not get.
    pub fn lacking(&self) -> Option<String> {
        self.lacking.lock().unwrap().clone()
    }

    /// Notes why this package is of no use.
    fn refuse(&self, vid: &str, problem: String) -> String {
        let why = if problem.contains(TOO_LARGE) { "too large for this server" } else { "faulty" };
        self.unusable.lock().unwrap().get_or_insert((vid.into(), why));
        format!("{vid}: {problem}")
    }

    /// Keeps prepared forms of the packages in the folder there, unless they go to a store anyway.
    pub fn with_cache(self, cache: Cache) -> Packages {
        Packages { cache: Some(cache), ..self }
    }

    pub fn cache(&self) -> Option<&Cache> {
        self.cache.as_ref()
    }

    /// Uses another server for current builds.
    pub fn with_build_server(self, url: &str) -> Packages {
        Packages { build_server: url.into(), ..self }
    }

    /// For a server: that the list of builds could not be had for one request says nothing about the next.
    pub fn for_requests(self) -> Packages {
        Packages { is_shared: true, ..self }
    }

    fn need_access(&self, what: &str) -> Result<&Access> {
        self.access.as_ref().ok_or_else(|| format!("{what}: {}, and access to the network is off", self.place))
    }

    pub(crate) fn has_access(&self) -> bool {
        self.access.is_some()
    }

    /// Whether only the lock counts.
    fn is_closed(&self) -> bool {
        self.pins.as_ref().is_some_and(|p| !p.grows)
    }

    // ---- packages at hand

    fn cached(&self) -> Vec<Arc<Cached>> {
        self.cached.lock().unwrap().clone()
    }

    /// The package at hand that fits. A version with fewer than three parts stands for any that begins
    /// with it.
    fn find(&self, id: &str, wanted: Option<&str>) -> Option<Arc<Cached>> {
        let mut found: Option<Arc<Cached>> = None;
        for c in self.cached().into_iter().filter(|c| c.id == id) {
            let Some(w) = wanted.filter(|w| !w.is_empty()) else { return Some(c) };
            if c.version == w {
                return Some(c);
            }
            let open = !matches!(w, "current" | "dev") && !w.starts_with("current$")
                && (version::is_semver_with_wildcards(w) || w.matches('.').count() < 2);
            // Java narrows the search to the first version that fits, and so keeps it.
            if open && found.is_none() && version::is_semver(&c.version) && version::matches(w, &c.version) {
                found = Some(c);
            }
        }
        match (found, wanted) {
            (None, Some("dev")) => self.find(id, Some("current")),
            (f, _) => f,
        }
    }

    fn loaded(&self, vid: &str) -> Option<Arc<Package>> {
        self.loaded.lock().unwrap().get(vid).cloned()
    }

    fn keep(&self, vid: String, package: Package) -> Arc<Package> {
        let package = Arc::new(package);
        self.loaded.lock().unwrap().insert(vid, package.clone());
        package
    }

    fn open(&self, c: &Cached) -> Result<Arc<Package>> {
        let vid = c.vid();
        if let Some(p) = self.loaded(&vid) {
            return Ok(p);
        }
        let (path, data) = match &c.place {
            Place::Memory(p) => return Ok(p.clone()),
            Place::Locked => return self.open_locked(&vid),
            Place::Folder(path) if self.pins.is_none() => {
                let package = self.cache.as_ref().map_or_else(|| Package::read_folder(path), |c| c.read_folder(path))?;
                c.note_names(&package);
                return Ok(self.keep(vid, package));
            }
            Place::Folder(path) => (path, Package::pack_folder(path)?),
            Place::File(path) => (path, std::fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?),
        };
        let cache = self.cache.as_ref().filter(|_| self.pins.is_none());
        let package = cache.map_or_else(|| Package::from_tgz(&data), |c| c.read_file(path, &data));
        let mut package = package.map_err(|e| format!("{}: {e}", path.display()))?;
        c.note_names(&package);
        // As in Java, where a package has the version that it was asked for by, such as `current`.
        package.info.version = c.version.clone();
        self.pin(&vid, &package.info, &data, None)?;
        Ok(self.keep(vid, package))
    }

    /// Takes in a package that was downloaded.
    fn install(&self, id: &str, version: &str, download: Download) -> Result<Arc<Package>> {
        check_id(id)?;
        check_version(version, id)?;
        let mut package = self.unpack(&download.data).map_err(|e| self.refuse(&format!("{id}#{version}"), e))?;
        let name = package.info.id.clone();
        let same = |a: &str, b: &str| a.eq_ignore_ascii_case(b);
        let release = version::maj_min(&package.info.fhir_version).map(|v| match v.as_str() {
            "4.3" => "r4b".to_string(),
            v => format!("r{}", v.split('.').next().unwrap_or(v)),
        });
        if !name.is_empty() && !same(&name, id) && !release.is_some_and(|r| same(&format!("{name}.{r}"), id)) {
            self.refuse(&format!("{id}#{version}"), String::new());
            return Err(format!("Attempt to import a mis-identified package. Expected {id}, got {name}"));
        }
        // The version it was asked for by counts, as for `current`.
        package.info.version = version.to_string();
        let vid = format!("{id}#{version}");
        self.pin(&vid, &package.info, &download.data, Some(download.url))?;
        let package = self.keep(vid.clone(), package);
        let mut cached = self.cached.lock().unwrap();
        cached.retain(|c| c.vid() != vid);
        cached.push(Arc::new(Cached::new(id, version, Place::Memory(package.clone()))));
        sort(&mut cached);
        Ok(package)
    }

    /// Reads a package that was downloaded. What goes into a store gets its prepared form there at the same time, so that nobody has to
    /// unpack it again, and a large one does not have to be in memory.
    fn unpack(&self, data: &[u8]) -> Result<Package> {
        let _only = self.unpacking.lock().unwrap_or_else(|e| e.into_inner());
        let Some(pins) = self.pins.as_ref().filter(|p| p.grows) else { return Package::from_tgz_within(data, self.sizes) };
        let digest = digest(data);
        pins.store.prepared(&digest).map_or_else(|| pins.store.unpack(&digest, data, self.sizes), Ok)
    }

    // ---- the lock

    /// Everything that was decided until now.
    pub fn lock(&self) -> Option<Lock> {
        let mut lock = self.pins.as_ref()?.lock.lock().unwrap().clone();
        let known: Vec<(String, Option<String>)> =
            lock.packages.iter().map(|(vid, p)| (split(vid).0.to_string(), p.canonical.clone())).collect();
        lock.urls.retain(|id, url| !known.iter().any(|(i, u)| i == id && u.as_ref() == Some(url)));
        Some(lock)
    }

    /// Adds a package to the lock and the store, if this is wanted.
    fn pin(&self, vid: &str, info: &PackageInfo, data: &[u8], url: Option<String>) -> Result<()> {
        let Some(pins) = &self.pins else { return Ok(()) };
        let id = Some(info.id.clone()).filter(|i| i != split(vid).0);
        let locked = Locked { digest: pins.store.put(data)?, id, canonical: info.canonical.clone(), url, fetched: false };
        pins.lock.lock().unwrap().packages.insert(vid.into(), locked);
        Ok(())
    }

    /// Notes the canonical URL of a package that may never be loaded.
    fn pin_url(&self, id: &str, url: &str) {
        if let Some(pins) = self.pins.as_ref().filter(|p| p.grows) {
            pins.lock.lock().unwrap().urls.entry(id.into()).or_insert(url.into());
        }
    }

    fn open_locked(&self, vid: &str) -> Result<Arc<Package>> {
        if let Some(p) = self.loaded(vid) {
            return Ok(p);
        }
        Ok(self.keep(vid.into(), self.read_locked(vid)?))
    }

    /// Reads a package of the lock, by `id#version`, without keeping it.
    pub(crate) fn read_locked(&self, vid: &str) -> Result<Package> {
        let pins = self.pins.as_ref().ok_or("no lock")?;
        let digest = pins.lock.lock().unwrap().get(vid).map(|(_, p)| p.digest.clone()).unwrap_or_default();
        let mut package = match pins.store.prepared(&digest) {
            Some(package) => package,
            None => pins.store.unpack(&digest, &self.content(vid)?, Sizes::default()).map_err(|e| format!("{vid}: {e}"))?,
        };
        package.info.version = split(vid).1.unwrap_or_default().to_string();
        Ok(package)
    }

    /// The same, with packages that are open already.
    pub(crate) fn holding(self, open: HashMap<String, Arc<Package>>) -> Packages {
        Packages { loaded: Mutex::new(open), ..self }
    }

    /// The file of a package in the lock.
    pub(crate) fn content(&self, vid: &str) -> Result<Vec<u8>> {
        let pins = self.pins.as_ref().ok_or("no lock")?;
        let locked = pins.lock.lock().unwrap().get(vid).map(|(_, p)| p.clone());
        let locked = locked.ok_or_else(|| format!("{vid} is not in the lock"))?;
        let problem = match pins.store.get(&locked.digest) {
            Ok(Some(data)) => return Ok(data),
            Ok(None) => format!("{vid} is not in the store {} (sha256 {})", pins.store.folder().display(), locked.digest),
            Err(e) => format!("{vid}: {e}"),
        };
        if self.access.is_none() {
            return Err(problem);
        }
        let data = self.fetch(vid, &locked).map_err(|e| format!("{problem}, and cannot be fetched: {e}"))?;
        pins.store.put(&data)?;
        Ok(data)
    }

    /// Downloads exactly this package.
    fn fetch(&self, vid: &str, locked: &Locked) -> Result<Vec<u8>> {
        let (id, version) = split(vid);
        check_id(id)?;
        let mut addresses: Vec<String> = locked.url.iter().cloned().collect();
        if let Some(v) = version.filter(|v| version::is_semver(v)) {
            check_version(v, id)?;
            addresses.extend(self.servers_for(id).filter(|s| !s.is_npm).map(|s| join(&[&s.url, id, v])));
        }
        let mut problems = Vec::new();
        for (_, url) in addresses.iter().enumerate().filter(|(i, u)| !addresses[..*i].contains(u)) {
            match self.download(url).map_err(|e| e.text) {
                Ok(d) if digest(&d.data) == locked.digest => return Ok(d.data),
                Ok(_) => problems.push(format!("{url} now has something else")),
                Err(e) => problems.push(format!("{url}: {e}")),
            }
        }
        Err(if problems.is_empty() { "the lock does not say where it was".into() } else { problems.join("; ") })
    }

    /// Makes sure that everything in the lock is in the store and intact, and returns how many packages that are.
    /// With access, what is missing is downloaded. The error lists all that is still missing.
    pub fn complete(&self) -> Result<usize> {
        let lock = self.lock().unwrap_or_default();
        let missing: Vec<String> = lock.packages().filter_map(|(vid, _)| self.content(vid).err()).collect();
        if missing.is_empty() { Ok(lock.packages().count()) } else { Err(missing.join("\n")) }
    }

    // ---- package servers

    /// The servers that say which packages there are. A lock makes them superfluous.
    fn registries(&self) -> &[PackageServer] {
        if self.is_closed() { &[] } else { &self.servers }
    }

    fn servers_for(&self, id: &str) -> impl Iterator<Item = &PackageServer> {
        // The copy of this package on the first server is not the right one.
        let wrong = id == "hl7.fhir.r2b.core";
        self.servers.iter().filter(move |s| !(wrong && s.url == PRIMARY_SERVER))
    }

    /// The versions a server has. An error says that it does not know the package, or did not answer.
    fn versions(&self, server: &PackageServer, id: &str) -> Result<Vec<String>> {
        let key = (server.url.clone(), id.to_string());
        if let Some((_, known)) = self.versions.lock().unwrap().get(&key).filter(|(at, _)| at.elapsed() < LISTS_FRESH) {
            return Ok(known.clone());
        }
        let read = || -> Result<Vec<String>> {
            check_id(id)?;
            let n = json::parse_object_as_content(&self.text(&join(&[&server.url, id]))?)?;
            let versions = versions_in(&n);
            if versions.is_empty() { Err(format!("Package not found: {id}")) } else { Ok(versions) }
        };
        let versions = read()?;
        self.versions.lock().unwrap().insert(key, (Instant::now(), versions.clone()));
        Ok(versions)
    }

    fn text(&self, url: &str) -> Result<String> {
        let fetched = self.need_access(url)?.get(url, Some("application/json"));
        let content = fetched.and_then(Fetched::content).map_err(|e| e.text)?;
        Ok(crate::utf8::decode(&content).into_owned())
    }

    fn download(&self, url: &str) -> std::result::Result<Download, Error> {
        let access = self.need_access(url).map_err(Error::other)?;
        // Package servers count downloads by this.
        let data = access.get_with(url, &[("FHIR-Package-Download".into(), "tarball".into())]).and_then(Fetched::content);
        let data = data.map_err(|e| if e.text.starts_with(TOO_LONG) { Error { text: format!("It is {TOO_LARGE}. {}", e.text), ..e } } else { e })?;
        Ok(Download { url: url.into(), data })
    }

    /// The latest version of a package, or of those that fit a pattern: what the first server that knows the
    /// package says, or else what is at hand.
    pub fn latest(&self, id: &str, pattern: Option<&str>) -> Result<String> {
        let id = no_alias(id);
        let fits = |v: &str| pattern.is_none_or(|p| version::matches(p, v));
        for server in self.registries() {
            // The second server has these, but not up to date.
            let stale = matches!(id, "hl7.fhir.pubpack" | "hl7.terminology.r5") && server.url == SECONDARY_SERVER;
            if stale {
                continue;
            }
            if let Ok(versions) = self.versions(server, id) {
                return latest(&versions, fits).ok_or_else(|| format!("No version of package {id} fits"));
            }
        }
        if let Some(version) = self.latest_publication(id, pattern) {
            return version;
        }
        // JAVA-BUG(latest-package-by-name): without a network the latest version is the last in the order of names: 9.0.0
        // rather than 10.0.0, and "current" rather than either. Right would be the order of versions.
        let known = self.cached().into_iter().filter(|c| c.id == id && pattern.is_none_or(|p| version::matches(p, &c.version)));
        known.map(|c| c.version.clone()).max().ok_or_else(|| {
            format!("Unable to find the last version for package {id}: no local copy, and no network access")
        })
    }

    fn from_servers(&self, id: &str, version: &str) -> Result<(Download, String)> {
        let mut problem = format!("Unable to resolve package id {id}#{version}");
        let release = version::maj_min(version);
        for pattern in [version.to_string(), format!("{}.x", release.as_deref().unwrap_or("null"))] {
            for server in self.servers_for(id) {
                if pattern == "null.x" {
                    // JAVA-BUG(latest-version-of-a-package): `latest` has no major and minor version, and the missing
                    // one is used as text. Right would be the latest version.
                    match self.versions(server, id) {
                        Ok(_) => return Err(format!("Invalid criteria: {pattern}: (Expected numeric identifier at position 0)")),
                        Err(_) => continue,
                    }
                }
                let found = match needs_list(&pattern) {
                    true => match self.versions(server, id) {
                        Ok(all) => latest(&all, |v| version::matches(&pattern, v)),
                        Err(_) => continue,
                    },
                    false => Some(pattern.clone()),
                };
                let Some(version) = found else { break };
                let url = join(&[&server.url, id, &version]);
                let address = match server.is_npm {
                    false => Ok(url.clone()),
                    true => self.text(&url).and_then(|t| {
                        let n = json::parse_object_as_content(&t)?;
                        let dist = n.get("dist").and_then(|d| d.str_at("tarball"));
                        dist.map(str::to_string).ok_or_else(|| format!("no address for {id}"))
                    }),
                };
                match address.and_then(|a| self.download(&a).map_err(|e| e.text)) {
                    Ok(found) => return Ok((found, version)),
                    // Other servers have the same.
                    Err(e) if e.contains(TOO_LARGE) => return Err(self.refuse(&format!("{id}#{version}"), e)),
                    Err(e) => problem = format!("Unable to find package {id}#{version}: {e}"),
                }
            }
        }
        self.from_publication(id, version).map(|d| (d, version.to_string())).map_err(|_| problem)
    }

    /// Where a guide says that it is published. Only current builds tell.
    fn publication(&self, id: &str) -> Option<String> {
        match id {
            EXTENSIONS_OF_OTHER_VERSIONS => Some("https://fhir.org/packages/hl7.fhir.xver-extensions".to_string()),
            _ => self.builds().and_then(|b| b.guides.iter().find(|(_, i)| i == id).map(|(u, _)| u.clone())),
        }
    }

    /// The version that the pages of a guide call the current one, or the first that fits. `None` if they cannot be
    /// read, and an error if they name none.
    fn latest_publication(&self, id: &str, pattern: Option<&str>) -> Option<Result<String>> {
        let access = self.access.as_ref()?;
        let address = self.publication(id)?;
        // Unlike below, all of the address of the guide is kept, as in Java.
        let list = read_json(access, &access.secure(&join(&[&address, "package-list.json"]))).ok()?;
        if list.str_at("package-id") != Some(id) {
            return None;
        }
        let version = |e: &Node| e.str_at("version").map(str::to_string);
        let found = list.list("list").iter().find(|e| match pattern {
            Some(p) => e.str_at("version").is_some_and(|v| version::matches(p, v)),
            None => e.get("current").and_then(Node::as_bool) == Some(true),
        });
        Some(found.and_then(version).ok_or_else(|| format!("No version of package {id} fits")))
    }

    /// What is at the address of a guide: its package, or else a resource. For addresses that no server of packages
    /// knows, and only for guides that the user names.
    pub fn published_at(&self, url: &str) -> Result<Published> {
        let access = self.access.as_ref().ok_or_else(|| {
            format!("Unable to find a package for {url}. Only with '-online' is it looked for at that address")
        })?;
        if self.pins.is_some() {
            return Err(format!("Unable to find a package for {url}, and a lock can only name packages"));
        }
        let fresh = |url: &str| format!("{url}?nocache={}", milliseconds());
        let read = |url: &str, accept: Option<&str>| access.get(url, accept).and_then(Fetched::content).map_err(|e| e.text);
        if url.ends_with(".tgz") {
            return Package::from_tgz(&read(&fresh(url), None)?).map(Published::Package).map_err(|e| format!("Error reading {url}: {e}"));
        }
        // An answer that is no package does not count.
        if let Some(p) = read(&fresh(&join(&[url, "package.tgz"])), None).ok().and_then(|d| Package::from_tgz(&d).ok()) {
            return Ok(Published::Package(p));
        }
        let mut problems = Vec::new();
        for accept in ["application/json", "application/xml"] {
            match read(&fresh(url), Some(accept)).or_else(|_| read(url, Some(accept))) {
                Ok(content) => {
                    let text = crate::utf8::decode(&content).into_owned();
                    let is_json = json::parse_object_as_content(&text).is_ok();
                    if !is_json && !crate::xml::parse(&content).is_ok() {
                        return Err(format!("Unable to read content from {url}: cannot determine format"));
                    }
                    return Ok(Published::Definition { is_xml: !is_json, text });
                }
                Err(e) => problems.push(format!("Error accessing {url}: {e}")),
            }
        }
        Err(format!("Unable to fetch content from {url} ([{}])", problems.join(", ")))
    }

    /// Where packages were before there were servers for them: with the pages of the guide.
    fn from_publication(&self, id: &str, version: &str) -> Result<Download> {
        let access = self.need_access(id)?;
        let address = self.publication(id).ok_or_else(|| format!("Unable to resolve package id {id}#{version}"))?;
        let base = address.split("/ImplementationGuide/").next().unwrap_or(&address).to_string();
        let get = |url: String| self.download(&access.secure(&url)).map_err(|e| e.text);
        let Ok(list) = read_json(access, &access.secure(&join(&[&base, "package-list.json"]))) else {
            return get(join(&[&base, version, "package.tgz"]));
        };
        if list.str_at("package-id") != Some(id) {
            return Err(format!("Package ids do not match in {base}"));
        }
        let entry = list.list("list").iter().find(|e| e.str_at("version") == Some(version));
        let path = entry.and_then(|e| e.str_at("path")).ok_or_else(|| format!("Unable to find package {id}#{version}"))?;
        get(join(&[path, "package.tgz"]))
    }

    // ---- for libraries

    /// All packages of the servers. The first server that has such a list with the canonical URLs counts most.
    pub fn directory(&self) -> Result<Directory> {
        let mut all = Vec::new();
        let mut problem = "no package server is known".to_string();
        for server in &self.servers {
            let read = self.text(&query(&server.url, "pkgcanonical", "")).and_then(|t| Directory::read(&t));
            match read {
                Ok(d) => all.extend(d.packages().iter().cloned()),
                Err(e) => problem = format!("{}: {e}", server.url),
            }
        }
        if all.is_empty() { Err(problem) } else { Ok(Directory::new(all)) }
    }

    /// The versions of a package on all servers.
    pub fn listed(&self, id: &str) -> Versions {
        let (mut all, mut problem) = (Vec::new(), None);
        for server in self.servers_for(id) {
            let read = || -> std::result::Result<Vec<String>, String> {
                check_id(id)?;
                let fetched = self.need_access(id)?.get(&join(&[&server.url, id]), Some("application/json")).map_err(|e| e.text)?;
                if matches!(fetched.response.status, 400 | 404 | 410) {
                    return Ok(Vec::new());
                }
                let n = json::parse_object_as_content(&crate::utf8::decode(&fetched.content().map_err(|e| e.text)?))?;
                Ok(versions_in(&n))
            };
            match read() {
                Ok(versions) => all.extend(versions),
                Err(e) => problem = Some(format!("{}: {e}", server.url)),
            }
        }
        all.sort();
        all.dedup();
        match (all.is_empty(), problem) {
            (false, _) => Versions::Known(all),
            (true, None) => Versions::Unknown,
            (true, Some(e)) => Versions::NoAnswer(e),
        }
    }

    /// Finds a package with all that it depends on, so many at a time. Which one is there first makes no difference.
    pub fn load_all(&self, name: &str, at_once: usize) -> Result<Arc<Package>> {
        let first = self.load(name)?;
        let mut needs = Needs::default();
        needs.add(&first.info);
        let (needs, changed) = (Mutex::new(needs), Condvar::new());
        loop {
            std::thread::scope(|scope| {
                for _ in 0..at_once {
                    let builder = std::thread::Builder::new().stack_size(16 << 20);
                    builder.spawn_scoped(scope, || self.load_needed(&needs, &changed)).expect("a thread for packages");
                }
            });
            let mut needs = needs.lock().unwrap();
            if let Some(problem) = needs.problem.take() {
                return Err(problem);
            }
            // Such a name is content with a version that is there already, so that all exact ones have to be there before it.
            let Some(name) = needs.open.pop_first() else { return Ok(first) };
            needs.exact.push_back(name);
        }
    }

    fn load_needed(&self, needs: &Mutex<Needs>, changed: &Condvar) {
        let mut now = needs.lock().unwrap();
        while now.problem.is_none() {
            let Some(name) = now.exact.pop_front() else {
                if now.loading == 0 {
                    break;
                }
                now = changed.wait(now).unwrap();
                continue;
            };
            now.loading += 1;
            drop(now);
            let found = std::panic::catch_unwind(AssertUnwindSafe(|| self.load(&name)));
            now = needs.lock().unwrap();
            now.loading -= 1;
            match found.unwrap_or_else(|_| Err(format!("{name} cannot be read"))) {
                Ok(package) => now.add(&package.info),
                Err(problem) => {
                    self.lacking.lock().unwrap().get_or_insert(name);
                    now.problem = Some(problem);
                }
            }
            changed.notify_all();
        }
    }

    // ---- current builds

    fn builds(&self) -> Option<Arc<Builds>> {
        let access = self.access.as_ref().filter(|_| !self.is_closed())?;
        let mut known = self.builds.lock().unwrap();
        if let Some((_, b)) = known.as_ref().filter(|(at, _)| at.elapsed() < LISTS_FRESH) {
            return b.clone();
        }
        let url = join(&[&self.build_server, "ig/qas.json"]);
        let read = || {
            let content = access.get(&format!("{url}?nocache={}", milliseconds()), None).and_then(Fetched::content).ok()?;
            json::parse(&crate::utf8::decode(&content)).ok()
        };
        // Most often it fails because the file is just being replaced.
        let list = read().or_else(|| {
            std::thread::sleep(Duration::from_secs(1));
            read()
        });
        let builds = list.map(|l| Arc::new(self.read_builds(&l)));
        if builds.is_some() || !self.is_shared {
            *known = Some((Instant::now(), builds.clone()));
        }
        builds
    }

    fn read_builds(&self, list: &Node) -> Builds {
        let mut all = Vec::new();
        let mut builds = Builds::default();
        for n in list.as_array().unwrap_or(&[]) {
            let (Some(url), Some(id)) = (n.str_at("url"), n.str_at("package-id")) else { continue };
            builds.guides.push((url.to_string(), id.to_string()));
            let mut repository = n.str_at("repo").unwrap_or_default().split('/');
            if let (true, Some(owner), Some(name)) = (id.contains('.'), repository.next(), repository.next()) {
                all.push((when(n.str_at("date").unwrap_or_default()), id.to_string(), format!("{owner}/{name}")));
            }
        }
        // The latest build of an id counts, and of several at once the first.
        all.sort_by(|a, b| b.0.cmp(&a.0));
        for (_, id, repository) in all {
            builds.addresses.entry(id).or_insert_with(|| join(&[&self.build_server, "ig", &repository]));
        }
        builds
    }

    fn from_builds(&self, id: &str, branch: Option<&str>) -> Result<Download> {
        let builds = self.builds().ok_or("Error connecting to build server - running without build")?;
        let get = |parts: &[&str]| self.download(&join(parts)).map_err(|e| format!("Unable to fetch: {}", e.text));
        let none = || format!("The package '{id}' has no entry on the current build server");
        if let Some(address) = builds.addresses.get(id) {
            return match branch {
                Some(b) => get(&[address, "branches", b, "package.tgz"]),
                None => get(&[address, "package.tgz"]).or_else(|_| get(&[address, "branches", "main", "package.tgz"])),
            };
        }
        let file = format!("{id}.tgz");
        if id.starts_with("hl7.fhir.r6") {
            return get(&[&self.build_server, &file]);
        }
        let general = id.rsplit_once('.').filter(|(_, r)| matches!(*r, "r3" | "r4" | "r4b" | "r5" | "r6"));
        let address = general.and_then(|(id, _)| builds.addresses.get(id)).ok_or_else(none)?;
        get(&[address, &file])
    }

    /// Whether a current build at hand is still the latest. If that cannot be known, it is.
    fn is_current(&self, id: &str, package: &Package, branch: Option<&str>) -> bool {
        let Some(access) = &self.access else { return true };
        let Some(address) = self.builds().and_then(|b| b.addresses.get(id).cloned()) else { return true };
        let base = branch.map_or(address.clone(), |b| join(&[&address, "branches", b]));
        let manifest = read_json(access, &join(&[&base, "package.manifest.json"]));
        manifest.map_or(true, |m| m.str_at("date").is_none_or(|d| Some(d) == package.info.date.as_deref()))
    }

    // ---- what others ask for

    /// Finds a package by `id#version`, or the latest by `id`, and downloads it if necessary.
    pub fn load(&self, reference: &str) -> Result<Arc<Package>> {
        let name = no_alias(reference);
        let Some(pins) = &self.pins else { return self.resolve(name) };
        let known = pins.lock.lock().unwrap().get(name).map(|(vid, _)| vid.to_string());
        if let Some(vid) = known {
            return self.open_locked(&vid);
        }
        if !pins.grows {
            return Err(format!("{name} is not in the lock"));
        }
        let package = self.resolve(name)?;
        let vid = format!("{}#{}", split(name).0, package.info.version);
        if vid != name {
            pins.lock.lock().unwrap().names.insert(name.into(), vid);
        }
        Ok(package)
    }

    /// The same for a guide that is named by a URL and for what it needs: Java then looks also for an exact version in
    /// the list of the server.
    pub fn load_listed(&self, reference: &str) -> Result<Arc<Package>> {
        match split(no_alias(reference)) {
            (id, Some(v)) if self.pins.is_none() && version::is_semver_with_wildcards(v) => {
                let found = self.latest(id, Some(v))?;
                self.load(&format!("{id}#{found}"))
            }
            _ => self.load(reference),
        }
    }

    /// Finds a package as Java does.
    fn resolve(&self, reference: &str) -> Result<Arc<Package>> {
        let (id, version) = split(reference);
        let version = match version {
            Some(v) => Some(v.to_string()),
            // Without an answer, whatever there is will do.
            None => self.latest(id, None).ok(),
        };
        let branch = version.as_deref().and_then(|v| v.strip_prefix("current$"));
        if let Some(cached) = self.find(id, version.as_deref()) {
            let package = self.open(&cached)?;
            let rolls = matches!(version.as_deref(), Some("current" | "dev")) || branch.is_some();
            if !rolls || cached.version == "dev" || self.is_current(id, &package, branch) {
                return Ok(package);
            }
        }
        self.need_access(reference)?;
        let version = version.as_deref().ok_or_else(|| format!("Unable to find package {id}"))?;
        match version {
            "current" | "dev" => self.install(id, "current", self.from_builds(id, None)?),
            v if branch.is_some() => {
                check_version(v, id)?;
                self.install(id, v, self.from_builds(id, branch)?)
            }
            v => {
                check_id(id)?;
                let (data, found) = self.from_servers(id, v)?;
                self.install(id, &found, data)
            }
        }
    }

    /// Whether there is such a package, here or on a server.
    pub fn exists(&self, id: &str, version: Option<&str>) -> bool {
        let id = no_alias(id);
        let fits = |v: &str| version.is_none_or(|w| w == v);
        self.cached().iter().any(|c| c.id == id && fits(&c.version))
            || self.registries().iter().any(|s| self.versions(s, id).is_ok_and(|all| all.iter().any(|v| fits(v))))
    }

    /// The id of a package at hand with this canonical URL.
    pub fn cached_id_of(&self, canonical: &str) -> Option<String> {
        let cached = self.cached();
        let threads = std::thread::available_parallelism().map_or(1, |n| n.get().min(READERS));
        // The first one counts, so later ones are only read if it is not among these.
        let first = cached.chunks(4 * READERS).find_map(|some| {
            read_names(some, threads);
            some.iter().find(|c| c.canonical() == Some(canonical))
        });
        let found = first.and_then(|c| Some(c.names()?.0.clone()));
        found.inspect(|id| self.pin_url(id, canonical)).or_else(|| {
            let lock = self.pins.as_ref()?.lock.lock().unwrap();
            lock.urls.iter().find(|(_, u)| *u == canonical).map(|(id, _)| id.clone())
        })
    }

    /// The first package that a search on the servers finds.
    fn search(&self, parameter: &str, value: &str, fits: impl Fn(&Node) -> bool) -> Option<Node> {
        self.registries().iter().find_map(|server| {
            let list = json::parse(&self.text(&query(&server.url, parameter, value)).ok()?).ok()?;
            let mut found: Vec<&Node> = list.as_array()?.iter().filter(|n| fits(n)).collect();
            // Java takes the oldest if all have a date, or the first by name.
            let dated = list.as_array()?.iter().all(|n| n.str_at("date").is_some());
            found.sort_by_key(|n| (if dated { n.str_at("date") } else { name_of(n) }).unwrap_or_default().to_string());
            found.first().map(|n| (*n).clone())
        })
    }

    /// The id of the package with a canonical URL.
    pub fn id_of(&self, canonical: &str) -> Option<String> {
        let same = |n: &Node| n.str_at("canonical") == Some(canonical);
        let found = self.cached_id_of(canonical)
            .or_else(|| self.search("pkgcanonical", canonical, same).as_ref().and_then(name_of).map(str::to_string))
            .or_else(|| {
                let builds = self.builds()?;
                let below = format!("{canonical}/ImplementationGuide/");
                let exact = builds.guides.iter().find(|(u, _)| u == canonical);
                exact.or_else(|| builds.guides.iter().find(|(u, _)| u.starts_with(&below))).map(|(_, id)| id.clone())
            });
        found.inspect(|id| self.pin_url(id, canonical))
    }

    /// The canonical URL of a package.
    pub fn url_of(&self, id: &str) -> Option<String> {
        let id = no_alias(id);
        if let Some(c) = self.find(id, None).filter(|c| c.names().is_some()) {
            return c.canonical().inspect(|url| self.pin_url(id, url)).map(str::to_string);
        }
        if let Some(url) = self.pins.as_ref().and_then(|p| p.lock.lock().unwrap().urls.get(id).cloned()) {
            return Some(url);
        }
        let found = self.search("name", id, |n| name_of(n) == Some(id));
        let found = found.and_then(|n| n.str_at("canonical").map(str::to_string)).or_else(|| {
            self.builds()?.guides.iter().find(|(_, i)| i == id).map(|(u, _)| u.clone())
        });
        found.inspect(|url| self.pin_url(id, url))
    }
}

/// The versions in what a server says about a package.
fn versions_in(n: &Node) -> Vec<String> {
    let versions = n.get("versions").and_then(Node::as_object).map_or(&[][..], |o| &o.props);
    let own = |p: &json::Property| ["Version", "version"].iter().find_map(|v| p.value.str_at(v).map(str::to_string));
    versions.iter().filter_map(own).collect()
}

/// The latest release of these versions, or the latest of all if there is no release.
pub fn newest(versions: &[String]) -> Option<String> {
    latest(versions, |v| !v.contains('-')).or_else(|| latest(versions, |_| true))
}

/// The address of a search on a server.
fn query(server: &str, parameter: &str, value: &str) -> String {
    format!("{}{parameter}={value}", join(&[server, "catalog?"]))
}

impl advisor::Packages for Packages {
    fn id_of(&self, url: &str, expected: Option<&str>) -> validator::Result<Option<String>> {
        let at_hand = |id: &&str| self.find(id, None).is_some_and(|c| c.canonical() == Some(url));
        Ok(expected.filter(at_hand).map(str::to_string).or_else(|| self.id_of(url)))
    }

    fn url_of(&self, id: &str) -> validator::Result<Option<String>> {
        let found = self.url_of(id);
        if found.is_none() {
            // Java does not escape the id in its request.
            let server = self.servers.first().map_or(PRIMARY_SERVER, |s| &s.url);
            super::url::check(&query(server, "name", id)).map_err(validator::Failure::Exception)?;
        }
        if found.is_none() && self.builds().is_none() {
            // JAVA-BUG(list-of-builds-that-is-missing): that the list of builds could not be fetched is not expected.
            // Right would be to say that the package could not be looked for.
            let text = "Cannot invoke \"org.hl7.fhir.utilities.json.model.JsonArray.asJsonObjects()\" because \"this.ciBuildInfo\" is null";
            return Err(validator::Failure::Exception(text.into()));
        }
        Ok(found)
    }

    fn package(&self, id: &str, version: &str) -> validator::Result<Option<PackageInfo>> {
        let found = self.load(&format!("{id}#{version}"));
        found.map(|p| Some(p.info.clone())).map_err(validator::Failure::Exception)
    }

    fn latest_release(&self, id: &str) -> Option<String> {
        let main = self.servers.iter().find(|s| s.url == PRIMARY_SERVER);
        let known = main.and_then(|s| self.versions(s, id).ok()).unwrap_or_default();
        let released = latest(&known, |v| !v.contains('-'));
        released.or_else(|| self.latest(id, None).ok())
    }

    fn core(&self, version: &str) -> validator::Result<Arc<Context>> {
        // Java looks for a package without a name.
        let unknown = "Cannot invoke \"String.contains(java.lang.CharSequence)\" because \"statedId\" is null";
        // Java asks for the latest build.
        let name = match version::core_package(version).ok_or(validator::Failure::Exception(unknown.into()))? {
            r6 if r6.starts_with("hl7.fhir.r6.core#") => "hl7.fhir.r6.core",
            published => published,
        };
        if let Some(known) = self.cores.lock().unwrap().get(name) {
            return Ok(known.clone());
        }
        // Java asks for the package without naming a version.
        let id = name.split('#').next().unwrap_or(name);
        let missing = |_| validator::Failure::Exception(format!("Unable to resolve package id {id}#null"));
        let context = Arc::new(Context::new(self.load(name).map_err(missing)?));
        self.cores.lock().unwrap().insert(name, context.clone());
        Ok(context)
    }
}

fn name_of(n: &Node) -> Option<&str> {
    n.str_at("Name").or_else(|| n.str_at("name"))
}

/// Reads the manifest alone, which is near the start of a file.
fn manifest(path: &Path) -> Option<PackageInfo> {
    let data = if path.is_dir() {
        std::fs::read(path.join("package/package.json")).ok()?
    } else {
        let file = std::io::BufReader::new(std::fs::File::open(path).ok()?);
        let mut archive = Archive::new(flate2::read::GzDecoder::new(file));
        loop {
            let entry = archive.next_entry().ok()??;
            if entry.name.trim_start_matches("./") == "package/package.json" {
                break archive.read().ok()?;
            }
        }
    };
    PackageInfo::read(&data).ok()
}

/// Seconds for a date like `Mon, 21 Dec, 2026 10:00:00 +0000`, to compare builds.
fn when(date: &str) -> i64 {
    const MONTHS: &str = "JanFebMarAprMayJunJulAugSepOctNovDec";
    let words: Vec<&str> = date.split([' ', ',']).filter(|w| !w.is_empty()).collect();
    let read = || {
        let [_, day, month, year, time, zone] = words[..] else { return None };
        let number = |s: &str| s.parse::<i64>().ok();
        let month = MONTHS.find(month)? as i64 / 3 + 1;
        let (y, m, d) = (number(year)?, month, number(day)?);
        // Days since a fixed day, with the year beginning in March.
        let (y, m) = if m > 2 { (y, m - 3) } else { (y - 1, m + 9) };
        let days = y * 365 + y / 4 - y / 100 + y / 400 + (m * 153 + 2) / 5 + d;
        let mut hms = time.split(':').map(number);
        let seconds = hms.next()?? * 3600 + hms.next()?? * 60 + hms.next()??;
        let offset = number(zone)?;
        Some(days * 86400 + seconds - (offset / 100 * 3600 + offset % 100 * 60))
    };
    read().unwrap_or(0)
}

/// The names of the resources that guides define, from HL7's registry, or `None` if it cannot be read.
pub fn additional_resources(access: &Access) -> Option<Vec<String>> {
    resources_in_list(&read_json(access, "https://fhir.github.io/ig-registry/additional-resources.json").ok()?)
}

/// The names in such a list, or `None` if it is something else.
pub fn resources_in_list(list: &Node) -> Option<Vec<String>> {
    let codes = list.list("concept").iter().filter_map(|c| c.str_at("code").map(str::to_string));
    matches!(list.kind, Kind::Object(_)).then(|| codes.collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_list_of_additional_resources() {
        let read = |text: &str| resources_in_list(&json::parse(text).unwrap());
        assert_eq!(read(r#"{"concept":[{"code":"ViewDefinition"},{"display":"x"}]}"#), Some(vec!["ViewDefinition".into()]));
        assert_eq!(read("{}"), Some(vec![]));
        assert_eq!(read("[]"), None);
    }

    #[test]
    fn refuses_names_that_lead_elsewhere() {
        for id in ["a.b", "hl7.fhir.us.core", "@scope/name", "x"] {
            assert!(check_id(id).is_ok(), "{id}");
        }
        for id in ["../a", "a/b", "a..b", "", ".a", "@a/../b", "a b", "a\\b"] {
            assert!(check_id(id).is_err(), "{id}");
        }
        for v in ["1.0.0", "1.0.0-ballot", "current", "current$main", "dev"] {
            assert!(check_version(v, "a.b").is_ok(), "{v}");
        }
        for v in ["", "current$../x", "../1.0.0", "file:x", "current$"] {
            assert!(check_version(v, "a.b").is_err(), "{v}");
        }
    }

    #[test]
    fn finds_the_latest_version() {
        let all = ["1.0.0", "1.10.0", "1.2.0", "2.0.0-ballot", "junk"].map(str::to_string);
        assert_eq!(latest(&all, |_| true).as_deref(), Some("2.0.0-ballot"));
        assert_eq!(latest(&all, |v| version::matches("1.x.x", v)).as_deref(), Some("1.10.0"));
        let all = ["2.0.0-ballot", "2.0.0"].map(str::to_string);
        assert_eq!(latest(&all, |_| true).as_deref(), Some("2.0.0"));
    }

    #[test]
    fn takes_the_last_name_in_a_folder_for_the_latest() {
        let folder = std::env::temp_dir().join(format!("fhir-validator-packages-{}", std::process::id()));
        for v in ["9.0.0", "10.0.0"] {
            std::fs::create_dir_all(folder.join(format!("a.b#{v}"))).unwrap();
        }
        let packages = Packages::new(&folder, None).unwrap();
        assert_eq!(packages.latest("a.b", None).as_deref(), Ok("9.0.0"));
        assert_eq!(packages.latest("a.b", Some("10.0.x")).as_deref(), Ok("10.0.0"));
        std::fs::create_dir_all(folder.join("a.b#current")).unwrap();
        let packages = Packages::new(&folder, None).unwrap();
        assert_eq!(packages.latest("a.b", None).as_deref(), Ok("current"));
        std::fs::remove_dir_all(&folder).unwrap();
    }

    #[test]
    fn compares_dates_of_builds() {
        assert!(when("Mon, 21 Dec, 2026 10:00:00 +0000") > when("Mon, 21 Dec, 2026 10:00:00 +0100"));
        assert!(when("Fri, 01 Jan, 2027 00:00:00 +0000") > when("Thu, 31 Dec, 2026 23:59:59 +0000"));
        assert_eq!(when("junk"), 0);
    }
}
