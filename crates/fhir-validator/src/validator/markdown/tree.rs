//! The document as a tree. Nodes refer to each other by index, since emphasis and links move their content
//! after it was added.

use crate::budget::{look, push};

pub enum Kind {
    Document,
    Quote,
    /// The number of its first item, if it has numbers, and the character after the number, or the bullet.
    List(Option<u32>, char),
    Item,
    Heading,
    Paragraph,
    /// Of a link. The library keeps it as a block before the paragraph it was in.
    Definition,
    Break,
    /// Fenced or indented.
    CodeBlock(String),
    HtmlBlock(String),
    Table,
    TableHead,
    TableBody,
    Row,
    Cell,
    Text(String),
    Code(String),
    Html(String),
    LineBreak,
    /// A link or image, with its address and title.
    Link(String, Option<String>),
    Emphasis,
}

struct Node {
    kind: Kind,
    parent: Option<usize>,
    first: Option<usize>,
    last: Option<usize>,
    previous: Option<usize>,
    next: Option<usize>,
}

/// The first node is the document.
pub struct Tree(Vec<Node>);

impl Tree {
    pub const ROOT: usize = 0;

    pub fn new() -> Self {
        let mut tree = Tree(Vec::new());
        tree.add(Kind::Document);
        tree
    }

    /// A node without a place.
    pub fn add(&mut self, kind: Kind) -> usize {
        push(&mut self.0, Node { kind, parent: None, first: None, last: None, previous: None, next: None });
        self.0.len() - 1
    }

    pub fn kind(&self, n: usize) -> &Kind {
        &self.0[n].kind
    }

    pub fn kind_mut(&mut self, n: usize) -> &mut Kind {
        &mut self.0[n].kind
    }

    pub fn parent(&self, n: usize) -> Option<usize> {
        self.0[n].parent
    }

    pub fn first(&self, n: usize) -> Option<usize> {
        self.0[n].first
    }

    pub fn next(&self, n: usize) -> Option<usize> {
        self.0[n].next
    }

    pub fn unlink(&mut self, n: usize) {
        let Node { parent, previous, next, .. } = self.0[n];
        match previous {
            Some(p) => self.0[p].next = next,
            None => parent.into_iter().for_each(|p| self.0[p].first = next),
        }
        match next {
            Some(x) => self.0[x].previous = previous,
            None => parent.into_iter().for_each(|p| self.0[p].last = previous),
        }
        let node = &mut self.0[n];
        (node.parent, node.previous, node.next) = (None, None, None);
    }

    pub fn append(&mut self, parent: usize, n: usize) {
        look();
        self.unlink(n);
        let last = self.0[parent].last.replace(n);
        match last {
            Some(l) => self.0[l].next = Some(n),
            None => self.0[parent].first = Some(n),
        }
        (self.0[n].parent, self.0[n].previous) = (Some(parent), last);
    }

    pub fn insert_before(&mut self, n: usize, new: usize) {
        self.unlink(new);
        let Node { parent, previous, .. } = self.0[n];
        match previous {
            Some(p) => self.0[p].next = Some(new),
            None => parent.into_iter().for_each(|p| self.0[p].first = Some(new)),
        }
        let node = &mut self.0[new];
        (node.parent, node.previous, node.next) = (parent, previous, Some(n));
        self.0[n].previous = Some(new);
    }

    pub fn insert_after(&mut self, n: usize, new: usize) {
        self.unlink(new);
        let Node { parent, next, .. } = self.0[n];
        match next {
            Some(x) => self.0[x].previous = Some(new),
            None => parent.into_iter().for_each(|p| self.0[p].last = Some(new)),
        }
        let node = &mut self.0[new];
        (node.parent, node.previous, node.next) = (parent, Some(n), next);
        self.0[n].next = Some(new);
    }

    /// Joins texts that are next to each other.
    pub fn merge_texts(&mut self) {
        for n in 0..self.0.len() {
            let previous = self.0[n].previous;
            if matches!(self.0[n].kind, Kind::Text(_)) && !previous.is_some_and(|p| matches!(self.0[p].kind, Kind::Text(_))) {
                while let Some(next) = self.0[n].next {
                    let Kind::Text(more) = &mut self.0[next].kind else { break };
                    let more = std::mem::take(more);
                    self.unlink(next);
                    if let Kind::Text(text) = &mut self.0[n].kind {
                        *text += &more;
                    }
                }
            }
        }
    }

    /// All nodes, each before those in it.
    pub fn in_order(&self) -> impl Iterator<Item = usize> + '_ {
        let after = |mut n: usize| loop {
            match (self.next(n), self.parent(n)) {
                (Some(next), _) => return Some(next),
                (None, Some(parent)) => n = parent,
                (None, None) => return None,
            }
        };
        std::iter::successors(Some(Self::ROOT), move |n| self.first(*n).or_else(|| after(*n)))
    }
}
