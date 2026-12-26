//! Terminology servers: the questions put to them, and how a run without one, or a replay of
//! recorded answers, stands in for them.

use crate::json::{self, Node};
use crate::terminology::cache::{read_answers, Answer, Answers, Token};
use crate::terminology::java::split;
use crate::terminology::model::ValueSet;
use crate::terminology::result::ErrorClass;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Operation {
    ValidateCodeInCodeSystem,
    ValidateCodeInValueSet,
    BatchValidateInCodeSystem,
    BatchValidateInValueSet,
    Expand,
    Subsumes,
    Lookup,
}

/// What decides which server is asked.
#[derive(Debug, Default)]
pub struct Route<'a> {
    /// Code systems involved, some as `url|version`.
    pub systems: &'a [String],
    pub value_set: Option<&'a ValueSet>,
    /// Address of the server that the value set was found on.
    pub source: Option<String>,
    pub expand: bool,
    /// The language of the request, if the answer depends on it, as for `Accept-Language`.
    pub language: Option<&'a str>,
}

/// A question for a server.
#[derive(Debug)]
pub struct Request<'a> {
    /// The address of the server, from [`Server::choose`].
    pub server: &'a str,
    pub operation: Operation,
    /// `Parameters`, with everything the server needs to know that it may not have.
    pub parameters: &'a Node,
    /// `url|version` of the value set that the question is about.
    pub value_set: Option<String>,
    /// Code systems involved.
    pub systems: &'a [String],
    /// The cache entry that would hold the answer.
    pub token: Option<&'a Token>,
}

/// An answer: `Parameters`, or a `ValueSet` for an expansion.
#[derive(Debug)]
pub struct Reply {
    pub address: String,
    pub body: Node,
}

#[derive(Debug, Clone)]
pub enum ServerError {
    /// The server refused or failed. `status` is that of its HTTP response, or 0 if there was none,
    /// and `outcome` its `OperationOutcome`.
    Failed { message: String, status: Option<u16>, outcome: Option<Node> },
    /// A replay has no answer to this question. Java's run asked a different one, so this shows a
    /// difference from Java and is never an answer about the content.
    NotRecorded(String),
}

impl ServerError {
    pub fn message(&self) -> &str {
        match self {
            ServerError::Failed { message, .. } | ServerError::NotRecorded(message) => message,
        }
    }

    /// Whether it says nothing about the question, only that there was no answer at that time.
    pub fn is_passing(&self) -> bool {
        let ServerError::Failed { status, outcome, .. } = self else { return false };
        let codes = ["transient", "lock-error", "timeout", "throttled"];
        let says_so = |i: &Node| i.str_at("code").is_some_and(|c| codes.contains(&c));
        matches!(status, Some(0 | 408 | 425 | 429 | 500..)) || outcome.as_ref().is_some_and(|o| o.list("issue").iter().any(says_so))
    }
}

/// What a server says about a code system it supports.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Declaration {
    pub versions: Vec<String>,
    pub content: Option<String>,
}

/// A resource found on a server, and the server's address.
pub type Found = Option<(String, Arc<Node>)>;

/// The same, where a server may have a value set that is defined by its URL although nobody here can say what is in
/// it. Java fails on those with a null pointer.
pub type Lookup = Option<(String, Option<Arc<Node>>)>;

/// Java's client for STU3 cannot ask for the expansion of a value set by its URL alone.
pub const NO_VALUE_SET: &str =
    "ConversionFactory received null input. Conversion advisor set to failFastOnNullInput.";

pub trait Server: Send + Sync {
    /// Whether there is a server at all.
    fn is_available(&self) -> bool {
        true
    }

    /// Whether there is a connection to a server, even if it is not to be used. What failed locally is
    /// then not the final answer, as it is with no connection.
    fn is_connected(&self) -> bool {
        self.is_available()
    }

    /// Advances on every observation of missing evidence, including duplicate gaps.
    /// A result depending on such an observation cannot be reused independently.
    fn gap_epoch(&self) -> usize {
        0
    }

    /// Whether answers are kept for when the same question is asked again.
    fn keeps_answers(&self) -> bool {
        true
    }

    /// Whether answers are kept for later runs, whose definitions may be others.
    fn keeps_for_later(&self) -> bool {
        false
    }

    /// Address of the main server.
    fn address(&self) -> &str;

    /// The declaration of a code system, given as `url` or `url|version`, by any of the servers in use.
    fn declaration(&self, system: &str) -> Option<Declaration>;

    /// The same by one server.
    fn declaration_by(&self, _server: &str, system: &str) -> Option<Declaration> {
        self.declaration(system)
    }

    /// Whether what is sent to a server is kept there, so that it can be named by its URL afterwards.
    fn keeps_resources(&self, _server: &str) -> bool {
        false
    }

    /// Whether a server gets everything in the form of a version of FHIR before the newest.
    fn is_older(&self, _server: &str) -> bool {
        false
    }

    /// Before the next file: what a server could not be asked is asked again, and servers forget the definitions that they
    /// were sent, also those of the context: with them they can answer another question in another way.
    fn begin_next(&self) {}

    /// Whether a server keeps this value set from an earlier request.
    fn has_kept(&self, _server: &str, _value_set: &Node) -> bool {
        false
    }

    /// The version of the terminology tests that a server passes. The one that recorded answers came from
    /// was current.
    fn test_version(&self, _server: &str) -> Option<String> {
        Some("1.9.0".into())
    }

    /// The address of the server to ask. An error is the text of a Java exception.
    fn choose(&self, _route: &Route) -> Result<String, String> {
        Ok(self.address().to_string())
    }

    /// The same if one server can answer for all the code systems by itself.
    fn choose_single(&self, _route: &Route) -> Option<String> {
        Some(self.address().to_string())
    }

    /// The server that has a value set. An error says why there is none.
    fn choose_for(&self, _value_set: &str) -> Result<String, (String, ErrorClass)> {
        Ok(self.address().to_string())
    }

    /// Whether the registry of servers knows one that has this resource.
    fn is_known_to_registry(&self, _canonical: &str) -> bool {
        false
    }

    /// An answer that was stored before.
    fn stored(&self, _token: &Token) -> Option<Answer> {
        None
    }

    /// Keeps a server's answer for later runs.
    fn keep(&self, _token: &Token, _answer: &Answer) {}

    fn ask(&self, request: &Request) -> Result<Reply, ServerError>;

    /// None means the offline provider recorded insufficient evidence. Never
    /// manufacture a negative Parameters result or a transport exception.
    fn ask_validation(&self, request: &Request) -> Result<Option<Reply>, ServerError> {
        self.ask(request).map(Some)
    }

    /// Looks for a value set or code system by `url` or `url|version`.
    fn find(&self, resource_type: &str, canonical: &str) -> Result<Lookup, ServerError>;
}

/// `-tx n/a`: running without terminology services.
pub struct NoServer;

impl Server for NoServer {
    fn is_available(&self) -> bool {
        false
    }

    fn address(&self) -> &str {
        ""
    }

    fn declaration(&self, _system: &str) -> Option<Declaration> {
        None
    }

    fn ask(&self, _request: &Request) -> Result<Reply, ServerError> {
        let message = "no terminology server".to_string();
        Err(ServerError::Failed { message, status: None, outcome: None })
    }

    fn find(&self, _resource_type: &str, _canonical: &str) -> Result<Lookup, ServerError> {
        Ok(None)
    }
}

/// A server that Java has connected to, but has then been told not to use (`setNoTerminologyServer`).
/// Unlike with [`NoServer`], codes that cannot be checked locally are reported as such.
pub struct Disused;

impl Server for Disused {
    fn is_available(&self) -> bool {
        false
    }

    fn is_connected(&self) -> bool {
        true
    }

    fn keeps_answers(&self) -> bool {
        false
    }

    fn address(&self) -> &str {
        ""
    }

    fn declaration(&self, _system: &str) -> Option<Declaration> {
        None
    }

    fn ask(&self, request: &Request) -> Result<Reply, ServerError> {
        NoServer.ask(request)
    }

    fn find(&self, _resource_type: &str, _canonical: &str) -> Result<Lookup, ServerError> {
        Ok(None)
    }
}

/// The code systems of a `TerminologyCapabilities`. One can have several entries, such as one for each version.
#[derive(Debug, Default)]
pub struct Capabilities(HashMap<String, Vec<Declaration>>);

impl Capabilities {
    pub fn read(n: &Node) -> Capabilities {
        let text = |n: &Node, name: &str| n.str_at(name).map(str::to_string);
        // The version is `value` in what Java saves, `code` in FHIR.
        let version = |v: &Node| text(v, "value").or_else(|| text(v, "code"));
        let mut systems: HashMap<String, Vec<Declaration>> = HashMap::new();
        for s in n.list("codeSystem") {
            let Some(uri) = text(s, "uri") else { continue };
            let versions = s.list("version").iter().filter_map(version).collect();
            systems.entry(uri).or_default().push(Declaration { versions, content: text(s, "content") });
        }
        Capabilities(systems)
    }

    pub fn declaration(&self, system: &str) -> Option<&Declaration> {
        if let Some(entries) = self.0.get(system) {
            return entries.first();
        }
        let (url, version) = system.split_once('|')?;
        // A SNOMED CT edition matches every version of it.
        let edition = system.starts_with("http://snomed.info/sct");
        let matches = |v: &String| v == version || (edition && v.starts_with(version));
        self.0.get(url)?.iter().find(|d| d.versions.iter().any(matches))
    }
}

/// Answers from a recorded terminology cache folder, as Java's own test run reads it.
pub struct Replay {
    address: String,
    answers: Answers,
    capabilities: Capabilities,
    found: HashMap<(&'static str, String), Found>,
    /// Systems another server gave answers about. Its capabilities are not recorded.
    elsewhere: HashSet<String>,
    /// Resolutions of the server registry, from `system-map.json`.
    registry: HashSet<String>,
}

impl Replay {
    /// `names` are the files of the folder, and `read` gives their content.
    pub fn new(mut names: Vec<String>, read: impl Fn(&str) -> Result<String, String>) -> Result<Replay, String> {
        let parse = |name: &str| json::parse(&read(name)?).map_err(|e| format!("{name}: {e}"));
        names.sort();

        let servers = read("servers.ini").unwrap_or_default();
        let servers = servers.lines().filter_map(|l| l.split_once('='));
        let servers: Vec<(&str, &str)> = servers.map(|(id, a)| (id.trim(), a.trim())).collect();
        // Own text: about a file of recorded answers.
        let (id, address) = *servers.first().ok_or("servers.ini names no server")?;
        let capabilities = parse(&format!(".terminologyCapabilities.{id}.cache"))?;

        let mut answers = Answers::new();
        for name in &names {
            if let Some(system) = name.strip_suffix(".cache").filter(|n| !n.starts_with('.')) {
                read_answers(system, &read(name)?, &mut answers)?;
            }
        }
        let mut found = HashMap::new();
        for (file, resource_type) in
            [("vs-externals.json", "ValueSet"), ("cs-externals.json", "CodeSystem")]
        {
            if !names.iter().any(|n| n == file) {
                continue;
            }
            let externals = parse(file)?;
            for p in externals.as_object().map_or(&[][..], |o| &o.props) {
                let entry = match (p.value.str_at("server"), p.value.str_at("filename")) {
                    (Some(server), Some(f)) => Some((server.to_string(), Arc::new(parse(f)?))),
                    _ => None,
                };
                found.insert((resource_type, p.name.clone()), entry);
            }
        }
        let mut registry = HashSet::new();
        if names.iter().any(|n| n == "system-map.json") {
            for s in parse("system-map.json")?.list("systems") {
                registry.extend(s.str_at("system").map(str::to_string));
            }
        }
        let mut elsewhere = HashSet::new();
        for a in answers.values() {
            let Answer::Validation(v) = a else { continue };
            let other = v.server.as_deref().is_some_and(|s| s != address);
            if let Some(system) = v.system.as_ref().filter(|_| other && v.is_ok()) {
                elsewhere.insert(system.clone());
            }
        }
        Ok(Replay {
            address: address.to_string(),
            answers,
            capabilities: Capabilities::read(&capabilities),
            found,
            elsewhere,
            registry,
        })
    }

    pub fn len(&self) -> usize {
        self.answers.len()
    }

    pub fn is_empty(&self) -> bool {
        self.answers.is_empty()
    }

    pub fn tokens(&self) -> impl Iterator<Item = &Token> {
        self.answers.keys()
    }
}

impl Server for Replay {
    fn address(&self) -> &str {
        &self.address
    }

    fn declaration(&self, system: &str) -> Option<Declaration> {
        if let Some(d) = self.capabilities.declaration(system) {
            return Some(d.clone());
        }
        let url = split(system, '|').first().copied().unwrap_or_default();
        self.elsewhere.contains(url).then(Declaration::default)
    }

    fn is_known_to_registry(&self, canonical: &str) -> bool {
        self.registry.contains(canonical)
    }

    fn stored(&self, token: &Token) -> Option<Answer> {
        self.answers.get(&token.as_java()).cloned()
    }

    fn ask(&self, request: &Request) -> Result<Reply, ServerError> {
        let what = match request.token {
            Some(t) => format!("{}: {}", t.name, t.request),
            None => format!("{:?} for {}", request.operation, request.systems.join(", ")),
        };
        Err(ServerError::NotRecorded(what))
    }

    fn find(&self, resource_type: &str, canonical: &str) -> Result<Lookup, ServerError> {
        let kind = if resource_type == "ValueSet" { "ValueSet" } else { "CodeSystem" };
        // Java records every search that found something, and those that found nothing, but not
        // those that failed, which it takes to have found nothing. So nothing was found for a search
        // that is not recorded.
        let found = self.found.get(&(kind, canonical.to_string())).cloned().flatten();
        Ok(found.map(|(server, node)| (server, Some(node))))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_declared_versions() {
        let source = r#"{"codeSystem":[{"uri":"http://snomed.info/sct","version":[{"value":
            "http://snomed.info/sct/900/version/2024"}]},{"uri":"u","version":[{"value":"1.0"}]},
            {"uri":"u","version":[{"code":"2.0"}]}]}"#;
        let c = Capabilities::read(&json::parse(source).unwrap());
        assert!(c.declaration("u").is_some() && c.declaration("u|1.0").is_some());
        assert!(c.declaration("u|2.0").is_some_and(|d| d.versions == ["2.0"]));
        assert!(c.declaration("u|1").is_none() && c.declaration("x").is_none());
        assert!(c.declaration("http://snomed.info/sct|http://snomed.info/sct/900").is_some());
    }
}
