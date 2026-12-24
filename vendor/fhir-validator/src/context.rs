//! Everything the validator knows: loaded packages, and lookups of resources and types in them.
//!
//! Structures are fetched with a snapshot, which is generated if it is missing. If that fails, the
//! structure has an empty snapshot and `generated` says why.

use crate::catalog::{Catalog, Content as Held, Own, Place};
use crate::chain::chain;
use crate::timezone::TimeZone;
use crate::convert::{self, Release};
use crate::definitions::{is_absolute_url, type_url, Outline, SdKind, StructureDefinition, Traits, FHIR_SD};
use crate::element::PropertyCache;
use crate::json::{self, Node};
use crate::msg;
use crate::package::{Entry, Package, PackageInfo};
use crate::registry::Item;
use crate::snapshot::xver::CrossVersion;
use crate::snapshot::{is_faulty, Session, UncheckedBinding};
use crate::tree;
use crate::validator::typed;
use crate::version;
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};

/// A resource and the package it came from, which decides how its references resolve.
#[derive(Debug, Clone)]
pub struct Resource {
    pub node: Arc<Node>,
    pub package: Option<Arc<PackageInfo>>,
}

/// Java only takes `id` and `id#version` for a package if the id has a dot in it.
pub fn check_reference(reference: &str) -> Result<(), String> {
    let (id, version) = reference.split_once('#').map_or((reference, None), |(i, v)| (i, Some(v)));
    let part = |s: &str, more: &str| !s.is_empty() && s.chars().all(|c| c.is_ascii_alphanumeric() || more.contains(c));
    let valid = id.starts_with(|c: char| c.is_ascii_alphabetic())
        && id.contains('.')
        && id.split('.').all(|p| part(p, "_-"))
        && version.is_none_or(|v| v.split('.').all(|p| part(p, "_-$")));
    if valid { Ok(()) } else { Err(format!("Unable to find/resolve/read -ig {reference}")) }
}

/// A context can be cloned cheaply and extended without affecting the original, so one set of core
/// definitions serves many validations. It can also [grow](Context::grow) while it is in use.
pub struct Context {
    /// FHIR version of the core package, such as `4.0.1`.
    pub version: String,
    /// Take cross-version extensions from published packages, not from the lists of elements in
    /// each version.
    pub use_cross_version_packages: bool,
    /// The time zone of dates that have none, wherever they are compared. Java takes that of the machine it runs on;
    /// here it is UTC unless this is set.
    pub time_zone: TimeZone,
    first: Generation,
    growing: Mutex<()>,
    made: Mutex<Made>,
}

/// The content at one time, and what came after. What was borrowed from it stays valid when the context
/// grows, because no generation is dropped before the context is.
struct Generation {
    content: Content,
    later: OnceLock<Box<Generation>>,
}

#[derive(Clone, Default)]
struct Content {
    packages: Vec<Arc<Package>>,
    catalog: Catalog,
    /// What came from a terminology server and not from a package. Java puts it with the rest.
    found: Vec<Arc<Node>>,
    /// ImplementationGuides whose global profiles apply: those that were loaded as files, or like files.
    guides: Vec<Arc<Node>>,
    /// Child properties already worked out, for `element::Property::children`.
    properties: Arc<PropertyCache>,
    /// Replaced when anything is added, since results may depend on it.
    derived: Arc<Derived>,
}

impl Clone for Context {
    fn clone(&self) -> Context {
        Context {
            version: self.version.clone(),
            use_cross_version_packages: self.use_cross_version_packages,
            time_zone: self.time_zone,
            first: Generation::new(self.now().clone()),
            growing: Mutex::default(),
            made: Mutex::new(Made { missed: HashSet::new(), first_missed: HashSet::new(), ..self.made().clone() }),
        }
    }
}

impl Generation {
    fn new(content: Content) -> Generation {
        Generation { content, later: OnceLock::new() }
    }
}

/// What has been worked out from the current content.
#[derive(Default)]
struct Derived {
    types: OnceLock<Types>,
    scopes: Mutex<HashMap<String, Arc<Vec<String>>>>,
    /// Structures with generated snapshots, by the address of the structure without one.
    generated: Mutex<HashMap<usize, Generated>>,
    seen: Mutex<Seen>,
    /// The first structure with each identifier.
    identified: OnceLock<HashMap<String, Place>>,
    cross_version_paths: Mutex<HashMap<String, Option<Arc<Node>>>>,
    cross_version_definitions: Mutex<HashMap<String, (Option<Arc<StructureDefinition>>, Needed)>>,
}

impl Derived {
    /// A copy of what only depends on packages, types and bases.
    fn of_packages_and_types(&self) -> Derived {
        Derived {
            types: self.types.clone(),
            scopes: Mutex::new(self.scopes.lock().unwrap().clone()),
            seen: Mutex::new(self.seen.lock().unwrap_or_else(|e| e.into_inner()).clone()),
            identified: self.identified.clone(),
            cross_version_paths: Mutex::new(self.cross_version_paths.lock().unwrap().clone()),
            ..Derived::default()
        }
    }
}

#[derive(Clone)]
struct Generated {
    /// Kept alive, so that its address stays its own.
    _raw: Arc<StructureDefinition>,
    done: Arc<StructureDefinition>,
    needed: Needed,
}

/// The addresses of structures whose snapshots were needed to find something out, without those that these needed in turn.
/// Who finds it already done has needed all of them as well.
pub(crate) type Needed = Arc<[usize]>;

/// Which snapshots Java would have made by now. It keeps them in the structures, and in one place it matters whether there
/// is one. Copies of a context share those that were made, whoever needed them, so what matters is noted for each copy.
#[derive(Clone, Default)]
struct Made {
    structures: HashSet<usize>,
    /// Now and then Java makes all at once. Everything that comes before this place was there the last time.
    before: Place,
    /// Up to where that was done here too.
    completed: Place,
    /// Structures whose snapshots Java has made, and for which that was not done here yet, by their addresses. Which
    /// others these need is only known then.
    wanted: HashMap<usize, Arc<StructureDefinition>>,
    /// Those that were looked at and had none, with their places. Not for copies.
    missed: HashSet<(usize, Place)>,
    /// Java has asked everything before this place for the first element of its snapshot, which makes an empty one where
    /// there is none.
    first_asked: Place,
    /// Structures without a snapshot that were not asked yet when it mattered. Not for copies.
    first_missed: HashSet<Place>,
}

thread_local! {
    /// What is needed for each of the things that are being found out.
    static NEEDED: RefCell<Vec<HashSet<usize>>> = const { RefCell::new(Vec::new()) };
}

/// What the structures that were looked at so far say. Those who look for something go on from here, and only as far as they
/// need to.
#[derive(Clone, Default)]
struct Seen {
    /// The URLs of the bases of all, without versions.
    bases: Names,
    /// The types that those of core packages define or constrain.
    core_types: Names,
}

#[derive(Clone, Default)]
struct Names {
    /// The structures that nobody has looked at, the next one last.
    left: Option<Vec<Place>>,
    found: HashSet<String>,
}

/// A type that is defined, and where. The definition need not have been read.
#[derive(Clone)]
pub struct Type {
    pub outline: Arc<Outline>,
    place: Place,
}

/// Types defined by what is loaded.
#[derive(Clone, Default)]
struct Types {
    /// In the order they were loaded.
    all: Vec<Type>,
    by_name: HashMap<String, Vec<usize>>,
    primitives: HashSet<String>,
    data_types: HashSet<String>,
    /// Types of the resources that content can be of.
    concrete: HashSet<String>,
    /// Names of all kinds of resource, sorted.
    resources: Vec<String>,
}

impl Types {
    /// Takes in a structure that was loaded after all others here.
    fn add(&mut self, context: &Context, place: Place) {
        // Profiles are most of what there is, so avoid reading them.
        if context.now().catalog.derivation(place) == Some("constraint") {
            return;
        }
        let Some(outline) = context.outline(place).filter(|o| !o.constraint) else { return };
        if !outline.name.is_empty() && outline.kind == SdKind::Resource && outline.has_derivation {
            if let Err(at) = self.resources.binary_search(&outline.name) {
                self.resources.insert(at, outline.name.clone());
            }
        }
        if outline.kind == SdKind::Resource && !outline.is_abstract && outline.is_specialization {
            self.concrete.insert(outline.type_name.clone());
        }
        if context.now().catalog.content(place).info().is_some_and(|p| p.is_examples()) {
            return;
        }
        if outline.kind == SdKind::Primitive {
            self.primitives.insert(outline.type_name.clone());
        } else if outline.kind == SdKind::Complex {
            self.data_types.insert(outline.type_name.clone());
        }
        if is_absolute_url(&outline.type_name) {
            self.by_name.entry(outline.type_tail().to_string()).or_default().push(self.all.len());
        }
        self.by_name.entry(outline.type_name.clone()).or_default().push(self.all.len());
        self.all.push(Type { outline, place });
    }
}

const PRIMITIVES: [&str; 21] = [
    "boolean", "integer", "integer64", "string", "decimal", "uri", "base64Binary", "instant",
    "date", "dateTime", "time", "code", "oid", "id", "markdown", "unsignedInt", "positiveInt",
    "uuid", "xhtml", "url", "canonical",
];

const DATA_TYPES: [&str; 29] = [
    "Address", "Age", "Annotation", "Attachment", "CodeableConcept", "Coding", "ContactPoint",
    "Count", "Distance", "Duration", "HumanName", "Identifier", "Money", "Period", "Quantity",
    "Range", "Ratio", "Reference", "SampledData", "Signature", "Timing", "ContactDetail",
    "Contributor", "DataRequirement", "Expression", "ParameterDefinition", "RelatedArtifact",
    "TriggerDefinition", "UsageContext",
];

/// Resource types in the order Java searches them for a canonical URL of any type.
const CANONICAL_TYPES: [&str; 16] = [
    "StructureDefinition", "ImplementationGuide", "CapabilityStatement", "Measure", "Library",
    "ValueSet", "CodeSystem", "NamingSystem", "OperationDefinition", "SearchParameter",
    "PlanDefinition", "ConceptMap", "StructureMap", "ActorDefinition", "Requirements",
    "Questionnaire",
];

/// The types that Java's classes for R6 treat as definitions. It does not know the URL of any other.
pub(crate) const WITH_URL: [&str; 30] = [
    "ActivityDefinition", "ActorDefinition", "CapabilityStatement", "CodeSystem", "CompartmentDefinition", "ConceptMap",
    "DeviceDefinition", "EventDefinition", "Evidence", "EvidenceVariable", "ExampleScenario", "GraphDefinition", "Group",
    "ImplementationGuide", "Library", "Measure", "MessageDefinition", "NamingSystem", "OperationDefinition",
    "PlanDefinition", "Questionnaire", "Requirements", "SearchParameter", "StructureDefinition", "StructureMap",
    "SubscriptionTopic", "TerminologyCapabilities", "TestPlan", "TestScript", "ValueSet",
];

/// SPDX licences, which Java adds to every context in place of the copy in core packages.
const LICENSES: &str = include_str!("../resources/spdx.json");

/// The package that a structure is from. One that was added again without its package still knows it.
fn package_of<'c>(content: &Held<'c>) -> Option<&'c PackageInfo> {
    match content {
        Held::Packaged { info, .. } => Some(info),
        Held::Own { own, .. } => own.structure.as_ref().and_then(|sd| sd.package.as_deref()),
    }
}

fn split_version(reference: &str) -> (&str, Option<&str>) {
    let (url, version) = match reference.rsplit_once('|') {
        Some((u, v)) => (u, Some(v)),
        None => (reference, None),
    };
    (url.split('#').next().unwrap_or(url), version)
}

impl Context {
    pub fn new(core: Arc<Package>) -> Context {
        let mut context = Context {
            version: core.info.version.clone(),
            use_cross_version_packages: false,
            time_zone: TimeZone::default(),
            first: Generation::new(Content::default()),
            growing: Mutex::default(),
            made: Mutex::default(),
        };
        context.load_package(core, true);
        if context.structure_raw(&type_url("Base"), None).is_none() {
            context.register(base_definition(&context.version));
        }
        if let Ok(licenses) = json::parse(LICENSES) {
            context.register(licenses);
        }
        context
    }

    /// The latest content.
    fn now(&self) -> &Content {
        let mut g = &self.first;
        while let Some(later) = g.later.get() {
            g = later;
        }
        &g.content
    }

    fn now_mut(&mut self) -> &mut Content {
        let mut g = &mut self.first;
        while g.later.get().is_some() {
            g = g.later.get_mut().expect("just seen");
        }
        &mut g.content
    }

    /// The latest content, without what was worked out from it.
    fn changed(&mut self) -> &mut Content {
        let now = self.now_mut();
        now.properties = Arc::default();
        now.derived = Arc::default();
        now
    }

    /// Adds a resource that is in no package. What was worked out about packages stays. What was worked out about
    /// structures needs no more than to take it in, if it comes last and leaves everything else in its place.
    fn add_own(&mut self, resource_type: &str, own: Own) {
        let known = Arc::try_unwrap(std::mem::take(&mut self.now_mut().derived)).unwrap_or_else(|shared| shared.of_packages_and_types());
        let now = self.changed();
        let place = now.catalog.end();
        let is_last = now.catalog.add(resource_type, item_for(own));
        // The rest depends on everything.
        let Derived { scopes, types, seen, identified, cross_version_paths, .. } = known;
        let mut known = Derived { scopes, types, seen, identified, cross_version_paths, ..Derived::default() };
        if resource_type == "StructureDefinition" && !is_last {
            (known.types, known.seen, known.identified) = Default::default();
        } else if resource_type == "StructureDefinition" {
            if let Some(types) = known.types.get_mut() {
                types.add(self, place);
            }
            if let Some(first) = known.identified.get_mut() {
                self.note_identifiers(place, first);
            }
            let seen = known.seen.get_mut().unwrap_or_else(|e| e.into_inner());
            for left in [&mut seen.bases.left, &mut seen.core_types.left].into_iter().flatten() {
                left.push(place);
            }
        }
        self.now_mut().derived = Arc::new(known);
    }

    /// Which content this is: another number after each change, for whoever remembers what was found.
    pub fn generation(&self) -> usize {
        self.now() as *const Content as usize
    }

    /// Adds to a context that others are using. They see all of the change, or nothing yet. If it fails,
    /// what it has added until then stays, as in Java.
    pub fn grow<T>(&self, change: impl FnOnce(&mut Context) -> Result<T, String>) -> Result<T, String> {
        // Others may wait for the lock.
        crate::budget::apart(|| self.grow_alone(change))
    }

    fn grow_alone<T>(&self, change: impl FnOnce(&mut Context) -> Result<T, String>) -> Result<T, String> {
        let _one = self.growing.lock().unwrap();
        let mut copy = self.clone();
        let before = copy.now().derived.clone();
        let result = change(&mut copy);
        if !Arc::ptr_eq(&before, &copy.now().derived) {
            // Java keeps the snapshot in the structure, so what is loaded later does not change it.
            let generated = Mutex::new(before.generated.lock().unwrap().clone());
            let known = Arc::try_unwrap(std::mem::take(&mut copy.now_mut().derived)).unwrap_or_default();
            copy.now_mut().derived = Arc::new(Derived { generated, ..known });
        }
        let mut last = &self.first;
        while let Some(later) = last.later.get() {
            last = later;
        }
        let _ = last.later.set(Box::new(Generation::new(copy.now().clone())));
        result
    }

    /// Whether anything was added while the context was in use.
    pub fn has_grown(&self) -> bool {
        self.first.later.get().is_some()
    }

    /// Adds a value set or code system that a terminology server has, for everyone who uses this context.
    pub fn add_found(&self, node: Arc<Node>) {
        let resource_type = node.str_at("resourceType").unwrap_or_default().to_string();
        let item = item_for(Own { node: node.clone(), structure: None });
        // Definitions of types do not change, so what was worked out from them stays.
        let _ = self.grow(|c| {
            let now = c.now_mut();
            now.catalog.add(&resource_type, item);
            now.found.push(node);
            Ok(())
        });
    }

    /// Whether a resource came from a terminology server.
    pub fn is_found(&self, node: &Arc<Node>) -> bool {
        self.now().found.iter().any(|n| Arc::ptr_eq(n, node))
    }

    pub(crate) fn properties(&self) -> &PropertyCache {
        &self.now().properties
    }

    /// Whether a package is loaded, by `id#version`.
    pub fn is_loaded(&self, vid: &str) -> bool {
        self.now().packages.iter().any(|p| p.info.vid() == vid)
    }

    pub fn packages(&self) -> impl Iterator<Item = &PackageInfo> {
        self.now().packages.iter().map(|p| &p.info)
    }

    /// The types of the resources that Java loads from packages.
    pub const LOADED: [&str; 12] = [
        "CapabilityStatement", "Conformance", "StructureDefinition", "ValueSet", "CodeSystem", "SearchParameter", "OperationDefinition",
        "Questionnaire", "ConceptMap", "StructureMap", "NamingSystem", "ImplementationGuide",
    ];

    /// How many resources of a package Java loads, by `id#version`. Those of some types have no use for it.
    pub fn count_of(&self, vid: &str) -> usize {
        let package = self.now().packages.iter().find(|p| p.info.vid() == vid);
        package.map_or(0, |p| p.entries.iter().filter(|e| Context::LOADED.contains(&e.resource_type.as_str())).count())
    }

    /// The packages themselves, in the order in which they were loaded.
    pub(crate) fn used_packages(&self) -> impl Iterator<Item = Arc<Package>> + '_ {
        self.now().packages.iter().cloned()
    }

    /// Bytes that were needed for what was worked out from the content, roughly.
    pub fn derived_size(&self) -> usize {
        let now = self.now();
        let generated = now.derived.generated.lock().unwrap();
        let elements: usize = generated.values().map(|g| g.done.snapshot.len()).sum();
        let crossing = now.derived.cross_version_definitions.lock().unwrap().len();
        elements * 3000 + crossing * 200 + now.properties.lock().unwrap().len() * 5000 + now.catalog.size()
    }

    /// A context with the same content that has worked out nothing yet.
    pub fn renewed(&self) -> Context {
        let mut copy = self.clone();
        copy.changed();
        copy
    }

    /// Adds a package's definitions. A master package defines the types of this context.
    pub fn load_package(&mut self, package: Arc<Package>, master: bool) {
        if self.now().packages.iter().any(|p| p.info.vid() == package.info.vid()) {
            return;
        }
        let info = Arc::new(package.info.clone());
        let is_core = version::is_core_package(&info.id);
        let has_guide = package.entries.iter().any(|e| e.resource_type == "ImplementationGuide");
        self.now_mut().catalog.add_package(package.clone(), info.clone(), master);
        if !has_guide && !is_core {
            if let Some(guide) = make_guide(&info) {
                let mut item = item_for(Own { node: Arc::new(guide), structure: None });
                item.package = Some(info);
                self.now_mut().catalog.add("ImplementationGuide", item);
            }
        }
        self.changed().packages.push(package);
    }

    /// Adds a package after those it depends on, as `IgLoader.loadIg` does. `find` gets a package by
    /// `id#version`, or `id` for the current one.
    pub fn load_guide(
        &mut self,
        reference: &str,
        find: &dyn Fn(&str) -> Result<Arc<Package>, String>,
    ) -> Result<(), String> {
        self.load_guide_package(find(reference)?, find)
    }

    /// As `load_guide`, for a package that is at hand.
    pub fn load_guide_package(
        &mut self,
        package: Arc<Package>,
        find: &dyn Fn(&str) -> Result<Arc<Package>, String>,
    ) -> Result<(), String> {
        self.load_guide_within(package, find, &mut Vec::new())
    }

    fn load_guide_within(
        &mut self,
        package: Arc<Package>,
        find: &dyn Fn(&str) -> Result<Arc<Package>, String>,
        loading: &mut Vec<String>,
    ) -> Result<(), String> {
        let vid = package.info.vid();
        if loading.contains(&vid) {
            return Err(format!("The dependencies of {vid} are circular"));
        }
        if version::is_core_package(&package.info.id) {
            return Err(format!("Loading {vid} beside another core package is not supported"));
        }
        loading.push(vid);
        for dependency in &package.info.dependencies {
            let is_loaded = self.now().packages.iter().any(|p| p.info.vid() == *dependency);
            if !is_loaded && !version::is_core_package(dependency) {
                check_reference(dependency)?;
                self.load_guide_within(find(dependency)?, find, loading)?;
            }
        }
        loading.pop();
        self.check_nameless(&package)?;
        self.load_package(package, false);
        Ok(())
    }

    /// Java reads the resources of a package when they are needed, but those without an id at once. One that its typed parser
    /// refuses then ends the loading. Only its parser for the version of this context is known here.
    fn check_nameless(&self, package: &Package) -> Result<(), String> {
        if Release::of(&package.info.fhir_version) != Release::of(&self.version) {
            return Ok(());
        }
        for entry in package.entries.iter().filter(|e| e.id.is_none()) {
            let Some(data) = package.data(&entry.file) else { continue };
            let Err(e) = typed::read_definition(self, &crate::utf8::decode(&data), false) else { continue };
            // Faults of dates are not among those that Java adds the place to.
            if e.starts_with("Invalid date/time format") {
                return Err(e);
            }
            return Err(msg!("Error_reading__from_package__", &entry.file, &package.info.id, &package.info.version, e));
        }
        Ok(())
    }

    /// Reads a definition from a JSON or XML file, as its name says, without adding it.
    pub fn read_definition(&self, name: &str, text: &str) -> Result<Node, String> {
        let node = match name.contains(".json") {
            true => json::parse(text),
            false => convert::xml::read(text, self),
        };
        node.map_err(|e| format!("{name}: {e}"))
    }

    /// Adds a resource, written for this context's FHIR version, that does not come from a package.
    pub fn add_resource(&mut self, resource: Node) -> Result<(), String> {
        let version = self.version.clone();
        self.add_resource_of(resource, &version)
    }

    /// Adds a resource written for another FHIR version.
    pub fn add_resource_of(&mut self, resource: Node, version: &str) -> Result<(), String> {
        self.register(convert::to_current(resource, version)?);
        Ok(())
    }

    /// Makes a definition available that a user gave, written for a FHIR version. Anything else is ignored: nothing
    /// can refer to it by URL.
    pub fn add_definition_of(&mut self, resource: Node, version: &str) -> Result<(), String> {
        // Some definitions only have a URL in later versions, and an extension for it until then.
        let resource = convert::definition_to_current(resource, version)?;
        let is_known = resource.str_at("resourceType").is_some_and(|t| WITH_URL.contains(&t));
        if is_known && resource.str_at("url").is_some() {
            self.register(resource);
        }
        Ok(())
    }

    /// The same for one that was named to be loaded. The global profiles of an ImplementationGuide apply then, and as in
    /// Java it is also there under the canonical URL of the guide as a whole.
    pub fn add_named_definition_of(&mut self, resource: Node, version: &str) -> Result<(), String> {
        let as_whole = match (resource.str_at("resourceType"), resource.str_at("url")) {
            (Some("ImplementationGuide"), Some(url)) => Some(url.split_once("/ImplementationGuide/").map(|(base, _)| tree::string(base))),
            _ => None,
        };
        let guide = as_whole.is_some().then(|| convert::definition_to_current(resource.clone(), version)).transpose()?;
        self.add_definition_of(resource, version)?;
        if let Some(mut guide) = guide {
            self.apply_globals_of(guide.clone());
            if let Some(base) = as_whole.flatten() {
                tree::set(&mut guide, "url", base);
                self.register(guide);
            }
        }
        Ok(())
    }

    /// The global profiles of this ImplementationGuide apply from now on.
    pub fn apply_globals_of(&mut self, guide: Node) {
        self.changed().guides.push(Arc::new(guide));
    }

    /// The ImplementationGuides whose global profiles apply.
    pub fn guides(&self) -> &[Arc<Node>] {
        &self.now().guides
    }

    fn register(&mut self, resource: Node) {
        if resource.str_at("resourceType") == Some("StructureDefinition") {
            return self.add_structure(StructureDefinition::read(resource, None));
        }
        let resource_type = resource.str_at("resourceType").unwrap_or_default().to_string();
        self.add_own(&resource_type, Own { node: Arc::new(resource), structure: None });
    }

    /// Adds a structure that has been read, and perhaps given a snapshot, already.
    pub fn add_structure(&mut self, structure: StructureDefinition) {
        let node = Arc::new(structure.to_node());
        self.add_own("StructureDefinition", Own { node, structure: Some(Arc::new(structure)) });
    }

    /// Adds a structure that was found in the context, or elsewhere, as one of no package, while others are using the
    /// context. In Java it is the same object, so to add it twice changes nothing.
    pub fn add_again(&self, structure: &StructureDefinition) {
        let from = |s: &StructureDefinition| s.package.as_ref().map(|p| p.vid());
        let catalog = &self.now().catalog;
        let is_same = |p: Place| match catalog.content(p) {
            Held::Own { own, info: None } => own.structure.as_ref().is_some_and(|s| s.version == structure.version && from(s) == from(structure)),
            _ => false,
        };
        if catalog.versions("StructureDefinition", &structure.url).into_iter().any(is_same) {
            return;
        }
        let _ = self.grow(|c| {
            c.add_structure(structure.clone());
            Ok(())
        });
    }

    /// The package and its dependencies, transitively, in the order references should prefer them.
    /// Install a verified package directory before validation. The outer None preserves
    /// ordinary resolution, the inner None blocks fallback for a scoped tombstone.
    pub fn set_pack_route(&mut self, route: impl Fn(&str, &str, Option<&str>, Option<&str>) -> Option<Option<(usize, usize)>> + Send + Sync + 'static) {
        self.now_mut().catalog.pack_route = Some(Arc::new(route));
    }

    fn scope(&self, package: Option<&PackageInfo>) -> Arc<Vec<String>> {
        let Some(package) = package else { return Arc::default() };
        let vid = package.vid();
        if let Some(scope) = self.now().derived.scopes.lock().unwrap().get(&vid) {
            return scope.clone();
        }
        let mut scope: Vec<String> = vec![vid.clone()];
        let mut next = 0;
        while next < scope.len() {
            if let Some(p) = self.now().packages.iter().find(|p| p.info.vid() == scope[next]) {
                for d in &p.info.dependencies {
                    if !scope.contains(d) {
                        scope.push(d.clone());
                    }
                }
            }
            next += 1;
        }
        let scope = Arc::new(scope);
        self.now().derived.scopes.lock().unwrap().insert(vid, scope.clone());
        scope
    }

    fn resolve(
        &self,
        resource_type: &str,
        reference: &str,
        source: Option<&PackageInfo>,
    ) -> Option<Place> {
        // An id of something contained is not looked for here, also if there is a resource with an empty URL.
        if reference.starts_with('#') {
            return None;
        }
        let (url, version) = split_version(reference);
        self.now().catalog.resolve(resource_type, url, version, &self.scope(source))
    }

    fn structure(&self, place: Place) -> Option<Arc<StructureDefinition>> {
        match self.now().catalog.content(place) {
            Held::Own { own, .. } => own.structure.clone(),
            Held::Packaged { package, entry, info } => package.structure(&entry.file, Some(info)),
        }
    }

    /// What there is to know about a structure, without reading it if its package has that.
    fn outline(&self, place: Place) -> Option<Arc<Outline>> {
        match self.now().catalog.content(place) {
            Held::Own { own, .. } => own.structure.as_ref().map(|sd| Arc::new(sd.outline())),
            Held::Packaged { package, entry, info } => package.outline(&entry.file, info),
        }
    }

    /// What a structure can be found by, without reading it if its package has that.
    fn traits(&self, place: Place) -> Option<Arc<Traits>> {
        match self.now().catalog.content(place) {
            Held::Own { own, .. } => own.structure.as_ref().map(|sd| Arc::new(sd.traits())),
            Held::Packaged { package, entry, info } => package.traits(&entry.file, info),
        }
    }

    fn resource(&self, place: Place) -> Option<Resource> {
        let held = self.now().catalog.content(place);
        let package = held.info().cloned();
        let (node, known) = match held {
            Held::Own { own, .. } => (own.node.clone(), own.structure.as_ref().and_then(|s| s.package.clone())),
            Held::Packaged { package, entry, .. } => (package.shared_definition(&entry.file)?, None),
        };
        // What was added again without its package still knows where it is from.
        Some(Resource { node, package: package.or(known) })
    }

    /// The places of all resources of a type.
    fn places(&self, resource_type: &str) -> impl Iterator<Item = Place> {
        let list = self.now().catalog.list(resource_type);
        (0..list.len()).map(move |i| list[i])
    }

    /// A structure as it was loaded: it may have no snapshot.
    pub fn structure_raw(
        &self,
        reference: &str,
        source: Option<&PackageInfo>,
    ) -> Option<Arc<StructureDefinition>> {
        self.structure(self.resolve("StructureDefinition", &type_url(reference), source)?)
    }

    /// The same, with its snapshot if one was made for it before.
    pub(crate) fn structure_so_far(&self, reference: &str) -> Option<Arc<StructureDefinition>> {
        let reference = type_url(reference);
        let (url, version) = split_version(&reference);
        let place = self.now().catalog.resolve("StructureDefinition", url, version, &self.scope(None))?;
        let raw = self.structure(place)?;
        let address = Arc::as_ptr(&raw) as usize;
        self.make_wanted();
        let mut made = self.made();
        if place < made.before || made.structures.contains(&address) {
            drop(made);
            return Some(self.completed(raw));
        }
        if !raw.has_snapshot() {
            made.missed.insert((address, place));
        }
        Some(raw)
    }

    fn make_wanted(&self) {
        let wanted = std::mem::take(&mut self.made().wanted);
        for raw in wanted.into_values() {
            self.completed(raw);
        }
    }

    fn made(&self) -> MutexGuard<'_, Made> {
        self.made.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Notes that Java makes the snapshots of all structures that are loaded by now (`ContextUtilities.allStructures`).
    /// Its command line and its server do so before they validate anything (`ValidationEngine.prepare`), other programs
    /// may not, and some checks do. Here they are still made when they are needed, or when somebody asks for the bindings
    /// in them.
    pub fn note_all_made(&self) {
        let end = self.now().catalog.end();
        self.made().before = end;
    }

    /// Notes that these snapshots were needed, and with them what they needed.
    pub(crate) fn note_needed(&self, structures: &[usize]) {
        NEEDED.with_borrow_mut(|n| n.last_mut().map(|n| n.extend(structures)));
        let mut made = self.made();
        // Who has noted one has noted what it needed.
        let mut new: Vec<usize> = structures.iter().copied().filter(|s| made.structures.insert(*s)).collect();
        if new.is_empty() {
            return;
        }
        let generated = self.now().derived.generated.lock().unwrap();
        while let Some(needed) = new.pop().map(|s| generated.get(&s)) {
            new.extend(needed.iter().flat_map(|g| g.needed.iter()).copied().filter(|s| made.structures.insert(*s)));
        }
    }

    /// Finds something out, and which snapshots that needs. Who asks notes these for himself.
    pub(crate) fn noting<T>(&self, find: impl FnOnce() -> T) -> (T, Needed) {
        /// One level, which also goes if `find` ends early.
        struct Level(usize);
        impl Level {
            fn take(&self) -> HashSet<usize> {
                NEEDED.with_borrow_mut(|n| n.drain(self.0.min(n.len())..).next().unwrap_or_default())
            }
        }
        impl Drop for Level {
            fn drop(&mut self) {
                self.take();
            }
        }
        let level = Level(NEEDED.with_borrow_mut(|n| {
            n.push(HashSet::new());
            n.len() - 1
        }));
        let found = find();
        (found, level.take().into_iter().collect())
    }

    /// Takes over which snapshots there are for those who used a copy of this one.
    pub fn accept_made(&self, copy: &Context) {
        let theirs = copy.made().clone();
        let mut made = self.made();
        made.before = made.before.max(theirs.before);
        made.completed = made.completed.max(theirs.completed);
        made.first_asked = made.first_asked.max(theirs.first_asked);
        made.structures.extend(theirs.structures);
        made.wanted.extend(theirs.wanted);
    }

    /// Whether there was no snapshot for those who used this copy of `now`, or no first element, where one is by now.
    pub fn has_missed_snapshots(&self, now: &Context) -> bool {
        let own = self.made();
        let is_asked = !own.first_missed.is_empty() && {
            let asked = now.made().first_asked;
            own.first_missed.iter().any(|place| *place < asked)
        };
        is_asked || !own.missed.is_empty() && {
            now.make_wanted();
            let now = now.made();
            own.missed.iter().any(|(address, place)| *place < now.before || now.structures.contains(address))
        }
    }

    pub(crate) fn completed(&self, raw: Arc<StructureDefinition>) -> Arc<StructureDefinition> {
        Session::new(self).with_snapshot(raw)
    }

    pub(crate) fn generated(&self, raw: &Arc<StructureDefinition>) -> Option<Arc<StructureDefinition>> {
        let address = Arc::as_ptr(raw) as usize;
        let known = self.now().derived.generated.lock().unwrap().get(&address).map(|g| g.done.clone())?;
        self.note_needed(&[address]);
        Some(known)
    }

    /// The replaced bindings in the snapshots that Java would have made by now, which nobody has checked.
    pub(crate) fn unchecked_bindings(&self) -> Vec<UncheckedBinding> {
        self.make_wanted();
        self.make_noted();
        let made = self.made().structures.clone();
        let generated = self.now().derived.generated.lock().unwrap();
        let done = generated.iter().filter(|(address, _)| made.contains(address)).filter_map(|(_, g)| g.done.generated.as_ref());
        let mut bindings: Vec<UncheckedBinding> = done.flat_map(|g| g.unchecked.clone()).collect();
        bindings.sort_by(|a, b| (&a.base, &a.derived).cmp(&(&b.base, &b.derived)));
        bindings
    }

    /// Makes the snapshots that were only noted so far.
    fn make_noted(&self) {
        let (first, end) = {
            let made = self.made();
            (made.completed, made.before)
        };
        for raw in self.places("StructureDefinition").filter(|p| (first..end).contains(p)).filter_map(|p| self.structure(p)) {
            self.completed(raw);
        }
        let mut made = self.made();
        made.completed = made.completed.max(end);
    }

    /// Records a result, unless another thread was first. Returns the one that is kept.
    pub(crate) fn set_generated(
        &self,
        raw: Arc<StructureDefinition>,
        done: Arc<StructureDefinition>,
        needed: Needed,
    ) -> Arc<StructureDefinition> {
        let address = Arc::as_ptr(&raw) as usize;
        let kept = {
            let mut generated = self.now().derived.generated.lock().unwrap();
            generated.entry(address).or_insert(Generated { _raw: raw, done, needed }).done.clone()
        };
        self.note_needed(&[address]);
        kept
    }

    /// Finds a structure by canonical URL (optionally `url|version`) or type name. References from
    /// `source` prefer the packages it depends on.
    pub fn fetch_structure(
        &self,
        reference: &str,
        source: Option<&PackageInfo>,
    ) -> Option<Arc<StructureDefinition>> {
        self.structure_raw(reference, source).map(|sd| self.completed(sd))
    }

    /// Finds a resource by type and canonical URL, optionally `url|version`. For a structure this
    /// gives its JSON; use `fetch_structure` to work with one.
    pub fn fetch_resource(
        &self,
        resource_type: &str,
        reference: &str,
        source: Option<&PackageInfo>,
    ) -> Option<Resource> {
        self.resource(self.resolve(resource_type, reference, source)?)
    }

    /// Finds a resource of any type by canonical URL.
    pub fn fetch_canonical(
        &self,
        reference: &str,
        source: Option<&PackageInfo>,
    ) -> Option<Resource> {
        let (url, _) = split_version(reference);
        let types = self.now().catalog.types_with(url);
        self.fetch_resource(CANONICAL_TYPES.iter().find(|t| types.contains(**t))?, reference, source)
    }

    /// All resources of a type, in the order they were added.
    pub fn resources<'c>(&'c self, resource_type: &str) -> impl Iterator<Item = Resource> + 'c {
        self.places(resource_type).filter_map(|p| self.resource(p))
    }

    /// Those of them that are from no package.
    pub(crate) fn resources_of_no_package<'c>(&'c self, resource_type: &str) -> impl Iterator<Item = Resource> + 'c {
        let is_loose = |p: &Place| self.now().catalog.content(*p).info().is_none();
        self.places(resource_type).filter(is_loose).filter_map(|p| self.resource(p)).filter(|r| r.package.is_none())
    }

    /// The code systems or naming systems with this business identifier, in the order they were added.
    pub fn identified<'c>(&'c self, resource_type: &str, value: &'c str) -> impl Iterator<Item = Resource> + 'c {
        let list = if resource_type == "NamingSystem" { "uniqueId" } else { "identifier" };
        let may_be = move |p: &Place| match self.now().catalog.content(*p) {
            Held::Packaged { package, entry, .. } => package.may_identify(&entry.file, value),
            Held::Own { .. } => true,
        };
        let has = move |r: &Resource| r.node.list(list).iter().any(|i| i.str_at("value") == Some(value));
        self.places(resource_type).filter(may_be).filter_map(|p| self.resource(p)).filter(has)
    }

    /// Every code system in the packages that can have this URN as its URL or in an identifier, in the order of loading, even
    /// if another package has the same version. The others are not read.
    pub(crate) fn packaged_systems<'c>(&'c self, urn: &'c str) -> impl Iterator<Item = Arc<Node>> + 'c {
        self.now().packages.iter().flat_map(move |p| {
            let may_be = move |e: &&Entry| e.url.as_deref() == Some(urn) || p.may_identify(&e.file, urn);
            let entries = p.entries.iter().filter(|e| e.resource_type == "CodeSystem").filter(may_be);
            entries.filter_map(|e| p.shared_definition(&e.file))
        })
    }

    /// All versions of a resource, oldest first.
    pub fn resource_versions(&self, resource_type: &str, url: &str) -> Vec<Resource> {
        self.versions(resource_type, url)
    }

    /// The versions known for a canonical URL, oldest first, without loading the resources.
    pub fn known_versions(&self, resource_type: &str, url: &str) -> Vec<String> {
        let catalog = &self.now().catalog;
        catalog.versions(resource_type, url).into_iter().filter_map(|p| catalog.version(p).map(str::to_string)).collect()
    }

    /// All structures as they were loaded, in the order they were added. Snapshots may be missing.
    pub fn structures(&self) -> impl Iterator<Item = Arc<StructureDefinition>> + '_ {
        self.places("StructureDefinition").filter_map(|p| self.structure(p))
    }

    /// Those of them whose package is meant. The others are not read.
    pub(crate) fn structures_of<'c>(
        &'c self,
        is_meant: impl Fn(Option<&PackageInfo>) -> bool + 'c,
    ) -> impl Iterator<Item = Arc<StructureDefinition>> + 'c {
        let meant = move |p: &Place| is_meant(package_of(&self.now().catalog.content(*p)));
        self.places("StructureDefinition").filter(meant).filter_map(|p| self.structure(p))
    }

    /// Whether a structure is based on this one.
    pub fn is_base(&self, url: &str) -> bool {
        let every = |_: Option<&PackageInfo>| true;
        self.see(|seen| &mut seen.bases, every, |t| t.base.as_ref(), url)
    }

    /// Whether a structure in a core package is for this type.
    pub fn is_core_type(&self, name: &str) -> bool {
        let is_core = |p: Option<&PackageInfo>| p.is_some_and(|p| p.id.starts_with("hl7.fhir.r"));
        self.see(|seen| &mut seen.core_types, is_core, |t| Some(&t.type_name), name)
    }

    /// The first structure with this value in an identifier.
    pub(crate) fn identified_structure(&self, value: &str) -> Option<Arc<StructureDefinition>> {
        let first = self.now().derived.identified.get_or_init(|| {
            let mut first = HashMap::new();
            self.places("StructureDefinition").for_each(|place| self.note_identifiers(place, &mut first));
            first
        });
        self.structure(*first.get(value)?)
    }

    fn note_identifiers(&self, place: Place, first: &mut HashMap<String, Place>) {
        for value in self.traits(place).iter().flat_map(|t| &t.identifiers) {
            first.entry(value.clone()).or_insert(place);
        }
    }

    /// Looks for a name in the traits of those structures whose package is meant.
    fn see(
        &self,
        names: impl Fn(&mut Seen) -> &mut Names,
        is_meant: impl Fn(Option<&PackageInfo>) -> bool,
        name_of: impl Fn(&Traits) -> Option<&String>,
        wanted: &str,
    ) -> bool {
        // What was seen belongs to these structures: `add_own` says what becomes of it when there is one more.
        let now = self.now();
        let mut seen = now.derived.seen.lock().unwrap_or_else(|e| e.into_inner());
        let Names { left, found } = names(&mut seen);
        let left = left.get_or_insert_with(|| {
            // The order does not matter for what is true in the end. Types come first, because they need not be read.
            let is_type = |p: &Place| now.catalog.derivation(*p) != Some("constraint");
            let (types, profiles): (Vec<Place>, Vec<Place>) = self.places("StructureDefinition").partition(is_type);
            profiles.into_iter().rev().chain(types.into_iter().rev()).collect()
        });
        while !found.contains(wanted) {
            let Some(&place) = left.last() else { return false };
            if is_meant(package_of(&now.catalog.content(place))) {
                found.extend(self.traits(place).as_deref().and_then(&name_of).cloned());
            }
            // Only now, so that none is left out if reading it fails for whoever comes first.
            left.pop();
        }
        true
    }

    /// Supplements to a code system, by the system's URL.
    pub fn supplements(&self, system: &str) -> Vec<Resource> {
        self.now().catalog.supplements(system).into_iter().filter_map(|p| self.resource(p)).collect()
    }

    /// Whether a resource is registered under exactly this key: `url`, or `url|version`.
    pub fn has(&self, resource_type: &str, key: &str) -> bool {
        self.now().catalog.has(resource_type, key)
    }

    /// Every version of a resource, oldest first.
    pub fn versions(&self, resource_type: &str, url: &str) -> Vec<Resource> {
        self.now().catalog.versions(resource_type, url).into_iter().filter_map(|p| self.resource(p)).collect()
    }

    /// The type, version and package of everything that was registered with a URL.
    pub fn registered<'c>(&'c self, url: &'c str) -> Vec<(&'c str, Option<&'c str>, Option<&'c PackageInfo>)> {
        let catalog = &self.now().catalog;
        let describe = |(t, p): (&'c str, Place)| (t, catalog.version(p), catalog.content(p).info().map(|i| &**i));
        catalog.registered(url).into_iter().map(describe).collect()
    }

    /// Finds a resource of any type, with its type. If it is a structure, Java makes its snapshot, whatever it is
    /// looked for.
    pub fn fetch_any(&self, reference: &str) -> Option<(&str, Resource)> {
        let found = self.fetch_any_raw(reference)?;
        if let Some(raw) = Some(reference).filter(|_| found.0 == "StructureDefinition").and_then(|r| self.structure_raw(r, None)) {
            if !raw.has_snapshot() {
                let address = Arc::as_ptr(&raw) as usize;
                let mut made = self.made();
                if !made.structures.contains(&address) {
                    made.wanted.insert(address, raw);
                }
            }
        }
        Some(found)
    }

    /// The same where Java leaves a structure as it is. If several types use the URL, Java's order of types decides, even
    /// if that type does not have the version.
    pub fn fetch_any_raw(&self, reference: &str) -> Option<(&str, Resource)> {
        const ORDER: [&str; 16] = [
            "StructureDefinition", "ImplementationGuide", "CapabilityStatement", "Measure",
            "Library", "ValueSet", "CodeSystem", "NamingSystem", "OperationDefinition",
            "SearchParameter", "PlanDefinition", "ConceptMap", "StructureMap", "ActorDefinition",
            "Requirements", "Questionnaire",
        ];
        if reference.starts_with('#') {
            return None;
        }
        let url = reference.rsplit_once('|').map_or(reference, |(u, _)| u);
        let url = url.split('#').next().unwrap_or(url);
        let catalog = &self.now().catalog;
        let types = catalog.types_with(url);
        // Those that are not in the list come last, by name. Java finds only those of its own lists by their ids, too.
        let has_url = |t: &&&str| !ORDER.contains(t) && !catalog.versions(t, url).is_empty();
        let found = ORDER.iter().find_map(|t| types.get(t)).or_else(|| types.iter().find(has_url))?;
        Some((found, self.fetch_resource(found, reference, None)?))
    }

    fn types(&self) -> &Types {
        self.now().derived.types.get_or_init(|| {
            let mut types = Types::default();
            self.places("StructureDefinition").for_each(|place| types.add(self, place));
            types
        })
    }

    /// Types, resources and logical models that are not profiles, in the order they were loaded.
    pub fn specializations(&self) -> impl Iterator<Item = &Type> {
        self.types().all.iter()
    }

    /// The invariants of a type of this context, if they are known without its definition: the keys and expressions in its
    /// snapshot. It has to be the one that its URL means.
    pub(crate) fn known_invariants(&self, found: &Type) -> Option<&[(String, Option<String>)]> {
        let is_meant = self.resolve("StructureDefinition", &type_url(&found.outline.url), None) == Some(found.place);
        match self.now().catalog.content(found.place) {
            Held::Packaged { package, entry, .. } if is_meant && !is_faulty(&found.outline.url) => package.invariants(&entry.file),
            _ => None,
        }
    }

    /// The definition of a type of this context, as it was loaded.
    pub fn definition_of(&self, found: &Type) -> Arc<StructureDefinition> {
        self.structure(found.place).expect("could be read when it was found")
    }

    /// The names of all kinds of resource, sorted.
    pub fn resource_names(&self) -> &[String] {
        &self.types().resources
    }

    /// Whether this is the name of a kind of resource. A loaded definition can have a name that is not its type: see `is_resource`.
    pub fn is_resource_name(&self, name: &str) -> bool {
        self.types().resources.binary_search_by(|r| r.as_str().cmp(name)).is_ok()
    }

    /// The definition of a type, as it was loaded. Fails if there are several and none is preferred.
    pub fn type_raw(&self, name: &str) -> Result<Option<Arc<StructureDefinition>>, String> {
        if is_absolute_url(name) {
            if let Some(sd) = self.structure_raw(name, None) {
                return Ok(Some(sd));
            }
        }
        let Some(found) = self.types().by_name.get(name) else { return Ok(None) };
        let found: Vec<&Type> = found.iter().map(|i| &self.types().all[*i]).collect();
        if let [only] = found.as_slice() {
            return Ok(Some(self.definition_of(only)));
        }
        let is_fhir = |t: &&Type| t.outline.url.starts_with(FHIR_SD) && t.outline.type_name == name;
        let fhir: Vec<&Type> = found.into_iter().filter(is_fhir).collect();
        match fhir.as_slice() {
            [] => Ok(None),
            [only] => Ok(Some(self.definition_of(only))),
            _ => self.preferred(&fhir).map(Some).ok_or_else(|| {
                let urls: Vec<String> = fhir.iter().map(|t| format!("StructureDefinition[{}]", t.outline.versioned_url())).collect();
                let name = if name.is_empty() { "null" } else { name };
                format!("Ambiguous type {name} ([{}]) (contact Grahame Grieve for investigation)", urls.join(", "))
            }),
        }
    }

    /// Several packages may define a type. If all agree on what an unversioned reference means, that
    /// is the definition.
    fn preferred(&self, found: &[&Type]) -> Option<Arc<StructureDefinition>> {
        let mut preferred: Option<Arc<StructureDefinition>> = None;
        let same = |a: &StructureDefinition, b: &StructureDefinition| {
            a.url == b.url && a.version == b.version
        };
        for t in found {
            let general = self.structure_raw(&t.outline.url, None)?;
            if preferred.as_ref().is_some_and(|p| !same(p, &general)) {
                return None;
            }
            preferred = Some(general);
        }
        let preferred = preferred?;
        let is_it = |t: &&&Type| t.outline.url == preferred.url && t.outline.version == preferred.version;
        found.iter().find(is_it).map(|t| self.definition_of(t))
    }

    /// The definition of a type, with a snapshot.
    pub fn fetch_type(&self, name: &str) -> Option<Arc<StructureDefinition>> {
        self.type_raw(name).ok().flatten().map(|sd| self.completed(sd))
    }

    /// Whether FHIR itself has a primitive type with this name.
    pub fn has_primitive(name: &str) -> bool {
        PRIMITIVES.contains(&name)
    }

    pub fn is_primitive(&self, name: &str) -> bool {
        PRIMITIVES.contains(&name) || self.types().primitives.contains(name) || self.is_address_of(name, SdKind::Primitive)
    }

    /// Whether this is the URL of a structure of this kind, and be it a profile.
    fn is_address_of(&self, url: &str, kind: SdKind) -> bool {
        let is_url = is_absolute_url(url) && !url.starts_with("http://hl7.org/fhirpath/");
        is_url && self.structure_raw(url, None).is_some_and(|sd| sd.kind == kind)
    }

    pub fn is_data_type(&self, name: &str) -> bool {
        DATA_TYPES.contains(&name) || self.types().data_types.contains(name) || self.is_address_of(name, SdKind::Complex)
    }

    pub fn is_resource(&self, name: &str) -> bool {
        // A definition from anywhere can say that a type is one of a resource.
        if self.types().concrete.contains(name) {
            return true;
        }
        let sd = self.structure_raw(&format!("{FHIR_SD}{name}"), None);
        sd.is_some_and(|sd| !sd.constraint && sd.kind == SdKind::Resource)
    }

    /// Whether `sd` is `ancestor` or is based on it.
    pub fn specializes(&self, sd: &Arc<StructureDefinition>, ancestor: &StructureDefinition) -> bool {
        chain(Some(sd.clone()), |sd| self.fetch_structure(sd.base.as_deref()?, sd.package.as_deref()))
            .any(|sd| sd.url == ancestor.url && sd.version == ancestor.version)
    }

    /// The structure whose content has this name in JSON, as extensions to other formats do.
    pub fn fetch_by_json_name(&self, name: &str) -> Option<Arc<StructureDefinition>> {
        let named = |sd: &Arc<StructureDefinition>| {
            sd.snapshot.first().is_some_and(|e| e.json_name.as_deref() == Some(name))
        };
        let may_be = |p: &Place| match self.now().catalog.content(*p) {
            Held::Packaged { package, entry, .. } => package.may_have_json_name(&entry.file),
            Held::Own { .. } => true,
        };
        let mut candidates = self.places("StructureDefinition").filter(may_be).filter_map(|p| Some((p, self.structure(p)?)));
        let found = candidates.find(|(_, sd)| named(sd));
        let end = found.as_ref().map_or_else(|| self.now().catalog.end(), |(place, _)| *place);
        let mut made = self.made();
        made.first_asked = made.first_asked.max(end);
        found.map(|(_, sd)| sd)
    }

    /// Whether a structure without a snapshot has an empty first element by now, because Java looked for a name there
    /// (`ContextUtilities.fetchByJsonName`).
    pub fn has_empty_element(&self, sd: &StructureDefinition) -> bool {
        // Java tries to make the snapshot at each use, and removes what there was if it fails late.
        if sd.generated.as_ref().is_some_and(|g| g.is_removed) {
            return false;
        }
        let place = self.now().catalog.resolve("StructureDefinition", &sd.url, sd.version.as_deref(), &self.scope(sd.package.as_deref()));
        let Some(place) = place else { return false };
        let mut made = self.made();
        let is_asked = place < made.first_asked;
        if !is_asked {
            made.first_missed.insert(place);
        }
        is_asked
    }

    /// Extensions for elements of other FHIR versions.
    pub fn xver(&self) -> CrossVersion<'_> {
        CrossVersion { context: self }
    }

    /// The elements of a FHIR version such as `5.0`, from the cross-version package.
    pub(crate) fn cross_version_paths(&self, version: &str) -> Option<Arc<Node>> {
        let mut known = self.now().derived.cross_version_paths.lock().unwrap();
        let read = || {
            let file = format!("other/xver-paths-{version}.json");
            let package = self.now().packages.iter().find(|p| p.has_file(&file))?;
            package.resource(&file).ok().map(Arc::new)
        };
        known.entry(version.to_string()).or_insert_with(read).clone()
    }

    pub(crate) fn cross_version_definition(
        &self,
        url: &str,
        make: impl FnOnce() -> Option<StructureDefinition>,
    ) -> Option<Arc<StructureDefinition>> {
        let known = &self.now().derived.cross_version_definitions;
        let before = known.lock().unwrap().get(url).cloned();
        if let Some((sd, needed)) = before {
            self.note_needed(&needed);
            return sd;
        }
        // Making one looks up other things, so the lock is not held for that.
        let (made, needed) = self.noting(|| make().map(Arc::new));
        self.note_needed(&needed);
        known.lock().unwrap().entry(url.to_string()).or_insert((made, needed)).0.clone()
    }
}

fn item_for(own: Own) -> Item<Arc<Own>> {
    let own = Arc::new(own);
    let resource = own.node.clone();
    let text = |name: &str| resource.str_at(name).filter(|t| !t.is_empty()).map(str::to_string);
    let mut item = Item::new(own);
    // An empty one is a key like any other.
    item.url = resource.str_at("url").map(str::to_string);
    item.version = text("version");
    item.id = text("id");
    item.content = text("content");
    item.supplements = text("supplements");
    item.derivation = text("derivation");
    item
}

/// `Base`, which versions before R5 do not define.
fn base_definition(version: &str) -> Node {
    let text = |s: &str| tree::string(s);
    let root = |with_base: bool| {
        let mut root = tree::with(&[
            ("id", text("Base")),
            ("path", text("Base")),
            ("min", tree::number(0)),
            ("max", text("*")),
        ]);
        if with_base {
            let base = [("path", text("Base")), ("min", tree::number(0)), ("max", text("*"))];
            tree::set(&mut root, "base", tree::with(&base));
            tree::set(&mut root, "isModifier", tree::boolean(false));
        }
        tree::with(&[("element", tree::array(vec![root]))])
    };
    tree::with(&[
        ("resourceType", text("StructureDefinition")),
        ("id", text("Base")),
        ("url", text(&type_url("Base"))),
        ("version", text(version)),
        ("name", text("Base")),
        ("status", text("active")),
        ("fhirVersion", text(version)),
        ("kind", text("complex-type")),
        ("abstract", tree::boolean(true)),
        ("type", text("Base")),
        ("snapshot", root(true)),
        ("differential", root(false)),
    ])
}

/// A stand-in for the guide of a package that has none, so that the package can be found by URL.
fn make_guide(info: &PackageInfo) -> Option<Node> {
    let id = &info.id;
    let base = match id.as_str() {
        "hl7.fhir.pubpack" => "http://hl7.org/fhir/pubpack",
        "hl7.fhir.xver-extensions" => "http://hl7.org/fhir/xver-extensions",
        "us.nlm.vsac" => "http://fhir.org/packages/us.nlm.vsac",
        "us.cdc.phinvads" => "https://phinvads.cdc.gov/vads/fhir",
        "hl7.fhir.us.core.v610" => "http://hl7.org/fhir/us/core/v610",
        "hl7.fhir.us.core.v311" => "http://hl7.org/fhir/us/core/v311",
        "fhir.dicom" => "http://fhir.org/packages/fhir.dicom",
        _ => info.canonical.as_deref()?,
    };
    let url = format!("{}/ImplementationGuide/{id}", base.trim_end_matches('/'));
    Some(tree::with(&[
        ("resourceType", tree::string("ImplementationGuide")),
        ("id", tree::string(id)),
        ("url", tree::string(&url)),
        ("version", tree::string(&info.version)),
    ]))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::json;
    use crate::parse_xml::tests::{add_type, context};

    fn profile_text(name: &str, type_name: &str, base: &str) -> String {
        format!(
            r#"{{"resourceType":"StructureDefinition","url":"http://x.org/{name}","type":"{type_name}","kind":"resource",
                "derivation":"constraint","baseDefinition":"http://x.org/{base}","differential":{{"element":[]}}}}"#
        )
    }

    fn profile(name: &str, base: &str) -> Node {
        json::parse(&profile_text(name, "Thing", base)).unwrap()
    }

    #[test]
    fn types_that_grow_are_those_that_are_made_at_once() {
        let mut context = context();
        let said = |c: &Context| {
            let t = c.types();
            let all: Vec<_> = t.all.iter().map(|t| (t.outline.versioned_url(), t.place)).collect();
            let sorted = |s: &HashSet<String>| s.iter().cloned().collect::<std::collections::BTreeSet<_>>();
            (all, t.by_name.clone(), sorted(&t.primitives), sorted(&t.data_types), sorted(&t.concrete), t.resources.clone())
        };
        // The fourth replaces the second, and has another place in the order for it.
        for (i, name) in ["B", "C", "A", "C", "http://x.org/D", "B|1"].into_iter().enumerate() {
            said(&context);
            let kind = ["resource", "complex-type", "primitive-type", "logical"][i % 4];
            let text = format!(
                r#"{{"resourceType":"StructureDefinition","url":"http://x.org/{name}","version":"{i}","name":"{name}","type":"{name}","kind":"{kind}",
                    "abstract":false,"derivation":"specialization","baseDefinition":"http://x.org/Base","differential":{{"element":[]}}}}"#
            );
            context.add_resource(json::parse(&text).unwrap()).unwrap();
            context.add_resource(profile(&format!("p{i}"), name)).unwrap();
            let mut fresh = context.clone();
            fresh.now_mut().derived = Arc::default();
            assert_eq!(said(&context), said(&fresh), "{name}");
        }
    }

    #[test]
    fn a_search_by_name_leaves_empty_elements() {
        let mut context = context();
        context.add_resource(profile("a", "Thing")).unwrap();
        let sd = context.structure_raw("http://x.org/a", None).unwrap();
        let (first, second) = (context.clone(), context.clone());
        assert!(!first.has_empty_element(&sd));
        assert!(second.fetch_by_json_name("none").is_none() && second.has_empty_element(&sd));
        assert!(!first.has_missed_snapshots(&context));
        context.accept_made(&second);
        assert!(first.has_missed_snapshots(&context) && context.has_empty_element(&sd));
    }

    /// A package with a profile, and one for a type that is new.
    fn package() -> Arc<Package> {
        let files = [
            ("package.json", r#"{"name":"hl7.fhir.r5.more","version":"5.0.0","fhirVersions":["5.0.0"]}"#.to_string()),
            ("other.json", profile_text("other", "Packaged", "c")),
            ("profile.json", profile_text("d", "Thing", "c")),
        ];
        let mut archive = tar::Builder::new(Vec::new());
        for (name, text) in files {
            let mut header = tar::Header::new_gnu();
            header.set_size(text.len() as u64);
            header.set_mode(0o644);
            header.set_cksum();
            archive.append_data(&mut header, format!("package/{name}"), text.as_bytes()).unwrap();
        }
        let mut gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
        std::io::Write::write_all(&mut gz, &archive.into_inner().unwrap()).unwrap();
        Arc::new(Package::from_tgz(&gz.finish().unwrap()).unwrap())
    }

    /// What a look at all structures says.
    fn check(context: &Context) {
        for name in ["a", "b", "c", "d", "e", "none"] {
            let url = format!("http://x.org/{name}");
            let is_base = context.structures().any(|sd| sd.base.as_deref().is_some_and(|b| b.split('|').next() == Some(&url)));
            assert_eq!(context.is_base(&url), is_base, "{name}");
        }
        for name in ["Thing", "Period", "Later", "Packaged", "none"] {
            let is_core = |sd: Arc<StructureDefinition>| sd.package.as_ref().is_some_and(|p| p.id.starts_with("hl7.fhir.r"));
            assert_eq!(context.is_core_type(name), context.structures().any(|sd| sd.type_name == name && is_core(sd)), "{name}");
        }
    }

    #[test]
    fn knows_which_snapshots_were_needed() {
        let mut context = context();
        for (name, base) in [("a", "Thing"), ("b", "a"), ("c", "b")] {
            context.add_resource(profile(name, base)).unwrap();
        }
        let made = |c: &Context| {
            let is_made = |n: &&str| c.structure_so_far(&format!("http://x.org/{n}")).unwrap().generated.is_some();
            ["a", "b", "c"].into_iter().filter(is_made).collect::<String>()
        };
        let (first, second, third) = (context.clone(), context.clone(), context.clone());
        assert_eq!((made(&first), made(&second), made(&third)), Default::default());
        first.fetch_structure("http://x.org/b", None);
        assert_eq!((made(&first), made(&second)), ("ab".into(), "".into()));
        // Found, not made, and still its base was needed.
        second.fetch_structure("http://x.org/b", None);
        assert_eq!((made(&second), made(&third)), ("ab".into(), "".into()));
        assert!(!third.has_missed_snapshots(&context));
        context.accept_made(&second);
        assert!(third.has_missed_snapshots(&context) && made(&context) == "ab");
        // Who begins with a copy has not looked at anything yet.
        assert!(!third.clone().has_missed_snapshots(&context));
        // Looking for a resource of any type makes it too, unless it says otherwise.
        let fourth = first.clone();
        assert!(fourth.fetch_any_raw("http://x.org/c").is_some() && made(&fourth) == "ab");
        assert!(fourth.fetch_any("http://x.org/c").is_some() && made(&fourth) == "abc");
        third.note_all_made();
        assert_eq!((made(&third), made(&context.clone())), ("abc".into(), "ab".into()));
        // What is loaded on the way does not change this.
        third.grow(|c| Ok(c.load_package(package(), false))).unwrap();
        third.grow(|c| c.add_resource(profile("e", "d"))).unwrap();
        assert_eq!(made(&third), "abc");
        assert!(third.structure_so_far("http://x.org/e").unwrap().generated.is_none());
        // Noted, and none made here until somebody asks for what is in them.
        let fifth = context.clone();
        fifth.note_all_made();
        let made_here = |c: &Context| c.made().structures.len();
        let before = made_here(&fifth);
        fifth.unchecked_bindings();
        assert!(made_here(&fifth) > before && made_here(&context) == before);
        assert_eq!(made(&context.clone()), "ab");
    }

    #[test]
    fn what_was_seen_of_structures_is_forgotten_when_there_are_more() {
        let mut context = context();
        check(&context);
        assert!(!context.is_base("http://x.org/a"));
        context.add_resource(profile("b", "a|1.0")).unwrap();
        assert!(context.is_base("http://x.org/a") && !context.is_base("http://x.org/b"));
        check(&context);
        add_type(&mut context, "resource", "Later", &[("Later.name", "string", "")]);
        check(&context);
        // While others use it, from a package that is loaded on the way.
        assert!(!context.is_core_type("Packaged") && !context.is_base("http://x.org/c"));
        context.grow(|c| Ok(c.load_package(package(), false))).unwrap();
        assert!(context.is_core_type("Packaged") && context.is_base("http://x.org/c"));
        assert!(!context.is_base("http://x.org/d"));
        // What a terminology server gives is not taken for a structure.
        context.add_found(Arc::new(profile("e", "d")));
        assert!(!context.is_base("http://x.org/d"));
        check(&context);
        // A copy goes its own way.
        let mut copy = context.clone();
        copy.add_resource(profile("f", "e")).unwrap();
        assert!(copy.is_base("http://x.org/e") && !context.is_base("http://x.org/e"));
        check(&copy);
        check(&context);
    }

    /// Structures are looked at only until the answer is known, and those who ask later go on from there.
    #[test]
    fn what_is_said_of_structures_does_not_depend_on_who_asked_before() {
        let mut context = context();
        for (name, base) in [("b", "a|1.0"), ("e", "b")] {
            context.add_resource(profile(name, base)).unwrap();
        }
        context.load_package(package(), false);
        add_type(&mut context, "resource", "Later", &[("Later.name", "string", "")]);
        let ask = |c: &Context, q: usize| match ["a", "b", "c", "d", "none"].get(q) {
            Some(name) => c.is_base(&format!("http://x.org/{name}")),
            None => c.is_core_type(["Thing", "Packaged", "Later", "none"][q - 5]),
        };
        let wanted: Vec<bool> = (0..9).map(|q| ask(&context.renewed(), q)).collect();
        assert!(wanted.contains(&true) && wanted.contains(&false));
        for first in 0..9 {
            for second in 0..9 {
                let c = context.renewed();
                for q in [first, second].into_iter().chain(0..9) {
                    assert_eq!(ask(&c, q), wanted[q], "{first} {second} {q}");
                }
            }
        }
    }

    /// Lists take in what is added, and then say the same as those that are made of everything.
    #[test]
    fn what_is_added_one_by_one_is_as_if_it_had_been_there() {
        type Lists = (Vec<(Place, String)>, Vec<(String, Vec<usize>)>, [Vec<String>; 3], Vec<String>, Vec<Place>, Vec<String>, Vec<Option<String>>);
        fn lists(c: &Context) -> Lists {
            let types = c.types();
            let mut by_name: Vec<_> = types.by_name.clone().into_iter().collect();
            by_name.sort();
            let sets = [&types.primitives, &types.data_types, &types.concrete].map(|names| {
                let mut names: Vec<String> = names.iter().cloned().collect();
                names.sort();
                names
            });
            let all = types.all.iter().map(|t| (t.place, t.outline.versioned_url())).collect();
            let scope = c.scope(Some(&package().info)).to_vec();
            let identified = ["i0", "i1", "i2"].map(|i| {
                let has = |sd: &Arc<StructureDefinition>| sd.source.list("identifier").iter().any(|n| n.str_at("value") == Some(i));
                let (first, found) = (c.structures().find(has), c.identified_structure(i));
                assert!(first.as_ref().map(Arc::as_ptr) == found.as_ref().map(Arc::as_ptr), "{i}");
                found.map(|sd| sd.versioned_url())
            });
            (all, by_name, sets, types.resources.clone(), c.places("StructureDefinition").collect(), scope, identified.into())
        }
        let definition = |n: usize| {
            let kind = ["resource", "complex-type", "primitive-type", "logical"][n % 4];
            // Some have the URL or the name of another one, or a name that is a URL.
            let name = ["Thing", "Added", "http://x.org/Far", "Period"][n / 4 % 4];
            let derivation = [r#","derivation":"specialization""#, r#","derivation":"constraint""#, ""][n / 16 % 3];
            let url = ["http://hl7.org/fhir/StructureDefinition/Thing", "http://x.org/a", "http://x.org/a|1"][n / 48 % 3];
            let text = format!(
                r#"{{"resourceType":"StructureDefinition","url":"{url}","version":"{}","name":"N{name}","type":"{name}","kind":"{kind}",
                    "baseDefinition":"http://x.org/{}"{derivation},"identifier":[{{"value":"i{}"}},{{"value":"i0"}}],"differential":{{"element":[]}}}}"#, ["1", "1.0", "1.0.0", "2"][n % 7 % 4], ["a", "b"][n % 2], n % 5
            );
            json::parse(&text).unwrap()
        };
        let mut random = 1_u64;
        let mut below = |n: u64| {
            random = random.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            ((random >> 33) % n) as usize
        };
        for _ in 0..60 {
            let mut context = context();
            for _ in 0..below(9) + 1 {
                // What was asked before is what is added to.
                if below(3) > 0 {
                    lists(&context);
                }
                if below(3) > 0 {
                    context.is_base(&format!("http://x.org/{}", ["a", "none"][below(2)]));
                }
                let copy = (below(3) == 0).then(|| (context.clone(), lists(&context)));
                let code_system = r#"{"resourceType":"CodeSystem","url":"http://x.org/a"}"#;
                match below(8) {
                    0 => context.load_package(package(), false),
                    1 => context.add_resource(json::parse(code_system).unwrap()).unwrap(),
                    2 => context.add_found(Arc::new(json::parse(code_system).unwrap())),
                    3 | 4 => context.grow(|c| c.add_resource(definition(below(144)))).unwrap(),
                    _ => context.add_resource(definition(below(144))).unwrap(),
                }
                assert_eq!(lists(&context), lists(&context.renewed()));
                check(&context);
                if let Some((copy, before)) = copy {
                    assert_eq!(lists(&copy), before);
                }
            }
        }
    }
}
