//! Signatures that are signed tokens (JWS) without their payload, as JAdES has them.

use super::{decode_text, Signed};
use crate::fhirpath::text::{encode_base64, is_integer};
use crate::json::{self, Node};
use crate::signatures::certificate::Certificate;
use crate::signatures::jose::Jws;
use crate::signatures::jwk::Key;
use crate::signatures::{compare, null_call, scanner};
use crate::validator::path::Path;
use crate::validator::report::Messages;
use crate::validator::text::decode_loosely;
use crate::validator::{Result, Validator};
use crate::{hint, rule, warning};
use std::rc::Rc;

// JAVA-BUG(time-of-a-signature-in-crit): `sigT`, which is read below, is missing here.
/// Members of a header that a signature can call critical although nothing here checks them.
const DEFERRED: [&str; 7] = ["srCms", "iat", "alg", "typ", "x5c", "sigD", "version"];

/// The text of a primitive member, as Java gives it.
fn text(object: &Node, name: &str) -> Option<String> {
    shown(object.get(name)?)
}

fn shown(value: &Node) -> Option<String> {
    match value.kind {
        json::Kind::Null => Some("null".into()),
        _ => value.primitive_text().map(str::to_string),
    }
}

/// The key a signature was made with, as far as it is known.
#[derive(Default)]
struct Signer {
    key: Option<Key>,
    certificate: Option<Certificate>,
    /// What the header calls the key.
    id: Option<String>,
}

/// The time that a number of seconds stands for.
fn time_of(seconds: &str) -> String {
    let seconds: i64 = seconds.parse().unwrap_or(0);
    let (days, rest) = (seconds.div_euclid(86400), seconds.rem_euclid(86400));
    // From days since 1970 to a date, counting years from March.
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let day = z.rem_euclid(146_097);
    let year = (day - day / 1460 + day / 36524 - day / 146_096) / 365;
    let day = day - (365 * year + year / 4 - year / 100);
    let month = (5 * day + 2) / 153;
    let (d, m) = (day - (153 * month + 2) / 5 + 1, if month < 10 { month + 3 } else { month - 9 });
    let y = year + era * 400 + i64::from(m <= 2);
    format!("{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}Z", rest / 3600, rest % 3600 / 60, rest % 60)
}

impl Validator {
    pub(super) fn check_token(&self, m: &mut Messages, signed: &Signed, path: &Rc<Path>, token: &str) -> Result<bool> {
        let parts: Vec<&str> = crate::budget::collect(token.split('.'));
        let [first, payload, signature] = parts[..] else {
            return Ok(rule!(m, "invalid", path, false, "BUNDLE_SIGNATURE_JWS_PARTS", parts.len()));
        };
        let header = match json::parse_object_as_content(&decode_text(first)) {
            Ok(header) => header,
            Err(e) => return Ok(rule!(m, "invalid", path, false, "BUNDLE_SIGNATURE_HEADER_PARSE", e)),
        };
        if !self.check_critical(m, path, &header) {
            return Ok(false);
        }
        let mut ok = true;
        if text(&header, "alg").as_deref() == Some("EdDSA") {
            hint!(m, "business-rule", path, false, "BUNDLE_SIGNATURE_ALG_EDDSA");
        }
        let time = self.check_header_time(m, signed, path, &header, &mut ok);
        let (form, is_xml) = self.canonicalization(m, signed, path, text(&header, "canon"), &mut ok);
        let commitment = commitment(&header)?;
        let member = |name| commitment.and_then(|c| text(c, name));
        let purpose = self.purpose(signed, member("id"), member("desc"))?;
        let signer = self.find_signer(m, path, &header, &mut ok)?;
        self.check_signer(m, signed, path, signer.certificate.as_ref());
        if !payload.is_empty() {
            warning!(m, "value", path, false, "BUNDLE_SIGNATURE_PAYLOAD_PRESENT");
        }
        let Some(key) = &signer.key else { return Ok(ok) };
        let content = match self.exception(self.signed_content(signed, &form, is_xml))? {
            Ok(content) => content,
            Err(e) => return Ok(rule!(m, "exception", path, false, "BUNDLE_SIGNATURE_PAYLOAD_ERROR", e)),
        };
        let encoded = encode_base64(content.as_bytes(), true);
        let encoded = encoded.trim_end_matches('=');
        let checked = Jws::parse(&format!("{first}.{encoded}.{signature}")).and_then(|jws| {
            // Java leaves nothing out for keys that are shared secrets.
            let deferred: &[&str] = if matches!(key, Key::Secret(_)) { &[] } else { &DEFERRED };
            jws.verify(key, deferred)
        });
        let verified = match self.exception(checked)? {
            Ok(verified) => verified,
            Err(e) => return Ok(rule!(m, "exception", path, false, "BUNDLE_SIGNATURE_SIG_ERROR", e)),
        };
        if verified {
            hint!(m, "informational", path, false, "BUNDLE_SIGNATURE_SIG_OK");
        } else {
            ok = false;
            match &signer.id {
                Some(id) => rule!(m, "value", path, false, "BUNDLE_SIGNATURE_SIG_FAIL_KID", id),
                None => rule!(m, "value", path, false, "BUNDLE_SIGNATURE_SIG_FAIL_CERT"),
            };
            if !payload.is_empty() {
                self.explain(m, path, &content, encoded, payload)?;
            }
        }
        if let Some(certificate) = &signer.certificate {
            let mut names = certificate.names();
            names.sort();
            let id = match verified {
                true => "BUNDLE_SIGNATURE_SIGNED_BY_VERIFIED",
                false => "BUNDLE_SIGNATURE_SIGNED_BY",
            };
            hint!(m, "informational", path, false, id, names.join(","));
        }
        if let Some(time) = &time {
            let id = match verified {
                true => "BUNDLE_SIGNATURE_SIGNED_AT_VERIFIED",
                false => "BUNDLE_SIGNATURE_SIGNED_AT",
            };
            hint!(m, "informational", path, false, id, time);
        }
        self.report_purpose(m, path, &purpose, verified);
        if let Some(c) = &signer.certificate {
            let (subject, issuer) = (c.subject.rfc2253(), c.issuer.rfc2253());
            let serial = c.serial_hex().to_uppercase();
            hint!(m, "informational", path, false, "BUNDLE_SIGNATURE_CERT_DETAILS", subject, issuer, serial);
            let source = encode_base64(&c.source, false);
            let source = format!("-----BEGIN CERTIFICATE-----{source}-----END CERTIFICATE-----");
            hint!(m, "informational", path, false, "BUNDLE_SIGNATURE_CERT_SOURCE", source);
        }
        Ok(ok)
    }

    /// Reports members that the header calls critical and that are not known.
    fn check_critical(&self, m: &mut Messages, path: &Rc<Path>, header: &Node) -> bool {
        let Some(critical) = header.get("crit") else { return true };
        let names = match critical.as_array() {
            Some(items) => items.iter().filter_map(shown).collect(),
            None => vec![text(header, "crit").unwrap_or("null".into())],
        };
        let mut ok = true;
        for name in names.iter().filter(|n| *n != "b64" && !DEFERRED.contains(&n.as_str())) {
            ok = rule!(m, "not-supported", path, false, "BUNDLE_SIGNATURE_CRIT_UNKNOWN", name);
        }
        ok
    }

    /// The signing time that the header gives, after checking it.
    fn check_header_time(
        &self,
        m: &mut Messages,
        signed: &Signed,
        path: &Rc<Path>,
        header: &Node,
        ok: &mut bool,
    ) -> Option<String> {
        let mut time = text(header, "sigT");
        if let Some(seconds) = time.as_ref().filter(|t| is_integer(t)) {
            warning!(m, "invalid", path, false, "BUNDLE_SIGNATURE_HEADER_SIG_TIME_WRONG_FORMAT", seconds);
            time = Some(time_of(seconds));
        }
        if time.is_none() && header.get("iat").is_some() {
            let seconds = text(header, "iat");
            match seconds.as_deref().filter(|s| is_integer(s)) {
                Some(seconds) => time = Some(time_of(seconds)),
                None => *ok &= rule!(m, "invalid", path, false, "BUNDLE_SIGNATURE_SIG_TIME_INVALID", seconds),
            }
        }
        let when = signed.signature.child("when");
        if time.is_none() {
            warning!(m, "not-found", path, false, "BUNDLE_SIGNATURE_HEADER_NO_SIG_TIME");
        }
        match (&when, &time) {
            (None, _) => {
                rule!(m, "not-found", path, false, "BUNDLE_SIGNATURE_NO_WHEN");
            }
            (Some(_), Some(time)) => {
                let id = "BUNDLE_SIGNATURE_HEADER_WHEN_MISMATCH";
                *ok &= self.check_time(m, path, time, when.as_ref(), id);
            }
            _ => {}
        }
        time
    }

    fn find_signer(&self, m: &mut Messages, path: &Rc<Path>, header: &Node, ok: &mut bool) -> Result<Signer> {
        let mut signer = Signer::default();
        if let Some(chain) = header.get("x5c") {
            let read = || {
                let list = "\"org.hl7.fhir.utilities.json.model.JsonObject.getJsonArray(String)\"";
                let list = chain.as_array().ok_or_else(|| {
                    null_call("org.hl7.fhir.utilities.json.model.JsonArray.get(int)", &format!("the return value of {list}"))
                })?;
                let first = list.first().ok_or("Index 0 out of bounds for length 0")?;
                let text = first.primitive_text().ok_or("Cannot read the array length because \"buf\" is null")?;
                Certificate::read(&decode_loosely(text))
            };
            match read() {
                Ok(certificate) => {
                    match &certificate.key {
                        Ok(key) => signer.key = Some(key.clone()),
                        Err(e) => {
                            *ok = rule!(m, "invalid", path, false, "BUNDLE_SIGNATURE_HEADER_X509_ERROR", e);
                        }
                    }
                    signer.certificate = Some(certificate);
                }
                Err(e) => *ok = rule!(m, "invalid", path, false, "BUNDLE_SIGNATURE_HEADER_X509_ERROR", e),
            }
        } else if header.get("kid").is_some() {
            signer.id = text(header, "kid");
            // Java shows an identifier that is no text as nothing.
            let id = signer.id.clone().unwrap_or_else(|| "null".into());
            match self.exception(scanner::find(&self.settings.certificates, &id))? {
                Ok(Some(found)) => {
                    (signer.key, signer.certificate) = (Some(found.key), found.certificate);
                }
                // Java has no error of its own for this: it stops.
                Err(e) => return Err(e.into()),
                Ok(None) => {
                    // Java notices that there is no certificate, and then that there is no key.
                    for _ in 0..2 {
                        warning!(m, "not-found", path, false, "BUNDLE_SIGNATURE_HEADER_CERT_NOT_FOUND", &id);
                    }
                }
            }
        } else {
            warning!(m, "not-found", path, false, "BUNDLE_SIGNATURE_HEADER_NO_KID_OR_CERT");
        }
        Ok(signer)
    }

    /// Says how the content differs from what was signed, which the token should not have in it.
    fn explain(
        &self,
        m: &mut Messages,
        path: &Rc<Path>,
        content: &str,
        encoded: &str,
        payload: &str,
    ) -> Result<()> {
        let was_signed = decode_loosely(payload);
        if was_signed == content.as_bytes() {
            let is_same = payload == encoded;
            rule!(m, "value", path, is_same, "BUNDLE_SIGNATURE_PAYLOAD_BASE64_DIFF");
            return Ok(());
        }
        let id = "BUNDLE_SIGNATURE_PAYLOAD_MISMATCH";
        rule!(m, "value", path, false, id, content.len(), was_signed.len());
        let mut read = |text: &str| match json::parse_object_as_content(text) {
            Ok(n) => Some(n),
            Err(e) => {
                rule!(m, "invalid", path, false, "BUNDLE_SIGNATURE_PAYLOAD_INVALID_JSON", e);
                None
            }
        };
        let (signed, now) = (read(&crate::utf8::decode(&was_signed)), read(content));
        let (Some(signed), Some(now)) = (&signed, &now) else {
            let object = "org.hl7.fhir.utilities.json.model.JsonObject";
            let e = match now {
                None => null_call(&format!("{object}.has(String)"), "\"expectedJsonObject\""),
                Some(_) => null_call(&format!("{object}.getProperties()"), "\"actualJsonObject\""),
            };
            rule!(m, "exception", path, false, "BUNDLE_SIGNATURE_PAYLOAD_INVALID_JSON", e);
            return Ok(());
        };
        match self.exception(compare::objects("payload", "$", now, signed))? {
            Ok(None) => hint!(m, "informational", path, false, "BUNDLE_SIGNATURE_PAYLOAD_JSON_MATCHES"),
            Ok(Some(d)) => hint!(m, "value", path, false, "BUNDLE_SIGNATURE_PAYLOAD_JSON_NO_MATCH", d),
            Err(e) => rule!(m, "exception", path, false, "BUNDLE_SIGNATURE_PAYLOAD_INVALID_JSON", e),
        };
        Ok(())
    }
}

/// What the signer committed to, in a JAdES header.
fn commitment(header: &Node) -> Result<Option<&Node>> {
    let Some(list) = header.get("srCms") else { return Ok(None) };
    let Some(list) = list.as_array() else {
        return Err(null_call("org.hl7.fhir.utilities.json.model.JsonArray.size()", "\"srCms\"").into());
    };
    let Some(first) = list.first().filter(|f| f.as_object().is_some()) else { return Ok(None) };
    let id = first.get("commId").filter(|c| c.as_object().is_some());
    let missing = || null_call("org.hl7.fhir.utilities.json.model.JsonObject.asString(String)", "\"commId\"");
    Ok(Some(id.ok_or_else(missing)?))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn writes_times() {
        for (seconds, time) in [
            ("0", "1970-01-01T00:00:00Z"),
            ("1603428896", "2020-10-23T04:54:56Z"),
            ("951782400", "2000-02-29T00:00:00Z"),
            ("-1", "1969-12-31T23:59:59Z"),
        ] {
            assert_eq!(time_of(seconds), time);
        }
    }
}
