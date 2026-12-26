//! Text rules that Java applies to values.

use crate::characters::unit;
use crate::fhirpath::text::{days_in_month, digit};
pub use crate::fhirpath::text::{capitalize, is_absolute_url, is_integer, is_whitespace, uncapitalize, ParseNumber};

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

/// `Base64Util.isValidBase64`, which only counts characters.
// JAVA-BUG(base64-with-padding-inside): letters and digits of any script count, padding in any place too, and what does not count is
// passed over. Right would be the letters of base64 only, in groups of four, with padding at the end.
pub fn is_base64(s: &str) -> bool {
    let counts = |c: &char| unit::is_letter_or_digit(*c) || matches!(c, '/' | '=' | '+');
    s.chars().filter(|c| !is_whitespace(*c)).filter(counts).count() % 4 == 0
}

/// `Base64Util.countBase64DecodedBytes`, which reads as Apache's codec does: the letters for addresses too, other
/// characters are passed over, and the first `=` is the end.
pub fn base64_size(s: &str) -> usize {
    let letters = |b: &u8| b.is_ascii_alphanumeric() || b"+/-_".contains(b);
    s.bytes().take_while(|b| *b != b'=').filter(letters).count() * 3 / 4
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
    let groups: Vec<&str> = crate::budget::collect(s.split('-'));
    let lengths = [8, 4, 4, 4, 12];
    groups.len() == 5
        && groups.iter().zip(lengths).all(|(g, n)| g.len() == n && g.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')))
}

/// `OIDUtilities.isValidOID`
pub fn is_oid(s: &str) -> bool {
    // Java's `split` leaves out what is empty at the end.
    let arcs: Vec<&str> = crate::budget::collect(s.trim_end_matches('.').split('.'));
    let is_arc = |a: &&str| {
        !a.is_empty() && a.bytes().all(|b| b.is_ascii_digit()) && (*a == "0" || !a.starts_with('0'))
    };
    arcs.len() >= 2 && matches!(arcs[0], "0" | "1" | "2") && arcs.iter().all(is_arc)
}

/// `Utilities.isLong`
pub fn is_long(s: &str) -> bool {
    // Java takes some numbers of 19 and 20 digits that do not fit, and then fails to read them.
    !s.starts_with('+') && s.parse_number::<i64>().is_ok()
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
        // JAVA-BUG(sign-that-is-no-number): a sign alone counts as a number. Right would be an error of syntax.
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
        // JAVA-BUG(tag-at-the-end-of-a-text): right would be to accept a tag also if no other `<` follows.
        // What is behind the next `<` is not looked at again and again.
        let Some(next) = rest.find('<') else { break };
        if rest[..next].find('>').is_some_and(|end| is_tag(&rest[..end])) {
            return true;
        }
    }
    false
}

fn is_tag(content: &str) -> bool {
    let name_end = content.find(|c: char| !(unit::is_letter_or_digit(c) || c == '_')).unwrap_or(content.len());
    content.starts_with(unit::is_letter) && content[name_end..].chars().next().is_none_or(unit::is_whitespace)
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

/// The names and values of a query as `URLEncodedUtils` reads them: parts without a name do not count, and a name can be
/// without a value.
pub fn query_pairs(query: &str) -> Vec<(Vec<u8>, Option<Vec<u8>>)> {
    let pair = |part: &str| {
        let (name, value) = part.split_once('=').map_or((part, None), |(n, v)| (n, Some(v)));
        let name = token(name);
        (!name.is_empty()).then(|| (decode_field(&name), value.map(|v| decode_field(&token(v)))))
    };
    crate::budget::collect(query.split(['&', ';']).filter_map(pair))
}

/// Text without white space at the ends, and with one space for that between.
fn token(text: &str) -> String {
    text.split([' ', '\t', '\r', '\n']).filter(|w| !w.is_empty()).collect::<Vec<_>>().join(" ")
}

/// Text of a query without its escapes. What is no escape stays, all three characters of it, and of other characters only the last byte does.
fn decode_field(text: &str) -> Vec<u8> {
    let units: Vec<u16> = text.encode_utf16().collect();
    let digit = |at: usize| {
        let c = char::from_u32(u32::from(*units.get(at)?))?;
        // The letters of full width count in Java, too.
        let letter = char::from_u32((c as u32).wrapping_sub(0xfee0)).filter(char::is_ascii_alphabetic).unwrap_or(c);
        crate::fhirpath::text::digit(c).or_else(|| letter.to_digit(16))
    };
    let (mut out, mut i) = (Vec::with_capacity(units.len()), 0);
    while i < units.len() {
        let is_escape = units[i] == u16::from(b'%') && i + 2 < units.len();
        if is_escape {
            match digit(i + 1).zip(digit(i + 2)) {
                Some((high, low)) => out.push((high * 16 + low) as u8),
                None => out.extend(units[i..i + 3].iter().map(|c| *c as u8)),
            }
        } else {
            out.push(if units[i] == u16::from(b'+') { b' ' } else { units[i] as u8 });
        }
        i += if is_escape { 3 } else { 1 };
    }
    out
}

/// Nanoseconds since 1970, for a date and time with an offset as `OffsetDateTime` reads it.
pub fn instant(text: &str) -> Option<i128> {
    let (year, text) = year_of(text)?;
    let number = |s: Option<&str>, low: i64, high: i64| {
        let s = s.filter(|s| s.bytes().all(|b| b.is_ascii_digit()))?;
        s.parse::<i64>().ok().filter(|n| (low..=high).contains(n))
    };
    let mark = |at: usize, allowed: &str| text.get(at..at + 1).is_some_and(|c| allowed.contains(c));
    let (month, day) = (number(text.get(1..3), 1, 12)?, number(text.get(4..6), 1, 31)?);
    if !(mark(0, "-") && mark(3, "-") && mark(6, "Tt") && mark(9, ":")) || day > days_in_month(year, month) {
        return None;
    }
    let (hour, minute) = (number(text.get(7..9), 0, 23)?, number(text.get(10..12), 0, 59)?);
    let mut rest = &text[12..];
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
            let parts: Vec<&str> = crate::budget::collect(rest.strip_prefix(['+', '-'])?.split(':'));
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

/// The year that a date begins with, and what follows it. More than four digits need a sign, and fewer are none.
fn year_of(text: &str) -> Option<(i64, &str)> {
    let (sign, digits) = match text.as_bytes().first()? {
        b'+' => (1, &text[1..]),
        b'-' => (-1, &text[1..]),
        _ => (0, text),
    };
    let count = digits.bytes().take_while(u8::is_ascii_digit).count();
    let is_count = match sign {
        0 => count == 4,
        1 => (5..=10).contains(&count),
        _ => (4..=10).contains(&count),
    };
    let year = digits[..count].parse::<i64>().ok().filter(|y| is_count && *y <= 999_999_999 && (sign >= 0 || *y != 0))?;
    Some((if sign < 0 { -year } else { year }, &digits[count..]))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_queries_and_times_as_java_does() {
        let pairs = |q| query_pairs(q).into_iter().map(|(n, v)| (String::from_utf8(n).unwrap(), v.map(|v| String::from_utf8(v).unwrap())));
        let made = |q| pairs(q).collect::<Vec<_>>();
        assert_eq!(made("a=b;c=%64&&=x& e  f =%zz"), [("a", "b"), ("c", "d"), ("e f", "%zz")].map(|(n, v)| (n.into(), Some(v.into()))));
        assert_eq!(made("a"), [("a".into(), None)]);
        assert_eq!(made("a=%%3D"), [("a".into(), Some("%%3D".into()))]);
        assert_eq!(instant("+02020-01-01T10:00:00Z"), instant("2020-01-01T10:00:00Z"));
        assert!(instant("-0001-01-01T10:00:00Z") < instant("0000-01-01T10:00:00Z"));
        for bad in ["+2020-01-01T10:00:00Z", "12020-01-01T10:00:00Z", "-0000-01-01T10:00:00Z", "+1000000000-01-01T10:00:00Z", "", "+"] {
            assert_eq!(instant(bad), None);
        }
    }

    /// What Java's `OffsetDateTime` says.
    #[test]
    fn reads_moments_as_java_does() {
        let java = [
            ("0000-01-01T00:00:00Z", Some(-62_167_219_200_000_000_000)),
            ("9999-12-31T23:59:59.999999999Z", Some(253_402_300_799_999_999_999)),
            ("10000-01-01T00:00:00Z", None),
            ("2024-02-29T00:00Z", Some(1_709_164_800_000_000_000)),
            ("2023-02-29T00:00Z", None),
            ("1900-02-28T12:00:00Z", Some(-2_203_934_400_000_000_000)),
            ("1900-02-29T12:00:00Z", None),
            ("2000-02-29T12:00:00Z", Some(951_825_600_000_000_000)),
            ("1899-12-31T00:00:00Z", Some(-2_209_075_200_000_000_000)),
            ("2100-03-01T00:00:00Z", Some(4_107_542_400_000_000_000)),
            ("2024-03-01T00:00:01Z", Some(1_709_251_201_000_000_000)),
            ("2024-01-31T10:20:30.5Z", Some(1_706_696_430_500_000_000)),
            ("2024-01-32T10:20:30Z", None),
            ("2024-04-31T10:20:30Z", None),
            ("2024-13-01T10:20:30Z", None),
            ("2024-00-10T10:20:30Z", None),
            ("2024-10-00T10:20:30Z", None),
            ("2024-06-15T24:00:00Z", None),
            ("2024-06-15T23:60:00Z", None),
            ("2024-06-15T23:59:60Z", None),
            ("2024-06-15T23:59:61Z", None),
            ("2024-06-15t23:59:59z", Some(1_718_495_999_000_000_000)),
            ("2024-06-15T23:59:59.1234567891Z", None),
            ("2024-06-15T23:59:59.Z", Some(1_718_495_999_000_000_000)),
            ("2024-06-15T01:02:03+01:00", Some(1_718_409_723_000_000_000)),
            ("2024-06-15T01:02:03-11:30", Some(1_718_454_723_000_000_000)),
            ("2024-06-15T01:02:03+18:00", Some(1_718_348_523_000_000_000)),
            ("2024-06-15T01:02:03+18:01", None),
            ("2024-06-15T01:02:03-19:00", None),
            ("2024-06-15T01:02:03+17:59:59", Some(1_718_348_524_000_000_000)),
            ("2024-06-15T01:02:03+18:00:01", None),
            ("2024-06-15T01:02:03+01:60", None),
            ("2024-06-15T01:02:03+05", Some(1_718_395_323_000_000_000)),
            ("2024-06-15T01:02:03+0530", None),
            ("2024-06-15T01:02:03", None),
            ("2024/06-15T01:02:03Z", None),
            ("2024-06/15T01:02:03Z", None),
            ("2024-06-15 01:02:03Z", None),
            ("2024-06-15T01.02:03Z", None),
            ("2024-0a-15T01:02:03Z", None),
            ("2024-06-1aT01:02:03Z", None),
            ("a024-06-15T01:02:03Z", None),
            ("2024-06-15T01:02:0aZ", None),
            ("2024-06-15T1a:02:03Z", None),
        ];
        for (text, nanos) in java {
            assert_eq!(instant(text), nanos, "{text}");
        }
    }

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
        assert!(has_html_tag("<a\u{2003}b>x<") && !has_html_tag("<a\u{a0}b>x<") && !has_html_tag("<a²>x<"));
        assert_eq!(unmatched_direction("a\u{2066}b\u{2069}"), None);
        let text = "Unicode Character LRI at index 1 has no terminating match (preceding text = 'a')";
        assert_eq!(unmatched_direction("a\u{2066}b").as_deref(), Some(text));
    }

    /// The sizes that Java gives for tests/found/odd-R4/base64-0.json.
    #[test]
    fn counts_bytes_of_base64_as_java_does() {
        let sizes = [
            ("QUJD", 3), ("QUI=", 2), ("QQ==", 1), ("QQ==QQ==", 1), ("QQ=Q", 1), ("=QUJ", 0), ("====", 0),
            ("QUJD====", 3), ("QUJD-_-_", 6), ("-_-_", 3), ("----", 3), ("QUJDRA", 4), ("QUJDR", 3), ("Q", 0),
            ("Q===", 0), ("QU==Q", 1), ("QUJD RA==", 4), (" QUJD ", 3), ("QUJD\nQUJD", 6), ("QU\tJD", 3),
            ("Q!U@J#D$", 3), ("!!!!", 0), ("QUJD\u{e9}", 3), ("QUJD\u{e9}\u{e9}", 3), ("QUJ\u{e9}D", 3),
            ("\u{e9}\u{e9}\u{e9}=", 0), ("ABC\u{b2}", 2), ("ABC\u{bd}", 2), ("ABC\u{2167}", 2), ("ABC\u{663}", 2),
            ("ABC\u{ff21}", 2), ("ABC\u{1d400}", 2), ("AB\u{1d400}", 1), ("QUJD\u{1f600}", 3), ("ABC\u{aa}", 2),
            ("ABC\u{4e00}", 2), ("QUJD\u{a0}", 3), ("QUJD\u{2003}", 3), ("QUJD\u{200b}", 3), ("QUJD\u{301}", 3),
            ("AB\u{915}\u{93e}", 1), ("////", 3), ("++++", 3), ("QUJDQUJDQUJD=QUJDQUJ", 9), ("data:QUJD", 6),
            ("Q.U.J.D", 3), ("QUJD,QUJD", 6),
        ];
        for (text, size) in sizes {
            assert_eq!(base64_size(text), size, "{text}");
        }
    }

    #[test]
    fn decodes_base64_as_java_does() {
        assert_eq!(decode_base64("aGk=").unwrap(), b"hi");
        assert_eq!(decode_base64("a*").unwrap_err(), "Illegal base64 character 2a");
        let short = "Input byte[] should at least have 2 bytes for base64 bytes";
        assert_eq!(decode_base64("a").unwrap_err(), short);
        assert!(is_base64("aGk=") && !is_base64("aGk"));
        assert!(is_base64("QQ==QQ==") && is_base64("éééé") && is_base64("QUJD-_-_") && !is_base64("QUJDRA"));
        assert!(!is_base64("ABC\u{b2}") && !is_base64("ABC\u{1d400}"));
    }
}
