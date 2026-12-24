//! Namespace-aware XML parser that gives the DOM, positions and error text Java's validator sees.
//!
//! Java reads XML with the JDK's Xerces scanner, through a Saxon identity transform, into a DOM
//! annotated with the scanner's position after each start and end tag. The effects of that chain
//! are reproduced here: CDATA sections become ordinary text, attributes are sorted by name, and
//! namespace declarations that change nothing are dropped. Columns count UTF-16 units.

mod names;
pub mod pull;

pub use crate::json::Loc;
use std::borrow::Cow;
use std::sync::Arc;

pub const XMLNS_NS: &str = "http://www.w3.org/2000/xmlns/";
pub const XML_NS: &str = "http://www.w3.org/XML/1998/namespace";

/// The document could not be read. The position is `[0,0]` when Java reports none.
#[derive(Debug, Clone, PartialEq)]
pub struct Error {
    pub at: Loc,
    pub text: String,
}

type Result<T> = std::result::Result<T, Error>;

pub type Id = usize;

#[derive(Debug, Clone, PartialEq)]
pub struct Attr {
    /// Name as written, with any prefix.
    pub name: String,
    pub ns: Option<Arc<str>>,
    pub value: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Element {
    /// Name as written, with any prefix.
    pub name: String,
    pub ns: Option<Arc<str>>,
    pub attrs: Vec<Attr>,
    /// Just after the start tag.
    pub start: Loc,
    /// Just after the end tag.
    pub end: Loc,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Kind {
    Element(Element),
    Text(String),
    Comment(String),
    Instruction { target: String, data: String },
}

#[derive(Debug, Clone, PartialEq)]
pub struct Node {
    pub kind: Kind,
    pub parent: Option<Id>,
    /// Position among the siblings.
    pub index: usize,
    pub children: Vec<Id>,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Document {
    pub nodes: Vec<Node>,
    /// The root element with the comments and instructions around it.
    pub children: Vec<Id>,
    /// The elements that have CDATA sections, which are text like any other here.
    pub cdata: Vec<Id>,
}

impl Document {
    /// Whether an element, or something in it, has a CDATA section.
    pub fn has_cdata(&self, id: Id) -> bool {
        let up = |i: &Id| self.nodes[*i].parent;
        self.cdata.iter().any(|i| std::iter::successors(Some(*i), up).any(|i| i == id))
    }
}

/// Splits a name at its colon. A leading colon belongs to the part it starts.
fn split(name: &str) -> (&str, &str) {
    match name.char_indices().skip(1).find(|(_, c)| *c == ':') {
        Some((colon, _)) => (&name[..colon], &name[colon + 1..]),
        None => ("", name),
    }
}

impl Attr {
    pub fn local(&self) -> &str {
        split(&self.name).1
    }

    pub fn is_namespace(&self) -> bool {
        self.ns.as_deref() == Some(XMLNS_NS)
    }
}

impl Element {
    pub fn local(&self) -> &str {
        split(&self.name).1
    }

    /// The value of the attribute with this name as written.
    pub fn attr(&self, name: &str) -> Option<&str> {
        self.attrs.iter().find(|a| a.name == name).map(|a| a.value.as_str())
    }

    pub fn attr_ns(&self, ns: &str, local: &str) -> Option<&str> {
        let is = |a: &&Attr| a.ns.as_deref() == Some(ns) && a.local() == local;
        self.attrs.iter().find(is).map(|a| a.value.as_str())
    }
}

impl std::ops::Index<Id> for Document {
    type Output = Node;
    fn index(&self, id: Id) -> &Node {
        &self.nodes[id]
    }
}

impl Document {
    pub fn root(&self) -> Id {
        let is_element = |id: &&Id| self.element(**id).is_some();
        *self.children.iter().find(is_element).expect("a parsed document has a root")
    }

    pub fn element(&self, id: Id) -> Option<&Element> {
        match &self.nodes[id].kind {
            Kind::Element(e) => Some(e),
            _ => None,
        }
    }

    pub fn siblings(&self, id: Id) -> &[Id] {
        match self.nodes[id].parent {
            Some(p) => &self.nodes[p].children,
            None => &self.children,
        }
    }

    pub fn child_elements(&self, id: Id) -> impl Iterator<Item = (Id, &Element)> {
        self.nodes[id].children.iter().filter_map(|c| Some((*c, self.element(*c)?)))
    }

    fn add(&mut self, parent: Option<Id>, kind: Kind) -> Id {
        crate::budget::look();
        let id = self.nodes.len();
        let siblings = match parent {
            Some(p) => &mut self.nodes[p].children,
            None => &mut self.children,
        };
        siblings.push(id);
        let index = siblings.len() - 1;
        self.nodes.push(Node { kind, parent, index, children: Vec::new() });
        id
    }
}

/// How a document is read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reading {
    /// As content: declarations of namespaces that change nothing are dropped.
    Content,
    /// As the parser gives it, with every declaration as it is written.
    Whole,
    /// Without a look at namespaces.
    Plain,
}

/// Parses content. The outer error means this parser lacks something that Java supports.
pub fn parse(source: &[u8]) -> std::result::Result<Result<Document>, String> {
    parse_as(source, Reading::Content)
}

pub fn parse_as(source: &[u8], reading: Reading) -> std::result::Result<Result<Document>, String> {
    let (detected, bom) = detect(source);
    let first = decode(&source[bom..], detected);
    let second;
    let mut scanner = Scanner::new(&first);
    scanner.reading = reading;
    let declared = match scanner.declaration() {
        Ok(declared) => declared,
        Err(e) => return Ok(Err(e)),
    };
    if let Some(name) = declared {
        let encoding = match Encoding::named(&name) {
            Some(Encoding::Utf16Be) if detected != Encoding::Utf8 => detected,
            Some(e) => e,
            None if java_only(&name) => {
                return Err(format!("XML encoding '{name}' is not supported"));
            }
            None => {
                let text = match reading {
                    Reading::Content => "I/O error reported by XML parser processing null".into(),
                    _ => name,
                };
                return Ok(Err(Error { at: Loc { line: 0, col: 0 }, text }));
            }
        };
        if encoding != detected {
            let width = if detected == Encoding::Utf8 { 1 } else { 2 };
            second = decode(&source[bom + scanner.pos * width..], encoding);
            scanner.switch(&second);
        }
    }
    Ok(scanner.document())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Encoding {
    Utf8,
    Utf16Be,
    Utf16Le,
    Latin1,
    Windows1252,
    Ascii,
}

impl Encoding {
    fn named(name: &str) -> Option<Encoding> {
        Some(match name.to_ascii_uppercase().as_str() {
            "UTF-8" | "UTF8" => Encoding::Utf8,
            "UTF-16" | "UTF-16BE" => Encoding::Utf16Be,
            "UTF-16LE" => Encoding::Utf16Le,
            "ISO-8859-1" | "ISO8859-1" | "ISO8859_1" | "LATIN1" | "L1" => Encoding::Latin1,
            "WINDOWS-1252" | "CP1252" => Encoding::Windows1252,
            "US-ASCII" | "ASCII" => Encoding::Ascii,
            _ => return None,
        })
    }
}

/// Whether Java may know an encoding that is not handled here.
fn java_only(name: &str) -> bool {
    let families = [
        "ISO", "WINDOWS", "CP", "IBM", "EBCDIC", "KOI8", "BIG5", "GB", "EUC", "SHIFT", "SJIS",
        "MS", "TIS", "X-", "UTF-32", "UTF_", "UCS", "UNICODE", "LATIN", "MAC", "KSC", "JIS",
    ];
    let name = name.to_ascii_uppercase();
    families.iter().any(|f| name.starts_with(f))
}

/// The encoding the first bytes suggest, and the length of a byte order mark to skip.
fn detect(source: &[u8]) -> (Encoding, usize) {
    match source {
        [0xEF, 0xBB, 0xBF, ..] => (Encoding::Utf8, 3),
        [0xFE, 0xFF, ..] => (Encoding::Utf16Be, 2),
        [0xFF, 0xFE, ..] => (Encoding::Utf16Le, 2),
        [0, b'<', 0, b'?', ..] => (Encoding::Utf16Be, 0),
        [b'<', 0, b'?', 0, ..] => (Encoding::Utf16Le, 0),
        _ => (Encoding::Utf8, 0),
    }
}

/// Text up to the first undecodable byte, and the error to report on reaching it.
struct Decoded<'a> {
    text: Cow<'a, str>,
    error: Option<String>,
}

/// Bytes Java decodes at a time. Some errors lose the text decoded in the same step.
const CHUNK: usize = 8192;

fn decode(source: &[u8], encoding: Encoding) -> Decoded<'_> {
    let done = |text: String| Decoded { text: text.into(), error: None };
    match encoding {
        Encoding::Utf8 => match std::str::from_utf8(source) {
            Ok(text) => Decoded { text: text.into(), error: None },
            Err(e) => {
                let (error, keeps_text) = utf8_error(&source[e.valid_up_to()..]);
                let mut end = e.valid_up_to();
                if !keeps_text {
                    end -= end % CHUNK;
                }
                let text = crate::utf8::decode(&source[..end]);
                Decoded { text, error: Some(error) }
            }
        },
        Encoding::Utf16Be | Encoding::Utf16Le => {
            let units = source.chunks_exact(2).map(|b| match encoding {
                Encoding::Utf16Be => u16::from_be_bytes([b[0], b[1]]),
                _ => u16::from_le_bytes([b[0], b[1]]),
            });
            done(char::decode_utf16(units).map(|c| c.unwrap_or('\u{FFFD}')).collect())
        }
        Encoding::Latin1 => done(source.iter().map(|b| *b as char).collect()),
        Encoding::Windows1252 => {
            done(source.iter().map(|b| crate::xhtml::windows_1252(*b as char, '\u{FFFD}')).collect())
        }
        Encoding::Ascii => match source.iter().position(|b| *b >= 0x80) {
            None => done(source.iter().map(|b| *b as char).collect()),
            Some(at) => {
                let text = source[..at - at % CHUNK].iter().map(|b| *b as char).collect();
                let byte = source[at];
                let error =
                    format!("Byte \"{byte}\" is not a member of the (7-bit) ASCII character set.");
                Decoded { text, error: Some(error) }
            }
        },
    }
}

/// Describes an invalid UTF-8 sequence, and says whether Java still delivers the text before it.
fn utf8_error(at: &[u8]) -> (String, bool) {
    let b0 = at[0];
    let length = match b0 {
        0xC2..=0xDF => 2,
        0xE0..=0xEF => 3,
        0xF0..=0xF7 => 4,
        _ => return ("Invalid byte 1 of 1-byte UTF-8 sequence.".into(), true),
    };
    for i in 1..length {
        let Some(b) = at.get(i) else {
            return (format!("Expected byte {} of {length}-byte UTF-8 sequence.", i + 1), false);
        };
        let overlong = i == 1 && matches!((b0, b), (0xE0, 0..=0x9F) | (0xF0, 0..=0x8F));
        let surrogate = i == 1 && b0 == 0xED && *b >= 0xA0;
        if b & 0xC0 != 0x80 || overlong || surrogate {
            return (format!("Invalid byte {} of {length}-byte UTF-8 sequence.", i + 1), true);
        }
    }
    let bits = (b0 << 2) & 0x1C | (at[1] >> 4) & 3;
    let text = "High surrogate bits in UTF-8 sequence must not exceed 0x10 but found 0x";
    (format!("{text}{bits:x}."), false)
}

const UNFINISHED: &str = "XML document structures must start and end within the same entity.";
const PREMATURE: &str = "Premature end of file.";
const COMMENT: &str = "Comment must start with \"<!--\".";
const QNAME: &str = "do not match QName production: QName::=(NCName:)?NCName.";
const DOCTYPE: &str = "DOCTYPE is disallowed when the feature \
    \"http://apache.org/xml/features/disallow-doctype-decl\" set to true.";
const XMLNS_BOUND: &str = "The prefix \"xmlns\" cannot be bound to any namespace explicitly; \
    neither can the namespace for \"xmlns\" be bound to any prefix explicitly.";
const XML_BOUND: &str = "The prefix \"xml\" cannot be bound to any namespace other than its usual \
    namespace; neither can the namespace for \"xml\" be bound to any prefix other than \"xml\".";
const DOM_NAMESPACE: &str = "org.w3c.dom.DOMException: NAMESPACE_ERR: An attempt is made to create \
    or change an object in a way which is incorrect with regard to namespaces.";

fn in_ranges(ranges: &[(u32, u32)], c: char) -> bool {
    let c = c as u32;
    let after = ranges.partition_point(|(start, _)| *start <= c);
    after > 0 && c <= ranges[after - 1].1
}

/// An element whose end tag has not been read.
struct Open {
    id: Id,
    name: String,
    /// Number of namespace bindings outside the element.
    bindings: usize,
}

struct Scanner<'a> {
    text: &'a str,
    pos: usize,
    loc: Loc,
    decode_error: Option<&'a str>,
    /// Where a value being read started. Java reports undecodable input there.
    value_start: Option<Loc>,
    v11: bool,
    reading: Reading,
    doc: Document,
    open: Vec<Open>,
    bindings: Vec<(String, Arc<str>)>,
    /// Character data not yet added to the tree.
    data: String,
}

impl<'a> Scanner<'a> {
    fn new(decoded: &'a Decoded) -> Scanner<'a> {
        Scanner {
            text: &decoded.text,
            pos: 0,
            loc: Loc { line: 1, col: 1 },
            decode_error: decoded.error.as_deref(),
            value_start: None,
            v11: false,
            reading: Reading::Content,
            doc: Document::default(),
            open: Vec::new(),
            bindings: Vec::new(),
            data: String::new(),
        }
    }

    /// Continues with the rest of the input decoded differently.
    fn switch(&mut self, decoded: &'a Decoded) {
        self.text = &decoded.text;
        self.decode_error = decoded.error.as_deref();
        self.pos = 0;
    }

    fn fail<T>(&self, text: impl Into<String>) -> Result<T> {
        Err(Error { at: self.loc, text: text.into() })
    }

    /// Fails for an error raised outside the scanner, which Java reports without a position.
    fn fail_nowhere<T>(&self, text: impl Into<String>) -> Result<T> {
        Err(Error { at: Loc { line: 0, col: 0 }, text: text.into() })
    }

    /// Fails because the input ended.
    fn ended<T>(&self, text: &str) -> Result<T> {
        match self.decode_error {
            Some(e) => Err(Error { at: self.value_start.unwrap_or(self.loc), text: e.into() }),
            None => self.fail(text),
        }
    }

    fn rest(&self) -> &'a str {
        &self.text[self.pos..]
    }

    fn peek(&self) -> Option<char> {
        self.rest().chars().next()
    }

    /// Length of the line ending at the current position, or 0.
    fn newline(&self) -> usize {
        let rest = self.rest();
        let ends: &[&str] = if self.v11 {
            &["\r\n", "\r\u{85}", "\r", "\n", "\u{85}", "\u{2028}"]
        } else {
            &["\r\n", "\r", "\n"]
        };
        ends.iter().find(|e| rest.starts_with(**e)).map_or(0, |e| e.len())
    }

    fn take_newline(&mut self) -> bool {
        let length = self.newline();
        if length > 0 {
            self.pos += length;
            self.loc = Loc { line: self.loc.line + 1, col: 1 };
        }
        length > 0
    }

    /// Moves past consecutive line endings in character data and returns their number. Java starts
    /// the next line a column early for every carriage return that has no line feed, except where
    /// one of its internal buffers ends, which is not reproduced.
    fn data_newlines(&mut self) -> usize {
        let (first, mut lone) = (self.loc.line, 0);
        loop {
            lone += (self.newline() == 1 && self.rest().starts_with('\r')) as i32;
            if !self.take_newline() {
                break;
            }
        }
        self.loc.col -= lone;
        (self.loc.line - first) as usize
    }

    /// Reads up to and including `end`.
    fn data_until(&mut self, end: &str, place: &str) -> Result<String> {
        let mut data = String::new();
        while !self.skip(end) {
            match self.peek() {
                None => return self.ended(UNFINISHED),
                // Java takes a line ending that ends the input as an ordinary character.
                Some(c) if matches!(self.rest(), "\r" | "\n") && self.decode_error.is_none() => {
                    self.advance(c);
                    return self.fail(UNFINISHED);
                }
                Some(_) if self.newline() > 0 => {
                    data.extend(std::iter::repeat_n('\n', self.data_newlines()));
                }
                Some(c) if !self.is_valid(c) => return self.invalid_char(c, place),
                Some(c) => {
                    self.advance(c);
                    data.push(c);
                }
            }
        }
        Ok(data)
    }

    /// Moves past a character that is not a line ending.
    fn advance(&mut self, c: char) {
        self.pos += c.len_utf8();
        self.loc.col += c.len_utf16() as i32;
    }

    fn skip(&mut self, expected: &str) -> bool {
        let found = self.rest().starts_with(expected);
        if found {
            self.pos += expected.len();
            self.loc.col += expected.encode_utf16().count() as i32;
        }
        found
    }

    fn spaces(&mut self) -> bool {
        let start = self.pos;
        loop {
            match self.peek() {
                Some(c @ (' ' | '\t')) => self.advance(c),
                Some(_) if self.take_newline() => {}
                _ => return self.pos > start,
            }
        }
    }

    fn is_name_start(&self, c: char) -> bool {
        match c {
            'a'..='z' | 'A'..='Z' | '_' => true,
            _ if c.is_ascii() => false,
            _ if self.v11 => in_ranges(&names::START_11, c),
            _ => in_ranges(&names::START_10, c),
        }
    }

    /// Whether a character can follow the first in a name without a prefix.
    fn is_name_char(&self, c: char) -> bool {
        match c {
            '0'..='9' | '-' | '.' => true,
            _ if self.is_name_start(c) => true,
            _ if c.is_ascii() => false,
            _ if self.v11 => in_ranges(&names::REST_11, c),
            _ => in_ranges(&names::REST_10, c),
        }
    }

    fn is_valid(&self, c: char) -> bool {
        match c {
            '\t' | '\n' | '\r' => true,
            '\0'..='\x1F' | '\u{FFFE}' | '\u{FFFF}' => false,
            '\x7F'..='\u{9F}' => !self.v11 || c == '\u{85}',
            _ => true,
        }
    }

    fn invalid_char<T>(&self, c: char, place: &str) -> Result<T> {
        let code = c as u32;
        self.fail(format!("An invalid XML character (Unicode: 0x{code:x}) was found in the {place}."))
    }

    /// Reads a name in which colons are ordinary characters.
    fn plain_name(&mut self) -> &'a str {
        let start = self.pos;
        if self.peek().is_some_and(|c| c == ':' || self.is_name_start(c)) {
            while let Some(c) = self.peek().filter(|c| *c == ':' || self.is_name_char(*c)) {
                self.advance(c);
            }
        }
        &self.text[start..self.pos]
    }

    /// Reads a name with an optional prefix. Java takes a leading colon as part of the first name.
    fn q_name(&mut self) -> Result<&'a str> {
        let start = self.pos;
        if let Some(c) = self.peek().filter(|c| *c == ':' || self.is_name_start(*c)) {
            self.advance(c);
        }
        let mut colon = None;
        while let Some(c) = self.peek() {
            if c == ':' && self.reading == Reading::Plain {
            } else if c == ':' && colon.is_none() {
                colon = Some(self.pos);
            } else if !self.is_name_char(c) {
                break;
            }
            self.advance(c);
        }
        let name = &self.text[start..self.pos];
        if let Some(colon) = colon {
            let first = self.text[colon + 1..self.pos].chars().next();
            if first.is_none() && self.peek().is_none() {
                return self.ended(UNFINISHED);
            }
            if !first.is_some_and(|c| self.is_name_start(c)) {
                return self.fail(format!("Element or attribute \"{name}\" {QNAME}"));
            }
        }
        Ok(name)
    }

    /// Reads the XML declaration if there is one, and returns the encoding it names.
    fn declaration(&mut self) -> Result<Option<String>> {
        if !self.rest().starts_with("<?xml") {
            if self.text.len() < 5 && self.decode_error.is_some() {
                return self.ended(UNFINISHED);
            }
            return Ok(None);
        }
        let rest = &self.rest()[5..];
        if !rest.starts_with([' ', '\t', '\r', '\n']) {
            if rest.is_empty() {
                return Err(self.lost());
            }
            // Java looks for the declaration twice but only moves the position back when it
            // finds a space, so columns on the first line are too high from here.
            self.loc.col += 5;
            return Ok(None);
        }
        self.look_for_version(rest)?;
        self.skip("<?xml");
        let (mut version, mut encoding, mut standalone) = (false, None, false);
        let mut spaced = self.flat_spaces();
        while self.peek() != Some('?') {
            let (name, value) = self.pseudo_attribute(!version)?;
            let encoding_expected = version && encoding.is_none() && !standalone;
            match name {
                "version" if !version => {
                    if value != "1.0" && value != "1.1" {
                        return self.fail(format!(
                            "XML version \"{value}\" is not supported, only XML 1.0 is supported."
                        ));
                    }
                    self.v11 = value == "1.1";
                    version = true;
                }
                _ if !version => {
                    return self.fail("The version is required in the XML declaration.");
                }
                "encoding" | "standalone" if standalone => {
                    return self.fail("No more pseudo attributes are allowed.");
                }
                "encoding" if encoding_expected => {
                    self.pseudo_space(spaced)?;
                    encoding = Some(value);
                }
                "standalone" => {
                    self.pseudo_space(spaced)?;
                    if value != "yes" && value != "no" {
                        return self.fail(format!(
                            "The standalone document declaration value must be \"yes\" or \"no\", not \"{value}\"."
                        ));
                    }
                    standalone = true;
                }
                _ => {
                    return self.fail(if encoding_expected {
                        "The encoding declaration is required in the text declaration."
                    } else if standalone {
                        "No more pseudo attributes are allowed."
                    } else {
                        "The standalone name in XML declaration may be misspelled."
                    });
                }
            }
            spaced = self.spaces();
        }
        if !version {
            return self.fail("The version is required in the XML declaration.");
        }
        self.advance('?');
        match self.peek() {
            Some('>') => self.advance('>'),
            None => return self.ended(UNFINISHED),
            _ => return self.fail("The XML declaration must end with \"?>\"."),
        }
        if let Some(name) = &encoding {
            let mut chars = name.chars();
            let allowed = |c: char| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-');
            if !(chars.next().is_some_and(|c| c.is_ascii_alphabetic()) && chars.all(allowed)) {
                return self.fail(format!("Invalid encoding name \"{name}\"."));
            }
        }
        Ok(encoding)
    }

    fn lost(&self) -> Error {
        Error { at: Loc { line: -1, col: -1 }, text: PREMATURE.into() }
    }

    /// Java first reads ahead for the version, and loses its position if the input ends there.
    fn look_for_version(&self, rest: &str) -> Result<()> {
        let space = |c| matches!(c, ' ' | '\t' | '\r' | '\n');
        let rest = rest.trim_start_matches(space);
        if rest.is_empty() {
            return Err(self.lost());
        }
        let Some(rest) = rest.strip_prefix("version") else { return Ok(()) };
        let rest = rest.trim_start_matches(space);
        let Some(rest) = rest.strip_prefix('=') else {
            return if rest.is_empty() { Err(self.lost()) } else { Ok(()) };
        };
        // The opening quote, three characters of version and the closing quote.
        if rest.trim_start_matches(space).chars().count() < 5 {
            return Err(self.lost());
        }
        Ok(())
    }

    fn pseudo_space(&self, spaced: bool) -> Result<()> {
        match spaced {
            true => Ok(()),
            false => self.fail(
                "White space is required before the encoding pseudo attribute in the XML declaration.",
            ),
        }
    }

    /// Skips spaces around the version, where Java does not notice that lines end.
    fn flat_spaces(&mut self) -> bool {
        let start = self.pos;
        while let Some(c @ (' ' | '\t' | '\r' | '\n')) = self.peek() {
            self.advance(c);
        }
        self.pos > start
    }

    fn pseudo_attribute(&mut self, first: bool) -> Result<(&'a str, String)> {
        if self.peek().is_none() {
            return self.ended(UNFINISHED);
        }
        let known = ["version", "encoding", "standalone"];
        let Some(name) = known.into_iter().find(|n| self.skip(n)) else {
            return self.fail("A pseudo attribute name is expected.");
        };
        let flat = first && name == "version";
        if flat { self.flat_spaces() } else { self.spaces() };
        if !self.skip("=") {
            if self.peek().is_none() {
                return self.ended(UNFINISHED);
            }
            return self.fail(format!(
                "The ' = ' character must follow \"{name}\" in the XML declaration."
            ));
        }
        if flat { self.flat_spaces() } else { self.spaces() };
        let Some(quote @ ('"' | '\'')) = self.peek() else {
            if self.peek().is_none() {
                return self.ended(UNFINISHED);
            }
            if flat {
                // Java has replaced what it read so far with `<?xml version=`.
                self.loc = Loc { line: 1, col: 15 };
            }
            return self.fail(format!(
                "The value following \"{name}\" in the XML declaration must be a quoted string."
            ));
        };
        self.advance(quote);
        let mut value = String::new();
        loop {
            match self.peek() {
                None => return self.ended(UNFINISHED),
                Some(c) if c == quote => break,
                Some(c) if !self.is_valid(c) => return self.invalid_char(c, "XML declaration"),
                Some(_) if self.take_newline() => value.push('\n'),
                Some(c) => {
                    self.advance(c);
                    value.push(c);
                }
            }
        }
        self.advance(quote);
        Ok((name, value))
    }

    fn document(mut self) -> Result<Document> {
        while self.prolog()? {}
        while !self.open.is_empty() {
            self.content()?;
        }
        while self.trailing()? {}
        Ok(self.doc)
    }

    /// Reads one item before the content; false once the root element has been opened.
    fn prolog(&mut self) -> Result<bool> {
        self.spaces();
        match self.peek() {
            None => return self.ended(PREMATURE),
            Some('<') => self.advance('<'),
            Some('&') => {
                self.advance('&');
                return self.fail("Reference is not allowed in prolog.");
            }
            Some(_) => return self.fail("Content is not allowed in prolog."),
        }
        let unknown =
            "The markup in the document preceding the root element must be well-formed.";
        match self.peek() {
            None => self.ended(UNFINISHED),
            Some('?') => self.instruction().map(|_| true),
            Some('!') => {
                self.advance('!');
                match self.peek() {
                    None => self.ended(UNFINISHED),
                    Some('-') => self.comment().map(|_| true),
                    Some(_) if self.skip("DOCTYPE") => self.fail(DOCTYPE),
                    Some(_) => self.fail(unknown),
                }
            }
            Some(c) if c == ':' || self.is_name_start(c) => {
                self.start_tag()?;
                Ok(false)
            }
            Some(_) => self.fail(unknown),
        }
    }

    /// Reads one item after the root element; false at the end.
    fn trailing(&mut self) -> Result<bool> {
        self.spaces();
        match self.peek() {
            None if self.decode_error.is_none() => return Ok(false),
            None => return self.ended(UNFINISHED),
            Some('<') => self.advance('<'),
            Some(_) => return self.fail("Content is not allowed in trailing section."),
        }
        match self.peek() {
            None => self.ended(UNFINISHED),
            Some('?') => self.instruction().map(|_| true),
            Some('!') => {
                self.advance('!');
                match self.rest().starts_with("--") {
                    true => self.comment().map(|_| true),
                    false => self.fail(COMMENT),
                }
            }
            Some(c) => {
                if c == '/' {
                    self.advance(c);
                }
                self.fail("The markup in the document following the root element must be well-formed.")
            }
        }
    }

    fn content(&mut self) -> Result<()> {
        match self.peek() {
            None => return self.ended(UNFINISHED),
            Some('<') => self.advance('<'),
            Some('&') => {
                self.advance('&');
                let c = self.reference()?;
                self.data.push(c);
                return Ok(());
            }
            Some(_) => return self.characters(),
        }
        let unknown =
            "The content of elements must consist of well-formed character data or markup.";
        match self.peek() {
            None => self.ended(UNFINISHED),
            Some('?') => self.instruction(),
            Some('/') => {
                self.advance('/');
                self.end_tag()
            }
            Some('!') => {
                self.advance('!');
                if self.skip("[CDATA[") {
                    let data = self.data_until("]]>", "CDATA section")?;
                    self.data += &data;
                    self.doc.cdata.extend(self.open.last().map(|o| o.id));
                    Ok(())
                } else if self.peek() == Some('-') {
                    self.comment()
                } else if self.skip("DOCTYPE") {
                    self.fail_nowhere("org.xml.sax.SAXException: Scanner State 24 not Recognized ")
                } else if self.peek().is_none() {
                    self.ended(UNFINISHED)
                } else {
                    self.fail(unknown)
                }
            }
            Some(c) if c == ':' || self.is_name_start(c) => self.start_tag(),
            Some(_) => self.fail(unknown),
        }
    }

    fn characters(&mut self) -> Result<()> {
        while let Some(c) = self.peek() {
            match c {
                '<' | '&' => break,
                ']' if self.skip("]]>") => {
                    return self.fail(
                        "The character sequence \"]]>\" must not appear in content unless used to mark the end of a CDATA section.",
                    );
                }
                _ if self.newline() > 0 => {
                    let count = self.data_newlines();
                    self.data.extend(std::iter::repeat_n('\n', count));
                }
                _ if !self.is_valid(c) => {
                    return self.invalid_char(c, "element content of the document");
                }
                _ => {
                    self.advance(c);
                    self.data.push(c);
                }
            }
        }
        Ok(())
    }

    /// Reads what follows `&` in content or an attribute value.
    fn reference(&mut self) -> Result<char> {
        let start = self.pos;
        if self.skip("#") {
            return self.character_reference(start);
        }
        let name = self.plain_name();
        if name.is_empty() {
            if self.peek().is_none() {
                return self.ended(UNFINISHED);
            }
            return self.fail("The entity name must immediately follow the '&' in the entity reference.");
        }
        if !self.skip(";") {
            if self.peek().is_none() {
                return self.ended(UNFINISHED);
            }
            return self.fail(format!(
                "The reference to entity \"{name}\" must end with the ';' delimiter."
            ));
        }
        Ok(match name {
            "amp" => '&',
            "lt" => '<',
            "gt" => '>',
            "quot" => '"',
            "apos" => '\'',
            _ => {
                return self.fail(format!(
                    "The entity \"{name}\" was referenced, but not declared."
                ));
            }
        })
    }

    fn character_reference(&mut self, start: usize) -> Result<char> {
        let hex = self.skip("x");
        let radix = if hex { 16 } else { 10 };
        let digits = self.pos;
        while let Some(c) = self.peek().filter(|c| c.is_digit(radix)) {
            self.advance(c);
        }
        let digits = &self.text[digits..self.pos];
        if digits.is_empty() {
            if self.peek().is_none() {
                return self.ended(UNFINISHED);
            }
            return self.fail(match hex {
                true => "A hexadecimal representation must immediately follow the \"&#x\" in a character reference.",
                false => "A decimal representation must immediately follow the \"&#\" in a character reference.",
            });
        }
        let written = &self.text[start..self.pos];
        if !self.skip(";") {
            if self.peek().is_none() {
                return self.ended(UNFINISHED);
            }
            return self.fail("The character reference must end with the ';' delimiter.");
        }
        let value = u32::from_str_radix(digits, radix).ok().and_then(char::from_u32);
        // A reference can stand for control characters that XML 1.1 does not allow literally.
        let valid = |c: &char| if self.v11 { !matches!(c, '\0' | '\u{FFFE}' | '\u{FFFF}') } else { self.is_valid(*c) };
        match value.filter(valid) {
            Some(c) => Ok(c),
            None => self.fail(format!("Character reference \"&{written}\" is an invalid XML character.")),
        }
    }

    /// Reads a comment from its first hyphen.
    fn comment(&mut self) -> Result<()> {
        if !self.skip("--") {
            if self.skip("-") && self.peek().is_none() {
                return self.ended(UNFINISHED);
            }
            return self.fail(COMMENT);
        }
        let content = self.data_until("--", "comment")?;
        if !self.skip(">") {
            if self.peek().is_none() {
                return self.ended(UNFINISHED);
            }
            return self.fail("The string \"--\" is not permitted within comments.");
        }
        self.add(Kind::Comment(content));
        Ok(())
    }

    /// Reads a processing instruction from its question mark.
    fn instruction(&mut self) -> Result<()> {
        self.advance('?');
        let target = self.plain_name();
        if target.is_empty() {
            if self.peek().is_none() {
                return self.ended(UNFINISHED);
            }
            return self.fail("The processing instruction must begin with the name of the target.");
        }
        if target.eq_ignore_ascii_case("xml") {
            return self.fail(
                "The processing instruction target matching \"[xX][mM][lL]\" is not allowed.",
            );
        }
        if !self.spaces() && !self.rest().starts_with("?>") {
            if self.peek().is_none() {
                return self.ended(UNFINISHED);
            }
            return self.fail(
                "White space is required between the processing instruction target and data.",
            );
        }
        let data = self.data_until("?>", "processing instruction")?;
        if target.contains(':') {
            return self.fail_nowhere(format!(
                "org.xml.sax.SAXException: Invalid processing instruction name ({target})"
            ));
        }
        self.add(Kind::Instruction { target: target.into(), data });
        Ok(())
    }

    /// Adds a node to the innermost open element, after any text before it.
    fn add(&mut self, kind: Kind) -> Id {
        self.flush();
        self.doc.add(self.open.last().map(|o| o.id), kind)
    }

    fn flush(&mut self) {
        if !self.data.is_empty() {
            let text = std::mem::take(&mut self.data);
            self.doc.add(self.open.last().map(|o| o.id), Kind::Text(text));
        }
    }

    fn binding(&self, prefix: &str) -> Option<Arc<str>> {
        let found = self.bindings.iter().rev().find(|(p, _)| p == prefix);
        found.map(|(_, ns)| ns.clone()).filter(|ns| !ns.is_empty())
    }

    fn start_tag(&mut self) -> Result<()> {
        let name = self.q_name()?;
        let outer = self.bindings.len();
        let mut attrs: Vec<Attr> = Vec::new();
        let empty = loop {
            let spaced = self.spaces();
            match self.peek() {
                None => return self.ended(UNFINISHED),
                Some('>') => {
                    self.advance('>');
                    break false;
                }
                Some('/') => {
                    self.advance('/');
                    match self.peek() {
                        Some('>') => self.advance('>'),
                        None => return self.ended(UNFINISHED),
                        _ => return self.unfinished_tag(name),
                    }
                    break true;
                }
                Some(c) if spaced && (c == ':' || self.is_name_start(c)) => {
                    self.attribute(name, &mut attrs)?;
                }
                _ => return self.unfinished_tag(name),
            }
        };
        let ns = match self.reading {
            Reading::Plain => None,
            _ => self.resolve(name, &mut attrs)?,
        };
        if self.reading == Reading::Content {
            self.drop_redundant(outer, &mut attrs);
        }
        attrs.sort_by(|a, b| a.name.encode_utf16().cmp(b.name.encode_utf16()));
        // Most elements have one, and room for four takes more than the rest of them.
        attrs.shrink_to_fit();
        let element =
            Element { name: name.into(), ns, attrs, start: self.loc, end: self.loc };
        let id = self.add(Kind::Element(element));
        if empty {
            self.bindings.truncate(outer);
        } else {
            self.open.push(Open { id, name: name.into(), bindings: outer });
        }
        Ok(())
    }

    fn unfinished_tag<T>(&self, name: &str) -> Result<T> {
        self.fail(format!(
            "Element type \"{name}\" must be followed by either attribute specifications, \">\" or \"/>\"."
        ))
    }

    fn attribute(&mut self, element: &str, attrs: &mut Vec<Attr>) -> Result<()> {
        let name = self.q_name()?;
        self.spaces();
        if !self.skip("=") {
            if self.peek().is_none() {
                return self.ended(UNFINISHED);
            }
            return self.fail(format!(
                "Attribute name \"{name}\" associated with an element type \"{element}\" must be followed by the ' = ' character."
            ));
        }
        self.spaces();
        let Some(quote @ ('"' | '\'')) = self.peek() else {
            if self.peek().is_none() {
                return self.ended(UNFINISHED);
            }
            return self.fail(format!(
                "Open quote is expected for attribute \"{name}\" associated with an  element type  \"{element}\"."
            ));
        };
        self.advance(quote);
        let mut value = String::new();
        self.value_start = Some(self.loc);
        loop {
            match self.peek() {
                None => return self.ended(UNFINISHED),
                Some(c) if c == quote => break,
                Some('<') => {
                    return self.fail(format!(
                        "The value of attribute \"{name}\" associated with an element type \"{element}\" must not contain the '<' character."
                    ));
                }
                Some('&') => {
                    self.advance('&');
                    value.push(self.reference()?);
                    self.value_start = Some(self.loc);
                }
                Some(_) if self.newline() > 0 => {
                    value.extend(std::iter::repeat_n(' ', self.data_newlines()));
                }
                Some(c) if !self.is_valid(c) => {
                    return self.invalid_char(
                        c,
                        &format!("value of attribute \"{name}\" and element is \"{element}\""),
                    );
                }
                Some(c) => {
                    self.advance(c);
                    value.push(if c == '\t' { ' ' } else { c });
                }
            }
        }
        self.value_start = None;
        self.advance(quote);
        if self.reading == Reading::Plain {
            if attrs.iter().any(|a| a.name == name) {
                return self.fail(not_unique(name, element));
            }
            attrs.push(Attr { name: name.into(), ns: None, value });
            return Ok(());
        }
        let declared = if name == "xmlns" { Some("") } else { name.strip_prefix("xmlns:") };
        if let Some(prefix) = declared {
            let uri = value.trim_matches(|c| c <= ' ');
            self.declare(prefix, uri)?;
            let value = if self.reading == Reading::Content { uri.to_string() } else { value };
            // For XML 1.1, Java only looks for repeated declarations with the other attributes.
            if !self.v11 && attrs.iter().any(|a| a.name == name) {
                return self.fail(not_unique(name, element));
            }
            let ns = Some(XMLNS_NS.into());
            attrs.push(Attr { name: name.into(), ns, value });
            return Ok(());
        }
        attrs.push(Attr { name: name.into(), ns: None, value });
        Ok(())
    }

    fn declare(&mut self, prefix: &str, ns: &str) -> Result<()> {
        if prefix == "xmlns" || ns == XMLNS_NS {
            return self.fail(XMLNS_BOUND);
        }
        if (prefix == "xml") != (ns == XML_NS) {
            return self.fail(XML_BOUND);
        }
        if ns.is_empty() && !prefix.is_empty() && !self.v11 {
            return self.fail(format!(
                "The value of the attribute \"prefix=\"xmlns\",localpart=\"{prefix}\",rawname=\"xmlns:{prefix}\"\" is invalid. Prefixed namespace bindings may not be empty."
            ));
        }
        self.bindings.push((prefix.into(), ns.into()));
        Ok(())
    }

    /// Finds the namespaces of the element and its attributes once all declarations are known.
    fn resolve(&self, name: &str, attrs: &mut [Attr]) -> Result<Option<Arc<str>>> {
        let ns = match split(name) {
            ("xmlns", _) => {
                return self.fail(format!("Element \"{name}\" cannot have \"xmlns\" as its prefix."));
            }
            ("xml", _) => Some(XML_NS.into()),
            ("", _) => self.binding(""),
            (prefix, _) => match self.binding(prefix) {
                None => {
                    return self.fail(format!(
                        "The prefix \"{prefix}\" for element \"{name}\" is not bound."
                    ));
                }
                ns => ns,
            },
        };
        for a in attrs.iter_mut().filter(|a| a.ns.is_none()) {
            let (prefix, _) = split(&a.name);
            a.ns = match prefix {
                "" => continue,
                "xml" => Some(XML_NS.into()),
                _ => self.binding(prefix),
            };
            if a.ns.is_none() {
                return self.fail(format!(
                    "The prefix \"{prefix}\" for attribute \"{}\" associated with an element type \"{name}\" is not bound.",
                    a.name
                ));
            }
        }
        for (i, a) in attrs.iter().enumerate() {
            if attrs[i + 1..].iter().any(|b| a.local() == b.local() && a.ns == b.ns) {
                let local = a.local();
                return self.fail(match &a.ns {
                    Some(ns) => format!(
                        "Attribute \"{local}\" bound to namespace \"{ns}\" was already specified for element \"{name}\"."
                    ),
                    None => not_unique(local, name),
                });
            }
        }
        if name == "xmlns" || name.starts_with(':') || attrs.iter().any(|a| a.name.starts_with(':')) {
            return self.fail(DOM_NAMESPACE);
        }
        Ok(ns)
    }

    /// Removes declarations that repeat what is already in scope, or take a namespace away.
    fn drop_redundant(&self, outer: usize, attrs: &mut Vec<Attr>) {
        attrs.retain(|a| {
            if !a.is_namespace() {
                return true;
            }
            let prefix = a.name.strip_prefix("xmlns:").unwrap_or("");
            let before = self.bindings[..outer].iter().rev().find(|(p, _)| p == prefix);
            prefix != "xml"
                && !a.value.is_empty()
                && before.is_none_or(|(_, ns)| **ns != *a.value)
        });
    }

    fn end_tag(&mut self) -> Result<()> {
        let open = self.open.pop().expect("content is inside an element");
        let name = &open.name;
        if !self.skip(name) {
            if self.v11 && self.peek().is_none() {
                return self.ended(UNFINISHED);
            }
            return self.fail(format!(
                "The element type \"{name}\" must be terminated by the matching end-tag \"</{name}>\"."
            ));
        }
        self.spaces();
        if !self.skip(">") {
            if self.peek().is_none() {
                return self.ended(UNFINISHED);
            }
            return self.fail(format!(
                "The end-tag for element type \"{name}\" must end with a '>' delimiter."
            ));
        }
        self.open.push(open);
        self.flush();
        let open = self.open.pop().expect("just added");
        self.bindings.truncate(open.bindings);
        if let Kind::Element(e) = &mut self.doc.nodes[open.id].kind {
            e.end = self.loc;
        }
        Ok(())
    }
}

fn not_unique(name: &str, element: &str) -> String {
    format!("Attribute \"{name}\" was already specified for element \"{element}\".")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dom(source: &str) -> Document {
        parse(source.as_bytes()).unwrap().unwrap()
    }

    fn error(source: impl AsRef<[u8]>) -> (i32, i32, String) {
        let e = parse(source.as_ref()).unwrap().unwrap_err();
        (e.at.line, e.at.col, e.text)
    }

    #[test]
    fn positions_follow_the_tags() {
        let doc = dom("<?xml version=\"1.0\"?>\r\n<a>\u{1F600}<b/>\n</a>");
        let root = doc.element(doc.root()).unwrap();
        assert_eq!((root.start, root.end), (Loc { line: 2, col: 4 }, Loc { line: 3, col: 5 }));
        let (_, b) = doc.child_elements(doc.root()).next().unwrap();
        assert_eq!(b.start, Loc { line: 2, col: 10 }, "columns count UTF-16 units");
        // The declaration is looked for twice, which moves the rest of the line.
        let doc = dom("<?xmlx y?><a/>");
        assert_eq!(doc.element(doc.root()).unwrap().start.col, 20);
        // A line that follows a lone carriage return starts a column early.
        let doc = dom("<a>\rx</a>");
        assert_eq!(doc.element(doc.root()).unwrap().end, Loc { line: 2, col: 5 });
    }

    #[test]
    fn text_joins_cdata_and_normalises() {
        let doc = dom("<a b='x\ty\r\n&#10;'>1\r\n<![CDATA[<]]>&amp;<!--c-->2</a>");
        let kinds: Vec<&Kind> = doc[doc.root()].children.iter().map(|c| &doc[*c].kind).collect();
        assert!(doc.has_cdata(doc.root()) && !dom("<a><b/></a>").has_cdata(0));
        let expected = [Kind::Text("1\n<&".into()), Kind::Comment("c".into()), Kind::Text("2".into())];
        assert_eq!(kinds, expected.iter().collect::<Vec<_>>());
        assert_eq!(doc.element(doc.root()).unwrap().attr("b"), Some("x y \n"));
    }

    #[test]
    fn attributes_are_sorted_and_repeated_declarations_dropped() {
        let doc = dom("<a xmlns='u' z='1' b='2'><c xmlns='u' xmlns:p=' v ' p:d='3'/></a>");
        let root = doc.element(doc.root()).unwrap();
        let names = |e: &Element| e.attrs.iter().map(|a| a.name.clone()).collect::<Vec<_>>();
        assert_eq!(names(root), ["b", "xmlns", "z"]);
        let (_, c) = doc.child_elements(doc.root()).next().unwrap();
        assert_eq!(names(c), ["p:d", "xmlns:p"]);
        assert_eq!((c.ns.as_deref(), c.attr_ns("v", "d")), (Some("u"), Some("3")));
    }

    #[test]
    fn reports_malformed_input_like_java() {
        let mismatch = "The element type \"b\" must be terminated by the matching end-tag \"</b>\".";
        assert_eq!(error("<a><b></a>"), (1, 9, mismatch.into()));
        let entity = "The entity \"reg\" was referenced, but not declared.";
        assert_eq!(error("<a>\n&reg;</a>"), (2, 6, entity.into()));
        let reference = "Character reference \"&#x0013\" is an invalid XML character.";
        assert_eq!(error("<a b='&#x0013;'/>"), (1, 15, reference.into()));
        assert_eq!(error("<!DOCTYPE a><a/>"), (1, 10, DOCTYPE.into()));
        let state = "org.xml.sax.SAXException: Scanner State 24 not Recognized ";
        assert_eq!(error("<a><!DOCTYPE a></a>"), (0, 0, state.into()));
        assert_eq!(error(""), (1, 1, PREMATURE.into()));
        assert_eq!(error("<a/>x"), (1, 5, "Content is not allowed in trailing section.".into()));
    }

    #[test]
    fn decodes_what_the_header_declares() {
        let source = b"<?xml version='1.0' encoding='ISO-8859-1'?><a>\xE9</a>";
        let doc = parse(source).unwrap().unwrap();
        assert_eq!(doc[doc[doc.root()].children[0]].kind, Kind::Text("\u{E9}".into()));
        let prolog = "Content is not allowed in prolog.";
        let source = "<?xml version=\"1.0\" encoding=\"UTF-16\"?>\r\n\r\n<a/>";
        assert_eq!(error(source), (1, 40, prolog.into()));
        let bytes = "Invalid byte 2 of 2-byte UTF-8 sequence.";
        assert_eq!(error(b"<a>\n x\xC3(</a>"), (2, 3, bytes.into()));
        assert!(parse(b"<?xml version='1.0' encoding='Big5'?><a/>").is_err());
    }
}
