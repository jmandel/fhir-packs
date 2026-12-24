//! Comparing content with a matchetype: an example whose values can be patterns, and which says with
//! extensions what is optional.

use super::node::{ByElement, El};
use super::text::{decode_loosely, java_list};
use super::{Result, Validator};
use crate::fhirpath::regex::Pattern;
use crate::fhirpath::Focus;
use crate::message::{Severity, ValidationMessage};
use crate::terminology::java::split;
use crate::{timsort, version};
use std::cell::RefCell;

const PREFIX: &str = "http://hl7.org/fhir/tools/StructureDefinition/matchetype";
const OPTIONAL: &str = "http://hl7.org/fhir/tools/StructureDefinition/matchetype-optional";
const COUNT: &str = "http://hl7.org/fhir/tools/StructureDefinition/matchetype-count";
const SORT: &str = "http://hl7.org/fhir/tools/StructureDefinition/matchetype-sort";

const INSTANT: &str = concat!(
    "([0-9]([0-9]([0-9][1-9]|[1-9]0)|[1-9]00)|[1-9]000)-(0[1-9]|1[0-2])-(0[1-9]|[1-2][0-9]|3[0-1])",
    "T([01][0-9]|2[0-3]):[0-5][0-9]:([0-5][0-9]|60)(\\.[0-9]{1,9})?",
    "(Z|(\\+|-)((0[0-9]|1[0-3]):[0-5][0-9]|14:00))"
);
const DATE: &str = concat!(
    "([0-9]([0-9]([0-9][1-9]|[1-9]0)|[1-9]00)|[1-9]000)-(0[1-9]|1[0-2])-(0[1-9]|[1-2][0-9]|3[0-1])",
    "(T([01][0-9]|2[0-3]):[0-5][0-9]:([0-5][0-9]|60)(\\.[0-9]{1,9})?",
    "(Z|(\\+|-)((0[0-9]|1[0-3]):[0-5][0-9]|14:00)))?"
);
const UUID: &str = "urn:uuid:[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}";
const ID: &str = "[A-Za-z0-9\\-\\.]{1,64}";
/// The last class is what Java makes of `[[:blank:|:blank:]]`.
const URL: &str =
    "^(((https?)://)(%[0-9A-Fa-f]{2}|[-()_.!~*';/?:@&=+$,A-Za-z0-9])+)([).!';/?:,][:blank|])?$";
const TOKEN: &str = "[0-9a-zA-Z_][0-9a-zA-Z_\\.\\-]*";

struct Comparison<'a> {
    validator: &'a Validator,
    /// The content can have elements that the matchetype does not.
    is_partial: bool,
    /// The children of elements that were sorted, which stay in that order when the element is compared again.
    sorted: RefCell<ByElement<Vec<El>>>,
}

type List = Vec<ValidationMessage>;

/// Elements with the same name, in the order in which the names first appear.
fn grouped(children: Vec<El>) -> Vec<(String, Vec<El>)> {
    let mut groups: Vec<(String, Vec<El>)> = Vec::new();
    for c in children {
        match groups.iter_mut().find(|(n, _)| *n == c.name) {
            Some((_, list)) => list.push(c),
            None => groups.push((c.name.clone(), vec![c])),
        }
    }
    groups
}

fn is_instruction(e: &El) -> bool {
    // Only extensions have such URLs.
    matches!(e.name.as_str(), "extension" | "modifierExtension") && e.text("url").is_some_and(|u| u.starts_with(PREFIX))
}

fn without_instructions(list: &[El]) -> Vec<El> {
    list.iter().filter(|e| !is_instruction(e)).cloned().collect()
}

/// An item is only optional if a mode makes it so; without modes, `true` and `!mode` do.
fn is_optional(e: &El) -> bool {
    e.extension_text(OPTIONAL).is_some_and(|v| v == "true" || v.starts_with('!'))
}

fn names_in(e: &El, url: &str) -> Vec<String> {
    let text = e.extension_text(url);
    text.map(|t| split(&t, ',').into_iter().map(str::to_string).collect()).unwrap_or_default()
}

fn choices(pattern: &str) -> Vec<&str> {
    split(pattern, '|')
}

fn inner<'p>(pattern: &'p str, prefix: &str) -> Option<&'p str> {
    pattern.strip_prefix(prefix)?.strip_suffix('$')
}

fn is_pattern(expected: &str) -> bool {
    expected.starts_with('$') && expected.ends_with('$')
}

fn has_all(actual: &str, fragments: &[&str]) -> bool {
    let actual = actual.to_lowercase();
    fragments.iter().all(|f| actual.contains(&f.to_lowercase()))
}

/// How messages show what was expected.
fn present(expected: &str) -> String {
    if !is_pattern(expected) {
        return format!("'{expected}'");
    }
    if let Some(p) = inner(expected, "$choice:") {
        return format!("Contains one of {}", java_list(&choices(p)));
    }
    if let Some(p) = inner(expected, "$fragments:") {
        return format!("Contains all of {}", java_list(&choices(p)));
    }
    if let Some(p) = inner(expected, "$external:") {
        return match p.split_once(':') {
            None => format!("Any string (because no external string provided for {p})"),
            Some((name, f)) => {
                let all = java_list(&choices(f));
                format!("Contains all of {all} (because no external string provided for {name})")
            }
        };
    }
    match expected {
        "$$" => "$$".into(),
        "$instant$" => "'An Instant'".into(),
        "$date$" => "'A date'".into(),
        "$uuid$" => "'A Uuid'".into(),
        "$string$" => "'A string'".into(),
        "$id$" => "'An Id'".into(),
        "$url$" => "'A URL'".into(),
        "$token$" => "'A Token'".into(),
        "$version$" => "(anything)".into(),
        "$semver$" => "A semver".into(),
        other => format!("Unhandled template: {other}"),
    }
}

/// Whether a value is what a pattern asks for.
fn matches(actual: &str, expected: &str) -> std::result::Result<bool, String> {
    if !is_pattern(expected) {
        return Ok(actual == expected);
    }
    if let Some(p) = inner(expected, "$choice:") {
        return Ok(choices(p).contains(&actual));
    }
    if let Some(p) = inner(expected, "$fragments:") {
        return Ok(has_all(actual, &choices(p)));
    }
    if let Some(p) = inner(expected, "$external:") {
        return Ok(p.split_once(':').is_none_or(|(_, f)| has_all(actual, &choices(f))));
    }
    let fits = |pattern| -> std::result::Result<bool, String> {
        let compiled = Pattern::new(pattern).map_err(|e| e.to_string())?;
        compiled.matches(actual).map_err(|e| e.to_string())
    };
    Ok(match expected {
        "$$" | "$version$" => true,
        "$instant$" => fits(INSTANT)?,
        "$date$" => fits(DATE)?,
        "$uuid$" => fits(UUID)?,
        "$string$" => actual.trim_matches(|c| c <= ' ') == actual,
        "$id$" => fits(ID)?,
        "$url$" => fits(URL)?,
        "$token$" => fits(TOKEN)?,
        "$semver$" => version::parse(actual, false).is_some_and(|v| v.patch.is_some()),
        other => return Err(format!("Unhandled template: {other}")),
    })
}

fn report(m: &mut List, path: &str, el: &El, text: String) {
    let at = (el.line, el.col);
    m.push(ValidationMessage::new(Severity::Error, "value", at, Some(path.to_string()), text));
}

fn report_different(m: &mut List, path: &str, el: &El, what: String, expected: Option<&str>, actual: &str) {
    let expected = expected.map_or("null".into(), present);
    report(m, path, el, format!("{what}: expected {expected} but found '{actual}'"));
}

impl Validator {
    /// Compares content with a matchetype, and says how they differ.
    pub fn compare_with_matchetype(&self, expected: &El, actual: &El) -> std::result::Result<List, String> {
        self.compare_at("$", expected, actual)
    }

    /// The same, with a name for the content in messages.
    pub(super) fn compare_at(&self, path: &str, expected: &El, actual: &El) -> std::result::Result<List, String> {
        let is_partial = expected.extension_text(PREFIX).as_deref() == Some("partial");
        let mut m = List::new();
        let compared = Comparison { validator: self, is_partial, sorted: RefCell::default() }.elements(&mut m, path, expected, actual);
        self.caught(compared)?;
        match self.state.borrow().missing.first() {
            Some(what) => Err(what.clone()),
            None => Ok(m),
        }
    }
}

impl Comparison<'_> {
    fn elements(&self, m: &mut List, path: &str, expected: &El, actual: &El) -> Result<bool> {
        crate::budget::look();
        let mut ok = true;
        self.sort(actual, expected)?;
        let children = self.sorted.borrow().get(&actual.key()).cloned();
        let children = children.unwrap_or_else(|| actual.all_children().collect());
        let optional = names_in(expected, OPTIONAL);
        let counted = names_in(expected, COUNT);
        let wanted = grouped(expected.all_children().collect());
        let found = grouped(children);
        for (name, list) in &found {
            if let Some((_, own)) = wanted.iter().find(|(n, _)| n == name) {
                let path = format!("{path}.{name}");
                let count_only = counted.contains(name);
                ok &= self.properties(m, &path, &without_instructions(own), list, count_only, actual)?;
            } else if !self.is_partial {
                report(m, path, actual, format!("properties differ at {path}: unexpected element {name}"));
                ok = false;
            }
        }
        for (name, list) in &wanted {
            let can_be_missing = list.iter().all(|e| is_instruction(e) || is_optional(e))
                || name == "$optional$"
                || optional.iter().any(|o| o == "*" || o == name);
            if !can_be_missing && !found.iter().any(|(n, _)| n == name) {
                report(m, path, actual, format!("properties differ at {path}: missing element {name}"));
                ok = false;
            }
        }
        Ok(ok)
    }

    /// Sorts the content by the expressions that the matchetype gives.
    fn sort(&self, actual: &El, expected: &El) -> Result<()> {
        for e in expected.children_named("extension").iter().filter(|e| e.text("url").as_deref() == Some(SORT)) {
            let part = |name: &str| {
                let parts = e.children_named("extension");
                parts.iter().rfind(|p| p.text("url").as_deref() == Some(name)).and_then(|p| p.text("value"))
            };
            let (Some(name), Some(expression)) = (part("element"), part("expression")) else { continue };
            let before = self.sorted.borrow().get(&actual.key()).cloned();
            let mut children = before.unwrap_or_else(|| actual.all_children().collect());
            let value = |e: &El| -> Result<String> {
                // What cannot be read is only an error if there is something to compare.
                let parsed = self.validator.parse(&expression)?;
                let focus = Focus::new(e.item(), e.item(), e.item());
                Ok(self.validator.engine.evaluate_to_string(&parsed, &focus, &super::host::Functions)?)
            };
            let index = |e: &El| e.index.map_or(-1, |i| i as i64);
            timsort::sort(&mut children, &mut |a: &El, b: &El| -> Result<_> {
                if a.name != name || b.name != name {
                    return Ok(index(a).cmp(&index(b)));
                }
                Ok(crate::terminology::java::compare(&value(a)?, &value(b)?))
            })?;
            self.sorted.borrow_mut().insert(actual.key(), children);
        }
        Ok(())
    }

    fn properties(
        &self,
        m: &mut List,
        path: &str,
        expected: &[El],
        actual: &[El],
        count_only: bool,
        parent: &El,
    ) -> Result<bool> {
        let (wanted, found) = (expected.len(), actual.len());
        let differs = |m: &mut List, what: &str| {
            let text = format!("{what} differs at {path}");
            report_different(m, path, parent, text, Some(&wanted.to_string()), &found.to_string());
        };
        if count_only {
            if found != wanted {
                differs(m, "item count");
            }
            return Ok(found == wanted);
        }
        if let ([e], [a]) = (expected, actual) {
            return self.value(m, path, e, a);
        }
        if self.is_partial {
            return self.find_all(m, path, expected, actual, parent);
        }
        let mut ok = true;
        let optional = expected.iter().filter(|e| is_optional(e)).count();
        if found > wanted || found < wanted - optional {
            ok = false;
            differs(m, "array item count");
        }
        let mut at = 0;
        for (i, e) in expected.iter().enumerate() {
            if at >= found {
                if i < wanted - optional || !is_optional(e) {
                    ok = false;
                    let text = format!("One or more array items did not match at {path} starting at index {i}");
                    report(m, path, parent, text);
                }
                continue;
            }
            let mut own = List::new();
            if self.value(&mut own, &format!("{path}[{i}]"), e, &actual[at])? {
                at += 1;
            } else if !is_optional(&expected[at]) {
                m.extend(own);
                ok = false;
                break;
            }
        }
        if at < found {
            report(m, path, parent, format!("Unexpected Node found in array at '{path}' at index {at}"));
            ok = false;
        }
        Ok(ok)
    }

    /// Looks for the expected items among the others, in the same order.
    fn find_all(&self, m: &mut List, path: &str, expected: &[El], actual: &[El], parent: &El) -> Result<bool> {
        let mut ok = true;
        let mut at = 0;
        for (i, e) in expected.iter().enumerate() {
            let mut why = Vec::new();
            let mut is_found = false;
            while !is_found && at < actual.len() {
                let mut own = List::new();
                is_found = self.value(&mut own, &format!("{path}[{i}]"), e, &actual[at])?;
                if !is_found {
                    let texts: Vec<&str> = own.iter().map(|x| x.text.as_str()).collect();
                    why.push(format!("actual[{at}] != expected[{i}]: {}", texts.join(";")));
                }
                at += 1;
            }
            if !is_found {
                ok = false;
                let why = why.join("\r\n");
                report(m, path, parent, format!("The expected item at {path} at index {i} was not found: {why}"));
            }
        }
        Ok(ok)
    }

    fn value(&self, m: &mut List, path: &str, expected: &El, actual: &El) -> Result<bool> {
        let context = &self.validator.context;
        let (wanted, found) = (expected.fhir_type(context), actual.fhir_type(context));
        if wanted != found {
            let text = format!("properties differ at {path}");
            report_different(m, path, expected, text, Some(&wanted), &found);
            return Ok(false);
        }
        let is_primitive = |e: &El| e.is_primitive(context).unwrap_or(false);
        if is_primitive(expected) && is_primitive(actual) && wanted != "xhtml" {
            let (e, a) = (expected.value.as_deref(), actual.value.as_deref());
            let same = match (e, a) {
                (Some(e), Some(a)) => matches(a, e)? || (wanted == "base64Binary" && same_bytes(e, a)),
                _ => e == a,
            };
            if !same {
                let text = format!("{found} property values differ at {path}");
                report_different(m, path, expected, text, e, a.unwrap_or("null"));
                return Ok(false);
            }
        }
        self.elements(m, path, expected, actual)
    }
}

fn same_bytes(a: &str, b: &str) -> bool {
    let (a, b) = (decode_loosely(a), decode_loosely(b));
    !a.is_empty() && a == b
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn values_match_patterns() {
        let fits = |a: &str, e: &str| matches(a, e).unwrap();
        assert!(fits("b", "$choice:a|b$") && !fits("c", "$choice:a|b$") && fits("a$", "a$"));
        assert!(fits("One two", "$fragments:TWO|one$") && fits("x", "$external:1$"));
        assert!(!fits("x", "$external:1:y$") && fits("2024-01-01", "$date$") && !fits(" x", "$string$"));
        assert!(fits("http://a.org/b", "$url$") && fits("1.0.0", "$semver$") && matches("x", "$other$").is_err());
    }

    #[test]
    fn patterns_are_described() {
        assert_eq!(present("$choice:a|b$"), "Contains one of [a, b]");
        let external = "Contains all of [y] (because no external string provided for 1)";
        assert_eq!(present("$external:1:y$"), external);
    }
}
