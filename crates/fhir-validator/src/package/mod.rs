//! FHIR NPM packages, read from `.tgz` files into memory.
//!
//! Own texts: Java has no store, no lock and no prepared packages, and does not check what it unpacks.

pub(crate) mod archive;
mod beside;
mod cache;
mod lock;
mod names;
mod pin;
mod prepared;
pub(crate) mod scan;
pub mod store;

pub use cache::Cache;
pub use lock::{Lock, Locked};
pub use store::{digest, Store};

use crate::convert::{self, Found, Object, Release};
use crate::definitions::{Outline, StructureDefinition, Traits};
use crate::fhirpath::text::hash_order;
use crate::json::{self, Node};
use crate::version;
pub(crate) use prepared::VERSION as SOURCE;
pub use archive::Sizes;
use prepared::{Place, Texts};
pub(crate) use scan::root_properties;
use std::borrow::Cow;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::io::{Read, Write};
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

/// The invariants of types, by file.
type Invariants = BTreeMap<String, Vec<(String, Option<String>)>>;

/// What the structures can be found by, by file.
type AllTraits = BTreeMap<String, Option<Traits>>;

/// The concepts of a code system that was read without them.
#[derive(Clone)]
pub struct Unread {
    package: Arc<Package>,
    file: String,
}

impl std::fmt::Debug for Unread {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        write!(f, "the rest of {} in {}", self.file, self.package.info.vid())
    }
}

impl Unread {
    /// The whole code system, for one use.
    pub(crate) fn read(&self) -> Node {
        self.package.definition(&self.file).expect("its text was checked")
    }

    /// The whole code system, which is kept.
    pub(crate) fn whole(&self) -> Arc<Node> {
        self.package.shared_definition(&self.file).expect("its text was checked")
    }

    /// Adds what its concepts take.
    pub(crate) fn count(&self, bytes: usize) {
        self.package.size.fetch_add(bytes, Ordering::Relaxed);
    }
}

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
/// From this length on, a code system is first read without its concepts. If they are needed, its text is gone through twice: that is too
/// much for v3-ActCode, which has 1.5 MB and is needed for every encounter.
const LARGE_SYSTEM: usize = 4 << 20;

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
    /// External on-demand backing for `Stored::Lazy` files.
    backing: Option<Arc<dyn LazyBacking>>,
    /// Definitions that have been read. They depend on nothing outside the package.
    definitions: Mutex<HashMap<String, Arc<Node>>>,
    structures: Mutex<HashMap<String, Arc<StructureDefinition>>>,
    /// The files of definitions that have a list or an object in the wrong place, of those that have been read.
    misshapen: Mutex<HashSet<String>>,
    has_misshapen: AtomicBool,
    /// Large code systems without their concepts, or nothing for those that have to be read whole.
    systems: Mutex<HashMap<String, Option<Arc<Node>>>>,
    /// The versions of the package's own definitions, for a core package.
    pins: OnceLock<pin::Pins>,
    is_pinned: bool,
    /// See `given_as_file`.
    is_given_as_file: bool,
    /// For a core package beside another one.
    patch: Option<beside::Patch>,
    /// Bytes of the files, and of what was read from them, roughly.
    size: AtomicUsize,
    /// Whether it is worth having a prepared form, and has none.
    is_unprepared: bool,
    /// The entries by the hash of their URL and of their id, in the order of the hashes.
    by_name: OnceLock<Vec<(u64, u32)>>,
    longest_name: OnceLock<usize>,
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
    /// Those that had to be read from the definition. There can be hundreds that are not needed for anything else, so the
    /// definitions are not kept.
    read_traits: Mutex<HashMap<String, Option<Arc<Traits>>>>,
    /// The files of naming systems and code systems by their identifiers. It may also have files that cannot be used.
    /// With the length of the longest.
    identified: OnceLock<(usize, HashMap<String, Vec<String>>)>,
    /// The files of structures that may give their content a name in JSON.
    json_named: OnceLock<HashSet<String>>,
}

/// Marks the code system defined inside a DSTU2 value set, which has no file of its own.
const INLINE_SYSTEM: &str = "#codesystem";

impl Package {
    /// What Java loads if it is given the file of a package. If it has installed the package, it also finds what is in folders
    /// of its own, and the guide itself. It makes a list of the files, in which those are missing that are not quite JSON.
    pub fn given_as_file(mut self) -> Package {
        let mut entries = std::mem::take(&mut self.entries);
        // Here the name of a file makes no difference.
        let mut others: Vec<_> = self.files.keys().filter(|f| !entries.iter().any(|e| e.file == **f)).cloned().collect();
        others.sort();
        let others = others.iter().filter_map(|f| read_entry(f, &self.data(f)?));
        entries.extend(others.filter(|e| LOADED_TYPES.contains(&e.resource_type.as_str())));
        let entries = entries.into_iter().filter(|e| !e.file.contains('/') && e.resource_type != "ImplementationGuide");
        self.entries = entries.filter(|e| self.data(&e.file).is_some_and(|d| scan::has_object(&d))).collect();
        self.is_given_as_file = true;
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

    /// The same, but refuses what is larger.
    pub(crate) fn from_tgz_within(data: &[u8], sizes: Sizes) -> Result<Package, String> {
        Ok(Package::read_archive(data, Reader { sizes, ..Reader::default() })?.complete())
    }

    fn from_reader(source: impl Read) -> Result<Package, String> {
        Ok(Package::read_archive(source, Reader::default())?.complete())
    }

    /// Reads everything but what needs the texts once more: see `complete`.
    fn read_archive(source: impl Read, mut reader: Reader) -> Result<Package, String> {
        let mut archive = archive::Archive::with_limit(flate2::read::GzDecoder::new(source), reader.sizes);
        let mut names = names::Names::default();
        while let Some(entry) = archive.next_entry()? {
            if entry.is_folder {
                names::check_path(&entry.name)?;
            } else {
                names.check(&entry.name)?;
                reader.add(&entry.name.replace('\\', "/"), || archive.read())?;
            }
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

    /// The length of the longest URL or id.
    pub(crate) fn longest_name(&self) -> usize {
        *self.longest_name.get_or_init(|| self.entries.iter().flat_map(|e| [&e.url, &e.id]).flatten().map(String::len).max().unwrap_or(0))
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
        let is_one = |e: &Entry| [&e.url, &e.id].into_iter().flatten().any(|name| crate::catalog::is_ambiguous(name));
        self.ambiguous.get_or_init(|| (0..self.entries.len()).filter(|i| is_one(&self.entries[*i])).map(|i| i as u32).collect())
    }

    /// Whether a code system or naming system may have this identifier. If not, there is no need to read it.
    pub fn may_identify(&self, file: &str, value: &str) -> bool {
        let (longest, table) = self.identified.get_or_init(|| {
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
            (table.keys().map(String::len).max().unwrap_or(0), table)
        });
        file.ends_with(INLINE_SYSTEM) || value.len() <= *longest && table.get(value).is_some_and(|files| files.iter().any(|f| f == file))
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
        self.read_definition(file, &mut false)
    }

    /// The file that an entry is from. The code system in a value set of R2 has a name of its own.
    pub(crate) fn real_name(file: &str) -> &str {
        file.strip_suffix(INLINE_SYSTEM).unwrap_or(file)
    }

    /// The same, and whether it has something that its release does not know.
    fn read_definition(&self, file: &str, is_foreign: &mut bool) -> Result<Node, String> {
        let release = self.release()?;
        let node = match file.strip_suffix(INLINE_SYSTEM) {
            Some(real) => {
                let mut read = self.resource(real)?;
                self.keep_known(file, &mut read, release);
                convert::inline_code_system(&read).ok_or_else(|| format!("no code system in {real}"))?
            }
            None => {
                let mut read = self.resource(file)?;
                *is_foreign = self.keep_known(file, &mut read, release);
                convert::to_current(read, &self.info.fhir_version)?
            }
        };
        Ok(self.corrected(node, release))
    }

    /// Removes what the release does not know, and returns whether there was anything. The core packages have nothing of other releases.
    fn keep_known(&self, file: &str, read: &mut Node, release: Release) -> bool {
        let is_core = version::is_core_package(&self.info.id);
        if is_core || matches!(self.files.get(file), Some(Stored::Kept(p)) if p.is_known) {
            debug_assert!(is_core || convert::keep_known(&mut read.clone(), release) == Found::default(), "{file}");
            return false;
        }
        let found = convert::keep_known(read, release);
        if found.is_misshapen {
            self.misshapen.lock().unwrap().insert(file.to_string());
            self.has_misshapen.store(true, Ordering::Release);
        }
        found != Found::default()
    }

    fn release(&self) -> Result<Release, String> {
        Release::of(&self.info.fhir_version).ok_or_else(|| format!("Unsupported FHIR version {}", self.info.fhir_version))
    }

    fn corrected(&self, mut node: Node, release: Release) -> Node {
        // JAVA-BUG(repairs-only-when-installed): Java repairs some definitions, such as the constraint vs-1 of vital signs, only on the way of
        // packages that are installed. Right would be to do it here, too.
        if !self.is_given_as_file {
            convert::fix_installed(&mut node, release);
        }
        convert::fix_loaded(&mut node);
        if let Some(patch) = self.patch {
            patch.apply(&mut node);
        }
        convert::fix_registered(&mut node, &self.info);
        if self.is_pinned && version::is_core_package(&self.info.id) {
            self.pins.get_or_init(|| pin::Pins::new(&self.entries)).apply(&mut node);
        }
        node
    }

    /// Whether a definition that has been read from this file had a list or an object in the wrong place. Java's parser stops at
    /// that. What is left of it only serves to find it, so that it can be said that it is refused. With an unknown code or a wrong
    /// date, at which the parser stops too, the definition can be used.
    pub fn is_misshapen(&self, file: &str) -> bool {
        self.has_misshapen.load(Ordering::Acquire) && self.misshapen.lock().unwrap().contains(file)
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

    /// A code system as `definition` gives it, but without its concepts, if it is a large one. Most are only asked for their version or
    /// status, and the concepts of some take hundreds of megabytes. It is read whole if its concepts have something that counts for
    /// all of it.
    pub(crate) fn system_without_concepts(self: &Arc<Package>, file: &str) -> Option<(Arc<Node>, Unread)> {
        let known = self.systems.lock().unwrap().get(file).cloned();
        let node = known.unwrap_or_else(|| {
            let node = self.read_without_concepts(file).map(Arc::new);
            self.systems.lock().unwrap().entry(file.to_string()).or_insert(node).clone()
        });
        Some((node?, Unread { package: self.clone(), file: file.to_string() }))
    }

    fn read_without_concepts(&self, file: &str) -> Option<Node> {
        let length = match self.files.get(file)? {
            Stored::Plain(data) => data.len(),
            Stored::Packed(data) => data.len() * 10,
            Stored::Kept(place) => place.plain as usize,
            Stored::Lazy(plain) => *plain,
        };
        if length < LARGE_SYSTEM || self.definitions.lock().unwrap().contains_key(file) {
            return None;
        }
        let release = self.release().ok()?;
        // A list or an object in the wrong place is noticed when all is read, and whether the file has one must not depend on that.
        let concept = Object::of("CodeSystem", release).and_then(|system| system.under("concept")?.object);
        let is_fit = |concepts: &[u8]| concept.is_none_or(|known| scan::has_only(concepts, known));
        let rest = scan::without_array(&self.data(file)?, "concept", "modifierExtension", is_fit)?;
        let mut read = parse_bytes(&rest).ok()?;
        self.keep_known(file, &mut read, release);
        let node = self.corrected(convert::to_current(read, &self.info.fhir_version).ok()?, release);
        debug_assert_eq!(Ok(&node), self.definition(file).map(without_concepts).as_ref());
        self.size.fetch_add(rest.len() * TREE_FACTOR, Ordering::Relaxed);
        Some(node)
    }

    /// A structure definition, reading each file once. `info` is that of this package. None is made of a file that is refused.
    pub fn structure(
        &self,
        file: &str,
        info: Option<&Arc<PackageInfo>>,
    ) -> Option<Arc<StructureDefinition>> {
        if let Some(sd) = self.structures.lock().unwrap().get(file) {
            return Some(sd.clone());
        }
        let source = self.definition(file).ok().filter(|_| !self.is_misshapen(file))?;
        let sd = StructureDefinition::read(source, info.cloned());
        self.count(file);
        let mut known = self.structures.lock().unwrap();
        Some(known.entry(file.to_string()).or_insert(Arc::new(sd)).clone())
    }

    /// What there is to know about a structure. Those of types are kept, so their files need not be read for it.
    pub fn outline(&self, file: &str, info: &Arc<PackageInfo>) -> Option<Arc<Outline>> {
        match self.outlines.get(file) {
            Some(known) => known.clone(),
            None => self.structure(file, Some(info)).map(|sd| sd.outline()).or_else(|| Some(self.rest_of(file, info)?.outline())).map(Arc::new),
        }
    }

    /// The outlines of all types, or nothing for a file that is not a definition. Of the profiles, which are far more in
    /// some packages, none is needed at the beginning.
    ///
    /// With them, the invariants of those types that have a snapshot, and the traits of all structures and the files of those that have
    /// nothing that their release does not know.
    fn outline_types(&self) -> (HashMap<String, Option<Arc<Outline>>>, Invariants, AllTraits, Vec<String>) {
        let (mut outlines, mut invariants, mut traits, mut known) = (HashMap::new(), Invariants::new(), BTreeMap::new(), Vec::new());
        for e in self.entries.iter().filter(|e| e.resource_type == "StructureDefinition") {
            let mut is_foreign = false;
            let sd = self.read_definition(&e.file, &mut is_foreign).ok().map(|node| StructureDefinition::read(node, None));
            if sd.is_some() && !is_foreign {
                known.push(e.file.clone());
            }
            let outline = sd.as_ref().map(|sd| Arc::new(sd.outline()));
            traits.insert(e.file.clone(), sd.as_ref().map(StructureDefinition::traits));
            if e.derivation.as_deref() != Some("constraint") {
                if let Some(sd) = sd.filter(|sd| !sd.lacks_snapshot()) {
                    invariants.insert(e.file.clone(), sd.invariants());
                }
                outlines.insert(e.file.clone(), outline);
            }
        }
        (outlines, invariants, traits, known)
    }

    /// A structure to find it by, which may be of a file that is refused. Then what has the wrong shape is not in it.
    fn rest_of(&self, file: &str, info: &Arc<PackageInfo>) -> Option<StructureDefinition> {
        self.definition(file).ok().map(|node| StructureDefinition::read(node, Some(info.clone())))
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
            None => self.traits_of_definition(file, info),
        }
    }

    fn traits_of_definition(&self, file: &str, info: &Arc<PackageInfo>) -> Option<Arc<Traits>> {
        if let Some(sd) = self.structures.lock().unwrap().get(file) {
            return Some(Arc::new(sd.traits()));
        }
        if let Some(known) = self.read_traits.lock().unwrap().get(file) {
            return known.clone();
        }
        let found = self.rest_of(file, info).map(|sd| Arc::new(sd.traits()));
        self.read_traits.lock().unwrap().insert(file.to_string(), found.clone());
        found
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
    writer: Option<prepared::Sender>,
    sizes: Sizes,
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
        // JAVA-BUG(ig-r4-in-a-name): published guides have their guide resource a second time, converted to R4, as `ig-r4.json`. Java looks for these
        // letters anywhere in the path. Right would be to leave out only that file.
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
            writer.send(prepared::Text { name, data, is_structure })?;
        }
        Ok(())
    }

    fn finish(self) -> Result<Package, String> {
        let size = self.files.values().map(|f| match f {
            Stored::Plain(data) | Stored::Packed(data) => data.len(),
            Stored::Kept(_) | Stored::Lazy(_) => 0,
        });
        let identifiers: usize = self.entries.values().filter_map(|e| e.identifiers.as_ref()).map(String::len).sum();
        let manifest = self.manifest.ok_or("no package.json")?;
        let info = read_info(&manifest)?;
        // JAVA-BUG(ig-r4-in-a-name): the path has the name of the package, too.
        let mut entries = if info.vid().contains("ig-r4") { BTreeMap::new() } else { self.entries };
        // Whatever says that it is a core package counts as one here. See `catalog::Catalog::names` for those of FHIR itself.
        if matches!(manifest.str_at("type"), Some("fhir.core" | "Core")) && !version::is_core_package(&info.id) {
            entries.retain(|_, e| !e.is_license_system());
        }
        Ok(Package {
            size: AtomicUsize::new(size.sum::<usize>() + identifiers),
            is_unprepared: self.writer.is_none() && self.kept >= prepared::LEAST,
            info,
            entries: in_index_order(entries, &self.indexes),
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

/// The dates of core packages that do not say theirs. Any other package without one counts as new.
fn core_date(id: &str) -> Option<String> {
    let date = match id {
        "hl7.fhir.r2.core" => "20151024000000",
        "hl7.fhir.r2b.core" => "20160330000000",
        "hl7.fhir.r3.core" => "20191024000000",
        "hl7.fhir.r4.core" => "20191030000000",
        "hl7.fhir.r4b.core" => "20211220000000",
        "hl7.fhir.r5.core" => "20211219000000",
        _ => return None,
    };
    Some(date.into())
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
    // JAVA-BUG(folders-of-a-package): a package with a current index has its files in all folders, in the order of the
    // hash codes of their names, and any other one (`without_folders`) only those in `package`. Right would be the same
    // for both, in a fixed order.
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

fn without_concepts(mut node: Node) -> Node {
    crate::tree::list_mut(&mut node, "concept").clear();
    node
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
        date: text(n, "date").or_else(|| core_date(&id)).filter(|d| d.len() > 12 && d.bytes().take(13).all(|b| b.is_ascii_digit())),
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
    fn a_guide_that_says_it_is_core_has_no_licenses_unless_it_is_given_as_a_file() {
        let package = |kind: &str| {
            let mut reader = Reader::default();
            let manifest = format!(r#"{{"name": "a.b", "version": "1.0.0", "type": "{kind}", "fhirVersions": ["4.0.1"]}}"#);
            reader.add("package/package.json", || Ok(manifest.into())).unwrap();
            let system = r#"{"resourceType": "CodeSystem", "id": "spdx-license", "url": "http://s"}"#;
            reader.add("package/CodeSystem-spdx-license.json", || Ok(system.into())).unwrap();
            reader.finish().unwrap()
        };
        assert_eq!(["Core", "fhir.core", "IG"].map(|k| (package(k).entries.len(), package(k).given_as_file().entries.len())), [(0, 1), (0, 1), (1, 1)]);
    }

    #[test]
    fn a_name_with_ig_r4_hides_definitions_unless_the_package_is_given_as_a_file() {
        let package = |name: &str| {
            let mut reader = Reader::default();
            let date = if name == "a.b" { r#""date": "20240101", "# } else { "" };
            let manifest = format!(r#"{{"name": "{name}", "version": "1.0.0", {date}"fhirVersions": ["4.0.1"]}}"#);
            reader.add("package/package.json", || Ok(manifest.into())).unwrap();
            for file in ["StructureDefinition-config-r4.json", "StructureDefinition-p.json"] {
                reader.add(&format!("package/{file}"), || Ok(r#"{"resourceType": "StructureDefinition", "url": "http://p"}"#.into())).unwrap();
            }
            reader.finish().unwrap()
        };
        let count = |name: &str| (package(name).entries.len(), package(name).given_as_file().entries.len());
        assert_eq!((count("a.b"), count("a.config-r4")), ((1, 2), (0, 2)));
        // A date that Java cannot read is like none, and that of the core is known.
        assert_eq!((&package("a.b").info.date, package("hl7.fhir.r4.core").info.date.as_deref()), (&None, Some("20191030000000")));
    }

    #[test]
    fn vital_signs_are_repaired_if_the_package_is_installed() {
        let read = |as_file: bool| {
            let mut reader = Reader::default();
            reader.add("package/package.json", || Ok(r#"{"name": "a.b", "version": "1.0.0", "fhirVersions": ["4.0.1"]}"#.into())).unwrap();
            let profile = r#"{"resourceType": "StructureDefinition", "url": "http://p", "kind": "resource", "type": "Observation",
                "baseDefinition": "http://hl7.org/fhir/StructureDefinition/vitalsigns", "differential": {"element": [
                    {"id": "Observation", "path": "Observation", "constraint": [{"key": "vs-1", "severity": "error", "human": "x", "expression": "old"}]}]}}"#;
            reader.add("package/StructureDefinition-p.json", || Ok(profile.into())).unwrap();
            let package = reader.finish().unwrap();
            let package = if as_file { package.given_as_file() } else { package };
            package.definition("StructureDefinition-p.json").unwrap().to_string().contains("\"old\"")
        };
        assert!(!read(false) && read(true));
    }

    #[test]
    fn notices_json_names() {
        let mentions = |text: &str| mentions_json_name(text.as_bytes());
        assert!(mentions(r#"{"url":"http:\/\/x\/elementdefinition-json-name"}"#));
        assert!(mentions(r#"{"url":"http://x/json\u002dname"}"#) && mentions("json\u{FEFF}-name"));
        assert!(!mentions(r#"{"url":"http://x/json-key","name":"é\n"}"#));
    }
}
