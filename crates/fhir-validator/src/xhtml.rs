//! XHTML narrative: Java's `XhtmlParser` for narrative in JSON strings and in XML documents, the
//! CDA narrative conversion, and the tree the validator checks.
//!
//! Its browser mode, for the pages of guides, is not ported. Pages of servers are read in lenient mode.
//! In XML mode (JSON content) the parser reads some malformed input anyway and lists issues.

mod cda;

pub use cda::narrative as from_cda;

use crate::budget::{grow, look, look_for};
use crate::characters::{JavaText, unit};
use crate::json::Loc;
use crate::msg;
use crate::xml;
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, OnceLock};

pub const XHTML_NS: &str = "http://www.w3.org/1999/xhtml";
const MAX_DEPTH: usize = 500;
/// How many bytes the entities that a DOCTYPE in the content declares may stand for, all references together. Java has no limit here,
/// and its memory runs out: 100 KB can stand for a gigabyte. This is far more than any narrative has.
const MAX_DECLARED: usize = 10_000_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Document,
    Element,
    Text,
    Comment,
    CData,
    DocType,
    Instruction,
}

#[derive(Debug, Clone, PartialEq)]
pub struct XhtmlNode {
    pub kind: Kind,
    /// Name without a prefix. Only elements have one.
    pub name: String,
    pub attributes: Attributes,
    pub children: Vec<XhtmlNode>,
    /// What a node other than an element or document contains.
    pub content: Option<String>,
    /// Where the node starts in the source string. Narrative from XML has no locations.
    pub location: Option<Loc>,
}

impl XhtmlNode {
    pub fn new(kind: Kind) -> XhtmlNode {
        crate::budget::look();
        XhtmlNode {
            kind,
            name: String::new(),
            attributes: Attributes::default(),
            children: Vec::new(),
            content: None,
            location: None,
        }
    }

    pub fn element(name: &str) -> XhtmlNode {
        XhtmlNode { name: name.into(), ..XhtmlNode::new(Kind::Element) }
    }

    /// Adds a child with content and returns it.
    fn add(&mut self, kind: Kind, content: impl Into<String>) -> &mut XhtmlNode {
        self.children.push(XhtmlNode { content: Some(content.into()), ..XhtmlNode::new(kind) });
        self.children.last_mut().expect("just added")
    }

    /// The value of an attribute; `None` too if it was written without a value.
    pub fn attribute(&self, name: &str) -> Option<&str> {
        self.attributes.get(name).flatten()
    }

    pub fn is_element(&self, name: &str) -> bool {
        self.kind == Kind::Element && self.name == name
    }

    /// All the text, with the marks and line breaks Java adds for lists, images and blocks.
    pub fn all_text(&self) -> String {
        let mut out = String::new();
        self.append_all_text(&mut out);
        out
    }

    fn append_all_text(&self, out: &mut String) {
        if self.children.is_empty() {
            out.push_str(self.content.as_deref().unwrap_or(""));
        }
        for n in &self.children {
            match n.kind {
                Kind::Text => out.push_str(n.content.as_deref().unwrap_or("")),
                Kind::Element => {
                    if n.name == "li" {
                        out.push_str("* ");
                    }
                    if n.name != "img" {
                        n.append_all_text(out);
                    } else if n.attributes.contains("alt") {
                        out.push_str(n.attribute("alt").unwrap_or("null"));
                    } else {
                        out.push_str("[image]");
                    }
                    match n.name.as_str() {
                        "p" | "div" | "tr" | "th" | "ul" | "ol" | "li" | "h1" | "h2" | "h3" | "h4"
                        | "h5" | "h6" => out.push_str("\r\n"),
                        "td" => out.push(' '),
                        _ => {}
                    }
                }
                _ => {}
            }
        }
    }

    /// The text, without additions.
    pub fn literal_text(&self) -> String {
        if self.children.is_empty() {
            return self.content.clone().unwrap_or_default();
        }
        let mut all = String::new();
        for n in &self.children {
            let before = all.len();
            match n.kind {
                Kind::Text => all += n.content.as_deref().unwrap_or(""),
                Kind::Element => all += &n.literal_text(),
                _ => {}
            }
            look_for(all.len() - before);
        }
        all
    }

    /// Writes the node as XML, as Java's `XhtmlComposer` does without indenting.
    pub fn compose(&self) -> String {
        let mut out = String::new();
        self.write(&mut out);
        out
    }

    /// Writes the node in canonical form, as signatures need it.
    pub fn compose_canonical(&self) -> String {
        let mut out = String::new();
        self.write_canonical(&mut out);
        out
    }

    fn write_canonical(&self, out: &mut String) {
        look_for(self.content.as_deref().map_or(0, str::len));
        match self.kind {
            Kind::Document => self.children.iter().for_each(|c| c.write_canonical(out)),
            Kind::Text => {
                for c in self.content.as_deref().unwrap_or("").chars() {
                    match c {
                        '&' => *out += "&amp;",
                        '<' => *out += "&lt;",
                        '>' => *out += "&gt;",
                        '\r' => *out += "&#xD;",
                        // Java cuts these to 16 bits, and then writes the second half of the pair.
                        '\u{10000}'.. => {
                            out.push(char::from_u32(c as u32 & 0xffff).unwrap_or('?'));
                            out.push('?');
                        }
                        c => out.push(c),
                    }
                }
            }
            Kind::Element => {
                *out += &format!("<{}", self.name);
                for (name, value) in self.attributes.java_order() {
                    let Some(value) = value else { continue };
                    look_for(value.len());
                    *out += &format!(" {name}=\"");
                    for c in value.chars() {
                        match c {
                            '<' => *out += "&lt;",
                            '"' => *out += "&quot;",
                            '&' => *out += "&amp;",
                            '\t' => *out += "&#x9;",
                            '\n' => *out += "&#xA;",
                            '\r' => *out += "&#xD;",
                            c => out.push(c),
                        }
                    }
                    out.push('"');
                }
                if self.children.is_empty() {
                    *out += "/>";
                    return;
                }
                out.push('>');
                let only_text = self.children.iter().all(|c| c.kind == Kind::Text);
                match self.name.as_str() {
                    "script" | "style" if only_text => *out += &self.all_text(),
                    _ => self.children.iter().for_each(|c| c.write_canonical(out)),
                }
                *out += &format!("</{}>", self.name);
            }
            _ => self.write(out),
        }
    }

    fn write(&self, out: &mut String) {
        let content = self.content.as_deref().unwrap_or("");
        look_for(content.len());
        match self.kind {
            Kind::Document => self.children.iter().for_each(|c| c.write(out)),
            Kind::Comment => *out += &format!("<!-- {} -->", content.java_trim()),
            Kind::CData => *out += &format!("<![CDATA[{content}]]>"),
            Kind::DocType => *out += &format!("<!{content}>\r\n"),
            Kind::Instruction => *out += &format!("<?{content}?>\r\n"),
            Kind::Text => {
                for (i, c) in content.chars().enumerate() {
                    if i % PIECE == 0 {
                        grow(out, 12 * PIECE);
                    }
                    match c {
                        '\u{10000}'.. => *out += &format!("&#x{:X};", c as u32),
                        _ => escape(c, out),
                    }
                }
            }
            Kind::Element => {
                *out += &format!("<{}", self.name);
                for (name, value) in self.attributes.java_order() {
                    if let Some(value) = value {
                        look_for(value.len());
                        *out += &format!(" {name}=\"");
                        value.chars().for_each(|c| escape(c, out));
                        out.push('"');
                    }
                }
                if self.children.is_empty() {
                    *out += "/>";
                    return;
                }
                out.push('>');
                let only_text = self.children.iter().all(|c| c.kind == Kind::Text);
                match self.name.as_str() {
                    "script" | "style" if only_text => *out += &self.all_text(),
                    _ => self.children.iter().for_each(|c| c.write(out)),
                }
                *out += &format!("</{}>", self.name);
            }
        }
    }
}

/// So many characters are written before there is another look, and none of them takes more than twelve bytes.
const PIECE: usize = 4096;

fn escape(c: char, out: &mut String) {
    match c {
        '&' => *out += "&amp;",
        '<' => *out += "&lt;",
        '>' => *out += "&gt;",
        '"' => *out += "&quot;",
        _ => out.push(c),
    }
}

/// Attributes in the order they were added. A value is absent if the source gives none. Many elements can share one, such as a namespace.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Attributes(Vec<(String, Option<Arc<str>>)>);

impl Attributes {
    pub fn get(&self, name: &str) -> Option<Option<&str>> {
        self.0.iter().find(|(n, _)| n == name).map(|(_, v)| v.as_deref())
    }

    pub fn contains(&self, name: &str) -> bool {
        self.get(name).is_some()
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub fn put(&mut self, name: &str, value: Option<String>) {
        self.share(name, value.map(Arc::from));
    }

    fn share(&mut self, name: &str, value: Option<Arc<str>>) {
        match self.0.iter_mut().find(|(n, _)| n == name) {
            Some((_, v)) => *v = value,
            None => self.0.push((name.into(), value)),
        }
    }

    /// The attributes in the order Java's `HashMap` gives them.
    pub fn java_order(&self) -> Vec<(&str, Option<&str>)> {
        let mut size = 16;
        while self.0.len() * 4 > size * 3 {
            size *= 2;
        }
        let bucket = |name: &str| {
            let step = |h: u32, unit: u16| h.wrapping_mul(31).wrapping_add(unit.into());
            let hash = name.encode_utf16().fold(0, step);
            (hash ^ (hash >> 16)) as usize & (size - 1)
        };
        let mut all: Vec<_> = self.0.iter().map(|(n, v)| (n.as_str(), v.as_deref())).collect();
        all.sort_by_key(|(name, _)| bucket(name));
        all
    }
}

/// A problem in narrative that could still be read: a message id and its argument.
#[derive(Debug, Clone, PartialEq)]
pub struct Issue {
    pub id: &'static str,
    pub argument: String,
}

impl Issue {
    pub fn text(&self) -> String {
        crate::msg!(self.id, &self.argument)
    }
}

type Result<T> = std::result::Result<T, String>;

/// Parses narrative from a string and returns the root element with the issues found. `xml_mode`
/// is how content is validated; it lists as issues what a browser reads differently from XML.
pub fn parse(source: &str, entry: Option<&str>, xml_mode: bool) -> Result<(XhtmlNode, Vec<Issue>)> {
    let source = clean(source);
    let mut parser = Parser::new(&source, xml_mode);
    parser.report_clean_source();
    // JAVA-BUG(after-the-narrative): what follows the first element is not read. Right would be an error.
    let root = parser.document(entry)?;
    Ok((root, parser.issues))
}

/// Reads a page that need not be well formed, as Java does with `setMustBeWellFormed(false)`.
pub fn parse_lenient(source: &str, entry: &str) -> Result<XhtmlNode> {
    let source = clean(source);
    let mut parser = Parser::new(&source, false);
    parser.lenient = true;
    parser.document(Some(entry))
}

/// Parses a string that starts with an element, ignoring that element's attributes.
pub fn parse_fragment(source: &str) -> Result<XhtmlNode> {
    let source = clean(source);
    Parser::new(&source, false).fragment()
}

/// Source text in which U+FFFF, which Java uses for the end, has been replaced.
struct Clean {
    text: String,
    replaced_at: Option<Loc>,
}

fn clean(source: &str) -> Clean {
    let replaced_at = source.find(END).map(|at| {
        let before = &source[..at];
        let line = before.rsplit('\n').next().unwrap_or("");
        Loc {
            line: before.matches('\n').count() as i32 + 1,
            col: line.encode_utf16().count() as i32 + 1,
        }
    });
    Clean { text: source.replace(END, "\u{FFFD}"), replaced_at }
}

/// Converts narrative that is part of an XML document. It produces no issues.
pub fn from_xml(doc: &xml::Document, id: xml::Id) -> Result<XhtmlNode> {
    let mut root = convert(doc, id, None, 0)?;
    if !root.attributes.contains("xmlns") {
        root.attributes.put("xmlns", Some(XHTML_NS.into()));
    }
    Ok(root)
}

fn convert(doc: &xml::Document, id: xml::Id, ns: Option<&str>, depth: usize) -> Result<XhtmlNode> {
    let nowhere = " at line 1 column 0";
    if depth > MAX_DEPTH {
        return Err(format!("XHTML nesting depth exceeds maximum of {MAX_DEPTH}{nowhere}"));
    }
    look();
    let source = doc.element(id).ok_or("not an element")?;
    let mut node = XhtmlNode::element(source.local());
    let own = source.ns.as_deref();
    if own.is_some() && own != ns {
        node.attributes.put("xmlns", own.map(str::to_string));
    }
    for a in &source.attrs {
        if !a.local().starts_with("xmlns") {
            look_for(a.value.len());
            // Their names differ, as XML has it.
            node.attributes.0.push((a.name.to_string(), Some(a.value.as_str().into())));
        }
    }
    for child in &doc[id].children {
        match &doc[*child].kind {
            xml::Kind::Text(s) => {
                node.add(Kind::Text, s);
            }
            xml::Kind::Comment(s) => {
                node.add(Kind::Comment, s);
            }
            xml::Kind::Element(_) => node.children.push(convert(doc, *child, own, depth + 1)?),
            xml::Kind::Instruction { .. } => {
                return Err(format!("Unhandled XHTML feature: 7{nowhere}"));
            }
        }
    }
    Ok(node)
}

/// The narrative of a resource that is no XML, with what is to be said about it. There is none if it cannot be read.
pub(crate) fn with_messages(parsed: Result<(XhtmlNode, Vec<Issue>)>) -> (Option<Arc<XhtmlNode>>, Vec<String>) {
    match parsed {
        Ok((root, issues)) => (Some(Arc::new(root)), issues.into_iter().map(|issue| issue.text()).collect()),
        Err(e) => (None, vec![msg!("Error_parsing_XHTML_", e)]),
    }
}

const END: char = '\u{FFFF}';

/// Kind of content an element has when it is not plain HTML.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Foreign {
    Svg,
    Math,
    /// `annotation-xml` in MathML, where an `svg` element is SVG.
    Annotation,
    /// MathML text elements, whose content is HTML except for two MathML elements.
    MathText,
}

/// Kind of content `node` has, given the kind of content it is in.
fn content_kind(node: &XhtmlNode, within: Option<Foreign>) -> Option<Foreign> {
    let name = node.name.to_ascii_lowercase();
    let own = match within {
        Some(Foreign::MathText) if name == "mglyph" || name == "malignmark" => Foreign::Math,
        None | Some(Foreign::MathText) => match name.as_str() {
            "svg" => Foreign::Svg,
            "math" => Foreign::Math,
            _ => return None,
        },
        Some(Foreign::Annotation) if name == "svg" => Foreign::Svg,
        Some(Foreign::Annotation) => Foreign::Math,
        Some(other) => other,
    };
    if within.is_some_and(|f| f != Foreign::MathText) && breaks_out(node, &name) {
        return None;
    }
    match (own, name.as_str()) {
        (Foreign::Svg, "foreignobject" | "desc" | "title") => None,
        (Foreign::Math, "mi" | "mo" | "mn" | "ms" | "mtext") => Some(Foreign::MathText),
        (Foreign::Math, "annotation-xml") => {
            let encoding = node.attribute("encoding").map(str::to_ascii_lowercase);
            match encoding.as_deref() {
                Some("text/html" | "application/xhtml+xml") => None,
                _ => Some(Foreign::Annotation),
            }
        }
        _ => Some(own),
    }
}

/// Whether a browser closes SVG or MathML when it meets this HTML element.
fn breaks_out(node: &XhtmlNode, name: &str) -> bool {
    const ELEMENTS: [&str; 44] = [
        "b", "big", "blockquote", "body", "br", "center", "code", "dd", "div", "dl", "dt", "em",
        "embed", "h1", "h2", "h3", "h4", "h5", "h6", "head", "hr", "i", "img", "li", "listing",
        "menu", "meta", "nobr", "ol", "p", "pre", "ruby", "s", "small", "span", "strong", "strike",
        "sub", "sup", "table", "tt", "u", "ul", "var",
    ];
    let set = |a| node.attribute(a).is_some();
    match name {
        "font" => set("color") || set("face") || set("size"),
        _ => ELEMENTS.contains(&name),
    }
}

/// The namespaces where the parser is. Elements lose their prefix and state their namespace instead.
#[derive(Default)]
struct Namespaces {
    default: Option<Arc<str>>,
    /// Prefix that has become the default namespace.
    original: Option<Arc<str>>,
    /// A declaration written without a value has none.
    prefixes: HashMap<String, Option<Arc<str>>>,
}

/// What an element has changed of the namespaces, with what was there before: the default, the prefix that it was, and the other prefixes.
struct Changed {
    default: Option<Arc<str>>,
    original: Option<Arc<str>>,
    prefixes: Vec<(String, Option<Option<Arc<str>>>)>,
}

impl Namespaces {
    fn resolve(&self, prefix: &str) -> Result<Arc<str>> {
        let ns = match self.original.as_deref() == Some(prefix) {
            true => self.default.clone(),
            false => self.prefixes.get(prefix).cloned().unwrap_or_else(|| Some("http://error/undefined-namespace".into())),
        };
        ns.ok_or_else(|| "Cannot invoke \"String.equals(Object)\" because \"elementNamespace\" is null".into())
    }

    /// Takes the declarations of namespaces out of `node`, and puts back only those that say something new. What holds in the node
    /// holds here until [`Namespaces::leave`] is called.
    fn enter(&mut self, prefix: Option<&str>, node: &mut XhtmlNode) -> Result<Changed> {
        let mut before = Changed { default: self.default.clone(), original: self.original.clone(), prefixes: Vec::new() };
        let is_declaration = |name: &str| name == "xmlns" || name.starts_with("xmlns:");
        let mut declared = Vec::new();
        if node.attributes.0.iter().any(|(n, _)| is_declaration(n)) {
            let all = std::mem::take(&mut node.attributes.0);
            (declared, node.attributes.0) = all.into_iter().partition(|(n, _)| is_declaration(n));
        }
        for (name, value) in &declared {
            match name.strip_prefix("xmlns:") {
                None => self.default = value.clone(),
                Some(prefix) => before.prefixes.push((prefix.into(), self.prefixes.insert(prefix.into(), value.clone()))),
            }
        }
        let count = before.prefixes.len();
        let mut is_new = self.default != before.default;
        if let Some(prefix) = prefix {
            let ns = self.resolve(prefix)?;
            if self.default.as_ref() != Some(&ns) {
                (self.default, is_new) = (Some(ns), true);
                self.original = Some(prefix.into());
                if let Some(value) = self.prefixes.remove(prefix) {
                    before.prefixes.push((prefix.into(), Some(value)));
                }
            }
        }
        if self.default.is_some() && is_new {
            node.attributes.share("xmlns", self.default.clone());
        }
        for (prefix, outer) in &before.prefixes[..count] {
            if let (None, Some(ns)) = (outer, self.prefixes.get(prefix)) {
                node.attributes.0.push((format!("xmlns:{prefix}"), ns.clone()));
            }
        }
        Ok(before)
    }

    fn leave(&mut self, before: Changed) {
        (self.default, self.original) = (before.default, before.original);
        for (prefix, value) in before.prefixes.into_iter().rev() {
            match value {
                Some(value) => self.prefixes.insert(prefix, value),
                None => self.prefixes.remove(&prefix),
            };
        }
    }
}

/// Splits a name at its first colon into prefix and local name.
fn split(name: &str) -> (Option<&str>, &str) {
    match name.split_once(':') {
        Some((prefix, local)) => (Some(prefix), local),
        None => (None, name),
    }
}

fn is_html_space(c: char) -> bool {
    matches!(c, ' ' | '\t' | '\n' | '\x0C' | '\r')
}

fn is_name_char(c: char) -> bool {
    matches!(c, '_' | '-' | ':' | '.') || unit::is_letter_or_digit(c)
}

/// Entities that exist in XML itself.
fn is_xml_entity(name: &str) -> bool {
    matches!(name, "quot" | "amp" | "apos" | "lt" | "gt")
}

/// What the names of HTML entities stand for.
pub fn entities() -> &'static HashMap<&'static str, String> {
    static ENTITIES: OnceLock<HashMap<&str, String>> = OnceLock::new();
    ENTITIES.get_or_init(|| {
        let char = |hex| u32::from_str_radix(hex, 16).ok().and_then(char::from_u32);
        let entry = |line: &'static str| {
            let (name, codes) = line.split_once(' ')?;
            Some((name, codes.split(' ').filter_map(char).collect()))
        };
        include_str!("../resources/xhtml-entities.txt").lines().filter_map(entry).collect()
    })
}

/// The longest start of `name` that a browser reads as an entity even without a semicolon.
fn legacy_entity(name: &str) -> Option<&str> {
    const LEGACY: [&str; 106] = [
        "AElig", "AMP", "Aacute", "Acirc", "Agrave", "Aring", "Atilde", "Auml", "COPY", "Ccedil",
        "ETH", "Eacute", "Ecirc", "Egrave", "Euml", "GT", "Iacute", "Icirc", "Igrave", "Iuml", "LT",
        "Ntilde", "Oacute", "Ocirc", "Ograve", "Oslash", "Otilde", "Ouml", "QUOT", "REG", "THORN",
        "Uacute", "Ucirc", "Ugrave", "Uuml", "Yacute", "aacute", "acirc", "acute", "aelig",
        "agrave", "amp", "aring", "atilde", "auml", "brvbar", "ccedil", "cedil", "cent", "copy",
        "curren", "deg", "divide", "eacute", "ecirc", "egrave", "eth", "euml", "frac12", "frac14",
        "frac34", "gt", "iacute", "icirc", "iexcl", "igrave", "iquest", "iuml", "laquo", "lt",
        "macr", "micro", "middot", "nbsp", "not", "ntilde", "oacute", "ocirc", "ograve", "ordf",
        "ordm", "oslash", "otilde", "ouml", "para", "plusmn", "pound", "quot", "raquo", "reg",
        "sect", "shy", "sup1", "sup2", "sup3", "szlig", "thorn", "times", "uacute", "ucirc",
        "ugrave", "uml", "uuml", "yacute", "yen", "yuml",
    ];
    let longest = name.len().min(6);
    (1..=longest).rev().map(|n| &name[..n]).find(|n| LEGACY.contains(n))
}

/// What windows-1252 has for a C1 control character, or `other` where it has nothing.
pub fn windows_1252(c: char, other: char) -> char {
    const TABLE: [u32; 32] = [
        0x20AC, 0, 0x201A, 0x0192, 0x201E, 0x2026, 0x2020, 0x2021, 0x02C6, 0x2030, 0x0160, 0x2039,
        0x0152, 0, 0x017D, 0, 0, 0x2018, 0x2019, 0x201C, 0x201D, 0x2022, 0x2013, 0x2014, 0x02DC,
        0x2122, 0x0161, 0x203A, 0x0153, 0, 0x017E, 0x0178,
    ];
    match c {
        '\u{80}'..='\u{9F}' => match TABLE[c as usize - 0x80] {
            0 => other,
            found => char::from_u32(found).expect("a character"),
        },
        _ => c,
    }
}

/// What the parser needs to know about the elements around the current one.
#[derive(Clone, Copy)]
struct Around {
    depth: usize,
    /// Kind of content the current element is in.
    within: Option<Foreign>,
}

struct Parser<'a> {
    source: &'a str,
    replaced_at: Option<Loc>,
    pos: usize,
    line: i32,
    col: i32,
    /// The last character that was a line ending, wherever it was. Java keeps it until the next.
    last_newline: char,
    last_loc: Option<Loc>,
    last_text: String,
    xml_mode: bool,
    lenient: bool,
    /// The names of the elements that are being read, outermost first. Only in lenient mode.
    open: Vec<String>,
    /// How many of these stay open. An end tag closes everything within the outermost element with its name.
    unwind_to: Option<usize>,
    /// Entities declared by a DOCTYPE inside the content.
    declared: HashMap<String, Arc<str>>,
    /// How many bytes they have stood for so far.
    expanded: usize,
    namespaces: Namespaces,
    issues: Vec<Issue>,
}

impl<'a> Parser<'a> {
    fn new(source: &'a Clean, xml_mode: bool) -> Parser<'a> {
        Parser {
            source: &source.text,
            replaced_at: source.replaced_at,
            pos: 0,
            line: 1,
            col: 0,
            last_newline: '\0',
            last_loc: None,
            last_text: String::new(),
            xml_mode,
            lenient: false,
            open: Vec::new(),
            unwind_to: None,
            declared: HashMap::new(),
            expanded: 0,
            namespaces: Namespaces::default(),
            issues: Vec::new(),
        }
    }

    fn report_clean_source(&mut self) {
        if let Some(at) = self.replaced_at {
            let argument = format!("U+FFFF, line {}, column {}", at.line, at.col);
            self.issue("XHTML_XHTML_ILLEGAL_CHARACTER", argument);
        }
    }

    fn issue(&mut self, id: &'static str, argument: impl Into<String>) {
        let argument = argument.into();
        look_for(argument.len());
        self.issues.push(Issue { id, argument });
    }

    fn xml_issue(&mut self, id: &'static str, argument: impl Into<String>) {
        if self.xml_mode {
            self.issue(id, argument);
        }
    }

    fn bad_entity(&mut self, entity: impl Into<String>) {
        self.xml_issue("XHTML_XHTML_Entity_Illegal", entity);
    }

    fn browser_differs(&mut self, what: &str) {
        self.xml_issue("XHTML_XHTML_BROWSER_READS_DIFFERENTLY", what);
    }

    fn fail<T>(&self, text: impl std::fmt::Display) -> Result<T> {
        Err(format!("{text} at line {} column {}", self.line, self.col))
    }

    fn ended<T>(&self) -> Result<T> {
        self.fail("Unexpected termination of html source")
    }

    fn mark(&mut self) -> Option<Loc> {
        self.last_loc.replace(Loc { line: self.line, col: self.col })
    }

    fn rest(&self) -> &'a str {
        &self.source[self.pos..]
    }

    fn peek(&self) -> char {
        self.rest().chars().next().unwrap_or(END)
    }

    fn read(&mut self) -> char {
        let c = self.peek();
        if c == END {
            self.col += 1;
            return c;
        }
        self.pos += c.len_utf8();
        if c == '\r' || c == '\n' {
            if c == '\r' || self.last_newline != '\r' {
                self.line += 1;
                self.col = 0;
            }
            self.last_newline = c;
        }
        self.col += c.len_utf16() as i32;
        c
    }

    /// Goes back over ASCII characters already read. Java does not restore the position.
    fn unread(&mut self, count: usize) {
        self.pos -= count;
    }

    fn read_while(&mut self, accept: impl Fn(char) -> bool) -> String {
        let mut s = String::new();
        while self.peek() != END && accept(self.peek()) {
            s.push(self.read());
        }
        s
    }

    fn name(&mut self) -> String {
        self.read_while(is_name_char)
    }

    fn skip_html_space(&mut self) {
        self.read_while(is_html_space);
    }

    fn skip_java_space(&mut self) {
        self.read_while(|c| unit::is_whitespace(c) || c == '\u{FEFF}');
    }

    fn document(&mut self, entry: Option<&str>) -> Result<XhtmlNode> {
        let mut document = XhtmlNode::new(Kind::Document);
        self.before_root(&mut document)?;
        if self.peek() != '<' {
            let found = unit::shown(self.peek());
            return self.fail(format!(
                "Unable to Parse HTML - does not start with tag. Found '{found}' "
            ));
        }
        self.read();
        self.mark();
        let full = self.name().to_lowercase();
        let (prefix, name) = split(&full);
        let shown = format!("{}::{name}", prefix.unwrap_or("null"));
        if let Some(entry) = entry.filter(|e| *e != name) {
            return self.fail(format!("Unable to Parse HTML - starts with '{shown}' not '{entry}'"));
        }
        let mut root = XhtmlNode::element(name);
        root.location = self.mark();
        self.attributes(&mut root)?;
        self.mark();
        self.namespaces.enter(prefix, &mut root)?;
        if self.read() == '/' {
            if self.peek() != '>' {
                return self.fail(format!("unexpected non-end of element {shown} "));
            }
            self.read();
        } else {
            self.content(&mut root, Around { depth: 0, within: None })?;
        }
        Ok(root)
    }

    fn fragment(&mut self) -> Result<XhtmlNode> {
        let not_tag = "Unable to Parse HTML - does not start with tag";
        if self.peek() != '<' {
            return self.fail(format!("{not_tag}. Found {}", unit::shown(self.peek())));
        }
        self.read();
        if self.peek() == '?' {
            self.to_tag_end()?;
            self.skip_java_space();
            if self.peek() != '<' {
                let found = unit::shown(self.peek());
                return self.fail(format!("{not_tag} after processing instruction. Found {found}"));
            }
            self.read();
        }
        let name = self.name().to_lowercase();
        self.to_tag_end()?;
        let mut root = XhtmlNode::element(split(&name).1);
        self.content(&mut root, Around { depth: 0, within: None })?;
        Ok(root)
    }

    /// Reads comments, instructions and a DOCTYPE before the root element.
    fn before_root(&mut self, document: &mut XhtmlNode) -> Result<()> {
        loop {
            self.skip_java_space();
            if self.peek() != '<' {
                return Ok(());
            }
            self.read();
            match self.peek() {
                '!' => {
                    self.read();
                    if self.peek() != '-' {
                        let doctype = self.to_tag_end()?;
                        document.add(Kind::DocType, doctype);
                        continue;
                    }
                    self.read();
                    if self.peek() != '-' {
                        return self.fail(format!("unrecognised element type <!{}", self.peek()));
                    }
                    self.read();
                    let comment = self.to_comment_end(false)?;
                    document.add(Kind::Comment, comment.strip_prefix(' ').unwrap_or(&comment));
                }
                '?' => {
                    let s = self.to_tag_end()?;
                    // Java drops the question marks without checking that there are two.
                    let Some((end, _)) = s.char_indices().last().filter(|(i, _)| *i > 0) else {
                        return Err("begin 1, end 0, length 1".into());
                    };
                    document.add(Kind::Instruction, &s[1..end]);
                }
                _ => {
                    self.unread(1);
                    return Ok(());
                }
            }
        }
    }

    /// Reads the content of `node` and its end tag. Java accepts source that ends early.
    fn content(&mut self, node: &mut XhtmlNode, around: Around) -> Result<()> {
        if !self.lenient {
            return self.content_within(node, around);
        }
        self.open.push(node.name.clone());
        let result = self.content_within(node, around);
        self.open.pop();
        if self.unwind_to == Some(self.open.len()) {
            self.unwind_to = None;
        }
        result
    }

    fn content_within(&mut self, node: &mut XhtmlNode, around: Around) -> Result<()> {
        let mut text = String::new();
        while self.peek() != END && self.unwind_to.is_none() {
            match self.peek() {
                '<' => {
                    look();
                    self.add_text(node, &mut text);
                    self.read();
                    match self.peek() {
                        '!' => {
                            self.read();
                            self.declaration(node, around)?;
                        }
                        '?' => {
                            let comment = self.to_tag_end()?;
                            let location = self.mark();
                            node.add(Kind::Comment, comment).location = location;
                        }
                        '/' => {
                            self.read();
                            if !self.lenient {
                                return self.end_tag(node);
                            }
                            if self.lenient_end_tag(node)? {
                                return Ok(());
                            }
                        }
                        c if c.is_ascii_alphabetic() => self.element(node, around)?,
                        // To a browser this is text.
                        _ if self.lenient => text.push('<'),
                        c => {
                            return self.fail(format!(
                                "Unable to Parse HTML - node '{}' has unexpected content '{}' (last text = '{}'",
                                node.name, unit::shown(c), self.last_text
                            ));
                        }
                    }
                }
                '&' => self.reference(&mut text, false)?,
                _ => text.push(self.read()),
            }
        }
        self.add_text(node, &mut text);
        Ok(())
    }

    fn add_text(&mut self, node: &mut XhtmlNode, text: &mut String) {
        if !text.is_empty() {
            look_for(text.len());
            self.last_text = std::mem::take(text);
            let location = self.mark();
            node.add(Kind::Text, self.last_text.clone()).location = location;
        }
    }

    /// Reads a CDATA section, comment or DOCTYPE after `<!`.
    fn declaration(&mut self, node: &mut XhtmlNode, around: Around) -> Result<()> {
        if self.peek() == '[' {
            let kind = content_kind(node, around.within);
            if kind.is_none_or(|f| f == Foreign::MathText) {
                self.browser_differs("<![CDATA[");
            }
            let data = self.cdata()?;
            let location = self.mark();
            node.add(Kind::CData, data).location = location;
            return Ok(());
        }
        let is_doctype = !self.lenient && self.rest().get(..7).is_some_and(|s| s.eq_ignore_ascii_case("doctype"));
        let comment = if !is_doctype {
            self.unread(1);
            self.to_comment_end(true)?
        } else if self.xml_mode {
            self.doctype_in_content()?
        } else {
            return self.fail("Malformed XHTML: a DOCTYPE is only allowed before the root element");
        };
        let location = self.mark();
        node.add(Kind::Comment, comment).location = location;
        Ok(())
    }

    /// Reads an end tag after `</` and checks that it closes `node`.
    fn end_tag(&mut self, node: &XhtmlNode) -> Result<()> {
        if self.peek() == '>' {
            return self.fail("Malformed XHTML: \"</>\" is not an end tag");
        }
        if !self.peek().is_ascii_alphabetic() {
            let s = self.to_tag_end()?;
            return self.fail(format!("Malformed XHTML: \"</{s}>\" is not an end tag"));
        }
        let full = self.read_while(|c| c != '>' && c != '/' && !is_html_space(c));
        self.skip_html_space();
        match self.peek() {
            END => return self.ended(),
            '>' => self.read(),
            _ => {
                return self.fail(format!(
                    "Malformed XHTML: the end tag \"</{full}>\" has attributes or a '/'"
                ));
            }
        };
        let name = split(&full).1;
        if name != node.name {
            return self.fail(format!(
                "Malformed XHTML: Found \"</{name}>\" expecting \"</{}>\"",
                node.name
            ));
        }
        Ok(())
    }

    /// Reads an end tag after `</`. Says whether it closes `node`, or something that `node` is in.
    fn lenient_end_tag(&mut self, node: &mut XhtmlNode) -> Result<bool> {
        if self.peek() == '>' {
            self.read();
            return Ok(false);
        }
        if !self.peek().is_ascii_alphabetic() {
            let comment = self.to_tag_end()?;
            let location = self.mark();
            node.add(Kind::Comment, comment).location = location;
            return Ok(false);
        }
        let full = self.read_while(|c| c != '>' && c != '/' && !is_html_space(c));
        self.skip_html_space();
        self.end_tag_attributes();
        let name = split(&full).1;
        if name == node.name {
            return Ok(true);
        }
        let around = &self.open[..self.open.len() - 1];
        self.unwind_to = around.iter().position(|n| n == name);
        Ok(self.unwind_to.is_some())
    }

    /// Reads an element from its name.
    fn element(&mut self, parent: &mut XhtmlNode, around: Around) -> Result<()> {
        if around.depth > MAX_DEPTH {
            return self.fail(format!("XHTML nesting depth exceeds maximum of {MAX_DEPTH}"));
        }
        self.mark();
        let full = self.name();
        let (prefix, name) = split(&full);
        let mut node = XhtmlNode::element(name);
        node.location = self.mark();
        self.attributes(&mut node)?;
        self.mark();
        let outer = self.namespaces.enter(prefix, &mut node)?;
        if self.read() == '/' {
            if self.peek() != '>' {
                let prefix = prefix.unwrap_or("null");
                return self.fail(format!("unexpected non-end of element {prefix}::{name} "));
            }
            self.read();
        } else if name.eq_ignore_ascii_case("script") || name.eq_ignore_ascii_case("style") {
            self.raw_text(&mut node);
        } else {
            let within = content_kind(parent, around.within);
            self.content(&mut node, Around { depth: around.depth + 1, within })?;
        }
        self.namespaces.leave(outer);
        // What an end tag closes that is not its own loses its content to what it is in.
        let content = self.unwind_to.is_some().then(|| std::mem::take(&mut node.children));
        parent.children.push(node);
        parent.children.extend(content.into_iter().flatten());
        Ok(())
    }

    /// Reads the content of a script or style element as text, up to its end tag.
    fn raw_text(&mut self, node: &mut XhtmlNode) {
        let end = format!("</{}", node.name);
        let mut text = String::new();
        while self.peek() != END {
            text.push(self.read());
            let tail = text.len().checked_sub(end.len());
            let closes = tail.and_then(|t| text.get(t..)).is_some_and(|t| t.eq_ignore_ascii_case(&end));
            if closes && (matches!(self.peek(), '>' | '/' | END) || is_html_space(self.peek())) {
                text.truncate(text.len() - end.len());
                self.end_tag_attributes();
                break;
            }
        }
        if !text.is_empty() {
            self.last_text = text.clone();
            let location = self.mark();
            node.add(Kind::Text, text).location = location;
        }
    }

    /// Skips the rest of an end tag as a browser does: `>` in a quoted value does not end it.
    fn end_tag_attributes(&mut self) {
        enum State {
            BeforeName,
            Name,
            AfterName,
            BeforeValue,
            Unquoted,
        }
        let mut state = State::BeforeName;
        while self.peek() != END {
            let c = self.read();
            if c == '>' {
                return;
            }
            let space = is_html_space(c);
            state = match state {
                State::BeforeName if !space && c != '/' => State::Name,
                State::Name if space => State::AfterName,
                State::Name | State::AfterName if c == '/' => State::BeforeName,
                State::Name | State::AfterName if c == '=' => State::BeforeValue,
                State::AfterName if !space => State::Name,
                State::BeforeValue if c == '"' || c == '\'' => {
                    self.read_while(|q| q != c);
                    if self.peek() == END {
                        return;
                    }
                    self.read();
                    State::BeforeName
                }
                State::BeforeValue if !space => State::Unquoted,
                State::Unquoted if space => State::BeforeName,
                other => other,
            };
        }
    }

    fn attributes(&mut self, node: &mut XhtmlNode) -> Result<()> {
        let mut names: HashSet<String> = HashSet::new();
        self.skip_html_space();
        while self.peek() != '>' && self.peek() != END {
            if self.peek() == '/' {
                if matches!(self.rest().chars().nth(1), None | Some('>')) {
                    return Ok(());
                }
                self.read();
                self.skip_html_space();
                continue;
            }
            look();
            let name = self.name();
            if name.is_empty() {
                return self.fail(format!("Unable to read attribute on <{}>", node.name));
            }
            self.skip_html_space();
            let value = match self.peek() {
                '=' => {
                    self.read();
                    self.skip_html_space();
                    let quote = matches!(self.peek(), '"' | '\'').then(|| self.read());
                    Some(self.attribute_value(quote)?)
                }
                c if is_name_char(c) || c == '>' || c == '/' => None,
                _ => {
                    return self.fail(format!(
                        "Unable to read attribute '{name}' value on <{}>",
                        node.name
                    ));
                }
            };
            // A browser uses the first of two attributes with the same name.
            let key = name.to_ascii_lowercase();
            if names.insert(key) {
                node.attributes.0.push((name, value.map(Arc::from)));
            } else {
                self.xml_issue("XHTML_XHTML_DUPLICATE_ATTRIBUTE", format!("{}/@{name}", node.name));
            }
            self.skip_html_space();
        }
        Ok(())
    }

    fn attribute_value(&mut self, quote: Option<char>) -> Result<String> {
        let mut value = String::new();
        loop {
            let c = self.peek();
            let done = match quote {
                Some(q) => c == q,
                None => c == '>' || is_html_space(c) || self.rest().starts_with("/>"),
            };
            if c == END || done {
                break;
            }
            match c {
                '&' => self.reference(&mut value, true)?,
                _ => value.push(self.read()),
            }
        }
        if quote.unwrap_or(END) == self.peek() {
            self.read();
        }
        Ok(value)
    }

    fn to_tag_end(&mut self) -> Result<String> {
        let s = self.read_while(|c| c != '>');
        if self.peek() == END {
            return if self.lenient { Ok(s) } else { self.ended() };
        }
        self.read();
        Ok(s)
    }

    /// Reads to the end of a comment, from its `!` or the character after `<!--`. A `simple` one
    /// has no hyphens and ends at the first `>`.
    fn to_comment_end(&mut self, mut simple: bool) -> Result<String> {
        if self.peek() == '!' {
            self.read();
        }
        let mut s = String::new();
        if self.peek() == '-' {
            self.read();
            simple = self.peek() != '-';
            if simple {
                s.push('-');
            } else {
                self.read();
            }
        }
        if !simple {
            if self.peek() == '>' {
                self.browser_differs("<!-->");
            } else if self.peek() == '-' {
                self.read();
                if self.peek() == '>' {
                    self.browser_differs("<!--->");
                    s.push('-');
                } else {
                    self.unread(1);
                }
            }
        }
        loop {
            match self.peek() {
                '-' => {
                    self.read();
                    if self.peek() != '-' {
                        s.push('-');
                        continue;
                    }
                    self.read();
                    match self.peek() {
                        '>' => break,
                        '!' => {
                            self.read();
                            if self.peek() == '>' {
                                self.browser_differs("--!>");
                            }
                            self.unread(2);
                        }
                        _ => self.unread(1),
                    }
                    s.push('-');
                }
                '>' if simple => break,
                END if self.lenient => return Ok(s),
                END => return self.ended(),
                _ => s.push(self.read()),
            }
        }
        self.read();
        Ok(s)
    }

    /// Reads a DOCTYPE, which is not allowed here, and the entities it declares.
    fn doctype_in_content(&mut self) -> Result<String> {
        let mut s = String::new();
        let mut subset = false;
        loop {
            match self.peek() {
                END => return self.ended(),
                '>' if !subset => break,
                '[' => subset = true,
                ']' => subset = false,
                _ => {}
            }
            s.push(self.read());
        }
        self.read();
        let mut rest = s.as_str();
        while let Some(at) = rest.find("<!ENTITY") {
            let Some(end) = rest[at..].find('>') else { break };
            self.declare_entity(rest[at + 8..at + end].java_trim());
            rest = &rest[at + end..];
        }
        Ok(s)
    }

    fn declare_entity(&mut self, declaration: &str) {
        let (name, rest) =
            declaration.split_at(declaration.find(is_html_space).unwrap_or(declaration.len()));
        let Some(open) = rest.find(['"', '\'']) else { return };
        if name.is_empty() || name == "%" || is_xml_entity(name) {
            return;
        }
        let value = &rest[open + 1..];
        if let Some(close) = value.find(rest.as_bytes()[open] as char) {
            self.declared.insert(name.into(), value[..close].into());
        }
    }

    fn cdata(&mut self) -> Result<String> {
        for expected in "[CDATA[".chars() {
            if self.peek() != expected {
                if self.lenient {
                    return self.to_tag_end();
                }
                return self.fail("Malformed CDATA section");
            }
            self.read();
        }
        let mut s = String::new();
        while !s.ends_with("]]>") {
            match self.read() {
                END if self.lenient => return Ok(s),
                END => return self.fail("Unterminated CDATA section (no ']]>')"),
                c => s.push(c),
            }
        }
        s.truncate(s.len() - 3);
        Ok(s)
    }

    fn has_entity(&self, name: &str) -> bool {
        self.declared.contains_key(name) || entities().contains_key(name)
    }

    /// Writes what an entity stands for. Everything that is declared in the content goes through here, and is counted before it takes memory.
    fn expand(&mut self, name: &str, out: &mut String) -> Result<()> {
        let Some(value) = self.declared.get(name) else {
            *out += entities().get(name).map_or("", String::as_str);
            return Ok(());
        };
        self.expanded += value.len();
        if self.expanded > MAX_DECLARED {
            // Own text: Java has no limit here.
            return self.fail(format!("Malformed XHTML: the entities of the DOCTYPE stand for more than {MAX_DECLARED} bytes"));
        }
        look_for(value.len());
        *out += value;
        Ok(())
    }

    /// Reads a reference from its `&`, taking malformed ones as a browser does.
    fn reference(&mut self, out: &mut String, in_attribute: bool) -> Result<()> {
        look();
        self.read();
        if self.peek() == '#' {
            return self.character_reference(out);
        }
        let name = self.read_while(|c| c.is_ascii_alphanumeric());
        if name.is_empty() && self.lenient {
            out.push('&');
            return Ok(());
        }
        if name.is_empty() {
            return Err(format!("Invalid literal declaration following text: {out}"));
        }
        if self.peek() == ';' && self.has_entity(&name) {
            self.read();
            if !self.declared.contains_key(&name) && !is_xml_entity(&name) {
                self.bad_entity(format!("&{name};"));
            }
            return self.expand(&name, out);
        }
        if let Some(legacy) = legacy_entity(&name) {
            let rest = &name[legacy.len()..];
            let next = rest.chars().next().unwrap_or(self.peek());
            if in_attribute && (next == '=' || next.is_ascii_alphanumeric()) {
                self.bad_entity(format!("&{name}"));
                out.push('&');
                out.push_str(&name);
            } else {
                self.bad_entity(format!("&{legacy}"));
                self.expand(legacy, out)?;
                out.push_str(rest);
            }
            return Ok(());
        }
        self.bad_entity(format!("&{name}"));
        if !self.lenient && !self.has_entity(&name) {
            return self.fail(format!(
                "unable to parse character reference '{name}'' (last text = '{}'",
                self.last_text
            ));
        }
        out.push('&');
        out.push_str(&name);
        Ok(())
    }

    fn character_reference(&mut self, out: &mut String) -> Result<()> {
        self.read();
        let mut written = String::from("&#");
        let hex = matches!(self.peek(), 'x' | 'X');
        if hex {
            written.push(self.peek());
            if self.peek() == 'X' {
                self.bad_entity("&#X");
            }
            self.read();
        }
        let radix = if hex { 16 } else { 10 };
        let digits = self.read_while(|c| c.is_digit(radix));
        if digits.is_empty() && self.lenient {
            out.push_str(&written);
            return Ok(());
        }
        if digits.is_empty() {
            return Err(format!("Invalid character reference following text: {out}"));
        }
        written += &digits;
        if self.peek() == ';' {
            self.read();
        } else {
            self.bad_entity(written.clone());
        }
        let code = u32::from_str_radix(&digits, radix).ok().filter(|c| *c != 0);
        match code.and_then(char::from_u32) {
            Some(c) => out.push(if self.xml_mode { c } else { windows_1252(c, c) }),
            None => {
                self.bad_entity(format!("{written};"));
                out.push('\u{FFFD}');
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const DIV: &str = "<div xmlns=\"http://www.w3.org/1999/xhtml\">";

    fn check(content: &str) -> (String, Vec<String>) {
        let (root, issues) = parse(&format!("{DIV}{content}</div>"), None, true).unwrap();
        let start = DIV.len();
        let composed = root.compose();
        let inner = composed[start..].strip_suffix("</div>").unwrap().to_string();
        (inner, issues.into_iter().map(|i| i.argument).collect())
    }

    #[test]
    fn reads_malformed_references_as_a_browser_does() {
        let (text, issues) = check("&amp;&nbsp;&copy &#X41;&#65 <a href=\"?a&lang=b\"/>&notit;");
        assert_eq!(text, "&amp;\u{A0}\u{A9} AA <a href=\"?a&amp;lang=b\"/>\u{AC}it;");
        assert_eq!(issues, ["&nbsp;", "&copy", "&#X", "&#65", "&lang", "&not"]);
        let bad = parse("<div>x&bogus;</div>", None, true).unwrap_err();
        assert_eq!(
            bad,
            "unable to parse character reference 'bogus'' (last text = '' at line 1 column 13"
        );
    }

    #[test]
    fn lists_what_a_browser_reads_differently() {
        let (text, issues) = check("<p a=1 A=2 b>x</p><![CDATA[y]]><!--> --><svg><![CDATA[z]]></svg>");
        assert_eq!(text, "<p a=\"1\">x</p><![CDATA[y]]><!-- > --><svg><![CDATA[z]]></svg>");
        assert_eq!(issues, ["p/@A", "<![CDATA[", "<!-->"]);
    }

    #[test]
    fn prefixes_become_namespace_declarations() {
        let source = "<h:div xmlns:h=\"urn:h\"><h:p>x</h:p><k:q xmlns:k=\"urn:k\"/></h:div>";
        let (root, _) = parse(source, None, true).unwrap();
        let expected = "<div xmlns=\"urn:h\"><p>x</p><q xmlns=\"urn:k\"/></div>";
        assert_eq!(root.compose(), expected);
        assert_eq!(root.children[0].location, Some(Loc { line: 1, col: 25 }));
    }

    #[test]
    fn prefixes_hold_only_in_their_element() {
        let read = |source: &str| parse(source, None, true).map(|(root, _)| root.compose());
        let inner = "<a:p xmlns:a=\"urn:2\"><a:b/></a:p><a:i/><p xmlns=\"urn:3\" xmlns:c=\"urn:c\"/><c:i/>";
        assert_eq!(
            read(&format!("<div xmlns=\"urn:1\" xmlns:a=\"urn:a\">{inner}</div>")).unwrap(),
            "<div xmlns=\"urn:1\" xmlns:a=\"urn:a\"><p xmlns=\"urn:2\"><b/></p><i xmlns=\"urn:a\"/><p xmlns=\"urn:3\" xmlns:c=\"urn:c\"/><i xmlns=\"http://error/undefined-namespace\"/></div>"
        );
    }

    /// Java's parser has no limit, and no memory left after a gigabyte.
    #[test]
    fn declared_entities_stand_for_no_more_than_a_limit() {
        let page = |size: usize, count: usize| {
            let declared = format!("<!DOCTYPE x [<!ENTITY a \"{}\">]>", "A".repeat(size));
            format!("{DIV}{declared}{}<b title=\"&a;\"/></div>", "&a;".repeat(count - 1))
        };
        let (root, issues) = parse(&page(1000, 100), None, true).unwrap();
        assert_eq!((root.all_text().len(), issues.len()), (99_000, 0));
        assert_eq!(parse(&page(1000, MAX_DECLARED / 1000), None, true).unwrap().0.all_text().len(), MAX_DECLARED - 1000);
        let error = parse(&page(1000, MAX_DECLARED / 1000 + 1), None, true).unwrap_err();
        assert!(error.starts_with("Malformed XHTML: the entities of the DOCTYPE stand for more than 10000000 bytes at line 1"), "{error}");
        // Those that everybody knows are not counted.
        assert!(parse(&format!("{DIV}{}</div>", "&amp;".repeat(MAX_DECLARED / 5 + 1)), None, true).is_ok());
    }

    #[test]
    fn all_kinds_of_content_can_be_ended() {
        use crate::budget::{within, Budget};
        let soon = || Budget { time: Some(std::time::Duration::ZERO), ..Budget::default() };
        for part in ["<b/>", "x<br/>", "&amp;", "<!-- x -->", "<![CDATA[x]]>", "<p a=\"1\" a=\"2\"/>"] {
            let page = format!("{DIV}{}</div>", part.repeat(1000));
            assert!(within(soon(), || parse(&page, None, true)).is_err(), "{part}");
            let root = parse(&page, None, true).unwrap().0;
            assert!(root.children.len() < 1000 || within(soon(), || root.compose()).is_err(), "{part}");
        }
        let attributes: String = (0..1000).map(|i| format!(" a{i}=\"1\"")).collect();
        assert!(within(soon(), || parse(&format!("<div{attributes}/>"), None, true)).is_err());
    }

    #[test]
    fn rejects_unbalanced_tags_but_not_missing_ends() {
        let e = parse("<div><b>x</i></div>", None, true).unwrap_err();
        assert_eq!(e, "Malformed XHTML: Found \"</i>\" expecting \"</b>\" at line 1 column 14");
        assert!(parse("<div><b>x", None, true).is_ok());
        let deep = "<b>".repeat(502);
        assert!(parse(&format!("<div>{deep}"), None, true).unwrap_err().contains("exceeds maximum"));
    }

    /// Expected texts are those of Java's parser with `setMustBeWellFormed(false)`, by reading its code.
    #[test]
    fn reads_pages_that_are_not_well_formed() {
        let text = |page: &str| parse_lenient(page, "html").map(|n| n.all_text());
        assert_eq!(text("<!DOCTYPE html><html><body>a &middot; b & c &nope;<br>d</body></html>").unwrap(), "a \u{b7} b & c &nope;d");
        assert_eq!(text("<html><script>if (a<b) x('</p>')</script></html>").unwrap(), "if (a<b) x('</p>')");
        assert_eq!(text("<html>1 < 2 <1></> </b>x<!-- a > b -->y").unwrap(), "1 < 2 <1> xy");
        assert_eq!(text("<html><p>1<b>2<i>3</p>4</html>").unwrap(), "123\r\n4");
        // What an end tag closes without being its own loses its content to what it is in.
        assert_eq!(text("<html><p>1<p>2<img alt='z'><img></html>").unwrap(), "\r\n1\r\n2z[image]");
        assert!(text("<body></body>").is_err());
        for odd in ["<html><", "<html></", "<html><!--", "<html><a", "<html><![CDATA[x", "<html>&#", "<html><![x", ""] {
            let _ = text(odd);
        }
    }

    #[test]
    fn attributes_come_in_hash_order() {
        let (root, _) = parse("<a title='t' href='h' class='c' id='i'/>", None, true).unwrap();
        let names: Vec<&str> = root.attributes.java_order().iter().map(|(n, _)| *n).collect();
        assert_eq!(names, ["href", "id", "title", "class"]);
    }

    #[test]
    fn converts_cda_narrative() {
        let source = "<text ID='t'><paragraph styleCode='Bold'>a <content>b</content></paragraph> <br/>\
            <linkHtml href='a b\\c'>x</linkHtml></text>";
        let doc = xml::parse(source.as_bytes()).unwrap();
        let expected = "<div xmlns=\"http://www.w3.org/1999/xhtml\" id=\"t\">\
            <p style=\"font-weight: bold\">a <span>b</span></p><br/><a href=\"a%20b/c\">x</a></div>";
        assert_eq!(from_cda(&doc, doc.root()).unwrap().compose(), expected);
        let doc = xml::parse(b"<text><odd/></text>").unwrap();
        assert_eq!(from_cda(&doc, doc.root()).unwrap_err(), "Unknown element odd");
    }
}
