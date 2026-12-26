//! X.509 certificates: what Java's `X509Certificate` tells about them, and the names it gives.
//!
//! The Java validator uses a certificate for its key and its names. It does not check who issued it,
//! when it is valid or whether it has been revoked.

use super::der::{self, Reader, Value};
use super::jwk::{Curve, Key, plain};
use crate::fhirpath::text::{self, hash_order};
use crate::online::url;
use std::fmt::Write;
use unicode_normalization::UnicodeNormalization;

type Result<T> = std::result::Result<T, String>;

const UTF8: u8 = 0x0c;
const PRINTABLE: u8 = 0x13;
const T61: u8 = 0x14;
const UNIVERSAL: u8 = 0x1c;
const BMP: u8 = 0x1e;

/// Part of a distinguished name.
#[derive(Debug, Clone)]
struct Part {
    oid: String,
    tag: u8,
    content: Vec<u8>,
    whole: Vec<u8>,
}

/// A distinguished name: sets of parts, in the order they have in the certificate.
#[derive(Debug, Clone, Default)]
pub struct Name(Vec<Vec<Part>>);

pub struct Certificate {
    /// The certificate as it was read.
    pub source: Vec<u8>,
    /// Two's complement, big endian.
    serial: Vec<u8>,
    pub subject: Name,
    pub issuer: Name,
    /// The key, or why Java cannot use it.
    pub key: Result<Key>,
    /// Alternative names of the subject, with their tags.
    alternatives: Vec<(u8, Vec<u8>)>,
    key_id: Option<Vec<u8>>,
}

fn attribute_name(oid: &str) -> Option<(&'static str, bool)> {
    // The flag says whether RFC 1779 has the name too.
    Some(match oid {
        "2.5.4.3" => ("CN", true),
        "2.5.4.6" => ("C", true),
        "2.5.4.7" => ("L", true),
        "2.5.4.8" => ("ST", true),
        "2.5.4.10" => ("O", true),
        "2.5.4.11" => ("OU", true),
        "2.5.4.9" => ("STREET", true),
        "0.9.2342.19200300.100.1.25" => ("DC", false),
        "0.9.2342.19200300.100.1.1" => ("UID", false),
        _ => return None,
    })
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().fold(String::new(), |mut all, b| {
        let _ = write!(all, "{b:02x}");
        all
    })
}

fn is_printable(c: char) -> bool {
    c.is_ascii_alphanumeric() || " '()+,-./:=?".contains(c)
}

impl Part {
    fn text(&self) -> String {
        let number = |bytes: &[u8]| bytes.iter().fold(0, |n, b| n << 8 | u32::from(*b));
        match self.tag {
            T61 | PRINTABLE | 0x16 => self.content.iter().map(|b| char::from(*b)).collect(),
            BMP => {
                let unit = |b: &[u8]| {
                    if b.len() == 2 { number(b) as u16 } else { 0xfffd }
                };
                String::from_utf16_lossy(&self.content.chunks(2).map(unit).collect::<Vec<_>>())
            }
            UNIVERSAL => {
                let chars = self.content.chunks(4).map(|b| char::from_u32(number(b)).filter(|_| b.len() == 4));
                chars.map(|c| c.unwrap_or(char::REPLACEMENT_CHARACTER)).collect()
            }
            _ => crate::utf8::decode(&self.content).into_owned(),
        }
    }

    fn is_string(&self) -> bool {
        // Printable, T61, IA5, general, BMP and UTF-8 strings.
        matches!(self.tag, PRINTABLE | T61 | 0x16 | 0x1b | BMP | UTF8)
    }

    fn rfc2253(&self) -> String {
        let name = match attribute_name(&self.oid) {
            Some((name, _)) if self.is_string() => name,
            found => {
                let name = found.map_or(self.oid.as_str(), |(name, _)| name);
                return format!("{name}=#{}", hex(&self.whole));
            }
        };
        let mut text = String::new();
        for c in self.text().chars() {
            match c {
                '\0' => text += "\\00",
                c if ",=+<>#;\"\\".contains(c) => text.extend(['\\', c]),
                c => text.push(c),
            }
        }
        // White space at the ends is escaped as well.
        let is_space = |c: char| c == ' ' || c == '\r';
        let lead = text.chars().take_while(|c| is_space(*c)).count();
        let trail = text.chars().rev().take_while(|c| is_space(*c)).count();
        let count = text.chars().count();
        let mut out = format!("{name}=");
        for (i, c) in text.chars().enumerate() {
            if i < lead || i >= count - trail {
                out.push('\\');
            }
            out.push(c);
        }
        out
    }

    fn rfc1779(&self) -> String {
        let name = match attribute_name(&self.oid) {
            Some((name, true)) => name.to_string(),
            _ => format!("OID.{}", self.oid),
        };
        if !self.is_string() && self.tag != UNIVERSAL {
            return format!("{name}=#{}", hex(&self.whole));
        }
        let value: Vec<char> = match self.tag {
            PRINTABLE | 0x16 | 0x1b => self.content.iter().map(|b| if b.is_ascii() { char::from(*b) } else { '\u{fffd}' }).collect(),
            _ => self.text().chars().collect(),
        };
        let is_quoted = value.len() > 1 && value[0] == '"' && value[value.len() - 1] == '"';
        let is_space = |c: char| c == ' ' || c == '\n';
        let mut out = String::new();
        let mut quote = false;
        let mut after_space = false;
        for (i, c) in value.iter().copied().enumerate() {
            if is_quoted && (i == 0 || i == value.len() - 1) {
                out.push(c);
                continue;
            }
            let is_special = ",+=\n<>#;\\\"".contains(c);
            quote |= is_special || (i == 0 && is_space(c)) || (is_space(c) && after_space);
            after_space = is_space(c);
            if c == '"' || c == '\\' {
                out.push('\\');
            }
            out.push(c);
        }
        quote |= out.ends_with(is_space);
        match quote && !is_quoted {
            true => format!("{name}=\"{out}\""),
            false => format!("{name}={out}"),
        }
    }

    fn canonical(&self) -> String {
        let name = attribute_name(&self.oid).map_or(self.oid.as_str(), |(name, _)| name);
        let mut out = format!("{name}=");
        if name == self.oid || !matches!(self.tag, PRINTABLE | UTF8) {
            out = format!("{out}#{}", hex(&self.whole));
        } else {
            let mut text = String::new();
            let mut after_space = false;
            for (i, c) in self.text().chars().enumerate() {
                let is_special = ",+<>;\"\\".contains(c) || (i == 0 && c == '#');
                if is_special {
                    text.push('\\');
                }
                let is_space = c.is_ascii_whitespace() && (is_printable(c) || is_special);
                if !(is_space && after_space) {
                    text.push(c);
                }
                after_space = is_space;
            }
            out += text.trim_matches(|c| c <= ' ');
        }
        out.to_uppercase().to_lowercase().nfkd().collect()
    }
}

impl Name {
    fn read(fields: &mut Reader) -> Result<Name> {
        let rest = fields.clone();
        let sets = match fields.list(0x30) {
            Ok(sets) => sets,
            // Java then reads all that follows as if it were the name.
            Err(_) => Reader::new(&der::write(0x30, rest.rest())).list(0x30)?,
        };
        Ok(Name(sets.iter().map(Name::read_set).collect::<Result<_>>()?))
    }

    fn read_set(set: &Value) -> Result<Vec<Part>> {
        if set.tag != 0x31 {
            return io("X500 RDN");
        }
        Reader::new(&set.whole()).list(0x31)?.iter().map(Name::read_part).collect()
    }

    fn read_part(pair: &Value) -> Result<Part> {
        if pair.tag != 0x30 {
            return io("AVA not a sequence");
        }
        let mut parts = pair.parts();
        let (oid, v) = (parts.next()?.oid()?, parts.next()?);
        match parts.left() {
            0 => Ok(Part { oid, tag: v.tag, content: v.content().to_vec(), whole: v.whole() }),
            extra => io(format!("AVA, extra bytes = {extra}")),
        }
    }

    fn is_empty(&self) -> bool {
        self.0.iter().all(Vec::is_empty)
    }

    /// Java writes names from the last set to the first.
    fn write(&self, text: impl Fn(&Part) -> String, sort: bool, parts: &str, sets: &str) -> String {
        let set = |set: &Vec<Part>| {
            // In order, those come first whose kind has a name.
            let mut all: Vec<_> = set.iter().map(|p| (attribute_name(&p.oid).is_none(), text(p))).collect();
            if sort {
                all.sort();
            }
            all.into_iter().map(|(_, text)| text).collect::<Vec<_>>().join(parts)
        };
        self.0.iter().rev().map(set).collect::<Vec<_>>().join(sets)
    }

    pub fn rfc2253(&self) -> String {
        self.write(Part::rfc2253, false, "+", ",")
    }

    pub fn rfc1779(&self) -> String {
        self.write(Part::rfc1779, false, " + ", ", ")
    }

    pub fn canonical(&self) -> String {
        self.write(Part::canonical, true, "+", ",")
    }
}

fn io<T>(text: impl std::fmt::Display) -> Result<T> {
    Err(format!("IOException: {text}"))
}

/// An error whose text is the message as it is.
fn plain_error<T>(text: &str) -> Result<T> {
    Err(format!("plain: {text}"))
}

/// The extensions of a certificate, as far as the validator uses them.
#[derive(Default)]
struct Extensions {
    /// The alternative names of the subject, and whether that extension is critical.
    alternatives: Option<(Vec<Value>, bool)>,
    key_id: Option<Vec<u8>>,
}

impl Extensions {
    fn read(value: &Value) -> Result<Extensions> {
        let mut found = Extensions::default();
        let mut seen: Vec<String> = Vec::new();
        for extension in value.parts().list(0x30)? {
            let mut parts = extension.list()?;
            let (oid, mut value) = (parts.next()?.oid()?, parts.next()?);
            let mut is_critical = false;
            if value.tag == 1 {
                is_critical = value.boolean()?;
                value = parts.next()?;
            }
            let content = value.octets()?;
            if oid == "2.5.29.14" {
                found.key_id = Some(der::write(4, &content));
            }
            // What is wrong in one that is not critical is not looked at.
            match check_extension(&oid, &content) {
                Err(e) if is_critical => return Err(e),
                Err(_) => continue,
                Ok(names) if oid == ALTERNATIVE_NAME => found.alternatives = Some((names, is_critical)),
                Ok(_) => {}
            }
            if seen.contains(&oid) {
                return io("Duplicate extensions not allowed");
            }
            seen.push(oid);
        }
        Ok(found)
    }
}

const ALTERNATIVE_NAME: &str = "2.5.29.17";

/// Checks the content of an extension, and gives the names in it if they are of the subject. The kinds that are not here are taken
/// as they are.
fn check_extension(oid: &str, content: &[u8]) -> Result<Vec<Value>> {
    let value = || Value::only(content);
    let list = |error: &str| {
        let value = value()?;
        if value.tag == 0x30 { Ok(value.parts()) } else { io(error) }
    };
    let each = |mut parts: Reader, check: &dyn Fn(Value) -> Result<()>| {
        while parts.left() != 0 {
            check(parts.next()?)?;
        }
        Ok(())
    };
    let seen = std::cell::RefCell::new(Vec::new());
    let once = |part: &Value, name: &str, of: &str| {
        let is_first = !seen.borrow().contains(&part.tag);
        seen.borrow_mut().push(part.tag);
        if is_first { Ok(()) } else { io(format!("Duplicate {name}{of}")) }
    };
    match oid {
        ALTERNATIVE_NAME => return general_names(&value()?),
        "2.5.29.18" | "2.5.29.29" => drop(general_names(&value()?)?),
        "2.5.29.14" => drop(value()?.octets()?),
        "2.5.29.15" if content.is_empty() => {
            return io("java.lang.ArrayIndexOutOfBoundsException: Index 0 out of bounds for length 0");
        }
        "2.5.29.15" if content[0] == 4 => drop(Value::only(&value()?.octets()?)?.bits()?),
        "2.5.29.15" | "2.16.840.1.113730.1.1" => drop(value()?.bits()?),
        "2.5.29.16" => {
            let mut seen = Vec::new();
            for part in Reader::new(content).list(0x30)? {
                let name = match part.tag {
                    0x80 => "notBefore",
                    0x81 => "notAfter",
                    _ => return io("Invalid encoding of PrivateKeyUsageExtension"),
                };
                if seen.contains(&name) {
                    let kind = "java.security.cert.CertificateParsingException";
                    return io(format!("{kind}: Duplicate {name} in PrivateKeyUsage."));
                }
                seen.push(name);
                check_time(&Value::only(&der::write(0x18, part.content()))?)?;
            }
        }
        "2.5.29.19" => {
            const INVALID: &str = "Invalid encoding of BasicConstraints";
            let mut parts = list(INVALID)?;
            if parts.left() == 0 {
                return Ok(Vec::new());
            }
            let is_authority = parts.next()?;
            if is_authority.tag == 1 {
                is_authority.boolean()?;
                if parts.left() != 0 {
                    let length = parts.next()?;
                    if length.tag != 2 {
                        return io(INVALID);
                    }
                    length.small_number()?;
                }
            }
        }
        "2.5.29.20" | "2.5.29.27" => drop(value()?.number()?),
        "2.5.29.21" => drop(value()?.small_whole_number(10)?),
        "2.5.29.28" => {
            let parts = list("Invalid encoding for IssuingDistributionPointExtension.")?;
            each(parts, &|part| match part.tag {
                0xa0 => distribution_point_name(&part.parts().next()?, "Invalid encoding for DistributionPointName"),
                0x83 => Value::only(&der::write(3, part.content()))?.bits().map(drop),
                0x81 | 0x82 | 0x84 | 0x85 => part.with_tag(1)?.boolean().map(drop),
                _ => io("Invalid encoding of IssuingDistributionPoint"),
            })?;
        }
        "2.5.29.30" => {
            let parts = list("Invalid encoding for NameConstraintsExtension.")?;
            each(parts, &|part| {
                let name = match part.tag {
                    0xa0 => "permitted",
                    0xa1 => "excluded",
                    _ => return io("Invalid encoding of NameConstraintsExtension."),
                };
                once(&part, name, " GeneralSubtrees in NameConstraintsExtension.")?;
                each(part.parts(), &check_subtree)
            })?;
        }
        // Java's text: CRLDistributionPointsExtension of the Java machine, with the name.
        "2.5.29.31" => each(list("Invalid encoding for CRLDistributionPoints extension.")?, &check_distribution_point)?,
        "2.5.29.46" => each(list("Invalid encoding for FreshestCRL extension.")?, &check_distribution_point)?,
        "2.5.29.32" => each(list("Invalid encoding for CertificatePoliciesExtension.")?, &check_policy)?,
        "2.5.29.33" => {
            each(list("Invalid encoding for PolicyMappingsExtension.")?, &|pair| {
                if pair.tag != 0x30 {
                    return io("Invalid encoding for CertificatePolicyMap");
                }
                let mut parts = pair.parts();
                parts.next()?.oid()?;
                parts.next()?.oid().map(drop)
            })?;
        }
        "2.5.29.35" => {
            let parts = list("Invalid encoding for AuthorityKeyIdentifierExtension.")?;
            each(parts, &|part| {
                let name = match part.tag {
                    0x80 | 0xa0 => "KeyIdentifier",
                    0xa1 => "GeneralNames",
                    0x82 => "SerialNumber",
                    _ => return io("Invalid encoding of AuthorityKeyIdentifierExtension."),
                };
                once(&part, name, " in AuthorityKeyIdentifier.")?;
                match name {
                    "KeyIdentifier" => part.with_tag(4)?.octets().map(drop),
                    "GeneralNames" => general_names(&part.with_tag(0x30)?).map(drop),
                    _ => part.with_tag(2)?.number().map(drop),
                }
            })?;
        }
        "2.5.29.36" => {
            each(list("Sequence tag missing for PolicyConstraint.")?, &|part| {
                let name = match part.tag {
                    0x80 => "requireExplicitPolicy",
                    0x81 => "inhibitPolicyMapping",
                    _ => return io("Invalid encoding of PolicyConstraint"),
                };
                once(&part, name, "found in the PolicyConstraintsExtension")?;
                part.with_tag(2)?.small_number().map(drop)
            })?;
        }
        "2.5.29.37" => {
            each(list("Invalid encoding for ExtendedKeyUsageExtension.")?, &|part| part.oid().map(drop))?;
        }
        "2.5.29.54" => {
            let value = value()?;
            if value.tag != 2 {
                return io("Invalid encoding of InhibitAnyPolicy: data not integer");
            }
            if value.small_number()? < -1 {
                return io("Invalid value for skipCerts");
            }
        }
        "1.3.6.1.5.5.7.1.1" | "1.3.6.1.5.5.7.1.11" => {
            let who = if oid.ends_with(".11") { "Subject" } else { "Authority" };
            each(list(&format!("Invalid encoding for {who}InfoAccessExtension."))?, &|part| {
                let mut parts = part.parts();
                parts.next()?.oid()?;
                check_name(&parts.next()?)
            })?;
        }
        _ => {}
    }
    Ok(Vec::new())
}

fn general_names(value: &Value) -> Result<Vec<Value>> {
    if value.tag != 0x30 {
        return io("Invalid encoding for GeneralNames.");
    }
    if value.content().is_empty() {
        return io("No data available in passed DER encoded value.");
    }
    let mut names = value.parts();
    let mut all = Vec::new();
    while names.left() != 0 {
        let name = names.next()?;
        check_name(&name)?;
        all.push(name);
    }
    Ok(all)
}

/// A name, and the numbers of names below it that are allowed.
fn check_subtree(value: Value) -> Result<()> {
    if value.tag != 0x30 {
        return io("Invalid encoding for GeneralSubtree.");
    }
    let mut parts = value.parts();
    let name = parts.next()?;
    if name.is_choice(6, false) {
        check_address_constraint(&ascii(name.content()))?;
    } else {
        check_name(&name)?;
    }
    while parts.left() != 0 {
        let part = parts.next()?;
        match part.tag {
            0x80 | 0x81 => part.with_tag(2)?.small_number()?,
            _ => return io("Invalid encoding of GeneralSubtree."),
        };
    }
    Ok(())
}

fn distribution_point_name(value: &Value, error: &str) -> Result<()> {
    match value.tag {
        0xa0 => general_names(&value.with_tag(0x30)?).map(drop),
        0xa1 => Name::read_set(&value.with_tag(0x31)?).map(drop),
        _ => io(error),
    }
}

fn check_distribution_point(value: Value) -> Result<()> {
    const INVALID: &str = "Invalid encoding of DistributionPoint.";
    if value.tag != 0x30 {
        return io(INVALID);
    }
    let (mut parts, mut seen) = (value.parts(), Vec::new());
    while parts.left() != 0 {
        let part = parts.next()?;
        if seen.contains(&part.tag) {
            let name = match part.tag {
                0xa0 => "DistributionPointName",
                0x81 => "Reasons",
                _ => "CRLIssuer",
            };
            return io(format!("Duplicate {name} in DistributionPoint."));
        }
        match part.tag {
            0xa0 => {
                distribution_point_name(&part.parts().next()?, "Invalid DistributionPointName in DistributionPoint")?;
            }
            0x81 => drop(part.with_tag(3)?.bits()?),
            0xa2 => drop(general_names(&part.with_tag(0x30)?)?),
            _ => return io(INVALID),
        }
        seen.push(part.tag);
    }
    if seen.contains(&0xa0) || seen.contains(&0xa2) {
        return Ok(());
    }
    io("One of fullName, relativeName,  and crlIssuer has to be set")
}

fn check_policy(value: Value) -> Result<()> {
    if value.tag != 0x30 {
        return io("Invalid encoding of PolicyInformation");
    }
    let mut parts = value.parts();
    parts.next()?.oid()?;
    if parts.left() == 0 {
        return Ok(());
    }
    let qualifiers = parts.next()?;
    if qualifiers.tag != 0x30 {
        return io("Invalid encoding of PolicyInformation");
    }
    let mut qualifiers = qualifiers.parts();
    while qualifiers.left() != 0 {
        qualifiers.next()?.list()?.next()?.oid()?;
    }
    Ok(())
}

/// A text of ASCII, where Java puts a sign for each byte that is not.
fn ascii(content: &[u8]) -> String {
    content.iter().map(|b| if b.is_ascii() { char::from(*b) } else { '\u{fffd}' }).collect()
}

/// Checks a name of one of the kinds that a subject can have beside its own.
fn check_name(name: &Value) -> Result<()> {
    let kind = name.tag & 0x1f;
    let named = |has_parts: bool, what: &str| match name.is_choice(kind, has_parts) {
        true => Ok(()),
        false => io(format!("Invalid encoding of {what}")),
    };
    match kind {
        0 => {
            named(true, "Other-Name")?;
            let mut parts = name.parts();
            parts.next()?.oid()?;
            parts.next()?;
        }
        3 => named(true, "X400Address name")?,
        1 => {
            named(false, "RFC822 name")?;
            let text = ascii(name.content());
            let domain = text.rsplit_once('@').map_or(text.as_str(), |(_, domain)| domain);
            if text.is_empty() {
                return io("RFC822Name may not be null or empty");
            }
            match domain {
                "" => return io("RFC822Name may not end with @"),
                "." => return io("RFC822Name domain may not be just ."),
                _ => {}
            }
        }
        2 => named(false, "DNSName")?,
        4 => {
            named(true, "Directory name")?;
            Name::read(&mut name.parts())?;
        }
        5 => {
            named(true, "EDI name")?;
            read_party(name.content())?;
        }
        6 => {
            named(false, "URI")?;
            check_address(&ascii(name.content()))?;
        }
        7 => {
            named(false, "IP address")?;
            if !matches!(name.content().len(), 4 | 8 | 16 | 32) {
                return io("Invalid IPAddressName");
            }
        }
        8 => {
            named(false, "OID name")?;
            Value::only(&der::write(6, name.content()))?.oid()?;
        }
        _ => return io(format!("Unrecognized GeneralName tag, ({kind})")),
    }
    Ok(())
}

fn check_address(text: &str) -> Result<()> {
    if url::check(text).is_err() {
        return io(format!("invalid URI name:{text}"));
    }
    if text.find(':').is_none_or(|at| text[..at].contains(['/', '?', '#'])) {
        return io(format!("URI name must include scheme:{text}"));
    }
    Ok(())
}

/// Checks an address in a constraint: a host, or the end of one after a dot. Java reads it as an address without a scheme, so
/// that `%61` is a letter, and what follows `#` does not count.
fn check_address_constraint(text: &str) -> Result<()> {
    const INVALID: &str = "invalid URI name constraint";
    let is_address = url::check(text).is_ok();
    if is_address && text.find(':').is_some_and(|at| !text[..at].contains(['/', '?', '#'])) {
        return io(format!("{INVALID} (should not include scheme):{text}"));
    }
    let name = text.split('#').next().unwrap_or(text);
    let name: String = name.split('%').enumerate().fold(String::new(), |all, (i, part)| {
        let code = part.get(..2).filter(|_| i > 0).and_then(|hex| u8::from_str_radix(hex, 16).ok());
        all + &code.map_or(part.to_string(), |code| format!("{}{}", char::from(code), &part[2..]))
    });
    let host = name.strip_prefix('.').unwrap_or(&name);
    let is_plain = |c: char| c.is_ascii_alphanumeric();
    let is_label = |label: &str| {
        let ends_well = label.starts_with(is_plain) && label.ends_with(is_plain);
        ends_well && label.len() < 64 && label.chars().all(|c| is_plain(c) || c == '-')
    };
    if is_address && host.len() < 256 && host.split('.').all(is_label) { Ok(()) } else { io(format!("{INVALID}:{text}")) }
}

/// The two names of a party in electronic data interchange, who assigns the name first. They are not checked if they have parts.
fn read_party(content: &[u8]) -> Result<[Option<String>; 2]> {
    let mut names = [None, None];
    let mut seen = [false; 2];
    let parts = Reader::new(content).all()?;
    if !(1..=2).contains(&parts.len()) {
        return io("Invalid encoding of EDIPartyName");
    }
    for part in &parts {
        let Some(n) = (0..2).find(|n| part.is_choice(*n, false)) else { continue };
        let n = usize::from(n);
        if std::mem::replace(&mut seen[n], true) && names[n].is_some() {
            return io(format!("Duplicate {} found in EDIPartyName", ["nameAssigner", "partyName"][n]));
        }
        let value = part.parts().next()?;
        let text = Part { oid: String::new(), tag: value.tag, content: value.content().to_vec(), whole: Vec::new() };
        names[n] = text.is_string().then(|| text.text());
    }
    Ok(names)
}

/// The identifier of an algorithm, with the parameters unless they are null.
fn algorithm_id(value: &Value) -> Result<(String, Option<Value>)> {
    let (oid, parameters) = algorithm_parts(value)?;
    if let Some(parameters) = &parameters {
        match oid.as_str() {
            RSA_PSS => check_pss(parameters)?,
            EC => drop(read_curve(parameters)?),
            DSA | OLD_DSA => check_dsa_parameters(parameters)?,
            DH | X942_DH => check_dh_parameters(parameters)?,
            _ => {}
        }
    }
    Ok((oid, parameters))
}

/// The same, whatever the parameters are.
fn algorithm_parts(value: &Value) -> Result<(String, Option<Value>)> {
    if value.tag != 0x30 {
        return io("algid parse error, not a sequence");
    }
    let mut parts = value.parts();
    let oid = parts.next()?.oid()?;
    if parts.left() == 0 {
        return Ok((oid, None));
    }
    let parameters = parts.next()?;
    let is_null = parameters.tag == 5;
    if is_null && !parameters.content().is_empty() {
        return io("invalid NULL");
    }
    if parts.left() != 0 {
        return io("Invalid AlgorithmIdentifier: extra data");
    }
    Ok((oid, Some(parameters).filter(|_| !is_null)))
}

/// The public key as the certificate has it.
struct KeyInfo {
    algorithm: String,
    /// `None` for a curve that Java knows and its library for signatures does not.
    curve: Option<Curve>,
    bits: Vec<u8>,
}

/// The size in bytes of a number on each of the curves that Java knows besides those of signatures.
const OTHER_CURVES: [(&str, usize); 49] = [
    ("1.2.840.10045.3.0.5", 24),
    ("1.2.840.10045.3.0.6", 24),
    ("1.2.840.10045.3.0.7", 24),
    ("1.2.840.10045.3.0.11", 30),
    ("1.2.840.10045.3.0.12", 30),
    ("1.2.840.10045.3.0.13", 30),
    ("1.2.840.10045.3.0.18", 45),
    ("1.2.840.10045.3.0.20", 54),
    ("1.2.840.10045.3.1.1", 24),
    ("1.2.840.10045.3.1.2", 24),
    ("1.2.840.10045.3.1.3", 24),
    ("1.2.840.10045.3.1.4", 30),
    ("1.2.840.10045.3.1.5", 30),
    ("1.2.840.10045.3.1.6", 30),
    ("1.3.36.3.3.2.8.1.1.1", 20),
    ("1.3.36.3.3.2.8.1.1.3", 24),
    ("1.3.36.3.3.2.8.1.1.5", 28),
    ("1.3.36.3.3.2.8.1.1.7", 32),
    ("1.3.36.3.3.2.8.1.1.9", 40),
    ("1.3.36.3.3.2.8.1.1.11", 48),
    ("1.3.36.3.3.2.8.1.1.13", 64),
    ("1.3.132.0.1", 21),
    ("1.3.132.0.2", 21),
    ("1.3.132.0.3", 30),
    ("1.3.132.0.4", 15),
    ("1.3.132.0.5", 15),
    ("1.3.132.0.6", 14),
    ("1.3.132.0.7", 14),
    ("1.3.132.0.8", 20),
    ("1.3.132.0.9", 20),
    ("1.3.132.0.15", 21),
    ("1.3.132.0.16", 36),
    ("1.3.132.0.17", 36),
    ("1.3.132.0.22", 17),
    ("1.3.132.0.23", 17),
    ("1.3.132.0.24", 25),
    ("1.3.132.0.25", 25),
    ("1.3.132.0.26", 30),
    ("1.3.132.0.27", 30),
    ("1.3.132.0.28", 16),
    ("1.3.132.0.29", 16),
    ("1.3.132.0.30", 20),
    ("1.3.132.0.31", 24),
    ("1.3.132.0.32", 28),
    ("1.3.132.0.33", 28),
    ("1.3.132.0.36", 52),
    ("1.3.132.0.37", 52),
    ("1.3.132.0.38", 72),
    ("1.3.132.0.39", 72),
];

impl KeyInfo {
    fn read(value: &Value) -> Result<KeyInfo> {
        if value.tag != 0x30 {
            return io("corrupt subject key");
        }
        let mut parts = value.parts();
        let (algorithm, parameters) = algorithm_id(&parts.next()?)?;
        let (bits, unused) = parts.next()?.bits_and_unused()?;
        let mut curve = None;
        match algorithm.as_str() {
            RSA | RSA_FAMILY | RSA_X500 | RSA_PSS => check_rsa(&bits)?,
            EC => {
                let Some(parameters) = parameters else {
                    return invalid_key("EC domain parameters must be encoded in the algorithm identifier");
                };
                let size;
                (curve, size) = read_curve(&parameters)?;
                // Java does not see one byte too many.
                if bits.first() != Some(&4) || (bits.len() - 1) / 2 != size {
                    return invalid_key("Invalid EC key");
                }
            }
            DSA | OLD_DSA => {
                Reader::new(&bits).next().and_then(|y| y.number().map(drop)).map_err(|e| {
                    let text = e.split_once(": ").map_or(e.as_str(), |(_, text)| text);
                    // Java's text: DSAPublicKey of the Java machine, with what is around it.
                    format!("IOException: {INAPPROPRIATE}: Invalid key: y value\n{text}")
                })?;
            }
            DH | X942_DH => {
                let is_number = Reader::new(&bits).next().is_ok_and(|y| y.number().is_ok());
                if parameters.is_none() || !is_number {
                    return io(INAPPROPRIATE);
                }
            }
            "1.3.101.110" if bits.is_empty() => return plain_error("Index 0 out of bounds for length 0"),
            "1.3.101.112" | "1.3.101.113" if bits.is_empty() => {
                return plain_error("Index -1 out of bounds for length 0");
            }
            "1.3.101.110" | "1.3.101.112" if (bits.len(), unused) != (32, 0) => {
                return invalid_key("key length must be 32");
            }
            "1.3.101.111" if (bits.len(), unused) != (56, 0) => return invalid_key("key length must be 56"),
            "1.3.101.113" if (bits.len(), unused) != (57, 0) => return invalid_key("key length must be 57"),
            _ => {}
        }
        if parts.left() != 0 {
            return io("excess subject key");
        }
        Ok(KeyInfo { algorithm, curve, bits })
    }

    fn key(&self) -> Result<Key> {
        let bits = &self.bits;
        let unsupported = |name: &str| Err(format!("Unsupported key type: {name}"));
        match self.algorithm.as_str() {
            RSA | RSA_FAMILY | RSA_X500 | RSA_PSS => {
                let [modulus, exponent] = rsa_numbers(bits)?;
                Ok(Key::Rsa { modulus, exponent })
            }
            EC => {
                let curve = self.curve.ok_or("The curve must not be null")?;
                let point = bits.strip_prefix(&[4]).ok_or("Only uncompressed point format supported")?;
                let (x, y) = point[..point.len() & !1].split_at(point.len() / 2);
                let name = curve.name();
                Key::ec(curve, x.to_vec(), y.to_vec())
                    .ok_or_else(|| format!("Invalid EC JWK: The 'x' and 'y' public coordinates are not on the {name} curve"))
            }
            "1.3.101.112" => Ok(Key::Octets { curve: "Ed25519".into(), x: bits.clone() }),
            other => unsupported(algorithm_name(other)),
        }
    }
}

// Java's text: the key factories of the Java machine, with what is around it.
const INAPPROPRIATE: &str = "subject key, Inappropriate key specification";

fn invalid_key<T>(text: &str) -> Result<T> {
    io(format!("subject key, java.security.InvalidKeyException: {text}"))
}

const RSA: &str = "1.2.840.113549.1.1.1";
const RSA_FAMILY: &str = "1.2.840.113549.1.1";
const RSA_X500: &str = "2.5.8.1.1";
const RSA_PSS: &str = "1.2.840.113549.1.1.10";
const EC: &str = "1.2.840.10045.2.1";
const DSA: &str = "1.2.840.10040.4.1";
const OLD_DSA: &str = "1.3.14.3.2.12";
const DH: &str = "1.2.840.113549.1.3.1";
const X942_DH: &str = "1.2.840.10046.2.1";

/// The two numbers of an RSA key, without a sign.
fn rsa_numbers(bits: &[u8]) -> Result<[Vec<u8>; 2]> {
    let list = Value::only(bits)?;
    if list.tag != 0x30 {
        return io("Not a SEQUENCE");
    }
    let mut parts = list.parts();
    let mut number = || Ok::<_, String>(plain(parts.next()?.number()?));
    let numbers = [number()?, number()?];
    if parts.left() != 0 { io("Extra data available") } else { Ok(numbers) }
}

fn check_rsa(bits: &[u8]) -> Result<()> {
    let Ok([modulus, exponent]) = rsa_numbers(bits) else { return invalid_key("Invalid RSA public key") };
    // The size counts in whole bytes, so 505 bits are enough.
    let (size, exponent_size) = (bit_length(&modulus).next_multiple_of(8), bit_length(&exponent));
    if size < 512 {
        return invalid_key("RSA keys must be at least 512 bits long");
    }
    if size > 16384 {
        return invalid_key("RSA keys must be no longer than 16384 bits");
    }
    if exponent_size < 2 {
        return invalid_key("exponent is smaller than 3");
    }
    if (exponent.len(), &exponent) >= (modulus.len(), &modulus) {
        return invalid_key("exponent is larger than modulus");
    }
    if size > 3072 && exponent_size > 64 {
        return invalid_key("RSA exponents can be no longer than 64 bits  if modulus is greater than 3072 bits");
    }
    Ok(())
}

/// Checks the parameters of a key that is only for signatures of the kind PSS.
fn check_pss(parameters: &Value) -> Result<()> {
    if parameters.tag != 0x30 {
        return io("Not the correct tag");
    }
    let is_digest = |oid: &str| {
        let sha = oid.strip_prefix("2.16.840.1.101.3.4.2.").and_then(|n| n.parse().ok());
        sha.is_some_and(|n: u8| (1..=10).contains(&n)) || oid == "1.3.14.3.2.26"
    };
    let mut parts = parameters.parts();
    while parts.left() > 0 {
        let part = parts.next()?;
        let n = part.tag & 0x1f;
        if n > 3 || part.tag & 0xc0 != 0x80 {
            return io("Invalid encoded PSSParameters");
        }
        let value = part.parts().next()?;
        match n {
            0 => drop(algorithm_parts(&value)?),
            1 => {
                let (oid, parameters) = algorithm_parts(&value)?;
                if oid != "1.2.840.113549.1.1.8" {
                    return io("Only MGF1 mgf is supported");
                }
                let Some(parameters) = parameters else { return io("Missing MGF1 parameters") };
                let digest = algorithm_parts(&parameters)?.0;
                if !is_digest(&digest) {
                    return io(format!("Unrecognized message digest algorithm {}", algorithm_name(&digest)));
                }
            }
            2 if value.small_number()? < 0 => return io("Negative value for saltLength"),
            2 => {}
            _ => match value.small_number()? {
                1 => {}
                other => return io(format!("Unsupported trailerField value {other}")),
            },
        }
    }
    Ok(())
}

fn bit_length(number: &[u8]) -> usize {
    match number.iter().position(|b| *b != 0) {
        Some(at) => (number.len() - at) * 8 - number[at].leading_zeros() as usize,
        None => 0,
    }
}

fn check_dh_parameters(parameters: &Value) -> Result<()> {
    if parameters.tag != 0x30 {
        return io("DH params parsing error");
    }
    let mut parts = parameters.parts();
    parts.next()?.number()?;
    parts.next()?.number()?;
    if parts.left() != 0 {
        parts.next()?.number()?;
    }
    if parts.left() != 0 { io("DH parameter parsing error: Extra data") } else { Ok(()) }
}

fn check_dsa_parameters(parameters: &Value) -> Result<()> {
    if parameters.tag != 0x30 {
        return io("DSA params parsing error");
    }
    let mut parts = parameters.parts();
    for _ in 0..3 {
        parts.next()?.number()?;
    }
    if parts.left() != 0 { io(format!("encoded params have {} extra bytes", parts.left())) } else { Ok(()) }
}

/// The name that Java has for an algorithm, or its identifier.
fn algorithm_name(oid: &str) -> &str {
    let mut names = include_str!("../../resources/key-algorithms.txt").lines().filter_map(|l| l.split_once(' '));
    names.find(|(o, _)| *o == oid).map_or(oid, |(_, name)| name)
}

fn read_curve(parameters: &Value) -> Result<(Option<Curve>, usize)> {
    if parameters.tag != 6 {
        return io("Only named ECParameters supported");
    }
    let name = parameters.oid()?;
    let curve = match name.as_str() {
        "1.2.840.10045.3.1.7" => Curve::P256,
        "1.3.132.0.34" => Curve::P384,
        "1.3.132.0.35" => Curve::P521,
        "1.3.132.0.10" => Curve::Secp256k1,
        _ => {
            return match OTHER_CURVES.iter().find(|c| c.0 == name) {
                Some((_, size)) => Ok((None, *size)),
                None => io(format!("Unknown named curve: {name}")),
            };
        }
    };
    Ok((Some(curve), curve.size()))
}

/// Checks the two times between which a certificate is valid. They are not compared with anything.
fn check_validity(value: &Value) -> Result<()> {
    if value.tag != 0x30 {
        return io("Invalid encoded CertificateValidity, starting sequence tag missing.");
    }
    if value.content().is_empty() {
        return io("No data encoded for CertificateValidity");
    }
    let times = Reader::new(&value.whole()).list(0x30)?;
    if times.len() != 2 {
        return io("Invalid encoding for CertificateValidity");
    }
    times.iter().try_for_each(check_time)
}

/// Checks a time such as `280105000000Z`. The seconds are optional.
fn check_time(time: &Value) -> Result<()> {
    let (kind, years, lengths) = match time.tag {
        0x17 => ("UTC", 2, 11..=17),
        0x18 => ("Generalized", 4, 13..=usize::MAX),
        _ => return io("Invalid encoding for CertificateValidity"),
    };
    let mut rest = time.content();
    if !lengths.contains(&rest.len()) {
        return io(format!("DER {kind} Time length error"));
    }
    let fail = |text: &str| io(format!("Parse {kind} time, {text}"));
    let number = |rest: &mut &[u8], count: usize| {
        let (digits, after) = rest.split_at(count.min(rest.len()));
        *rest = after;
        match digits.len() == count && digits.iter().all(u8::is_ascii_digit) {
            true => Ok(digits.iter().fold(0, |n, d| n * 10 + u32::from(d - b'0'))),
            // Java's text: DerValue of the Java machine, in two parts.
            false => Err(format!("IOException: Parse {kind} time, invalid format")),
        }
    };
    number(&mut rest, years)?;
    let (month, day) = (number(&mut rest, 2)?, number(&mut rest, 2)?);
    let (hour, minute) = (number(&mut rest, 2)?, number(&mut rest, 2)?);
    let mut second = 0;
    if rest.len() > 2 {
        second = number(&mut rest, 2)?;
        if let (true, [b'.' | b',', fraction @ ..]) = (kind == "Generalized", rest) {
            let count = fraction.iter().take_while(|b| b.is_ascii_digit()).count();
            match fraction.get(count) {
                _ if fraction.is_empty() => return fail("empty fractional part"),
                None => return fail("invalid fractional part"),
                Some(b'Z' | b'+' | b'-') if count == 0 => return fail("empty fractional part"),
                Some(b'Z' | b'+' | b'-') => rest = &fraction[count..],
                Some(_) => return fail("invalid format"),
            }
        }
    }
    if !(1..=12).contains(&month) || !(1..=31).contains(&day) || hour > 23 || minute > 59 || second > 59 {
        return fail("invalid format");
    }
    match rest {
        [b'Z'] => Ok(()),
        [sign @ (b'+' | b'-'), zone @ ..] if zone.len() == 4 => {
            let mut zone = zone;
            let (hour, minute) = (number(&mut zone, 2)?, number(&mut zone, 2)?);
            if hour > 23 || minute > 59 { fail(&format!("{}hhmm", char::from(*sign))) } else { Ok(()) }
        }
        [b'+' | b'-'] => fail("invalid offset"),
        [b'Z', _, _, _, _] => fail("invalid format"),
        [_] | [_, _, _, _, _] => fail("garbage offset"),
        _ => fail("invalid offset"),
    }
}

/// Skips one value after its tag, and gives what follows. Java does this first, with errors of its own.
fn skip_value(mut tag: u8, mut source: &[u8]) -> std::result::Result<&[u8], &'static str> {
    // How many values without a length are not ended.
    let mut open = 0;
    loop {
        let Some((first, rest)) = source.split_first() else { return Err("BER/DER length info absent") };
        if *first == 0x80 {
            if tag & 0x20 == 0 {
                return Err("Non constructed encoding must have definite length");
            }
            open += 1;
            source = rest;
        } else {
            let count = match first {
                0x81..=0x84 => usize::from(first & 0x7f),
                0x85.. => return Err("Invalid BER/DER data (too huge?)"),
                _ => 0,
            };
            let Some(bytes) = rest.get(..count) else { return Err("Incomplete BER/DER length info") };
            if count == 4 && bytes[0] > 127 {
                return Err("Invalid BER/DER data (a little huge?)");
            }
            let length = bytes.iter().fold(0, |n, b| n << 8 | usize::from(*b));
            let length = if count == 0 { usize::from(*first) } else { length };
            source = rest[count..].get(length..).ok_or("Incomplete BER/DER data")?;
            if tag == 0 {
                open -= 1;
            }
        }
        if open == 0 {
            return Ok(source);
        }
        tag = match source.split_first() {
            None => return Err("BER/DER tag info absent"),
            Some((tag, _)) if tag & 0x1f == 0x1f => return Err("Multi octets tag not supported"),
            Some((tag, rest)) => {
                source = rest;
                *tag
            }
        };
    }
}

/// The first certificate in a file, which may be text between lines of dashes.
fn first_block(source: &[u8]) -> Result<Vec<u8>> {
    if source.first() == Some(&0x30) {
        let rest = skip_value(0x30, &source[1..])?;
        return Ok(source[..source.len() - rest.len()].to_vec());
    }
    let is_line_end = |b: u8| matches!(b, b'\r' | b'\n');
    let begins = |i: usize| {
        let dashes = source[..=i].iter().rev().take_while(|b| **b == b'-').count();
        dashes == 5 && (i < 5 || is_line_end(source[i - 5]))
    };
    let Some(begin) = (0..source.len()).find(|i| begins(*i)) else { return Err("Empty input".into()) };
    let mut rest = source[begin + 1..].iter().copied();
    let is_space = |b: u8| matches!(b, 9 | 10 | 13 | 32);
    let incomplete = || "Incomplete data".to_string();
    let (mut header, mut data, mut end) = (String::from("-----"), Vec::new(), b'\n');
    loop {
        match rest.next().ok_or_else(incomplete)? {
            b'\n' => break,
            b'\r' => {
                let next = rest.next().ok_or_else(incomplete)?;
                if next != b'\n' {
                    end = b'\r';
                    data.extend(Some(next).filter(|b| !is_space(*b)));
                }
                break;
            }
            b => header.push(char::from(b)),
        }
    }
    loop {
        match rest.next().ok_or_else(incomplete)? {
            b'-' => break,
            b => data.extend(Some(b).filter(|b| !is_space(*b))),
        }
    }
    let footer: Vec<u8> = rest.take_while(|b| *b != end && *b != b'\n').filter(|b| *b != b'\r').collect();
    let footer = format!("-{}", footer.into_iter().map(char::from).collect::<String>());
    let is_blank = |c: char| matches!(c, '\t'..='\r' | '\u{1c}'..=' ');
    let (header, footer) = (header.trim_end_matches(is_blank), footer.trim_end_matches(is_blank));
    if header.len() < 16 || !header.starts_with("-----BEGIN ") || !header.ends_with("-----") {
        return Err(format!("Illegal header: {header}"));
    }
    if footer.len() < 14 || !footer.starts_with("-----END ") || !footer.ends_with("-----") {
        return Err(format!("Illegal footer: {footer}"));
    }
    if header[11..header.len() - 5] != footer[9..footer.len() - 5] {
        return Err(format!("Header and footer do not match: {header} {footer}"));
    }
    text::decode_base64_bytes(&data, false).map_err(|e| format!("java.lang.IllegalArgumentException: {e}"))
}

impl Certificate {
    pub fn read(source: &[u8]) -> Result<Certificate> {
        let block = first_block(source).map_err(|e| format!("Could not parse certificate: java.io.IOException: {e}"))?;
        // Java's text: X509CertImpl of the Java machine, with the exception.
        let first = |e: String| format!("Unable to initialize, java.io.{e}");
        let whole = Value::only(&block).map_err(first)?;
        if whole.tag != 0x30 {
            return Err("invalid DER-encoded certificate data".into());
        }
        let mut parts = whole.parts();
        let mut next = || parts.next().map_err(first);
        let (info, algorithm, signature) = (next()?, next()?, next()?);
        if parts.left() != 0 {
            return Err(format!("signed overrun, bytes = {}", parts.left()));
        }
        if info.tag != 0x30 {
            return Err("signed fields invalid".into());
        }
        let algorithm = algorithm_id(&algorithm).map_err(first)?;
        signature.bits().map_err(first)?;
        Certificate::read_info(&whole, &info, algorithm).map_err(|e| match e.strip_prefix("plain: ") {
            Some(e) => e.to_string(),
            None => format!("java.io.{e}"),
        })
    }

    fn read_info(whole: &Value, info: &Value, outer_algorithm: (String, Option<Value>)) -> Result<Certificate> {
        let mut fields = info.parts();
        let mut next = fields.next()?;
        let mut version = 0;
        if next.tag & 0xdf == 0x80 {
            if next.tag == 0xa0 {
                version = next.parts().next()?.small_number()?;
            }
            next = fields.next()?;
        }
        let serial = next.number()?.to_vec();
        let algorithm = algorithm_id(&fields.next()?)?;
        let issuer = Name::read(&mut fields)?;
        if issuer.is_empty() {
            return plain_error("Empty issuer DN not allowed in X509Certificates");
        }
        check_validity(&fields.next()?)?;
        let subject = Name::read(&mut fields)?;
        if version == 0 && subject.is_empty() {
            return plain_error("Empty subject DN not allowed in v1 certificate");
        }
        let key = KeyInfo::read(&fields.next()?)?.key();
        let extensions = Certificate::read_rest(&mut fields, version, &subject)?;
        let same = |a: &Option<Value>, b: &Option<Value>| a.as_ref().map(Value::whole) == b.as_ref().map(Value::whole);
        if algorithm.0 != outer_algorithm.0 || !same(&algorithm.1, &outer_algorithm.1) {
            return plain_error("Signature algorithm mismatch");
        }
        let alternatives = extensions.alternatives.map(|(names, _)| names).unwrap_or_default();
        let alternatives = alternatives.iter().map(|n| (n.tag, n.content().to_vec())).collect();
        Ok(Certificate { source: whole.whole(), serial, subject, issuer, key, alternatives, key_id: extensions.key_id })
    }

    /// What may follow the key: two identities, and extensions.
    fn read_rest(fields: &mut Reader, version: i32, subject: &Name) -> Result<Extensions> {
        if fields.left() == 0 {
            return Ok(Extensions::default());
        }
        if version == 0 {
            return plain_error("no more data allowed for version 1 certificate");
        }
        let mut next = fields.next()?;
        for n in [1, 2] {
            if next.tag & 0xdf == 0x80 | n {
                Value::only(&der::write(3, next.content()))?.bits()?;
                if fields.left() == 0 {
                    return Ok(Extensions::default());
                }
                next = fields.next()?;
            }
        }
        if version != 2 {
            return plain_error("Extensions not allowed in v2 certificate");
        }
        let extensions = match next.is_choice(3, true) {
            true => Some(Extensions::read(&next)?),
            false => None,
        };
        if subject.is_empty() {
            let incomplete = |what: &str| plain_error(&format!("X.509 Certificate is incomplete: {what}"));
            let no_subject = "subject field is empty, and";
            match extensions.as_ref().map(|e| &e.alternatives) {
                None => return incomplete(&format!("{no_subject} certificate has no extensions")),
                Some(None) => return incomplete(&format!("{no_subject} SubjectAlternativeName extension is absent")),
                Some(Some((_, false))) => {
                    return incomplete("SubjectAlternativeName extension MUST be marked critical when subject field is empty");
                }
                _ => {}
            }
        }
        Ok(extensions.unwrap_or_default())
    }

    /// Whether the serial number is negative, and its size.
    fn serial(&self) -> (bool, Vec<u8>) {
        let negative = self.serial.first().is_some_and(|b| b & 0x80 != 0);
        let mut bytes = self.serial.clone();
        if negative {
            let mut carry = true;
            for b in bytes.iter_mut().rev() {
                (*b, carry) = (!*b).overflowing_add(u8::from(carry));
            }
        }
        (negative, bytes)
    }

    pub fn serial_hex(&self) -> String {
        let (negative, bytes) = self.serial();
        let digits = hex(&bytes);
        let digits = digits.trim_start_matches('0');
        format!("{}{}", if negative { "-" } else { "" }, if digits.is_empty() { "0" } else { digits })
    }

    pub fn serial_decimal(&self) -> String {
        let (negative, bytes) = self.serial();
        let mut digits: Vec<u8> = vec![0];
        for b in bytes {
            let mut carry = u32::from(b);
            for d in digits.iter_mut() {
                carry += u32::from(*d) * 256;
                *d = (carry % 10) as u8;
                carry /= 10;
            }
            while carry > 0 {
                digits.push((carry % 10) as u8);
                carry /= 10;
            }
        }
        let digits: String = digits.iter().rev().map(|d| char::from(b'0' + d)).collect();
        format!("{}{digits}", if negative { "-" } else { "" })
    }

    /// The subject key identifier in hexadecimal, as Java's certificate scanner cuts it out.
    pub fn key_id(&self) -> Option<String> {
        self.key_id.as_deref().filter(|v| v.len() > 4).map(|v| hex(&v[4..]))
    }

    /// Every name of the subject, in the order that Java's set gives them.
    pub fn names(&self) -> Vec<String> {
        let subject = &self.subject;
        let mut names = vec![subject.rfc2253(), subject.rfc1779(), subject.canonical()];
        // One that Java cannot write takes all of them with it.
        let alternatives = self.alternatives.iter().map(|(tag, content)| {
            Some(match tag & 0x1f {
                0 => {
                    let mut parts = Reader::new(content);
                    let (oid, value) = (parts.next().ok()?, parts.next().ok()?);
                    // Java puts the tagged value inside another tag.
                    other_name(&der::write(*tag, &[oid.whole(), der::write(0xa0, &value.whole())].concat()))
                }
                3 => other_name(&der::write(*tag, content)),
                5 => {
                    let [assigner, party] = read_party(content).ok()?;
                    let write = |(n, name): (u8, String)| {
                        let text: Vec<u8> = name.encode_utf16().map(|c| if c < 0x80 { c as u8 } else { b'?' }).collect();
                        der::write(0x80 | n, &der::write(PRINTABLE, &text))
                    };
                    let parts: Vec<u8> = assigner.map(|n| (0, n)).into_iter().chain([(1, party?)]).flat_map(write).collect();
                    other_name(&der::write(*tag, &parts))
                }
                6 => vec![ascii(content)],
                _ => Vec::new(),
            })
        });
        names.extend(alternatives.collect::<Option<Vec<_>>>().into_iter().flatten().flatten());
        let mut distinct: Vec<String> = Vec::new();
        for n in names {
            if !distinct.contains(&n) {
                distinct.push(n);
            }
        }
        hash_order(distinct)
    }
}

/// The type and value of an alternative name of another kind, as Java picks them out of its encoding:
/// it counts bytes, and gives nothing more once they do not add up.
fn other_name(encoded: &[u8]) -> Vec<String> {
    let mut bytes = encoded.iter().copied();
    let mut next = || bytes.next();
    let mut names = Vec::new();
    let mut read = || -> Option<()> {
        next()?;
        next()?;
        next()?;
        let length = next()?;
        let mut oid: Vec<u8> = (0..length).map_while(|_| next()).collect();
        oid.resize(length.into(), 0);
        names.push(java_oid(&oid));
        next()?;
        next()?;
        if next()? == 0xa0 {
            next()?;
            next()?;
        }
        let length = next()?;
        let mut value: Vec<u8> = (0..length).map_while(|_| next()).collect();
        value.resize(length.into(), 0);
        names.push(crate::utf8::decode(&value).trim_matches(|c| c <= ' ').to_string());
        Some(())
    };
    read();
    names
}

fn java_oid(bytes: &[u8]) -> String {
    let Some((first, rest)) = bytes.split_first() else { return String::new() };
    let mut numbers = vec![i64::from(first / 40), i64::from(first % 40)];
    let mut number: i64 = 0;
    for b in rest {
        number = number << 7 | i64::from(b & 0x7f);
        if b & 0x80 == 0 {
            numbers.push(number);
            number = 0;
        }
    }
    numbers.iter().map(i64::to_string).collect::<Vec<_>>().join(".")
}

#[cfg(test)]
mod tests {
    use super::Certificate;

    #[test]
    fn describes_damage_as_java_does() {
        let error = |source: &[u8]| Certificate::read(source).err().unwrap();
        let first = "Unable to initialize, java.io.IOException: ";
        assert_eq!(error(b"\x30\x08\x30\0\x30\0\x03\0\x05\0"), "signed overrun, bytes = 2");
        assert_eq!(error(b"\x30\x06\x30\0\x30\0\x03\0"), format!("{first}Too short"));
        assert_eq!(error(b"\x30\x06\x30\0\x1f\0\x03\0"), format!("{first}Tag number over 30 at 4 is not supported"));
        let whole = "Could not parse certificate: java.io.IOException: Invalid BER/DER data (too huge?)";
        assert_eq!(error(b"\x30\x85\x30"), whole);
    }
}
