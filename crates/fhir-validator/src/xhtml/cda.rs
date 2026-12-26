//! Converts CDA narrative to XHTML, as Java's `CDANarrativeFormat` does.

use super::{XhtmlNode, Kind, Result, XHTML_NS};
use crate::budget::look;
use crate::characters::{JavaText, unit};
use crate::xml;

/// Attributes most elements can have.
const COMMON: &[&str] = &["ID", "language", "styleCode"];
const ALIGNED: &[&str] = &["align", "char", "charoff", "valign"];
const CELL: &[&str] = &["abbr", "axis", "headers", "scope", "rowspan", "colspan"];

pub fn narrative(doc: &xml::Document, id: xml::Id) -> Result<XhtmlNode> {
    let mut div = XhtmlNode::element("div");
    div.attributes.put("xmlns", Some(XHTML_NS.into()));
    let source = doc.element(id).ok_or("not an element")?;
    copy_attributes(source, &mut div, &[COMMON]);
    children(doc, id, &mut div)?;
    Ok(div)
}

fn children(doc: &xml::Document, id: xml::Id, to: &mut XhtmlNode) -> Result<()> {
    for child in &doc[id].children {
        look();
        match &doc[*child].kind {
            xml::Kind::Comment(s) => {
                to.add(Kind::Comment, s);
            }
            xml::Kind::Text(s) if !s.is_blank() => {
                to.add(Kind::Text, s);
            }
            xml::Kind::Element(e) => {
                let mut node = element(e)?;
                if e.name != "br" {
                    children(doc, *child, &mut node)?;
                }
                to.children.push(node);
            }
            _ => {}
        }
    }
    Ok(())
}

fn element(source: &xml::Element) -> Result<XhtmlNode> {
    let column: &[&str] = &["span", "width"];
    let link: &[&str] = &["name", "href", "rel", "rev", "title"];
    let table: &[&str] =
        &["summary", "width", "border", "frame", "rules", "cellspacing", "cellpadding"];
    let (name, attributes): (&str, &[&[&str]]) = match source.name.as_str() {
        "br" => ("br", &[]),
        "caption" => ("caption", &[COMMON]),
        "col" => ("col", &[COMMON, column, ALIGNED]),
        "colgroup" => ("colgroup", &[COMMON, column, ALIGNED]),
        "content" => ("span", &[COMMON]),
        "footnote" | "tfoot" => ("tfoot", &[COMMON, ALIGNED]),
        "item" => ("li", &[COMMON]),
        "linkHtml" | "a" => ("a", &[link, COMMON]),
        "list" if source.attr("listType") == Some("ordered") => ("ol", &[COMMON]),
        "list" => ("ul", &[COMMON]),
        "paragraph" => ("p", &[COMMON]),
        "renderMultiMedia" => ("img", &[COMMON]),
        "sub" => ("sub", &[]),
        "sup" => ("sup", &[]),
        "table" => ("table", &[COMMON, table]),
        "tbody" => ("tbody", &[COMMON, ALIGNED]),
        "td" => ("td", &[COMMON, CELL, ALIGNED]),
        "th" => ("th", &[COMMON, CELL, ALIGNED]),
        "thead" => ("thead", &[COMMON, ALIGNED]),
        "tr" => ("tr", &[COMMON, ALIGNED]),
        // Java's text: CDANarrativeFormat, with the name.
        "footnoteRef" => return Err("element footnoteRef not handled yet".into()),
        other => return Err(format!("Unknown element {other}")),
    };
    let mut node = XhtmlNode::element(name);
    if name == "img" {
        let object = source.attr("referencedObject").unwrap_or("");
        node.attributes.put("src", Some(escape_url(object)));
    }
    copy_attributes(source, &mut node, attributes);
    Ok(node)
}

fn copy_attributes(source: &xml::Element, to: &mut XhtmlNode, groups: &[&[&str]]) {
    for name in groups.iter().copied().flatten() {
        let Some(value) = source.attr(name) else { continue };
        let (name, value) = match *name {
            "ID" => ("id", value.to_string()),
            "styleCode" => ("style", style(value).to_string()),
            "href" => ("href", escape_url(value)),
            other => (other, value.to_string()),
        };
        to.attributes.put(name, Some(value));
    }
}

fn style(code: &str) -> &str {
    match code {
        "Bold" => "font-weight: bold",
        "Underline" => "text-decoration: underline",
        "Italics" => "font-style: italic",
        "Emphasis" => "font-weight: small-caps",
        "Lrule" => "border-left: 1px",
        "Rrule" => "border-right: 1px",
        "Toprule" => "border-top: 1px",
        "Botrule" => "border-bottom: 1px",
        "Arabic" => "list-style-type: decimal",
        "LittleRoman" => "list-style-type: lower-roman",
        "BigRoman" => "list-style-type: upper-roman",
        "LittleAlpha" => "list-style-type: lower-alpha",
        "BigAlpha" => "list-style-type: upper-alpha",
        "Disc" => "list-style-type: disc",
        "Circle" => "list-style-type: circle",
        "Square" => "list-style-type: square",
        other => other,
    }
}

/// Percent-encodes characters that cannot be in a URL. A backslash in the path becomes a slash.
fn escape_url(url: &str) -> String {
    let is_allowed = |c: char| {
        unit::is_alphabetic_or_digit(c) || ";?:@&=+$.,/%-_~#[]!'()*|".contains(c)
    };
    let mut out = String::new();
    let mut in_path = true;
    for c in url.chars() {
        in_path &= c != '?' && c != '#';
        if is_allowed(c) {
            out.push(c);
        } else if c == '\\' && in_path {
            out.push('/');
        } else {
            let mut bytes = [0; 4];
            c.encode_utf8(&mut bytes).bytes().for_each(|b| out += &format!("%{b:02X}"));
        }
    }
    out
}
