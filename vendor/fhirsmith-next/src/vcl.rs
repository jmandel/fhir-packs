//! VCL, the ValueSet Compose Language (FHIR IG Guidance, `vcl.html`): a small, stateless
//! compiler from an expression to a FHIR ValueSet whose `compose` means what the
//! expression means.
//!
//! This module depends on nothing else in the server and does no I/O. It follows the shared
//! rules of `org.hl7.fhir.core`'s `VCLParser` and FHIRsmith's `vcl/vcl-parser.js` (tested by
//! the shared `fhir-test-cases/vcl/vcl-tests.json` suite): a disjunction is a list of
//! includes, a conjunction is one include (its filters ANDed) or an include of nested value
//! sets (intersected), and a top-level exclusion is `exclude`. A sub-expression that one
//! include cannot hold becomes an implicit value set `http://fhir.org/VCL?v1={expression}`
//! that compiles in its turn.
//!
//! Positions and lengths are counted in UTF-16 code units, as JavaScript counts them.

use serde::Serialize;
use std::collections::{HashMap, HashSet};
use std::fmt;

/// How deep brackets, round or curly, may nest (FHIRsmith's `MAX_VCL_DEPTH`).
pub const MAX_DEPTH: usize = 100;
/// The longest expression the `/VCL` endpoint takes, in UTF-16 code units (`vcl.js`).
pub const MAX_ENDPOINT_LENGTH: usize = 10_000;
/// The base of an implicit VCL value set url (`?v1={expression}` follows).
pub const IMPLICIT_BASE: &str = "http://fhir.org/VCL";
const VCL_URI_PREFIX: &str = "http://fhir.org/VCL?v1=";
/// The extension that carries the R6 `of` operator on a filter whose `op` is `=`.
pub const OF_EXTENSION: &str =
    "http://hl7.org/fhir/6.0/StructureDefinition/extension-ValueSet.compose.include.filter.op";

/// A VCL expression that does not parse.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VclError {
    /// the message without the position
    pub message: String,
    /// where parsing stopped, in UTF-16 code units
    pub position: Option<usize>,
}

impl fmt::Display for VclError {
    /// `{message} at position {position}` where it is known.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.position {
            Some(p) => write!(f, "{} at position {p}", self.message),
            None => f.write_str(&self.message),
        }
    }
}

impl std::error::Error for VclError {}

fn err<T>(message: impl Into<String>, position: i64) -> Result<T, VclError> {
    Err(VclError {
        message: message.into(),
        position: usize::try_from(position).ok(),
    })
}

fn no_system<T>() -> Result<T, VclError> {
    err(
        "A code or a filter in the expression has no code system: give it one with (system), or parse it with a default system",
        -1,
    )
}

/// The value set an expression compiles to. Serialises as FHIR JSON, in FHIR key order and
/// with its empty members left out.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ValueSet {
    #[serde(rename = "resourceType")]
    pub resource_type: &'static str,
    pub status: &'static str,
    pub compose: Compose,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct Compose {
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub include: Vec<ConceptSet>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub exclude: Vec<ConceptSet>,
}

/// An include or exclude, in FHIR element order. Its codes are the system's (all of them,
/// the listed ones, or those every filter selects), within every value set listed.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct ConceptSet {
    #[serde(skip_serializing_if = "String::is_empty")]
    pub system: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub version: String,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub concept: Vec<Concept>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub filter: Vec<Filter>,
    #[serde(rename = "valueSet", skip_serializing_if = "Vec::is_empty")]
    pub value_set: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Concept {
    #[serde(skip_serializing_if = "String::is_empty")]
    pub code: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Filter {
    #[serde(skip_serializing_if = "String::is_empty")]
    pub property: String,
    pub op: &'static str,
    /// the `of` operator, carried by an extension on `op` (`=`)
    #[serde(rename = "_op", skip_serializing_if = "Option::is_none")]
    pub op_extension: Option<OpExtension>,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub value: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct OpExtension {
    pub extension: Vec<CodeExtension>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct CodeExtension {
    pub url: &'static str,
    #[serde(rename = "valueCode")]
    pub value_code: &'static str,
}

impl Filter {
    /// Whether this is the `of` operator (`{value}.{property}`).
    pub fn is_of(&self) -> bool {
        self.op_extension
            .as_ref()
            .is_some_and(|e| e.extension.iter().any(|x| x.url == OF_EXTENSION))
    }
}

impl ValueSet {
    /// The value set as FHIR JSON.
    pub fn to_json(&self) -> serde_json::Value {
        serde_json::to_value(self).expect("a VCL value set serialises")
    }
    /// The value set as FHIR JSON text, as `JSON.stringify` writes it.
    pub fn to_json_string(&self) -> String {
        serde_json::to_string(self).expect("a VCL value set serialises")
    }
}

/// Whether a FHIR `ValueSet.compose.*.filter` JSON object carries the R6 `of` /
/// `property-value-of` operator (`op == "of"` or `op == "property-value-of"`, or
/// `_op.extension` with [`OF_EXTENSION`] and value `"of"` or `"property-value-of"`).
pub fn is_of_filter(f: &serde_json::Value) -> bool {
    matches!(f["op"].as_str(), Some("of" | "property-value-of"))
        || f["_op"]["extension"].as_array().is_some_and(|exts| {
            exts.iter().any(|e| {
                e["url"].as_str() == Some(OF_EXTENSION)
                    && matches!(
                        e["valueCode"]
                            .as_str()
                            .or_else(|| e["valueString"].as_str()),
                        Some("of" | "property-value-of")
                    )
            })
        })
}

/// The value set of an expression, without a url. A code, filter or `*` without a code
/// system is an error (use [`parse_with_system`] to supply a default system).
pub fn parse(expression: &str) -> Result<ValueSet, VclError> {
    parse_with_system(expression, "")
}

/// The value set of an expression, with `default_system` (`url` or `url|version`) applied
/// to every clause that names no code system of its own.
pub fn parse_with_system(expression: &str, default_system: &str) -> Result<ValueSet, VclError> {
    let syntax = parse_syntax(expression)?;
    let compose = to_compose(&syntax, default_system)?;
    Ok(ValueSet {
        resource_type: "ValueSet",
        status: "draft",
        compose,
        url: None,
    })
}

/// The value set of an expression with the url `cid:{hash}` made from its JSON (Java's
/// string hash of the text, as a positive number), as `/VCL` gives it.
pub fn compile(expression: &str) -> Result<ValueSet, VclError> {
    compile_with_system(expression, "")
}

/// [`compile`] with a default code system (`url` or `url|version`) for clauses without one
/// (`GET /VCL?vcl=...&system=...`).
pub fn compile_with_system(expression: &str, default_system: &str) -> Result<ValueSet, VclError> {
    let mut vs = parse_with_system(expression, default_system)?;
    vs.url = Some(format!("cid:{}", content_hash(&vs.to_json_string())));
    Ok(vs)
}

/// Whether the expression compiles to a valid value set (with no default system).
pub fn is_valid(expression: &str) -> bool {
    parse(expression).is_ok()
}

/// The canonical VCL of an expression written back from its syntax tree.
pub fn canonical(expression: &str) -> Result<String, VclError> {
    let syntax = parse_syntax(expression)?;
    Ok(render_expr(&syntax, false))
}

/// The hash in a compiled value set's `cid:` url: `s[0]*31^(n-1) + ... + s[n-1]` over the
/// UTF-16 code units of `text`, in 32-bit arithmetic, then its absolute value.
pub fn content_hash(text: &str) -> u32 {
    let hash = text
        .encode_utf16()
        .fold(0i32, |h, c| h.wrapping_mul(31).wrapping_add(i32::from(c)));
    hash.unsigned_abs()
}

/// The implicit value set url of an expression: `http://fhir.org/VCL?v1=` and the
/// expression percent-encoded to RFC 3986 unreserved characters (`A-Z a-z 0-9 - . _ ~`).
pub fn implicit_url(expression: &str) -> String {
    format!("{VCL_URI_PREFIX}{}", encode_component(expression))
}

/// Strictly decodes an implicit VCL value set URL (`http://fhir.org/VCL?v1={expr}` or the
/// legacy `http://fhir.org/VCL/{expr}`): `None` when `url` is not a VCL URL, `Some(Err(..))`
/// when percent-encoding or UTF-8 is invalid (a `+` stays `+`, never a space).
pub fn implicit_expression_strict(url: &str) -> Option<Result<String, VclError>> {
    if let Some(rest) = url.strip_prefix(VCL_URI_PREFIX) {
        return Some(percent_decode_strict(rest));
    }
    if let Some(path) = url.strip_prefix("http://fhir.org/VCL/") {
        return Some(percent_decode_strict(path));
    }
    None
}

/// The expression of an implicit VCL value set url, `None` when `url` is not a valid one.
pub fn implicit_expression(url: &str) -> Option<String> {
    implicit_expression_strict(url).and_then(Result::ok)
}

fn percent_decode_strict(s: &str) -> Result<String, VclError> {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            if i + 2 >= bytes.len() {
                return err("The VCL in the URL is not validly percent-encoded", -1);
            }
            let (Some(hi), Some(lo)) = (hex(bytes[i + 1]), hex(bytes[i + 2])) else {
                return err("The VCL in the URL is not validly percent-encoded", -1);
            };
            out.push((hi << 4) | lo);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8(out).map_err(|_| VclError {
        message: "The VCL in the URL is not validly percent-encoded".to_owned(),
        position: None,
    })
}

fn hex(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

/// RFC 3986 unreserved characters only (`A-Z a-z 0-9 - . _ ~`), matching FHIRsmith's
/// `percentEncode` (`encodeURIComponent` with `! ' ( ) *` encoded as well).
fn encode_component(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for b in text.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

// ---------------------------------------------------------------- lexer

fn is_js_space(c: u16) -> bool {
    matches!(
        c,
        0x09..=0x0D
            | 0x20
            | 0xA0
            | 0x1680
            | 0x2000..=0x200A
            | 0x2028
            | 0x2029
            | 0x202F
            | 0x205F
            | 0x3000
            | 0xFEFF
    )
}

fn ascii(c: u16) -> Option<u8> {
    u8::try_from(c).ok().filter(u8::is_ascii)
}

/// URI characters after the scheme: the grammar's class minus `;`, `,`, `^`, `{` and `}`.
fn is_uri_char(c: u16) -> bool {
    ascii(c).is_some_and(|b| {
        b.is_ascii_alphanumeric()
            || matches!(
                b,
                b'?' | b'='
                    | b':'
                    | b'&'
                    | b'_'
                    | b'%'
                    | b'+'
                    | b'-'
                    | b'.'
                    | b'@'
                    | b'#'
                    | b'$'
                    | b'!'
                    | b'/'
            )
    })
}

/// Version characters after `|`: anything except `|`, `(`, `)`, `{`, `}`, `;`, `,` or whitespace.
fn is_version_char(c: u16) -> bool {
    !is_js_space(c)
        && !matches!(
            ascii(c),
            Some(b'|' | b'(' | b')' | b'{' | b'}' | b';' | b',')
        )
}

fn is_code_char(c: u16) -> bool {
    ascii(c).is_some_and(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

fn is_letter(c: u16) -> bool {
    ascii(c).is_some_and(|b| b.is_ascii_alphabetic())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Dash,
    Open,
    Close,
    LCurly,
    RCurly,
    Semi,
    Comma,
    Dot,
    Star,
    Eq,
    IsA,
    IsNotA,
    DescOf,
    Regex,
    In,
    NotIn,
    Generalizes,
    ChildOf,
    DescLeaf,
    Exists,
    Uri,
    SCode,
    Quoted,
    Eof,
}

impl Kind {
    fn name(self) -> &'static str {
        match self {
            Kind::Dash => "DASH",
            Kind::Open => "OPEN",
            Kind::Close => "CLOSE",
            Kind::LCurly => "LCRLY",
            Kind::RCurly => "RCRLY",
            Kind::Semi => "SEMI",
            Kind::Comma => "COMMA",
            Kind::Dot => "DOT",
            Kind::Star => "STAR",
            Kind::Eq => "EQ",
            Kind::IsA => "IS_A",
            Kind::IsNotA => "IS_NOT_A",
            Kind::DescOf => "DESC_OF",
            Kind::Regex => "REGEX",
            Kind::In => "IN",
            Kind::NotIn => "NOT_IN",
            Kind::Generalizes => "GENERALIZES",
            Kind::ChildOf => "CHILD_OF",
            Kind::DescLeaf => "DESC_LEAF",
            Kind::Exists => "EXISTS",
            Kind::Uri => "URI",
            Kind::SCode => "SCODE",
            Kind::Quoted => "QUOTED_VALUE",
            Kind::Eof => "EOF",
        }
    }

    fn operator(self) -> Option<&'static str> {
        Some(match self {
            Kind::Eq => "=",
            Kind::IsA => "is-a",
            Kind::IsNotA => "is-not-a",
            Kind::DescOf => "descendent-of",
            Kind::Regex => "regex",
            Kind::In => "in",
            Kind::NotIn => "not-in",
            Kind::Generalizes => "generalizes",
            Kind::ChildOf => "child-of",
            Kind::DescLeaf => "descendent-leaf",
            Kind::Exists => "exists",
            _ => return None,
        })
    }

    fn symbol(self) -> &'static str {
        match self {
            Kind::Eq => "=",
            Kind::IsA => "<<",
            Kind::IsNotA => "~<<",
            Kind::DescOf => "<",
            Kind::Regex => "/",
            Kind::In => "^",
            Kind::NotIn => "~^",
            Kind::Generalizes => ">>",
            Kind::ChildOf => "<!",
            Kind::DescLeaf => "!!<",
            Kind::Exists => "?",
            _ => "",
        }
    }
}

#[derive(Debug, Clone)]
struct Token {
    kind: Kind,
    value: String,
    position: i64,
}

struct Lexer {
    input: Vec<u16>,
    pos: usize,
}

impl Lexer {
    fn new(text: &str) -> Self {
        Lexer {
            input: text.encode_utf16().collect(),
            pos: 0,
        }
    }

    fn at(&self, i: usize) -> u16 {
        self.input.get(i).copied().unwrap_or(0)
    }

    fn text(&self, from: usize, to: usize) -> String {
        String::from_utf16_lossy(&self.input[from..to])
    }

    fn quoted(&mut self, start: usize) -> Result<Token, VclError> {
        let mut value: Vec<u16> = Vec::new();
        self.pos += 1;
        while self.pos < self.input.len() {
            let ch = self.input[self.pos];
            if ch == u16::from(b'"') {
                self.pos += 1;
                return Ok(Token {
                    kind: Kind::Quoted,
                    value: String::from_utf16_lossy(&value),
                    position: start as i64,
                });
            } else if ch == u16::from(b'\\') {
                let escaped = self.at(self.pos + 1);
                if escaped != u16::from(b'"') && escaped != u16::from(b'\\') {
                    return err(
                        "Only \\\" and \\\\ can be escaped in a quoted value",
                        self.pos as i64,
                    );
                }
                value.push(escaped);
                self.pos += 2;
            } else if ch == u16::from(b'\n') || ch == u16::from(b'\r') {
                return err("A quoted value can't contain a newline", self.pos as i64);
            } else {
                value.push(ch);
                self.pos += 1;
            }
        }
        err("Unterminated quoted string", start as i64)
    }

    /// Whether a URI starts at `self.pos`: one or more letters followed by `:`.
    fn at_uri(&self) -> bool {
        let mut i = self.pos;
        while i < self.input.len() && is_letter(self.input[i]) {
            i += 1;
        }
        i > self.pos && self.at(i) == u16::from(b':')
    }

    /// A URI at `start` (letters, `:`, at least one URI character, optional `|version`).
    fn read_uri(&mut self, start: usize) -> Result<Token, VclError> {
        while self.pos < self.input.len() && is_letter(self.input[self.pos]) {
            self.pos += 1;
        }
        self.pos += 1; // ':'
        let rest_start = self.pos;
        while self.pos < self.input.len() && is_uri_char(self.input[self.pos]) {
            self.pos += 1;
        }
        if self.pos == rest_start {
            return err("A URI needs something after the scheme", start as i64);
        }
        if self.pos < self.input.len() && self.input[self.pos] == u16::from(b'|') {
            self.pos += 1;
            while self.pos < self.input.len() && is_version_char(self.input[self.pos]) {
                self.pos += 1;
            }
        }
        Ok(Token {
            kind: Kind::Uri,
            value: self.text(start, self.pos),
            position: start as i64,
        })
    }

    fn tokenize(mut self) -> Result<Vec<Token>, VclError> {
        let mut tokens = Vec::new();
        let len = self.input.len();
        while self.pos < len {
            let ch = self.input[self.pos];
            if ch == u16::from(b' ') || ch == u16::from(b'\t') {
                self.pos += 1;
                continue;
            }
            let start = self.pos;
            if ch == u16::from(b'\n') || ch == u16::from(b'\r') {
                return err("Newlines are not allowed in VCL", start as i64);
            }
            let next = self.at(self.pos + 1);
            let after = self.at(self.pos + 2);
            let is = |c: u16, b: u8| c == u16::from(b);
            let (kind, width) = match ascii(ch).map(char::from) {
                Some('-') => (Kind::Dash, 1),
                Some('(') => (Kind::Open, 1),
                Some(')') => (Kind::Close, 1),
                Some('{') => (Kind::LCurly, 1),
                Some('}') => (Kind::RCurly, 1),
                Some(';') => (Kind::Semi, 1),
                Some(',') => (Kind::Comma, 1),
                Some('.') => (Kind::Dot, 1),
                Some('*') => (Kind::Star, 1),
                Some('=') => (Kind::Eq, 1),
                Some('/') => (Kind::Regex, 1),
                Some('^') => (Kind::In, 1),
                Some('?') => (Kind::Exists, 1),
                Some('>') if is(next, b'>') => (Kind::Generalizes, 2),
                Some('<') if is(next, b'<') => (Kind::IsA, 2),
                Some('<') if is(next, b'!') => (Kind::ChildOf, 2),
                Some('<') => (Kind::DescOf, 1),
                Some('~') if is(next, b'<') && is(after, b'<') => (Kind::IsNotA, 3),
                Some('~') if is(next, b'^') => (Kind::NotIn, 2),
                Some('!') if is(next, b'!') && is(after, b'<') => (Kind::DescLeaf, 3),
                Some('"') => {
                    let token = self.quoted(start)?;
                    tokens.push(token);
                    continue;
                }
                Some(_) if self.at_uri() => {
                    let token = self.read_uri(start)?;
                    tokens.push(token);
                    continue;
                }
                Some(c) if c.is_ascii_alphanumeric() => {
                    while self.pos < len && is_code_char(self.input[self.pos]) {
                        self.pos += 1;
                    }
                    tokens.push(Token {
                        kind: Kind::SCode,
                        value: self.text(start, self.pos),
                        position: start as i64,
                    });
                    continue;
                }
                _ => {
                    // PR `#492` (`cc5fb8ef`, `vcl-parser.js`): preserve UTF-16 surrogate pairs
                    // in error messages while replacing lone surrogates with U+FFFD.
                    let end = if (0xD800..=0xDBFF).contains(&ch)
                        && (0xDC00..=0xDFFF).contains(&self.at(self.pos + 1))
                    {
                        self.pos + 2
                    } else {
                        self.pos + 1
                    };
                    let ch = self.text(self.pos, end);
                    return err(format!("Unexpected character: {ch}"), start as i64);
                }
            };
            tokens.push(Token {
                kind,
                value: self.text(start, start + width),
                position: start as i64,
            });
            self.pos += width;
        }
        tokens.push(Token {
            kind: Kind::Eof,
            value: String::new(),
            position: self.pos as i64,
        });
        Ok(tokens)
    }
}

// ---------------------------------------------------------------- syntax

#[derive(Debug, Clone, PartialEq, Eq)]
enum Expr {
    Or(Vec<Expr>),
    And(Vec<Expr>),
    Minus(Box<Expr>, Box<Expr>),
    Scope {
        system: String,
        version: String,
        inner: Box<Expr>,
    },
    Star,
    Code(String),
    Filter {
        property: String,
        op: Kind,
        value: FilterVal,
    },
    Of {
        source: FilterVal,
        property: String,
    },
    Vs(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum FilterVal {
    Code(String),
    Quoted(String),
    Codes(Vec<String>),
    Uri(String),
    Star,
    Filters(Vec<Expr>),
}

impl Expr {
    fn is_compound(&self) -> bool {
        matches!(self, Expr::Or(_) | Expr::And(_) | Expr::Minus(_, _))
    }
}

struct Parser {
    tokens: Vec<Token>,
    pos: usize,
    depth: usize,
}

static EOF: Token = Token {
    kind: Kind::Eof,
    value: String::new(),
    position: -1,
};

fn parse_syntax(expression: &str) -> Result<Expr, VclError> {
    if expression.encode_utf16().all(is_js_space) {
        return err("VCL expression cannot be empty", -1);
    }
    let tokens = Lexer::new(expression).tokenize()?;
    let mut parser = Parser {
        tokens,
        pos: 0,
        depth: 0,
    };
    let expr = parser.expr()?;
    parser.expect(Kind::Eof)?;
    Ok(expr)
}

fn is_operator(kind: Kind) -> bool {
    kind.operator().is_some()
}

fn split_system_uri(uri: &str) -> (String, String) {
    match uri.split_once('|') {
        Some((s, v)) => (s.to_owned(), v.to_owned()),
        None => (uri.to_owned(), String::new()),
    }
}

impl Parser {
    fn current(&self) -> &Token {
        self.tokens.get(self.pos).unwrap_or(&EOF)
    }
    fn kind(&self) -> Kind {
        self.current().kind
    }
    fn peek(&self, n: usize) -> Kind {
        self.tokens.get(self.pos + n).map_or(Kind::Eof, |t| t.kind)
    }
    fn take(&mut self) -> Token {
        let t = self.current().clone();
        self.pos += 1;
        t
    }

    fn expect(&self, expected: Kind) -> Result<(), VclError> {
        let current = self.current();
        if current.kind != expected {
            return err(
                format!(
                    "Expected {} but got {}",
                    expected.name(),
                    current.kind.name()
                ),
                current.position,
            );
        }
        Ok(())
    }

    fn consume(&mut self, expected: Kind) -> Result<Token, VclError> {
        self.expect(expected)?;
        Ok(self.take())
    }

    fn enter(&mut self, pos: i64) -> Result<(), VclError> {
        self.depth += 1;
        if self.depth > MAX_DEPTH {
            return err(
                format!("The expression nests more than {MAX_DEPTH} levels deep"),
                pos,
            );
        }
        Ok(())
    }

    fn is_system_uri(&self) -> bool {
        self.kind() == Kind::Open && self.peek(1) == Kind::Uri && self.peek(2) == Kind::Close
    }

    fn expr(&mut self) -> Result<Expr, VclError> {
        let first = self.sub()?;
        let joiner = self.kind();
        match joiner {
            Kind::Comma | Kind::Semi => {
                let mut parts = vec![first];
                while self.kind() == joiner {
                    self.take();
                    parts.push(self.sub()?);
                }
                let other = if joiner == Kind::Comma {
                    Kind::Semi
                } else {
                    Kind::Comma
                };
                if self.kind() == other || self.kind() == Kind::Dash {
                    return err(
                        "Use brackets to mix ',', ';' and '-'",
                        self.current().position,
                    );
                }
                Ok(if joiner == Kind::Comma {
                    Expr::And(parts)
                } else {
                    Expr::Or(parts)
                })
            }
            Kind::Dash => {
                self.take();
                let b = self.sub()?;
                if matches!(self.kind(), Kind::Comma | Kind::Semi | Kind::Dash) {
                    return err(
                        "Use brackets to mix ',', ';' and '-'",
                        self.current().position,
                    );
                }
                Ok(Expr::Minus(Box::new(first), Box::new(b)))
            }
            _ => Ok(first),
        }
    }

    fn sub(&mut self) -> Result<Expr, VclError> {
        let scope = if self.is_system_uri() {
            self.take();
            let uri = self.consume(Kind::Uri)?.value;
            self.consume(Kind::Close)?;
            Some(split_system_uri(&uri))
        } else {
            None
        };
        let inner = if self.kind() == Kind::Open {
            let open = self.take();
            self.enter(open.position)?;
            let e = self.expr()?;
            self.consume(Kind::Close)?;
            self.depth -= 1;
            e
        } else {
            self.simple()?
        };
        Ok(match scope {
            Some((system, version)) => Expr::Scope {
                system,
                version,
                inner: Box::new(inner),
            },
            None => inner,
        })
    }

    fn simple(&mut self) -> Result<Expr, VclError> {
        let tok = self.current().clone();
        match tok.kind {
            Kind::Star => {
                self.take();
                if self.kind() == Kind::Dot {
                    self.of_rest(FilterVal::Star)
                } else {
                    Ok(Expr::Star)
                }
            }
            Kind::In => self.include_vs(),
            Kind::SCode | Kind::Quoted => {
                let code = self.code()?;
                if is_operator(self.kind()) {
                    self.filter_rest(code)
                } else if self.kind() == Kind::Dot {
                    self.of_rest(FilterVal::Code(code))
                } else {
                    Ok(Expr::Code(code))
                }
            }
            Kind::Uri => {
                let uri = self.take().value;
                if self.kind() != Kind::Dot {
                    return err(
                        "A URI here must be followed by '.' and a property",
                        self.current().position,
                    );
                }
                self.of_rest(FilterVal::Uri(uri))
            }
            Kind::LCurly => {
                let value = self.braces()?;
                if self.kind() != Kind::Dot {
                    return err(
                        "A list here must be followed by '.' and a property",
                        self.current().position,
                    );
                }
                self.of_rest(value)
            }
            _ => err("Expected a code, a filter, '*', '^' or '('", tok.position),
        }
    }

    fn include_vs(&mut self) -> Result<Expr, VclError> {
        self.consume(Kind::In)?;
        if self.kind() == Kind::Uri {
            Ok(Expr::Vs(self.take().value))
        } else if self.is_system_uri() {
            self.take();
            let uri = self.consume(Kind::Uri)?.value;
            self.consume(Kind::Close)?;
            Ok(Expr::Vs(uri))
        } else {
            err("Expected a URI after '^'", self.current().position)
        }
    }

    fn filter_rest(&mut self, property: String) -> Result<Expr, VclError> {
        let op = self.take().kind;
        let value = match op {
            Kind::Regex => {
                if self.kind() != Kind::Quoted {
                    return err("A regex must be a quoted value", self.current().position);
                }
                if self.current().value.is_empty() {
                    return err("A regex can't be empty", self.current().position);
                }
                FilterVal::Quoted(self.take().value)
            }
            Kind::In | Kind::NotIn => {
                if self.kind() == Kind::Uri {
                    FilterVal::Uri(self.take().value)
                } else if self.kind() == Kind::LCurly {
                    self.braces()?
                } else {
                    return err(
                        "Expected a list of codes or filters, or a URI",
                        self.current().position,
                    );
                }
            }
            Kind::Exists => {
                let pos = self.current().position;
                let code = self.code()?;
                if code != "true" && code != "false" {
                    return err("'?' takes true or false", pos);
                }
                FilterVal::Code(code)
            }
            _ => FilterVal::Code(self.code()?),
        };
        Ok(Expr::Filter {
            property,
            op,
            value,
        })
    }

    fn of_rest(&mut self, source: FilterVal) -> Result<Expr, VclError> {
        self.consume(Kind::Dot)?;
        let property = self.code()?;
        Ok(Expr::Of { source, property })
    }

    fn braces(&mut self) -> Result<FilterVal, VclError> {
        let open = self.consume(Kind::LCurly)?;
        let t1 = self.kind();
        let t2 = self.peek(1);
        let is_filter = matches!(t1, Kind::LCurly | Kind::Star | Kind::Uri)
            || (matches!(t1, Kind::SCode | Kind::Quoted) && (is_operator(t2) || t2 == Kind::Dot));
        if is_filter {
            self.enter(open.position)?;
            let mut filters = vec![self.list_filter()?];
            while self.kind() == Kind::Comma {
                self.take();
                filters.push(self.list_filter()?);
            }
            self.consume(Kind::RCurly)?;
            self.depth -= 1;
            return Ok(FilterVal::Filters(filters));
        }
        let mut codes = vec![self.code()?];
        while self.kind() == Kind::Comma {
            self.take();
            codes.push(self.code()?);
        }
        if codes.len() < 2 {
            return err("A list of codes has at least two", open.position);
        }
        self.consume(Kind::RCurly)?;
        Ok(FilterVal::Codes(codes))
    }

    fn list_filter(&mut self) -> Result<Expr, VclError> {
        let e = self.simple()?;
        if !matches!(e, Expr::Filter { .. } | Expr::Of { .. }) {
            return err("Expected a filter", self.current().position);
        }
        Ok(e)
    }

    fn code(&mut self) -> Result<String, VclError> {
        let tok = self.current();
        if tok.kind == Kind::Quoted && tok.value.is_empty() {
            return err("A quoted code or value can't be empty", tok.position);
        }
        match tok.kind {
            Kind::SCode | Kind::Quoted => Ok(self.take().value),
            _ => err("Expected code", tok.position),
        }
    }
}

// ---------------------------------------------------------------- rendering

fn quote(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 2);
    out.push('"');
    for c in text.chars() {
        if c == '"' || c == '\\' {
            out.push('\\');
        }
        out.push(c);
    }
    out.push('"');
    out
}

fn render_code(code: &str) -> String {
    let simple = code
        .bytes()
        .next()
        .is_some_and(|b| b.is_ascii_alphanumeric())
        && code
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_');
    if simple { code.to_owned() } else { quote(code) }
}

fn render_val(v: &FilterVal, enc: bool) -> String {
    let lit = |s: &str| {
        if enc {
            encode_component(s)
        } else {
            s.to_owned()
        }
    };
    match v {
        FilterVal::Code(c) => lit(&render_code(c)),
        FilterVal::Quoted(s) => lit(&quote(s)),
        FilterVal::Codes(list) => {
            let joined = list
                .iter()
                .map(|c| render_code(c))
                .collect::<Vec<_>>()
                .join(",");
            lit(&format!("{{{joined}}}"))
        }
        FilterVal::Uri(u) => lit(u),
        FilterVal::Star => lit("*"),
        FilterVal::Filters(list) => {
            let sep = lit(",");
            let inner = list
                .iter()
                .map(|f| render_expr(f, enc))
                .collect::<Vec<_>>()
                .join(&sep);
            format!("{}{inner}{}", lit("{"), lit("}"))
        }
    }
}

fn render_expr(e: &Expr, enc: bool) -> String {
    let lit = |s: &str| {
        if enc {
            encode_component(s)
        } else {
            s.to_owned()
        }
    };
    let bracketed = |p: &Expr| format!("{}{}{}", lit("("), render_expr(p, enc), lit(")"));
    let inner = |p: &Expr| {
        if p.is_compound() {
            bracketed(p)
        } else {
            render_expr(p, enc)
        }
    };
    match e {
        Expr::Or(parts) => {
            let sep = lit(";");
            parts.iter().map(inner).collect::<Vec<_>>().join(&sep)
        }
        Expr::And(parts) => {
            let sep = lit(",");
            parts.iter().map(inner).collect::<Vec<_>>().join(&sep)
        }
        Expr::Minus(a, b) => format!("{}{}{}", bracketed(a), lit("-"), bracketed(b)),
        Expr::Scope {
            system,
            version,
            inner: body,
        } => {
            let prefix = if version.is_empty() {
                lit(&format!("({system})"))
            } else {
                lit(&format!("({system}|{version})"))
            };
            let rhs = if body.is_compound() || matches!(body.as_ref(), Expr::Scope { .. }) {
                bracketed(body)
            } else {
                render_expr(body, enc)
            };
            format!("{prefix}{rhs}")
        }
        Expr::Star => lit("*"),
        Expr::Code(c) => lit(&render_code(c)),
        Expr::Filter {
            property,
            op,
            value,
        } => {
            format!(
                "{}{}",
                lit(&format!("{}{}", render_code(property), op.symbol())),
                render_val(value, enc)
            )
        }
        Expr::Of { source, property } => {
            let dot = if matches!(source, FilterVal::Uri(_)) {
                " ."
            } else {
                "."
            };
            format!(
                "{}{}",
                render_val(source, enc),
                lit(&format!("{dot}{}", render_code(property)))
            )
        }
        Expr::Vs(uri) => lit(&format!("^{uri}")),
    }
}

// ---------------------------------------------------------------- lowering

#[derive(Clone, Copy)]
struct Scope<'a> {
    system: &'a str,
    version: &'a str,
}

const NO_SCOPE: Scope<'static> = Scope {
    system: "",
    version: "",
};

fn is_systemless(cs: &ConceptSet) -> bool {
    cs.system.is_empty()
        && (!cs.concept.is_empty() || !cs.filter.is_empty() || cs.value_set.is_empty())
}

fn is_codes_only(cs: &ConceptSet) -> bool {
    !cs.concept.is_empty() && cs.filter.is_empty() && cs.value_set.is_empty()
}

fn new_set(scope: Scope<'_>) -> ConceptSet {
    ConceptSet {
        system: scope.system.to_owned(),
        version: scope.version.to_owned(),
        ..ConceptSet::default()
    }
}

fn checked(list: Vec<ConceptSet>) -> Result<Vec<ConceptSet>, VclError> {
    if list.iter().any(is_systemless) {
        return no_system();
    }
    Ok(list)
}

/// Memoised lowering state for one `&'a Expr` tree: avoids O(depth * size) or exponential
/// re-traversals when nested implicit value sets check for missing systems (`e92d64c0`) or
/// render percent-encoded canonical VCL (`vcl/vcl-parser.js`).
#[derive(Default)]
struct LowerCtx<'a> {
    systemless_cache: HashMap<*const Expr, bool>,
    render_enc_cache: HashMap<*const Expr, std::rc::Rc<str>>,
    _tree: std::marker::PhantomData<&'a Expr>,
}

impl<'a> LowerCtx<'a> {
    /// Whether `e` has a code, filter, `of` or `*` with no enclosing `(system)` scope.
    /// Memoised once per AST node (FHIRsmith `systemless`, `e92d64c0`).
    fn systemless(&mut self, e: &'a Expr) -> bool {
        let key = std::ptr::from_ref(e);
        if let Some(&cached) = self.systemless_cache.get(&key) {
            return cached;
        }
        let result = match e {
            Expr::Code(_) | Expr::Filter { .. } | Expr::Of { .. } | Expr::Star => true,
            Expr::And(parts) | Expr::Or(parts) => parts.iter().any(|p| self.systemless(p)),
            Expr::Minus(a, b) => self.systemless(a) || self.systemless(b),
            // a scope gives what's in it a system, and a value set needs none
            Expr::Scope { .. } | Expr::Vs(_) => false,
        };
        self.systemless_cache.insert(key, result);
        result
    }

    fn check_has_system(&mut self, e: &'a Expr) -> Result<(), VclError> {
        if self.systemless(e) {
            return no_system();
        }
        Ok(())
    }

    /// Percent-encoded canonical VCL for `e`, memoised per AST node.
    fn render_enc(&mut self, e: &'a Expr) -> std::rc::Rc<str> {
        let key = std::ptr::from_ref(e);
        if let Some(cached) = self.render_enc_cache.get(&key) {
            return cached.clone();
        }
        let rendered: String = match e {
            Expr::Or(parts) => self.render_joined_enc(parts, "%3B"),
            Expr::And(parts) => self.render_joined_enc(parts, "%2C"),
            Expr::Minus(a, b) => {
                let ra = self.render_enc(a);
                let rb = self.render_enc(b);
                format!("%28{ra}%29-%28{rb}%29")
            }
            Expr::Scope {
                system,
                version,
                inner: body,
            } => {
                let prefix = if version.is_empty() {
                    encode_component(&format!("({system})"))
                } else {
                    encode_component(&format!("({system}|{version})"))
                };
                let rb = self.render_enc(body);
                if body.is_compound() || matches!(body.as_ref(), Expr::Scope { .. }) {
                    format!("{prefix}%28{rb}%29")
                } else {
                    format!("{prefix}{rb}")
                }
            }
            Expr::Star => "%2A".to_owned(),
            Expr::Code(c) => encode_component(&render_code(c)),
            Expr::Filter {
                property,
                op,
                value,
            } => {
                format!(
                    "{}{}",
                    encode_component(&format!("{}{}", render_code(property), op.symbol())),
                    self.render_val_enc(value)
                )
            }
            Expr::Of { source, property } => {
                let dot = if matches!(source, FilterVal::Uri(_)) {
                    " ."
                } else {
                    "."
                };
                format!(
                    "{}{}",
                    self.render_val_enc(source),
                    encode_component(&format!("{dot}{}", render_code(property)))
                )
            }
            Expr::Vs(uri) => encode_component(&format!("^{uri}")),
        };
        let rc: std::rc::Rc<str> = rendered.into();
        self.render_enc_cache.insert(key, rc.clone());
        rc
    }

    fn render_joined_enc(&mut self, parts: &'a [Expr], sep: &str) -> String {
        let mut out = String::new();
        for (i, p) in parts.iter().enumerate() {
            if i > 0 {
                out.push_str(sep);
            }
            let r = self.render_enc(p);
            if p.is_compound() {
                out.push_str("%28");
                out.push_str(&r);
                out.push_str("%29");
            } else {
                out.push_str(&r);
            }
        }
        out
    }

    fn render_val_enc(&mut self, v: &'a FilterVal) -> String {
        match v {
            FilterVal::Code(c) => encode_component(&render_code(c)),
            FilterVal::Quoted(s) => encode_component(&quote(s)),
            FilterVal::Codes(list) => {
                let joined = list
                    .iter()
                    .map(|c| render_code(c))
                    .collect::<Vec<_>>()
                    .join(",");
                encode_component(&format!("{{{joined}}}"))
            }
            FilterVal::Uri(u) => encode_component(u),
            FilterVal::Star => "%2A".to_owned(),
            FilterVal::Filters(list) => {
                let mut out = String::from("%7B");
                for (i, f) in list.iter().enumerate() {
                    if i > 0 {
                        out.push_str("%2C");
                    }
                    out.push_str(&self.render_enc(f));
                }
                out.push_str("%7D");
                out
            }
        }
    }
}

fn nested_url<'a>(
    e: &'a Expr,
    scope: Scope<'_>,
    ctx: &mut LowerCtx<'a>,
) -> Result<String, VclError> {
    if scope.system.is_empty() {
        ctx.check_has_system(e)?;
    }
    let rendered = ctx.render_enc(e);
    if !scope.system.is_empty() && !matches!(e, Expr::Scope { .. }) {
        let prefix = if scope.version.is_empty() {
            format!("({})(", scope.system)
        } else {
            format!("({}|{})(", scope.system, scope.version)
        };
        return Ok(format!(
            "{VCL_URI_PREFIX}{}{rendered}%29",
            encode_component(&prefix),
        ));
    }
    Ok(format!("{VCL_URI_PREFIX}{rendered}"))
}

fn nested_filter_list_url<'a>(
    list: &'a [Expr],
    scope: Scope<'_>,
    ctx: &mut LowerCtx<'a>,
) -> Result<String, VclError> {
    if scope.system.is_empty() && list.iter().any(|f| ctx.systemless(f)) {
        return no_system();
    }
    let rendered = ctx.render_joined_enc(list, "%2C");
    if !scope.system.is_empty() {
        let prefix = if scope.version.is_empty() {
            format!("({})(", scope.system)
        } else {
            format!("({}|{})(", scope.system, scope.version)
        };
        return Ok(format!(
            "{VCL_URI_PREFIX}{}{rendered}%29",
            encode_component(&prefix),
        ));
    }
    Ok(format!("{VCL_URI_PREFIX}{rendered}"))
}

fn implicit_set<'a>(
    e: &'a Expr,
    scope: Scope<'_>,
    ctx: &mut LowerCtx<'a>,
) -> Result<ConceptSet, VclError> {
    let mut cs = new_set(NO_SCOPE);
    cs.value_set.push(nested_url(e, scope, ctx)?);
    Ok(cs)
}

fn to_compose(tree: &Expr, default_system: &str) -> Result<Compose, VclError> {
    let (def_sys, def_ver) = if default_system.is_empty() {
        (String::new(), String::new())
    } else {
        split_system_uri(default_system)
    };
    let mut e = tree;
    let mut scope = Scope {
        system: &def_sys,
        version: &def_ver,
    };
    while let Expr::Scope {
        system,
        version,
        inner,
    } = e
    {
        scope = Scope { system, version };
        e = inner;
    }
    let mut ctx = LowerCtx::default();
    if let Expr::Minus(a, b) = e {
        return Ok(Compose {
            include: checked(includes(a, scope, &mut ctx)?)?,
            exclude: checked(includes(b, scope, &mut ctx)?)?,
        });
    }
    Ok(Compose {
        include: checked(includes(e, scope, &mut ctx)?)?,
        exclude: vec![],
    })
}

fn includes<'a>(
    e: &'a Expr,
    scope: Scope<'_>,
    ctx: &mut LowerCtx<'a>,
) -> Result<Vec<ConceptSet>, VclError> {
    match e {
        Expr::Scope {
            system,
            version,
            inner,
        } => includes(inner, Scope { system, version }, ctx),
        Expr::Or(parts) => {
            let mut list: Vec<ConceptSet> = Vec::new();
            let mut codes_only: HashMap<(String, String), (usize, HashSet<String>)> =
                HashMap::new();
            for p in parts {
                for cs in includes(p, scope, ctx)? {
                    if is_codes_only(&cs) {
                        let key = (cs.system.clone(), cs.version.clone());
                        if let Some((idx, seen)) = codes_only.get_mut(&key) {
                            for c in cs.concept {
                                if seen.insert(c.code.clone()) {
                                    list[*idx].concept.push(c);
                                }
                            }
                            continue;
                        }
                        let seen: HashSet<String> =
                            cs.concept.iter().map(|c| c.code.clone()).collect();
                        let idx = list.len();
                        list.push(cs);
                        codes_only.insert(key, (idx, seen));
                    } else {
                        list.push(cs);
                    }
                }
            }
            Ok(list)
        }
        Expr::Minus(_, _) => Ok(vec![implicit_set(e, scope, ctx)?]),
        _ => Ok(vec![single(e, scope, ctx)?]),
    }
}

fn single<'a>(
    e: &'a Expr,
    scope: Scope<'_>,
    ctx: &mut LowerCtx<'a>,
) -> Result<ConceptSet, VclError> {
    match e {
        Expr::Scope {
            system,
            version,
            inner,
        } => single(inner, Scope { system, version }, ctx),
        Expr::Star => Ok(new_set(scope)),
        Expr::Code(code) => {
            let mut cs = new_set(scope);
            cs.concept.push(Concept { code: code.clone() });
            Ok(cs)
        }
        Expr::Filter {
            property,
            op,
            value,
        } => {
            let mut cs = new_set(scope);
            cs.filter.push(Filter {
                property: property.clone(),
                op: op.operator().expect("a filter operator"),
                op_extension: None,
                value: filter_value(value, scope, ctx)?,
            });
            Ok(cs)
        }
        Expr::Of { source, property } => {
            let mut cs = new_set(scope);
            cs.filter.push(of_filter(property, source, scope, ctx)?);
            Ok(cs)
        }
        Expr::Vs(uri) => {
            let mut cs = new_set(scope);
            cs.value_set.push(uri.clone());
            Ok(cs)
        }
        Expr::And(parts) => {
            let mut acc: Option<ConceptSet> = None;
            for p in parts {
                let cs = as_single(p, scope, ctx)?;
                match &mut acc {
                    None => {
                        acc = Some(match cs {
                            Some(set) => set,
                            None => implicit_set(p, scope, ctx)?,
                        });
                    }
                    Some(existing) => {
                        let merged = match cs {
                            Some(set) => merge(existing, &set),
                            None => false,
                        };
                        if !merged {
                            existing.value_set.push(nested_url(p, scope, ctx)?);
                        }
                    }
                }
            }
            Ok(acc.unwrap_or_else(|| new_set(scope)))
        }
        Expr::Or(_) | Expr::Minus(_, _) => implicit_set(e, scope, ctx),
    }
}

fn as_single<'a>(
    e: &'a Expr,
    scope: Scope<'_>,
    ctx: &mut LowerCtx<'a>,
) -> Result<Option<ConceptSet>, VclError> {
    match e {
        Expr::Scope {
            system,
            version,
            inner,
        } => as_single(inner, Scope { system, version }, ctx),
        Expr::Minus(_, _) => Ok(None),
        Expr::Or(_) => {
            let mut list = includes(e, scope, ctx)?;
            if list.len() == 1 && is_codes_only(&list[0]) {
                Ok(Some(list.remove(0)))
            } else {
                Ok(None)
            }
        }
        _ => single(e, scope, ctx).map(Some),
    }
}

fn merge(acc: &mut ConceptSet, cs: &ConceptSet) -> bool {
    if !cs.system.is_empty()
        && !acc.system.is_empty()
        && (cs.system != acc.system || cs.version != acc.version)
    {
        return false;
    }
    if !cs.concept.is_empty() && !acc.concept.is_empty() {
        let codes: HashSet<&str> = cs.concept.iter().map(|c| c.code.as_str()).collect();
        let both: Vec<Concept> = acc
            .concept
            .iter()
            .filter(|c| codes.contains(c.code.as_str()))
            .cloned()
            .collect();
        if both.is_empty() {
            return false;
        }
        acc.concept = both;
    } else if !cs.concept.is_empty() {
        acc.concept = cs.concept.clone();
    }
    if !cs.system.is_empty() && acc.system.is_empty() {
        acc.system = cs.system.clone();
        acc.version = cs.version.clone();
    }
    acc.filter.extend(cs.filter.iter().cloned());
    acc.value_set.extend(cs.value_set.iter().cloned());
    true
}

fn filter_value<'a>(
    value: &'a FilterVal,
    scope: Scope<'_>,
    ctx: &mut LowerCtx<'a>,
) -> Result<String, VclError> {
    Ok(match value {
        FilterVal::Code(c) | FilterVal::Quoted(c) => c.clone(),
        FilterVal::Codes(list) => list.join(","),
        FilterVal::Uri(u) => u.clone(),
        FilterVal::Star => "*".to_owned(),
        FilterVal::Filters(list) => nested_filter_list_url(list, scope, ctx)?,
    })
}

fn of_filter<'a>(
    property: &str,
    source: &'a FilterVal,
    scope: Scope<'_>,
    ctx: &mut LowerCtx<'a>,
) -> Result<Filter, VclError> {
    Ok(Filter {
        property: property.to_owned(),
        op: "=",
        op_extension: Some(OpExtension {
            extension: vec![CodeExtension {
                url: OF_EXTENSION,
                value_code: "of",
            }],
        }),
        value: filter_value(source, scope, ctx)?,
    })
}

#[cfg(test)]
mod tests;
