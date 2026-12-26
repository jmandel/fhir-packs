//! Writes a document as text without markup, with single spaces for line breaks.

use super::scanner::is_space;
use crate::budget::{look, look_for};
use super::tree::{Kind, Tree};

struct Writer<'a> {
    tree: &'a Tree,
    out: String,
    /// Of the lists that are open: the number of the next item, if they have numbers, and what follows it.
    lists: Vec<(Option<u32>, char)>,
}

pub fn write(tree: &Tree) -> String {
    let mut w = Writer { tree, out: String::new(), lists: Vec::new() };
    let mut n = Tree::ROOT;
    loop {
        w.enter(n);
        if let Some(first) = tree.first(n) {
            n = first;
            continue;
        }
        w.leave(n);
        while tree.next(n).is_none() {
            match tree.parent(n) {
                Some(parent) => n = parent,
                None => return w.out,
            }
            w.leave(n);
        }
        n = tree.next(n).expect("just seen");
    }
}

impl Writer<'_> {
    /// Adds a character unless the text is empty or already ends with it.
    fn once(&mut self, c: char) {
        if !self.out.is_empty() && !self.out.ends_with(c) {
            self.out.push(c);
        }
    }

    fn stripped(&mut self, s: &str) {
        let mut after_space = false;
        for c in s.chars() {
            if !is_space(c) {
                self.out.push(c);
            } else if !after_space {
                self.out.push(' ');
            }
            after_space = is_space(c);
        }
    }

    fn end(&mut self, n: usize) {
        if self.tree.next(n).is_some() {
            self.once(' ');
        }
    }

    fn enter(&mut self, n: usize) {
        look();
        match self.tree.kind(n) {
            Kind::Quote => self.out.push('\u{ab}'),
            Kind::List(start, mark) => {
                if !self.lists.is_empty() {
                    self.once(' ');
                }
                self.lists.push((*start, *mark));
            }
            Kind::Item => {
                if let Some((Some(number), mark)) = self.lists.last_mut() {
                    self.out += &format!("{number}{mark} ");
                    *number += 1;
                }
            }
            Kind::Row => self.once('\n'),
            Kind::Text(s) | Kind::Html(s) | Kind::HtmlBlock(s) => self.stripped(s),
            Kind::Code(s) => self.out += &format!("\"{s}\""),
            Kind::CodeBlock(s) => {
                self.stripped(s);
                self.end(n);
            }
            Kind::Break | Kind::LineBreak => self.end(n),
            Kind::Link(..) if self.tree.first(n).is_some() => self.out.push('"'),
            _ => {}
        }
    }

    fn leave(&mut self, n: usize) {
        match self.tree.kind(n) {
            Kind::Heading => {
                self.out.push(':');
                self.end(n);
            }
            Kind::Paragraph if self.tree.parent(n) == Some(Tree::ROOT) => self.end(n),
            Kind::Quote => {
                self.out.push('\u{bb}');
                self.end(n);
            }
            Kind::List(..) => {
                self.end(n);
                self.lists.pop();
            }
            Kind::Item => self.end(n),
            Kind::Table if self.tree.next(n).is_some() => self.out.push('\n'),
            Kind::Row => self.once('\n'),
            Kind::Cell if self.tree.next(n).is_some() => {
                self.out.push('|');
                self.once(' ');
            }
            Kind::Link(address, title) => self.target(n, address, title.as_deref()),
            _ => {}
        }
    }

    /// Address and title of a link, in parentheses if it has a text.
    fn target(&mut self, n: usize, address: &str, title: Option<&str>) {
        look_for(address.len() + title.map_or(0, str::len));
        let title = title.filter(|t| *t != address);
        let has_text = self.tree.first(n).is_some();
        let has_target = title.is_some() || !address.is_empty();
        if has_text {
            self.out.push('"');
            if has_target {
                self.once(' ');
                self.out.push('(');
            }
        }
        if let Some(title) = title {
            self.out += title;
            if !address.is_empty() {
                self.once(':');
                self.once(' ');
            }
        }
        self.out += address;
        if has_text && has_target {
            self.out.push(')');
        }
    }
}
