//! What the command line asks for, apart from how it is written ([`crate::arguments`]) and from how to validate
//! ([`crate::settings`]). Java finds problems in several steps, and prints something between them, so these are steps here.
//!
//! Own texts: what the command line says besides Java's words.

use crate::arguments::{self, Arguments, Given};
use crate::console::{Thrown, ARGUMENT};
use crate::jurisdiction;
use crate::report::Style;
use crate::settings;
use crate::table::{self, Command, Group, Kind};
use fhir_validator::budget::of_the_system;
use fhir_validator::json;
use fhir_validator::library::stock::Limits;
use fhir_validator::online::terminology::release_name;
use fhir_validator::package::Sizes;
use fhir_validator::timezone::TimeZone;
use fhir_validator::validator::settings::Settings;
use fhir_validator::version;
use std::path::{Path, PathBuf};
use std::time::Duration;

pub const HELP: &str = include_str!("help.txt");

/// For tests.
#[cfg(feature = "tape")]
#[derive(Debug, Clone, Default)]
pub struct TapeOptions {
    /// A recording to take all answers from.
    pub answers: Option<PathBuf>,
    /// The file to write requests to.
    pub log: Option<PathBuf>,
    /// Where bodies are.
    pub bodies: PathBuf,
    /// The only host that may be asked.
    pub only: Option<String>,
}

#[derive(Debug, Clone, Default)]
pub struct Options {
    /// The version of FHIR that is used, or that content gets which says nothing.
    pub version: String,
    /// The same as it was written, or found.
    pub shown_version: String,
    /// What `-version` says.
    pub stated: Option<String>,
    pub packages: Option<PathBuf>,
    /// Whether the packages of the folder are read anew each time.
    pub no_prepared: bool,
    pub store: Option<PathBuf>,
    pub lock: Option<PathBuf>,
    pub write_lock: Option<PathBuf>,
    /// Whether each content gets the guides of the lock that it refers to.
    pub choose_guides: bool,
    /// Whether what they lack is fetched, and how much.
    pub fetching: Option<Limits>,
    /// The largest package that is fetched for content or a refresh, in bytes as it is sent.
    pub package_size: u64,
    /// The same without compression.
    pub unpacked: Sizes,
    /// Files that have to work with a new edition of the library.
    pub examples: Option<PathBuf>,
    /// `None` for what Java loads.
    pub load: Option<Vec<String>>,
    pub guides: Vec<String>,
    /// Also take the folders in folders of guides.
    pub recurse: bool,
    pub output: Option<String>,
    pub html_output: Option<String>,
    pub style: Style,
    /// Profiles that all files have to fit.
    pub profiles: Vec<String>,
    /// A style that Java does not know, which it says.
    pub unknown_style: Option<String>,
    /// Files, folders and so on, as they were written.
    pub sources: Vec<String>,
    pub threads: usize,
    pub online: bool,
    pub no_network: bool,
    pub additional_resources: Option<PathBuf>,
    pub tx: Option<String>,
    pub tx_cache: Option<PathBuf>,
    pub clear_tx_cache: bool,
    pub tx_log: Option<PathBuf>,
    pub tx_routing: bool,
    pub ecosystem: Option<String>,
    pub any_server: bool,
    pub snomed: String,
    pub check_references: bool,
    /// Do not look for anything that is not loaded.
    pub no_fetcher: bool,
    pub advisor_file: Option<String>,
    pub matchetypes: Vec<String>,
    /// System and code.
    pub jurisdiction: Option<(String, String)>,
    /// Of the locale, which decides the jurisdiction if nothing else does.
    pub country: Option<String>,
    pub time_zone: TimeZone,
    pub settings: Option<PathBuf>,
    pub unprotected: bool,
    pub separate: bool,
    #[cfg(feature = "tape")]
    pub tape: TapeOptions,
    pub show_times: bool,
    pub fail_on_errors: bool,
    /// How to validate, apart from what the options above decide.
    pub validation: Settings,
    /// The part of it that also counts for a request to the server, which says the rest itself.
    pub lasting: Settings,
    /// For contexts with packages from a library, in megabytes.
    pub memory: usize,
    /// The address of the terminology server as it was given.
    pub tx_template: Option<String>,
    /// If it is a server that is wanted.
    pub server: Option<ServerOptions>,
}

/// Java's options for its server, and limits of our own.
#[derive(Debug, Clone, PartialEq)]
pub struct ServerOptions {
    pub port: u16,
    pub everywhere: bool,
    /// Whether `/stop` and `/loadIG` are there, which change what everybody gets.
    pub admin: bool,
    pub load_packages: bool,
    pub nonce: Option<String>,
    /// Bytes.
    pub largest_body: usize,
    pub largest_answer: Option<usize>,
    pub connections: usize,
    /// How long a request may be worked on.
    pub most_time: Option<Duration>,
    /// How long it may wait before that.
    pub longest_wait: Option<Duration>,
    /// How many requests of one visitor are worked on at a time: for a server that strangers use.
    pub for_visitor: Option<usize>,
    /// How often the names in the lock are asked for again.
    pub follow: Option<Duration>,
    /// How much the other process may hold that does this, in megabytes.
    pub refresh_memory: usize,
    /// Options that say how to validate, which have no effect on `/validateResource`, as in Java.
    pub without_effect: Vec<String>,
    /// Only ask the server on this port whether it is ready.
    pub health: bool,
    pub show_memory: bool,
}

impl Default for ServerOptions {
    fn default() -> ServerOptions {
        ServerOptions {
            port: 0,
            everywhere: false,
            admin: true,
            load_packages: false,
            nonce: None,
            largest_body: 64 << 20,
            largest_answer: None,
            connections: 256,
            most_time: None,
            longest_wait: None,
            for_visitor: None,
            follow: None,
            refresh_memory: 1024,
            without_effect: Vec::new(),
            health: false,
            show_memory: false,
        }
    }
}

/// The limit in MB if no option says one. A small machine or container needs the other half for what the limit does not count.
fn usual_memory() -> usize {
    of_the_system().map_or(2048, |all| (all >> 21).min(2048))
}

/// What Java takes if neither the options nor the content say a version.
const DEFAULT: &str = "5.0.0";

/// Stands for the version of FHIR in the address of a terminology server.
pub const RELEASE: &str = "{release}";

/// Editions of SNOMED CT by the names that Java's command line has for them.
const EDITIONS: [(&str, &str); 27] = [
    ("intl", "900000000000207008"),
    ("us", "731000124108"),
    ("us+icd10cm", "5991000124107"),
    ("uk/clinical", "999000021000000109"),
    ("uk", "83821000000107"),
    ("au", "32506021000036107"),
    ("at", "11000234105"),
    ("ca", "20611000087101"),
    ("ca-en", "20621000087109"),
    ("ca-fr", "20611000087101"),
    ("nl", "11000146104"),
    ("se", "45991000052106"),
    ("es", "449081005"),
    ("es-ES", "900000001000122104"),
    ("ar", "11000221109"),
    ("dk", "554471000005108"),
    ("be", "11000172109"),
    ("ee", "11000181102"),
    ("fi", "11000229106"),
    ("de", "11000274103"),
    ("in", "1121000189102"),
    ("ie", "11000220105"),
    ("nz", "21000210109"),
    ("no", "51000202101"),
    ("kr", "11000267109"),
    ("ch", "2011000195101"),
    ("uy", "5631000179106"),
];

/// The number of an edition. Java takes any other text as it is.
fn edition(name: &str) -> String {
    EDITIONS.iter().find(|(n, _)| *n == name).map_or(name, |(_, id)| id).to_string()
}

/// Whether Java's server only takes an option as a default for its other operations, and not for `/validateResource`.
// JAVA-BUG(server-options-without-effect): `/validateResource` begins with settings of its own, and not with those that
// the server was started with. Right would be to use these options as defaults there too.
fn is_without_effect(name: &str) -> bool {
    table::find(Command::Server, name).is_some_and(|s| s.group == Group::Instance)
}

fn nonce(text: String) -> Result<String, String> {
    let valid = (1..=128).contains(&text.len()) && text.chars().all(|c| c.is_ascii_alphanumeric() || "._-".contains(c));
    let problem = "The nonce may contain only letters, digits, '.', '-' and '_', and be up to 128 characters long";
    valid.then_some(text).ok_or_else(|| problem.into())
}

/// Options that change nothing here, whatever their value is.
const WITHOUT_EFFECT: [(&str, &str); 4] = [
    ("-log", "it is for running maps"),
    ("-do-debug", "there is no such output"),
    ("-no-internal-caching", "results do not depend on it"),
    // JAVA-BUG(double-quotes-without-effect): the engine for expressions gets this setting before it is read, so the
    // option has no effect. Right would be to allow double quotes then.
    ("-allow-double-quotes-in-fhirpath", "it has none in Java either"),
];

/// Options that this program does not have.
const NOT_AVAILABLE: [(&str, &str); 11] = [
    ("-native", "validation with XML and JSON schemas"),
    ("-ai-service", "AI services"),
    ("-resolution-context", "a context for resolving references"),
    ("-proxy", "a proxy"),
    ("-https-proxy", "a proxy"),
    ("-auth", "a proxy"),
    ("-po", "other texts for messages"),
    ("-po-dir", "other texts for messages"),
    ("-po-stale-handling", "other texts for messages"),
    ("-debug-log", "a log of the program"),
    ("-trace-log", "a log of the program"),
];

/// Refuses what this program does not have, unless it asks for what happens anyway.
fn check_available(args: &Arguments) -> Result<(), Thrown> {
    for (name, what) in NOT_AVAILABLE {
        if if name == "-native" { args.flag(name) } else { args.has(name) } {
            return Err(format!("The option '{name}' is not available: this program does not have {what}").into());
        }
    }
    Ok(())
}

/// What to say about options that are accepted and do nothing.
pub fn notes(args: &Arguments) -> Vec<String> {
    let mut notes: Vec<String> = Vec::new();
    for (name, why) in WITHOUT_EFFECT {
        if args.has(name) {
            notes.push(format!("Note: {name} has no effect: {why}"));
        }
    }
    // Where nothing can wait or be dropped, there is nothing that it could limit.
    if args.has("-memory") && !args.has("-choose-guides") && !matches!(args.command, Command::Server | Command::Packages) {
        notes.push("Note: -memory has no effect: it is for a server, for -choose-guides, or for 'packages update'".into());
    }
    if args.command == Command::Server && args.has("-txCache") {
        notes.push("Note: -txCache has no effect here: a server keeps what it has learned about codes in memory".into());
    }
    let mut lost: Vec<&str> = Vec::new();
    for name in &args.forgotten {
        if !lost.contains(name) {
            lost.push(name);
        }
    }
    if !lost.is_empty() {
        notes.push(format!(
            "Note: {} was forgotten where another option was given again, as in Java's validator. Give each option once",
            lost.join(", ")
        ));
    }
    notes
}

/// The options in a file. Each line has a name and perhaps a value.
fn read_config(file: &Path) -> Result<Vec<Vec<String>>, String> {
    let text = std::fs::read_to_string(file).map_err(|e| format!("-config {}: {e}", file.display()))?;
    let lines = text.lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with('#'));
    let words = |l: &str| match l.split_once(char::is_whitespace) {
        None => vec![l.to_string()],
        // The only one with two values.
        Some(("-bundle", _)) => l.split_whitespace().map(str::to_string).collect(),
        Some((name, value)) => vec![name.to_string(), value.trim().to_string()],
    };
    Ok(lines.map(words).collect())
}

/// Options whose value is a file or folder, and which are read by [`Options`]. In a file of `-config` they are relative to it.
const FILES: [&str; 8] = ["-output", "-html-output", "-txLog", "-txCache", "-fhir-settings", "-advisor-file", "-expansion-parameters", "-matchetype"];

/// Puts the options of `-config` before those of the command line, which count more.
fn with_config(args: &mut Arguments, base: &Path, depth: usize) -> Result<(), String> {
    let files: Vec<PathBuf> = args.all("-config").map(|f| base.join(f)).collect();
    let mut before: Vec<Given> = Vec::new();
    for file in files {
        if depth > 8 {
            return Err(format!("-config {}: it names itself", file.display()));
        }
        let folder = file.parent().unwrap_or(base).to_path_buf();
        let mut read = Arguments { command: args.command, ..Arguments::default() };
        // Each line for itself, so that none makes another one be forgotten.
        for line in read_config(&file)? {
            let line = arguments::read_for(args.command, &arguments::modernize(line).0).map_err(|e| {
                let right = arguments::right_names(&e).map_or(String::new(), |r| format!(". {r}"));
                format!("-config {}: {e}{right}", file.display())
            })?;
            if let Some(p) = line.parameters.first() {
                return Err(format!("-config {}: '{p}' is not an option", file.display()));
            }
            read.given.extend(line.given);
        }
        for g in &mut read.given {
            let is_file = FILES.contains(&g.name) || table::find(read.command, g.name).is_some_and(|s| s.kind == Kind::Path);
            for v in &mut g.values {
                let joined = folder.join(&*v);
                if v != "n/a" && (is_file || (g.name == "-ig" || g.name == "-cert") && joined.exists()) {
                    *v = joined.display().to_string();
                }
            }
        }
        with_config(&mut read, &folder, depth + 1)?;
        before.append(&mut read.given);
    }
    args.given.retain(|g| g.name != "-config");
    args.given.splice(0..0, before);
    Ok(())
}

/// The version of FHIR that a guide which is a core package stands for. Java takes it for `-version`, but not for more
/// than to compare it: what is loaded then follows from the content.
fn version_of_core(guide: &str) -> Option<String> {
    let of = |id: &str| guide == id || guide.strip_prefix(id).is_some_and(|r| r.starts_with('#'));
    if guide == "hl7.fhir.core" {
        return Some("5.0".into());
    }
    if let Some(v) = guide.strip_prefix("hl7.fhir.core#") {
        return Some(family(v));
    }
    // R4B is not among those of Java. Its package is found all the same.
    let all = [("r2", "1.0"), ("r2b", "1.4"), ("r3", "3.0"), ("r4", "4.0"), ("r5", "5.0"), ("r6", "6.0")];
    all.iter().find(|(r, _)| of(&format!("hl7.fhir.{r}.core"))).map(|(_, v)| v.to_string())
}

/// Java's `getCurrentPackageVersion`: major and minor, but for those that it does not know, or forgets.
fn family(v: &str) -> String {
    match version::core_package(v).and_then(|p| p.rsplit_once('#')) {
        Some((_, full)) if full != "4.3.0" => version::maj_min(full).unwrap_or(v.into()),
        _ => v.into(),
    }
}

fn exists(file: &str, option: &str) -> Result<(), Thrown> {
    match Path::new(file).exists() {
        true => Ok(()),
        false => Err(Thrown::new(ARGUMENT, format!("File does not exist at path '{file}' specified by option {option}"))),
    }
}

impl Options {
    /// Adds the options in files of `-config` to those of the command line, and refuses those that this program does not
    /// have.
    pub fn prepare(args: &mut Arguments) -> Result<(), Thrown> {
        with_config(args, Path::new(""), 0)?;
        check_available(args)
    }

    /// Everything but how to validate.
    pub fn read(args: &Arguments) -> Result<Options, Thrown> {
        if let Some(v) = args.last("-version").map(version::fix_special).filter(|v| !version::is_semver_with_wildcards(v)) {
            return Err(Thrown::fhir(format!("Invalid version: '{v}\"")));
        }
        let path = |name: &str| args.last(name).map(PathBuf::from);
        let text = |name: &str| args.last(name).map(str::to_string);
        // Java knows only `n/a`.
        let unless_none = |name: &str| args.last(name).filter(|v| !["none", "n/a"].contains(v)).map(str::to_string);
        let number = |name: &str, usual: usize| {
            args.last(name).map_or(Ok(usual), |v| v.parse().map_err(|e| format!("{name}: {e}")))
        };
        let mut o = Options {
            stated: text("-version"),
            packages: path("-package-cache"),
            no_prepared: args.has("-no-prepared"),
            store: path("-store"),
            lock: path("-lock"),
            write_lock: path("-write-lock"),
            choose_guides: args.has("-choose-guides"),
            package_size: number("-package-size", 200)?.saturating_mul(1 << 20) as u64,
            unpacked: Sizes {
                package: (number("-unpacked-size", 1536)?.saturating_mul(1 << 20) as u64).min(Sizes::default().package),
                file: number("-package-file-size", 128)?.saturating_mul(1 << 20) as u64,
            },
            examples: path("-examples"),
            load: args.last("-load").map(|l| if l == "none" { Vec::new() } else { l.split(',').map(str::to_string).collect() }),
            recurse: args.flag("-recurse"),
            output: text("-output"),
            html_output: text("-html-output"),
            threads: number("-threads", 6)?,
            online: args.has("-online"),
            no_network: args.has("-no-http-access"),
            additional_resources: path("-additional-resources"),
            tx: unless_none("-tx"),
            tx_cache: unless_none("-txCache").map(PathBuf::from),
            clear_tx_cache: args.flag("-clear-tx-cache"),
            tx_log: path("-txLog"),
            tx_routing: args.has("-tx-routing"),
            ecosystem: unless_none("-ecosystem"),
            any_server: args.flag("-authorise-non-conformant-tx-servers"),
            snomed: edition(args.last("-sct").unwrap_or("intl")),
            check_references: args.flag("-check-references"),
            no_fetcher: args.flag("-disable-default-resource-fetcher"),
            time_zone: args.last("-timezone").map_or(Ok(TimeZone::default()), TimeZone::named)?,
            settings: path("-fhir-settings"),
            unprotected: args.last("-ssrf-protection-enabled").is_some_and(|v| !v.eq_ignore_ascii_case("true")),
            separate: args.has("-separate"),
            #[cfg(feature = "tape")]
            tape: TapeOptions {
                answers: path("-tape-answers"),
                log: path("-tape-log"),
                bodies: path("-tape-bodies").unwrap_or_default(),
                only: text("-tape-only"),
            },
            show_times: args.flag("-show-times"),
            fail_on_errors: args.has("-fail-on-errors"),
            style: Style::of_file(args.last("-output")),
            memory: number("-memory", usual_memory())?,
            sources: args.parameters.clone(),
            country: Some("US".into()),
            ..Options::default()
        };
        if let Some(style) = args.last("-output-style").filter(|s| !s.is_empty()) {
            match Style::named(style) {
                Some(s) => o.style = s,
                None => (o.style, o.unknown_style) = (Style::Text, Some(style.into())),
            }
        }
        if let Some(l) = args.last("-locale") {
            let (language, country) = l.split_once('-').map_or((l, ""), |(l, c)| (l, c));
            if !language.eq_ignore_ascii_case("en") || !matches!(country.len(), 0 | 2) {
                return Err(format!("-locale {l}: this program has only English messages").into());
            }
            o.country = Some(country.to_uppercase()).filter(|c| !c.is_empty());
        }
        if o.no_network {
            (o.online, o.tx, o.ecosystem) = (false, None, None);
        }
        o.tx_template.clone_from(&o.tx);
        if o.ecosystem.is_some() && o.tx.is_none() {
            return Err("-ecosystem needs -tx, for the server to use where the registry names none".into());
        }
        if args.has("-fetch-guides") {
            // Whoever validates files waits for them, and is the only one.
            let (wait, most) = if args.command == Command::Server { (20, [16, 20, 200]) } else { (3600, [usize::MAX; 3]) };
            o.fetching = Some(Limits {
                patience: Duration::from_secs(number("-fetch-wait", wait)? as u64),
                waiting: number("-fetch-waiting", most[0])?,
                for_visitor: number("-fetch-for-visitor", most[1])?,
                for_all: number("-fetch-for-all", most[2])?,
                unpacked: o.unpacked,
                store: args.has("-store-limit").then(|| number("-store-limit", 0)).transpose()?.map(|gb| (gb as u64).saturating_mul(1 << 30)),
            });
        }
        if args.command == Command::Server {
            o.server = Some(o.read_server(args)?);
        }
        if !o.server.as_ref().is_some_and(|s| s.health) {
            o.check_packages()?;
        }
        settings::read_lasting(&mut o.lasting, args);
        o.read_files(args)?;
        o.validation = o.lasting.clone();
        o.set_version(o.stated.clone().unwrap_or(DEFAULT.into()))?;
        Ok(o)
    }

    /// Says how this program differs from Java's, which knows where packages are.
    fn check_packages(&self) -> Result<(), String> {
        let locks = self.lock.is_some() || self.write_lock.is_some();
        if locks != self.store.is_some() {
            return Err("-store goes with -lock or -write-lock: a store does not say what the packages in it are called".into());
        }
        if self.lock.is_some() && self.write_lock.is_none() && self.packages.is_some() {
            return Err("With -lock, packages come from the -store and not from a -package-cache".into());
        }
        if self.choose_guides && (self.lock.is_none() || self.write_lock.is_some()) {
            return Err("-choose-guides goes with a -lock and its -store, and not with -write-lock: guides are chosen from those that the lock has".into());
        }
        if self.fetching.is_some() && !self.choose_guides {
            return Err("-fetch-guides goes with -choose-guides: it fetches guides that content refers to".into());
        }
        if self.server.as_ref().is_some_and(|s| s.follow.is_some()) && !self.is_library() {
            return Err("-follow goes with -choose-guides, or with a -lock without -ig".into());
        }
        if !locks && self.packages.is_none() && !self.online {
            return Err("Where are the packages? Name a -package-cache, or a -lock and its -store, or use -online".into());
        }
        Ok(())
    }

    /// The options that name files, in Java's order.
    fn read_files(&mut self, args: &Arguments) -> Result<(), Thrown> {
        if let Some(file) = args.last("-advisor-file") {
            exists(file, "-advisor-file")?;
            // Java takes what is after the last dot, wherever it is.
            if !["json", "txt"].contains(&file.rsplit_once('.').map_or("", |(_, e)| e)) {
                return Err(Thrown::new(ARGUMENT, format!("Advisor file {file} must be a .json or a .txt file")));
            }
            self.advisor_file = Some(file.into());
        }
        let mut core: Option<String> = self.stated.as_deref().map(family);
        for guide in args.all("-ig") {
            let Some(implied) = version_of_core(guide) else {
                self.guides.push(guide.into());
                continue;
            };
            if let Some(stated) = self.stated.as_ref().filter(|s| family(s) != implied) {
                return Err(Thrown::new(
                    ARGUMENT,
                    format!("Parameters are inconsistent: version specified by -version is '{stated}' but -ig parameter '{guide}' implies '{implied}'"),
                ));
            }
            if let Some(before) = core.as_ref().filter(|c| **c != implied) {
                return Err(Thrown::new(
                    ARGUMENT,
                    format!("Parameters are inconsistent: another IG has set the version to '{before}' but -ig parameter '{guide}' implies '{implied}'"),
                ));
            }
            core = Some(implied);
        }
        for file in args.all("-cert") {
            exists(file, "-cert")?;
            let path = Path::new(file);
            if path.is_dir() {
                self.read_certificates(path);
            } else {
                let content = std::fs::read(path).map_err(|e| format!("{file}: {e}"))?;
                self.lasting.certificates.insert(file.into(), content);
            }
        }
        // What else is wrong with the settings matters where there is a network, and is said there.
        let settings = self.settings.as_ref().and_then(|f| json::parse_object(&std::fs::read_to_string(f).ok()?).ok());
        for folder in settings.iter().flat_map(|s| s.list("certificateSources")).filter_map(|f| f.as_str()) {
            self.read_certificates(Path::new(folder));
        }
        for file in args.all("-matchetype") {
            exists(file, "-matchetype")?;
            self.matchetypes.push(file.into());
        }
        Ok(())
    }

    /// Everything in a folder and those below. Java goes on where it cannot read something.
    fn read_certificates(&mut self, folder: &Path) {
        for path in std::fs::read_dir(folder).into_iter().flatten().flatten().map(|f| f.path()) {
            if path.is_dir() {
                self.read_certificates(&path);
            } else if let Ok(content) = std::fs::read(&path) {
                self.lasting.certificates.insert(path.display().to_string(), content);
            }
        }
    }

    /// Decides which definitions of FHIR are used. The version can be written in all ways that Java knows.
    pub fn set_version(&mut self, version: String) -> Result<(), String> {
        self.shown_version = version::fix_special(&version).to_string();
        // Java goes on with what was given, such as `4.0`.
        let full = version::core_package(&version).and_then(|p| p.split_once('#')).map(|(_, v)| v.to_string());
        self.version = full.unwrap_or(self.shown_version.clone());
        if let Some(tx) = self.tx_template.as_ref().filter(|t| t.contains(RELEASE)) {
            self.tx = Some(tx.replace(RELEASE, &release_name(&self.version)?));
        }
        Ok(())
    }

    /// How to validate, which Java looks at when it knows the version.
    pub fn read_validation(&mut self, args: &Arguments) -> Result<(), Thrown> {
        settings::read(&mut self.validation, args)?;
        self.profiles = settings::profiles(args);
        self.jurisdiction = match args.last("-jurisdiction") {
            Some(j) => Some(jurisdiction::read(j)?),
            None => self.local_jurisdiction(),
        };
        Ok(())
    }

    /// The country of the locale.
    pub fn local_jurisdiction(&self) -> Option<(String, String)> {
        self.country.as_deref().and_then(|c| jurisdiction::read(c).ok())
    }

    fn read_server(&mut self, args: &Arguments) -> Result<ServerOptions, String> {
        let number: i64 = args.parameters.first().and_then(|p| p.parse().ok()).unwrap_or_default();
        self.sources.clear();
        if args.parameters.len() > 1 {
            return Err("A server takes no files. For another version of FHIR than the usual one, use -version".into());
        }
        let limit = |name: &str, usual: usize| args.last(name).map_or(Ok(usual), |v| v.parse().map_err(|e| format!("{name}: {e}")));
        let most_time = match args.last("-max-request-time").map(str::parse::<u64>) {
            None => None,
            Some(Ok(seconds)) if seconds > 0 => Some(Duration::from_secs(seconds)),
            Some(_) => return Err("-max-request-time: say a number of seconds, at least 1. Without the option there is no limit".into()),
        };
        let for_visitor = match args.last("-visitor-requests").map(str::parse::<usize>) {
            None => None,
            Some(Ok(most)) if most > 0 => Some(most),
            Some(_) => return Err("-visitor-requests: say how many, at least 1. Without the option visitors are not told apart".into()),
        };
        let given = args.given.iter().filter(|g| is_without_effect(g.name));
        let mut without_effect: Vec<String> = Vec::new();
        for g in given {
            if !without_effect.contains(&g.written) {
                without_effect.push(g.written.clone());
            }
        }
        // What is fetched for content is only right for some time.
        let usual = if self.fetching.is_some() { 24 } else { 0 };
        let hours: f64 = args.last("-follow").map_or(Ok(f64::from(usual)), |v| v.parse().map_err(|e| format!("-follow: {e}")))?;
        let follow = Duration::try_from_secs_f64(hours * 3600.0).map_err(|e| format!("-follow: {e}"))?;
        let follow = Some(follow).filter(|f| !f.is_zero());
        if args.flag("-txTests") {
            return Err(crate::table::is_later("-txTests").unwrap_or_default());
        }
        if self.write_lock.is_some() {
            return Err("A server does not write a lock. Make it first, with -write-lock and without 'server'".into());
        }
        Ok(ServerOptions {
            port: u16::try_from(number).map_err(|_| format!("Invalid port number: {number}. Port must be between 1 and 65535."))?,
            everywhere: args.flag("-allowNetworkAccess"),
            admin: !args.has("-no-admin"),
            load_packages: args.flag("-autoLoadPackages"),
            nonce: args.last("-nonce").map(|n| nonce(n.into())).transpose()?,
            largest_body: limit("-max-request-size", 64)?.max(1) << 20,
            largest_answer: args.has("-max-response-size").then(|| limit("-max-response-size", 0)).transpose()?.map(|mb| mb.max(1) << 20),
            connections: limit("-max-connections", 256)?,
            most_time,
            longest_wait: args.has("-max-wait").then(|| limit("-max-wait", 0)).transpose()?.map(|s| Duration::from_secs(s.max(1) as u64)),
            for_visitor,
            follow,
            refresh_memory: limit("-refresh-memory", 1024)?,
            without_effect,
            health: args.has("-health"),
            show_memory: args.has("-show-memory"),
        })
    }

    /// Whether files are validated one after the other. Servers are asked one thing at a time, in Java's order. Then a
    /// file can affect the ones after it.
    pub fn is_sequential(&self) -> bool {
        // A lock tells which packages were found, also by files that then run again.
        self.uses_network() || self.write_lock.is_some() || self.threads <= 1
    }

    pub fn uses_network(&self) -> bool {
        self.online || self.tx.is_some()
    }

    /// Whether a lock says what names stand for, and nothing else does.
    pub fn is_locked(&self) -> bool {
        self.lock.is_some() && self.write_lock.is_none()
    }

    /// Whether each content can get other packages of the lock: those that it refers to, or for a server those that a
    /// request names. A server with guides of its own is as Java's.
    pub fn is_library(&self) -> bool {
        self.is_locked() && (self.choose_guides || self.server.is_some() && self.guides.is_empty())
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;

    /// The options of a server.
    pub fn for_server(args: &[String]) -> Options {
        let args: Vec<&str> = ["server", "0"].into_iter().chain(args.iter().map(String::as_str)).collect();
        read_all(&args).unwrap()
    }

    fn read_all(args: &[&str]) -> Result<Options, String> {
        let args: Vec<String> = args.iter().map(|a| a.to_string()).collect();
        let mut read = arguments::read(&arguments::modernize(args).0)?;
        let mut all = || {
            Options::prepare(&mut read)?;
            let mut o = Options::read(&read)?;
            o.read_validation(&read)?;
            Ok(o)
        };
        all().map_err(|e: Thrown| e.text)
    }

    fn parse(line: &str) -> Result<Options, String> {
        read_all(&["-package-cache", "p"].into_iter().chain(line.split_whitespace()).collect::<Vec<_>>())
    }

    #[test]
    fn is_offline_unless_told() {
        assert!(!parse("a.json").unwrap().uses_network());
        assert!(!parse("-tx n/a a.json").unwrap().uses_network());
        assert!(parse("-tx https://x a.json").unwrap().uses_network());
        assert!(parse("-online a.json").unwrap().uses_network());
        let o = parse("-tx https://x -ecosystem https://y -online -no-http-access a.json").unwrap();
        assert!(!o.uses_network() && o.ecosystem.is_none());
        assert!(parse("-ecosystem https://y a.json").is_err());
    }

    #[test]
    fn names_the_release_only_where_it_is_asked_for() {
        let tx = |line: &str| parse(line).unwrap().tx.unwrap();
        assert_eq!(tx("-tx https://x/{release} -version 4.0 a.json"), "https://x/r4");
        assert_eq!(tx("-tx https://x/{release}/y a.json"), "https://x/r5/y");
        assert_eq!(tx("-tx https://x/{release} -version 4.3.0 a.json"), "https://x/r4");
        assert_eq!(tx("-tx https://x a.json"), "https://x");
        // The content decides if the options do not.
        let mut o = parse("-tx https://x/{release} a.json").unwrap();
        o.set_version("4.0".into()).unwrap();
        assert_eq!((o.tx.as_deref(), o.version.as_str()), (Some("https://x/r4"), "4.0.1"));
        assert_eq!(parse("-version nonsense a.json").unwrap_err(), "Invalid version: 'nonsense\"");
        assert_eq!(parse("-version 4.0.1-x#y a.json").unwrap_err(), "Invalid version: '4.0.1-x#y\"");
    }

    #[test]
    fn needs_to_know_where_packages_are() {
        let error = |line: &str| read_all(&line.split_whitespace().collect::<Vec<_>>()).err();
        assert!(error("a.json").unwrap().contains("Where are the packages?"));
        assert!(error("-lock l a.json").is_some() && error("-store s a.json").is_some());
        assert!(error("-lock l -store s -package-cache p a.json").is_some());
        assert!(error("-choose-guides -package-cache p a.json").is_some() && error("-choose-guides -lock l -store s -write-lock l").is_some());
        for line in ["-choose-guides -lock l -store s a.json", "-package-cache p a.json", "-online a.json", "-lock l -store s", "-store s -write-lock l -lock l -package-cache p"] {
            assert_eq!(error(line), None, "{line}");
        }
    }

    #[test]
    fn reads_options_from_a_file() {
        let folder = std::env::temp_dir().join(format!("fhir-validator-config-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let file = folder.join("a.conf");
        std::fs::write(&file, "# note\n-tx  https://x/{release}\n\n-store my packages\n-lock /l\n-online\n").unwrap();
        let o = read_all(&["-config", file.to_str().unwrap(), "-version", "5.0.0", "-tx", "https://y/{release}", "a.json"]).unwrap();
        std::fs::remove_dir_all(&folder).unwrap();
        assert_eq!((o.store, o.lock), (Some(folder.join("my packages")), Some("/l".into())));
        assert_eq!((o.tx.as_deref(), o.online, o.sources), (Some("https://y/r5"), true, vec!["a.json".into()]));
        assert!(read_all(&["-config", "/no/such/file"]).unwrap_err().contains("/no/such/file"));
    }

    #[test]
    fn takes_the_style_of_the_output() {
        let style = |line: &str| parse(line).unwrap().style;
        assert_eq!(style("-output-style json-lines -output a.xml a.json"), Style::JsonLines);
        assert_eq!((style("a.json"), style("-output a.txt a.json")), (Style::of_file(None), Style::of_file(Some("a.txt"))));
        assert_eq!(parse("-output-style nonsense a.json").unwrap().unknown_style.as_deref(), Some("nonsense"));
        assert!(parse("a.json -output-style").is_err());
    }

    /// Whoever can name a recording decides what every server says.
    #[test]
    #[cfg(not(feature = "tape"))]
    fn has_no_recordings_in_a_release() {
        for option in ["-tape-answers", "-tape-log", "-tape-bodies", "-tape-only"] {
            assert!(parse(&format!("{option} x a.json")).unwrap_err().contains("Unknown option"));
        }
    }

    #[test]
    fn takes_the_names_of_java() {
        assert_eq!(parse("-txCache d x").unwrap().tx_cache, Some("d".into()));
        assert_eq!(parse("-txCache=d x").unwrap().tx_cache, Some("d".into()));
        for line in ["-no-such-thing x", "-txcache d x", "--txCache d x", "--store d x", "-Online x"] {
            assert!(parse(line).unwrap_err().starts_with("Unknown option"), "{line}");
        }
        let right = |line: &str| arguments::right_names(&parse(line).unwrap_err());
        assert_eq!(right("-no-such-thing x"), None);
        let said = "Options are written with one dash, and in this case: '-version' for '--version', '-txCache' for '-tx-cache'";
        assert_eq!(right("--version 4.0 -tx-cache=d x").as_deref(), Some(said));
    }

    #[test]
    fn refuses_what_it_does_not_have() {
        assert!(parse("-native a.json").unwrap_err().contains("XML and JSON schemas"));
        assert!(parse("-proxy a:80 a.json").unwrap_err().contains("'-proxy' is not available"));
        assert!(parse("-native=false a.json").is_ok());
    }

    #[test]
    fn reads_the_options_of_a_server() {
        let server = |line: &str| read_all(&["server"].into_iter().chain(line.split_whitespace()).chain(["-package-cache", "p"]).collect::<Vec<_>>());
        let o = server("8080 -level errors -allowNetworkAccess -nonce a.b-c -profile x").unwrap();
        let s = o.server.unwrap();
        assert_eq!((s.port, s.everywhere, s.nonce.as_deref(), o.sources.len()), (8080, true, Some("a.b-c"), 0));
        assert_eq!(s.without_effect, ["-level", "-profile"]);
        assert!(s.admin && !server("1 -no-admin").unwrap().server.unwrap().admin);
        // As in Java, the word is the command wherever it stands.
        assert!(parse("server.json ./server").unwrap().server.is_none() && parse("a.json server").is_err());
        let error = |line| server(line).unwrap_err();
        assert_eq!(error("65536"), "Invalid port number: 65536. Port must be between 1 and 65535.");
        assert_eq!(server("0").unwrap().server.unwrap().port, 0);
        assert!(error("x").contains("is not an int") && error("").contains("<port>"));
        assert!(error("1 -nonce a,b").contains("nonce") && error("1 -txTests").contains("first release"));
        assert!(parse("a.json -nonce x").is_err());
        assert!(read_all(&["server", "8080", "-health"]).unwrap().server.unwrap().health);
    }

    #[test]
    fn knows_editions() {
        assert_eq!((edition("uk"), edition("11000172109")), ("83821000000107".into(), "11000172109".into()));
    }

    #[test]
    fn reads_time_zones() {
        let zone = |line: &str| parse(line).map(|o| o.time_zone);
        assert_eq!(zone("a.json"), TimeZone::named("UTC"));
        assert_eq!(zone("-timezone America/Chicago a.json"), TimeZone::named("America/Chicago"));
        assert_eq!(zone("-timezone -06:00 a.json"), Ok(TimeZone::Fixed(-360)));
        assert!(zone("-timezone Chicago a.json").unwrap_err().contains("Unknown time zone 'Chicago'"));
    }

    #[test]
    fn a_core_package_as_guide_has_to_fit_the_version() {
        assert!(parse("-version 4.0 -ig hl7.fhir.r4.core a.json").unwrap().guides.is_empty());
        assert!(parse("-version 4.0 -ig hl7.fhir.r5.core a.json").unwrap_err().contains("implies '5.0'"));
        assert!(parse("-ig hl7.fhir.r4.core -ig hl7.fhir.r5.core a.json").unwrap_err().contains("another IG"));
    }
}
