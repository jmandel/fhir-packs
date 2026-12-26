//! What a validator looks for on the web: Java's `StandAloneValidatorFetcher` with the parts of
//! `ValidationEngine` around it.
//!
//! The URLs come from the content, so whoever wrote it decides what is asked for, within the rules of
//! [`Access`]. A server that is asked learns that something with this URL is being validated.

use super::access::{Access, Fetched, Manner};
use super::http::{Kind, Method};
use super::packages::{additional_resources, Packages};
use super::terminology::read_resource;
use crate::context::{is_refused, Context, Resource};
use crate::element::Tree;
use crate::formats::web::{self, Web};
use crate::learned::{Learned, View};
use crate::json::{self, Node};
use crate::message::Severity;
use crate::package::Package;
use crate::terminology::Locator;
use crate::validator::advisor::Fetcher;
use crate::validator::standalone::{base_url, canonical_versions, fetch_loaded, is_mapping, resolves_locally};
use crate::validator::text::is_absolute_url;
use crate::validator::{Failure, Result};
use crate::{parse_json, parse_xml, version};
use std::cell::RefCell;
use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

/// Finds packages, definitions and other resources that are not loaded: in a folder of packages, and on the web.
/// With [`Access::none`], it finds what Java finds without a connection.
pub struct Online {
    access: Access,
    packages: Arc<Packages>,
    /// Answers by type and URL. Java keeps them as long as the context.
    resolved: Mutex<View<(String, String), bool>>,
    /// Packages by the base of canonical URLs.
    owners: Arc<Mutex<HashMap<String, Option<String>>>>,
    /// Packages that could not be had, by id and version. Nobody is asked for them again.
    missing: Arc<Mutex<HashSet<(String, Option<String>)>>>,
    /// Code systems that were looked for.
    located: Mutex<View<String, ()>>,
    /// What was loaded since somebody asked.
    loaded: Mutex<Vec<LoadedPackage>>,
}

/// A package that was loaded because content refers to it.
pub struct LoadedPackage {
    pub vid: String,
    /// Its resources of the types that are loaded.
    pub count: usize,
    /// How long it took to read it.
    pub time: Duration,
}

/// What several files have learned about URLs, for those after them.
#[derive(Default)]
pub struct LearnedUrls {
    resolved: Arc<Learned<(String, String), bool>>,
    located: Arc<Learned<String, ()>>,
}

/// What it knows, also if a validation has panicked.
fn known<K, V>(view: &Mutex<View<K, V>>) -> MutexGuard<'_, View<K, V>> {
    view.lock().unwrap_or_else(|e| e.into_inner())
}

/// What Java's fetcher says if it cannot find a definition.
fn unknown(url: &str) -> Failure {
    Failure::Exception(format!(
        "The URL '{url}' is not known to the FHIR validator, and has not been provided as part of the setup / parameters"
    ))
}

impl Online {
    pub fn new(access: Access, packages: Arc<Packages>) -> Online {
        let (resolved, owners, missing, located, loaded) = Default::default();
        Online { access, packages, resolved, owners, missing, located, loaded }
    }

    /// The same for a file that is validated before it is certain what those before it teach. This many are accepted, and
    /// it knows what they have learned.
    pub fn after(&self, learned: &LearnedUrls, accepted: usize) -> Online {
        Online {
            access: self.access.clone(),
            packages: self.packages.clone(),
            resolved: Mutex::new(View::after(&learned.resolved, accepted)),
            owners: self.owners.clone(),
            missing: self.missing.clone(),
            located: Mutex::new(View::after(&learned.located, accepted)),
            loaded: Mutex::default(),
        }
    }

    /// The packages that were loaded since the last question, in the order in which that was done.
    pub fn take_loaded(&self) -> Vec<LoadedPackage> {
        std::mem::take(&mut self.loaded.lock().unwrap_or_else(|e| e.into_inner()))
    }

    /// Whether a file that was accepted since this one was begun has learned what would have changed something here.
    /// `has_found` says whether this one has added anything to its context.
    pub fn is_outdated(&self, has_found: bool) -> bool {
        let is_same = |now: &bool, found: Option<&bool>, own: Option<&bool>| found.or(own) == Some(now);
        // To look for a code system again only matters if that finds something.
        known(&self.resolved).is_outdated(is_same) || has_found && known(&self.located).is_outdated(|_, found, _| found.is_some())
    }

    /// Adds what this file has learned to that of those before it, which are all accepted.
    pub fn accept(&self, file: usize) {
        known(&self.resolved).accept(file);
        known(&self.located).accept(file);
    }

    /// Whether a FHIR URL that is not known leads to something in a package. If so, the package is loaded.
    fn resolves_elsewhere(&self, context: &Context, url: &str, type_name: &str) -> std::result::Result<bool, String> {
        if !is_absolute_url(url) {
            return Ok(false);
        }
        let url = url.rsplit_once('|').map_or(url, |(u, _)| u);
        if type_name == "uri" && is_mapping(url) {
            return Ok(true);
        }
        let is_fhir = url.starts_with("http://hl7.org/fhir");
        // URLs outside FHIR are taken to be right.
        let otherwise = !is_fhir && type_name != "canonical";
        let Some(base) = base_url(context, url) else { return Ok(otherwise) };
        let owner = match base.as_str() {
            "http://terminology.hl7.org" => Some("hl7.terminology".to_string()),
            "http://hl7.org/fhir" => return Ok(false),
            _ => {
                let mut owners = self.owners.lock().unwrap();
                owners.entry(base.clone()).or_insert_with(|| match is_fhir {
                    true => self.packages.id_of(&base),
                    false => self.packages.cached_id_of(&base),
                }).clone()
            }
        };
        if owner.is_none() && (is_fhir || url.starts_with("http://terminology.hl7.org")) {
            return Ok(false);
        }
        if let Some((core, bare)) = of_version(url) {
            return Ok(self.packages.load(core)?.has_canonical(&bare));
        }
        let Some(id) = owner else { return Ok(otherwise) };
        // A URL that had two versions still has one.
        let version = url.split_once('|').map(|(_, v)| v);
        if context.packages().any(|p| p.id == id && version.is_none_or(|v| p.version == v)) {
            // It would have been found.
            return Ok(false);
        }
        if id == "sharedhealth.fhir.ca.common" {
            return Ok(false);
        }
        let wanted = (id.clone(), version.map(str::to_string));
        if self.missing.lock().unwrap().contains(&wanted) {
            return Ok(otherwise);
        }
        if !self.packages.exists(&id, version) {
            self.missing.lock().unwrap().insert(wanted);
            return Ok(otherwise);
        }
        let loaded = self.load(context, &id);
        // What was not known before may be in the packages that were loaded.
        self.resolved.lock().unwrap().clear();
        match loaded {
            Ok(package) => Ok(package.has_canonical(url) || context.fetch_any(url).is_some()),
            Err(_) => {
                self.missing.lock().unwrap().insert(wanted);
                Ok(otherwise)
            }
        }
    }

    /// Adds a package and those that it needs. What was added before a fault stays, as in Java.
    fn load(&self, context: &Context, id: &str) -> std::result::Result<Arc<Package>, String> {
        let times = RefCell::new(HashMap::new());
        let find = |name: &str| {
            let start = Instant::now();
            let package = self.packages.load(name)?;
            times.borrow_mut().insert(package.info.vid(), start.elapsed());
            Ok(package)
        };
        let before = context.packages().count();
        let result = context.grow(|c| c.load_guide(id, &find));
        let new = context.packages().skip(before).map(|p| {
            let vid = p.vid();
            LoadedPackage { count: context.count_of(&vid), time: times.borrow().get(&vid).copied().unwrap_or_default(), vid }
        });
        self.loaded.lock().unwrap().extend(new);
        result.and_then(|()| self.packages.load(id))
    }

    fn read(&self, url: &str, accept: Option<&str>) -> Result<Fetched> {
        let fetched = self.access.get(url, accept).map_err(|e| Failure::Thrown(e.class(), e.text))?;
        match fetched.response.status {
            300.. => Err(Failure::Thrown("java.io.IOException", super::access::status_text(&fetched.response))),
            _ => Ok(fetched),
        }
    }
}

/// The core package for the URL of a definition in one version of FHIR, and its URL in all of them.
fn of_version(url: &str) -> Option<(&'static str, String)> {
    let rest = url.strip_prefix("http://hl7.org/fhir/")?;
    let (version, rest) = rest.split_once('/')?;
    // Java does not know R4B by this form of URL.
    let known = ["1.0", "1.4", "3.0", "4.0", "5.0", "6.0"].contains(&version);
    let core = version::core_package(version).filter(|_| known)?;
    Some((core, format!("http://hl7.org/fhir/{rest}")))
}

/// The server and the resource's type and id, if the URL looks like one of a resource on a FHIR server.
fn on_server<'u>(context: &Context, url: &'u str) -> Option<(&'u str, &'u str, &'u str)> {
    // Java's `split` leaves out what is empty at the end, but what it takes for the server does not.
    let parts: Vec<&str> = crate::budget::collect(url.trim_end_matches('/').split('/'));
    let [.., name, id] = parts[..] else { return None };
    let valid = (1..=64).contains(&id.len()) && id.chars().all(|c| c.is_ascii_alphanumeric() || "-.".contains(c));
    let known = || context.is_resource_name(name);
    let root = url.rsplit_once('/')?.0.rsplit_once('/')?.0;
    (valid && parts.len() > 3 && known()).then_some((root, name, id))
}

/// Reads a definition from the server that its URL names, if it looks like that of a resource on one.
pub fn fetch_definition(access: &Access, context: &Context, url: &str) -> Result<Node> {
    let url = url.split('|').next().unwrap_or(url);
    let (root, name, id) = on_server(context, url).ok_or_else(|| unknown(url))?;
    read_resource(access, context, &access.secure(root), name, id).map_err(Failure::Exception)
}

impl Locator for Online {
    fn locate(&self, context: &Context, url: &str) {
        let is_new = {
            let mut located = self.located.lock().unwrap();
            let is_new = located.get(&url.to_string()).is_none();
            located.insert(url.to_string(), ());
            is_new
        };
        if is_new {
            // Java ignores the answer and any exception. What counts is what was loaded.
            let _ = self.resolves_elsewhere(context, url, "");
        }
    }
}

impl Fetcher for Online {
    fn fetch(&self, context: &Context, url: &str) -> Result<Option<Arc<Tree>>> {
        if context.fetch_any(url).is_some() || !is_absolute_url(url) {
            return fetch_loaded(context, url);
        }
        let fetched = self.read(url, Some("application/json")).or_else(|_| self.read(url, Some("application/fhir+xml")))?;
        let is_xml = fetched.response.header("Content-Type").is_some_and(|t| t.contains("xml"));
        let content = &fetched.response.body;
        // What cannot be read is an exception, and not a message about the content.
        let unread = |text: String| Failure::Thrown("org.hl7.fhir.exceptions.FHIRFormatError", text);
        let tree = if is_xml {
            let (tree, messages) = parse_xml::parse(context, content, parse_xml::Options { unchecked: true, ..Default::default() })?;
            if let Some(m) = messages.iter().find(|m| m.severity == Severity::Fatal) {
                // Java does not count lines if it does not validate.
                return Err(unread(format!("{} at line 0 col 0", m.text)));
            }
            tree
        } else {
            let text = crate::utf8::decode(content);
            json::parse_lenient(&text, 0).map_err(|e| Failure::Thrown("java.io.IOException", e))?;
            parse_json::parse(context, &text, parse_json::Options { unchecked: true, ..Default::default() }).map_err(unread)?.0
        };
        Ok(tree.map(Arc::new))
    }

    fn resolves(&self, context: &Context, url: &str, type_name: &str) -> Result<bool> {
        let key = (type_name.to_string(), url.to_string());
        if let Some(known) = self.resolved.lock().unwrap().get(&key) {
            // JAVA-BUG(canonical-kept-as-unknown): the first answer is kept, also a no, although the definition can have
            // come from the terminology server since. Right would be to look again if definitions were added.
            return Ok(known);
        }
        let result = match resolves_locally(context, url) {
            Some(known) => known,
            // Java writes down the exception, and takes it as a no.
            None => self.resolves_elsewhere(context, url, type_name).unwrap_or(false),
        };
        if !is_refused() {
            self.resolved.lock().unwrap().insert(key, result);
        }
        Ok(result)
    }

    fn fetches_canonicals(&self, _url: &str) -> bool {
        true
    }

    fn fetch_canonical(&self, context: &Context, url: &str) -> Result<Option<Resource>> {
        if let Some((_, found)) = context.fetch_any(url) {
            return Ok(Some(found));
        }
        let node = fetch_definition(&self.access, context, url)?;
        Ok(Some(Resource { node: Arc::new(node), package: None }))
    }

    fn canonical_versions(&self, context: &Context, url: &str) -> Vec<String> {
        canonical_versions(context, url)
    }

    fn additional_resources(&self) -> Option<BTreeSet<String>> {
        additional_resources(&self.access).map(|l| l.into_iter().collect())
    }

    fn fetch_raw(&self, url: &str) -> Result<Vec<u8>> {
        self.read(url, None).map(|f| f.response.body)
    }
}

/// What Java still knows with `-disable-default-resource-fetcher`: the engine itself is asked then, and has only what is
/// loaded, and the web for the few that ask for an address.
pub struct OnlyLoaded(pub Arc<Online>);

impl Fetcher for OnlyLoaded {
    fn fetch(&self, context: &Context, url: &str) -> Result<Option<Arc<Tree>>> {
        fetch_loaded(context, url)
    }

    fn resolves(&self, context: &Context, url: &str, _type_name: &str) -> Result<bool> {
        Ok(resolves_locally(context, url).unwrap_or(false))
    }

    fn fetch_canonical(&self, context: &Context, url: &str) -> Result<Option<Resource>> {
        Ok(context.fetch_any(url).map(|(_, found)| found))
    }

    fn canonical_versions(&self, context: &Context, url: &str) -> Vec<String> {
        canonical_versions(context, url)
    }

    fn fetch_raw(&self, url: &str) -> Result<Vec<u8>> {
        self.0.fetch_raw(url)
    }
}

/// Access with a stored copy of the list of trusted issuers of health cards.
pub struct StoredIssuers<W: Web>(pub PathBuf, pub W);

impl<W: Web> Web for StoredIssuers<W> {
    fn get(&self, url: &str, accept: &str) -> web::Result<web::Response> {
        match std::fs::read(&self.0) {
            Ok(content) if url.ends_with("/vci-directory/main/vci-issuers.json") => {
                Ok(web::Response { content_type: Some("text/plain".into()), content })
            }
            _ => self.1.get(url, accept),
        }
    }

    fn post(&self, url: &str, body: &[u8], content_type: &str, accept: &str) -> web::Result<web::Response> {
        self.1.post(url, body, content_type, accept)
    }
}

/// The web as formats need it: keys, and the content of health links.
pub struct Internet(pub Access);

impl Internet {
    fn send(&self, method: Method, url: &str, headers: &[(&str, &str)], body: &[u8]) -> web::Result<web::Response> {
        let headers: Vec<_> = headers.iter().map(|(n, v)| (n.to_string(), v.to_string())).collect();
        let fetched = self.0.send(method, url, &headers, body, &Manner::default()).map_err(|e| match e.kind {
            Kind::UnknownHost => web::Failure::UnknownHost(e.text),
            _ => web::Failure::Failed(e.text),
        })?;
        let content_type = fetched.response.header("Content-Type").map(str::to_string);
        let content = fetched.content().map_err(|e| web::Failure::Failed(e.text))?;
        Ok(web::Response { content_type, content })
    }
}

impl Web for Internet {
    fn get(&self, url: &str, accept: &str) -> web::Result<web::Response> {
        self.send(Method::Get, url, &[("Accept", accept)], &[])
    }

    fn post(&self, url: &str, body: &[u8], content_type: &str, accept: &str) -> web::Result<web::Response> {
        self.send(Method::Post, url, &[("Content-Type", content_type), ("Accept", accept)], body)
    }
}

/// The packages that Java's command line loads before those that the user asks for, after the core package.
pub fn standard_packages(fhir_version: &str) -> Vec<&'static str> {
    match version::maj_min(fhir_version).as_deref() {
        Some("3.0") => vec!["hl7.terminology.r3#6.2.0", "hl7.fhir.uv.extensions.r3#5.2.0"],
        Some("4.0" | "4.1" | "4.3") => vec!["hl7.terminology.r4#6.2.0", "hl7.fhir.uv.extensions.r4#5.2.0"],
        Some(v) if v >= "5" => vec!["hl7.terminology.r5#6.2.0", "hl7.fhir.uv.extensions.r5#5.2.0"],
        _ => Vec::new(),
    }
}

/// Packages of which Java's command line then loads the latest version, with those that they depend on.
pub fn latest_packages(fhir_version: &str) -> Vec<&'static str> {
    let is_r5 = version::maj_min(fhir_version).as_deref() == Some("5.0");
    // JAVA-BUG(extensions-of-r5-in-an-r4-run): this guide is the one for R5. Right would be the one for the version of
    // FHIR.
    if is_r5 { vec!["hl7.terminology"] } else { vec!["hl7.terminology", "hl7.fhir.uv.extensions"] }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_definitions_of_one_version() {
        let (core, url) = of_version("http://hl7.org/fhir/3.0/StructureDefinition/Patient").unwrap();
        assert_eq!((core, url.as_str()), ("hl7.fhir.r3.core#3.0.2", "http://hl7.org/fhir/StructureDefinition/Patient"));
        assert!(of_version("http://hl7.org/fhir/us/core/StructureDefinition/x").is_none());
    }
}
