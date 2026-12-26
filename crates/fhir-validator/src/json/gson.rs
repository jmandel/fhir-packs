//! JSON as Google's library reads it when it is lenient, which most of Java's typed parsers use. It takes much that is
//! not JSON: comments, other quotes or none, `;` for a comma, and `[1,,2]`, where nothing stands for `null`.

use super::{Array, Kind, Loc, Node, Object, Property};

// Java's text: TroubleshootingGuide of Gson, with a parameter.
const GUIDE: &str = "\nSee https://github.com/google/gson/blob/main/Troubleshooting.md#malformed-json";
const NOT_LENIENT: &str = "Use JsonReader.setStrictness(Strictness.LENIENT) to accept malformed JSON";
/// Its reader looks at this many characters at once, and takes a number that is longer for a text.
const BUFFER: usize = 1024;
const MAX_DEPTH: usize = 255;

/// Reads a text. Nothing at all is `null`.
pub fn parse(source: &str) -> Result<Node, String> {
    let mut r = Reader::new(source, false);
    r.skip_prefix()?;
    if r.next(false)?.is_none() {
        return Ok(node(Kind::Null));
    }
    r.at -= 1;
    let value = r.value()?;
    // What follows is read strictly, and is not looked at after `null`.
    if value.kind != Kind::Null {
        r.end()?;
    }
    Ok(value)
}

/// Reads a text as the library does when it is strict: only JSON itself, with an object at the top that gives no name
/// twice. In the objects within it the later value counts. The errors say what the lenient reader would.
pub fn parse_strict_object(source: &str) -> Result<Node, String> {
    let mut r = Reader::new(source, true);
    if r.expect()? != b'{' {
        // Java's text: JsonReader of Gson, in two parts.
        return r.malformed("Expected BEGIN_OBJECT");
    }
    let object = r.object()?;
    r.end()?;
    Ok(node(object))
}

fn node(kind: Kind) -> Node {
    Node::new(kind, Loc::default())
}

enum Step {
    Name(String),
    Index(usize),
}

struct Reader { source: Vec<u16>, at: usize, line: usize, line_start: usize, path: Vec<Step>, is_strict: bool }

type Result<T, E = String> = std::result::Result<T, E>;

fn is_literal(c: u16) -> bool {
    !char::from_u32(c.into()).is_some_and(|c| "/\\;#={}[]:, \t\u{c}\r\n".contains(c))
}

impl Reader {
    fn new(source: &str, is_strict: bool) -> Reader {
        let source = source.strip_prefix('\u{feff}').unwrap_or(source);
        Reader { source: source.encode_utf16().collect(), at: 0, line: 1, line_start: 0, path: Vec::new(), is_strict }
    }

    /// Refuses what only the lenient reader takes.
    fn lenient_only(&self) -> Result<()> {
        if self.is_strict { self.malformed(NOT_LENIENT) } else { Ok(()) }
    }

    fn place(&self) -> String {
        let mut path = String::from("$");
        for step in &self.path {
            match step {
                Step::Name(name) => path += &format!(".{name}"),
                Step::Index(i) => path += &format!("[{i}]"),
            }
        }
        format!(" at line {} column {} path {path}", self.line, self.at + 1 - self.line_start)
    }

    fn malformed<T>(&self, message: &str) -> Result<T> {
        Err(format!("com.google.gson.stream.MalformedJsonException: {message}{}{GUIDE}", self.place()))
    }

    fn peek(&self) -> Option<u16> {
        self.source.get(self.at).copied()
    }

    fn new_line(&mut self) {
        self.line += 1;
        self.line_start = self.at;
    }

    /// The next character that is not white space or in a comment. Comments are not allowed when it is strict.
    fn next(&mut self, is_strict: bool) -> Result<Option<u8>> {
        let is_strict = is_strict || self.is_strict;
        while let Some(c) = self.peek() {
            self.at += 1;
            match u8::try_from(c).unwrap_or(b'x') {
                b'\n' => self.new_line(),
                b' ' | b'\r' | b'\t' => {}
                b'/' if self.at < self.source.len() => {
                    if is_strict {
                        return self.malformed(NOT_LENIENT);
                    }
                    match self.peek().and_then(|c| u8::try_from(c).ok()) {
                        Some(b'*') => {
                            self.at += 1;
                            self.skip_comment()?;
                        }
                        Some(b'/') => self.skip_line(),
                        _ => return Ok(Some(b'/')),
                    }
                }
                b'#' if is_strict => return self.malformed(NOT_LENIENT),
                b'#' => self.skip_line(),
                c => return Ok(Some(c)),
            }
        }
        Ok(None)
    }

    /// The same where something has to follow.
    fn expect(&mut self) -> Result<u8> {
        self.next(false)?.ok_or_else(|| format!("java.io.EOFException: End of input{}", self.place()))
    }

    fn skip_comment(&mut self) -> Result<()> {
        while self.at + 2 <= self.source.len() {
            if self.source[self.at..].starts_with(&[u16::from(b'*'), u16::from(b'/')]) {
                self.at += 2;
                return Ok(());
            }
            self.at += 1;
            if self.source[self.at - 1] == u16::from(b'\n') {
                self.new_line();
            }
        }
        self.malformed("Unterminated comment")
    }

    fn skip_line(&mut self) {
        while let Some(c) = self.peek() {
            self.at += 1;
            if c == u16::from(b'\n') {
                return self.new_line();
            }
            if c == u16::from(b'\r') {
                return;
            }
        }
    }

    /// Some servers write `)]}'` before their JSON, so that it is no script.
    fn skip_prefix(&mut self) -> Result<()> {
        if self.next(false)?.is_some() {
            self.at -= 1;
        }
        let prefix: Vec<u16> = ")]}'\n".encode_utf16().collect();
        if self.source[self.at..].starts_with(&prefix) {
            self.at += prefix.len();
        }
        Ok(())
    }

    fn end(&mut self) -> Result<()> {
        match self.next(true)? {
            None => Ok(()),
            Some(_) => self.malformed(NOT_LENIENT),
        }
    }

    fn value(&mut self) -> Result<Node> {
        crate::budget::look();
        let c = self.expect()?;
        Ok(node(match c {
            b'[' => self.array()?,
            b'{' => self.object()?,
            b'"' | b'\'' => Kind::String(self.quoted(c)?),
            b']' | b';' | b',' => return self.malformed("Unexpected value"),
            _ => {
                self.at -= 1;
                self.literal()?
            }
        }))
    }

    fn check_depth(&self) -> Result<()> {
        match self.path.len() >= MAX_DEPTH {
            true => self.malformed(&format!("Nesting limit {MAX_DEPTH} reached")).map_err(|e| e.replace(GUIDE, "")),
            false => Ok(()),
        }
    }

    fn array(&mut self) -> Result<Kind> {
        self.check_depth()?;
        self.path.push(Step::Index(0));
        let mut array = Array::default();
        loop {
            match self.expect()? {
                b']' if array.items.is_empty() => break,
                b']' | b',' | b';' => {
                    self.lenient_only()?;
                    // Nothing before a comma or the end stands for `null`.
                    self.at -= 1;
                    array.items.push(node(Kind::Null));
                }
                _ => {
                    self.at -= 1;
                    array.items.push(self.value()?);
                }
            }
            *self.path.last_mut().expect("entered") = Step::Index(array.items.len());
            match self.expect()? {
                b']' => break,
                b',' => {}
                b';' => self.lenient_only()?,
                _ => return self.malformed("Unterminated array"),
            }
        }
        self.path.pop();
        array.unquoted = vec![false; array.items.len()];
        Ok(Kind::Array(array))
    }

    fn object(&mut self) -> Result<Kind> {
        self.check_depth()?;
        let mut object = Object::default();
        self.path.push(Step::Name(String::new()));
        let mut is_first = true;
        loop {
            let name = match self.expect()? {
                b'}' if is_first => break,
                c @ (b'"' | b'\'') => self.quoted(c)?,
                b'}' => return self.malformed("Expected name"),
                _ => {
                    self.lenient_only()?;
                    self.at -= 1;
                    match self.peek().is_some_and(is_literal) {
                        true => self.unquoted(),
                        false => return self.malformed("Expected name"),
                    }
                }
            };
            is_first = false;
            *self.path.last_mut().expect("entered") = Step::Name(name.clone());
            match self.expect()? {
                b':' => {}
                b'=' if !self.is_strict => self.at += usize::from(self.peek() == Some(u16::from(b'>'))),
                _ => return self.malformed("Expected ':'"),
            }
            let value = self.value()?;
            // Of a name that is there twice, the later value takes the place of the first.
            match object.props.iter_mut().find(|p| p.name == name) {
                Some(_) if self.is_strict && self.path.len() == 1 => return self.malformed("duplicate key"),
                Some(p) => p.value = value,
                None => object.props.push(Property::new(name, value)),
            }
            match self.expect()? {
                b'}' => break,
                b',' => {}
                b';' => self.lenient_only()?,
                _ => return self.malformed("Unterminated object"),
            }
        }
        self.path.pop();
        Ok(Kind::Object(object))
    }

    fn quoted(&mut self, quote: u8) -> Result<String> {
        if quote == b'\'' {
            self.lenient_only()?;
        }
        let mut text = Vec::new();
        while let Some(c) = self.peek() {
            self.at += 1;
            match c {
                c if c == u16::from(quote) => return Ok(String::from_utf16_lossy(&text)),
                0x5C => text.push(self.escaped()?),
                c => {
                    if c < 0x20 {
                        self.lenient_only()?;
                    }
                    if c == 0x0A {
                        self.new_line();
                    }
                    text.push(c);
                }
            }
        }
        self.malformed("Unterminated string")
    }

    fn escaped(&mut self) -> Result<u16> {
        let Some(c) = self.peek() else { return self.malformed("Unterminated escape sequence") };
        self.at += 1;
        Ok(match u8::try_from(c).unwrap_or(0) {
            b'u' => {
                let Some(digits) = self.source.get(self.at..self.at + 4) else {
                    return self.malformed("Unterminated escape sequence");
                };
                let digits = String::from_utf16_lossy(digits);
                if !digits.bytes().all(|b| b.is_ascii_hexdigit()) {
                    return self.malformed(&format!("Malformed Unicode escape \\u{digits}"));
                }
                self.at += 4;
                u16::from_str_radix(&digits, 16).unwrap_or_default()
            }
            b't' => 0x09,
            b'b' => 0x08,
            b'n' => 0x0A,
            b'r' => 0x0D,
            b'f' => 0x0C,
            b'\n' | b'\'' if self.is_strict => return self.malformed("Invalid escape sequence"),
            b'\n' => {
                self.new_line();
                c
            }
            b'\'' | b'"' | b'\\' | b'/' => c,
            _ => return self.malformed("Invalid escape sequence"),
        })
    }

    fn unquoted(&mut self) -> String {
        let rest = &self.source[self.at..];
        let length = rest.iter().position(|c| !is_literal(*c)).unwrap_or(rest.len());
        self.at += length;
        String::from_utf16_lossy(&rest[..length])
    }

    fn literal(&mut self) -> Result<Kind> {
        if !self.peek().is_some_and(is_literal) {
            return self.malformed("Expected value");
        }
        let text = self.unquoted();
        if self.is_strict {
            let is_finite = || text.parse::<f64>().is_ok_and(f64::is_finite);
            return match text.as_str() {
                "true" | "false" => Ok(Kind::Boolean(text == "true")),
                "null" => Ok(Kind::Null),
                _ if text.len() < BUFFER && is_number(&text) && is_finite() => Ok(Kind::Number(text)),
                _ => self.malformed(NOT_LENIENT),
            };
        }
        Ok(match () {
            _ if text.eq_ignore_ascii_case("true") => Kind::Boolean(true),
            _ if text.eq_ignore_ascii_case("false") => Kind::Boolean(false),
            _ if text.eq_ignore_ascii_case("null") => Kind::Null,
            _ if text.len() < BUFFER && is_number(&text) => Kind::Number(text),
            _ => Kind::String(text),
        })
    }
}

/// Whether a text is a number as it can stand in JSON.
pub fn is_number(text: &str) -> bool {
    let digits = |t: &str| t.bytes().take_while(u8::is_ascii_digit).count();
    let mut rest = text.strip_prefix('-').unwrap_or(text);
    let whole = digits(rest);
    if whole == 0 || whole > 1 && rest.starts_with('0') {
        return false;
    }
    rest = &rest[whole..];
    if let Some(fraction) = rest.strip_prefix('.') {
        let n = digits(fraction);
        if n == 0 {
            return false;
        }
        rest = &fraction[n..];
    }
    if let Some(exponent) = rest.strip_prefix(['e', 'E']) {
        let exponent = exponent.strip_prefix(['-', '+']).unwrap_or(exponent);
        let n = digits(exponent);
        return n > 0 && n == exponent.len();
    }
    rest.is_empty()
}

#[cfg(test)]
mod tests {
    use super::{parse, parse_strict_object};

    #[test]
    fn strictly_only_json_is_read() {
        let is_read = |text: &str| parse_strict_object(text).is_ok();
        for text in ["{}", " {\"a\" : [1, -2.5e3, true, null, {}, []] }\n", "{\"a\":{\"b\":1,\"b\":2}}", "\u{feff}{}"] {
            assert!(is_read(text), "{text}");
        }
        for text in [
            "",
            "[]",
            "1",
            "{",
            "{} x",
            "{\"a\":1,}",
            "{'a':1}",
            "{a:1}",
            "{\"a\"=1}",
            "{\"a\":1;\"b\":2}",
            "{\"a\":[1,]}",
            "{\"a\":[,1]}",
            "{\"a\":01}",
            "{\"a\":-}",
            "{\"a\":1e999}",
            "{\"a\":NaN}",
            "{\"a\":True}",
            "{\"a\":x}",
            "{\"a\":1,\"a\":2}",
            "{\"a\":\"\t\"}",
            "{\"a\":\"\\'\"}",
            "{/* */}",
            "{} // x",
        ] {
            assert!(!is_read(text), "{text}");
        }
    }

    /// What the text is taken for, or the first line of the error without the names of classes.
    fn read(text: &str) -> String {
        match parse(text) {
            Ok(node) => node.to_string(),
            Err(e) => e.lines().next().unwrap_or_default().rsplit("Exception: ").next().unwrap_or_default().to_string(),
        }
    }

    #[test]
    fn much_that_is_not_json_is_read() {
        for (text, value) in [
            ("", "null"),
            ("// x\n{'a'=>b; /* y */ c:[1,,TRUE,]}", r#"{"a":"b","c":[1,null,true,null]}"#),
            (r#"{"a":1,"b":02,"a":3}"#, r#"{"a":3,"b":"02"}"#),
            (")]}'\n[NaN, -0, 1.50, .5, 1e3]", r#"["NaN",-0,1.50,".5",1e3]"#),
            ("null x", "null"),
        ] {
            assert_eq!(read(text), value, "{text}");
        }
        let long = "1".repeat(1024);
        assert_eq!([read(&long), read(&long[1..])], [format!("\"{long}\""), long[1..].to_string()]);
    }

    #[test]
    fn errors_name_the_place() {
        let strict = "Use JsonReader.setStrictness(Strictness.LENIENT) to accept malformed JSON";
        for (text, error) in [
            ("{", "End of input at line 1 column 2 path $."),
            (r#"{"a":[1"#, "End of input at line 1 column 8 path $.a[1]"),
            (r#"{"a":1,}"#, "Expected name at line 1 column 9 path $.a"),
            (r#"{"a":,}"#, "Unexpected value at line 1 column 7 path $.a"),
            (r#"{"a":1 "b":2}"#, "Unterminated object at line 1 column 9 path $.a"),
            ("{\n\"a\" 1}", "Expected ':' at line 2 column 6 path $.a"),
            (r#"{"a":"\q"}"#, "Invalid escape sequence at line 1 column 9 path $.a"),
            ("/* x", "Unterminated comment at line 1 column 4 path $"),
            ("{} x", &format!("{strict} at line 1 column 5 path $")),
        ] {
            assert_eq!(read(text), error, "{text}");
        }
        assert!(read(&"[".repeat(256)).starts_with("Nesting limit 255 reached at line 1 column 257"));
    }
}
