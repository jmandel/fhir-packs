//! What content is validated with, as the options say: packages, and access to servers. The command and the
//! server both use this.

use crate::console::{Console, Milestones, Thrown, ERROR, IO};
use crate::options::{Options, RELEASE};
use crate::sources::{self, Reader};
use fhir_validator::budget::{self, Budget};
use fhir_validator::context::{check_reference, Context};
use fhir_validator::convert::Release;
use fhir_validator::json::Node;
use fhir_validator::element::Format;
use fhir_validator::fhirpath::text::hash_order;
use fhir_validator::formats::HEALTH_CARD_PACKAGE;
use fhir_validator::formats::web::{NoWeb, StoredIssuers, Web};
use fhir_validator::library::{add_definition, add_named_definition, check_resource, claims, full_version, NO_GUIDE, Always, Choice, Claims, Library, MAP, Place, Room, Wanted, World, Worlds};
use fhir_validator::online::access::{Access, Log, Settings as NetworkSettings};
use fhir_validator::online::fetcher::{latest_packages, standard_packages, Internet, Online, OnlyLoaded};
use fhir_validator::online::log::TextLog;
use fhir_validator::online::packages::{resources_in_list, Packages, Published};
use fhir_validator::online::terminology::{release_name, Live, Options as LiveOptions};
use fhir_validator::online::Client;
use fhir_validator::package::{digest, Cache, Lock, Locked, Package, PackageInfo, Store};
use fhir_validator::terminology::model::Coding;
use fhir_validator::terminology::parameters::Parameters;
use fhir_validator::terminology::{NoServer, Server, Shared, Terminology};
use fhir_validator::validator::advisor::{Advisor, Fetcher, ReferencePolicy, Standard, Suppressions};
use fhir_validator::validator::settings::Settings;
use fhir_validator::validator::{ends_java, Validator};
use fhir_validator::version;
use std::collections::{BTreeSet, HashMap};
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex, RwLock};
use std::time::Duration;

/// Java's command line uses plain English, whatever the locale of the machine.
pub const LOCALE: &str = "en";
/// What a context may add to its packages by what it works out, before it begins again. Content can ask for ever new
/// things.
const MOST_DERIVED: usize = 400 << 20;
/// How much of the memory of the machine or container a server may hold before it ends a request, in percent. The rest is for
/// what is free inside the program, for its stacks, and for other programs.
pub const MOST_OF_SYSTEM: usize = 70;
/// The same if `-memory` is larger than that.
const MOST_AT_ALL: usize = 80;
/// How long a request waits for room at most. That is long because it only waits for others that came earlier, of which there
/// are fewer than threads, and all are being worked on.
const PATIENCE: Duration = Duration::from_secs(120);
/// For answers of terminology servers that a server of ours keeps.
const MEMORY_FOR_ANSWERS: usize = 64 << 20;

/// Where the packages for content come from.
enum Source {
    /// The same for all content, as in Java.
    Fixed(RwLock<Arc<World>>, Arc<Packages>),
    /// Chosen for each content from all that the lock has.
    Library(RwLock<Arc<Shelf>>),
}

/// A library, and the guides that everyone gets.
struct Shelf {
    worlds: Worlds,
    always: Vec<String>,
    digest: String,
}

pub struct Engine {
    pub options: Options,
    source: Source,
    /// For all that is worked on. It has a limit if packages are chosen from a library: only then can anything be dropped.
    room: Arc<Room>,
    /// What a server may hold before it ends requests, as far as that is known.
    most_memory: Option<usize>,
    /// The network, if any option asks for it.
    access: Option<Access>,
    /// Connections by what servers call the version of FHIR.
    servers: Mutex<HashMap<&'static str, Arc<Live>>>,
    /// Types that a structure may define besides those of FHIR itself, from the file that an option names. Without it a
    /// validator asks the registry on the web when it needs them, as in Java.
    additional_resources: Option<BTreeSet<String>>,
    /// From `-expansion-parameters`, in place of the usual ones.
    parameters: Mutex<Option<Parameters>>,
    /// The content of `-advisor-file`.
    advice: Option<Advice>,
    /// Profiles that all files have to fit, and that no package or guide has.
    pub unknown_profiles: Vec<String>,
}

/// Which messages not to show.
enum Advice {
    Json(Node),
    Text(String),
}

impl Advice {
    fn read(file: &str) -> Result<Advice, Thrown> {
        let text = std::fs::read_to_string(file).map_err(|e| format!("{file}: {e}"))?;
        Ok(match file.ends_with(".json") {
            true => {
                let path = std::path::absolute(file).unwrap_or(file.into());
                let failed = |e: String| Thrown::new(IO, format!("{e} from '{}'", path.display()));
                Advice::Json(fhir_validator::json::parse_json5(&text).map_err(failed)?)
            }
            false => Advice::Text(text),
        })
    }

    fn over(&self, base: Rc<dyn Advisor>) -> Result<Suppressions, String> {
        match self {
            Advice::Json(n) => Suppressions::from_json(n, base),
            Advice::Text(t) => Suppressions::from_text(t, base),
        }
    }
}

/// Packages for some content, and how they were found.
pub struct Chosen {
    pub world: Arc<World>,
    /// Profiles and extensions that no package has.
    pub missing: Vec<String>,
    /// Of the lock, if there is one.
    pub digest: Option<String>,
}

fn parameters(o: &Options) -> Parameters {
    let mut parameters = Parameters::standard(LOCALE);
    parameters.set_snomed_edition(Some(&o.snomed));
    // Java learns the language last. The order counts for finding stored answers.
    parameters.0.sort_by_key(|p| p.name == "defaultDisplayLanguage");
    parameters
}

/// Access to the network, if any option asks for it.
pub fn access(o: &Options) -> Result<Option<Access>, String> {
    if !o.uses_network() {
        return Ok(None);
    }
    let mut settings = NetworkSettings::default();
    if let Some(file) = &o.settings {
        let name = file.display();
        let text = std::fs::read_to_string(file).map_err(|e| format!("{name}: {e}"))?;
        let (read, prohibited) = NetworkSettings::read(&text).map_err(|e| format!("{name}: {e}"))?;
        if prohibited {
            return Err(format!("{name} prohibits access to the network"));
        }
        settings = read;
    }
    settings.protect &= !o.unprotected;
    #[cfg(feature = "tape")]
    if o.tape.answers.is_some() || o.tape.log.is_some() {
        let TapeOptions { answers, log, bodies, only } = &o.tape;
        use crate::options::TapeOptions;
        use fhir_validator::online::tape::Tape;
        // Without a log it must not go to the web instead.
        let log = log.as_deref().ok_or("-tape-answers needs -tape-log")?;
        return Ok(Some(match answers {
            Some(file) => Access::new(Arc::new(Tape::replay(file, log, bodies)?), settings).with_pause(std::time::Duration::ZERO),
            None => Access::new(Arc::new(Tape::record(Arc::new(Client::default()), only.clone(), log, bodies)?), settings),
        }));
    }
    Ok(Some(Access::new(Arc::new(Client::default()), settings)))
}

/// Connects to the terminology server for a version of FHIR.
fn connect(o: &Options, address: &str, version: &str, access: &Access) -> Result<Live, String> {
    let log = o.tx_log.as_deref().map(TextLog::create).transpose()?;
    let options = LiveOptions {
        ecosystem: o.ecosystem.clone(),
        cache: o.tx_cache.clone().filter(|_| o.server.is_none()),
        log: log.map(|l| Arc::new(l) as Arc<dyn Log>),
        allow_non_conformant: o.any_server,
        // Requests to a server of ours come at the same time, and their results must not depend on each other.
        use_server_cache: o.server.is_none(),
        memory: if o.server.is_some() { MEMORY_FOR_ANSWERS } else { 0 },
        ..LiveOptions::new(address, version)
    };
    let live = Live::connect(options, access.clone(), parameters(o));
    live.map_err(|e| {
        let hint = match ["/r3", "/r4", "/r5", "/r6"].iter().any(|r| address.trim_end_matches('/').ends_with(r)) {
            true => String::new(),
            false => format!("\nMany servers have an address for each version of FHIR. Perhaps this is '{}/{RELEASE}'", address.trim_end_matches('/')),
        };
        format!("Unable to connect to terminology server at {address}. Use parameter '-tx n/a' to run without using terminology services to validate LOINC, SNOMED, ICD-X etc. Error = {e}{hint}")
    })
}

/// Whether a file in the folder of `-txCache` is one that a validator writes there, Java's or this one. Others may be in it too.
fn is_cache_file(name: &str) -> bool {
    let is_external = || {
        let id = name.strip_prefix("vs-").or(name.strip_prefix("cs-")).and_then(|n| n.strip_suffix(".json"));
        id.is_some_and(|id| {
            let is_right = |(i, c): (usize, char)| if [8, 13, 18, 23].contains(&i) { c == '-' } else { matches!(c, '0'..='9' | 'a'..='f') };
            id.len() == 36 && id.chars().enumerate().all(is_right)
        })
    };
    name.ends_with(".cache")
        || name.ends_with(".cache.nonce")
        || name.ends_with(".tmp") && name.contains(".cache.")
        || ["version.ctl", "servers.ini", "vs-externals.json", "cs-externals.json"].contains(&name)
        || is_external()
}

/// Deletes the files of a terminology cache, and nothing else that is in its folder.
fn clear_tx_cache(folder: &Path) -> std::io::Result<()> {
    let Ok(files) = std::fs::read_dir(folder) else { return Ok(()) };
    for file in files {
        let file = file?;
        if file.file_name().to_str().is_some_and(is_cache_file) && !file.file_type()?.is_dir() {
            std::fs::remove_file(file.path())?;
        }
    }
    Ok(())
}

/// What to do about a package that is missing.
pub fn explain(o: &Options, problem: String) -> String {
    let (Some(lock), Some(store)) = (&o.lock, &o.store) else { return problem };
    let (lock, store) = (lock.display(), store.display());
    if let Some(name) = problem.strip_prefix(NO_GUIDE) {
        let again = if o.server.is_some() { ", and start the server again" } else { "" };
        return format!("{problem}. To add it: validate -store {store} -lock {lock} -write-lock {lock} -online -ig {name}{again}");
    }
    format!("{problem}\nThe lock is {lock}. '-write-lock' adds to a lock, and '-online' downloads what the store does not have")
}

/// Files with definitions: names that end with their format, and content.
pub type Definitions = Vec<(String, String)>;

/// The name that Java gives a file with definitions, which ends with its format.
fn with_ending(name: &str, format: Format) -> Option<String> {
    let ending = match format {
        Format::Json => ".json",
        Format::Xml => ".xml",
        Format::Fml => MAP,
        Format::Text => ".txt",
        _ => return None,
    };
    let start = name.rsplit_once('.').map_or(name, |(s, _)| s);
    Some(if name.ends_with(ending) { name.into() } else { format!("{start}{ending}") })
}

/// What a folder has that can be definitions, by path. With `recurse`, also what its folders have.
pub fn content_of_folder(reader: &Reader, folder: &Path, recurse: bool) -> Result<Vec<(String, sources::Content)>, Thrown> {
    let mut found = reader.read_folder(&folder.display().to_string())?;
    if recurse {
        let all = std::fs::read_dir(folder).into_iter().flatten().flatten();
        let mut folders: Vec<PathBuf> = all.map(|f| f.path()).filter(|f| f.is_dir()).collect();
        folders.sort();
        for f in folders {
            found.extend(content_of_folder(reader, &f, true)?);
        }
    }
    Ok(found)
}

/// The files with definitions in a folder, or the one file. Also what Java says about those that it cannot use. `context`
/// is for files whose names do not say what they are.
fn definitions_in(path: &Path, recurse: bool, context: &Context, console: Console) -> Result<(Definitions, Vec<String>), Thrown> {
    let context = || Ok(Arc::new(context.clone()));
    let reader = Reader { context: &context, web: &NoWeb, online: false, console };
    let name = path.display().to_string();
    let found = if path.is_dir() {
        content_of_folder(&reader, path, recurse)?
    } else {
        let content = reader.read(&name).map_err(|_| Thrown::fhir(format!("Unable to find/resolve/read -ig {name}")))?;
        vec![(name, content)]
    };
    let (mut all, mut refused) = (Vec::new(), Vec::new());
    for (name, content) in found {
        match with_ending(&name, content.format) {
            Some(n) => all.push((n, fhir_validator::utf8::decode(&content.bytes).into_owned())),
            None => {
                let short = if path.is_dir() { name.rsplit('/').next().unwrap_or(&name) } else { &name };
                refused.push(format!("* load file: {short} - ignored due to error: Unsupported format for {short}"));
            }
        }
    }
    if path.is_dir() {
        all = in_order_of_names(all);
    }
    Ok((all, refused))
}

/// The files of a folder as Java loads them: from a map with their names, in which one replaces another of the same name
/// from a folder further out. Of two definitions with one URL and version, the one that is loaded last is used.
fn in_order_of_names(files: Definitions) -> Definitions {
    let short = |name: &str| name.rsplit('/').next().unwrap_or(name).to_string();
    let mut by_name: std::collections::HashMap<String, (String, String)> = Default::default();
    let mut names = Vec::new();
    for (name, text) in files {
        let key = short(&name);
        if by_name.insert(key.clone(), (name, text)).is_none() {
            names.push(key);
        }
    }
    hash_order(names).iter().filter_map(|n| by_name.remove(n)).collect()
}

/// What is loaded, for the user to see.
struct Progress {
    console: Console,
    time: Milestones,
}

impl Progress {
    /// Shows the packages that are new. `named` is what the last one was asked for as.
    fn loaded(&mut self, before: usize, context: &Context, named: &str) {
        let new: Vec<&PackageInfo> = context.packages().skip(before).collect();
        let last = new.len().wrapping_sub(1);
        for (i, p) in new.iter().enumerate() {
            let shown = match named.contains('#') || i != last {
                true if i == last => named.to_string(),
                true => p.vid(),
                false => format!("{named}#{}", p.version),
            };
            self.line(&shown, context.count_of(&p.vid()));
        }
        if new.is_empty() {
            self.line(named, 0);
        }
    }

    fn line(&mut self, name: &str, count: usize) {
        self.console.say(format!("  Load {name} - {count} resources ({})", self.time.next()));
    }
}

/// Loads what `-ig` names, and returns its `id#version`, or the name if it is no package of a server. Files that cannot
/// be used are left out, as in Java, which says why.
fn load_guide(context: &mut Context, packages: &Packages, o: &Options, name: &str, progress: &mut Progress) -> Result<String, Thrown> {
    let find = |p: &str| packages.load(p).map_err(|e| explain(o, e));
    let before = context.packages().count();
    // `[4.0]name` is a guide for that version.
    let (version, name) = match name.strip_prefix('[').and_then(|n| n.split_once(']')).filter(|(v, _)| !v.is_empty()) {
        Some((v, _)) if version::core_package(v).is_none() => return Err(Thrown::fhir(format!("Unsupported FHIR version: {v}"))),
        Some((v, rest)) => (v, rest),
        None => (o.version.as_str(), name),
    };
    let path = Path::new(name);
    let archive = path.join("package.tgz");
    if archive.is_file() {
        let package = Package::read(&archive)?;
        let files = files_of(context, packages, &package)?;
        load_files(context, packages, o, name, &package.info.fhir_version, files, Vec::new(), progress)?;
        return Ok(name.into());
    }
    if path.is_file() && name.ends_with(".tgz") {
        let package = Package::read(path)?.given_as_file();
        check_all(context, packages, &package)?;
        context.load_guide_package(Arc::new(package), &find)?;
        progress.loaded(before, context, name);
        return Ok(name.into());
    }
    if path.exists() {
        let (all, refused) = definitions_in(path, o.recurse, context, progress.console)?;
        load_files(context, packages, o, name, version, all, refused, progress)?;
        return Ok(name.into());
    }
    if name.starts_with("http://") || name.starts_with("https://") {
        let (url, wanted) = name.split_once('|').map_or((name, None), |(u, v)| (u, Some(v)));
        let id = packages.id_of(url).map(|id| wanted.map_or(id.clone(), |v| format!("{id}#{v}")));
        let package = match id {
            Some(id) => packages.load_listed(&id).map_err(|e| explain(o, e))?,
            None => match packages.published_at(name).map_err(|e| explain(o, e))? {
                Published::Package(p) => Arc::new(p),
                Published::Definition { is_xml, text } => {
                    let file = format!("{name}.{}", if is_xml { "xml" } else { "json" });
                    load_files(context, packages, o, name, version, vec![(file, text)], Vec::new(), progress)?;
                    return Ok(name.into());
                }
            },
        };
        let files = files_of(context, packages, &package)?;
        load_files(context, packages, o, name, &package.info.fhir_version, files, Vec::new(), progress)?;
        return Ok(name.into());
    }
    check_reference(name).map_err(Thrown::fhir)?;
    let package = find(name)?;
    let vid = package.info.vid();
    context.load_guide_package(package, &find)?;
    progress.loaded(before, context, name);
    Ok(vid)
}

/// What the parser for another version of FHIR than that of the context has to know. `None` if it is the same.
fn types_of(context: &Context, packages: &Packages, version: &str) -> Result<Option<Context>, String> {
    let core = version::core_package(version).filter(|_| Release::of(version) != Release::of(&context.version));
    core.map(|core| Ok(Context::new(packages.load(core)?))).transpose()
}

/// Reads all definitions of a package. Java does so if it is given the file of one, and ends if it cannot read something.
fn check_all(context: &Context, packages: &Packages, package: &Package) -> Result<(), Thrown> {
    let other = types_of(context, packages, &package.info.fhir_version)?;
    let mut entries: Vec<_> = package.entries.iter().filter(|e| Context::LOADED.contains(&&*e.resource_type)).collect();
    entries.sort_by(|a, b| a.file.cmp(&b.file));
    for e in entries {
        let text = package.data(&e.file).map(|b| String::from_utf8_lossy(&b).into_owned()).unwrap_or_default();
        check_resource(other.as_ref().unwrap_or(context), &e.file, &text)
            .map_err(|problem| Thrown::fhir(format!("Error reading {} from package {}: {problem}", e.file, package.info.vid())))?;
    }
    Ok(())
}

/// Loads files with definitions. `refused` says which ones cannot be used.
fn load_files(context: &mut Context, packages: &Packages, o: &Options, guide: &str, version: &str, all: Definitions, mut refused: Vec<String>, progress: &mut Progress) -> Result<(), Thrown> {
    let other = types_of(context, packages, version).map_err(|e| explain(o, e))?;
    let types = other.as_ref();
    let is_folder = Path::new(guide).is_dir();
    let mut count = 0;
    for (file, text) in all {
        let read = add_named_definition(context, types, &file, &text, version)
            .and_then(|is_one| if is_one { Ok(()) } else { check_resource(types.unwrap_or(context), &file, &text) });
        let own = format!("{file}: ");
        match read.map_err(|e| e.strip_prefix(&own).map_or_else(|| e.clone(), str::to_string)) {
            Ok(()) => count += 1,
            Err(e) if ends_java(&e, version) => {
                refused.iter().for_each(|l| progress.console.say(l));
                return Err(Thrown::new(ERROR, e));
            }
            Err(e) => {
                let short = if is_folder { file.rsplit('/').next().unwrap_or(&file) } else { &file };
                // Two parsers of Java say the same in other words.
                let e = e.replace("Unable to find resourceType property", "Unable to find resource type - maybe not a FHIR resource?");
                refused.push(format!("* load file: {short} - ignored due to error: {e}"));
            }
        }
    }
    refused.iter().for_each(|l| progress.console.say(l));
    progress.line(guide, count);
    Ok(())
}

/// The definitions of a package, and of those that it depends on, as files: so Java loads guides that are named by a URL.
/// They then belong to no package.
fn files_of(context: &Context, packages: &Packages, package: &Package) -> Result<Definitions, String> {
    fn collect(packages: &Packages, context: &Context, p: &Package, files: &mut Definitions, above: &mut Vec<String>) -> Result<(), String> {
        let vid = p.info.vid();
        if above.contains(&vid) {
            return Err(format!("The dependencies of {vid} are circular"));
        }
        above.push(vid);
        for d in &p.info.dependencies {
            let start = d.strip_suffix(".x").filter(|s| !s.is_empty());
            let is_loaded = context.packages().any(|l| l.vid() == *d || start.is_some_and(|s| l.vid().starts_with(s)));
            if !is_loaded && !version::is_core_package(d.split('#').next().unwrap_or(d)) {
                collect(packages, context, &*packages.load_listed(d)?, files, above)?;
            }
        }
        above.pop();
        if p.info.is_examples() {
            return Ok(());
        }
        const TYPES: [&str; 9] = ["CodeSystem", "ConceptMap", "ImplementationGuide", "CapabilityStatement", "SearchParameter", "Conformance", "StructureMap", "ValueSet", "StructureDefinition"];
        for e in p.entries.iter().filter(|e| TYPES.contains(&&*e.resource_type) && !e.file.contains(['#', '/'])) {
            let text = p.data(&e.file).map(|b| String::from_utf8_lossy(&b).into_owned()).unwrap_or_default();
            // One with the same name replaces that of a dependency.
            match files.iter_mut().find(|(n, _)| *n == e.file) {
                Some(f) => f.1 = text,
                None => files.push((e.file.clone(), text)),
            }
        }
        Ok(())
    }
    let mut files = Vec::new();
    collect(packages, context, package, &mut files, &mut Vec::new())?;
    Ok(files)
}

/// Where packages come from.
pub fn packages(o: &Options, access: Option<Access>) -> Result<Packages, String> {
    let lock = o.lock.as_deref().map(Lock::read_file).transpose()?;
    let store = || open_store(o.store.as_deref().unwrap_or(Path::new("")));
    match (lock, &o.packages) {
        (Some(lock), _) if o.write_lock.is_none() => Ok(Packages::locked(lock, store(), access)),
        (lock, folder) => {
            let found = match (folder, access) {
                (Some(folder), access) => {
                    let found = Packages::new(folder, access)?;
                    // With a store they go there.
                    match prepared_cache(o).filter(|_| o.write_lock.is_none()) {
                        Some(cache) => found.with_cache(cache),
                        None => found,
                    }
                }
                (None, Some(access)) => Packages::online(access),
                (None, None) => Packages::locked(Lock::default(), store(), None),
            };
            Ok(if o.write_lock.is_some() { found.recording(lock.unwrap_or_default(), store()) } else { found })
        }
    }
}


/// Where prepared forms of packages from a plain folder are kept, unless this is turned off. They change no result, so if
/// it does not work, there is no more than a note.
fn prepared_cache(o: &Options) -> Option<Cache> {
    let name = std::env::var_os("FHIR_VALIDATOR_PREPARED").filter(|v| !v.is_empty());
    if o.no_prepared || name.as_deref().is_some_and(|v| v == "off") {
        return None;
    }
    let note = |text: &str| eprintln!("Note: {text}");
    let folder = name.map(PathBuf::from).or_else(|| Some(cache_folder()?.join("fhir-validator")))?;
    Cache::new(&folder, note).inspect_err(|e| note(&format!("{e}. Packages are read each time"))).ok()
}

/// The folder for files that can be made again, as each system has it.
fn cache_folder() -> Option<PathBuf> {
    let named = |name: &str| std::env::var_os(name).map(PathBuf::from).filter(|p| p.is_absolute());
    if cfg!(windows) {
        return named("LOCALAPPDATA");
    }
    let usual = if cfg!(target_os = "macos") { "Library/Caches" } else { ".cache" };
    named("XDG_CACHE_HOME").or_else(|| Some(named("HOME")?.join(usual)))
}

/// A store whose warnings are shown.
fn open_store(folder: &Path) -> Store {
    Store::new(folder).warning(|text| eprintln!("Warning: {text}"))
}

/// Puts into the store what can be worked out from the packages of a lock, so that no other run has to do it.
pub fn prepare(lock: &Lock, store: &Path) -> Result<(), String> {
    let library = Library::new(lock.clone(), open_store(store), None);
    library.prepare()?;
    library.prepare_texts()
}

impl Engine {
    /// Loads what the options say, without a word.
    pub fn open(options: Options) -> Result<Engine, String> {
        let access = access(&options)?;
        let web = access.clone().filter(|_| options.online);
        let packages = if options.is_library() { None } else { Some(packages(&options, web)?) };
        Engine::new(options, access, packages, Vec::new(), Console { quiet: true }).map_err(|e| e.text)
    }

    /// Loads everything that does not depend on the content. `definitions` are the files that will be validated.
    pub fn new(options: Options, access: Option<Access>, packages: Option<Packages>, definitions: Definitions, console: Console) -> Result<Engine, Thrown> {
        let o = &options;
        let mut progress = Progress { console, time: Milestones::begin() };
        let web = access.clone().filter(|_| o.online);
        let read = |file: &PathBuf| read_additional_resources(file).map_err(|e| format!("{}: {e}", file.display()));
        let additional_resources = o.additional_resources.as_ref().map(read).transpose()?;
        let servers = Mutex::default();
        let mut unknown_profiles = Vec::new();
        let limit = o.memory.saturating_mul(1 << 20);
        let patience = o.server.is_some().then_some(PATIENCE);
        // Anybody can send a server something large. Files of the command line are the user's.
        let mut room = Room::new(if patience.is_some() { limit } else { usize::MAX }, patience);
        let part = |percent| budget::of_the_system().map(|all| all / 100 * percent);
        let most_memory = part(MOST_OF_SYSTEM).map(|most| most.max(limit).min(part(MOST_AT_ALL).unwrap_or(most)));
        let source = match (&o.lock, &o.store, packages) {
            // With guides, or while a lock is written, it is as in Java.
            (Some(lock), Some(store), None) => {
                let library = Library::new(Lock::read_file(lock)?, open_store(store), web);
                console.say(format!("  Each file gets the packages that it needs from {}", lock.display()));
                room = Room::new(limit, patience);
                let shelf = Shelf::new(library, always(o, definitions), Vec::new(), room.clone());
                if o.stated.is_some() {
                    // The one for the version that is stated is always needed.
                    let place = room.enter(0, Arc::default())?;
                    shelf.worlds.get(&Choice { fhir: o.version.clone(), ..Choice::default() }, &place).map_err(|e| explain(o, e))?;
                }
                Source::Library(RwLock::new(Arc::new(shelf)))
            }
            (.., packages) => {
                let packages = Arc::new(packages.ok_or("no packages")?);
                let core = version::core_package(&o.version).ok_or_else(|| format!("unknown FHIR version {}", o.shown_version))?;
                console.say(format!("  Loading FHIR v{} from {core}", o.shown_version));
                let (world, unknown) = fixed_world(o, &packages, always(o, definitions), &mut progress, || match (&o.tx, &access) {
                    // Java connects before it looks for the latest packages.
                    (Some(address), Some(access)) => {
                        let live = connect(o, address, &o.version, access)?;
                        servers_of(&servers).insert(release_name(&o.version)?, Arc::new(live));
                        Ok(())
                    }
                    _ => Ok(()),
                })?;
                unknown_profiles = unknown;
                Source::Fixed(RwLock::new(Arc::new(world)), packages)
            }
        };
        console.say("  Get set... ");
        let advice = o.advisor_file.as_deref().map(Advice::read).transpose()?;
        let engine = Engine { source, room, most_memory, access, servers, additional_resources, options, parameters: Mutex::default(), advice, unknown_profiles };
        if engine.options.stated.is_some() && engine.chooses() {
            engine.live(&engine.options.version)?;
        }
        engine.check_advice()?;
        console.say(format!("  ...go! ({})", progress.time.next()));
        console.say("Cached new session. Cache size = 1");
        Ok(engine)
    }

    /// Whether the file with advice can be used.
    fn check_advice(&self) -> Result<(), String> {
        self.advice.as_ref().map_or(Ok(()), |a| a.over(Rc::new(Standard::default())).map(|_| ()))
    }

    /// Takes these parameters in place of the usual ones, whatever the options say.
    pub fn set_parameters(&self, all: Parameters) {
        *self.parameters.lock().unwrap_or_else(|e| e.into_inner()) = Some(all);
    }

    fn parameters(&self) -> Parameters {
        let own = self.parameters.lock().unwrap_or_else(|e| e.into_inner()).clone();
        match own {
            None => parameters(&self.options),
            Some(mut all) => {
                // Java adds the language when it validates.
                if !all.iter().any(|p| p.name == "defaultDisplayLanguage") {
                    all.0.extend(Parameters::standard(LOCALE).0.into_iter().filter(|p| p.name == "defaultDisplayLanguage"));
                }
                all
            }
        }
    }

    /// Whether each content gets packages of its own.
    pub fn chooses(&self) -> bool {
        matches!(self.source, Source::Library(_))
    }

    /// Reads what all packages of a library define, which takes long the first time. Returns how many there are.
    pub fn prepare(&self) -> Result<Option<usize>, String> {
        match &self.source {
            Source::Fixed(..) => Ok(None),
            Source::Library(shelf) => read(shelf).worlds.library.prepare().map(Some).map_err(|e| explain(&self.options, e)),
        }
    }

    /// What names stood for, if a lock is written.
    pub fn lock(&self) -> Option<Lock> {
        match &self.source {
            Source::Fixed(_, packages) => packages.lock(),
            Source::Library(_) => None,
        }
    }

    /// Where prepared forms of its packages are kept, if there is such a place besides a store.
    pub fn cache(&self) -> Option<&Cache> {
        match &self.source {
            Source::Fixed(_, packages) => packages.cache(),
            Source::Library(_) => None,
        }
    }

    /// To be called when the program ends and all results have been written. It closes connections, but does not free the
    /// definitions, which takes longer than validating a file. Only if packages have no prepared form yet, this is the time to
    /// make them, with the memory of the definitions.
    pub fn end(self) {
        if let Some(cache) = self.cache().filter(|c| c.is_incomplete()).cloned() {
            let _ = std::io::stdout().flush();
            // Each of them has a second one that writes.
            let threads = std::thread::available_parallelism().map_or(1, usize::from).min(self.options.threads).div_ceil(2);
            drop(self);
            cache.complete(threads);
            return;
        }
        match &self.source {
            Source::Fixed(world, _) => std::mem::forget(read(world)),
            Source::Library(shelf) => std::mem::forget(read(shelf)),
        }
    }

    /// A place for a request with content of this size. It has to be kept until all that belongs to the request is gone.
    /// Setting `is_gone` ends the request while it waits.
    pub fn enter(&self, size: usize, is_gone: Arc<AtomicBool>) -> Result<Place, String> {
        self.room.enter(size, is_gone)
    }

    /// What a request may use. It is ended when all together hold more than most of what there is.
    pub fn budget(&self) -> Budget {
        Budget { memory: self.most_memory, ..Budget::default() }
    }

    pub fn room(&self) -> &Arc<Room> {
        &self.room
    }

    /// The packages that content gets which names nothing.
    pub fn plain(&self, place: &Place) -> Result<Chosen, String> {
        self.choose(Wanted::default(), place)
    }

    /// The definitions for a choice that was made before, or for content that names nothing. If they were dropped since then,
    /// they are loaded again.
    pub fn context_of(&self, choice: Option<&Choice>) -> Result<Arc<Context>, String> {
        let place = self.enter(0, Arc::default())?;
        let world = match (&self.source, choice) {
            (Source::Library(shelf), Some(choice)) => read(shelf).worlds.get(choice, &place).map_err(|e| explain(&self.options, e))?,
            _ => self.plain(&place)?.world,
        };
        Ok(world.context.clone())
    }

    /// The packages for content that names these things. This may wait until there is room for them, so nothing may be
    /// held then that was chosen before.
    ///
    /// Others may wait for them, so this has no budget.
    pub fn choose(&self, wanted: Wanted, place: &Place) -> Result<Chosen, String> {
        budget::apart(|| self.choose_alone(wanted, place))
    }

    fn choose_alone(&self, wanted: Wanted, place: &Place) -> Result<Chosen, String> {
        match &self.source {
            Source::Fixed(world, _) => {
                let world = read(world);
                Ok(Chosen { world, missing: Vec::new(), digest: None })
            }
            Source::Library(shelf) => {
                let shelf = read(shelf);
                let wanted = Wanted { always: shelf.always.clone(), ..wanted };
                let has = |fhir: &str, url: &str| shelf.worlds.has(fhir, url, place);
                let choice = shelf.worlds.library.choose(&wanted, &self.options.version, &has);
                let choice = choice.map_err(|e| explain(&self.options, e))?;
                if !shelf.worlds.library.has_version(&choice.fhir) {
                    let why = match (&self.options.stated, &wanted.fhir, &wanted.likely) {
                        (.., Some(v)) if v == &choice.fhir => "the content names it",
                        (None, None, _) if choice.fhir == self.options.version => {
                            "neither the content nor an option says which one, and this is Java's usual one. Name another one with -version"
                        }
                        _ => "it was asked for, or the profiles are for it",
                    };
                    return Err(explain(&self.options, format!("The lock has no definitions of FHIR {}, which was chosen because {why}", choice.fhir)));
                }
                let world = shelf.worlds.get(&choice, place).map_err(|e| explain(&self.options, e))?;
                Ok(Chosen { world, missing: choice.missing, digest: Some(shelf.digest.clone()) })
            }
        }
    }

    /// What content names, if that matters. `profiles` are those that were asked for besides.
    pub fn wanted(&self, content: &[u8], format: Format, profiles: &[String]) -> Wanted {
        if !self.chooses() {
            return Wanted::default();
        }
        let Claims { profiles: claimed, extensions } = claims::of(content, format);
        let found = if self.options.stated.is_some() { None } else { sources::version_in(content) };
        let likely = found.and_then(|(v, _)| full_version(&v)).map(str::to_string);
        Wanted { profiles: profiles.iter().cloned().chain(claimed).collect(), extensions, likely, ..Wanted::default() }
    }

    /// To be called now and then after a context was used: it begins again if it has grown too much.
    pub fn renew(&self, world: &Arc<World>) {
        match &self.source {
            Source::Library(shelf) => read(shelf).worlds.renew(world, MOST_DERIVED.min(self.room.limit() / 4)),
            Source::Fixed(now, _) => {
                if world.context.derived_size() + world.shared.size() > MOST_DERIVED {
                    let mut now = now.write().unwrap_or_else(|e| e.into_inner());
                    if Arc::ptr_eq(&now, world) {
                        *now = Arc::new(world.renewed());
                    }
                }
            }
        }
    }

    /// Adds a guide to what all content gets from now on. What runs already is not touched. Returns nothing, or the
    /// text of Java's exception, or what can be done.
    pub fn add_guide(&self, name: &str, place: &Place) -> Result<(), String> {
        let o = &self.options;
        match &self.source {
            Source::Fixed(now, packages) => {
                let before = read(now);
                let mut context = (*before.context).clone();
                let mut progress = Progress { console: Console { quiet: true }, time: Milestones::begin() };
                let loaded = load_guide(&mut context, packages, o, name, &mut progress).map_err(|e| e.text)?;
                let mut choice = before.choice.clone();
                choice.guides.push(loaded);
                let world = World::new(choice, context, packages.clone());
                *now.write().unwrap_or_else(|e| e.into_inner()) = Arc::new(world);
                Ok(())
            }
            Source::Library(now) => {
                let before = read(now);
                let next = before.with(name, o, self.access.as_ref().filter(|_| o.online))?;
                // Everything that it needs has to be there before anyone gets it.
                let wanted = Wanted { always: next.always.clone(), ..Wanted::default() };
                let choice = next.worlds.library.choose(&wanted, &o.version, &|f, u| next.worlds.has(f, u, place));
                choice.and_then(|c| next.worlds.get(&c, place)).map_err(|e| explain(o, e))?;
                *now.write().unwrap_or_else(|e| e.into_inner()) = Arc::new(next);
                Ok(())
            }
        }
    }

    /// Loads what Java does before it validates content of a form, for all content from then on: the guide for health cards. The
    /// console gets the lines about it. A library has the guides that it has.
    pub fn load_for(&self, format: Format, console: Console) -> Result<(), String> {
        let Source::Fixed(now, packages) = &self.source else { return Ok(()) };
        if format != Format::HealthCard {
            return Ok(());
        }
        let mut progress = Progress { console, time: Milestones::begin() };
        // One after the other, so that none is lost.
        let mut now = now.write().unwrap_or_else(|e| e.into_inner());
        if now.context.packages().any(|p| p.vid() == HEALTH_CARD_PACKAGE) {
            progress.line(HEALTH_CARD_PACKAGE, 0);
            return Ok(());
        }
        let mut context = (*now.context).clone();
        load_guide(&mut context, packages, &self.options, HEALTH_CARD_PACKAGE, &mut progress).map_err(|e| e.text)?;
        let mut choice = now.choice.clone();
        choice.guides.push(HEALTH_CARD_PACKAGE.into());
        *now = Arc::new(World::new(choice, context, packages.clone()));
        Ok(())
    }

    /// Makes a definition available to all content.
    pub fn add_definition(&self, name: &str, text: &str) -> Result<(), String> {
        let Source::Fixed(now, packages) = &self.source else { return Err("a library takes no definitions".into()) };
        let before = read(now);
        let mut context = (*before.context).clone();
        add_definition(&mut context, name, text, &self.options.version)?;
        *now.write().unwrap_or_else(|e| e.into_inner()) = Arc::new(World::new(before.choice.clone(), context, packages.clone()));
        Ok(())
    }

    /// Looks for the package that defines a canonical URL, as the validator does while it works, and adds it to what
    /// all content gets. A library needs no such search. Returns whether there is something new.
    pub fn add_guide_of(&self, url: &str) -> Result<bool, String> {
        budget::apart(|| self.add_guide_of_alone(url))
    }

    fn add_guide_of_alone(&self, url: &str) -> Result<bool, String> {
        let Source::Fixed(now, packages) = &self.source else { return Ok(false) };
        let before = read(now);
        let context = (*before.context).clone();
        let known: BTreeSet<String> = context.packages().map(|p| p.vid()).collect();
        // It loads the package into the context that it is given.
        let _ = self.online(&before).resolves(&context, url, "canonical");
        let added: Vec<String> = context.packages().map(|p| p.vid()).filter(|v| !known.contains(v)).collect();
        if added.is_empty() {
            return Ok(false);
        }
        let mut choice = before.choice.clone();
        choice.guides.extend(added);
        *now.write().unwrap_or_else(|e| e.into_inner()) = Arc::new(World::new(choice, context, packages.clone()));
        Ok(true)
    }

    /// The terminology server for a version of FHIR, if one is used.
    fn live(&self, version: &str) -> Result<Option<Arc<Live>>, String> {
        let o = &self.options;
        let (Some(address), Some(access)) = (&o.tx_template, &self.access) else { return Ok(None) };
        let release = release_name(version)?;
        // Held while connecting, so that this happens once.
        let mut servers = servers_of(&self.servers);
        if let Some(live) = servers.get(release) {
            return Ok(Some(live.clone()));
        }
        let live = Arc::new(connect(o, &address.replace(RELEASE, release), version, access)?);
        servers.insert(release, live.clone());
        Ok(Some(live))
    }

    /// Answers about codes for one run after the other, which know what the earlier ones learned.
    pub fn terminology(&self, world: &World, context: Arc<Context>) -> Result<Terminology, String> {
        let server: Arc<dyn Server> = match self.live(&world.context.version)? {
            Some(live) => live,
            None => Arc::new(NoServer),
        };
        Ok(Terminology::new(context, server, world.shared.clone(), self.parameters()))
    }

    /// The settings that the options give.
    pub fn settings(&self) -> Settings {
        Settings {
            jurisdiction: self.options.jurisdiction.as_ref().map(|(system, code)| Coding::new(Some(system), None, Some(code))),
            language: self.options.language.clone(),
            ..self.options.validation.clone()
        }
    }

    /// A validator with these answers about codes, which has to be for the same packages.
    pub fn validator(&self, world: &World, mut terminology: Terminology, online: Arc<Online>, settings: Settings) -> Validator {
        let o = &self.options;
        // References are not followed unless Java is told to.
        let references = if o.check_references && !o.no_fetcher { ReferencePolicy::CheckValid } else { ReferencePolicy::Ignore };
        let mut advisor: Rc<dyn Advisor> = Rc::new(Standard { references, check_references_to: Vec::new() });
        if let Some(Ok(suppressions)) = self.advice.as_ref().map(|a| a.over(advisor.clone())) {
            advisor = Rc::new(suppressions);
        }
        let settings = Settings { locale: LOCALE.into(), additional_resources: self.additional_resources.clone(), ..settings };
        let context = terminology.shared_context();
        if !o.no_fetcher {
            terminology.locator = Some(online.clone());
        }
        terminology.is_prepared = true;
        let fetcher: Box<dyn Fetcher> = if o.no_fetcher { Box::new(OnlyLoaded(online)) } else { Box::new(online) };
        let mut validator = Validator::new(context, terminology, settings, advisor, Some(fetcher));
        validator.packages = Some(world.packages.clone());
        validator.web = self.web();
        validator
    }

    /// A validator that shares nothing that changes with any other: what it finds, on a terminology server or in
    /// packages, is gone with it. So the results are those of a validator that has just been started.
    pub fn validator_apart(&self, world: &World, settings: Settings) -> Result<Validator, String> {
        let context = Arc::new((*world.context).clone());
        let shared = Arc::new(Shared::over(world.shared.clone(), Default::default()));
        let server: Arc<dyn Server> = match self.live(&context.version)? {
            Some(live) => Arc::new(live.apart()),
            None => Arc::new(NoServer),
        };
        let terminology = Terminology::new(context, server, shared, self.parameters());
        Ok(self.validator(world, terminology, self.online(world), settings))
    }

    /// A validator for one content.
    pub fn validator_for(&self, content: &[u8], format: Format) -> Result<Validator, String> {
        let place = self.enter(content.len(), Arc::default())?;
        let chosen = self.choose(self.wanted(content, format, &[]), &place)?;
        self.validator_apart(&chosen.world, self.settings())
    }

    /// Finds definitions in the packages of a world and, with `-online`, on the web. Java keeps what it learned from
    /// file to file.
    pub fn online(&self, world: &World) -> Arc<Online> {
        let web = self.access.clone().filter(|_| self.options.online);
        Arc::new(Online::new(web.unwrap_or_else(|| self.no_access()), world.packages.clone()))
    }

    /// What formats need of the web. Without `-online` nothing is sent, and it fails as in Java if there is no connection.
    pub fn web(&self) -> Box<dyn Web> {
        match (&self.access, &self.options.packages) {
            (Some(access), _) if self.options.online => Box::new(Internet(access.clone())),
            (_, Some(folder)) => Box::new(StoredIssuers(folder.join("vci-issuers.json"), Internet(self.no_access()))),
            _ => Box::new(Internet(self.no_access())),
        }
    }

    fn no_access(&self) -> Access {
        if self.options.no_network { Access::forbidden() } else { Access::none() }
    }
}

fn read_additional_resources(file: &Path) -> Result<BTreeSet<String>, String> {
    let text = std::fs::read_to_string(file).map_err(|e| e.to_string())?;
    let names = resources_in_list(&fhir_validator::json::parse(&text)?).ok_or("no list of additional resources")?;
    Ok(names.into_iter().collect())
}

type Servers = Mutex<HashMap<&'static str, Arc<Live>>>;

fn servers_of(servers: &Servers) -> std::sync::MutexGuard<'_, HashMap<&'static str, Arc<Live>>> {
    servers.lock().unwrap_or_else(|e| e.into_inner())
}

fn read<T>(lock: &RwLock<Arc<T>>) -> Arc<T> {
    lock.read().unwrap_or_else(|e| e.into_inner()).clone()
}

fn always(o: &Options, definitions: Definitions) -> Always {
    Always { load: o.load.clone(), time_zone: o.time_zone, definitions }
}

/// The packages that the options name, for all content.
fn fixed_world(
    o: &Options,
    packages: &Arc<Packages>,
    always: Always,
    progress: &mut Progress,
    connect: impl FnOnce() -> Result<(), String>,
) -> Result<(World, Vec<String>), Thrown> {
    let find = |p: &str| packages.load(p).map_err(|e| explain(o, e));
    let core = version::core_package(&o.version).ok_or_else(|| format!("unknown FHIR version {}", o.version))?;
    let core = find(core).map_err(|e| match &o.stated {
        Some(_) => e,
        None => format!("{e}\nFHIR {} was chosen because there is no -version, and because of what the scan above says. Name another one with -version", o.shown_version),
    })?;
    let mut context = always.begin(core);
    let always_loaded = |e: String| match &o.lock {
        Some(_) => e,
        None => format!("{e} (packages that are always loaded: see -load in the help, or use -online)"),
    };
    match &o.load {
        Some(names) => {
            for name in names {
                let before = context.packages().count();
                context.load_package(find(name)?, false);
                progress.loaded(before, &context, name);
            }
        }
        None => {
            context.load_guide("hl7.fhir.xver-extensions#0.1.0", &find).map_err(always_loaded)?;
            for name in standard_packages(&o.version) {
                let before = context.packages().count();
                context.load_guide(name, &find).map_err(always_loaded)?;
                progress.loaded(before, &context, name);
            }
        }
    }
    let count: usize = context.packages().map(|p| context.count_of(&p.vid())).sum();
    let console = progress.console;
    console.say(format!("  Loaded FHIR - {count} resources ({})", progress.time.next()));
    match &o.tx_cache {
        Some(folder) => {
            console.say(format!("  Terminology Cache at {}", folder.display()));
            if o.clear_tx_cache {
                console.say("  Terminology Cache Entries Cleaned out");
                clear_tx_cache(folder).map_err(|e| format!("{}: {e}", folder.display()))?;
            }
        }
        None => console.say("  No Terminology Cache"),
    }
    connect()?;
    let server = o.tx.as_ref().map_or("null - Version n/a: No Terminology Server".into(), |tx| format!("{tx} - Version Connected to Terminology Server at {tx}"));
    console.say(format!("  Terminology server {server} ({})", progress.time.next()));
    if o.load.is_none() {
        for name in latest_packages(&o.version) {
            let before = context.packages().count();
            context.load_guide(name, &find).map_err(always_loaded)?;
            progress.loaded(before, &context, name);
        }
    }
    let guides = o.guides.iter().map(|name| load_guide(&mut context, packages, o, name, progress)).collect::<Result<_, _>>()?;
    let is_known = |p: &str| context.fetch_any(p).is_some_and(|(kind, _)| ["StructureDefinition", "ImplementationGuide"].contains(&kind));
    let unknown = o.profiles.iter().filter(|p| !is_known(p)).cloned().collect();
    let all: Vec<String> = context.packages().map(|p| p.vid()).collect();
    console.say(format!("  Package Summary: [{}]", all.join(", ")));
    // As Java does, once, when everything that was asked for is loaded, but not the files that are to be validated.
    context.note_all_made();
    for (name, text) in &always.definitions {
        // One that cannot be loaded is reported when it is validated.
        let _ = add_definition(&mut context, name, text, &o.version);
    }
    let choice = Choice { fhir: o.version.clone(), guides, missing: Vec::new() };
    Ok((World::new(choice, context, packages.clone()), unknown))
}

impl Shelf {
    fn new(library: Library, always: Always, guides: Vec<String>, room: Arc<Room>) -> Shelf {
        let digest = digest(library.lock().text().as_bytes());
        Shelf { worlds: Worlds::new(Arc::new(library), always, room), always: guides, digest }
    }

    /// The same with a guide for everyone: one of the library, a file or folder, or with `web` one from there.
    fn with(&self, name: &str, o: &Options, web: Option<&Access>) -> Result<Shelf, String> {
        let library = &self.worlds.library;
        let store = || open_store(o.store.as_deref().unwrap_or(Path::new("")));
        let path = Path::new(name);
        let mut more = self.worlds.always.clone();
        let mut lock = library.lock().clone();
        let mut guides = self.always.clone();
        if path.is_file() && name.ends_with(".tgz") {
            let data = std::fs::read(path).map_err(|e| format!("{name}: {e}"))?;
            let info = Package::from_tgz(&data).map_err(|e| format!("{name}: {e}"))?.info;
            lock.add(&info.vid(), Locked { digest: store().put(&data)?, canonical: info.canonical.clone(), ..Locked::default() });
            guides.push(info.vid());
        } else if path.exists() {
            // A map is only known by the ending of its name here, as a library has no context of its own.
            let context = sources::empty_context()?;
            more.definitions.extend(definitions_in(path, o.recurse, &context, Console { quiet: true }).map_err(|e| e.text)?.0);
        } else {
            if !name.starts_with("http://") && !name.starts_with("https://") {
                check_reference(name)?;
            }
            let found = library.find_guide(name, &o.version);
            let vid = match (found, web) {
                (Ok(vid), _) => vid,
                (Err(e), None) => return Err(explain(o, e)),
                (Err(_), Some(access)) => {
                    let packages = Packages::online(access.clone()).recording(lock, store());
                    let id = if name.contains("://") {
                        packages.id_of(name).ok_or_else(|| format!("Unable to find a package for {name}"))?
                    } else {
                        name.to_string()
                    };
                    fetch_all(&packages, &id, &mut BTreeSet::new())?;
                    lock = packages.lock().ok_or("no lock")?;
                    packages.load(&id)?.info.vid()
                }
            };
            guides.push(vid);
        }
        guides.dedup();
        let library = library.extended(lock, web.cloned());
        Ok(Shelf::new(library, more, guides, self.worlds.room.clone()))
    }
}

/// Fetches a package with all that it depends on.
fn fetch_all(packages: &Packages, name: &str, done: &mut BTreeSet<String>) -> Result<(), String> {
    let package = packages.load(name)?;
    for d in &package.info.dependencies {
        if !version::is_core_package(d) && done.insert(d.clone()) {
            fetch_all(packages, d, done)?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn folders_are_loaded_in_the_order_of_a_map() {
        let files = |names: &[&str]| -> Definitions { names.iter().map(|n| (n.to_string(), n.to_string())).collect() };
        let order = |names: &[&str]| -> Vec<String> { in_order_of_names(files(names)).into_iter().map(|(n, _)| n).collect() };
        // Java was seen to use what is in the first of these, which it loads after the second.
        assert_eq!(order(&["f/support-0475.json", "f/support-0476.json"]), ["f/support-0476.json", "f/support-0475.json"]);
        assert_eq!(order(&["f/a.json", "f/g/a.json"]), ["f/g/a.json"]);
    }

    #[test]
    fn only_files_of_the_cache_are_deleted() {
        let external = "vs-0a1b2c3d-0a1b-0a1b-0a1b-0a1b2c3d4e5f.json";
        for name in ["loinc.cache", "all.cache.12.tmp", "servers.ini", external] {
            assert!(is_cache_file(name), "{name}");
        }
        for name in ["patient.json", "vs-gender.json", "notes.tmp", &external.to_uppercase()] {
            assert!(!is_cache_file(name), "{name}");
        }
    }

    /// Java shows these names. Maps are read from texts and from files of their own kind.
    #[test]
    fn files_with_definitions_are_named_by_their_format() {
        let named = |name: &str, format| with_ending(name, format).unwrap();
        assert_eq!(named("a/notes.txt", Format::Text), "a/notes.txt");
        assert_eq!(named("a/steps.map", Format::Fml), "a/steps.fml");
        assert_eq!(named("a/patient", Format::Json), "a/patient.json");
        let mut context = Context::clone(&sources::empty_context().unwrap());
        for name in ["notes.txt", "notes.fml"] {
            let error = add_definition(&mut context, name, "Just text", "4.0.1").unwrap_err();
            assert_eq!(error, "Error @1, 5: Found \"Just\" expecting \"map\"", "{name}");
        }
    }
}
