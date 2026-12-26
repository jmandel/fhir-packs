//! Finds the key a signature names among the files the application provides, as in Java's
//! `CertificateScanner`.

use super::certificate::Certificate;
use super::jose;
use super::jwk::{self, Jwk, Key};
use crate::fhirpath::text::{encode_base64, hash_order};
use sha1::Sha1;
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;

pub struct Found {
    pub key: Key,
    pub certificate: Option<Certificate>,
}

/// Looks for a key by its id. An error means that a file is of a kind that is not implemented, or
/// that Java fails altogether.
pub fn find(files: &BTreeMap<String, Vec<u8>>, id: &str) -> Result<Option<Found>, String> {
    // Java keeps the files in a hash map.
    for name in hash_order(files.keys().collect::<Vec<_>>()) {
        if let Some(found) = scan(name, &files[name], id)? {
            return Ok(Some(found));
        }
    }
    Ok(None)
}

fn scan(name: &str, content: &[u8], id: &str) -> Result<Option<Found>, String> {
    let file = name.rsplit('/').next().unwrap_or(name).to_lowercase();
    let extension = file.rsplit_once('.').filter(|(start, _)| !start.is_empty()).map_or("", |(_, e)| e);
    let unread = |kind: &str| Err(format!("Not implemented: reading certificates from {kind} files"));
    match extension {
        "json" | "jwks" => Ok(from_json(content, id)),
        // JAVA-BUG(certificates-in-pem): the marks around the certificate are lost before it is read, so none is found.
        // Right would be to read it.
        "pem" | "crt" | "cer" => Ok(None),
        "der" => from_der(content, id),
        "p12" | "pfx" => unread("PKCS #12"),
        "jks" => unread("JKS"),
        _ if is_text(content) => {
            let text = crate::utf8::decode(content);
            let is_json = text.trim_matches(|c| c <= ' ').starts_with(['{', '[']);
            Ok(is_json.then(|| from_json(content, id)).flatten())
        }
        _ if content.is_empty() || Certificate::read(content).is_ok() => from_der(content, id),
        _ => unread("PKCS #12"),
    }
}

fn is_text(content: &[u8]) -> bool {
    let sample = &content[..content.len().min(1024)];
    let text = sample.iter().filter(|b| matches!(b, 32..=126 | 9 | 10 | 13)).count();
    !sample.is_empty() && text as f64 / sample.len() as f64 > 0.95
}

/// A set of keys, or a single one.
fn from_json(content: &[u8], id: &str) -> Option<Found> {
    let text = crate::utf8::decode(content);
    let keys = match jwk::parse_set(&text) {
        Ok(keys) => keys,
        Err(_) => vec![jose::parse_object(&text).and_then(|n| jwk::parse(&n)).ok()?],
    };
    let Jwk { key, chain, .. } = keys.into_iter().find(|k| k.id.as_deref() == Some(id))?;
    let certificate = chain.first().and_then(|c| Certificate::read(&jose::decode(c)).ok());
    Some(Found { key, certificate })
}

fn from_der(content: &[u8], id: &str) -> Result<Option<Found>, String> {
    let Ok(certificate) = Certificate::read(content) else { return Ok(None) };
    let Ok(key) = certificate.key.clone() else { return Ok(None) };
    let fields = match &key {
        Key::Rsa { modulus, exponent } => {
            let part = |b: &[u8]| encode_base64(b, true).trim_end_matches('=').to_string();
            format!("{{\"e\":\"{}\",\"kty\":\"RSA\",\"n\":\"{}\"}}", part(exponent), part(modulus))
        }
        // Java needs a library for this that its release does not have.
        Key::Ec { .. } => return Err("org/bouncycastle/cert/jcajce/JcaX509CertificateHolder".into()),
        _ => return Ok(None),
    };
    let print = |digest: &[u8]| encode_base64(digest, true).trim_end_matches('=').to_string();
    let subject = certificate.subject.rfc2253();
    let common_name = subject.split_once("CN=").map(|(_, rest)| {
        rest.split(',').next().unwrap_or(rest).trim_matches(|c| c <= ' ').to_string()
    });
    let key_id = certificate.key_id();
    let ids = [
        Some(certificate.serial_decimal()),
        Some(print(&Sha256::digest(&fields))),
        Some(print(&Sha1::digest(&fields))),
        Some(certificate.serial_hex()),
        key_id.clone(),
        key_id.map(|k| k.to_uppercase()),
        common_name,
    ];
    let is_named = ids.iter().flatten().any(|i| i == id);
    Ok(is_named.then_some(Found { key, certificate: Some(certificate) }))
}
