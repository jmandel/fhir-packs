//! Reads Turtle as Java's `utilities.turtle.Turtle` does, which accepts only part of the language and
//! has its own idea of where things are.

use crate::characters::unit::is_whitespace;
use crate::fhirpath::text::{hash_order, is_decimal};
use std::collections::HashMap;

pub const MAX_DEPTH: usize = 500;

type Result<T> = std::result::Result<T, String>;
pub type Position = (i32, i32);

#[derive(Debug, Clone)]
pub enum Object {
    Literal(String, Position),
    Url(String, Position),
    /// Several objects of one predicate.
    List(Vec<Object>),
    Node(Node),
}

impl Object {
    pub fn position(&self) -> Position {
        match self {
            Object::Literal(_, at) | Object::Url(_, at) => *at,
            Object::List(_) => (0, 0),
            Object::Node(n) => n.at,
        }
    }

    pub fn has_value(&self, wanted: &str) -> bool {
        match self {
            Object::Literal(v, _) | Object::Url(v, _) => v == wanted,
            Object::List(list) => list.iter().any(|o| o.has_value(wanted)),
            Object::Node(_) => false,
        }
    }

    /// The Java class, which appears in messages.
    pub fn class_name(&self) -> &'static str {
        match self {
            Object::Literal(..) => "org.hl7.fhir.utilities.turtle.Turtle$TTLLiteral",
            Object::Url(..) => "org.hl7.fhir.utilities.turtle.Turtle$TTLURL",
            Object::List(_) => "org.hl7.fhir.utilities.turtle.Turtle$TTLList",
            Object::Node(_) => "org.hl7.fhir.utilities.turtle.Turtle$TTLComplex",
        }
    }
}

/// Predicates with their objects.
#[derive(Debug, Clone)]
pub struct Node {
    pub at: Position,
    predicates: Vec<(String, Object)>,
    /// Their places by name, once there are [`MANY`].
    places: HashMap<String, usize>,
}

/// So few are found by looking at each.
const MANY: usize = 32;

impl Node {
    pub fn get(&self, predicate: &str) -> Option<&Object> {
        self.place(predicate).map(|i| &self.predicates[i].1)
    }

    fn place(&self, predicate: &str) -> Option<usize> {
        match self.predicates.len() < MANY {
            true => self.predicates.iter().position(|(p, _)| p == predicate),
            false => self.places.get(predicate).copied(),
        }
    }

    /// The predicates in the order Java's map gives them.
    pub fn predicates(&self) -> Vec<&str> {
        hash_order(self.predicates.iter().map(|(p, _)| p.as_str()).collect())
    }

    fn add(&mut self, predicate: String, object: Object) {
        let Some(place) = self.place(&predicate) else {
            self.predicates.push((predicate, object));
            let known = if self.predicates.len() > MANY { self.predicates.len() - 1 } else { 0 };
            if self.predicates.len() >= MANY {
                self.places.extend(self.predicates.iter().enumerate().skip(known).map(|(i, (p, _))| (p.clone(), i)));
            }
            return;
        };
        match &mut self.predicates[place].1 {
            Object::List(list) => list.push(object),
            old => {
                let first = std::mem::replace(old, Object::List(Vec::new()));
                *old = Object::List(vec![first, object]);
            }
        }
    }
}

/// A document: subjects in the order they were read. Java has them in no particular order.
pub struct Document {
    /// The name of each, or none for one in brackets.
    pub subjects: Vec<(Option<String>, Node)>,
    /// The first with each name.
    names: HashMap<String, usize>,
}

impl Document {
    pub fn subject(&self, url: &str) -> Option<&Node> {
        self.names.get(url).map(|i| &self.subjects[*i].1)
    }
}

pub fn parse(source: &str) -> Result<Document> {
    let lexer = Lexer::new(source)?;
    let blank = "urn:uuid:4425b440-2c33-4488-b9fc-cf9456139995#";
    let prefixes = vec![(Some("_".into()), blank.into())];
    let mut parser = Parser { lexer, prefixes, has_base: false, depth: 0, subjects: Vec::new() };
    parser.document()?;
    let mut names = HashMap::new();
    for (i, (name, _)) in parser.subjects.iter().enumerate() {
        if let Some(name) = name {
            names.entry(name.clone()).or_insert(i);
        }
    }
    Ok(Document { subjects: parser.subjects, names })
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Kind {
    Token,
    Word,
    Uri,
    Literal,
}

struct Lexer {
    source: Vec<u16>,
    kind: Option<Kind>,
    token: String,
    cursor: usize,
    line: i32,
    col: i32,
    start: Position,
}

/// Java's `Character.isWhitespace`.
fn is_space(unit: u16) -> bool {
    char::from_u32(unit.into()).is_some_and(is_whitespace)
}

fn is(unit: u16, c: char) -> bool {
    u32::from(unit) == c as u32
}

impl Lexer {
    fn new(source: &str) -> Result<Lexer> {
        let source = source.encode_utf16().collect();
        let (kind, token) = (None, String::new());
        let mut lexer = Lexer { source, kind, token, cursor: 0, line: 1, col: 1, start: (1, 1) };
        lexer.read(false)?;
        Ok(lexer)
    }

    fn error(&self, text: impl std::fmt::Display) -> String {
        format!("Syntax Error parsing Turtle on line {} col {}: {text}", self.line, self.col)
    }

    fn peek(&self) -> Option<u16> {
        self.source.get(self.cursor).copied()
    }

    /// Takes a character. Java steps back over characters without correcting the position, so lines
    /// and columns can be counted twice.
    fn grab(&mut self) -> Option<u16> {
        let unit = self.peek()?;
        if is(unit, '\n') {
            (self.line, self.col) = (self.line + 1, 1);
        } else {
            self.col += 1;
        }
        self.cursor += 1;
        Some(unit)
    }

    fn skip_space(&mut self) {
        while let Some(unit) = self.peek() {
            if is_space(unit) {
                self.grab();
            } else if is(unit, '#') {
                while self.grab().is_some_and(|c| !is(c, '\r') && !is(c, '\n')) {}
            } else {
                break;
            }
        }
    }

    fn read(&mut self, after_colon: bool) -> Result<()> {
        crate::budget::look();
        self.token.clear();
        self.kind = None;
        self.skip_space();
        self.start = (self.line, self.col);
        let Some(first) = self.grab() else { return Ok(()) };
        let c = char::from_u32(first.into()).unwrap_or('\u{fffd}');
        match c {
            '@' | '.' | ':' | ';' | '^' | ',' | ']' | '[' | '(' | ')' => {
                self.kind = Some(Kind::Token);
                self.token.push(c);
            }
            '<' => {
                let mut text = Vec::new();
                while let Some(unit) = self.grab().filter(|u| !is(*u, '>')) {
                    text.push(unit);
                }
                self.kind = Some(Kind::Uri);
                self.token = unescape(&text, true)?;
            }
            '"' | '\'' => {
                let text = self.quoted(first)?;
                self.kind = Some(Kind::Literal);
                self.token = unescape(&text, false)?;
            }
            '0'..='9' | 'a'..='z' | 'A'..='Z' | '_' | '-' | '+' | '%' => {
                let mut text = vec![first];
                while let Some(unit) = self.grab() {
                    let ends = is_space(unit) || [';', ']', ')', '~'].iter().any(|e| is(unit, *e));
                    if ends || (is(unit, ':') && !after_colon) {
                        break;
                    }
                    text.push(unit);
                }
                self.kind = Some(Kind::Word);
                self.token = String::from_utf16_lossy(&text);
                self.cursor -= 1;
            }
            _ => return Err(self.error(format!("unexpected lexer char {c}"))),
        }
        Ok(())
    }

    /// Reads a string in single or triple quotes, after its first quote.
    fn quoted(&mut self, quote: u16) -> Result<Vec<u16>> {
        let double = is(quote, '"');
        let mut text = vec![quote];
        let mut end = 1;
        while let Some(unit) = self.grab() {
            if text.len() == 2 && text[1] == quote && unit != quote {
                self.cursor -= 1;
                break;
            }
            text.push(unit);
            if unit != quote {
                continue;
            }
            if text == [quote; 3] {
                end = 3;
            } else {
                let closed = |t: &[u16]| t.len() >= 2 * end && t[t.len() - end..].iter().all(|u| *u == quote);
                let escaped = double && text.len() > end && is(text[text.len() - end - 1], '\\');
                if text != [quote; 2] && closed(&text) && !escaped {
                    break;
                }
            }
        }
        let to = text.len() - end;
        let inner = text.get(end..to).map(<[u16]>::to_vec);
        inner.ok_or_else(|| format!("begin {end}, end {to}, length {}", text.len()))
    }

    fn is(&self, kind: Kind, token: &str) -> bool {
        self.kind == Some(kind) && self.token == token
    }

    fn is_token(&self, token: &str) -> bool {
        self.is(Kind::Token, token)
    }

    fn take(&mut self, kind: Kind, after_colon: bool) -> Result<String> {
        if self.kind != Some(kind) {
            return Err(self.error(format!("Unexpected type. Found {:?} looking for a {kind:?}", self.kind)));
        }
        let token = std::mem::take(&mut self.token);
        self.read(after_colon)?;
        Ok(token)
    }

    fn token(&mut self, token: &str) -> Result<()> {
        if self.token != token {
            return Err(self.error(format!("Unexpected word {} looking for {token}", self.token)));
        }
        self.take(Kind::Token, token == ":").map(drop)
    }

    fn word(&mut self) -> Result<String> {
        self.take(Kind::Word, false)
    }
}

fn unescape(text: &[u16], is_uri: bool) -> Result<String> {
    let lowest = if is_uri { 33 } else { 32 };
    let hex = |at: usize, length: usize| {
        let to = at + length;
        let digits = text.get(at..to).ok_or_else(|| format!("begin {at}, end {to}, length {}", text.len()))?;
        let digits = String::from_utf16_lossy(digits);
        crate::fhirpath::text::parse_hex(&digits)
    };
    let mut out: Vec<u16> = Vec::with_capacity(text.len());
    let mut i = 0;
    while i < text.len() {
        if !is(text[i], '\\') || i + 1 == text.len() {
            out.push(text[i]);
            i += 1;
            continue;
        }
        i += 1;
        let c = char::from_u32(text[i].into()).unwrap_or('\u{fffd}');
        i += 1;
        out.push(match c {
            't' => 9,
            'r' => 13,
            'n' => 10,
            'f' => 12,
            '\'' | '"' => c as u16,
            // Java gives a backslash for a slash too.
            '\\' | '/' => u16::from(b'\\'),
            'u' | 'U' => {
                let (mut length, mut code) = (4, hex(i, 4)?);
                if code < lowest {
                    (length, code) = (8, hex(i, 8)?);
                }
                if code < lowest || (is_uri && matches!(code, 0x3c | 0x3e)) {
                    return Err("Illegal unicode character".into());
                }
                i += length;
                match char::from_u32(code as u32) {
                    Some(c) => out.extend(c.encode_utf16(&mut [0; 2]).iter()),
                    // Half of a surrogate pair.
                    None if code < 0x10000 => out.push(code as u16),
                    None => return Err("Illegal Unicode Sequence".into()),
                }
                continue;
            }
            _ => return Err(format!("Unknown character escape \\{c}")),
        });
    }
    Ok(String::from_utf16_lossy(&out))
}

fn is_iri(uri: &str) -> bool {
    let mut rest = uri;
    while let Some(c) = rest.chars().next() {
        if c == '%' {
            if !rest.get(1..3).is_some_and(|h| h.bytes().all(|b| b.is_ascii_hexdigit())) {
                return false;
            }
            rest = &rest[3..];
            continue;
        }
        if !c.is_ascii_alphanumeric() && c < '\u{a0}' && !"&'()*+,;:@_~?!$/-#.=".contains(c) {
            return false;
        }
        rest = &rest[c.len_utf8()..];
    }
    !uri.is_empty()
}

fn checked(uri: String) -> Result<String> {
    if is_iri(&uri) { Ok(uri) } else { Err(format!("Illegal URI {uri}")) }
}

/// Whether a word is a language tag such as `en` or `en-US`.
fn is_language(word: &str) -> bool {
    let (language, region) = word.split_at(word.len().min(2));
    let region_ok = region.is_empty()
        || region.strip_prefix('-').is_some_and(|r| r.len() == 2 && r.bytes().all(|b| b.is_ascii_alphabetic()));
    language.len() == 2 && language.bytes().all(|b| b.is_ascii_lowercase()) && region_ok
}

struct Parser {
    lexer: Lexer,
    /// The empty prefix is `None`.
    prefixes: Vec<(Option<String>, String)>,
    has_base: bool,
    depth: usize,
    subjects: Vec<(Option<String>, Node)>,
}

impl Parser {
    fn prefix(&self, name: Option<&str>) -> Option<&str> {
        let found = self.prefixes.iter().rev().find(|(p, _)| p.as_deref() == name);
        found.map(|(_, uri)| uri.as_str())
    }

    fn known_prefix(&self, name: Option<&str>) -> Result<String> {
        self.prefix(name).map(str::to_string).ok_or_else(|| format!("Unknown prefix {}", name.unwrap_or("''")))
    }

    fn document(&mut self) -> Result<()> {
        let mut prologue = true;
        while self.lexer.kind.is_some() {
            let directive = self.lexer.is_token("@")
                || self.lexer.is(Kind::Word, "PREFIX")
                || self.lexer.is(Kind::Word, "BASE");
            if prologue && directive {
                self.directive()?;
                continue;
            }
            prologue = false;
            let (uri, node) = self.subject()?;
            self.subjects.push((uri, node));
            self.lexer.token(".")?;
        }
        Ok(())
    }

    fn directive(&mut self) -> Result<()> {
        let is_sparql = !self.lexer.is_token("@");
        if !is_sparql {
            self.lexer.token("@")?;
        }
        let word = self.lexer.word()?;
        let is_base = match word.as_str() {
            "base" if !is_sparql => true,
            "prefix" if !is_sparql => false,
            _ if is_sparql => word == "BASE",
            _ => return Err(format!("Unexpected token {word}")),
        };
        let mut prefix = None;
        if !is_base {
            if self.lexer.kind == Some(Kind::Word) {
                prefix = Some(self.lexer.word()?);
            }
            self.lexer.token(":")?;
        }
        let uri = self.lexer.take(Kind::Uri, false)?;
        if !is_sparql {
            self.lexer.token(".")?;
        }
        match is_base {
            false => self.prefixes.push((prefix, uri)),
            true if self.has_base => return Err("Duplicate @base".into()),
            true => self.has_base = true,
        }
        Ok(())
    }

    fn subject(&mut self) -> Result<(Option<String>, Node)> {
        let uri = match self.lexer.kind {
            Some(Kind::Uri) => self.lexer.take(Kind::Uri, false)?,
            Some(Kind::Word) => {
                let word = self.lexer.word()?;
                let prefix = self.known_prefix(Some(&word))?;
                self.lexer.token(":")?;
                prefix + &self.lexer.word()?
            }
            _ if self.lexer.is_token(":") => {
                self.lexer.token(":")?;
                self.known_prefix(None)? + &self.lexer.word()?
            }
            _ if self.lexer.is_token("[") => {
                self.lexer.token("[")?;
                let mut node = self.node()?;
                self.lexer.token("]")?;
                if !self.lexer.is_token(".") {
                    let more = self.node()?;
                    for p in hash_order(more.predicates.iter().map(|(p, _)| p.clone()).collect()) {
                        let object = more.get(&p).cloned();
                        object.into_iter().for_each(|o| node.add(p.clone(), o));
                    }
                }
                // Java makes up a new UUID for it, so nothing can refer to it.
                return Ok((None, node));
            }
            _ => return Err(self.lexer.error(format!("Unknown token {}", self.lexer.token))),
        };
        Ok((Some(checked(uri)?), self.node()?))
    }

    fn node(&mut self) -> Result<Node> {
        self.depth += 1;
        if self.depth > MAX_DEPTH {
            return Err(self.lexer.error(format!("Turtle nesting depth exceeds maximum of {MAX_DEPTH}")));
        }
        let mut node = Node { at: self.lexer.start, predicates: Vec::new(), places: HashMap::new() };
        let mut done = self.lexer.is_token("]");
        while !done {
            let predicate = self.predicate()?;
            self.objects(&mut node, &predicate)?;
            done = !self.lexer.is_token(";");
            while self.lexer.is_token(";") {
                self.lexer.token(";")?;
                done = self.lexer.is_token(".") || self.lexer.is_token("]");
            }
        }
        self.depth -= 1;
        Ok(node)
    }

    fn predicate(&mut self) -> Result<String> {
        if self.lexer.kind == Some(Kind::Uri) {
            return self.lexer.take(Kind::Uri, false);
        }
        let word = match self.lexer.kind {
            Some(Kind::Word) => Some(self.lexer.word()?),
            _ => None,
        };
        if self.lexer.is_token(":") {
            self.lexer.token(":")?;
            let prefix = self.known_prefix(word.as_deref())?;
            return Ok(prefix + &self.lexer.word()?);
        }
        match word.as_deref() {
            // JAVA-BUG(turtle-type-by-rdfs): `a` is read as the type of `rdfs`, by the prefix that the content declares.
            // Right would be `rdf:type`, whatever is declared.
            Some("a") => Ok(self.prefix(Some("rdfs")).unwrap_or("null").to_string() + "type"),
            _ => Err(self.lexer.error("unexpected token")),
        }
    }

    fn objects(&mut self, node: &mut Node, predicate: &str) -> Result<()> {
        let in_list = self.lexer.is_token("(");
        if in_list {
            self.lexer.token("(")?;
        }
        let mut place = None;
        loop {
            // Java reads the last word of a text again and again, and a semicolon stays where it is.
            if in_list && place.replace(self.lexer.cursor) == Some(self.lexer.cursor) {
                // Own text: Java does not end here.
                return Err("Java does not finish reading this list".into());
            }
            if let Some(object) = self.object(in_list)? {
                node.add(predicate.into(), object);
            }
            if in_list {
                if self.lexer.is_token(")") {
                    return self.lexer.token(")");
                }
            } else if self.lexer.is_token(",") {
                self.lexer.read(false)?;
            } else {
                return Ok(());
            }
        }
    }

    fn object(&mut self, in_list: bool) -> Result<Option<Object>> {
        let at = self.lexer.start;
        let object = match self.lexer.kind {
            _ if self.lexer.is_token("[") => {
                self.lexer.token("[")?;
                let node = self.node()?;
                self.lexer.token("]")?;
                Object::Node(node)
            }
            Some(Kind::Uri) => Object::Url(checked(self.lexer.take(Kind::Uri, false)?)?, at),
            Some(Kind::Literal) => {
                let value = self.lexer.take(Kind::Literal, false)?;
                self.literal_suffix()?;
                Object::Literal(value, at)
            }
            _ if self.lexer.kind == Some(Kind::Word) || self.lexer.is_token(":") => {
                let word = match self.lexer.kind {
                    Some(Kind::Word) => Some(self.lexer.word()?),
                    _ => None,
                };
                let is_value = |w: &str| is_decimal(w, true, true) || w == "true" || w == "false";
                if word.as_deref().is_some_and(is_value) && !self.lexer.is_token(":") {
                    Object::Literal(word.unwrap_or_default(), at)
                } else {
                    let prefix = self.known_prefix(word.as_deref())?;
                    self.lexer.token(":")?;
                    Object::Url(checked(prefix + &self.lexer.word()?)?, at)
                }
            }
            _ if self.lexer.is_token(";") || (in_list && self.lexer.is_token(")")) => return Ok(None),
            _ => return Err(format!("unexpected token {}", self.lexer.token)),
        };
        Ok(Some(object))
    }

    /// A type and a language tag. Neither is used.
    fn literal_suffix(&mut self) -> Result<()> {
        if self.lexer.is_token("^") {
            self.lexer.token("^")?;
            self.lexer.token("^")?;
            if self.lexer.kind == Some(Kind::Uri) {
                self.lexer.take(Kind::Uri, false)?;
            } else {
                self.lexer.word()?;
                self.lexer.token(":")?;
                self.lexer.word()?;
            }
        }
        if self.lexer.is_token("@") {
            self.lexer.token("@")?;
            let language = self.lexer.word()?;
            if !is_language(&language) {
                return Err(format!("Invalid Language tag {language}"));
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_list_that_is_cut_off_comes_to_an_end() {
        let error = |list: &str| super::parse(&format!("@prefix : <http://x/> .\n:s :p {list}")).err();
        for list in ["(1", "( 1 ; 2 ) .", "( 1 ;", "( :a"] {
            assert!(error(list).is_some_and(|e| e.contains("does not finish")), "{list}");
        }
        assert!(error("( 1 2 ) .").is_none());
        assert!(error("(").is_some());
    }
}
