//! Live terminology servers: Java's `TerminologyClientManager`.
//!
//! Questions go to one main server, or, if a registry of servers is given, to the server that the
//! registry has for the code systems involved.
//!
//! Codes and value sets from the content are sent to these servers, and whatever else a server needs to
//! answer. With a public server such as `tx.fhir.org`, that means that they leave the machine.

mod connection;
mod downgrade;
mod memory;
mod store;
mod text;

pub use store::replay;

use crate::bounded::Bounded;
use crate::convert::Release;
use crate::json::{self, Node};
use crate::online::access::{Access, Log};
use crate::online::url::{encode, escape, join, Url};
use crate::terminology::cache::{Answer, Token};
use crate::terminology::java::JavaSet;
use crate::context::Context;
use crate::terminology::model::Value;
use crate::terminology::parameters::Parameters;
use crate::terminology::result::ErrorClass;
use crate::terminology::server::{Declaration, Found, Lookup, Operation, Reply, Request, Route, ServerError};
use crate::terminology::{implicit, java, Server};
use crate::{tree, version};
use connection::{version_of, Connection, KnownCapabilities, Manners, Seen};
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Instant;
use store::Store;

/// Marks a value set that a server can expand, but of which nothing here knows the definition.
// Own text: only for a value set that nothing has loaded.
const UNDEFINED: &str = "no definition for this value set";
const SCT: &str = "http://snomed.info/sct";
/// Systems that the main server handles, whatever other servers say, unless one is authoritative.
const MAIN_SERVER_SYSTEMS: [&str; 18] = [
    "http://unitsofmeasure.org",
    "http://loinc.org",
    SCT,
    "http://www.nlm.nih.gov/research/umls/rxnorm",
    "http://hl7.org/fhir/sid/cvx",
    "urn:ietf:bcp:13",
    "urn:ietf:bcp:47",
    "urn:ietf:rfc:3986",
    "http://www.ama-assn.org/go/cpt",
    "urn:oid:1.2.36.1.2001.1005.17",
    "urn:iso:std:iso:3166",
    "http://varnomen.hgvs.org",
    "http://unstats.un.org/unsd/methods/m49/m49.htm",
    "urn:iso:std:iso:4217",
    "http://hl7.org/fhir/sid/ndc",
    "http://fhir.ohdsi.org/CodeSystem/concepts",
    "http://fdasis.nlm.nih.gov",
    "https://www.usps.com/",
];
/// The registry is not asked again after more failures than this in a row.
const MAX_REGISTRY_FAILURES: usize = 3;
const RESOLUTIONS: &str = "system-map.json";

/// What to connect to, and how.
pub struct Options {
    /// The main server, such as `https://tx.fhir.org`.
    pub address: String,
    /// The version of FHIR of the content.
    pub fhir_version: String,
    /// The registry of servers, or `None` to use the main server for everything.
    pub ecosystem: Option<String>,
    /// A folder to keep answers in between runs, in Java's format.
    pub cache: Option<PathBuf>,
    pub log: Option<Arc<dyn Log>>,
    /// Use servers that do not pass the terminology tests.
    pub allow_non_conformant: bool,
    /// Send each value set and code system only once, if the server can keep them. Requests then depend on each
    /// other, and are made one at a time.
    pub use_server_cache: bool,
    /// How many bytes of answers to keep, for when the same is asked again, by whichever run.
    pub memory: usize,
}

impl Options {
    pub fn new(address: impl Into<String>, fhir_version: impl Into<String>) -> Options {
        Options {
            address: address.into(),
            fhir_version: fhir_version.into(),
            ecosystem: None,
            cache: None,
            log: None,
            allow_non_conformant: false,
            use_server_cache: true,
            memory: MEMORY,
        }
    }
}

/// Enough for the answers to some ten thousand questions.
const MEMORY: usize = 64 << 20;

/// Which servers the registry has for a code system.
#[derive(Debug, Clone, Default)]
struct Resolution {
    url: String,
    language: Option<String>,
    authoritative: Vec<String>,
    candidates: Vec<String>,
    /// The registry could not be asked, so this is only the main server.
    fallback: bool,
}

impl Resolution {
    fn is_empty(&self) -> bool {
        self.authoritative.is_empty() && self.candidates.is_empty()
    }

    fn has(&self, server: &str) -> bool {
        let is = |s: &String| s == server;
        self.authoritative.iter().any(is) || self.candidates.iter().any(is)
    }
}

#[derive(Default)]
struct State {
    /// In the order in which they were first used, by the address that the registry gives.
    servers: Vec<(String, Arc<Connection>)>,
    found: HashMap<(String, String), Found>,
    use_registry: bool,
    registry_failures: usize,
    /// What stands in for facts because somebody did not answer. That says nothing about another run.
    guesses: Guesses,
}

#[derive(Default)]
struct Guesses {
    resolutions: HashMap<String, Resolution>,
    /// Servers that could not be asked whether they have a code system. For this run they do not.
    unsupported: HashSet<(String, String)>,
    /// What could not be looked for, or was found without a definition.
    found: HashMap<(String, String), Found>,
}

/// What servers have said about themselves and others. It is the same for all runs.
struct Facts {
    /// When the oldest was learned. Servers change, so all but the connections are asked for again after some time.
    since: Instant,
    /// Every connection that was opened.
    connections: Vec<(String, Arc<Connection>)>,
    resolutions: Bounded<String, Resolution>,
    /// Whether a server has a code system, by server and system.
    supported: Bounded<(String, String), bool>,
    /// Hosts on which the registry knows no code system at all.
    unknown_hosts: Bounded<String, ()>,
}

impl Facts {
    fn new(since: Instant, connections: Vec<(String, Arc<Connection>)>) -> Facts {
        Facts { since, connections, resolutions: Bounded::new(MOST_FACTS), supported: Bounded::new(MOST_FACTS), unknown_hosts: Bounded::new(MOST_FACTS) }
    }

    fn learn(&mut self, system: String, servers: Resolution) {
        let bytes = system.len() + servers.url.len();
        self.resolutions.insert(system, servers, bytes);
    }

    /// Forgets what is too old, for a run that begins at `now`.
    fn renew(&mut self, now: Instant) {
        if now.saturating_duration_since(self.since) > memory::PERIOD {
            *self = Facts::new(now, std::mem::take(&mut self.connections));
        }
    }
}

/// How many facts of a kind are kept: which code systems there are, content decides.
const MOST_FACTS: usize = 10_000;

pub struct Live {
    main: Arc<Connection>,
    manners: Manners,
    registry: Option<String>,
    /// As registries want it, such as `4.0`.
    version: String,
    parameters: Parameters,
    store: Option<Arc<Store>>,
    /// Stands in for it if there is none.
    seen: Arc<Seen>,
    state: Mutex<State>,
    facts: Arc<Mutex<Facts>>,
}

/// Whether an address is one of HL7's own servers.
fn is_hl7(address: &str) -> bool {
    let address = address.replace("http://", "https://");
    ["https://tx.fhir.org", "https://tx-dev.fhir.org", "http://local.fhir.org:3001"].iter().any(|s| address.starts_with(s))
}

/// The same with the name ended, for addresses from a registry.
fn is_trusted(address: &str) -> bool {
    let address = address.replace("http://", "https://");
    ["https://tx.fhir.org/", "https://tx-dev.fhir.org/"].iter().any(|s| address.starts_with(s))
}

/// The host of a code system's URL, as the registry writes it.
fn host_of(url: &str) -> Option<String> {
    let url = Url::parse(url.split('|').next().unwrap_or(url)).ok()?;
    let standard = match url.scheme() {
        "https" => 443,
        "http" => 80,
        _ => return None,
    };
    let host = Some(url.host().to_lowercase()).filter(|h| !h.is_empty())?;
    Some(match url.port().filter(|p| *p != standard && *p > 0) {
        Some(p) => format!("{host}:{p}"),
        None => host,
    })
}

fn split(canonical: &str) -> (&str, Option<&str>) {
    canonical.split_once('|').map_or((canonical, None), |(u, v)| (u, Some(v)))
}

fn addresses(answer: &Node, name: &str) -> Vec<String> {
    answer.list(name).iter().filter_map(|i| i.str_at("url").map(str::to_string)).collect()
}

impl Live {
    /// Connects to the main server. `parameters` are those of the run. The error is Java's text.
    pub fn connect(options: Options, access: Access, parameters: Parameters) -> Result<Live, String> {
        let release = release_for(&options.fhir_version)?;
        let manners = Manners {
            access,
            log: options.log,
            release,
            use_server_cache: options.use_server_cache,
            allow_non_conformant: options.allow_non_conformant,
            memory: (options.memory > 0).then(|| Arc::new(memory::Memory::new(options.memory))),
        };
        let store = options.cache.as_deref().map(Store::open).transpose()?.map(Arc::new);
        let address = endpoint(&manners.access.secure(&options.address), release);
        let seen = Arc::<Seen>::default();
        let known = store.as_deref().map_or(&*seen as &dyn KnownCapabilities, |s| s);
        let main = Connection::open(&address, &manners, known).map_err(|e| message(&e))?;
        let main = Arc::new(main);
        let state = State {
            servers: vec![(address, main.clone())],
            use_registry: options.ecosystem.is_some(),
            ..State::default()
        };
        let mut facts = Facts::new(Instant::now(), Vec::new());
        if let Some(saved) = store.as_ref().and_then(|s| s.read_file(RESOLUTIONS)) {
            // Another registry may say something else.
            if saved.str_at("registry") == options.ecosystem.as_deref() {
                read_resolutions(&saved).into_iter().for_each(|(system, r)| facts.learn(system, r));
            }
        }
        Ok(Live {
            main,
            manners,
            registry: options.ecosystem,
            version: version::maj_min(&options.fhir_version).unwrap_or(options.fhir_version),
            parameters,
            store,
            seen,
            state: Mutex::new(state),
            facts: Arc::new(Mutex::new(facts)),
        })
    }

    /// The same servers for another run, which has not used any of them yet. Only facts about them are shared, so
    /// that the results of a run do not depend on others.
    pub fn apart(&self) -> Live {
        self.once_more(None)
    }

    /// The same connections and folder, for one content or one after the other. What a server was away for is not known to others.
    pub fn for_file(&self) -> Live {
        self.once_more(self.store.clone())
    }

    fn once_more(&self, store: Option<Arc<Store>>) -> Live {
        let main = Arc::new(self.main.again());
        let state = State {
            servers: vec![(main.address.clone(), main.clone())],
            use_registry: self.registry.is_some(),
            ..State::default()
        };
        self.facts.lock().unwrap().renew(Instant::now());
        Live {
            main,
            manners: self.manners.clone(),
            registry: self.registry.clone(),
            version: self.version.clone(),
            parameters: self.parameters.clone(),
            store,
            seen: self.seen.clone(),
            state: Mutex::new(state),
            facts: self.facts.clone(),
        }
    }

    /// Writes what was learned to the cache folder.
    pub fn save(&self) -> Result<(), String> {
        self.store.as_deref().map_or(Ok(()), Store::save)
    }

    fn uses_registry(&self) -> bool {
        self.state.lock().unwrap().use_registry
    }

    /// The host of the main server, which stands in for tx.fhir.org in the registry's answers.
    fn main_host(&self) -> String {
        Url::parse(&self.main.address).map(|u| u.authority().to_string()).unwrap_or_default()
    }

    fn at_main(&self, address: &str) -> String {
        address.replacen("://tx.fhir.org", &format!("://{}", self.main_host()), 1)
    }

    fn ask_registry(&self, query: &str) -> Result<Node, String> {
        let registry = self.registry.as_deref().unwrap_or_default();
        let url = join(&[registry, &format!("resolve?fhirVersion={}{query}", self.version)]);
        read_json(&self.manners.access, &url)
    }

    /// A connection to a server, which is opened if there is none.
    fn connection(&self, address: &str) -> Result<Arc<Connection>, String> {
        self.connection_as(&self.manners.access.secure(address))
    }

    /// The same for the address as the registry gives it. When it looks for resources, Java does not see that
    /// it has a connection already if only the scheme differs.
    fn connection_as(&self, address: &str) -> Result<Arc<Connection>, String> {
        if let Some((_, c)) = self.state.lock().unwrap().servers.iter().find(|(a, _)| a == address) {
            return Ok(c.clone());
        }
        let known = self.facts.lock().unwrap().connections.iter().find(|(a, _)| a == address).map(|(_, c)| Arc::new(c.again()));
        if let Some(c) = known {
            self.state.lock().unwrap().servers.push((address.to_string(), c.clone()));
            return Ok(c);
        }
        let real = endpoint(&self.manners.access.secure(address), self.manners.release);
        let known = self.store.as_deref().map_or(&*self.seen as &dyn KnownCapabilities, |s| s);
        let opened = Arc::new(Connection::open(&real, &self.manners, known).map_err(|e| message(&e))?);
        self.facts.lock().unwrap().connections.push((address.to_string(), opened.clone()));
        self.state.lock().unwrap().servers.push((address.to_string(), opened.clone()));
        Ok(opened)
    }

    // ---- the registry

    /// The language that decides: that of the request, or for expansions that of the run.
    fn language(&self, route: &Route) -> Option<String> {
        let own = route.language.map(str::trim).filter(|l| !l.is_empty()).map(str::to_string);
        let fixed = || self.parameters.named("displayLanguage").filter_map(|p| p.text()).last().map(str::to_string);
        own.or_else(|| route.expand.then(fixed)?)
    }

    fn resolve(&self, system: &str, language: Option<&str>) -> Resolution {
        let key = language.map_or(system.to_string(), |l| format!("{system} in {l}"));
        if let Some(r) = self.state.lock().unwrap().guesses.resolutions.get(&key) {
            return r.clone();
        }
        if let Some(r) = self.facts.lock().unwrap().resolutions.get(&key) {
            return r.clone();
        }
        let mut found = self.ask_for_system(system, language);
        for a in found.authoritative.iter_mut().chain(&mut found.candidates) {
            *a = self.at_main(a);
        }
        if found.fallback {
            self.state.lock().unwrap().guesses.resolutions.insert(key, found.clone());
            return found;
        }
        let mut facts = self.facts.lock().unwrap();
        facts.learn(key, found.clone());
        if let Some(s) = &self.store {
            s.write_file(RESOLUTIONS, &write_resolutions(self.registry.as_deref(), &facts.resolutions));
        }
        found
    }

    /// The parameters of the run may fix or change the version of a system.
    fn pinned(&self, system: &str) -> String {
        let mut url = system.to_string();
        let names: &[&str] = if system.contains('|') { &["force-system-version"] } else { &["system-version", "force-system-version"] };
        for p in self.parameters.iter().filter(|p| names.contains(&&*p.name)) {
            if let Some(t) = p.text().filter(|t| t.starts_with(&format!("{url}|"))) {
                url = t.to_string();
            }
        }
        url
    }

    fn ask_for_system(&self, system: &str, language: Option<&str>) -> Resolution {
        let url = self.pinned(system);
        let nothing = Resolution { url: url.clone(), language: language.map(str::to_string), ..Resolution::default() };
        if self.is_unknown_host(&url) {
            return nothing;
        }
        let language = language.map(|l| format!("&language={}", encode(l))).unwrap_or_default();
        match self.ask_registry(&format!("&url={}&usage=validation{language}", encode(&url))) {
            Ok(n) => {
                let r = Resolution {
                    authoritative: addresses(&n, "authoritative"),
                    candidates: addresses(&n, "candidates"),
                    ..nothing
                };
                if r.is_empty() {
                    self.note_unknown_host(&url, &n);
                }
                r
            }
            Err(_) => Resolution {
                url,
                candidates: vec![self.main.address.clone()],
                fallback: true,
                ..Resolution::default()
            },
        }
    }

    fn is_unknown_host(&self, url: &str) -> bool {
        host_of(url).is_some_and(|h| self.facts.lock().unwrap().unknown_hosts.get(&h).is_some())
    }

    fn note_unknown_host(&self, url: &str, answer: &Node) {
        if let Some(host) = host_of(url).filter(|h| answer.str_at("unknown-host") == Some(h)) {
            let bytes = host.len();
            self.facts.lock().unwrap().unknown_hosts.insert(host, (), bytes);
        }
    }

    // ---- choosing a server

    /// The supplements a value set needs have to be known to the server as well.
    fn all_systems(&self, route: &Route) -> JavaSet {
        let mut all: JavaSet = route.systems.iter().cloned().collect();
        for s in route.value_set.iter().flat_map(|v| &v.supplements) {
            all.add(s.url.clone());
        }
        all
    }

    fn open_for(&self, address: &str, systems: &JavaSet) -> Result<String, String> {
        let opened = self.connection(address);
        let list = || systems.iter().collect::<Vec<_>>().join(", ");
        opened.map(|_| self.manners.access.secure(address)).map_err(|e| format!("Error accessing {address} for {}: {e}", list()))
    }

    /// A server that is authoritative for all systems, or for one of them and a candidate for the others. A
    /// system that no server has does not restrict the choice.
    fn authoritative(choices: &[Resolution]) -> Option<String> {
        let all = |test: &dyn Fn(&Resolution, &String) -> bool| {
            let servers = choices.iter().flat_map(|c| &c.authoritative);
            { servers }.find(|s| choices.iter().all(|c| test(c, s))).cloned()
        };
        all(&|c, s| c.authoritative.contains(s)).or_else(|| all(&|c, s| c.is_empty() || c.has(s)))
    }

    /// A server that is a candidate for all systems, and really has them.
    fn candidate(&self, choices: &[Resolution]) -> Option<String> {
        let servers = choices.iter().flat_map(|c| &c.candidates);
        let is_candidate = |s: &&String| choices.iter().all(|c| c.is_empty() || c.candidates.contains(*s));
        let has_all = |s: &&String| {
            choices.iter().all(|c| {
                let trusted = c.candidates.iter().any(|a| is_trusted(a));
                c.is_empty() || !c.candidates.contains(*s) || trusted || self.has_system(s, &c.url)
            })
        };
        servers.filter(is_candidate).find(has_all).cloned()
    }

    /// Whether a server says that it supports a code system, or has it with content.
    fn has_system(&self, server: &str, canonical: &str) -> bool {
        if is_trusted(server) {
            return true;
        }
        let key = (server.to_string(), canonical.to_string());
        if self.state.lock().unwrap().guesses.unsupported.contains(&key) {
            return false;
        }
        if let Some(known) = self.facts.lock().unwrap().supported.get(&key) {
            return *known;
        }
        let search = || {
            let c = self.connection(server).ok()?;
            if c.capabilities.declaration(canonical).is_some() {
                return Some(true);
            }
            let (url, version) = split(canonical);
            let by_url = format!("?url={}", escape(url));
            let mut found = Vec::new();
            if let Some(v) = version {
                found = c.search("CodeSystem", &format!("{by_url}&version={}", escape(v))).ok()?;
            }
            if found.is_empty() {
                found = c.search("CodeSystem", &by_url).ok()?;
            }
            let usable = |n: &Node| {
                n.str_at("resourceType") == Some("CodeSystem") && matches!(n.str_at("content"), Some("complete" | "fragment"))
            };
            Some(found.iter().any(usable))
        };
        let Some(result) = search() else {
            self.state.lock().unwrap().guesses.unsupported.insert(key);
            return false;
        };
        let bytes = key.0.len() + key.1.len();
        self.facts.lock().unwrap().supported.insert(key, result, bytes);
        result
    }

    fn choose_among(&self, systems: &JavaSet, route: &Route, language: Option<&str>) -> Result<String, String> {
        let choices: Vec<Resolution> = systems.iter().map(|s| self.resolve(s, language)).collect();
        if let Some(s) = Live::authoritative(&choices) {
            return self.open_for(&s, systems);
        }
        for system in systems.iter() {
            let url = split(system).0;
            if url == SCT && systems.len() > 1 {
                let sct: JavaSet = [SCT.to_string()].into_iter().collect();
                return self.choose_among(&sct, route, language);
            }
            if MAIN_SERVER_SYSTEMS.contains(&url) {
                return Ok(self.main.address.clone());
            }
        }
        if let Some(s) = self.candidate(&choices) {
            return self.open_for(&s, systems);
        }
        // No server can do it all, so the one that is authoritative for most.
        let mut names = JavaSet::new();
        let mut counts: HashMap<&str, usize> = HashMap::new();
        for s in choices.iter().flat_map(|c| &c.authoritative) {
            names.add(s.clone());
            *counts.entry(s).or_default() += 1;
        }
        let most = names.iter().fold(None, |best: Option<&str>, s| match best {
            Some(b) if counts[b] >= counts[s] => Some(b),
            _ => Some(s),
        });
        if let Some(s) = most {
            return self.open_for(s, systems);
        }
        // Or the one that the value set came from.
        match route.source.as_deref().filter(|s| *s != "https://vsac.nlm.nih.gov") {
            Some(source) => self.open_for(source, systems),
            None => Ok(self.main.address.clone()),
        }
    }

    // ---- finding resources

    /// Asks the registry for a server and falls back to the main one.
    fn server_for(&self, query: &str) -> Result<(Option<String>, Node), String> {
        let answer = self.ask_registry(&format!("{query}&usage=validation"))?;
        let first = addresses(&answer, "authoritative").into_iter().chain(addresses(&answer, "candidates")).next();
        Ok((first.map(|s| self.at_main(&s)), answer))
    }

    /// The flag tells whether the answer may be kept for later runs.
    fn find_value_set(&self, canonical: &str) -> (Lookup, bool) {
        let pinned = |system: &str, own: Option<&str>| {
            let mut fixed = self.parameters.iter().filter_map(|p| {
                let forced = p.name == "force-system-version";
                let v = p.text()?.strip_prefix(system)?.strip_prefix('|')?;
                let applies = forced || (p.name == "system-version" && own.is_none_or(|o| v.starts_with(o)));
                applies.then(|| v.to_string())
            });
            fixed.next().or(own.map(str::to_string))
        };
        let of_system = |system: &str, version: &Option<String>| {
            let url = version.as_ref().map_or(system.to_string(), |v| format!("{system}|{v}"));
            format!("&url={}", encode(&url))
        };
        let version = split(canonical).1;
        let mut implied = None;
        let query = if let Some((base, _)) = canonical.split_once("?fhir_vs").filter(|_| canonical.starts_with(SCT)) {
            let own = if base == SCT { version } else { Some(base) };
            let v = pinned(SCT, own.or(Some(base)));
            implied = Some(v.clone());
            of_system(SCT, &v)
        } else if canonical.starts_with("http://loinc.org/vs") {
            let v = pinned("http://loinc.org", version);
            implied = Some(v.clone());
            of_system("http://loinc.org", &v)
        } else {
            format!("&valueSet={}", encode(canonical))
        };
        let mut lasting = true;
        let mut server = self.main.address.clone();
        if self.uses_registry() {
            match self.server_for(&query) {
                Ok((found, _)) => {
                    self.state.lock().unwrap().registry_failures = 0;
                    server = found.unwrap_or(server);
                }
                Err(_) => {
                    lasting = false;
                    let mut state = self.state.lock().unwrap();
                    state.registry_failures += 1;
                    state.use_registry = state.registry_failures <= MAX_REGISTRY_FAILURES;
                }
            }
        } else if self.registry.is_some() {
            lasting = false;
        }
        match self.search_value_set(&server, canonical, implied) {
            Ok(found) => (found.map(|n| (server, Some(Arc::new(n)))), lasting),
            Err(e) if e == UNDEFINED => (Some((server, None)), false),
            Err(_) => (None, false),
        }
    }

    fn search_value_set(&self, server: &str, canonical: &str, implied: Option<Option<String>>) -> Result<Option<Node>, String> {
        let c = self.connection_as(server)?;
        let url = split(canonical).0;
        let found = c.search("ValueSet", &criteria(canonical)).map_err(|e| message(&e))?;
        let mut sets: Vec<Node> = found.into_iter().filter(|n| {
            n.str_at("resourceType") == Some("ValueSet") && n.str_at("url") == Some(url)
        }).collect();
        java::sort_by(&mut sets, |a, b| java::compare_versions(a.str_at("version"), b.str_at("version")))?;
        if let Some(id) = sets.last().and_then(|n| n.str_at("id")) {
            return c.get("ValueSet", id).map(Some).map_err(|e| message(&e));
        }
        if let (true, Some(version)) = (sets.is_empty(), implied) {
            // Java's client for STU3 cannot ask without a value set. That counts as a failure, and nothing is sent.
            if c.speaks(Release::R3) {
                return Err("Cannot invoke \"org.hl7.fhir.dstu3.model.ValueSet.getUrl()\" because \"source\" is null".into());
            }
            // The server may still know what the URL means.
            let mut p = Parameters::default();
            p.add("url", Value::uri(canonical));
            p.add("count", Value::integer(0));
            p.0.extend(self.parameters.iter().cloned());
            c.expand(&p.to_node()).map_err(|e| message(&e))?;
            let made = implicit::value_set_of_version(canonical, version.as_deref(), &self.parameters);
            return made.map(|v| Some((*v.node).clone())).ok_or_else(|| UNDEFINED.into());
        }
        Ok(None)
    }

    fn find_code_system(&self, canonical: &str) -> (Found, bool) {
        if !self.uses_registry() {
            return (None, self.registry.is_none());
        }
        if self.is_unknown_host(canonical) {
            return (None, true);
        }
        let search = || -> Result<Found, String> {
            let (server, answer) = self.server_for(&format!("&url={}", encode(canonical)))?;
            let Some(server) = server else {
                self.note_unknown_host(canonical, &answer);
                return Ok(None);
            };
            let c = self.connection_as(&server)?;
            let mut found = c.search("CodeSystem", &criteria(canonical)).map_err(|e| message(&e))?;
            let several = found.len() > 1;
            // JAVA-BUG(search-with-a-version): the whole reference is compared with the URL, so one with a version
            // never matches. Right would be to compare the URL and the version.
            found.retain(|n| n.str_at("resourceType") == Some("CodeSystem") && (!several || n.str_at("url") == Some(canonical)));
            java::sort_by(&mut found, |a, b| java::compare_versions(a.str_at("version"), b.str_at("version")))?;
            let Some(id) = found.last().and_then(|n| n.str_at("id")) else { return Ok(None) };
            let node = c.get("CodeSystem", id).map_err(|e| message(&e))?;
            Ok(Some((server, Arc::new(node))))
        };
        search().map_or((None, false), |f| (f, true))
    }
}

/// The search for a canonical on a server.
fn criteria(canonical: &str) -> String {
    let (url, version) = split(canonical);
    let version = version.map(|v| format!("&version={}", encode(v))).unwrap_or_default();
    format!("?_format=json&url={}{version}", encode(url))
}

/// Adds the version of FHIR to the address of one of HL7's servers.
fn endpoint(address: &str, release: Release) -> String {
    let term = format!("/{}", version_of(release).2);
    match is_hl7(address) && !address.ends_with(&term) {
        true => join(&[address, &term]),
        false => address.to_string(),
    }
}

fn message(e: &ServerError) -> String {
    match e {
        ServerError::Failed { message, .. } | ServerError::NotRecorded(message) => message.clone(),
    }
}

/// Reads JSON that is not a FHIR resource. Java makes sure that no cache on the way answers.
pub(in crate::online) fn read_json(access: &Access, url: &str) -> Result<Node, String> {
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis());
    let separator = if url.contains('?') { '&' } else { '?' };
    let fetched = access.get(&format!("{url}{separator}nocache={now}"), Some("application/json, application/fhir+json"));
    let content = fetched.and_then(|f| f.content()).map_err(|e| e.text)?;
    json::parse_object(&crate::utf8::decode(&content))
}

/// Reads a resource from any FHIR server, as Java does for definitions that it does not have. The error is
/// the text of the exception.
pub(in crate::online) fn read_resource(
    access: &Access,
    context: &Context,
    server: &str,
    resource_type: &str,
    id: &str,
) -> Result<Node, String> {
    let release = release_for(&context.version)?;
    let manners = Manners { access: access.clone(), log: None, release, use_server_cache: false, allow_non_conformant: true, memory: None };
    let address = endpoint(server, release);
    check_client(&address)?;
    if !has_class(release, resource_type) {
        // JAVA-BUG(type-without-a-client-class): the client looks for a class by the name of the type, and `List` has another
        // name there; it also says R2 for all versions. Right would be to ask the server.
        return Err(format!("Unable to fetch resources of type {resource_type} in R2"));
    }
    Connection::unopened(&address, &manners).definition(context, resource_type, id)
}

/// Whether Java's client for a version has a class for a type. Content can have others: those of R4B, which has the client for R4,
/// of R6, which has that for R5, and additional resources.
fn has_class(release: Release, resource_type: &str) -> bool {
    let types = include_str!("../../../resources/client-types.txt").lines().find_map(|l| l.strip_prefix(version_of(release).2));
    types.is_some_and(|types| types.split(' ').any(|t| t == resource_type))
}

/// What Java's client looks at before it uses an address.
fn check_client(address: &str) -> Result<(), String> {
    let base = format!("{}/", address.strip_suffix('/').unwrap_or(address));
    let url = Url::parse(&base).map_err(|e| match e.as_str() {
        // JAVA-BUG(null-pointer-as-message): an address without a scheme is asked for it. Right would be "Invalid URI".
        "URI is not absolute" => "Cannot invoke \"String.equalsIgnoreCase(String)\" because \"scheme\" is null",
        _ => "Invalid URI",
    })?;
    if !matches!(url.scheme(), "http" | "https") {
        return Err(format!("Scheme must be 'http' or 'https': {base}"));
    }
    match url.server_name() {
        None => Err(format!("host cannot be blank: {base}")),
        Some(_) => Ok(()),
    }
}

/// The version of FHIR to speak with servers. HL7's has no endpoint for R6, and none for the versions before R3
/// that can be used.
fn release_for(fhir_version: &str) -> Result<Release, String> {
    match Release::of(fhir_version) {
        Some(Release::R5 | Release::R6) => Ok(Release::R5),
        Some(Release::R4 | Release::R4B) => Ok(Release::R4),
        Some(_) => Ok(Release::R3),
        None => Err(format!("The version {fhir_version} is not currently supported")),
    }
}

/// What servers with an address for each version of FHIR call the one that content of this version is checked
/// with, such as `r4`.
pub fn release_name(fhir_version: &str) -> Result<&'static str, String> {
    Ok(version_of(release_for(fhir_version)?).2)
}

fn read_resolutions(n: &Node) -> HashMap<String, Resolution> {
    let texts = |s: &Node, name: &str| s.list(name).iter().filter_map(|a| a.as_str().map(str::to_string)).collect();
    let read = |s: &Node| {
        let r = Resolution {
            url: s.str_at("url")?.to_string(),
            language: s.str_at("language").map(str::to_string),
            authoritative: texts(s, "authoritative"),
            candidates: texts(s, "candidates"),
            fallback: false,
        };
        (!r.is_empty()).then_some((s.str_at("system")?.to_string(), r))
    };
    n.list("systems").iter().filter_map(read).collect()
}

fn write_resolutions(registry: Option<&str>, all: &Bounded<String, Resolution>) -> Node {
    let texts = |list: &[String]| tree::array(list.iter().map(|s| tree::string(s)).collect());
    let mut known: Vec<(&String, &Resolution)> = all.iter().filter(|(_, r)| !r.fallback && !r.is_empty()).collect();
    known.sort_by(|a, b| java::compare(a.0, b.0));
    let one = |(name, r): (&String, &Resolution)| {
        let mut n = tree::with(&[("system", tree::string(name)), ("url", tree::string(&r.url))]);
        if let Some(l) = &r.language {
            tree::set_text(&mut n, "language", l);
        }
        tree::set(&mut n, "authoritative", texts(&r.authoritative));
        tree::set(&mut n, "candidates", texts(&r.candidates));
        n
    };
    let mut out = tree::object();
    if let Some(r) = registry {
        tree::set_text(&mut out, "registry", r);
    }
    let systems: Vec<Node> = known.into_iter().map(one).collect();
    if !systems.is_empty() {
        tree::set(&mut out, "systems", tree::array(systems));
    }
    out
}

impl Server for Live {
    fn address(&self) -> &str {
        &self.main.address
    }

    fn declaration(&self, system: &str) -> Option<Declaration> {
        let state = self.state.lock().unwrap();
        state.servers.iter().find_map(|(_, c)| c.capabilities.declaration(system).cloned())
    }

    fn declaration_by(&self, server: &str, system: &str) -> Option<Declaration> {
        self.connection(server).ok()?.capabilities.declaration(system).cloned()
    }

    fn keeps_resources(&self, server: &str) -> bool {
        self.connection(server).is_ok_and(|c| c.keeps_resources())
    }

    fn is_older(&self, server: &str) -> bool {
        self.connection(server).is_ok_and(|c| !c.speaks(Release::R6))
    }

    fn keeps_for_later(&self) -> bool {
        self.store.is_some()
    }

    fn begin_next(&self) {
        self.state.lock().unwrap().guesses = Guesses::default();
        let servers: Vec<_> = self.state.lock().unwrap().servers.iter().map(|(_, c)| c.clone()).collect();
        servers.iter().for_each(|c| c.forget());
    }

    fn has_kept(&self, server: &str, value_set: &Node) -> bool {
        self.connection(server).is_ok_and(|c| c.has_kept(value_set))
    }

    fn test_version(&self, server: &str) -> Option<String> {
        self.connection(server).ok()?.test_version.clone()
    }

    fn is_known_to_registry(&self, canonical: &str) -> bool {
        if canonical.is_empty() || !self.uses_registry() {
            return false;
        }
        let r = self.resolve(canonical, None);
        !r.fallback && !r.is_empty()
    }

    fn choose(&self, route: &Route) -> Result<String, String> {
        let systems = self.all_systems(route);
        if systems.is_empty() || systems.contains("--unknown--") || !self.uses_registry() {
            return Ok(self.main.address.clone());
        }
        self.choose_among(&systems, route, self.language(route).as_deref())
    }

    fn choose_single(&self, route: &Route) -> Option<String> {
        let systems = self.all_systems(route);
        if systems.len() == 1 || !self.uses_registry() {
            return self.choose(route).ok();
        }
        let language = self.language(route);
        let choices: Vec<Resolution> = systems.iter().map(|s| self.resolve(s, language.as_deref())).collect();
        let chosen = Live::authoritative(&choices).or_else(|| self.candidate(&choices))?;
        self.open_for(&chosen, &systems).ok()
    }

    fn choose_for(&self, value_set: &str) -> Result<String, (String, ErrorClass)> {
        if !self.uses_registry() {
            return Ok(self.main.address.clone());
        }
        let route = Route { expand: true, ..Route::default() };
        let language = self.language(&route).map(|l| format!("&language={}", encode(&l))).unwrap_or_default();
        let none = |class| (format!("Unable to find a server to expand '{value_set}'"), class);
        let answer = self.ask_registry(&format!("&valueSet={}&usage=validation{language}", encode(value_set)));
        let answer = answer.map_err(|_| none(ErrorClass::ServerError))?;
        let servers = addresses(&answer, "authoritative").into_iter().chain(addresses(&answer, "candidates"));
        match { servers }.next() {
            Some(s) => self.connection(&s).map(|_| self.manners.access.secure(&s)).map_err(|_| none(ErrorClass::ServerError)),
            None => Err(none(ErrorClass::ResourceUnsupported)),
        }
    }

    fn stored(&self, token: &Token) -> Option<Answer> {
        self.store.as_ref()?.answer(token)
    }

    fn keep(&self, token: &Token, answer: &Answer) {
        let is_in_doubt = || self.state.lock().unwrap().servers.iter().any(|(_, c)| c.is_in_doubt());
        if let Some(s) = self.store.as_ref().filter(|_| !is_in_doubt()) {
            s.keep(token, answer);
        }
    }

    fn ask(&self, request: &Request) -> Result<Reply, ServerError> {
        let c = self.connection(request.server).map_err(|e| ServerError::Failed { message: e, status: None, outcome: None })?;
        let set = request.value_set.as_deref();
        let body = match request.operation {
            Operation::ValidateCodeInCodeSystem => c.operate("CodeSystem/$validate-code", request.parameters, set),
            Operation::ValidateCodeInValueSet => c.operate("ValueSet/$validate-code", request.parameters, set),
            Operation::BatchValidateInCodeSystem => c.operate("CodeSystem/$batch-validate-code", request.parameters, set),
            Operation::BatchValidateInValueSet => c.operate("ValueSet/$batch-validate-code", request.parameters, set),
            Operation::Subsumes => c.operate("CodeSystem/$subsumes", request.parameters, set),
            Operation::Lookup => c.lookup(request.parameters),
            Operation::Expand => c.expand(request.parameters),
        };
        Ok(Reply { address: c.address.clone(), body: body? })
    }

    fn find(&self, resource_type: &str, canonical: &str) -> Result<Lookup, ServerError> {
        let key = (resource_type.to_string(), canonical.to_string());
        let whole = |f: Found| f.map(|(server, node)| (server, Some(node)));
        let known = {
            let state = self.state.lock().unwrap();
            state.found.get(&key).or_else(|| state.guesses.found.get(&key)).cloned()
        };
        if let Some(f) = known {
            return Ok(whole(f));
        }
        if let Some(f) = self.store.as_ref().and_then(|s| s.found(resource_type, canonical)) {
            self.state.lock().unwrap().found.insert(key, f.clone());
            return Ok(whole(f));
        }
        let (lookup, lasting) = match resource_type {
            "ValueSet" => self.find_value_set(canonical),
            _ => {
                let (found, lasting) = self.find_code_system(canonical);
                (whole(found), lasting)
            }
        };
        let is_undefined = matches!(lookup, Some((_, None)));
        let found = lookup.clone().and_then(|(server, node)| Some((server, node?)));
        if let Some(s) = self.store.as_ref().filter(|_| lasting) {
            s.keep_found(resource_type, canonical, &found);
        }
        // Java remembers that it asked for one without a definition, and finds nothing the next time. If it keeps
        // answers in files, it cannot write this one, and asks and fails again. Here the next time is one in the same content.
        if !is_undefined && lasting {
            self.state.lock().unwrap().found.insert(key, found);
        } else if !is_undefined || self.store.is_none() {
            self.state.lock().unwrap().guesses.found.insert(key, found);
        }
        Ok(lookup)
    }
}

impl Drop for Live {
    /// Releases what servers keep for us. Java's library does the same when a context is unloaded, which
    /// its command line never does.
    fn drop(&mut self) {
        for (_, c) in &self.state.lock().unwrap().servers {
            c.close();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn resolution(authoritative: &[&str], candidates: &[&str]) -> Resolution {
        let own = |l: &[&str]| l.iter().map(|s| s.to_string()).collect();
        Resolution { authoritative: own(authoritative), candidates: own(candidates), ..Resolution::default() }
    }

    #[test]
    fn a_client_has_classes_for_the_resources_of_its_version() {
        let missing = |release| ["Basic", "DataElement", "List", "NutritionProduct", "DeviceAlert"].into_iter().filter(move |t| !has_class(release, t)).collect::<Vec<_>>();
        assert_eq!(missing(Release::R3), ["List", "NutritionProduct", "DeviceAlert"]);
        assert_eq!(missing(Release::R4), ["DataElement", "List", "NutritionProduct", "DeviceAlert"]);
        assert_eq!(missing(Release::R5), ["DataElement", "List", "DeviceAlert"]);
    }

    #[test]
    fn refuses_addresses_as_javas_client() {
        let error = |s: &str| check_client(s).unwrap_err();
        assert_eq!(error("htp://hl7.org/fhir"), "Scheme must be 'http' or 'https': htp://hl7.org/fhir/");
        assert_eq!(error("https:///fhir"), "host cannot be blank: https:///fhir/");
        assert_eq!(error("https://user@/a"), "host cannot be blank: https://user@/a/");
        assert_eq!(error("http://[x/fhir"), "Invalid URI");
        assert!(error("http//hl7.org/fhir").ends_with("because \"scheme\" is null"));
        assert_eq!(error("https://example.org:x/fhir"), "host cannot be blank: https://example.org:x/fhir/");
        assert!(check_client("http://127.0.0.1:19810/r6").is_ok());
    }

    #[test]
    fn prefers_servers_with_authority_for_all() {
        let choose = |c: &[Resolution]| Live::authoritative(c);
        let (a, b) = (resolution(&["x", "y"], &[]), resolution(&["y"], &["x"]));
        assert_eq!(choose(&[a.clone(), b.clone()]).as_deref(), Some("y"));
        assert_eq!(choose(&[resolution(&["x"], &[]), resolution(&[], &["x"])]).as_deref(), Some("x"));
        assert_eq!(choose(&[resolution(&["x"], &[]), Resolution::default()]).as_deref(), Some("x"));
        assert_eq!(choose(&[resolution(&["x"], &[]), resolution(&["z"], &[])]), None);
    }

    #[test]
    fn forgets_facts_after_some_time() {
        let begun = Instant::now();
        let mut facts = Facts::new(begun, Vec::new());
        facts.supported.insert(("s".into(), "x".into()), false, 2);
        facts.renew(begun + memory::PERIOD);
        assert_eq!(facts.supported.iter().count(), 1);
        let later = begun + memory::PERIOD * 2;
        facts.renew(later);
        assert!(facts.supported.iter().next().is_none() && facts.since == later);
    }

    #[test]
    fn names_hosts_as_the_registry() {
        assert_eq!(host_of("http://A.org:80/x|1").as_deref(), Some("a.org"));
        assert_eq!(host_of("https://a.org:80/x").as_deref(), Some("a.org:80"));
        assert_eq!(host_of("urn:oid:1.2"), None);
    }

    #[test]
    fn completes_addresses_of_known_servers() {
        assert_eq!(endpoint("https://tx.fhir.org", Release::R4), "https://tx.fhir.org/r4");
        assert_eq!(endpoint("https://tx.fhir.org/r5", Release::R5), "https://tx.fhir.org/r5");
        assert_eq!(endpoint("https://a.org/fhir", Release::R4), "https://a.org/fhir");
    }
}
