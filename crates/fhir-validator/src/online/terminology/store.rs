//! A folder of terminology answers, in the format of Java's `TerminologyCache`. Either validator can use what the other has
//! learned, but for value sets that Java only names by their URL: see [`Token::in_full`].

use crate::characters::JavaText;
use super::connection::KnownCapabilities;
use crate::json::{self, Kind, Node};
use crate::terminology::cache::{entries, read_answers, Answer, Answers, Token};
use crate::compose::compose;
use crate::terminology::java::{self, escape_json, JavaSet};
use crate::terminology::result::{outcome_node, ErrorClass};
use crate::terminology::server::{Found, Replay};
use crate::tree;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};

/// The format's version. Java discards the files of any other.
const VERSION: &str = "5";
const MARKER: &str = "-------------------------------------------------------------------------------------";
/// Older capabilities are asked for again.
const FRESH: Duration = Duration::from_secs(24 * 60 * 60);
/// Answers in one file. Java drops the oldest if there are more.
const LIMIT: usize = 5000;

#[derive(Default)]
struct State {
    /// Addresses by the name they have in file names.
    servers: Vec<(String, String)>,
    /// Entries that are not in the files yet, by file.
    new: HashMap<String, Vec<(Token, String)>>,
    /// What is known of resources on servers: the server and the file, or that there is none.
    found: HashMap<&'static str, HashMap<String, Option<(String, String)>>>,
}

pub struct Store {
    folder: PathBuf,
    /// Those that were there when the run began. One that this run adds is for later runs, as no file may get another result
    /// because of what came before it.
    answers: Answers,
    state: Mutex<State>,
}

/// The file that lists resources of a type, and the start of the names of the files with them.
fn externals(resource_type: &str) -> (&'static str, &'static str, &'static str) {
    match resource_type {
        "ValueSet" => ("ValueSet", "vs-externals.json", "vs"),
        _ => ("CodeSystem", "cs-externals.json", "cs"),
    }
}

/// Recorded answers from a folder.
pub fn replay(folder: &Path) -> Result<Replay, String> {
    let files = std::fs::read_dir(folder).map_err(|e| format!("{}: {e}", folder.display()))?;
    let names = files.filter_map(|f| f.ok()?.file_name().into_string().ok()).collect();
    Replay::new(names, |name| {
        let path = folder.join(name);
        std::fs::read_to_string(&path).map_err(|e| format!("{}: {e}", path.display()))
    })
}

/// Replaces a file as a whole, so that nobody reads half of it.
fn replace(file: &Path, content: &str) -> Result<(), String> {
    let mut name = file.file_name().unwrap_or_default().to_os_string();
    name.push(format!(".{}.tmp", std::process::id()));
    let temporary = file.with_file_name(name);
    let done = std::fs::write(&temporary, content).and_then(|()| std::fs::rename(&temporary, file));
    done.map_err(|e| {
        let _ = std::fs::remove_file(&temporary);
        format!("{}: {e}", file.display())
    })
}

/// JSON as Java's own composer lays it out.
pub(super) fn pretty(node: &Node) -> String {
    fn write(n: &Node, indent: usize, out: &mut String) {
        let line = |out: &mut String, indent| {
            out.push('\n');
            out.push_str(&"  ".repeat(indent));
        };
        match &n.kind {
            Kind::Object(o) => {
                out.push('{');
                for (i, p) in o.props.iter().enumerate() {
                    if i > 0 {
                        out.push(',');
                    }
                    line(out, indent + 1);
                    out.push_str(&format!("\"{}\" : ", escape_json(&p.name)));
                    write(&p.value, indent + 1, out);
                }
                line(out, indent);
                out.push('}');
            }
            Kind::Array(a) => {
                let simple = a.items.iter().all(|i| i.primitive_text().is_some());
                let length: usize = a.items.iter().map(|i| i.to_string().encode_utf16().count()).sum();
                let on_one_line = a.items.len() <= 6 && simple && length <= 60;
                out.push('[');
                for (i, item) in a.items.iter().enumerate() {
                    if i > 0 && on_one_line {
                        out.push_str(", ");
                    } else if i > 0 {
                        out.push(',');
                        line(out, indent);
                    }
                    write(item, indent, out);
                }
                out.push(']');
            }
            Kind::String(s) => out.push_str(&format!("\"{}\"", escape_json(s))),
            _ => out.push_str(n.primitive_text().unwrap_or("null")),
        }
    }
    let mut out = String::new();
    write(node, 0, &mut out);
    out + "\n"
}

/// Whether an answer says something about the question, and not about the state of the server.
fn is_lasting(answer: &Answer) -> bool {
    use ErrorClass::*;
    let class = match answer {
        Answer::Validation(v) => v.error_class,
        Answer::Expansion(e) => e.error_class,
        _ => None,
    };
    !matches!(class, Some(ServerError | NoService | InternalError | CodeSystemUnsupported))
}

fn write_answer(answer: &Answer) -> String {
    let quoted = |name: &str, value: &str| format!("  \"{name}\" : \"{}\"", escape_json(value).java_trim());
    match answer {
        Answer::Expansion(e) => {
            let mut out = "e: {\r\n".to_string();
            if e.from_server {
                out += "  \"from-server\" : true,\r\n";
            }
            if let Some(c) = e.error_class {
                out += &format!("  \"class\" : \"{}\",\r\n", c.name());
            }
            if let Some(vs) = &e.value_set {
                if let Some(s) = &e.source {
                    out += &format!("  \"source\" : {},\r\n", escape_json(s).java_trim());
                }
                out += &format!("  \"valueSet\" : {},\r\n", compose(&vs.node, "ValueSet").java_trim());
            }
            out + &quoted("error", e.error.as_deref().unwrap_or("")) + "\r\n}\r\n"
        }
        Answer::Subsumes(s) => format!("s: {{\r\n  \"result\" : {s}\r\n}}\r\n"),
        Answer::Properties(None) => "p: {\r\n  \"unknown\" : true\r\n}\r\n".into(),
        Answer::Properties(Some(p)) => {
            let list = |v: &[String]| v.iter().map(|s| json::escape(s)).map(|s| format!("\"{s}\"")).collect::<Vec<_>>().join(",");
            let mut sorted: Vec<_> = p.iter().collect();
            sorted.sort_by(|a, b| java::compare(&a.0, &b.0));
            let all = sorted.iter().map(|(n, v)| format!("\"{}\":[{}]", json::escape(n), list(v)));
            format!("p: {{\r\n  \"properties\" : {{{}}}\r\n}}\r\n", all.collect::<Vec<_>>().join(","))
        }
        Answer::Validation(v) => {
            let mut parts = Vec::new();
            let mut add = |name: &str, value: Option<&str>| parts.extend(value.map(|v| quoted(name, v)));
            add("display", v.display());
            add("code", v.code());
            add("system", v.system.as_deref());
            add("version", v.version.as_deref());
            let severity = v.severity.map(|s| s.code().to_string());
            add("severity", severity.as_deref());
            add("error", v.message().as_deref());
            add("class", v.error_class.map(ErrorClass::name));
            add("definition", v.definition.as_ref().and_then(|d| d.definition.as_deref()));
            add("status", v.status.as_deref());
            add("server", v.server.as_deref());
            if v.inactive {
                parts.push("  \"inactive\" : true".into());
            }
            let mut add = |name: &str, value: Option<&str>| parts.extend(value.map(|v| quoted(name, v)));
            add("diagnostics", v.diagnostics.as_deref());
            let unknown = v.unknown_systems.as_ref().filter(|u| !u.is_empty());
            let unknown = unknown.map(|u| u.iter().collect::<Vec<_>>().join(","));
            add("unknown-systems", unknown.as_deref());
            parts.push(format!("  \"issues\" : {}\r\n", compose(&outcome_node(&v.issues), "OperationOutcome").java_trim()));
            format!("v: {{\r\n{}\r\n}}\r\n", parts.join(",\r\n"))
        }
    }
}


impl Store {
    /// Opens a folder, which is created if it does not exist.
    pub fn open(folder: &Path) -> Result<Store, String> {
        let problem = |e: std::io::Error| format!("{}: {e}", folder.display());
        std::fs::create_dir_all(folder).map_err(problem)?;
        let read = |name: &str| std::fs::read_to_string(folder.join(name)).ok();
        let version = read("version.ctl");
        if version.as_deref().is_some_and(|v| v != VERSION) {
            return Err(format!(
                // Own text: Java has no such store.
                "{} has terminology answers in another format (version {}); use another folder, or delete it",
                folder.display(),
                version.unwrap_or_default()
            ));
        }
        replace(&folder.join("version.ctl"), VERSION)?;
        let mut state = State::default();
        for line in read("servers.ini").unwrap_or_default().lines() {
            if let Some((id, address)) = line.split_once('=') {
                state.servers.push((id.java_trim().into(), address.java_trim().into()));
            }
        }
        for resource_type in ["ValueSet", "CodeSystem"] {
            let (kind, file, _) = externals(resource_type);
            let Some(n) = read(file).and_then(|t| json::parse_object(&t).ok()) else { continue };
            let known = state.found.entry(kind).or_default();
            for p in n.as_object().map_or(&[][..], |o| &o.props) {
                let text = |name: &str| p.value.str_at(name).map(str::to_string);
                known.insert(p.name.clone(), text("server").zip(text("filename")));
            }
        }
        let mut answers = Answers::new();
        for name in std::fs::read_dir(folder).map_err(problem)?.flatten().filter_map(|f| f.file_name().into_string().ok()) {
            let Some(system) = name.strip_suffix(".cache").filter(|n| !n.starts_with('.') && *n != "validation") else { continue };
            let mut own = Answers::new();
            // A file that cannot be read is left alone, and its answers are asked for again.
            if read(&name).is_some_and(|t| read_answers(system, &t, &mut own).is_ok()) {
                answers.extend(own);
            }
        }
        Ok(Store { folder: folder.into(), answers, state: Mutex::new(state) })
    }

    pub fn answer(&self, token: &Token) -> Option<Answer> {
        self.answers.get(&token.in_full()).cloned()
    }

    pub fn keep(&self, token: &Token, answer: &Answer) {
        if is_lasting(answer) {
            let token = token.in_full();
            let entry = (token.clone(), write_answer(answer));
            self.state.lock().unwrap().new.entry(token.name.clone()).or_default().push(entry);
        }
    }

    /// Writes what is new. Other processes may have added to the files, and what they have added stays.
    /// If a file cannot be written, the others are, and the first problem is returned.
    pub fn save(&self) -> Result<(), String> {
        let new = std::mem::take(&mut self.state.lock().unwrap().new);
        let mut result = Ok(());
        for (name, added) in new {
            let file = self.folder.join(format!("{name}.cache"));
            let old = std::fs::read_to_string(&file).unwrap_or_default();
            let of = |request: &str| request.java_trim().replace("\r\n", "\n");
            let mut latest: HashMap<String, &str> = HashMap::new();
            for (token, answer) in &added {
                latest.insert(token.request.clone(), answer);
            }
            let kept = entries(&old).filter(|(request, _)| !latest.contains_key(&of(request)));
            let mut all: Vec<String> =
                kept.map(|(q, a)| format!("{}####\r\n{}\r\n", q.java_trim(), a.java_trim())).collect();
            let mut seen = HashSet::new();
            for (token, _) in added.iter().filter(|(t, _)| seen.insert(t.request.clone())) {
                let request = token.request.replace('\n', "\r\n");
                all.push(format!("{request}####\r\n{}", latest[&token.request]));
            }
            let start = all.len().saturating_sub(LIMIT);
            let content: String = all[start..].iter().map(|e| format!("{e}{MARKER}\r\n")).collect();
            let done = replace(&file, &format!("{MARKER}\r\n{content}"));
            if done.is_err() {
                result = result.and(done);
                continue;
            }
            // Java notes here which copy of the file it wrote. Without that it reads the file again.
            let _ = std::fs::remove_file(self.folder.join(format!("{name}.cache.nonce")));
        }
        result
    }

    /// What an earlier search for a resource on a server gave: nothing if there was no search.
    pub fn found(&self, resource_type: &str, canonical: &str) -> Option<Found> {
        let state = self.state.lock().unwrap();
        let entry = state.found.get(externals(resource_type).0)?.get(canonical)?;
        let read = |(server, file): &(String, String)| {
            // Only names that we or Java make up: the list may come from elsewhere.
            let plain = !file.contains(['/', '\\']) && !file.starts_with('.');
            let text = std::fs::read_to_string(self.folder.join(file)).ok().filter(|_| plain)?;
            Some((server.clone(), Arc::new(json::parse_object(&text).ok()?)))
        };
        Some(entry.as_ref().and_then(read))
    }

    pub fn keep_found(&self, resource_type: &str, canonical: &str, found: &Found) {
        let (kind, list, prefix) = externals(resource_type);
        let mut state = self.state.lock().unwrap();
        let entry = found.as_ref().and_then(|(server, node)| {
            let id = java::name_uuid(format!("{server} {canonical}").as_bytes());
            let file = format!("{prefix}-{id}.json");
            let text = crate::compose::compose_dense(node, kind);
            replace(&self.folder.join(&file), &text).ok()?;
            Some((server.clone(), file))
        });
        if found.is_some() && entry.is_none() {
            return;
        }
        let known = state.found.entry(kind).or_default();
        known.insert(canonical.to_string(), entry);
        let names: JavaSet = known.keys().cloned().collect();
        let mut out = tree::object();
        for name in names.iter() {
            let value = match &known[name] {
                None => Node { kind: Kind::Null, ..tree::object() },
                Some((server, file)) => tree::with(&[("server", tree::string(server)), ("filename", tree::string(file))]),
            };
            tree::set(&mut out, name, value);
        }
        // Without the list, the search is made again next time.
        let _ = replace(&self.folder.join(list), &pretty(&out));
    }

    fn server_id(&self, address: &str) -> String {
        let mut state = self.state.lock().unwrap();
        if let Some((id, _)) = state.servers.iter().find(|(_, a)| a == address) {
            return id.clone();
        }
        let bare = address.strip_prefix("http://").or(address.strip_prefix("https://")).unwrap_or(address);
        let base = bare.replace('/', ".");
        let mut id = base.clone();
        for i in 2.. {
            if !state.servers.iter().any(|(known, _)| *known == id) {
                break;
            }
            id = format!("{base}{i}");
        }
        state.servers.push((id.clone(), address.to_string()));
        let lines: String = state.servers.iter().map(|(i, a)| format!("{i} = {a}\r\n")).collect();
        let _ = replace(&self.folder.join("servers.ini"), &format!("[servers]\r\n{lines}\r\n"));
        id
    }

    pub fn read_file(&self, name: &str) -> Option<Node> {
        json::parse_object(&std::fs::read_to_string(self.folder.join(name)).ok()?).ok()
    }

    pub fn write_file(&self, name: &str, node: &Node) {
        let _ = replace(&self.folder.join(name), &pretty(node));
    }
}

impl KnownCapabilities for Store {
    fn capabilities(&self, address: &str) -> Option<Node> {
        let name = format!(".terminologyCapabilities.{}.cache", self.server_id(address));
        let file = self.folder.join(&name);
        let age = SystemTime::now().duration_since(std::fs::metadata(&file).ok()?.modified().ok()?);
        self.read_file(&name).filter(|_| age.is_ok_and(|a| a < FRESH))
    }

    fn keep_capabilities(&self, address: &str, capabilities: &Node) {
        let name = format!(".terminologyCapabilities.{}.cache", self.server_id(address));
        let _ = replace(&self.folder.join(name), &compose(capabilities, "TerminologyCapabilities"));
    }
}

impl Drop for Store {
    fn drop(&mut self) {
        let _ = self.save();
    }
}
