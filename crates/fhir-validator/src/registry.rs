//! Resolves canonical references among everything that has been loaded, with the precedence rules
//! of Java's `CanonicalResourceManager`.
//!
//! One `Index` holds one resource type. Entries are never parsed here, so choosing between
//! resources stays cheap however many packages are loaded.

use crate::package::{Entry, PackageInfo};
use crate::version;
use std::cmp::Ordering;
use std::collections::HashMap;
use std::sync::Arc;

/// Terminology packages carry unusable stubs for these systems.
const IGNORED_THO_URLS: [&str; 3] = [
    "http://snomed.info/sct",
    "http://dicom.nema.org/resources/ontology/DCM",
    "http://nucc.org/provider-taxonomy",
];

pub(crate) fn is_unusable_stub(package: &PackageInfo, url: &str) -> bool {
    package.id.starts_with("hl7.terminology") && IGNORED_THO_URLS.contains(&url)
}

/// A registered resource. `T` is whatever is needed to load it.
#[derive(Debug, Clone)]
pub struct Item<T> {
    pub url: Option<String>,
    pub version: Option<String>,
    pub id: Option<String>,
    /// CodeSystem.content
    pub content: Option<String>,
    pub supplements: Option<String>,
    /// StructureDefinition.derivation
    pub derivation: Option<String>,
    /// Whether this may become the master definition for its URL, if its package is a master.
    pub can_be_master: bool,
    pub master: bool,
    pub package: Option<Arc<PackageInfo>>,
    pub source: T,
    /// The sources of those that it stands in the place of, in the order in which they were added.
    pub replaced: Vec<T>,
    order: usize,
    /// False once terminology has replaced this core resource.
    live: bool,
}

impl<T> Item<T> {
    pub fn new(source: T) -> Item<T> {
        Item {
            url: None,
            version: None,
            id: None,
            content: None,
            supplements: None,
            derivation: None,
            can_be_master: false,
            master: false,
            package: None,
            source,
            replaced: Vec::new(),
            order: 0,
            live: true,
        }
    }

    pub fn from_entry(entry: &Entry, package: Arc<PackageInfo>, master: bool, source: T) -> Item<T> {
        let can_be_master = match entry.resource_type.as_str() {
            "CodeSystem" | "ValueSet" => true,
            "StructureDefinition" => entry.derivation.as_deref() == Some("specialization"),
            _ => false,
        };
        Item {
            url: entry.url.clone(),
            version: entry.version.clone(),
            id: entry.id.clone(),
            content: entry.content.clone(),
            supplements: entry.supplements.clone(),
            derivation: entry.derivation.clone(),
            can_be_master,
            master,
            package: Some(package),
            ..Item::new(source)
        }
    }

    /// The same item with something else to load it by.
    pub fn with_source<U>(self, source: U) -> Item<U> {
        let Item { url, version, id, content, supplements, derivation, can_be_master, master, package, source: _, replaced: _, order, live } = self;
        Item { url, version, id, content, supplements, derivation, can_be_master, master, package, source, replaced: Vec::new(), order, live }
    }

    /// Its URL and version, by which an item from no package replaces another.
    pub fn full_key(&self) -> Option<String> {
        let (url, version) = self.url.as_ref().zip(self.version.as_ref()).filter(|_| self.package.is_none())?;
        Some(format!("{url}|{version}"))
    }

    fn is_core(&self) -> bool {
        self.package.as_ref().is_some_and(|p| version::is_core_package(&p.id))
    }

    fn is_tho(&self) -> bool {
        self.package.as_ref().is_some_and(|p| p.id.starts_with("hl7.terminology"))
    }
}

#[derive(Clone)]
pub struct Index<T> {
    items: Vec<Item<T>>,
    /// Live items for each URL, oldest version first.
    by_url: HashMap<String, Vec<usize>>,
    /// By URL, also with a version or a package, and by id: Java finds a resource by its id wherever it takes a URL without
    /// a version. If the id of one is the URL of another, the latest version is meant.
    keys: HashMap<String, usize>,
    masters: HashMap<String, usize>,
    /// Core resources that HL7 terminology replaces, reachable only by an explicit version.
    pinned: HashMap<String, usize>,
    supplements: HashMap<String, Vec<usize>>,
    loaded: usize,
}

impl<T> Default for Index<T> {
    fn default() -> Self {
        Index {
            items: Vec::new(),
            by_url: HashMap::new(),
            keys: HashMap::new(),
            masters: HashMap::new(),
            pinned: HashMap::new(),
            supplements: HashMap::new(),
            loaded: 0,
        }
    }
}

impl<T> Index<T> {
    pub fn item(&self, i: usize) -> &Item<T> {
        &self.items[i]
    }

    /// How many were added, live or not. The numbers of those that are added later are not below this.
    pub fn count(&self) -> usize {
        self.items.len()
    }

    /// Live items in the order they were added.
    pub fn iter(&self) -> impl Iterator<Item = &Item<T>> {
        self.items.iter().filter(|i| i.live)
    }

    pub fn has(&self, url: &str) -> bool {
        self.keys.contains_key(url)
    }

    /// Items that share a URL, oldest version first.
    pub fn versions(&self, url: &str) -> impl Iterator<Item = &Item<T>> {
        self.by_url.get(url).into_iter().flatten().map(|i| self.item(*i))
    }

    /// The sources of everything registered with a URL, even if terminology or a later one has replaced it since. That can be
    /// one of another version: 1.0.0 takes the place of 1.0.
    pub fn registered<'i>(&'i self, url: &'i str) -> impl Iterator<Item = &'i T> {
        let is_registered = |i: &&Item<T>| i.live || i.order > 0;
        self.items.iter().filter(move |i| i.url.as_deref() == Some(url)).filter(is_registered).flat_map(|i| i.replaced.iter().chain([&i.source]))
    }

    /// All that supplement something, with its URL.
    pub fn supplementing(&self) -> impl Iterator<Item = (&str, &Item<T>)> {
        self.supplements.iter().flat_map(|(target, all)| all.iter().map(|i| (target.as_str(), self.item(*i))))
    }

    pub fn supplements_for(&self, url: &str) -> impl Iterator<Item = &Item<T>> {
        self.supplements.get(url).into_iter().flatten().map(|i| self.item(*i))
    }

    /// Registers an item. Returns false if the precedence rules say to ignore it.
    pub fn add(&mut self, item: Item<T>) -> bool {
        let url = item.url.clone();
        if let (Some(url), Some(package)) = (&url, &item.package) {
            if is_unusable_stub(package, url) {
                return false;
            }
            if package.is_examples() && self.keys.contains_key(url) {
                return false;
            }
        }
        let item = match self.replace(item) {
            None => return true,
            Some(item) => item,
        };
        let index = self.items.len();
        let core = item.is_core();
        let overrides_core = item.package.as_ref().is_some_and(|p| p.is_tho());
        self.items.push(item);
        let Some(url) = url else {
            self.add_id(index);
            self.loaded += 1;
            self.items[index].order = self.loaded;
            return true;
        };
        if core && self.versions(&url).any(Item::is_tho) {
            self.items[index].live = false;
            self.pin(index, None);
            return false;
        }
        if overrides_core {
            let set = self.by_url.get(&url).into_iter().flatten().copied();
            let replaced: Vec<usize> = set.filter(|i| self.item(*i).is_core()).collect();
            for i in replaced {
                self.unlink(i);
                self.pin(i, Some(index));
            }
            self.unpin(index);
        }
        self.add_id(index);
        let added = self.item(index);
        let supplements = added.supplements.clone();
        if added.master && added.can_be_master && !url.starts_with("http://terminology.hl7.org") {
            self.masters.insert(url.clone(), index);
        }
        if let Some(target) = supplements {
            self.supplements.entry(target).or_default().push(index);
        }
        let mut set = self.by_url.remove(&url).unwrap_or_default();
        set.push(index);
        set.sort_by(|a, b| self.compare(*a, *b));
        self.add_keys(&url, index, &set);
        self.by_url.insert(url, set);
        true
    }

    /// The item from no package that another such one with this key replaces.
    fn replaced(&self, key: &str) -> Option<usize> {
        self.keys.get(key).copied().filter(|i| self.item(*i).package.is_none())
    }

    /// Whether an item from no package with this key replaces another one.
    pub fn is_replaced(&self, key: &str) -> bool {
        self.replaced(key).is_some()
    }

    /// Puts an item that is from no package in the place of one with the same URL and version that is not either. All that
    /// refers to the old one refers to this then, also by the old id. Gives the item back if there is no such one.
    fn replace(&mut self, item: Item<T>) -> Option<Item<T>> {
        let Some(old) = item.full_key().and_then(|key| self.replaced(&key)) else { return Some(item) };
        let old = &mut self.items[old];
        let was = std::mem::replace(old, item);
        (old.order, old.live, old.replaced) = (was.order, was.live, was.replaced);
        old.replaced.push(was.source);
        None
    }

    fn add_keys(&mut self, url: &str, index: usize, set: &[usize]) {
        let item = self.item(index);
        let version = item.version.clone();
        let package = item.package.as_ref().map(|p| p.vid());
        let position = set.iter().position(|i| *i == index).expect("in its own set");
        let latest = position == set.len() - 1;

        self.add_key(format!("{url}|{}", version.as_deref().unwrap_or("#0")), index);
        if let Some(p) = &package {
            if let Some(v) = &version {
                self.add_key(format!("{p}:{url}|{v}"), index);
            }
            self.add_key(format!("{p}:{url}"), index);
        }
        if latest {
            self.add_key(url.to_string(), index);
        }
        let Some(version) = version else {
            return self.mark_loaded(index);
        };
        let full = version::maj_min_patch(&version).filter(|v| *v != version);
        let partial = [
            (full, version::maj_min_patch as fn(&str) -> Option<String>),
            (version::maj_min(&version), version::maj_min),
        ];
        for (label, shorten) in partial {
            let Some(label) = label else { continue };
            if let Some(p) = &package {
                self.add_key(format!("{p}:{url}|{label}"), index);
            }
            if latest {
                // JAVA-BUG(short-version-hides-the-exact-one): this also takes the place of a definition whose version
                // is
                // exactly the label. Right would be to leave that one there.
                self.add_key(format!("{url}|{label}"), index);
                continue;
            }
            for later in set[position + 1..].iter().rev() {
                let later = self.item(*later).version.as_deref().and_then(shorten);
                if later.as_deref() == Some(&label) {
                    return; // Java leaves the load order unset on this path
                }
                self.add_key(format!("{url}|{label}"), index);
            }
        }
        self.mark_loaded(index)
    }

    fn mark_loaded(&mut self, index: usize) {
        self.loaded += 1;
        self.items[index].order = self.loaded;
    }

    fn add_key(&mut self, key: String, index: usize) {
        let keep = self.keys.get(&key).is_some_and(|old| self.compare(*old, index).is_gt());
        if !keep {
            self.keys.insert(key, index);
        }
    }

    fn add_id(&mut self, index: usize) {
        if let Some(id) = self.item(index).id.clone() {
            self.add_key(id, index);
        }
    }

    fn compare(&self, a: usize, b: usize) -> Ordering {
        let (a, b) = (self.item(a), self.item(b));
        let content = |c: &Option<String>| match c.as_deref() {
            None => -1,
            Some("not-present") => 1,
            Some("example") => 2,
            Some("fragment") => 3,
            Some("supplement") => 4,
            Some("complete") => 5,
            Some(_) => 0,
        };
        // Absent values sort last here, unlike versions.
        fn last<V: Ord>(a: Option<V>, b: Option<V>) -> Ordering {
            match (a, b) {
                (Some(a), Some(b)) => a.cmp(&b),
                (a, b) => b.is_some().cmp(&a.is_some()),
            }
        }
        version::compare_resource_versions(a.version.as_deref(), b.version.as_deref())
            .then_with(|| content(&a.content).cmp(&content(&b.content)))
            .then_with(|| match (&a.package, &b.package) {
                (Some(p), Some(q)) => {
                    let by_date = || last(p.date.as_deref(), q.date.as_deref());
                    if p.id == q.id {
                        version::compare_resource_versions(Some(&p.version), Some(&q.version))
                            .then_with(by_date)
                    } else {
                        by_date()
                    }
                }
                (p, q) => q.is_some().cmp(&p.is_some()),
            })
            .then_with(|| last((a.order > 0).then_some(a.order), (b.order > 0).then_some(b.order)))
    }

    /// Removes a core item from the general indexes, keeping it for `pin`.
    fn unlink(&mut self, index: usize) {
        self.items[index].live = false;
        self.keys.retain(|_, i| *i != index);
        if let Some(id) = self.item(index).id.clone().filter(|id| !self.keys.contains_key(id)) {
            if let Some(other) = self.items.iter().rposition(|i| i.live && i.id.as_ref() == Some(&id)) {
                self.keys.insert(id, other);
            }
        }
        let item = self.item(index);
        let (url, version) = (item.url.clone(), item.version.clone());
        if let Some(target) = item.supplements.clone() {
            self.supplements.entry(target).or_default().retain(|i| *i != index);
        }
        let Some(url) = url else { return };
        let Some(set) = self.by_url.get_mut(&url) else { return };
        let was_latest = set.last() == Some(&index);
        set.retain(|i| *i != index);
        let set = set.clone();
        let Some(latest) = set.last() else {
            self.by_url.remove(&url);
            return;
        };
        if was_latest {
            self.keys.insert(url.clone(), *latest);
        }
        let short = |i: usize| self.item(i).version.as_deref().and_then(version::maj_min);
        if let Some(label) = version.as_deref().and_then(version::maj_min) {
            if let Some(i) = set.iter().rev().find(|i| short(**i).as_deref() == Some(&label)) {
                self.keys.insert(format!("{url}|{label}"), *i);
            }
        }
    }

    /// Keeps a core item for references that name its version, unless terminology has that version.
    fn pin(&mut self, core: usize, incoming: Option<usize>) {
        let item = self.item(core);
        let (Some(url), Some(version)) = (item.url.clone(), item.version.clone()) else { return };
        let mut provided: Vec<String> =
            self.versions(&url).filter(|i| i.is_tho()).filter_map(|i| i.version.clone()).collect();
        provided.extend(incoming.and_then(|i| self.item(i).version.clone()));
        if !provided.contains(&version) {
            self.pinned.insert(format!("{url}|{version}"), core);
        }
        let Some(label) = version::maj_min(&version).filter(|l| *l != version) else { return };
        if provided.iter().any(|v| version::maj_min(v).as_deref() == Some(&label)) {
            return;
        }
        let key = format!("{url}|{label}");
        let newer = self.pinned.get(&key).is_none_or(|old| {
            let old = self.item(*old).version.as_deref();
            version::compare_resource_versions(old, Some(&version)).is_lt()
        });
        if newer {
            self.pinned.insert(key, core);
        }
    }

    fn unpin(&mut self, tho: usize) {
        let item = self.item(tho);
        let (Some(url), Some(version)) = (item.url.clone(), item.version.clone()) else { return };
        self.pinned.remove(&format!("{url}|{version}"));
        if let Some(label) = version::maj_min(&version) {
            self.pinned.remove(&format!("{url}|{label}"));
        }
    }

    /// Resolves a reference. `packages` are the referring resource's package and its
    /// dependencies, which are preferred; pass an empty slice for a context-free lookup.
    pub fn resolve(&self, url: &str, version: Option<&str>, packages: &[String]) -> Option<usize> {
        let scoped = |suffix: &str| {
            packages.iter().find_map(|p| self.keys.get(&format!("{p}:{url}{suffix}")).copied())
        };
        let Some(version) = version else {
            return scoped("")
                .or_else(|| self.masters.get(url).copied())
                .or_else(|| self.keys.get(url).copied());
        };
        let exact = format!("|{version}");
        let short = version::maj_min(version).map(|l| format!("|{l}"));
        let general = |suffix: &str| {
            let key = format!("{url}{suffix}");
            self.keys.get(&key).or_else(|| self.pinned.get(&key)).copied()
        };
        scoped(&exact)
            .or_else(|| {
                let short = short.as_ref()?;
                self.keys.contains_key(&format!("{url}{short}")).then(|| scoped(short))?
            })
            .or_else(|| general(&exact))
            // JAVA-BUG(label-of-a-version-ignored): right would be to stop here for a version with a label, and to say so for others.
            .or_else(|| general(short.as_ref()?))
            .or_else(|| {
                if !version::is_semver_with_wildcards(version) {
                    return None;
                }
                let matching = |i: &&usize| {
                    let v = self.item(**i).version.as_deref();
                    v.is_some_and(|v| version::matches(version, v))
                };
                self.by_url.get(url)?.iter().rev().find(matching).copied()
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(url: &str, version: &str, package: &str) -> Item<String> {
        let (id, v) = package.split_once('#').unwrap();
        Item {
            url: Some(url.into()),
            version: Some(version.into()),
            package: Some(Arc::new(PackageInfo {
                id: id.into(),
                version: v.into(),
                ..Default::default()
            })),
            ..Item::new(format!("{package}/{version}"))
        }
    }

    fn get(ix: &Index<String>, version: Option<&str>, packages: &[&str]) -> Option<String> {
        let packages: Vec<String> = packages.iter().map(|p| p.to_string()).collect();
        ix.resolve("u", version, &packages).map(|i| ix.item(i).source.clone())
    }

    #[test]
    fn prefers_latest_then_the_referrers_packages() {
        let mut ix = Index::default();
        ix.add(item("u", "2.0.0", "a#2"));
        ix.add(item("u", "1.0.0", "a#1"));
        ix.add(item("u", "1.0.3", "b#1"));
        assert_eq!(get(&ix, None, &[]).unwrap(), "a#2/2.0.0");
        assert_eq!(get(&ix, None, &["a#1"]).unwrap(), "a#1/1.0.0");
        assert_eq!(get(&ix, Some("1.0"), &[]).unwrap(), "b#1/1.0.3");
        assert_eq!(get(&ix, Some("1.x.x"), &[]), Some("b#1/1.0.3".into()));
        assert_eq!(get(&ix, Some("3.0.0"), &[]), None);
    }

    #[test]
    fn replaces_what_is_from_no_package_either() {
        let given = |source: &str, id: &str| Item { id: Some(id.into()), package: None, ..item("u", "1.0.0", source) };
        let mut ix = Index::default();
        ix.add(item("u", "1.0.0", "a#1"));
        ix.add(given("x#1", "x"));
        ix.add(given("y#1", "y"));
        assert_eq!(ix.iter().count(), 2);
        assert_eq!(get(&ix, None, &[]).unwrap(), "y#1/1.0.0");
        assert!(ix.has("x") && !ix.has("y"));
        // Java counts the replaced one as well.
        assert_eq!(ix.registered("u").map(|s| s.as_str()).collect::<Vec<_>>(), ["a#1/1.0.0", "x#1/1.0.0", "y#1/1.0.0"]);
    }

    #[test]
    fn finds_by_id_as_well() {
        let mut ix = Index::default();
        ix.add(Item { id: Some("i".into()), ..item("u", "1.0.0", "a#1") });
        ix.add(Item { id: Some("i".into()), url: None, ..item("u", "2.0.0", "a#2") });
        assert_eq!(ix.resolve("i", None, &[]).map(|i| ix.item(i).source.as_str()), Some("a#2/2.0.0"));
        assert_eq!(ix.resolve("i", Some("1.0.0"), &[]), None);
    }

    #[test]
    fn the_latest_version_has_a_key_that_is_an_id_and_a_url() {
        let of = |ix: &Index<String>| ix.resolve("i", None, &[]).map(|i| ix.item(i).source.clone());
        let with_id = || Item { id: Some("i".into()), ..item("u", "2.0.0", "a#1") };
        let mut ix = Index::default();
        ix.add(with_id());
        ix.add(item("i", "1.0.0", "b#1"));
        assert_eq!(of(&ix).unwrap(), "a#1/2.0.0");
        ix.add(item("i", "3.0.0", "c#1"));
        assert_eq!(of(&ix).unwrap(), "c#1/3.0.0");
        let mut ix = Index::default();
        ix.add(item("i", "1.0.0", "b#1"));
        ix.add(with_id());
        assert_eq!(of(&ix).unwrap(), "a#1/2.0.0");
    }

    #[test]
    fn terminology_replaces_core_except_for_pinned_versions() {
        for tho_first in [false, true] {
            let mut ix = Index::default();
            let core = item("u", "4.0.1", "hl7.fhir.r4.core#4.0.1");
            let tho = item("u", "3.0.0", "hl7.terminology.r4#7.4.0");
            for i in if tho_first { [tho, core] } else { [core, tho] } {
                ix.add(i);
            }
            assert_eq!(get(&ix, None, &[]).unwrap(), "hl7.terminology.r4#7.4.0/3.0.0");
            assert_eq!(get(&ix, Some("4.0.1"), &[]).unwrap(), "hl7.fhir.r4.core#4.0.1/4.0.1");
            assert_eq!(ix.iter().count(), 1);
        }
    }
}
