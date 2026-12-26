//! `OperationOutcome` resources as Java's validator makes them from its messages, with the extensions that carry what
//! the resource has no element for, and generated text.
//!
//! They are in the form of R6, which is what Java writes whatever version of FHIR is validated. [`crate::compose`]
//! turns them into JSON or XML.

use crate::budget;
use crate::compose::{compose_dense, type_within, xml};
use crate::context::Context;
use crate::json::Node;
use crate::message::{Severity, ValidationMessage};
use crate::terminology::java::escape_json;
use crate::tree::{array, make_extension, number, set, string, with};
use crate::xhtml::{Kind, XhtmlNode, XHTML_NS};
use std::borrow::Borrow;
use std::collections::{HashMap, HashSet};

const FILE: &str = "http://hl7.org/fhir/StructureDefinition/operationoutcome-file";
const LINE: &str = "http://hl7.org/fhir/StructureDefinition/operationoutcome-issue-line";
const COLUMN: &str = "http://hl7.org/fhir/StructureDefinition/operationoutcome-issue-col";
const SOURCE: &str = "http://hl7.org/fhir/StructureDefinition/operationoutcome-issue-source";
const MESSAGE_ID: &str = "http://hl7.org/fhir/StructureDefinition/operationoutcome-message-id";
const CONTEXT: &str = "http://hl7.org/fhir/StructureDefinition/operationoutcome-issue-context";
const VALIDATOR: &str = "http://hl7.org/fhir/tools/StructureDefinition/validator-version";

/// What outcomes say about the program that made them, where Java names itself.
pub const VALIDATOR_VERSION: &str =
    concat!("fhir-validator ", env!("CARGO_PKG_VERSION"), " (Rust), following FHIR Validation tool Version 7.0.10");

/// What Java's command line removes: a message about a place for which there is one with the same text, whatever the line.
pub fn without_duplicates(messages: &[ValidationMessage]) -> Vec<&ValidationMessage> {
    let mut known = HashSet::new();
    // JAVA-BUG(same-fault-in-two-lines): the place does not say in which line of NDJSON the resource is. Right would be
    // to compare the line too.
    let mut kept = Vec::new();
    for m in messages {
        budget::look_for_table::<(&String, &String)>(known.len(), known.capacity());
        if m.location.as_ref().is_none_or(|l| known.insert((&m.text, l))) {
            budget::push(&mut kept, m);
        }
    }
    kept
}

/// The outcome of a validation, without duplicates and with generated text. `context` has the words for codes.
pub fn of_validation(messages: &[ValidationMessage], context: &Context) -> Node {
    let messages = without_duplicates(messages);
    let mut text = String::new();
    narrative(&messages, context, &mut |part| text += part);
    let of = |m| {
        budget::look();
        issue(m)
    };
    let mut issues: Vec<Node> = messages.into_iter().map(of).collect();
    if issues.is_empty() {
        issues.push(all_ok());
    }
    outcome(Some(text), vec![validator()], issues)
}

/// Gives the parts of what `compose_dense`, or `compose::xml` without white space, makes of [`of_validation`], without ever having
/// the whole: with many messages, the resource takes several times as much memory as they do. Each message is free when it
/// is written.
pub fn write_validation(mut messages: Vec<ValidationMessage>, context: &Context, as_xml: bool, out: &mut impl FnMut(&str)) {
    let mut kept = without_duplicates(&messages).into_iter().peekable();
    let mut is_kept = messages.iter().map(|m| kept.next_if(|k| std::ptr::eq(*k, m)).is_some()).collect::<Vec<_>>().into_iter();
    drop(kept);
    messages.retain(|_| is_kept.next() == Some(true));
    if as_xml {
        return write_xml(messages, context, out);
    }
    out(r#"{"resourceType":"OperationOutcome","text":{"status":"generated","div":""#);
    narrative(&messages, context, &mut |part| pieces(part).for_each(|piece| out(&escape_json(piece))));
    out(r#""},"extension":["#);
    out(&compose_dense(&validator(), "Extension"));
    out(r#"],"issue":["#);
    let of_issue = type_within("OperationOutcome", "issue").unwrap_or("Element");
    if messages.is_empty() {
        out(&compose_dense(&all_ok(), of_issue));
    }
    for (i, m) in messages.into_iter().enumerate() {
        if i > 0 {
            out(",");
        }
        out(&compose_dense(&issue(&m), of_issue));
        budget::look();
    }
    out("]}");
}

/// A text of any length in parts that can be written one after the other.
fn pieces(mut text: &str) -> impl Iterator<Item = &str> {
    std::iter::from_fn(move || {
        let (piece, rest) = text.split_at(text.floor_char_boundary(64 << 10));
        text = rest;
        Some(piece).filter(|p| !p.is_empty())
    })
}

fn write_xml(messages: Vec<ValidationMessage>, context: &Context, out: &mut impl FnMut(&str)) {
    let mut parts = xml::Parts::begin("OperationOutcome");
    parts.text(|mut part| narrative(&messages, context, &mut part), out);
    parts.element("extension", &validator());
    if messages.is_empty() {
        parts.element("issue", &all_ok());
    }
    for m in messages {
        parts.element("issue", &issue(&m));
        out(&parts.take());
    }
    out(&parts.end());
}

fn all_ok() -> Node {
    simple_issue(Severity::Information, "informational", "All OK")
}

fn validator() -> Node {
    make_extension(VALIDATOR, ("valueString", string(VALIDATOR_VERSION)))
}

/// An outcome with these messages as they are.
pub fn of_messages(messages: &[ValidationMessage]) -> Node {
    outcome(None, Vec::new(), messages.iter().map(issue).collect())
}

/// An outcome that says only what kind of problems there are, as for matchetypes. Without any, it says `ok`.
pub fn of_comparison(messages: &[ValidationMessage], ok: &str) -> Node {
    let mut issues: Vec<Node> = messages.iter().map(|m| simple_issue(m.severity, m.code, &m.text)).collect();
    if issues.is_empty() {
        issues.push(simple_issue(Severity::Information, "informational", ok));
    }
    outcome(None, vec![validator()], issues)
}

/// An outcome that says one thing about a request.
pub fn of_text(severity: Severity, code: &str, text: &str) -> Node {
    let mut div = XhtmlNode::element("div");
    div.attributes.put("xmlns", Some(XHTML_NS.into()));
    div.children.push(plain(text));
    outcome(Some(div.compose()), Vec::new(), vec![simple_issue(severity, code, text)])
}

/// Says which file the outcome is about.
pub fn set_file(outcome: &mut Node, name: &str) {
    crate::tree::add_extension(outcome, make_extension(FILE, ("valueString", string(name))));
}

/// The outcomes for several files, as Java's command line writes them.
pub fn bundle(outcomes: Vec<Node>) -> Node {
    let entries = outcomes.into_iter().map(|o| with(&[("resource", o)])).collect();
    with(&[("resourceType", string("Bundle")), ("type", string("collection")), ("entry", array(entries))])
}

fn outcome(text: Option<String>, extensions: Vec<Node>, issues: Vec<Node>) -> Node {
    let mut all = with(&[("resourceType", string("OperationOutcome"))]);
    if let Some(div) = text {
        set(&mut all, "text", with(&[("status", string("generated")), ("div", string(&div))]));
    }
    for (name, list) in [("extension", extensions), ("issue", issues)] {
        if !list.is_empty() {
            set(&mut all, name, array(list));
        }
    }
    all
}

fn simple_issue(severity: Severity, code: &str, text: &str) -> Node {
    with(&[("severity", string(severity.code())), ("code", string(code)), ("details", with(&[("text", string(text))]))])
}

fn issue(m: &ValidationMessage) -> Node {
    let mut extensions = Vec::new();
    let mut add = |url, value| extensions.push(make_extension(url, value));
    if m.line >= 0 {
        add(LINE, ("valueInteger", number(m.line)));
    }
    if m.col >= 0 {
        add(COLUMN, ("valueInteger", number(m.col)));
    }
    add(SOURCE, ("valueString", string(m.source())));
    if let Some(id) = &m.message_id {
        add(MESSAGE_ID, ("valueCode", string(id)));
    }
    if let Some(c) = &m.context {
        add(CONTEXT, ("valueString", string(c)));
    }
    let details = with(&[("text", string(&m.text))]);
    let mut all = vec![
        ("extension", array(extensions)),
        ("severity", string(m.severity.code())),
        ("code", string(m.code)),
        ("details", details),
    ];
    if let Some(l) = &m.location {
        all.push(("expression", array(vec![string(l)])));
    }
    with(&all)
}

// ---- generated text

fn plain(text: &str) -> XhtmlNode {
    XhtmlNode { content: Some(text.into()), ..XhtmlNode::new(Kind::Text) }
}

fn element(name: &str, children: Vec<XhtmlNode>) -> XhtmlNode {
    XhtmlNode { children, ..XhtmlNode::element(name) }
}

fn with_class(mut e: XhtmlNode, class: &str) -> XhtmlNode {
    e.attributes.put("class", Some(class.into()));
    e
}

/// The display of a code, if a code system that is loaded has one.
fn display(context: &Context, system: &str, code: &str) -> String {
    fn find<'n>(concepts: &'n [Node], code: &str) -> Option<&'n str> {
        let own = |c: &'n Node| (c.str_at("code") == Some(code)).then(|| c.str_at("display")).flatten();
        concepts.iter().find_map(|c| own(c).or_else(|| find(c.list("concept"), code)))
    }
    let system = context.fetch_resource("CodeSystem", system, None);
    let found = system.as_ref().and_then(|s| find(s.node.list("concept"), code));
    found.unwrap_or(code).to_string()
}

/// Java's `OperationOutcomeRenderer`, given out in parts. Without any messages, it is about one that says that all is well.
fn narrative(messages: &[impl Borrow<ValidationMessage>], context: &Context, out: &mut impl FnMut(&str)) {
    out(&format!("<div xmlns=\"{XHTML_NS}\">"));
    let title = element("b", vec![plain("OperationOutcome ")]);
    out(&with_class(element("p", vec![title]), "res-header-id").compose());
    if messages.iter().all(|m| m.borrow().severity == Severity::Information) {
        out(&element("p", vec![plain("All OK")]).compose());
    }
    out("<table class=\"grid\">");
    let mut titles = vec!["Severity", "Location", "Code", "Details", "Diagnostics"];
    titles.extend((!messages.is_empty()).then_some("Source"));
    let bold = |t: &str| element("td", vec![element("b", vec![plain(t)])]);
    out(&element("tr", titles.into_iter().map(bold).collect()).compose());
    let mut words = HashMap::new();
    let mut word = |system: &'static str, code: &'static str| {
        words.entry((system, code)).or_insert_with(|| display(context, system, code)).clone()
    };
    let cell = |text: Option<&str>| element("td", text.iter().map(|t| plain(t)).collect());
    let mut row = |severity: Severity, location: Option<&str>, code: &'static str, text: &str, source: Option<&str>| {
        let mut cells = vec![
            cell(Some(&word("http://hl7.org/fhir/issue-severity", severity.code()))),
            cell(location),
            cell(Some(&word("http://hl7.org/fhir/issue-type", code))),
            cell(Some(text)),
            cell(None),
        ];
        cells.extend(source.map(|s| cell(Some(s))));
        out(&element("tr", cells).compose());
        budget::look();
    };
    for m in messages.iter().map(Borrow::borrow) {
        row(m.severity, m.location.as_deref(), m.code, &m.text, Some(m.source()));
    }
    if messages.is_empty() {
        row(Severity::Information, None, "informational", "All OK", None);
    }
    out("</table></div>");
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::compose::compose_dense;

    fn message(line: i32, location: Option<&str>, text: &str) -> ValidationMessage {
        ValidationMessage::new(Severity::Error, "invalid", (line, 2), location.map(str::to_string), text.into())
    }

    #[test]
    fn removes_what_was_said_about_the_same_place() {
        let all = [message(1, Some("a"), "x"), message(2, Some("a"), "x"), message(3, Some("b"), "x"), message(4, None, "x"), message(5, None, "x")];
        assert_eq!(without_duplicates(&all).iter().map(|m| m.line).collect::<Vec<_>>(), [1, 3, 4, 5]);
    }

    #[test]
    fn writes_the_same_in_parts() {
        let context = Context::new(std::sync::Arc::new(crate::package::Package::default()));
        let mut odd = message(-1, Some(""), "a <b> \"c\" \u{1F600}\u{85}\n &amp; \\");
        (odd.context, odd.terminology, odd.message_id) = (Some("http://a|1".into()), true, Some(String::new()));
        let fine = ValidationMessage::new(Severity::Information, "informational", (3, -1), None, String::new());
        let strange = message(1, Some("\u{1}"), "\u{0} \u{B}\r\u{FFFF}\u{FEFF}\u{A0}&#1; ]]> <!-- -- <br>");
        let lists = [vec![], vec![strange.clone(), message(1, None, " "), strange], vec![fine.clone()], vec![odd.clone()], vec![fine, odd.clone(), message(1, Some("a"), "x"), message(2, Some("a"), "x"), odd]];
        for messages in lists {
            let whole = of_validation(&messages, &context);
            for (as_xml, whole) in [(false, compose_dense(&whole, "")), (true, xml::compose(&whole, false))] {
                let mut parts = String::new();
                write_validation(messages.clone(), &context, as_xml, &mut |part| parts += part);
                assert_eq!(parts, whole);
            }
        }
    }

    #[test]
    fn writes_java_s_form() {
        let mut m = message(1, Some("A.b"), "t");
        m.message_id = Some("ID".into());
        m.col = -1;
        assert_eq!(compose_dense(&of_messages(&[m]), "OperationOutcome"), concat!(
            r#"{"resourceType":"OperationOutcome","issue":[{"extension":[{"url":"http://hl7.org/fhir/StructureDefinition/operationoutcome-issue-line","valueInteger":1},"#,
            r#"{"url":"http://hl7.org/fhir/StructureDefinition/operationoutcome-issue-source","valueString":"InstanceValidator"},"#,
            r#"{"url":"http://hl7.org/fhir/StructureDefinition/operationoutcome-message-id","valueCode":"ID"}],"#,
            r#""severity":"error","code":"invalid","details":{"text":"t"},"expression":["A.b"]}]}"#,
        ));
        assert_eq!(compose_dense(&of_text(Severity::Error, "exception", "a <b>"), "OperationOutcome"), concat!(
            r#"{"resourceType":"OperationOutcome","text":{"status":"generated","div":"<div xmlns=\"http://www.w3.org/1999/xhtml\">a &lt;b&gt;</div>"},"#,
            r#""issue":[{"severity":"error","code":"exception","details":{"text":"a <b>"}}]}"#,
        ));
    }
}
