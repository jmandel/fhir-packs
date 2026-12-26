//! Markdown, as Java reads it with the library commonmark (0.21.0) and its extension for tables.
//!
//! The validator asks two things: the first HTML in a text, and the text without its markup. Both follow
//! the library where it leaves the CommonMark specification: a comment ends the search at `--`, a declaration
//! needs a space, and a title that is not finished still belongs to its link definition.

mod blocks;
mod inline;
mod links;
mod plain;
mod punctuation;
mod scanner;
mod tree;

use tree::Kind;

/// The first HTML in a text: a block, or a tag, comment, instruction, declaration or CDATA section within a line.
pub fn first_html(source: &str) -> Option<String> {
    if !source.contains('<') {
        return None;
    }
    let tree = blocks::parse(source);
    let html = tree.in_order().find_map(|n| match tree.kind(n) {
        Kind::HtmlBlock(s) | Kind::Html(s) => Some(s.clone()),
        _ => None,
    });
    html
}

/// Markdown without its markup, on one line, as commonmark's `TextContentRenderer` writes it.
pub fn plain_text(source: &str) -> String {
    plain::write(&blocks::parse(source))
}

#[cfg(test)]
mod tests {
    use super::{first_html, plain_text};

    #[test]
    fn finds_html_but_not_what_only_looks_like_it() {
        let html = |s: &str| first_html(s);
        assert_eq!(html("a <b>c</b>").as_deref(), Some("<b>"));
        assert_eq!(html("a\n\n<div class='x'>\nb").as_deref(), Some("<div class='x'>\nb"));
        assert_eq!(html("a <br/> b").as_deref(), Some("<br/>"));
        assert_eq!(html("- x\n- <i>y</i>").as_deref(), Some("<i>"));
        assert_eq!(html("> <!-- c -->").as_deref(), Some("<!-- c -->"));
        assert_eq!(html("| a | b |\n|---|---|\n| c | <u>d</u> |").as_deref(), Some("<u>"));
        for s in [
            "a < b and c > d",
            "`<b>` and ``<i>``",
            "```\n<div>\n```",
            "    <div>",
            "<http://example.org/x> <a@b.org>",
            "[a](<b>)",
            "\\<b>",
            "[x]: <y> \"z\"",
            "a <3",
            "<b c=>",
            "* a\n\n      <b>",
            // A comment ends at the first two hyphens, a declaration has a space, an instruction is not empty.
            "a <!-- b -- c -->",
            "a <!-->",
            "<!doctype>",
            "a <??>",
        ] {
            assert_eq!(html(s), None, "{s}");
        }
    }

    /// Texts with what Java makes of them, from tools/java/Markdown.java. Set `MARKDOWN_CASES` to try a file with others.
    #[test]
    fn reads_markdown_as_java_does() {
        let more = std::env::var("MARKDOWN_CASES").map(|path| std::fs::read_to_string(path).unwrap());
        let cases = more.unwrap_or_else(|_| include_str!("cases.json").to_string());
        let cases = crate::json::parse(&cases).unwrap();
        let mut wrong = Vec::new();
        for case in cases.as_array().unwrap() {
            let [source, html, text] = case.as_array().unwrap() else { panic!("three values are expected") };
            let source = source.as_str().unwrap();
            let ours = (first_html(source), plain_text(source));
            if (ours.0.as_deref(), Some(ours.1.as_str())) != (html.as_str(), text.as_str()) {
                wrong.push(format!("{source:?}\n  Java {:?} {:?}\n  ours {:?} {:?}", html.as_str(), text.as_str(), ours.0, ours.1));
            }
        }
        wrong.sort_by_key(String::len);
        assert!(wrong.is_empty(), "{} differ\n{}", wrong.len(), wrong[..wrong.len().min(40)].join("\n"));
    }

    /// What starts something and has no end is looked at once, and not again from each place where it could start.
    #[test]
    fn unfinished_things_do_not_end_others() {
        let html = |s: &str| first_html(s);
        assert_eq!(html("<<<http://a.org> <b>").as_deref(), Some("<b>"));
        assert_eq!(html("a <? <![CDATA[ <!X <b>").as_deref(), Some("<!X <b>"));
        assert_eq!(html("a <? <? x ?>").as_deref(), Some("<? <? x ?>"));
        assert_eq!(html("a <![CDATA[ ]] <![CDATA[ ]]>").as_deref(), Some("<![CDATA[ ]] <![CDATA[ ]]>"));
        assert_eq!(html("`` `<b>` ``` ` <u>").as_deref(), Some("<u>"));
        assert_eq!(html("``` `` <b> ` <i> `").as_deref(), Some("<b>"));
        assert_eq!(plain_text("`` ` a ` b"), "`` \"a\" b");
    }

    /// Links cannot be within links, but within images.
    #[test]
    fn links_within_brackets() {
        let text = |s: &str| plain_text(s);
        assert_eq!(first_html("[[a](b) c](d) <u>").as_deref(), Some("<u>"));
        assert_eq!(text("[[a](b) c](d) [e](f)"), "[\"a\" (b) c](d) \"e\" (f)");
        assert_eq!(text("![[a](b) c](d)"), "\"\"a\" (b) c\" (d)");
    }

    #[test]
    fn all_kinds_of_text_can_be_ended() {
        use crate::budget::{within, Budget};
        // Not `*` and `- ` alone: many of them are one line across the page, which is read once.
        let mut endless = Vec::new();
        for part in ["<", "<a", "` ``", "[", "[a", "]", "a*", "_a ", "a*b_", "a <?", "a <![CDATA[", "a <!x ", "[a](<", "![a](b) ", "&amp;", "\\*", "x\n", "> ", "- a\n", "|a", "# a\n", "\n", "<b>\n\n", "- * "] {
            let soon = Budget { time: Some(std::time::Duration::ZERO), ..Budget::default() };
            let text = format!("<\n\na|b\n-|-\n{}", part.repeat(1000));
            if within(soon.clone(), || first_html(&text)).is_ok() || within(soon, || plain_text(&text)).is_ok() {
                endless.push(part);
            }
        }
        assert!(endless.is_empty(), "{endless:?}");
    }
}
