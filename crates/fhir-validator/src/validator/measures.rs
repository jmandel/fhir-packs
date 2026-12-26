//! Checking identifiers, quantities and attachments.

use super::node::El;
use super::path::Path;
use super::report::Messages;
use super::settings::Advice;
use super::text::{self, is_absolute};
use super::{Definition, Result, Structure, Validator};
use crate::fhirpath::decimal::BigDecimal;
use crate::fhirpath::text::ParseNumber;
use crate::fhirpath::text::encode_base64;
use crate::fhirpath::ucum;
use crate::json::Node;
use crate::message::Severity;
use crate::tree::Choice;
use crate::{check_as, hint, msg, rule, warning};
use std::cmp::Ordering;
use std::rc::Rc;

const UCUM: &str = "http://unitsofmeasure.org";
const MAX_SIZE: &[&str] = &["http://hl7.org/fhir/StructureDefinition/maxSize"];

/// The largest size of an attachment or of base64 content, in bytes. It is a decimal, but Java ends at one like `10.0`
/// (`limit-without-a-value` in docs/adjudications.json).
pub(super) fn largest_size(definition: &Definition) -> Option<i64> {
    let text = definition.extension_text(MAX_SIZE)?;
    text.parse_number().ok().or_else(|| text.parse::<f64>().ok().filter(|n| n.is_finite()).map(|n| n.floor() as i64))
}

/// The message ids for one end of the range that a quantity has to be in.
struct Bound {
    is_max: bool,
}

impl Bound {
    /// Names of messages differ only in `MIN` or `MAX`.
    fn id(&self, name: &str) -> String {
        let end = if self.is_max { "MAX" } else { "MIN" };
        format!("TYPE_SPECIFIC_CHECKS_DT_QTY_{end}_{name}")
    }

    fn holds(&self, order: Option<Ordering>) -> bool {
        order.is_some_and(|o| if self.is_max { o.is_le() } else { o.is_ge() })
    }
}

/// Why a file cannot be read, as Java says it.
fn file_error(path: &str, error: &std::io::Error) -> String {
    let mut name = path.to_string();
    while name.contains("//") {
        name = name.replace("//", "/");
    }
    let text = error.to_string();
    // No text: what the system says.
    format!("{name} ({})", text.split(" (os error").next().unwrap_or(&text))
}

impl Validator {
    pub(super) fn check_identifier(&self, m: &mut Messages, path: &str, el: &El) -> bool {
        let at = || (el, path);
        let system = el.text("system");
        // JAVA-BUG(scheme-of-a-system): right would be to accept every scheme.
        let schemes = ["http:", "https:", "urn:", "ldap:"];
        let valid = system.as_deref().is_none_or(|s| schemes.iter().any(|p| s.starts_with(p)));
        let mut ok = rule!(m, "code-invalid", at(), valid, "Type_Specific_Checks_DT_Identifier_System");
        let value = el.text("value");
        match (system.as_deref(), &value) {
            (Some("urn:ietf:rfc:3986"), Some(v)) => {
                let id = "TYPE_SPECIFIC_CHECKS_DT_IDENTIFIER_IETF_SYSTEM_VALUE";
                ok &= rule!(m, "code-invalid", at(), is_absolute(v), id, v);
            }
            (Some("https://tools.ietf.org/html/rfc4122"), Some(v)) => {
                if v.starts_with("urn:uuid:") {
                    let id = "TYPE_SPECIFIC_CHECKS_DT_IDENTIFIER_IETF_SYSTEM_WRONG_3";
                    warning!(m, "code-invalid", at(), false, id, v);
                } else if text::is_uuid(v) {
                    let id = "TYPE_SPECIFIC_CHECKS_DT_IDENTIFIER_IETF_SYSTEM_WRONG_2";
                    warning!(m, "code-invalid", at(), false, id, v);
                } else {
                    let id = "TYPE_SPECIFIC_CHECKS_DT_IDENTIFIER_IETF_SYSTEM_WRONG_1";
                    ok &= rule!(m, "code-invalid", at(), false, id, v);
                }
            }
            _ => {}
        }
        ok
    }

    pub(super) fn check_quantity(
        &self,
        m: &mut Messages,
        path: &str,
        el: &El,
        profile: &Structure,
        definition: &Definition,
        stack: &Rc<Path>,
    ) -> Result<bool> {
        let part = |name: &str| el.child(name).and_then(|c| c.value.clone());
        let (value, unit, system, code) = (part("value"), part("unit"), part("system"), part("code"));
        let mut ok = true;
        if let Some(v) = value.as_deref().filter(|v| !v.is_empty()) {
            ok &= super::values::check_decimal_places(m, (el, path).into(), v, definition);
        }
        if system.is_some() || code.is_some() {
            let c = super::coded::Coded { code: code.as_deref(), system: system.as_deref(), version: None, display: unit.as_deref() };
            ok &= self.check_coded_element(m, path, el, profile, definition, false, false, stack, &c)?;
        }
        if let (Some(code), Some(UCUM)) = (&code, system.as_deref()) {
            ok &= self.check_annotation(m, path, el, code, unit.as_deref());
        }
        for (limit, bound) in [
            (definition.min_value(), Bound { is_max: false }),
            (definition.max_value(), Bound { is_max: true }),
        ] {
            if let Some(limit) = limit {
                ok &= check_limit(m, path, el, &limit, &bound, value.as_deref(), system.as_deref(), code.as_deref());
            }
        }
        Ok(ok)
    }

    /// Advises against annotations such as `{tablets}` in UCUM codes.
    fn check_annotation(&self, m: &mut Messages, path: &str, el: &El, code: &str, unit: Option<&str>) -> bool {
        let (Some(b), Some(e)) = (code.find('{'), code.find('}')) else { return true };
        if b >= e {
            return true;
        }
        let severity = match self.settings.best_practice {
            Advice::Ignore => return true,
            Advice::Hint => Severity::Information,
            Advice::Warning => Severity::Warning,
            Advice::Error => Severity::Error,
        };
        let (annotation, words) = (&code[b..=e], &code[b + 1..e]);
        let at = (el, path);
        match unit {
            None => {
                let id = "TYPE_SPECIFIC_CHECKS_DT_QTY_UCUM_ANNOTATIONS_NO_UNIT";
                check_as!(severity, m, "business-rule", at, false, id, annotation);
            }
            Some(u) => {
                let id = match u.to_lowercase().contains(&words.to_lowercase()) {
                    true => "TYPE_SPECIFIC_CHECKS_DT_QTY_UCUM_ANNOTATIONS",
                    false => "TYPE_SPECIFIC_CHECKS_DT_QTY_UCUM_ANNOTATIONS_NOT_IN_UNIT",
                };
                check_as!(severity, m, "business-rule", at, false, id, annotation, u);
            }
        }
        severity != Severity::Error
    }

    pub(super) fn check_attachment(
        &self,
        m: &mut Messages,
        path: &str,
        el: &El,
        definition: &Definition,
        stack: &Rc<Path>,
    ) -> Result<bool> {
        let at = || (el, path);
        let mut ok = true;
        let mut size = None;
        if el.has_child("size") {
            let s = el.text("size");
            let number = s.as_ref().filter(|s| text::is_long(s)).and_then(|s| s.parse_number::<i64>().ok());
            let id = "TYPE_SPECIFIC_CHECKS_DT_ATT_SIZE_INVALID";
            ok &= rule!(m, "structure", at(), number.is_some_and(|n| n >= 0), id, &s);
            size = number;
        }
        let mut hash = None;
        let stated_hash = el.text("hash");
        if el.has_child("hash") {
            let nothing = || "Cannot invoke \"String.length()\" because \"value\" is null".to_string();
            match stated_hash.as_ref().ok_or_else(nothing).and_then(|h| text::decode_base64(h)) {
                Ok(bytes) => hash = Some(bytes),
                Err(e) => {
                    let id = "TYPE_SPECIFIC_CHECKS_DT_ATT_B64_DECODE_FAIL";
                    ok = rule!(m, "structure", stack, false, id, "hash", e);
                }
            }
        }
        let limit = largest_size(definition).filter(|n| *n >= 0);
        let needed = size.is_some_and(|s| s >= 0) || limit.is_some() || hash.is_some();
        let content = self.attachment(el, needed)?;
        if let Content::Failed(e) = &content {
            warning!(m, "structure", stack, false, "TYPE_SPECIFIC_CHECKS_DT_ATT_FETCH_ERROR", e);
        }
        if let Content::NotALink(u) = &content {
            hint!(m, "informational", stack, false, "TYPE_SPECIFIC_CHECKS_DT_ATT_URL_NOT_A_LINK", u);
        }
        if let Content::Undecodable(e) = &content {
            ok = rule!(m, "structure", stack, false, "TYPE_SPECIFIC_CHECKS_DT_ATT_B64_DECODE_FAIL", "data", e);
        }
        let described = ["data", "url", "contentType", "language"].iter().any(|n| el.has_child(n));
        warning!(m, "structure", at(), described, "TYPE_SPECIFIC_CHECKS_DT_ATT_NO_CONTENT");
        let Content::Read(bytes) = &content else { return Ok(ok) };
        let length = bytes.len() as i64;
        if let Some(limit) = limit {
            let id = "TYPE_SPECIFIC_CHECKS_DT_ATT_TOO_LONG";
            ok &= rule!(m, "structure", at(), length <= limit, id, length, limit);
        }
        if let Some(s) = size.filter(|s| *s > -1) {
            ok &= rule!(m, "structure", at(), length == s, "TYPE_SPECIFIC_CHECKS_DT_ATT_SIZE_CORRECT", s, length);
        }
        if let Some(h) = hash {
            let actual = super::sha1::digest(bytes);
            let id = "TYPE_SPECIFIC_CHECKS_DT_ATT_HASH_MISMATCH";
            let shown = encode_base64(&actual, false);
            ok &= rule!(m, "structure", stack, h == actual, id, stated_hash, shown);
        }
        Ok(ok)
    }

    /// Reads the content of an attachment, if it is there or can be fetched.
    fn attachment(&self, el: &El, needed: bool) -> Result<Content> {
        if el.has_child("data") {
            let Some(data) = el.text("data") else { return Ok(Content::Unknown) };
            if !text::is_base64(&data) {
                return Ok(Content::Unknown);
            }
            return Ok(match text::decode_base64(&data) {
                Ok(bytes) => Content::Read(bytes),
                Err(e) => Content::Undecodable(e),
            });
        }
        if !needed || !el.has_child("url") {
            return Ok(Content::Unknown);
        }
        let Some(url) = el.text("url") else {
            let e = "Cannot invoke \"String.startsWith(String)\" because \"url\" is null";
            return Ok(Content::Failed(msg!("TYPE_SPECIFIC_CHECKS_DT_ATT_URL_ERROR", None::<&str>, e)));
        };
        let failed = |e: String| Content::Failed(msg!("TYPE_SPECIFIC_CHECKS_DT_ATT_URL_ERROR", &url, e));
        if url.starts_with("http://") || url.starts_with("https://") {
            let Some(fetcher) = &self.fetcher else {
                return Ok(Content::Failed(msg!("TYPE_SPECIFIC_CHECKS_DT_ATT_NO_FETCHER", &url)));
            };
            return Ok(match self.caught(fetcher.fetch_raw(&url)) {
                Ok(bytes) => Content::Read(bytes),
                Err(e) => failed(e),
            });
        }
        if let Some(file) = url.strip_prefix("file:") {
            return Ok(self.files.read(file).map_or_else(|e| failed(file_error(file, &e)), Content::Read));
        }
        let names = url.split_once(':').is_none_or(|(s, _)| {
            matches!(s.to_lowercase().as_str(), "" | "urn" | "cid" | "mailto" | "tel")
        });
        Ok(match names {
            true => Content::NotALink(url),
            false => Content::Failed(msg!("TYPE_SPECIFIC_CHECKS_DT_ATT_UNKNOWN_URL_SCHEME", &url)),
        })
    }
}

enum Content {
    Read(Vec<u8>),
    /// There is none, or it was not needed.
    Unknown,
    Undecodable(String),
    Failed(String),
    /// The URL names the content but does not say where it is.
    NotALink(String),
}

/// Checks a quantity against `minValue` or `maxValue`, converting units if necessary.
#[allow(clippy::too_many_arguments)]
fn check_limit(
    m: &mut Messages,
    path: &str,
    el: &El,
    limit: &Choice,
    bound: &Bound,
    value: Option<&str>,
    system: Option<&str>,
    code: Option<&str>,
) -> bool {
    let at = || (el, path);
    let given = |v: Option<&str>| v.is_some_and(|v| !v.is_empty());
    let part = |name: &str| limit.value.and_then(|q| q.get(name)?.primitive_text());
    if !warning!(m, "invalid", at(), given(value), &bound.id("VALUE_NO_VALUE")) {
        return true;
    }
    let is_quantity = super::values::is_quantity(limit);
    if !rule!(m, "invalid", at(), is_quantity, "TYPE_SPECIFIC_CHECKS_DT_QTY_NO_QTY", limit.type_name) {
        return false;
    }
    let (wanted_system, wanted_code) = (part("system"), part("code"));
    let comparable = warning!(m, "invalid", at(), given(wanted_system), &bound.id("MIN_NO_SYSTEM"))
        && warning!(m, "invalid", at(), given(system), &bound.id("VALUE_NO_SYSTEM"))
        && warning!(m, "invalid", at(), system == wanted_system, &bound.id("SYSTEM_MISMATCH"), system, wanted_system)
        && warning!(m, "invalid", at(), given(wanted_code), &bound.id("MIN_NO_CODE"))
        && warning!(m, "invalid", at(), given(code), &bound.id("VALUE_NO_CODE"));
    if !comparable {
        return true;
    }
    let edge = part("value");
    // With an id or an extension in place of the number, Java goes on until it needs the number, and stops there.
    let has_more = |q: &Node| q.get("_value").and_then(Node::as_object).is_some_and(|more| !more.props.is_empty());
    let has_value = edge.is_some() || limit.value.is_some_and(has_more);
    if !rule!(m, "invalid", at(), has_value, &bound.id("MIN_NO_VALUE")) {
        return false;
    }
    // As `BigDecimal` writes it.
    let edge = edge.map(|e| BigDecimal::parse(e).map_or_else(|| e.to_string(), |n| n.to_string())).unwrap_or_default();
    let value = value.unwrap_or_default();
    if code == wanted_code {
        if edge.is_empty() {
            return rule!(m, "invalid", at(), false, &bound.id("MIN_NO_VALUE"));
        }
        let order = BigDecimal::parse(value).zip(BigDecimal::parse(&edge)).map(|(v, e)| v.compare(&e));
        return rule!(m, "invalid", at(), bound.holds(order), &bound.id("VALUE_WRONG"), value, edge);
    }
    let (from, to) = (code.unwrap_or_default(), wanted_code.unwrap_or_default());
    if system != Some(UCUM) {
        warning!(m, "invalid", at(), false, &bound.id("CODE_MISMATCH"), from, to);
        return true;
    }
    let converted = ucum::Decimal::parse(value).and_then(|v| ucum::convert(&v, from, to)).ok();
    if !rule!(m, "invalid", at(), converted.is_some(), &bound.id("MIN_NO_CONVERT"), value, from, to) {
        return false;
    }
    if edge.is_empty() {
        return rule!(m, "invalid", at(), false, &bound.id("MIN_NO_VALUE"));
    }
    // JAVA-BUG(exponent-with-a-plus-sign): the library for units does not know `1E+3`, and then nothing fits. Right would be `BigDecimal`.
    let order = converted.zip(ucum::Decimal::parse(&edge).ok()).map(|(v, e)| v.compare(&e));
    rule!(m, "invalid", at(), bound.holds(order), &bound.id("VALUE_WRONG_UCUM"), value, from, edge, to)
}
