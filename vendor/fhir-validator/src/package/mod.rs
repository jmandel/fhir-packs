//! FHIR NPM packages, read from `.tgz` files into memory.

mod cache;
mod lock;
mod names;
mod pin;
mod prepared;
mod scan;
pub mod store;

pub use cache::Cache;
pub use lock::{Lock, Locked};
pub use store::{digest, Store};

use crate::convert::{self, Release};
use crate::definitions::{Outline, StructureDefinition, Traits};
use crate::fhirpath::text::hash_order;
use crate::json::{self, Node};
use crate::version;
use prepared::{Place, Texts};
pub(crate) use scan::root_properties;
use std::borrow::Cow;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::io::{Read, Write};
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::SyncSender;
use std::sync::{Arc, Mutex, OnceLock};

/// The invariants of types, by file.
type Invariants = BTreeMap<String, Vec<(String, Option<String>)>>;

/// What the structures can be found by, by file.
type AllTraits = BTreeMap<String, Option<Traits>>;

/// Identity of a package and the facts used to choose between competing resources.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct PackageInfo {
    pub id: String,
    pub version: String,
    pub title: Option<String>,
    pub date: Option<String>,
    pub canonical: Option<String>,
    /// Where the package's pages are published.
    pub web: Option<String>,
    pub fhir_version: String,
    /// All versions of FHIR that the manifest names, or the one above.
    pub fhir_versions: Vec<String>,
    /// `id#version`, in the order the manifest lists them.
    pub dependencies: Vec<String>,
}

impl PackageInfo {
    /// Reads a `package.json`.
    pub fn read(data: &[u8]) -> Result<PackageInfo, String> {
        read_info(&parse_bytes(data)?)
    }

    pub fn vid(&self) -> String {
        format!("{}#{}", self.id, self.version)
    }

    pub fn is_examples(&self) -> bool {
        self.id.starts_with("hl7.fhir.r") && self.id.ends_with(".examples")
    }

    /// Version-specific HL7 terminology packages, which override core.
    pub fn is_tho(&self) -> bool {
        self.id.starts_with("hl7.terminology.r")
    }
}

/// What is known about a resource in a package without parsing it as FHIR.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Entry {
    /// Path within the package folder.
    pub file: String,
    pub resource_type: String,
    pub id: Option<String>,
    pub url: Option<String>,
    pub version: Option<String>,
    pub supplements: Option<String>,
    pub content: Option<String>,
    pub derivation: Option<String>,
    /// JSON with the business identifiers of a code system or naming system, as the file has it.
    identifiers: Option<String>,
}

impl Entry {
    /// Sets the raw JSON business identifiers (`identifier` / `uniqueId`) scanned from a resource.
    pub fn with_identifiers(mut self, identifiers: Option<String>) -> Self {
        self.identifiers = identifiers;
        self
    }

    /// The SPDX licenses in core packages, which Java replaces with a list of its own.
    pub fn is_license_system(&self) -> bool {
        self.resource_type == "CodeSystem" && self.id.as_deref() == Some("spdx-license")
    }
}

/// On-demand backing store for a package (e.g. a read-only SQLite IG pack), avoiding eager decompression.
pub trait LazyBacking: Send + Sync {
    fn read(&self, file: &str) -> Option<Vec<u8>>;
}

/// Definitions that Java's loaders read from a package. Other types stay in packages unread.
const LOADED_TYPES: [&str; 12] = [
    "CapabilityStatement", "Conformance", "StructureDefinition", "ValueSet", "CodeSystem",
    "SearchParameter", "OperationDefinition", "Questionnaire", "ConceptMap", "StructureMap",
    "NamingSystem", "ImplementationGuide",
];

/// Beyond this size, files are kept compressed: some terminology packages exceed a gigabyte.
const PLAIN_LIMIT: usize = 256 << 20;

/// How much more memory a definition takes as a tree than as text.
const TREE_FACTOR: usize = 6;

enum Stored {
    Plain(Vec<u8>),
    Packed(Vec<u8>),
    /// In the prepared form.
    Kept(Place),
    /// Loaded lazily on demand from an external `LazyBacking` (stores uncompressed byte length).
    Lazy(usize),
}

#[derive(Default)]
pub struct Package {
    pub info: PackageInfo,
    /// Loadable resources, in the order the package lists them.
    pub entries: Vec<Entry>,
    /// Resources of other types that have a URL.
    others: Vec<Entry>,
    files: HashMap<String, Stored>,
    /// Where those are that are `Kept`.
    texts: Option<Arc<Texts>>,
    /// Where those are that are `Lazy`.
    backing: Option<Arc<dyn LazyBacking>>,
    /// Definitions that have been read. They depend on nothing outside the package.
    definitions: Mutex<HashMap<String, Arc<Node>>>,
    structures: Mutex<HashMap<String, Arc<StructureDefinition>>>,
    /// The versions of the package's own definitions, for a core package.
    pins: OnceLock<pin::Pins>,
    is_pinned: bool,
    /// Bytes of the files, and of what was read from them, roughly.
    size: AtomicUsize,
    /// Whether it is worth having a prepared form, and has none.
    is_unprepared: bool,
    /// The entries by the hash of their URL and of their id, in the order of the hashes.
    by_name: OnceLock<Vec<(u64, u32)>>,
    /// The entries whose URL could be the key of another.
    ambiguous: OnceLock<Vec<u32>>,
    /// The outlines of types by file, if the package has been prepared.
    outlines: HashMap<String, Option<Arc<Outline>>>,
    /// Where the invariants of types are, if the package has been prepared, and what is there once somebody needs it.
    kept_invariants: Option<Place>,
    invariants: OnceLock<Option<Invariants>>,
    /// The same for what every structure can be found by, or nothing for a file that is not a definition.
    kept_traits: Option<Place>,
    traits: OnceLock<Option<HashMap<String, Option<Arc<Traits>>>>>,
    /// The files of naming systems and code systems by their identifiers. It may also have files that cannot be used.
    identified: OnceLock<HashMap<String, Vec<String>>>,
    /// The files of structures that may give their content a name in JSON.
    json_named: OnceLock<HashSet<String>>,
}

/// Marks the code system defined inside a DSTU2 value set, which has no file of its own.
const INLINE_SYSTEM: &str = "#codesystem";

impl Package {
    /// What Java loads if it is given the file of a package. If it has installed the package, it also finds what is in folders
    /// of its own, and the guide itself. It makes a list of the files, in which those are missing that are not quite JSON.
    pub fn given_as_file(mut self) -> Package {
        let entries = std::mem::take(&mut self.entries).into_iter();
        let entries = entries.filter(|e| !e.file.contains('/') && e.resource_type != "ImplementationGuide");
        self.entries = entries.filter(|e| self.data(&e.file).is_some_and(|d| scan::has_object(&d))).collect();
        self
    }

    pub fn read(path: &Path) -> Result<Package, String> {
        let file = std::fs::File::open(path).map_err(|e| format!("{}: {e}", path.display()))?;
        let file = std::io::BufReader::with_capacity(1 << 16, file);
        Package::from_reader(file).map_err(|e| format!("{}: {e}", path.display()))
    }

    pub fn from_tgz(data: &[u8]) -> Result<Package, String> {
        Package::from_reader(data)
    }

    /// Builds a package whose entries and metadata are pre-indexed and whose resource bodies are
    /// read lazily on demand from `backing` (e.g. a read-only SQLite pack).
    pub fn from_lazy(
        info: PackageInfo,
        entries: Vec<Entry>,
        others: Vec<Entry>,
        file_sizes: HashMap<String, usize>,
        backing: Arc<dyn LazyBacking>,
    ) -> Package {
        let files = file_sizes.into_iter().map(|(k, sz)| (k, Stored::Lazy(sz))).collect();
        let identifiers: usize = entries.iter().filter_map(|e| e.identifiers.as_ref()).map(String::len).sum();
        Package {
            info,
            entries,
            others,
            files,
            backing: Some(backing),
            is_pinned: true,
            size: AtomicUsize::new(identifiers),
            ..Package::default()
        }
        .complete()
    }

    /// Leaves references within a core package as they are, instead of adding the package's version.
    pub fn without_pins(mut self) -> Package {
        self.is_pinned = false;
        // They were read with the versions.
        self.outlines.clear();
        self.kept_invariants = None;
        self.kept_traits = None;
        self
    }

    /// Reads a package that has been unpacked, as in Java's package cache.
    pub fn read_folder(folder: &Path) -> Result<Package, String> {
        let files = Package::files_in(folder).map_err(|e| e.to_string());
        let read = files.and_then(|files| Package::read_files(&files, Reader::default(), |_| ()));
        read.map(Package::complete).map_err(|e| format!("{}: {e}", folder.display()))
    }

    /// The files of an unpacked package whose content counts.
    fn files_in(folder: &Path) -> std::io::Result<cache::Files> {
        fn add(files: &mut cache::Files, root: &Path, folder: &Path) -> std::io::Result<()> {
            let mut all = std::fs::read_dir(folder)?.collect::<Result<Vec<_>, _>>()?;
            all.sort_by_key(|f| f.file_name());
            for f in all {
                let kind = f.file_type()?;
                if kind.is_dir() {
                    add(files, root, &f.path())?;
                } else if kind.is_file() {
                    let path = f.path();
                    let name = path.strip_prefix(root).unwrap_or(&path).to_string_lossy().replace('\\', "/");
                    if counts(&name) {
                        files.push((name, path));
                    }
                }
            }
            Ok(())
        }
        let mut files = Vec::new();
        add(&mut files, folder, folder)?;
        Ok(files)
    }

    /// Reads these files of an unpacked package, and passes on the content of each. As `read_archive`, it leaves out what
    /// `complete` does.
    fn read_files(files: &cache::Files, reader: Reader, seen: impl Fn(&[u8])) -> Result<Package, String> {
        let mut reader = Reader { is_installed: true, ..reader };
        for (name, path) in files {
            let read = || std::fs::read(path).inspect(|data| seen(data)).map_err(|e| e.to_string());
            reader.add(name, read)?;
        }
        reader.finish()
    }

    /// The file that a package would be if it had not been unpacked. The same content gives the same file.
    pub fn pack_folder(folder: &Path) -> Result<Vec<u8>, String> {
        fn add(tar: &mut tar::Builder<impl Write>, root: &Path, folder: &Path) -> std::io::Result<()> {
            let mut all = std::fs::read_dir(folder)?.collect::<Result<Vec<_>, _>>()?;
            all.sort_by_key(|f| f.file_name());
            for f in all {
                let path = f.path();
                if f.file_type()?.is_dir() {
                    add(tar, root, &path)?;
                } else if f.file_type()?.is_file() {
                    let data = std::fs::read(&path)?;
                    let mut header = tar::Header::new_gnu();
                    header.set_size(data.len() as u64);
                    header.set_mode(0o644);
                    header.set_mtime(0);
                    tar.append_data(&mut header, path.strip_prefix(root).unwrap_or(&path), data.as_slice())?;
                }
            }
            Ok(())
        }
        let mut tar = tar::Builder::new(flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default()));
        let packed = add(&mut tar, folder, folder).and_then(|()| tar.into_inner()?.finish());
        packed.map_err(|e| format!("{}: {e}", folder.display()))
    }

    fn from_reader(source: impl Read) -> Result<Package, String> {
        Ok(Package::read_archive(source, Reader::default())?.complete())
    }

    /// Reads everything but what needs the texts once more: see `complete`.
    fn read_archive(source: impl Read, mut reader: Reader) -> Result<Package, String> {
        let mut archive = tar::Archive::new(flate2::read::GzDecoder::new(source));
        let mut names = names::Names::default();
        let mut long_name = None;
        for item in archive.entries().map_err(|e| e.to_string())? {
            let mut item = item.map_err(|e| e.to_string())?;
            // `tar` does this itself, but not for headers of an unusual version.
            if item.header().entry_type().is_gnu_longname() {
                let mut name = Vec::new();
                item.read_to_end(&mut name).map_err(|e| e.to_string())?;
                let name = crate::utf8::decode(&name);
                long_name = Some(name.trim_end_matches('\0').to_string());
                continue;
            }
            let path = item.path().map_err(|e| e.to_string())?.to_string_lossy().into_owned();
            let path = long_name.take().unwrap_or(path).replace('\\', "/");
            if !item.header().entry_type().is_file() {
                continue;
            }
            names.check(&path)?;
            reader.add(&path, || {
                let mut data = Vec::with_capacity((item.size() as usize).min(PLAIN_LIMIT));
                item.read_to_end(&mut data).map_err(|e| e.to_string())?;
                Ok(data)
            })?;
        }
        reader.finish()
    }

    /// Whether the package has a resource with this URL, and version if there is one, that can be found by
    /// it.
    pub fn has_canonical(&self, reference: &str) -> bool {
        let (url, version) = reference.split_once('|').map_or((reference, None), |(u, v)| (u, Some(v)));
        self.entries.iter().chain(&self.others).any(|e| {
            e.url.as_deref() == Some(url) && (version.is_none() || e.version.as_deref() == version)
        })
    }

    /// The canonical URLs of the definitions that are loaded with the package, and their versions.
    pub fn canonicals(&self) -> impl Iterator<Item = (&str, Option<&str>)> {
        self.entries.iter().filter_map(|e| Some((e.url.as_deref()?, e.version.as_deref())))
    }

    /// The memory that it takes at the moment, roughly.
    pub fn size(&self) -> usize {
        self.size.load(Ordering::Relaxed)
    }

    pub(crate) fn hash_name(name: &str) -> u64 {
        let mut hasher = DefaultHasher::new();
        name.hash(&mut hasher);
        hasher.finish()
    }

    /// The entries that may have a name with this hash as URL or id.
    pub(crate) fn named(&self, hash: u64) -> impl Iterator<Item = u32> + '_ {
        let all = self.by_name.get_or_init(|| {
            let mut all = Vec::with_capacity(self.entries.len() * 2);
            for (at, e) in self.entries.iter().enumerate() {
                all.extend([&e.url, &e.id].into_iter().flatten().map(|name| (Self::hash_name(name), at as u32)));
            }
            all.sort_unstable();
            self.size.fetch_add(all.capacity() * size_of::<(u64, u32)>(), Ordering::Relaxed);
            all
        });
        let from = all.partition_point(|(h, _)| *h < hash);
        all[from..].iter().take_while(move |(h, _)| *h == hash).map(|(_, at)| *at)
    }

    pub(crate) fn ambiguous(&self) -> &[u32] {
        let is_one = |e: &Entry| e.url.as_deref().is_some_and(crate::catalog::is_ambiguous);
        self.ambiguous.get_or_init(|| (0..self.entries.len()).filter(|i| is_one(&self.entries[*i])).map(|i| i as u32).collect())
    }

    /// Whether a code system or naming system may have this identifier. If not, there is no need to read it.
    pub fn may_identify(&self, file: &str, value: &str) -> bool {
        let table = self.identified.get_or_init(|| {
            let mut table: HashMap<String, Vec<String>> = HashMap::new();
            let mut size = 0;
            for e in &self.entries {
                let Some(node) = e.identifiers.as_ref().and_then(|text| json::parse(text).ok()) else { continue };
                let all = node.as_array().unwrap_or(std::slice::from_ref(&node));
                for value in all.iter().filter_map(|i| i.str_at("value")) {
                    size += value.len() + e.file.len() + size_of::<(String, Vec<String>, String)>();
                    table.entry(value.into()).or_default().push(e.file.clone());
                }
            }
            self.size.fetch_add(size, Ordering::Relaxed);
            table
        });
        file.ends_with(INLINE_SYSTEM) || table.get(value).is_some_and(|files| files.iter().any(|f| f == file))
    }

    /// Whether the structure in a file may have an extension that gives its content a name in JSON. Few have, and the others
    /// need not be read to find that out.
    pub fn may_have_json_name(&self, file: &str) -> bool {
        let files = self.json_named.get_or_init(|| {
            let structures = self.entries.iter().filter(|e| e.resource_type == "StructureDefinition");
            structures.filter(|e| self.data(&e.file).is_some_and(|d| mentions_json_name(&d))).map(|e| e.file.clone()).collect()
        });
        files.contains(file)
    }

    /// About what a package takes that is kept in memory, if its files have this size.
    fn size_of(files: usize) -> usize {
        // JSON is about ten times as long as when it is packed.
        files.min(PLAIN_LIMIT) + files.saturating_sub(PLAIN_LIMIT) / 10
    }

    pub fn has_file(&self, name: &str) -> bool {
        self.files.contains_key(name)
    }

    /// The content of a file, or `None` if the package does not have it.
    pub fn data(&self, name: &str) -> Option<Cow<'_, [u8]>> {
        Some(match self.files.get(name)? {
            Stored::Plain(data) => Cow::Borrowed(data),
            Stored::Packed(data) => {
                let mut out = Vec::new();
                let mut decoder = flate2::read::DeflateDecoder::new(data.as_slice());
                decoder.read_to_end(&mut out).expect("compressed here");
                Cow::Owned(out)
            }
            Stored::Kept(place) => Cow::Owned(self.texts.as_ref().expect("has the texts").get(name, place)),
            Stored::Lazy(_) => Cow::Owned(self.backing.as_ref().expect("has backing").read(name)?),
        })
    }

    /// A resource as published.
    pub fn resource(&self, file: &str) -> Result<Node, String> {
        parse_bytes(&self.data(file).ok_or_else(|| format!("no file {file}"))?)
    }

    /// A definition in the R6 shape, with Java's corrections.
    pub fn definition(&self, file: &str) -> Result<Node, String> {
        let release = Release::of(&self.info.fhir_version)
            .ok_or_else(|| format!("Unsupported FHIR version {}", self.info.fhir_version))?;
        let mut node = match file.strip_suffix(INLINE_SYSTEM) {
            Some(file) => convert::inline_code_system(&self.resource(file)?)
                .ok_or_else(|| format!("no code system in {file}"))?,
            None => convert::to_current(self.resource(file)?, &self.info.fhir_version)?,
        };
        convert::fix_loaded(&mut node, release);
        convert::fix_registered(&mut node, &self.info);
        if self.is_pinned && version::is_core_package(&self.info.id) {
            self.pins.get_or_init(|| pin::Pins::new(&self.entries)).apply(&mut node);
        }
        Ok(node)
    }

    /// As `definition`, reading each file once.
    pub fn shared_definition(&self, file: &str) -> Option<Arc<Node>> {
        if let Some(node) = self.definitions.lock().unwrap().get(file) {
            return Some(node.clone());
        }
        let node = Arc::new(self.definition(file).ok()?);
        self.count(file);
        let mut known = self.definitions.lock().unwrap();
        Some(known.entry(file.to_string()).or_insert(node).clone())
    }

    /// A structure definition, reading each file once. `info` is that of this package.
    pub fn structure(
        &self,
        file: &str,
        info: Option<&Arc<PackageInfo>>,
    ) -> Option<Arc<StructureDefinition>> {
        if let Some(sd) = self.structures.lock().unwrap().get(file) {
            return Some(sd.clone());
        }
        let sd = StructureDefinition::read(self.definition(file).ok()?, info.cloned());
        self.count(file);
        let mut known = self.structures.lock().unwrap();
        Some(known.entry(file.to_string()).or_insert(Arc::new(sd)).clone())
    }

    /// What there is to know about a structure. Those of types are kept, so their files need not be read for it.
    pub fn outline(&self, file: &str, info: &Arc<PackageInfo>) -> Option<Arc<Outline>> {
        match self.outlines.get(file) {
            Some(known) => known.clone(),
            None => self.structure(file, Some(info)).map(|sd| Arc::new(sd.outline())),
        }
    }

    /// The outlines of all types, or nothing for a file that is not a definition. Of the profiles, which are far more in
    /// some packages, none is needed at the beginning.
    ///
    /// With them, the invariants of those types that have a snapshot, and the traits of all structures.
    fn outline_types(&self) -> (HashMap<String, Option<Arc<Outline>>>, Invariants, AllTraits) {
        let (mut outlines, mut invariants, mut traits) = (HashMap::new(), Invariants::new(), BTreeMap::new());
        for e in self.entries.iter().filter(|e| e.resource_type == "StructureDefinition") {
            let sd = self.definition(&e.file).ok().map(|node| StructureDefinition::read(node, None));
            let outline = sd.as_ref().map(|sd| Arc::new(sd.outline()));
            traits.insert(e.file.clone(), sd.as_ref().map(StructureDefinition::traits));
            if e.derivation.as_deref() != Some("constraint") {
                if let Some(sd) = sd.filter(|sd| !sd.snapshot.is_empty()) {
                    invariants.insert(e.file.clone(), sd.invariants());
                }
                outlines.insert(e.file.clone(), outline);
            }
        }
        (outlines, invariants, traits)
    }

    /// What a structure can be found by. Nothing for a file that is not a definition. It is read for that only if the
    /// package has not been prepared.
    pub(crate) fn traits(&self, file: &str, info: &Arc<PackageInfo>) -> Option<Arc<Traits>> {
        let read = || {
            let found = self.texts.as_ref()?.traits(self.kept_traits.as_ref()?)?;
            let long = |t: &Arc<Traits>| t.identifiers.iter().chain(&t.base).chain([&t.type_name]).map(|t| t.len() + 24).sum::<usize>();
            let texts = found.iter().map(|(file, t)| file.len() + 120 + t.as_ref().map_or(0, long));
            self.size.fetch_add(texts.sum(), Ordering::Relaxed);
            Some(found)
        };
        match self.traits.get_or_init(read).as_ref().and_then(|all| all.get(file)) {
            Some(known) => known.clone(),
            None => self.structure(file, Some(info)).map(|sd| Arc::new(sd.traits())),
        }
    }

    /// The keys and expressions in the snapshot of a type, each key where it comes first, as
    /// [`StructureDefinition::invariants`] gives them. Nothing if they are not kept: then the definition says it.
    pub(crate) fn invariants(&self, file: &str) -> Option<&[(String, Option<String>)]> {
        let read = || {
            let found = self.texts.as_ref()?.invariants(self.kept_invariants.as_ref()?)?;
            let texts = found.values().flatten().map(|(key, e)| key.len() + e.as_ref().map_or(0, String::len) + 80);
            self.size.fetch_add(texts.sum(), Ordering::Relaxed);
            Some(found)
        };
        self.invariants.get_or_init(read).as_ref()?.get(file).map(Vec::as_slice)
    }

    /// Adds what a file takes once it has been read.
    fn count(&self, file: &str) {
        let length = match self.files.get(file) {
            Some(Stored::Plain(data)) => data.len(),
            // JSON is about ten times as long as when it is packed.
            Some(Stored::Packed(data)) => data.len() * 10,
            Some(Stored::Kept(place)) => place.plain as usize,
            Some(Stored::Lazy(plain)) => *plain,
            None => 0,
        };
        self.size.fetch_add(length * TREE_FACTOR, Ordering::Relaxed);
    }

    /// Adds what is found by reading definitions.
    fn complete(mut self) -> Package {
        if Release::of(&self.info.fhir_version) == Some(Release::R2) {
            self.add_inline_systems();
        }
        self
    }

    fn add_inline_systems(&mut self) {
        let value_sets = self.entries.iter().filter(|e| e.resource_type == "ValueSet");
        let found: Vec<Entry> = value_sets
            .filter_map(|e| {
                let system = convert::inline_code_system(&self.resource(&e.file).ok()?)?;
                let text = |name: &str| system.str_at(name).map(str::to_string);
                Some(Entry {
                    file: format!("{}{INLINE_SYSTEM}", e.file),
                    resource_type: "CodeSystem".into(),
                    id: text("id"),
                    url: text("url"),
                    version: text("version"),
                    content: text("content"),
                    ..Entry::default()
                })
            })
            .collect();
        self.entries.extend(found);
    }
}

/// Collects the files of a package.
#[derive(Default)]
struct Reader {
    files: HashMap<String, Stored>,
    entries: BTreeMap<String, Entry>,
    others: Vec<Entry>,
    indexes: Vec<(String, Node)>,
    /// Whether this is a folder in which Java has made the indexes. It never uses those that a package comes
    /// with, and some of them are empty.
    is_installed: bool,
    manifest: Option<Node>,
    kept: usize,
    /// Where the texts go if there are many.
    writer: Option<SyncSender<prepared::Text>>,
}

impl Reader {
    fn add(&mut self, path: &str, read: impl FnOnce() -> Result<Vec<u8>, String>) -> Result<(), String> {
        let Some(name) = file_name(path).filter(|_| counts(path)) else { return Ok(()) };
        let folder = name.rsplit_once('/').map_or("", |(f, _)| f);
        let is_binary = is_binary(name);
        let data = read()?;
        match name.strip_prefix(folder).map(|n| n.trim_start_matches('/')) {
            Some("package.json") if folder.is_empty() => self.manifest = Some(parse_bytes(&data)?),
            Some(".index.json") if self.is_installed => {
                self.indexes.extend(parse_bytes(&data).ok().map(|n| (folder.to_string(), n)));
            }
            _ => {}
        }
        let entry = read_entry(name, &data);
        let load = entry.as_ref().is_some_and(|e| LOADED_TYPES.contains(&e.resource_type.as_str()));
        if !load && !is_binary {
            self.others.extend(entry.filter(|e| e.url.is_some() && folder.is_empty()));
            return Ok(());
        }
        // Published IGs include their guide a second time, converted to R4.
        if let Some(entry) = entry.filter(|_| load && !name.contains("ig-r4")) {
            self.entries.insert(name.to_string(), entry);
        }
        self.kept += data.len();
        let Some(writer) = self.writer.as_ref().filter(|_| self.kept >= prepared::LEAST) else {
            let stored = if self.writer.is_none() && self.kept > PLAIN_LIMIT { pack(&data) } else { Stored::Plain(data) };
            self.files.insert(name.to_string(), stored);
            return Ok(());
        };
        // So that the same package always gives the same file.
        let early: BTreeMap<String, Stored> = self.files.drain().collect();
        let early = early.into_iter().filter_map(|(name, s)| if let Stored::Plain(data) = s { Some((name, data)) } else { None });
        for (name, data) in early.chain([(name.to_string(), data)]) {
            let is_structure = self.entries.get(&name).is_some_and(|e| e.resource_type == "StructureDefinition");
            writer.send(prepared::Text { name, data, is_structure }).map_err(|_| "the file with the texts cannot be written")?;
        }
        Ok(())
    }

    fn finish(self) -> Result<Package, String> {
        let size = self.files.values().map(|f| match f {
            Stored::Plain(data) | Stored::Packed(data) => data.len(),
            Stored::Kept(_) | Stored::Lazy(_) => 0,
        });
        let identifiers = self.entries.values().filter_map(|e| e.identifiers.as_ref()).map(String::len);
        Ok(Package {
            size: AtomicUsize::new(size.sum::<usize>() + identifiers.sum::<usize>()),
            is_unprepared: self.writer.is_none() && self.kept >= prepared::LEAST,
            info: read_info(&self.manifest.ok_or("no package.json")?)?,
            entries: in_index_order(self.entries, &self.indexes),
            others: self.others,
            files: self.files,
            is_pinned: true,
            ..Package::default()
        })
    }
}

/// Whether a file has the end of the URL of the extension for names in JSON, or anything that could hide it: an escape, or
/// a byte order mark, which the parser leaves out.
fn mentions_json_name(data: &[u8]) -> bool {
    data.iter().enumerate().any(|(i, b)| match b {
        b'j' => data[i..].starts_with(b"json-name"),
        b'\\' => data[i..].starts_with(b"\\u"),
        0xEF => data[i..].starts_with("\u{FEFF}".as_bytes()),
        _ => false,
    })
}

/// The path of a file within the package, or `None` for files that are ignored. Folders are normally
/// inside `package`, but older packages have some beside it.
fn file_name(path: &str) -> Option<&str> {
    let path = path.trim_start_matches("./");
    let name = path.strip_prefix("package/").unwrap_or(path);
    let ignored = |folder: &str| folder == "custom" || folder == "del";
    let folder = name.rsplit_once('/').map_or("", |(f, _)| f);
    let at_top = name == path && folder.is_empty();
    (!at_top && !folder.split('/').any(ignored)).then_some(name)
}

/// Whether this is a file of the package for other versions of FHIR that is not a resource.
fn is_binary(name: &str) -> bool {
    name.rsplit_once('/').is_some_and(|(folder, _)| folder == "other") && name.contains("xver-paths-")
}

/// Whether the content of a file with this path is looked at.
fn counts(path: &str) -> bool {
    file_name(path).is_some_and(|name| name.ends_with(".json") || is_binary(name))
}

fn pack(data: &[u8]) -> Stored {
    let mut encoder = flate2::write::DeflateEncoder::new(Vec::new(), flate2::Compression::fast());
    encoder.write_all(data).expect("writing to memory");
    Stored::Packed(encoder.finish().expect("writing to memory"))
}

/// The entries as Java's list of them has them: folders in the order of its `HashMap`, and the files in a folder by
/// name, or as a current index has them. Anything that such an index does not list is not part of the package.
fn in_index_order(entries: BTreeMap<String, Entry>, indexes: &[(String, Node)]) -> Vec<Entry> {
    let java_name = |folder: &str| if folder.is_empty() { "package".into() } else { format!("package/{folder}") };
    let mut folders: BTreeMap<String, BTreeMap<String, Entry>> = BTreeMap::new();
    for (name, entry) in entries {
        let (folder, file) = name.rsplit_once('/').unwrap_or(("", &name));
        folders.entry(java_name(folder)).or_default().insert(file.to_string(), entry);
    }
    for (folder, index) in indexes {
        let is_current = index.get("index-version").and_then(Node::primitive_text) == Some("2");
        let Some(files) = folders.get_mut(&java_name(folder)).filter(|_| is_current) else { continue };
        let listed: Vec<Entry> = index.list("files").iter().filter_map(|f| files.remove(f.str_at("filename")?)).collect();
        // Numbers keep the order of the index.
        *files = listed.into_iter().enumerate().map(|(i, e)| (format!("{i:09}"), e)).collect();
    }
    let order = hash_order(folders.keys().cloned().collect());
    order.iter().filter_map(|f| folders.remove(f)).flat_map(BTreeMap::into_values).collect()
}

fn parse_bytes(data: &[u8]) -> Result<Node, String> {
    json::parse(&crate::utf8::decode(data))
}

fn text(n: &Node, name: &str) -> Option<String> {
    n.str_at(name).filter(|s| !s.is_empty()).map(str::to_string)
}

fn read_info(n: &Node) -> Result<PackageInfo, String> {
    let dependencies: Vec<(&str, &str)> = n
        .get("dependencies")
        .and_then(Node::as_object)
        .map(|o| {
            o.props.iter().map(|p| (p.name.as_str(), p.value.as_str().unwrap_or_default())).collect()
        })
        .unwrap_or_default();
    let id = text(n, "name").unwrap_or_default();
    let fhir_version = fhir_version(n, &id, &dependencies)
        .ok_or("no core dependency or FHIR Version found in the Package definition")?;
    let listed = ["fhirVersions", "fhir-version-list"].iter().find_map(|k| Some(n.list(k)).filter(|l| !l.is_empty()));
    let listed: Vec<String> = listed.into_iter().flatten().filter_map(|v| v.as_str().map(str::to_string)).collect();
    Ok(PackageInfo {
        version: text(n, "version").unwrap_or_default(),
        title: text(n, "title"),
        date: text(n, "date"),
        canonical: text(n, "canonical"),
        web: text(n, "url").or_else(|| text(n, "canonical")),
        fhir_versions: if listed.is_empty() || version::is_core_package(&id) { vec![fhir_version.clone()] } else { listed },
        fhir_version,
        dependencies: dependencies.iter().map(|(name, v)| format!("{name}#{v}")).collect(),
        id,
    })
}

fn fhir_version(n: &Node, id: &str, dependencies: &[(&str, &str)]) -> Option<String> {
    let is_core = matches!(n.str_at("type"), Some("fhir.core" | "fhir.examples" | "Core"));
    let versioned = id.strip_prefix("hl7.fhir.r").is_some_and(|r| r.starts_with(|c: char| c.is_ascii_digit()));
    if id == "hl7.fhir.core" || (is_core && versioned) {
        return text(n, "version");
    }
    if let Some((_, v)) = dependencies.iter().find(|(name, _)| version::is_core_package(name)) {
        return Some(v.to_string());
    }
    let listed = ["fhirVersions", "fhir-version-list"];
    let listed = listed.iter().find_map(|k| n.list(k).first().and_then(Node::as_str));
    listed.map(str::to_string).or_else(|| {
        let legacy = |k: &str| dependencies.iter().any(|(name, _)| *name == k);
        [("simplifier.core.r4", "4.0"), ("simplifier.core.r3", "3.0")]
            .into_iter()
            .find(|(k, _)| legacy(k))
            .map(|(_, v)| v.to_string())
    })
}

fn read_entry(file: &str, data: &[u8]) -> Option<Entry> {
    let names = ["resourceType", "id", "url", "version", "supplements", "content", "derivation"];
    let mut found: HashMap<&str, String> = scan::root_properties(data, &names, &["identifier", "uniqueId"]).into_iter().collect();
    let mut take = |name: &str| found.remove(name).filter(|v| !v.is_empty());
    let mut entry = Entry {
        file: file.to_string(),
        resource_type: take("resourceType")?,
        id: take("id"),
        url: take("url"),
        version: take("version"),
        supplements: take("supplements"),
        content: take("content"),
        derivation: take("derivation"),
        identifiers: None,
    };
    entry.identifiers = match entry.resource_type.as_str() {
        "NamingSystem" => take("uniqueId"),
        "CodeSystem" => take("identifier"),
        _ => None,
    };
    if let Some((url, version)) = entry.url.as_deref().and_then(convert::split_code_system) {
        (entry.version, entry.url) = (Some(version.to_string()), Some(url));
    }
    Some(entry)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn places_files() {
        assert_eq!(file_name("package/a.json"), Some("a.json"));
        assert_eq!(file_name("./package/other/a.json"), Some("other/a.json"));
        assert_eq!(file_name("other/a.json"), Some("other/a.json"));
        assert_eq!(file_name("package/custom/a.json"), None);
        assert_eq!(file_name("a.json"), None);
    }

    #[test]
    fn ignores_the_index_of_an_archive() {
        let read = |is_installed: bool| {
            let mut reader = Reader { is_installed, ..Reader::default() };
            let files = [
                ("package/package.json", r#"{"name": "a.b", "version": "1.0.0", "fhirVersions": ["6.0.0-ballot5"]}"#),
                ("package/.index.json", r#"{"index-version": 2, "files": []}"#),
                ("package/ValueSet-b.json", r#"{"resourceType": "ValueSet", "url": "http://b"}"#),
                ("package/CodeSystem-a.json", r#"{"resourceType": "CodeSystem", "url": "http://a"}"#),
            ];
            for (name, text) in files {
                reader.add(name, || Ok(text.as_bytes().to_vec())).unwrap();
            }
            reader.finish().unwrap().entries.iter().map(|e| e.file.clone()).collect::<Vec<_>>()
        };
        assert_eq!(read(false), ["CodeSystem-a.json", "ValueSet-b.json"]);
        assert!(read(true).is_empty());
    }

    #[test]
    fn knows_identifiers_and_counts_what_they_take() {
        let mut reader = Reader::default();
        for (name, text) in [
            ("package.json", r#"{"name": "a.b", "version": "1.0.0", "fhirVersions": ["4.0.1"]}"#),
            ("NamingSystem-n.json", r#"{"resourceType": "NamingSystem", "uniqueId": [{"value": "urn:oid:1.2"}, {"value": "http:\/\/n"}]}"#),
            // It is not repeated in STU3.
            ("CodeSystem-c.json", r#"{"resourceType": "CodeSystem", "url": "http://c", "identifier": {"value": "urn:oid:1.2"}}"#),
            ("ValueSet-v.json", r#"{"resourceType": "ValueSet", "url": "http://v", "identifier": [{"value": "urn:oid:1.3"}]}"#),
        ] {
            reader.add(&format!("package/{name}"), || Ok(text.into())).unwrap();
        }
        let package = reader.finish().unwrap();
        let before = package.size();
        let has = |file: &str, value: &str| package.may_identify(file, value);
        assert!(has("NamingSystem-n.json", "urn:oid:1.2") && has("NamingSystem-n.json", "http://n") && has("CodeSystem-c.json", "urn:oid:1.2"));
        assert!(!has("CodeSystem-c.json", "http://n") && !has("ValueSet-v.json", "urn:oid:1.3"));
        assert!(package.size() > before);
    }

    #[test]
    fn folders_have_the_order_of_a_map() {
        let mut reader = Reader::default();
        for name in ["package.json", "ValueSet-b.json", "example/ValueSet-b.json", "other/ValueSet-b.json", "xml/ValueSet-b.json"] {
            let text = match name {
                "package.json" => r#"{"name": "a.b", "version": "1.0.0", "fhirVersions": ["4.0.1"]}"#,
                _ => r#"{"resourceType": "ValueSet", "url": "http://b"}"#,
            };
            reader.add(&format!("package/{name}"), || Ok(text.into())).unwrap();
        }
        let package = reader.finish().unwrap();
        let files: Vec<_> = package.entries.iter().map(|e| e.file.clone()).collect();
        assert_eq!(files, ["example/ValueSet-b.json", "xml/ValueSet-b.json", "ValueSet-b.json", "other/ValueSet-b.json"]);
        assert_eq!(package.given_as_file().entries.len(), 1);
    }

    #[test]
    fn notices_json_names() {
        let mentions = |text: &str| mentions_json_name(text.as_bytes());
        assert!(mentions(r#"{"url":"http:\/\/x\/elementdefinition-json-name"}"#));
        assert!(mentions(r#"{"url":"http://x/json\u002dname"}"#) && mentions("json\u{FEFF}-name"));
        assert!(!mentions(r#"{"url":"http://x/json-key","name":"é\n"}"#));
    }
}
