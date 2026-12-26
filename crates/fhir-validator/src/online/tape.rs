//! Recordings of requests and their answers, to compare what Java and we ask, and to give both the same answers.
//!
//! Only with the feature `tape`, which is for tests: whoever writes a recording decides what every server says, and
//! nothing here looks at certificates or addresses. `tools/java/online/Tape.java` has the other half, and describes the
//! files. Each line is one attempt, below the code that decides whether to ask, to try again and to follow a redirect.
//!
//! Own texts: Java has no lock, no tape and no switch for the network.

use super::http::{Error, Http, Kind, Request, Response};
use crate::json::{parse, Kind as Json, Node};
use crate::package::store::digest;
use crate::tree;
use std::collections::HashMap;
use std::fs::File;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

pub struct Tape {
    /// Where bodies are, each in a file named by its digest.
    bodies: PathBuf,
    source: Source,
    state: Mutex<State>,
}

enum Source {
    /// If a host is given, all others are refused as if they did not exist.
    Web(Arc<dyn Http>, Option<String>),
    /// The answers to each request, in order.
    Recording(HashMap<String, Vec<Node>>),
}

struct State {
    log: File,
    count: usize,
    used: HashMap<String, usize>,
}

impl Tape {
    /// Asks `web`, and writes down what it says. With `only`, nothing gets to any other host.
    pub fn record(web: Arc<dyn Http>, only: Option<String>, log: &Path, bodies: &Path) -> Result<Tape, String> {
        Tape::new(Source::Web(web, only), log, bodies)
    }

    /// Answers from a recording alone. A request that is not in it fails, and is marked as `missing` in the log.
    pub fn replay(recording: &Path, log: &Path, bodies: &Path) -> Result<Tape, String> {
        let name = recording.display();
        let text = std::fs::read_to_string(recording).map_err(|e| format!("{name}: {e}"))?;
        let mut answers: HashMap<String, Vec<Node>> = HashMap::new();
        for line in text.lines() {
            let n = parse(line).map_err(|e| format!("{name}: {e}"))?;
            if n.get("missing").is_some() {
                continue;
            }
            let sent = n.str_at("sent").map(|s| read(bodies, s)).transpose()?.unwrap_or_default();
            let accept = n.list("headers").iter().find_map(|h| match h.as_array()? {
                [k, v] if k.as_str()?.eq_ignore_ascii_case("Accept") => v.as_str(),
                _ => None,
            });
            let text = |name: &str| n.str_at(name).ok_or_else(|| format!("{recording:?}: a line has no {name}"));
            answers.entry(key(text("method")?, text("url")?, accept, &sent)).or_default().push(n);
        }
        Tape::new(Source::Recording(answers), log, bodies)
    }

    fn new(source: Source, log: &Path, bodies: &Path) -> Result<Tape, String> {
        let log = File::create(log).map_err(|e| format!("{}: {e}", log.display()))?;
        Ok(Tape { bodies: bodies.into(), source, state: Mutex::new(State { log, count: 0, used: HashMap::new() }) })
    }

    fn store(&self, content: &[u8]) -> Node {
        let name = digest(content);
        let file = self.bodies.join(&name);
        if !file.exists() {
            let part = self.bodies.join(format!("{name}.{}", std::process::id()));
            std::fs::write(&part, content).and_then(|()| std::fs::rename(&part, &file)).expect("the tape can be written");
        }
        tree::string(&name)
    }
}

fn read(bodies: &Path, name: &str) -> Result<Vec<u8>, String> {
    std::fs::read(bodies.join(name)).map_err(|e| format!("the body {name}: {e}"))
}

/// What makes two requests the same: not the time that Java adds to get past caches, nor the order of properties.
fn key(method: &str, url: &str, accept: Option<&str>, body: &[u8]) -> String {
    let (path, query) = url.split_once('?').unwrap_or((url, ""));
    let kept: Vec<&str> = query.split('&').filter(|p| !p.is_empty() && !p.starts_with("nocache=")).collect();
    let body = match std::str::from_utf8(body).ok().and_then(|t| parse(t).ok()) {
        Some(n) => digest(sorted(n).to_string().as_bytes()),
        None if body.is_empty() => "-".into(),
        None => digest(body),
    };
    format!("{method} {path}?{} {} {body}", kept.join("&"), accept.unwrap_or("-"))
}

fn sorted(mut n: Node) -> Node {
    match &mut n.kind {
        Json::Object(o) => {
            o.props.sort_by(|a, b| a.name.cmp(&b.name));
            for p in &mut o.props {
                p.value = sorted(std::mem::replace(&mut p.value, tree::boolean(false)));
            }
        }
        Json::Array(a) => a.items = std::mem::take(&mut a.items).into_iter().map(sorted).collect(),
        _ => {}
    }
    n
}

fn pairs(headers: &[(String, String)]) -> Node {
    tree::array(headers.iter().map(|(k, v)| tree::array(vec![tree::string(k), tree::string(v)])).collect())
}

/// The error for an exception of Java.
/// Exceptions of Java that our own client has no kind for.
const FOREIGN: [&str; 7] = [
    "java.io.InterruptedIOException",
    "java.net.NoRouteToHostException",
    "java.net.ProtocolException",
    "java.net.SocketException",
    "javax.net.ssl.SSLException",
    "javax.net.ssl.SSLPeerUnverifiedException",
    "okhttp3.internal.http2.StreamResetException",
];

fn error(n: &Node, in_body: bool) -> Error {
    let class = n.str_at("class").unwrap_or_default();
    let named = FOREIGN.iter().find(|c| **c == class).map(|c| Kind::Named(c));
    let kind = match class.rsplit('.').next().unwrap_or_default() {
        _ if named.is_some() => named.unwrap(),
        "UnknownHostException" => Kind::UnknownHost,
        "ConnectException" => Kind::Connection,
        "SocketTimeoutException" => Kind::Timeout,
        c if c.starts_with("SSL") => Kind::Tls,
        _ => Kind::Other,
    };
    Error { in_body, ..Error::new(kind, n.str_at("text").unwrap_or("null")) }
}

fn answer(n: &Node, bodies: &Path) -> Result<Response, Error> {
    if let Some(e) = n.get("failed") {
        return Err(error(e, false));
    }
    if let Some(e) = n.get("broken") {
        return Err(error(e, true));
    }
    let header = |h: &Node| match h.as_array()? {
        [k, v] => Some((k.as_str()?.to_string(), v.as_str()?.to_string())),
        _ => None,
    };
    Ok(Response {
        reason: n.str_at("reason").unwrap_or_default().to_string(),
        status: n.get("status").and_then(Node::primitive_text).and_then(|s| s.parse().ok()).ok_or_else(|| Error::other("no status"))?,
        headers: n.list("answered").iter().filter_map(header).collect(),
        body: read(bodies, n.str_at("content").unwrap_or_default()).map_err(Error::other)?,
    })
}

impl Http for Tape {
    fn send(&self, request: &Request) -> Result<Response, Error> {
        let mut state = self.state.lock().unwrap();
        state.count += 1;
        let at = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_millis();
        let mut line = tree::with(&[
            ("n", tree::number(state.count)),
            ("at", tree::number(at)),
            ("method", tree::string(request.method.name())),
            ("url", tree::string(request.url.as_str())),
            ("headers", pairs(&request.headers)),
        ]);
        if !request.body.is_empty() {
            tree::set(&mut line, "sent", self.store(request.body));
        }
        let start = Instant::now();
        let result = match &self.source {
            Source::Web(web, only) => {
                let host = request.url.host();
                let address = request.url.as_str().split("?nocache=").next().unwrap_or_default();
                match only {
                    Some(o) if !o.split_whitespace().any(|o| o == host || o == address) => Err(Error::new(Kind::UnknownHost, format!("{host}: Name or service not known"))),
                    _ => web.send(request),
                }
            }
            Source::Recording(answers) => {
                let accept = request.headers.iter().find(|(k, _)| k.eq_ignore_ascii_case("Accept"));
                let key = key(request.method.name(), request.url.as_str(), accept.map(|(_, v)| v.as_str()), request.body);
                match answers.get(&key) {
                    Some(known) => {
                        let n = state.used.entry(key).or_default();
                        *n += 1;
                        tree::set(&mut line, "played", tree::string(if *n > known.len() { "again" } else { "yes" }));
                        answer(&known[(*n).min(known.len()) - 1], &self.bodies)
                    }
                    None => {
                        tree::set(&mut line, "missing", tree::boolean(true));
                        Err(Error::other(format!("NOT ON THE TAPE: {} {}", request.method.name(), request.url.as_str())))
                    }
                }
            }
        };
        match &result {
            Ok(r) => {
                tree::set(&mut line, "status", tree::number(r.status));
                tree::set(&mut line, "reason", tree::string(""));
                tree::set(&mut line, "answered", pairs(&r.headers));
                tree::set(&mut line, "content", self.store(&r.body));
            }
            Err(e) => {
                let what = tree::with(&[("class", tree::string(e.class())), ("text", tree::string(&e.text))]);
                tree::set(&mut line, if e.in_body { "broken" } else { "failed" }, what);
            }
        }
        tree::set(&mut line, "ms", tree::number(start.elapsed().as_millis()));
        writeln!(state.log, "{line}").expect("the tape can be written");
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::online::http::Method;
    use crate::online::url::Url;
    use std::time::Duration;

    struct Once(Mutex<Vec<Result<Response, Error>>>);

    impl Http for Once {
        fn send(&self, _: &Request) -> Result<Response, Error> {
            self.0.lock().unwrap().remove(0)
        }
    }

    #[test]
    fn plays_what_it_recorded() {
        let folder = std::env::temp_dir().join(format!("fhir-validator-tape-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let (first, second) = (folder.join("first"), folder.join("second"));
        let ok = Response { status: 200, reason: String::new(), headers: vec![("A".into(), "b".into())], body: b"\x00\xff".to_vec() };
        let failed = Error::new(Kind::UnknownHost, "x: Name or service not known");
        let ask = |tape: &Tape, url: &str, body: &str| {
            let timeout = Duration::ZERO;
            tape.send(&Request { method: Method::Post, url: &Url::parse(url).unwrap(), headers: vec![], body: body.as_bytes(), timeout, public_only: true })
        };
        let web = Arc::new(Once(Mutex::new(vec![Err(failed.clone()), Ok(ok.clone())])));
        let tape = Tape::record(web, None, &first, &folder).unwrap();
        assert_eq!(ask(&tape, "https://x/?nocache=1", r#"{"a":1,"b":2}"#), Err(failed.clone()));
        assert_eq!(ask(&tape, "https://x/", r#"{"a":1,"b":2}"#), Ok(ok.clone()));
        let tape = Tape::replay(&first, &second, &folder).unwrap();
        assert_eq!(ask(&tape, "https://x/?nocache=2", r#"{"b":2, "a":1}"#), Err(failed));
        assert_eq!(ask(&tape, "https://x/", r#"{"b":2,"a":1}"#), Ok(ok.clone()));
        assert_eq!(ask(&tape, "https://x/", r#"{"b":2,"a":1}"#), Ok(ok));
        assert!(ask(&tape, "https://x/", r#"{"b":2,"a":3}"#).unwrap_err().text.starts_with("NOT ON THE TAPE"));
        let log = std::fs::read_to_string(&second).unwrap();
        std::fs::remove_dir_all(&folder).unwrap();
        let marks = |word: &str| log.lines().filter(|l| l.contains(word)).count();
        assert_eq!((marks(r#""played":"yes""#), marks(r#""played":"again""#), marks("missing")), (2, 1, 1));
    }
}
