//! XML digital signatures, with a signing time and a purpose as XAdES has them.

use super::Signed;
use crate::fhirpath::text::encode_base64;
use crate::signatures::canonical::{canonical_xml, canonicalize};
use crate::signatures::certificate::Certificate;
use crate::signatures::jwk::Key;
use crate::signatures::null_call;
use crate::validator::path::Path;
use crate::validator::report::Messages;
use crate::validator::text::decode_loosely;
use crate::validator::{Result, Validator};
use crate::xml::{self, Document, Element, Id, Kind};
use crate::{hint, rule, warning};
use sha2::{Digest, Sha256};
use std::rc::Rc;

const MORE: &str = "http://www.w3.org/2001/04/xmldsig-more#";

/// A signature element.
struct Dsig(Document);

fn is_named(e: &Element, name: &str) -> bool {
    e.name == name || e.name.split_once(':').is_some_and(|(_, local)| local == name)
}

impl Dsig {
    /// Follows names from the signature element.
    fn find(&self, names: &[&str]) -> Option<Id> {
        names.iter().try_fold(self.0.root(), |id, name| self.child(id, name))
    }

    fn child(&self, id: Id, name: &str) -> Option<Id> {
        self.0.child_elements(id).find(|(_, e)| is_named(e, name)).map(|(id, _)| id)
    }

    /// The text of an element and everything in it.
    fn text(&self, id: Id) -> String {
        let children = self.0[id].children.iter();
        children.map(|c| match &self.0[*c].kind {
            Kind::Text(t) => t.clone(),
            Kind::Element(_) => self.text(*c),
            _ => String::new(),
        }).collect()
    }

    fn text_at(&self, names: &[&str]) -> Option<String> {
        self.find(names).map(|id| self.text(id))
    }

    /// An attribute, which is empty if it is not there.
    fn attribute(&self, id: Id, name: &str) -> String {
        self.0.element(id).and_then(|e| e.attr(name)).unwrap_or_default().to_string()
    }

    fn algorithm_at(&self, names: &[&str]) -> Option<String> {
        self.find(names).map(|id| self.attribute(id, "Algorithm"))
    }

    fn signing_time(&self) -> Option<String> {
        let xades = ["Object", "QualifyingProperties", "SignedProperties", "SignedSignatureProperties", "SigningTime"];
        let plain = ["Object", "SignatureProperties", "SignatureProperty", "SigningTime"];
        self.text_at(&xades).or_else(|| self.text_at(&plain))
    }

    fn commitment(&self, name: &str) -> Option<String> {
        self.text_at(&[
            "Object", "QualifyingProperties", "SignedProperties", "SignedDataObjectProperties",
            "CommitmentTypeIndication", "CommitmentTypeId", name,
        ])
    }

    fn references(&self) -> Vec<Id> {
        let info = self.find(&["SignedInfo"]).into_iter();
        let children = info.flat_map(|id| self.0.child_elements(id));
        children.filter(|(_, e)| e.local() == "Reference" || e.name == "Reference").map(|(id, _)| id).collect()
    }
}

fn digest(data: &str) -> String {
    encode_base64(&Sha256::digest(data), false)
}

impl Validator {
    pub(super) fn check_xml_signature(
        &self,
        m: &mut Messages,
        signed: &Signed,
        path: &Rc<Path>,
        source: &str,
    ) -> Result<bool> {
        let dsig = match xml::parse_as(source.as_bytes(), xml::Reading::Whole) {
            Ok(document) => Dsig(document),
            Err(e) => return Ok(rule!(m, "invalid", path, false, "BUNDLE_SIGNATURE_DIGSIG_INVALID", e.text)),
        };
        let mut ok = true;
        let when = signed.signature.child("when");
        let time = dsig.signing_time();
        let has_time = time.as_deref().and_then(super::instant).is_some();
        if time.is_none() {
            warning!(m, "not-found", path, false, "BUNDLE_SIGNATURE_DIGSIG_NO_SIG_TIME");
        }
        // Java reports a time it cannot read before it looks for the stated one.
        if let Some(time) = time.as_ref().filter(|_| !has_time) {
            ok &= self.check_time(m, path, time, None, "");
        }
        if when.is_none() {
            rule!(m, "not-found", path, false, "BUNDLE_SIGNATURE_NO_WHEN");
        } else if let Some(time) = time.as_ref().filter(|_| has_time) {
            ok &= self.check_time(m, path, time, when.as_ref(), "BUNDLE_SIGNATURE_DIGSIG_WHEN_MISMATCH");
        }
        let stated = dsig.algorithm_at(&["SignedInfo", "Reference", "Transforms", "Transform"]);
        let (form, is_xml) = self.canonicalization(m, signed, path, stated, &mut ok);
        let purpose = self.purpose(signed, dsig.commitment("Identifier"), dsig.commitment("Description"))?;
        let mut certificate = None;
        let mut key = None;
        match dsig.text_at(&["KeyInfo", "X509Data", "X509Certificate"]) {
            None => {
                warning!(m, "not-found", path, false, "BUNDLE_SIGNATURE_DIGSIG_NO_CERT");
            }
            Some(text) => match Certificate::read(&decode_loosely(&text)) {
                Ok(c) => {
                    match &c.key {
                        Ok(k) => key = Some(k.clone()),
                        Err(e) => ok = rule!(m, "invalid", path, false, "BUNDLE_SIGNATURE_DIGSIG_X509_ERROR", e),
                    }
                    certificate = Some(c);
                }
                Err(e) => ok = rule!(m, "invalid", path, false, "BUNDLE_SIGNATURE_DIGSIG_X509_ERROR", e),
            },
        }
        let (signer, is_signer) = self.check_signer(m, signed, path, certificate.as_ref());
        let references = dsig.references();
        ok &= self.check_references(m, path, &dsig, &references);
        // The second is for the properties of the signature.
        let xades = if references.len() == 2 { references.get(1).copied() } else { None };
        let content_reference = references.first().copied().filter(|_| references.len() <= 2);
        let (Some(key), Some(certificate)) = (key, certificate) else { return Ok(ok) };
        let content = match self.exception(self.signed_content(signed, &form, is_xml))? {
            Ok(content) => content,
            Err(e) => return Ok(rule!(m, "exception", path, false, "BUNDLE_SIGNATURE_PAYLOAD_ERROR", e)),
        };
        let value = dsig.text_at(&["SignatureValue"]);
        ok &= rule!(m, "not-found", path, value.is_some(), "BUNDLE_SIGNATURE_DIGSIG_NO_SV");
        let info = Info { dsig: &dsig, form: &form, content: &content, content_reference, xades };
        let verified = match self.exception(self.verify_info(m, path, &info, &key, value.as_deref()))? {
            Ok(verified) => verified,
            Err(e) => {
                rule!(m, "invalid", path, false, "BUNDLE_SIGNATURE_DIGSIG_SIG_ERROR", e);
                false
            }
        };
        if verified {
            hint!(m, "informational", path, false, "BUNDLE_SIGNATURE_SIG_OK");
        } else {
            ok = false;
            rule!(m, "value", path, false, "BUNDLE_SIGNATURE_SIG_FAIL_CERT");
            if let Some(text) = dsig.text_at(&["SignedBytes"]) {
                explain(m, path, &content, &decode_loosely(&text));
            }
        }
        let (id, name) = match signer {
            None => ("BUNDLE_SIGNATURE_SIGNED_BY", certificate.subject.rfc2253()),
            Some(name) if is_signer => ("BUNDLE_SIGNATURE_SIGNED_BY_VERIFIED", name),
            Some(name) => ("BUNDLE_SIGNATURE_SIGNED_BY", name),
        };
        hint!(m, "informational", path, false, id, name);
        if when.is_some() || (has_time && xades.is_some()) {
            let Some(when) = &when else {
                let e = null_call("org.hl7.fhir.services.elementmodel.Element.primitiveValue()", "\"when\"");
                return Ok(rule!(m, "exception", path, false, "BUNDLE_SIGNATURE_SIG_ERROR", e));
            };
            // JAVA-BUG(time-of-a-wrong-signature): this is said whether the signature is right or not. Right would be
            // the message that the time is not verified if it is wrong.
            let when = when.primitive_value();
            hint!(m, "informational", path, false, "BUNDLE_SIGNATURE_SIGNED_AT_VERIFIED", when);
        } else if let Some(time) = &time {
            hint!(m, "informational", path, false, "BUNDLE_SIGNATURE_SIGNED_AT", time);
        }
        self.report_purpose(m, path, &purpose, verified);
        Ok(ok)
    }

    fn check_references(&self, m: &mut Messages, path: &Rc<Path>, dsig: &Dsig, references: &[Id]) -> bool {
        match references {
            [] => rule!(m, "not-supported", path, false, "BUNDLE_SIGNATURE_DIGSIG_NO_REFERENCES"),
            [_, _, _, ..] => {
                let id = "BUNDLE_SIGNATURE_DIGSIG_REFERENCES_TOO_MANY";
                rule!(m, "not-supported", path, false, id, references.len())
            }
            [first, rest @ ..] => {
                let uri = dsig.attribute(*first, "URI");
                let id = "BUNDLE_SIGNATURE_DIGSIG_REFERENCE_NOT_UNDERSTOOD";
                let mut ok = rule!(m, "not-supported", path, uri == "#", id, &uri);
                for second in rest {
                    let kind = dsig.attribute(*second, "Type");
                    let is_known = kind == "http://uri.etsi.org/01903#SignedProperties";
                    let id = "BUNDLE_SIGNATURE_DIGSIG_REFERENCE_TYPE_NOT_UNDERSTOOD";
                    ok &= rule!(m, "not-supported", path, is_known, id, &kind);
                }
                ok
            }
        }
    }

    /// Checks the signature over the information about what was signed. Java does not use that
    /// information as it is in the signature, but writes what it expects there.
    fn verify_info(
        &self,
        m: &mut Messages,
        path: &Rc<Path>,
        info: &Info,
        key: &Key,
        value: Option<&str>,
    ) -> std::result::Result<bool, String> {
        let dsig = info.dsig;
        let stated = |reference: Option<Id>| Some(dsig.text(dsig.child(reference?, "DigestValue")?));
        let own = digest(info.content);
        let expected = stated(info.content_reference);
        let is_same = expected.as_ref() == Some(&own);
        rule!(m, "value", path, is_same, "BUNDLE_SIGNATURE_SIG_DIGEST_MISMATCH", &own, expected);
        let mut properties = None;
        if info.xades.is_some() {
            let id = dsig.find(&["Object", "QualifyingProperties", "SignedProperties"]).ok_or_else(|| {
                null_call("org.w3c.dom.Element.getNamespaceURI()", "\"x\"")
            })?;
            let own = digest(&canonicalize(&dsig.0, id, true)?);
            let expected = stated(info.xades);
            let is_same = expected.as_ref() == Some(&own);
            rule!(m, "value", path, is_same, "BUNDLE_SIGNATURE_SIG_DIGEST_MISMATCH_XADES", &own, expected);
            properties = Some(own);
        }
        let signed = signed_info(key, info.form, &digest(&canonical_xml(info.content)?), properties.as_deref())?;
        let algorithm = dsig.algorithm_at(&["SignedInfo", "SignatureMethod"])
            .ok_or_else(|| null_call("String.hashCode()", "\"<local17>\""))?;
        let hash = match algorithm.as_str() {
            "http://www.w3.org/2000/09/xmldsig#rsa-sha1" => "1",
            a if a.strip_prefix(MORE) == Some("rsa-sha256") => "256",
            a if a.strip_prefix(MORE) == Some("rsa-sha512") => "512",
            _ => {
                rule!(m, "value", path, false, "BUNDLE_SIGNATURE_SIG_FAIL_CERT");
                return Ok(false);
            }
        };
        let Key::Rsa { modulus, .. } = key else {
            let kind = match key {
                Key::Ec { .. } => "sun.security.ec.ECPublicKeyImpl",
                _ => "sun.security.ec.ed.EdDSAPublicKeyImpl",
            };
            return Err(format!("No installed provider supports this key: {kind}"));
        };
        key.check_length(hash)?;
        let value = value.ok_or("Cannot read the array length because \"sigBytes\" is null")?;
        let value = decode_loosely(value);
        if value.len() != modulus.len() {
            return Err(format!("Bad signature length: got {} but was expecting {}", value.len(), modulus.len()));
        }
        key.verify_rsa(hash, signed.as_bytes(), &value)
    }
}

struct Info<'a> {
    dsig: &'a Dsig,
    form: &'a str,
    content: &'a str,
    content_reference: Option<Id>,
    xades: Option<Id>,
}

/// What Java expects that was signed, in canonical form.
fn signed_info(key: &Key, form: &str, content: &str, properties: Option<&str>) -> std::result::Result<String, String> {
    let method = if matches!(key, Key::Rsa { .. }) { "rsa-sha256" } else { "ecdsa-sha256" };
    let mut info = format!(
        // Java's text: DigitalSignatureSupport, in several parts.
        "  <SignedInfo xmlns=\"http://www.w3.org/2000/09/xmldsig#\">\n\
        \x20   <CanonicalizationMethod Algorithm=\"http://www.w3.org/TR/2001/REC-xml-c14n-20010315\"/>\n\
        \x20   <SignatureMethod Algorithm=\"{MORE}{method}\"/>\n\
        \x20   <Reference URI=\"#\">\n\
        \x20     <Transforms>\n\
        \x20       <Transform Algorithm=\"{form}\"/>\n\
        \x20     </Transforms>\n\
        \x20     <DigestMethod Algorithm=\"http://www.w3.org/2001/04/xmlenc#sha256\"/>\n\
        \x20     <DigestValue>{content}</DigestValue>\n\
        \x20   </Reference>\n"
    );
    if let Some(properties) = properties {
        info += &format!(
            // Java's text: DigitalSignatureSupport, in several parts.
            "    <Reference Type=\"http://uri.etsi.org/01903#SignedProperties\" URI=\"#SignedProperties\">\n\
            \x20     <DigestMethod Algorithm=\"http://www.w3.org/2001/04/xmlenc#sha256\"/>\n\
            \x20     <DigestValue>{properties}</DigestValue>\n\
            \x20   </Reference>\n"
        );
    }
    canonical_xml(&(info + "  </SignedInfo>\n"))
}

/// Says how the content differs from what was signed, if the signature has that.
fn explain(m: &mut Messages, path: &Rc<Path>, content: &str, was_signed: &[u8]) {
    if was_signed == content.as_bytes() {
        hint!(m, "value", path, false, "BUNDLE_SIGNATURE_DIGSIG_SIGNED_SAME");
        return;
    }
    let id = "BUNDLE_SIGNATURE_DIGSIG_SIGNED_MISMATCH";
    rule!(m, "value", path, false, id, content.len(), was_signed.len());
    let id = "BUNDLE_SIGNATURE_DIGSIG_SIGNED_INVALID_XML";
    let mut read = |source: &[u8]| match xml::parse_as(source, xml::Reading::Plain) {
        Ok(_) => true,
        Err(xml::Error { text, .. }) => {
            rule!(m, "invalid", path, false, id, text);
            false
        }
    };
    let (signed, now) = (read(was_signed), read(content.as_bytes()));
    // JAVA-BUG(signed-bytes-in-xml): both are read without namespaces, and then have no local names to compare. Right would be
    // to say where they differ.
    let document = "org.w3c.dom.Document.getDocumentElement()";
    let e = match (now, signed) {
        (false, _) => null_call(document, "\"toSignX\""),
        (_, false) => null_call(document, "\"signedX\""),
        _ => null_call("String.equals(Object)", "the return value of \"org.w3c.dom.Element.getLocalName()\""),
    };
    rule!(m, "exception", path, false, id, e);
}
