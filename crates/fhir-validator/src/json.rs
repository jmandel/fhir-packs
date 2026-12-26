//! JSON parser that reproduces the element positions, leniency and error text of the Java
//! validator's own parser (`org.hl7.fhir.utilities.json.parser`).
//!
//! Positions end up in the validator's output, so the push-back and location arithmetic follows
//! the Java code exactly, including counting columns in UTF-16 units. In lenient mode, deviations
//! from JSON (comments, missing commas, unquoted names) are recorded on the tree, not rejected.
//!
//! What has no such peculiarity is read by [`plain`], which gives the same tree in less time.

mod plain;

pub mod gson;
pub mod tracking;

use crate::characters::JavaText;
use std::collections::HashSet;

const MAX_DEPTH: usize = 500;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Loc {
    pub line: i32,
    pub col: i32,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Comment {
    pub content: String,
    pub start: Loc,
}

#[derive(Debug, PartialEq)]
pub struct Node {
    pub kind: Kind,
    pub start: Loc,
    pub end: Loc,
    pub comments: Vec<Comment>,
}

/// A definition is copied as a whole, and can be as large as content.
impl Clone for Node {
    fn clone(&self) -> Node {
        crate::budget::look();
        Node { kind: self.kind.clone(), start: self.start, end: self.end, comments: self.comments.clone() }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum Kind {
    Object(Object),
    Array(Array),
    String(String),
    /// The number exactly as written.
    Number(String),
    Boolean(bool),
    Null,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Object {
    pub props: Vec<Property>,
    pub extra_comma: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Property {
    pub name: String,
    pub value: Node,
    pub no_comma: bool,
    pub unquoted_name: bool,
    pub unquoted_value: bool,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Array {
    pub items: Vec<Node>,
    /// Parallel to `items`: whether each value was an unquoted string.
    pub unquoted: Vec<bool>,
    pub extra_comma: bool,
}

impl From<Kind> for Node {
    /// A node that is not from a text.
    fn from(kind: Kind) -> Node {
        Node::new(kind, Loc::default())
    }
}

impl Node {
    fn new(kind: Kind, start: Loc) -> Node {
        Node { kind, start, end: start, comments: Vec::new() }
    }

    pub fn type_name(&self) -> &'static str {
        match self.kind {
            Kind::Object(_) => "Object",
            Kind::Array(_) => "Array",
            Kind::String(_) => "String",
            Kind::Number(_) => "Number",
            Kind::Boolean(_) => "Boolean",
            Kind::Null => "Null",
        }
    }

    pub fn as_object(&self) -> Option<&Object> {
        match &self.kind {
            Kind::Object(o) => Some(o),
            _ => None,
        }
    }

    pub fn as_object_mut(&mut self) -> Option<&mut Object> {
        match &mut self.kind {
            Kind::Object(o) => Some(o),
            _ => None,
        }
    }

    pub fn as_array(&self) -> Option<&[Node]> {
        match &self.kind {
            Kind::Array(a) => Some(&a.items),
            _ => None,
        }
    }

    pub fn as_str(&self) -> Option<&str> {
        match &self.kind {
            Kind::String(s) => Some(s),
            _ => None,
        }
    }

    pub fn as_bool(&self) -> Option<bool> {
        match self.kind {
            Kind::Boolean(b) => Some(b),
            _ => None,
        }
    }

    /// Text of any primitive value; `None` for objects, arrays and null.
    pub fn primitive_text(&self) -> Option<&str> {
        match &self.kind {
            Kind::String(s) | Kind::Number(s) => Some(s),
            Kind::Boolean(true) => Some("true"),
            Kind::Boolean(false) => Some("false"),
            _ => None,
        }
    }

    pub fn get(&self, name: &str) -> Option<&Node> {
        self.as_object()?.get(name)
    }

    pub fn str_at(&self, name: &str) -> Option<&str> {
        self.get(name)?.as_str()
    }

    /// Items of the named array; empty if it is absent or not an array.
    pub fn list(&self, name: &str) -> &[Node] {
        self.get(name).and_then(Node::as_array).unwrap_or(&[])
    }
}

impl Property {
    pub fn new(name: impl Into<String>, value: Node) -> Property {
        let name = name.into();
        Property { name, value, no_comma: false, unquoted_name: false, unquoted_value: false }
    }
}

impl std::fmt::Display for Node {
    /// Writes JSON without white space, as Java does. It does not escape property names.
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        write(self, f, escape, str::to_string)
    }
}

/// The same as Java's composers for resources write it, which escape unusual white space.
pub struct Composed<'a>(pub &'a Node);

impl std::fmt::Display for Composed<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        write(self.0, f, crate::terminology::java::escape_json, str::to_string)
    }
}

/// The same as Gson writes it in its messages.
pub struct Gson<'a>(pub &'a Node);

impl std::fmt::Display for Gson<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        let escaped = |s: &str| {
            let control = |c| match c {
                '\u{8}' => Some("\\b"),
                '\u{c}' => Some("\\f"),
                '\u{2028}' => Some("\\u2028"),
                '\u{2029}' => Some("\\u2029"),
                _ => None,
            };
            let part = |c: char| control(c).map_or_else(|| escape(c.encode_utf8(&mut [0; 4])), str::to_string);
            s.chars().map(part).collect::<String>()
        };
        write(self.0, f, escaped, escaped)
    }
}

fn write(node: &Node, f: &mut std::fmt::Formatter, escape: fn(&str) -> String, name: fn(&str) -> String) -> std::fmt::Result {
    match &node.kind {
        Kind::Null => f.write_str("null"),
        Kind::Boolean(b) => write!(f, "{b}"),
        Kind::Number(n) => f.write_str(n),
        Kind::String(s) => write!(f, "\"{}\"", escape(s)),
        Kind::Array(a) => {
            f.write_str("[")?;
            for (i, item) in a.items.iter().enumerate() {
                f.write_str(if i > 0 { "," } else { "" })?;
                write(item, f, escape, name)?;
            }
            f.write_str("]")
        }
        Kind::Object(o) => {
            f.write_str("{")?;
            for (i, p) in o.props.iter().enumerate() {
                write!(f, "{}\"{}\":", if i > 0 { "," } else { "" }, name(&p.name))?;
                write(&p.value, f, escape, name)?;
            }
            f.write_str("}")
        }
    }
}

/// Escapes a string for JSON. White space outside ASCII stays as it is.
pub fn escape(text: &str) -> String {
    crate::budget::look_for(text.len());
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '\r' => out += "\\r",
            '\n' => out += "\\n",
            '\t' => out += "\\t",
            '"' => out += "\\\"",
            '\\' => out += "\\\\",
            c if (c as u32) < 32 => out += &format!("\\u{:04x}", c as u32),
            c => out.push(c),
        }
    }
    out
}

/// The names that an object has so far, to find one that is there twice.
#[derive(Default)]
struct Names(HashSet<String>);

impl Names {
    /// Whether there is one with this name. `props` are those of the last time, with others behind them, all of different names.
    fn have(&mut self, name: &str, props: &[Property]) -> bool {
        if props.len() < 32 {
            return props.iter().any(|p| p.name == name);
        }
        self.0.extend(props[self.0.len()..].iter().map(|p| p.name.clone()));
        self.0.contains(name)
    }
}

impl Object {
    /// The value of the named property, to be changed.
    pub fn get_mut(&mut self, name: &str) -> Option<&mut Node> {
        self.props.iter_mut().rev().find(|p| p.name == name).map(|p| &mut p.value)
    }

    /// The named property. As in Java, the last duplicate wins.
    pub fn get(&self, name: &str) -> Option<&Node> {
        self.props.iter().rev().find(|p| p.name == name).map(|p| &p.value)
    }
}

/// Strict parse, as used for packages, manifests and configuration.
pub fn parse(source: &str) -> Result<Node, String> {
    match plain::parse(source, 0, true) {
        Some(node) => Ok(node),
        None => Parser::new(source, false, 0)?.element(),
    }
}

/// Lenient object parse, as used for content being validated. `line` offsets reported positions.
pub fn parse_lenient(source: &str, line: i32) -> Result<Node, String> {
    match plain::parse(source, line, false) {
        Some(node) => Ok(node),
        None => Parser::new(source, true, line)?.object_source(),
    }
}

/// Strict parse of a source that must be an object.
pub fn parse_object(source: &str) -> Result<Node, String> {
    match plain::parse(source, 0, true) {
        Some(node) => Ok(node),
        None => Parser::new(source, false, 0)?.object_source(),
    }
}

/// Like `parse_object`, for content that Java reads with the parser that it uses for what it validates: that misreads
/// an empty array in an array.
pub fn parse_object_as_content(source: &str) -> Result<Node, String> {
    if let Some(node) = plain::parse(source, 0, true) {
        return Ok(node);
    }
    let mut parser = Parser::new(source, false, 0)?;
    parser.misreads = true;
    parser.object_source()
}

/// Lenient object parse, except that property names must be unique.
pub fn parse_json5(source: &str) -> Result<Node, String> {
    let mut parser = Parser::new(source, true, 0)?;
    parser.unique = true;
    parser.object_source()
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Token {
    Open,
    Close,
    String,
    Number,
    Colon,
    Comma,
    OpenArray,
    CloseArray,
    Eof,
    Null,
    Boolean,
}

impl Token {
    fn is_value(self) -> bool {
        use Token::*;
        matches!(self, Open | String | Number | OpenArray | Boolean | Null)
    }
}

/// Java's `JsonLocationData`, which can step back over one line break.
#[derive(Clone, Copy)]
struct Cursor {
    line: i32,
    col: i32,
    last_col: i32,
}

impl Cursor {
    fn new_line(&mut self) {
        self.line += 1;
        self.last_col = self.col;
        self.col = 1;
    }

    fn advance(&mut self, ch: u16) {
        if ch == b'\n' as u16 {
            self.new_line()
        } else {
            self.col += 1
        }
    }

    fn prev(&self) -> Loc {
        if self.col == 1 {
            Loc { line: self.line - 1, col: self.last_col }
        } else {
            Loc { line: self.line, col: self.col - 1 }
        }
    }

    fn back(&mut self) {
        if self.col == 1 {
            self.line -= 1;
            self.col = self.last_col;
        } else {
            self.col -= 1;
        }
    }

    fn loc(&self) -> Loc {
        Loc { line: self.line, col: self.col }
    }
}

struct State {
    name: Option<String>,
    is_prop: bool,
}

struct Lexer {
    source: Vec<u16>,
    /// Index of the last character read; -1 before the first.
    cursor: isize,
    peek: Vec<u16>,
    value: Option<String>,
    token: Token,
    states: Vec<State>,
    location: Cursor,
    last_aws: Loc,
    lenient: bool,
    comments: Vec<Comment>,
    unquoted: bool,
    brackets: Vec<char>,
}

fn is_alpha(ch: u16) -> bool {
    u8::try_from(ch).is_ok_and(|c| c.is_ascii_alphabetic())
}

fn is_digit(ch: u16) -> bool {
    u8::try_from(ch).is_ok_and(|c| c.is_ascii_digit())
}

fn is(ch: u16, set: &[u8]) -> bool {
    u8::try_from(ch).is_ok_and(|c| set.contains(&c))
}

fn show(ch: u16) -> String {
    String::from_utf16_lossy(&[ch])
}

impl Lexer {
    fn new(source: &str, lenient: bool, line: i32) -> Result<Lexer, String> {
        let mut lexer = Lexer {
            source: source.encode_utf16().filter(|c| *c != 0xFEFF).collect(),
            cursor: -1,
            peek: Vec::new(),
            value: None,
            token: Token::Eof,
            states: Vec::new(),
            location: Cursor { line: line + 1, col: 1, last_col: 1 },
            last_aws: Loc::default(),
            lenient,
            comments: Vec::new(),
            unquoted: false,
            brackets: Vec::new(),
        };
        lexer.next()?;
        Ok(lexer)
    }

    fn more(&self) -> bool {
        !self.peek.is_empty() || self.cursor < self.source.len() as isize
    }

    fn read(&mut self) -> u16 {
        let ch = self.peek.pop().unwrap_or_else(|| {
            self.cursor += 1;
            self.source.get(self.cursor as usize).copied().unwrap_or(0)
        });
        self.location.advance(ch);
        ch
    }

    fn push(&mut self, ch: u16) {
        self.peek.push(ch);
        self.location.back();
    }

    fn error(&self, msg: &str) -> String {
        let value = self.value.as_deref().unwrap_or("null");
        let mut path = String::new();
        for s in &self.states {
            path.push('/');
            path.push_str(s.name.as_deref().unwrap_or("null"));
        }
        path.push_str(value);
        format!("Error parsing JSON source: {msg} at Line {} (path=[{path}])", self.location.line)
    }

    fn take_word(&mut self, first: u16, accept: impl Fn(u16) -> bool) -> String {
        let mut ch = first;
        let mut word = Vec::new();
        while self.more() && accept(ch) {
            word.push(ch);
            ch = self.read();
        }
        self.push(ch);
        String::from_utf16_lossy(&word)
    }

    fn next(&mut self) -> Result<(), String> {
        let mut ch;
        loop {
            ch = self.read();
            if self.lenient && ch == b'/' as u16 {
                let start = self.location.prev();
                let second = self.read();
                if second == b'/' as u16 {
                    let mut text = Vec::new();
                    let mut first = true;
                    while self.more() && !is(ch, b"\r\n") {
                        if !first {
                            text.push(ch);
                        }
                        first = false;
                        ch = self.read();
                    }
                    let content = String::from_utf16_lossy(&text).java_trim().to_string();
                    self.comments.push(Comment { content, start });
                } else {
                    self.push(second);
                }
            }
            if !(self.more() && is(ch, b" \r\n\t")) {
                break;
            }
        }
        self.last_aws = self.location.prev();
        self.unquoted = false;
        if !self.more() {
            self.token = Token::Eof;
            if !self.brackets.is_empty() {
                let open: Vec<String> = self.brackets.iter().map(char::to_string).collect();
                return Err(self.error(&format!(
                    // Java's text: JsonLexer, with a list.
                    "One or more parenthesis were not closed: [{}]",
                    open.join(", ")
                )));
            }
            return Ok(());
        }
        self.token = match u8::try_from(ch).unwrap_or(0) {
            b'{' => {
                self.brackets.push('{');
                Token::Open
            }
            b'[' => {
                self.brackets.push('[');
                Token::OpenArray
            }
            b'}' => match self.brackets.pop() {
                Some('{') => Token::Close,
                Some(_) => return Err(self.error("Unexpected close marker '}'. Expected ']'")),
                None => return Err(self.error("Unexpected close marker '}' at end of JSON")),
            },
            b']' => match self.brackets.pop() {
                Some('[') => Token::CloseArray,
                Some(_) => return Err(self.error("Unexpected close marker ']'. Expected '}'")),
                None => return Err(self.error("Unexpected close marker ']' at end of JSON")),
            },
            b':' => Token::Colon,
            b',' => Token::Comma,
            b'"' => {
                self.string()?;
                Token::String
            }
            _ if is_digit(ch) || ch == b'-' as u16 => {
                self.value = Some(self.take_word(ch, |c| is_digit(c) || is(c, b"-.+eE")));
                Token::Number
            }
            _ if is_alpha(ch) || ch == b'_' as u16 => {
                let word = self.take_word(ch, |c| is_alpha(c) || is_digit(c) || is(c, b"_.-"));
                let token = match word.as_str() {
                    "true" | "false" => Token::Boolean,
                    "null" => Token::Null,
                    _ => Token::String,
                };
                self.unquoted = token == Token::String;
                self.value = Some(word);
                if self.unquoted && !self.lenient {
                    let word = self.value.as_deref().unwrap_or_default();
                    return Err(self.error(&format!("Unexpected content '{word}' in json format")));
                }
                token
            }
            _ => {
                return Err(self.error(&format!("Unexpected content '{}' in json format", show(ch))))
            }
        };
        Ok(())
    }

    /// Reads a string whose opening quote has been consumed.
    fn string(&mut self) -> Result<(), String> {
        let mut text = Vec::new();
        loop {
            let mut ch = self.read();
            if ch == b'\\' as u16 {
                ch = self.read();
                text.push(match u8::try_from(ch).unwrap_or(0) {
                    c @ (b'"' | b'\'' | b'\\' | b'/') => c as u16,
                    b'n' => b'\n' as u16,
                    b'r' => b'\r' as u16,
                    // JAVA-BUG(form-feed-in-json): `\b` and `\f` are missing here.
                    b't' => b'\t' as u16,
                    b'u' => self.unicode_escape()?,
                    _ => {
                        return Err(self.error(&format!("unknown escape sequence: \\{}", show(ch))))
                    }
                });
                ch = b' ' as u16;
            } else if ch != b'"' as u16 {
                text.push(ch);
            }
            if !self.more() {
                return Err(self.error("Unclosed string"));
            }
            if ch == b'"' as u16 {
                break;
            }
        }
        self.value = Some(String::from_utf16_lossy(&text));
        Ok(())
    }

    fn unicode_escape(&mut self) -> Result<u16, String> {
        if self.cursor > self.source.len() as isize - 4 {
            return Err(self.error("Attempt to read past end of source"));
        }
        // Java allows one character too many here, and then fails when it takes them.
        if self.cursor == self.source.len() as isize - 4 {
            let (start, length) = (self.cursor + 1, self.source.len());
            return Err(format!("start {start}, end {}, length {length}", start + 4));
        }
        let mut digits = Vec::new();
        for _ in 0..4 {
            digits.push(self.read());
        }
        let digits = String::from_utf16_lossy(&digits);
        // Java reads a number with its sign, and takes the end of it.
        crate::fhirpath::text::parse_hex(&digits).map(|n| n as u16)
    }

    fn consume(&mut self, token: Token) -> Result<Option<String>, String> {
        if self.token != token {
            return Err(self.error(&format!(
                "JSON syntax error - found {:?} expecting {token:?}",
                self.token
            )));
        }
        let result = self.value.clone();
        self.next()?;
        Ok(result)
    }

    fn in_object(&self) -> Result<bool, String> {
        self.states.last().map(|s| s.is_prop).ok_or_else(|| "null".to_string())
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Item {
    Object,
    String,
    Number,
    Boolean,
    Array,
    End,
    Eof,
    Null,
}

struct Parser {
    lexer: Lexer,
    item: Item,
    name: Option<String>,
    value: Option<String>,
    lenient: bool,
    /// Whether an empty array in an array is misread.
    misreads: bool,
    /// Rejects repeated property names.
    unique: bool,
    start: Loc,
    end: Option<Loc>,
    no_comma: bool,
    unquoted_name: bool,
    unquoted_value: bool,
    depth: usize,
}

impl Parser {
    fn new(source: &str, lenient: bool, line: i32) -> Result<Parser, String> {
        Ok(Parser {
            lexer: Lexer::new(source, lenient, line)?,
            item: Item::Object,
            name: None,
            value: None,
            lenient,
            unique: !lenient,
            misreads: lenient,
            start: Loc::default(),
            end: None,
            no_comma: false,
            unquoted_name: false,
            unquoted_value: false,
            depth: 0,
        })
    }

    fn here(&self) -> Loc {
        self.end.unwrap_or_else(|| self.lexer.location.loc())
    }

    fn object_source(mut self) -> Result<Node, String> {
        let mut result = Node::new(Kind::Null, self.lexer.last_aws);
        result.comments = std::mem::take(&mut self.lexer.comments);
        if self.lexer.token != Token::Open {
            return Err(self
                .lexer
                .error(&format!("Unexpected content at start of JSON: {:?}", self.lexer.token)));
        }
        let object = self.root_object()?;
        result.end = self.here();
        result.kind = Kind::Object(object);
        if self.lexer.token != Token::Eof {
            return Err(self
                .lexer
                .error(&format!("Unexpected content at end of JSON: {:?}", self.lexer.token)));
        }
        Ok(result)
    }

    fn root_object(&mut self) -> Result<Object, String> {
        self.lexer.next()?;
        self.lexer.states.push(State { name: Some(String::new()), is_prop: true });
        if self.lexer.token == Token::Close {
            self.end = Some(self.lexer.location.loc());
            self.lexer.next()?;
            return Ok(Object::default());
        }
        self.property()?;
        self.read_object("$")
    }

    fn element(mut self) -> Result<Node, String> {
        let kind = match self.lexer.token {
            Token::Open => return self.object_source(),
            Token::OpenArray => {
                let mut result = Node::new(Kind::Null, self.lexer.last_aws);
                self.lexer.next()?;
                self.lexer.states.push(State { name: Some(String::new()), is_prop: false });
                let mut array = Array::default();
                if self.lexer.token != Token::CloseArray {
                    self.property()?;
                    array = self.read_array("$", true)?.0;
                }
                result.end = self.here();
                result.kind = Kind::Array(array);
                return Ok(result);
            }
            Token::Boolean => Kind::Boolean(self.lexer.value.as_deref() == Some("true")),
            Token::Null => Kind::Null,
            Token::Number => Kind::Number(self.lexer.value.take().unwrap_or_default()),
            Token::String => Kind::String(self.lexer.value.take().unwrap_or_default()),
            token => {
                return Err(self
                    .lexer
                    .error(&format!("Unexpected content at start of JSON: {token:?}")))
            }
        };
        let mut result = Node::new(kind, self.lexer.last_aws);
        result.end = self.here();
        Ok(result)
    }

    fn enter(&mut self) -> Result<(), String> {
        self.depth += 1;
        if self.depth > MAX_DEPTH {
            return Err(self
                .lexer
                .error(&format!("Exceeded maximum JSON nesting depth of {MAX_DEPTH}")));
        }
        Ok(())
    }

    fn primitive(&mut self) -> Kind {
        let value = self.value.take().unwrap_or_default();
        match self.item {
            Item::Boolean => Kind::Boolean(value == "true"),
            Item::Number => Kind::Number(value),
            Item::Null => Kind::Null,
            _ => Kind::String(value),
        }
    }

    /// The path of what a property has, as Java's messages give it: by then the name is that of the first property inside.
    fn path_inside(&self, path: &str) -> String {
        format!("{path}.{}", self.name.as_deref().unwrap_or_default())
    }

    /// The strict way is for definitions, which are also read for others, and in statics.
    fn look(&self) {
        if self.lexer.lenient {
            crate::budget::look();
        }
    }

    fn add<T>(&self, list: &mut Vec<T>, item: T) {
        if self.lexer.lenient { crate::budget::push(list, item) } else { list.push(item) }
    }

    fn read_object(&mut self, path: &str) -> Result<Object, String> {
        self.enter()?;
        let (mut object, mut names) = (Object::default(), Names::default());
        while self.item != Item::End {
            object.extra_comma = false;
            if self.item == Item::Eof {
                return Err(self.lexer.error("Unexpected End of File"));
            }
            self.look();
            let name = self.name.clone().unwrap_or_default();
            let mut child = Node::new(Kind::Null, self.start);
            child.comments = std::mem::take(&mut self.lexer.comments);
            if self.unique && names.have(&name, &object.props) {
                return Err(self.lexer.error(&format!("Duplicated property name: {name} @ {path}")));
            }
            let (no_comma, unquoted_name, unquoted_value) =
                (self.no_comma, self.unquoted_name, self.unquoted_value);
            match self.item {
                Item::Object => {
                    self.next(false)?;
                    child.kind = Kind::Object(self.read_object(&self.path_inside(path))?);
                    child.end = self.here();
                }
                Item::Array => {
                    self.next(false)?;
                    let (array, end) = self.read_array(&self.path_inside(path), false)?;
                    if array.items.is_empty() {
                        self.next(true)?;
                    }
                    child.end = end.unwrap_or_else(|| self.here());
                    child.kind = Kind::Array(array);
                }
                _ => {
                    child.kind = self.primitive();
                    child.end = self.here();
                }
            }
            self.add(&mut object.props, Property { name, value: child, no_comma, unquoted_name, unquoted_value });
            self.no_comma = false;
            self.end = Some(self.lexer.location.loc());
            object.extra_comma = self.lexer.token == Token::Comma;
            self.next(false)?;
        }
        self.depth -= 1;
        Ok(object)
    }

    /// Returns the array and the position after its last item, if it has any.
    fn read_array(&mut self, path: &str, root: bool) -> Result<(Array, Option<Loc>), String> {
        self.enter()?;
        let mut array = Array::default();
        let mut end = None;
        while !(self.item == Item::End || (root && self.item == Item::Eof)) {
            array.extra_comma = false;
            if self.item == Item::Eof {
                return Err(self.lexer.error("Unexpected End of File"));
            }
            self.look();
            let mut child = Node::new(Kind::Null, self.start);
            child.comments = std::mem::take(&mut self.lexer.comments);
            array.unquoted.push(self.unquoted_value);
            let child_path = format!("{path}[{}]", array.items.len());
            match self.item {
                Item::Object => {
                    self.next(false)?;
                    child.kind = Kind::Object(self.read_object(&child_path)?);
                }
                Item::Array => {
                    self.next(false)?;
                    let inner = self.read_array(&child_path, false)?.0;
                    // JAVA-BUG(empty-array-in-an-array): the bracket of an empty array directly in another array is not
                    // consumed, so the rest is misread. Right would be to consume it, as the parser for definitions does.
                    if inner.items.is_empty() && !self.misreads {
                        self.next(true)?;
                    }
                    child.kind = Kind::Array(inner);
                }
                _ => child.kind = self.primitive(),
            }
            child.end = self.here();
            self.add(&mut array.items, child);
            self.no_comma = false;
            end = Some(self.lexer.location.loc());
            array.extra_comma = self.lexer.token == Token::Comma;
            self.next(false)?;
        }
        self.depth -= 1;
        Ok((array, end))
    }

    fn next(&mut self, no_pop: bool) -> Result<(), String> {
        match self.item {
            Item::Object => {
                self.lexer.consume(Token::Open)?;
                self.lexer.states.push(State { name: self.name.clone(), is_prop: true });
                if self.lexer.token == Token::Close {
                    self.item = Item::End;
                    self.lexer.next()
                } else {
                    self.property()
                }
            }
            Item::Array => {
                self.lexer.next()?;
                let name = format!("{}[]", self.name.as_deref().unwrap_or("null"));
                self.lexer.states.push(State { name: Some(name), is_prop: false });
                self.property()
            }
            Item::Eof => Err(self
                .lexer
                .error("JSON Syntax Error - attempt to read past end of json stream")),
            Item::Null | Item::String | Item::Number | Item::End | Item::Boolean => {
                if self.item == Item::End && !no_pop {
                    self.lexer.states.pop();
                }
                match self.lexer.token {
                    Token::Comma => {
                        self.lexer.next()?;
                        if self.lenient && matches!(self.lexer.token, Token::CloseArray | Token::Close)
                        {
                            self.item = Item::End;
                            self.lexer.next()
                        } else {
                            self.property()
                        }
                    }
                    Token::Close | Token::CloseArray => {
                        self.item = Item::End;
                        self.lexer.next()
                    }
                    Token::Eof => {
                        self.item = Item::Eof;
                        Ok(())
                    }
                    token
                        if self.lenient
                            && (token == Token::String
                                || (!self.lexer.in_object()? && token.is_value())) =>
                    {
                        self.no_comma = true;
                        self.property()
                    }
                    _ => Err(self.lexer.error("Unexpected JSON syntax")),
                }
            }
        }
    }

    fn property(&mut self) -> Result<(), String> {
        if self.lexer.in_object()? {
            self.unquoted_name = self.lexer.unquoted;
            self.name = self.lexer.consume(Token::String)?;
            self.value = None;
            self.lexer.consume(Token::Colon)?;
        }
        self.start = self.lexer.last_aws;
        self.end = Some(self.lexer.location.loc());
        self.unquoted_value = self.lexer.unquoted;
        self.item = match self.lexer.token {
            Token::Null => Item::Null,
            Token::String => Item::String,
            Token::Boolean => Item::Boolean,
            Token::Number => Item::Number,
            Token::Open => Item::Object,
            Token::OpenArray => Item::Array,
            Token::CloseArray => Item::End,
            token => return Err(self.lexer.error(&format!("not done yet (b): {token:?}"))),
        };
        if !matches!(self.item, Item::Object | Item::Array | Item::End) {
            self.value = self.lexer.value.clone();
            self.lexer.next()?;
        }
        Ok(())
    }
}

/// The error of the parser that Java has in its clients and its classes for resources, which is older than the one that
/// reads content, and says some things differently.
pub fn as_older_parser(error: String, source: &str) -> String {
    // Java's text: JsonLexer, with what the lexer puts before and after it.
    let error = error.replace("source: Unclosed string at", "source: premature termination of json stream during a string at");
    if let Some((start, end)) = error.split_once("Duplicated property name: ").and_then(|(_, r)| r.split_once(" @ ")) {
        let end = end.split_once(" at Line ").map_or("", |(_, e)| e);
        // Java's text: JsonTrackingParser, in two parts.
        return format!("Error parsing JSON source: Duplicated property name: {start} at Line {end}");
    }
    // Java's text: JsonLexer, with a list.
    if let Some((start, rest)) = error.split_once("One or more parenthesis were not closed: [") {
        let (open, end) = rest.split_once(']').unwrap_or_default();
        return format!("{start}{}{end}", at_the_end(source, open.ends_with('[')));
    }
    let Some((start, rest)) = error.split_once("Unexpected content '") else { return error };
    let Some((what, end)) = rest.split_once("' in json format") else { return error };
    // It takes the beginning of a word for that of one of these, and reads as many characters.
    if let Some(word) = ["true", "false", "null"].into_iter().find(|w| what.starts_with(&w[..1])) {
        let read: String = source[source.find(what).unwrap_or(0)..].chars().take(word.len()).collect();
        let end = end.replace(&format!("(path=[{what}])"), &format!("(path=[{read}])"));
        return format!("{start}Syntax error in json reading special word {word}{end}");
    }
    let end = match what.len() > 1 {
        // The older one looks at a word one character at a time.
        true => end.replace(&format!("(path=[{what}])"), "(path=[null])"),
        false => end.to_string(),
    };
    format!("{start}Unexpected char '{}' in json stream{end}", &what[..what.chars().next().map_or(0, char::len_utf8)])
}

/// What the older parser says of JSON that ends too early, in an array or in an object.
fn at_the_end(source: &str, in_array: bool) -> &'static str {
    let source = source.trim_end();
    let before_text = || {
        let mut rest = source.strip_suffix('"')?;
        loop {
            rest = &rest[..rest.rfind('"')?];
            if rest.bytes().rev().take_while(|b| *b == b'\\').count() % 2 == 0 {
                return rest.trim_end().chars().last();
            }
        }
    };
    match source.chars().last() {
        // Java's text: JsonTrackingParser and its lexer, with the name of a token.
        Some(':') => "not done yet (b): Eof",
        Some(',' | '[' | '{') if in_array => "not done yet (b): Eof",
        Some(',' | '{') => "JSON syntax error - found Eof expecting String",
        Some('"') if !in_array && before_text() != Some(':') => "JSON syntax error - found Eof expecting Colon",
        _ => "Unexpected End of File",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn records_lenient_deviations() {
        let n = parse_lenient("{\n  // hi\n  a : 1\n  \"b\" : [x, 2,],\n}", 0).unwrap();
        let o = n.as_object().unwrap();
        assert!(o.extra_comma);
        assert!(o.props[0].unquoted_name && !o.props[0].no_comma);
        assert_eq!(o.props[0].value.comments[0].content, "hi");
        assert!(o.props[1].no_comma);
        let Kind::Array(a) = &o.props[1].value.kind else { panic!() };
        assert_eq!((a.items.len(), a.extra_comma, a.unquoted[0]), (2, true, true));
    }

    #[test]
    fn strict_mode_rejects_what_lenient_mode_records() {
        for bad in ["{\"a\":1 \"b\":2}", "{a:1}", "{\"a\":1,\"a\":2}", "{\"a\":[1,2}", "{\"a\":\"x"] {
            assert!(parse(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn reports_an_escape_that_is_cut_as_java() {
        let error = |s: &str| parse_lenient(s, 0).unwrap_err();
        assert_eq!(error(r#"{"resourceType":"Basic","id":"\u007"#), "start 32, end 36, length 35");
        assert!(error(r#"{"id":"\u00"#).starts_with("Error parsing JSON source: Attempt to read past end of source"));
    }

    #[test]
    fn writes_what_it_read() {
        let source = "{\"a\":[1.50,true,null,\"x\\n\\u0001\\\"\u{a0}\"],\"b\":{}}";
        assert_eq!(parse(source).unwrap().to_string(), source);
        assert!(parse_json5("{a:1 b:2}").is_ok() && parse_json5("{a:1,a:2}").is_err());
        assert!(parse_object("[]").is_err());
    }

    /// `JsonWriter` of Gson escapes these two, since JavaScript took them for the end of a line, and names like values.
    #[test]
    fn writes_what_gson_shows() {
        let node = parse(r#"{"a\u2028\"":["\u2029x\u0008\u000c\u0001\u007f\n",1.50,null,true]}"#).unwrap();
        assert_eq!(Gson(&node).to_string(), r#"{"a\u2028\"":["\u2029x\b\f\u0001"#.to_string() + "\u{7f}" + r#"\n",1.50,null,true]}"#);
    }

    #[test]
    fn handles_empty_containers_and_escapes() {
        let n = parse(r#"{"a":{},"b":[],"c":[{},[]],"d":"é\n\/"}"#).unwrap();
        assert_eq!(n.as_object().unwrap().props.len(), 4);
        assert_eq!(n.list("c").len(), 2);
        assert_eq!(n.str_at("d"), Some("é\n/"));
        assert!(parse_lenient(r#"{"c":[{},[]],"d":1}"#, 0).is_err(), "Java misparses this");
    }

    #[test]
    fn says_what_the_older_parser_says() {
        let said = |text: &str| as_older_parser(parse_object(text).unwrap_err(), text).replace("Error parsing JSON source: ", "");
        // As recorded from Java, but for the last.
        assert_eq!(said("Sorry"), "Unexpected char 'S' in json stream at Line 1 (path=[null])");
        assert_eq!(said("é"), "Unexpected char 'é' in json stream at Line 1 (path=[null])");
        assert_eq!(said("<html>"), "Unexpected char '<' in json stream at Line 1 (path=[null])");
        assert_eq!(said(r#"{"a":"1","a":"2"}"#), "Duplicated property name: a at Line 1 (path=[/2])");
        let nested = parse_object(r#"{"a":{"b":1,"b":2}}"#).unwrap_err();
        assert!(nested.contains("Duplicated property name: b @ $.b at "), "{nested}");
        assert_eq!(said(r#"{"a":"1"#), "premature termination of json stream during a string at Line 1 (path=[/a])");
        assert_eq!(said("no such page"), "Syntax error in json reading special word null at Line 1 (path=[no s])");
    }

    /// As `JsonTrackingParser` said it, for JSON that was cut at each of these places.
    #[test]
    fn says_where_json_ended_as_the_older_parser() {
        let (value, text, colon, end) = ("not done yet (b): Eof", "found Eof expecting String", "found Eof expecting Colon", "Unexpected End of File");
        for (source, expected) in [
            ("{", text), (r#"{"a" "#, colon), (r#"{"a" : "#, value), (r#"{"a":["#, value), (r#"{"a":[{"#, text), (r#"{"a":[{"b":1"#, end),
            (r#"{"a":[{"b":1,"#, text), (r#"{"a":[{"b":1,"c""#, colon), (r#"{"a":[{"b":1,"c":"x\"y""#, end), (r#"{"a":[{"b":1}, "#, value),
            (r#"{"a":[{"b":1}, 2"#, end), (r#"{"a":["x""#, end),
        ] {
            let said = as_older_parser(parse_object(source).unwrap_err(), source);
            assert!(said.contains(expected), "{source}: {said}");
        }
    }
}
