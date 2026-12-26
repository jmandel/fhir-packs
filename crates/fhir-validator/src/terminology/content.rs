//! What a definition says, as a short key. The URL and version of a value set do not tell what is in it: the content that is
//! validated may have another one of the same name.

use crate::json::{Kind, Node};
use crate::terminology::model::{Canonical, ValueSet};
use sha2::{Digest as _, Sha256};
use std::sync::Arc;

pub type Digest = [u8; 32];

/// Each part is written so that no other one, nor two of them, give the same bytes.
#[derive(Default)]
struct Writer(Sha256);

impl Writer {
    fn text(&mut self, kind: u8, text: &str) {
        self.0.update([kind]);
        self.0.update((text.len() as u64).to_le_bytes());
        self.0.update(text.as_bytes());
    }

    fn optional(&mut self, text: Option<&str>) {
        match text {
            Some(t) => self.text(b's', t),
            None => self.0.update(b"-"),
        }
    }

    /// Its position in the text and its comments do not count.
    fn node(&mut self, n: &Node) {
        match &n.kind {
            Kind::Object(o) => {
                self.0.update(b"{");
                for p in &o.props {
                    self.text(b'"', &p.name);
                    self.node(&p.value);
                }
                self.0.update(b"}");
            }
            Kind::Array(a) => self.list(&a.items),
            Kind::String(s) => self.text(b's', s),
            Kind::Number(s) => self.text(b'n', s),
            Kind::Boolean(b) => self.0.update(if *b { b"t" } else { b"f" }),
            Kind::Null => self.0.update(b"0"),
        }
    }

    fn list(&mut self, items: &[Node]) {
        self.0.update(b"[");
        items.iter().for_each(|i| self.node(i));
        self.0.update(b"]");
    }

    fn finish(self) -> Digest {
        self.0.finalize().into()
    }
}

pub fn of_node(n: &Node) -> Digest {
    let mut w = Writer::default();
    w.node(n);
    w.finish()
}

/// Of all in a value set, and around it, that an answer about it may depend on.
pub(super) fn of_value_set(vs: &ValueSet) -> Digest {
    let mut w = Writer::default();
    w.node(&vs.node);
    w.optional(vs.meta.package.as_ref().map(|p| p.vid()).as_deref());
    w.optional(vs.contained_as.as_deref());
    // It may refer to what is contained beside it.
    w.list(vs.container.as_ref().map_or(&[][..], |c| c.list("contained")));
    w.finish()
}

/// What an answer about these depends on, or nothing if there are none. `source` is what refers to the value set, and `containers` have the code systems that it names as contained ones.
pub(super) fn of_question(vs: Option<&ValueSet>, source: Option<&Canonical>, containers: Option<&[Arc<Node>]>) -> Option<Digest> {
    if vs.is_none() && source.is_none() {
        return None;
    }
    let mut w = Writer::default();
    if let Some(vs) = vs {
        w.0.update(vs.digest());
        if vs.names_contained_systems() {
            w.0.update(if containers.is_some() { b"c" } else { b"-" });
            containers.unwrap_or_default().iter().for_each(|c| w.list(c.list("contained")));
        }
    }
    // Messages about the status of a definition depend on that of the source.
    if let Some(s) = source {
        w.0.update(b"/");
        w.optional(s.status.as_deref());
        w.0.update([s.experimental as u8, s.experimental_is_blank as u8]);
        w.list(&s.extensions);
    }
    Some(w.finish())
}

pub(super) fn of_all<'a>(nodes: impl IntoIterator<Item = &'a Node>) -> Digest {
    let mut w = Writer::default();
    nodes.into_iter().for_each(|n| w.node(n));
    w.finish()
}

/// Of a question that depends on more than what it has said so far.
pub(super) fn of_both(first: Option<&Digest>, more: &Digest) -> Digest {
    let mut w = Writer::default();
    w.0.update(first.map_or(&b"-"[..], |d| d));
    w.0.update(more);
    w.finish()
}

pub fn to_hex(digest: &Digest) -> String {
    digest.iter().map(|b| format!("{b:02x}")).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::json;

    #[test]
    fn only_what_is_said_counts() {
        let of = |s: &str| of_node(&json::parse(s).unwrap());
        assert_eq!(of(r#"{"a":["b",1],"c":true}"#), of("{ \"a\" : [ \"b\",\n 1 ],\n\"c\" : true }"));
        let all = [r#"{"a":"b"}"#, r#"{"a":["b"]}"#, r#"{"a":"b","c":""}"#, r#"{"a":1}"#, r#"{"a":"1"}"#, r#"{"a":[]}"#, r#"{"a":["b",""]}"#, r#"{}"#];
        for (i, a) in all.iter().enumerate() {
            assert!(all[i + 1..].iter().all(|b| of(a) != of(b)), "{a}");
        }
    }
}
