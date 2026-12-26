//! Plain text of HTML, as Java makes it for messages.

use crate::characters::JavaText;
use crate::xhtml::{self, Kind, XhtmlNode};

/// `XhtmlUtils.convertHtmlToText`: what a server's error page says.
pub fn of_page(source: &str) -> String {
    match xhtml::parse_lenient(source, "html") {
        Ok(root) => root.all_text(),
        Err(e) => format!("Unparseable HTML Source ({e})"),
    }
}

/// `XhtmlComposer.composePlainText` of a narrative.
pub fn of_narrative(div: &str) -> String {
    match xhtml::parse_fragment(div) {
        Ok(node) => {
            let mut out = String::new();
            compose(&node, &mut out, false);
            out.java_trim().to_string()
        }
        Err(_) => plain(div),
    }
}

/// The same for text that is not HTML.
pub fn plain(text: &str) -> String {
    let mut out = String::new();
    add(text, &mut out, false);
    out.java_trim().to_string()
}

fn add(text: &str, out: &mut String, mut after_space: bool) -> bool {
    if !after_space && (text.starts_with([' ', '\r', '\n']) || text.ends_with('\t')) {
        out.push(' ');
        after_space = true;
    }
    let mut words = text.java_trim().replace(['\r', '\n', '\t'], " ");
    while words.contains("  ") {
        words = words.replace("  ", " ");
    }
    if !words.is_empty() {
        out.push_str(&words);
        after_space = text.ends_with([' ', '\r', '\n', '\t']);
        if after_space {
            out.push(' ');
        }
    }
    after_space
}

fn compose(node: &XhtmlNode, out: &mut String, mut after_space: bool) -> bool {
    match node.kind {
        Kind::Text => add(node.content.as_deref().unwrap_or(""), out, after_space),
        Kind::Element => {
            if node.is_element("li") {
                out.push_str("* ");
                after_space = true;
            }
            for child in &node.children {
                after_space = compose(child, out, after_space);
            }
            if node.is_element("p") {
                out.push_str("\r\n\r\n");
                after_space = true;
            }
            if node.is_element("br") || node.is_element("li") {
                out.push_str("\r\n");
                after_space = true;
            }
            after_space
        }
        _ => after_space,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn makes_text() {
        let page = "<html><head><title>502 Bad Gateway</title></head><body><center><h1>502 Bad Gateway</h1></center></body></html>";
        assert_eq!(of_page(page), "502 Bad Gateway502 Bad Gateway\r\n");
        let div = r#"<div xmlns="http://www.w3.org/1999/xhtml"><p>One  <b>two</b></p><ul><li>three</li></ul></div>"#;
        assert_eq!(of_narrative(div), "One two\r\n\r\n* three");
        assert_eq!(plain(" a\n\n b "), "a b");
    }

    #[test]
    fn reads_html_that_is_not_well_formed() {
        let page = "<!DOCTYPE html><html><body><p>a &amp; b<br>c</p><hr>nginx</b><!-- <i> --></body></html>";
        assert_eq!(plain(&of_page(page)), "a & bc nginx");
        assert_eq!(plain(&of_page("<html><p>1 < 2 <b>x</p> y")), "1 < 2 x y");
        // Nothing here may loop or fail.
        for odd in ["<", "</", "<!--", "<a", "</x>", "<a/><", ""] {
            of_page(odd);
        }
    }
}
