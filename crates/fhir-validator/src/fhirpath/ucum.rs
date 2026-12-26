//! UCUM units: parsing, canonical forms, conversion and comparison, as Java's `UcumEssenceService`
//! does them. Its results carry the precision rules of its own decimal class, ported here too.

use super::decimal::Magnitude;
use crate::bounded::{Bounded, LONG};
use std::cmp::Ordering;
use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};

static TABLE: &str = include_str!("../../resources/ucum.tsv");

/// Most digits a product or quotient keeps.
const LIMIT: usize = 40;

type Result<T> = std::result::Result<T, String>;

/// Shortens text quoted in a message.
fn truncate(text: &str) -> String {
    let length = text.encode_utf16().count();
    if length <= 100 {
        return text.to_string();
    }
    format!("{}... ({length} chars)", text.chars().take(100).collect::<String>())
}

fn zeros(count: i64) -> String {
    "0".repeat(count.max(0) as usize)
}

fn all_zeros(digits: &str) -> bool {
    digits.bytes().all(|b| b == b'0')
}

/// A decimal that tracks how many of its digits are significant. The value is
/// `0.digits * 10^point`.
#[derive(Debug, Clone)]
pub struct Decimal {
    precision: i64,
    negative: bool,
    digits: String,
    point: i64,
}

impl Decimal {
    pub fn zero() -> Decimal {
        Decimal { precision: 1, negative: false, digits: "0".into(), point: 1 }
    }

    pub fn one() -> Decimal {
        Decimal { digits: "1".into(), ..Decimal::zero() }
    }

    pub fn parse(text: &str) -> Result<Decimal> {
        let text = text.to_lowercase();
        let Some((mantissa, exponent)) = text.split_once('e') else { return Decimal::plain(&text) };
        let bad = |part: &str| format!("'{}' is not a valid decimal{part}", truncate(&text));
        if !is_small_number(mantissa) {
            return Err(bad(" (numeric)"));
        }
        let signed = exponent.starts_with('+');
        let exponent = exponent.parse::<i32>().map_err(|_| bad(" (exponent)"))?;
        if signed {
            return Err(bad(""));
        }
        let mut value = Decimal::plain(mantissa)?;
        value.point += i64::from(exponent);
        if !(-1000..=1000).contains(&(value.point - 1)) {
            return Err(bad(" (exponent is too large: limit is 1000)"));
        }
        Ok(value)
    }

    fn with_precision(self, precision: i64) -> Decimal {
        Decimal { precision, ..self }
    }

    fn plain(text: &str) -> Result<Decimal> {
        let bad = |text: &str| format!("'{}' is not a valid decimal", truncate(text));
        let negative = text.starts_with('-');
        let text = text.strip_prefix('-').unwrap_or(text);
        if text.is_empty() {
            return Err(bad(if negative { "-" } else { "" }));
        }
        let leading = text.len() - text.trim_start_matches('0').len();
        let text = &text[leading.min(text.len() - 1)..];
        let dots = text.bytes().filter(|b| *b == b'.').count();
        if dots > 1 || !text.bytes().all(|b| b == b'.' || b.is_ascii_digit()) {
            return Err(bad(text));
        }
        let Some(point) = text.find('.') else {
            let length = text.len() as i64;
            return Ok(Decimal { precision: length, negative, digits: text.into(), point: length });
        };
        if point == text.len() - 1 {
            return Err(bad(text));
        }
        let digits = text.replace('.', "");
        if all_zeros(&digits) {
            let (precision, point) = (text.len() as i64, point as i64);
            return Ok(Decimal { precision, negative, digits, point });
        }
        let leading = digits.len() - digits.trim_start_matches('0').len();
        let precision = (digits.len() - leading) as i64;
        let point = point as i64 - leading as i64;
        Ok(Decimal { precision, negative, digits: digits[leading..].into(), point })
    }

    pub fn is_zero(&self) -> bool {
        all_zeros(&self.digits)
    }

    fn length(&self) -> i64 {
        self.digits.len() as i64
    }

    fn is_whole(&self) -> bool {
        self.point >= self.length()
    }

    pub fn compare(&self, other: &Decimal) -> Ordering {
        match (self.negative, other.negative) {
            (true, false) => return Ordering::Less,
            (false, true) => return Ordering::Greater,
            _ => {}
        }
        let point = self.point.max(other.point);
        let pad = |d: &Decimal| zeros(point - d.point + 1) + &d.digits;
        let (mut a, mut b) = (pad(self), pad(other));
        let length = a.len().max(b.len()) as i64;
        a += &zeros(length - a.len() as i64);
        b += &zeros(length - b.len() as i64);
        if self.negative { b.cmp(&a) } else { a.cmp(&b) }
    }

    /// Rounds to at most `LIMIT` digits.
    fn limited(&self) -> Decimal {
        if self.digits.len() <= LIMIT {
            return self.clone();
        }
        let (digits, carried) = round_digits(&self.digits, LIMIT);
        let precision = self.precision.min(LIMIT as i64);
        Decimal { precision, negative: self.negative, digits, point: self.point + carried }
    }

    pub fn multiply(&self, other: &Decimal) -> Decimal {
        let (a, b) = (self.limited(), other.limited());
        if a.is_zero() || b.is_zero() {
            return Decimal::zero();
        }
        let whole = |d: &Decimal| Magnitude::from_digits(&d.digits);
        let mut digits = whole(&a).multiply(&whole(&b)).to_string();
        let mut point = digits.len() as i64 + a.point - a.length() + b.point - b.length();
        if digits.len() > LIMIT {
            let (rounded, carried) = round_digits(&digits, LIMIT);
            digits = rounded;
            point += carried;
        }
        let precision = match (a.is_whole(), b.is_whole()) {
            (true, true) => a.length().max(b.length()).max(a.precision.min(b.precision)),
            (true, false) => b.precision,
            (false, true) => a.precision,
            (false, false) => a.precision.min(b.precision),
        };
        let precision = precision.min(LIMIT as i64);
        while digits.len() as i64 > precision && digits.ends_with('0') {
            digits.pop();
        }
        Decimal { precision, negative: a.negative != b.negative, digits, point }
    }

    pub fn divide(&self, other: &Decimal) -> Result<Decimal> {
        let (a, b) = (self.limited(), other.limited());
        if a.is_zero() {
            return Ok(Decimal::zero());
        }
        if b.is_zero() {
            return Err(format!("Attempt to divide {} by zero", a.to_text()));
        }
        let limit = a.digits.len().max(b.digits.len()) + LIMIT;
        let (mut digits, mut places, count) = long_division(&a, &b, limit);
        let length = digits.len() as i64;
        let precision = if a.is_whole() && b.is_whole() && count < limit {
            let mut i = 0;
            while i < places {
                if digits.ends_with('0') {
                    digits.pop();
                    places -= 1;
                }
                i += 1;
            }
            100
        } else {
            let precision = match (a.is_whole(), b.is_whole()) {
                (true, true) => a.length().max(b.length()),
                (true, false) => b.precision.max(length - places),
                (false, true) => a.precision.max(length - places),
                (false, false) => a.precision.min(b.precision).max(length - places),
            };
            if length > precision {
                places -= length - precision;
                let up = digits.as_bytes()[precision as usize] >= b'5';
                let kept = digits[..precision as usize].to_string();
                digits = if up { increment(&kept) } else { kept };
                places += digits.len() as i64 - precision;
            }
            precision
        };
        let point = digits.len() as i64 - places;
        let negative = a.negative != b.negative;
        Ok(Decimal { precision, negative, point, ..Decimal::plain(&digits)? })
    }

    /// Undoes the rounding of a conversion that must have been exact: a long run of nines or zeros
    /// before the last two digits.
    fn settle_whole_number(&mut self) {
        let digits = self.digits.as_bytes();
        if self.precision <= 17 || digits.len() <= 3 {
            return;
        }
        let mut i = digits.len() - 2;
        let run = digits[i];
        if run != b'9' && run != b'0' {
            return;
        }
        while i > 0 && digits[i - 1] == run {
            i -= 1;
        }
        if i == 0 || i >= digits.len() - 3 {
            return;
        }
        let mut kept = self.digits[..i].to_string();
        if run == b'9' {
            let last = kept.pop().unwrap_or('0') as u8;
            kept.push((last + 1) as char);
        }
        self.precision = kept.len() as i64;
        self.digits = kept;
    }

    pub fn to_text(&self) -> String {
        let length = self.length();
        let text = if self.point == length {
            self.digits.clone()
        } else if self.point <= 0 {
            format!("0.{}{}", zeros(-self.point), self.digits)
        } else if self.point < length {
            let (whole, fraction) = self.digits.split_at(self.point as usize);
            format!("{whole}.{fraction}")
        } else {
            format!("{}{}", self.digits, zeros(self.point - length))
        };
        if self.negative && !all_zeros(&text) { format!("-{text}") } else { text }
    }
}

/// Adds one to a string of digits, which can make it longer.
fn increment(digits: &str) -> String {
    let kept = digits.trim_end_matches('9');
    let nines = zeros((digits.len() - kept.len()) as i64);
    match kept.as_bytes().split_last() {
        None => format!("1{nines}"),
        Some((last, _)) => {
            format!("{}{}{nines}", &kept[..kept.len() - 1], (last + 1) as char)
        }
    }
}

/// Rounds to `length` digits, and gives how far that moves the decimal point.
fn round_digits(digits: &str, length: usize) -> (String, i64) {
    let kept = &digits[..length];
    if digits.as_bytes()[length] < b'5' {
        return (kept.into(), 0);
    }
    let mut rounded = increment(kept);
    if rounded.len() > length {
        rounded.truncate(length);
        return (rounded, 1);
    }
    (rounded, 0)
}

/// Long division digit by digit. Gives the quotient's digits, how many are after the decimal point,
/// and how many steps it took; it stops once `limit` steps have been taken.
fn long_division(a: &Decimal, b: &Decimal, limit: usize) -> (String, i64, usize) {
    let divisor = Magnitude::from_digits(&b.digits);
    let multiples: Vec<String> = (1..10)
        .map(|n| divisor.multiply(&Magnitude::from_u64(n)).to_string())
        .map(|m| format!("{m:0>width$}", width = b.digits.len() + 1))
        .collect();
    let width = b.digits.len() + 1;
    let mut source = a.digits.clone();
    let mut places = (a.length() - a.point) - (b.length() - b.point);
    while source.len() < width {
        source.push('0');
        places += 1;
    }
    let (mut window, mut used);
    if source[..width - 1] < *b.digits {
        if source.len() == width {
            source.push('0');
            places += 1;
        }
        window = source[..width].to_string();
        used = width;
    } else {
        window = format!("0{}", &source[..width - 1]);
        used = width - 1;
    }
    let mut out = String::new();
    let mut steps = 0;
    let mut handled = false;
    loop {
        let done = |handled: bool, steps: usize, used: usize, window: &str| {
            handled && (steps > limit || used >= source.len() && all_zeros(window))
        };
        if done(handled, steps, used, &window) {
            return (out, places, steps);
        }
        steps += 1;
        handled = true;
        let fits = multiples.iter().rposition(|m| *m <= window);
        window = match fits {
            Some(i) => {
                out.push((b'1' + i as u8) as char);
                let rest = subtract(&window, &multiples[i]);
                let trimmed = rest.trim_start_matches('0');
                if trimmed.is_empty() { "0".into() } else { trimmed.to_string() }
            }
            None => {
                out.push('0');
                window[1..].to_string()
            }
        };
        if !done(handled, steps, used, &window) {
            match source[used..].chars().next() {
                Some(c) => {
                    window.push(c);
                    used += 1;
                    handled = false;
                }
                None => {
                    window.push('0');
                    places += 1;
                }
            }
            window = format!("{window:0>width$}");
        }
    }
}

/// `a - b` for digit strings of the same length, where `a` is not the smaller.
fn subtract(a: &str, b: &str) -> String {
    let mut borrow = 0;
    let mut out: Vec<u8> = Vec::with_capacity(a.len());
    for (x, y) in a.bytes().rev().zip(b.bytes().rev()) {
        let mut digit = x as i8 - y as i8 - borrow;
        borrow = i8::from(digit < 0);
        digit += 10 * borrow;
        out.push(b'0' + digit as u8);
    }
    out.iter().rev().map(|b| *b as char).collect()
}

#[derive(Debug)]
struct Unit {
    code: String,
    base: bool,
    metric: bool,
    special: bool,
    /// The units a defined unit stands for, and how many of them.
    units: String,
    value: Option<Decimal>,
    property: String,
}

struct Model {
    prefixes: Vec<(String, Decimal)>,
    units: Vec<Unit>,
    by_code: HashMap<String, usize>,
}

fn table_decimal(text: &str) -> Option<Decimal> {
    let value = Decimal::parse(text).ok()?;
    Some(if text.contains('.') { value.with_precision(24) } else { value })
}

fn model() -> &'static Model {
    static MODEL: OnceLock<Model> = OnceLock::new();
    MODEL.get_or_init(|| {
        let mut model = Model { prefixes: Vec::new(), units: Vec::new(), by_code: HashMap::new() };
        for line in TABLE.lines().filter(|l| !l.starts_with('#')) {
            let fields: Vec<&str> = line.split('\t').collect();
            let unit = |property: &str| Unit {
                code: fields[1].into(),
                base: true,
                metric: false,
                special: false,
                units: String::new(),
                value: None,
                property: property.into(),
            };
            let unit = match fields[0] {
                "prefix" => {
                    if let Ok(value) = Decimal::parse(fields[2]) {
                        model.prefixes.push((fields[1].into(), value.with_precision(24)));
                    }
                    continue;
                }
                "base" => unit(fields[2]),
                _ => Unit {
                    base: false,
                    metric: fields[2] == "yes",
                    special: fields[3] == "yes",
                    units: fields[4].into(),
                    value: table_decimal(fields[5]),
                    ..unit(fields[6])
                },
            };
            model.by_code.entry(unit.code.clone()).or_insert(model.units.len());
            model.units.push(unit);
        }
        model
    })
}

impl Model {
    fn unit(&self, code: &str) -> Option<&Unit> {
        self.by_code.get(code).map(|i| &self.units[*i])
    }
}

/// Special units that can be converted, with the units and factor that stand in for them. The rest
/// cannot be converted.
fn special(code: &str) -> Option<(&'static str, i64)> {
    Some(match code {
        "[p'diop]" | "%[slope]" => ("deg", 1),
        "[hp_X]" | "[hp_C]" | "Np" | "B" | "bit_s" => ("1", 1),
        "[pH]" => ("mol/l", 1),
        "B[SPL]" => ("10*-5.Pa", 2),
        "B[V]" => ("V", 1),
        "B[mV]" => ("mV", 1),
        "B[uV]" => ("uV", 1),
        "B[W]" => ("W", 1),
        "B[kW]" => ("kW", 1),
        _ => return None,
    })
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Token {
    None,
    Number,
    Symbol,
    Solidus,
    Period,
    Open,
    Close,
    Annotation,
}

impl Token {
    fn name(self) -> &'static str {
        match self {
            Token::None => "NONE",
            Token::Number => "NUMBER",
            Token::Symbol => "SYMBOL",
            Token::Solidus => "SOLIDUS",
            Token::Period => "PERIOD",
            Token::Open => "OPEN",
            Token::Close => "CLOSE",
            Token::Annotation => "ANNOTATION",
        }
    }
}

struct Lexer {
    source: Vec<char>,
    index: usize,
    start: usize,
    token: String,
    kind: Token,
}

impl Lexer {
    fn new(source: &str) -> Result<Lexer> {
        let source = source.chars().collect();
        let mut lexer =
            Lexer { source, index: 0, start: 0, token: String::new(), kind: Token::None };
        lexer.consume()?;
        Ok(lexer)
    }

    fn source(&self) -> String {
        truncate(&self.source.iter().collect::<String>())
    }

    fn error<T>(&self, text: &str) -> Result<T> {
        Err(format!("Error processing unit '{}': {text}' at position {}", self.source(), self.start))
    }

    fn peek(&self) -> char {
        self.source.get(self.index).copied().unwrap_or('\0')
    }

    fn consume(&mut self) -> Result<()> {
        self.token.clear();
        self.kind = Token::None;
        self.start = self.index;
        if self.index >= self.source.len() {
            return Ok(());
        }
        let c = self.peek();
        self.index += 1;
        self.token.push(c);
        self.kind = match c {
            '/' => Token::Solidus,
            '.' => Token::Period,
            '(' => Token::Open,
            ')' => Token::Close,
            '{' => return self.annotation(),
            '+' | '-' => return self.number(),
            c if is_symbol_char(c, true, false) => return self.symbol(),
            c => {
                return Err(format!(
                    "Error processing unit '{}': unexpected character '{c}' at position {}",
                    self.source(),
                    self.start
                ))
            }
        };
        Ok(())
    }

    fn annotation(&mut self) -> Result<()> {
        self.token.clear();
        self.kind = Token::Annotation;
        loop {
            if self.index >= self.source.len() {
                let source = self.source();
                return Err(format!("Error processing unit '{source}': unterminated annotation"));
            }
            let c = self.peek();
            self.index += 1;
            if !(' '..='~').contains(&c) {
                let text = "Annotation contains non-ascii characters";
                return Err(format!("Error processing unit '{}': {text}", self.source()));
            }
            self.token.push(c);
            if c == '}' {
                return Ok(());
            }
        }
    }

    fn number(&mut self) -> Result<()> {
        self.kind = Token::Number;
        while self.peek().is_ascii_digit() {
            self.token.push(self.peek());
            self.index += 1;
        }
        if self.token.len() == 1 {
            return Err(format!(
                "Error processing unit'{}': unexpected character '{}' at position {}: a + or - must be followed by at least one digit",
                self.source(),
                self.peek(),
                self.start
            ));
        }
        Ok(())
    }

    fn symbol(&mut self) -> Result<()> {
        let mut c = self.source[self.index - 1];
        let mut symbol = !c.is_ascii_digit();
        let mut bracketed = self.bracket(c, false)?;
        c = self.peek();
        bracketed = self.bracket(c, bracketed)?;
        while is_symbol_char(c, !symbol || bracketed, bracketed) {
            self.token.push(c);
            symbol = symbol || c != '\0' && !c.is_ascii_digit();
            self.index += 1;
            c = self.peek();
            bracketed = self.bracket(c, bracketed)?;
        }
        self.kind = if symbol { Token::Symbol } else { Token::Number };
        Ok(())
    }

    fn bracket(&self, c: char, inside: bool) -> Result<bool> {
        match c {
            '[' if inside => self.error("Nested ["),
            '[' => Ok(true),
            ']' if !inside => self.error("] without ["),
            ']' => Ok(false),
            _ => Ok(inside),
        }
    }

    fn integer(&self) -> Result<i32> {
        let digits = self.token.strip_prefix('+').unwrap_or(&self.token);
        digits.parse().or_else(|_| self.error(&format!("The number '{}' is not valid", truncate(&self.token))))
    }
}

fn is_symbol_char(c: char, digits: bool, period: bool) -> bool {
    c.is_ascii_alphabetic()
        || digits && c.is_ascii_digit()
        || matches!(c, '[' | ']' | '%' | '*' | '^' | '\'' | '"' | '_')
        || period && c == '.'
}

#[derive(Debug)]
enum Part {
    Factor(i32),
    Symbol { prefix: Option<usize>, unit: usize, exponent: i32 },
    Term(Vec<(bool, Part)>),
}

/// The parts of a unit expression, each with whether it is divided by.
type Term = Vec<(bool, Part)>;

struct Parser {
    lexer: Lexer,
    parts: usize,
    exponents: i32,
    nesting: usize,
    terms: usize,
}

fn parse(code: &str) -> Result<Term> {
    let lexer = Lexer::new(code)?;
    let mut parser = Parser { lexer, parts: 0, exponents: 0, nesting: 0, terms: 0 };
    let mut out = Vec::new();
    parser.term(true, false, &mut out)?;
    if parser.lexer.index != parser.lexer.source.len() {
        return Err("Expression was not parsed completely. Syntax Error?".into());
    }
    Ok(out)
}

impl Parser {
    fn term(&mut self, first: bool, divided: bool, out: &mut Term) -> Result<()> {
        self.terms += 1;
        if self.terms > 50 {
            return self.lexer.error("The unit expression is too complex (limit is 50 terms)");
        }
        match self.lexer.kind {
            Token::None if first => {
                out.push((divided, Part::Factor(1)));
                return Ok(());
            }
            Token::Solidus => {
                self.lexer.consume()?;
                return self.term(false, true, out);
            }
            Token::Annotation => {
                out.push((divided, Part::Factor(1)));
                self.lexer.consume()?;
            }
            _ => {
                let part = self.part()?;
                out.push((divided, part));
            }
        }
        let divided = match self.lexer.kind {
            Token::None | Token::Close => return Ok(()),
            Token::Solidus => {
                self.lexer.consume()?;
                true
            }
            Token::Period => {
                self.lexer.consume()?;
                false
            }
            Token::Annotation => false,
            _ => return self.lexer.error("Expected '/' or '.'"),
        };
        self.term(false, divided, out)
    }

    fn part(&mut self) -> Result<Part> {
        if matches!(self.lexer.kind, Token::Number | Token::Symbol) {
            self.parts += 1;
            if self.parts > 20 {
                return self.lexer.error("Too many components in the unit expression (limit is 20)");
            }
        }
        match self.lexer.kind {
            Token::Number => {
                let factor = Part::Factor(self.lexer.integer()?);
                self.lexer.consume()?;
                Ok(factor)
            }
            Token::Symbol => self.symbol(),
            Token::None => {
                self.lexer.error("unexpected end of expression looking for a symbol or a number")
            }
            Token::Open => {
                self.nesting += 1;
                if self.nesting > 10 {
                    return self.lexer.error("Brackets are nested too deeply (limit is 10)");
                }
                self.lexer.consume()?;
                let mut inner = Vec::new();
                self.term(true, false, &mut inner)?;
                self.nesting -= 1;
                if self.lexer.kind != Token::Close {
                    let found = self.lexer.kind.name();
                    let text = format!("Unexpected Token Type '{found}' looking for a close bracket");
                    return self.lexer.error(&text);
                }
                self.lexer.consume()?;
                Ok(Part::Term(inner))
            }
            _ => self.lexer.error("unexpected token looking for a symbol or a number"),
        }
    }

    fn symbol(&mut self) -> Result<Part> {
        let token = self.lexer.token.clone();
        let model = model();
        let prefixed = model.prefixes.iter().enumerate().find_map(|(i, (prefix, _))| {
            let unit = *model.by_code.get(token.strip_prefix(prefix.as_str())?)?;
            let known = &model.units[unit];
            (known.base || known.metric).then_some((Some(i), unit))
        });
        let found = prefixed.or_else(|| model.by_code.get(&token).map(|unit| (None, *unit)));
        let Some((prefix, unit)) = found else {
            return self.lexer.error(&format!("The unit '{}' is unknown", truncate(&token)));
        };
        self.lexer.consume()?;
        let mut exponent = 1;
        if self.lexer.kind == Token::Number {
            exponent = self.lexer.integer()?;
            if !(-30..=30).contains(&exponent) {
                let text = format!("The exponent {exponent} is too large (limit is +/-30)");
                return self.lexer.error(&text);
            }
            self.lexer.consume()?;
        }
        self.exponents += exponent.abs();
        if self.exponents > 60 {
            let text = "The exponents in the unit expression are too large in total (limit is 60)";
            return self.lexer.error(text);
        }
        Ok(Part::Symbol { prefix, unit, exponent })
    }
}

/// A factor and the powers of base units it applies to.
#[derive(Debug, Clone)]
struct Canonical {
    value: Decimal,
    units: Vec<(usize, i32)>,
}

impl Canonical {
    fn one() -> Canonical {
        let value = Decimal { precision: 31, digits: format!("1{}", zeros(30)), ..Decimal::one() };
        Canonical { value, units: Vec::new() }
    }

    fn apply(&mut self, factor: &Decimal, divided: bool) -> Result<()> {
        self.value =
            if divided { self.value.divide(factor)? } else { self.value.multiply(factor) };
        Ok(())
    }

    fn code(&self) -> String {
        let units = self.units.iter().map(|(unit, exponent)| {
            let code = &model().units[*unit].code;
            if *exponent == 1 { code.clone() } else { format!("{code}{exponent}") }
        });
        units.collect::<Vec<_>>().join(".")
    }
}

fn canonicalise(term: &Term) -> Result<Canonical> {
    let mut result = Canonical::one();
    for (divided, part) in term {
        let mut found = match part {
            Part::Factor(n) => {
                result.apply(&Decimal::parse(&n.to_string())?, *divided)?;
                continue;
            }
            Part::Term(term) => canonicalise(term)?,
            Part::Symbol { prefix, unit, exponent } => expand_symbol(*prefix, *unit, *exponent)?,
        };
        result.apply(&found.value, *divided)?;
        if *divided {
            found.units.iter_mut().for_each(|u| u.1 = -u.1);
        }
        result.units.extend(found.units);
    }
    // Each unit is merged into the nearest earlier use of the same one.
    for i in (0..result.units.len()).rev() {
        let (unit, exponent) = result.units[i];
        if let Some(j) = (0..i).rev().find(|j| result.units[*j].0 == unit) {
            result.units[j].1 += exponent;
            result.units.remove(i);
        }
    }
    result.units.retain(|u| u.1 != 0);
    result.units.sort_by(|a, b| model().units[a.0].code.cmp(&model().units[b.0].code));
    Ok(result)
}

fn expand_symbol(prefix: Option<usize>, unit: usize, exponent: i32) -> Result<Canonical> {
    let mut result = Canonical::one();
    let known = &model().units[unit];
    let times = |result: &mut Canonical, factor: &Decimal| {
        (0..exponent.abs()).try_for_each(|_| result.apply(factor, exponent < 0))
    };
    if known.base {
        result.units.push((unit, exponent));
    } else {
        let found = expand_defined(known)?;
        result.units.extend(found.units.iter().map(|u| (u.0, u.1 * exponent)));
        times(&mut result, &found.value)?;
    }
    if let Some(prefix) = prefix {
        times(&mut result, &model().prefixes[prefix].1)?;
    }
    Ok(result)
}

fn expand_defined(unit: &Unit) -> Result<Canonical> {
    let (units, value) = if !unit.special {
        (unit.units.as_str(), unit.value.clone().unwrap_or_else(Decimal::one))
    } else if let Some((units, factor)) = special(&unit.code) {
        (units, Decimal::parse(&factor.to_string())?)
    } else if matches!(unit.code.as_str(), "Cel" | "[degF]") {
        return Err("Not handled yet (special unit with offset from 0 at intersect)".into());
    } else {
        return Err("Not handled yet (special unit)".into());
    };
    let mut result = canonicalise(&parse(units)?)?;
    result.apply(&value, false)?;
    Ok(result)
}

/// The canonical form of one of these units. Kept, since the same few units come up again and again.
fn canonical(code: &str) -> Result<Canonical> {
    static CACHE: OnceLock<Mutex<Bounded<String, Result<Canonical>>>> = OnceLock::new();
    let cache = CACHE.get_or_init(|| Mutex::new(Bounded::new(10_000)));
    if let Some(found) = cache.lock().unwrap().get(code) {
        return found.clone();
    }
    let found = parse(code).and_then(|term| canonicalise(&term));
    let bytes = code.len() + found.as_ref().map_or_else(String::len, |c| c.value.digits.len() + std::mem::size_of_val(&c.units[..]));
    if bytes <= LONG {
        cache.lock().unwrap().insert(code.to_string(), found.clone(), bytes);
    }
    found
}

/// Whether the library takes a text for a number before an exponent: it compares it with the next one, as a `float`, and those
/// are the same from 2^24 on.
fn is_small_number(text: &str) -> bool {
    let text = text.trim_matches(|c| c <= ' ');
    let text = text.strip_suffix(['f', 'd']).unwrap_or(text);
    text.bytes().all(|b| !b.is_ascii_alphabetic()) && text.parse::<f32>().is_ok_and(|n| n != n + 1.0)
}

/// A value with its units.
#[derive(Debug, Clone)]
pub struct Pair {
    pub value: Decimal,
    pub code: String,
}

/// The problem with a unit code, if there is one.
pub fn validate(code: &str) -> Option<String> {
    parse(code).err()
}

/// The unit's base units, without the factor.
pub fn canonical_units(code: &str) -> Result<String> {
    match canonical(code) {
        Ok(found) => Ok(found.code()),
        Err(e) => Err(format!("Error processing {}: {e}", truncate(code))),
    }
}

pub fn is_comparable(a: &str, b: &str) -> Result<bool> {
    Ok(canonical_units(a)? == canonical_units(b)?)
}

pub fn canonical_form(pair: &Pair) -> Result<Pair> {
    let found = canonical(&pair.code)?;
    let mut value = pair.value.multiply(&found.value);
    if pair.value.is_whole() {
        value.settle_whole_number();
    }
    Ok(Pair { value, code: found.code() })
}

pub fn convert(value: &Decimal, from: &str, to: &str) -> Result<Decimal> {
    if from == to {
        return Ok(value.clone());
    }
    let (source, target) = (canonical(from)?, canonical(to)?);
    let (a, b) = (source.code(), target.code());
    if a != b {
        return Err(format!(
            "Unable to convert between units {} and {} as they do not have matching canonical forms ({a} and {b} respectively)",
            truncate(from),
            truncate(to)
        ));
    }
    let mut result = value.multiply(&source.value).divide(&target.value)?;
    if value.is_whole() {
        result.settle_whole_number();
    }
    Ok(result)
}

pub fn multiply(a: &Pair, b: &Pair) -> Result<Pair> {
    let code = format!("{}.{}", a.code, b.code);
    canonical_form(&Pair { value: a.value.multiply(&b.value), code })
}

pub fn divide(a: &Pair, b: &Pair) -> Result<Pair> {
    let group = |code: &str| {
        if code.contains(['/', '*']) { format!("({code})") } else { code.to_string() }
    };
    let code = format!("{}/{}", group(&a.code), group(&b.code));
    canonical_form(&Pair { value: a.value.divide(&b.value)?, code })
}

/// The kind of quantity a base or defined unit measures.
pub fn property(code: &str) -> Option<&'static str> {
    model().unit(code).map(|u| u.property.as_str())
}

/// The code without the brackets UCUM uses for units outside the SI.
pub fn common_display(code: &str) -> String {
    code.replace(['[', ']'], "")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn d(s: &str) -> Decimal {
        Decimal::parse(s).unwrap()
    }

    fn form(value: &str, code: &str) -> String {
        let pair = canonical_form(&Pair { value: d(value), code: code.into() }).unwrap();
        format!("{} {}", pair.value.to_text(), pair.code)
    }

    #[test]
    fn decimals_track_precision() {
        assert_eq!(d("1").divide(&d("3")).unwrap().to_text().len(), 3);
        assert_eq!(d("10").divide(&d("4")).unwrap().to_text(), "2.5");
        assert_eq!(d("1.20").multiply(&d("2")).to_text(), "2.40");
        assert_eq!(d("-0.0").to_text(), "-0.0");
        assert!(d("1").divide(&d("0")).is_err() && Decimal::parse("1.").is_err());
        assert_eq!(d("1.0").compare(&d("1")), Ordering::Equal);
        assert_eq!(d("-2").compare(&d("1")), Ordering::Less);
    }

    #[test]
    fn finds_canonical_forms() {
        assert_eq!(form("1", "km"), "1000 m");
        assert_eq!(form("4", "g/dL"), "40000 g.m-3");
        assert_eq!(canonical_units("m/s2").unwrap(), "m.s-2");
        assert_eq!(canonical_units("{tablets}").unwrap(), "");
        assert!(is_comparable("mg", "kg").unwrap() && !is_comparable("mg", "m").unwrap());
        assert_eq!(convert(&d("1"), "wk", "d").unwrap().compare(&d("7")), Ordering::Equal);
    }

    #[test]
    fn reports_bad_units() {
        assert_eq!(validate("mg"), None);
        let expected = "Error processing unit 'mgx': The unit 'mgx' is unknown' at position 0";
        assert_eq!(validate("mgx").as_deref(), Some(expected));
        assert!(canonical("Cel").is_err());
        assert!(validate("[in_i").is_some() && validate("m/").is_some());
    }
}
