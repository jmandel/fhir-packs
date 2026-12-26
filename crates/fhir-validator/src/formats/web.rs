//! What formats need from the web. The application provides it.

use crate::json::{self, Node};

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
