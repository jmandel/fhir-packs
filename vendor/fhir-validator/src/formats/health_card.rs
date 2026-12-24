//! SMART Health Cards: a JWS, as text, in a QR code or in a file, whose payload has a bundle.

use super::web::{self, Failure, Web};
use super::{Fragment, Options, Parsed, Result};
use crate::context::Context;
use crate::fhirpath::text::decode_base64;
use crate::json::{self, Kind, Node};
use crate::message::{Severity, ValidationMessage};
use crate::parse_json;
use crate::signatures::{jose, jwk, null_call};
use crate::version;

/// Longest token that fits in one QR code.
const MAX_LENGTH: usize = 1195;
const TRUSTED_ISSUERS: &str =
    "https://raw.githubusercontent.com/the-commons-project/vci-directory/main/vci-issuers.json";
const CARD: &str = "https://smarthealth.cards#health-card";

struct Token {
    payload: Node,
    source: Vec<u8>,
}

struct Messages(Vec<ValidationMessage>);

impl Messages {
    fn add(&mut self, severity: Severity, code: &'static str, at: (i32, i32), path: &str, text: impl Into<String>) {
        self.0.push(ValidationMessage::new(severity, code, at, Some(path.into()), text.into()));
    }

    fn error(&mut self, code: &'static str, path: &str, text: impl Into<String>) {
        self.add(Severity::Error, code, (1, 1), path, text);
    }

    fn structure(&mut self, node: &Node, path: &str, text: impl Into<String>) {
        self.add(Severity::Error, "structure", (node.start.line, node.start.col), path, text);
    }

    /// Reports a property that is missing or has the wrong type.
    fn has(&mut self, object: &Node, path: &str, name: &str, wanted: &str) -> bool {
        let Some(value) = object.get(name) else {
            self.structure(object, path, format!("Missing Property in JSON Payload: {name}"));
            return false;
        };
        let found = value.type_name();
        if found != wanted {
            let text = format!("Wrong Property Type in JSON Payload. Expected : {wanted} but found {found}");
            self.structure(value, &format!("{path}.{name}"), text);
        }
        found == wanted
    }

    fn only(&mut self, object: &Node, path: &str, names: &[&str]) {
        for p in object.as_object().into_iter().flat_map(|o| &o.props) {
            if !names.contains(&p.name.as_str()) {
                let at = (p.value.start.line, p.value.start.col);
                let path = format!("{path}.{}", p.name);
                self.add(Severity::Warning, "structure", at, &path, "Unknown Property in JSON Payload");
            }
        }
    }
}

/// The text of a primitive value, as Java gives it.
pub(super) fn text_of(node: &Node) -> Option<&str> {
    match node.kind {
        Kind::Null => Some("null"),
        _ => node.primitive_text(),
    }
}

pub fn parse(context: &Context, content: &[u8], options: &Options) -> Result<Parsed> {
    let mut card = Fragment::new("shc", "txt", content);
    let mut messages = Messages(Vec::new());
    let mut types = Vec::new();
    let mut parts = Vec::new();
    read(context, content, options, &mut messages, &mut types, &mut parts)?;
    if !options.unchecked {
        card.messages = messages.0;
    }
    parts.insert(0, card);
    Ok(Parsed { fragments: parts, implied_profile: implied_profile(&types) })
}

/// Reads the content, and stops at the first problem that is in the way.
fn read(
    context: &Context,
    content: &[u8],
    options: &Options,
    m: &mut Messages,
    types: &mut Vec<String>,
    parts: &mut Vec<Fragment>,
) -> Result<()> {
    let text = crate::utf8::decode(content).replace('\u{feff}', "");
    let text = text.trim_matches(|c| c <= ' ');
    let mut tokens = Vec::new();
    let is_file = text.starts_with('{');
    if is_file {
        let file = json::parse_object_as_content(text)?;
        if !m.has(&file, "$", "verifiableCredential", "Array") {
            return Ok(());
        }
        for (i, item) in file.list("verifiableCredential").iter().enumerate() {
            match text_of(item) {
                Some(token) => tokens.push(token.to_string()),
                None => {
                    let found = item.type_name();
                    let text = format!("Wrong Property verifiableCredential in JSON Payload. Expected : String but found {found}");
                    m.structure(item, &format!("$.verifiableCredential[{i}]"), text);
                }
            }
        }
    } else {
        tokens.push(text.to_string());
    }
    for (i, token) in tokens.iter().enumerate() {
        let prefix = if is_file { format!("verifiableCredential[{i}].") } else { String::new() };
        let Some(token) = decode(token, m, options)? else {
            m.error("invalid", &format!("{prefix}JWT"), "Unable to decode JWT token");
            return Ok(());
        };
        parts.push(Fragment::new("payload", "json", &token.source));
        let path = format!("{prefix}payload");
        m.only(&token.payload, &path, &["iss", "nbf", "vc"]);
        m.has(&token.payload, &path, "iss", "String");
        m.has(&token.payload, &path, "nbf", "Number");
        let Some((bundle, path)) = find_bundle(context, m, &token.payload, &path, types)? else { return Ok(()) };
        let own = parse_json::Options { path: Some(path.clone()), ..Options::nested() };
        let part = parts.last_mut().ok_or("no payload")?;
        part.tree = parse_json::parse_node(context, bundle, own)?.0;
        part.path = Some(path);
    }
    Ok(())
}

/// The bundle in a payload, with its path.
fn find_bundle<'n>(
    context: &Context,
    m: &mut Messages,
    payload: &'n Node,
    path: &str,
    types: &mut Vec<String>,
) -> Result<Option<(&'n Node, String)>> {
    let Some(vc) = payload.get("vc").filter(|n| n.as_object().is_some()) else {
        m.error("structure", "JWT", "Unable to find property 'vc' in the payload");
        return Ok(None);
    };
    let path = format!("{path}.vc");
    m.only(vc, &path, &["type", "credentialSubject"]);
    if !m.has(vc, &path, "type", "Array") {
        return Ok(None);
    }
    for (i, t) in vc.list("type").iter().enumerate() {
        match t.as_str() {
            Some(t) => types.push(t.to_string()),
            None => {
                let text = format!("Wrong Property Type in JSON Payload. Expected : String but found {}", t.type_name());
                m.structure(t, &format!("{path}.type[{i}]"), text);
            }
        }
    }
    if !types.iter().any(|t| t == CARD) {
        m.structure(vc, &path, format!("Card does not claim to be of type {CARD}, cannot validate"));
        return Ok(None);
    }
    if !m.has(vc, &path, "credentialSubject", "Object") {
        return Ok(None);
    }
    let Some(subject) = vc.get("credentialSubject") else { return Ok(None) };
    let path = format!("{path}.credentialSubject");
    if !m.has(subject, &path, "fhirVersion", "String") {
        return Ok(None);
    }
    let Some(stated) = subject.get("fhirVersion") else { return Ok(None) };
    let (version, ours) = (stated.as_str().unwrap_or_default(), &context.version);
    let candidate = version::fix_special(version);
    if let Err(e) = version::read(candidate, false) {
        let e = if version.is_empty() { "null / empty".into() } else { format!("{candidate} ({e})") };
        return Err(format!("Invalid candidate: {e}"));
    }
    if !version::matches(ours, version) {
        let text = format!("Card claims to be of version {version}, cannot be validated against version {ours}");
        m.structure(stated, &format!("{path}.fhirVersion"), text);
        return Ok(None);
    }
    if !m.has(subject, &path, "fhirBundle", "Object") {
        return Ok(None);
    }
    Ok(subject.get("fhirBundle").map(|b| (b, path)))
}

fn implied_profile(types: &[String]) -> Option<&'static str> {
    let is = |name: &str| types.iter().any(|t| t.strip_prefix("https://smarthealth.cards#") == Some(name));
    match (is("covid19"), is("immunization"), is("laboratory")) {
        (true, true, _) => Some("http://hl7.org/fhir/uv/shc-vaccination/StructureDefinition/shc-vaccination-bundle-dm"),
        (true, _, true) => Some("http://hl7.org/fhir/uv/shc-vaccination/StructureDefinition/shc-covid19-laboratory-bundle-dm"),
        (_, _, true) => Some("http://hl7.org/fhir/uv/shc-vaccination/StructureDefinition/shc-infectious-disease-laboratory-bundle-dm"),
        _ => None,
    }
}

/// The token that the digits of a QR code stand for.
fn decode_qr(text: &str) -> Option<String> {
    let digits = text.strip_prefix("shc:/")?;
    let digits: Vec<char> = digits.chars().collect();
    let read = |pair: &[char]| {
        let value: i8 = pair.iter().collect::<String>().parse().ok().filter(|_| pair.len() == 2)?;
        char::from_u32((45 + i32::from(value)) as u32)
    };
    digits.chunks(2).map(read).collect()
}

/// Whether text is a health card, as far as decoding it tells.
pub fn is_token(text: &str) -> bool {
    let token = if text.starts_with("shc:/") { decode_qr(text) } else { Some(text.to_string()) };
    token.is_some_and(|t| unpack(&t).is_some())
}

/// Reads a token, and checks its signature. Gives nothing if it cannot be read.
fn decode(token: &str, m: &mut Messages, options: &Options) -> Result<Option<Token>> {
    let qr = token.starts_with("shc:/").then(|| decode_qr(token));
    let token = match &qr {
        Some(None) => return Ok(None),
        Some(Some(decoded)) => decoded,
        None => token,
    };
    let length = token.encode_utf16().count();
    if length > MAX_LENGTH {
        let text = format!("JWT Payload limit length is {MAX_LENGTH} bytes for a single image - this has {length} bytes");
        m.add(Severity::Error, "too-long", (-1, -1), "jwt", text);
    }
    let Some(found) = unpack(token) else { return Ok(None) };
    if !options.unchecked {
        check_signature(token, &found.payload, m, options.web)?;
    }
    Ok(Some(found))
}

fn unpack(token: &str) -> Option<Token> {
    // Java's split drops empty parts at the end, unless the signature is all that is missing.
    let mut parts: Vec<&str> = token.split('.').collect();
    while parts.last() == Some(&"") {
        parts.pop();
    }
    if parts.len() == 2 && token.ends_with('.') {
        parts.push("");
    }
    let [header, payload, _] = parts[..] else { return None };
    let header = decode_base64(header, true).ok()?;
    let mut source = decode_base64(payload, true).ok()?;
    let header = json::parse_object_as_content(&crate::utf8::decode(&header)).ok()?;
    if header.get("zip").and_then(text_of) == Some("DEF") {
        source = jose::inflate(&source, Some(2 * MAX_LENGTH)).ok()?.0;
    }
    let payload = json::parse_json5(&crate::utf8::decode(&source)).ok()?;
    Some(Token { payload, source })
}

/// The text of an exception, if the web is available at all.
fn exception(e: Failure) -> Result<String> {
    match e {
        Failure::Failed(e) | Failure::UnknownHost(e) => Ok(e),
        Failure::Unavailable(what) => Err(what),
    }
}

fn check_signature(token: &str, payload: &Node, m: &mut Messages, web: &dyn Web) -> Result<()> {
    let Some(stated) = payload.get("iss").and_then(text_of) else { return Ok(()) };
    if !stated.starts_with("https://") {
        m.error("not-found", "jwt", format!("JWT iss '{stated}' must start with https://"));
    }
    let issuer = stated.strip_suffix('/').unwrap_or(stated);
    if issuer != stated {
        m.error("not-found", "jwt", format!("JWT iss '{stated}' must not have trailing /"));
    }
    let url = format!("{issuer}/.well-known/jwks.json");
    match web.keys(&url) {
        Ok(keys) => match verify(token, &keys.to_string(), m, web)? {
            Ok(()) => {}
            Err(e) => m.error("not-found", "jwt", format!("Error validating signature: {e}")),
        },
        Err(e) => {
            let e = exception(e)?;
            let text = format!("Unable to verify the signature, because unable to retrieve JWKS from {url}: {e}");
            m.error("not-found", "jwt", text);
        }
    }
    Ok(())
}

/// Checks a signature. The inner error is the text of Java's exception.
fn verify(token: &str, keys: &str, m: &mut Messages, web: &dyn Web) -> Result<std::result::Result<(), String>> {
    let checked = (|| {
        let jws = jose::Jws::parse(token)?;
        if jws.header.algorithm != "ES256" {
            return Err("Invalid alg in JWS header. Expected ES256.".to_string());
        }
        match jws.header.json.get("zip").filter(|zip| zip.kind != Kind::Null) {
            None => {
                let of = "the return value of \"com.nimbusds.jose.JWSHeader.getCustomParam(String)\"";
                return Err(null_call("Object.equals(Object)", of));
            }
            Some(zip) if zip.as_str() == Some("DEF") => {}
            Some(_) => return Err("Invalid zip in JWS header. Expected DEF.".into()),
        }
        let payload = jose::inflate(&jws.payload, Some(2 * MAX_LENGTH));
        let payload = payload.map_err(|_| "Maximum size of SHC JWT exceeded.")?.0;
        let payload = json::parse_object_as_content(&crate::utf8::decode(&payload))?;
        let keys = jwk::parse_set(keys)?;
        let id = jws.header.key_id.as_deref();
        let key = keys.iter().find(|k| k.id.is_some() && k.id.as_deref() == id);
        let key = key.ok_or_else(|| null_call("com.nimbusds.jose.jwk.ECKey.toECPublicKey()", "\"ecJWK\""))?;
        let class = match &key.key {
            jwk::Key::Ec { .. } => "",
            jwk::Key::Rsa { .. } => "RSAKey",
            jwk::Key::Octets { .. } => "OctetKeyPair",
            jwk::Key::Secret(_) => "OctetSequenceKey",
        };
        if !class.is_empty() {
            let package = "com.nimbusds.jose.jwk";
            return Err(format!("class {package}.{class} cannot be cast to class {package}.ECKey ({package}.{class} and {package}.ECKey are in unnamed module of loader 'app')"));
        }
        let issuer = payload.get("iss").and_then(text_of).unwrap_or("null").to_string();
        Ok((jws.verify(&key.key, &[])?, issuer))
    })();
    let (valid, issuer) = match checked {
        Ok(found) => found,
        Err(e) => return Ok(Err(e)),
    };
    if !valid {
        m.error("business-rule", "jwt", "The signature is not valid");
        return Ok(Ok(()));
    }
    let name = match trusted_name(&issuer, web) {
        Ok(name) => name,
        Err(e) => {
            let text = format!("Unable to retrieve/read VCI Trusted Issuer list: {}", exception(e)?);
            m.add(Severity::Warning, "not-found", (1, 1), "vci", text);
            None
        }
    };
    match name {
        None => {
            let text = format!("The signature is valid, but the issuer {issuer} is not a trusted issuer");
            m.add(Severity::Warning, "business-rule", (1, 1), "jwt", text);
        }
        Some(name) => {
            let text = format!("The signature is valid, signed by the trusted issuer '{name}' ({issuer})");
            m.add(Severity::Information, "informational", (1, 1), "jwt", text);
        }
    }
    Ok(Ok(()))
}

/// The name of an issuer in the public list.
fn trusted_name(issuer: &str, web: &dyn Web) -> web::Result<Option<String>> {
    let list = web::get_json(web, TRUSTED_ISSUERS)?;
    let found = list.list("participating_issuers").iter().find(|i| i.str_at("iss") == Some(issuer));
    Ok(found.and_then(|i| i.get("name").and_then(text_of)).map(str::to_string))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_qr_codes() {
        assert_eq!(decode_qr("shc:/567629").as_deref(), Some("eyJ"));
        assert_eq!(decode_qr("shc:/56762"), None);
        assert_eq!(decode_qr("shc:/1/2/5676"), None);
    }

    #[test]
    fn tokens_need_three_parts() {
        // {"zip":"no"} and {"a":1}
        assert!(is_token("eyJ6aXAiOiJubyJ9.eyJhIjoxfQ."));
        assert!(!is_token("eyJ6aXAiOiJubyJ9.eyJhIjoxfQ"));
        assert!(!is_token("eyJ6aXAiOiJubyJ9.eyJhIjoxfQ.a.b"));
        assert!(!is_token("eyJ6aXAiOiJubyJ9.eyJhIjox.a"));
    }
}
