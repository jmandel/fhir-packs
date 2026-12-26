//! URLs as `java.net.URI` reads them, with its error texts.

use crate::fhirpath::text::digit;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

/// The schemes for which Java makes a URL. Others it refuses before it asks whether they are allowed.
const JAVA_SCHEMES: [&str; 8] = ["http", "https", "file", "ftp", "jar", "jmod", "jrt", "mailto"];

/// Where to connect to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Host {
    /// In small letters. It may lead anywhere, so its addresses have to be looked at.
    Name(String),
    /// Never an IPv4 address in the form of an IPv6 one.
    Address(IpAddr),
}

impl std::fmt::Display for Host {
    /// Without the brackets of an IPv6 address.
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        match self {
            Host::Name(n) => f.write_str(n),
            Host::Address(a) => a.fmt(f),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Url {
    text: String,
    scheme: String,
    /// Host and port as written; empty if there is none.
    authority: String,
    /// Host and port as written. They are told apart here once, when the URL is read, so that whatever decides about a
    /// request and whatever connects mean the same server.
    host: String,
    port: String,
    /// Where the path begins in the text.
    path: usize,
}

/// The first thing that Java refuses, as it reports it.
pub fn check(text: &str) -> Result<(), String> {
    Reader { text }.address().map(drop)
}

/// The host as `new URI(text).getHost()` gives it: `None` if Java cannot read the text, and "null" if it has no host.
pub fn java_host(text: &str) -> Option<String> {
    let host = Reader { text }.address().ok()?;
    Some(host.unwrap_or("null").to_string())
}

const USER_INFO: &str = "_-!.~'()*%;:&=+$,";
/// The name of a server that is known to some registry, without host and port.
const REGISTRY: &str = "_-!.~'()*%$,;:@&=+";
const SERVER: &str = "_-!.~'()*%;:&=+$,.@[]";
const PATH: &str = "_-!.~'()*%:@&=+$,;/";
const ANY: &str = "_-!.~'()*%;/?:@&=+$,[]";

/// Reads an address in the order in which `java.net.URI` does, which decides what it complains about first. Places are bytes.
struct Reader<'t> {
    text: &'t str,
}

impl<'t> Reader<'t> {
    fn fail<T>(&self, why: &str, at: usize) -> Result<T, String> {
        crate::budget::look_for(self.text.len());
        Err(format!("{why} at index {}: {}", self.text[..at].encode_utf16().count(), self.text))
    }

    /// Where the first of these characters is, or else the end.
    fn find(&self, from: usize, to: usize, wanted: &str) -> usize {
        self.text[from..to].find(|c| wanted.contains(c)).map_or(to, |at| from + at)
    }

    fn has(&self, at: usize, to: usize, wanted: char) -> bool {
        self.text[at..to].starts_with(wanted)
    }

    /// Up to where there are only letters and digits, these characters, and with `%` among them what is escaped and visible
    /// characters outside ASCII.
    fn scan(&self, from: usize, to: usize, allowed: &str) -> Result<usize, String> {
        let escapes = allowed.contains('%');
        let mut at = from;
        while let Some(c) = self.text[at..to].chars().next() {
            if escapes && c == '%' {
                let is_whole = self.text.as_bytes()[at + 1..to].iter().take(2).filter(|b| b.is_ascii_hexdigit()).count() == 2;
                if !is_whole {
                    return self.fail("Malformed escape pair", at);
                }
                at += 3;
                continue;
            }
            let is_other = escapes && c > '\u{80}' && !is_space_or_control(c);
            if !(c.is_ascii_alphanumeric() || allowed.contains(c) || is_other) {
                break;
            }
            at += c.len_utf8();
        }
        Ok(at)
    }

    fn only(&self, from: usize, to: usize, allowed: &str, what: &str) -> Result<(), String> {
        match self.scan(from, to, allowed)? {
            at if at < to => self.fail(&format!("Illegal character in {what}"), at),
            _ => Ok(()),
        }
    }

    /// Gives the host.
    fn address(&self) -> Result<Option<&'t str>, String> {
        let end = self.text.len();
        let scheme = self.find(0, end, "/?#:");
        let mut host = None;
        let mut at = 0;
        if self.has(scheme, end, ':') {
            if scheme == 0 {
                // Java's text: URI of the Java machine, in two parts.
                return self.fail("Expected scheme name", 0);
            }
            if !self.text.starts_with(|c: char| c.is_ascii_alphabetic()) {
                // Java's text: URI of the Java machine, in two parts.
                return self.fail("Illegal character in scheme name", 0);
            }
            self.only(1, scheme, "+-.", "scheme name")?;
            at = scheme + 1;
        }
        if at > 0 && !self.has(at, end, '/') {
            let fragment = self.find(at, end, "#");
            if fragment == at {
                // Java's text: URI of the Java machine, in two parts.
                return self.fail("Expected scheme-specific part", at);
            }
            self.only(at, fragment, ANY, "opaque part")?;
            at = fragment;
        } else {
            (host, at) = self.hierarchy(at)?;
        }
        if at < end {
            self.only(at + 1, end, ANY, "fragment")?;
        }
        Ok(host)
    }

    fn hierarchy(&self, start: usize) -> Result<(Option<&'t str>, usize), String> {
        let end = self.text.len();
        let (mut at, mut host) = (start, None);
        if self.text[at..].starts_with("//") {
            at += 2;
            let last = self.find(at, end, "/?#");
            if last > at {
                host = self.authority(at, last)?;
            } else if last == end {
                return self.fail("Expected authority", at);
            }
            at = last;
        }
        let path = self.find(at, end, "?#");
        self.only(at, path, PATH, "path")?;
        if !self.has(path, end, '?') {
            return Ok((host, path));
        }
        let query = self.find(path, end, "#");
        self.only(path + 1, query, ANY, "query")?;
        Ok((host, query))
    }

    /// What is no server may be a name in a registry, unless there are brackets in it.
    fn authority(&self, start: usize, end: usize) -> Result<Option<&'t str>, String> {
        // The name of a network may follow an address of IPv6, after a percent sign.
        let is_server = match self.has(start, end, ']') {
            true => self.scan(start, end, SERVER)? == end,
            false => {
                let mut at = start;
                loop {
                    // Here a percent sign is like any other.
                    let next = self.find(at, end, "%");
                    let known = self.scan(at, next, SERVER)?;
                    if known < next || next == end {
                        break known == end;
                    }
                    at = next + 1;
                }
            }
        };
        let is_registered = self.scan(start, end, REGISTRY)? == end;
        if !is_server {
            return match is_registered {
                true => Ok(None),
                false => self.fail("Illegal character in authority", start),
            };
        }
        self.server(start, end).or_else(|e| if is_registered { Ok(None) } else { Err(e) })
    }

    fn server(&self, start: usize, end: usize) -> Result<Option<&'t str>, String> {
        let mut at = start;
        let user = self.find(start, end, "@");
        if user < end {
            self.only(start, user, USER_INFO, "user info")?;
            at = user + 1;
        }
        let begin = at;
        if self.has(at, end, '[') {
            let close = self.find(at + 1, end, "]");
            if close == at + 1 || close == end {
                // Java's text: URI of the Java machine, in two parts.
                return self.fail("Expected closing bracket for IPv6 address", close);
            }
            let scope = self.find(at + 1, close, "%");
            self.address_of_ipv6(at + 1, if scope > at + 1 { scope } else { close })?;
            if scope > at + 1 && scope < close {
                if scope + 1 == close {
                    // Java's text: URI of the Java machine, in two parts.
                    return Err(format!("scope id expected: {}", self.text));
                }
                self.only(scope + 1, close, "_.", "scope id")?;
            }
            at = close + 1;
        } else {
            at = match self.address_of_ipv4(at, end) {
                Some(after) => after,
                None => self.name(at, end)?,
            };
        }
        let host = &self.text[begin..at];
        if self.has(at, end, ':') {
            if let Some(other) = self.text[at + 1..end].find(|c: char| !c.is_ascii_digit()) {
                // Java's text: URI of the Java machine, in two parts.
                return self.fail("Illegal character in port number", at + 1 + other);
            }
            if at + 1 < end && self.text[at + 1..end].parse::<i32>().is_err() {
                return self.fail("Malformed port number", at + 1);
            }
            at = end;
        }
        // Java's text: URI of the Java machine, in two parts.
        if at < end { self.fail("Expected port number", at) } else { Ok(Some(host)) }
    }

    /// Where an address such as 1.2.3.4 ends, if there is one and only a port follows. Zeros may lead here, though not in an address
    /// that is used.
    fn address_of_ipv4(&self, start: usize, end: usize) -> Option<usize> {
        let length = self.text[start..end].find(|c: char| !c.is_ascii_digit() && c != '.').unwrap_or(end - start);
        let parts: Vec<&str> = crate::budget::collect(self.text[start..start + length].split('.'));
        let is_byte = |p: &&str| p.parse::<u8>().is_ok();
        let after = start + length;
        (parts.len() == 4 && parts.iter().all(is_byte) && (after == end || self.has(after, end, ':'))).then_some(after)
    }

    /// Where the name of a server ends.
    fn name(&self, start: usize, end: usize) -> Result<usize, String> {
        let is_plain = |c: char| c.is_ascii_alphanumeric();
        let (mut at, mut last) = (start, None);
        while self.text[at..end].starts_with(is_plain) {
            last = Some(at);
            let rest = &self.text[at..end];
            at += rest.find(|c| !is_plain(c) && c != '-').unwrap_or(rest.len());
            if self.text[..at].ends_with('-') {
                return self.fail("Illegal character in hostname", at - 1);
            }
            if !self.has(at, end, '.') {
                break;
            }
            at += 1;
        }
        if at < end && !self.has(at, end, ':') {
            return self.fail("Illegal character in hostname", at);
        }
        match last {
            // Java's text: URI of the Java machine, in two parts.
            None => self.fail("Expected hostname", start),
            // The last part of several has to begin with a letter.
            Some(last) if last > start && !self.text[last..].starts_with(|c: char| c.is_ascii_alphabetic()) => {
                self.fail("Illegal character in hostname", last)
            }
            Some(_) => Ok(at),
        }
    }

    fn address_of_ipv6(&self, start: usize, end: usize) -> Result<(), String> {
        let literal = &self.text[start..end];
        if literal.parse::<Ipv6Addr>().is_ok() {
            return Ok(());
        }
        let groups: Vec<&str> = crate::budget::collect(literal.split(':'));
        let is_hex = |g: &&str| g.chars().all(|c| c.is_ascii_hexdigit());
        if let Some(long) = groups.iter().find(|g| g.len() > 4 && is_hex(g)) {
            let at = start + (long.as_ptr() as usize - literal.as_ptr() as usize);
            return self.fail("IPv6 hexadecimal digit sequence too long", at);
        }
        let plain = groups.len() > 1 && groups.iter().all(|g| !g.is_empty() && is_hex(g));
        match groups.len() {
            n if plain && n < 8 => self.fail("IPv6 address too short", start),
            _ if plain => self.fail("IPv6 address too long", start),
            _ => self.fail("Malformed IPv6 address", start),
        }
    }
}

/// `Character.isSpaceChar` or `isISOControl`.
fn is_space_or_control(c: char) -> bool {
    c.is_control() || c.is_whitespace()
}

/// Whether Java takes a text for the name of a server or an IPv4 address: it does not if there is an underscore, or if the last
/// part of a name begins with a digit.
fn is_server_name(host: &str) -> bool {
    let labels: Vec<&str> = crate::budget::collect(host.strip_suffix('.').unwrap_or(host).split('.'));
    let is_label = |l: &&str| {
        let ends = l.starts_with(|c: char| c.is_ascii_alphanumeric()) && l.ends_with(|c: char| c.is_ascii_alphanumeric());
        ends && l.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
    };
    let is_name = labels.iter().all(is_label)
        && (labels.len() == 1 || labels.last().is_some_and(|l| l.starts_with(|c: char| c.is_ascii_alphabetic())));
    // Zeros may lead here, though not in an address that is used.
    let is_byte = |l: &str| {
        let value = l.trim_start_matches('0');
        !l.is_empty() && l.bytes().all(|b| b.is_ascii_digit()) && (value.is_empty() || value.parse::<u8>().is_ok())
    };
    is_name || (host.split('.').count() == 4 && host.split('.').all(is_byte))
}

/// Host and port in the part of a URL before the path, as they are written.
fn split_server(authority: &str) -> (&str, &str) {
    let server = authority.rsplit_once('@').map_or(authority, |(_, s)| s);
    let end = match server.starts_with('[') {
        true => server.find(']').map(|end| end + 1),
        false => server.find(':'),
    };
    let (host, rest) = server.split_at(end.unwrap_or(server.len()));
    (host, rest.strip_prefix(':').unwrap_or(rest))
}

/// A port as Java's class `URL` reads it, which is like any number.
fn java_port(port: &str) -> Result<i64, String> {
    // JAVA-BUG(port-out-of-range): the message has the text of the exception for a number. Right would be that the port
    // of the address is wrong.
    let error = |at: usize| Err(format!("Error at index {at} in: \"{port}\""));
    let (is_negative, digits) = match port.strip_prefix(['+', '-']) {
        Some("") => return error(1),
        Some(rest) => (port.starts_with('-'), rest),
        None => (false, port),
    };
    let signs = port.len() - digits.len();
    let limit = i64::from(i32::MAX) + i64::from(is_negative);
    let mut value = 0;
    for (i, c) in digits.chars().enumerate() {
        let Some(found) = digit(c).filter(|_| c <= '\u{ffff}') else { return error(signs + i) };
        value = value * 10 + i64::from(found);
        if value > limit {
            return error(signs + i);
        }
    }
    match is_negative {
        // Java's text: URL of the Java machine, in two parts.
        true if value > 1 => Err(format!("Invalid port number :-{value}")),
        true => Ok(-value),
        false => Ok(value),
    }
}

/// An odd spelling of an address, such as `127.1`, is an error where only public ones are allowed, because it could get past
/// the test of names. A destination has none of them as an address.
pub(super) fn check_spelling(host: &str) -> Result<(), String> {
    match host.parse::<Ipv4Addr>().is_err() && host.chars().all(|c| c.is_ascii_digit() || c == '.') {
        true => Err(format!("The server address {host} is not in the usual canonical form so is not supported.")),
        false => Ok(()),
    }
}

impl Url {
    /// Reads an absolute URL.
    pub fn parse(text: &str) -> Result<Url, String> {
        crate::budget::look_for(4 * text.len());
        check(text)?;
        let not_absolute = || "URI is not absolute".to_string();
        let (scheme, rest) = text.split_once(':').ok_or_else(not_absolute)?;
        // A colon further on.
        if scheme.contains(['/', '?', '#']) {
            return Err(not_absolute());
        }
        let start = scheme.len() + 1;
        let (authority, path) = match rest.strip_prefix("//") {
            Some(rest) => {
                let end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
                (rest[..end].to_string(), start + 2 + end)
            }
            None => (String::new(), start),
        };
        let (host, port) = split_server(&authority);
        let (host, port) = (host.to_string(), port.to_string());
        Ok(Url { text: text.to_string(), scheme: scheme.to_lowercase(), authority, host, port, path })
    }

    pub fn as_str(&self) -> &str {
        &self.text
    }

    pub fn scheme(&self) -> &str {
        &self.scheme
    }

    pub fn authority(&self) -> &str {
        &self.authority
    }

    /// Whether there is more than one `@`, so that not all of Java's classes find a host.
    fn is_ambiguous(&self) -> bool {
        self.authority.matches('@').count() > 1
    }

    /// What `URI.toURL` refuses.
    pub(super) fn check_as_java_url(&self) -> Result<(), String> {
        if !JAVA_SCHEMES.contains(&self.scheme()) {
            return Err(format!("unknown protocol: {}", self.scheme));
        }
        if self.scheme == "jar" && !self.text.contains("!/") {
            return Err("no !/ in spec".into());
        }
        // Two of these have no server.
        let has_port = !matches!(&*self.scheme, "jar" | "mailto") && !self.is_ambiguous() && !self.port.is_empty();
        if has_port { java_port(&self.port).map(|_| ()) } else { Ok(()) }
    }

    /// The host as `URI.getHost` gives it, if Java takes this for the URL of a server.
    pub(super) fn server_name(&self) -> Option<&str> {
        let is_server = self.host.starts_with('[') || is_server_name(&self.host) && self.port.bytes().all(|b| b.is_ascii_digit());
        (is_server && !self.is_ambiguous()).then_some(&self.host)
    }

    /// Where a request for this URL goes: the only host and port that may be connected to. `None` if there is no such place:
    /// with another scheme than `http` and `https`, a port out of range, an address with a zone, or a name with other
    /// characters than letters, digits, hyphens, dots and underscores.
    pub fn destination(&self) -> Option<(Host, u16)> {
        let port = match (&*self.port, &*self.scheme) {
            ("", "https") => 443,
            ("", "http") => 80,
            (p, "https" | "http") => p.parse().ok().filter(|p| *p > 0)?,
            _ => return None,
        };
        let literal = match self.host.strip_prefix('[').and_then(|h| h.strip_suffix(']')) {
            Some(v6) => Some(IpAddr::V6(v6.parse().ok()?)),
            None => self.host.parse().ok().map(IpAddr::V4),
        };
        let is_name = !self.host.is_empty() && self.host.bytes().all(|b| b.is_ascii_alphanumeric() || b"-._".contains(&b));
        match literal {
            Some(address) => Some((Host::Address(address.to_canonical()), port)),
            None => is_name.then(|| (Host::Name(self.host.to_lowercase()), port)),
        }
    }

    /// The destination as in the header `Host`: with the port only if it is not the usual one.
    pub fn destination_text(&self) -> Option<String> {
        let (host, port) = self.destination()?;
        let host = match host {
            Host::Address(IpAddr::V6(a)) => format!("[{a}]"),
            other => other.to_string(),
        };
        let is_usual = port == if self.scheme == "https" { 443 } else { 80 };
        Some(if is_usual { host } else { format!("{host}:{port}") })
    }

    /// What is asked for at the destination: path and query.
    pub fn target(&self) -> String {
        let rest = self.text[self.path..].split('#').next().unwrap_or_default();
        if rest.starts_with('/') { rest.to_string() } else { format!("/{rest}") }
    }

    /// The URL as Java's HTTP client asks for it: without the fragment, and without the port if it is the usual one. It has
    /// the same destination.
    pub fn requested(&self) -> Url {
        let text = self.text.split('#').next().unwrap_or_default();
        let is_usual = matches!((self.scheme(), self.port.as_str()), ("https", "443") | ("http", "80"));
        let Some(authority) = self.authority.strip_suffix(&self.port).and_then(|a| a.strip_suffix(':')).filter(|_| is_usual) else {
            return Url { text: text.to_string(), ..self.clone() };
        };
        let start = format!("{}://{authority}", &self.text[..self.scheme.len()]);
        Url {
            text: format!("{start}{}", &text[self.path..]),
            authority: authority.to_string(),
            port: String::new(),
            path: start.len(),
            ..self.clone()
        }
    }

    /// The host as written, with the brackets of an IPv6 address; empty if there is none.
    pub fn host(&self) -> &str {
        &self.host
    }

    pub fn port(&self) -> Option<u16> {
        self.port.parse().ok()
    }

    /// The path without the query, as written.
    pub fn path(&self) -> &str {
        let path = &self.text[self.path..];
        &path[..path.find(['?', '#']).unwrap_or(path.len())]
    }

    fn effective_port(&self) -> Option<i64> {
        match (java_port(&self.port), self.scheme()) {
            (Ok(p), _) if p >= 0 && !self.port.is_empty() => Some(p),
            (_, "https") => Some(443),
            (_, "http") => Some(80),
            _ => None,
        }
    }

    /// Whether requests for both go to the same server in the same way: scheme, host and port.
    pub fn is_same_server(&self, other: &Url) -> bool {
        self.scheme == other.scheme && self.destination().is_some() && self.destination() == other.destination()
    }

    /// Whether this URL is below another on the same server.
    pub fn is_within(&self, server: &Url) -> bool {
        self.scheme == server.scheme
            && self.host == server.host
            && !self.is_ambiguous()
            && self.effective_port() == server.effective_port()
            && self.path().starts_with(server.path())
    }

    /// Resolves a reference as `java.net.URI` does.
    pub fn resolve(&self, reference: &str) -> Result<Url, String> {
        check(reference)?;
        if Url::parse(reference).is_ok() {
            return Url::parse(reference);
        }
        if let Some(rest) = reference.strip_prefix("//") {
            return Url::parse(&format!("{}://{rest}", self.scheme));
        }
        let origin = &self.text[..self.path];
        if reference.is_empty() || reference.starts_with('#') {
            let base = self.text.split('#').next().unwrap_or(&self.text);
            return Url::parse(&format!("{base}{reference}"));
        }
        let end = reference.find(['?', '#']).unwrap_or(reference.len());
        let (path, rest) = reference.split_at(end);
        let path = match path.strip_prefix('/') {
            Some(_) => path.to_string(),
            None => {
                let base = self.path();
                normalize(&format!("{}{path}", &base[..base.rfind('/').map_or(0, |i| i + 1)]))
            }
        };
        let slash = if path.starts_with('/') || path.is_empty() { "" } else { "/" };
        Url::parse(&format!("{origin}{slash}{path}{rest}"))
    }
}

/// Removes `.` and `..` segments. Those that lead above the root stay, as in Java.
fn normalize(path: &str) -> String {
    let rooted = path.starts_with('/');
    let mut out: Vec<&str> = Vec::new();
    let segments: Vec<&str> = crate::budget::collect(path.split('/').skip(rooted as usize));
    for (i, s) in segments.iter().enumerate() {
        let last = i + 1 == segments.len();
        match *s {
            "." => {}
            ".." if out.last().is_some_and(|l| *l != "..") => {
                out.pop();
            }
            _ => {
                crate::budget::push(&mut out, *s);
                continue;
            }
        }
        if last {
            out.push("");
        }
    }
    format!("{}{}", if rooted { "/" } else { "" }, out.join("/"))
}

/// Java's `Utilities.URLEncode`, for a value in a query.
pub fn encode(text: &str) -> String {
    let mut out = String::new();
    for b in text.bytes() {
        match b {
            b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'.' | b'-' | b'*' | b'_' => out.push(b as char),
            b' ' => out.push('+'),
            b => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

/// Java's `URLDecoder.decode`.
pub fn decode(text: &str) -> Result<String, String> {
    let mut out = Vec::new();
    let mut bytes = text.bytes();
    while let Some(b) = bytes.next() {
        match b {
            b'+' => out.push(b' '),
            b'%' => {
                let digits: Vec<u8> = bytes.by_ref().take(2).collect();
                let pair = std::str::from_utf8(&digits).unwrap_or_default();
                if pair.len() < 2 {
                    return Err("URLDecoder: Incomplete trailing escape (%) pattern".into());
                }
                let value = u8::from_str_radix(pair, 16).map_err(|_| {
                    // Java's text: URLDecoder of the Java machine, with the one of Integer.parseInt.
                    format!("URLDecoder: Illegal hex characters in escape (%) pattern - Error at index 0 in: \"{pair}\"")
                })?;
                out.push(value);
            }
            b => out.push(b),
        }
    }
    Ok(crate::utf8::decode(&out).into_owned())
}

/// Java's `Utilities.escapeUrl`, for a value in a query.
pub fn escape(text: &str) -> String {
    let mut out = String::new();
    for b in text.bytes() {
        match b {
            b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'.' | b'-' | b'~' | b'_' => out.push(b as char),
            b => out.push_str(&format!("%{b:02x}")),
        }
    }
    out
}

/// Java's `Utilities.pathURL`: parts with a slash between them where there is none.
pub fn join(parts: &[&str]) -> String {
    let mut out = String::new();
    for part in parts {
        if !out.is_empty() && !out.ends_with('/') && !part.starts_with(['/', '?', '&']) {
            out.push('/');
        }
        out.push_str(part);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn takes_only_some_names_for_servers() {
        for (authority, host) in [
            ("example.org", Some("example.org")),
            ("u:p@example.org:80", Some("example.org")),
            ("example.org:", Some("example.org")),
            ("example.org.", Some("example.org.")),
            ("[::1]:80", Some("[::1]")),
            ("10.0.0.1", Some("10.0.0.1")),
            ("123", Some("123")),
            ("127.000.000.001", Some("127.000.000.001")),
            ("127.1", None),
            ("1.2.3.256", None),
            ("u@v@a.org", None),
            ("u@", None),
            ("a.org:-1", None),
            ("example.org:x", None),
            ("my_host.org", None),
            ("-a.org", None),
            ("a.1b", None),
        ] {
            let url = Url::parse(&format!("http://{authority}/x")).unwrap();
            assert_eq!(url.server_name(), host, "{authority}");
        }
    }

    #[test]
    fn reports_illegal_characters_as_java() {
        let error = |s: &str| Url::parse(s).unwrap_err();
        assert_eq!(error("http://a/b c"), "Illegal character in path at index 10: http://a/b c");
        assert_eq!(error("http://a/b?c|d"), "Illegal character in query at index 12: http://a/b?c|d");
        assert_eq!(error("http://a.org "), "Illegal character in authority at index 7: http://a.org ");
        assert_eq!(error("http://a%b c/"), "Malformed escape pair at index 8: http://a%b c/");
        assert_eq!(error("a/b"), "URI is not absolute");
        assert_eq!(error("a/b:c"), "URI is not absolute");
        assert_eq!(error("12:00/x"), "Illegal character in scheme name at index 0: 12:00/x");
        assert_eq!(error(":x"), "Expected scheme name at index 0: :x");
        assert_eq!(error("x:"), "Expected scheme-specific part at index 2: x:");
        assert_eq!(error("http://"), "Expected authority at index 7: http://");
        assert_eq!(error("urn:a?b c"), "Illegal character in opaque part at index 7: urn:a?b c");
        assert_eq!(error("http://a/%zz"), "Malformed escape pair at index 9: http://a/%zz");
        assert!(Url::parse("http://[::1]:80/x").is_ok());
    }

    #[test]
    fn reports_brackets_as_java() {
        // What java.net.URI says.
        let refused = [
            ("http://[x/a", "Expected closing bracket for IPv6 address at index 9"),
            ("http://[x]/a", "Malformed IPv6 address at index 8"),
            ("http://[]/a", "Expected closing bracket for IPv6 address at index 8"),
            ("http://[", "Expected closing bracket for IPv6 address at index 8"),
            ("http://u@[x/a", "Expected closing bracket for IPv6 address at index 11"),
            ("http://[::1/a", "Expected closing bracket for IPv6 address at index 11"),
            ("http://[::1]x/a", "Expected port number at index 12"),
            ("https://u@[::1]@a.invalid/a", "Expected port number at index 15"),
            ("https://[::1]@a.invalid/a", "Illegal character in user info at index 8"),
            ("http://a[x/a", "Illegal character in hostname at index 8"),
            ("http://a[::1]/a", "Illegal character in hostname at index 8"),
            ("http://[::1%]/a", "scope id expected"),
            ("http://[1.2.3.4]/a", "Malformed IPv6 address at index 8"),
            ("http://[1:2]/a", "IPv6 address too short at index 8"),
            ("http://a]/x", "Illegal character in hostname at index 8"),
            ("http://[::1]:x/a", "Illegal character in port number at index 13"),
            ("http://[é/a", "Expected closing bracket for IPv6 address at index 9"),
            ("http://[x?q", "Expected closing bracket for IPv6 address at index 9"),
            ("http://[::1]é/a", "Expected port number at index 12"),
            ("http://[:1]/a", "Malformed IPv6 address at index 8"),
            ("http://[1:2:3:4:5:6:7:8:9]/a", "IPv6 address too long at index 8"),
            ("http://[::FFFFF]/a", "IPv6 hexadecimal digit sequence too long at index 10"),
        ];
        for (text, why) in refused {
            assert_eq!(check(text).unwrap_err(), format!("{why}: {text}"));
        }
        for text in ["http://[::1]:80/a", "http://[::1%eth0]/a", "http://[::1.2.3.4]/a"] {
            assert_eq!(check(text), Ok(()));
        }
    }

    #[test]
    fn splits_and_resolves() {
        let u = Url::parse("https://User@Host.org:8443/a/b/c?d=/e#f").unwrap();
        assert_eq!((u.host(), u.port(), u.path()), ("Host.org", Some(8443), "/a/b/c"));
        let to = |r: &str| u.resolve(r).unwrap().as_str().to_string();
        assert_eq!(to("x"), "https://User@Host.org:8443/a/b/x");
        assert_eq!(to("../x?y"), "https://User@Host.org:8443/a/x?y");
        assert_eq!(to("/x"), "https://User@Host.org:8443/x");
        assert_eq!(to("//other/x"), "https://other/x");
        assert_eq!(to("http://o/x"), "http://o/x");
        assert_eq!(Url::parse("http://h").unwrap().resolve("x").unwrap().as_str(), "http://h/x");
    }

    #[test]
    fn a_request_leaves_out_what_goes_without_saying() {
        let asked = |s: &str| {
            let (url, asked) = (Url::parse(s).unwrap(), Url::parse(s).unwrap().requested());
            assert_eq!((url.destination(), url.target()), (asked.destination(), asked.target()), "{s}");
            assert_eq!(asked.destination(), Url::parse(asked.as_str()).unwrap().destination(), "{s}");
            asked.as_str().to_string()
        };
        assert_eq!(asked("https://a.org:443/b?c=:443#d"), "https://a.org/b?c=:443");
        assert_eq!(asked("http://a.org:80"), "http://a.org");
        assert_eq!(asked("http://b:80@a.org:80/x"), "http://b:80@a.org/x");
        assert_eq!(asked("http://[::1]:80/x"), "http://[::1]/x");
        for same in ["http://a.org:443/b", "https://a.org:80/b", "https://a.org:8443/b", "http://[::80]/x", "http://a.org:080/x"] {
            assert_eq!(asked(same), same);
        }
    }

    #[test]
    fn has_one_destination() {
        for (url, to) in [
            ("https://User@Host.org/a?b#c", Some("host.org")),
            ("http://a.org:0443/", Some("a.org:443")),
            ("https://a.org:+443/", Some("a.org")),
            ("https://a.org:443@b.org/", Some("b.org")),
            ("https://a@b.org@c.org:8/", Some("c.org:8")),
            ("https://[::FFFF:10.0.0.1]:8/", Some("10.0.0.1:8")),
            ("https://[1:0:0::2]/", Some("[1::2]")),
            ("https://my_host/", Some("my_host")),
            ("https://a.org:0/", None),
            ("https://a.org:65536/", None),
            ("https://a.org:1:2/", None),
            ("https://[fe80::1%25lo]/", None),
            ("https://%61.org/", None),
            ("https://a,b/", None),
            ("https:///x", None),
            ("ftp://a.org/", None),
        ] {
            assert_eq!(Url::parse(url).unwrap().destination_text().as_deref(), to, "{url}");
        }
        assert_eq!(Url::parse("https://a.org?x#y").unwrap().target(), "/?x");
        let address = Url::parse("http://[::1]/").unwrap().destination().unwrap();
        assert_eq!(address, (Host::Address("::1".parse().unwrap()), 80));
    }

    #[test]
    fn refuses_odd_addresses() {
        assert!(check_spelling("127.0.0.1").is_ok() && check_spelling("a.org").is_ok() && check_spelling("dead.beef").is_ok());
        for odd in ["2130706433", "127.1", "127.000.000.001"] {
            assert!(check_spelling(odd).is_err(), "{odd}");
        }
    }

    #[test]
    fn compares_servers() {
        let at = |s: &str| Url::parse(s).unwrap();
        assert!(at("https://a/b/c").is_within(&at("https://a:443/b")));
        assert!(!at("https://a:99999/b").is_within(&at("https://a/b")) && !at("https://x@y@a/b").is_within(&at("https://a/b")));
        assert!(at("https://a/b").is_same_server(&at("https://x@A:443/c")) && !at("https://a").is_same_server(&at("http://a:443")));
        assert!(!at("https://a").is_same_server(&at("https://a:444")) && !at("https://a:0").is_same_server(&at("https://a:0")));
        assert!(!at("https://a/b").is_within(&at("http://a/b")) && !at("https://a/x").is_within(&at("https://a/b")));
    }

    #[test]
    fn joins_parts() {
        assert_eq!(join(&["http://a", "b"]), "http://a/b");
        assert_eq!(join(&["http://a/", "?b"]), "http://a/?b");
        assert_eq!(join(&["http://a", "/b", "?c"]), "http://a/b?c");
    }
}
