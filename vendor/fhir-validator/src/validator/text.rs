//! Text rules that Java applies to values.

use crate::fhirpath::text::{days_in_month, digit};
pub use crate::fhirpath::text::{capitalize, is_absolute_url, is_integer, is_whitespace, uncapitalize};

/// `Utilities.isToken`
pub fn is_token(s: &str) -> bool {
    let rest = |b: u8| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'[' | b']');
    s.starts_with(|c: char| c.is_ascii_alphabetic()) && s.bytes().skip(1).all(rest)
}

/// Whether text is a URI with a scheme, by the validator's own rule.
pub fn is_absolute(uri: &str) -> bool {
    match uri.split_once(':') {
        Some(("file", rest)) => rest.starts_with('/') || rest.contains(':'),
        Some((scheme, _)) => is_token(scheme),
        None => false,
    }
}

/// FHIR's rule for ids: 1 to 64 letters, digits, `-` and `.`.
pub fn is_valid_id(id: &str) -> bool {
    let allowed = |b: u8| b.is_ascii_alphanumeric() || b == b'-' || b == b'.';
    (1..=64).contains(&id.len()) && id.bytes().all(allowed)
}

/// Length as Java counts it.
pub fn length(s: &str) -> usize {
    s.encode_utf16().count()
}

/// A Java list or set as `toString` writes it.
pub fn java_list<S: AsRef<str>>(items: &[S]) -> String {
    let items: Vec<&str> = items.iter().map(AsRef::as_ref).collect();
    format!("[{}]", items.join(", "))
}

/// Joins texts, with ` and ` or the like before the last.
pub fn join_with_last(items: &[String], last: &str) -> String {
    match items {
        [first @ .., end] if !first.is_empty() => format!("{}{last}{end}", first.join(", ")),
        items => items.concat(),
    }
}

/// Codes as `system#code`, for messages about several.
pub fn join_codes(codings: &[&crate::terminology::model::Coding]) -> String {
    let part = |s: &Option<String>| s.clone().unwrap_or_else(|| "null".into());
    codings.iter().map(|c| format!("{}#{}", part(&c.system), part(&c.code))).collect::<Vec<_>>().join(", ")
}

/// `StringUtils.isBlank`, which does not count spaces that keep words together.
pub fn is_blank(s: &str) -> bool {
    let is_space = |c: char| match c {
        '\u{1c}'..='\u{1f}' => true,
        '\u{85}' | '\u{a0}' | '\u{2007}' | '\u{202f}' => false,
        c => is_whitespace(c),
    };
    s.chars().all(is_space)
}

/// `Utilities.noString`
pub fn is_empty(s: Option<&str>) -> bool {
    s.is_none_or(str::is_empty)
}

/// Decodes `%` followed by two digits, leaving anything else alone.
pub fn percent_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let digit = |i: usize| (*bytes.get(i)? as char).to_digit(16);
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        match (bytes[i], digit(i + 1), digit(i + 2)) {
            (b'%', Some(h), Some(l)) => {
                out.push((h * 16 + l) as u8);
                i += 3;
            }
            (b, ..) => {
                out.push(b);
                i += 1;
            }
        }
    }
    crate::utf8::decode(&out).into_owned()
}

/// Java's test of base64 content, which only counts characters.
pub fn is_base64(s: &str) -> bool {
    let counts = |c: &char| c.is_alphanumeric() || matches!(c, '/' | '=' | '+');
    s.chars().filter(|c| !is_whitespace(*c)).filter(counts).count() % 4 == 0
}

/// What is wrong with a MIME type.
pub fn mime_type_problem(s: &str) -> Option<&'static str> {
    use crate::fhirpath::regex::Pattern;
    const VALID: &str = r"^(\w+|\*)/([\w-+]+|\*)((;\s*(\w+)=\s*(\S+))?)$";
    let valid = Pattern::new(VALID).is_ok_and(|p| p.matches(s) == Ok(true));
    (!valid).then_some("Mime type invalid")
}

/// `UUIDUtilities.isValidUUID`
pub fn is_uuid(s: &str) -> bool {
    let groups: Vec<&str> = s.split('-').collect();
    let lengths = [8, 4, 4, 4, 12];
    groups.len() == 5
        && groups.iter().zip(lengths).all(|(g, n)| g.len() == n && g.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')))
}

/// `OIDUtilities.isValidOID`
pub fn is_oid(s: &str) -> bool {
    // Java's `split` leaves out what is empty at the end.
    let arcs: Vec<&str> = s.trim_end_matches('.').split('.').collect();
    let is_arc = |a: &&str| {
        !a.is_empty() && a.bytes().all(|b| b.is_ascii_digit()) && (*a == "0" || !a.starts_with('0'))
    };
    arcs.len() >= 2 && matches!(arcs[0], "0" | "1" | "2") && arcs.iter().all(is_arc)
}

/// `Utilities.isLong`
pub fn is_long(s: &str) -> bool {
    // Java takes some numbers of 19 and 20 digits that do not fit, and then fails to read them.
    !s.starts_with('+') && s.parse::<i64>().is_ok()
}

/// What is wrong with the text of a decimal.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DecimalProblem {
    Syntax,
    /// More digits than can be relied on.
    Range,
}

/// `Utilities.checkDecimal`, with exponents allowed and leading zeros not.
pub fn decimal_problem(s: &str) -> Option<DecimalProblem> {
    let unsigned = s.strip_prefix(['-', '+']).unwrap_or(s);
    if unsigned.is_empty() && !s.is_empty() {
        // Java does not notice that a sign alone is no number.
        return None;
    }
    if unsigned.len() > 1 && unsigned.starts_with('0') && !unsigned.starts_with("0.") || s.ends_with('.') {
        return Some(DecimalProblem::Syntax);
    }
    let (number, exponent) = match unsigned.split_once(['e', 'E']) {
        Some((n, e)) => (n, Some(e.strip_prefix(['-', '+']).unwrap_or(e))),
        None => (unsigned, None),
    };
    let (whole, fraction) = number.split_once('.').map_or((number, None), |(w, f)| (w, Some(f)));
    let digits = |s: &str| s.chars().all(|c| digit(c).is_some());
    let ok = !whole.is_empty()
        && digits(whole)
        && fraction.is_none_or(digits)
        && exponent.is_none_or(|e| !e.is_empty() && digits(e));
    if !ok {
        return Some(DecimalProblem::Syntax);
    }
    let long = whole.len() + fraction.map_or(0, str::len) > 18 || exponent.is_some_and(|e| e.len() > 4);
    long.then_some(DecimalProblem::Range)
}

/// Whether text has something that looks like an HTML tag.
pub fn has_html_tag(s: &str) -> bool {
    let mut rest = s;
    while let Some((_, after)) = rest.split_once('<') {
        rest = after;
        // Java only accepts a tag if another `<` follows.
        let (Some(end), Some(next)) = (rest.find('>'), rest.find('<')) else { continue };
        if end < next && is_tag(&rest[..end]) {
            return true;
        }
    }
    false
}

fn is_tag(content: &str) -> bool {
    let name_end = content.find(|c: char| !(c.is_alphanumeric() || c == '_')).unwrap_or(content.len());
    content.starts_with(char::is_alphabetic)
        && content[name_end..].chars().next().is_none_or(char::is_whitespace)
}

/// Characters that control the direction of text, with their names.
const DIRECTIONS: [(char, &str); 13] = [
    ('\u{202a}', "LRE"),
    ('\u{202b}', "RLE"),
    ('\u{202c}', "PDF"),
    ('\u{202d}', "LRO"),
    ('\u{202e}', "RLO"),
    ('\u{2066}', "LRI"),
    ('\u{2067}', "RLI"),
    ('\u{2068}', "FSI"),
    ('\u{2069}', "PDI"),
    ('\u{200e}', "LRM"),
    ('\u{200f}', "RLM"),
    ('\u{061c}', "ALM"),
    ('\n', "PARA"),
];

fn direction(c: char) -> Option<&'static str> {
    DIRECTIONS.iter().find(|(d, _)| *d == c).map(|(_, name)| *name)
}

pub fn has_directions(s: &str) -> bool {
    s.chars().any(|c| direction(c).is_some())
}

/// Shows direction characters by name.
pub fn show_directions(s: &str) -> String {
    s.chars().map(|c| direction(c).map_or_else(|| c.to_string(), |n| format!("|{n}|"))).collect()
}

/// `UnicodeUtilities.checkUnicodeWellFormed`: describes a direction character that is not ended.
pub fn unmatched_direction(s: &str) -> Option<String> {
    let units: Vec<u16> = s.encode_utf16().collect();
    let mut open: Vec<(&str, usize)> = Vec::new();
    let is = |name: &str, set: &[&str]| set.contains(&name);
    const EMBEDDINGS: &[&str] = &["LRE", "RLE", "LRO", "RLO", "LRM", "RLM", "ALM"];
    const ISOLATES: &[&str] = &["LRI", "RLI", "FSI"];
    for (i, u) in units.iter().enumerate() {
        let Some(name) = char::from_u32(u32::from(*u)).and_then(direction) else { continue };
        match name {
            "PARA" => open.clear(),
            "PDF" => {
                if open.last().is_some_and(|(n, _)| is(n, EMBEDDINGS)) {
                    open.pop();
                }
            }
            "PDI" => {
                if let Some(at) = open.iter().rposition(|(n, _)| is(n, ISOLATES)) {
                    open.truncate(at);
                }
            }
            // Java accepts these two without looking for their end.
            "LRE" | "RLE" => {}
            name => open.push((name, i)),
        }
    }
    let (name, i) = open.last()?;
    let before = String::from_utf16_lossy(&units[if *i < 5 { 0 } else { i - 5 }..*i]);
    let before = if *i == 0 { String::new() } else { format!(" (preceding text = '{before}')") };
    Some(format!("Unicode Character {name} at index {i} has no terminating match{before}"))
}

/// Java's strict base64 decoder, with its messages. Whitespace is ignored.
pub fn decode_base64(s: &str) -> Result<Vec<u8>, String> {
    let is_skipped = |c: &char| matches!(c, ' ' | '\t'..='\r');
    if !s.contains(|c| is_skipped(&c)) {
        return crate::fhirpath::text::decode_base64(s, false);
    }
    // Java copies what is left, and then no character outside ASCII is taken for another.
    let kept = s.chars().filter(|c| !is_skipped(c));
    let bytes: Vec<u8> = kept.map(|c| if c.is_ascii() { c as u8 } else { b'?' }).collect();
    crate::fhirpath::text::decode_base64_bytes(&bytes, false)
}

/// Decodes base64 as Apache's codec does: it skips other characters, and stops at the first `=`.
pub fn decode_loosely(text: &str) -> Vec<u8> {
    crate::signatures::jose::decode(text.split('=').next().unwrap_or(text))
}

/// `Base64.isBase64` of Java's utilities, which looks at the low byte of each character.
pub fn may_be_base64(s: &str) -> bool {
    let allowed = |b: u8| b.is_ascii_alphanumeric() || b"+-/_=\t\n\r ".contains(&b);
    s.encode_utf16().all(|c| allowed(c as u8))
}

/// Nanoseconds since 1970, for a date and time with an offset as `OffsetDateTime` reads it.
pub fn instant(text: &str) -> Option<i128> {
    let number = |s: Option<&str>, low: i64, high: i64| {
        let s = s.filter(|s| s.bytes().all(|b| b.is_ascii_digit()))?;
        s.parse::<i64>().ok().filter(|n| (low..=high).contains(n))
    };
    let mark = |at: usize, allowed: &str| text.get(at..at + 1).is_some_and(|c| allowed.contains(c));
    let (year, month, day) = (number(text.get(0..4), 0, 9999)?, number(text.get(5..7), 1, 12)?, number(text.get(8..10), 1, 31)?);
    if !(mark(4, "-") && mark(7, "-") && mark(10, "Tt") && mark(13, ":")) || day > days_in_month(year, month) {
        return None;
    }
    let (hour, minute) = (number(text.get(11..13), 0, 23)?, number(text.get(14..16), 0, 59)?);
    let mut rest = &text[16..];
    let (mut second, mut nanos) = (0, 0);
    if let Some(after) = rest.strip_prefix(':') {
        second = number(after.get(0..2), 0, 59)?;
        rest = &after[2..];
        if let Some(after) = rest.strip_prefix('.') {
            let digits = after.bytes().take_while(u8::is_ascii_digit).count();
            if digits > 9 {
                return None;
            }
            nanos = format!("{:0<9}", &after[..digits]).parse().ok()?;
            rest = &after[digits..];
        }
    }
    let offset = match rest {
        "Z" | "z" => 0,
        _ => {
            let sign = if rest.starts_with('-') { -1 } else { 1 };
            let parts: Vec<&str> = rest.strip_prefix(['+', '-'])?.split(':').collect();
            let two = |s: &&str| if s.len() == 2 { number(Some(s), 0, 59) } else { None };
            let parts: Vec<i64> = parts.iter().map(two).collect::<Option<_>>()?;
            let seconds = match parts[..] {
                [h] => h * 3600,
                [h, m] => h * 3600 + m * 60,
                [h, m, s] => h * 3600 + m * 60 + s,
                _ => return None,
            };
            if seconds > 18 * 3600 {
                return None;
            }
            sign * seconds
        }
    };
    // Days since 1970, counting years from March.
    let (y, m) = if month > 2 { (year, month - 3) } else { (year - 1, month + 9) };
    let days = 365 * y + y.div_euclid(4) - y.div_euclid(100) + y.div_euclid(400) + (153 * m + 2) / 5 + day - 719_469;
    let seconds = days * 86400 + hour * 3600 + minute * 60 + second - offset;
    Some(i128::from(seconds) * 1_000_000_000 + i128::from(nanos))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn checks_identifiers_and_numbers() {
        assert!(is_oid("1.2.840") && !is_oid("3.2") && !is_oid("1.02") && !is_oid("1."));
        assert!(is_uuid("c757873d-ec9a-4326-a141-556f43239520") && !is_uuid("c757873d"));
        assert_eq!(decimal_problem("1.0e-5"), None);
        assert_eq!(decimal_problem("01"), Some(DecimalProblem::Syntax));
        assert_eq!(decimal_problem("1.0000000000000000001"), Some(DecimalProblem::Range));
        assert!(is_long("9223372036854775807") && !is_long("1.0"));
    }

    #[test]
    fn finds_tags_and_directions() {
        assert!(has_html_tag("a <b>c</b>") && !has_html_tag("a < b > c") && !has_html_tag("<b>"));
        assert_eq!(unmatched_direction("a\u{2066}b\u{2069}"), None);
        let text = "Unicode Character LRI at index 1 has no terminating match (preceding text = 'a')";
        assert_eq!(unmatched_direction("a\u{2066}b").as_deref(), Some(text));
    }

    #[test]
    fn blank_text_has_no_fixed_spaces() {
        assert!(is_blank("") && is_blank(" \t\u{2003}\u{1f}"));
        assert!(!is_blank("\u{a0}") && !is_blank("a"));
    }

    #[test]
    fn decodes_base64_as_java_does() {
        assert_eq!(decode_base64("aGk=").unwrap(), b"hi");
        assert_eq!(decode_base64("a*").unwrap_err(), "Illegal base64 character 2a");
        let short = "Input byte[] should at least have 2 bytes for base64 bytes";
        assert_eq!(decode_base64("a").unwrap_err(), short);
        assert!(is_base64("aGk=") && !is_base64("aGk"));
    }
}
