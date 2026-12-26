//! Behaviour of Java library classes and of the validator's own string utilities, where it shows in
//! terminology results.

use crate::characters::JavaText;
use crate::fhirpath::regex;
use crate::fhirpath::text::is_whitespace;
use crate::version;
use std::cmp::Ordering;
use std::collections::HashSet;
use std::fmt::Write;
use std::sync::Arc;

/// Java's `HashSet<String>`: unique values, iterated in the order of their hash buckets.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct JavaSet {
    /// In the order in which they came.
    values: Vec<Arc<str>>,
    known: HashSet<Arc<str>>,
}

impl JavaSet {
    pub fn new() -> JavaSet {
        JavaSet::default()
    }

    /// Returns whether the value was added.
    pub fn add(&mut self, value: impl Into<String>) -> bool {
        let value: Arc<str> = value.into().into();
        let new = self.known.insert(value.clone());
        if new {
            self.values.push(value);
        }
        new
    }

    pub fn contains(&self, value: &str) -> bool {
        self.known.contains(value)
    }

    pub fn is_empty(&self) -> bool {
        self.values.is_empty()
    }

    pub fn len(&self) -> usize {
        self.values.len()
    }

    /// The values in the order Java iterates over them.
    pub fn iter(&self) -> impl Iterator<Item = &str> {
        let mut buckets = 16;
        while self.values.len() * 4 > buckets * 3 {
            buckets *= 2;
        }
        let mut order: Vec<(u32, &str)> = self.values.iter().map(|v| (bucket(v, buckets), &**v)).collect();
        order.sort_by_key(|(b, _)| *b);
        order.into_iter().map(|(_, v)| v)
    }

    pub fn sorted(&self) -> Vec<&str> {
        let mut values: Vec<&str> = self.values.iter().map(|v| &**v).collect();
        values.sort_by(|a, b| compare(a, b));
        values
    }
}

impl<S: Into<String>> FromIterator<S> for JavaSet {
    fn from_iter<I: IntoIterator<Item = S>>(values: I) -> JavaSet {
        let mut set = JavaSet::new();
        for v in values {
            set.add(v);
        }
        set
    }
}

fn bucket(value: &str, buckets: usize) -> u32 {
    let hash = value.encode_utf16().fold(0u32, |h, c| h.wrapping_mul(31).wrapping_add(c.into()));
    (hash ^ (hash >> 16)) & (buckets as u32 - 1)
}

/// `String.compareTo`.
pub fn compare(a: &str, b: &str) -> Ordering {
    a.encode_utf16().cmp(b.encode_utf16())
}

/// `String.equalsIgnoreCase`.
pub fn eq_ignore_case(a: &str, b: &str) -> bool {
    a == b || a.chars().map(fold).eq(b.chars().map(fold))
}

pub fn fold_case(s: &str) -> String {
    s.chars().map(fold).collect()
}

fn fold(c: char) -> char {
    let single = |mut chars: Box<dyn Iterator<Item = char>>, c| match (chars.next(), chars.next()) {
        (Some(x), None) => x,
        _ => c,
    };
    if c.is_ascii() {
        return c.to_ascii_lowercase();
    }
    if c == '\u{130}' {
        return 'i';
    }
    let upper = single(Box::new(c.to_uppercase()), c);
    single(Box::new(upper.to_lowercase()), upper)
}

/// `String.split` with a single literal character: trailing empty parts are dropped, so there are none in a text of
/// separators only. An empty text is one part.
pub fn split(s: &str, separator: char) -> Vec<&str> {
    let mut parts: Vec<&str> = crate::budget::collect(s.split(separator));
    while parts.last() == Some(&"") && !s.is_empty() {
        parts.pop();
    }
    parts
}

/// `Float.valueOf`; nothing for a text that is no number.
pub fn parse_float(s: &str) -> Option<f64> {
    let s = s.java_trim();
    let number = s.strip_suffix(['f', 'F', 'd', 'D']).unwrap_or(s);
    let is_number = |t: &str| t.bytes().all(|b| b.is_ascii_digit() || b"+-.eE".contains(&b));
    match number.parse::<f32>() {
        Ok(n) if is_number(number) => Some(n.into()),
        _ => match s.trim_start_matches(['+', '-']) {
            "NaN" => Some(f64::NAN),
            "Infinity" => Some(if s.starts_with('-') { f64::NEG_INFINITY } else { f64::INFINITY }),
            _ => None,
        },
    }
}

/// `Utilities.escapeJson`, which also escapes white space other than a plain space.
pub fn escape_json(s: &str) -> String {
    crate::budget::look_for(s.len());
    let mut out = String::with_capacity(s.len() + 2);
    for c in s.chars() {
        match c {
            '\r' => out.push_str("\\r"),
            '\n' => out.push_str("\\n"),
            '\t' => out.push_str("\\t"),
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            ' ' => out.push(' '),
            c if is_whitespace(c) || c < ' ' => {
                let _ = write!(out, "\\u{:04x}", c as u32);
            }
            c => out.push(c),
        }
    }
    out
}

/// `Utilities.normalize`: lower case, with runs of white space collapsed.
pub fn normalize(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut space = false;
    for c in s.chars() {
        if !is_whitespace(c) {
            out.extend(c.to_lowercase());
            space = false;
        } else if !space {
            out.push(if matches!(c, '\r' | '\n') { '\n' } else { ' ' });
            space = true;
        }
    }
    out.trim_matches(|c| c <= ' ').to_string()
}

fn is_token(s: &str) -> bool {
    let mut chars = s.chars();
    chars.next().is_some_and(|c| c.is_ascii_alphabetic())
        && chars.all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '[' | ']'))
}

/// `Utilities.isAbsoluteUrl`.
pub fn is_absolute_url(s: &str) -> bool {
    let Some((scheme, details)) = s.split_once(':') else { return false };
    let known = matches!(scheme, "http" | "https" | "urn");
    (known || (is_token(scheme) && scheme == scheme.to_lowercase()))
        && !details.is_empty()
        && !details.contains(' ')
}

/// `VersionUtilities.compareVersionsGeneral`, or the text of its exception.
pub fn compare_versions(a: Option<&str>, b: Option<&str>) -> Result<Ordering, String> {
    let present = |v: Option<&'_ str>| v.filter(|v| !v.is_empty()).map(str::to_string);
    let (a, b) = match (present(a), present(b)) {
        (Some(a), Some(b)) => (a, b),
        (a, b) => return Ok(a.is_some().cmp(&b.is_some())),
    };
    if a == b {
        return Ok(Ordering::Equal);
    }
    let (format, other) = (version_format(&a), version_format(&b));
    let date = |v: &str| v.split('T').next().unwrap_or("").replace('-', "");
    Ok(match format {
        f if f != other => compare(&a, &b),
        VersionFormat::Semver => match (is_this_or_later(&a, &b), is_this_or_later(&b, &a)) {
            (true, true) => Ordering::Equal,
            (_, true) => Ordering::Greater,
            _ => Ordering::Less,
        },
        VersionFormat::Date => compare(&date(&a), &date(&b)),
        VersionFormat::Integer => {
            // JAVA-BUG(long-versions): a whole number can be a time, as 20240101000000. Right would be to compare all numbers.
            let number = |v: &str| v.parse::<i32>().map_err(|_| format!("For input string: \"{v}\""));
            number(&a)?.cmp(&number(&b)?)
        }
        VersionFormat::Alpha => compare(&a, &b),
    })
}

/// Sorts by an order that can fail, and then gives the first failure.
pub fn sort_by<T>(list: &mut [T], order: impl Fn(&T, &T) -> Result<Ordering, String>) -> Result<(), String> {
    let mut failure = None;
    list.sort_by(|a, b| {
        order(a, b).unwrap_or_else(|e| {
            failure.get_or_insert(e);
            Ordering::Equal
        })
    });
    failure.map_or(Ok(()), Err)
}

#[derive(Clone, Copy, PartialEq)]
enum VersionFormat {
    Semver,
    Date,
    Integer,
    Alpha,
}

fn version_format(v: &str) -> VersionFormat {
    let digits = |s: &str| s.bytes().all(|b| b.is_ascii_digit());
    let date = v.split('T').next().unwrap_or("");
    let parts: Vec<&str> = crate::budget::collect(date.split('-'));
    let is_date = match parts.as_slice() {
        [whole] => matches!(whole.len(), 6 | 8) && digits(whole),
        [a, b] => {
            digits(a) && digits(b) && matches!((a.len(), b.len()), (4, 2) | (4, 4) | (6, 2))
        }
        [y, m, d] => (y.len(), m.len(), d.len()) == (4, 2, 2) && parts.iter().all(|p| digits(p)),
        _ => false,
    };
    if version::is_semver(v) {
        VersionFormat::Semver
    } else if is_date {
        VersionFormat::Date
    } else if !v.is_empty() && digits(v) {
        VersionFormat::Integer
    } else {
        VersionFormat::Alpha
    }
}

/// `VersionUtilities.isThisOrLater` to patch precision, for two semantic versions. Java throws if
/// either is not one.
pub fn is_this_or_later(criteria: &str, candidate: &str) -> bool {
    let (Some(c), Some(v)) = (version::parse(criteria, true), version::parse(candidate, false)) else {
        return false;
    };
    let part = |c: Option<&str>, v: Option<&str>| match (c, v) {
        (None, None) => Ordering::Equal,
        (None, _) => Ordering::Less,
        (_, None) => Ordering::Greater,
        (Some("*" | "x" | "X"), _) => Ordering::Less,
        (Some(c), Some(v)) => match (c.parse::<i32>(), v.parse::<i32>()) {
            (Ok(c), Ok(v)) => c.cmp(&v),
            _ => compare(c, v),
        },
    };
    part(Some(&c.major), Some(&v.major))
        .then_with(|| part(Some(&c.minor), Some(&v.minor)))
        .then_with(|| part(c.patch.as_deref(), v.patch.as_deref()))
        .is_le()
}

/// Whether the whole value matches a Java regular expression.
pub fn regex_matches(value: &str, expression: &str) -> Result<bool, regex::Error> {
    regex::Pattern::new(expression)?.matches(value)
}

/// `UUID.nameUUIDFromBytes`: a version 3 UUID from an MD5 hash.
pub fn name_uuid(data: &[u8]) -> String {
    let mut hash = md5(data);
    hash[6] = hash[6] & 0x0f | 0x30;
    hash[8] = hash[8] & 0x3f | 0x80;
    let mut out = String::with_capacity(36);
    for (i, b) in hash.iter().enumerate() {
        if matches!(i, 4 | 6 | 8 | 10) {
            out.push('-');
        }
        let _ = write!(out, "{b:02x}");
    }
    out
}

fn md5(data: &[u8]) -> [u8; 16] {
    const SHIFTS: [[u32; 4]; 4] = [[7, 12, 17, 22], [5, 9, 14, 20], [4, 11, 16, 23], [6, 10, 15, 21]];
    let mut state = [0x67452301u32, 0xefcdab89, 0x98badcfe, 0x10325476];
    let mut message = data.to_vec();
    message.push(0x80);
    while message.len() % 64 != 56 {
        message.push(0);
    }
    message.extend((data.len() as u64 * 8).to_le_bytes());
    for block in message.chunks_exact(64) {
        let word = |i: usize| u32::from_le_bytes(block[i * 4..][..4].try_into().expect("four bytes"));
        let [mut a, mut b, mut c, mut d] = state;
        for i in 0..64 {
            let (f, g) = match i / 16 {
                0 => ((b & c) | (!b & d), i),
                1 => ((d & b) | (!d & c), (5 * i + 1) % 16),
                2 => (b ^ c ^ d, (3 * i + 5) % 16),
                _ => (c ^ (b | !d), 7 * i % 16),
            };
            let constant = (((i + 1) as f64).sin().abs() * 4_294_967_296.0) as u32;
            let sum = a.wrapping_add(f).wrapping_add(constant).wrapping_add(word(g));
            (a, d, c) = (d, c, b);
            b = b.wrapping_add(sum.rotate_left(SHIFTS[i / 16][i % 4]));
        }
        for (s, v) in state.iter_mut().zip([a, b, c, d]) {
            *s = s.wrapping_add(v);
        }
    }
    let mut out = [0; 16];
    for (o, s) in out.chunks_exact_mut(4).zip(state) {
        o.copy_from_slice(&s.to_le_bytes());
    }
    out
}

/// Joins as `CommaSeparatedStringBuilder` does, with its own separator before the last value.
pub fn join_with_last(values: &[String], separator: &str, last: &str) -> String {
    match values.split_last() {
        None => String::new(),
        Some((only, [])) => only.clone(),
        Some((end, rest)) => format!("{}{last}{end}", rest.join(separator)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn iterates_like_a_hash_set() {
        // Expected orders are from Java.
        let set = ["http://loinc.org", "http://snomed.info/sct", "b", "a"];
        let set: JavaSet = set.into_iter().collect();
        let order: Vec<&str> = set.iter().collect();
        assert_eq!(order, ["a", "b", "http://loinc.org", "http://snomed.info/sct"]);
        let set: JavaSet = (0..30).map(|i| format!("urn:x:{}", i * 7)).collect();
        let order: Vec<&str> = set.iter().take(4).collect();
        assert_eq!(order, ["urn:x:35", "urn:x:147", "urn:x:56", "urn:x:168"]);
    }

    #[test]
    fn a_value_counts_once() {
        let mut set = JavaSet::new();
        assert!(set.add("b") && set.add("a") && !set.add("b"));
        assert!(set.contains("a") && !set.contains("c"));
        assert_eq!((set.len(), set.sorted()), (2, vec!["a", "b"]));
    }

    #[test]
    fn compares_versions_of_the_same_kind() {
        let order = |a, b| compare_versions(Some(a), Some(b)).unwrap();
        assert_eq!(order("1.0.0", "1.10.0"), Ordering::Less);
        assert_eq!(order("2020-01", "2019-12-31"), Ordering::Greater);
        assert_eq!(order("9", "10"), Ordering::Less);
        assert_eq!(order("1.0.0-a", "1.0.0-b"), Ordering::Equal);
        assert_eq!(compare_versions(None, Some("1")), Ok(Ordering::Less));
        assert_eq!(compare_versions(Some("7"), Some("20240101000000")), Err("For input string: \"20240101000000\"".into()));
        assert_eq!(compare_versions(Some("20240101000000"), Some("20240101000000")), Ok(Ordering::Equal));
    }

    #[test]
    fn makes_name_based_uuids() {
        // From Java: UUID.nameUUIDFromBytes("abc".getBytes())
        assert_eq!(name_uuid(b"abc"), "90015098-3cd2-3fb0-9696-3f7d28e17f72");
    }

    #[test]
    fn recognises_absolute_urls() {
        assert!(is_absolute_url("urn:oid:1.2") && is_absolute_url("http://a"));
        assert!(!is_absolute_url("a b:c") && !is_absolute_url("http:") && !is_absolute_url("x"));
    }

    #[test]
    fn escapes_unusual_white_space() {
        assert_eq!(escape_json("a\u{a0}\"b\u{1}"), "a\\u00a0\\\"b\\u0001");
        assert_eq!(normalize(" A \n\tb "), "a b");
        assert!(eq_ignore_case("\u{131}", "I") && !eq_ignore_case("\u{df}", "SS"));
    }
}
