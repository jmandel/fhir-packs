//! Rules for the XHTML of narratives, from Java's `XhtmlValidator`.

use crate::budget::{look, look_for};
use crate::characters::{JavaText, unit};
use crate::fhirpath::text::{hash_order, is_whitespace};
use crate::validator::text::{is_base64, mime_type_problem};
use crate::validator::node::El;
use crate::validator::path::Path;
use crate::validator::report::Messages;
use crate::validator::Validator;
use crate::xhtml::{Kind, XhtmlNode, XHTML_NS};
use crate::{hint, i18n, msg, rule, warning};
use std::collections::{BTreeMap, HashSet};
use std::rc::Rc;

#[rustfmt::skip]
const ELEMENTS: &[&str] = &[
    "p", "br", "div", "h1", "h2", "h3", "h4", "h5", "h6", "a", "span", "b", "em", "i", "strong", "small", "big",
    "tt", "dfn", "q", "var", "abbr", "acronym", "cite", "blockquote", "hr", "address", "bdo", "kbd", "sub", "sup",
    "ul", "ol", "li", "dl", "dt", "dd", "pre", "table", "caption", "colgroup", "col", "thead", "tr", "tfoot",
    "tbody", "th", "td", "code", "samp", "img", "map", "area",
];
#[rustfmt::skip]
const ATTRIBUTES: &[&str] = &[
    "title", "style", "class", "id", "lang", "xml:lang", "dir", "accesskey", "tabindex", "span", "width", "align",
    "valign", "char", "charoff", "abbr", "axis", "headers", "scope", "rowspan", "colspan",
];
#[rustfmt::skip]
const ELEMENT_ATTRIBUTES: &[(&str, &[&str])] = &[
    ("a", &["href", "name", "charset", "type", "hreflang", "rel", "rev", "shape", "coords"]),
    ("img", &["src", "border", "alt", "longdesc", "height", "width", "usemap", "ismap"]),
    ("div", &["xmlns"]),
    ("blockquote", &["cite"]),
    ("q", &["cite"]),
    ("map", &["name"]),
    ("area", &["shape", "coords", "href", "nohref", "alt"]),
    ("table", &["summary", "width", "border", "frame", "rules", "cellspacing", "cellpadding"]),
    ("pre", &["space"]),
    ("td", &["nowrap"]),
];
const BLOCKS: &[&str] = &["div", "blockquote", "table", "ol", "ul", "p"];

/// Content in one language.
pub fn is_language_div(n: &XhtmlNode) -> bool {
    n.attributes.contains("xml:lang")
}

/// Whether there is any text in a node.
pub fn has_content(n: &XhtmlNode) -> bool {
    match n.kind {
        Kind::Text => n.content.as_deref().is_some_and(|c| !c.java_trim().is_empty()),
        Kind::Element => n.children.iter().any(has_content),
        _ => false,
    }
}

/// What a node may contain and where it may be. `Some(&[])` means nothing.
struct Structure {
    /// Contains text, but no blocks.
    is_text: bool,
    no_nesting: bool,
    children: Option<&'static [&'static str]>,
    parents: &'static [&'static str],
}

fn structure(name: &str) -> Structure {
    let any = Structure { is_text: false, no_nesting: false, children: None, parents: &[] };
    let text = Structure { is_text: true, ..any };
    let only = |children| Structure { children: Some(children), is_text: false, no_nesting: false, parents: &[] };
    match name {
        "p" | "h1" | "h2" | "h3" | "h4" | "h5" | "h6" | "pre" | "address" | "span" => text,
        "br" | "img" | "hr" | "area" => only(&[]),
        "a" | "b" | "em" | "i" | "strong" | "small" | "big" | "sub" | "sup" | "code" | "tt" | "dfn" | "q"
        // JAVA-BUG(html-that-is-allowed): only `a` may not contain itself, and `dd` below may have what `li` has.
        | "var" | "abbr" | "acronym" | "cite" | "bdo" | "kbd" | "samp" => Structure { no_nesting: true, ..text },
        "table" => only(&["tbody", "tr", "caption", "thead", "tfoot", "col", "colgroup"]),
        "tr" => Structure { parents: &["table", "thead", "tfoot", "tbody"], ..only(&["td", "th"]) },
        "tbody" | "thead" | "tfoot" => Structure { parents: &["table"], ..only(&["tr"]) },
        "ul" | "ol" => only(&["li"]),
        "caption" => Structure { parents: &["table"], ..text },
        "colgroup" => Structure { parents: &["table"], ..any },
        "col" => Structure { parents: &["colgroup", "table"], ..any },
        "th" | "td" => Structure { parents: &["tr", "thead", "tfoot"], ..any },
        "li" => Structure { parents: &["ul", "ol"], ..any },
        "dl" => only(&["dd", "dt"]),
        "dd" | "dt" => Structure { parents: &["dl"], ..text },
        "map" => only(&["area"]),
        _ => any,
    }
}

/// One check of a narrative: where to report, and to what.
struct Check<'a> {
    m: &'a mut Messages,
    el: &'a El,
    path: &'a str,
    stack: &'a Rc<Path>,
}

impl Validator {
    pub(in crate::validator) fn check_xhtml_rules(
        &self,
        m: &mut Messages,
        el: &El,
        path: &str,
        xhtml: &XhtmlNode,
        stack: &Rc<Path>,
    ) -> bool {
        let mut c = Check { m, el, path, stack };
        let ns = xhtml.attribute("xmlns");
        let id = "XHTML_XHTML_NS_InValid";
        let mut ok = rule!(c.m, "invalid", (el, path), ns == Some(XHTML_NS), id, ns, XHTML_NS);
        ok &= c.namespaces(&xhtml.children);
        let id = "XHTML_XHTML_Name_Invalid";
        ok &= rule!(c.m, "invalid", (el, path), xhtml.name == "div", id, &xhtml.name);
        ok &= c.names(&xhtml.children, false);
        ok &= c.urls(&xhtml.children);
        ok &= c.structure(&el.name, xhtml);
        c.languages(&xhtml.children);
        c.duplicate_ids(&xhtml.children);
        ok
    }
}

impl Check<'_> {
    fn structure(&mut self, path: &str, x: &XhtmlNode) -> bool {
        let mut ok = true;
        for c in &x.children {
            match c.kind {
                Kind::DocType | Kind::Instruction if x.kind != Kind::Document => {
                    let name = if c.kind == Kind::DocType { "DocType" } else { "Instruction" };
                    let id = "XHTML_XHTML_BAD_ELEMENT_TYPE";
                    ok &= rule!(self.m, "structure", self.stack, false, id, name, path);
                }
                Kind::Element => {
                    let path = format!("{path}/{}", c.name);
                    look_for(path.len());
                    ok &= self.element(&path, c, x);
                    ok &= self.structure(&path, c);
                }
                _ => {}
            }
        }
        ok
    }

    fn element(&mut self, path: &str, x: &XhtmlNode, parent: &XhtmlNode) -> bool {
        let rules = structure(&x.name);
        let (name, stack) = (&x.name, self.stack);
        let mut ok = true;
        if rules.is_text {
            let blocks = descendants(x, &["div", "pre", "table", "ul", "ol"]);
            let id = "XHTML_XHTML_BLOCK_IN_PARA";
            ok &= rule!(self.m, "structure", stack, blocks.is_empty(), id, name, path, blocks);
        }
        if rules.no_nesting {
            let same = descendants(x, &[name]);
            let id = "XHTML_XHTML_NO_RECURSION";
            ok &= rule!(self.m, "structure", stack, same.is_empty(), id, name, path, same);
        }
        if !rules.parents.is_empty() {
            let fits = rules.parents.contains(&parent.name.as_str());
            let id = "XHTML_XHTML_OUT_OF_PLACE";
            ok &= rule!(self.m, "structure", stack, fits, id, name, rules.parents.join("|"), &parent.name, path);
        }
        match rules.children {
            None => {}
            Some([]) => {
                let empty = x.children.is_empty();
                ok &= rule!(self.m, "structure", stack, empty, "XHTML_XHTML_NO_CHILDREN", name, path);
            }
            Some(allowed) => {
                let illegal = |c: &XhtmlNode| match c.kind {
                    Kind::Text if has_content(c) => Some("@text".to_string()),
                    Kind::Element if !allowed.contains(&c.name.as_str()) => Some(c.name.clone()),
                    _ => None,
                };
                let found: Vec<String> = x.children.iter().filter_map(illegal).collect();
                let id = "XHTML_XHTML_ILLEGAL_CHILDREN";
                ok &= rule!(self.m, "structure", stack, found.is_empty(), id, name, path, found.join(","));
            }
        }
        ok
    }

    /// Java looks at all levels, but only the outcome of the first counts.
    fn namespaces(&mut self, list: &[XhtmlNode]) -> bool {
        let mut ok = true;
        for n in list.iter().filter(|n| n.kind == Kind::Element) {
            let ns = n.attribute("xmlns");
            look_for(ns.map_or(0, str::len));
            let id = "XHTML_XHTML_NS_InValid";
            let valid = ns.is_none_or(|ns| ns == XHTML_NS);
            ok &= rule!(self.m, "invalid", (self.el, self.path), valid, id, ns, XHTML_NS);
            self.namespaces(&n.children);
        }
        ok
    }

    fn names(&mut self, list: &[XhtmlNode], in_paragraph: bool) -> bool {
        let mut ok = true;
        let at = (self.el, self.path);
        for n in list {
            look();
            if n.kind == Kind::Comment {
                let text = n.content.as_deref().unwrap_or_default();
                let is_type = text.get(..7).is_some_and(|t| t.eq_ignore_ascii_case("DOCTYPE"));
                ok &= rule!(self.m, "invalid", at, !is_type, "XHTML_XHTML_DOCTYPE_ILLEGAL");
            }
            if n.kind != Kind::Element {
                continue;
            }
            let name = n.name.as_str();
            let known = ELEMENTS.contains(&name);
            ok &= rule!(self.m, "invalid", at, known, "XHTML_XHTML_Element_Illegal", name);
            for (attribute, _) in n.attributes.java_order() {
                let own = ELEMENT_ATTRIBUTES.iter().find(|(e, _)| *e == name).map_or(&[][..], |(_, a)| a);
                if attribute.starts_with("xmlns") || ATTRIBUTES.contains(&attribute) || own.contains(&attribute) {
                    continue;
                }
                look_for(attribute.len() + name.len());
                if attribute == "xml:space" {
                    hint!(self.m, "invalid", at, false, "XHTML_XHTML_ATTRIBUTE_XML_SPACE", attribute, name);
                } else {
                    ok &= rule!(self.m, "invalid", at, false, "XHTML_XHTML_Attribute_Illegal", attribute, name);
                }
            }
            let fits = !(in_paragraph && BLOCKS.contains(&name));
            ok &= rule!(self.m, "invalid", at, fits, "XHTML_XHTML_ELEMENT_ILLEGAL_IN_PARA", name);
            ok &= self.names(&n.children, in_paragraph || name == "p");
        }
        ok
    }

    fn urls(&mut self, list: &[XhtmlNode]) -> bool {
        let mut ok = true;
        for n in list.iter().filter(|n| n.kind == Kind::Element) {
            let attributes: &[&str] = match n.name.as_str() {
                "a" | "area" => &["href"],
                "img" => &["src", "longdesc"],
                "blockquote" | "q" => &["cite"],
                _ => &[],
            };
            look();
            for url in attributes.iter().filter_map(|a| n.attribute(a)) {
                look_for(url.len());
                let problem = url_problem(url);
                let valid = problem.is_none();
                ok &= rule!(self.m, "invalid", (self.el, self.path), valid, "XHTML_URL_INVALID", url, problem);
            }
            ok &= self.urls(&n.children);
        }
        ok
    }

    fn languages(&mut self, list: &[XhtmlNode]) {
        let is_language = |n: &&XhtmlNode| n.is_element("div") && is_language_div(n);
        let (mut languages, mut seen) = (Vec::new(), HashSet::new());
        for l in list.iter().filter(is_language).filter_map(|n| n.attribute("xml:lang")) {
            look();
            if seen.insert(l) {
                languages.push(l);
            }
        }
        let other = list.iter().any(|n| !is_language(&n) && has_content(n));
        let ok = languages.is_empty() || !other;
        let languages = hash_order(languages).join(", ");
        warning!(self.m, "business-rule", (self.el, self.path), ok, "XHTML_XHTML_MIXED_LANG", languages);
    }

    fn duplicate_ids(&mut self, list: &[XhtmlNode]) {
        let mut counts = BTreeMap::new();
        count_ids(list, &mut counts);
        let repeated = counts.iter().filter(|(_, n)| **n > 1).map(|(id, n)| format!("{id} ({n}x)"));
        let repeated: Vec<String> = repeated.collect();
        let (ok, id) = (repeated.is_empty(), "XHTML_XHTML_DUPLICATE_IDS");
        warning!(self.m, "business-rule", (self.el, self.path), ok, id, repeated.join(", "));
    }
}

fn count_ids<'a>(list: &'a [XhtmlNode], counts: &mut BTreeMap<&'a str, usize>) {
    for n in list {
        look();
        let id = n.attribute("id");
        let anchor = n.attribute("name").filter(|a| n.name == "a" && Some(*a) != id);
        for id in id.into_iter().chain(anchor) {
            *counts.entry(id).or_default() += 1;
        }
        count_ids(&n.children, counts);
    }
}

/// Paths of the elements in `x` that have one of these names, with commas between them. They can be far longer than the narrative.
fn descendants(x: &XhtmlNode, names: &[&str]) -> String {
    fn find(x: &XhtmlNode, path: &str, names: &[&str], found: &mut String) {
        for c in x.children.iter().filter(|c| c.kind == Kind::Element) {
            let path = format!("{path}/{}", c.name);
            look_for(path.len());
            if names.contains(&c.name.as_str()) {
                if !found.is_empty() {
                    found.push(',');
                }
                found.push_str(&path);
            }
            find(c, &path, names, found);
        }
    }
    let mut found = String::new();
    find(x, &x.name, names, &mut found);
    found
}

/// What is wrong with a URL in a narrative.
fn url_problem(url: &str) -> Option<String> {
    if url.is_empty() {
        return Some(msg!("XHTML_URL_EMPTY"));
    }
    if let Some(data) = url.strip_prefix("data:") {
        // JAVA-BUG(html-that-is-allowed): right would be to split at the first comma only.
        let parts = crate::terminology::java::split(data, ',');
        let [kind, content] = parts.as_slice() else {
            let id = match parts.len() {
                0 | 1 => "XHTML_URL_DATA_NO_DATA",
                _ => "XHTML_URL_DATA_DATA_INVALID_COMMA",
            };
            return Some(msg!(id, url));
        };
        let encoded = kind.ends_with(";base64");
        if encoded && !is_base64(content) {
            return Some(msg!("XHTML_URL_DATA_DATA_INVALID", url));
        }
        // Java takes off blanks only if there is a space at the start.
        let kind = if kind.starts_with(' ') { kind.trim_matches(is_whitespace) } else { kind };
        let kind = kind.strip_suffix(";base64").unwrap_or(kind);
        let problem = Some(kind).filter(|k| !k.java_trim().is_empty()).and_then(mime_type_problem)?;
        return Some(msg!("XHTML_URL_DATA_MIMETYPE", url, problem));
    }
    let allowed = |c: char| unit::is_alphabetic_or_digit(c) || ";?:@&=+$.,/%-_~#[]!'()*|".contains(c);
    // Java counts and names each half of a character that takes two.
    let of_unit = |u: u16| char::from_u32(u.into());
    let bad: Vec<u16> = url.encode_utf16().filter(|u| !of_unit(*u).is_some_and(allowed)).collect();
    if bad.is_empty() {
        return None;
    }
    let each: std::collections::BTreeSet<u16> = bad.iter().copied().collect();
    let names: Vec<String> = each.iter().map(|u| format!("'{}'", of_unit(*u).unwrap_or('?'))).collect();
    Some(i18n::format_plural(bad.len(), "XHTML_URL_INVALID_CHARS", &[names.join(",").into()]))
}
