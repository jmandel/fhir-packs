//! XML as Java's `XmlParser` and `XMLWriter` write it.

use super::{definition_of, fields, is_empty};
use crate::json::{Kind, Node};
use crate::xhtml::{self, XhtmlNode, XHTML_NS};
use std::fmt::Write;

const FHIR_NS: &str = "http://hl7.org/fhir";
/// A character that means nothing and that no text may have.
const STAND_IN: &str = "\u{FDD0}";

/// Composes a resource, with an element on each line or without white space.
pub fn compose(resource: &Node, pretty: bool) -> String {
    let mut c = Composer { out: String::from("<?xml version=\"1.0\" encoding=\"UTF-8\"?>"), pretty, depth: 0, is_open: false };
    if pretty {
        c.out.push('\n');
    }
    c.resource(resource, true);
    c.out
}

/// Writes a resource without white space, element by element, for one that takes much memory as a whole. The parts together are
/// what [`compose`] makes of it.
pub struct Parts {
    composer: Composer,
    type_name: &'static str,
}

impl Parts {
    pub fn begin(type_name: &'static str) -> Parts {
        let out = String::from("<?xml version=\"1.0\" encoding=\"UTF-8\"?>");
        let mut composer = Composer { out, pretty: false, depth: 0, is_open: false };
        composer.start(type_name, true);
        Parts { composer, type_name }
    }

    /// The next element. Those of a type have an order.
    pub fn element(&mut self, name: &str, value: &Node) {
        let type_name = super::type_within(self.type_name, name).unwrap_or("Element");
        self.composer.element(name, Some(value), None, type_name);
    }

    /// Generated text whose `div` is given in parts, of which each has whole elements in it, or only tags without content. None
    /// of it is shown if some cannot be read.
    pub fn text(&mut self, parts: impl FnOnce(&mut dyn FnMut(&str)), out: &mut impl FnMut(&str)) {
        let c = &mut self.composer;
        c.enter("text", &[]);
        c.element("status", Some(&crate::tree::string("generated")), None, "code");
        let mut done = Some(Vec::new());
        parts(&mut |part| {
            let Some(all) = &mut done else { return };
            match Composer::anew(part) {
                Some(text) => all.push(text),
                None => done = None,
            }
        });
        out(&self.take());
        match done {
            Some(all) => all.into_iter().for_each(|part| out(&part)),
            None => self.composer.no_text(),
        }
        self.composer.exit("text", true);
    }

    /// What was written since this was asked last.
    pub fn take(&mut self) -> String {
        std::mem::take(&mut self.composer.out)
    }

    pub fn end(mut self) -> String {
        self.composer.exit(self.type_name, true);
        self.composer.out
    }
}

struct Composer {
    out: String,
    pretty: bool,
    depth: usize,
    /// The last start tag has no `>` yet.
    is_open: bool,
}

fn escape(s: &str, out: &mut String) {
    for c in s.chars() {
        match c {
            '&' => *out += "&amp;",
            '"' => *out += "&quot;",
            '<' => *out += "&lt;",
            '>' => *out += "&gt;",
            c => out.push(c),
        }
    }
}

/// The text of a primitive value.
fn text(node: &Node) -> Option<&str> {
    match &node.kind {
        Kind::String(s) => Some(s),
        Kind::Number(n) => Some(n),
        Kind::Boolean(b) => Some(if *b { "true" } else { "false" }),
        _ => None,
    }
}

impl Composer {
    fn line(&mut self) {
        if self.pretty {
            self.out.push('\n');
            self.out.extend(std::iter::repeat_n("  ", self.depth));
        }
    }

    fn close_tag(&mut self) {
        if self.is_open {
            self.out.push('>');
            self.is_open = false;
        }
    }

    fn enter(&mut self, name: &str, attributes: &[(&str, &str)]) {
        self.close_tag();
        self.line();
        let _ = write!(self.out, "<{name}");
        // Java writes these before the others.
        let is_special = |n: &str| n.eq_ignore_ascii_case("id") || n.eq_ignore_ascii_case("name");
        let (first, rest): (Vec<_>, Vec<_>) = attributes.iter().partition(|(n, _)| is_special(n));
        for (name, value) in first.into_iter().chain(rest) {
            let _ = write!(self.out, " {name}=\"");
            let mut escaped = String::new();
            escape(value, &mut escaped);
            for c in escaped.chars() {
                match c {
                    // JAVA-BUG(control-characters-in-xml): XML has no such characters, also not in this form.
                    c if c < ' ' => {
                        let _ = write!(self.out, "&#x{:X};", c as u32);
                    }
                    c => self.out.push(c),
                }
            }
            self.out.push('"');
        }
        self.is_open = true;
        self.depth += 1;
    }

    /// Ends an element. `has_children` tells whether there are elements in it, and not only text.
    fn exit(&mut self, name: &str, has_children: bool) {
        self.depth -= 1;
        if self.is_open {
            self.out += "/>";
            self.is_open = false;
            return;
        }
        if has_children {
            self.line();
        }
        let _ = write!(self.out, "</{name}>");
    }

    fn start(&mut self, name: &str, is_root: bool) {
        let mut attributes = Vec::new();
        attributes.extend(is_root.then_some(("xmlns", FHIR_NS)));
        attributes.extend(definition_of(name).map(|url| ("resourceDefinition", url)));
        self.enter(name, &attributes);
    }

    fn resource(&mut self, node: &Node, is_root: bool) {
        let name = node.str_at("resourceType").unwrap_or_default();
        self.start(name, is_root);
        self.children(node, name, true);
        self.exit(name, true);
    }

    /// Writes what is in an object, but for what was written as attributes of its element.
    fn children(&mut self, node: &Node, type_name: &str, is_resource: bool) {
        for f in fields(type_name).unwrap_or(&[]) {
            if !is_resource && (f.name == "id" || (type_name == "Extension" && f.name == "url")) {
                continue;
            }
            let Some(name) = f.property_in(node) else { continue };
            let (value, extra) = (node.get(name), node.get(&format!("_{name}")));
            if f.has_twin && f.is_old != value.is_some_and(|v| matches!(v.kind, Kind::Object(_))) {
                continue;
            }
            match (value, f.child) {
                (Some(v), _) if type_name == "Narrative" && name == "div" => self.narrative(v),
                (Some(v), Some("Resource")) => {
                    for r in items(Some(v)).into_iter().flatten().filter(|r| !is_empty(r)) {
                        self.enter(name, &[]);
                        self.resource(r, false);
                        self.exit(name, true);
                    }
                }
                _ => {
                    let (values, extras) = (items(value), items(extra));
                    let is_list_of_objects = f.child.is_some() && value.is_some_and(|v| !is_empty(v));
                    for i in 0..values.len().max(extras.len()) {
                        let (value, extra) = (values.get(i).copied().flatten(), extras.get(i).copied().flatten());
                        // Java writes an entry of a list also if nothing is in it.
                        if is_list_of_objects && value.is_some_and(is_empty) {
                            self.enter(name, &[]);
                            self.exit(name, true);
                            continue;
                        }
                        self.element(name, value, extra, f.type_of(name));
                    }
                }
            }
        }
    }

    /// An element: a primitive value with what belongs to it, or an object.
    fn element(&mut self, name: &str, value: Option<&Node>, extra: Option<&Node>, type_name: &str) {
        crate::budget::look();
        let is_object = |n: &&Node| matches!(n.kind, Kind::Object(_));
        let content = value.filter(is_object).or(extra.filter(is_object)).filter(|n| !is_empty(n));
        let simple = value.and_then(text).filter(|t| !t.is_empty());
        if content.is_none() && simple.is_none() {
            return;
        }
        let type_name = if value.is_some_and(|v| is_object(&v)) { type_name } else { "Element" };
        let mut attributes = Vec::new();
        attributes.extend(content.and_then(|c| c.str_at("id")).map(|id| ("id", id)));
        if type_name == "Extension" {
            attributes.extend(content.and_then(|c| c.str_at("url")).map(|u| ("url", u)));
        }
        attributes.extend(simple.map(|v| ("value", v)));
        self.enter(name, &attributes);
        if let Some(c) = content {
            self.children(c, type_name, false);
        }
        self.exit(name, true);
    }

    fn narrative(&mut self, div: &Node) {
        let Some(source) = div.as_str() else { return };
        // The parser takes this character for the end. Messages about narrative that is cut have it.
        let source = &source.replace('\u{FFFF}', STAND_IN);
        match xhtml::parse(source, Some("div"), true).map(|(root, _)| root) {
            Ok(root) if root.kind == xhtml::Kind::Element => self.xhtml(&root, true),
            _ => self.no_text(),
        }
    }

    fn no_text(&mut self) {
        self.enter("div", &[("xmlns", XHTML_NS)]);
        self.exit("div", false);
    }

    /// The elements in a part of generated text, written as they are when all of it is read. `None` if this cannot be read.
    fn anew(part: &str) -> Option<String> {
        if !part.starts_with("<p") && !part.starts_with("<tr") {
            return Some(part.into());
        }
        let source = format!("<div>{}</div>", part.replace('\u{FFFF}', STAND_IN));
        let (root, _) = xhtml::parse(&source, Some("div"), true).ok()?;
        let mut c = Composer { out: String::new(), pretty: false, depth: 0, is_open: false };
        root.children.iter().for_each(|n| c.xhtml(n, false));
        Some(c.out)
    }

    fn xhtml(&mut self, node: &XhtmlNode, is_root: bool) {
        let content = node.content.as_deref().unwrap_or("");
        match node.kind {
            xhtml::Kind::Element => {
                let own = node.attributes.java_order();
                let mut attributes: Vec<_> =
                    own.iter().filter(|(n, _)| *n != "xmlns").map(|(n, v)| (*n, v.unwrap_or(""))).collect();
                if is_root {
                    attributes.insert(0, ("xmlns", XHTML_NS));
                }
                self.enter(&node.name, &attributes);
                node.children.iter().for_each(|c| self.xhtml(c, false));
                let is_child = |c: &XhtmlNode| c.kind == xhtml::Kind::Element;
                self.exit(&node.name, node.children.iter().any(is_child));
            }
            xhtml::Kind::Text => {
                self.close_tag();
                escape(&content.replace(STAND_IN, "\u{FFFF}"), &mut self.out);
            }
            xhtml::Kind::Comment => {
                self.close_tag();
                self.line();
                let _ = write!(self.out, "  <!-- {content} -->");
            }
            _ => {}
        }
    }
}

/// The items of a list, or a lone value as a list. A list may have gaps.
fn items(node: Option<&Node>) -> Vec<Option<&Node>> {
    match node.map(|n| (&n.kind, n)) {
        None | Some((Kind::Null, _)) => Vec::new(),
        Some((Kind::Array(a), _)) => a.items.iter().map(|n| Some(n).filter(|n| !matches!(n.kind, Kind::Null))).collect(),
        Some((_, n)) => vec![Some(n)],
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::json;

    #[test]
    fn writes_entries_with_nothing_in_them() {
        let source = r#"{"resourceType":"Patient","contact":[{},{"gender":"male"}],"link":[{}],"name":[{"given":["a",null]}]}"#;
        let text = compose(&json::parse(source).unwrap(), false);
        assert!(text.ends_with("<name><given value=\"a\"/></name><contact/><contact><gender value=\"male\"/></contact></Patient>"), "{text}");
    }

    #[test]
    fn writes_like_java() {
        let source = r#"{"resourceType":"OperationOutcome","id":"x","text":{"status":"generated","div":"<div>a &amp; <b class='c' id='i'>b</b><br/></div>"},
            "contained":[{"resourceType":"Basic","id":"b"}],
            "issue":[{"id":"1","extension":[{"valueInteger":3,"url":"u"}],"severity":"error","code":"invalid",
            "expression":["A.\"b\"",null,"c\n"],"_expression":[null,{"extension":[{"url":"v"}]}],"details":{"text":"<t>"}}]}"#;
        let node = json::parse(source).unwrap();
        assert_eq!(compose(&node, false), concat!(
            r#"<?xml version="1.0" encoding="UTF-8"?><OperationOutcome xmlns="http://hl7.org/fhir"><id value="x"/>"#,
            r#"<text><status value="generated"/><div xmlns="http://www.w3.org/1999/xhtml">a &amp; <b id="i" class="c">b</b><br/></div></text>"#,
            r#"<contained><Basic><id value="b"/></Basic></contained><issue id="1"><extension url="u"><valueInteger value="3"/></extension>"#,
            r#"<severity value="error"/><code value="invalid"/><details><text value="&lt;t&gt;"/></details>"#,
            r#"<expression value="A.&quot;b&quot;"/><expression><extension url="v"/></expression><expression value="c&#xA;"/></issue></OperationOutcome>"#,
        ));
        let small = json::parse(r#"{"resourceType":"Basic","text":{"status":"empty","div":"<div><p>a</p></div>"}}"#).unwrap();
        let expected = "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\n<Basic xmlns=\"http://hl7.org/fhir\">\n  <text>\n    <status value=\"empty\"/>\n    <div xmlns=\"http://www.w3.org/1999/xhtml\">\n      <p>a</p>\n    </div>\n  </text>\n</Basic>";
        assert_eq!(compose(&small, true), expected);
    }
}
