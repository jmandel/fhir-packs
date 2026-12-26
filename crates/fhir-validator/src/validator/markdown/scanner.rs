//! Reading text character by character. All that goes over the text looks at the budget here.

use crate::budget::{look, look_for};

/// What comes after the end. The text itself has no such character.
pub const END: char = '\0';

/// Java's `\s`
pub fn is_space(c: char) -> bool {
    matches!(c, ' ' | '\t'..='\r')
}

pub struct Scanner<'a> {
    pub text: &'a [char],
    pub at: usize,
}

impl<'a> Scanner<'a> {
    pub fn new(text: &'a [char]) -> Self {
        Scanner { text, at: 0 }
    }

    pub fn has_next(&self) -> bool {
        self.at < self.text.len()
    }

    pub fn peek(&self) -> char {
        self.text.get(self.at).copied().unwrap_or(END)
    }

    pub fn skip(&mut self) {
        look();
        self.at = (self.at + 1).min(self.text.len());
    }

    /// Takes a character if it comes next.
    pub fn take(&mut self, c: char) -> bool {
        let is_next = self.has_next() && self.peek() == c;
        self.at += is_next as usize;
        is_next
    }

    pub fn take_all(&mut self, s: &str) -> bool {
        let is_next = s.chars().enumerate().all(|(i, c)| self.text.get(self.at + i) == Some(&c));
        if is_next {
            self.at += s.chars().count();
        }
        is_next
    }

    /// Goes on while the characters fit. Gives their number.
    pub fn skip_while(&mut self, fits: impl Fn(char) -> bool) -> usize {
        let count = self.text[self.at..].iter().take_while(|c| fits(**c)).count();
        self.at += count;
        look_for(count);
        count
    }

    pub fn skip_space(&mut self) -> usize {
        self.skip_while(is_space)
    }

    /// Goes to a character, or to the end if there is none. Gives the distance to it.
    pub fn find(&mut self, fits: impl Fn(char) -> bool) -> Option<usize> {
        let count = self.skip_while(|c| !fits(c));
        self.has_next().then_some(count)
    }

    pub fn since(&self, start: usize) -> String {
        self.text[start..self.at].iter().collect()
    }

    /// Takes a backslash with the character it escapes.
    fn skip_escaped(&mut self) {
        self.skip();
        if self.peek().is_ascii_punctuation() {
            self.skip();
        }
    }

    /// Goes to the end of a link label. Fails if a bracket opens within.
    pub fn link_label(&mut self) -> bool {
        loop {
            match self.peek() {
                '\\' => self.skip_escaped(),
                '[' => return false,
                ']' | END => return true,
                _ => self.skip(),
            }
        }
    }

    /// The address of a link, without angle brackets around it.
    pub fn link_address(&mut self) -> Option<String> {
        if !self.has_next() {
            return None;
        }
        let start = self.at;
        if self.take('<') {
            loop {
                match self.peek() {
                    '\\' => self.skip_escaped(),
                    '\n' | '<' | END => return None,
                    '>' => {
                        let address = self.since(start + 1);
                        self.skip();
                        return Some(address);
                    }
                    _ => self.skip(),
                }
            }
        }
        let mut open = 0;
        loop {
            match self.peek() {
                '\\' if self.has_next() => self.skip_escaped(),
                '(' if open == 32 => return None,
                '(' => {
                    open += 1;
                    self.skip();
                }
                ')' if open == 0 => break,
                ')' => {
                    open -= 1;
                    self.skip();
                }
                _ if !self.has_next() => break,
                c if c == ' ' || c.is_control() => {
                    if self.at == start {
                        return None;
                    }
                    break;
                }
                _ => self.skip(),
            }
        }
        Some(self.since(start))
    }

    /// Goes to the end of a title that ends with `end`, or to the end of the text.
    pub fn link_title_content(&mut self, end: char) -> bool {
        while self.has_next() {
            match self.peek() {
                '\\' => self.skip_escaped(),
                c if c == end => return true,
                '(' if end == ')' => return false,
                _ => self.skip(),
            }
        }
        true
    }

    /// The title of a link, without the characters around it.
    pub fn link_title(&mut self) -> Option<String> {
        let end = title_end(self.peek())?;
        self.skip();
        let start = self.at;
        if !self.link_title_content(end) || !self.has_next() {
            return None;
        }
        let title = self.since(start);
        self.skip();
        Some(title)
    }
}

/// The character that ends a title, by the one that starts it.
pub fn title_end(start: char) -> Option<char> {
    match start {
        '"' | '\'' => Some(start),
        '(' => Some(')'),
        _ => None,
    }
}
