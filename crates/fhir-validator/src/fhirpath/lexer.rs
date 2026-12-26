//! Splits an expression into tokens. Positions and error text follow Java's `FHIRLexer`.

use super::error::{Error, Location, Result};
use super::node::Operation;
use super::text::{self, is_whitespace};

pub const TIME_UNITS: [&str; 16] = [
    "year", "years", "month", "months", "week", "weeks", "day", "days", "hour", "hours", "minute",
    "minutes", "second", "seconds", "millisecond", "milliseconds",
];

pub struct Lexer {
    source: Vec<u16>,
    cursor: usize,
    token_start: usize,
    /// `None` at the end.
    current: Option<String>,
    location: Location,
    start_location: Location,
    allow_double_quotes: bool,
    /// Comments just before the current token, and where the first of them starts. The mapping
    /// language gives them a meaning.
    pub comments: Vec<String>,
    pub comment_location: Option<Location>,
    /// `///` is a token rather than a comment, as at the start of a map.
    pub metadata: bool,
}

fn is(unit: Option<&u16>, c: char) -> bool {
    unit.is_some_and(|u| u32::from(*u) == c as u32)
}

fn is_digit(unit: &u16) -> bool {
    char::from_u32(u32::from(*unit)).is_some_and(text::is_digit)
}

fn ascii(unit: Option<&u16>) -> char {
    unit.and_then(|u| u8::try_from(*u).ok()).map_or('\0', char::from)
}

impl Lexer {
    pub fn new(source: &str, allow_double_quotes: bool) -> Result<Lexer> {
        Lexer::start(source, allow_double_quotes, false)
    }

    /// Reads a map, which can start with metadata.
    pub fn for_map(source: &str) -> Result<Lexer> {
        Lexer::start(source, true, true)
    }

    fn start(source: &str, allow_double_quotes: bool, metadata: bool) -> Result<Lexer> {
        let source = source.replace('\u{feff}', "").encode_utf16().collect();
        let start = Location { line: 1, column: 1 };
        let mut lexer = Lexer {
            source,
            cursor: 0,
            token_start: 0,
            current: None,
            location: start,
            start_location: start,
            allow_double_quotes,
            comments: Vec::new(),
            comment_location: None,
            metadata,
        };
        lexer.next()?;
        Ok(lexer)
    }

    /// The current token, or nothing at the end.
    pub fn current(&self) -> &str {
        self.current.as_deref().unwrap_or("")
    }

    /// The current token as Java prints it in messages.
    pub fn shown(&self) -> &str {
        self.current.as_deref().unwrap_or("null")
    }

    pub fn at_end(&self) -> bool {
        self.current.is_none()
    }

    pub fn is(&self, token: &str) -> bool {
        self.current.as_deref() == Some(token)
    }

    pub fn location(&self) -> Location {
        self.location
    }

    pub fn start_location(&self) -> Location {
        self.start_location
    }

    pub fn done(&self) -> bool {
        self.token_start >= self.source.len()
    }

    /// Replaces the current token, without moving on.
    pub fn set_current(&mut self, token: String) {
        self.current = Some(token);
    }

    pub fn error(&self, text: &str) -> Error {
        self.error_at(text, self.location)
    }

    pub fn error_at(&self, text: &str, location: Location) -> Error {
        let message = format!("Error @{location}: {text}");
        Error { message, id: None, location: Some(location) }
    }

    pub fn is_constant(&self) -> bool {
        let token = self.current();
        token.starts_with(['\'', '"', '@', '%', '-', '+'])
            || token.starts_with(|c: char| c.is_ascii_digit())
            || matches!(token, "true" | "false" | "{}")
    }

    pub fn is_quoted_name(&self) -> bool {
        self.current().starts_with('`')
    }

    pub fn is_string(&self) -> bool {
        self.current().starts_with(['\'', '"', '`'])
    }

    pub fn is_name(&self) -> bool {
        let token = self.current();
        let word = |c: char| c.is_ascii_alphanumeric() || c == '_';
        token.starts_with('$')
            || token == "*"
            || token.starts_with(|c: char| c.is_ascii_alphabetic()) && token.chars().all(word)
    }

    pub fn is_time_unit(&self) -> bool {
        TIME_UNITS.contains(&self.current())
    }

    pub fn operation(&self) -> Option<Operation> {
        Operation::from_code(self.current())
    }

    pub fn take(&mut self) -> Result<String> {
        let token = self.current.take().unwrap_or_default();
        self.next()?;
        Ok(token)
    }

    pub fn next(&mut self) -> Result<()> {
        crate::budget::look();
        self.skip_space()?;
        self.current = None;
        self.token_start = self.cursor;
        self.start_location = self.location;
        if self.cursor < self.source.len() {
            let token = self.token()?;
            self.current = Some(token);
        }
        self.location.column += (self.cursor - self.token_start) as u32;
        Ok(())
    }

    fn peek(&self) -> Option<&u16> {
        self.source.get(self.cursor)
    }

    fn take_while(&mut self, wanted: impl Fn(char) -> bool) {
        while self.peek().is_some() && wanted(ascii(self.peek())) {
            self.cursor += 1;
        }
    }

    fn token(&mut self) -> Result<String> {
        let c = ascii(self.peek());
        self.cursor += 1;
        match c {
            '!' | '>' | '<' | ':' | '-' | '=' => {
                let next = ascii(self.peek());
                if matches!(next, '=' | '~' | '-') || c == '-' && next == '>' {
                    self.cursor += 1;
                }
            }
            '.' if is(self.peek(), '.') => self.cursor += 1,
            '{' if is(self.peek(), '}') => self.cursor += 1,
            '/' if is(self.peek(), '/') => self.cursor += 2,
            '0'..='9' => self.number(),
            c if c.is_ascii_alphabetic() => {
                self.take_while(|c| c.is_ascii_alphanumeric() || c == '_')
            }
            '%' if is(self.peek(), '`') => {
                self.cursor += 1;
                while self.peek().is_some_and(|u| *u != u16::from(b'`')) {
                    self.cursor += 1;
                }
                self.close_quote()?;
            }
            '%' => self.take_while(|c| c.is_ascii_alphanumeric() || matches!(c, ':' | '-' | '_')),
            '$' => self.take_while(|c| c.is_ascii_lowercase()),
            '\'' | '`' => self.quoted(c)?,
            '"' if self.allow_double_quotes => self.quoted(c)?,
            '@' => self.date(),
            _ => {}
        }
        Ok(String::from_utf16_lossy(&self.source[self.token_start..self.cursor]))
    }

    fn number(&mut self) {
        self.take_while(|c| c.is_ascii_digit());
        if is(self.peek(), '.') && ascii(self.source.get(self.cursor + 1)).is_ascii_digit() {
            self.cursor += 1;
            self.take_while(|c| c.is_ascii_digit());
        }
    }

    fn quoted(&mut self, quote: char) -> Result<()> {
        let mut escaped = false;
        while self.peek().is_some() && (escaped || !is(self.peek(), quote)) {
            escaped = !escaped && is(self.peek(), '\\');
            self.cursor += 1;
        }
        self.close_quote()
    }

    fn close_quote(&mut self) -> Result<()> {
        if self.peek().is_none() {
            return Err(self.error("Unterminated string"));
        }
        self.cursor += 1;
        Ok(())
    }

    /// Takes the characters dates can have, with a point only where the fraction of a second is.
    fn date(&mut self) {
        let start = self.token_start;
        let fraction = start + if is(self.source.get(start + 1), 'T') { 10 } else { 20 };
        while let Some(unit) = self.peek() {
            let c = ascii(Some(unit));
            let point = c == '.'
                && self.cursor == fraction
                && self.source.get(self.cursor + 1).is_some_and(is_digit);
            // JAVA-BUG(digits-of-other-scripts): Java takes those of any script here too.
            if !(matches!(c, '-' | ':' | 'T' | '+' | 'Z') || is_digit(unit) || point) {
                break;
            }
            self.cursor += 1;
        }
    }

    fn text(&self, from: usize) -> String {
        let text = String::from_utf16_lossy(&self.source[from.min(self.cursor)..self.cursor]);
        text.trim_matches(|c| c <= ' ').to_string()
    }

    fn skip_space(&mut self) -> Result<()> {
        self.comments.clear();
        self.comment_location = None;
        let mut after_return = false;
        while let Some(unit) = self.peek() {
            let next = self.source.get(self.cursor + 1);
            if is(Some(unit), '/') && is(next, '/') {
                if self.metadata && is(self.source.get(self.cursor + 2), '/') {
                    break;
                }
                self.comment_location.get_or_insert(self.location);
                let start = self.cursor + 2;
                while self.peek().is_some() && !is(self.peek(), '\r') && !is(self.peek(), '\n') {
                    self.cursor += 1;
                    self.location.column += 1;
                }
                let text = self.text(start);
                self.comments.push(text);
            } else if is(Some(unit), '/') && is(next, '*') {
                after_return = self.block_comment()?;
            } else if char::from_u32(u32::from(*unit)).is_some_and(is_whitespace) {
                after_return = self.pass(after_return);
            } else {
                break;
            }
        }
        Ok(())
    }

    fn block_comment(&mut self) -> Result<bool> {
        self.comment_location.get_or_insert(self.location);
        let start = self.cursor + 2;
        let mut after_return = false;
        while self.cursor + 1 < self.source.len() {
            let closes = is(self.peek(), '*') && is(self.source.get(self.cursor + 1), '/');
            if self.cursor >= start && closes {
                let text = self.text(start);
                self.comments.push(text);
                self.cursor += 2;
                self.location.column += 2;
                return Ok(after_return);
            }
            after_return = self.pass(after_return);
        }
        Err(self.error("Unfinished comment"))
    }

    /// Moves past a character, counting lines. Gives whether it was a carriage return.
    fn pass(&mut self, after_return: bool) -> bool {
        let c = ascii(self.peek());
        self.cursor += 1;
        if c == '\r' || c == '\n' && !after_return {
            self.location = Location { line: self.location.line + 1, column: 1 };
        } else if c != '\n' {
            self.location.column += 1;
        }
        c == '\r'
    }

    /// The text a quoted token stands for. An unknown escape gives an error without a place.
    pub fn unquote(&self, token: &str) -> Result<String> {
        let text: Vec<u16> = token.encode_utf16().collect();
        // A lone double quote is taken for an empty string.
        let mut units = text.get(1..text.len() - 1).unwrap_or(&[]).iter();
        let mut out: Vec<u16> = Vec::with_capacity(text.len());
        while let Some(unit) = units.next() {
            if !is(Some(unit), '\\') {
                out.push(*unit);
                continue;
            }
            let Some(unit) = units.next() else { break };
            out.push(match ascii(Some(unit)) {
                't' => 9,
                'r' => 13,
                'n' => 10,
                'f' => 12,
                '\'' | '"' | '`' | '\\' | '/' => *unit,
                'u' => {
                    let hex = String::from_utf16_lossy(&units.as_slice()[..units.len().min(4)]);
                    if hex.len() != 4 || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
                        let text = format!("Invalid FHIRPath unicode escape \\u{hex}");
                        return Err(self.error(&text));
                    }
                    units.nth(3);
                    u16::from_str_radix(&hex, 16).unwrap_or(0)
                }
                _ => {
                    let c = String::from_utf16_lossy(&[*unit]);
                    let message = format!("Unknown FHIRPath character escape \\{c}");
                    return Err(Error { message, id: None, location: Some(self.location) });
                }
            });
        }
        Ok(crate::units::text(out))
    }

    /// Takes a string constant that can also be in triple quotes, over several lines and without
    /// escapes.
    pub fn take_markdown(&mut self, wanted: &str) -> Result<String> {
        if !self.is("\"\"") || !is(self.peek(), '"') {
            return self.take_string(wanted);
        }
        self.cursor += 1;
        self.location.column += 1;
        let start = self.cursor;
        let mut after_return = false;
        let quotes = [u16::from(b'"'); 3];
        while self.cursor + 2 < self.source.len() && self.source[self.cursor..self.cursor + 3] != quotes {
            after_return = self.pass(after_return);
        }
        if self.cursor + 2 >= self.source.len() {
            return Err(self.error("Unterminated triple-quoted string"));
        }
        let text = String::from_utf16_lossy(&self.source[start..self.cursor]);
        self.cursor += 3;
        self.location.column += 3;
        self.next()?;
        Ok(text)
    }

    /// Takes a string constant.
    pub fn take_string(&mut self, wanted: &str) -> Result<String> {
        if !self.is_string() {
            let text = format!("Found {} expecting \"[{wanted}]\"", self.shown());
            return Err(self.error(&text));
        }
        let token = self.take()?;
        self.unquote(&token)
    }
}
