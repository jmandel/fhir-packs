//! String and number rules from Java's `Utilities` that decide or format FHIRPath results.

use crate::characters::{self, JavaText};
use super::decimal::BigDecimal;

/// Whether the text is a 32-bit integer.
pub fn is_integer(s: &str) -> bool {
    // JAVA-BUG(strings-that-are-converted): a plus sign is refused, which the specification allows for `toInteger`.
    let digits = s.strip_prefix('-').unwrap_or(s);
    // JAVA-BUG(digits-of-other-scripts): digits of any script count. Right would be to take only those of ASCII.
    if digits.is_empty() || digits.chars().count() > 10 || !digits.chars().all(is_digit) {
        return false;
    }
    let limit = if s.starts_with('-') { "2147483648" } else { "2147483647" };
    digits.chars().count() < 10 || digits <= limit
}

pub fn is_decimal(s: &str, allow_exponent: bool, allow_leading_zero: bool) -> bool {
    if s.is_blank() || s.ends_with('.') {
        return false;
    }
    let unsigned = s.strip_prefix(['-', '+']).unwrap_or(s);
    if !allow_leading_zero && unsigned.len() > 1 && unsigned.starts_with('0') {
        if !unsigned.starts_with("0.") {
            return false;
        }
    }
    let (mut period, mut exponent, mut sign, mut digits) = (false, false, false, false);
    for c in s.chars() {
        match c {
            '.' if !digits || period || exponent => return false,
            '.' => period = true,
            '-' | '+' if digits || sign => return false,
            '-' | '+' => sign = true,
            // JAVA-BUG(strings-that-are-converted): `toDecimal` takes an exponent, which its format does not have.
            'e' | 'E' if !digits || exponent || !allow_exponent => return false,
            'e' | 'E' => (exponent, sign, digits) = (true, false, false),
            c if is_digit(c) => digits = true,
            _ => return false,
        }
    }
    digits || !exponent
}

pub fn capitalize(s: &str) -> String {
    let mut chars = s.chars();
    chars.next().map(|c| c.to_uppercase().chain(chars).collect()).unwrap_or_default()
}

pub fn uncapitalize(s: &str) -> String {
    let mut chars = s.chars();
    chars.next().map(|c| c.to_lowercase().chain(chars).collect()).unwrap_or_default()
}

pub fn is_absolute_url(s: &str) -> bool {
    let Some((scheme, rest)) = s.split_once(':') else { return false };
    let mut chars = scheme.chars();
    let token = chars.next().is_some_and(|c| c.is_ascii_alphabetic())
        && chars.all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '[' | ']'));
    let known = matches!(scheme, "http" | "https" | "urn");
    (known || token && scheme == scheme.to_lowercase()) && !rest.is_empty() && !rest.contains(' ')
}

/// White space, as `Utilities.isWhitespace` lists it.
pub fn is_whitespace(c: char) -> bool {
    matches!(c, ' ' | '\t'..='\r' | '\u{85}' | '\u{a0}' | '\u{1680}' | '\u{2028}' | '\u{2029}')
        || matches!(c, '\u{2000}'..='\u{200a}' | '\u{202f}' | '\u{205f}' | '\u{3000}')
}

fn escape(s: &str, quote: char, out_quote: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '\\' => out += "\\\\",
            '\r' => out += "\\r",
            '\n' => out += "\\n",
            '\t' => out += "\\t",
            ' ' => out.push(' '),
            c if c == quote => out += out_quote,
            c if is_whitespace(c) || c < ' ' => out += &format!("\\u{:04x}", c as u32),
            c => out.push(c),
        }
    }
    out
}

pub fn escape_fhirpath(s: &str) -> String {
    escape(s, '\'', "\\'")
}

pub fn escape_json(s: &str) -> String {
    escape(s, '"', "\\\"")
}

pub fn unescape_json(s: &str) -> Result<String, String> {
    let units: Vec<u16> = crate::units::units(s).collect();
    let mut out: Vec<u16> = Vec::with_capacity(units.len());
    let mut i = 0;
    while i < units.len() {
        if units[i] != u16::from(b'\\') {
            out.push(units[i]);
            i += 1;
            continue;
        }
        i += 1;
        let Some(unit) = units.get(i) else {
            return Err("Unterminated JSON escape at the end of the string".into());
        };
        let c = char::from_u32(u32::from(*unit)).unwrap_or('\u{fffd}');
        out.push(match c {
            '"' | '\\' | '/' => *unit,
            'b' => 8,
            'f' => 12,
            'n' => 10,
            'r' => 13,
            't' => 9,
            'u' => {
                let Some(hex) = units.get(i + 1..i + 5) else {
                    let rest = String::from_utf16_lossy(&units[i..]);
                    return Err(format!("Incomplete JSON escape \\{rest}"));
                };
                let hex = String::from_utf16_lossy(hex);
                i += 4;
                let valid = hex.chars().all(|c| c.is_ascii_hexdigit());
                let parsed = u16::from_str_radix(&hex, 16).ok().filter(|_| valid);
                parsed.ok_or(format!("Invalid JSON escape \\u{hex}"))?
            }
            c => return Err(format!("Unknown JSON escape \\{c}")),
        });
        i += 1;
    }
    Ok(crate::units::text(out))
}

pub fn escape_xml(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

pub fn unescape_xml(s: &str) -> Result<String, String> {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(at) = rest.find('&') {
        out += &rest[..at];
        let Some((entity, after)) = rest[at + 1..].split_once(';') else {
            let length = s.encode_utf16().count();
            return Err(format!("String index out of range: {length}"));
        };
        out.push(match entity {
            "lt" => '<',
            "gt" => '>',
            "amp" => '&',
            "quot" => '"',
            "mu" => 'μ',
            _ => return Err(format!("unknown XML entity \"{entity}\"")),
        });
        rest = after;
    }
    Ok(out + rest)
}

pub fn url_encode(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        match b {
            b if b.is_ascii_alphanumeric() || b"-_.*".contains(&b) => out.push(b as char),
            b' ' => out.push('+'),
            b => out += &format!("%{b:02X}"),
        }
    }
    out
}

pub fn url_decode(s: &str) -> Result<String, String> {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'+' => out.push(b' '),
            b'%' => {
                let Some(hex) = s.get(i + 1..i + 3) else {
                    return Err("URLDecoder: Incomplete trailing escape (%) pattern".into());
                };
                let value = u8::from_str_radix(hex, 16).ok().filter(|_| !hex.starts_with('+'));
                out.push(value.ok_or_else(|| {
                    format!(
                        // Java's text: URLDecoder of the Java machine, with the one of Integer.parseInt.
                        "URLDecoder: Illegal hex characters in escape (%) pattern - Error at index 0 in: \"{hex}\""
                    )
                })?);
                i += 2;
            }
            b => out.push(b),
        }
        i += 1;
    }
    Ok(crate::utf8::decode(&out).into_owned())
}

fn is_markdown_special(c: char) -> bool {
    matches!(c, '*' | '&' | '#' | '[' | '>' | '<' | '`')
}

pub fn escape_markdown(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        if is_markdown_special(c) {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

pub fn unescape_markdown(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        if c != '\\' || !chars.peek().is_some_and(|n| is_markdown_special(*n)) {
            out.push(c);
        }
    }
    out
}

const BASE64: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
const BASE64_URL: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";

fn base64_alphabet(url: bool) -> &'static [u8; 64] {
    if url { BASE64_URL } else { BASE64 }
}

pub fn encode_base64(bytes: &[u8], url: bool) -> String {
    let alphabet = base64_alphabet(url);
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let n = chunk.iter().fold(0u32, |n, b| n << 8 | u32::from(*b)) << (8 * (3 - chunk.len()));
        for i in 0..4 {
            let sextet = (n >> (18 - 6 * i) & 63) as usize;
            out.push(if i <= chunk.len() { alphabet[sextet] as char } else { '=' });
        }
    }
    out
}

/// Encoded content as Java's model writes it: it decodes what it can, in either alphabet, and encodes that anew.
pub fn renew_base64(text: &str) -> String {
    let digit = |b: u8| match b {
        b'-' => Some(62),
        b'_' => Some(63),
        _ => base64_alphabet(false).iter().position(|a| *a == b),
    };
    let digits: Vec<u32> = text.bytes().take_while(|b| *b != b'=').filter_map(digit).map(|d| d as u32).collect();
    let decode = |group: &[u32]| {
        let bits = group.iter().fold(0, |n, d| n << 6 | d) << (6 * (4 - group.len()));
        bits.to_be_bytes()[1..group.len()].to_vec()
    };
    encode_base64(&digits.chunks(4).flat_map(decode).collect::<Vec<u8>>(), false)
}

/// Where the decimal digits of other scripts begin, in Java's version of Unicode.
const DIGITS: [u32; 65] = [
    0x30, 0x660, 0x6f0, 0x7c0, 0x966, 0x9e6, 0xa66, 0xae6, 0xb66, 0xbe6, 0xc66, 0xce6, 0xd66, 0xde6, 0xe50, 0xed0,
    0xf20, 0x1040, 0x1090, 0x17e0, 0x1810, 0x1946, 0x19d0, 0x1a80, 0x1a90, 0x1b50, 0x1bb0, 0x1c40, 0x1c50, 0xa620,
    0xa8d0, 0xa900, 0xa9d0, 0xa9f0, 0xaa50, 0xabf0, 0xff10, 0x104a0, 0x10d30, 0x11066, 0x110f0, 0x11136, 0x111d0,
    0x112f0, 0x11450, 0x114d0, 0x11650, 0x116c0, 0x11730, 0x118e0, 0x11950, 0x11c50, 0x11d50, 0x11da0, 0x16a60,
    0x16b50, 0x1d7ce, 0x1d7d8, 0x1d7e2, 0x1d7ec, 0x1d7f6, 0x1e140, 0x1e2f0, 0x1e950, 0x1fbf0,
];

/// `Character.digit(c, 10)`: Java's numbers can have the digits of any script.
pub fn digit(c: char) -> Option<u32> {
    if c.is_ascii() {
        return c.to_digit(10);
    }
    DIGITS.iter().find(|d| (**d..**d + 10).contains(&(c as u32))).map(|d| c as u32 - d)
}

/// `Character.isDigit`, for what Java has as one unit.
pub fn is_digit(c: char) -> bool {
    c <= '\u{ffff}' && digit(c).is_some()
}

/// A number as `Integer.parseInt` and `Long.parseLong` read it: the digits can be those of any script.
pub trait ParseNumber {
    fn parse_number<T: std::str::FromStr>(&self) -> Result<T, T::Err>;
}

impl ParseNumber for str {
    fn parse_number<T: std::str::FromStr>(&self) -> Result<T, T::Err> {
        if self.is_ascii() {
            return self.parse();
        }
        let plain = |c| digit(c).filter(|_| is_digit(c)).and_then(|d| char::from_digit(d, 10)).unwrap_or(c);
        self.chars().map(plain).collect::<String>().parse()
    }
}

/// `Double.parseDouble`: with a letter for its type at the end, also with the digits of base 16, and with two names.
pub fn parse_double(text: &str) -> Option<f64> {
    let text = text.java_trim();
    let unsigned = text.strip_prefix(['-', '+']).unwrap_or(text);
    let sign = if text.starts_with('-') { -1.0 } else { 1.0 };
    match unsigned {
        "NaN" => return Some(f64::NAN),
        "Infinity" => return Some(sign * f64::INFINITY),
        _ => {}
    }
    let number = unsigned.strip_suffix(['d', 'D', 'f', 'F']).unwrap_or(unsigned);
    if let Some(hex) = number.strip_prefix("0x").or(number.strip_prefix("0X")) {
        return hexadecimal(hex).map(|n| sign * n);
    }
    let is_number = number.bytes().all(|b| b.is_ascii_digit() || b".eE+-".contains(&b)) && !number.starts_with(['-', '+']);
    number.parse().ok().filter(|_| is_number).map(|n: f64| sign * n)
}

/// A number like `1.8p3`, where the exponent is of two.
fn hexadecimal(text: &str) -> Option<f64> {
    let (digits, exponent) = text.split_once(['p', 'P'])?;
    let (whole, fraction) = digits.split_once('.').unwrap_or((digits, ""));
    let exponent = exponent.parse::<i64>().ok()? - 4 * fraction.len() as i64;
    let mut all = whole.chars().chain(fraction.chars()).map(|c| c.to_digit(16)).collect::<Option<Vec<_>>>().filter(|d| !d.is_empty())?.into_iter();
    let (mut n, mut more) = (0u64, 0);
    for d in all.by_ref() {
        // What is behind the first 60 bits only decides how they are rounded.
        if n >> 60 == 0 { n = n << 4 | u64::from(d) } else { (n, more) = (n | u64::from(d != 0), more + 4) }
    }
    let power = i32::try_from((exponent + more).clamp(-5000, 5000)).ok()?;
    Some(n as f64 * 2f64.powi(power / 2) * 2f64.powi(power - power / 2))
}

/// The four digits of an escape in JSON, as `Integer.parseInt` reads them: with a sign, and with digits and wide letters of any script.
pub fn parse_hex(text: &str) -> Result<i32, String> {
    let plain = |c| match c {
        c if c.is_ascii() => c,
        'Ａ'..='Ｚ' | 'ａ'..='ｚ' => char::from_u32(c as u32 - 0xFEE0).unwrap_or(c),
        c => digit(c).filter(|_| is_digit(c)).and_then(|d| char::from_digit(d, 10)).unwrap_or(c),
    };
    let digits: String = text.chars().map(plain).collect();
    i32::from_str_radix(&digits, 16).map_err(|_| format!("For input string: \"{text}\" under radix 16"))
}

/// The bytes of a text in Latin-1, as Java's decoder takes them. Other characters become a question mark.
pub fn latin1(text: &str) -> Vec<u8> {
    text.chars().map(|c| u8::try_from(c).unwrap_or(b'?')).collect()
}

/// Decodes base64 by the rules of `java.util.Base64`, with its error text.
pub fn decode_base64(text: &str, url: bool) -> Result<Vec<u8>, String> {
    decode_base64_bytes(&latin1(text), url)
}

pub fn decode_base64_bytes(bytes: &[u8], url: bool) -> Result<Vec<u8>, String> {
    decode_with(bytes, base64_alphabet(url), false)
}

/// Decodes base64 as `java.util.Base64` does for mail, where other characters are skipped.
pub fn decode_base64_mime(text: &str) -> Result<Vec<u8>, String> {
    decode_with(&latin1(text), base64_alphabet(false), true)
}

fn decode_with(bytes: &[u8], alphabet: &[u8; 64], skips: bool) -> Result<Vec<u8>, String> {
    let value = |b: u8| alphabet.iter().position(|a| *a == b);
    if bytes.len() == 1 && !skips {
        return Err("Input byte[] should at least have 2 bytes for base64 bytes".into());
    }
    let mut out = Vec::with_capacity(bytes.len() * 3 / 4);
    // The bits read so far, and how many characters they came from, in the current group of four.
    let (mut bits, mut read) = (0u32, 0);
    let mut at = 0;
    while at < bytes.len() {
        let b = bytes[at];
        at += 1;
        if b == b'=' {
            let ends = if read == 2 { bytes.get(at) == Some(&b'=') } else { read != 0 };
            if !ends {
                return Err("Input byte array has wrong 4-byte ending unit".into());
            }
            at += usize::from(read == 2);
            break;
        }
        let Some(digit) = value(b) else {
            if skips {
                continue;
            }
            let sign = if b > 0x7f { "-" } else { "" };
            return Err(format!("Illegal base64 character {sign}{:x}", (b as i8).unsigned_abs()));
        };
        bits = bits << 6 | digit as u32;
        read += 1;
        if read == 4 {
            out.extend(&bits.to_be_bytes()[1..]);
            (bits, read) = (0, 0);
        }
    }
    match read {
        1 => return Err("Last unit does not have enough valid bits".into()),
        2 => out.push((bits >> 4) as u8),
        3 => out.extend([(bits >> 10) as u8, (bits >> 2) as u8]),
        _ => {}
    }
    // What is skipped can also follow, and then Java counts one more.
    let wrong = if skips { bytes[at..].iter().position(|b| value(*b).is_some()).map(|n| at + n + 1) } else { (at < bytes.len()).then_some(at) };
    if let Some(at) = wrong {
        return Err(format!("Input byte array has incorrect ending byte at {at}"));
    }
    Ok(out)
}

pub fn days_in_month(year: i64, month: i64) -> i64 {
    match month {
        2 if (year % 4 == 0 && year % 100 != 0) || year % 400 == 0 => 29,
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    }
}

/// Whether the text is a FHIRPath date: `YYYY`, `YYYY-MM` or `YYYY-MM-DD`, and on the calendar.
pub fn is_date(s: &str) -> bool {
    let number = |from: usize, to: usize| {
        let digits = s.get(from..to).filter(|d| d.bytes().all(|b| b.is_ascii_digit()));
        digits.and_then(|d| d.parse::<i64>().ok()).unwrap_or(-1)
    };
    let dash = |at: usize| s.as_bytes().get(at) == Some(&b'-');
    let year = number(0, 4);
    let year_ok = year >= 1;
    let month_ok = || dash(4) && (1..=12).contains(&number(5, 7));
    match s.len() {
        4 => year_ok,
        7 => year_ok && month_ok(),
        10 => {
            let last = days_in_month(year, number(5, 7));
            year_ok && month_ok() && dash(7) && (1..=last).contains(&number(8, 10))
        }
        _ => false,
    }
}

/// Case-insensitive equality, where missing and empty are the same.
pub fn equivalent(a: Option<&str>, b: Option<&str>) -> bool {
    let (a, b) = (a.unwrap_or(""), b.unwrap_or(""));
    // JAVA-BUG(whitespace-in-equivalence): right would be to take any white space as one space.
    a.is_empty() == b.is_empty() && characters::lower(a) == characters::lower(b)
}

/// Equality of numbers once both are rounded to the smaller scale.
pub fn equivalent_numbers(a: Option<&str>, b: Option<&str>) -> bool {
    let (a, b) = (a.unwrap_or(""), b.unwrap_or(""));
    if a.is_empty() || b.is_empty() {
        return a.is_empty() && b.is_empty();
    }
    let parse = |s: &str| BigDecimal::parse(s).filter(|_| is_decimal(s, true, false));
    let (Some(a), Some(b)) = (parse(a), parse(b)) else { return false };
    let scale = a.scale().min(b.scale());
    let round = |d: BigDecimal| {
        if d.scale() == scale {
            return d;
        }
        // Far below the rounding position; rounding digit by digit could take for ever.
        let leading = d.precision() as i64 - d.scale() - 1;
        if leading < -scale - 1 {
            return BigDecimal::zero_at(scale);
        }
        d.round_to(scale)
    };
    round(a) == round(b)
}

/// Adds one to the last digit, whatever characters there are.
fn plus_one(mut digits: Vec<char>) -> Vec<char> {
    for c in digits.iter_mut().rev() {
        if *c != '9' {
            *c = char::from_u32(*c as u32 + 1).unwrap_or(*c);
            return digits;
        }
        *c = '0';
    }
    digits.insert(0, '1');
    digits
}

fn minus_one(value: &str) -> String {
    let mut out: Vec<char> = value.chars().collect();
    for c in out.iter_mut().rev() {
        match c {
            '0' => *c = '9',
            '.' => {}
            c => {
                *c = char::from_u32((*c as u32).wrapping_sub(1)).unwrap_or(*c);
                break;
            }
        }
    }
    out.into_iter().collect()
}

/// Number of digits after the decimal point.
pub fn decimal_places(value: &str) -> usize {
    let mantissa = value.split('e').next().unwrap_or(value);
    mantissa.split_once('.').map_or(0, |(_, fraction)| fraction.len())
}

/// Cuts or pads to `places` decimal places; `down` cuts without rounding.
fn apply_places(value: &str, places: usize, down: bool) -> String {
    let (whole, fraction) = value.split_once('.').unwrap_or((value, ""));
    let mut point = whole.chars().count();
    let digits: Vec<char> = whole.chars().chain(fraction.chars()).collect();
    // Java counts up to a second point, or an exponent. Neither is there in a number.
    let mantissa = value.split('e').next().unwrap_or(value);
    let given = mantissa.split('.').nth(1).map_or(0, |f| f.chars().count());
    let out = if given <= places {
        let zeros = std::iter::repeat_n('0', places - given);
        digits.into_iter().chain(zeros).collect()
    } else {
        let length = digits.len() - (given - places);
        let kept = digits[..length].to_vec();
        if digits[length] >= '5' && !down {
            let rounded = plus_one(kept);
            point += rounded.len() - length;
            rounded
        } else {
            kept
        }
    };
    let text = |c: &[char]| c.iter().collect::<String>();
    if point >= out.len() { text(&out) } else { format!("{}.{}", text(&out[..point]), text(&out[point..])) }
}

/// The least or greatest number that rounds to a decimal, to a number of places. The digits as
/// written carry the precision. `Err` has what cannot be read as an exponent.
pub fn decimal_boundary(value: &str, places: usize, high: bool) -> Result<String, &str> {
    // Java takes the first of either letter, and the later one if there are both.
    let exponent = value.find('e').max(value.find('E'));
    let (mantissa, exponent) = match exponent {
        Some(i) => (&value[..i], i64::from(value[i + 1..].parse::<i32>().map_err(|_| &value[i + 1..])?)),
        None => (value, 0),
    };
    // What is no number at all is treated in the same way, and reported when the result is read.
    Ok(plain_boundary(mantissa, exponent, places, high))
}

fn plain_boundary(mantissa: &str, exponent: i64, places: usize, high: bool) -> String {
    if mantissa.chars().all(|c| matches!(c, '0' | '.' | '-')) {
        let half = format!("0.5{}", "0".repeat(28));
        return if high {
            apply_places(&half, places, false)
        } else {
            // The sign counts as a digit here, as it does in Java.
            apply_places(&format!("-{half}"), places, true)
        };
    }
    match mantissa.strip_prefix('-') {
        // The high boundary of a negative number is the low boundary of its magnitude.
        Some(positive) => format!("-{}", positive_boundary(positive, exponent, places, !high)),
        None => positive_boundary(mantissa, exponent, places, high),
    }
}

fn positive_boundary(value: &str, exponent: i64, places: usize, high: bool) -> String {
    let value = if value.contains('.') { value.to_string() } else { format!("{value}.") };
    let edge = if high { value } else { minus_one(&value) };
    let moved = move_point(&format!("{edge}5{}", "0".repeat(28)), exponent);
    let zeros = moved.len() - moved.trim_start_matches('0').len();
    let zeros = if moved[zeros..].starts_with('.') { zeros.saturating_sub(1) } else { zeros };
    apply_places(&moved[zeros..], places, !high)
}

fn move_point(value: &str, places: i64) -> String {
    if places == 0 {
        return value.to_string();
    }
    let (whole, fraction) = value.split_once('.').unwrap_or((value, ""));
    let mut digits = format!("{whole}{fraction}");
    let mut point = whole.chars().count() as i64 + places;
    if point < 1 {
        digits = "0".repeat((1 - point) as usize) + &digits;
        point = 1;
    }
    let point = point as usize;
    let width = digits.chars().count().max(point + 1);
    let digits = format!("{digits:0<width$}");
    let at = digits.char_indices().nth(point).map_or(digits.len(), |(i, _)| i);
    format!("{}.{}", &digits[..at], &digits[at..])
}

/// The order a `HashSet<String>` iterates in, given the order of insertion.
pub fn hash_order<T: AsRef<str>>(items: Vec<T>) -> Vec<T> {
    if items.len() < 2 {
        return items;
    }
    let mut capacity = 16u32;
    while items.len() as f64 > f64::from(capacity) * 0.75 {
        capacity *= 2;
    }
    let bucket = |s: &str| {
        let hash = s.encode_utf16().fold(0u32, |h, c| h.wrapping_mul(31).wrapping_add(c.into()));
        (hash ^ hash >> 16) & (capacity - 1)
    };
    let mut items = items;
    items.sort_by_key(|s| bucket(s.as_ref()));
    items
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encoded_content_is_renewed() {
        let texts = ["YQ", "YR==", "Y", "=", "YWJj\nZGVm", "YQ==YQ==", "YWI"].map(renew_base64);
        assert_eq!(texts, ["YQ==", "YQ==", "", "", "YWJjZGVm", "YQ==", "YWI="]);
    }

    #[test]
    fn recognises_numbers() {
        assert!(is_integer("-2147483648") && !is_integer("2147483648") && !is_integer("+1"));
        assert!(is_decimal("1.50", false, false) && !is_decimal("01.5", false, false));
        assert!(is_decimal("1e3", true, false) && !is_decimal("1e3", false, false));
        assert!(!is_decimal("1.", true, false) && !is_decimal(".5", true, false));
        assert!(is_decimal("05", false, true) && !is_decimal("--1", true, false));
    }

    #[test]
    fn numbers_can_have_the_digits_of_any_script() {
        assert_eq!(["１２", "-٣", "+5", "１x", "", "\u{1d7ce}"].map(|t| t.parse_number::<i32>().ok()), [Some(12), Some(-3), Some(5), None, None, None]);
        assert!(is_integer("-１") && is_decimal("１.٣", false, false) && !is_integer("\u{1d7ce}") && !is_integer("２１４７４８３６４７"));
        assert_eq!(["００４１", "+041", "00Ｆf", "004g"].map(|t| parse_hex(t).ok()), [Some(0x41), Some(0x41), Some(0xff), None]);
        assert_eq!(parse_hex("００4g").unwrap_err(), "For input string: \"００4g\" under radix 16");
    }

    #[test]
    fn escapes_and_unescapes() {
        assert_eq!(escape_fhirpath("a'b\\\n\u{a0}"), "a\\'b\\\\\\n\\u00a0");
        assert_eq!(unescape_json("a\\\"\\u00e9").unwrap(), "a\"é");
        assert!(unescape_json("\\q").is_err());
        assert_eq!(unescape_xml(&escape_xml("<a & \"b\">")).unwrap(), "<a & \"b\">");
        assert_eq!(url_encode("a b/é*"), "a+b%2F%C3%A9*");
        assert_eq!(url_decode("a+b%2F").unwrap(), "a b/");
        assert_eq!(encode_base64(b"test?>", false), "dGVzdD8+");
        assert_eq!(decode_base64("dGVzdA==", false).unwrap(), b"test");
        assert_eq!(decode_base64("dGVzdA", false).unwrap(), b"test");
        let error = |s| decode_base64(s, false).unwrap_err();
        assert_eq!(["QUJD", "QU JD\nRA==", "*", "QQ==*"].map(|s| decode_base64_mime(s).map(|b| b.len())), [3, 4, 0, 1].map(Ok));
        assert_eq!(decode_base64_mime("QQ==*Q").unwrap_err(), "Input byte array has incorrect ending byte at 6");
        assert_eq!(error("dGVzd"), "Last unit does not have enough valid bits");
        assert_eq!(error("dGé="), "Illegal base64 character -17");
        assert_eq!(error("a"), "Input byte[] should at least have 2 bytes for base64 bytes");
        assert_eq!(error("dG="), "Input byte array has wrong 4-byte ending unit");
        assert_eq!(error("d GV"), "Illegal base64 character 20");
        assert_eq!(error("dG==x"), "Input byte array has incorrect ending byte at 4");
    }

    #[test]
    fn finds_decimal_boundaries() {
        for (value, places, low, high) in [
            ("1.587", 8, "1.58650000", "1.58750000"),
            ("1.587", 2, "1.58", "1.59"),
            ("1", 0, "0", "2"),
            ("-1.587", 2, "-1.59", "-1.58"),
            ("0.0", 8, "-0.50000000", "0.50000000"),
            ("9.5e2", 0, "945", "955"),
            ("9.96", 1, "9.9", "10.0"),
            ("120", 2, "119.50", "120.50"),
        ] {
            assert_eq!(decimal_boundary(value, places, false).unwrap(), low, "low {value}");
            assert_eq!(decimal_boundary(value, places, true).unwrap(), high, "high {value}");
        }
    }

    #[test]
    fn compares_numbers_loosely() {
        assert!(equivalent_numbers(Some("1.67"), Some("1.7")));
        assert!(!equivalent_numbers(Some("1.67"), Some("1.68")));
        assert!(equivalent_numbers(Some("1e-999999999"), Some("0")));
    }

    #[test]
    fn iterates_like_a_hash_set() {
        let names = vec!["boolean", "string", "integer", "decimal"];
        assert_eq!(hash_order(names), ["boolean", "string", "integer", "decimal"]);
    }

    #[test]
    fn boundaries_of_what_is_no_number() {
        assert_eq!(decimal_boundary("95% Confidence Interval", 8, true), Err("nce Interval"));
        assert_eq!(decimal_boundary("Standard care", 8, false), Err(""));
        assert_eq!(decimal_boundary("\u{5e02}", 8, true).as_deref(), Ok("\u{5e02}.50000000"));
        assert_eq!(decimal_boundary("\u{5e02}", 0, true).as_deref(), Ok("\u{5e03}"));
        assert_eq!(decimal_boundary(".5", 0, false).as_deref(), Ok(""));
        assert_eq!(decimal_boundary("+5", 1, true).as_deref(), Ok("+5.5"));
        assert_eq!(decimal_boundary("ord@lists.HL7.org", 8, false).as_deref(), Ok("ord@lists.HL7.orf5000000000000000000000000000000000"));
        assert_eq!(decimal_boundary("1.5E2", 0, true).as_deref(), Ok("155"));
    }
}
