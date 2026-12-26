//! Signatures of a bundle, in `Bundle.signature` or in a Provenance that the bundle holds.
//!
//! What each signature covers is written again in canonical form, and compared with what was signed.
//! Java says a lot about each signature, whether it is right or not.

mod dsig;
mod jose;

use crate::element::Id;
use crate::json::{self, Node};
use crate::msg;
use crate::signatures::canonical::{to_json, to_xml, Filter};
use crate::signatures::certificate::Certificate;
use crate::terminology::model::Coding;
use crate::validator::node::El;
use crate::validator::path::Path;
use crate::validator::report::Messages;
use crate::validator::text::{decode_loosely, instant, may_be_base64};
use crate::validator::{Failure, Result, Validator};
use crate::{hint, rule, warning};
use std::rc::Rc;

const IN_PROGRESS: &str = "Signature Verification is a work in progress. Feedback welcome at https://chat.fhir.org/#narrow/channel/179247-Security-and-Privacy/topic/Signature/with/524324965";

/// A signature with what it is about.
struct Signed<'a> {
    bundle: &'a El,
    /// The Provenance the signature is in, if it is in one.
    provenance: Option<&'a El>,
    signature: &'a El,
    /// Entries that no signature covers.
    excluded: &'a [Id],
}

/// Whether there is data in a format that Java verifies.
fn is_checkable(signature: &El) -> bool {
    signature.has_child("data")
        && matches!(
            signature.text("sigFormat").as_deref(),
            Some("application/jose" | "application/pkcs7-signature")
        )
}

fn decode_text(text: &str) -> String {
    crate::utf8::decode(&decode_loosely(text)).into_owned()
}

impl Validator {
    pub(super) fn check_signatures(&self, m: &mut Messages, bundle: &El, path: &Rc<Path>, entries: &[El]) -> Result<bool> {
        let mut ok = true;
        // Bundle.signature is how R5 signs a bundle. In R6 a Provenance in the bundle does.
        if let Some(signature) = bundle.child("signature") {
            let signed = Signed { bundle, provenance: None, signature: &signature, excluded: &[] };
            ok &= self.check_signature(m, &signed, path)?;
        }
        let mut signing = Vec::new();
        for (i, entry) in entries.iter().enumerate() {
            if let Some(resource) = entry.child("resource").filter(|r| self.is_signing_provenance(r)) {
                signing.push((i, entry, resource));
            }
        }
        let excluded: Vec<Id> = signing.iter().map(|(_, entry, _)| entry.id).collect();
        for (_, _, provenance) in &signing {
            for signature in provenance.children_named("signature").iter().filter(|s| is_checkable(s)) {
                let signed = Signed { bundle, provenance: Some(provenance), signature, excluded: &excluded };
                ok &= self.check_signature(m, &signed, path)?;
            }
        }
        for (i, entry, provenance) in &signing {
            let is_signed = provenance.children_named("signature").iter().any(is_checkable);
            self.note_unsigned_entry(m, path, *i, entry, is_signed);
        }
        Ok(ok)
    }

    fn check_signature(&self, m: &mut Messages, signed: &Signed, path: &Rc<Path>) -> Result<bool> {
        let mut format = signed.signature.text("sigFormat");
        let data = signed.signature.text("data");
        if format.as_deref().is_none_or(str::is_empty) {
            let id = "BUNDLE_SIGNATURE_NO_SIG_FORMAT";
            if !hint!(m, "not-supported", path, !signed.signature.has_child("data"), id) {
                if let Some(header) = data.as_deref().and_then(header_of) {
                    if header.get("alg").is_some() {
                        format = Some("application/jose".into());
                    }
                    hint!(m, "not-supported", path, false, "BUNDLE_SIGNATURE_SIG_FORMAT_JOSE");
                }
            }
        }
        let Some(format) = format else { return Ok(true) };
        let is_xml = format == "application/pkcs7-signature";
        if format.starts_with("image/") || format.starts_with("application/pdf") {
            return Ok(true);
        }
        if !is_xml && format != "application/jose" {
            hint!(m, "not-supported", path, false, "BUNDLE_SIGNATURE_NOT_CHECKED_KIND", format);
            return Ok(true);
        }
        let Some(data) = data else {
            hint!(m, "not-found", path, false, "BUNDLE_SIGNATURE_NOT_CHECKED_DATA", format);
            return Ok(true);
        };
        let mut ok = true;
        let data = match may_be_base64(&data) {
            true => decode_text(&data),
            false if is_xml => {
                warning!(m, "invalid", path, false, "BUNDLE_SIGNATURE_NOT_CHECKED_DATA_B64");
                return Ok(true);
            }
            false if data.split('.').count() == 3 => {
                ok = rule!(m, "invalid", path, false, "BUNDLE_SIGNATURE_CHECKED_DATA_B64");
                data
            }
            false => return Ok(rule!(m, "invalid", path, false, "BUNDLE_SIGNATURE_NOT_CHECKED_DATA_B64")),
        };
        self.say(m, path, IN_PROGRESS);
        let is_right = match is_xml {
            true => self.check_xml_signature(m, signed, path, &data)?,
            false => self.check_token(m, signed, path, &data)?,
        };
        Ok(is_right && ok)
    }

    /// A hint that is not in the catalog.
    fn say(&self, m: &mut Messages, path: &Rc<Path>, text: &str) {
        let at = crate::validator::report::Place::from(path);
        if !m.is_suppressed(&at.path, text, &[]) {
            m.record(crate::message::Severity::Information, "informational", at, Some(text), text.into());
        }
    }

    /// Compares the time in a signature with the stated one. Gives whether they agree, or whether the
    /// first is a time if there is nothing to compare it with.
    fn check_time(&self, m: &mut Messages, path: &Rc<Path>, time: &str, when: Option<&El>, mismatch: &str) -> bool {
        let Some(at) = instant(time) else {
            return rule!(m, "invalid", path, false, "BUNDLE_SIGNATURE_SIG_TIME_INVALID", time);
        };
        let Some(when) = when else { return true };
        let stated = when.primitive_value();
        let Some(other) = stated.as_deref().and_then(instant) else {
            return rule!(m, "invalid", path, false, "BUNDLE_SIGNATURE_WHEN_INVALID", stated);
        };
        // The two are written at nearly the same moment.
        let agree = (at - other).abs() <= 2_000_000_000;
        rule!(m, "business-rule", path, agree, mismatch, time, stated)
    }

    /// Works out the canonical form that was signed, and whether that is XML.
    fn canonicalization(
        &self,
        m: &mut Messages,
        signed: &Signed,
        path: &Rc<Path>,
        stated: Option<String>,
        ok: &mut bool,
    ) -> (String, bool) {
        let mut is_xml = false;
        let mut target = None;
        if let Some(format) = signed.signature.child("targetFormat") {
            if let Some(text) = format.primitive_value() {
                let mime = MimeType::read(&text);
                is_xml = mime.base.contains("xml");
                target = mime.canonicalization;
            } else {
                // JAVA-BUG(null-pointer-as-message): an element with only an id or extensions. Right would be to take it for none.
                let fault = "Cannot invoke \"String.length()\" because \"s\" is null";
                *ok &= rule!(m, "invalid", path, false, "BUNDLE_SIGNATURE_CANON_ERROR", "null", fault);
            }
        }
        match (stated, target) {
            (None, Some(target)) => (target, is_xml),
            (None, None) => {
                let is_document = signed.bundle.text("type").as_deref() == Some("document");
                let form = if is_xml { "xml" } else { "json" };
                let part = if is_document { "#document" } else { "" };
                let form = format!("http://hl7.org/fhir/canonicalization/{form}{part}");
                hint!(m, "informational", path, false, "BUNDLE_SIGNATURE_PAYLOAD_CANON_DEFAULT", &form);
                (form, is_xml)
            }
            (Some(stated), target) => {
                if let Some(target) = target {
                    let id = "BUNDLE_SIGNATURE_CANON_DIFF";
                    warning!(m, "not-found", path, stated == target, id, &stated, &target);
                }
                let is_xml = !stated.contains("json");
                (stated, is_xml)
            }
        }
    }

    /// Finds what the content was signed for, in the signature or in the resource. Says whether the
    /// two agree, which is not so if only the resource says it.
    fn purpose(&self, signed: &Signed, stated: Option<String>, name: Option<String>) -> Result<Purpose> {
        let mut purpose = Purpose { code: stated, name, is_confirmed: false };
        for t in signed.signature.children_named("type") {
            let (system, code) = (t.text("system"), t.text("code"));
            let null = || "null".to_string();
            let code_text = code.clone().ok_or_else(|| {
                Failure::Exception(crate::signatures::null_call("String.length()", "\"oid\""))
            })?;
            let own = match is_oid(&code_text) {
                true => format!("urn:oid:{code_text}"),
                false => format!("{}#{code_text}", system.clone().unwrap_or_else(null)),
            };
            let is_same = purpose.code.as_ref() == Some(&own);
            if purpose.code.is_some() && !is_same {
                continue;
            }
            purpose.is_confirmed = is_same;
            if !is_same || purpose.name.is_none() {
                let coding = Coding::new(system.as_deref(), None, code.as_deref());
                let answer = self.terminology.validate_coding(&self.settings.terminology, &coding, None)?;
                if answer.is_ok() {
                    purpose.name = answer.display().map(str::to_string);
                }
            }
            purpose.code = Some(own);
            break;
        }
        Ok(purpose)
    }

    fn report_purpose(&self, m: &mut Messages, path: &Rc<Path>, purpose: &Purpose, verified: bool) {
        let Some(code) = &purpose.code else { return };
        let id = match verified && purpose.is_confirmed {
            true => "BUNDLE_SIGNATURE_SIGNED_FOR_VERIFIED",
            false => "BUNDLE_SIGNATURE_SIGNED_FOR",
        };
        hint!(m, "informational", path, false, id, code, purpose.name.as_deref());
    }

    /// Compares the stated signer with the names in the certificate. Gives the signer's identifier
    /// and whether it is one of them.
    fn check_signer(
        &self,
        m: &mut Messages,
        signed: &Signed,
        path: &Rc<Path>,
        certificate: Option<&Certificate>,
    ) -> (Option<String>, bool) {
        let who = signed.signature.child("who");
        let Some(certificate) = certificate else {
            let id = match who {
                None => "BUNDLE_SIGNATURE_WHO_NO_INFO",
                Some(_) => "BUNDLE_SIGNATURE_WHO_NOT_IN_CERT",
            };
            hint!(m, "informational", path, false, id);
            return (None, false);
        };
        let Some(id) = who.and_then(|w| w.child("identifier")?.text("value")) else {
            let subject = certificate.subject.rfc2253();
            hint!(m, "informational", path, false, "BUNDLE_SIGNATURE_WHO_RECOMMENDED", subject);
            return (None, false);
        };
        let names = certificate.names();
        let matches = names.contains(&id);
        let list: Vec<String> = names.iter().map(|n| format!("'{n}'")).collect();
        hint!(m, "informational", path, matches, "BUNDLE_SIGNATURE_WHO_MISMATCH", &id, list.join(","));
        (Some(id), matches)
    }

    /// What a signature covers: the bundle, or everything that the Provenance targets.
    fn signed_content(&self, signed: &Signed, form: &str, is_xml: bool) -> std::result::Result<String, String> {
        let targets = signed.provenance.map(|p| p.children_named("target")).unwrap_or_default();
        let mut references = Vec::new();
        for (i, t) in targets.iter().enumerate() {
            let id = "BUNDLE_SIGNATURE_TARGET_NO_REFERENCE";
            references.push(t.text("reference").ok_or_else(|| msg!(id, i + 1))?);
        }
        let (true, Some(provenance)) = (references.len() > 1, signed.provenance) else {
            return self.signed_bundle(signed, form, is_xml);
        };
        if is_xml {
            return Err(msg!("BUNDLE_SIGNATURE_MULTIPLE_TARGETS_XML"));
        }
        let mut parts = Vec::new();
        for reference in references {
            parts.push(match reference.as_str() {
                "#/" => self.signed_bundle(signed, form, false)?,
                "#" => {
                    let omit: Vec<Id> = provenance.children_named("signature").iter().map(|s| s.id).collect();
                    let filter = Filter { elements: &omit, ..Filter::default() };
                    to_json(&self.context, &provenance.tree, provenance.id, filter)?
                }
                _ => {
                    let is_target = |e: &El| e.text("fullUrl").as_ref() == Some(&reference) && e.has_child("resource");
                    let entries: Vec<El> = signed.bundle.children_named("entry").into_iter().filter(is_target).collect();
                    let resource = entries.last().and_then(|e| e.child("resource"));
                    let resource = resource.ok_or_else(|| msg!("BUNDLE_SIGNATURE_TARGET_NOT_FOUND", &reference))?;
                    if entries.len() > 1 {
                        return Err(msg!("BUNDLE_SIGNATURE_TARGET_AMBIGUOUS", reference, entries.len()));
                    }
                    to_json(&self.context, &resource.tree, resource.id, Filter::default())?
                }
            });
        }
        Ok(format!("[{}]", parts.join(",")))
    }

    fn signed_bundle(&self, signed: &Signed, form: &str, is_xml: bool) -> std::result::Result<String, String> {
        let root = &signed.bundle.path;
        let names: &[&str] = if form.ends_with("#document") { &["id", "meta", "signature"] } else { &["signature"] };
        let paths: Vec<String> = names.iter().map(|n| format!("{root}.{n}")).collect();
        let filter = Filter { paths: &paths, elements: signed.excluded };
        let write = if is_xml { to_xml } else { to_json };
        write(&self.context, &signed.bundle.tree, signed.bundle.id, filter)
    }

    /// Stops if something is not implemented, and gives Java's exceptions as they are.
    fn exception<T>(&self, result: std::result::Result<T, String>) -> Result<std::result::Result<T, String>> {
        match result {
            Err(e) if e.starts_with("Not implemented") => Err(self.missing(e)),
            other => Ok(other),
        }
    }
}

struct Purpose {
    code: Option<String>,
    name: Option<String>,
    is_confirmed: bool,
}

/// The header of a token, or a JSON object in its place.
fn header_of(data: &str) -> Option<Node> {
    let text = decode_text(data);
    let parts: Vec<&str> = crate::budget::collect(text.split('.'));
    let text = if parts.len() == 3 { decode_text(parts[0]) } else { text };
    json::parse_object_as_content(&text).ok()
}

fn is_oid(code: &str) -> bool {
    let arcs: Vec<&str> = crate::budget::collect(code.trim_end_matches('.').split('.'));
    let is_arc = |a: &&str| !a.is_empty() && a.bytes().all(|b| b.is_ascii_digit()) && (*a == "0" || !a.starts_with('0'));
    code.starts_with(['0', '1', '2']) && code.as_bytes().get(1) == Some(&b'.') && arcs.len() >= 2 && arcs.iter().all(is_arc)
}

struct MimeType {
    base: String,
    canonicalization: Option<String>,
}

impl MimeType {
    /// Splits a type at semicolons that are not in quotes.
    fn read(text: &str) -> MimeType {
        let mut parts = vec![String::new()];
        let mut quoted = false;
        let mut chars = text.chars().peekable();
        while let Some(c) = chars.next() {
            if c == ';' && !quoted {
                parts.push(String::new());
                continue;
            }
            let last = parts.len() - 1;
            parts[last].push(c);
            if quoted && c == '\\' {
                parts[last].extend(chars.next());
            } else if c == '"' {
                quoted = !quoted;
            }
        }
        let trim = |s: &str| s.trim_matches(|c| c <= ' ').to_string();
        let base = match trim(&parts[0]) {
            b if matches!(b.as_str(), "xml" | "json" | "ttl") => format!("application/fhir+{b}"),
            b => b,
        };
        let named = parts[1..].iter().rev().find_map(|p| {
            let (name, value) = p.split_once('=')?;
            (trim(name) == "canonicalization").then(|| trim(value))
        });
        MimeType { base, canonicalization: named.map(|v| unquote(&v)) }
    }
}

fn unquote(value: &str) -> String {
    let Some(inner) = value.strip_prefix('"').and_then(|v| v.strip_suffix('"')) else { return value.into() };
    let mut out = String::new();
    let mut chars = inner.chars().peekable();
    while let Some(c) = chars.next() {
        out.push(if c == '\\' { chars.next().unwrap_or(c) } else { c });
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recognises_signed_tokens_by_their_header() {
        assert!(header_of("eyJhIjoxfQ==").is_some());
        assert!(header_of("aGk=").is_none() && header_of("a*b").is_none());
        assert!(may_be_base64("aGk=\n") && may_be_base64("a-_") && !may_be_base64("a.b"));
    }

    #[test]
    fn reads_instants() {
        assert_eq!(instant("1970-01-01T00:00:01Z"), Some(1_000_000_000));
        assert_eq!(instant("2020-10-23T04:54:56.048+00:00"), Some(1_603_428_896_048_000_000));
        assert_eq!(instant("2000-03-01T01:00+01:00"), Some(951_868_800_000_000_000));
        for bad in ["2020-10-23", "2020-02-30T00:00:00Z", "2020-10-23T04:54:56", "2020-10-23T04:54:56+0100", "x"] {
            assert_eq!(instant(bad), None, "{bad}");
        }
    }

    #[test]
    fn reads_mime_types() {
        let m = MimeType::read("application/fhir+xml; canonicalization=\"http://a;b\\\"\"; x=1");
        assert_eq!((m.base.as_str(), m.canonicalization.as_deref()), ("application/fhir+xml", Some("http://a;b\"")));
        assert_eq!(MimeType::read("json").base, "application/fhir+json");
        assert!(is_oid("1.2.840") && !is_oid("1.02") && !is_oid("3.1") && !is_oid("1"));
    }
}
