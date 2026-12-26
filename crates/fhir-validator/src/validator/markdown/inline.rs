//! What is within the lines of a block: emphasis, links, code, HTML and line breaks.

use super::links::{entity, entity_name, target, Links, Target};
use super::punctuation::is_punctuation;
use super::scanner::{is_space, Scanner, END};
use super::tree::{Kind, Tree};
use crate::budget::{look, look_for};
use std::collections::HashMap;

/// An open bracket that may start a link or image.
struct Bracket {
    node: usize,
    is_image: bool,
    /// Where its text starts.
    start: usize,
    /// The marks for emphasis before it.
    marks: Option<usize>,
    /// Another bracket opened after it.
    has_bracket: bool,
}

/// A run of `*` or `_`, with a text for each. Runs refer to each other by index.
struct Marks {
    nodes: Vec<usize>,
    mark: char,
    original_length: usize,
    can_open: bool,
    can_close: bool,
    previous: Option<usize>,
    next: Option<usize>,
}

struct Parser<'a> {
    tree: &'a mut Tree,
    block: usize,
    links: &'a Links,
    s: Scanner<'a>,
    brackets: Vec<Bracket>,
    /// So many of the brackets, the first ones, have a link in them. They can only be images, as links cannot be within links.
    with_link: usize,
    marks: Vec<Marks>,
    last_marks: Option<usize>,
    /// What was looked for up to the end of the text and is not there, so that nobody needs to look again further on.
    absent: Absent,
}

#[derive(Default)]
struct Absent {
    /// Where the last run of so many backticks starts, once somebody has asked.
    ticks: Option<HashMap<usize, usize>>,
    /// The ends of instructions, CDATA sections and declarations.
    instruction: bool,
    data: bool,
    declaration: bool,
}

pub fn parse(tree: &mut Tree, block: usize, text: &str, links: &Links) {
    let text: Vec<char> = text.chars().collect();
    let s = Scanner::new(&text);
    let mut p = Parser { tree, block, links, s, brackets: Vec::new(), with_link: 0, marks: Vec::new(), last_marks: None, absent: Absent::default() };
    while p.s.has_next() {
        p.next();
    }
    p.emphasis(None);
}

fn is_special(c: char) -> bool {
    matches!(c, '[' | ']' | '!' | '\n' | '\\' | '`' | '&' | '<' | '*' | '_')
}

impl Parser<'_> {
    fn add(&mut self, kind: Kind) -> usize {
        let node = self.tree.add(kind);
        self.tree.append(self.block, node);
        node
    }

    fn add_text(&mut self, text: impl Into<String>) -> usize {
        self.add(Kind::Text(text.into()))
    }

    fn next(&mut self) {
        let start = self.s.at;
        let kind = match self.s.peek() {
            '[' => {
                self.s.skip();
                return self.open_bracket("[", false);
            }
            '!' => {
                self.s.skip();
                if self.s.take('[') {
                    return self.open_bracket("![", true);
                }
                Some(Kind::Text("!".into()))
            }
            ']' => return self.close_bracket(),
            '\n' => {
                self.s.skip();
                Some(Kind::LineBreak)
            }
            '\\' => Some(self.escape()),
            '`' => Some(self.code()),
            '&' => {
                self.s.skip();
                let rest = &self.s.text[self.s.at..];
                entity_name(rest).map(|length| {
                    let name: String = rest[..length].iter().collect();
                    self.s.at += length + 1;
                    Kind::Text(entity(&name).unwrap_or_else(|| format!("&{name};")))
                })
            }
            '<' => self.autolink().or_else(|| {
                self.s.at = html(self.s.text, start, &mut self.absent)?;
                Some(Kind::Html(self.s.since(start)))
            }),
            c @ ('*' | '_') => return self.marks(c),
            _ => None,
        };
        let kind = kind.unwrap_or_else(|| {
            self.s.at = start;
            self.text()
        });
        let is_link = matches!(kind, Kind::Link(..));
        let node = self.add(kind);
        if is_link {
            let text = self.s.text[start + 1..self.s.at - 1].iter().collect();
            let text = self.tree.add(Kind::Text(text));
            self.tree.append(node, text);
        }
    }

    /// Text up to the next character that may mean something. Spaces at the end of lines do not count.
    fn text(&mut self) -> Kind {
        let start = self.s.at;
        self.s.skip();
        self.s.skip_while(|c| !is_special(c));
        let text = self.s.since(start);
        Kind::Text(match self.s.peek() {
            '\n' => text.trim_end_matches(' ').to_string(),
            END => text.trim_end_matches([' ', '\t']).to_string(),
            _ => text,
        })
    }

    fn escape(&mut self) -> Kind {
        self.s.skip();
        match self.s.peek() {
            '\n' => {
                self.s.skip();
                Kind::LineBreak
            }
            c if c.is_ascii_punctuation() => {
                self.s.skip();
                Kind::Text(c.to_string())
            }
            _ => Kind::Text("\\".into()),
        }
    }

    fn code(&mut self) -> Kind {
        let is_tick = |c| c == '`';
        let start = self.s.at;
        let ticks = self.s.skip_while(is_tick);
        let content = self.s.at;
        let last = self.absent.ticks.get_or_insert_with(|| runs(self.s.text)).get(&ticks);
        while last.is_some_and(|last| *last >= content) && self.s.find(is_tick).is_some() {
            let end = self.s.at;
            if self.s.skip_while(is_tick) != ticks {
                continue;
            }
            let code: String = self.s.text[content..end].iter().map(|c| if *c == '\n' { ' ' } else { *c }).collect();
            let inner = code.strip_prefix(' ').and_then(|c| c.strip_suffix(' '));
            let inner = inner.filter(|i| i.contains(|c| c != ' '));
            return Kind::Code(inner.unwrap_or(&code).to_string());
        }
        self.s.at = content;
        Kind::Text(self.s.since(start))
    }

    /// `<scheme:...>` or `<name@host>`
    fn autolink(&mut self) -> Option<Kind> {
        self.s.skip();
        let start = self.s.at;
        // Neither a space nor the start of something else can be in one, so that no text is read twice.
        self.s.find(|c| c == '>' || c == '<' || c <= ' ')?;
        if self.s.peek() != '>' {
            return None;
        }
        let text = self.s.since(start);
        self.s.skip();
        let scheme = text.split_once(':').filter(|(scheme, _)| {
            (2..=32).contains(&scheme.len())
                && scheme.starts_with(|c: char| c.is_ascii_alphabetic())
                && scheme.bytes().all(|b| b.is_ascii_alphanumeric() || b"+.-".contains(&b))
        });
        let label = |l: &str| {
            (1..=63).contains(&l.len())
                && !l.starts_with('-')
                && !l.ends_with('-')
                && l.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
        };
        let mail = text.split_once('@').filter(|(name, host)| {
            !name.is_empty()
                && name.bytes().all(|b| b.is_ascii_alphanumeric() || b".!#$%&'*+/=?^_`{|}~-".contains(&b))
                && host.split('.').all(label)
        });
        match (scheme, mail) {
            (Some(_), _) => Some(Kind::Link(text, None)),
            (None, Some(_)) => Some(Kind::Link(format!("mailto:{text}"), None)),
            (None, None) => None,
        }
    }

    fn open_bracket(&mut self, text: &str, is_image: bool) {
        let node = self.add_text(text);
        if let Some(last) = self.brackets.last_mut() {
            last.has_bracket = true;
        }
        let (start, marks) = (self.s.at, self.last_marks);
        self.brackets.push(Bracket { node, is_image, start, marks, has_bracket: false });
    }

    fn close_bracket(&mut self) {
        let end = self.s.at;
        self.s.skip();
        let after = self.s.at;
        let bracket = self.brackets.pop();
        let is_free = self.brackets.len() >= self.with_link;
        self.with_link = self.with_link.min(self.brackets.len());
        let bracket = bracket.filter(|b| b.is_image || is_free);
        let link = bracket.and_then(|b| Some((self.link_target(&b, end)?, b)));
        let Some(((address, title), bracket)) = link else {
            self.s.at = after;
            self.add_text("]");
            return;
        };
        let link = self.tree.add(Kind::Link(address, title));
        while let Some(node) = self.tree.next(bracket.node) {
            self.tree.append(link, node);
        }
        self.tree.append(self.block, link);
        self.emphasis(bracket.marks);
        self.tree.unlink(bracket.node);
        if !bracket.is_image {
            self.with_link = self.brackets.len();
        }
    }

    /// Where a link goes: to what follows in parentheses, or to a definition.
    fn link_target(&mut self, bracket: &Bracket, end: usize) -> Option<Target> {
        let after = self.s.at;
        if self.s.take('(') {
            self.s.skip_space();
            if let Some(address) = self.s.link_address() {
                let title = if self.s.skip_space() > 0 { self.s.link_title() } else { None };
                self.s.skip_space();
                if self.s.take(')') {
                    return Some(target(address, title));
                }
            }
            self.s.at = after;
        }
        let mut label = None;
        if self.s.take('[') {
            let start = self.s.at;
            if self.s.link_label() {
                let text = self.s.since(start);
                label = Some(text).filter(|t| self.s.take(']') && t.encode_utf16().count() <= 999);
            }
        }
        if label.is_none() {
            self.s.at = after;
        }
        if label.as_ref().is_none_or(|l| l.is_empty()) && !bracket.has_bracket {
            label = Some(self.s.text[bracket.start..end].iter().collect());
        }
        let found = self.links.get(&label?).cloned();
        look_for(found.as_ref().map_or(0, |(address, title)| address.len() + title.as_ref().map_or(0, String::len)));
        found
    }

    fn marks(&mut self, mark: char) {
        let start = self.s.at;
        let before = start.checked_sub(1).map(|i| self.s.text[i]);
        let length = self.s.skip_while(|c| c == mark);
        let after = self.s.text.get(self.s.at).copied();
        let is_mark = |c: Option<char>| c.is_none_or(is_punctuation);
        let is_white = |c: Option<char>| c.is_none_or(|c| matches!(c, '\t' | '\n' | '\u{c}' | '\r') || is_separator(c));
        let is_left = !is_white(after) && (!is_mark(after) || is_white(before) || is_mark(before));
        let is_right = !is_white(before) && (!is_mark(before) || is_white(after) || is_mark(after));
        let (can_open, can_close) = match mark {
            '_' => (is_left && (!is_right || is_mark(before)), is_right && (!is_left || is_mark(after))),
            _ => (is_left, is_right),
        };
        let nodes = (0..length).map(|_| self.add_text(mark)).collect();
        let previous = self.last_marks;
        let marks = Marks { nodes, mark, original_length: length, can_open, can_close, previous, next: None };
        self.marks.push(marks);
        let i = self.marks.len() - 1;
        previous.into_iter().for_each(|p| self.marks[p].next = Some(i));
        self.last_marks = Some(i);
    }

    /// Finds emphasis among the marks after `bottom`.
    fn emphasis(&mut self, bottom: Option<usize>) {
        // Below these, nothing opens emphasis with the mark.
        let mut bottoms = [('*', None), ('_', None)];
        let mut closer = self.last_marks;
        while let Some(c) = closer.filter(|c| self.marks[*c].previous != bottom) {
            look();
            closer = self.marks[c].previous;
        }
        while let Some(c) = closer {
            look();
            let mark = self.marks[c].mark;
            if !self.marks[c].can_close {
                closer = self.marks[c].next;
                continue;
            }
            let lowest = bottoms.iter_mut().find(|b| b.0 == mark).map(|b| &mut b.1).expect("both marks are there");
            let mut opener = self.marks[c].previous.filter(|o| Some(*o) != bottom && Some(*o) != *lowest);
            let mut used = 0;
            let mut has_candidate = false;
            while let Some(o) = opener {
                look();
                if self.marks[o].can_open && self.marks[o].mark == mark {
                    has_candidate = true;
                    used = self.used(o, c);
                    if used > 0 {
                        break;
                    }
                }
                opener = self.marks[o].previous.filter(|o| Some(*o) != bottom && Some(*o) != *lowest);
            }
            let Some(o) = opener else {
                if !has_candidate {
                    *lowest = self.marks[c].previous;
                    if !self.marks[c].can_open {
                        self.remove(c);
                    }
                }
                closer = self.marks[c].next;
                continue;
            };
            self.enclose(o, c, used);
            while let Some(between) = self.marks[c].previous.filter(|p| *p != o) {
                self.remove(between);
            }
            if self.marks[o].nodes.is_empty() {
                self.remove(o);
            }
            if self.marks[c].nodes.is_empty() {
                closer = self.marks[c].next;
                self.remove(c);
            }
        }
        while let Some(last) = self.last_marks.filter(|l| Some(*l) != bottom) {
            self.remove(last);
        }
    }

    /// How many marks two runs have for each other.
    fn used(&self, opener: usize, closer: usize) -> usize {
        let (o, c) = (&self.marks[opener], &self.marks[closer]);
        let is_of_three = |m: &Marks| m.original_length % 3 == 0;
        let is_ambiguous = o.can_close || c.can_open;
        if is_ambiguous && !is_of_three(c) && (o.original_length + c.original_length) % 3 == 0 {
            0
        } else if o.nodes.len() >= 2 && c.nodes.len() >= 2 {
            2
        } else {
            1
        }
    }

    /// Makes emphasis of what is between two runs, and takes the marks for it away.
    fn enclose(&mut self, opener: usize, closer: usize, count: usize) {
        let (Some(start), Some(end)) = (self.marks[opener].nodes.last().copied(), self.marks[closer].nodes.first().copied())
        else {
            return;
        };
        let emphasis = self.tree.add(Kind::Emphasis);
        while let Some(node) = self.tree.next(start).filter(|n| *n != end) {
            self.tree.append(emphasis, node);
        }
        self.tree.insert_after(start, emphasis);
        let keep = self.marks[opener].nodes.len() - count;
        let taken = self.marks[opener].nodes.split_off(keep);
        let also = self.marks[closer].nodes.drain(..count);
        taken.into_iter().chain(also).for_each(|n| self.tree.unlink(n));
    }

    /// Takes a run out of the list. What is left of it stays as text.
    fn remove(&mut self, i: usize) {
        let Marks { previous, next, .. } = self.marks[i];
        previous.into_iter().for_each(|p| self.marks[p].next = next);
        match next {
            Some(n) => self.marks[n].previous = previous,
            None => self.last_marks = previous,
        }
    }
}

/// Unicode's space separators
fn is_separator(c: char) -> bool {
    matches!(c, ' ' | '\u{a0}' | '\u{1680}' | '\u{2000}'..='\u{200a}' | '\u{202f}' | '\u{205f}' | '\u{3000}')
}

/// Where the last run of backticks of each length starts.
fn runs(text: &[char]) -> HashMap<usize, usize> {
    let mut s = Scanner::new(text);
    let mut last = HashMap::new();
    while s.find(|c| c == '`').is_some() {
        let start = s.at;
        last.insert(s.skip_while(|c| c == '`'), start);
    }
    last
}

/// The end of the HTML that starts here.
fn html(text: &[char], start: usize, absent: &mut Absent) -> Option<usize> {
    let mut s = Scanner { text, at: start + 1 };
    match (s.peek(), text.get(start + 2).copied().unwrap_or(END)) {
        ('?', _) if absent.instruction => None,
        ('?', _) => {
            // Something has to be between question marks.
            s.skip();
            loop {
                let distance = s.find(|c| c == '?');
                absent.instruction = distance.is_none();
                distance.filter(|n| *n > 0)?;
                s.skip();
                if s.take('>') {
                    return Some(s.at);
                }
            }
        }
        ('!', '-') => {
            if !s.take_all("!--") || s.peek() == '>' || s.take_all("->") {
                return None;
            }
            loop {
                s.find(|c| c == '-')?;
                if s.take_all("--") {
                    return s.take('>').then_some(s.at);
                }
                s.skip();
            }
        }
        ('!', '[') => {
            if absent.data || !s.take_all("![CDATA[") {
                return None;
            }
            loop {
                absent.data = s.find(|c| c == ']').is_none();
                if absent.data {
                    return None;
                }
                if s.take_all("]]>") {
                    return Some(s.at);
                }
                s.skip();
            }
        }
        ('!', c) if c.is_ascii_alphabetic() => {
            s.skip();
            s.skip_while(|c| c.is_ascii_alphabetic());
            if s.skip_space() == 0 || absent.declaration {
                return None;
            }
            absent.declaration = s.find(|c| c == '>').is_none();
            (!absent.declaration).then_some(s.at + 1)
        }
        _ => tag(text, start),
    }
}

/// The end of the HTML tag that starts here.
pub fn tag(text: &[char], start: usize) -> Option<usize> {
    let mut s = Scanner { text, at: start + 1 };
    let is_closing = s.take('/');
    if !s.peek().is_ascii_alphabetic() {
        return None;
    }
    s.skip_while(|c| c.is_ascii_alphanumeric() || c == '-');
    let mut has_space = s.skip_space() > 0;
    if is_closing {
        return s.take('>').then_some(s.at);
    }
    while has_space && s.skip_while(|c| c.is_ascii_alphabetic() || matches!(c, '_' | ':')) > 0 {
        s.skip_while(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | ':' | '.' | '-'));
        has_space = s.skip_space() > 0;
        if !s.take('=') {
            continue;
        }
        s.skip_space();
        match s.peek() {
            quote @ ('"' | '\'') => {
                s.skip();
                s.find(|c| c == quote)?;
                s.skip();
            }
            _ => {
                let is_end = |c| is_space(c) || matches!(c, '"' | '\'' | '=' | '<' | '>' | '`');
                s.find(is_end).filter(|n| *n > 0)?;
            }
        }
        has_space = s.skip_space() > 0;
    }
    s.take('/');
    s.take('>').then_some(s.at)
}
