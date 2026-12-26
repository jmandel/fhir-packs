//! JSON as Java's `JsonTrackingParser` reads it, with which its typed parsers for R4 and R4B start. It takes some that is
//! not JSON, such as `[1,]`, stops at a name that an object has twice, and leaves `true` and `false` out of lists.

use super::{Array, Kind, Loc, Node, Object, Property};
use crate::fhirpath::decimal::{decimal_error, BigDecimal};

const MAX_DEPTH: usize = 500;

type Result<T> = std::result::Result<T, String>;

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

/// What was read last: a value, or the end of what it was in.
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

/// Reads a text, which has to be an object.
pub fn parse(source: &str) -> Result<Node> {
    let source: Vec<u16> = source.encode_utf16().collect();
    let lexer = Lexer { source, read: 0, pushed: None, line: 1, token: Token::Eof, value: None, states: Vec::new() };
    let mut p = Parser { lexer, item: Item::Object, name: String::new(), value: None, depth: 0 };
    p.lexer.advance()?;
    if p.lexer.token != Token::Open {
        return p.lexer.error(&format!("Unexpected content at start of JSON: {:?}", p.lexer.token));
    }
    p.lexer.advance()?;
    p.lexer.states.push((String::new(), false));
    let mut object = Object::default();
    if p.lexer.token != Token::Close {
        p.property()?;
        p.object(&mut object)?;
    }
    Ok(node(Kind::Object(object)))
}

fn node(kind: Kind) -> Node {
    Node::new(kind, Loc::default())
}

/// The text that Java has for a number of this parser, other than its literal: `1E+2` for `1e2`.
pub fn written_anew(number: &str) -> String {
    BigDecimal::parse(number).map_or_else(|| number.to_string(), |n| n.to_string())
}

struct Lexer {
    source: Vec<u16>,
    /// How many characters are read. It goes one beyond the end when that is reached.
    read: usize,
    /// The character after a number, which is read again.
    pushed: Option<u16>,
    line: usize,
    token: Token,
    value: Option<String>,
    /// The names of what it is in, and whether that is a list.
    states: Vec<(String, bool)>,
}

impl Lexer {
    fn error<T>(&self, message: &str) -> Result<T> {
        let names: String = self.states.iter().map(|(name, _)| format!("/{name}")).collect();
        let value = self.value.as_deref().unwrap_or("null");
        Err(format!("Error parsing JSON source: {message} at Line {} (path=[{names}{value}])", self.line))
    }

    fn has_more(&self) -> bool {
        self.pushed.is_some() || self.read <= self.source.len()
    }

    fn next(&mut self) -> u16 {
        if let Some(c) = self.pushed.take() {
            return c;
        }
        self.read += 1;
        let c = self.source.get(self.read - 1).copied().unwrap_or(0);
        self.line += usize::from(c == 0x0A);
        c
    }

    /// Some characters at once.
    fn take(&mut self, count: usize) -> Result<String> {
        let (from, length) = (self.read, self.source.len());
        if from + count > length + 1 {
            return self.error("Attempt to read past end of source");
        }
        let Some(text) = self.source.get(from..from + count) else {
            return Err(format!("begin {from}, end {}, length {length}", from + count));
        };
        self.read += count;
        self.line += text.iter().filter(|c| **c == 0x0A).count();
        Ok(String::from_utf16_lossy(text))
    }

    fn word(&mut self, word: &str, token: Token) -> Result<()> {
        self.token = token;
        let value = format!("{}{}", &word[..1], self.take(word.len() - 1)?);
        let is_wrong = value != word;
        self.value = Some(value);
        match is_wrong {
            true => self.error(&format!("Syntax error in json reading special word {word}")),
            false => Ok(()),
        }
    }

    fn advance(&mut self) -> Result<()> {
        let mut c = self.next();
        while self.has_more() && matches!(c, 0x20 | 0x0D | 0x0A | 0x09) {
            c = self.next();
        }
        if !self.has_more() {
            self.token = Token::Eof;
            return Ok(());
        }
        self.token = match u8::try_from(c).unwrap_or(0) {
            b'{' => Token::Open,
            b'}' => Token::Close,
            b'[' => Token::OpenArray,
            b']' => Token::CloseArray,
            b':' => Token::Colon,
            b',' => Token::Comma,
            b'"' => {
                self.token = Token::String;
                self.value = Some(self.string()?);
                Token::String
            }
            b't' => return self.word("true", Token::Boolean),
            b'f' => return self.word("false", Token::Boolean),
            b'n' => return self.word("null", Token::Null),
            b'0'..=b'9' | b'-' => {
                self.value = Some(self.number(c));
                Token::Number
            }
            _ => return self.error(&format!("Unexpected char '{}' in json stream", String::from_utf16_lossy(&[c]))),
        };
        Ok(())
    }

    fn string(&mut self) -> Result<String> {
        let mut text = Vec::new();
        loop {
            let mut c = self.next();
            if c == u16::from(b'\\') {
                c = self.next();
                text.push(match u8::try_from(c).unwrap_or(0) {
                    b'"' | b'\'' | b'\\' | b'/' => c,
                    b'n' => 0x0A,
                    b'r' => 0x0D,
                    // JAVA-BUG(form-feed-in-json): `\b` and `\f` are missing here.
                    b't' => 0x09,
                    b'u' => {
                        let digits = self.take(4)?;
                        let n = crate::fhirpath::text::parse_hex(&digits)?;
                        n as u16
                    }
                    _ => return self.error(&format!("unknown escape sequence: \\{}", String::from_utf16_lossy(&[c]))),
                });
                c = 0x20;
            } else if c != u16::from(b'"') {
                text.push(c);
            }
            if !self.has_more() {
                return self.error("premature termination of json stream during a string");
            }
            if c == u16::from(b'"') {
                return Ok(String::from_utf16_lossy(&text));
            }
        }
    }

    fn number(&mut self, first: u16) -> String {
        let (mut text, mut c) = (String::new(), first);
        while let Some(d) = u8::try_from(c).ok().filter(|d| d.is_ascii_digit() || b"-.+eE".contains(d)) {
            if !self.has_more() {
                break;
            }
            text.push(d.into());
            c = self.next();
        }
        self.pushed = Some(c);
        text
    }

    fn consume(&mut self, token: Token) -> Result<Option<String>> {
        if self.token != token {
            return self.error(&format!("JSON syntax error - found {:?} expecting {token:?}", self.token));
        }
        let value = self.value.clone();
        self.advance()?;
        Ok(value)
    }
}

struct Parser {
    lexer: Lexer,
    item: Item,
    name: String,
    value: Option<String>,
    depth: usize,
}

impl Parser {
    fn enter(&mut self) -> Result<()> {
        self.depth += 1;
        match self.depth > MAX_DEPTH {
            true => self.lexer.error(&format!("Exceeded maximum JSON nesting depth of {MAX_DEPTH}")),
            false => Ok(()),
        }
    }

    /// Adds a property, and gives its place.
    fn add(&self, object: &mut Object, value: Kind) -> Result<usize> {
        if object.props.iter().any(|p| p.name == self.name) {
            return self.lexer.error(&format!("Duplicated property name: {}", self.name));
        }
        object.props.push(Property::new(self.name.clone(), node(value)));
        Ok(object.props.len() - 1)
    }

    /// A number that is the value of a property keeps its literal, which decimals show. [`written_anew`] is its text for
    /// everything else.
    fn simple(&self, is_in_list: bool) -> Result<Kind> {
        let value = self.value.clone().unwrap_or_default();
        Ok(match self.item {
            Item::Boolean => Kind::Boolean(value == "true"),
            Item::String => Kind::String(value),
            Item::Number => {
                let number = BigDecimal::parse(&value).ok_or_else(|| decimal_error(&value))?;
                Kind::Number(if is_in_list { number.to_string() } else { value })
            }
            _ => Kind::Null,
        })
    }

    fn object(&mut self, object: &mut Object) -> Result<()> {
        self.enter()?;
        while self.item != Item::End {
            crate::budget::look();
            match self.item {
                Item::Object => {
                    let i = self.add(object, Kind::Null)?;
                    self.next(false)?;
                    let mut child = Object::default();
                    self.object(&mut child)?;
                    object.props[i].value.kind = Kind::Object(child);
                }
                Item::Array => {
                    let i = self.add(object, Kind::Null)?;
                    self.next(false)?;
                    let mut child = Array::default();
                    if !self.array(&mut child)? {
                        self.next(true)?;
                    }
                    object.props[i].value.kind = Kind::Array(child);
                }
                Item::Eof => return self.lexer.error("Unexpected End of File"),
                _ => {
                    let value = self.simple(false)?;
                    self.add(object, value)?;
                }
            }
            self.next(false)?;
        }
        self.depth -= 1;
        Ok(())
    }

    /// Reads a list, and says whether it has anything.
    fn array(&mut self, array: &mut Array) -> Result<bool> {
        self.enter()?;
        let mut has_any = false;
        while self.item != Item::End {
            crate::budget::look();
            has_any = true;
            let kind = match self.item {
                Item::Object => {
                    self.next(false)?;
                    let mut child = Object::default();
                    self.object(&mut child)?;
                    Some(Kind::Object(child))
                }
                Item::Array => {
                    self.next(false)?;
                    let mut child = Array::default();
                    self.array(&mut child)?;
                    Some(Kind::Array(child))
                }
                Item::Eof => return self.lexer.error("Unexpected End of File"),
                // JAVA-BUG(boolean-in-a-list): right would be to keep it, so that the file is refused as with the other parsers.
                Item::Boolean => None,
                _ => Some(self.simple(true)?),
            };
            if let Some(kind) = kind {
                array.items.push(node(kind));
                array.unquoted.push(false);
            }
            self.next(false)?;
        }
        self.depth -= 1;
        Ok(has_any)
    }

    fn next(&mut self, keeps_state: bool) -> Result<()> {
        match self.item {
            Item::Object => {
                self.lexer.consume(Token::Open)?;
                self.lexer.states.push((self.name.clone(), false));
                if self.lexer.token == Token::Close {
                    self.item = Item::End;
                    return self.lexer.advance();
                }
                self.property()
            }
            Item::Array => {
                self.lexer.advance()?;
                self.lexer.states.push((format!("{}[]", self.name), true));
                self.property()
            }
            Item::Eof => self.lexer.error("JSON Syntax Error - attempt to read past end of json stream"),
            _ => {
                if self.item == Item::End && !keeps_state && self.lexer.states.pop().is_none() {
                    return Err("null".into());
                }
                match self.lexer.token {
                    Token::Comma => {
                        self.lexer.advance()?;
                        self.property()
                    }
                    Token::Close | Token::CloseArray => {
                        self.item = Item::End;
                        self.lexer.advance()
                    }
                    Token::Eof => {
                        self.item = Item::Eof;
                        Ok(())
                    }
                    _ => self.lexer.error("Unexpected JSON syntax"),
                }
            }
        }
    }

    fn property(&mut self) -> Result<()> {
        if !self.lexer.states.last().ok_or("null")?.1 {
            self.name = self.lexer.consume(Token::String)?.unwrap_or_default();
            self.value = None;
            self.lexer.consume(Token::Colon)?;
        }
        self.item = match self.lexer.token {
            Token::Null => Item::Null,
            Token::String => Item::String,
            Token::Boolean => Item::Boolean,
            Token::Number => Item::Number,
            Token::Open => {
                self.item = Item::Object;
                return Ok(());
            }
            Token::OpenArray => {
                self.item = Item::Array;
                return Ok(());
            }
            Token::CloseArray => {
                self.item = Item::End;
                return Ok(());
            }
            other => return self.lexer.error(&format!("not done yet (b): {other:?}")),
        };
        self.value = self.lexer.value.clone();
        self.lexer.advance()
    }
}

#[cfg(test)]
mod tests {
    use super::parse;

    #[test]
    fn reads_objects_in_its_own_way() {
        for (text, value) in [
            (r#"{"a":[true,1.0,1e3,"x",null,[false]],"b":true} {"#, r#"{"a":[1.0,1E+3,"x",null,[]],"b":true}"#),
            (r#"{"a":1e3,"b":[1e3]}"#, r#"{"a":1e3,"b":[1E+3]}"#),
            (r#"{"a":[1,]}"#, r#"{"a":[1]}"#),
            ("{ }", "{}"),
        ] {
            assert_eq!(parse(text).unwrap().to_string(), value);
        }
    }

    #[test]
    fn errors_name_what_was_read_last() {
        for (text, error) in [
            (r#"{"a":1,"a":2}"#, "Duplicated property name: a at Line 1 (path=[/2])"),
            (r#"{"a":[{"b":1,}]}"#, "JSON syntax error - found Close expecting String at Line 1 (path=[//a[]/a1])"),
            ("{\n\"a\":tru}", "Syntax error in json reading special word true at Line 2 (path=[/tru}])"),
            ("[]", "Unexpected content at start of JSON: OpenArray at Line 1 (path=[null])"),
            (r#"{"a":1 "b":2}"#, "Unexpected JSON syntax at Line 1 (path=[/b])"),
            (r#"{"a":"\q"}"#, "unknown escape sequence: \\q at Line 1 (path=[/a])"),
        ] {
            assert_eq!(parse(text), Err(format!("Error parsing JSON source: {error}")), "{text}");
        }
        assert_eq!(parse(r#"{"a":1.2.3}"#).unwrap_err(), "Character array contains more than one decimal point.");
    }
}
