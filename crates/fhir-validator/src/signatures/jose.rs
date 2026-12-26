//! Signed and encrypted tokens in compact form (JWS and JWE).

use crate::characters::JavaText;
use super::jwk::{self, Key};
use crate::json::{self, Kind, Node};
use aes_gcm::aead::{Aead, Payload};
use aes_gcm::aes::cipher::{BlockCipherDecrypt, KeyInit};
use aes_gcm::aes::Aes128;
use aes_gcm::{Aes256Gcm, Nonce};
use flate2::{Decompress, FlushDecompress, Status};
use hmac::{Hmac, Mac};
use sha2::Sha256;

type Result<T> = std::result::Result<T, String>;

const MAX_HEADER: usize = 20_000;
/// Longest cipher text that is decompressed.
const MAX_COMPRESSED: usize = 100_000;

/// Decodes base64 or its URL form as Nimbus does, skipping characters that belong to neither.
pub fn decode(text: &str) -> Vec<u8> {
    let digit = |b: u8| match b {
        b'A'..=b'Z' => Some(b - b'A'),
        b'a'..=b'z' => Some(b - b'a' + 26),
        b'0'..=b'9' => Some(b - b'0' + 52),
        b'-' | b'+' => Some(62),
        b'_' | b'/' => Some(63),
        _ => None,
    };
    let digits: Vec<u32> = text.bytes().filter_map(digit).map(u32::from).collect();
    let mut out = Vec::with_capacity(digits.len() * 3 / 4);
    for group in digits.chunks(4) {
        let bits = group.iter().enumerate().fold(0, |all, (i, d)| all | d << (18 - 6 * i));
        out.extend(&bits.to_be_bytes()[1..group.len().max(1)]);
    }
    out
}

/// Splits a token into three parts, or five for an encrypted one.
fn split(token: &str) -> Result<Vec<&str>> {
    let parts: Vec<&str> = crate::budget::collect(token.trim_matches(|c| c <= ' ').split('.'));
    let problem = match parts.len() {
        1 => "unsecured/JWS/JWE object: Missing part delimiters",
        2 => "unsecured/JWS/JWE object: Missing second delimiter",
        3 | 5 => return Ok(parts),
        4 => "JWE object: Missing fourth delimiter",
        _ => "unsecured/JWS/JWE object: Too many part delimiters",
    };
    Err(format!("Invalid serialized {problem}"))
}

/// Reads a JSON object as Nimbus does.
pub(super) fn parse_object(text: &str) -> Result<Node> {
    let content = text.strip_prefix('\u{feff}').unwrap_or(text).trim_start_matches([' ', '\t', '\r', '\n']);
    // After `null` the library looks no further.
    let is_null = content.strip_prefix("null").is_some_and(|rest| rest.is_empty() || rest.starts_with(['{', '}', '[', ']', ':', ',', ' ', '\t', '\u{c}', '\r', '\n']));
    if is_null || (content.is_empty() && text.starts_with('\u{feff}')) {
        return Err(NO_OBJECT.into());
    }
    json::gson::parse_strict_object(text).map_err(|_| "Invalid JSON object".into())
}

/// What Java says of a header that is `null`, or has nothing in it but a byte order mark.
const NO_OBJECT: &str = "Cannot invoke \"java.util.Map.get(Object)\" because \"o\" is null";

pub(super) fn wrong_type(name: &str) -> String {
    format!("Unexpected type of JSON object member {name}")
}

/// The error for a member that must be there.
pub(super) fn missing(name: &str) -> String {
    format!("JSON object member {name} is missing or null")
}

/// The key that a header gives for its signature. Nothing uses it, but it has to be right, and without a private part.
fn check_public_key(key: &Node) -> Result<()> {
    match key.kind {
        Kind::Null => Ok(()),
        Kind::Object(_) if jwk::parse(key)?.is_private => Err("Non-public key in jwk header parameter".into()),
        Kind::Object(_) => Ok(()),
        _ => Err(wrong_type("jwk")),
    }
}

/// A member that must be a string if it is there.
pub(super) fn string<'n>(object: &'n Node, name: &str) -> Result<Option<&'n str>> {
    match object.get(name).map(|n| &n.kind) {
        None | Some(Kind::Null) => Ok(None),
        Some(Kind::String(s)) => Ok(Some(s)),
        Some(_) => Err(wrong_type(name)),
    }
}

pub(super) fn array<'n>(object: &'n Node, name: &str) -> Result<Option<&'n [Node]>> {
    match object.get(name).map(|n| &n.kind) {
        None | Some(Kind::Null) => Ok(None),
        Some(Kind::Array(a)) => Ok(Some(&a.items)),
        Some(_) => Err(wrong_type(name)),
    }
}

/// A list of strings, in which some can be `null`.
pub(super) fn strings(object: &Node, name: &str) -> Result<Option<Vec<Option<String>>>> {
    let Some(items) = array(object, name)? else { return Ok(None) };
    let read = |n: &Node| match n.kind {
        Kind::Null => Some(None),
        _ => n.as_str().map(|s| Some(s.to_string())),
    };
    items
        .iter()
        .map(read)
        .collect::<Option<Vec<_>>>()
        .map(Some)
        .ok_or_else(|| format!("JSON object member {name} is not an array of strings"))
}

/// Checks that a member is a URI, if it is there.
pub(super) fn uri(object: &Node, name: &str) -> Result<()> {
    string(object, name)?.map_or(Ok(()), crate::online::url::check)
}

/// Certificates in base64.
pub(super) fn chain(object: &Node) -> Result<Option<Vec<String>>> {
    let Some(items) = array(object, "x5c")? else { return Ok(None) };
    let read = |(i, n): (usize, &Node)| match &n.kind {
        Kind::String(s) => Ok(s.clone()),
        Kind::Null => Err(format!("The X.509 certificate at position {i} must not be null")),
        _ => Err(format!("The X.509 certificate at position {i} must be encoded as a Base64 string")),
    };
    items.iter().enumerate().map(read).collect::<Result<Vec<String>>>().map(Some)
}

pub struct Header {
    pub json: Node,
    pub algorithm: String,
    pub key_id: Option<String>,
    /// Members that a reader must understand.
    pub critical: Option<Vec<Option<String>>>,
    /// The payload is signed as it is in the token, not after decoding it.
    pub payload_is_encoded: bool,
}

impl Header {
    fn parse(part: &str) -> Result<Header> {
        let text = crate::utf8::decode(&decode(part)).into_owned();
        if text.encode_utf16().count() > MAX_HEADER {
            return Err(format!("The parsed string is longer than the max accepted size of {MAX_HEADER} characters"));
        }
        let json = parse_object(&text)?;
        let algorithm = string(&json, "alg")?.ok_or("Missing \"alg\" in header JSON object")?.to_string();
        if algorithm == "none" || json.get("enc").is_some() {
            return Err("Not a JWS header".into());
        }
        let (mut key_id, mut critical, mut payload_is_encoded) = (None, None, true);
        // The first member that is wrong gives the error.
        for member in json.as_object().into_iter().flat_map(|o| &o.props) {
            let name = member.name.as_str();
            match name {
                "jku" | "x5u" => uri(&json, name)?,
                "typ" | "cty" | "x5t" | "x5t#S256" => drop(string(&json, name)?),
                "x5c" => drop(chain(&json)?),
                "jwk" => check_public_key(&member.value)?,
                "kid" => key_id = string(&json, name)?.map(str::to_string),
                "crit" => {
                    critical = strings(&json, name)?;
                    let mut seen = Vec::new();
                    critical.iter_mut().for_each(|c| {
                        c.retain(|name| {
                            !seen.contains(name) && {
                                seen.push(name.clone());
                                true
                            }
                        })
                    });
                }
                "b64" => {
                    payload_is_encoded = match member.value.kind {
                        Kind::Boolean(b) => b,
                        Kind::Null => return Err(missing(name)),
                        _ => return Err(wrong_type(name)),
                    }
                }
                _ => {}
            }
        }
        Ok(Header { json, algorithm, key_id, critical, payload_is_encoded })
    }

    /// Whether everything that has to be understood is, or can be left to the application.
    pub fn understands(&self, deferred: &[&str]) -> bool {
        let known = |name: &str| name == "b64" || deferred.contains(&name);
        self.critical.iter().flatten().all(|name| name.as_deref().is_some_and(known))
    }
}

/// A signed token.
pub struct Jws {
    pub header: Header,
    pub payload: Vec<u8>,
    pub signature: Vec<u8>,
    signed: String,
}

impl Jws {
    pub fn parse(token: &str) -> Result<Jws> {
        let parts = split(token)?;
        let [first, second, third] = parts[..] else { return Err("Unexpected number of Base64URL parts, must be three".into()) };
        let header = Header::parse(first).map_err(|e| match e.as_str() {
            jwk::NO_TEXT | NO_OBJECT => e,
            _ => format!("Invalid JWS header: {e}"),
        })?;
        if third.java_trim().is_empty() {
            return Err("The signature must not be empty".into());
        }
        let payload = decode(second);
        let signed = match header.payload_is_encoded {
            true => format!("{first}.{second}"),
            false => format!("{first}.{}", crate::utf8::decode(&payload)),
        };
        Ok(Jws { header, payload, signature: decode(third), signed })
    }

    /// What the signature covers.
    pub fn signed(&self) -> &[u8] {
        self.signed.as_bytes()
    }

    /// Whether the signature is right. `deferred` are critical header members that the application
    /// takes care of.
    pub fn verify(&self, key: &Key, deferred: &[&str]) -> Result<bool> {
        let understood = self.header.understands(deferred);
        if matches!(key, Key::Rsa { .. }) && !understood {
            return Ok(false);
        }
        key.check_algorithm(&self.header.algorithm)?;
        Ok(understood && key.verify(&self.header.algorithm, self.signed(), &self.signature)?)
    }
}

/// Decrypts a token that is encrypted directly with a shared key of 256 bits.
pub fn decrypt(token: &str, key: &[u8; 32]) -> Result<Vec<u8>> {
    let parts = split(token)?;
    let [first, encrypted_key, iv, text, tag] = parts[..] else {
        return Err("Unexpected number of Base64URL parts, must be five".into());
    };
    let header = parse_object(&crate::utf8::decode(&decode(first)));
    let read = |name: &str| {
        let header = header.as_ref().map_err(String::clone)?;
        Ok(string(header, name)?.map(str::to_string))
    };
    let invalid = |e: String| format!("Invalid JWE header: {e}");
    let method = read("enc").map_err(invalid)?.ok_or_else(|| super::null_call("String.equals(Object)", "\"s\""))?;
    let algorithm = read("alg").map_err(invalid)?;
    let compression = read("zip").map_err(invalid)?;
    let critical = header.as_ref().map_or(Ok(None), |h| strings(h, "crit")).map_err(invalid)?;
    if algorithm.as_deref() == Some("none") {
        return Err("The JWE algorithm cannot be \"none\"".into());
    }
    if compression.is_some() && text.len() > MAX_COMPRESSED {
        return Err(format!("The JWE compressed cipher text exceeds the maximum allowed length of {MAX_COMPRESSED} characters"));
    }
    let problem = match algorithm.as_deref() {
        None => "The algorithm \"alg\" header parameter must not be null",
        Some("dir") if !encrypted_key.is_empty() => "Unexpected present JWE encrypted key",
        Some("dir") if iv.is_empty() => "Unexpected present JWE initialization vector (IV)",
        Some("dir") if tag.is_empty() => "Missing JWE authentication tag",
        Some("dir") if critical.iter().flatten().any(|c| c.as_deref() != Some("b64")) => {
            "Unsupported critical header parameter(s)"
        }
        Some("dir") => "",
        // Java's text: AlgorithmSupportMessage of Nimbus, in two parts.
        Some(other) => return Err(format!("Unsupported JWE algorithm {other}, must be dir")),
    };
    if !problem.is_empty() {
        return Err(problem.into());
    }
    let (iv, text, tag) = (decode(iv), decode(text), decode(tag));
    let wrong_key = |bits| format!("The Content Encryption Key (CEK) length for {method} must be {bits} bits");
    let plain = match method.as_str() {
        "A256GCM" => decrypt_gcm(key, &iv, &text, &tag, first.as_bytes())?,
        "A128CBC-HS256" => decrypt_cbc(key, &iv, &text, &tag, first.as_bytes())?,
        "A128CBC+HS256" | "XC20P" => return Err(format!("Not implemented: JWE encryption method {method}")),
        "A128GCM" => return Err(wrong_key(128)),
        "A192GCM" => return Err(wrong_key(192)),
        "A192CBC-HS384" => return Err(wrong_key(384)),
        "A256CBC-HS512" | "A256CBC+HS512" => return Err(wrong_key(512)),
        _ => return Err(wrong_key(0)),
    };
    match compression.as_deref() {
        None => Ok(plain),
        Some("DEF") => match inflate(&plain, None) {
            Ok((data, true)) => Ok(data),
            // Java's text: DeflateHelper of Nimbus, with what InflaterInputStream says.
            Ok(_) => Err("Couldn't decompress plain text: Unexpected end of ZLIB input stream".into()),
            Err(e) => Err(format!("Couldn't decompress plain text: {e}")),
        },
        Some(other) => Err(format!("Unsupported compression algorithm: {other}")),
    }
}

fn decrypt_gcm(key: &[u8], iv: &[u8], text: &[u8], tag: &[u8], aad: &[u8]) -> Result<Vec<u8>> {
    let nonce: [u8; 12] = iv.try_into().map_err(|_| "Not implemented: JWE initialization vectors that are not 96 bits")?;
    let cipher = Aes256Gcm::new_from_slice(key).map_err(|e| e.to_string())?;
    let msg = [text, tag].concat();
    if msg.len() < 16 {
        return Err("javax.crypto.ShortBufferException: Output buffer invalid".into());
    }
    // Java's text: AESGCM of Nimbus, with what the Java machine says.
    let failed = |_| "AES/GCM/NoPadding decryption failed: Tag mismatch!".to_string();
    cipher.decrypt(&Nonce::from(nonce), Payload { msg: &msg, aad }).map_err(failed)
}

fn decrypt_cbc(key: &[u8], iv: &[u8], text: &[u8], tag: &[u8], aad: &[u8]) -> Result<Vec<u8>> {
    let (mac_key, key) = key.split_at(16);
    let mut mac = <Hmac<Sha256> as KeyInit>::new_from_slice(mac_key).map_err(|e| e.to_string())?;
    for part in [aad, iv, text, &(aad.len() as u64 * 8).to_be_bytes()] {
        mac.update(part);
    }
    if mac.finalize().into_bytes()[..16] != *tag {
        return Err("MAC check failed".into());
    }
    let cipher = Aes128::new_from_slice(key).map_err(|e| e.to_string())?;
    let mut previous: Vec<u8> = iv.to_vec();
    let mut plain = Vec::with_capacity(text.len());
    if iv.len() != 16 || text.is_empty() || text.len() % 16 != 0 {
        return Err("Input length must be multiple of 16 when decrypting with padded cipher".into());
    }
    for block in text.chunks(16) {
        let mut b = aes_gcm::aes::Block::default();
        b.copy_from_slice(block);
        cipher.decrypt_block(&mut b);
        plain.extend(b.iter().zip(&previous).map(|(a, b)| a ^ b));
        previous = block.to_vec();
    }
    let padding = usize::from(*plain.last().unwrap_or(&0));
    let start = plain.len().checked_sub(padding).filter(|_| (1..=16).contains(&padding));
    match start.filter(|s| plain[*s..].iter().all(|b| usize::from(*b) == padding)) {
        Some(start) => plain.truncate(start),
        None => return Err("Given final block not properly padded. Such issues can arise if a bad key is used during decryption.".into()),
    }
    Ok(plain)
}

/// Decompresses raw DEFLATE data, and says whether it was complete. Fails if there is more than
/// `most`.
pub fn inflate(data: &[u8], most: Option<usize>) -> Result<(Vec<u8>, bool)> {
    let mut inflater = Decompress::new(false);
    let mut out = Vec::new();
    let mut buffer = [0; 1024];
    loop {
        // A few bytes can become a thousand times as many.
        crate::budget::look();
        let (read, written) = (inflater.total_in() as usize, inflater.total_out());
        let status = inflater.decompress(&data[read..], &mut buffer, FlushDecompress::None);
        let status = status.map_err(|e| e.to_string())?;
        let count = (inflater.total_out() - written) as usize;
        out.extend(&buffer[..count]);
        if most.is_some_and(|most| out.len() > most) {
            // Java's text: SHCParser.
            return Err("Maximum size exceeded".into());
        }
        let done = status == Status::StreamEnd;
        if done || (count == 0 && inflater.total_in() as usize == read) {
            return Ok((out, done));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_leniently() {
        assert_eq!(decode("dGVzdA"), b"test");
        assert_eq!(decode("d G*V-_w"), decode("dGV+/w"));
        assert_eq!(decode("dG8=dG8="), decode("dG8dG8"));
        assert_eq!(decode("d"), b"");
    }

    #[test]
    fn checks_uris() {
        let check = |uri: &str| uri_text(uri).err();
        fn uri_text(text: &str) -> Result<()> {
            uri(&json::parse_object(&format!("{{\"u\":\"{text}\"}}")).unwrap(), "u")
        }
        assert_eq!(check("http://a.org/b?c=%20#d"), None);
        assert_eq!(check("http://a b").unwrap(), "Illegal character in authority at index 7: http://a b");
        assert_eq!(check("http://a/ b").unwrap(), "Illegal character in path at index 9: http://a/ b");
        assert_eq!(check("urn:a b").unwrap(), "Illegal character in opaque part at index 5: urn:a b");
        assert_eq!(check("/a?%4").unwrap(), "Malformed escape pair at index 3: /a?%4");
    }

    #[test]
    fn a_header_of_another_kind_is_noticed_before_its_other_members() {
        let error = |part: &str| Header::parse(part).err();
        // {"alg":"none","jku":"http://a b"}
        assert_eq!(error("eyJhbGciOiJub25lIiwiamt1IjoiaHR0cDovL2EgYiJ9").unwrap(), "Not a JWS header");
        // {"alg":"dir","enc":"x","jku":"http://a b"}
        assert_eq!(error("eyJhbGciOiJkaXIiLCJlbmMiOiJ4Iiwiamt1IjoiaHR0cDovL2EgYiJ9").unwrap(), "Not a JWS header");
        // {"enc":"x"}
        assert_eq!(error("eyJlbmMiOiJ4In0").unwrap(), "Missing \"alg\" in header JSON object");
        // {"alg":"ES256","jku":"http://a b"}
        assert!(error("eyJhbGciOiJFUzI1NiIsImprdSI6Imh0dHA6Ly9hIGIifQ").unwrap().contains("at index 7"));
    }

    #[test]
    fn splits_tokens() {
        let error = |t| split(t).unwrap_err();
        assert!(error("a").ends_with("Missing part delimiters"));
        assert!(error("a.b").ends_with("Missing second delimiter"));
        assert!(error("a.b.c.d").ends_with("Missing fourth delimiter"));
        assert!(error("a.b.c.d.e.f").ends_with("Too many part delimiters"));
        assert_eq!(split(" a..c\n").unwrap(), ["a", "", "c"]);
    }

    #[test]
    fn decrypts() {
        // Made with another implementation: "hello" encrypted with a key of zeros.
        let key = [0; 32];
        let token = "eyJhbGciOiJkaXIiLCJlbmMiOiJBMjU2R0NNIn0..AAAAAAAAAAAAAAAA.psIsUSI.RvKu80ufUA-hTOVl36OO4Q";
        assert_eq!(decrypt(token, &key).unwrap(), b"hello");
        assert_eq!(decrypt("eyJhbGciOiJkaXIiLCJlbmMiOiJBMTI4Q0JDLUhTMjU2In0..AAAAAAAAAAAAAAAAAAAAAA.mDTtUYy8j76a88bst164wA.3w7aU9bamjOcEu470DauOQ", &key).unwrap(), b"hello");
        let changed = token.replace("eyJ", "eyK");
        assert!(decrypt(&changed, &key).is_err());
        assert!(decrypt(token, &[1; 32]).unwrap_err().ends_with("Tag mismatch!"));
    }
}
