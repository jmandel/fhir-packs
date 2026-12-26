//! Link definitions, as `[label]: address "title"`, at the start of paragraphs.

use crate::characters::JavaText;
use super::scanner::{title_end, Scanner};
use std::collections::HashMap;

#[derive(Default)]
enum State {
    #[default]
    Start,
    Label,
    Address,
    TitleStart,
    /// A title that ends with this character.
    Title(char),
    /// No definition can follow.
    Text,
}

/// Reads the lines of a paragraph, and takes the definitions out of them.
#[derive(Default)]
pub struct Definitions {
    /// The lines that belong to no definition so far.
    pub lines: Vec<String>,
    state: State,
    label: String,
    address: String,
    title: Option<String>,
    /// What was read makes a definition already. A title may still come.
    is_valid: bool,
    found: Vec<(String, Target)>,
}

/// The address and title of a link.
pub type Target = (String, Option<String>);

impl Definitions {
    pub fn line(&mut self, line: String) {
        let text: Vec<char> = line.chars().collect();
        self.lines.push(line);
        let mut s = Scanner::new(&text);
        while s.has_next() && !matches!(self.state, State::Text) {
            let goes_on = match self.state {
                State::Start => self.start(&mut s),
                State::Label => self.label(&mut s),
                State::Address => self.address(&mut s),
                State::TitleStart => self.title_start(&mut s),
                State::Title(end) => self.title(&mut s, end),
                State::Text => false,
            };
            if !goes_on {
                self.state = State::Text;
            }
        }
    }

    fn start(&mut self, s: &mut Scanner) -> bool {
        s.skip_space();
        if !s.take('[') {
            return false;
        }
        self.state = State::Label;
        self.label = String::from(if s.has_next() { "" } else { "\n" });
        true
    }

    fn label(&mut self, s: &mut Scanner) -> bool {
        let start = s.at;
        if !s.link_label() {
            return false;
        }
        self.label += &s.since(start);
        if !s.has_next() {
            self.label.push('\n');
            return true;
        }
        s.skip();
        if !s.take(':') || self.label.encode_utf16().count() > 999 || normalized(&self.label).is_empty() {
            return false;
        }
        self.state = State::Address;
        s.skip_space();
        true
    }

    fn address(&mut self, s: &mut Scanner) -> bool {
        s.skip_space();
        let Some(address) = s.link_address() else { return false };
        self.address = address;
        let has_space = s.skip_space() > 0;
        if !s.has_next() {
            self.is_valid = true;
            self.lines.clear();
        } else if !has_space {
            return false;
        }
        self.state = State::TitleStart;
        true
    }

    fn title_start(&mut self, s: &mut Scanner) -> bool {
        s.skip_space();
        match title_end(s.peek()) {
            Some(end) => {
                self.state = State::Title(end);
                s.skip();
                self.title = Some(String::from(if s.has_next() { "" } else { "\n" }));
            }
            None => {
                self.finish();
                self.state = State::Start;
            }
        }
        true
    }

    fn title(&mut self, s: &mut Scanner, end: char) -> bool {
        let start = s.at;
        if !s.link_title_content(end) {
            return false;
        }
        let title = self.title.get_or_insert_default();
        *title += &s.since(start);
        if !s.has_next() {
            title.push('\n');
            return true;
        }
        s.skip();
        s.skip_space();
        if s.has_next() {
            return false;
        }
        self.is_valid = true;
        self.finish();
        self.lines.clear();
        self.state = State::Start;
        true
    }

    fn finish(&mut self) {
        if !std::mem::take(&mut self.is_valid) {
            return;
        }
        let target = (unescape(&std::mem::take(&mut self.address)), self.title.take().map(|t| unescape(&t)));
        self.found.push((std::mem::take(&mut self.label), target));
    }

    /// The definitions by label, and the lines that are left, when the paragraph ends.
    pub fn end(mut self) -> (Vec<(String, Target)>, Vec<String>) {
        self.finish();
        (self.found, self.lines)
    }
}

/// The definitions of a document by their labels. The first of each label counts.
#[derive(Default)]
pub struct Links(HashMap<String, Target>);

impl Links {
    pub fn add(&mut self, label: &str, target: Target) {
        self.0.entry(normalized(label)).or_insert(target);
    }

    pub fn get(&self, label: &str) -> Option<&Target> {
        self.0.get(&normalized(label))
    }
}

fn normalized(label: &str) -> String {
    let label = label.java_trim().to_lowercase().to_uppercase();
    label.split([' ', '\t', '\r', '\n']).filter(|w| !w.is_empty()).collect::<Vec<_>>().join(" ")
}

/// What an entity stands for: `name` is what is between `&` and `;`.
pub fn entity(name: &str) -> Option<String> {
    let Some(number) = name.strip_prefix('#') else {
        return crate::xhtml::entities().get(name).cloned();
    };
    let code = match number.strip_prefix(['x', 'X']) {
        Some(hex) => u32::from_str_radix(hex, 16),
        None => number.parse(),
    };
    let c = match code {
        Ok(0) | Err(_) => '\u{fffd}',
        // Half of a pair, which Java writes as a question mark.
        Ok(0xd800..=0xdfff) => '?',
        Ok(n) => char::from_u32(n).unwrap_or('\u{fffd}'),
    };
    Some(c.to_string())
}

/// The length of an entity's name, if one that is well formed starts after `&`.
pub fn entity_name(s: &[char]) -> Option<usize> {
    let count = |from: usize, fits: fn(&char) -> bool| s[from..].iter().take_while(|c| fits(c)).count();
    let (start, length, longest) = match s {
        ['#', 'x' | 'X', ..] => (2, count(2, char::is_ascii_hexdigit), 6),
        ['#', ..] => (1, count(1, char::is_ascii_digit), 7),
        [c, ..] if c.is_ascii_alphabetic() => (0, count(0, char::is_ascii_alphanumeric), usize::MAX),
        _ => return None,
    };
    let end = start + length;
    ((1..=longest).contains(&length) && s.get(end) == Some(&';')).then_some(end)
}

/// Resolves escapes and entities in an address or title.
fn unescape(s: &str) -> String {
    let chars: Vec<char> = s.chars().collect();
    let mut out = String::new();
    let mut i = 0;
    while let Some(c) = chars.get(i) {
        i += 1;
        let rest = &chars[i..];
        match c {
            '\\' if rest.first().is_some_and(char::is_ascii_punctuation) => {
                out.push(rest[0]);
                i += 1;
            }
            '&' => {
                let known = entity_name(rest).and_then(|n| Some((n, entity(&rest[..n].iter().collect::<String>())?)));
                match known {
                    Some((length, text)) => {
                        out += &text;
                        i += length + 1;
                    }
                    None => out.push('&'),
                }
            }
            c => out.push(*c),
        }
    }
    out
}

/// The target of a link that has it with it.
pub fn target(address: String, title: Option<String>) -> Target {
    (unescape(&address), title.map(|t| unescape(&t)))
}
