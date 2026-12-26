//! The web for the few tests that use it: responses are recorded in a folder, so that runs do not depend on the
//! network. `--record` asks for those that are missing.

use fhir_validator::fhirpath::text::{decode_base64, encode_base64};
use fhir_validator::json::{self, Node};
use fhir_validator::online::access::{Access, Settings};
use fhir_validator::online::http::{Error, Http, Kind, Request, Response};
use fhir_validator::terminology::java::name_uuid;
use fhir_validator::tree;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

const FOLDER: &str = "work/web";

pub struct Recorded {
    folder: PathBuf,
    live: Option<Arc<dyn Http>>,
    missed: Mutex<Vec<String>>,
}

/// The URL without the parameter that keeps caches from answering.
fn lasting(url: &str) -> &str {
    url.find("nocache=").map_or(url, |i| &url[..i - 1])
}

impl Recorded {
    pub fn new(record: bool) -> Arc<Recorded> {
        #[cfg(feature = "http-client")]
        let live = record.then(|| Arc::new(fhir_validator::online::Client::default()) as Arc<dyn Http>);
        #[cfg(not(feature = "http-client"))]
        let live = None.filter(|_: &Arc<dyn Http>| record);
        Arc::new(Recorded { folder: FOLDER.into(), live, missed: Mutex::default() })
    }

    pub fn access(self: &Arc<Recorded>) -> Access {
        Access::new(self.clone(), Settings::default()).with_pause(Duration::ZERO)
    }

    /// What was asked for and not recorded. The outcome of the test then means nothing.
    pub fn missed(&self) -> Option<String> {
        self.missed.lock().unwrap().first().cloned()
    }
}

fn read(n: &Node) -> Option<Result<Response, Error>> {
    if let Some(e) = n.str_at("unknown-host") {
        return Some(Err(Error::new(Kind::UnknownHost, e)));
    }
    let headers = n.get("headers")?.as_object()?.props.iter();
    let headers = headers.filter_map(|p| Some((p.name.clone(), p.value.as_str()?.to_string()))).collect();
    let status = n.get("status")?.primitive_text()?.parse().ok()?;
    Some(Ok(Response { status, reason: String::new(), headers, body: decode_base64(n.str_at("body")?, false).ok()? }))
}

fn write(url: &str, result: &Result<Response, Error>) -> Option<Node> {
    let mut n = tree::with(&[("url", tree::string(url))]);
    match result {
        Ok(r) => {
            let mut headers = tree::object();
            for (name, value) in r.headers.iter().filter(|(n, _)| matches!(&*n.to_lowercase(), "content-type" | "location")) {
                tree::set_text(&mut headers, name, value);
            }
            tree::set(&mut n, "status", tree::number(r.status));
            tree::set(&mut n, "headers", headers);
            tree::set_text(&mut n, "body", &encode_base64(&r.body, false));
        }
        Err(e) if e.kind == Kind::UnknownHost => tree::set_text(&mut n, "unknown-host", &e.text),
        // Other failures may go away.
        Err(_) => return None,
    }
    Some(n)
}

impl Http for Recorded {
    fn send(&self, request: &Request) -> Result<Response, Error> {
        let url = lasting(request.url.as_str());
        let accept = request.headers.iter().find(|(n, _)| n == "Accept").map_or("", |(_, v)| v);
        let key = format!("{} {url} {accept} {}", request.method.name(), String::from_utf8_lossy(request.body));
        let file = self.folder.join(format!("{}.json", name_uuid(key.as_bytes())));
        let recorded = std::fs::read_to_string(&file).ok().and_then(|t| read(&json::parse(&t).ok()?));
        if let Some(r) = recorded {
            return r;
        }
        let Some(live) = &self.live else {
            self.missed.lock().unwrap().push(url.to_string());
            return Err(Error::other("not recorded"));
        };
        let result = live.send(request);
        if let Some(n) = write(url, &result) {
            let saved = std::fs::create_dir_all(&self.folder).and_then(|()| std::fs::write(&file, n.to_string()));
            saved.map_err(|e| Error::other(format!("{}: {e}", file.display())))?;
        }
        result
    }
}
