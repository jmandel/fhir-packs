//! The forms in which results are written, as Java's renderers do it (`org.hl7.fhir.validation.service.renderers`).
//!
//! Own texts: what the command line says besides Java's words.

use fhir_validator::compose::{compose, xml};
use fhir_validator::context::Context;
use fhir_validator::library::Choice;
use fhir_validator::message::{Reason, Severity, ValidationMessage};
use fhir_validator::operation_outcome::{self, without_duplicates, VALIDATOR_VERSION};
use std::fmt::Write;
use std::sync::Arc;

#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub enum Style {
    #[default]
    Text,
    Json,
    Xml,
    Csv,
    Compact,
    /// A file for each source, in a folder that has to exist.
    CompactSplit,
    EslintCompact,
    /// Ours: a JSON object for each file, on a line of its own, and nothing else.
    JsonLines,
}

impl Style {
    /// `None` if Java does not know it. It then says so, and takes the usual one.
    pub fn named(name: &str) -> Option<Style> {
        Some(match name {
            "json" => Style::Json,
            "xml" => Style::Xml,
            "csv" => Style::Csv,
            "compact" => Style::Compact,
            "compact-split" => Style::CompactSplit,
            "eslint-compact" => Style::EslintCompact,
            "json-lines" => Style::JsonLines,
            _ => return None,
        })
    }

    /// The one that goes with a file, if none was asked for.
    pub fn of_file(output: Option<&str>) -> Style {
        match output {
            None => Style::Text,
            Some(name) if name.ends_with(".json") => Style::Json,
            Some(_) => Style::Xml,
        }
    }
}

/// What was found in a file.
pub struct Outcome<'a> {
    pub file: &'a str,
    pub messages: &'a [ValidationMessage],
    /// The packages, if they were chosen for this file.
    pub choice: Option<&'a Choice>,
    pub contexts: &'a dyn Fn(Option<&Choice>) -> Arc<Context>,
}

impl Outcome<'_> {
    /// Nobody keeps the packages until everything is shown: there may not be room for all.
    fn context(&self) -> Arc<Context> {
        (self.contexts)(self.choice)
    }
}

/// What the options say about the text.
#[derive(Debug, Clone, Copy, Default)]
pub struct Details {
    pub message_ids: bool,
    pub crumb_trails: bool,
}

/// `Fatal`, `Error` and so on.
fn severity(s: Severity) -> &'static str {
    match s {
        Severity::Fatal => "Fatal",
        Severity::Error => "Error",
        Severity::Warning => "Warning",
        Severity::Information => "Information",
    }
}

fn short(s: Severity) -> &'static str {
    match s {
        Severity::Fatal => "fatal",
        Severity::Error => "error",
        Severity::Warning => "warn",
        Severity::Information => "info",
    }
}

/// An entry of the result. Without any message there is one that says so.
struct Issue<'a> {
    severity: Severity,
    line: i32,
    col: i32,
    path: Option<&'a str>,
    text: &'a str,
    id: Option<&'a str>,
    profile: Option<&'a str>,
    message: Option<&'a ValidationMessage>,
}

fn issues<'a>(o: &Outcome<'a>) -> Vec<Issue<'a>> {
    let of = |m: &'a ValidationMessage| Issue {
        severity: m.severity,
        // Positions that are not known are left out of the resource, which Java reads again.
        line: m.line.max(-1),
        col: m.col.max(-1),
        path: m.location.as_deref(),
        text: &m.text,
        id: m.message_id.as_deref(),
        profile: m.context.as_deref(),
        message: Some(m),
    };
    let all: Vec<Issue> = without_duplicates(o.messages).into_iter().map(of).collect();
    if !all.is_empty() {
        return all;
    }
    vec![Issue { severity: Severity::Information, line: -1, col: -1, path: None, text: "All OK", id: None, profile: None, message: None }]
}

pub fn count_errors(messages: &[ValidationMessage]) -> usize {
    without_duplicates(messages).iter().filter(|m| m.severity.is_error()).count()
}

/// The content of the output, but for [`Style::CompactSplit`], which has a file for each source, and
/// [`Style::JsonLines`]. `date` is the time at which the program started, as Java writes it.
pub fn render(style: Style, all: &[Outcome], is_bundle: bool, details: Details, date: &str) -> String {
    let mut out = String::new();
    match style {
        Style::Json | Style::Xml => {
            let outcome = |o: &Outcome| {
                let mut node = operation_outcome::of_validation(o.messages, &o.context());
                operation_outcome::set_file(&mut node, o.file);
                node
            };
            let node = match all {
                [one] if !is_bundle => outcome(one),
                _ => operation_outcome::bundle(all.iter().map(outcome).collect()),
            };
            return match style {
                Style::Json => compose(&node, if is_bundle { "Bundle" } else { "OperationOutcome" }),
                _ => xml::compose(&node, true),
            };
        }
        Style::Csv => {
            out += "file, line, col, level, message";
            out += if details.message_ids { "message-id\n" } else { "\n" };
        }
        _ => {}
    }
    for o in all {
        match style {
            Style::Csv => csv(&mut out, o, details),
            Style::Compact => {
                let _ = write!(out, "\n{}\n{} {date}\n", "-".repeat(82), o.file);
                compact(&mut out, o, details);
                out.push('\n');
            }
            Style::EslintCompact => {
                for i in issues(o) {
                    let _ = writeln!(out, "{}: line {}, col{}, {} - {}", o.file, i.line, i.col, severity(i.severity), i.text);
                }
            }
            _ => text(&mut out, o, all.len() > 1, details),
        }
    }
    out
}

// JAVA-BUG(forms-of-the-output): right would be quotation marks around each field, those inside doubled, and a comma in the head.
fn csv(out: &mut String, o: &Outcome, details: Details) {
    let place = |n: i32| if n == -1 { String::new() } else { n.to_string() };
    for i in issues(o) {
        let _ = write!(out, "{}, {}, {}, {}, \"{}\"", o.file, place(i.line), place(i.col), severity(i.severity), i.text);
        if details.message_ids {
            let _ = write!(out, ",{}", i.id.unwrap_or("null"));
        }
        out.push('\n');
    }
}

fn message_id(i: &Issue, details: Details) -> String {
    if details.message_ids { format!(" {{{}}}", i.id.unwrap_or("null")) } else { String::new() }
}

/// The lines about a file in the compact form, by place.
fn compact(out: &mut String, o: &Outcome, details: Details) {
    let mut lines: Vec<(Vec<u16>, String)> = Vec::new();
    for i in issues(o) {
        let path = i.path.unwrap_or("n/a");
        let shown = format!("[{}, {}] {path}: {} - {}{}", i.line, i.col, severity(i.severity), i.text, message_id(&i, details));
        // Java sorts the texts with the numbers in front, filled up with zeros.
        let key = format!("{:0>8}:{:0>8}:{path}|{shown}", i.line, i.col);
        // JAVA-BUG(path-cut-at-a-bar): it then shows what is after the first bar, also if that is one in the path (the
        // URL of an extension with a version). Right would be to sort by the key and show the line as it is.
        let shown = key.split_once('|').map_or(shown, |(_, after)| after.to_string());
        lines.push((key.encode_utf16().collect(), shown));
    }
    lines.sort();
    for (_, l) in lines {
        *out += &l;
        out.push('\n');
    }
}

/// The name and content of the file for a source, or no content if there is nothing to say and the file should not exist.
pub fn split(o: &Outcome, details: Details, date: &str) -> (String, Option<String>) {
    let name = o.file.rsplit('/').next().unwrap_or(o.file);
    // JAVA-BUG(result-file-that-is-deleted): right would be the whole name, and to ask all messages whether it is a success.
    let base = name.rsplit_once('.').map_or(name, |(b, _)| b);
    if is_success(o) {
        return (format!("{base}.txt"), None);
    }
    let mut out = format!("{name} {date}:\n");
    compact(&mut out, o, details);
    (format!("{base}.txt"), Some(out))
}

/// Java's `isSuccess`, which looks at the first issue.
fn is_success(o: &Outcome) -> bool {
    let first = without_duplicates(o.messages).into_iter().next();
    first.is_none_or(|m| m.severity == Severity::Information && m.code == "informational")
}

fn text(out: &mut String, o: &Outcome, among_others: bool, details: Details) {
    let all = issues(o);
    let count = |f: fn(Severity) -> bool| all.iter().filter(|i| f(i.severity)).count();
    let errors = count(Severity::is_error);
    let length = o.file.encode_utf16().count();
    let line = "-".repeat((length + 6).max(38));
    if among_others {
        let _ = writeln!(out, "-- {} --{line}", o.file);
    }
    let state = if errors == 0 { "Success" } else { "*FAILURE*" };
    let _ = writeln!(out, "{state}: {errors} errors, {} warnings, {} notes", count(|s| s == Severity::Warning), count(|s| s == Severity::Information));
    for i in &all {
        let place = match (i.path.filter(|p| !p.is_empty()), i.line, i.col) {
            (Some(p), line, col) if line >= 0 && col >= 0 => format!(" @ {p} (line {line}, col{col})"),
            (Some(p), ..) => format!(" @ {p}"),
            (None, line, col) if i.severity == Severity::Information && (line == -1 || col == -1) => String::new(),
            (None, line, col) => format!(" @ line {line}, col{col}"),
        };
        let against = i.profile.map_or(String::new(), |p| format!(", validating against {}", standard(p, o)));
        let _ = writeln!(out, "  {}{place}: {}{against}{}", severity(i.severity), i.text, message_id(i, details));
        let Some(m) = i.message.filter(|m| !m.slice_info.is_empty() && (details.crumb_trails || m.critical)) else { continue };
        for s in m.slice_info.iter() {
            let _ = writeln!(out, "    slice {}: {}", short(s.severity), s.text);
            for e in s.slice_info.iter().filter(|e| e.severity.is_error()) {
                let _ = writeln!(out, "    - {}", summary(e));
            }
        }
    }
    if among_others {
        let _ = writeln!(out, "---{}---{line}\n", "-".repeat(length));
    }
}

/// What a profile belongs to.
fn standard(profile: &str, o: &Outcome) -> String {
    if profile.starts_with("http://hl7.org/fhir/StructureDefinition/") {
        return "Base FHIR Standard".into();
    }
    match o.context().fetch_any(profile).and_then(|(_, r)| r.package) {
        Some(p) => format!("{} v{}", p.title.as_deref().unwrap_or("null"), p.version),
        None => profile.into(),
    }
}

fn summary(m: &ValidationMessage) -> String {
    let place = if m.line >= 0 && m.col >= 0 { format!(" (line {}, col{}): ", m.line, m.col) } else { ": ".into() };
    let server = m.server.as_ref().map_or(String::new(), |s| format!(" (src = {s})"));
    format!("{}{place}{}{server}", m.location.as_deref().unwrap_or("null"), m.text)
}

// ---- HTML

/// Stands for an end of line within a message. The others are written as in Windows.
const BREAK: &str = "\u{1}";

fn escaped(text: &str) -> String {
    text.replace('\n', BREAK).replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

/// Why an element does not match.
fn reason(m: &ValidationMessage) -> String {
    match &m.reason {
        Reason::Messages => reasons(&m.slice_info),
        Reason::Introduced(text) => text.clone() + &reasons(&m.slice_info),
        Reason::Expression(text) => format!("discriminator = {}", escaped(text)),
    }
}

/// Why an element does not match, as Java keeps it with a message.
pub fn slice_html(m: &ValidationMessage) -> String {
    reason(m).replace(BREAK, "\n")
}

/// Why slices do not fit, as a list.
fn reasons(list: &[ValidationMessage]) -> String {
    let one = |m: &ValidationMessage| {
        let place = m.location.as_deref().unwrap_or("null");
        match (m.slicing_hint, m.severity.is_error()) {
            (true, _) => Some(format!("<li>{place}: {}</li>", reason(m))),
            (_, true) => Some(format!("<li>{place}: {}</li>", escaped(&m.text))),
            _ => None,
        }
    };
    format!("<ul>{}</ul>", list.iter().filter_map(one).collect::<Vec<_>>().join(", "))
}

const HEAD: &str = r#"<!DOCTYPE HTML>
<html xmlns="http://www.w3.org/1999/xhtml" xml:lang="en" lang="en">
<head>
  <title>Validation Results</title>
  <link href="http://hl7.org/fhir/fhir.css" rel="stylesheet"/>
  <style>
    span.flip  { background-color: #4CAF50; color: white; border: solid 1px #a6d8a8; padding: 2px }
  </style>
  <script>
    function flip(id) {
      var span = document.getElementById('s'+id);
      var div = document.getElementById(id);
      if (document.getElementById('s'+id).innerHTML == 'Show Reasoning') {
        div.style.display = 'block';
        span.innerHTML = 'Hide Reasoning';
      } else {
        div.style.display = 'none';
        span.innerHTML = 'Show Reasoning';
      }
    }
  </script>
</head>
<body style="margin: 20px; background-color: #ffffff">
 <h1>Validation Results</h1>
"#;

/// The page of `-html-output`. It has all messages, also those that are in the other forms only once.
pub fn html(all: &[Outcome], date: &str, milliseconds: u128) -> String {
    // Of the same file only the last results are kept, in the place of the first.
    let mut records: Vec<&Outcome> = Vec::new();
    for o in all {
        match records.iter_mut().find(|r| r.file == o.file) {
            Some(r) => *r = o,
            None => records.push(o),
        }
    }
    let counts = |o: &Outcome| {
        let count = |f: &dyn Fn(&ValidationMessage) -> bool| o.messages.iter().filter(|m| f(m)).count();
        let hints = count(&|m| m.severity == Severity::Information && !m.signpost);
        [count(&|m| m.severity.is_error()), count(&|m| m.severity == Severity::Warning), hints]
    };
    let total = records.iter().map(|o| counts(o)).fold([0; 3], |a, b| [a[0] + b[0], a[1] + b[1], a[2] + b[2]]);
    let many = |n: usize, what: &str| format!("{n} {what}{}", if n == 1 { "" } else { "s" });
    let mut out = String::from(HEAD);
    let (e, w, h) = (many(total[0], "error"), many(total[1], "warning"), many(total[2], "hint"));
    let _ = writeln!(out, " <p>{e}, {w}, {h}. Generated {date} by Validator {VALIDATOR_VERSION} ({milliseconds}ms)</p>");
    out += " <table class=\"grid\">\n   <tr>\n     <td><b>Filename</b></td><td><b>Errors</b></td><td><b>Warnings</b></td><td><b>Hints</b></td>\n   </tr>\n";
    for (i, o) in records.iter().enumerate() {
        let [e, w, h] = counts(o);
        let colour = if e == 0 { "#EFFFEF" } else { "#ffcccc" };
        let _ = writeln!(
            out,
            "   <tr style=\"background-color: {colour}\">\n     <td><a href=\"#;{}\"><b>{}</b></a></td><td><b>{e}</b></td><td><b>{w}</b></td><td><b>{h}</b></td>\n   </tr>",
            i + 1,
            escaped(o.file)
        );
    }
    out += "</table>\n";
    let mut id = 0;
    for (i, o) in records.iter().enumerate() {
        let link = if ["http://", "https://", "urn:"].iter().any(|s| o.file.starts_with(s)) { o.file.to_string() } else { format!("file:{}", o.file) };
        let _ = writeln!(out, "<hr/>\n<a name=\"l{}\"> </a>\n<h2><a href=\"{link}\">{}</a></h2>", i + 1, escaped(o.file));
        if o.messages.is_empty() {
            out += "<p>No Issues detected</p>\n";
            continue;
        }
        out += " <table class=\"grid\">\n   <tr>\n     <td><b>Path</b></td><td><b>Severity</b></td><td><b>Message</b></td>\n   </tr>\n";
        for m in o.messages {
            id += 1;
            row(&mut out, m, id);
        }
        out += "</table>\n";
    }
    out.replace('\n', "\r\n").replace(BREAK, "\n")
}

fn row(out: &mut String, m: &ValidationMessage, id: usize) {
    let place = if m.line > 0 { format!(" (l{}/c{})", m.line, m.col) } else { String::new() };
    let path = m.location.as_ref().map_or(String::new(), |l| format!("{l}{place}"));
    let level = match () {
        () if m.slicing_hint => "Slicing Information",
        () if m.signpost => "Process Info",
        () => m.severity.code(),
    };
    let colour = match m.severity {
        _ if m.signpost => "#d6feff",
        Severity::Error => "#ffcccc",
        Severity::Fatal => "#ff9999",
        Severity::Warning => "#ffebcc",
        Severity::Information => "#ffffe6",
    };
    let text = escaped(&m.text);
    let _ = write!(out, "   <tr style=\"background-color: {colour}\">\n     <td><b>{path}</b></td><td><b>{level}</b></td>");
    let _ = match m.slicing_hint {
        true => writeln!(
            out,
            "<td><b>{text}</b> <span id=\"sm{id}\" class=\"flip\" onclick=\"flip('m{id}')\">Show Reasoning</span><div id=\"m{id}\" style=\"display: none\"><p>&nbsp;</p>{}</div></td>",
            reason(m)
        ),
        false => writeln!(out, "<td title=\"{}\"><b>{text}</b></td>", m.message_id.as_deref().unwrap_or("null")),
    };
    out.push_str("   </tr>\n");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_reason_is_a_text_an_expression_or_a_list() {
        let message = |text: &str| ValidationMessage::new(Severity::Error, "invalid", (5, 7), Some("Patient".into()), text.to_string());
        let hint = |reason: Reason, behind: Vec<ValidationMessage>| ValidationMessage { slicing_hint: true, reason, slice_info: behind.into(), ..message("Hint") };
        let expression = hint(Reason::Expression("true and a < 1".into()), Vec::new());
        assert_eq!(reason(&expression), "discriminator = true and a &lt; 1");
        assert_eq!(reason(&hint(Reason::Messages, vec![message("Bad")])), "<ul><li>Patient: Bad</li></ul>");
        let nested = hint(Reason::Introduced("None fits".into()), vec![expression, message("Bad")]);
        assert_eq!(reason(&nested), "None fits<ul><li>Patient: discriminator = true and a &lt; 1</li>, <li>Patient: Bad</li></ul>");
    }

    #[test]
    fn a_compact_line_begins_after_the_first_bar() {
        let message = |path: &str| ValidationMessage::new(Severity::Error, "invalid", (5, 7), Some(path.into()), "Bad".to_string());
        let messages = [message("Patient.name"), message("Patient.extension[0][url='http://example.org/x|1']")];
        let outcome = Outcome { file: "a.json", messages: &messages, choice: None, contexts: &|_| unreachable!() };
        let mut out = String::new();
        compact(&mut out, &outcome, Details::default());
        assert_eq!(out, "1']|[5, 7] Patient.extension[0][url='http://example.org/x|1']: Error - Bad\n[5, 7] Patient.name: Error - Bad\n");
    }
}
