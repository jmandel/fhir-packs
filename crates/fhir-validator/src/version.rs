//! Version parsing and comparison, following Java's `VersionUtilities`, `SemverParser` and
//! `NaturalOrderComparator`.

use std::cmp::Ordering;

use crate::convert::Release;

#[derive(Debug, Clone, PartialEq)]
pub struct Semver {
    pub major: String,
    pub minor: String,
    pub patch: Option<String>,
    pub label: Option<String>,
    pub build: Option<String>,
}

pub fn is_integer(s: &str) -> bool {
    !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit())
}

/// Parses `major.minor[.patch][-label][+build]`. Wildcards are accepted in all parts but major if
/// `wildcards` is set.
pub fn parse(version: &str, wildcards: bool) -> Option<Semver> {
    read(version, wildcards).ok()
}

/// Like `parse`, with Java's reason why something is not a version.
pub fn read(version: &str, wildcards: bool) -> Result<Semver, String> {
    let text: Vec<char> = version.chars().collect();
    let mut p = Parser { text: &text, pos: 0, wildcards };
    let major = p.number()?;
    if p.peek() != Some('.') {
        return Err(p.expected("'.' after major version"));
    }
    p.pos += 1;
    let is_wild = p.is_wildcard();
    let minor = if is_wild { p.run(is_wildcard_char) } else { p.number()? };
    let mut patch = None;
    if is_wild && p.skip('.') {
        if !p.is_wildcard() {
            return Err(format!("After wildcard in version, only wildcards are allowed at position {}", p.at()));
        }
        patch = Some(p.run(is_wildcard_char));
    } else if !is_wild && p.skip('.') {
        patch = Some(if p.is_wildcard() { p.run(is_wildcard_char) } else { p.number()? });
    }
    let label = if p.skip('-') { Some(p.identifiers(false)?) } else { None };
    let build = if p.skip('+') { Some(p.identifiers(true)?) } else { None };
    if p.pos < text.len() {
        let rest: String = text[p.pos..].iter().collect();
        return Err(format!("Unexpected characters at position {}: \"{rest}\"", p.at()));
    }
    Ok(Semver { major, minor, patch, label, build })
}

fn is_wildcard_char(c: char) -> bool {
    matches!(c, 'x' | 'X' | '*')
}

fn is_identifier_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '-'
}

struct Parser<'a> {
    text: &'a [char],
    pos: usize,
    wildcards: bool,
}

impl Parser<'_> {
    fn peek(&self) -> Option<char> {
        self.text.get(self.pos).copied()
    }

    /// The position as Java counts it.
    fn at(&self) -> usize {
        self.text[..self.pos].iter().map(|c| c.len_utf16()).sum()
    }

    fn expected(&self, what: &str) -> String {
        format!("Expected {what} at position {}", self.at())
    }

    fn skip(&mut self, c: char) -> bool {
        let found = self.peek() == Some(c);
        self.pos += usize::from(found);
        found
    }

    fn is_wildcard(&self) -> bool {
        self.wildcards && self.peek().is_some_and(is_wildcard_char)
    }

    fn run(&mut self, fits: impl Fn(char) -> bool) -> String {
        let start = self.pos;
        while self.peek().is_some_and(&fits) {
            self.pos += 1;
        }
        self.text[start..self.pos].iter().collect()
    }

    fn number(&mut self) -> Result<String, String> {
        match self.peek() {
            Some('0') => {
                self.pos += 1;
                Ok("0".into())
            }
            Some('1'..='9') => Ok(self.run(|c| c.is_ascii_digit())),
            _ => Err(self.expected("numeric identifier")),
        }
    }

    /// The parts of a label or a build, which may start a number with a zero.
    fn identifiers(&mut self, is_build: bool) -> Result<String, String> {
        let mut out = self.identifier(is_build)?;
        // A label may not end with a dot, but that is only found when the rest is looked at.
        while self.peek() == Some('.') && (is_build || !matches!(self.text.get(self.pos + 1), None | Some('+'))) {
            self.pos += 1;
            out = out + "." + &self.identifier(is_build)?;
        }
        Ok(out)
    }

    fn identifier(&mut self, is_build: bool) -> Result<String, String> {
        if self.is_wildcard() {
            return Ok(self.run(is_wildcard_char));
        }
        let start = self.at();
        let found = self.run(is_identifier_char);
        let is_number = found.bytes().all(|b| b.is_ascii_digit());
        if found.is_empty() {
            Err(self.expected("alphanumeric identifier"))
        } else if is_number && !is_build && found.len() > 1 && found.starts_with('0') {
            Err(format!("Alphanumeric identifier must contain at least one non-digit at position {start}"))
        } else {
            Ok(found)
        }
    }
}

/// Whether this is a concrete version; the patch may be omitted.
pub fn is_semver(version: &str) -> bool {
    parse(version, false).is_some()
}

pub fn is_semver_with_wildcards(version: &str) -> bool {
    parse(version, true).is_some()
}

/// Turns release names such as `R4`, or a versioned FHIR URL, into version numbers.
pub fn fix_special(version: &str) -> &str {
    let v = version
        .strip_prefix("http://hl7.org/fhir/")
        .map_or(version, |r| r.split('/').next().unwrap_or(r));
    match v.to_ascii_uppercase().as_str() {
        "R2" | "DSTU2" => "1.0.2",
        "R2B" => "1.4.0",
        "R3" | "STU3" => "3.0.2",
        "R4" => "4.0.1",
        "R4B" => "4.3.0",
        "R5" => "5.0.0",
        "R6" => "6.0.0-cibuild",
        _ => v,
    }
}

/// The version without a label and a build, whatever they consist of.
fn core_of(version: &str) -> &str {
    let v = fix_special(version);
    v.split(['+', '-']).next().unwrap_or(v)
}

/// The major and minor version, which may be a wildcard.
pub fn maj_min(version: &str) -> Option<String> {
    let v = parse(core_of(version), true)?;
    Some(format!("{}.{}", v.major, v.minor))
}

pub fn maj_min_patch(version: &str) -> Option<String> {
    let v = parse(core_of(version), false)?;
    Some(format!("{}.{}.{}", v.major, v.minor, v.patch.as_deref().unwrap_or("0")))
}

/// Whether `candidate` is `criteria` or later, by major and minor. Both have to be versions.
pub fn is_this_or_later(criteria: &str, candidate: &str) -> bool {
    let (Some(c), Some(v)) = (parse(fix_special(criteria), true), parse(fix_special(candidate), false)) else { return false };
    let compare = |a: &str, b: &str| match (a.parse::<i64>(), b.parse::<i64>()) {
        (Ok(a), Ok(b)) => a.cmp(&b),
        _ if a.chars().all(is_wildcard_char) => Ordering::Less,
        _ => a.cmp(b),
    };
    compare(&c.major, &v.major).then_with(|| compare(&c.minor, &v.minor)).is_le()
}

/// Whether something that is for the versions from `start` to `end` applies to a version.
pub fn applies(start: Option<&str>, end: Option<&str>, version: &str) -> Result<bool, String> {
    let limit = |v: Option<&str>| v.filter(|v| !v.is_empty()).map(|v| fix_special(v).to_string());
    if let Some(start) = limit(start) {
        if !is_semver_with_wildcards(&start) {
            // Java's text: VersionUtilities, with its quote.
            return Err(format!("Invalid criteria version: '{start}\""));
        }
        if !is_this_or_later(&start, version) {
            return Ok(false);
        }
    }
    let Some(end) = limit(end) else { return Ok(true) };
    if !is_semver(&end) {
        // Java's text: VersionUtilities, with its quote.
        return Err(format!("Invalid candidate version: '{end}'"));
    }
    Ok(is_this_or_later(version, &end))
}

/// Whether `candidate` satisfies `criteria`, which may contain wildcards or end with `?`.
pub fn matches(criteria: &str, candidate: &str) -> bool {
    let criteria = fix_special(criteria);
    let (criteria, open) = match criteria.strip_suffix('?') {
        Some(c) => (c, true),
        None => (criteria, false),
    };
    let (Some(c), Some(v)) = (parse(criteria, true), parse(fix_special(candidate), false)) else {
        return false;
    };
    let part = |c: Option<&str>, v: Option<&str>, x: bool| match c {
        None => v.is_none(),
        Some("*") => v.is_some(),
        Some("x" | "X") if x => v.is_some(),
        c => c == v,
    };
    if !part(Some(&c.major), Some(&v.major), true) || !part(Some(&c.minor), Some(&v.minor), true) {
        return false;
    }
    if open && c.patch.is_none() {
        return true;
    }
    if !part(c.patch.as_deref(), v.patch.as_deref(), true) {
        return false;
    }
    if open && c.label.is_none() && c.build.is_none() {
        return true;
    }
    part(c.label.as_deref(), v.label.as_deref(), false)
        && part(c.build.as_deref(), v.build.as_deref(), false)
}

/// Orders resource versions: absent first, then semver, integers, or natural order.
pub fn compare_resource_versions(a: Option<&str>, b: Option<&str>) -> Ordering {
    let (a, b) = match (a, b) {
        (Some(a), Some(b)) => (a, b),
        (a, b) => return a.is_some().cmp(&b.is_some()),
    };
    if let (Some(x), Some(y)) = (parse(a, false), parse(b, false)) {
        return compare_semver(&x, &y);
    }
    match (a.parse::<i32>(), b.parse::<i32>()) {
        (Ok(x), Ok(y)) => x.cmp(&y),
        _ => natural_order(a, b),
    }
}

fn compare_semver(a: &Semver, b: &Semver) -> Ordering {
    let number = |s: &str| s.parse::<u64>().unwrap_or(0);
    // A label or build sorts before its absence.
    let suffix = |x: &Option<String>, y: &Option<String>| match (x, y) {
        (Some(x), Some(y)) => x.cmp(y),
        (x, y) => y.is_some().cmp(&x.is_some()),
    };
    number(&a.major)
        .cmp(&number(&b.major))
        .then_with(|| number(&a.minor).cmp(&number(&b.minor)))
        .then_with(|| a.patch.as_deref().map(number).cmp(&b.patch.as_deref().map(number)))
        // JAVA-BUG(alpha-10-before-alpha-9): right would be to compare a label part by part.
        .then_with(|| suffix(&a.label, &b.label))
        .then_with(|| suffix(&a.build, &b.build))
}

pub fn natural_order(a: &str, b: &str) -> Ordering {
    let a: Vec<char> = a.chars().collect();
    let b: Vec<char> = b.chars().collect();
    let at = |s: &[char], i: usize| s.get(i).copied().unwrap_or('\0');
    let (mut ia, mut ib) = (0, 0);
    loop {
        let skip = |s: &[char], i: &mut usize| {
            let mut zeros = 0i32;
            while matches!(at(s, *i), ' ' | '\u{a0}' | '0') {
                zeros = if at(s, *i) == '0' { zeros + 1 } else { 0 };
                *i += 1;
            }
            zeros
        };
        let zeros_a = skip(&a, &mut ia);
        let zeros_b = skip(&b, &mut ib);
        let (ca, cb) = (at(&a, ia), at(&b, ib));
        if ca.is_ascii_digit() && cb.is_ascii_digit() {
            let order = compare_digit_runs(&a[ia..], &b[ib..]);
            if order != Ordering::Equal {
                return order;
            }
        }
        if ca == '\0' && cb == '\0' {
            return zeros_a.cmp(&zeros_b).then(a.len().cmp(&b.len())).then_with(|| a.cmp(&b));
        }
        if ca != cb {
            return ca.cmp(&cb);
        }
        ia += 1;
        ib += 1;
    }
}

/// The longer run of digits wins; if equally long, the first difference decides.
fn compare_digit_runs(a: &[char], b: &[char]) -> Ordering {
    let digit = |s: &[char], i: usize| {
        s.get(i).copied().filter(|c| c.is_ascii_digit() || matches!(c, '.' | ','))
    };
    let mut bias = Ordering::Equal;
    for i in 0.. {
        match (digit(a, i), digit(b, i)) {
            (None, None) => break,
            (None, _) => return Ordering::Less,
            (_, None) => return Ordering::Greater,
            (x, y) => bias = bias.then(x.cmp(&y)),
        }
    }
    bias
}

/// Whether a version fits a criterion that may name only its first parts, whatever kind of version it
/// is: `2024` fits `2024-01-31`, and `4` fits `4_a`.
pub fn matches_general(criteria: &str, candidate: &str) -> bool {
    const SNOMED: &str = "http://snomed.info/sct/";
    if criteria.is_empty() || criteria == candidate {
        return true;
    }
    if candidate.is_empty() {
        return false;
    }
    if criteria.starts_with(SNOMED) || candidate.starts_with(SNOMED) {
        let edition = |v: &str| -> Option<(String, Option<String>)> {
            let rest = v.strip_prefix(SNOMED)?;
            let (module, tail) = rest.split_once('/').unwrap_or((rest, ""));
            if !is_digits(module) {
                return None;
            }
            match tail {
                "" => Some((module.into(), None)),
                t => Some((module.into(), Some(t.strip_prefix("version/").filter(|d| !d.is_empty())?.into()))),
            }
        };
        return match (edition(criteria), edition(candidate)) {
            (Some((a, wanted)), Some((b, date))) if a == b => {
                wanted.is_none_or(|w| date.is_some_and(|d| date_matches(&w, &d)))
            }
            _ => false,
        };
    }
    if !is_semver(candidate) && is_date(candidate) {
        return date_matches(criteria, candidate);
    }
    if is_semver(criteria) && is_semver(candidate) {
        return matches(criteria, candidate);
    }
    // A prefix has to end where a part does.
    let separates = |c: Option<char>| c.is_some_and(|c| ".-_/:+".contains(c));
    let rest = candidate.strip_prefix(criteria);
    rest.is_some_and(|r| separates(r.chars().next()) || separates(criteria.chars().next_back()))
}

fn is_digits(s: &str) -> bool {
    !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit())
}

/// Dates written as `2024-01` or `20240131`, perhaps with a time.
fn is_date(version: &str) -> bool {
    let day = version.split('T').next().unwrap_or_default();
    let shape: String = day.chars().map(|c| if c.is_ascii_digit() { '9' } else { c }).collect();
    matches!(shape.as_str(), "9999-99" | "999999" | "9999-99-99" | "99999999" | "9999-9999" | "999999-99")
}

fn date_matches(criteria: &str, candidate: &str) -> bool {
    let parts = |date: &str| -> Vec<String> {
        let day = date.split('T').next().unwrap_or_default();
        let spaced = match day.len() {
            6 | 8 if is_digits(day) => {
                let last = if day.len() == 8 { format!("-{}", &day[6..]) } else { String::new() };
                format!("{}-{}{last}{}", &day[..4], &day[4..6], &date[day.len()..])
            }
            _ => date.to_string(),
        };
        spaced.split(['-', 'T', ':']).map(str::to_string).collect()
    };
    parts(candidate).starts_with(&parts(criteria))
}

/// The versions that a guide can be said to be for.
pub const SUPPORTED: [&str; 8] = ["1.0.2", "1.4.0", "3.0.2", "4.0.1", "4.1.0", "4.3.0", "5.0.0", "6.0.0"];

/// The core package that Java loads for a version of FHIR, as `id#version`. It is the current one of the
/// release, whatever the patch and label say: all of R6 is validated with one build of it.
pub fn core_package(version: &str) -> Option<&'static str> {
    parse(fix_special(version), true)?;
    Release::of(version).map(Release::core_package)
}

/// Whether Java takes a version in front of a guide, as in `[4.0.1]profile.json`.
pub fn is_supported(version: &str) -> bool {
    SUPPORTED.contains(&core_of(version))
}

/// Whether a package id (optionally `id#version`) is one of the FHIR core packages.
pub fn is_core_package(id: &str) -> bool {
    matches!(
        id.split('#').next().unwrap_or(id),
        "hl7.fhir.core"
            | "hl7.fhir.r2.core"
            | "hl7.fhir.r2b.core"
            | "hl7.fhir.r3.core"
            | "hl7.fhir.r4.core"
            | "hl7.fhir.r4b.core"
            | "hl7.fhir.r5.core"
            | "hl7.fhir.r6.core"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_range_of_versions_has_both_ends() {
        let applies = |a, b| applies(Some(a), Some(b), "4.0.1");
        assert_eq!(applies("3.0", "4.0"), Ok(true));
        assert_eq!(applies("4.0.1", ""), Ok(true));
        assert_eq!(applies("4.3", ""), Ok(false));
        assert_eq!(applies("1.0", "3.0"), Ok(false));
        assert_eq!(applies("x", ""), Err("Invalid criteria version: 'x\"".into()));
        assert_eq!(applies("", "x"), Err("Invalid candidate version: 'x'".into()));
    }

    #[test]
    fn orders_versions() {
        let less = |a, b| {
            assert_eq!(compare_resource_versions(Some(a), Some(b)), Ordering::Less, "{a} {b}")
        };
        less("4.0.1", "4.0.10");
        less("5.0.0-ballot", "5.0.0");
        less("9", "10");
        less("v2", "v10");
        less("2019-01", "2020-01");
        assert_eq!(compare_resource_versions(None, Some("1")), Ordering::Less);
    }

    #[test]
    fn chooses_the_core_package_of_a_release() {
        for v in ["6.0", "6.0.0", "6.0.0-ballot2", "6.0.0-cibuild", "r6", "R6"] {
            assert_eq!(core_package(v), Some("hl7.fhir.r6.core#6.0.0-snapshot1"), "{v}");
        }
        let early = [("4.0.0", Release::R4), ("3.3.0", Release::R4), ("3.5.0", Release::R4), ("4.1.0", Release::R4B), ("4.5.0", Release::R5)];
        for (v, release) in early {
            assert_eq!((Release::of(v), core_package(v)), (Some(release), Some(release.core_package())), "{v}");
        }
        assert_eq!(["4.2.0", "4.4.0", "4.6.0"].map(Release::of), [None; 3]);
        for v in ["6", "6.1.0", "6.x", "current", ""] {
            assert_eq!(core_package(v), None, "{v}");
        }
    }

    #[test]
    fn names_the_versions_that_a_guide_can_be_for() {
        assert!(["R4", "4.0.1", "4.1.0", "5.0.0-cibuild", "R6"].iter().all(|v| is_supported(v)));
        assert!(!["4.0", "5.0", "4.0.0", "3.0.1", "", "4"].iter().any(|v| is_supported(v)));
    }

    #[test]
    fn matches_criteria() {
        assert!(matches("4.0.x", "4.0.1") && matches("4.0?", "4.0.1") && matches("R4", "4.0.1"));
        assert!(!matches("4.0", "4.0.1") && !matches("4.0.x", "4.3.0"));
        assert!(!is_semver("4") && !is_semver("04.0.1") && is_semver("4.0"));
        assert_eq!(maj_min_patch("4.0-cibuild").as_deref(), Some("4.0.0"));
        // What is behind the first sign is not looked at.
        assert_eq!(maj_min("0.1.0-snapshot1 ").as_deref(), Some("0.1"));
        assert_eq!(maj_min_patch("4.0.1-").as_deref(), Some("4.0.1"));
        assert_eq!(maj_min("4.x").as_deref(), Some("4.x"));
        assert!(maj_min("4.0.1 ").is_none() && maj_min_patch("4.x").is_none());
    }

    #[test]
    fn says_why_something_is_not_a_version() {
        let why = |v| read(v, false).unwrap_err();
        assert_eq!(why("x"), "Expected numeric identifier at position 0");
        assert_eq!(why("4"), "Expected '.' after major version at position 1");
        assert_eq!(why("04.0"), "Expected '.' after major version at position 1");
        assert_eq!(why("4.0.1.2"), "Unexpected characters at position 5: \".2\"");
        assert_eq!(why("4.0.1-a."), "Unexpected characters at position 7: \".\"");
        assert_eq!(why("4.0.1-007"), "Alphanumeric identifier must contain at least one non-digit at position 6");
        assert_eq!(why("4.0.1-"), "Expected alphanumeric identifier at position 6");
        assert!(read("4.0.1+007", false).is_ok() && read("4.x.x", true).is_ok() && read("4.x.1", true).is_err());
    }

    #[test]
    fn matches_whole_parts_of_any_version() {
        assert!(matches_general("2026-12", "2026-12-01") && matches_general("2026", "20261201"));
        assert!(!matches_general("2026-1", "2026-12-01") && !matches_general("4", "41") && matches_general("4", "4_a"));
        let edition = |v: &str| format!("http://snomed.info/sct/900000000000207008{v}");
        assert!(matches_general(&edition(""), &edition("/version/20240101")));
        assert!(matches_general(&edition("/version/2024"), &edition("/version/20240101")));
        assert!(!matches_general(&edition("/version/2024010"), &edition("/version/20240101")));
    }
}
