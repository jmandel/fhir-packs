//! Checks of answers by the type of their question.

use super::model::{self, Question};
use super::response::Checker;
use crate::fhirpath::decimal::{decimal_error, BigDecimal};
use crate::fhirpath::regex;
use crate::fhirpath::temporal::{self, DateTime};
use crate::fhirpath::text::{capitalize, decode_base64_mime, ParseNumber};
use crate::fhirpath::ucum;
use crate::json::Node;
use crate::terminology::java;
use crate::terminology::model::{Coding, Rule};
use crate::tree::{self, Choice};
use crate::validator::node::El;
use crate::validator::nulls::{null_pointer, null_result};
use crate::validator::path::Path;
use crate::validator::report::Messages;
use crate::validator::text::length;
use crate::validator::{Failure, Result};
use crate::{rule, rule_plural, warning};
use std::cmp::Ordering;
use std::rc::Rc;

const MIN_VALUE: &str = "http://hl7.org/fhir/StructureDefinition/minValue";
const MAX_VALUE: &str = "http://hl7.org/fhir/StructureDefinition/maxValue";
const MAX_DECIMALS: &str = "http://hl7.org/fhir/StructureDefinition/maxDecimalPlaces";
const MIME_TYPE: &str = "http://hl7.org/fhir/StructureDefinition/mimeType";
const MAX_SIZE: &str = "http://hl7.org/fhir/StructureDefinition/maxSize";
const MIN_LENGTH: &str = "http://hl7.org/fhir/StructureDefinition/minLength";
const REGEX: &str = "http://hl7.org/fhir/StructureDefinition/regex";
const ENTRY_FORMAT: &str = "http://hl7.org/fhir/StructureDefinition/entryFormat";
const MIN_QUANTITY: &str = "http://hl7.org/fhir/uv/sdc/StructureDefinition/sdc-questionnaire-minQuantity";
const MAX_QUANTITY: &str = "http://hl7.org/fhir/uv/sdc/StructureDefinition/sdc-questionnaire-maxQuantity";
const UNIT_OPTION: &str = "http://hl7.org/fhir/StructureDefinition/questionnaire-unitOption";
const UNIT_VALUE_SET: &str = "http://hl7.org/fhir/StructureDefinition/questionnaire-unitValueSet";
const RESOURCE_TYPE: &str = "http://hl7.org/fhir/StructureDefinition/questionnaire-referenceResource";
const UCUM: &str = "http://unitsofmeasure.org";

/// The text of the exception Java makes when an extension has no value.
const NO_VALUE: &str = "Cannot invoke \"org.hl7.fhir.model.core.DataType.primitiveValue()\" because the return value of \"org.hl7.fhir.model.core.Extension.getValue()\" is null";

/// Checks where Java catches exceptions, and reports their text.
type Caught<T> = std::result::Result<T, String>;

/// The value of an extension, if the extension is there, and the text of the value, if it has one.
fn limit<'q>(question: Question<'q>, url: &str) -> Caught<Option<Option<&'q str>>> {
    let Some(extension) = question.single(url)? else { return Ok(None) };
    Ok(Some(model::value(extension).ok_or(NO_VALUE)?.text()))
}

fn parse_int(text: Option<&str>) -> Caught<i32> {
    let text = text.ok_or("Cannot parse null string")?;
    text.parse_number().map_err(|_| format!("For input string: \"{text}\""))
}

/// Digits after the decimal point.
fn decimal_places(text: &str) -> usize {
    text.rsplit_once('.').map_or(0, |(_, digits)| length(digits))
}

impl<'a> Checker<'a> {
    /// Checks one of the `count` answers of an item. `item` is the path of the item, and `path` that
    /// of the answer.
    pub fn check_answer(
        &self,
        m: &mut Messages,
        question: Question,
        answer: &El,
        item: &Rc<Path>,
        path: &Rc<Path>,
        count: usize,
    ) -> Result<bool> {
        let Some(kind) = question.kind() else { return Ok(true) };
        let mut ok = true;
        let expected: &[&str] = match kind {
            "group" | "display" => {
                let id = match kind {
                    "group" => "Questionnaire_QR_Item_Group",
                    _ => "QUESTIONNAIRE_QR_ITEM_DISPLAY_NO_VALUE",
                };
                let name = if self.v.is_r5_plus() { "group" } else { "question" };
                return Ok(rule!(m, "structure", (answer, item.literal()), false, id, name));
            }
            "coding" => &["Coding", "date", "time", "integer", "string"],
            "text" => &["string"],
            "url" => &["uri"],
            "attachment" => &["Attachment"],
            "reference" => &["Reference"],
            "quantity" => &["Quantity"],
            "boolean" => &["boolean"],
            "decimal" => &["decimal"],
            "integer" => &["integer"],
            "date" => &["date"],
            "dateTime" => &["dateTime"],
            "time" => &["time"],
            "string" => &["string"],
            "?" => return Ok(true),
            other => return Err(Failure::Exception(format!("Unknown QuestionnaireItemType code '{other}'"))),
        };
        let actual = self.check_type(m, answer, path, expected, &mut ok);
        if kind == "coding" {
            let Some(actual) = actual else { return Ok(ok) };
            return Ok(self.check_choice(m, question, answer, path, actual, count)? && ok);
        }
        let Some(value) = answer.child("value") else { return Ok(ok) };
        let at = self.enter(path, &value, None);
        let is = |name: &str| value.fhir_type(&self.v.context) == name;
        ok &= match kind {
            "attachment" => self.check_attachment(m, question, &value, path)?,
            "date" | "dateTime" => {
                let ok = self.check_date(m, question, &value, &at);
                let label = if kind == "date" { "Date" } else { "DateTime" };
                self.check_options(m, question, &value, &at, Some("date"), label)? && ok
            }
            "time" => {
                let ok = self.check_time(m, question, &value, &at);
                self.check_options(m, question, &value, &at, Some("time"), "Time")? && ok
            }
            "string" if value.value.is_some() => {
                let ok = self.check_string(m, question, &value, &at)?;
                self.check_options(m, question, &value, &at, Some("string"), "String")? && ok
            }
            "decimal" if is("decimal") => {
                let ok = self.check_decimal(m, question, &value, &at);
                self.check_options(m, question, &value, &at, None, "DECIMAL")? && ok
            }
            "integer" if is("integer") => {
                let ok = self.check_integer(m, question, &value, &at);
                self.check_options(m, question, &value, &at, None, "Integer")? && ok
            }
            "quantity" if is("Quantity") => {
                let ok = self.check_quantity(m, question, &value, &at)?;
                self.check_options(m, question, &value, &at, None, "DECIMAL")? && ok
            }
            "reference" if is("Reference") => self.check_reference_answer(m, question, &value, &at)?,
            _ => true,
        };
        Ok(ok)
    }

    /// Whether an answer has one of these types. Gives the type if so.
    fn check_type<'t>(
        &self,
        m: &mut Messages,
        answer: &El,
        path: &Rc<Path>,
        types: &[&'t str],
        ok: &mut bool,
    ) -> Option<&'t str> {
        let value = answer.all_children().find(|c| c.name.starts_with("value"))?;
        let found = types.iter().find(|t| value.name == format!("value{}", capitalize(t)));
        if found.is_none() {
            let at = self.enter(path, &value, None);
            let actual = value.fhir_type(&self.v.context);
            let id = "Questionnaire_QR_Item_WrongType";
            *ok &= rule_plural!(m, "invariant", &at, false, types.len(), id, types.join(", "), actual);
        }
        found.copied()
    }

    /// Whether an answer is one of the options, if there are any. Options that do not have
    /// `type_name`, if that is given, do not count.
    fn check_options(
        &self,
        m: &mut Messages,
        question: Question,
        value: &El,
        at: &Rc<Path>,
        type_name: Option<&str>,
        label: &str,
    ) -> Result<bool> {
        if question.options().is_empty() {
            return Ok(true);
        }
        let mut options = Vec::new();
        for option in question.options() {
            let Some(option) = tree::stated_choice(option, "value") else {
                // Java makes one of the right type, without a value, or ends: `option-without-a-value` in
                // docs/adjudications.json.
                options.extend(type_name.map(|_| None));
                continue;
            };
            if type_name.is_none_or(|t| t == option.type_name) {
                // Java reads all options as numbers before it compares any.
                let is_number = |t: &str| match label {
                    "Integer" => t.parse_number::<i32>().is_ok(),
                    "DECIMAL" => BigDecimal::parse(t).is_some(),
                    _ => true,
                };
                if let Some(text) = option.text().filter(|t| !is_number(t)) {
                    let why = if label == "DECIMAL" { decimal_error(text) } else { format!("java.lang.NumberFormatException: For input string: \"{text}\"") };
                    // JAVA-BUG(option-that-is-no-number): an option that is no number ends the validation of the
                    // response. Right would be that no answer fits it.
                    return Err(Failure::Exception(why));
                }
                options.push(option.text());
            }
        }
        let (none, missing) = match label {
            "DECIMAL" => ("QUESTIONNAIRE_QR_ITEM_NOOPTIONSDECIMAL".into(), "QUESTIONNAIRE_QR_ITEM_NODECIMAL".into()),
            "DateTime" => ("Questionnaire_QR_Item_NoOptionsDate".into(), "Questionnaire_QR_Item_NoDate".into()),
            _ => (format!("Questionnaire_QR_Item_NoOptions{label}"), format!("Questionnaire_QR_Item_No{label}")),
        };
        if options.is_empty() {
            return Ok(rule!(m, "invariant", at, false, &none));
        }
        let text = value.value.as_deref();
        for option in options {
            // `option-without-a-value`: Java ends at one that has none, or is not a primitive.
            if option.is_some() && option == text {
                return Ok(true);
            }
        }
        Ok(rule!(m, "invariant", at, false, &missing, text))
    }

    // ---- types

    fn check_attachment(&self, m: &mut Messages, question: Question, value: &El, path: &Rc<Path>) -> Result<bool> {
        let mut ok = true;
        let allowed: Vec<&str> =
            model::extensions(question.0, MIME_TYPE).filter_map(|e| model::value(e)?.text()).collect();
        if question.extension(MIME_TYPE).is_some() {
            let actual = value.text("contentType");
            ok &= match actual {
                None => rule!(m, "required", path, false, "QUESTIONNAIRE_QR_ITEM_NOT_ATTACHMENT_MIMETYPE"),
                Some(t) => {
                    let fits = allowed.iter().any(|a| t.starts_with(a));
                    let id = "QUESTIONNAIRE_QR_ITEM_BAD_ATTACHMENT_MIMETYPE";
                    rule!(m, "required", path, fits, id, t, allowed.join(", "))
                }
            };
        }
        if value.has_child("data") && question.extension(MAX_SIZE).is_some() {
            // `limit-without-a-value` in docs/adjudications.json: Java ends at a size that is no number.
            let most = question.integer(MAX_SIZE).unwrap_or(-1);
            if let (Some(data), true) = (value.text("data"), most > 0) {
                let size = decode_base64_mime(&data).map_err(Failure::Exception)?.len();
                // JAVA-BUG(attachment-of-the-largest-size): an attachment of exactly the largest size is refused. Right
                // would be to accept it.
                let fits = (size as i64) < i64::from(most);
                ok &= rule!(m, "required", path, fits, "QUESTIONNAIRE_QR_ITEM_BAD_ATTACHMENT_LENGTH", most, size);
            }
        }
        Ok(ok)
    }

    fn check_date(&self, m: &mut Messages, question: Question, value: &El, at: &Rc<Path>) -> bool {
        let mut ok = true;
        let mut check = || -> Caught<()> {
            let read = |text: &str| DateTime::parse(temporal::Kind::DateTime, text, self.v.engine.settings.zone);
            let text = value.value.as_deref();
            // An empty text makes a date without a value.
            let actual = text.filter(|t| !temporal::is_blank(t)).map(read).transpose()?;
            let limits = [
                (MIN_VALUE, "QUESTIONNAIRE_QR_ITEM_DATE_MIN", Ordering::Less),
                (MAX_VALUE, "QUESTIONNAIRE_QR_ITEM_DATE_MAX", Ordering::Greater),
            ];
            for (url, id, wrong) in limits {
                let Some(bound) = limit(question, url)? else { continue };
                let bound = bound.ok_or("This BaseDateTimeType does not contain a value (getValue() returns null)")?;
                let parsed = read(bound)?;
                let no_value =
                    "The given BaseDateTimeType does not contain a value (theDateTimeType.getValue() returns null)";
                let actual = actual.as_ref().ok_or(no_value)?;
                let fails = match wrong {
                    Ordering::Less => actual.starts_before(&parsed),
                    _ => parsed.starts_before(actual),
                };
                ok &= rule!(m, "invariant", at, !fails, id, text, bound);
            }
            Ok(())
        };
        match check() {
            Ok(()) => ok,
            Err(e) => rule!(m, "invariant", at, false, "QUESTIONNAIRE_QR_ITEM_DATE_VALUE_EXCEPTION", e),
        }
    }

    fn check_time(&self, m: &mut Messages, question: Question, value: &El, at: &Rc<Path>) -> bool {
        let mut ok = true;
        let mut check = || -> Caught<()> {
            let text = value.value.as_deref();
            let limits = [
                (MIN_VALUE, "QUESTIONNAIRE_QR_ITEM_TIME_MIN", Ordering::Less),
                (MAX_VALUE, "QUESTIONNAIRE_QR_ITEM_TIME_MAX", Ordering::Greater),
            ];
            for (url, id, wrong) in limits {
                let Some(bound) = limit(question, url)? else { continue };
                let no_value = "Cannot invoke \"String.compareTo(String)\" because the return value of \"org.hl7.fhir.model.core.TimeType.primitiveValue()\" is null";
                let text = text.ok_or(no_value)?;
                let bound = bound.ok_or("Cannot read field \"value\" because \"anotherString\" is null")?;
                let fits = java::compare(text, bound) != wrong;
                ok &= rule!(m, "invariant", at, fits, id, text, bound);
            }
            Ok(())
        };
        match check() {
            Ok(()) => ok,
            Err(e) => rule!(m, "invariant", at, false, "QUESTIONNAIRE_QR_ITEM_TIME_VALUE_EXCEPTION", e),
        }
    }

    fn check_string(&self, m: &mut Messages, question: Question, value: &El, at: &Rc<Path>) -> Result<bool> {
        let text = value.value.as_deref().unwrap_or_default();
        let size = length(text) as i64;
        let mut ok = true;
        if question.extension(MIN_LENGTH).is_some() {
            let least = question.integer(MIN_LENGTH)?;
            let fits = least < 0 || size >= i64::from(least);
            ok &= rule!(m, "invariant", at, fits, "QUESTIONNAIRE_QR_ITEM_STRING_MIN_LENGTH", text, least);
        }
        if let Some(most) = question.max_length() {
            let fits = most < 0 || size <= i64::from(most);
            ok &= rule!(m, "invariant", at, fits, "QUESTIONNAIRE_QR_ITEM_STRING_MAX_LENGTH", text, most);
        }
        if question.extension(REGEX).is_some() {
            ok &= self.check_regex(m, question, text, at)?;
        }
        let one_line = !text.contains(['\r', '\n']);
        warning!(m, "invariant", at, one_line, "QUESTIONNAIRE_QR_ITEM_STRING_ILLEGAL_CHARS", text);
        if let Some(url) = question.value_set() {
            let tx = &self.v.terminology;
            match tx.find_value_set_for(url, Rule::stated_of(question.0, "answerValueSet")?, None, None)? {
                None => {
                    warning!(m, "invariant", at, false, "QUESTIONNAIRE_QR_ITEM_VS_BAD", url);
                }
                Some(vs) => {
                    let answer = tx.validate_plain_code(&self.v.settings.terminology, text, Some(&vs))?;
                    ok &= rule!(m, "invariant", at, answer.is_ok(), "QUESTIONNAIRE_QR_ITEM_VS_FAIL", text, url);
                }
            }
        }
        Ok(ok)
    }

    fn check_regex(&self, m: &mut Messages, question: Question, text: &str, at: &Rc<Path>) -> Result<bool> {
        let read = |url: &str| question.extension(url).and_then(tree::value_text);
        // JAVA-BUG(regex-without-a-value): a pattern without a value is looked up all the same, which ends the
        // validation. Right would be to check nothing, as without the extension.
        let no_regex = || null_pointer("Object.hashCode()", "\"key\"");
        let expression = read(REGEX).ok_or_else(no_regex)?;
        let matches = self.v.engine.pattern(expression).and_then(|p| p.matches(text));
        Ok(match (matches, read(ENTRY_FORMAT)) {
            (Ok(fits), None) => {
                rule!(m, "invariant", at, fits, "QUESTIONNAIRE_QR_ITEM_STRING_REGEX", text, expression)
            }
            (Ok(fits), Some(format)) => {
                rule!(m, "invariant", at, fits, "QUESTIONNAIRE_QR_ITEM_STRING_REGEX_EF", text, expression, format)
            }
            (Err(regex::Error::Timeout), _) => {
                rule!(m, "exception", at, false, "REGEX_MATCH_TIMED_OUT", expression)
            }
            (Err(e), _) => return Err(Failure::Exception(e.to_string())),
        })
    }

    fn check_decimal(&self, m: &mut Messages, question: Question, value: &El, at: &Rc<Path>) -> bool {
        let mut ok = true;
        let mut check = || -> Caught<()> {
            let text = value.value.as_deref();
            let read = |text: &str| BigDecimal::parse(text).ok_or_else(|| decimal_error(text));
            // An empty text makes a date without a value.
            let actual = text.filter(|t| !temporal::is_blank(t)).map(read).transpose()?;
            let limits = [
                (MIN_VALUE, "QUESTIONNAIRE_QR_ITEM_DECIMAL_MIN", Ordering::Less),
                (MAX_VALUE, "QUESTIONNAIRE_QR_ITEM_DECIMAL_MAX", Ordering::Greater),
            ];
            for (url, id, wrong) in limits {
                let Some(bound) = limit(question, url)? else { continue };
                let parsed = bound.map(read).transpose()?;
                // No value is less than any other.
                let order = match (&actual, &parsed) {
                    (Some(a), Some(b)) => a.compare(b),
                    (a, b) => a.is_some().cmp(&b.is_some()),
                };
                ok &= rule!(m, "invariant", at, order != wrong, id, text, bound);
            }
            if question.extension(MAX_DECIMALS).is_some() {
                let most = parse_int(limit(question, MAX_DECIMALS)?.flatten())?;
                let fits = decimal_places(text.unwrap_or_default()) as i64 <= i64::from(most);
                ok &= rule!(m, "invariant", at, fits, "QUESTIONNAIRE_QR_ITEM_DECIMAL_MAX_DECIMALS", text, most);
            }
            Ok(())
        };
        match check() {
            Ok(()) => ok,
            Err(e) => rule!(m, "invariant", at, false, "QUESTIONNAIRE_QR_ITEM_DECIMAL_VALUE_EXCEPTION", e),
        }
    }

    fn check_integer(&self, m: &mut Messages, question: Question, value: &El, at: &Rc<Path>) -> bool {
        let mut ok = true;
        let mut check = || -> Caught<()> {
            let actual = parse_int(value.value.as_deref())?;
            if let Some(least) = limit(question, MIN_VALUE)? {
                let least = parse_int(least)?;
                ok &= rule!(m, "invariant", at, actual >= least, "QUESTIONNAIRE_QR_ITEM_INTEGER_MIN", actual, least);
            }
            if let Some(most) = limit(question, MAX_VALUE)? {
                let most = parse_int(most)?;
                ok &= rule!(m, "invariant", at, actual <= most, "QUESTIONNAIRE_QR_ITEM_INTEGER_MAX", actual, most);
            }
            Ok(())
        };
        match check() {
            Ok(()) => ok,
            Err(e) => rule!(m, "invariant", at, false, "QUESTIONNAIRE_QR_ITEM_INTEGER_VALUE_EXCEPTION", e),
        }
    }

    fn check_reference_answer(&self, m: &mut Messages, question: Question, value: &El, at: &Rc<Path>) -> Result<bool> {
        let Some(reference) = value.text("reference") else { return Ok(true) };
        if !self.v.settings.assume_valid_rest_references {
            return Ok(true);
        }
        if reference.starts_with('#') {
            return Err(Failure::Exception("Not handled yet".into()));
        }
        let parts = java::split(&reference, '/');
        let index = parts.len().checked_sub(2);
        // JAVA-BUG(reference-without-a-slash): the type is the last part but one, also if there is only one, which ends
        // the validation. Right would be the message that the type cannot be determined.
        let outside = || format!("Index {} out of bounds for length {}", parts.len() as i64 - 2, parts.len());
        let actual = parts[index.ok_or_else(outside)?];
        if question.extension(RESOURCE_TYPE).is_some() {
            // `resource-type-that-is-no-code` in docs/adjudications.json: Java ends at a value of another type.
            let allowed: Vec<&str> =
                model::extensions(question.0, RESOURCE_TYPE).filter_map(|e| model::value(e)?.text()).collect();
            let fits = allowed.contains(&actual);
            let id = "QUESTIONNAIRE_QR_ITEM_REF_INVALID";
            return Ok(rule!(m, "invariant", at, fits, id, actual, &reference, allowed.join(",")));
        }
        let known = self.v.context.is_resource_name(actual);
        Ok(rule!(m, "invariant", at, known, "QUESTIONNAIRE_QR_ITEM_REF_INVALID_GENERAL", actual, &reference))
    }

    // ---- quantities

    fn check_quantity(&self, m: &mut Messages, question: Question, value: &El, at: &Rc<Path>) -> Result<bool> {
        let mut ok = true;
        let result = self.check_quantity_value(m, question, value, at, &mut ok);
        if let Err(e) = self.v.caught(result) {
            ok &= rule!(m, "structure", at, false, "QUESTIONNAIRE_QR_ITEM_DECIMAL_VALUE_EXCEPTION", e);
        }
        Ok(ok)
    }

    fn check_quantity_value(
        &self,
        m: &mut Messages,
        question: Question,
        value: &El,
        at: &Rc<Path>,
        ok: &mut bool,
    ) -> Result<()> {
        let actual = Quantity::of(value)?;
        for (url, is_min) in [(MIN_QUANTITY, true), (MAX_QUANTITY, false)] {
            let Some(extension) = question.single(url)? else { continue };
            let bound = typed(extension, "Quantity")?.map(Quantity::read).unwrap_or_default();
            // A comparison of units replaces what was found before it, in Java.
            match self.check_bound(m, &actual, &bound, is_min, at)? {
                (true, result) => *ok = result,
                (false, result) => *ok &= result,
            }
        }
        if question.extension(MAX_DECIMALS).is_some() {
            let most = parse_int(limit(question, MAX_DECIMALS)?.flatten())?;
            let text = actual.value.as_deref();
            let fits = decimal_places(text.unwrap_or_default()) as i64 <= i64::from(most);
            *ok &= rule!(m, "invariant", at, fits, "QUESTIONNAIRE_QR_ITEM_DECIMAL_MAX_DECIMALS", text, most);
        }
        if question.extension(UNIT_OPTION).is_some() {
            let mut fits = false;
            let mut allowed = Vec::new();
            for extension in model::extensions(question.0, UNIT_OPTION) {
                let node = typed(extension, "Coding")?;
                let unit = node.map(Coding::read).unwrap_or_default();
                allowed.push(show_coding(&node.map_or_else(|| unit.clone(), |n| unit.with_nulls(n))));
                fits = fits || actual.has_unit(&unit, node)?;
            }
            let id = "QUESTIONNAIRE_QR_ITEM_DECIMAL_INVALID_UNITS";
            *ok &= rule!(m, "invariant", at, fits, id, actual.show(), allowed.join(","));
        }
        if let Some(extension) = question.single(UNIT_VALUE_SET)? {
            let value = model::value(extension);
            let value = value.as_ref().map(Choice::as_uri).transpose()?;
            let url = value.and_then(|v| v.text());
            let rule = value.and_then(|v| v.extra).map_or(Ok(Rule::Default), Rule::stated)?;
            let tx = &self.v.terminology;
            let set = match url {
                Some(url) => tx.find_value_set_for(url, rule, None, None)?,
                None => None,
            };
            match set {
                None => {
                    warning!(m, "invariant", at, false, "QUESTIONNAIRE_QR_ITEM_DECIMAL_INVALID_UNIT_VS", url);
                }
                Some(set) => {
                    let code = Coding::new(actual.system.as_deref(), None, actual.code.as_deref());
                    let answer = tx.validate_code(&self.v.settings.terminology, &code, Some(&set))?;
                    let id = "QUESTIONNAIRE_QR_ITEM_DECIMAL_UNIT_FAIL_VS";
                    *ok &= rule!(m, "invariant", at, answer.is_ok(), id, actual.show(), url);
                }
            }
        }
        Ok(())
    }

    /// Compares a quantity with a limit. The flag tells whether units were converted for it.
    fn check_bound(
        &self,
        m: &mut Messages,
        actual: &Quantity,
        bound: &Quantity,
        is_min: bool,
        at: &Rc<Path>,
    ) -> Result<(bool, bool)> {
        let id = |min: &'static str, max: &'static str| if is_min { min } else { max };
        let fits = |order: Ordering| if is_min { order.is_ge() } else { order.is_le() };
        let limit_id = id("QUESTIONNAIRE_QR_ITEM_QUANTITY_MIN", "QUESTIONNAIRE_QR_ITEM_QUANTITY_MAX");
        let unlike = id(
            "QUESTIONNAIRE_QR_ITEM_DECIMAL_CANNOT_COMPARE_MIN",
            "QUESTIONNAIRE_QR_ITEM_DECIMAL_CANNOT_COMPARE_MAX",
        );
        let formal = |q: &Quantity| q.system.is_some() && q.code.is_some();
        if !formal(actual) || !formal(bound) {
            let id = id(
                "QUESTIONNAIRE_QR_ITEM_DECIMAL_CANNOT_COMPARE_MIN_UNITS",
                "QUESTIONNAIRE_QR_ITEM_DECIMAL_CANNOT_COMPARE_MAX_UNITS",
            );
            return Ok((false, rule!(m, "invariant", at, false, id, bound.show(), actual.show())));
        }
        let is_ucum = |q: &Quantity| q.system.as_deref() == Some(UCUM);
        if (&actual.system, &actual.code) == (&bound.system, &bound.code) {
            // Java asks the limit for the most, and the answer for the least.
            let (asked, given) = if is_min { (actual, bound) } else { (bound, actual) };
            let asked = asked.number("compareTo(java.math.BigDecimal)")?;
            let given = given.decimal().ok_or_else(|| String::from("Cannot read field \"scale\" because \"val\" is null"))?;
            let order = asked.compare(&given);
            let order = if is_min { order } else { order.reverse() };
            return Ok((false, rule!(m, "invariant", at, fits(order), limit_id, actual.show(), bound.show())));
        }
        if !is_ucum(actual) || !is_ucum(bound) {
            return Ok((false, rule!(m, "invariant", at, false, unlike, bound.show(), actual.show())));
        }
        // Java reads both numbers before any unit.
        let read = |q: &Quantity| -> Result<ucum::Pair> {
            let value = ucum::Decimal::parse(&q.number("toPlainString()")?.to_plain_string())?;
            Ok(ucum::Pair { value, code: q.code.clone().unwrap_or_default() })
        };
        let (own, other) = (read(actual)?, read(bound)?);
        let (own, other) = (ucum::canonical_form(&own)?, ucum::canonical_form(&other)?);
        let result = if own.code == other.code {
            let order = own.value.compare(&other.value);
            rule!(m, "invariant", at, fits(order), limit_id, actual.show(), bound.show())
        } else {
            rule!(m, "invariant", at, false, unlike, bound.show(), actual.show())
        };
        Ok((true, result))
    }
}

/// The value of an extension that has to have this type.
fn typed<'q>(extension: &'q Node, type_name: &str) -> Result<Option<&'q Node>> {
    match model::value(extension) {
        None => Ok(None),
        Some(v) if v.type_name == type_name => Ok(v.value),
        Some(v) => {
            let class = v.java_class();
            Err(Failure::Exception(format!("Type mismatch: the type {type_name} was expected, but {class} was encountered")))
        }
    }
}

#[derive(Default)]
struct Quantity {
    value: Option<String>,
    comparator: Option<String>,
    unit: Option<String>,
    system: Option<String>,
    code: Option<String>,
}

impl Quantity {
    fn of(el: &El) -> Result<Quantity> {
        let text = |name: &str| el.text(name).filter(|s| !s.is_empty());
        let comparator = text("comparator");
        if let Some(c) = comparator.as_deref().filter(|c| !["<", "<=", ">=", ">", "ad", "~"].contains(c)) {
            return Err(Failure::Exception(format!("Unknown QuantityComparator code '{c}'")));
        }
        let value = text("value");
        Ok(Quantity { value, comparator, unit: text("unit"), system: text("system"), code: text("code") })
    }

    fn read(node: &Node) -> Quantity {
        let text = |name: &str| {
            node.get(name).and_then(Node::primitive_text).filter(|s| !s.is_empty()).map(str::to_string)
        };
        Quantity {
            value: text("value"),
            comparator: text("comparator"),
            unit: text("unit"),
            system: text("system"),
            code: text("code"),
        }
    }

    fn decimal(&self) -> Option<BigDecimal> {
        self.value.as_deref().and_then(BigDecimal::parse)
    }

    /// The value, of which Java calls this method.
    fn number(&self, call: &str) -> Result<BigDecimal> {
        let of = "org.hl7.fhir.model.core.Quantity.getValue()";
        self.decimal().ok_or_else(|| null_result(&format!("java.math.BigDecimal.{call}"), of))
    }

    fn show(&self) -> String {
        let mut text = self.comparator.clone().unwrap_or_default();
        text += self.value.as_deref().unwrap_or("null");
        if let Some(unit) = &self.unit {
            text += &format!(" {unit}");
        }
        text + &show_code(self.system.as_deref(), self.code.as_deref())
    }

    fn has_unit(&self, unit: &Coding, node: Option<&Node>) -> Result<bool> {
        let parts = [
            ("system", "getSystem()", &unit.system, &self.system),
            ("code", "getCode()", &unit.code, &self.code),
            ("display", "getDisplay()", &unit.display, &self.unit),
        ];
        for (name, getter, wanted, own) in parts {
            if wanted.is_none() && node.is_some_and(|n| tree::has(n, name)) {
                return Err(null_result("String.equals(Object)", &format!("org.hl7.fhir.model.core.Coding.{getter}")));
            }
            if wanted.is_some() && wanted != own {
                return Ok(false);
            }
        }
        Ok(true)
    }
}

fn show_code(system: Option<&str>, code: Option<&str>) -> String {
    if system.is_none() && code.is_none_or(str::is_empty) {
        return String::new();
    }
    let system = match system {
        Some(UCUM) => "UCUM",
        Some("http://snomed.info/sct") => "SNOMED",
        other => other.unwrap_or_default(),
    };
    format!(" ({system}#{})", code.unwrap_or("null"))
}

fn show_coding(c: &Coding) -> String {
    c.display.clone().unwrap_or_default() + &show_code(c.system.as_deref(), c.code.as_deref())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counts_places_and_bytes() {
        assert_eq!((decimal_places("1.50"), decimal_places("15")), (2, 0));
    }

    #[test]
    fn shows_quantities_with_units() {
        let q = Quantity {
            value: Some("5.0".into()),
            comparator: Some("<".into()),
            unit: Some("kilo".into()),
            system: Some(UCUM.into()),
            code: Some("kg".into()),
        };
        assert_eq!(q.show(), "<5.0 kilo (UCUM#kg)");
        assert_eq!(Quantity::default().show(), "null");
    }
}
