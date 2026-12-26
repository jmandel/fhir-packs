//! Everything that a context has loaded, in its order, and which of it a reference means.
//!
//! The rules are those of [`registry`](crate::registry). They only ever compare what has the same URL or id, so nothing is
//! worked out when a package is loaded. Whoever asks for a URL gets an index of the few resources that matter for it,
//! made by adding them in the order in which they were loaded, and that index gives the answer. With thousands of
//! definitions in a package, and a few that are asked for, this saves nearly all of the work.

use crate::definitions::StructureDefinition;
use crate::json::Node;
use crate::package::{Entry, Package, PackageInfo};
use crate::registry::{is_unusable_stub, Index, Item};
use crate::version;
use std::collections::{BTreeSet, HashMap, HashSet};
use std::sync::{Arc, Mutex, RwLock};

/// Where a resource is. The order is that of loading.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Default)]
pub struct Place {
    layer: u32,
    at: u32,
}

/// A resource that does not come from a package.
pub struct Own {
    pub node: Arc<Node>,
    pub structure: Option<Arc<StructureDefinition>>,
}

#[derive(Clone)]
enum Layer {
    /// All that is in a package.
    Package { package: Arc<Package>, info: Arc<PackageInfo>, master: bool },
    One { resource_type: String, item: Item<Arc<Own>> },
}

/// What a place holds.
pub enum Content<'c> {
    Packaged { package: &'c Arc<Package>, entry: &'c Entry, info: &'c Arc<PackageInfo> },
    Own { own: &'c Arc<Own>, info: Option<&'c Arc<PackageInfo>> },
}

impl<'c> Content<'c> {
    pub fn info(&self) -> Option<&'c Arc<PackageInfo>> {
        match self {
            Content::Packaged { info, .. } => Some(info),
            Content::Own { info, .. } => *info,
        }
    }
}

#[derive(Clone, Default)]
pub struct Catalog {
    layers: Vec<Layer>,
    pub(crate) pack_route: Option<Arc<dyn Fn(&str, &str, Option<&str>, Option<&str>) -> Option<Option<(usize, usize)>> + Send + Sync>>,
    /// The layers of single resources, by URL and by id.
    own: Arc<HashMap<String, Vec<u32>>>,
    /// The layers that are packages, and those of single resources whose URL could be the key of another one. There can be
    /// thousands of other layers, and every name that is looked up goes through these.
    packages: Vec<u32>,
    ambiguous: Vec<u32>,
    /// The length of the longest URL or id. Content can ask for texts of millions of characters, with as many bars.
    longest: usize,
    /// Replaced when anything is added.
    answers: Arc<Answers>,
}

/// Indexes that were made. What was asked for in vain is not kept, so the content limits their number.
#[derive(Default)]
struct Answers {
    /// By type and then by URL or id.
    known: RwLock<HashMap<String, HashMap<String, Arc<Index<Place>>>>>,
    /// By what is in them, since most have a URL and an id.
    groups: RwLock<HashMap<Vec<Place>, Arc<Index<Place>>>>,
    lists: Mutex<HashMap<String, Arc<Vec<Place>>>>,
    supplements: Mutex<Option<Arc<HashMap<String, Vec<Place>>>>>,
}

/// `CapabilityStatement` had another name at first.
fn current_type(name: &str) -> &str {
    if name == "Conformance" { "CapabilityStatement" } else { name }
}

/// Whether a URL or an id can be the same as the key of another one with its version or its package.
pub(crate) fn is_ambiguous(name: &str) -> bool {
    // Asked for all entries of a package at the start.
    name.bytes().any(|b| matches!(b, b'|' | b'#'))
}

impl Catalog {
    pub fn add_package(&mut self, package: Arc<Package>, info: Arc<PackageInfo>, master: bool) {
        self.answers = Arc::default();
        self.longest = self.longest.max(package.longest_name());
        self.packages.push(self.layers.len() as u32);
        self.layers.push(Layer::Package { package, info, master });
    }

    /// Adds a resource. Returns whether it is just one more at the end of the list of its type, and leaves everything else
    /// there in its place.
    pub fn add(&mut self, resource_type: &str, item: Item<Arc<Own>>) -> bool {
        let replaces = |key: String| self.index(resource_type, &key).is_some_and(|i| i.is_replaced(&key));
        let is_last = item.package.is_none() && !item.url.as_deref().is_some_and(is_ambiguous) && !item.full_key().is_some_and(replaces);
        let mut lists = self.answers.lists.lock().unwrap().clone();
        if !is_last {
            lists.remove(resource_type);
        } else if let Some(list) = lists.get_mut(resource_type) {
            Arc::make_mut(list).push(self.end());
        }
        let supplements = self.answers.supplements.lock().unwrap().clone().filter(|_| resource_type != "CodeSystem");
        self.answers = Arc::new(Answers { lists: Mutex::new(lists), supplements: Mutex::new(supplements), ..Answers::default() });
        let layer = self.layers.len() as u32;
        let own = Arc::make_mut(&mut self.own);
        for key in [&item.url, &item.id].into_iter().flatten().collect::<BTreeSet<_>>() {
            self.longest = self.longest.max(key.len());
            own.entry(key.clone()).or_default().push(layer);
        }
        if [&item.url, &item.id].into_iter().flatten().any(|name| is_ambiguous(name)) {
            self.ambiguous.push(layer);
        }
        self.layers.push(Layer::One { resource_type: resource_type.into(), item });
        is_last
    }

    /// About the memory that the indexes take which were made for what has been asked.
    pub fn size(&self) -> usize {
        self.answers.groups.read().unwrap().len() * 2500
    }

    /// The place that comes after everything that is loaded by now, and before what is added later.
    pub fn end(&self) -> Place {
        Place { layer: self.layers.len() as u32, at: 0 }
    }

    pub fn content(&self, place: Place) -> Content<'_> {
        match &self.layers[place.layer as usize] {
            Layer::Package { package, info, .. } => {
                Content::Packaged { package, entry: &package.entries[place.at as usize], info }
            }
            Layer::One { item, .. } => Content::Own { own: &item.source, info: item.package.as_ref() },
        }
    }

    pub fn version(&self, place: Place) -> Option<&str> {
        match &self.layers[place.layer as usize] {
            Layer::Package { package, .. } => package.entries[place.at as usize].version.as_deref(),
            Layer::One { item, .. } => item.version.as_deref(),
        }
    }

    pub fn derivation(&self, place: Place) -> Option<&str> {
        match &self.layers[place.layer as usize] {
            Layer::Package { package, .. } => package.entries[place.at as usize].derivation.as_deref(),
            Layer::One { item, .. } => item.derivation.as_deref(),
        }
    }

    /// The type, URL and id of a resource, unless it does not count at all.
    fn names(&self, place: Place) -> Option<(&str, Option<&str>, Option<&str>)> {
        match &self.layers[place.layer as usize] {
            Layer::Package { package, info, .. } => {
                let e = &package.entries[place.at as usize];
                let is_replaced = e.is_license_system() && version::is_core_package(&info.id);
                (!is_replaced).then_some((current_type(&e.resource_type), e.url.as_deref(), e.id.as_deref()))
            }
            Layer::One { resource_type, item } => Some((resource_type, item.url.as_deref(), item.id.as_deref())),
        }
    }

    fn item(&self, place: Place) -> Item<Place> {
        match &self.layers[place.layer as usize] {
            Layer::Package { package, info, master } => {
                Item::from_entry(&package.entries[place.at as usize], info.clone(), *master, place)
            }
            Layer::One { item, .. } => item.clone().with_source(place),
        }
    }

    fn packages(&self) -> impl Iterator<Item = (u32, &Arc<Package>, &Arc<PackageInfo>)> {
        self.packages.iter().filter_map(|i| match &self.layers[*i as usize] {
            Layer::Package { package, info, .. } => Some((*i, package, info)),
            Layer::One { .. } => None,
        })
    }

    /// All resources with this text as URL or id. `is_url` and `is_id` say which of them count.
    fn named(&self, text: &str, is_url: bool, is_id: bool, found: &mut Vec<Place>) {
        crate::budget::look();
        if text.len() > self.longest {
            return;
        }
        let own = self.own.get(text).map_or(&[][..], Vec::as_slice);
        let mut add = |place: Place| {
            let Some((_, url, id)) = self.names(place) else { return };
            if (is_url && url == Some(text)) || (is_id && id == Some(text)) {
                found.push(place);
            }
        };
        own.iter().for_each(|layer| add(Place { layer: *layer, at: 0 }));
        let hash = Package::hash_name(text);
        for (layer, package, _) in self.packages() {
            package.named(hash).for_each(|at| add(Place { layer, at }));
        }
    }

    /// The resources with a URL that could be the key of another one. There are hardly any.
    fn ambiguous(&self, found: &mut Vec<Place>) {
        for (layer, package, _) in self.packages() {
            found.extend(package.ambiguous().iter().map(|at| Place { layer, at: *at }));
        }
        found.extend(self.ambiguous.iter().map(|layer| Place { layer: *layer, at: 0 }));
    }

    /// The resources that decide what a key means in the index of their type, also with a version after it or a package
    /// before it: those whose keys these can be, and what they compete with.
    fn candidates(&self, key: &str) -> Vec<Place> {
        let mut found = Vec::new();
        // A key is a URL, a URL with a version, or either of them after the name of a package. Both parts of the second
        // may have a bar in them.
        let add = |key: &str, found: &mut Vec<Place>| {
            let ends = key.match_indices('|').map(|(i, _)| i).chain([key.len()]);
            ends.for_each(|end| self.named(&key[..end], true, true, found));
            if key.contains('#') {
                for (_, _, info) in self.packages() {
                    if let Some(rest) = key.strip_prefix(&info.vid()).and_then(|k| k.strip_prefix(':')) {
                        let ends = rest.match_indices('|').map(|(i, _)| i).chain([rest.len()]);
                        ends.for_each(|end| self.named(&rest[..end], true, true, found));
                    }
                }
            }
        };
        // Something found by its id can be replaced by another with the same URL, and what has that URL as its id decides
        // whether that one is there at all. Then the same holds for its URL.
        self.named(key, false, true, &mut found);
        self.ambiguous(&mut found);
        let mut seen = BTreeSet::from([key.to_string()]);
        add(key, &mut found);
        let mut looked = 0;
        while looked < found.len() {
            let place = found[looked];
            looked += 1;
            let url = self.names(place).and_then(|(_, url, _)| url).map(str::to_string);
            if let Some(url) = url.filter(|u| seen.insert(u.clone())) {
                add(&url, &mut found);
            }
        }
        found.sort();
        found.dedup();
        found
    }

    fn index_of(&self, places: Vec<Place>) -> Option<Arc<Index<Place>>> {
        if places.is_empty() {
            return None;
        }
        if let Some(index) = self.answers.groups.read().unwrap().get(&places) {
            return Some(index.clone());
        }
        let mut index = Index::default();
        for place in &places {
            index.add(self.item(*place));
        }
        Some(self.answers.groups.write().unwrap().entry(places).or_insert(Arc::new(index)).clone())
    }

    fn is_type(&self, place: Place, resource_type: &str) -> bool {
        self.names(place).is_some_and(|(t, ..)| t == resource_type)
    }

    /// An index in which this key has the same meaning as in one of all resources of the type.
    fn index(&self, resource_type: &str, key: &str) -> Option<Arc<Index<Place>>> {
        if let Some(index) = self.answers.known.read().unwrap().get(resource_type).and_then(|known| known.get(key)) {
            return Some(index.clone());
        }
        let mut places = self.candidates(key);
        places.retain(|p| self.is_type(*p, resource_type));
        // Any text can follow a URL, so only what is one is remembered.
        let is_name = places.iter().filter_map(|p| self.names(*p)).any(|(_, url, id)| url == Some(key) || id == Some(key));
        let index = self.index_of(places)?;
        if is_name {
            let mut known = self.answers.known.write().unwrap();
            known.entry(resource_type.into()).or_default().insert(key.into(), index.clone());
        }
        Some(index)
    }

    /// Resolves a reference. See [`Index::resolve`].
    pub fn resolve(&self, resource_type: &str, url: &str, version: Option<&str>, packages: &[String]) -> Option<Place> {
        if let Some(route) = &self.pack_route {
            if let Some(target) = route(resource_type, url, version, packages.first().map(String::as_str)) {
                let (package, at) = target?;
                let layer = *self.packages.get(package)?;
                let Layer::Package { package, .. } = &self.layers[layer as usize] else { return None };
                let entry = package.entries.get(at)?;
                return (entry.resource_type == resource_type && entry.url.as_deref() == Some(url))
                    .then_some(Place { layer, at: at as u32 });
            }
        }
        let index = self.index(resource_type, url)?;
        index.resolve(url, version, packages).map(|i| index.item(i).source)
    }

    /// Whether a type has something under this key: a URL, `url|version`, or an id.
    pub fn has(&self, resource_type: &str, key: &str) -> bool {
        self.index(resource_type, key).is_some_and(|i| i.has(key))
    }

    /// The types that have something under this key, sorted.
    pub fn types_with(&self, key: &str) -> BTreeSet<&str> {
        let types = self.candidates(key).into_iter().filter_map(|p| Some(self.names(p)?.0)).collect::<BTreeSet<&str>>();
        types.into_iter().filter(|t| self.has(t, key)).collect()
    }

    /// Resources with the same URL, oldest version first.
    pub fn versions(&self, resource_type: &str, url: &str) -> Vec<Place> {
        let index = self.index(resource_type, url);
        index.iter().flat_map(|i| i.versions(url)).map(|i| i.source).collect()
    }

    /// The same, but only those that say that they supplement something.
    pub fn supplement_versions(&self, url: &str) -> Vec<Place> {
        let index = self.index("CodeSystem", url);
        index.iter().flat_map(|i| i.versions(url)).filter(|i| i.supplements.is_some()).map(|i| i.source).collect()
    }

    /// Everything registered with a URL, by type, even if terminology has replaced it since.
    pub fn registered(&self, url: &str) -> Vec<(&str, Place)> {
        let types: BTreeSet<&str> = self.candidates(url).into_iter().filter_map(|p| Some(self.names(p)?.0)).collect();
        let of_type = |t: &'_ str| {
            let index = self.index(t, url);
            index.iter().flat_map(|i| i.registered(url)).copied().collect::<Vec<Place>>()
        };
        types.into_iter().flat_map(|t| of_type(t).into_iter().map(move |p| (t, p))).collect()
    }

    /// All resources of a type that a reference can reach, in the order they were added.
    pub fn list(&self, resource_type: &str) -> Arc<Vec<Place>> {
        if let Some(list) = self.answers.lists.lock().unwrap().get(resource_type) {
            return list.clone();
        }
        // With the place that decides the order: a resource can stand in the place of an earlier one.
        let mut list: Vec<(Place, Place)> = Vec::new();
        let ordered = |i: &Item<Place>| (i.replaced.first().copied().unwrap_or(i.source), i.source);
        let mut by_url: HashMap<&str, Vec<Place>> = HashMap::new();
        for (i, layer) in self.layers.iter().enumerate() {
            let count = match layer {
                Layer::Package { package, .. } => package.entries.len(),
                Layer::One { .. } => 1,
            };
            for at in 0..count {
                let place = Place { layer: i as u32, at: at as u32 };
                match self.names(place) {
                    Some((t, Some(url), _)) if t == resource_type => by_url.entry(url).or_default().push(place),
                    Some((t, None, _)) if t == resource_type => list.push((place, place)),
                    _ => {}
                }
            }
        }
        // Else something is left out only if it is a stub, if it is in terminology as well as in core, or if
        // another one from no package either replaces it.
        let is_usual = |url: &str, places: &[Place]| {
            let (mut core, mut tho) = (false, false);
            if places.iter().filter(|p| self.content(**p).info().is_none()).count() > 1 {
                return false;
            }
            for info in places.iter().filter_map(|p| self.content(*p).info()) {
                if is_unusable_stub(info, url) {
                    return false;
                }
                core |= version::is_core_package(&info.id);
                tho |= info.id.starts_with("hl7.terminology");
            }
            !(core && tho)
        };
        let mut with_odd_ids = Vec::new();
        self.ambiguous(&mut with_odd_ids);
        with_odd_ids.retain(|p| self.names(*p).is_some_and(|(t, _, id)| t == resource_type && id.is_some_and(is_ambiguous)));
        let is_example = |place: &Place| self.content(*place).info().is_some_and(|info| info.is_examples());
        for (url, places) in by_url {
            // It can also be the key of something with a shorter URL, and compete with that. An example is left out if its URL
            // is an id, and whether one from no package replaces another depends on what has its URL with its version as the id.
            if !with_odd_ids.is_empty() || is_ambiguous(url) || places.iter().any(is_example) {
                let index = self.index(resource_type, url);
                list.extend(index.iter().flat_map(|i| i.iter()).filter(|i| i.url.as_deref() == Some(url)).map(ordered));
                continue;
            }
            match is_usual(url, &places) {
                true => list.extend(places.into_iter().map(|p| (p, p))),
                false => list.extend(self.index_of(places).iter().flat_map(|i| i.iter()).map(ordered)),
            }
        }
        list.sort();
        let list: Arc<Vec<Place>> = Arc::new(list.into_iter().map(|(_, place)| place).collect());
        self.answers.lists.lock().unwrap().insert(resource_type.into(), list.clone());
        list
    }

    /// Those from no package that a reference cannot reach any more.
    pub fn replaced(&self, resource_type: &str) -> Vec<Place> {
        let list = self.list(resource_type);
        let is_one = |l: &Layer| matches!(l, Layer::One { resource_type: t, item } if t == resource_type && item.package.is_none());
        let own = self.layers.iter().enumerate().filter(|(_, l)| is_one(l)).map(|(i, _)| Place { layer: i as u32, at: 0 });
        // Few are loaded by themselves, and the list is not sorted by place.
        let reached: HashSet<Place> = list.iter().copied().filter(|p| matches!(self.layers[p.layer as usize], Layer::One { .. })).collect();
        own.filter(|p| !reached.contains(p)).collect()
    }

    /// The URLs of all code systems that supplement another one.
    fn with_supplements(&self) -> impl Iterator<Item = &str> {
        self.layers.iter().flat_map(|layer| {
            let (entries, one) = match layer {
                Layer::Package { package, .. } => (&package.entries[..], None),
                Layer::One { resource_type, item } => (&[][..], Some(item).filter(|_| resource_type == "CodeSystem")),
            };
            let packaged = entries.iter().filter(|e| e.resource_type == "CodeSystem" && e.supplements.is_some());
            let own = one.into_iter().filter(|i| i.supplements.is_some());
            packaged.filter_map(|e| e.url.as_deref()).chain(own.filter_map(|i| i.url.as_deref()))
        })
    }

    /// Supplements to a code system, by its URL.
    pub fn supplements(&self, system: &str) -> Vec<Place> {
        if let Some(known) = &*self.answers.supplements.lock().unwrap() {
            return known.get(system).cloned().unwrap_or_default();
        }
        let mut found: HashMap<String, Vec<(Place, Place)>> = HashMap::new();
        let urls: BTreeSet<&str> = self.with_supplements().collect();
        let reachable = |url| self.index("CodeSystem", url).map(|index| (url, index));
        for (url, index) in urls.into_iter().filter_map(reachable) {
            for (target, item) in index.supplementing().filter(|(_, i)| i.url.as_deref() == Some(url)) {
                found.entry(target.into()).or_default().push((item.replaced.first().copied().unwrap_or(item.source), item.source));
            }
        }
        let ordered = |mut places: Vec<(Place, Place)>| {
            places.sort();
            places.into_iter().map(|(_, place)| place).collect()
        };
        let known: HashMap<String, Vec<Place>> = found.into_iter().map(|(target, places)| (target, ordered(places))).collect();
        let found = known.get(system).cloned().unwrap_or_default();
        *self.answers.supplements.lock().unwrap() = Some(Arc::new(known));
        found
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Numbers that look random and are always the same.
    struct Random(u64);

    impl Random {
        fn below(&mut self, n: usize) -> usize {
            self.0 = self.0.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            (self.0 >> 33) as usize % n
        }

        fn pick(&mut self, all: &[&str]) -> Option<String> {
            Some(all[self.below(all.len())].to_string()).filter(|t| !t.is_empty())
        }
    }

    const URLS: [&str; 8] = ["", "a.b#1.0.0:http://a", "http://a", "http://b", "http://a|1.0", "http://snomed.info/sct", "i", "http://terminology.hl7.org/x"];
    const IDS: [&str; 6] = ["", "i", "j", "http://a", "http://b", "http://a|1.0.0"];
    const VERSIONS: [&str; 9] = ["", "1.0", "1.0.0", "1.0.3", "1.1.0", "2.0.0", "2.0.0-ballot", "4.0.1", "x"];
    const PACKAGES: [&str; 7] = [
        "hl7.fhir.r4.core#4.0.1", "hl7.terminology.r4#7.0.0", "hl7.terminology#7.1.0", "a.b#1.0.0", "a.b#2.0.0", "c.d#1.0.0",
        "hl7.fhir.r4.examples#4.0.1",
    ];
    const TYPES: [&str; 3] = ["CodeSystem", "ValueSet", "StructureDefinition"];

    fn entry(r: &mut Random, n: usize) -> Entry {
        // Named one by one, because the package keeps a field to itself.
        let mut e = Entry::default();
        e.file = format!("{n}.json");
        e.resource_type = TYPES[r.below(3)].into();
        e.id = r.pick(&IDS);
        e.url = r.pick(&URLS);
        e.version = r.pick(&VERSIONS);
        e.supplements = r.pick(&["", "", "", "http://a", "http://b|1.0"]);
        e.content = r.pick(&["", "complete", "fragment", "not-present"]);
        e.derivation = r.pick(&["", "specialization", "constraint"]);
        e
    }

    /// Packages and resources in some order, and an index of all of them for each type.
    fn some(r: &mut Random) -> (Catalog, HashMap<&'static str, Index<Place>>) {
        let mut catalog = Catalog::default();
        let mut whole: HashMap<&'static str, Index<Place>> = HashMap::new();
        let mut packages: Vec<&str> = PACKAGES.to_vec();
        for layer in 0..2 + r.below(6) as u32 {
            // What was asked before does not change later answers, nor does what is added to a copy.
            if r.below(2) == 0 {
                TYPES.iter().for_each(|t| drop(catalog.list(t)));
                drop((catalog.supplements("http://a"), catalog.versions("CodeSystem", "http://a")));
                let own = Own { node: Arc::new(crate::tree::object()), structure: None };
                let mut item = Item::new(Arc::new(own));
                (item.url, item.supplements) = (Some("http://a".into()), Some("http://a".into()));
                let mut copy = catalog.clone();
                copy.add("CodeSystem", item);
                assert!(copy.versions("CodeSystem", "http://a").contains(&Place { layer, at: 0 }));
            }
            if r.below(3) == 0 {
                let mut e = entry(r, 0);
                // Often the same, because then the later one replaces the earlier.
                if r.below(2) == 0 {
                    (e.resource_type, e.url, e.version) = ("CodeSystem".into(), Some("http://a".into()), Some("1.0.0".into()));
                }
                let kind = *TYPES.iter().find(|t| **t == e.resource_type).unwrap();
                let own = Arc::new(Own { node: Arc::new(crate::tree::object()), structure: None });
                let mut item = Item::new(own);
                (item.url, item.id, item.version) = (e.url, e.id, e.version);
                (item.supplements, item.content) = (e.supplements, e.content);
                whole.entry(kind).or_default().add(item.clone().with_source(Place { layer, at: 0 }));
                catalog.add(kind, item);
                continue;
            }
            let name = packages.remove(r.below(packages.len()));
            let (id, version) = name.split_once('#').unwrap();
            let info = PackageInfo { id: id.into(), version: version.into(), date: r.pick(&["", "2020", "2021"]), ..Default::default() };
            let mut package = Package::default();
            package.info = info.clone();
            package.entries = (0..r.below(12)).map(|n| entry(r, n)).collect();
            let (info, master) = (Arc::new(info), id == "hl7.fhir.r4.core");
            for (at, e) in package.entries.iter().enumerate() {
                let kind = *TYPES.iter().find(|t| **t == e.resource_type).unwrap();
                let place = Place { layer, at: at as u32 };
                whole.entry(kind).or_default().add(Item::from_entry(e, info.clone(), master, place));
            }
            catalog.add_package(Arc::new(package), info, master);
        }
        (catalog, whole)
    }

    /// Every question gets the answer of one index with everything in it.
    #[test]
    fn agrees_with_an_index_of_everything() {
        for seed in 0..400 {
            let (catalog, whole) = some(&mut Random(seed));
            let scopes = [vec![], vec!["a.b#1.0.0".to_string()], vec!["c.d#1.0.0".into(), "hl7.terminology#7.1.0".into()]];
            let keys = URLS.iter().chain(&IDS).copied();
            let longer = ["http://a|1.0|2.0.0", "http://a|1.0.0", "a.b#1.0.0:http://a", "a.b#2.0.0:http://a|1.0", "nothing", "http://a|"];
            for key in keys.chain(longer) {
                for (kind, index) in &whole {
                    assert_eq!(catalog.has(kind, key), index.has(key), "{seed} {kind} {key}");
                    let places = |i: &mut dyn Iterator<Item = &Item<Place>>| i.map(|i| i.source).collect::<Vec<_>>();
                    assert_eq!(catalog.versions(kind, key), places(&mut index.versions(key)), "{seed} {kind} {key}");
                    let registered = catalog.registered(key).into_iter().filter(|(t, _)| t == kind).map(|(_, p)| p);
                    assert_eq!(registered.collect::<Vec<_>>(), index.registered(key).copied().collect::<Vec<_>>(), "{seed} {kind} {key}");
                    for version in VERSIONS.iter().copied().chain(["1", "1.x", "*", "2.0"]) {
                        let version = Some(version).filter(|v| !v.is_empty());
                        for scope in &scopes {
                            let wanted = index.resolve(key, version, scope).map(|i| index.item(i).source);
                            assert_eq!(catalog.resolve(kind, key, version, scope), wanted, "{seed} {kind} {key} {version:?} {scope:?}");
                        }
                    }
                }
                let types: BTreeSet<&str> = whole.iter().filter(|(_, i)| i.has(key)).map(|(t, _)| *t).collect();
                assert_eq!(catalog.types_with(key), types);
            }
            for (kind, index) in &whole {
                assert_eq!(*catalog.list(kind), index.iter().map(|i| i.source).collect::<Vec<_>>(), "{seed} {kind}");
            }
            for system in ["http://a", "http://b|1.0", "x"] {
                let wanted: Vec<Place> = whole.get("CodeSystem").into_iter().flat_map(|i| i.supplements_for(system)).map(|i| i.source).collect();
                assert_eq!(catalog.supplements(system), wanted, "{seed} {system}");
            }
        }
    }
    type Question = Box<dyn Fn(&Catalog) -> String + Sync>;

    fn questions() -> Vec<Question> {
        let mut all: Vec<Question> = Vec::new();
        for t in TYPES {
            all.push(Box::new(move |c| format!("{t} {:?}", c.list(t))));
            for key in URLS.into_iter().chain(["http://a|1.0|2.0.0", "nothing", "j"]) {
                all.push(Box::new(move |c| format!("{t} {key} {} {:?}", c.has(t, key), c.versions(t, key))));
                for version in [None, Some("1.0"), Some("1.x"), Some("4.0.1")] {
                    all.push(Box::new(move |c| format!("{t} {key} {version:?} {:?}", c.resolve(t, key, version, &["a.b#1.0.0".into()]))));
                }
            }
        }
        for key in URLS {
            all.push(Box::new(move |c| format!("{key} {:?} {:?}", c.registered(key), c.types_with(key))));
            all.push(Box::new(move |c| format!("{key} {:?}", c.supplements(key))));
        }
        all
    }

    /// Indexes are made when somebody asks, and kept. Who else has asked, and what, changes no answer.
    #[test]
    fn answers_do_not_depend_on_earlier_questions() {
        let questions = questions();
        for seed in 0..60 {
            let mut r = Random(seed);
            let (catalog, _) = some(&mut r);
            let unasked = || Catalog { answers: Arc::default(), ..catalog.clone() };
            let wanted: Vec<String> = questions.iter().map(|q| q(&unasked())).collect();
            let mut order = || {
                let mut order: Vec<usize> = (0..questions.len()).collect();
                (1..order.len()).for_each(|i| order.swap(i, r.below(i + 1)));
                order
            };
            let check = |c: &Catalog, order: Vec<usize>| order.into_iter().for_each(|q| assert_eq!(questions[q](c), wanted[q], "{seed}"));
            for _ in 0..3 {
                check(&unasked(), order());
            }
            // Four at once, two of them with a copy.
            let (shared, orders) = (unasked(), [order(), order(), order(), order()]);
            std::thread::scope(|s| {
                for (i, order) in orders.into_iter().enumerate() {
                    let (check, shared) = (&check, &shared);
                    s.spawn(move || if i < 2 { check(shared, order) } else { check(&shared.clone(), order) });
                }
            });
        }
    }
}
