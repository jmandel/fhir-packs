//! The operations of Java's server: what each accepts, and what it answers. Where one needs something that this
//! validator does not have, it says so and never answers with a part.

use super::docs;
use super::http::{Body, Request, Response, Service, Stop};
use super::query;
use crate::engine::{Chosen, Engine, MOST_OF_SYSTEM};
use crate::options::ServerOptions;
use fhir_validator::budget::{self, Budget, Spent};
use fhir_validator::compose::{compose, compose_dense, known_content, xml};
use fhir_validator::context::Context;
use fhir_validator::element::Format;
use fhir_validator::json::{self, Kind, Node};
use fhir_validator::library::{Place, Wanted, NO_ROOM};
use fhir_validator::message::Severity;
use fhir_validator::operation_outcome as outcome;
use fhir_validator::tree::{remove, string, with};
use fhir_validator::validator::requests::PathFailure;
use fhir_validator::validator::settings::Settings;
use fhir_validator::validator::text::is_absolute_url;
use fhir_validator::validator::Validator;
use std::collections::{BTreeSet, HashSet};
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Mutex;

const JSON: &str = "application/fhir+json";
const XML: &str = "application/fhir+xml";
const MAX_URL: usize = 4096;
const MAX_EXPRESSION: usize = 10_000;
const MAX_TYPE: usize = 1024;
/// How many names a header lists at most.
const MAX_LISTED: usize = 40;

pub struct Api {
    engine: Engine,
    options: ServerOptions,
    stop: &'static Stop,
    /// Changes to what all requests see are made one after the other.
    changing: Mutex<()>,
    count: AtomicUsize,
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Operation {
    ValidateResource,
    FhirPath,
    FhirPathCheck,
    Matchetype,
    Snapshot,
    Canonical,
    LoadIg,
    Stop,
    OpenApi,
    Docs,
    /// Something that this validator cannot do, and what is missing for it.
    Missing(&'static str),
}

/// By the beginning of the path, as Java's HTTP server looks for them. The longest that fits counts.
const OPERATIONS: [(&str, Operation); 18] = [
    ("/validateResource", Operation::ValidateResource),
    ("/fhirpath/check", Operation::FhirPathCheck),
    ("/fhirpath", Operation::FhirPath),
    ("/matchetype", Operation::Matchetype),
    ("/snapshot", Operation::Snapshot),
    ("/canonical", Operation::Canonical),
    ("/loadIG", Operation::LoadIg),
    ("/stop", Operation::Stop),
    ("/openapi.json", Operation::OpenApi),
    ("/docs", Operation::Docs),
    ("/redoc", Operation::Docs),
    ("/version", Operation::Missing("converting resources between versions of FHIR")),
    ("/convert", Operation::Missing("converting resources between JSON and XML")),
    ("/narrative", Operation::Missing("generating narrative")),
    ("/transform", Operation::Missing("running StructureMaps")),
    ("/compile", Operation::Missing("compiling StructureMaps")),
    ("/testdata", Operation::Missing("generating test data")),
    ("/txTest", Operation::Missing("the tests of the terminology ecosystem")),
];

/// The answer to a request that cannot be done, and why.
struct Refusal(u16, Node);

type Answer = Result<Response, Refusal>;

/// Java says these with `exception` as the kind of issue, unless it knows better.
fn refused(status: u16, text: impl AsRef<str>) -> Refusal {
    refused_as(status, "exception", text)
}

fn refused_as(status: u16, code: &str, text: impl AsRef<str>) -> Refusal {
    Refusal(status, outcome::of_text(Severity::Error, code, text.as_ref()))
}

/// The answer to a request that was ended.
fn too_much(spent: Spent) -> Refusal {
    match spent {
        Spent::Time(time) => refused_as(503, "timeout", format!(
            "This request was ended after {} seconds, the most that this server gives a request (-max-request-time)",
            time.as_secs(),
        )),
        Spent::Looks(_) => refused_as(413, "too-costly", "This request was ended for a test"),
        Spent::Memory { taken, limit } => refused_as(413, "too-costly", format!(
            "This request needs too much memory: it had taken {} MB when the server reached its limit of {} MB. That is {MOST_OF_SYSTEM} % of what the machine or the container has, or more with a larger -memory",
            taken >> 20, limit >> 20,
        )),
    }
}

fn missing(what: &str) -> Refusal {
    refused_as(501, "not-supported", format!("This validator does not support {what}"))
}

fn is_xml(header: Option<&str>) -> bool {
    header.is_some_and(|h| h.to_lowercase().contains("xml"))
}

/// The format of the body, as its `Content-Type` says. Java takes everything but XML for JSON.
fn format_of(r: &Request) -> Format {
    if is_xml(r.header("Content-Type")) { Format::Xml } else { Format::Json }
}

/// Writes a resource in the format that the client accepts.
fn resource(r: &Request, status: u16, node: &Node) -> Response {
    match is_xml(r.header("Accept")) {
        true => Response::new(status, XML, xml::compose(node, false)),
        false => Response::new(status, JSON, compose_dense(node, "")),
    }
}

/// The path without escapes, as far as it matters for finding the operation.
fn plain_path(path: &str) -> String {
    query::value(Some(&format!("p={}", path.replace('+', "%2B").replace('&', "%26"))), "p").unwrap_or_default()
}

fn operation(path: &str) -> Option<Operation> {
    let path = plain_path(path);
    let found = OPERATIONS.iter().filter(|(p, _)| path.starts_with(p));
    found.max_by_key(|(p, _)| p.len()).map(|(_, o)| *o)
}

/// Whether a caller on the network may name this: a package or a URL, and never a file of this machine.
fn is_remote(name: &str) -> bool {
    let lower = name.to_lowercase();
    if lower.starts_with("http://") || lower.starts_with("https://") {
        return true;
    }
    let is_archive = [".tgz", ".zip", ".pack"].iter().any(|e| lower.ends_with(e));
    !is_archive && fhir_validator::context::check_reference(name).is_ok() && !Path::new(name).exists()
}

/// Names for a header, which may not have any characters in it.
fn listed(names: &[String]) -> String {
    let escape = |n: &String| -> String {
        n.bytes().map(|b| if b.is_ascii_graphic() && b != b',' { (b as char).to_string() } else { format!("%{b:02X}") }).collect()
    };
    let mut all: Vec<String> = names.iter().take(MAX_LISTED).map(escape).collect();
    if names.len() > MAX_LISTED {
        all.push(format!("and-{}-more", names.len() - MAX_LISTED));
    }
    all.join(", ")
}

/// Guides that were loaded while a request was answered, because its content named what they define. What they depend
/// on is not among them.
fn found_on_the_way(before: &Context, after: &Context) -> Vec<String> {
    let id = |vid: &str| vid.split('#').next().unwrap_or(vid).to_string();
    let known: HashSet<String> = before.packages().map(|p| p.vid()).collect();
    let new: Vec<_> = after.packages().filter(|p| !known.contains(&p.vid())).collect();
    let needed: HashSet<String> = new.iter().flat_map(|p| p.dependencies.iter().map(|d| id(d))).collect();
    new.iter().filter(|p| !needed.contains(&p.id)).map(|p| p.vid()).collect()
}

/// Says what an answer was made with, also if it is that something failed. The body has to stay Java's. `used` is the
/// context as the request has left it.
fn describe(r: &Request, chosen: &Chosen, used: Option<&Context>, answer: Answer) -> Answer {
    let mut response = answer.unwrap_or_else(|Refusal(status, node)| resource(r, status, &node));
    let choice = &chosen.world.choice;
    response.headers.push(("X-Validator-FHIR-Version", choice.fhir.clone()));
    let mut guides = choice.guides.clone();
    guides.extend(used.into_iter().flat_map(|c| found_on_the_way(&chosen.world.context, c)));
    response.headers.push(("X-Validator-Packages", listed(&guides)));
    if let Some(digest) = &chosen.digest {
        response.headers.push(("X-Validator-Not-Found", listed(&chosen.missing)));
        response.headers.push(("X-Validator-Lock", format!("sha256:{digest}")));
    }
    Ok(response)
}

impl Service for Api {
    fn quick(&self, r: &Request) -> Option<Response> {
        let not_allowed = || Some(Response::new(405, "text/plain", "Method not allowed"));
        if r.path == "*" {
            return Some(Response::new(404, "text/html", "<h1>404 Not Found</h1>No context found for request"));
        }
        let Some(operation) = operation(&r.path) else { return Some(Response::new(404, "text/plain", "Not found")) };
        let is = |methods: &[&str]| methods.contains(&r.method.as_str());
        match operation {
            Operation::OpenApi => {
                Some(Response::new(200, "application/json", docs::openapi()).with("Access-Control-Allow-Origin", "*"))
            }
            Operation::Docs => Some(Response::new(200, "text/html; charset=utf-8", docs::page())),
            Operation::Canonical if !is(&["GET"]) => not_allowed(),
            Operation::FhirPathCheck if !is(&["GET", "POST"]) => not_allowed(),
            Operation::Canonical | Operation::FhirPathCheck => None,
            // Java answers these to any method.
            Operation::Missing(what) if is(&["POST"]) || ["/compile", "/txTest"].iter().any(|p| plain_path(&r.path).starts_with(p)) => {
                let Refusal(status, node) = missing(what);
                Some(resource(r, status, &node))
            }
            _ if !is(&["POST"]) => not_allowed(),
            Operation::Stop => {
                self.stop.ask();
                Some(resource(r, 200, &outcome::of_text(Severity::Information, "informational", "Stopping")))
            }
            _ => None,
        }
    }

    fn work(&self, r: &Request) -> Response {
        // It is dropped last, after everything that was made for this request.
        let Ok(place) = self.engine.enter(r.body.len(), r.is_gone.clone()) else { return self.refuse(503, NO_ROOM, r) };
        let answer = budget::within(self.budget(), || self.answer(r, &place)).unwrap_or_else(|spent| Err(too_much(spent)));
        if place.was_refused() {
            return self.refuse(503, NO_ROOM, r);
        }
        answer.unwrap_or_else(|Refusal(status, node)| resource(r, status, &node))
    }

    fn refuse(&self, status: u16, reason: &str, r: &Request) -> Response {
        match status {
            // As Java's HTTP server does by itself.
            400 => Response::new(400, "text/html", format!("<h1>400 Bad Request</h1>{reason}")),
            _ => {
                let code = match status {
                    413 | 431 => "too-long",
                    503 => "throttled",
                    417 | 501 | 505 => "not-supported",
                    _ => "exception",
                };
                let response = resource(r, status, &outcome::of_text(Severity::Error, code, reason));
                if status == 503 { response.with("Retry-After", "1") } else { response }
            }
        }
    }

    fn finish(&self, response: &mut Response) {
        response.headers.push(("X-Validator-Version", concat!("fhir-validator/", env!("CARGO_PKG_VERSION")).into()));
        if let Some(nonce) = &self.options.nonce {
            response.headers.push(("X-Validator-Nonce", nonce.clone()));
        }
    }
}

impl Api {
    pub fn new(engine: Engine, options: ServerOptions, stop: &'static Stop) -> Api {
        Api { engine, options, stop, changing: Mutex::default(), count: AtomicUsize::new(0) }
    }

    fn budget(&self) -> Budget {
        #[cfg(test)]
        if let Some(looks) = tests::LOOKS.get() {
            return Budget { looks: Some(looks), time: self.options.most_time, ..self.engine.budget() };
        }
        Budget { time: self.options.most_time, ..self.engine.budget() }
    }

    fn answer(&self, r: &Request, place: &Place) -> Answer {
        match operation(&r.path) {
            Some(Operation::ValidateResource) => self.validate(r, place),
            Some(Operation::FhirPath) => self.fhir_path(r, place),
            Some(Operation::FhirPathCheck) => self.check_fhir_path(r, place),
            Some(Operation::Matchetype) => self.matchetype(r, place),
            Some(Operation::Snapshot) => self.snapshot(r, place),
            Some(Operation::Canonical) => self.canonical(r, place),
            // It changes what everybody gets.
            Some(Operation::LoadIg) => budget::apart(|| self.load_ig(r, place)),
            _ => Err(refused(500, "Internal error")),
        }
    }

    /// The packages for a request, and a validator for it alone. Others may wait for the packages, so this has no budget.
    fn prepare(&self, wanted: Wanted, settings: Settings, place: &Place) -> Result<(Chosen, Validator), String> {
        budget::apart(|| self.prepare_alone(wanted, settings, place))
    }

    fn prepare_alone(&self, wanted: Wanted, settings: Settings, place: &Place) -> Result<(Chosen, Validator), String> {
        let chosen = self.engine.choose(wanted, place)?;
        // Now and then is enough: it takes many requests to fill the memory.
        if self.count.fetch_add(1, Ordering::Relaxed) % 64 == 63 {
            self.engine.renew(&chosen.world);
        }
        let validator = self.engine.validator_apart(&chosen.world, settings)?;
        Ok((chosen, validator))
    }

    fn validate(&self, r: &Request, place: &Place) -> Answer {
        let p = query::read(r.query.as_deref(), self.engine.chooses()).map_err(|e| refused(400, format!("Operation failed: {e}")))?;
        let format = format_of(r);
        let mut wanted = self.engine.wanted(&r.body, format, &p.profiles);
        (wanted.guides, wanted.fhir) = (p.guides, p.fhir);
        let asks_for_guides = !wanted.guides.is_empty();
        let prepared = self.prepare(wanted, p.settings, place);
        let (chosen, validator) = prepared.map_err(|e| {
            if asks_for_guides { refused_as(400, "not-found", e) } else { refused(500, format!("Validation failed: {e}")) }
        })?;
        let context = validator.context.clone();
        describe(r, &chosen, Some(&context), self.validate_with(r, &chosen, validator, &p.profiles, format))
    }

    fn validate_with(&self, r: &Request, chosen: &Chosen, validator: Validator, urls: &[String], format: Format) -> Answer {
        let level = validator.settings.level;
        let mut profiles = Vec::new();
        for url in urls {
            let found = chosen.world.context.fetch_structure(url, None).and_then(|_| validator.find_profile(url, None));
            profiles.push(found.ok_or_else(|| refused_as(400, "not-found", format!("Unable to resolve profile {url}")))?);
        }
        let mut messages = validator.validate_source(&r.body, format, &profiles).map_err(|e| match e.strip_prefix("exception: ") {
            Some(text) => refused(500, format!("Validation failed: {text}")),
            None => missing(&e),
        })?;
        messages.retain(|m| m.severity <= level);
        // The content is no longer needed, and the answer can be large as well.
        drop(validator);
        budget::for_answer();
        let (mut body, as_xml) = (Body::default(), is_xml(r.header("Accept")));
        outcome::write_validation(messages, &chosen.world.context, as_xml, &mut |part| body.push(part.as_bytes()));
        Ok(Response::new(200, if as_xml { XML } else { JSON }, body))
    }

    fn fhir_path(&self, r: &Request, place: &Place) -> Answer {
        let expression = query::value(r.query.as_deref(), "expression").filter(|e| !e.trim().is_empty());
        let expression = expression.ok_or_else(|| refused(400, "Missing required query parameter: expression"))?;
        let failed = |text: &str| refused(500, format!("FHIRPath evaluation failed: {text}"));
        let format = format_of(r);
        let wanted = self.engine.wanted(&r.body, format, &[]);
        let (chosen, validator) = self.prepare(wanted, self.engine.settings(), place).map_err(|e| failed(&e))?;
        let evaluate = || {
            let tree = validator.read_one(&r.body, format).map_err(|e| failed(&e))?;
            let node = match validator.evaluate(&tree, &expression) {
                Ok(result) => {
                    let text = |name: &str, value: &str| with(&[("name", string(name)), ("valueString", string(value))]);
                    let all = vec![text("expression", &expression), text("result", &result)];
                    with(&[("resourceType", string("Parameters")), ("parameter", fhir_validator::tree::array(all))])
                }
                // That an expression is wrong is an answer.
                Err(PathFailure::Expression(e) | PathFailure::Evaluation(e)) => outcome::of_text(Severity::Error, "invalid", &format!("FHIRPath evaluation failed: {e}")),
                Err(PathFailure::Other(e)) => return Err(failed(&e)),
                Err(PathFailure::Missing(e)) => return Err(missing(&e)),
            };
            Ok(resource(r, 200, &node))
        };
        describe(r, &chosen, Some(&validator.context), evaluate())
    }

    fn check_fhir_path(&self, r: &Request, place: &Place) -> Answer {
        let get = |name: &str| query::value(r.query.as_deref(), name).filter(|v| !v.trim().is_empty());
        let absent = |name: &str| refused(400, format!("Missing required query parameter: {name}"));
        let type_name = get("type").ok_or_else(|| absent("type"))?;
        let expression = get("expression").ok_or_else(|| absent("expression"))?;
        let length = |s: &str| s.encode_utf16().count();
        if length(&type_name) > MAX_TYPE {
            return Err(refused(400, format!("The type is longer than {MAX_TYPE} characters")));
        }
        if length(&expression) > MAX_EXPRESSION {
            return Err(refused(400, format!("The expression is longer than {MAX_EXPRESSION} characters")));
        }
        let type_name = type_name.trim();
        let named = is_absolute_url(type_name).then(|| type_name.to_string());
        let wanted = Wanted { profiles: named.into_iter().collect(), ..Wanted::default() };
        let prepared = self.prepare(wanted, self.engine.settings(), place);
        let (chosen, validator) = prepared.map_err(|e| refused(500, format!("FHIRPath checking failed: {e}")))?;
        let node = outcome::of_messages(&validator.check_path(type_name, &expression));
        describe(r, &chosen, Some(&validator.context), Ok(resource(r, 200, &node)))
    }

    fn matchetype(&self, r: &Request, place: &Place) -> Answer {
        let failed = |text: String| refused(500, format!("Matchetype comparison failed: {text}"));
        let wrapper = json::parse_object_as_content(&fhir_validator::utf8::decode(&r.body)).map_err(failed)?;
        let (Some(actual), Some(expected)) = (wrapper.get("resource"), wrapper.get("matchetype")) else {
            return Err(refused(400, "Request must contain both 'resource' and 'matchetype' JSON fields"));
        };
        // Java takes anything but an object for nothing at all.
        let text = |n: &Node| match n.kind {
            Kind::Object(_) => Ok(n.to_string()),
            _ => Err(failed("Cannot invoke \"org.hl7.fhir.utilities.json.model.JsonElement.type()\" because \"e\" is null".into())),
        };
        let (actual, expected) = (text(actual)?, text(expected)?);
        let (chosen, validator) = self.prepare(Wanted::default(), self.engine.settings(), place).map_err(failed)?;
        let compare = || {
            let read = |text: &str| validator.read_one(text.as_bytes(), Format::Json).map_err(failed);
            let messages = validator.compare_resources(&read(&actual)?, &read(&expected)?).map_err(failed)?;
            Ok(resource(r, 200, &outcome::of_comparison(&messages, "Matchetype comparison: All OK")))
        };
        describe(r, &chosen, Some(&validator.context), compare())
    }

    fn snapshot(&self, r: &Request, place: &Place) -> Answer {
        let failed = |text: String| refused(500, format!("Snapshot generation failed: {text}"));
        let format = format_of(r);
        let mut wanted = Wanted::default();
        if self.engine.chooses() {
            // What it is based on is what it needs.
            wanted.profiles.extend(based_on(&r.body, format));
        }
        let (chosen, validator) = self.prepare(wanted, self.engine.settings(), place).map_err(failed)?;
        let generate = || {
            let tree = validator.read_one(&r.body, format).map_err(failed)?;
            let node = validator.generate_snapshot_of(&tree).map_err(failed)?;
            // It comes back in the format that it was sent in, with line breaks.
            Ok(match format {
                Format::Xml => Response::new(200, XML, xml::compose(&node, true)),
                _ => Response::new(200, JSON, compose(&node, "")),
            })
        };
        describe(r, &chosen, Some(&validator.context), generate())
    }

    fn canonical(&self, r: &Request, place: &Place) -> Answer {
        let get = |name: &str| query::value(r.query.as_deref(), name).filter(|v| !v.trim().is_empty());
        let url = get("url").ok_or_else(|| refused_as(400, "required", "Missing required query parameter: url"))?;
        let (url, version) = (url.trim(), get("version"));
        let too_long = |s: &str| s.encode_utf16().count() > MAX_URL;
        if too_long(url) || version.as_deref().is_some_and(too_long) {
            return Err(refused_as(400, "too-long", format!("The url or version is longer than {MAX_URL} characters")));
        }
        if !is_absolute_url(url) {
            return Err(refused_as(400, "invalid", format!("The url must be an absolute canonical URL: {url}")));
        }
        if version.is_some() && url.contains('|') {
            let text = "Give the version as a |version suffix on the url, or as the version parameter, not both";
            return Err(refused_as(400, "invalid", text));
        }
        let failed = |text: String| refused(500, format!("Canonical lookup failed: {text}"));
        let reference = version.as_ref().map_or(url.to_string(), |v| format!("{url}|{v}"));
        let wanted = Wanted { profiles: vec![reference.clone()], ..Wanted::default() };
        let mut chosen = self.engine.choose(wanted, place).map_err(failed)?;
        let mut found = find_canonical(&chosen.world.context, &reference);
        let shown = version.as_ref().map_or(url.to_string(), |v| format!("{url} version {v}"));
        if found.is_none() && self.options.load_packages {
            if reference.contains('|') {
                let text = format!("No canonical resource is known for {shown}, and packages can't be auto-loaded for a particular version");
                return Err(refused_as(404, "not-found", text));
            }
            let _one = place.aside(|| self.changing.lock().unwrap_or_else(|e| e.into_inner()));
            if self.engine.add_guide_of(url).map_err(failed)? {
                chosen = self.engine.plain(place).map_err(failed)?;
                found = find_canonical(&chosen.world.context, &reference);
            }
        }
        let absent = || refused_as(404, "not-found", format!("No canonical resource is known for {shown}"));
        describe(r, &chosen, None, found.ok_or_else(absent).map(|node| resource(r, 200, &known_content(node))))
    }

    fn load_ig(&self, r: &Request, place: &Place) -> Answer {
        let failed = |text: String| refused(500, format!("Failed to load IG: {text}"));
        let wrapper = json::parse_object_as_content(&fhir_validator::utf8::decode(&r.body)).map_err(failed)?;
        let name = match wrapper.get("ig").map(|n| &n.kind) {
            Some(Kind::String(s)) => s.clone(),
            Some(Kind::Number(n)) => n.clone(),
            Some(Kind::Boolean(b)) => b.to_string(),
            Some(Kind::Null) => "null".into(),
            _ => String::new(),
        };
        if name.trim().is_empty() {
            return Err(refused(400, "Missing required field: ig"));
        }
        if self.options.everywhere && !is_remote(name.trim()) {
            return Err(refused(
                400,
                "Loading an IG from a server-local path is only permitted when the server is bound to loopback; \
                 supply a package reference (id#version) or an http(s) URL instead",
            ));
        }
        let _one = place.aside(|| self.changing.lock().unwrap_or_else(|e| e.into_inner()));
        self.engine.add_guide(&name, place).map_err(failed)?;
        println!("IG loaded successfully: {name}");
        let text = format!("IG loaded successfully: {name}");
        Ok(resource(r, 200, &outcome::of_text(Severity::Information, "informational", &text)))
    }
}

/// A resource that Java's context knows by its URL. Those of types that it does not treat as canonical do not count.
fn find_canonical(context: &Context, reference: &str) -> Option<Node> {
    let (mut node, is_packaged) = match context.fetch_structure(reference, None) {
        Some(sd) => (sd.resource(), sd.package.is_some()),
        None => context.fetch_any(reference).map(|(_, r)| ((*r.node).clone(), r.package.is_some()))?,
    };
    if is_packaged {
        // Java does not keep the narrative of what it loads from packages.
        remove(&mut node, "text");
    }
    Some(node)
}

/// The base of a definition that is only read as text.
fn based_on(content: &[u8], format: Format) -> BTreeSet<String> {
    let base = match format {
        Format::Xml => fhir_validator::xml::parse(content).ok().and_then(Result::ok).and_then(|d| {
            let found = d.child_elements(d.root()).find(|(_, e)| e.local() == "baseDefinition");
            found.and_then(|(_, e)| e.attr("value").map(str::to_string))
        }),
        _ => json::parse_lenient(&fhir_validator::utf8::decode(content), 0).ok().and_then(|n| n.str_at("baseDefinition").map(str::to_string)),
    };
    base.into_iter().filter(|b| is_absolute_url(b)).collect()
}

#[cfg(test)]
#[path = "../../../../tests/support/library.rs"]
mod small;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::options::tests::for_server;
    use std::cell::Cell;

    thread_local! {
        /// Where to end requests on this thread.
        pub static LOOKS: Cell<Option<u32>> = const { Cell::new(None) };
    }

    fn api(args: &[String]) -> Api {
        static STOP: Stop = Stop::new();
        let options = for_server(args);
        let server = options.server.clone().unwrap();
        let engine = Engine::open(options).unwrap();
        engine.prepare().unwrap();
        Api::new(engine, server, &STOP)
    }

    fn post(target: &str, body: &[u8]) -> Request {
        let (path, query) = target.split_once('?').map_or((target, None), |(p, q)| (p, Some(q.to_string())));
        Request { method: "POST".into(), path: path.into(), query, body: body.into(), ..Request::default() }
    }

    fn ask(api: &Api, r: &Request, looks: Option<u32>) -> Response {
        LOOKS.set(looks);
        let answer = api.work(r);
        LOOKS.set(None);
        answer
    }

    /// Ends each request at many places, and asks it again each time without a limit: the answer has to be that of a server
    /// that has not been asked before. `next` gives the place after one.
    fn end_everywhere(args: &[String], requests: &[Request], next: impl Fn(u32) -> u32) -> usize {
        let expected: Vec<Response> = requests.iter().map(|r| ask(&api(args), r, None)).collect();
        let mut ended = 0;
        // What an ended request has begun can be the first of its kind, or come after much else.
        let used = api(args);
        for (r, expected) in requests.iter().zip(&expected) {
            let mut place = 1;
            loop {
                let fresh = if place < 40 { Some(api(args)) } else { None };
                let mut is_complete = false;
                for api in std::iter::once(&used).chain(&fresh) {
                    let answer = ask(api, r, Some(place));
                    is_complete = answer.status != 413;
                    assert!(!is_complete || answer == *expected, "{}: another answer at {place}", r.path);
                    assert!(ask(api, r, None) == *expected, "{}: another answer after it was ended at {place}", r.path);
                }
                if is_complete {
                    break;
                }
                ended += 1;
                place = next(place);
            }
        }
        // One that was ended leaves nothing for the others either.
        assert!(requests.iter().zip(&expected).all(|(r, expected)| ask(&used, r, None) == *expected));
        ended
    }

    #[test]
    fn a_request_that_is_ended_leaves_nothing_behind() {
        let folder = std::env::temp_dir().join(format!("fhir-validator-ended-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        small::library(&folder);
        let path = |name: &str| folder.join(name).to_string_lossy().into_owned();
        let args = ["-load", "none", "-lock", &path("lock.json"), "-store", &path("store"), "-version", "4.0.1"].map(str::to_string);
        let claiming = |url: &str| format!(r#"{{"resourceType":"Basic","id":"b","meta":{{"profile":["{url}"]}},"odd":[1,2,{{"a":null}}],"author":"x"}}"#);
        let profile = small::structure("http://x.org/StructureDefinition/mine", "1", "profile", "Basic", "Basic", &[("Basic", 0, "*", ""), ("Basic.author", 1, "1", "")]);
        let requests = [
            post("/validateResource", claiming("http://r4.org/StructureDefinition/derived").as_bytes()),
            post("/validateResource", claiming("http://a.org/StructureDefinition/p|1.0.0").as_bytes()),
            post("/validateResource?profile=http://r4.org/StructureDefinition/derived", b"{\"resourceType\":\"Basic\", a: 'b', \"created\":\"x\"}"),
            post("/validateResource", b"no JSON"),
            post("/snapshot", profile.replace("\"snapshot\"", "\"_snapshot\"").as_bytes()),
            post("/fhirpath?expression=Basic.author%7CBasic.descendants()", claiming("http://x.org/unknown").as_bytes()),
            post("/canonical?url=http://a.org/StructureDefinition/p&version=1.0.0", b""),
        ];
        let ended = end_everywhere(&args, &requests, |place| place + 1);
        let _ = std::fs::remove_dir_all(&folder);
        assert!(ended > 100, "ended at {ended} places");
    }

    /// The same with real packages: `ARGS` are the options of a server, and `FILES` a list of files.
    #[test]
    #[ignore = "needs packages"]
    fn a_request_with_real_packages_leaves_nothing_behind() {
        let args: Vec<String> = std::env::var("ARGS").unwrap().split_whitespace().map(str::to_string).collect();
        let list = std::fs::read_to_string(std::env::var("FILES").unwrap()).unwrap();
        for file in list.lines() {
            let mut request = post("/validateResource", &std::fs::read(file).unwrap());
            let kind = if file.ends_with(".xml") { XML } else { JSON };
            request.headers = ["Content-Type", "Accept"].map(|name| (name.to_string(), kind.to_string())).into();
            let ended = end_everywhere(&args, &[request], |place| place + 1 + place / 8);
            println!("{file}: ended at {ended} places");
        }
    }
}
