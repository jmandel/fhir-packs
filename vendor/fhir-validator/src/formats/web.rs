//! What formats need from the web. The application provides it.

use crate::json::{self, Node};
use std::path::PathBuf;

#[derive(Debug, Clone)]
pub struct Response {
    pub content_type: Option<String>,
    pub content: Vec<u8>,
}

/// Why something could not be fetched.
#[derive(Debug, Clone, PartialEq)]
pub enum Failure {
    /// The text of the Java exception.
    Failed(String),
    /// No such host.
    UnknownHost(String),
    /// The application cannot do this, so that Java's result is not known.
    Unavailable(String),
}

pub type Result<T> = std::result::Result<T, Failure>;

/// Access to the web. A response other than success is an error with a text such as `404 Not Found`.
pub trait Web {
    fn get(&self, url: &str, accept: &str) -> Result<Response>;

    fn post(&self, url: &str, body: &[u8], content_type: &str, accept: &str) -> Result<Response>;

    /// The keys that an issuer signs with.
    fn keys(&self, url: &str) -> Result<Node> {
        get_json(self, url)
    }
}

pub fn get_json<W: Web + ?Sized>(web: &W, url: &str) -> Result<Node> {
    let response = web.get(url, "application/json, application/fhir+json")?;
    json::parse_object_as_content(&crate::utf8::decode(&response.content)).map_err(Failure::Failed)
}

/// No access: anything that needs the web is reported as not available.
pub struct NoWeb;

impl Web for NoWeb {
    fn get(&self, url: &str, _: &str) -> Result<Response> {
        Err(Failure::Unavailable(format!("reading {url}")))
    }

    fn post(&self, url: &str, _: &[u8], _: &str, _: &str) -> Result<Response> {
        Err(Failure::Unavailable(format!("reading {url}")))
    }
}

/// Access with a stored copy of the list of trusted issuers of health cards.
pub struct StoredIssuers<W: Web>(pub PathBuf, pub W);

impl<W: Web> Web for StoredIssuers<W> {
    fn get(&self, url: &str, accept: &str) -> Result<Response> {
        match std::fs::read(&self.0) {
            Ok(content) if url.ends_with("/vci-directory/main/vci-issuers.json") => {
                Ok(Response { content_type: Some("text/plain".into()), content })
            }
            _ => self.1.get(url, accept),
        }
    }

    fn post(&self, url: &str, body: &[u8], content_type: &str, accept: &str) -> Result<Response> {
        self.1.post(url, body, content_type, accept)
    }
}
