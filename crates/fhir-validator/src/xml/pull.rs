//! The parser that Java's typed parsers read XML with (`MXParser` of xpp3), which goes from one event to the next. It
//! is less strict than others, and quotes what it has read last in its messages, so it is followed step by step here.
//! What it finds stays readable until the next event.

use crate::budget::look_for;
use std::collections::{HashSet, VecDeque};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Event {
    StartDocument,
    EndDocument,
    StartTag,
    EndTag,
    Text,
    CdSect,
    EntityRef,
    IgnorableWhitespace,
    ProcessingInstruction,
    Comment,
    DocDecl,
}

impl Event {
    fn name(self) -> &'static str {
        match self {
            Event::StartDocument => "START_DOCUMENT",
            Event::EndDocument => "END_DOCUMENT",
            Event::StartTag => "START_TAG",
            Event::EndTag => "END_TAG",
            Event::Text => "TEXT",
            Event::CdSect => "CDSECT",
            Event::EntityRef => "ENTITY_REF",
            Event::IgnorableWhitespace => "IGNORABLE_WHITESPACE",
            Event::ProcessingInstruction => "PROCESSING_INSTRUCTION",
            Event::Comment => "COMMENT",
            Event::DocDecl => "DOCDECL",
        }
    }
}

/// Why reading stops. Some callers catch the end of the text and say more about it.
enum Stop {
    End(String),
    Error(String),
}

type Step<T> = Result<T, Stop>;

const CHUNK: usize = 8 * 1024;
const LOAD: usize = 95;
const NO_CHAR: u16 = 0xffff;
const XML_URI: &str = "http://www.w3.org/XML/1998/namespace";
const XMLNS_URI: &str = "http://www.w3.org/2000/xmlns/";

/// An open element. The name as it is written, and its line, stay when another element takes the same place.
#[derive(Default)]
struct Open {
    raw: Option<Vec<u16>>,
    line: usize,
    name: String,
    uri: String,
    namespaces: usize,
}

struct Attribute {
    prefix: Option<String>,
    name: String,
    uri: String,
    value: String,
}

pub struct Pull {
    source: VecDeque<u16>,
    /// Whether comments and the like are events too.
    tokenize: bool,
    line: usize,
    column: usize,
    seen_root: bool,
    reached_end: bool,
    event: Event,
    empty_element: bool,
    depth: usize,
    open: Vec<Open>,
    attributes: Vec<Attribute>,
    namespaces: Vec<(Option<String>, String)>,
    buf: Vec<u16>,
    /// The size of Java's buffer, of which `buf` is the part in use.
    capacity: usize,
    absolute_start: usize,
    buf_start: usize,
    pos: usize,
    pos_start: usize,
    pos_end: usize,
    /// Text that is not in the buffer as such.
    pc: Vec<u16>,
    use_pc: bool,
    keep_all: bool,
    seen_start_tag: bool,
    seen_end_tag: bool,
    past_end_tag: bool,
    seen_ampersand: bool,
    seen_markup: bool,
    seen_docdecl: bool,
}

fn printable(c: u16) -> String {
    match c {
        0x0a => "\\n".into(),
        0x0d => "\\r".into(),
        0x09 => "\\t".into(),
        0x27 => "\\'".into(),
        32..=127 => char::from(c as u8).to_string(),
        _ => format!("\\u{c:x}"),
    }
}

fn printable_all(text: &[u16]) -> String {
    text.iter().map(|c| printable(*c)).collect()
}

fn is_space(c: u16) -> bool {
    matches!(c, 0x20 | 0x0a | 0x0d | 0x09)
}

fn is_high_name(c: u16) -> bool {
    matches!(c, 0x400..=0x2027 | 0x202a..=0x218f | 0x2800..=0xffef)
}

fn is_name_start(c: u16) -> bool {
    matches!(c, 0x3a | 0x41..=0x5a | 0x5f | 0x61..=0x7a | 0xc0..=0x2ff | 0x370..=0x37d | 0x37f..=0x3ff) || is_high_name(c)
}

fn is_name(c: u16) -> bool {
    is_name_start(c) || matches!(c, 0x2d | 0x2e | 0x30..=0x39 | 0xb7 | 0x300..=0x36f)
}

fn string(text: &[u16]) -> String {
    String::from_utf16_lossy(text)
}

fn is(c: u16, other: char) -> bool {
    u32::from(c) == u32::from(other)
}

impl Pull {
    pub fn new(source: &str, tokenize: bool) -> Pull {
        Pull {
            source: source.encode_utf16().collect(),
            tokenize,
            line: 1,
            column: 0,
            seen_root: false,
            reached_end: false,
            event: Event::StartDocument,
            empty_element: false,
            depth: 0,
            open: vec![Open::default()],
            attributes: Vec::new(),
            namespaces: Vec::new(),
            buf: Vec::new(),
            capacity: CHUNK,
            absolute_start: 0,
            buf_start: 0,
            pos: 0,
            pos_start: 0,
            pos_end: 0,
            pc: Vec::new(),
            use_pc: false,
            keep_all: false,
            seen_start_tag: false,
            seen_end_tag: false,
            past_end_tag: false,
            seen_ampersand: false,
            seen_markup: false,
            seen_docdecl: false,
        }
    }

    pub fn event(&self) -> Event {
        self.event
    }

    pub fn depth(&self) -> usize {
        self.depth
    }

    /// The name of the element that starts or ends.
    pub fn name(&self) -> Option<&str> {
        match self.event {
            Event::StartTag | Event::EndTag => self.open.get(self.depth).map(|o| o.name.as_str()),
            _ => None,
        }
    }

    pub fn namespace(&self) -> Option<&str> {
        match self.event {
            Event::StartTag | Event::EndTag => self.open.get(self.depth).map(|o| o.uri.as_str()),
            _ => None,
        }
    }

    /// The value of an attribute without a namespace.
    pub fn attribute(&self, name: &str) -> Option<&str> {
        let found = self.attributes.iter().filter(|_| self.event == Event::StartTag).find(|a| a.uri.is_empty() && a.name == name);
        found.map(|a| a.value.as_str())
    }

    /// The attributes of the element that starts: prefix, name and value.
    pub fn attributes(&self) -> impl Iterator<Item = (Option<&str>, &str, &str)> {
        self.attributes.iter().filter(|_| self.event == Event::StartTag).map(|a| (a.prefix.as_deref(), a.name.as_str(), a.value.as_str()))
    }

    fn characters(&self) -> &[u16] {
        match self.use_pc {
            true => &self.pc,
            false => self.buf.get(self.pos_start..self.pos_end).unwrap_or_default(),
        }
    }

    pub fn text(&self) -> String {
        string(self.characters())
    }

    pub fn is_whitespace(&self) -> bool {
        self.event == Event::IgnorableWhitespace || self.characters().iter().all(|c| is_space(*c))
    }

    /// What was read last, and where.
    pub fn position(&self) -> String {
        let mut seen = String::new();
        if self.pos_start <= self.pos {
            let start = self.fragment();
            if start < self.pos {
                let cut = if self.absolute_start > 0 || start > 0 { "..." } else { "" };
                seen = format!(" seen {cut}{}...", printable_all(&self.buf[start..self.pos]));
            } else if self.absolute_start > 0 || start > 0 {
                // There is no fragment, which Java writes as such.
                seen = " seen ...null...".into();
            }
        }
        format!(" {}{seen} @{}:{}", self.event.name(), self.line, self.column)
    }

    /// Where the part starts that is quoted.
    fn fragment(&self) -> usize {
        let end = self.pos;
        let start = if end - self.pos_start > 65 { end - 10 } else { self.pos_start };
        let mut i = start + 1;
        loop {
            i -= 1;
            if i == 0 || end.saturating_sub(i) > 65 || self.buf.get(i).is_some_and(|c| is(*c, '<')) && start - i > 10 {
                return i;
            }
        }
    }

    fn error<T>(&self, text: impl std::fmt::Display) -> Step<T> {
        Err(Stop::Error(format!("{text} (position:{}) ", self.position())))
    }

    /// For the end of the text within something that started before.
    fn unfinished(&self, what: &str, (line, column): (usize, usize), stop: Stop) -> Stop {
        match stop {
            Stop::End(cause) => Stop::Error(format!(
                // Java's text: MXParser, in several parts.
                "{what} started on line {line} and column {column} was not closed (position:{}) caused by: java.io.EOFException: {cause}",
                self.position()
            )),
            other => other,
        }
    }

    /// Goes to the next event.
    pub fn next(&mut self) -> Result<Event, String> {
        crate::budget::look();
        self.pc.clear();
        self.use_pc = false;
        self.buf_start = self.pos_end;
        match self.advance() {
            Ok(event) => {
                self.event = event;
                Ok(event)
            }
            Err(Stop::End(e) | Stop::Error(e)) => Err(e),
        }
    }

    fn advance(&mut self) -> Step<Event> {
        if self.past_end_tag {
            self.past_end_tag = false;
            self.depth -= 1;
            self.namespaces.truncate(self.open[self.depth].namespaces);
        }
        if self.empty_element {
            self.empty_element = false;
            self.past_end_tag = true;
            return Ok(Event::EndTag);
        }
        match (self.depth, self.seen_root) {
            (0, true) => self.epilog(),
            (0, false) => self.prolog(),
            _ => self.content(),
        }
    }

    fn content(&mut self) -> Step<Event> {
        if std::mem::take(&mut self.seen_start_tag) {
            return self.start_tag();
        }
        if std::mem::take(&mut self.seen_end_tag) {
            return self.end_tag();
        }
        let mut c = if std::mem::take(&mut self.seen_markup) {
            u16::from(b'<')
        } else if std::mem::take(&mut self.seen_ampersand) {
            u16::from(b'&')
        } else {
            self.more()?
        };
        self.pos_start = self.pos - 1;
        let mut had_data = false;
        let mut is_merging = false;
        loop {
            if is(c, '<') {
                if had_data && self.tokenize {
                    self.seen_markup = true;
                    return Ok(Event::Text);
                }
                c = self.more()?;
                if is(c, '/') {
                    if !self.tokenize && had_data {
                        self.seen_end_tag = true;
                        return Ok(Event::Text);
                    }
                    return self.end_tag();
                } else if is(c, '!') {
                    c = self.more()?;
                    if is(c, '-') {
                        self.comment()?;
                        if self.tokenize {
                            return Ok(Event::Comment);
                        }
                        if !self.use_pc && had_data {
                            is_merging = true;
                        } else {
                            self.pos_start = self.pos;
                        }
                    } else if is(c, '[') {
                        self.cd_section(had_data)?;
                        if self.tokenize {
                            return Ok(Event::CdSect);
                        }
                        if self.pos_end > self.pos_start {
                            had_data = true;
                            is_merging |= !self.use_pc;
                        }
                    } else {
                        return self.error(format!("unexpected character in markup {}", printable(c)));
                    }
                } else if is(c, '?') {
                    self.instruction()?;
                    if self.tokenize {
                        return Ok(Event::ProcessingInstruction);
                    }
                    if !self.use_pc && had_data {
                        is_merging = true;
                    } else {
                        self.pos_start = self.pos;
                    }
                } else if is_name_start(c) {
                    if !self.tokenize && had_data {
                        self.seen_start_tag = true;
                        return Ok(Event::Text);
                    }
                    return self.start_tag();
                } else {
                    return self.error(format!("unexpected character in markup {}", printable(c)));
                }
            } else if is(c, '&') {
                if self.tokenize && had_data {
                    self.seen_ampersand = true;
                    return Ok(Event::Text);
                }
                let (start, end) = (self.pos_start + self.absolute_start, self.pos_end + self.absolute_start);
                let resolved = self.entity()?;
                if self.tokenize {
                    return Ok(Event::EntityRef);
                }
                let resolved = self.resolved(resolved)?;
                self.pos_start = start.saturating_sub(self.absolute_start);
                self.pos_end = end.saturating_sub(self.absolute_start);
                if !self.use_pc {
                    if had_data {
                        self.join();
                        is_merging = false;
                    } else {
                        self.use_pc = true;
                        self.pc.clear();
                    }
                }
                self.pc.push(resolved);
                had_data = true;
            } else {
                if std::mem::take(&mut is_merging) {
                    self.join();
                }
                had_data = true;
                c = self.characters_from(c)?;
                continue;
            }
            c = self.more()?;
        }
    }

    /// Reads text up to the next markup or entity, and returns the character that starts that.
    fn characters_from(&mut self, mut c: u16) -> Step<u16> {
        let mut after_cr = false;
        let mut brackets = 0;
        loop {
            if is(c, ']') {
                brackets += 1;
            } else if brackets > 1 && is(c, '>') {
                return self.error("characters ]]> are not allowed in content");
            } else {
                brackets = 0;
            }
            if c == 0x0d {
                self.pos_end = self.pos - 1;
                self.keep();
            }
            self.push_normal(c, &mut after_cr);
            c = self.more()?;
            if is(c, '<') || is(c, '&') {
                self.pos_end = self.pos - 1;
                return Ok(c);
            }
        }
    }

    /// Adds a character to the text beside the buffer, if that is in use, with one kind of line end.
    fn push_normal(&mut self, c: u16, after_cr: &mut bool) {
        if c == 0x0d {
            self.pc.push(0x0a);
        } else if self.use_pc && !(c == 0x0a && *after_cr) {
            self.pc.push(c);
        }
        *after_cr = c == 0x0d;
    }

    /// Starts to use the text beside the buffer, with what the buffer has of it.
    fn keep(&mut self) {
        if self.use_pc {
            return;
        }
        match self.pos_end > self.pos_start {
            true => self.join(),
            false => {
                self.use_pc = true;
                self.pc.clear();
            }
        }
    }

    fn join(&mut self) {
        self.pc.extend_from_slice(self.buf.get(self.pos_start..self.pos_end).unwrap_or_default());
        self.use_pc = true;
    }

    fn prolog(&mut self) -> Step<Event> {
        let mut c = if self.seen_markup { self.buf[self.pos - 1] } else { self.more()? };
        if self.event == Event::StartDocument {
            if c == 0xfffe {
                return self.error("first character in input was UNICODE noncharacter (0xFFFE)- input requires int swapping");
            }
            if c == 0xfeff {
                c = self.more()?;
            }
        }
        self.seen_markup = false;
        let mut has_space = false;
        self.pos_start = self.pos - 1;
        loop {
            if is(c, '<') {
                if has_space && self.tokenize {
                    self.pos_end = self.pos - 1;
                    self.seen_markup = true;
                    return Ok(Event::IgnorableWhitespace);
                }
                c = self.more()?;
                if is(c, '?') {
                    let is_instruction = self.instruction()?;
                    if self.tokenize {
                        return Ok(if is_instruction { Event::ProcessingInstruction } else { Event::StartDocument });
                    }
                } else if is(c, '!') {
                    c = self.more()?;
                    if is(c, 'D') {
                        if self.seen_docdecl {
                            return self.error("only one docdecl allowed in XML document");
                        }
                        self.seen_docdecl = true;
                        self.document_type()?;
                        if self.tokenize {
                            return Ok(Event::DocDecl);
                        }
                    } else if is(c, '-') {
                        self.comment()?;
                        if self.tokenize {
                            return Ok(Event::Comment);
                        }
                    } else {
                        return self.error(format!("unexpected markup <!{}", printable(c)));
                    }
                } else if !is(c, '/') && is_name_start(c) {
                    self.seen_root = true;
                    return self.start_tag();
                } else {
                    return self.error(format!("expected start tag name and not {}", printable(c)));
                }
            } else if is_space(c) {
                has_space = true;
            } else {
                return self.error(format!("only whitespace content allowed before start tag and not {}", printable(c)));
            }
            c = self.more()?;
        }
    }

    fn epilog(&mut self) -> Step<Event> {
        if self.event == Event::EndDocument {
            return self.error("already reached end of XML input");
        }
        if self.reached_end {
            return Ok(Event::EndDocument);
        }
        let mut c = if self.seen_markup { self.buf[self.pos - 1] } else { self.more()? };
        self.seen_markup = false;
        self.pos_start = self.pos.saturating_sub(1);
        let mut has_space = false;
        while !self.reached_end {
            if is(c, '<') {
                if has_space && self.tokenize {
                    self.pos_end = self.pos - 1;
                    self.seen_markup = true;
                    return Ok(Event::IgnorableWhitespace);
                }
                c = self.more()?;
                if self.reached_end {
                    break;
                }
                if is(c, '?') {
                    self.instruction()?;
                    if self.tokenize {
                        return Ok(Event::ProcessingInstruction);
                    }
                } else if is(c, '!') {
                    c = self.more()?;
                    if self.reached_end {
                        break;
                    }
                    if is(c, 'D') {
                        self.document_type()?;
                        if self.tokenize {
                            return Ok(Event::DocDecl);
                        }
                    } else if is(c, '-') {
                        self.comment()?;
                        if self.tokenize {
                            return Ok(Event::Comment);
                        }
                    } else {
                        return self.error(format!("unexpected markup <!{}", printable(c)));
                    }
                } else if is(c, '/') {
                    return self.error(format!("end tag not allowed in epilog but got {}", printable(c)));
                } else if is_name_start(c) {
                    return self.error(format!("start tag not allowed in epilog but got {}", printable(c)));
                } else {
                    return self.error(format!("in epilog expected ignorable content and not {}", printable(c)));
                }
            } else if is_space(c) {
                has_space = true;
            } else {
                return self.error(format!("in epilog non whitespace content is not allowed but got {}", printable(c)));
            }
            c = self.more()?;
        }
        Ok(match self.tokenize && has_space {
            true => Event::IgnorableWhitespace,
            false => Event::EndDocument,
        })
    }

    fn end_tag(&mut self) -> Step<Event> {
        let mut c = self.more()?;
        if !is_name_start(c) {
            return self.error(format!("expected name start and not {}", printable(c)));
        }
        self.pos_start = self.pos - 3;
        let name_start = self.pos - 1 + self.absolute_start;
        loop {
            c = self.more()?;
            if !is_name(c) {
                break;
            }
        }
        let name = &self.buf[name_start - self.absolute_start..self.pos - 1];
        let open = &self.open[self.depth];
        let raw = open.raw.as_deref().unwrap_or_default();
        let line = open.line;
        if raw != name {
            let how = if raw.len() == name.len() { "be the same as start tag" } else { "match start tag name" };
            return self.error(format!("end tag name </{}> must {how} <{}> from line {line}", string(name), string(raw)));
        }
        c = self.skip_space(c)?;
        if !is(c, '>') {
            return self.error(format!("expected > to finish end tag not {} from line {line}", printable(c)));
        }
        self.pos_end = self.pos;
        self.past_end_tag = true;
        Ok(Event::EndTag)
    }

    fn start_tag(&mut self) -> Step<Event> {
        self.depth += 1;
        self.pos_start = self.pos - 2;
        self.empty_element = false;
        self.attributes.clear();
        let name_start = self.pos - 1 + self.absolute_start;
        let mut colon = None;
        let mut c = self.buf[self.pos - 1];
        if is(c, ':') {
            return self.error("when namespaces processing enabled colon can not be at element name start");
        }
        loop {
            c = self.more()?;
            if !is_name(c) {
                break;
            }
            if is(c, ':') {
                if colon.is_some() {
                    return self.error("only one colon is allowed in name of element when namespaces are enabled");
                }
                colon = Some(self.pos - 1 + self.absolute_start);
            }
        }
        if self.open.len() <= self.depth {
            self.open.resize_with(self.depth + 1, Open::default);
        }
        let (prefix, name) = self.split_name(name_start, colon);
        let raw = self.buf[name_start - self.absolute_start..self.pos - 1].to_vec();
        let open = &mut self.open[self.depth];
        (open.raw, open.line, open.name) = (Some(raw), self.line, name);
        loop {
            c = self.skip_space(c)?;
            if is(c, '>') {
                break;
            } else if is(c, '/') {
                self.empty_element = true;
                c = self.more()?;
                if !is(c, '>') {
                    return self.error(format!("expected > to end empty tag not {}", printable(c)));
                }
                break;
            } else if is_name_start(c) {
                self.read_attribute()?;
                c = self.more()?;
            } else {
                return self.error(format!("start tag unexpected character {}", printable(c)));
            }
        }
        self.resolve(prefix)?;
        self.open[self.depth].namespaces = self.namespaces.len();
        self.pos_end = self.pos;
        Ok(Event::StartTag)
    }

    /// The prefix and the rest of a name that ends before the last character that was read.
    fn split_name(&self, start: usize, colon: Option<usize>) -> (Option<String>, String) {
        let at = |i: usize| i - self.absolute_start;
        let end = self.pos - 1;
        match colon {
            Some(c) => (Some(string(&self.buf[at(start)..at(c)])), string(&self.buf[at(c) + 1..end])),
            None => (None, string(&self.buf[at(start)..end])),
        }
    }

    /// Finds the namespaces of the element that starts and of its attributes.
    fn resolve(&mut self, prefix: Option<String>) -> Step<()> {
        self.open[self.depth].uri = match (self.uri_of(prefix.as_deref()), prefix) {
            (Some(uri), _) => uri,
            (None, None) => String::new(),
            (None, Some(p)) => return self.error(format!("could not determine namespace bound to element prefix {p}")),
        };
        for i in 0..self.attributes.len() {
            let Some(p) = self.attributes[i].prefix.clone() else { continue };
            match self.uri_of(Some(&p)) {
                Some(uri) => self.attributes[i].uri = uri,
                None => return self.error(format!("could not determine namespace bound to attribute prefix {p}")),
            }
        }
        let mut seen = HashSet::new();
        for a in &self.attributes {
            look_for(a.uri.len());
            if !seen.insert((&a.uri, &a.name)) {
                let name = format!("{}:{}", a.uri, a.name);
                return self.error(format!("duplicated attributes {name} and {name}"));
            }
        }
        Ok(())
    }

    fn uri_of(&self, prefix: Option<&str>) -> Option<String> {
        match prefix {
            Some("xml") => Some(XML_URI.into()),
            Some("xmlns") => Some(XMLNS_URI.into()),
            _ => {
                look_for(self.namespaces.len() * size_of::<(Option<String>, String)>());
                let found = self.namespaces.iter().rev().find(|(p, _)| p.as_deref() == prefix);
                look_for(found.map_or(0, |(_, uri)| uri.len()));
                found.map(|(_, uri)| uri.clone())
            }
        }
    }

    fn read_attribute(&mut self) -> Step<()> {
        let previous_start = self.pos_start + self.absolute_start;
        let name_start = self.pos - 1 + self.absolute_start;
        let mut colon = None;
        let mut c = self.buf[self.pos - 1];
        if is(c, ':') {
            return self.error("when namespaces processing enabled colon can not be at attribute name start");
        }
        let mut is_xmlns = is(c, 'x');
        let mut matched = 0;
        c = self.more()?;
        while is_name(c) {
            if is_xmlns && matched < 5 {
                matched += 1;
                match matched {
                    5 if !is(c, ':') => return self.error("after xmlns in attribute name must be colonwhen namespaces are enabled"),
                    5 => {}
                    n => is_xmlns = u16::from(b"mlns"[n - 1]) == c,
                }
            }
            if is(c, ':') {
                if colon.is_some() {
                    return self.error("only one colon is allowed in attribute name when namespaces are enabled");
                }
                colon = Some(self.pos - 1 + self.absolute_start);
            }
            c = self.more()?;
        }
        is_xmlns &= matched >= 4;
        let (prefix, name) = self.split_name(name_start, colon);
        if is_xmlns && colon.is_some() && name.is_empty() {
            return self.error("namespace prefix is required after xmlns:  when namespaces are enabled");
        }
        c = self.skip_space(c)?;
        if !is(c, '=') {
            return self.error("expected = after attribute name");
        }
        c = self.more()?;
        c = self.skip_space(c)?;
        if !is(c, '"') && !is(c, '\'') {
            return self.error(format!("attribute value must start with quotation or apostrophe not {}", printable(c)));
        }
        let value = self.value_until(c)?;
        if is_xmlns {
            self.declare(Some(name).filter(|_| colon.is_some()), value)?;
        } else {
            self.attributes.push(Attribute { prefix, name, uri: String::new(), value });
        }
        self.pos_start = previous_start.saturating_sub(self.absolute_start);
        Ok(())
    }

    fn value_until(&mut self, quote: u16) -> Step<String> {
        let mut after_cr = false;
        self.use_pc = false;
        self.pc.clear();
        self.pos_start = self.pos;
        loop {
            let c = self.more()?;
            if c == quote {
                break;
            }
            if is(c, '<') {
                return self.error("markup not allowed inside attribute value - illegal < ");
            }
            if is(c, '&') {
                self.pos_end = self.pos - 1;
                self.keep();
                let resolved = self.entity()?;
                let resolved = self.resolved(resolved)?;
                self.pc.push(resolved);
            } else if matches!(c, 0x09 | 0x0a | 0x0d) {
                self.pos_end = self.pos - 1;
                self.keep();
                if c != 0x0a || !after_cr {
                    self.pc.push(0x20);
                }
            } else if self.use_pc {
                self.pc.push(c);
            }
            after_cr = c == 0x0d;
        }
        Ok(match self.use_pc {
            true => string(&self.pc),
            false => string(&self.buf[self.pos_start..self.pos - 1]),
        })
    }

    fn declare(&mut self, name: Option<String>, uri: String) -> Step<()> {
        if name.is_some() && uri.is_empty() {
            return self.error("non-default namespace can not be declared to be empty string");
        }
        let first = self.open[self.depth - 1].namespaces;
        look_for((self.namespaces.len() - first) * size_of::<(Option<String>, String)>());
        if self.namespaces[first..].iter().any(|(n, _)| *n == name) {
            let name = name.map_or("default".to_string(), |n| format!("'{n}'"));
            return self.error(format!("duplicated namespace declaration for {name} prefix"));
        }
        self.namespaces.push((name, uri));
        Ok(())
    }

    fn resolved(&self, found: Option<u16>) -> Step<u16> {
        match found {
            Some(c) => Ok(c),
            None => self.error(format!("could not resolve entity named '{}'", printable_all(&self.buf[self.pos_start..self.pos_end]))),
        }
    }

    /// Reads a reference. Those to characters have 16 bits, and what is more is lost.
    fn entity(&mut self) -> Step<Option<u16>> {
        self.pos_start = self.pos;
        let mut c = self.more()?;
        if is(c, '#') {
            let mut code: u16 = 0;
            c = self.more()?;
            let (base, kind) = if is(c, 'x') { (16, "hex") } else { (10, "decimal") };
            if base == 16 {
                c = self.more()?;
            }
            while !is(c, ';') {
                let digit = char::from_u32(c.into()).and_then(|c| c.to_digit(base)).and_then(|d| u16::try_from(d).ok());
                let Some(digit) = digit else {
                    return self.error(format!("character reference (with {kind} value) may not contain {}", printable(c)));
                };
                code = code.wrapping_mul(base as u16).wrapping_add(digit);
                c = self.more()?;
            }
            self.pos_end = self.pos - 1;
            return Ok(Some(code));
        }
        if !is_name_start(c) {
            return self.error(format!("entity reference names can not start with character '{}'", printable(c)));
        }
        loop {
            c = self.more()?;
            if is(c, ';') {
                break;
            }
            if !is_name(c) {
                return self.error(format!("entity reference name can not contain character {}'", printable(c)));
            }
        }
        self.pos_end = self.pos - 1;
        let known = match string(&self.buf[self.pos_start..self.pos_end]).as_str() {
            "lt" => b'<',
            "amp" => b'&',
            "gt" => b'>',
            "apos" => b'\'',
            "quot" => b'"',
            _ => return Ok(None),
        };
        Ok(Some(known.into()))
    }

    fn comment(&mut self) -> Step<()> {
        if !is(self.more()?, '-') {
            return self.error("expected <!-- for comment start");
        }
        if self.tokenize {
            self.pos_start = self.pos;
        }
        let place = (self.line, self.column);
        self.comment_end().map_err(|e| self.unfinished("comment", place, e))?;
        if self.tokenize {
            self.pos_end = self.pos - 3;
        }
        Ok(())
    }

    fn comment_end(&mut self) -> Step<()> {
        let mut dashes = 0;
        loop {
            let c = self.within()?;
            if dashes == 2 && !is(c, '>') {
                return self.error(format!("in comment after two dashes (--) next character must be > not {}", printable(c)));
            }
            if dashes == 2 {
                return Ok(());
            }
            dashes = if is(c, '-') { dashes + 1 } else { 0 };
        }
    }

    /// Reads something after `<?`. The result is `false` for the declaration at the start.
    fn instruction(&mut self) -> Step<bool> {
        if self.tokenize {
            self.pos_start = self.pos;
        }
        let place = (self.line, self.column);
        let found = self.instruction_end().map_err(|e| self.unfinished("processing instruction", place, e))?;
        if self.tokenize {
            self.pos_end = self.pos - 2;
        }
        Ok(found)
    }

    fn instruction_end(&mut self) -> Step<bool> {
        let start = self.pos + self.absolute_start;
        let mut has_target = false;
        let mut seen_question = false;
        let mut c = self.within()?;
        if is_space(c) {
            return self.error("processing instruction PITarget must be exactly after <? and not white space character");
        }
        loop {
            if is(c, '?') {
                seen_question = true;
            } else if is(c, '>') {
                if seen_question {
                    return Ok(true);
                }
            } else {
                if !has_target && is_space(c) {
                    has_target = true;
                    // Java looks for the name in the buffer as if that was at the start of the text.
                    let target = self.buf.get(start..start + 3).map(string).unwrap_or_default();
                    if self.pos - 1 + self.absolute_start - start == 3 && target.eq_ignore_ascii_case("xml") {
                        if start > 3 {
                            return self.error("processing instruction can not have PITarget with reserveld xml name");
                        }
                        if target == "XML" {
                            return self.error("XMLDecl must have xml name in lowercase");
                        }
                        self.declaration(c)?;
                        return Ok(false);
                    }
                }
                seen_question = false;
            }
            c = self.within()?;
        }
    }

    fn declaration(&mut self, c: u16) -> Step<()> {
        self.keep_all = true;
        self.buf_start = 0;
        let c = self.skip_space(c)?;
        let c = self.require(c, "version")?;
        let quote = self.equals(c, "version", "version")?;
        let start = self.pos;
        let mut c = self.more()?;
        while c != quote {
            if !matches!(c, 0x61..=0x7a | 0x41..=0x5a | 0x30..=0x39 | 0x5f | 0x2e | 0x3a | 0x2d) {
                return self.error(format!("<?xml version value expected to be in ([a-zA-Z0-9_.:] | '-') not {}", printable(c)));
            }
            c = self.more()?;
        }
        let version = &self.buf[start..self.pos - 1];
        if string(version) != "1.0" {
            return self.error(format!("only 1.0 is supported as <?xml version not '{}'", printable_all(version)));
        }
        c = self.more()?;
        c = self.skip_space(c)?;
        if is(c, 'e') {
            c = self.more()?;
            c = self.require(c, "ncoding")?;
            let quote = self.equals(c, "encoding", "encoding")?;
            c = self.more()?;
            if !matches!(c, 0x61..=0x7a | 0x41..=0x5a) {
                return self.error(format!("<?xml encoding name expected to start with [A-Za-z] not {}", printable(c)));
            }
            c = self.more()?;
            while c != quote {
                if !matches!(c, 0x61..=0x7a | 0x41..=0x5a | 0x30..=0x39 | 0x5f | 0x2e | 0x2d) {
                    return self.error(format!("<?xml encoding value expected to be in ([A-Za-z0-9._] | '-') not {}", printable(c)));
                }
                c = self.more()?;
            }
            c = self.more()?;
        }
        c = self.skip_space(c)?;
        if is(c, 's') {
            c = self.more()?;
            c = self.require(c, "tandalone")?;
            let quote = self.equals(c, "standalone", "encoding")?;
            c = self.more()?;
            c = if is(c, 'y') {
                self.require(c, "yes")?
            } else if is(c, 'n') {
                self.require(c, "no")?
            } else {
                return self.error(format!("expected 'yes' or 'no' after standalone and not {}", printable(c)));
            };
            if c != quote {
                return self.error(format!("expected {} after standalone value not {}", string(&[quote]), printable(c)));
            }
            c = self.more()?;
        }
        c = self.skip_space(c)?;
        for (i, end) in ['?', '>'].into_iter().enumerate() {
            if i > 0 {
                c = self.more()?;
            }
            if !is(c, end) {
                return self.error(format!("expected ?> as last part of <?xml not {}", printable(c)));
            }
        }
        self.keep_all = false;
        Ok(())
    }

    /// Reads `=` and a quote, which it returns.
    fn equals(&mut self, c: u16, after: &str, quoted: &str) -> Step<u16> {
        let c = self.skip_space(c)?;
        if !is(c, '=') {
            return self.error(format!("expected equals sign (=) after {after} and not {}", printable(c)));
        }
        let c = self.more()?;
        let c = self.skip_space(c)?;
        if !is(c, '\'') && !is(c, '"') {
            return self.error(format!("expected apostrophe (') or quotation mark (\") after {quoted} and not {}", printable(c)));
        }
        Ok(c)
    }

    fn require(&mut self, mut c: u16, text: &str) -> Step<u16> {
        for expected in text.chars() {
            if !is(c, expected) {
                return self.error(format!("expected {expected} in {text} and not {}", printable(c)));
            }
            c = self.more()?;
        }
        Ok(c)
    }

    fn document_type(&mut self) -> Step<()> {
        for expected in "OCTYPE".chars() {
            if !is(self.more()?, expected) {
                return self.error("expected <!DOCTYPE");
            }
        }
        self.pos_start = self.pos;
        let mut level = 0;
        loop {
            let c = self.within()?;
            if is(c, '[') {
                level += 1;
            } else if is(c, ']') {
                level -= 1;
            } else if is(c, '>') && level == 0 {
                self.pos_end = self.pos - 1;
                return Ok(());
            }
        }
    }

    fn cd_section(&mut self, had_data: bool) -> Step<()> {
        for expected in "CDATA[".chars() {
            if !is(self.more()?, expected) {
                let shown = if expected == '[' { "<![CDATA[" } else { "<[CDATA[" };
                return self.error(format!("expected {shown} for comment start"));
            }
        }
        let start = self.pos + self.absolute_start;
        let place = (self.line, self.column);
        if had_data {
            self.keep();
        }
        self.cd_section_end(start).map_err(|e| self.unfinished("CDATA section", place, e))?;
        if self.use_pc {
            self.pc.truncate(self.pc.len().saturating_sub(2));
        }
        self.pos_start = start.saturating_sub(self.absolute_start);
        self.pos_end = self.pos - 3;
        Ok(())
    }

    fn cd_section_end(&mut self, start: usize) -> Step<()> {
        let (mut bracket, mut two, mut after_cr) = (false, false, false);
        loop {
            let c = self.more()?;
            if is(c, ']') {
                two |= bracket;
                bracket = true;
            } else if is(c, '>') {
                if bracket && two {
                    return Ok(());
                }
                (bracket, two) = (false, false);
            } else {
                bracket = false;
            }
            if c == 0x0d {
                self.pos_start = start.saturating_sub(self.absolute_start);
                self.pos_end = self.pos - 1;
                self.keep();
            }
            self.push_normal(c, &mut after_cr);
        }
    }

    fn skip_space(&mut self, mut c: u16) -> Step<u16> {
        while is_space(c) {
            c = self.more()?;
        }
        Ok(c)
    }

    /// The next character of something that has to be closed. After the last element Java never finds the end of the text
    /// there, and goes on for ever.
    fn within(&mut self) -> Step<u16> {
        let c = self.more()?;
        match self.reached_end {
            true => Err(Stop::End("no more data available".into())),
            false => Ok(c),
        }
    }

    fn more(&mut self) -> Step<u16> {
        if self.pos >= self.buf.len() {
            self.fill()?;
            if self.reached_end {
                return Ok(NO_CHAR);
            }
        }
        let c = self.buf[self.pos];
        self.pos += 1;
        if c == 0x0a {
            self.line += 1;
            self.column = 1;
        } else {
            self.column += 1;
        }
        Ok(c)
    }

    /// Reads more into the buffer. What was dealt with leaves it, and can no longer be quoted.
    fn fill(&mut self) -> Step<()> {
        let limit = self.capacity * LOAD / 100;
        if self.buf.len() > limit {
            let is_compact = !self.keep_all && (self.buf_start > limit || self.buf_start >= self.capacity / 2);
            if !is_compact {
                self.capacity *= 2;
            }
            self.buf.drain(..self.buf_start);
            self.pos -= self.buf_start;
            self.pos_start = self.pos_start.saturating_sub(self.buf_start);
            self.pos_end = self.pos_end.saturating_sub(self.buf_start);
            self.absolute_start += self.buf_start;
            self.buf_start = 0;
        }
        let size = CHUNK.min(self.capacity - self.buf.len()).min(self.source.len());
        self.buf.extend(self.source.drain(..size));
        if size > 0 {
            return Ok(());
        }
        if self.absolute_start == 0 && self.pos == 0 {
            return Err(Stop::End("input contained no data".into()));
        }
        if self.seen_root && self.depth == 0 {
            self.reached_end = true;
            return Ok(());
        }
        let mut expected = String::new();
        let open = self.open.get(1..=self.depth).unwrap_or_default();
        if self.depth > 0 {
            // Java does not know the name yet when the text ends in it.
            let names = open.iter().rev().map(|o| Some((string(o.raw.as_deref()?), o.line))).collect::<Option<Vec<_>>>();
            let Some(names) = names.filter(|n| n.len() == self.depth) else {
                let first = "Cannot load from object array because \"this.elRawName\" is null";
                let later = "Cannot read the array length because \"value\" is null";
                return Err(Stop::Error(if self.open.len() == 1 { first } else { later }.into()));
            };
            let ends: String = names.iter().map(|(n, _)| format!("</{n}>")).collect();
            let starts: Vec<String> = names.iter().map(|(n, line)| format!(" start tag <{n}> from line {line}")).collect();
            let plural = if names.len() > 1 { "s" } else { "" };
            expected = format!(" - expected end tag{plural} {ends} to close{}, parser stopped on", starts.join(" and"));
        }
        Err(Stop::End(format!("no more data available{expected}{}", self.position())))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(source: &str) -> (Vec<String>, Option<String>) {
        let mut pull = Pull::new(source, false);
        let mut seen = Vec::new();
        loop {
            match pull.next() {
                Err(e) => return (seen, Some(e)),
                Ok(Event::EndDocument) => return (seen, None),
                Ok(Event::StartTag) => seen.push(format!("<{}", pull.name().unwrap_or_default())),
                Ok(Event::EndTag) => seen.push(format!("/{}", pull.name().unwrap_or_default())),
                Ok(_) => seen.push(pull.text()),
            }
        }
    }

    #[test]
    fn events_and_text() {
        let (seen, error) = read("<?xml version='1.0'?><!DOCTYPE a [<!x>]><a>1<!-- c -->2&amp;&#65;<b/><![CDATA[<]]>\r\nx</a>\n<?p q?>");
        assert_eq!(seen, ["<a", "12&A", "<b", "/b", "<\nx", "/a"]);
        assert_eq!(error, None);
    }

    #[test]
    fn values_of_attributes() {
        let mut pull = Pull::new("<a xmlns='u' xmlns:p='v' b='1\r\n2&lt;' p:b=\"x\"/>", false);
        pull.next().unwrap();
        assert_eq!((pull.namespace(), pull.attribute("b"), pull.depth()), (Some("u"), Some("1 2<"), 1));
    }

    #[test]
    fn messages_quote_what_was_read() {
        let error = |source| read(source).1.unwrap_or_default();
        assert_eq!(
            error("<a>&nope;</a>"),
            "could not resolve entity named 'nope' (position: START_TAG seen <a>&nope;... @1:9) "
        );
        assert_eq!(
            error("<a>\n <b></c></a>"),
            "end tag name </c> must be the same as start tag <b> from line 2 (position: START_TAG seen <a>\\n <b></c>... @2:9) "
        );
        assert_eq!(error("<a/><b/>"), "start tag not allowed in epilog but got b (position: END_TAG seen <a/><b... @1:6) ");
        assert_eq!(
            error("<a><b>"),
            "no more data available - expected end tags </b></a> to close start tag <b> from line 1 and start tag <a> from line 1, parser stopped on START_TAG seen <a><b>... @1:6"
        );
    }
}
