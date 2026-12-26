//! Asks again what the names in a lock stand for, and what is new for its guides.
//!
//! Own texts: Java has no library of packages, and renews nothing while it runs.

use super::directory::Directory;
use super::{is_basic, is_release, Always, Choice, Library, Room, Worlds};
use crate::online::access::Access;
use crate::online::packages::{newest, split, Packages, Versions};
use crate::package::{Lock, Sizes, Store};
use crate::version;
use std::cmp::Ordering;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

/// What came of it.
pub struct Refreshed {
    pub lock: Lock,
    pub directory: Directory,
    /// What is different, and what could not be asked for, for people.
    pub notes: Vec<String>,
}

/// How to do it.
pub struct Refresh {
    pub access: Access,
    pub store: Store,
    /// Bytes of a package without compression.
    pub unpacked: Sizes,
    /// What every context has, to test whether packages can be used.
    pub always: Always,
}

/// Whether a name can stand for another package later: everything but an exact version.
pub(super) fn moves(name: &str) -> bool {
    split(name).1.is_none_or(|v| !version::is_semver(v))
}

fn is_newer(a: &str, b: &str) -> bool {
    version::compare_resource_versions(Some(a), Some(b)) == Ordering::Greater
}

impl Refresh {
    /// Goes on from this lock. Packages that are in it stay in it, for those who name them. An error means that nothing could be
    /// asked for, or that content of some version of FHIR could not be validated any more.
    pub fn run(&self, old: &Lock) -> Result<Refreshed, String> {
        let online = || Packages::online(self.access.clone()).with_limit(self.unpacked);
        let directory = online().directory()?;
        let mut notes = Vec::new();
        let mut library = Arc::new(Library::new(old.clone(), self.store.clone(), Some(self.access.clone())));
        let needed: BTreeSet<String> = library.catalog()?.packages.iter().flat_map(|(_, i)| i.dependencies.iter().cloned()).collect();

        // What never changes. Everything else is asked for.
        let mut lock = old.clone();
        lock.names.retain(|name, _| !moves(name));
        let kept: BTreeSet<String> = lock.names.values().cloned().collect();
        lock.packages.retain(|vid, _| !moves(vid) || kept.contains(vid));
        let names = old.names.iter().map(|(n, v)| (n, v)).chain(old.packages.keys().map(|v| (v, v)));
        for (name, vid) in names.filter(|(n, _)| moves(n)) {
            let was_fetched = old.packages.get(vid).is_some_and(|p| p.fetched);
            // Names that content brought are asked for when it comes again.
            if was_fetched && !needed.contains(name) && split(name).1.is_none() {
                continue;
            }
            let asked = online().recording(lock.clone(), self.store.clone());
            let found = asked.load_all(name, 1).and_then(|_| asked.lock().ok_or("no lock".into()));
            match found {
                Ok(mut new) => {
                    self.mark(&lock, &mut new, was_fetched);
                    let (now, _) = new.get(name).ok_or_else(|| format!("{name} was found, and is not in the lock"))?;
                    if now != vid {
                        notes.push(format!("{name} is {now} now, and was {vid}"));
                    } else if new.packages.get(vid).map(|p| &p.digest) != old.packages.get(vid).map(|p| &p.digest) {
                        notes.push(format!("{name} has other content"));
                    }
                    lock = new;
                }
                Err(e) => {
                    notes.push(format!("{name} could not be asked for, and stays {vid}: {e}"));
                    lock.packages.extend(old.packages.get(vid).map(|p| (vid.clone(), p.clone())));
                    if name != vid {
                        lock.names.insert(name.clone(), vid.clone());
                    }
                }
            }
        }
        library = Arc::new(library.with(lock.clone(), Some(self.access.clone()))?);
        self.test_bases(&library)?;

        // New releases of the guides that were there from the beginning.
        let mut latest: BTreeMap<&str, &str> = BTreeMap::new();
        for (vid, _) in old.packages().filter(|(vid, p)| !p.fetched && !is_basic(vid) && !moves(vid)) {
            let (id, version) = (split(vid).0, split(vid).1.unwrap_or_default());
            let rank = |v: &str| is_release(&format!("{id}#{v}"));
            let best = latest.entry(id).or_insert(version);
            if (rank(version), is_newer(version, best)) > (rank(best), false) {
                *best = version;
            }
        }
        for (id, known) in latest {
            // The list has the last version of each, whatever it is.
            if directory.get(id).is_none_or(|p| lock.packages.contains_key(&format!("{id}#{}", p.version))) {
                continue;
            }
            let version = match online().listed(id) {
                Versions::Known(all) => newest(&all),
                Versions::Unknown => None,
                Versions::NoAnswer(e) => {
                    notes.push(format!("{id} could not be asked for, and stays {known}: {e}"));
                    None
                }
            };
            let is_better = |v: &String| is_newer(v, known) && (!v.contains('-') || known.contains('-'));
            let Some(vid) = version.filter(is_better).map(|v| format!("{id}#{v}")) else { continue };
            let asked = {
                let asked = online().recording(lock.clone(), self.store.clone());
                // The packages are dropped before they are tried, which opens them again.
                asked.load_all(&vid, 1).map(drop).and_then(|_| asked.lock().ok_or("no lock".into()))
            };
            let added = asked.and_then(|mut new| {
                self.mark(&lock, &mut new, false);
                // What visitors had fetched already belongs to everybody from now on.
                new.packages.entry(vid.clone()).and_modify(|p| p.fetched = false);
                let new = Arc::new(library.with(new, Some(self.access.clone()))?);
                self.test(&new, &vid)?;
                Ok(new)
            });
            match added {
                Ok(new) => {
                    notes.push(format!("{vid} is new, after {id}#{known}"));
                    lock = new.lock().clone();
                    library = new;
                }
                Err(e) => notes.push(format!("{vid} is new, but cannot be used: {e}")),
            }
        }
        Ok(Refreshed { lock, directory, notes })
    }

    /// Whether packages that are new in a lock came for the content of somebody.
    fn mark(&self, before: &Lock, after: &mut Lock, is_fetched: bool) {
        after.packages.iter_mut().filter(|(vid, _)| !before.packages.contains_key(*vid)).for_each(|(_, p)| p.fetched = is_fetched);
    }

    /// Loads what content without a guide gets, for each version of FHIR.
    fn test_bases(&self, library: &Arc<Library>) -> Result<(), String> {
        let all = ["3.0.2", "4.0.1", "4.3.0", "5.0.0", "6.0.0-snapshot1"];
        all.into_iter().filter(|v| library.has_version(v)).try_for_each(|v| self.load(library, v, &[]))
    }

    /// Loads a guide with all that it depends on.
    fn test(&self, library: &Arc<Library>, vid: &str) -> Result<(), String> {
        let fhir: BTreeSet<&str> = library.package(vid)?.info.fhir_versions.iter().filter_map(|v| super::full_version(&version::maj_min(v)?)).collect();
        fhir.into_iter().filter(|v| library.has_version(v)).try_for_each(|v| self.load(library, v, &[vid.to_string()]))
    }

    /// Nothing stays of it: this runs beside a server.
    fn load(&self, library: &Arc<Library>, fhir: &str, guides: &[String]) -> Result<(), String> {
        let worlds = Worlds::new(library.clone(), self.always.clone(), Room::new(usize::MAX, None));
        let choice = Choice { fhir: fhir.into(), guides: guides.to_vec(), ..Choice::default() };
        let place = worlds.room.enter(0, Arc::default())?;
        let result = worlds.get(&choice, &place).map(drop);
        drop((place, worlds));
        crate::memory::give_back();
        result
    }
}
