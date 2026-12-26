//! One terminology server: Java's `TerminologyClientContext` and its clients for R4 and R5.

use crate::characters::JavaText;
use super::downgrade::to_release;
use super::memory::{Key, Memory};
use super::text;
use crate::budget;
use crate::context::{Context, WITH_URL};
use crate::convert::{to_current, Release};
use crate::json::{self, Kind, Node};
use crate::online::access::{Access, Log, Manner};
use crate::online::http::{Error, Method, Response};
use crate::online::url::{encode, join};
use crate::compose::compose_dense;
use crate::terminology::content::{self, Digest};
use crate::terminology::java;
use crate::terminology::server::{Capabilities, ServerError, NO_VALUE_SET};
use crate::tree;
use crate::validator::typed;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// A server must pass at least this version of the tests, and accept code systems as parameters.
const MIN_TEST_VERSION: &str = "1.6.0";
/// Requests with a longer URL are sent as `POST`.
const MAX_URL: usize = 2000;

const NORMAL: Duration = Duration::from_secs(3);
const LONG: Duration = Duration::from_secs(60);
const EXPAND: Duration = Duration::from_secs(120);
/// Searches in R5 use the default of a class that knows nothing of the others.
const FEED_R5: Duration = Duration::from_secs(5);

/// How to reach servers.
#[derive(Clone)]
pub struct Manners {
    pub access: Access,
    pub log: Option<Arc<dyn Log>>,
    /// The version of FHIR that is spoken: R3, R4 or R5.
    pub release: Release,
    /// Whether to leave value sets and code systems with the server, and refer to them afterwards.
    pub use_server_cache: bool,
    pub allow_non_conformant: bool,
    /// Answers that were given before, by whatever they depend on. So nobody can tell whether a server was asked or not.
    pub memory: Option<Arc<Memory>>,
}

/// What a server keeps for us while one content is validated. What it does not have because an answer was known already goes
/// along with the next request, so that it is as if every question had been asked.
#[derive(Default)]
struct Kept {
    is_begun: bool,
    /// The server's name for what it keeps for us, if it does.
    id: Option<String>,
    /// What it has, by `url|version`.
    resources: HashMap<String, Held>,
    /// It has to forget all before the next request.
    is_over: bool,
    /// A request with definitions had no answer that can be used, so what it has of `resources` is not known. Other files
    /// are not to see what it says now.
    is_in_doubt: bool,
}

struct Held {
    content: Digest,
    /// The addresses in it.
    names: HashSet<String>,
    /// If it was not sent yet.
    unsent: Option<Node>,
}

pub struct Connection {
    pub address: String,
    pub capabilities: Arc<Capabilities>,
    pub test_version: Option<String>,
    manners: Manners,
    /// Whether it can keep what it is sent, and is to.
    can_keep: bool,
    kept: Mutex<Kept>,
    /// One request at a time: a later one may refer to what an earlier one sends.
    turn: Mutex<()>,
}

/// Why a request has no result.
#[derive(Debug, Clone)]
struct Fault {
    message: String,
    /// The status of the response, if there was one.
    status: Option<u16>,
    outcome: Option<Node>,
    /// What went wrong if there was none.
    network: Option<Error>,
}

impl Fault {
    fn new(message: impl Into<String>) -> Fault {
        Fault { message: message.into(), status: None, outcome: None, network: None }
    }

    fn with_status(status: u16, message: impl Into<String>, outcome: Option<Node>) -> Fault {
        Fault { status: Some(status), outcome, ..Fault::new(message) }
    }

    /// How Java shows the exception if it is the cause of another.
    fn described(&self, release: Release) -> String {
        let package = match release {
            Release::R3 => "dstu3.support",
            r => version_of(r).2,
        };
        match &self.network {
            Some(e) => e.described(),
            None => format!("org.hl7.fhir.{package}.utils.client.EFhirClientException: {}", self.message),
        }
    }

    /// Whether the server no longer has what it kept for us.
    fn is_cache_gone(&self) -> bool {
        let codings = |i: &Node| i.get("details").map_or(Vec::new(), |d| d.list("coding").to_vec());
        let issues = self.outcome.iter().flat_map(|o| o.list("issue"));
        issues.flat_map(codings).any(|c| {
            c.str_at("system") == Some("http://hl7.org/fhir/tools/CodeSystem/tx-issue-type")
                && c.str_at("code") == Some("cache-id-unknown")
        })
    }
}

impl From<Fault> for ServerError {
    fn from(f: Fault) -> ServerError {
        // Java gives an exception without a response the status 0.
        let status = f.status.or(f.network.is_some().then_some(0));
        ServerError::Failed { message: f.message, status, outcome: f.outcome }
    }
}

/// The short and full version, and how HL7's servers name it.
pub fn version_of(release: Release) -> (&'static str, &'static str, &'static str) {
    match release {
        Release::R3 => ("3.0", "3.0.2", "r3"),
        Release::R4 => ("4.0", "4.0.1", "r4"),
        _ => ("5.0", "5.0.0", "r5"),
    }
}

type Answer<T> = Result<T, Fault>;

/// Text that stands for an answer that is not a resource.
fn outcome_of(text: &str) -> Node {
    let details = tree::with(&[("text", tree::string(text))]);
    let issue = [("severity", tree::string("error")), ("code", tree::string("exception")), ("details", details)];
    tree::with(&[
        ("resourceType", tree::string("OperationOutcome")),
        ("issue", tree::array(vec![tree::with(&issue)])),
    ])
}

/// Gson reads the answers for R3, leniently: it knows more escapes than Java's own parser, for example. The error is what it says about
/// a text that is not a JSON object, such as a page.
fn read_by_gson(text: &str) -> Result<Node, String> {
    let answer = json::gson::parse(text.strip_prefix('\u{FEFF}').unwrap_or(text))?;
    match matches!(answer.kind, json::Kind::Object(_)) {
        true => Ok(answer),
        false => Err(format!("Not a JSON Object: {}", json::Gson(&answer))),
    }
}

/// Whether the same question would get this answer again. One that cannot be read may have been cut off.
fn is_for_others(answer: &Answer<Option<Node>>) -> bool {
    answer.as_ref().map_or_else(|f| f.outcome.is_some() && !f.is_cache_gone() && !ServerError::from(f.clone()).is_passing(), |_| true)
}

fn has_error(outcome: &Node) -> bool {
    outcome.list("issue").iter().any(|i| matches!(i.str_at("severity"), Some("error" | "fatal")))
}

/// Java's `ResourceUtilities.getErrorDescription`, which is not the same for each version.
fn description(outcome: &Node, release: Release) -> String {
    if let Some(div) = outcome.get("text").and_then(|t| t.str_at("div")) {
        return text::of_narrative(div);
    }
    let details = |i: &Node| {
        let details = i.get("details");
        let codings = details.map_or(&[][..], |d| d.list("coding"));
        let of = |name: &str| codings.iter().find_map(|c| c.str_at(name)).map(str::to_string);
        details.and_then(|d| d.str_at("text")).map(str::to_string).or_else(|| of("display")).or_else(|| of("code"))
    };
    let line = |i: &Node| {
        let severity = match i.str_at("severity")? {
            "error" => "Error",
            "fatal" => "Fatal",
            "warning" => "Warning",
            "information" => "Information",
            _ => return None,
        };
        let diagnostics = || i.str_at("diagnostics").filter(|_| release == Release::R4).map(str::to_string);
        let has_text = i.get("details").is_some_and(|d| d.str_at("text").is_some());
        let text = if has_text { details(i) } else { diagnostics().or_else(|| details(i)) };
        Some(format!("{severity}: {}", text.unwrap_or_else(|| "(no details supplied)".into())))
    };
    let lines = outcome.list("issue").iter().filter_map(line);
    match release {
        Release::R4 => lines.collect::<Vec<_>>().join("\r\n"),
        _ => lines.map(|l| l + "\r\n").collect(),
    }
}

fn is_xml(media_type: &str) -> bool {
    matches!(media_type, "application/xml" | "application/fhir+xml" | "text/xml")
}

/// The namespace of the first element, also if what follows is not well-formed. `None` if there is no such element.
fn root_namespace(xml: &str) -> Option<String> {
    let mut rest = xml;
    let tag = loop {
        rest = &rest[rest.find('<')? + 1..];
        rest = match rest {
            r if r.starts_with("!--") => &r[r.find("-->")?..],
            r if r.starts_with(['?', '!']) => &r[r.find('>')?..],
            r => break &r[..r.find('>')?],
        };
    };
    let name = tag.split([' ', '\t', '\r', '\n', '/']).next()?;
    let declared = name.split_once(':').map_or("xmlns".to_string(), |(prefix, _)| format!("xmlns:{prefix}"));
    let value = tag.split_ascii_whitespace().find_map(|a| a.strip_prefix(&*declared)?.strip_prefix('='));
    let quoted = value.and_then(|v| v.split(['"', '\'']).nth(1));
    Some(quoted.unwrap_or_default().to_string())
}

/// Why Java's parsers for R4 and later cannot read a definition of an earlier version: a type had only one
/// profile then.
fn misread(resource: &Node) -> Option<&'static str> {
    if resource.str_at("resourceType") != Some("StructureDefinition") {
        return None;
    }
    let lists = ["snapshot", "differential"].iter().filter_map(|l| resource.get(l));
    let mut types = lists.flat_map(|l| l.list("element")).flat_map(|e| e.list("type"));
    let is_single = types.any(|t| t.get("profile").is_some_and(|p| p.as_str().is_some()));
    // Java's text: JsonParserBase, with the class.
    is_single.then_some("property profile is a class com.google.gson.JsonPrimitive looking for an Array")
}

/// The name a resource has in the server's store.
/// The addresses that something names, without their versions.
fn names_in(n: &Node, names: &mut HashSet<String>) {
    match &n.kind {
        Kind::Object(o) => o.props.iter().for_each(|p| names_in(&p.value, names)),
        Kind::Array(a) => a.items.iter().for_each(|i| names_in(i, names)),
        Kind::String(s) if s.contains(':') => {
            names.insert(s.split('|').next().unwrap_or(s).to_string());
        }
        _ => {}
    }
}

impl Held {
    fn new(resource: &Node, is_sent: bool) -> Held {
        let mut names = HashSet::new();
        names_in(resource, &mut names);
        Held { content: content::of_node(resource), names, unsent: (!is_sent).then(|| resource.clone()) }
    }
}

impl Kept {
    fn forget(&mut self) {
        let is_unsent = self.resources.values().all(|h| h.unsent.is_some());
        self.is_over |= !is_unsent || self.is_in_doubt;
        self.is_in_doubt = false;
        self.resources.clear();
    }

    fn make_room(&mut self, parameters: &Node) {
        let mut resources = parameters.list("parameter").iter().filter_map(|p| p.get("resource"));
        let differs = |r: &Node| stored_name(r).and_then(|n| self.resources.get(&n)).is_some_and(|k| k.content != content::of_node(r));
        if resources.any(differs) {
            self.forget();
        }
    }
}

fn stored_name(resource: &Node) -> Option<String> {
    let url = resource.str_at("url")?;
    Some(resource.str_at("version").map_or(url.to_string(), |v| format!("{url}|{v}")))
}

/// Brings a `TerminologyCapabilities` into the form in which Java saves it, which is that of R6 without
/// what changes all the time.
fn saved_capabilities(mut n: Node, release: Release) -> Node {
    if n.str_at("resourceType") == Some("Parameters") {
        // R3 has no resource for this.
        let named = |name: &str, property: &str| {
            let all = n.list("parameter").iter().filter(|p| p.str_at("name") == Some(name));
            let texts = all.filter_map(|p| tree::choice(p, "value")?.text());
            tree::array(texts.map(|t| tree::with(&[(property, tree::string(t))])).collect())
        };
        return tree::with(&[
            ("resourceType", tree::string("TerminologyCapabilities")),
            ("codeSystem", named("system", "uri")),
            ("expansion", tree::with(&[("parameter", named("expansion.parameter", "name"))])),
        ]);
    }
    const CONTENT: &str =
        "http://hl7.org/fhir/5.0/StructureDefinition/extension-TerminologyCapabilities.codeSystem.content";
    for name in ["date", "version", "implementation"] {
        tree::remove_element(&mut n, name);
    }
    // Java's conversion from R5 loses this element.
    if let Some(closure) = tree::remove(&mut n, "closure").filter(|_| release == Release::R4) {
        let mut ext = tree::object();
        tree::set_text(&mut ext, "url", "http://hl7.org/fhir/4.0/StructureDefinition/extension-TerminologyCapabilities.closure");
        if let Some(v) = closure.get("translation") {
            tree::add_extension(&mut ext, tree::make_extension("translation", ("valueBoolean", v.clone())));
        }
        if tree::has(&ext, "extension") {
            tree::add_extension(&mut n, ext);
        }
    }
    if n.get("codeSystem").is_some() {
        for s in tree::list_mut(&mut n, "codeSystem") {
            if let Some(code) = tree::extension_text(s, CONTENT).map(str::to_string) {
                tree::remove_extensions(s, |u| u == CONTENT);
                tree::set_text(s, "content", &code);
            }
            if s.get("version").is_some() {
                tree::list_mut(s, "version").iter_mut().for_each(|v| tree::rename(v, "code", "value"));
            }
        }
    }
    n
}

/// Capabilities that were read before, for the server at an address and its software's version.
pub trait KnownCapabilities {
    fn capabilities(&self, address: &str) -> Option<Node>;
    fn keep_capabilities(&self, address: &str, capabilities: &Node);
}

/// Those of this run. A server can have several connections, and Java only asks for these once.
#[derive(Default)]
pub struct Seen(Mutex<HashMap<String, Node>>);

impl KnownCapabilities for Seen {
    fn capabilities(&self, address: &str) -> Option<Node> {
        self.0.lock().unwrap().get(address).cloned()
    }

    fn keep_capabilities(&self, address: &str, capabilities: &Node) {
        self.0.lock().unwrap().insert(address.to_string(), capabilities.clone());
    }
}

impl Connection {
    /// For reading single resources from a server that need not be one for terminology.
    pub fn unopened(address: &str, manners: &Manners) -> Connection {
        Connection {
            address: address.to_string(),
            capabilities: Arc::default(),
            test_version: None,
            manners: manners.clone(),
            can_keep: false,
            kept: Mutex::default(),
            turn: Mutex::default(),
        }
    }

    /// Connects to a server, and tests whether it may be used.
    pub fn open(address: &str, manners: &Manners, known: &dyn KnownCapabilities) -> Result<Connection, ServerError> {
        let mut c = Connection::unopened(address, manners);
        let statement = c.metadata("", "conformance statement", "capability statement")?;
        c.check_features(&statement)?;
        let version = |n: &Node| n.get("software").and_then(|s| s.str_at("version")).map(str::to_string);
        let saved = known.capabilities(address).filter(|s| {
            // Without a version, the saved ones are taken to be right.
            version(s).is_none() || version(s) == version(&statement)
        });
        let capabilities = match saved {
            Some(s) => s,
            None => {
                let what = "terminology capabilities";
                let n = saved_capabilities(c.metadata("?mode=terminology", what, what)?, manners.release);
                known.keep_capabilities(address, &n);
                n
            }
        };
        c.capabilities = Arc::new(Capabilities::read(&capabilities));
        let operations = statement.list("rest").iter().flat_map(|r| r.list("operation"));
        let keeps = { operations }.any(|o| o.str_at("name") == Some("cache-control"));
        c.can_keep = manners.use_server_cache && keeps;
        Ok(c)
    }

    /// The same server for others, who share nothing with this one that it keeps.
    pub fn again(&self) -> Connection {
        Connection {
            address: self.address.clone(),
            capabilities: self.capabilities.clone(),
            test_version: self.test_version.clone(),
            manners: self.manners.clone(),
            can_keep: self.can_keep,
            kept: Mutex::default(),
            turn: Mutex::default(),
        }
    }

    fn metadata(&self, query: &str, what_r5: &str, what_r4: &str) -> Answer<Node> {
        let url = join(&[&self.address, "metadata"]) + query;
        // The client for R5 tries again, meaning to ask for another format but asking for the same.
        let attempts = if self.manners.release == Release::R5 { 2 } else { 1 };
        let mut last = None;
        for _ in 0..attempts {
            match self.call(Method::Get, &url, None, NORMAL).and_then(|r| r.ok_or_else(|| self.no_resource())) {
                Ok(n) => return Ok(n),
                Err(e) => last = Some(e),
            }
        }
        let message = match (self.manners.release, last) {
            (Release::R4, Some(e)) => format!("Error fetching the server's {what_r4}: {}", e.message),
            _ => format!("Error fetching the server's {what_r5}"),
        };
        Err(Fault::new(message))
    }

    fn no_resource(&self) -> Fault {
        Fault::new(format!("No resource from {}", self.address))
    }

    /// The same where Java converts the answer from the version of the server.
    fn nothing_to_convert(&self) -> Fault {
        match self.manners.release {
            Release::R6 => self.no_resource(),
            _ => Fault::new("ConversionFactory received null input. Conversion advisor set to failFastOnNullInput."),
        }
    }

    fn check_features(&mut self, statement: &Node) -> Answer<()> {
        let mut accepts_systems = false;
        const FEATURE: &str = "http://hl7.org/fhir/uv/application-feature/StructureDefinition/feature";
        for e in statement.list("extension").iter().filter(|e| e.str_at("url") == Some(FEATURE)) {
            let part = |name: &str| tree::extension_text(e, name);
            match part("definition") {
                Some("http://hl7.org/fhir/uv/tx-tests/FeatureDefinition/test-version") => {
                    self.test_version = part("value").map(str::to_string);
                }
                Some("http://hl7.org/fhir/uv/tx-ecosystem/FeatureDefinition/CodeSystemAsParameter") => {
                    accepts_systems = part("value") == Some("true");
                }
                _ => {}
            }
        }
        if self.manners.allow_non_conformant {
            return Ok(());
        }
        let problem = match &self.test_version {
            None => " with this software (it does not pass the required tests)".to_string(),
            // Only the major and minor version count.
            Some(v) if !java::is_this_or_later(MIN_TEST_VERSION, v) => {
                format!(" with this software as it is too old (test version = {v})")
            }
            Some(_) if !accepts_systems => " as it does not accept code systems in the tx-resource parameter".into(),
            Some(_) => return Ok(()),
        };
        let advice = "If you wish to use this server, add the parameter -authorise-non-conformant-tx-servers to the command line parameters";
        let text = format!("The terminology server {} is not approved for use{problem}.\r\n{advice}", self.address);
        Err(Fault::new(text))
    }

    /// Asks the server to keep resources for us. If it does not want to, everything is sent every time.
    fn start_cache(&self) -> Option<String> {
        let url = join(&[&self.address, "$cache-control?mode=start"]);
        let body = tree::with(&[("name", tree::string("sealed")), ("valueBoolean", tree::boolean(false))]);
        let body = tree::with(&[
            ("resourceType", tree::string("Parameters")),
            ("parameter", tree::array(vec![body])),
        ]);
        let answer = self.call(Method::Post, &url, Some(&body), LONG).ok()??;
        let id = answer.list("parameter").iter().find(|p| p.str_at("name") == Some("cache-id"))?;
        tree::choice(id, "value")?.text().filter(|t| !t.is_empty()).map(str::to_string)
    }

    /// Tells the server that we are done.
    pub fn close(&self) {
        let id = self.kept.lock().unwrap().id.clone();
        if id.is_some() {
            let url = join(&[&self.address, "$cache-control?mode=end"]);
            let body = tree::with(&[("resourceType", tree::string("Parameters"))]);
            let _ = self.call(Method::Post, &url, Some(&body), LONG);
        }
        *self.kept.lock().unwrap() = Kept::default();
    }

    /// Makes a request that may refer to what the server keeps. If the server has lost that, the request
    /// is made once more with everything in it.
    fn with_cache<T>(&self, request: impl Fn(&Self) -> Answer<T>) -> Result<T, ServerError> {
        // Others wait for their turn.
        budget::apart(|| self.in_turn(request))
    }

    fn in_turn<T>(&self, request: impl Fn(&Self) -> Answer<T>) -> Result<T, ServerError> {
        let _turn = self.can_keep.then(|| self.turn.lock().unwrap());
        let result = match request(self) {
            Err(e) if e.is_cache_gone() && self.kept.lock().unwrap().id.is_some() => {
                *self.kept.lock().unwrap() = Kept::default();
                request(self)
            }
            other => other,
        };
        Ok(result?)
    }

    pub fn keeps_resources(&self) -> bool {
        let kept = self.kept.lock().unwrap();
        self.can_keep && (!kept.is_begun || kept.id.is_some())
    }

    pub fn has_kept(&self, resource: &Node) -> bool {
        let kept = self.kept.lock().unwrap();
        let known = || kept.resources.get(&stored_name(resource)?);
        known().is_some_and(|k| k.content == content::of_node(resource))
    }

    /// Whether an answer may depend on a request that failed before, in the same file.
    pub fn is_in_doubt(&self) -> bool {
        self.kept.lock().unwrap().is_in_doubt
    }

    /// Has the server forget what it keeps for us, before the next request.
    pub fn forget(&self) {
        self.kept.lock().unwrap().forget();
    }

    /// Before a request that is really made: the server is ready to keep something, and has forgotten what it is to forget.
    fn begin(&self) {
        let (is_begun, is_over) = {
            let kept = self.kept.lock().unwrap();
            (kept.is_begun, kept.is_over)
        };
        if !self.can_keep || is_begun && !is_over {
            return;
        }
        let resources = std::mem::take(&mut self.kept.lock().unwrap().resources);
        self.close();
        let id = self.start_cache();
        let resources = if id.is_some() { resources } else { HashMap::new() };
        *self.kept.lock().unwrap() = Kept { is_begun: true, id, resources, ..Kept::default() };
    }

    /// Asks something that the server answers by what is in the parameters and what it keeps. `value_set` is the one that it is
    /// about. `ask` gets the parameters without what the server has, which are returned as well.
    fn ask(&self, what: &str, parameters: &Node, value_set: Option<&str>, expand: bool, ask: impl Fn(&Node) -> Answer<Response>) -> Answer<(Node, Answer<Option<Node>>)> {
        // The server finds a resource by its URL and version. If one is to be sent that differs from an earlier one with the
        // same, it forgets that first, as it would use either for the other.
        self.kept.lock().unwrap().make_room(parameters);
        // In doubt, a remembered answer is one that this file would not get alone.
        let memory = self.manners.memory.as_ref().filter(|_| self.manners.use_server_cache && !self.is_in_doubt());
        let memory = memory.map(|m| (m, self.key(what, parameters, value_set)));
        if let Some(known) = memory.as_ref().and_then(|(m, key)| m.get(key)) {
            let sent = self.abbreviate(parameters, value_set, expand, false);
            return Ok((sent, self.read(known)));
        }
        self.begin();
        let was_in_doubt = self.is_in_doubt();
        let unsent: Vec<Node> = self.kept.lock().unwrap().resources.values().filter_map(|h| h.unsent.clone()).collect();
        let sent = self.abbreviate(parameters, value_set, expand, true);
        let mut whole = sent.clone();
        let along = |r| tree::with(&[("name", tree::string("tx-resource")), ("resource", r)]);
        tree::list_mut(&mut whole, "parameter").extend(unsent.into_iter().map(along));
        // Until there is an answer, each way out of here leaves this in doubt.
        let has_definitions = |p: &Node| p.list("parameter").iter().any(|p| p.get("resource").is_some());
        self.kept.lock().unwrap().is_in_doubt |= self.keeps_resources() && has_definitions(&whole);
        let response = ask(&whole)?;
        let answer = self.read(response.clone());
        if answer.is_ok() {
            let mut kept = self.kept.lock().unwrap();
            kept.is_in_doubt = was_in_doubt;
            kept.resources.values_mut().for_each(|h| h.unsent = None);
        }
        // Each file that asks with a definition has to see for itself that the server does not take it, to be in doubt as well.
        let is_refused = answer.is_err() && (has_definitions(parameters) || has_definitions(&whole));
        if let Some((m, key)) = memory.filter(|_| !is_refused && is_for_others(&answer)) {
            m.keep(key, &response);
        }
        Ok((sent, answer))
    }

    /// What an answer depends on: the question, and those definitions at the server that it leads to.
    fn key(&self, what: &str, parameters: &Node, value_set: Option<&str>) -> Key {
        let kept = self.kept.lock().unwrap();
        let mut names = HashSet::new();
        names_in(parameters, &mut names);
        // They are in the question already, and the same.
        let own: HashSet<String> = parameters.list("parameter").iter().filter_map(|p| stored_name(p.get("resource")?)).collect();
        let mut all: BTreeMap<&str, &Held> = BTreeMap::new();
        let mut open: Vec<&HashSet<String>> = vec![&names];
        while let Some(names) = open.pop() {
            for (name, held) in &kept.resources {
                let is_named = names.contains(name.split('|').next().unwrap_or(name));
                if is_named && !own.contains(name) && all.insert(name, held).is_none() {
                    open.push(&held.names);
                }
            }
        }
        let parts = all.iter().map(|(n, h)| (n.to_string(), content::to_hex(&h.content))).collect::<Vec<_>>();
        Memory::key(&format!("{} {what}", self.address), value_set.unwrap_or_default(), &parts, &content::of_node(parameters))
    }

    /// Leaves out resources that the server has. `value_set` is the one that the request is about.
    fn abbreviate(&self, parameters: &Node, value_set: Option<&str>, expand: bool, is_sent: bool) -> Node {
        if !self.keeps_resources() {
            return parameters.clone();
        }
        let mut kept = self.kept.lock().unwrap();
        let mut out = parameters.clone();
        let list = std::mem::take(tree::list_mut(&mut out, "parameter"));
        let mut result: Vec<Node> = Vec::new();
        let by_url = |name: &str| {
            let (url, version) = name.split_once('|').map_or((name, None), |(u, v)| (u, Some(v)));
            let parameter = |name: &str, kind: &str, v: &str| {
                tree::with(&[("name", tree::string(name)), (kind, tree::string(v))])
            };
            let mut all = vec![parameter("url", "valueUri", url)];
            all.extend(version.map(|v| parameter("valueSetVersion", "valueString", v)));
            all
        };
        for p in list {
            let name = p.get("resource").and_then(stored_name);
            let held = || Held::new(p.get("resource").expect("it has a name"), is_sent);
            match (p.str_at("name"), name) {
                (Some("valueSet"), Some(n)) if kept.resources.contains_key(&n) => result.extend(by_url(&n)),
                (Some("valueSet"), Some(n)) => {
                    // Java notes one that is expanded only after the server has accepted it.
                    if !expand {
                        kept.resources.insert(n, held());
                    }
                    result.push(p);
                }
                (Some("tx-resource"), Some(n)) => {
                    if !kept.resources.contains_key(&n) {
                        // JAVA-BUG(refused-definition-counts-as-sent): whether the server takes it is not known yet.
                        kept.resources.insert(n, held());
                        result.push(p);
                    }
                }
                (Some("url"), _) if !expand && value_set.is_some_and(|v| kept.resources.contains_key(v)) => {
                    result.extend(by_url(value_set.unwrap_or_default()));
                }
                _ => result.push(p),
            }
        }
        *tree::list_mut(&mut out, "parameter") = result;
        out
    }

    /// An operation on a type, such as `ValueSet/$validate-code`.
    pub fn operate(&self, operation: &str, parameters: &Node, value_set: Option<&str>) -> Result<Node, ServerError> {
        self.with_cache(|c| {
            // Java puts simple parameters into the URL, and leaves the question mark if there are none.
            let simple = |p: &Node| tree::choice(p, "value").filter(|v| v.is_primitive())?.text().map(str::to_string);
            let pair = |p: &Node| Some(format!("{}={}&", encode(p.str_at("name")?), encode(&simple(p)?)));
            let query = |sent: &Node| sent.list("parameter").iter().map(pair).collect::<Option<String>>();
            let name = operation.rsplit('$').next().unwrap_or(operation);
            let answer = c.ask(operation, parameters, value_set, false, |sent| {
                let (query, url) = (query(sent), join(&[&c.address, operation]) + "?");
                let short = query.clone().map(|q| url.clone() + &q).filter(|u| u.len() <= MAX_URL);
                let answer = match &short {
                    Some(u) => c.request(Method::Get, u, None, LONG),
                    None => c.request(Method::Post, &url, Some(sent), LONG),
                };
                answer.map_err(|e| c.explain(e, name, query.as_deref().unwrap_or("")))
            });
            let (sent, answer) = answer?;
            let answer = answer.map_err(|e| c.explain(e, name, query(&sent).as_deref().unwrap_or("")))?;
            Ok(match answer {
                Some(n) if n.str_at("resourceType") == Some("Parameters") => n,
                other => {
                    let mut p = tree::with(&[("name", tree::string("return"))]);
                    if let Some(r) = other {
                        tree::set(&mut p, "resource", r);
                    }
                    tree::with(&[("resourceType", tree::string("Parameters")), ("parameter", tree::array(vec![p]))])
                }
            })
        })
    }

    /// The message that Java's clients make of a request that got no answer.
    fn explain(&self, f: Fault, operation: &str, query: &str) -> Fault {
        if self.manners.release == Release::R4 || f.status.is_some() {
            return f;
        }
        let text = f.network.as_ref().map_or(&f.message, |e| &e.text);
        let version = &version_of(self.manners.release).2[1..];
        let message = format!("Error performing tx{version} operation '{operation}: {text}' (parameters = \"{query}\")");
        Fault { message, ..f }
    }

    pub fn lookup(&self, parameters: &Node) -> Result<Node, ServerError> {
        self.with_cache(|c| {
            let url = join(&[&c.address, "CodeSystem/$lookup"]);
            let (_, answer) = c.ask("lookup", parameters, None, false, |sent| c.request(Method::Post, &url, Some(sent), NORMAL))?;
            answer?.ok_or_else(|| c.nothing_to_convert())
        })
    }

    /// Whether this is a server for a version, for which Java has a client of its own.
    pub fn speaks(&self, release: Release) -> bool {
        self.manners.release == release
    }

    pub fn expand(&self, parameters: &Node) -> Result<Node, ServerError> {
        self.with_cache(|c| {
            let is_whole = |p: &Node| p.str_at("name") == Some("valueSet");
            let url = join(&[&c.address, "ValueSet/$expand"]);
            let (sent, answer) = c.ask("expand", parameters, None, true, |sent| {
                if c.manners.release == Release::R3 && !sent.list("parameter").iter().any(is_whole) {
                    // JAVA-BUG(value-set-on-an-stu3-server): as in `terminology/service.rs`: the client for STU3 converts
                    // a value set that is not there.
                    return Err(Fault::new(NO_VALUE_SET));
                }
                c.request(Method::Post, &url, Some(sent), EXPAND).map_err(|f| match &f.network {
                    // Here Java keeps the text of the exception alone.
                    Some(e) if c.manners.release == Release::R4 => Fault { message: e.text.clone(), ..f },
                    _ => f,
                })
            })?;
            let sent = sent.list("parameter").iter().find(|p| p.str_at("name") == Some("valueSet"));
            if let Some((name, r)) = sent.and_then(|p| Some((stored_name(p.get("resource")?)?, p.get("resource")?))) {
                if c.keeps_resources() {
                    c.kept.lock().unwrap().resources.insert(name, Held::new(r, false));
                }
            }
            let answer = answer?.ok_or_else(|| c.nothing_to_convert())?;
            match answer.str_at("resourceType") {
                Some("ValueSet") => Ok(answer),
                _ => Err(c.not_a(&answer, "ValueSet")),
            }
        })
    }

    /// The resources that a search finds.
    pub fn search(&self, resource_type: &str, criteria: &str) -> Result<Vec<Node>, ServerError> {
        self.with_cache(|c| {
            let url = join(&[&c.address, &format!("{resource_type}{criteria}")]);
            let r4 = c.manners.release == Release::R4;
            let accept = if r4 { c.media_type() } else { "application/fhir+json".into() };
            let headers = [("Accept".to_string(), accept)];
            let response = c.send(Method::Get, &url, &headers, &[], if r4 { LONG } else { FEED_R5 })?;
            let bundle = c.read(response)?.ok_or_else(|| c.no_resource())?;
            let kind = bundle.str_at("resourceType").unwrap_or("null");
            if kind != "Bundle" {
                // Java's text: FhirRequestBuilder, in two parts.
                let text = format!("Error parsing response message from {}: Found an {kind} looking for a Bundle", c.address);
                return Err(Fault::new(text));
            }
            let resources = bundle.list("entry").iter().filter_map(|e| e.get("resource"));
            Ok(resources.map(|r| c.to_current(r.clone())).collect())
        })
    }

    pub fn get(&self, resource_type: &str, id: &str) -> Result<Node, ServerError> {
        self.with_cache(|c| {
            let url = join(&[&c.address, resource_type, id]);
            let answer = c.call(Method::Get, &url, None, NORMAL);
            let answer = answer.map_err(|f| Fault::new(f.described(c.manners.release)))?;
            answer.ok_or_else(|| Fault::new(format!("Unable to fetch resource {url}")))
        })
    }

    /// Reads a definition from a server that need not be one for terminology. The error is the text of the exception.
    pub fn definition(&self, context: &Context, resource_type: &str, id: &str) -> Result<Node, String> {
        let url = join(&[&self.address, resource_type, id]);
        let thrown = |f: Fault| f.described(self.manners.release);
        let unread = |e: String| thrown(Fault::new(format!("Error parsing response message from {}: {e}", self.address)));
        let response = self.request(Method::Get, &url, None, NORMAL).map_err(thrown)?;
        let is_xml = response.header("Content-Type").is_some_and(|t| is_xml(t.split(';').next().unwrap_or(t)));
        let text = response.text();
        let node = match is_xml && response.is_success() {
            true => {
                // The clients read no further than the first element if it is of something else.
                if let Some(other) = root_namespace(&text).filter(|n| n != "http://hl7.org/fhir") {
                    let fault = format!("This does not appear to be a FHIR resource (wrong namespace '{other}') (@ /)");
                    return Err(unread(fault));
                }
                self.to_current(typed::read_definition(context, &text, true).map_err(unread)?)
            }
            false => {
                let node = self.read(response).map_err(thrown)?.ok_or_else(|| format!("Unable to fetch resource {url}"))?;
                if node.str_at("resourceType") == Some("StructureDefinition") {
                    typed::read_definition(context, &text, false).map_err(unread)?;
                }
                node
            }
        };
        let kind = node.str_at("resourceType").unwrap_or_default();
        if !context.is_resource_name(kind) {
            let mark = if self.manners.release == Release::R5 { '/' } else { '.' };
            return Err(unread(format!("Unknown{mark}Unrecognised resource type '{kind}' (in property 'resourceType')")));
        }
        if !WITH_URL.contains(&kind) {
            return Err(format!("Unable to convert resource {url} to R5 canonical resource (internal representation)"));
        }
        Ok(node)
    }

    fn media_type(&self) -> String {
        format!("application/fhir+json; fhirVersion={}", version_of(self.manners.release).0)
    }

    /// Sends a request with the headers of Java's client. Nothing is returned if the server has said
    /// something without a problem in it.
    fn call(&self, method: Method, url: &str, body: Option<&Node>, timeout: Duration) -> Answer<Option<Node>> {
        self.read(self.request(method, url, body, timeout)?)
    }

    fn request(&self, method: Method, url: &str, body: Option<&Node>, timeout: Duration) -> Answer<Response> {
        let mut headers = vec![("Accept".to_string(), self.media_type())];
        if body.is_some() {
            headers.push(("Content-Type".into(), format!("{};charset=UTF-8", self.media_type())));
        }
        if let Some(id) = &self.kept.lock().unwrap().id {
            headers.push(("X-Cache-Id".into(), id.clone()));
        }
        let body = body.map(|b| compose_dense(&to_release(b.clone(), self.manners.release), "Parameters"));
        let body = body.unwrap_or_default();
        self.send(method, url, &headers, body.as_bytes(), timeout)
    }

    fn send(
        &self,
        method: Method,
        url: &str,
        headers: &[(String, String)],
        body: &[u8],
        timeout: Duration,
    ) -> Answer<Response> {
        let memory = self.manners.memory.as_ref().filter(|_| !self.manners.use_server_cache);
        let memory = memory.map(|m| (m, Memory::key(method.name(), url, headers, body)));
        if let Some(known) = memory.as_ref().and_then(|(m, key)| m.get(key)) {
            return Ok(known);
        }
        // What a server can do is asked for others as well, and with a short timeout.
        let is_shared = matches!(method, Method::Get) && timeout <= NORMAL;
        let most = budget::patience().filter(|_| !is_shared);
        let m = Manner { timeout, most, retries: 0, log: self.manners.log.as_deref() };
        let begun = Instant::now();
        let sent = self.manners.access.send(method, url, headers, body, &m);
        if sent.is_err() {
            budget::has_lost(begun.elapsed());
        }
        budget::after_waiting();
        if let (Some((m, key)), Ok(f)) = (memory, &sent) {
            if is_for_others(&self.read(f.response.clone())) {
                m.keep(key, &f.response);
            }
        }
        sent.map(|f| f.response).map_err(|e| Fault { network: Some(e.clone()), ..Fault::new(e.described()) })
    }

    fn to_current(&self, node: Node) -> Node {
        let version = version_of(self.manners.release).1;
        // Only an unknown version is an error.
        to_current(node.clone(), version).unwrap_or(node)
    }

    /// What Java throws when it takes an answer for another resource than it is.
    fn not_a(&self, answer: &Node, wanted: &str) -> Fault {
        let package = version_of(self.manners.release).2;
        let [this, wanted] = [answer.str_at("resourceType").unwrap_or("Resource"), wanted].map(|n| format!("org.hl7.fhir.{package}.model.{n}"));
        Fault::new(crate::message::cast_error(&this, &wanted))
    }

    /// Reads a response as Java's `FhirRequestBuilder` does.
    fn read(&self, response: Response) -> Answer<Option<Node>> {
        let (status, body) = (response.status, response.text());
        let kind = response.header("Content-Type").map(|t| t.split(';').next().unwrap_or(t).to_string());
        let parsed = |text: &str| {
            json::parse_object(text).map_err(|e| {
                if self.manners.release == Release::R5 && text.is_blank() {
                    // Java's client for R5 has another JSON parser, which does not mind.
                    let (this, wanted) = ("com.google.gson.JsonNull", "com.google.gson.JsonObject");
                    let what = crate::message::cast_error(this, wanted);
                    return Fault::with_status(status, format!("Error parsing response message from {}: {what}", self.address), None);
                }
                Fault::with_status(status, format!("Error reading Http Response from {}:{}", self.address, json::as_older_parser(e, text)), None)
            })
        };
        // Java's client for R3 takes everything for JSON, whatever the server calls it.
        let is_r3 = self.manners.release == Release::R3;
        // The second says whether Java makes an outcome of a text.
        let (resource, is_text) = match kind.as_deref() {
            _ if is_r3 => match read_by_gson(&body) {
                Ok(answer) => (answer, false),
                Err(e) => return Err(Fault::with_status(status, format!("Error parsing response message from {}: {e}", self.address), None)),
            },
            None if response.is_success() => (parsed(&body)?, false),
            Some("application/json" | "application/fhir+json") => (parsed(&body)?, false),
            Some(k) if is_xml(k) => {
                // We always ask for JSON.
                // Own text: JSON is what is asked for, so XML is not read here.
                let text = format!("Error parsing response message from {}: the answer is in XML", self.address);
                return Err(Fault::with_status(status, text, None));
            }
            Some("text/html") => (outcome_of(&text::of_page(&body)), true),
            _ => (outcome_of(&body), true),
        };
        if resource.str_at("resourceType").is_none_or(str::is_empty) {
            let what = "Unable to find resource type - maybe not a FHIR resource?";
            let text = format!("Error parsing response message from {}: {what}", self.address);
            return Err(Fault::with_status(status, text, None));
        }
        if resource.str_at("resourceType") == Some("OperationOutcome") {
            if has_error(&resource) {
                let what = match resource.list("issue")[0].get("details").and_then(|d| d.str_at("text")) {
                    // The outcome that Java makes from a text has it as its narrative as well.
                    Some(t) if is_text => text::plain(t),
                    _ => description(&resource, self.manners.release),
                };
                // Java's client for R3 does not say which server it was.
                let who = if is_r3 { "server" } else { &self.address };
                return Err(Fault::with_status(status, format!("Error from {who}: {what}"), Some(resource)));
            }
            return match response.is_success() {
                true => Ok(None),
                false => Err(Fault::with_status(status, format!("Server returned error code {status}"), None)),
            };
        }
        if !response.is_success() {
            // Java takes whatever comes with an error for an outcome, which fails with this text.
            return Err(self.not_a(&resource, "OperationOutcome"));
        }
        if let Some(e) = misread(&resource).filter(|_| self.manners.release >= Release::R4) {
            return Err(Fault::with_status(status, format!("Error reading Http Response from {}:{e}", self.address), None));
        }
        Ok(Some(self.to_current(resource)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn says_what_gson_says_of_a_page() {
        let at = |text: &str| {
            let said = read_by_gson(text).unwrap_err();
            said.split_once(" JSON at ").map_or(said.clone(), |(_, r)| r.split(" path").next().unwrap().to_string())
        };
        // Both as recorded from Java.
        assert_eq!(at("\r\n\r\n<!DOCTYPE html>\r\n<html>"), "line 3 column 12");
        assert_eq!(at("<!doctype html><html>"), "line 1 column 12");
        assert_eq!(at("Unauthorized"), "Not a JSON Object: \"Unauthorized\"");
        assert_eq!(at(" "), "Not a JSON Object: null");
    }

    #[test]
    fn reads_escapes_for_r3_that_the_other_parser_refuses() {
        let answer = r#"{"resourceType": "Parameters", "id": "a\fb"}"#;
        assert_eq!(read_by_gson(answer).unwrap().str_at("id"), Some("a\u{c}b"));
        assert!(json::parse_object(answer).is_err());
    }

    #[test]
    fn finds_the_namespace_of_a_resource() {
        let found = |xml: &str| root_namespace(xml);
        assert_eq!(found("<?xml version='1.0'?><!-- <a> --><Patient xmlns=\"http://hl7.org/fhir\"><id").as_deref(), Some("http://hl7.org/fhir"));
        assert_eq!(found("<f:Patient xmlns='x' xmlns:f='http://hl7.org/fhir'/>").as_deref(), Some("http://hl7.org/fhir"));
        assert_eq!(found("<StructureDefinition><url").as_deref(), Some(""));
        assert_eq!(found("no such page"), None);
    }

    #[test]
    fn refuses_definitions_of_earlier_versions() {
        let read = |profile: &str| {
            let elements = format!(r#"{{"element": [{{"type": [{{"profile": {profile}}}]}}]}}"#);
            misread(&json::parse(&format!(r#"{{"resourceType": "StructureDefinition", "snapshot": {elements}}}"#)).unwrap())
        };
        assert!(read(r#""http://a""#).is_some() && read(r#"["http://a"]"#).is_none());
    }
}
