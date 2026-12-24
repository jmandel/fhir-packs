//! Parses a pattern the way `java.util.regex.Pattern` does, including which syntax errors it
//! reports and where.

use super::Error;
use crate::characters::{self, Table, to_lower, to_upper};
use std::collections::HashMap;

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Kind {
    Greedy,
    Lazy,
    Possessive,
}

#[derive(Debug, Clone)]
pub enum Class {
    Char(char),
    /// A character ignoring ASCII case.
    CharNoCase(char),
    /// One in small letters, ignoring the case of any letter.
    CharAnyCase(char),
    Range(char, char, Case),
    Named(fn(char) -> bool),
    Table(&'static Table),
    Not(Box<Class>),
    Or(Vec<Class>),
    And(Box<Class>, Box<Class>),
}

/// Which letters are the same in both cases.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Case { Differs, IgnoredInAscii, Ignored }

/// A letter as Java compares them when it ignores the case of any.
pub fn fold(c: char) -> char {
    if c.is_ascii() { c.to_ascii_lowercase() } else { to_lower(to_upper(c)) }
}

impl Class {
    pub fn has(&self, c: char) -> bool {
        match self {
            Class::Char(x) => *x == c,
            Class::CharNoCase(x) => x.eq_ignore_ascii_case(&c),
            Class::CharAnyCase(x) => *x == c || *x == fold(c),
            Class::Range(a, b, case) => {
                let has = |c| (*a..=*b).contains(&c);
                has(c)
                    || match case {
                        Case::Differs => false,
                        Case::IgnoredInAscii => has(c.to_ascii_uppercase()) || has(c.to_ascii_lowercase()),
                        Case::Ignored => has(to_upper(c)) || has(fold(c)),
                    }
            }
            Class::Table(t) => t.has(c),
            Class::Named(f) => f(c),
            Class::Not(x) => !x.has(c),
            Class::Or(all) => all.iter().any(|x| x.has(c)),
            Class::And(a, b) => a.has(c) && b.has(c),
        }
    }
}

#[derive(Debug, Clone)]
pub enum Node {
    Empty,
    Set(Class),
    Seq(Vec<Node>),
    Alt(Vec<Node>),
    Repeat { node: Box<Node>, min: u32, max: u32, kind: Kind },
    Capture(Box<Node>, usize),
    /// A group without a number.
    Group(Box<Node>),
    /// What stands behind is between so many characters long. Java counts them with 32 bits, which can go wrong.
    Look { node: Box<Node>, behind: Option<(i32, i32)>, negate: bool },
    Atomic(Box<Node>),
    Reference { group: usize, case: Case },
    /// Where the last match ended.
    LastMatch,
    /// `unix` is for lines that only `\n` ends.
    Start { multiline: bool, unix: bool },
    End { multiline: bool, unix: bool },
    /// `\z`
    InputEnd,
    WordBoundary { negate: bool, unicode: bool },
}

pub struct Parsed {
    pub node: Node,
    pub groups: usize,
    pub names: HashMap<String, usize>,
}

pub const UNLIMITED: u32 = u32::MAX;

#[derive(Clone, Copy, Default)]
struct Flags {
    no_case: bool,
    multiline: bool,
    dot_all: bool,
    comments: bool,
    /// `d`: only `\n` ends a line.
    unix_lines: bool,
    /// `u`: the case of letters outside of ASCII is ignored too.
    unicode_case: bool,
    /// `U`: the named classes are those of Unicode.
    unicode_classes: bool,
}

impl Flags {
    fn case(self) -> Case {
        match (self.no_case, self.unicode_case) {
            (false, _) => Case::Differs,
            (true, false) => Case::IgnoredInAscii,
            (true, true) => Case::Ignored,
        }
    }

    fn is_dot(self, c: char) -> bool {
        if self.unix_lines { c != '\n' } else { is_dot(c) }
    }
}

struct Parser<'a> {
    source: &'a str,
    /// The pattern with two zeros after it, as in Java, so that looking ahead is always possible.
    chars: Vec<char>,
    length: usize,
    cursor: usize,
    flags: Flags,
    groups: usize,
    names: HashMap<String, usize>,
}

type Result<T> = std::result::Result<T, Error>;

pub fn parse(source: &str) -> Result<Parsed> {
    let mut chars = unquote(source);
    let length = chars.len();
    chars.extend(['\0', '\0']);
    let flags = Flags::default();
    let names = HashMap::new();
    let mut p = Parser { source, chars, length, cursor: 0, flags, groups: 1, names };
    let node = p.alternatives()?;
    if p.cursor != p.length {
        let text = if p.peek() == ')' { "Unmatched closing ')'" } else { "Unexpected internal error" };
        return Err(p.error(text));
    }
    Ok(Parsed { node, groups: p.groups, names: p.names })
}

/// Rewrites `\Q...\E` as escaped characters.
fn unquote(source: &str) -> Vec<char> {
    let mut out = Vec::new();
    let mut chars = source.chars().peekable();
    let mut quoted = false;
    while let Some(c) = chars.next() {
        if c == '\\' && chars.peek() == Some(if quoted { &'E' } else { &'Q' }) {
            chars.next();
            quoted = !quoted;
        } else if quoted {
            if c.is_ascii() && !c.is_ascii_alphanumeric() {
                out.push('\\');
            }
            out.push(c);
        } else {
            out.push(c);
            if c == '\\' {
                out.extend(chars.next());
            }
        }
    }
    out
}

fn is_space(c: char) -> bool {
    matches!(c, ' ' | '\t' | '\n' | '\u{b}' | '\u{c}' | '\r')
}

fn is_word(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_'
}

fn is_digit(c: char) -> bool {
    c.is_ascii_digit()
}

fn is_horizontal(c: char) -> bool {
    matches!(c, ' ' | '\t' | '\u{a0}' | '\u{1680}' | '\u{180e}' | '\u{202f}' | '\u{205f}' | '\u{3000}')
        || ('\u{2000}'..='\u{200a}').contains(&c)
}

fn is_vertical(c: char) -> bool {
    matches!(c, '\n'..='\r' | '\u{85}' | '\u{2028}' | '\u{2029}')
}

fn is_dot(c: char) -> bool {
    !matches!(c, '\n' | '\r' | '\u{85}' | '\u{2028}' | '\u{2029}')
}

fn alphabetic(c: char) -> bool {
    characters::property("alphabetic").has(c)
}

fn in_category(c: char, name: &str) -> bool {
    characters::category(name).is_some_and(|t| t.has(c))
}

fn is_white_space(c: char) -> bool {
    matches!(c, '\t'..='\r' | '\u{85}') || in_category(c, "Z")
}

pub fn is_unicode_word(c: char) -> bool {
    if c.is_ascii() { is_word(c) } else { alphabetic(c) || characters::joins_word(c) || is_joiner(c) }
}

fn is_joiner(c: char) -> bool {
    matches!(c, '\u{200c}' | '\u{200d}')
}

fn is_hex_digit(c: char) -> bool {
    c.is_ascii_hexdigit() || in_category(c, "Nd") || matches!(c, '\u{ff21}'..='\u{ff26}' | '\u{ff41}'..='\u{ff46}')
}

fn is_graphic(c: char) -> bool {
    !in_category(c, "Z") && !["Cc", "Cs", "Cn"].iter().any(|n| in_category(c, n))
}

fn is_blank(c: char) -> bool {
    c == '\t' || in_category(c, "Zs")
}

fn is_ignorable(c: char) -> bool {
    matches!(c, '\0'..='\u{8}' | '\u{e}'..='\u{1b}' | '\u{7f}'..='\u{9f}') || in_category(c, "Cf")
}

/// The names that `Is` may stand before, in letters of any case.
fn unicode_property(name: &str) -> Option<Class> {
    Some(match name.to_uppercase().as_str() {
        "ALPHABETIC" => Class::Named(alphabetic),
        "ASSIGNED" => Class::Not(Box::new(Class::Table(characters::category("Cn")?))),
        "CONTROL" => Class::Table(characters::category("Cc")?),
        "HEXDIGIT" | "HEX_DIGIT" => Class::Named(is_hex_digit),
        "IDEOGRAPHIC" => Class::Table(characters::property("ideographic")),
        "JOINCONTROL" | "JOIN_CONTROL" => Class::Named(is_joiner),
        "LETTER" => Class::Table(characters::category("L")?),
        "LOWERCASE" => Class::Table(characters::property("lowercase")),
        "NONCHARACTERCODEPOINT" | "NONCHARACTER_CODE_POINT" => {
            Class::Named(|c| u32::from(c) & 0xfffe == 0xfffe || ('\u{fdd0}'..='\u{fdef}').contains(&c))
        }
        "TITLECASE" => Class::Table(characters::category("Lt")?),
        "PUNCTUATION" => Class::Table(characters::category("P")?),
        "UPPERCASE" => Class::Table(characters::property("uppercase")),
        "WHITESPACE" | "WHITE_SPACE" => Class::Named(is_white_space),
        "WORD" => Class::Named(is_unicode_word),
        _ => return posix(name),
    })
}

/// What the POSIX names mean with the flag `U`, in letters of any case.
fn posix(name: &str) -> Option<Class> {
    Some(match name.to_uppercase().as_str() {
        "ALPHA" => Class::Named(alphabetic),
        "LOWER" => Class::Table(characters::property("lowercase")),
        "UPPER" => Class::Table(characters::property("uppercase")),
        "SPACE" => Class::Named(is_white_space),
        "PUNCT" => Class::Table(characters::category("P")?),
        "XDIGIT" => Class::Named(is_hex_digit),
        "ALNUM" => Class::Named(|c| alphabetic(c) || in_category(c, "Nd")),
        "CNTRL" => Class::Table(characters::category("Cc")?),
        "DIGIT" => Class::Table(characters::category("Nd")?),
        "BLANK" => Class::Named(is_blank),
        "GRAPH" => Class::Named(is_graphic),
        "PRINT" => Class::Named(|c| (is_graphic(c) || is_blank(c)) && !in_category(c, "Cc")),
        _ => return None,
    })
}

/// The categories, the POSIX names, which cover ASCII only, and the methods of Java's `Character`.
fn property(name: &str) -> Option<Class> {
    if let Some(table) = characters::category(name) {
        return Some(Class::Table(table));
    }
    let table = |name| Some(Class::Table(characters::property(name)));
    Some(Class::Named(match name {
        "all" => |_| true,
        "L1" => |c| c <= '\u{ff}',
        "Lower" => |c| c.is_ascii_lowercase(),
        "Upper" => |c| c.is_ascii_uppercase(),
        "ASCII" => |c| c.is_ascii(),
        "Alpha" => |c| c.is_ascii_alphabetic(),
        "Digit" => is_digit,
        "Alnum" => |c| c.is_ascii_alphanumeric(),
        "Punct" => |c| c.is_ascii_punctuation(),
        "Graph" => |c| c.is_ascii_graphic(),
        "Print" => |c| c.is_ascii_graphic() || c == ' ',
        "Blank" => |c| matches!(c, ' ' | '\t'),
        "Cntrl" => |c| c.is_ascii_control(),
        "XDigit" => |c| c.is_ascii_hexdigit(),
        "Space" => is_space,
        "javaLowerCase" => return table("lowercase"),
        "javaUpperCase" => return table("uppercase"),
        "javaAlphabetic" => alphabetic,
        "javaIdeographic" => return table("ideographic"),
        "javaMirrored" => return table("mirrored"),
        "javaTitleCase" => return property("Lt"),
        "javaDigit" => return property("Nd"),
        "javaDefined" => |c| !in_category(c, "Cn"),
        "javaLetter" => return property("L"),
        "javaLetterOrDigit" => characters::is_letter_or_digit,
        "javaJavaIdentifierStart" => |c| ["L", "Nl", "Sc", "Pc"].iter().any(|n| in_category(c, n)),
        "javaJavaIdentifierPart" => |c| ["LD", "Nl", "Sc", "Pc", "Mc", "Mn"].iter().any(|n| in_category(c, n)) || is_ignorable(c),
        "javaUnicodeIdentifierStart" => return table("identifier-start"),
        "javaUnicodeIdentifierPart" => return table("identifier-part"),
        "javaIdentifierIgnorable" => is_ignorable,
        "javaSpaceChar" => return property("Z"),
        "javaWhitespace" => |c| {
            matches!(c, '\t'..='\r' | '\u{1c}'..='\u{1f}')
                || in_category(c, "Z") && !matches!(c, '\u{a0}' | '\u{2007}' | '\u{202f}')
        },
        "javaISOControl" => return property("Cc"),
        _ => return None,
    }))
}

impl Parser<'_> {
    fn error(&self, text: &str) -> Error {
        let mut out = text.to_string();
        let index = self.cursor as i64 - 1;
        if index >= 0 {
            out += &format!(" near index {index}");
        }
        out += &format!("\n{}", self.source);
        if (0..self.source.encode_utf16().count() as i64).contains(&index) {
            let before = self.source.chars().take(index as usize);
            let pad: String = before.map(|c| if c == '\t' { '\t' } else { ' ' }).collect();
            out += &format!("\n{pad}^");
        }
        Error::Syntax(out)
    }

    fn at_end(&self) -> bool {
        self.cursor >= self.length
    }

    fn at(&self, index: usize) -> char {
        self.chars.get(index).copied().unwrap_or('\0')
    }

    fn skip_comments(&mut self) {
        while self.flags.comments && !self.at_end() {
            if is_space(self.at(self.cursor)) {
                self.cursor += 1;
            } else if self.at(self.cursor) == '#' {
                while !self.at_end() && self.flags.is_dot(self.at(self.cursor)) {
                    self.cursor += 1;
                }
            } else {
                break;
            }
        }
    }

    fn peek(&mut self) -> char {
        self.skip_comments();
        self.at(self.cursor)
    }

    fn next(&mut self) -> char {
        self.cursor += 1;
        self.peek()
    }

    /// Reads the current character and moves past it.
    fn read(&mut self) -> char {
        let c = self.peek();
        self.cursor += 1;
        c
    }

    /// Reads the character after the current one and moves past both.
    fn skip(&mut self) -> char {
        let c = self.at(self.cursor + 1);
        self.cursor += 2;
        c
    }

    fn alternatives(&mut self) -> Result<Node> {
        let mut all = vec![self.sequence()?];
        while self.peek() == '|' && !self.at_end() {
            self.next();
            all.push(self.sequence()?);
        }
        Ok(if all.len() == 1 { all.remove(0) } else { Node::Alt(all) })
    }

    fn sequence(&mut self) -> Result<Node> {
        let mut all = Vec::new();
        loop {
            let c = self.peek();
            if self.at_end() {
                break;
            }
            let node = match c {
                '(' => {
                    all.extend(self.group()?);
                    continue;
                }
                '[' => Node::Set(self.class(true)?),
                '\\' => self.escaped()?,
                '^' => {
                    self.next();
                    Node::Start { multiline: self.flags.multiline, unix: self.flags.unix_lines }
                }
                '$' => {
                    self.next();
                    Node::End { multiline: self.flags.multiline, unix: self.flags.unix_lines }
                }
                '.' => {
                    self.next();
                    Node::Set(Class::Named(match self.flags {
                        Flags { dot_all: true, .. } => |_| true,
                        Flags { unix_lines: true, .. } => |c| c != '\n',
                        _ => is_dot,
                    }))
                }
                '|' | ')' => break,
                '?' | '*' | '+' => {
                    self.next();
                    return Err(self.error(&format!("Dangling meta character '{c}'")));
                }
                '{' => Node::Empty,
                c => {
                    self.next();
                    self.single(c)
                }
            };
            all.push(self.closure(node)?);
        }
        Ok(match all.len() {
            0 => Node::Empty,
            1 => all.remove(0),
            _ => Node::Seq(all),
        })
    }

    fn single(&self, c: char) -> Node {
        Node::Set(self.character(c))
    }

    fn character(&self, c: char) -> Class {
        match self.flags.case() {
            Case::IgnoredInAscii if c.is_ascii_alphabetic() => Class::CharNoCase(c),
            Case::Ignored if to_upper(c) != fold(c) => Class::CharAnyCase(fold(c)),
            _ => Class::Char(c),
        }
    }

    fn group(&mut self) -> Result<Option<Node>> {
        let saved = self.flags;
        let mut c = self.next();
        let node = if c != '?' {
            self.capture()?
        } else {
            c = self.skip();
            match c {
                ':' => Node::Group(Box::new(self.alternatives()?)),
                '=' | '!' => {
                    let node = Box::new(self.alternatives()?);
                    Node::Look { node, behind: None, negate: c == '!' }
                }
                '>' => Node::Atomic(Box::new(self.alternatives()?)),
                '<' => {
                    c = self.read();
                    if c == '=' || c == '!' {
                        let node = Box::new(self.alternatives()?);
                        let width = Width::of(&node);
                        if !width.is_known {
                            return Err(self.error("Look-behind group does not have an obvious maximum length"));
                        }
                        Node::Look { node, behind: Some((width.min, width.max)), negate: c == '!' }
                    } else {
                        let name = self.group_name(c)?;
                        if self.names.contains_key(&name) {
                            let text = format!("Named capturing group <{name}> is already defined");
                            return Err(self.error(&text));
                        }
                        self.names.insert(name, self.groups);
                        self.capture()?
                    }
                }
                '$' | '@' => return Err(self.error("Unknown group type")),
                _ => {
                    self.cursor -= 1;
                    self.inline_flags()?;
                    match self.read() {
                        ')' => return Ok(None),
                        ':' => Node::Group(Box::new(self.alternatives()?)),
                        _ => return Err(self.error("Unknown inline modifier")),
                    }
                }
            }
        };
        let close = self.peek();
        self.cursor += 1;
        if close != ')' {
            return Err(self.error("Unclosed group"));
        }
        self.flags = saved;
        self.closure(node).map(Some)
    }

    fn capture(&mut self) -> Result<Node> {
        let number = self.groups;
        self.groups += 1;
        Ok(Node::Capture(Box::new(self.alternatives()?), number))
    }

    fn group_name(&mut self, first: char) -> Result<String> {
        if !first.is_ascii_alphabetic() {
            return Err(self.error("capturing group name does not start with a Latin letter"));
        }
        let mut name = String::from(first);
        loop {
            let c = self.read();
            if c.is_ascii_alphanumeric() {
                name.push(c);
            } else if c == '>' {
                return Ok(name);
            } else {
                return Err(self.error("named capturing group is missing trailing '>'"));
            }
        }
    }

    fn inline_flags(&mut self) -> Result<()> {
        let mut on = true;
        loop {
            match self.peek() {
                'i' => self.flags.no_case = on,
                'm' => self.flags.multiline = on,
                's' => self.flags.dot_all = on,
                'x' => self.flags.comments = on,
                'd' => self.flags.unix_lines = on,
                'u' => self.flags.unicode_case = on,
                'U' => (self.flags.unicode_classes, self.flags.unicode_case) = (on, on),
                'c' => return Err(Error::Unsupported("inline flag c".into())),
                '-' if on => on = false,
                _ => return Ok(()),
            }
            self.next();
        }
    }

    fn closure(&mut self, node: Node) -> Result<Node> {
        let (min, max) = match self.peek() {
            '?' => (0, 1),
            '*' => (0, UNLIMITED),
            '+' => (1, UNLIMITED),
            '{' => return self.counted(node),
            _ => return Ok(node),
        };
        self.next();
        Ok(self.repeat(node, min, max))
    }

    fn counted(&mut self, node: Node) -> Result<Node> {
        let first = self.skip();
        if !first.is_ascii_digit() {
            return Err(self.error("Illegal repetition"));
        }
        let (min, mut c) = self.number(first)?;
        let mut max = min;
        if c == ',' {
            c = self.read();
            max = UNLIMITED;
            if c != '}' {
                (max, c) = self.number(c)?;
            }
        }
        if c != '}' {
            return Err(self.error("Unclosed counted closure"));
        }
        if max < min {
            return Err(self.error("Illegal repetition range"));
        }
        Ok(self.repeat(node, min, max))
    }

    /// Reads digits from `c` on, and gives the character that follows them.
    fn number(&mut self, mut c: char) -> Result<(u32, char)> {
        let mut n: u32 = 0;
        while let Some(d) = c.to_digit(10) {
            n = n
                .checked_mul(10)
                .and_then(|n| n.checked_add(d))
                .filter(|n| *n <= i32::MAX as u32)
                .ok_or_else(|| self.error("Illegal repetition range"))?;
            c = self.read();
        }
        Ok((n, c))
    }

    fn repeat(&mut self, node: Node, min: u32, max: u32) -> Node {
        let kind = match self.peek() {
            '?' => Kind::Lazy,
            '+' => Kind::Possessive,
            _ => return Node::Repeat { node: Box::new(node), min, max, kind: Kind::Greedy },
        };
        self.next();
        Node::Repeat { node: Box::new(node), min, max, kind }
    }

    fn escaped(&mut self) -> Result<Node> {
        let c = self.at(self.cursor + 1);
        if matches!(c, 'p' | 'P') {
            return self.family().map(Node::Set);
        }
        if let Some(class) = self.predefined(c) {
            self.cursor += 2;
            return Ok(Node::Set(class));
        }
        let unicode = self.flags.unicode_classes;
        let node = match c {
            '1'..='9' => {
                self.cursor += 2;
                return Ok(self.back_reference(c));
            }
            'A' => Node::Start { multiline: false, unix: false },
            'B' => Node::WordBoundary { negate: true, unicode },
            'b' => Node::WordBoundary { negate: false, unicode },
            'Z' => Node::End { multiline: false, unix: self.flags.unix_lines },
            'z' => Node::InputEnd,
            'G' => Node::LastMatch,
            'R' => line_ending(),
            'X' => return Err(Error::Unsupported("\\X".into())),
            'k' => {
                self.cursor += 2;
                if self.read() != '<' {
                    return Err(self.error("\\k is not followed by '<' for named capturing group"));
                }
                let first = self.read();
                let name = self.group_name(first)?;
                let Some(group) = self.names.get(&name) else {
                    let text = format!("named capturing group <{name}> does not exist");
                    return Err(self.error(&text));
                };
                return Ok(Node::Reference { group: *group, case: self.flags.case() });
            }
            _ => return self.escape_char().map(|c| self.single(c)),
        };
        self.cursor += 2;
        Ok(node)
    }

    /// More digits belong to the reference only while such a group exists.
    fn back_reference(&mut self, first: char) -> Node {
        let mut group = first as usize - '0' as usize;
        while let Some(d) = self.peek().to_digit(10) {
            let longer = group * 10 + d as usize;
            if longer >= self.groups {
                break;
            }
            group = longer;
            self.next();
        }
        Node::Reference { group, case: self.flags.case() }
    }

    /// An escape that stands for one character.
    fn escape_char(&mut self) -> Result<char> {
        let c = self.skip();
        Ok(match c {
            'a' => '\u{7}',
            'e' => '\u{1b}',
            'f' => '\u{c}',
            'n' => '\n',
            'r' => '\r',
            't' => '\t',
            '0' => return self.octal(),
            'x' => return self.hexadecimal(),
            'u' => return self.unicode(),
            'N' => return self.name(),
            'c' => {
                if self.at_end() {
                    return Err(self.error("Illegal control escape sequence"));
                }
                char::from_u32(self.read() as u32 ^ 64).unwrap_or('\0')
            }
            c if c.is_ascii_alphabetic() => {
                return Err(self.error("Illegal/unsupported escape sequence"));
            }
            c => c,
        })
    }

    fn octal(&mut self) -> Result<char> {
        let mut n = match self.read().to_digit(8) {
            Some(n) => n,
            None => return Err(self.error("Illegal octal escape sequence")),
        };
        let limit = if n <= 3 { 2 } else { 1 };
        for _ in 0..limit {
            let Some(d) = self.peek().to_digit(8) else { break };
            n = n * 8 + d;
            self.cursor += 1;
        }
        Ok(char::from_u32(n).unwrap_or('\0'))
    }

    fn hexadecimal(&mut self) -> Result<char> {
        let c = self.read();
        if let Some(a) = c.to_digit(16) {
            if let Some(b) = self.read().to_digit(16) {
                return Ok(char::from_u32(a * 16 + b).unwrap_or('\0'));
            }
        } else if c == '{' && self.peek().is_ascii_hexdigit() {
            let mut n = 0;
            loop {
                let c = self.read();
                match c.to_digit(16) {
                    Some(d) => n = n * 16 + d,
                    None if c == '}' => return char::from_u32(n).ok_or(Error::Unsupported("unpaired surrogates".into())),
                    None => return Err(self.error("Unclosed hexadecimal escape sequence")),
                }
                if n > u32::from(char::MAX) {
                    return Err(self.error("Hexadecimal codepoint is too big"));
                }
            }
        }
        Err(self.error("Illegal hexadecimal escape sequence"))
    }

    /// A character by its name. The names would be more than a megabyte, so this says that it cannot be done.
    fn name(&mut self) -> Result<char> {
        if self.read() != '{' {
            return Err(self.error("Illegal character name escape sequence"));
        }
        while self.read() != '}' {
            if self.cursor > self.length {
                return Err(self.error("Unclosed character name escape sequence"));
            }
        }
        Err(Error::Unsupported("\\N{..}".into()))
    }

    fn unicode(&mut self) -> Result<char> {
        let unit = |p: &mut Self| -> Result<u32> {
            let mut n = 0;
            for _ in 0..4 {
                let c = p.read();
                n = n * 16 + c.to_digit(16).ok_or_else(|| p.error("Illegal Unicode escape sequence"))?;
            }
            Ok(n)
        };
        let first = unit(self)?;
        if (0xd800..0xdc00).contains(&first)
            && self.at(self.cursor) == '\\'
            && self.at(self.cursor + 1) == 'u'
        {
            self.cursor += 2;
            let second = unit(self)?;
            let n = 0x10000 + ((first - 0xd800) << 10) + second.wrapping_sub(0xdc00);
            return char::from_u32(n).ok_or(Error::Unsupported("unpaired surrogates".into()));
        }
        char::from_u32(first).ok_or(Error::Unsupported("unpaired surrogates".into()))
    }

    /// A property by the name behind `Is`, by that of a category, or by any.
    fn property(&self, prefix: &str, name: &str) -> Option<Class> {
        let is_unicode = prefix == "Is" || self.flags.unicode_classes && prefix.is_empty();
        if self.flags.no_case {
            // The two cases are the same, and the one of titles.
            let is = |names: [&str; 3]| names.contains(&name);
            let upper = name.to_uppercase();
            if is(["Lu", "Ll", "Lt"]) {
                return Some(Class::Named(|c| ["Lu", "Ll", "Lt"].iter().any(|n| in_category(c, n))));
            }
            if prefix.is_empty() && is(["javaLowerCase", "javaUpperCase", "javaTitleCase"])
                || is_unicode && ["LOWER", "UPPER"].contains(&upper.as_str())
                || prefix == "Is" && ["LOWERCASE", "UPPERCASE", "TITLECASE"].contains(&upper.as_str())
            {
                return Some(Class::Named(|c| {
                    ["lowercase", "uppercase"].iter().any(|n| characters::property(n).has(c)) || in_category(c, "Lt")
                }));
            }
            if prefix.is_empty() && ["Lower", "Upper"].contains(&name) {
                return Some(Class::Named(|c| c.is_ascii_alphabetic()));
            }
        }
        match prefix {
            "Is" => unicode_property(name).or_else(|| property(name)).or_else(|| characters::script(name).map(Class::Table)),
            _ if is_unicode => posix(name).or_else(|| property(name)),
            _ => property(name),
        }
    }

    fn family(&mut self) -> Result<Class> {
        let negate = self.skip() == 'P';
        let mut name = String::new();
        if self.at(self.cursor) == '{' {
            self.cursor += 1;
            while !self.at_end() && self.at(self.cursor) != '}' {
                name.push(self.at(self.cursor));
                self.cursor += 1;
            }
            if self.at_end() {
                self.cursor += 1;
                return Err(self.error("Unclosed character family"));
            }
            if name.is_empty() {
                self.cursor += 1;
                return Err(self.error("Empty character family"));
            }
        } else {
            name.push(self.at(self.cursor));
        }
        self.cursor += 1;
        let class = match name.split_once('=') {
            Some((name, value)) => {
                let name = name.to_lowercase();
                let found = match name.as_str() {
                    "sc" | "script" => characters::script(value).map(Class::Table),
                    "blk" | "block" => characters::block(value).map(Class::Table),
                    "gc" | "general_category" => self.property("gc", value),
                    _ => None,
                };
                found.ok_or_else(|| self.error(&format!("Unknown Unicode property {{name=<{name}>, value=<{value}>}}")))?
            }
            None => {
                let found = if let Some(block) = name.strip_prefix("In") {
                    characters::block(block).map(Class::Table)
                } else if let Some(short) = name.strip_prefix("Is") {
                    self.property("Is", short)
                } else {
                    self.property("", &name)
                };
                found.ok_or_else(|| self.error(&format!("Unknown character property name {{{name}}}")))?
            }
        };
        Ok(if negate { Class::Not(Box::new(class)) } else { class })
    }

    fn class(&mut self, consume: bool) -> Result<Class> {
        let mut found: Option<Class> = None;
        let mut negate = false;
        let mut c = self.next();
        loop {
            match c {
                '^' if self.at(self.cursor - 1) == '[' => {
                    c = self.next();
                    negate = true;
                    continue;
                }
                '[' => {
                    let inner = self.class(true)?;
                    join(&mut found, inner);
                    c = self.peek();
                    continue;
                }
                '&' if self.at(self.cursor + 1) == '&' => {
                    self.next();
                    c = self.next();
                    let mut right: Option<Class> = None;
                    while c != ']' && c != '&' {
                        if self.at_end() {
                            return Err(self.error("Unclosed character class"));
                        }
                        let inner = if c == '[' {
                            self.class(true)?
                        } else {
                            self.cursor -= 1;
                            self.class(false)?
                        };
                        join(&mut right, inner);
                        c = self.peek();
                    }
                    found = match (found, right) {
                        (Some(a), Some(b)) => Some(Class::And(Box::new(a), Box::new(b))),
                        (None, None) => return Err(self.error("Bad class syntax")),
                        (a, b) => a.or(b),
                    };
                    continue;
                }
                '\0' if self.at_end() => return Err(self.error("Unclosed character class")),
                ']' => {
                    if let Some(class) = found {
                        if consume {
                            self.next();
                        }
                        return Ok(if negate { Class::Not(Box::new(class)) } else { class });
                    }
                }
                _ => {}
            }
            let item = self.range()?;
            join(&mut found, item);
            c = self.peek();
        }
    }

    fn range(&mut self) -> Result<Class> {
        let first = match self.peek() {
            '\\' => {
                let c = self.at(self.cursor + 1);
                if matches!(c, 'p' | 'P') {
                    return self.family();
                }
                let before_range = self.at(self.cursor + 2) == '-';
                match self.predefined(c) {
                    Some(_) if c == 'v' && before_range => {
                        self.cursor += 2;
                        '\u{b}'
                    }
                    Some(class) => {
                        self.cursor += 2;
                        return Ok(class);
                    }
                    None => self.class_escape(c)?,
                }
            }
            c => {
                self.next();
                c
            }
        };
        let after = self.at(self.cursor + 1);
        if self.peek() != '-' || after == '[' || after == ']' {
            return Ok(self.character(first));
        }
        let mut last = self.next();
        if last == '\\' {
            let c = self.at(self.cursor + 1);
            if self.predefined(c).is_some() {
                self.cursor += 2;
                return Err(self.error("Illegal character range"));
            }
            last = self.class_escape(c)?;
        } else {
            self.next();
        }
        if last < first {
            return Err(self.error("Illegal character range"));
        }
        Ok(Class::Range(first, last, self.flags.case()))
    }

    fn predefined(&self, c: char) -> Option<Class> {
        let class = match c.to_ascii_lowercase() {
            'd' if self.flags.unicode_classes => Class::Table(characters::category("Nd")?),
            's' if self.flags.unicode_classes => Class::Named(is_white_space),
            'w' if self.flags.unicode_classes => Class::Named(is_unicode_word),
            'd' => Class::Named(is_digit),
            's' => Class::Named(is_space),
            'w' => Class::Named(is_word),
            'h' => Class::Named(is_horizontal),
            'v' => Class::Named(is_vertical),
            _ => return None,
        };
        Some(if c.is_ascii_uppercase() { Class::Not(Box::new(class)) } else { class })
    }

    fn class_escape(&mut self, c: char) -> Result<char> {
        if c.is_ascii_digit() && c != '0' {
            self.cursor += 2;
            return Err(self.error("Illegal/unsupported escape sequence"));
        }
        self.escape_char()
    }
}

fn join(found: &mut Option<Class>, class: Class) {
    match found {
        None => *found = Some(class),
        Some(Class::Or(all)) => all.push(class),
        Some(_) => *found = found.take().map(|first| Class::Or(vec![first, class])),
    }
}

fn line_ending() -> Node {
    let pair = ['\r', '\n'].map(|c| Node::Set(Class::Char(c))).to_vec();
    Node::Atomic(Box::new(Node::Alt(vec![Node::Seq(pair), Node::Set(Class::Named(is_vertical))])))
}

/// How many characters a part can match, as Java finds it out before it looks behind: with 32 bits, where a repeat without an
/// end counts as one with the largest number.
#[derive(Clone, Copy)]
struct Width {
    min: i32,
    max: i32,
    is_known: bool,
    /// Whether it is always the same, which decides how Java runs a repeated group.
    is_fixed: bool,
}

impl Width {
    const NONE: Width = Width { min: 0, max: 0, is_known: true, is_fixed: true };

    fn of(node: &Node) -> Width {
        Width::NONE.then(node)
    }

    /// The width together with that of a part that follows.
    fn then(self, node: &Node) -> Width {
        match node {
            Node::Set(_) => Width { min: self.min.wrapping_add(1), max: self.max.wrapping_add(1), ..self },
            Node::Seq(all) => all.iter().fold(self, Width::then),
            Node::Alt(all) => {
                let all: Vec<_> = all.iter().map(Width::of).collect();
                Width {
                    min: self.min.wrapping_add(all.iter().map(|w| w.min).min().unwrap_or(0)),
                    max: self.max.wrapping_add(all.iter().map(|w| w.max).max().unwrap_or(0).max(-1)),
                    is_known: self.is_known && all.iter().all(|w| w.is_known),
                    is_fixed: false,
                }
            }
            Node::Repeat { node, min, max: UNLIMITED, kind: Kind::Greedy } if matches!(**node, Node::Set(_)) => {
                Width { min: self.min.wrapping_add(*min as i32), max: self.max.wrapping_add(i32::MAX), is_fixed: false, ..self }
            }
            // Of one that may be left out Java does not see that the number is too large.
            Node::Repeat { node, min: 0, max: 1, kind } if *kind != Kind::Possessive => {
                let one = Width::of(node);
                Width { max: self.max.wrapping_add(one.max), is_known: self.is_known && one.is_known, is_fixed: false, ..self }
            }
            Node::Repeat { node, min, max, kind } => {
                let (one, max) = (Width::of(node), i32::try_from(*max).unwrap_or(i32::MAX));
                let least = one.min.wrapping_mul(*min as i32).wrapping_add(self.min);
                let most = one.max.wrapping_mul(max).wrapping_add(self.max);
                let is_loop = matches!(**node, Node::Capture(..) | Node::Group(_)) && *kind != Kind::Possessive;
                Width {
                    min: if least < self.min { 0xfffffff } else { least },
                    max: most,
                    is_known: self.is_known && one.is_known && most >= self.max && (!is_loop || one.is_fixed),
                    is_fixed: self.is_fixed && one.is_fixed && *min as i32 == max,
                }
            }
            Node::Capture(node, _) | Node::Atomic(node) | Node::Group(node) => self.then(node),
            Node::Reference { .. } => Width { is_known: false, ..self },
            _ => self,
        }
    }
}
