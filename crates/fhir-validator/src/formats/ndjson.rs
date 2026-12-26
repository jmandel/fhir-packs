//! NDJSON: a resource on every line.

use super::{Fragment, Options, Parsed, Result};
use crate::context::{self, Context};
use crate::message::{Severity, ValidationMessage};
use crate::msg;
use crate::parse_json;

/// Reads content. Java does not check the lines while it reads them, and fails if one of them is not a resource. Ours says so
/// about that line, in the words for JSON, unless `unchecked`.
pub fn parse(context: &Context, source: &str, unchecked: bool) -> Result<Parsed> {
    let source = source.replace('\u{feff}', "");
    let mut parsed = Parsed::default();
    for (i, line) in source.strip_suffix('\n').unwrap_or(&source).split('\n').enumerate() {
        if source.is_empty() {
            break;
        }
        let line = line.strip_suffix('\r').unwrap_or(line);
        if line.chars().all(|c| c <= ' ') {
            let mut fragment = Fragment::new("item", "", &[]);
            let text = msg!("NDJSON_EMPTY_LINE_WARNING");
            let at = (i as i32 + 1, 1);
            fragment.messages.push(ValidationMessage::new(Severity::Warning, "informational", at, None, text));
            crate::budget::push(&mut parsed.fragments, fragment);
            continue;
        }
        // JAVA-BUG(ndjson-is-not-checked): the parser of a line does not report what it finds. Right would be to check it
        // as in a file of its own.
        let options = parse_json::Options { first_line: i as i32, ..Options::nested() };
        let mut fragment = Fragment::focus("json", line.as_bytes());
        match super::catching(!unchecked, || parse_json::parse(context, line, options)) {
            Ok((tree, _)) => fragment.tree = tree,
            Err(e) if unchecked || context::is_refused() => {
                return Err(match e.starts_with("Error parsing JSON source") {
                    true => format!("java.io.IOException: {e}"),
                    false => e,
                });
            }
            Err(e) => {
                let text = msg!("Error_parsing_JSON_", crate::message::reason(&e));
                fragment.messages.push(ValidationMessage::new(Severity::Fatal, "invalid", (i as i32 + 1, 1), None, text));
            }
        }
        crate::budget::push(&mut parsed.fragments, fragment);
    }
    Ok(parsed)
}
