//! What an HTTP client has to do.

use super::url::Url;
use std::net::IpAddr;
use std::time::Duration;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Method {
    Get,
    Post,
}

impl Method {
    pub fn name(self) -> &'static str {
        match self {
            Method::Get => "GET",
            Method::Post => "POST",
        }
    }
}

/// A single exchange with a server.
#[derive(Debug, Clone)]
pub struct Request<'a> {
    pub method: Method,
    /// Already read, and admitted as it was read. A client must connect to [`Url::destination`], and must not read the text
    /// of the URL in a way of its own: that could lead to another server than the one that was admitted.
    pub url: &'a Url,
    pub headers: Vec<(String, String)>,
    /// The body of a `POST`.
    pub body: &'a [u8],
    /// For connecting, and for each time that the server keeps us waiting.
    pub timeout: Duration,
    /// Whether only addresses that [`is_public`] accepts may be used.
    pub public_only: bool,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Response {
    pub status: u16,
    /// What the server says about the status, if that is known.
    pub reason: String,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

impl Response {
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers.iter().find(|(n, _)| n.eq_ignore_ascii_case(name)).map(|(_, v)| v.as_str())
    }

    pub fn is_success(&self) -> bool {
        (200..300).contains(&self.status)
    }

    pub fn is_redirect(&self) -> bool {
        matches!(self.status, 300..=303 | 307 | 308)
    }

    pub fn text(&self) -> String {
        crate::utf8::decode(&self.body).into_owned()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// The name could not be resolved, or only to addresses that may not be used.
    UnknownHost,
    /// There was no connection.
    Connection,
    Timeout,
    /// There was no secure connection, for example because the certificate is not valid.
    Tls,
    /// The request was never sent, because it is not allowed or makes no sense.
    Refused,
    /// The address is none, or a server names one that is none.
    Address,
    /// Another exception of Java.
    Named(&'static str),
    Other,
}

/// Why there is no response. The text is that of the Java exception as far as possible, since it can
/// become part of the validator's output.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Error {
    pub kind: Kind,
    pub text: String,
    /// The response began, but could not be read to its end.
    pub in_body: bool,
}

impl Error {
    pub fn new(kind: Kind, text: impl Into<String>) -> Error {
        Error { kind, text: text.into(), in_body: false }
    }

    pub fn refused(text: impl Into<String>) -> Error {
        Error::new(Kind::Refused, text)
    }

    pub fn other(text: impl Into<String>) -> Error {
        Error::new(Kind::Other, text)
    }

    /// The class of the Java exception.
    pub fn class(&self) -> &'static str {
        match self.kind {
            Kind::UnknownHost => "java.net.UnknownHostException",
            Kind::Connection => "java.net.ConnectException",
            Kind::Timeout => "java.net.SocketTimeoutException",
            Kind::Tls => "javax.net.ssl.SSLHandshakeException",
            // The body ended before it should have.
            Kind::Other if self.in_body && self.text == "unexpected end of stream" => "java.net.ProtocolException",
            Kind::Named(class) => class,
            Kind::Address => "java.lang.IllegalArgumentException",
            Kind::Refused | Kind::Other => "java.io.IOException",
        }
    }

    /// What Java writes for the exception itself, with its class.
    pub fn described(&self) -> String {
        format!("{}: {}", self.class(), self.text)
    }
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str(&self.text)
    }
}

/// An HTTP client. An implementation must
///
/// - verify the server's certificate and host name for `https`,
/// - return redirects as responses, and not follow them: [`Access`](super::Access) checks every address,
/// - connect to the [`destination`](Url::destination) of the URL and to nothing else,
/// - if `public_only` is set, connect only to an address that it has tested with [`check_address`]. Testing
///   the name before and then connecting by name is not enough, since the name may resolve differently
///   the second time,
/// - limit the size of a response, and the time it takes,
/// - send no request of its own accord a second time.
pub trait Http: Send + Sync {
    fn send(&self, request: &Request) -> Result<Response, Error>;
}

/// Whether an address belongs to the public internet: by the rules of Java's `ManagedWebAccessUtils`, and by some that it lacks.
pub fn is_public(address: IpAddr) -> bool {
    match address {
        IpAddr::V4(a) => {
            let [first, second, ..] = a.octets();
            !(first == 0
                || a.is_loopback()
                || a.is_link_local()
                || a.is_private()
                || a.is_multicast()
                // Carrier-grade NAT, and Oracle's metadata service.
                || (first == 100 && (64..128).contains(&second))
                // Java only has 192.0.0.192 of these.
                || a.octets()[..3] == [192, 0, 0]
                // Not in Java: networks for tests of equipment, and those kept for later, with the address for all.
                || (first == 198 && matches!(second, 18 | 19))
                || first >= 240)
        }
        IpAddr::V6(a) => {
            // Java turns mapped addresses into IPv4 ones by itself.
            if let Some(v4) = a.to_ipv4_mapped() {
                return is_public(IpAddr::V4(v4));
            }
            let [s0, s1, rest @ ..] = a.segments();
            let inner = |high: u16, low: u16| is_public(IpAddr::V4((u32::from(high) << 16 | u32::from(low)).into()));
            let zeros = |n: usize| a.segments()[..n].iter().all(|s| *s == 0);
            // Not in Java: other forms of IPv6 that can lead to an IPv4 address, as such or by a translator, and the block that
            // leads nowhere.
            let is_translated = zeros(6)
                || zeros(4) && rest[2..4] == [0xffff, 0]
                || (s0 == 0x64 && s1 == 0xff9b && rest[0] == 1)
                || (s0 == 0x2002 && !inner(s1, rest[0]))
                || (s0 == 0x2001 && s1 == 0)
                || (s0 == 0x100 && s1 == 0 && rest[..2] == [0, 0]);
            // An IPv4 address in the last part of NAT64 ones is not looked at, so all are refused.
            let nat64 = s0 == 0x64 && s1 == 0xff9b && rest[..4] == [0; 4];
            !(a.is_unspecified()
                || a.is_loopback()
                || a.is_multicast()
                // Link-local, site-local and unique local addresses.
                || (0xfe80..=0xfeff).contains(&s0)
                || s0 & 0xfe00 == 0xfc00
                || nat64
                || is_translated)
        }
    }
}

/// The error for an address that is not public.
pub fn check_address(address: IpAddr, host: &str) -> Result<(), String> {
    if is_public(address) {
        return Ok(());
    }
    // As Java writes it: without a shorter form for zeros, and mapped addresses as IPv4 ones.
    let text = match address.to_canonical() {
        IpAddr::V4(a) => a.to_string(),
        IpAddr::V6(a) => a.segments().map(|s| format!("{s:x}")).join(":"),
    };
    Err(format!("Refusing to fetch from non-public address {text} for host {host}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tells_public_addresses() {
        let private = [
            "0.0.0.0", "0.1.2.3", "127.0.0.1", "127.9.9.9", "10.0.0.1", "172.16.0.1", "172.31.255.255",
            "192.168.1.1", "169.254.169.254", "100.64.0.1", "100.127.0.1", "192.0.0.192", "224.0.0.1",
            "::", "::1", "fe80::1", "febf::1", "fec0::1", "fc00::1", "fd12::1", "ff02::1",
            "64:ff9b::a00:1", "::ffff:10.0.0.1", "::ffff:127.0.0.1",
            // These are public for Java.
            "192.0.0.1", "198.18.0.1", "198.19.255.255", "240.0.0.1", "255.255.255.255", "::127.0.0.1", "::10.0.0.1", "::ffff:0:10.0.0.1",
            "64:ff9b:1::a00:1", "2002:7f00:1::", "2002:a00:1::1", "2001:0:7f00:1::1", "100::1",
        ];
        for a in private {
            assert!(!is_public(a.parse().unwrap()), "{a}");
        }
        for a in ["8.8.8.8", "100.63.0.1", "100.128.0.1", "172.32.0.1", "192.0.1.1", "198.17.0.1", "198.20.0.1", "223.255.255.255", "2606:4700::1", "::ffff:8.8.8.8", "2002:808:808::1", "2001:4860::1", "100:1::1"] {
            assert!(is_public(a.parse().unwrap()), "{a}");
        }
    }
}
