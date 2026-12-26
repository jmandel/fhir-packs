//! Public keys: reading them from JWK, and checking signatures with them.

use super::certificate::Certificate;
use super::jose::{array, chain, decode, missing, parse_object, string, strings, uri, wrong_type};
use crate::json::{Kind, Node};
use hmac::{Hmac, KeyInit, Mac};
use p256::elliptic_curve::bigint::ConcatenatingMul;
use rsa::pkcs1v15::Pkcs1v15Sign;
use rsa::{BoxedUint, PublicKey};
use sha1::Sha1;
use sha2::digest::const_oid::AssociatedOid;
use sha2::{Digest, Sha256, Sha384, Sha512};

/// What Java shows for an exception that has no text.
pub(super) const NO_TEXT: &str = "null";

type Result<T> = std::result::Result<T, String>;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Curve {
    P256,
    Secp256k1,
    P384,
    P521,
}

impl Curve {
    pub fn name(self) -> &'static str {
        match self {
            Curve::P256 => "P-256",
            Curve::Secp256k1 => "secp256k1",
            Curve::P384 => "P-384",
            Curve::P521 => "P-521",
        }
    }

    fn from_name(name: &str) -> Option<Curve> {
        Some(match name {
            "P-256" => Curve::P256,
            "secp256k1" => Curve::Secp256k1,
            "P-384" => Curve::P384,
            "P-521" => Curve::P521,
            _ => return None,
        })
    }

    fn algorithm(self) -> &'static str {
        match self {
            Curve::P256 => "ES256",
            Curve::Secp256k1 => "ES256K",
            Curve::P384 => "ES384",
            Curve::P521 => "ES512",
        }
    }

    /// Length of a coordinate in bytes.
    pub fn size(self) -> usize {
        match self {
            Curve::P256 | Curve::Secp256k1 => 32,
            Curve::P384 => 48,
            Curve::P521 => 66,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Key {
    Ec { curve: Curve, x: Vec<u8>, y: Vec<u8> },
    Rsa { modulus: Vec<u8>, exponent: Vec<u8> },
    /// Edwards and Montgomery curves, by name.
    Octets { curve: String, x: Vec<u8> },
    Secret(Vec<u8>),
}

/// A key with its description.
#[derive(Debug, Clone)]
pub struct Jwk {
    pub id: Option<String>,
    pub key: Key,
    pub is_private: bool,
    /// Certificates for the key, in base64.
    pub chain: Vec<String>,
}

/// Reads a set of keys, skipping kinds of key that are not known.
pub fn parse_set(text: &str) -> Result<Vec<Jwk>> {
    let set = parse_object(text)?;
    let keys = array(&set, "keys")?.ok_or("Missing required \"keys\" member")?;
    let mut all = Vec::new();
    for (i, key) in keys.iter().enumerate() {
        if key.kind == Kind::Null {
            return Err(super::null_call("java.util.Map.get(Object)", "\"o\""));
        }
        if key.as_object().is_none() {
            return Err("The \"keys\" JSON array must contain JSON objects only".into());
        }
        match parse(key) {
            Ok(key) => all.push(key),
            Err(e) if e.starts_with("Unsupported key type") => {}
            Err(e) => return Err(format!("Invalid JWK at position {i}: {e}")),
        }
    }
    Ok(all)
}

/// Reads a key. Java first reads the members that belong to its kind, then those that all keys have, and checks them after
/// that, so the order of the errors is this one.
pub fn parse(json: &Node) -> Result<Jwk> {
    let kind = string(json, "kty")?.ok_or("Missing key type \"kty\" parameter")?;
    let bytes = |name: &str| Ok::<_, String>(string(json, name)?.map(decode));
    let needed = |value: Option<Vec<u8>>, what: &str| value.ok_or_else(|| format!("The {what} must not be null"));
    let curve = || match string(json, "crv")?.filter(|name| !name.trim_matches(|c| c <= ' ').is_empty()) {
        None => Err("The cryptographic curve string must not be null or empty".to_string()),
        Some(name) => Ok(name.to_string()),
    };
    let unknown = |curve: &str| format!("Unknown / unsupported curve: {curve}");
    let (key, is_private, common) = match kind {
        "EC" => {
            let name = curve()?;
            let (x, y, d) = (bytes("x")?, bytes("y")?, bytes("d")?);
            let common = Common::read(json)?;
            let (x, y) = (needed(x, "x coordinate")?, needed(y, "y coordinate")?);
            let curve = Curve::from_name(&name).ok_or_else(|| unknown(&name))?;
            let key = Key::ec(curve, x, y).ok_or_else(|| {
                let name = curve.name();
                format!("Invalid EC JWK: The 'x' and 'y' public coordinates are not on the {name} curve")
            })?;
            common.check_certificate(&key)?;
            (key, d.is_some(), common)
        }
        "RSA" => {
            let (modulus, exponent, d) = (bytes("n")?, bytes("e")?, bytes("d")?);
            // The second form of a private key: two primes and three numbers for them.
            let primes = ["p", "q", "dp", "dq", "qi"].map(|name| Ok::<_, String>(string(json, name)?.is_some()));
            let primes = primes.into_iter().collect::<Result<Vec<bool>>>()?;
            check_other_primes(json)?;
            let common = Common::read(json)?;
            let modulus = needed(modulus, "modulus value")?;
            let exponent = needed(exponent, "public exponent value")?;
            let key = Key::Rsa { modulus: plain(&modulus), exponent: plain(&exponent) };
            common.check_certificate(&key)?;
            const PRIMES: [&str; 5] = [
                "first prime factor",
                "second prime factor",
                "first factor CRT exponent",
                "second factor CRT exponent",
                "first CRT coefficient",
            ];
            let absent = primes.iter().position(|is_there| !is_there);
            if let Some(i) = absent.filter(|_| primes.contains(&true)) {
                let what = PRIMES[i];
                return Err(format!("Incomplete second private (CRT) representation: The {what} must not be null"));
            }
            (key, d.is_some() || absent.is_none(), common)
        }
        "OKP" => {
            let name = curve()?;
            let (x, d) = (bytes("x")?, bytes("d")?);
            let common = Common::read(json)?;
            if !matches!(name.as_str(), "Ed25519" | "Ed448" | "X25519" | "X448") {
                return Err(unknown(&name));
            }
            (Key::Octets { curve: name, x: needed(x, "x parameter")? }, d.is_some(), common)
        }
        "oct" => {
            let secret = bytes("k")?;
            let common = Common::read(json)?;
            (Key::Secret(needed(secret, "key value")?), true, common)
        }
        other => return Err(format!("Unsupported key type \"kty\" parameter: {other}")),
    };
    Ok(Jwk { id: common.id, key, is_private, chain: common.chain })
}

/// More primes of a private key. Java fails without a text when a member of one is not there.
fn check_other_primes(json: &Node) -> Result<()> {
    for prime in array(json, "oth")?.into_iter().flatten().filter(|p| p.as_object().is_some()) {
        let parts = ["r", "dq", "t"].map(|name| Ok::<_, String>(string(prime, name)?.is_some()));
        if parts.into_iter().collect::<Result<Vec<bool>>>()?.contains(&false) {
            return Err(NO_TEXT.into());
        }
    }
    Ok(())
}

/// What all kinds of keys can have.
struct Common { id: Option<String>, chain: Vec<String> }

impl Common {
    fn read(json: &Node) -> Result<Common> {
        let usage = string(json, "use")?;
        if usage.is_some_and(|u| u.trim_matches(|c| c <= ' ').is_empty()) {
            return Err("JWK use value must not be empty or blank".into());
        }
        let operations = strings(json, "key_ops")?;
        let all = ["sign", "verify", "encrypt", "decrypt", "wrapKey", "unwrapKey", "deriveKey", "deriveBits"];
        let allowed = match usage {
            Some("sig") => &all[..2],
            Some("enc") => &all[2..6],
            _ => &all[..],
        };
        let operations = || operations.iter().flatten().flatten();
        if let Some(other) = operations().find(|o| !all.contains(&o.as_str())) {
            return Err(format!("Invalid JWK operation: {other}"));
        }
        string(json, "alg")?;
        let id = string(json, "kid")?.map(str::to_string);
        uri(json, "x5u")?;
        for name in ["x5t", "x5t#S256"] {
            string(json, name)?;
        }
        let chain = chain(json)?.unwrap_or_default();
        for name in ["exp", "nbf", "iat"] {
            check_time(json, name)?;
        }
        if let Some(revoked) = json.get("revoked").filter(|n| n.kind != Kind::Null) {
            revoked.as_object().ok_or_else(|| wrong_type("revoked"))?;
            if !check_time(revoked, "revoked_at")? {
                return Err(missing("revoked_at"));
            }
            string(revoked, "reason")?;
        }
        if operations().any(|o| !allowed.contains(&o.as_str())) {
            return Err(
                "The key use \"use\" and key options \"key_ops\" parameters are not consistent, see RFC 7517, section 4.3".into(),
            );
        }
        for (i, c) in chain.iter().map(|c| decode(c)).enumerate().filter(|(_, c)| !c.is_empty()) {
            Certificate::read(&c).map_err(|e| {
                // Java's text: X509CertChainUtils of Nimbus, in two parts.
                format!("Invalid X.509 certificate chain \"x5c\": Invalid X.509 certificate at position {i}: {e}")
            })?;
        }
        Ok(Common { id, chain })
    }

    /// Checks that the first certificate, if there is one, is for the key.
    fn check_certificate(&self, key: &Key) -> Result<()> {
        let Some(first) = self.chain.first().map(|c| decode(c)) else { return Ok(()) };
        if first.is_empty() {
            let of = "the return value of \"java.util.List.get(int)\"";
            return Err(super::null_call("java.security.cert.X509Certificate.getPublicKey()", of));
        }
        match Certificate::read(&first).and_then(|c| c.key).is_ok_and(|k| k == *key) {
            true => Ok(()),
            false => Err("The public subject key info of the first X.509 certificate in the chain must match the JWK type and public parameters".into()),
        }
    }
}

/// Whether a member with a time is there, which has to be a number.
fn check_time(json: &Node, name: &str) -> Result<bool> {
    match json.get(name).map(|n| &n.kind) {
        None | Some(Kind::Null) => Ok(false),
        Some(Kind::Number(_)) => Ok(true),
        Some(_) => Err(wrong_type(name)),
    }
}

/// A number without zeros in front.
pub(super) fn plain(number: &[u8]) -> Vec<u8> {
    number.iter().copied().skip_while(|b| *b == 0).collect()
}

/// Fits a number to a length, if it is not too big.
fn fit(number: &[u8], length: usize) -> Option<Vec<u8>> {
    let start = number.iter().position(|b| *b != 0).unwrap_or(number.len());
    let mut out = vec![0; length.checked_sub(number.len() - start)?];
    out.extend(&number[start..]);
    Some(out)
}

impl Key {
    /// A key on an elliptic curve, if the point is on it.
    pub fn ec(curve: Curve, x: Vec<u8>, y: Vec<u8>) -> Option<Key> {
        let (x, y) = (fit(&x, curve.size())?, fit(&y, curve.size())?);
        let point = [&[4], &x[..], &y[..]].concat();
        let is_on_curve = match curve {
            Curve::P256 => p256::ecdsa::VerifyingKey::from_sec1_bytes(&point).is_ok(),
            Curve::P384 => p384::ecdsa::VerifyingKey::from_sec1_bytes(&point).is_ok(),
            Curve::P521 => p521::ecdsa::VerifyingKey::from_sec1_bytes(&point).is_ok(),
            Curve::Secp256k1 => is_on_secp256k1(&x, &y),
        };
        is_on_curve.then_some(Key::Ec { curve, x, y })
    }

    /// Whether the key can be used with an algorithm.
    pub fn check_algorithm(&self, algorithm: &str) -> Result<()> {
        let supported = match self {
            Key::Ec { curve, .. } => curve.algorithm(),
            // Java's text: AlgorithmSupportMessage of Nimbus, which makes the list.
            Key::Rsa { .. } => "RS256, RS384, RS512, PS256, PS384 or PS512",
            Key::Secret(secret) => {
                if secret.len() < 32 {
                    return Err("The secret length must be at least 256 bits".into());
                }
                let needed = match algorithm {
                    "HS384" => 384,
                    "HS512" => 512,
                    _ => 256,
                };
                if secret.len() * 8 < needed {
                    return Err(format!("The secret length for {algorithm} must be at least {needed} bits"));
                }
                // Java's text: AlgorithmSupportMessage of Nimbus, which makes the list.
                "HS256, HS384 or HS512"
            }
            Key::Octets { curve, .. } if curve != "Ed25519" => {
                return Err(format!("Unsupported OKP curve: {curve}"));
            }
            Key::Octets { .. } if matches!(algorithm, "Ed25519" | "EdDSA") => return Ok(()),
            Key::Octets { .. } => {
                return Err(format!("The algorithm {algorithm} is not one an Ed25519 key signs with"));
            }
        };
        match !algorithm.is_empty() && supported.split([',', ' ']).any(|s| s == algorithm) {
            true => Ok(()),
            false => Err(format!("Unsupported JWS algorithm {algorithm}, must be {supported}")),
        }
    }

    /// Checks a signature in the form that JWS has.
    pub fn verify(&self, algorithm: &str, data: &[u8], signature: &[u8]) -> Result<bool> {
        Ok(match (self, algorithm) {
            (Key::Ec { curve, x, y }, _) => verify_ec(*curve, &[&[4], &x[..], &y[..]].concat(), data, signature)?,
            (Key::Rsa { .. }, "RS256" | "RS384" | "RS512") => {
                let digest = &algorithm[2..];
                self.check_length(digest).map_err(|e| format!("Invalid public RSA key: {e}"))?;
                self.verify_rsa(digest, data, signature)?
            }
            (Key::Rsa { modulus, exponent }, _) => {
                let key = rsa_key(modulus, exponent)?;
                // The salt is as long as the digest.
                let needed = 2 * algorithm[2..].parse::<usize>().unwrap_or(256) / 8 + 2;
                if length_of(modulus) < needed {
                    // Java's text: Nimbus's RSASSA, with that of RSAPSSSignature.
                    return Err(format!("Invalid public RSA key: Key is too short, need min {needed} bytes"));
                }
                match algorithm {
                    "PS256" => key.pss_verify::<Sha256>(data, signature),
                    "PS384" => key.pss_verify::<Sha384>(data, signature),
                    _ => key.pss_verify::<Sha512>(data, signature),
                }
                .is_ok()
            }
            (Key::Octets { x, .. }, _) => super::ed25519::verify(x, data, signature)?,
            (Key::Secret(secret), "HS256") => mac::<Hmac<Sha256>>(secret, data, signature),
            (Key::Secret(secret), "HS384") => mac::<Hmac<Sha384>>(secret, data, signature),
            (Key::Secret(secret), _) => mac::<Hmac<Sha512>>(secret, data, signature),
        })
    }

    /// Whether an RSA key is long enough for a signature with PKCS#1 v1.5 padding over a digest of so many bits.
    pub fn check_length(&self, digest: &str) -> Result<()> {
        let Key::Rsa { modulus, .. } = self else { return Ok(()) };
        // DigestInfo with this digest, and eleven bytes of padding.
        let needed = 11 + match digest {
            "1" => 35,
            "256" => 51,
            "384" => 67,
            _ => 83,
        };
        match length_of(modulus) < needed {
            true => Err("Key is too short for this signature algorithm".into()),
            false => Ok(()),
        }
    }

    /// Checks an RSA signature with PKCS#1 v1.5 padding, over a digest of 1, 256, 384 or 512 bits.
    pub fn verify_rsa(&self, digest: &str, data: &[u8], signature: &[u8]) -> Result<bool> {
        let Key::Rsa { modulus, exponent } = self else {
            // Own text: only RSA keys come here.
            return Err("Supplied key is not an RSA key".into());
        };
        let key = rsa_key(modulus, exponent)?;
        Ok(match digest {
            "1" => is_signed::<Sha1>(&key, data, signature),
            "256" => is_signed::<Sha256>(&key, data, signature),
            "384" => is_signed::<Sha384>(&key, data, signature),
            _ => is_signed::<Sha512>(&key, data, signature),
        })
    }
}

/// Whether a signature is the one for these data. Its DigestInfo names the algorithm of the digest, with NULL as its parameters (RFC 8017, 9.2).
/// Java also takes one without them, as some old signers write it. The signature has to be one of the two byte for byte.
fn is_signed<D: Digest + AssociatedOid>(key: &PublicKey, data: &[u8], signature: &[u8]) -> bool {
    let digest = D::digest(data);
    let with_null = Pkcs1v15Sign::new::<D>();
    let without = Pkcs1v15Sign { hash_len: with_null.hash_len, prefix: without_null(&with_null.prefix) };
    [with_null, without].into_iter().any(|form| key.verify(form, &digest, signature).is_ok())
}

/// What stands before the digest in a DigestInfo, without the NULL that ends the algorithm:
/// `30 len 30 len 06 .. 05 00 04 len`.
fn without_null(prefix: &[u8]) -> Box<[u8]> {
    let (start, end) = prefix.split_at(prefix.len() - 4);
    let mut out = [start, &end[2..]].concat();
    out[1] -= 2;
    out[3] -= 2;
    out.into()
}

/// The bytes that a number takes without zeros in front.
fn length_of(number: &[u8]) -> usize {
    number.iter().skip_while(|b| **b == 0).count()
}

fn mac<M: Mac + KeyInit>(secret: &[u8], data: &[u8], expected: &[u8]) -> bool {
    <M as KeyInit>::new_from_slice(secret).is_ok_and(|m| m.chain_update(data).verify_slice(expected).is_ok())
}

/// Whether y² = x³ + 7, modulo 2²⁵⁶ - 2³² - 977.
fn is_on_secp256k1(x: &[u8], y: &[u8]) -> bool {
    let mut prime = [0xFF; 32];
    prime[27..].copy_from_slice(&[0xFE, 0xFF, 0xFF, 0xFC, 0x2F]);
    let number = BoxedUint::from_be_slice_vartime;
    let prime = number(&prime).to_nz().expect("not zero");
    let times = |a: &BoxedUint, b: &BoxedUint| a.concatenating_mul(b).rem_vartime(&prime);
    let (x, y) = (number(x), number(y));
    let right = times(&times(&x, &x), &x).concatenating_add(&number(&[7])).rem_vartime(&prime);
    times(&y, &y) == right
}

/// Java accepts keys of 512 to 16384 bits, and counts whole bytes.
fn rsa_key(modulus: &[u8], exponent: &[u8]) -> Result<PublicKey> {
    let number = |bytes: &[u8]| BoxedUint::from_be_slice_vartime(bytes);
    // The library refuses exponents above 2^33, which Java takes, as RFC 8017 (3.1) allows all below the modulus. Then only the modulus is checked.
    let is_large = length_of(exponent) > 4 && number(exponent) < number(modulus);
    let checked = if is_large { number(&[3]) } else { number(exponent) };
    let key = PublicKey::new_with_size_limits(number(modulus), checked, 505..=16384).map_err(|e| format!("Invalid public RSA key: {e}"))?;
    Ok(if is_large { PublicKey::new_unchecked(number(modulus), number(exponent)) } else { key })
}

fn verify_ec(curve: Curve, point: &[u8], data: &[u8], signature: &[u8]) -> Result<bool> {
    /// Checks with one of the curve crates, which have the same shape.
    macro_rules! verify {
        ($curve:ident) => {{
            use $curve::ecdsa::signature::Verifier;
            let key = $curve::ecdsa::VerifyingKey::from_sec1_bytes(point).map_err(|e| e.to_string())?;
            $curve::ecdsa::Signature::from_slice(signature).is_ok_and(|s| key.verify(data, &s).is_ok())
        }};
    }
    Ok(match curve {
        Curve::P256 => verify!(p256),
        Curve::P384 => verify!(p384),
        Curve::P521 => verify!(p521),
        // Java 17 reads keys on this curve, but finds every signature wrong.
        Curve::Secp256k1 => false,
    })
}
