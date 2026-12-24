//! A library of packages: any number of guides in any number of versions, of which each piece of content gets the ones
//! that it needs, and no others.
//!
//! A [`Lock`] says what is in the library, and a [`Store`] has the content. A guide that has nothing to do with some
//! content cannot change its results, because it is not there when that is validated. See `docs/PACKAGES.md`.

pub mod claims;
mod index;
mod room;
mod worlds;

pub use claims::Claims;
pub use room::{Place, Room, Use, NO_ROOM};
pub use worlds::{add_definition, add_named_definition, check_resource, Always, World, Worlds, MAP};

use crate::online::access::Access;
use crate::online::packages::{split, Packages};
use crate::package::{Lock, Package, Store};
use crate::version::{self, compare_resource_versions};
use index::Index;
use std::cmp::Ordering;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::{Arc, Mutex, OnceLock, Weak};

/// More guides than this for one piece of content are refused: each costs time and memory.
pub const MOST_GUIDES: usize = 32;
/// What an error says if a guide is asked for that is not there, before the guide's name.
pub const NO_GUIDE: &str = "The library has no guide ";
/// Threads that read packages which have no index yet.
const READERS: usize = 4;

type Slot = Arc<Mutex<Weak<Package>>>;

pub struct Library {
    lock: Lock,
    store: Store,
    /// Finds the content of a package in the store, or downloads it.
    source: Packages,
    /// Packages that something uses at the moment.
    open: Mutex<HashMap<String, Slot>>,
    /// What packages took that were open before, roughly.
    sizes: Mutex<HashMap<String, usize>>,
    catalog: OnceLock<Result<Catalog, String>>,
}

/// What all packages define.
struct Catalog {
    /// By `id#version`, in that order.
    packages: Vec<(String, Index)>,
    /// Definitions as package and place in its index, in the order of their URLs.
    by_url: Vec<(u32, u32)>,
}

/// What decides which packages are used.
#[derive(Debug, Clone, Default)]
pub struct Wanted {
    /// The version of FHIR, if it is stated, such as `4.0.1`.
    pub fhir: Option<String>,
    /// Guides that are asked for: `id`, `id#version`, or the canonical URL of a guide.
    pub guides: Vec<String>,
    /// Guides, as `id#version`, that are used whatever is asked for, if they are for the version of FHIR.
    pub always: Vec<String>,
    /// Canonical URLs of profiles, perhaps with a version, in the order in which they matter for the version of FHIR.
    pub profiles: Vec<String>,
    pub extensions: BTreeSet<String>,
    /// A version of FHIR that content names in passing. It takes the place of the default.
    pub likely: Option<String>,
}

/// Which packages are used, and what the library does not have.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Choice {
    /// The full version of FHIR, such as `4.0.1`.
    pub fhir: String,
    /// `id#version` of the guides, sorted. What they depend on is not listed.
    pub guides: Vec<String>,
    pub missing: Vec<String>,
}

/// A package that defines what is looked for.
#[derive(Clone, Copy)]
struct Candidate<'a> {
    vid: &'a str,
    /// The URL belongs to the package's own guide, and is not a copy.
    is_own: bool,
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

/// Whether a version is the one that a reference means. `1.2` and `1.x` leave parts of it open; `1.2.0` is exact, though
/// Java would then also take another `1.2` if that is all it has.
fn fits(wanted: &str, version: &str) -> bool {
    let is_short = wanted.matches('.').count() == 1 && version::maj_min(wanted).is_some();
    version == wanted
        || (is_short && version::maj_min(wanted) == version::maj_min(version))
        || version::matches(wanted, version)
}

/// What Java loads by itself, in one version or another. It is never chosen as a guide.
fn is_basic(vid: &str) -> bool {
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
        Library { lock, store, source, open: Mutex::default(), sizes: Mutex::default(), catalog: OnceLock::new() }
    }

    pub fn lock(&self) -> &Lock {
        &self.lock
    }

    /// A package by any name that the lock has. While something uses it, everyone gets the same one.
    pub fn package(&self, name: &str) -> Result<Arc<Package>, String> {
        let (vid, _) = self.lock.get(name).ok_or_else(|| format!("{name} is not in the lock"))?;
        let slot = self.open.lock().unwrap().entry(vid.to_string()).or_default().clone();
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
        self.sizes.lock().unwrap_or_else(|e| e.into_inner()).insert(package.info.vid(), package.size());
    }

    /// About how much more memory it takes to have these packages with all that they depend on.
    fn expected_size(&self, names: &[String]) -> usize {
        let vids = names.iter().filter_map(|n| Some(self.lock.get(n)?.0.to_string())).collect();
        let Ok(all) = self.closure(&vids) else { return 0 };
        let size = |vid: &String| {
            let slot = self.open.lock().unwrap_or_else(|e| e.into_inner()).get(vid).cloned();
            // Who reads it at the moment expects it already.
            if slot.is_some_and(|s| s.try_lock().map_or(true, |p| p.strong_count() > 0)) {
                return 0;
            }
            let from_file = || self.lock.get(vid).and_then(|(_, p)| self.store.expected_size(&p.digest)).unwrap_or(0);
            *self.sizes.lock().unwrap_or_else(|e| e.into_inner()).entry(vid.clone()).or_insert_with(from_file)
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
            let all = self.for_all(|vid, digest| self.index(vid, digest).map(|i| (vid.to_string(), i)))?;
            Ok(Catalog::new(all))
        };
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
        let kind = format!("index-{}", index::FORMAT);
        if let Some(index) = self.store.derived(&kind, digest).and_then(|t| Index::read(&t)) {
            // The index stands for a package that is there.
            if self.store.has(digest) {
                return Ok(index);
            }
        }
        // Not through `package`: there may be hundreds, and nobody uses them yet.
        let index = match self.source.read_locked(vid) {
            Ok(package) => Index::of(&package),
            // One that is no package has nothing. If somebody asks for it, they learn why.
            Err(_) => self.source.content(vid).map(|_| Index::default())?,
        };
        self.store.keep_derived(&kind, digest, &index.write());
        Ok(index)
    }

    /// The same library with more in it. What was open or known is read again.
    pub fn extended(&self, lock: Lock, access: Option<Access>) -> Library {
        Library::new(lock, self.store.clone(), access)
    }

    /// `id#version` of the guide that a name stands for, preferably one for this version of FHIR.
    pub fn find_guide(&self, name: &str, fhir: &str) -> Result<String, String> {
        self.guide(name, fhir, false)
    }

    // ---- choosing

    /// Chooses packages. `default` is the version of FHIR if nothing else decides, and `has` tells whether the packages
    /// that are always there have a definition, for a version of FHIR.
    pub fn choose(
        &self,
        wanted: &Wanted,
        default: &str,
        has: &dyn Fn(&str, &str) -> Result<bool, String>,
    ) -> Result<Choice, String> {
        let default = wanted.likely.as_deref().unwrap_or(default);
        let mut guides = BTreeSet::new();
        let mut fhir = wanted.fhir.clone();
        for g in &wanted.guides {
            let vid = self.guide(g, fhir.as_deref().unwrap_or(default), fhir.is_some())?;
            if fhir.is_none() {
                fhir = self.release_of(&vid, default)?;
            }
            guides.insert(vid);
        }
        if fhir.is_none() {
            fhir = self.release_by_profiles(&wanted.profiles, default, has)?;
        }
        let fhir = fhir.unwrap_or_else(|| default.into());
        let release = version::maj_min(&fhir).unwrap_or_default();
        for vid in &wanted.always {
            if fhir == default || self.catalog()?.get(vid).is_some_and(|i| i.fhir.contains(&release)) {
                guides.insert(vid.clone());
            }
        }
        let mut missing = Vec::new();
        for url in &wanted.profiles {
            if self.is_covered(url, &fhir, &guides, has)? {
                continue;
            }
            match self.find(url, &fhir)? {
                Some(c) => drop(guides.insert(c.vid.to_string())),
                None => missing.push(url.clone()),
            }
        }
        self.add_extensions(&wanted.extensions, &fhir, &mut guides, &mut missing, has)?;
        if guides.len() > MOST_GUIDES {
            return Err(format!("This needs {} guides, and at most {MOST_GUIDES} are used at once", guides.len()));
        }
        missing.sort();
        missing.dedup();
        Ok(Choice { fhir, guides: guides.into_iter().collect(), missing })
    }

    /// Adds the packages of extensions, but no second version of a guide that is used already.
    fn add_extensions(
        &self,
        extensions: &BTreeSet<String>,
        fhir: &str,
        guides: &mut BTreeSet<String>,
        missing: &mut Vec<String>,
        has: &dyn Fn(&str, &str) -> Result<bool, String>,
    ) -> Result<(), String> {
        let mut open = Vec::new();
        for url in extensions {
            if !self.is_covered(url, fhir, guides, has)? {
                open.push(url);
            }
        }
        if open.is_empty() {
            return Ok(());
        }
        let used: BTreeSet<String> = self.closure(guides)?.iter().map(|v| split(v).0.to_string()).collect();
        // By guide, so that the order of the extensions does not matter.
        let mut added: BTreeMap<String, Candidate> = BTreeMap::new();
        for url in &open {
            let Some(c) = self.find(url, fhir)? else { continue };
            let id = split(c.vid).0.to_string();
            if !used.contains(&id) && added.get(&id).is_none_or(|a| a.compare(&c).is_lt()) {
                added.insert(id, c);
            }
        }
        guides.extend(added.values().map(|c| c.vid.to_string()));
        for url in open {
            if !self.is_covered(url, fhir, guides, has)? {
                missing.push(url.clone());
            }
        }
        Ok(())
    }

    /// Whether these guides, what they depend on, or what is always there define something.
    fn is_covered(
        &self,
        url: &str,
        fhir: &str,
        guides: &BTreeSet<String>,
        has: &dyn Fn(&str, &str) -> Result<bool, String>,
    ) -> Result<bool, String> {
        if has(fhir, url)? {
            return Ok(true);
        }
        if guides.is_empty() {
            return Ok(false);
        }
        let used = self.closure(guides)?;
        Ok(self.catalog()?.candidates(url).any(|(vid, ..)| used.contains(vid)))
    }

    /// Guides with everything that they depend on, as far as it is in the library.
    fn closure(&self, guides: &BTreeSet<String>) -> Result<BTreeSet<String>, String> {
        let catalog = self.catalog()?;
        let mut all = guides.clone();
        let mut next: Vec<String> = guides.iter().cloned().collect();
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
    fn find(&self, reference: &str, fhir: &str) -> Result<Option<Candidate<'_>>, String> {
        let catalog = self.catalog()?;
        let release = version::maj_min(fhir).unwrap_or_default();
        Ok(best(catalog.candidates(reference).filter(|(_, i, _)| i.fhir.contains(&release)).map(|(vid, _, is_own)| Candidate { vid, is_own })))
    }

    /// The guide that is asked for by name.
    fn guide(&self, name: &str, fhir: &str, is_fixed: bool) -> Result<String, String> {
        let catalog = self.catalog()?;
        let absent = || format!("{NO_GUIDE}{name}");
        if let Some((vid, _)) = self.lock.get(name) {
            return Ok(vid.to_string());
        }
        let release = version::maj_min(fhir).unwrap_or_default();
        let (wanted, version) = split(name);
        let (url, version) = wanted.split_once('|').map_or((wanted, version), |(u, v)| (u, Some(v)));
        let is_url = url.starts_with("http://") || url.starts_with("https://");
        let search = |fixed: bool| {
            let all = catalog.packages.iter().filter(|(vid, i)| {
                let (id, own) = split(vid);
                (if is_url { i.canonical.as_deref() == Some(url) } else { id == url })
                    && version.is_none_or(|w| own.is_some_and(|v| fits(w, v)))
                    && (!fixed || i.fhir.contains(&release))
            });
            best(all.map(|(vid, _)| Candidate { vid, is_own: true })).map(|c| c.vid.to_string())
        };
        // One for the version of FHIR that would be used is better, but another one can still decide it.
        search(true).or_else(|| if is_fixed { None } else { search(false) }).ok_or_else(absent)
    }

    /// The full version of FHIR that a guide is for, unless it can be used with the default.
    fn release_of(&self, vid: &str, default: &str) -> Result<Option<String>, String> {
        let index = self.catalog()?.get(vid);
        let release = version::maj_min(default).unwrap_or_default();
        let own = index.filter(|i| !i.fhir.contains(&release)).and_then(|i| i.fhir.iter().find_map(|v| full_version(v)));
        Ok(Some(own.unwrap_or(default).to_string()))
    }

    /// If the library has none of the profiles for the default version, the first one that it has for another decides.
    fn release_by_profiles(
        &self,
        profiles: &[String],
        default: &str,
        has: &dyn Fn(&str, &str) -> Result<bool, String>,
    ) -> Result<Option<String>, String> {
        let mut other = None;
        for url in profiles {
            if has(default, url)? || self.find(url, default)?.is_some() {
                return Ok(None);
            }
            if other.is_none() {
                let all = self.catalog()?.candidates(url).map(|(vid, _, is_own)| Candidate { vid, is_own });
                other = best(all).map(|c| c.vid);
            }
        }
        other.map_or(Ok(None), |vid| self.release_of(vid, default))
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
    fn new(mut packages: Vec<(String, Index)>) -> Catalog {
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

    fn get(&self, vid: &str) -> Option<&Index> {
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
            fits.then_some((vid.as_str(), index, own))
        })
    }
}

#[cfg(test)]
mod tests;
