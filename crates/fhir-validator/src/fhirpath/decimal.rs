//! Exact decimals that behave like Java's `BigDecimal`: a value is an integer and a scale, and the
//! scale (trailing zeros included) survives arithmetic and printing.

use super::text::digit;
use std::cmp::Ordering;

const BASE: u64 = 1_000_000_000;

/// An exponent stands for fewer zeros than this, or they are not written. Java writes them all, and ends for lack of memory
/// where they are too many. Only its library for JSON has this limit.
const MOST_ZEROS: i64 = 10_000;

/// A non-negative integer in base 10^9, least significant limb first, with no leading zero limbs.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Magnitude(Vec<u32>);

impl Magnitude {
    pub fn from_digits(digits: &str) -> Magnitude {
        let bytes = digits.as_bytes();
        let mut limbs = Vec::with_capacity(bytes.len() / 9 + 1);
        for chunk in bytes.rchunks(9) {
            limbs.push(chunk.iter().fold(0, |n, b| n * 10 + u32::from(b - b'0')));
        }
        Magnitude(limbs).trimmed()
    }

    pub fn from_u64(mut n: u64) -> Magnitude {
        let mut limbs = Vec::new();
        while n > 0 {
            limbs.push((n % BASE) as u32);
            n /= BASE;
        }
        Magnitude(limbs)
    }

    fn trimmed(mut self) -> Magnitude {
        while self.0.last() == Some(&0) {
            self.0.pop();
        }
        self
    }

    pub fn is_zero(&self) -> bool {
        self.0.is_empty()
    }

    /// Number of decimal digits; zero has one.
    fn precision(&self) -> usize {
        match self.0.last() {
            None => 1,
            Some(top) => (self.0.len() - 1) * 9 + top.ilog10() as usize + 1,
        }
    }

    fn compare(&self, other: &Magnitude) -> Ordering {
        let by_length = self.0.len().cmp(&other.0.len());
        by_length.then_with(|| self.0.iter().rev().cmp(other.0.iter().rev()))
    }

    fn add(&self, other: &Magnitude) -> Magnitude {
        let mut out = Vec::with_capacity(self.0.len().max(other.0.len()) + 1);
        let mut carry = 0;
        for i in 0..self.0.len().max(other.0.len()) {
            let limb = |m: &Magnitude| u64::from(m.0.get(i).copied().unwrap_or(0));
            let sum = limb(self) + limb(other) + carry;
            out.push((sum % BASE) as u32);
            carry = sum / BASE;
        }
        if carry > 0 {
            out.push(carry as u32);
        }
        Magnitude(out)
    }

    /// `self - other`, which must not be negative.
    fn subtract(&self, other: &Magnitude) -> Magnitude {
        let mut out = Vec::with_capacity(self.0.len());
        let mut borrow = 0;
        for (i, limb) in self.0.iter().enumerate() {
            let take = i64::from(other.0.get(i).copied().unwrap_or(0)) + borrow;
            let mut left = i64::from(*limb) - take;
            borrow = i64::from(left < 0);
            left += borrow * BASE as i64;
            out.push(left as u32);
        }
        Magnitude(out).trimmed()
    }

    pub fn multiply(&self, other: &Magnitude) -> Magnitude {
        let mut out = vec![0u32; self.0.len() + other.0.len()];
        for (i, a) in self.0.iter().enumerate() {
            let mut carry = 0;
            for (j, b) in other.0.iter().enumerate() {
                let sum = u64::from(*a) * u64::from(*b) + u64::from(out[i + j]) + carry;
                out[i + j] = (sum % BASE) as u32;
                carry = sum / BASE;
            }
            out[i + other.0.len()] = carry as u32;
        }
        Magnitude(out).trimmed()
    }

    fn times_power_of_ten(&self, power: usize) -> Magnitude {
        if power == 0 || self.is_zero() {
            return self.clone();
        }
        let shifted = self.multiply(&Magnitude(vec![10u32.pow((power % 9) as u32)]));
        let mut limbs = vec![0; power / 9];
        limbs.extend(shifted.0);
        Magnitude(limbs)
    }

    /// Quotient and remainder. The quotient's limbs are found by bisection, which is fast enough for
    /// the sizes that occur.
    fn divide(&self, divisor: &Magnitude) -> (Magnitude, Magnitude) {
        let mut quotient = vec![0u32; self.0.len()];
        let mut rest = Magnitude::default();
        for i in (0..self.0.len()).rev() {
            rest.0.insert(0, self.0[i]);
            rest = rest.trimmed();
            let (mut low, mut high) = (0, BASE - 1);
            while low < high {
                let middle = (low + high).div_ceil(2);
                let product = divisor.multiply(&Magnitude::from_u64(middle));
                if product.compare(&rest) == Ordering::Greater {
                    high = middle - 1;
                } else {
                    low = middle;
                }
            }
            quotient[i] = low as u32;
            rest = rest.subtract(&divisor.multiply(&Magnitude::from_u64(low)));
        }
        (Magnitude(quotient).trimmed(), rest)
    }
}

impl std::fmt::Display for Magnitude {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        match self.0.split_last() {
            None => f.write_str("0"),
            Some((top, rest)) => {
                write!(f, "{top}")?;
                rest.iter().rev().try_for_each(|limb| write!(f, "{limb:09}"))
            }
        }
    }
}

/// `unscaled * 10^-scale`. `==` compares the scale too, as Java's `equals` does; use [`compare`]
/// for numeric equality.
///
/// [`compare`]: BigDecimal::compare
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BigDecimal {
    negative: bool,
    digits: Magnitude,
    scale: i64,
}

/// What `new BigDecimal(text)` says about a text that is not a number. Where the text ends too soon it has no message,
/// which Java writes as `null`.
pub fn decimal_error(text: &str) -> String {
    const NO_EXPONENT: &str = "Character array is missing \"e\" notation exponential mark.";
    const NO_MESSAGE: &str = "null";
    let chars: Vec<char> = text.chars().collect();
    let start = usize::from(matches!(chars.first(), Some('-' | '+')));
    // Java reads short numbers and long ones in different ways.
    let is_short = chars.len() - start <= 18;
    let (mut dot, mut digits) = (false, false);
    if chars.len() == start {
        return if start == 0 { NO_MESSAGE } else { "No digits found." }.into();
    }
    for (i, c) in chars.iter().enumerate().skip(start) {
        match c {
            '.' if dot => return "Character array contains more than one decimal point.".into(),
            '.' => dot = true,
            'e' | 'E' => {
                let rest = &chars[i + 1..];
                let signed = matches!(rest.first(), Some('-' | '+'));
                let rest = &rest[usize::from(signed)..];
                let nonzero = rest.iter().skip_while(|c| digit(**c) == Some(0)).count();
                return match () {
                    _ if rest.is_empty() => NO_MESSAGE,
                    _ if nonzero > 10 => "Too many nonzero exponent digits.",
                    _ if rest.iter().any(|c| digit(*c).is_none()) => "Not a digit.",
                    _ if !digits => "No digits found.",
                    _ if chars[i + 1..].iter().collect::<String>().parse::<i32>().is_ok() => "Scale out of range.",
                    _ => "Exponent overflow.",
                }
                .into();
            }
            c if digit(*c).is_some() => digits = true,
            c if is_short => {
                return format!("Character {c} is neither a decimal digit number, decimal point, nor \"e\" notation exponential mark.")
            }
            _ => return NO_EXPONENT.into(),
        }
    }
    "No digits found.".into()
}

/// A decimal as the library for JSON makes it of a number or a text, neither too long nor with too many places.
pub fn decimal_of_json(text: &str) -> Result<BigDecimal, String> {
    if text.encode_utf16().count() > 10_000 {
        return Err(format!("Number string too large: {}...", text.chars().take(30).collect::<String>()));
    }
    let number = BigDecimal::parse(text).ok_or_else(|| decimal_error(text))?;
    match number.scale().abs() {
        MOST_ZEROS.. => Err(format!("Number has unsupported scale: {text}")),
        _ => Ok(number),
    }
}

impl BigDecimal {
    fn new(negative: bool, digits: Magnitude, scale: i64) -> BigDecimal {
        BigDecimal { negative: negative && !digits.is_zero(), digits, scale }
    }

    pub fn zero() -> BigDecimal {
        BigDecimal::from(0)
    }

    /// Zero with a scale, which is not rounded up to by multiplying.
    pub fn zero_at(scale: i64) -> BigDecimal {
        BigDecimal::new(false, Magnitude::default(), scale)
    }

    pub fn one() -> BigDecimal {
        BigDecimal::from(1)
    }

    /// The syntax of Java's constructor: `[+-]digits[.digits][e[+-]digits]`.
    pub fn parse(text: &str) -> Option<BigDecimal> {
        if !text.is_ascii() {
            // Java takes the digits of any script.
            let plain = |c| digit(c).and_then(|d| char::from_digit(d, 10)).unwrap_or(c);
            let plain: String = text.chars().map(plain).collect();
            return if plain.is_ascii() { BigDecimal::parse(&plain) } else { None };
        }
        let (mantissa, exponent) = match text.find(['e', 'E']) {
            Some(i) => (&text[..i], text[i + 1..].parse::<i32>().ok()?),
            None => (text, 0),
        };
        let unsigned = mantissa.strip_prefix(['-', '+']).unwrap_or(mantissa);
        let (whole, fraction) = unsigned.split_once('.').unwrap_or((unsigned, ""));
        let digits = format!("{whole}{fraction}");
        if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        let scale = fraction.len() as i64 - i64::from(exponent);
        i32::try_from(scale).ok()?;
        let negative = mantissa.starts_with('-');
        Some(BigDecimal::new(negative, Magnitude::from_digits(&digits), scale))
    }

    /// The decimal for a double, through its shortest text, as `BigDecimal.valueOf(double)` does.
    pub fn from_f64(value: f64) -> Option<BigDecimal> {
        value.is_finite().then(|| BigDecimal::parse(&java_double(value)))?
    }

    pub fn is_zero(&self) -> bool {
        self.digits.is_zero()
    }

    pub fn is_negative(&self) -> bool {
        self.negative
    }

    pub fn scale(&self) -> i64 {
        self.scale
    }

    pub fn precision(&self) -> usize {
        self.digits.precision()
    }

    pub fn negate(&self) -> BigDecimal {
        BigDecimal::new(!self.negative, self.digits.clone(), self.scale)
    }

    pub fn abs(&self) -> BigDecimal {
        BigDecimal::new(false, self.digits.clone(), self.scale)
    }

    /// Both operands' digits at the larger of their scales.
    fn aligned(&self, other: &BigDecimal) -> (Magnitude, Magnitude, i64) {
        let scale = self.scale.max(other.scale);
        let shift = |d: &BigDecimal| d.digits.times_power_of_ten((scale - d.scale) as usize);
        (shift(self), shift(other), scale)
    }

    pub fn add(&self, other: &BigDecimal) -> BigDecimal {
        let (a, b, scale) = self.aligned(other);
        if self.negative == other.negative {
            return BigDecimal::new(self.negative, a.add(&b), scale);
        }
        match a.compare(&b) {
            Ordering::Less => BigDecimal::new(other.negative, b.subtract(&a), scale),
            _ => BigDecimal::new(self.negative, a.subtract(&b), scale),
        }
    }

    pub fn subtract(&self, other: &BigDecimal) -> BigDecimal {
        self.add(&other.negate())
    }

    pub fn multiply(&self, other: &BigDecimal) -> BigDecimal {
        let digits = self.digits.multiply(&other.digits);
        BigDecimal::new(self.negative != other.negative, digits, self.scale + other.scale)
    }

    pub fn compare(&self, other: &BigDecimal) -> Ordering {
        let sign = |d: &BigDecimal| if d.is_zero() { 0 } else if d.negative { -1 } else { 1 };
        let by_sign = sign(self).cmp(&sign(other));
        if by_sign != Ordering::Equal || self.is_zero() {
            return by_sign;
        }
        // The position of the first digit decides without writing huge exponents out.
        let top = |d: &BigDecimal| d.precision() as i64 - d.scale;
        let size = top(self).cmp(&top(other)).then_with(|| {
            let (a, b, _) = self.aligned(other);
            a.compare(&b)
        });
        if self.negative { size.reverse() } else { size }
    }

    /// Rounds halves away from zero. To a larger scale it writes that many zeros, so the caller must know that it is not far.
    pub fn round_to(&self, scale: i64) -> BigDecimal {
        if scale >= self.scale {
            let digits = self.digits.times_power_of_ten((scale - self.scale) as usize);
            return BigDecimal::new(self.negative, digits, scale);
        }
        let (kept, next) = self.cut((self.scale - scale) as usize);
        let kept = Magnitude::from_digits(&kept);
        let digits = if next >= b'5' { kept.add(&Magnitude::from_u64(1)) } else { kept };
        BigDecimal::new(self.negative, digits, scale)
    }

    /// The digits without the last `count`, and the first of those. What is before the first digit is zero, however far it is away.
    fn cut(&self, count: usize) -> (String, u8) {
        let mut digits = self.digits.to_string();
        let Some(at) = digits.len().checked_sub(count) else { return (String::new(), b'0') };
        let next = digits.as_bytes().get(at).copied().unwrap_or(b'0');
        digits.truncate(at);
        (digits, next)
    }

    /// The digits of the whole part, which may be none; `None` if more than `most` zeros would be added.
    fn whole_digits(&self, most: i64) -> Option<String> {
        match self.scale {
            1.. => Some(self.cut(self.scale as usize).0),
            _ if self.is_zero() => Some(String::new()),
            _ if -self.scale > most => None,
            _ => Some(self.digits.to_string() + &"0".repeat(-self.scale as usize)),
        }
    }

    pub fn strip_trailing_zeros(&self) -> BigDecimal {
        if self.is_zero() {
            return BigDecimal::zero();
        }
        self.strip_zeros_to(i64::MIN)
    }

    /// Drops trailing zeros while the scale is above `scale`.
    fn strip_zeros_to(&self, scale: i64) -> BigDecimal {
        let text = self.digits.to_string();
        let zeros = (text.len() - text.trim_end_matches('0').len()) as i64;
        let drop = zeros.min(self.scale.saturating_sub(scale).max(0)) as usize;
        let digits = Magnitude::from_digits(&text[..text.len() - drop]);
        BigDecimal::new(self.negative, digits, self.scale - drop as i64)
    }

    /// The integer part of the quotient, with the scale Java prefers. The divisor must not be zero.
    pub fn divide_to_integer(&self, divisor: &BigDecimal) -> BigDecimal {
        let preferred = self.scale - divisor.scale;
        let (a, b, _) = self.aligned(divisor);
        let quotient = a.divide(&b).0;
        if quotient.is_zero() {
            return BigDecimal::new(false, quotient, preferred);
        }
        let whole = BigDecimal::new(self.negative != divisor.negative, quotient, 0);
        let stripped = whole.strip_zeros_to(preferred);
        if stripped.scale < preferred { stripped.round_to(preferred) } else { stripped }
    }

    /// The remainder of truncated division, which has the sign of `self`.
    pub fn remainder(&self, divisor: &BigDecimal) -> BigDecimal {
        self.subtract(&self.divide_to_integer(divisor).multiply(divisor))
    }

    /// The value as an integer, dropping any fraction; `None` if it does not fit.
    pub fn to_i64(&self) -> Option<i64> {
        let whole = self.whole_digits(20)?;
        let n = if whole.is_empty() { 0 } else { whole.parse::<i128>().ok()? };
        i64::try_from(if self.negative { -n } else { n }).ok()
    }

    /// The last 64 bits of the whole part, as `BigDecimal.longValue` gives them.
    pub fn low_bits(&self) -> i64 {
        // Of 64 powers of ten in a row nothing is left, and there could be any number of them.
        let Some(whole) = self.whole_digits(63) else { return 0 };
        let bits = whole.bytes().fold(0i64, |n, d| n.wrapping_mul(10).wrapping_add(i64::from(d - b'0')));
        if self.negative { bits.wrapping_neg() } else { bits }
    }

    pub fn to_f64(&self) -> f64 {
        self.to_string().parse().unwrap_or(f64::NAN)
    }

    /// The digits in full, or with an exponent if they would be too many.
    pub fn to_plain_string(&self) -> String {
        self.in_full().unwrap_or_else(|| self.to_string())
    }

    /// The digits in full, without an exponent. A number of a few characters can stand for gigabytes of zeros: `None` from
    /// [`MOST_ZEROS`] on.
    pub fn in_full(&self) -> Option<String> {
        // Many of these can still be a thousand times as long as the content.
        crate::budget::look();
        let digits = self.digits.to_string();
        let zeros = if self.scale > 0 { self.scale - digits.len() as i64 } else { -self.scale };
        if zeros >= MOST_ZEROS && !(self.is_zero() && self.scale <= 0) {
            return None;
        }
        let sign = if self.negative { "-" } else { "" };
        if self.scale <= 0 {
            let zeros = if self.is_zero() { 0 } else { -self.scale as usize };
            return Some(format!("{sign}{digits}{}", "0".repeat(zeros)));
        }
        Some(format!("{sign}{}", with_point(&digits, self.scale as usize)))
    }
}

/// Puts a decimal point `scale` digits from the end.
fn with_point(digits: &str, scale: usize) -> String {
    // Not by a width: `format!` panics for one of more than 65,535.
    let padded = "0".repeat((scale + 1).saturating_sub(digits.len())) + digits;
    let (whole, fraction) = padded.split_at(padded.len() - scale);
    format!("{whole}.{fraction}")
}

impl From<i64> for BigDecimal {
    fn from(n: i64) -> BigDecimal {
        BigDecimal::new(n < 0, Magnitude::from_u64(n.unsigned_abs()), 0)
    }
}

impl std::fmt::Display for BigDecimal {
    /// Java's canonical text, which uses an exponent for negative scales and very small values.
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        let digits = self.digits.to_string();
        let exponent = -self.scale + digits.len() as i64 - 1;
        if self.negative {
            f.write_str("-")?;
        }
        if self.scale == 0 {
            return f.write_str(&digits);
        }
        if self.scale > 0 && exponent >= -6 {
            return f.write_str(&with_point(&digits, self.scale as usize));
        }
        f.write_str(&digits[..1])?;
        if digits.len() > 1 {
            write!(f, ".{}", &digits[1..])?;
        }
        if exponent != 0 {
            write!(f, "E{exponent:+}")?;
        }
        Ok(())
    }
}

/// The text of `Double.toString`.
pub fn java_double(value: f64) -> String {
    let magnitude = value.abs();
    if value != 0.0 && !(1e-3..1e7).contains(&magnitude) {
        let text = format!("{value:e}");
        let (mantissa, exponent) = text.split_once('e').unwrap_or((&text, "0"));
        let point = if mantissa.contains('.') { "" } else { ".0" };
        return format!("{mantissa}{point}E{exponent}");
    }
    let text = value.to_string();
    if text.contains('.') { text } else { format!("{text}.0") }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn d(s: &str) -> BigDecimal {
        BigDecimal::parse(s).unwrap()
    }

    #[test]
    fn says_what_is_wrong_with_a_number() {
        let error = |t: &str| {
            assert!(BigDecimal::parse(t).is_none(), "{t}");
            decimal_error(t)
        };
        assert!(error("NaN").starts_with("Character N is neither"));
        assert!(error(" 1").starts_with("Character   is neither"));
        assert_eq!(error("1.2.3"), "Character array contains more than one decimal point.");
        assert_eq!(error("-"), "No digits found.");
        assert_eq!([error(""), error("1e"), error("1e+")], ["null"; 3]);
        assert_eq!(error("1234567890123456789x"), "Character array is missing \"e\" notation exponential mark.");
        assert_eq!(error("1ex"), "Not a digit.");
        assert_eq!(BigDecimal::parse("\u{ff11}.5").map(|d| d.to_string()), Some("1.5".into()));
    }

    #[test]
    fn the_library_for_json_has_limits() {
        let read = |t: &str| decimal_of_json(t).map(|n| n.to_string());
        assert_eq!([read("1e9999"), read("+.5"), read("1.")], [Ok("1E+9999".into()), Ok("0.5".into()), Ok("1".into())]);
        assert_eq!(read("1e10000"), Err("Number has unsupported scale: 1e10000".into()));
        assert_eq!(read(&"1".repeat(10_001)), Err(format!("Number string too large: {}...", "1".repeat(30))));
        let errors = [read("1e2147483648"), read("1e-2147483648")].map(Result::unwrap_err);
        assert_eq!(errors, ["Exponent overflow.", "Scale out of range."]);
    }

    #[test]
    fn prints_like_java() {
        for (input, text, plain) in [
            ("1.50", "1.50", "1.50"),
            ("1e3", "1E+3", "1000"),
            ("0.0000001", "1E-7", "0.0000001"),
            ("0.000001", "0.000001", "0.000001"),
            ("-12.3e-10", "-1.23E-9", "-0.00000000123"),
            ("0e5", "0E+5", "0"),
            ("-0.0", "0.0", "0.0"),
            ("123456789012345678901.5", "123456789012345678901.5", "123456789012345678901.5"),
        ] {
            assert_eq!(d(input).to_string(), text);
            assert_eq!(d(input).to_plain_string(), plain);
        }
        assert!(BigDecimal::parse("1,2").is_none() && BigDecimal::parse(".").is_none());
        assert_eq!(java_double(1e10), "1.0E10");
        assert_eq!(BigDecimal::from_f64(1e10).unwrap().to_string(), "1.0E+10");
    }

    #[test]
    fn arithmetic_keeps_scale() {
        assert_eq!(d("1.10").add(&d("2.9")).to_string(), "4.00");
        assert_eq!(d("5").subtract(&d("7.25")).to_string(), "-2.25");
        assert_eq!(d("1.20").multiply(&d("-3.0")).to_string(), "-3.600");
        assert_eq!(d("5.5").remainder(&d("0.7")).to_string(), "0.6");
        assert_eq!(d("-5.5").remainder(&d("0.7")).to_string(), "-0.6");
        assert_eq!(d("1.0").remainder(&d("1")).to_string(), "0.0");
        assert_eq!(d("5.5").divide_to_integer(&d("0.7")).to_i64(), Some(7));
        assert_eq!(d("2.345").round_to(2).to_string(), "2.35");
        assert_eq!(d("-2.5").round_to(0).to_string(), "-3");
        assert_eq!(d("1200.00").strip_trailing_zeros().to_string(), "1.2E+3");
    }

    #[test]
    fn compares_by_value() {
        assert_eq!(d("1.0").compare(&d("1")), Ordering::Equal);
        assert_ne!(d("1.0"), d("1"));
        assert_eq!(d("1e999999999").compare(&d("2")), Ordering::Greater);
        assert_eq!(d("-3").compare(&d("-2.9")), Ordering::Less);
        assert_eq!(d("0.0").compare(&d("0")), Ordering::Equal);
    }

    #[test]
    fn writes_no_exponent_out() {
        for text in ["1e2000000000", "-1.5e2147483647", "7e-2000000000", "0e2000000000", "0e-2000000000", "1e2147483647", "1e10000"] {
            let n = d(text);
            assert!(n.to_plain_string().len() < 20 && n.to_string().len() < 20, "{text}");
            assert_eq!((n.low_bits(), n.to_i64().unwrap_or(0)), (0, 0), "{text}");
        }
        assert_eq!(d("1e9999").to_plain_string().len(), 10_000);
        assert_eq!(d("1e-9999").to_plain_string().len(), 10_001);
        assert_eq!(d("1e80000000").in_full(), None);
        assert_eq!(d("7e-2000000000").round_to(2).to_string(), "0.00");
        let half = "1".repeat(70_000);
        let both = format!("{half}.{half}");
        assert_eq!((d(&both).to_plain_string(), d(&both).to_string()), (both.clone(), both));
        // So long that a division would take minutes.
        let long = d(&format!("12.{}", "9".repeat(3_000_000)));
        assert_eq!((long.low_bits(), long.to_i64(), long.round_to(1).to_string()), (12, Some(12), "13.0".into()));
    }

    #[test]
    fn takes_whole_parts() {
        for (text, whole, bits) in [
            ("0", Some(0), 0), ("0.9", Some(0), 0), ("-0.9", Some(0), 0), ("-12.99", Some(-12), -12), ("12e2", Some(1200), 1200),
            ("9223372036854775807.5", Some(i64::MAX), i64::MAX), ("-9223372036854775808", Some(i64::MIN), i64::MIN),
            ("9223372036854775808", None, i64::MIN), ("18446744073709551617", None, 1), ("1e19", None, 0x8ac7_2304_89e8_0000_u64 as i64), ("1e63", None, i64::MIN), ("1e64", None, 0),
        ] {
            assert_eq!((d(text).to_i64(), d(text).low_bits()), (whole, bits), "{text}");
        }
        for (text, to, wanted) in [("0.05", 1, "0.1"), ("0.049", 1, "0.0"), ("0.5", 0, "1"), ("99.95", 1, "100.0"), ("0.004", 1, "0.0"), ("5", -1, "1E+1"), ("4", -1, "0E+1"), ("50", -3, "0E+3")] {
            assert_eq!(d(text).round_to(to).to_string(), wanted, "{text}");
        }
    }

    #[test]
    fn divides_large_numbers() {
        let a = Magnitude::from_digits("123456789012345678901234567890123456789");
        let b = Magnitude::from_digits("98765432109876543210");
        let (q, r) = a.divide(&b);
        assert_eq!(q.multiply(&b).add(&r), a);
        assert_eq!(r.compare(&b), Ordering::Less);
    }
}
