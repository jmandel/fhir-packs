//! The HTTP client that comes with the crate: `ureq` for HTTP/1.1, `rustls` for TLS, and `rustls-rustcrypto`
//! for cryptography. All of it is Rust; nothing builds or links C or assembly.
//!
//! # How far this can be trusted
//!
//! - `rustls` and its certificate checks (`rustls-webpki`) are mature and in wide use. Cure53 audited
//!   them in 2020; the versions used here are later.
//! - `rustls-rustcrypto`, which connects `rustls` to the RustCrypto algorithms, is a **pre-release**
//!   (0.1.0-pre.0). It has not been audited, and its authors say not to use it in production.
//! - The RustCrypto algorithms are widely used. By their own documentation, `aes-gcm` and
//!   `chacha20poly1305` were audited by NCC Group without significant findings; `p256`, `p384` and `ecdsa`
//!   have never been audited; and `rsa` was audited, but has changed much since. The documentation of
//!   `x25519-dalek` mentions no audit. The timing weakness of `rsa` (RUSTSEC-2023-0071) concerns private
//!   keys, and this client has none.
//! - `ureq` is in wide use; its documentation mentions no audit.
//!
//! The usual providers for `rustls`, `ring` and `aws-lc-rs`, are better tested, but contain C and assembly. An
//! application for which that matters more should implement [`Http`] with its own client, and turn off the
//! feature `http-client`.
//!
//! What goes wrong with a weak provider is that someone on the network path could read or change what is
//! exchanged. The validator sends codes and value sets, and it receives answers and definitions that its
//! results depend on. It never executes what it receives.
//!
//! Certificates and host names are always verified, against Mozilla's list of authorities unless
//! [`Client::trusting`] names others. There is no option to turn that off.

use super::http::{check_address, Error, Http, Kind, Method, Request, Response};
use super::url::Url;
use rustls_pki_types::{pem::PemObject, CertificateDer};
use std::cell::Cell;
use std::net::{IpAddr, SocketAddr};
use std::sync::Arc;
use std::time::Duration;
use ureq::config::Config;
use ureq::http::Uri;
use ureq::tls::{Certificate, RootCerts, TlsConfig, TlsProvider};
use ureq::unversioned::resolver::{DefaultResolver, ResolvedSocketAddrs, Resolver};
use ureq::unversioned::transport::{ConnectionDetails, Connector, NextTimeout, RustlsConnector, TcpConnector};
use ureq::Agent;

/// How the text begins if a response has more than its limit.
// Own text: Java has no limit.
pub(super) const TOO_LONG: &str = "The response is larger than";

/// The largest FHIR packages are below 100 MB, and the largest expansions far below that.
const MAX_BODY: u64 = 512 << 20;
/// For a whole exchange, so that a server cannot hold us with a byte now and then.
const MAX_TIME: Duration = Duration::from_secs(600);

pub struct Client {
    anywhere: Agent,
    public: Agent,
    max_body: u64,
}

impl Default for Client {
    fn default() -> Client {
        Client::new(RootCerts::WebPki)
    }
}

/// Resolves names, and refuses those that lead to an address that is not public. The connection then uses the
/// addresses that were tested: `ureq` asks for them once for each connection, and nothing looks the name up again.
#[derive(Debug)]
struct Tested<R> {
    resolver: R,
    test: fn(IpAddr, &str) -> Result<(), String>,
}

/// Tells our refusal from other errors.
#[derive(Debug)]
struct NotPublic(String);

impl std::fmt::Display for NotPublic {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for NotPublic {}

impl<R: Resolver> Resolver for Tested<R> {
    fn resolve(&self, uri: &Uri, config: &Config, timeout: NextTimeout) -> Result<ResolvedSocketAddrs, ureq::Error> {
        let addresses = self.resolver.resolve(uri, config, timeout)?;
        for a in addresses.iter() {
            (self.test)(a.ip(), uri.host().unwrap_or_default())
                .map_err(|e| ureq::Error::Other(Box::new(NotPublic(e))))?;
        }
        Ok(addresses)
    }
}

/// Gives time as Java's client does: each address of a host has the whole time for a connection, and the TLS handshake
/// has that time again. The library shares it out among all of these, so that a server that is slow with its handshake
/// would fail with us and not with Java. Java begins with the next address while it still waits for the first; here it is
/// one after the other.
#[derive(Debug, Default)]
struct Direct {
    tcp: TcpConnector,
    tls: RustlsConnector,
}

/// No server at an address, or one that begins no TLS session in time.
#[derive(Debug)]
enum Unanswered {
    Nobody(String),
    Silent,
}

impl std::fmt::Display for Unanswered {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        match self {
            Unanswered::Nobody(address) => write!(f, "Failed to connect to {address}"),
            Unanswered::Silent => f.write_str("Read timed out"),
        }
    }
}

impl std::error::Error for Unanswered {}

type Plain = <TcpConnector as Connector<()>>::Out;

thread_local! {
    /// Whether the exchange of this thread made a connection of its own, and did not take one that was kept.
    static CONNECTED: Cell<bool> = const { Cell::new(false) };
}

impl Connector<()> for Direct {
    type Out = <RustlsConnector as Connector<Plain>>::Out;

    fn connect(&self, details: &ConnectionDetails, _: Option<()>) -> Result<Option<Self::Out>, ureq::Error> {
        CONNECTED.set(true);
        // With other addresses, and the time counted from now, unless it is what is left for the whole exchange.
        let from_now = |addrs: ResolvedSocketAddrs| {
            let is_ours = details.timeout.reason == ureq::Timeout::Connect;
            let now = if is_ours { (details.current_time)() } else { details.now };
            ConnectionDetails {
                uri: details.uri,
                addrs,
                config: details.config,
                request_level: details.request_level,
                resolver: details.resolver,
                now,
                timeout: details.timeout,
                current_time: details.current_time.clone(),
                run_connector: details.run_connector.clone(),
                register_shutdown: details.register_shutdown.clone(),
            }
        };
        let mut first = None;
        for address in &details.addrs {
            let mut one = ResolvedSocketAddrs::from_fn(|_| *address);
            one.push(*address);
            let plain = match self.tcp.connect(&from_now(one), None::<()>) {
                Ok(plain) => plain,
                Err(e) => {
                    first.get_or_insert_with(|| named(e, details.uri, address));
                    continue;
                }
            };
            return self.tls.connect(&from_now(details.addrs.clone()), plain).map_err(|e| match e {
                ureq::Error::Timeout(ureq::Timeout::Connect) => ureq::Error::Other(Box::new(Unanswered::Silent)),
                e => e,
            });
        }
        Err(first.unwrap_or(ureq::Error::HostNotFound))
    }
}

/// With the address in Java's notation, if nobody is there.
fn named(error: ureq::Error, uri: &Uri, address: &SocketAddr) -> ureq::Error {
    use std::io::ErrorKind::*;
    let is_nobody = match &error {
        ureq::Error::Io(e) => matches!(e.kind(), ConnectionRefused | HostUnreachable | NetworkUnreachable),
        e => matches!(e, ureq::Error::ConnectionFailed),
    };
    if !is_nobody {
        return error;
    }
    let host = uri.host().unwrap_or_default().trim_matches(['[', ']']);
    let name = if host.parse::<IpAddr>().is_ok() { "" } else { host };
    let ip = match address.ip() {
        IpAddr::V4(ip) => ip.to_string(),
        IpAddr::V6(ip) => format!("[{}]", ip.segments().map(|s| format!("{s:x}")).join(":")),
    };
    ureq::Error::Other(Box::new(Unanswered::Nobody(format!("{name}/{ip}:{}", address.port()))))
}

/// Whether the server ended a connection without an answer.
fn is_dropped(error: &ureq::Error) -> bool {
    use std::io::ErrorKind::*;
    matches!(error, ureq::Error::Io(e) if matches!(e.kind(), UnexpectedEof | ConnectionReset | ConnectionAborted | BrokenPipe))
}

/// Applies a timeout to a request, and perhaps has it use a new connection. The type of what `ureq` returns for it cannot
/// be named.
macro_rules! within {
    ($config:expr, $timeout:expr, $is_new:expr) => {{
        let t = Some($timeout);
        let config = $config.timeout_connect(t).timeout_per_read(t).timeout_per_write(t);
        if $is_new { config.max_idle_age(Duration::ZERO).build() } else { config.build() }
    }};
}

impl Client {
    fn new(roots: RootCerts) -> Client {
        Client::with(roots, DefaultResolver::default(), Tested { resolver: DefaultResolver::default(), test: check_address })
    }

    fn with(roots: RootCerts, anywhere: impl Resolver, public: impl Resolver) -> Client {
        let config = || {
            let tls = TlsConfig::builder()
                .provider(TlsProvider::Rustls)
                .unversioned_rustls_crypto_provider(Arc::new(rustls_rustcrypto::provider()))
                .root_certs(roots.clone())
                .build();
            Agent::config_builder()
                .tls_config(tls)
                .http_status_as_error(false)
                .max_redirects(0)
                .max_redirects_will_error(false)
                // Java does not look at the environment either.
                .proxy(None)
                .timeout_global(Some(MAX_TIME))
                .build()
        };
        Client {
            anywhere: Agent::with_parts(config(), Direct::default(), anywhere),
            public: Agent::with_parts(config(), Direct::default(), public),
            max_body: MAX_BODY,
        }
    }

    /// A client that trusts the certificate authorities in a PEM file, and no others.
    pub fn trusting(pem: &[u8]) -> Result<Client, String> {
        let certificates: Vec<Certificate<'static>> = CertificateDer::pem_slice_iter(pem)
            .map(|c| c.map(|c| Certificate::from_der(&c).to_owned()).map_err(|e| format!("{e:?}")))
            .collect::<Result<_, _>>()?;
        match certificates.is_empty() {
            // Own text: about the certificates of this system.
            true => Err("no certificates found".into()),
            false => Ok(Client::new(RootCerts::new_with_certs(&certificates))),
        }
    }

    /// Limits the size of a response, after decompression.
    pub fn with_limit(self, bytes: u64) -> Client {
        Client { max_body: bytes, ..self }
    }

    /// A server may drop a connection that was kept at any time, also when the next request is on its way. As in Java's
    /// client, that is no failure: the request goes out again on a new connection.
    fn exchange(&self, r: &Request) -> Result<Response, (bool, ureq::Error)> {
        CONNECTED.set(false);
        match self.exchange_on(r, false) {
            Err((false, e)) if is_dropped(&e) && !CONNECTED.get() => self.exchange_on(r, true),
            result => result,
        }
    }

    fn exchange_on(&self, r: &Request, is_new: bool) -> Result<Response, (bool, ureq::Error)> {
        let agent = if r.public_only { &self.public } else { &self.anywhere };
        let mut parts = ureq::http::Request::builder().uri(address(r.url).map_err(|e| (false, e))?);
        for (name, value) in &r.headers {
            parts = parts.header(name, value);
        }
        let sent = match r.method {
            Method::Get => parts.method("GET").body(()).map_err(ureq::Error::from).and_then(|q| {
                agent.run(within!(agent.configure_request(q), r.timeout, is_new))
            }),
            Method::Post => parts.method("POST").body(r.body).map_err(ureq::Error::from).and_then(|q| {
                agent.run(within!(agent.configure_request(q), r.timeout, is_new))
            }),
        };
        let mut response = sent.map_err(|e| (false, e))?;
        let headers = response.headers().iter();
        let text = |v: &[u8]| crate::utf8::decode(v).into_owned();
        let headers = headers.map(|(n, v)| (n.to_string(), text(v.as_bytes()))).collect();
        let status = response.status();
        // We do not see the words of the server. Java does with HTTP/1.1, which it always speaks without TLS; with TLS it is
        // mostly HTTP/2, which has none.
        let is_plain = r.url.scheme() == "http";
        let reason = status.canonical_reason().filter(|_| is_plain).unwrap_or_default().to_string();
        let body = response.body_mut().with_config().limit(self.max_body).read_to_vec();
        Ok(Response { status: status.as_u16(), reason, headers, body: body.map_err(|e| (true, e))? })
    }
}

impl Http for Client {
    fn send(&self, request: &Request) -> Result<Response, Error> {
        self.exchange(request).map_err(|(in_body, e)| describe(request, in_body, e))
    }
}

/// The address for the library, which reads it once more. It is made from what was admitted, so that there is only one way to
/// read it, and never has the name of a user, which Java leaves out as well.
fn address(url: &Url) -> Result<Uri, ureq::Error> {
    let nowhere = || ureq::Error::BadUri(url.as_str().to_string());
    let authority = url.destination_text().ok_or_else(nowhere)?;
    let parts = Uri::builder().scheme(url.scheme()).authority(authority).path_and_query(url.target());
    parts.build().map_err(ureq::Error::from)
}

/// The text Java's client has for a failure, where there is one that says the same.
fn describe(request: &Request, in_body: bool, error: ureq::Error) -> Error {
    use std::io::ErrorKind::*;
    let host = request.url.destination().map(|(host, _)| host.to_string()).unwrap_or_default();
    let unknown = |why: &str| (Kind::UnknownHost, format!("{host}: {why}"));
    let (kind, text) = match &error {
        ureq::Error::Other(e) if e.is::<NotPublic>() => (Kind::UnknownHost, e.to_string()),
        ureq::Error::Other(e) if e.is::<Unanswered>() => match e.downcast_ref() {
            Some(Unanswered::Silent) => (Kind::Timeout, e.to_string()),
            _ => (Kind::Connection, e.to_string()),
        },
        // Java's text: from the system, through InetAddress.
        ureq::Error::HostNotFound => unknown("Name or service not known"),
        ureq::Error::BadUri(_) | ureq::Error::Http(_) => (Kind::Refused, error.to_string()),
        ureq::Error::Timeout(ureq::Timeout::Connect) => (Kind::Timeout, "Connect timed out".to_string()),
        ureq::Error::Timeout(_) => (Kind::Timeout, "timeout".into()),
        ureq::Error::BodyExceedsLimit(n) => (Kind::Other, format!("{TOO_LONG} {n} bytes")),
        ureq::Error::Rustls(e) => (Kind::Tls, distrust(e)),
        ureq::Error::Io(e) => match e.kind() {
            TimedOut | WouldBlock => (Kind::Timeout, "timeout".into()),
            UnexpectedEof if !in_body => (Kind::Other, format!("unexpected end of stream on {}/...", origin(request.url))),
            UnexpectedEof => (Kind::Other, "unexpected end of stream".into()),
            ConnectionReset => (Kind::Other, "Connection reset".into()),
            // The resolver of the operating system has no kind of its own for this. Java has its words, too.
            // No text: what the system says.
            _ if e.to_string().contains("failed to lookup address") => {
                // Java's text: from the system, through InetAddress.
                unknown(e.to_string().split_once("information: ").map_or("Name or service not known", |(_, why)| why))
            }
            _ if e.get_ref().is_some_and(|e| e.is::<rustls::Error>()) => {
                let inner = e.get_ref().and_then(|e| e.downcast_ref::<rustls::Error>());
                (Kind::Tls, inner.map_or_else(|| e.to_string(), distrust))
            }
            _ => (Kind::Other, e.to_string()),
        },
        e => (Kind::Other, e.to_string()),
    };
    Error { kind, text, in_body }
}

fn origin(url: &Url) -> String {
    format!("{}://{}", url.scheme(), url.destination_text().unwrap_or_default())
}

/// What is wrong with a certificate. Java's text is known for one that no authority of ours has signed.
fn distrust(error: &rustls::Error) -> String {
    let text = error.to_string();
    let is_unknown = matches!(error, rustls::Error::InvalidCertificate(rustls::CertificateError::UnknownIssuer));
    match is_unknown || text.contains("CaUsedAsEndEntity") {
        // Java's text: the Java machine, in three parts.
        true => "(certificate_unknown) PKIX path building failed: sun.security.provider.certpath.SunCertPathBuilderException: \
                 unable to find valid certification path to requested target".into(),
        false => text,
    }
}

// Only Linux has the whole of 127.0.0.0/8 without further setup.
#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::super::access::{Access, Credentials, Server, Settings};
    use super::*;
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::sync::atomic::{AtomicUsize, Ordering::SeqCst};
    use std::sync::Mutex;

    /// Gives other addresses each time that it is asked.
    #[derive(Debug, Clone)]
    struct Fickle(Arc<Mutex<Vec<Vec<IpAddr>>>>, u16);

    impl Resolver for Fickle {
        fn resolve(&self, _: &Uri, _: &Config, _: NextTimeout) -> Result<ResolvedSocketAddrs, ureq::Error> {
            let mut found = ResolvedSocketAddrs::from_fn(|_| SocketAddr::from(([0, 0, 0, 0], 0)));
            for ip in self.0.lock().unwrap().remove(0) {
                found.push(SocketAddr::new(ip, self.1));
            }
            Ok(found)
        }
    }

    /// Listeners at 127.0.0.2 and 127.0.0.1 with the same port. One that is free at the first may be in use at the second.
    fn outside_and_inside() -> (TcpListener, TcpListener) {
        let pair = || {
            let outside = TcpListener::bind("127.0.0.2:0")?;
            let inside = TcpListener::bind(("127.0.0.1", outside.local_addr()?.port()))?;
            Ok::<_, std::io::Error>((outside, inside))
        };
        (0..100).find_map(|_| pair().ok()).expect("a port that is free at both addresses")
    }

    /// Counts the connections, and answers each of them once.
    fn listen(listener: TcpListener) -> (u16, Arc<AtomicUsize>) {
        let port = listener.local_addr().unwrap().port();
        let count = Arc::new(AtomicUsize::new(0));
        let counter = count.clone();
        std::thread::spawn(move || {
            for mut stream in listener.incoming().flatten() {
                counter.fetch_add(1, SeqCst);
                let _ = stream.read(&mut [0; 4096]);
                let _ = stream.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{}");
            }
        });
        (port, count)
    }

    /// Here 127.0.0.2 and 127.0.0.3 stand for public addresses, and 127.0.0.1 for one that is not.
    #[test]
    fn connects_to_the_addresses_that_were_tested() {
        let test = |a: IpAddr, host: &str| match a.to_string().as_str() {
            "127.0.0.2" | "127.0.0.3" => Ok(()),
            _ => Err(format!("{host}: {a}")),
        };
        let (outside, inside) = outside_and_inside();
        let ((port, outside), (_, inside)) = (listen(outside), listen(inside));
        let ip = |n: u8| IpAddr::from([127, 0, 0, n]);
        let ask = |answers: &[&[u8]]| {
            let answers = Arc::new(Mutex::new(answers.iter().map(|a| a.iter().map(|n| ip(*n)).collect()).collect::<Vec<Vec<_>>>()));
            let resolver = Fickle(answers.clone(), port);
            let client = Client::with(RootCerts::WebPki, resolver.clone(), Tested { resolver, test });
            // Plain http is refused above the client, so that this asks the client itself.
            let url = Url::parse(&format!("http://a.example:{port}/x")).unwrap();
            let send = move || {
                let timeout = Duration::from_secs(20);
                client.send(&Request { method: Method::Get, url: &url, headers: vec![], body: &[], timeout, public_only: true })
            };
            (send, answers)
        };
        let counts = || (outside.load(SeqCst), inside.load(SeqCst));
        // One lookup for one connection. With a second one in between, this would reach the inside.
        let (send, left) = ask(&[&[2], &[1], &[2]]);
        assert_eq!(send().unwrap().status, 200);
        assert_eq!((left.lock().unwrap().len(), counts()), (2, (1, 0)));
        // The next request looks the name up again, tests what it gets, and is refused.
        assert_eq!(send().unwrap_err().text, "a.example: 127.0.0.1");
        assert_eq!((left.lock().unwrap().len(), counts()), (1, (1, 0)));
        assert_eq!((send().unwrap().status, counts()), (200, (2, 0)));
        // One address among several that may not be used is enough.
        assert!(ask(&[&[2, 1]]).0().is_err() && ask(&[&[1, 2]]).0().is_err());
        assert_eq!(counts(), (2, 0));
        // If nobody is at the first address, the next one is taken from the same answer.
        let (send, left) = ask(&[&[3, 2], &[1]]);
        assert_eq!((send().unwrap().status, left.lock().unwrap().len(), counts()), (200, 1, (3, 0)));
    }

    /// Answers one request on each connection, and drops it when the next one comes although it seemed to stay.
    fn listen_once(listener: TcpListener) -> (u16, Arc<AtomicUsize>) {
        let port = listener.local_addr().unwrap().port();
        let count = Arc::new(AtomicUsize::new(0));
        let counter = count.clone();
        std::thread::spawn(move || {
            for mut stream in listener.incoming().flatten() {
                counter.fetch_add(1, SeqCst);
                std::thread::spawn(move || {
                    let _ = stream.read(&mut [0; 4096]);
                    let _ = stream.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\n{}");
                    // With the request unread, this is a reset.
                    let _ = stream.peek(&mut [0]);
                });
            }
        });
        (port, count)
    }

    /// A kept connection that the server drops is replaced by one to an address that was tested as well.
    #[test]
    fn tests_the_addresses_again_when_a_kept_connection_is_replaced() {
        let test = |a: IpAddr, _: &str| if a.to_string() == "127.0.0.2" { Ok(()) } else { Err("inside".into()) };
        let (outside, inside) = outside_and_inside();
        let ((port, outside), (_, inside)) = (listen_once(outside), listen(inside));
        let url = Url::parse(&format!("http://a.example:{port}/x")).unwrap();
        for (last, expected) in [(2, Ok(200)), (1, Err("inside".to_string()))] {
            let before = outside.load(SeqCst);
            let answers = [2, 2, last].map(|n| vec![IpAddr::from([127, 0, 0, n])]);
            let answers = Arc::new(Mutex::new(answers.to_vec()));
            let resolver = Fickle(answers.clone(), port);
            let client = Client::with(RootCerts::WebPki, resolver.clone(), Tested { resolver, test });
            let send = || {
                let timeout = Duration::from_secs(20);
                let request = Request { method: Method::Get, url: &url, headers: vec![], body: &[], timeout, public_only: true };
                client.send(&request).map(|r| r.status).map_err(|e| e.text)
            };
            assert_eq!(send(), Ok(200));
            assert_eq!(outside.load(SeqCst) - before, 1);
            assert_eq!(send(), expected);
            assert_eq!(answers.lock().unwrap().len(), 0, "the name was looked up again for the new connection");
            assert_eq!((outside.load(SeqCst) - before, inside.load(SeqCst)), (if last == 2 { 2 } else { 1 }, 0));
        }
    }

    /// The same through `Access`, which tries again after a connection that failed.
    #[test]
    fn tests_the_addresses_of_every_attempt() {
        let test = |a: IpAddr, _: &str| if a.to_string() == "127.0.0.3" { Ok(()) } else { Err("inside".into()) };
        let (port, inside) = listen(TcpListener::bind("127.0.0.1:0").unwrap());
        let ip = |n: u8| vec![IpAddr::from([127, 0, 0, n])];
        // Nobody is at the first address; the later attempts are led inside.
        let answers = Arc::new(Mutex::new(vec![ip(3), ip(1), ip(1), ip(1), ip(1)]));
        let resolver = Fickle(answers.clone(), port);
        let client = Client::with(RootCerts::WebPki, resolver.clone(), Tested { resolver, test });
        let access = Access::new(Arc::new(client), Settings::default()).with_pause(Duration::ZERO);
        let error = access.get(&format!("https://a.example:{port}/x"), None).unwrap_err();
        assert_eq!((error.kind, error.text.as_str()), (Kind::UnknownHost, "inside"));
        assert!(answers.lock().unwrap().len() < 4, "it was tried again");
        assert_eq!(inside.load(SeqCst), 0);
    }

    /// A package server that leads to this computer, by its number or by a name that points here, also its own name.
    #[test]
    fn tests_where_a_redirect_leads() {
        let test = |a: IpAddr, host: &str| if a.to_string() == "127.0.0.2" { Ok(()) } else { check_address(a, host) };
        let (outside, inside) = outside_and_inside();
        let (port, inside) = listen(inside);
        let target = Arc::new(Mutex::new(String::new()));
        let location = target.clone();
        let asked = Arc::new(AtomicUsize::new(0));
        let count = asked.clone();
        std::thread::spawn(move || {
            for mut stream in outside.incoming().flatten() {
                count.fetch_add(1, SeqCst);
                let _ = stream.read(&mut [0; 4096]);
                let head = format!("HTTP/1.1 302 Found\r\nLocation: {}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n", location.lock().unwrap());
                let _ = stream.write_all(head.as_bytes());
            }
        });
        let server = Server {
            url: format!("http://packages.example:{port}"),
            kind: None,
            credentials: Credentials::None,
            headers: vec![],
            allow_http: true,
            allow_private_network: false,
        };
        let ip = |n: u8| vec![IpAddr::from([127, 0, 0, n])];
        for (to, why) in [
            (format!("https://127.0.0.1:{port}/"), "Refusing to fetch from non-public address 127.0.0.1"),
            (format!("https://2130706433:{port}/"), ""),
            (format!("https://0x7f.1:{port}/"), ""),
            (format!("https://[::1]:{port}/"), "Refusing to fetch from non-public address"),
            (format!("https://[::ffff:127.0.0.1]:{port}/"), "Refusing to fetch from non-public address 127.0.0.1"),
            (format!("https://localhost:{port}/"), ""),
            (format!("https://points-here.example:{port}/"), "Refusing to fetch from non-public address 127.0.0.1 for host points-here.example"),
            // The same server, which now has another address.
            (format!("http://packages.example:{port}/next"), "Refusing to fetch from non-public address 127.0.0.1 for host packages.example"),
            ("/next".to_string(), "Refusing to fetch from non-public address 127.0.0.1 for host packages.example"),
            (format!("http://points-here.example:{port}/"), "Refusing to fetch from non-https URL"),
        ] {
            *target.lock().unwrap() = to.clone();
            let before = asked.load(SeqCst);
            let resolver = Fickle(Arc::new(Mutex::new([vec![ip(2)], vec![ip(1); 8]].concat())), port);
            let client = Client::with(RootCerts::WebPki, resolver.clone(), Tested { resolver, test });
            let settings = Settings { servers: vec![server.clone()], ..Settings::default() };
            let access = Access::new(Arc::new(client), settings).with_pause(Duration::ZERO);
            let error = access.get(&format!("http://packages.example:{port}/x"), None).unwrap_err();
            assert!(error.text.contains(why), "{to}: {}", error.text);
            assert_eq!((asked.load(SeqCst) - before, inside.load(SeqCst)), (1, 0), "{to}: {}", error.text);
        }
    }
}
