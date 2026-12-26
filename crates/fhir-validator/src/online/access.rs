//! What may be fetched, and how: Java's `ManagedWebAccess` and `ManagedHTTPClient`.
//!
//! Content that is validated can name any URL, so by default only `https` is used, and only addresses on
//! the public internet. Every redirect is tested like the first request. [`Server`] can allow more for a
//! server that the user trusts.

use super::http::{self, Error, Http, Kind, Method, Request, Response};
use super::url::{check_spelling, decode, Host, Url};
use crate::fhirpath::text::encode_base64;
use crate::json::{self, Node};
use std::sync::Arc;
use std::thread::sleep;
use std::time::{Duration, Instant};

/// Hosts that give cloud machines their credentials.
const BLOCKED_HOSTS: [&str; 2] = ["metadata.amazonaws.com", "metadata.google.internal"];
/// Requests for one resource, counting those that led to a redirect.
const MAX_REQUESTS: usize = 5;
/// The timeout for requests that do not go to a FHIR server.
const TIMEOUT: Duration = Duration::from_secs(15);

const USER_AGENT: &str = concat!("fhir-validator-rs/", env!("CARGO_PKG_VERSION"));

#[derive(Debug, Clone, PartialEq, Default)]
pub enum Credentials {
    #[default]
    None,
    Token(String),
    Basic(String, String),
    ApiKey(String),
}

/// A server that the user knows, as listed in Java's `fhir-settings.json`.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Server {
    /// Applies to everything below this URL.
    pub url: String,
    /// What it serves, such as `fhir-package`.
    pub kind: Option<String>,
    pub credentials: Credentials,
    pub headers: Vec<(String, String)>,
    pub allow_http: bool,
    pub allow_private_network: bool,
}

/// The settings that concern the network, with Java's defaults.
#[derive(Debug, Clone, PartialEq)]
pub struct Settings {
    /// Refuse plain `http` and addresses that are not public, except for `servers` that allow them.
    pub protect: bool,
    /// The first that matches a URL counts.
    pub servers: Vec<Server>,
    pub ignore_default_package_servers: bool,
    /// The registry of terminology servers.
    pub ecosystem: String,
    pub user_agent: String,
}

impl Default for Settings {
    fn default() -> Settings {
        Settings {
            protect: true,
            servers: Vec::new(),
            ignore_default_package_servers: false,
            ecosystem: "https://ecosystem.hl7.org/tx-reg".into(),
            user_agent: USER_AGENT.into(),
        }
    }
}

impl Settings {
    /// Reads `fhir-settings.json`. Returns also whether it prohibits access to the network.
    pub fn read(source: &str) -> Result<(Settings, bool), String> {
        let n = json::parse_object(source)?;
        let flag = |n: &Node, name: &str| n.get(name).and_then(Node::as_bool);
        let text = |n: &Node, name: &str| n.str_at(name).map(str::to_string);
        let server = |s: &Node| {
            let need = |name: &str| {
                let url = s.str_at("url").unwrap_or("null");
                text(s, name).ok_or_else(|| format!("The server details for {url} have no {name}"))
            };
            let headers = s.get("headers").and_then(Node::as_object).map_or(&[][..], |o| &o.props);
            let header = |p: &json::Property| Some((p.name.clone(), p.value.as_str()?.to_string()));
            Ok(Server {
                url: need("url")?,
                kind: text(s, "type"),
                credentials: match s.str_at("authenticationType") {
                    Some("token") => Credentials::Token(need("token")?),
                    Some("apikey") => Credentials::ApiKey(need("apikey")?),
                    Some("basic") => Credentials::Basic(need("username")?, need("password")?),
                    _ => Credentials::None,
                },
                headers: headers.iter().filter_map(header).collect(),
                allow_http: flag(s, "allowHttp") == Some(true),
                allow_private_network: flag(s, "allowPrivateNetwork") == Some(true),
            })
        };
        let standard = Settings::default();
        let settings = Settings {
            protect: flag(&n, "ssrfProtectionEnabled").unwrap_or(true),
            servers: n.list("servers").iter().map(server).collect::<Result<_, String>>()?,
            ignore_default_package_servers: flag(&n, "ignoreDefaultPackageServers") == Some(true),
            ecosystem: text(&n, "txEcosystem").unwrap_or(standard.ecosystem),
            user_agent: standard.user_agent,
        };
        Ok((settings, flag(&n, "prohibitNetworkAccess") == Some(true)))
    }

    fn server(&self, url: &Url) -> Option<&Server> {
        self.servers.iter().find(|s| Url::parse(&s.url).is_ok_and(|s| url.is_within(&s)))
    }
}

/// Notes requests and responses. Secrets are replaced before.
pub trait Log: Send + Sync {
    fn request(&self, method: &str, url: &str, headers: &[(String, String)], body: Option<&[u8]>);

    fn response(&self, response: &Response, elapsed: Duration);

    fn failure(&self, error: &Error, elapsed: Duration);
}

/// Whether a header may have a secret in it. Servers make up their own names, so this is generous.
fn is_secret(name: &str) -> bool {
    let name = name.trim().to_lowercase();
    let words = ["auth", "cookie", "session", "credential", "key", "token", "secret", "password"];
    !name.ends_with("-authenticate") && words.iter().any(|w| name.contains(w))
}

fn without_secrets(headers: &[(String, String)]) -> Vec<(String, String)> {
    let hide = |(n, v): &(String, String)| {
        (n.clone(), if is_secret(n) { "xxxxxxxxxxxxxxxx".into() } else { v.clone() })
    };
    headers.iter().map(hide).collect()
}

/// How a request is made.
pub struct Manner<'a> {
    pub timeout: Duration,
    /// How long all attempts together may take.
    pub most: Option<Duration>,
    /// How often to try again after an answer other than success. A connection that fails is tried once
    /// more than that.
    pub retries: usize,
    pub log: Option<&'a dyn Log>,
}

impl Default for Manner<'_> {
    fn default() -> Self {
        Manner { timeout: TIMEOUT, most: None, retries: 1, log: None }
    }
}

/// A response, and the URL it came from after any redirects.
#[derive(Debug, Clone)]
pub struct Fetched {
    pub url: String,
    pub response: Response,
}

impl Fetched {
    /// The content, or the error that Java raises for any status that is not a success.
    pub fn content(self) -> Result<Vec<u8>, Error> {
        match self.response.status {
            300.. => Err(Error::other(status_text(&self.response))),
            _ => Ok(self.response.body),
        }
    }
}

/// Stands for a machine without a network.
struct NoNetwork;

impl Http for NoNetwork {
    fn send(&self, request: &Request) -> Result<Response, Error> {
        let host = request.url.host().to_lowercase();
        // Java's text: from the system, through InetAddress.
        Err(Error::new(Kind::UnknownHost, format!("{host}: Name or service not known")))
    }
}

/// Access to the network, within the settings.
#[derive(Clone)]
pub struct Access {
    http: Arc<dyn Http>,
    pub settings: Arc<Settings>,
    /// How long to wait before a failed connection is tried again.
    pause: Duration,
    is_forbidden: bool,
}

impl Access {
    pub fn new(http: Arc<dyn Http>, settings: Settings) -> Access {
        Access { http, settings: Arc::new(settings), pause: Duration::from_secs(2), is_forbidden: false }
    }

    /// No network. Every request fails as in Java if there is no connection, and nothing is sent.
    pub fn none() -> Access {
        Access::new(Arc::new(NoNetwork), Settings::default()).with_pause(Duration::ZERO)
    }

    /// The same, but failing as in Java with its option `-no-http-access`.
    pub fn forbidden() -> Access {
        Access { is_forbidden: true, ..Access::none() }
    }

    /// Without waiting between attempts, for tests.
    pub fn with_pause(self, pause: Duration) -> Access {
        Access { pause, ..self }
    }

    /// `https` instead of `http`, unless the server is known or local. Java does this for the addresses
    /// that registries give.
    pub fn secure(&self, url: &str) -> String {
        let Some(rest) = url.strip_prefix("http://") else { return url.to_string() };
        let local = |u: &Url| {
            matches!(u.host(), "localhost" | "local.fhir.org" | "127.0.0.1" | "[::1]")
                || u.host().ends_with(".localhost")
        };
        let known = Url::parse(url).is_ok_and(|u| {
            let trusted = |s: &Server| s.allow_http && Url::parse(&s.url).is_ok_and(|s| u.is_within(&s));
            self.settings.servers.iter().any(trusted) || local(&u)
        });
        if known { url.to_string() } else { format!("https://{rest}") }
    }

    pub fn get(&self, url: &str, accept: Option<&str>) -> Result<Fetched, Error> {
        let headers: Vec<(String, String)> =
            accept.iter().map(|a| ("Accept".to_string(), a.to_string())).collect();
        self.send(Method::Get, url, &headers, &[], &Manner::default())
    }

    pub fn get_with(&self, url: &str, headers: &[(String, String)]) -> Result<Fetched, Error> {
        self.send(Method::Get, url, headers, &[], &Manner::default())
    }

    /// Reads a resource, following redirects.
    pub fn send(
        &self,
        method: Method,
        url: &str,
        headers: &[(String, String)],
        body: &[u8],
        manner: &Manner,
    ) -> Result<Fetched, Error> {
        if self.is_forbidden {
            return Err(Error::refused("Access to the internet is not allowed by local security policy"));
        }
        let none = |e: String| Error::new(Kind::Address, e);
        let mut url = Url::parse(url).map_err(none)?;
        let mut headers = headers.to_vec();
        let mut tries = 0;
        for _ in 0..MAX_REQUESTS {
            // Java's own class for URLs comes before anything else that is looked at.
            url.check_as_java_url().map_err(|e| Error::new(Kind::Named("java.net.MalformedURLException"), e))?;
            let response = self.exchange(method, &url, &headers, body, manner, &mut tries)?;
            if !matches!(response.status, 301 | 302 | 307 | 308) {
                return Ok(Fetched { url: url.as_str().to_string(), response });
            }
            let missing = || Error::other(format!("Location header missing in {} redirect", response.status));
            let location = decode(response.header("Location").ok_or_else(missing)?).map_err(none)?;
            let next = url.resolve(&location).map_err(none)?;
            // What the settings have for a server is added in `admit`, for each request. This is for what a caller gives.
            if !next.is_same_server(&url) {
                headers.retain(|(name, _)| !is_secret(name));
            }
            url = next;
        }
        Err(Error::other("Stuck in redirect loop"))
    }

    /// Tests whether a URL may be used, and adds what its server needs to know.
    fn admit(&self, url: &Url, headers: &mut Vec<(String, String)>) -> Result<bool, Error> {
        // Java's class for URLs writes the scheme in small letters, and the rest as it is.
        let rest = url.as_str().get(url.scheme().len()..).unwrap_or_default();
        let refuse = |why: &str| Err(Error::refused(format!("{why}: {}{rest}", url.scheme())));
        let server = self.settings.server(url);
        match server {
            Some(s) if url.scheme() != "https" && !(url.scheme() == "http" && s.allow_http) => {
                return refuse("URL does not use permitted protocol");
            }
            None if self.settings.protect => {
                if url.scheme() != "https" {
                    return refuse("Refusing to fetch from non-https URL");
                }
                if url.server_name().is_none() {
                    return refuse("Refusing to fetch from URL with no host");
                }
                if BLOCKED_HOSTS.contains(&url.host().to_lowercase().trim_end_matches('.')) {
                    return refuse("Refusing to fetch from explicitly blocked host");
                }
            }
            _ => {}
        }
        if !matches!(url.scheme(), "http" | "https") || url.host().is_empty() {
            // Own text: the client of Java refuses these addresses in words that depend on the place.
            return refuse("Expected URL scheme 'http' or 'https' and a host");
        }
        let public_only = self.settings.protect && !server.is_some_and(|s| s.allow_private_network);
        // From here on only what will be connected to counts, not the text of the URL.
        let Some((host, _)) = url.destination() else {
            // JAVA-BUG(port-out-of-range): an address that the HTTP client cannot read gives null, whose host is asked
            // for. Right would be that the address is wrong.
            let null = "Cannot invoke \"okhttp3.HttpUrl.host()\" because \"httpUrl\" is null";
            return match public_only {
                true => Err(Error::new(Kind::Named("java.lang.NullPointerException"), null)),
                // Own text: the client of Java refuses these addresses in words that depend on the place.
                false => refuse("Expected a port from 1 to 65535, and a plain name or an address without a zone"),
            };
        };
        if public_only {
            // The client tests the addresses that a name leads to.
            match &host {
                Host::Address(a) => http::check_address(*a, &host.to_string()),
                Host::Name(n) => check_spelling(n),
            }.map_err(Error::refused)?;
        }
        let set = |headers: &mut Vec<(String, String)>, name: &str, value: String| {
            headers.retain(|(n, _)| !n.eq_ignore_ascii_case(name));
            headers.push((name.to_string(), value));
        };
        if let Some(s) = server {
            match &s.credentials {
                Credentials::None => {}
                Credentials::Token(t) => set(headers, "Authorization", format!("Bearer {t}")),
                Credentials::Basic(user, password) => {
                    let pair = encode_base64(format!("{user}:{password}").as_bytes(), false);
                    set(headers, "Authorization", format!("Basic {pair}"));
                }
                Credentials::ApiKey(k) => set(headers, "Api-Key", k.clone()),
            }
            for (name, value) in &s.headers {
                set(headers, name, value.clone());
            }
        }
        Ok(public_only)
    }

    /// One request, tried again as Java's `RetryInterceptor` does. It counts what came before a redirect as well.
    fn exchange(
        &self,
        method: Method,
        url: &Url,
        headers: &[(String, String)],
        body: &[u8],
        manner: &Manner,
        tries: &mut usize,
    ) -> Result<Response, Error> {
        let mut headers = headers.to_vec();
        if !headers.iter().any(|(n, _)| n.eq_ignore_ascii_case("User-Agent")) {
            headers.insert(0, ("User-Agent".into(), self.settings.user_agent.clone()));
        }
        let public_only = self.admit(url, &mut headers)?;
        let address = url.requested();
        let mut request = Request { method, url: &address, headers, body, timeout: manner.timeout, public_only };
        let begun = Instant::now();
        let in_time = |request: &mut Request| {
            let left = manner.most.map(|most| most.saturating_sub(begun.elapsed()).max(Duration::from_millis(1)));
            request.timeout = left.map_or(manner.timeout, |left| left.min(manner.timeout));
        };
        let last = loop {
            *tries += 1;
            in_time(&mut request);
            let failed = match self.attempt(&request, manner.log) {
                // Only with a log does Java read the body within the attempt.
                Err(e) if e.in_body && manner.log.is_none() => return Err(e),
                Err(e) if e.kind == Kind::Refused => return Err(e),
                Err(_) => {
                    sleep(self.pause);
                    None
                }
                Ok(r) if r.is_success() || r.is_redirect() => return Ok(r),
                Ok(r) => Some(r),
            };
            if *tries > manner.retries {
                break failed;
            }
        };
        match last {
            Some(r) => Ok(r),
            None => {
                in_time(&mut request);
                self.attempt(&request, manner.log)
            }
        }
    }

    fn attempt(&self, request: &Request, log: Option<&dyn Log>) -> Result<Response, Error> {
        let Some(log) = log else { return self.http.send(request) };
        let body = (request.method == Method::Post).then_some(request.body);
        log.request(request.method.name(), request.url.as_str(), &without_secrets(&request.headers), body);
        let start = Instant::now();
        let result = self.http.send(request);
        match &result {
            Ok(r) => {
                let headers = without_secrets(&r.headers);
                log.response(&Response { headers, ..r.clone() }, start.elapsed());
            }
            Err(e) => log.failure(e, start.elapsed()),
        }
        result
    }
}

/// How Java describes a response that is no success: as the server does, or with a text of its own. With HTTP/2, which
/// our client does not speak, servers have no words for it.
pub fn status_text(response: &Response) -> String {
    let status = response.status;
    if !response.reason.trim().is_empty() {
        return response.reason.clone();
    }
    let name = match status {
        300 => "Multiple Choices",
        301 => "Moved Permanently",
        302 => "Found",
        303 => "See Other",
        304 => "Not Modified",
        305 => "Use Proxy Deprecated",
        307 => "Temporary Redirect",
        308 => "Permanent Redirect",
        400 => "Bad Request",
        401 => "Unauthorized",
        402 => "Payment Required",
        403 => "Forbidden",
        404 => "Not Found",
        405 => "Method Not Allowed",
        406 => "Not Acceptable",
        407 => "Proxy Authentication Required",
        408 => "Request Timeout",
        409 => "Conflict",
        410 => "Gone",
        411 => "Length Required",
        412 => "Precondition Failed",
        413 => "Content Too Large",
        414 => "URI Too Long",
        415 => "Unsupported Media Type",
        416 => "Range Not Satisfiable",
        417 => "Expectation Failed",
        418 => "I'm a teapot",
        421 => "Misdirected Request",
        422 => "Unprocessable Content",
        423 => "Locked",
        424 => "Failed Dependency",
        425 => "Too Early Experimental",
        426 => "Upgrade Required",
        428 => "Precondition Required",
        429 => "Too Many Requests",
        431 => "Request Header Fields Too Large",
        451 => "Unavailable For Legal Reasons",
        500 => "Internal Server Error",
        501 => "Not Implemented",
        502 => "Bad Gateway",
        503 => "Service Unavailable",
        504 => "Gateway Timeout",
        505 => "HTTP Version Not Supported",
        506 => "Variant Also Negotiates",
        507 => "Insufficient Storage",
        508 => "Loop Detected",
        510 => "Not Extended",
        511 => "Network Authentication Required",
        _ => return format!("HTTP code {status}"),
    };
    format!("{status} {name}")
}

#[cfg(test)]
mod scheme_tests {
    use super::Access;

    #[test]
    fn says_what_java_says_about_other_schemes() {
        let said = |url: &str| Access::none().get(url, None).map(drop).unwrap_err().text;
        assert_eq!(said("urn:oid:1.2.3"), "unknown protocol: urn");
        assert_eq!(said("http://example.org/a"), "Refusing to fetch from non-https URL: http://example.org/a");
    }
}
