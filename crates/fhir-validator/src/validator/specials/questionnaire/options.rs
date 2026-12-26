//! Checks of answers that have to come from a list.

use super::model::Question;
use super::response::Checker;
use crate::characters::JavaText;
use crate::fhirpath::text::ParseNumber;
use crate::json::Node;
use crate::message::{Severity, ValidationMessage};
use crate::terminology::java;
use crate::terminology::model::{Coding, Rule, ValueSet};
use crate::terminology::{ErrorClass, ValidationOptions, ValidationResult};
use crate::tree::{self, Choice};
use crate::validator::node::El;
use crate::validator::path::Path;
use crate::validator::report::Messages;
use crate::validator::{Failure, Result};
use crate::{hint, rule, tx, warning};
use std::rc::Rc;
use std::sync::Arc;

const EXCLUSIVE: &str = "http://hl7.org/fhir/StructureDefinition/questionnaire-optionExclusive";

impl Checker<'_> {
    /// Checks an answer to a question with a choice of answers, by the type of the answer.
    pub fn check_choice(
        &self,
        m: &mut Messages,
        question: Question,
        answer: &El,
        path: &Rc<Path>,
        type_name: &str,
        count: usize,
    ) -> Result<bool> {
        let Some(value) = answer.all_children().find(|c| c.name.starts_with("value")) else { return Ok(true) };
        let has_options = !question.options().is_empty();
        match type_name {
            "Coding" if has_options => {
                // JAVA-BUG(errors-that-do-not-count): the outcome of this one does not count. Right would be that it
                // does.
                self.check_coding_option(m, question, &value, path, count)?;
                Ok(true)
            }
            "Coding" => match question.value_set() {
                Some(url) => self.check_in_value_set(m, question, &value, path, url),
                None => {
                    hint!(m, "invariant", (&value, path.literal()), false, "Questionnaire_QR_Item_NoOptions");
                    Ok(true)
                }
            },
            "string" => Ok(self.check_string_option(m, question, &value, path)),
            "integer" => self.check_simple_option(m, question, &value, path, "integer"),
            // JAVA-BUG(errors-that-do-not-count): the outcome of these does not count. Right would be that it does.
            other => self.check_simple_option(m, question, &value, path, other).map(|_| true),
        }
    }

    fn check_simple_option(
        &self,
        m: &mut Messages,
        question: Question,
        value: &El,
        path: &Rc<Path>,
        type_name: &str,
    ) -> Result<bool> {
        let at = || (value, path.literal());
        let (label, unchecked) = match type_name {
            "integer" => ("Integer", "Questionnaire_QR_Item_IntNoOptions"),
            "date" => ("Date", "Questionnaire_QR_Item_DateNoOptions"),
            _ => ("Time", "Questionnaire_QR_Item_TimeNoOptions"),
        };
        if question.options().is_empty() {
            hint!(m, "invariant", at(), false, unchecked);
            return Ok(true);
        }
        // Java makes a value of the type of the answer for an option that has none.
        let stated = question.options().iter().map(|o| tree::stated_choice(o, "value"));
        let options: Vec<Option<Choice>> =
            stated.filter(|v| v.as_ref().is_none_or(|v| v.type_name == type_name)).collect();
        if options.is_empty() && question.constraint() != "optionsOrString" {
            let id = format!("Questionnaire_QR_Item_NoOptions{label}");
            return Ok(rule!(m, "invariant", at(), false, &id));
        }
        let text = value.value.as_deref();
        let number = |t: Option<&str>| t.and_then(|t| t.parse_number::<i32>().ok());
        let mut found = false;
        for option in options {
            // `option-without-a-value` in docs/adjudications.json: Java ends here.
            let Some(own) = option.as_ref().and_then(|o| o.text()) else { continue };
            found = match type_name {
                "integer" => {
                    let wanted = number(text).ok_or_else(|| {
                        let why = text.map_or("Cannot parse null string".into(), |t| format!("For input string: \"{t}\""));
                        Failure::Exception(why)
                    })?;
                    number(Some(own)) == Some(wanted)
                }
                _ => Some(own) == text,
            };
            if found {
                break;
            }
        }
        let id = format!("Questionnaire_QR_Item_No{label}");
        Ok(rule!(m, "invariant", at(), found, &id, text))
    }

    fn check_string_option(&self, m: &mut Messages, question: Question, value: &El, path: &Rc<Path>) -> bool {
        let at = || (value, path.literal());
        let text = value.value.as_deref();
        let constraint = question.constraint();
        let open = constraint == "optionsOrString";
        let options: Vec<Choice> = question.options().iter().filter_map(|o| tree::stated_choice(o, "value")).collect();
        if question.options().is_empty() {
            if question.value_set().is_none() {
                hint!(m, "invariant", at(), false, "Questionnaire_QR_Item_StringNoOptions");
            } else if !open {
                let id = "Questionnaire_QR_Item_StringNotAllowed";
                return rule!(m, "invariant", at(), false, id, question.link_id(), constraint);
            }
            return true;
        }
        if open {
            // Someone who types the name of an option probably means the option.
            let names_option = |o: &Choice| {
                let coding = o.value.filter(|_| o.type_name == "Coding");
                let is = |name: &str| {
                    let own = coding.and_then(|c| c.str_at(name)).filter(|s| !s.is_empty());
                    own.zip(text).is_some_and(|(a, b)| java::eq_ignore_case(a, b))
                };
                is("display") || is("code")
            };
            let found = options.iter().any(names_option);
            return warning!(m, "invariant", at(), !found, "QUESTIONNAIRE_QR_ITEM_STRING_IN_CODING", text);
        }
        let mut strings = options.iter().filter(|o| o.type_name == "string").peekable();
        if strings.peek().is_none() {
            return rule!(m, "invariant", at(), false, "Questionnaire_QR_Item_NoOptionsString");
        }
        let found = strings.any(|o| o.text().is_some_and(|own| Some(own) == text));
        rule!(m, "invariant", at(), found, "Questionnaire_QR_Item_NoString", text)
    }

    fn check_coding_option(
        &self,
        m: &mut Messages,
        question: Question,
        value: &El,
        path: &Rc<Path>,
        count: usize,
    ) -> Result<bool> {
        let at = || (value, path.literal());
        let mut options: Vec<(Coding, Option<&Node>, bool)> = Vec::new();
        for o in question.options() {
            if let Some(own) = tree::stated_choice(o, "value").filter(|v| v.type_name == "Coding") {
                let is_exclusive = super::model::extension(o, EXCLUSIVE).is_some_and(tree::is_true);
                options.push((own.value.map(Coding::read).unwrap_or_default(), own.value, is_exclusive));
            }
        }
        if options.is_empty() && question.constraint() != "optionsOrString" {
            return Ok(rule!(m, "invariant", at(), false, "Questionnaire_QR_Item_NoOptionsCoding"));
        }
        let (system, code) = (value.text("system"), value.text("code"));
        let is_same = |c: &Coding| c.system == system && c.code == code;
        let Some((found, node, _)) = options.iter().find(|(c, ..)| is_same(c)) else {
            return Ok(rule!(m, "invariant", at(), false, "Questionnaire_QR_Item_NoCoding", system, code));
        };
        // Any option with this code can make it exclusive.
        let is_exclusive = options.iter().any(|(c, _, exclusive)| *exclusive && is_same(c));
        let alone = !is_exclusive || count == 1;
        let shown = node.map_or_else(|| found.clone(), |n| found.with_nulls(n)).to_string();
        Ok(rule!(m, "invariant", at(), alone, "QUESTIONNAIRE_QR_ITEM_EXCLUSIVE", shown))
    }

    // ---- value sets

    fn check_in_value_set(
        &self,
        m: &mut Messages,
        question: Question,
        value: &El,
        path: &Rc<Path>,
        reference: &str,
    ) -> Result<bool> {
        let at = || (value, path.literal());
        let vs = self.answer_value_set(m, reference)?;
        let id = "Terminology_TX_ValueSet_NotFound";
        warning!(m, "code-invalid", at(), vs.is_some(), id, reference);
        let Some(vs) = vs else { return Ok(true) };
        let text = |name: &str| value.text(name);
        let coding = Coding::new(text("system").as_deref(), text("version").as_deref(), text("code").as_deref());
        let coding = coding.with_display(text("display").as_deref());
        let blank = |s: &Option<String>| s.as_deref().is_none_or(str::is_blank);
        let is_text = blank(&coding.code) && blank(&coding.system) && !blank(&coding.display);
        let constraint = question.constraint();
        // With `optionsOrType` any coding is an answer.
        let unchecked = self.v.settings.no_terminology_checks || constraint == "optionsOrType";
        if (constraint == "optionsOrString" && is_text) || unchecked {
            return Ok(true);
        }
        let options = ValidationOptions::new(path.language().as_deref().unwrap_or_default());
        let containers = [self.container()?];
        let answer = self.v.terminology.validate_coding_in(&options, &coding, Some(&vs), &containers);
        match self.v.caught(answer) {
            Ok(answer) => Ok(report_answer(m, value, path, &coding, &vs, answer)),
            Err(e) => {
                warning!(m, "code-invalid", at(), false, "Questionnaire_QR_Item_Coding", e);
                Ok(true)
            }
        }
    }

    /// The value set that has the answers. A questionnaire inside the response shares its contained
    /// resources.
    fn answer_value_set(&self, m: &mut Messages, reference: &str) -> Result<Option<Arc<ValueSet>>> {
        let (v, source) = (self.v, self.source);
        if let Some(id) = reference.strip_prefix('#') {
            if let Some(known) = self.contained_sets.borrow().get(id) {
                return Ok(Some(known.clone()));
            }
            let found = match &source.container {
                Some((response, path)) => v.load_contained(m, path, response, id, "ValueSet")?,
                None => {
                    let is_it = |r: &&Node| r.str_at("id") == Some(id) && r.str_at("resourceType") == Some("ValueSet");
                    source.node.list("contained").iter().find(is_it).cloned().map(Arc::new)
                }
            };
            // Unlike one that another value set refers to, it does not get a URL.
            let found = found.map(|node| Arc::new(ValueSet::from_node(node, None)));
            // If there is none, the next answer gets the message as well.
            self.contained_sets.borrow_mut().extend(found.iter().map(|vs| (id.to_string(), vs.clone())));
            return Ok(found);
        }
        let reference = match reference {
            "http://www.rfc-editor.org/bcp/bcp13.txt" => "http://hl7.org/fhir/ValueSet/mimetypes",
            r => r,
        };
        let find = |url: &str| v.terminology.find_value_set_for(url, Rule::Default, None, source.package.as_deref());
        let pinned = v.pinned(reference);
        if let Some(vs) = find(&pinned)? {
            return Ok(Some(vs));
        }
        match beside(&pinned, source.node.str_at("url"), v.context.resource_names()) {
            Some(url) => Ok(find(&url)?),
            None => Ok(None),
        }
    }
}

/// The URL of a relative reference in a definition with this URL, such as `ValueSet/x` in
/// `http://server/Questionnaire/y`.
fn beside(reference: &str, url: Option<&str>, resource_types: &[String]) -> Option<String> {
    let url = url.filter(|u| !u.is_blank() && !java::is_absolute_url(reference))?;
    let parts = java::split(url, '/');
    let is_type = |s: &str| resource_types.iter().any(|t| t == s);
    let place = parts.len().checked_sub(2).filter(|p| is_type(parts[*p]))?;
    let applies = is_type(java::split(reference, '/').first()?);
    applies.then(|| parts[..place].iter().map(|p| format!("{p}/")).collect::<String>() + reference)
}

fn report_answer(
    m: &mut Messages,
    value: &El,
    path: &Rc<Path>,
    coding: &Coding,
    vs: &ValueSet,
    answer: ValidationResult,
) -> bool {
    let at = || (value, path.literal());
    let (system, code) = (coding.system.as_deref(), coding.code.as_deref());
    if !answer.is_ok() {
        if answer.error_class == Some(ErrorClass::CodeSystemUnsupported) {
            let id = "QUESTIONNAIRE_QR_ITEM_BADOPTION_CS";
            tx!(Warning, m, "code-invalid", at(), id, system, code, name_of(vs));
            return true;
        }
        let id = "Questionnaire_QR_Item_BadOption";
        tx!(Error, m, "code-invalid", at(), id, system, code, name_of(vs), answer.message());
        return false;
    }
    let (severity, kind) = match answer.severity {
        Some(severity) => (severity, "code-invalid"),
        None => (Severity::Information, "informational"),
    };
    let message = answer.message().or_else(|| answer.severity.map(|_| "null".to_string()));
    if let Some(text) = message {
        let place = (value.line, value.col);
        let mut message = ValidationMessage::new(severity, kind, place, Some(path.literal().to_string()), text);
        message.terminology = true;
        m.add(message);
    }
    true
}

/// What Java calls a value set in messages.
fn name_of(vs: &ValueSet) -> String {
    let text = |name: &str| vs.node.str_at(name).filter(|s| !s.is_empty()).map(str::to_string);
    text("title").or_else(|| text("name")).unwrap_or_else(|| match vs.meta.url {
        Some(_) => format!("ValueSet[{}]", vs.versioned_url()),
        None => "ValueSet[null]".into(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolves_relative_references() {
        let types = ["Questionnaire".to_string(), "ValueSet".to_string()];
        let resolve = |r, u| beside(r, Some(u), &types);
        assert_eq!(resolve("ValueSet/a", "http://x.org/fhir/Questionnaire/q").as_deref(), Some("http://x.org/fhir/ValueSet/a"));
        assert_eq!(resolve("ValueSet/a", "http://x.org/q"), None);
        assert_eq!(resolve("http://y.org/ValueSet/a", "http://x.org/fhir/Questionnaire/q"), None);
    }
}
