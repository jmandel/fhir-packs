//! Checks of the filters in a value set's compose.

use crate::characters::JavaText;
use super::system_checkers::{CodeRule, FilterRules, FilterType, Op, SystemChecker};
use super::value_set::{Declaration, Source};
use crate::fhirpath::node::Constant;
use crate::fhirpath::regex::Pattern;
use crate::fhirpath::text::{digit, hash_order, is_decimal, is_integer};
use crate::terminology::java;
use crate::terminology::model::Coding;
use crate::validator::node::El;
use crate::validator::nulls::null_result;
use crate::validator::path::Path;
use crate::validator::report::Messages;
use crate::validator::{Failure, Result, Validator};
use crate::{hint, rule, warning};
use std::collections::BTreeSet;
use std::rc::Rc;

const EXPRESSION: &str = "http://hl7.org/fhir/StructureDefinition/cqf-expression";
const DATE_TIME: &str = r"([0-9]([0-9]([0-9][1-9]|[1-9]0)|[1-9]00)|[1-9]000)(-(0[1-9]|1[0-2])(-(0[1-9]|[1-2][0-9]|3[0-1])(T([01][0-9]|2[0-3]):[0-5][0-9]:([0-5][0-9]|60)(\.[0-9]+)?(Z|(\+|-)((0[0-9]|1[0-3]):[0-5][0-9]|14:00))?)?)?)?";
/// The form of a Coding that was used before `system#code`.
const LEGACY_CODING: &str = r"[a-zA-Z][a-zA-Z0-9+.-]*:[^\s|]+\|\S+";

/// A filter being checked, for messages.
struct Filter<'a> {
    source: &'a Source<'a>,
    path: &'a Rc<Path>,
    property: &'a str,
    op: Option<&'a str>,
}

fn matches(value: &str, pattern: &str) -> bool {
    java::regex_matches(value, pattern).unwrap_or(false)
}

/// Java takes the digits of every script for a number.
fn with_common_digits(value: &str) -> String {
    value.chars().map(|c| digit(c).filter(|_| c <= '\u{ffff}').and_then(|d| char::from_digit(d, 10)).unwrap_or(c)).collect()
}

/// A value without the prefix that search parameters use for comparison.
fn without_comparator(value: &str) -> &str {
    let comparators = ["eq", "ne", "gt", "lt", "ge", "le", "sa", "eb", "ap"];
    comparators.iter().find_map(|c| value.strip_prefix(c)).unwrap_or(value)
}

/// Java's `Coding.fromLiteral`: `system|version#code 'display'`.
fn read_coding(value: &str) -> Option<Coding> {
    let (system, code) = value.split_once('#').map_or((value, None), |(s, c)| (s, Some(c)));
    let (system, version) = system.split_once('|').map_or((system, None), |(s, v)| (s, Some(v)));
    let (code, display) = match code.and_then(|c| c.split_once('\'')) {
        Some((c, d)) => {
            let mut d = d.java_trim().chars();
            d.next_back();
            (Some(c), Some(d.as_str()))
        }
        None => (code, None),
    };
    if code.is_none() && !java::is_absolute_url(system) {
        return None;
    }
    Some(Coding::new(Some(system), version, code).with_display(display))
}

impl Validator {
    #[allow(clippy::too_many_arguments)]
    pub(super) fn check_filter(
        &self,
        m: &mut Messages,
        source: &Source,
        filter: &El,
        path: &Rc<Path>,
        is_known: bool,
        checker: &SystemChecker,
        declared: &mut [Declaration],
    ) -> Result<bool> {
        let Some(property) = filter.text("property") else { return Ok(true) };
        let op = filter.text("op");
        let f = Filter { source, path, property: &property, op: op.as_deref() };
        let names = checker.properties();
        let (has, list) = (names.contains(&property), names.join(","));
        let holds = match is_known {
            true => {
                let id = "VALUESET_UNKNOWN_FILTER_PROPERTY";
                warning!(m, "invalid", path, has, id, f.property, source.system, list)
            }
            false => {
                let id = "VALUESET_UNKNOWN_FILTER_PROPERTY_NO_CS";
                hint!(m, "invalid", path, has, id, f.property, source.system, list)
            }
        };
        let Some(rules) = checker.rules(&property).filter(|_| holds) else { return Ok(true) };
        let mut ok = true;
        if !rules.ops.is_empty() {
            let fits = f.op.is_none_or(|op| Op::read(op).is_some_and(|op| rules.ops.contains(&op)));
            let ops: Vec<&str> = rules.ops.iter().map(|op| op.code()).collect();
            let id = "VALUESET_BAD_FILTER_OP";
            ok &= rule!(m, "invalid", path, fits, id, f.op, f.property, ops.join(","), source.system);
        }
        let value = filter.child("value");
        let expression = value.as_ref().and_then(|v| v.extension(EXPRESSION));
        let Some(value) = value.and_then(|v| v.value.clone()) else {
            return Ok(self.check_filter_expression(m, path, expression, declared)? && ok);
        };
        ok &= rule!(m, "invalid", path, expression.is_none(), "VALUESET_BAD_FILTER_EXPR_AND_VALUE");
        match f.op {
            Some("exists") => {
                let kind = Some(FilterType::Boolean);
                let rules = FilterRules { kind, codes: CodeRule::Unchecked, ops: BTreeSet::new(), changed: false };
                ok &= self.check_filter_value(m, &f, &value, &rules)?;
            }
            Some("regex") => {
                let problem = Pattern::new(&value).err().map(|e| e.to_string());
                let id = "VALUESET_BAD_FILTER_VALUE_VALID_REGEX";
                ok &= rule!(m, "invalid", path, problem.is_none(), id, f.property, &value, problem);
                let is_usable = property != "concept";
                ok &= rule!(m, "invalid", path, is_usable, "VALUESET_BAD_PROPERTY_NO_REGEX", f.property);
            }
            Some("in" | "not-in") => {
                for v in java::split(&value, ',') {
                    ok &= self.check_filter_value(m, &f, v, &rules)?;
                }
            }
            _ => ok &= self.check_filter_value(m, &f, &value, &rules)?,
        }
        Ok(ok)
    }

    /// A filter without a value needs an expression, which can use the parameters that the value set
    /// declares.
    fn check_filter_expression(
        &self,
        m: &mut Messages,
        path: &Rc<Path>,
        extension: Option<El>,
        declared: &mut [Declaration],
    ) -> Result<bool> {
        let expression = extension.as_ref().and_then(|e| e.child("value"));
        rule!(m, "invalid", path, expression.is_some(), "VALUESET_BAD_FILTER_EXPR_OR_VALUE");
        let (Some(extension), Some(expression)) = (extension, expression) else { return Ok(false) };
        let path = self.step(&self.step(path, &extension, None), &expression, None);
        let language = expression.text("language");
        let is_fhirpath = language.as_deref() == Some("text/fhirpath");
        if !rule!(m, "invalid", &path, is_fhirpath, "VALUESET_BAD_FILTER_EXPR_LANG", language) {
            return Ok(false);
        }
        let source = expression.text("expression");
        let parsed = match self.caught(self.parse(source.as_deref().unwrap_or_default())) {
            Ok(p) => p,
            Err(e) => return Ok(rule!(m, "exception", &path, false, "VALUESET_BAD_FILTER_EXPR_VALUE", source, e)),
        };
        let mut ok = true;
        let mut texts = Vec::new();
        let constants = parsed.constants();
        if constants.iter().any(|c| matches!(c, Constant::Empty)) {
            let of = "org.hl7.fhir.services.fhirpath.ExpressionNode.getConstant()";
            return Err(null_result("org.hl7.fhir.model.Base.primitiveValue()", of));
        }
        for constant in constants {
            // Java takes every constant for the name of a parameter.
            texts.push(match constant {
                Constant::Named(s) => s.clone(),
                Constant::String(s) => s.to_string(),
                Constant::Boolean(b) => b.to_string(),
                Constant::Integer(_, text) => text.to_string(),
                Constant::Decimal(_, s) => s.to_string(),
                Constant::Quantity(_) | Constant::Empty => {
                    let text = "Cannot invoke \"String.substring(int)\" because \"s\" is null";
                    return Err(Failure::Exception(text.into()));
                }
            });
        }
        let mut seen = BTreeSet::new();
        texts.retain(|text| seen.insert(text.clone()));
        // Java goes through a `HashSet`.
        for text in hash_order(texts) {
            let mut rest = text.chars();
            rest.next();
            let name = rest.as_str();
            if declared.iter().any(|d| d.name.is_none()) {
                let class = "org.hl7.fhir.validation.instance.type.ValueSetValidator$ParameterDeclaration";
                return Err(null_result("String.equals(Object)", &format!("{class}.getName()")));
            }
            let mut found = false;
            // The last of several with the same name counts.
            if let Some(d) = declared.iter_mut().rev().find(|d| d.name.as_deref() == Some(name)) {
                d.used = true;
                found = true;
            }
            ok &= rule!(m, "exception", &path, found, "VALUESET_BAD_FILTER_EXPR_PARAM_NAME", source.clone(), name);
        }
        Ok(ok)
    }

    fn check_filter_value(&self, m: &mut Messages, f: &Filter, value: &str, rules: &FilterRules) -> Result<bool> {
        let Some(kind) = rules.kind else { return Ok(true) };
        let literal = f.path.literal();
        let (code, bare, p) = ("invalid", &*literal, f.property);
        if !matches!(f.op, Some("in" | "not-in")) {
            let id = "VALUESET_BAD_FILTER_VALUE_HAS_COMMA";
            hint!(m, code, bare, !value.contains(','), id, kind.name());
        }
        Ok(match kind {
            FilterType::String => true,
            FilterType::Boolean => {
                let holds = matches!(value, "true" | "false");
                rule!(m, code, f.path, holds, "VALUESET_BAD_FILTER_VALUE_BOOLEAN", p, value)
            }
            FilterType::DateTime => {
                let value = without_comparator(value);
                rule!(m, code, bare, matches(value, DATE_TIME), "VALUESET_BAD_FILTER_VALUE_DATETIME", p, value)
            }
            FilterType::Decimal => {
                let value = without_comparator(value);
                let holds = is_decimal(&with_common_digits(value), true, false);
                rule!(m, code, bare, holds, "VALUESET_BAD_FILTER_VALUE_DECIMAL", p, value)
            }
            FilterType::Integer => {
                let value = without_comparator(value);
                rule!(m, code, bare, is_integer(&with_common_digits(value)), "VALUESET_BAD_FILTER_VALUE_INTEGER", p, value)
            }
            FilterType::Code => self.check_filter_code(m, f, value, rules)?,
            FilterType::Coding => self.check_filter_coding(m, f, value)?,
        })
    }

    fn check_filter_code(&self, m: &mut Messages, f: &Filter, value: &str, rules: &FilterRules) -> Result<bool> {
        let literal = f.path.literal();
        let (code, p, system) = ("invalid", f.property, f.source.system);
        let is_trimmed = value.trim_matches(|c| c <= ' ') == value;
        let ok = rule!(m, code, f.path, is_trimmed, "VALUESET_BAD_FILTER_VALUE_CODE", p, value);
        if rules.codes == CodeRule::Unchecked || self.settings.no_terminology_checks {
            return Ok(ok);
        }
        let coding = Coding::new(Some(system), f.source.version, Some(value));
        let a = self.terminology.validate_coding(&self.settings.terminology, &coding, None)?;
        if a.is_ok() {
            let id = "VALUESET_BAD_FILTER_VALUE_VALID_CODE_INACTIVE";
            warning!(m, code, &*literal, !a.inactive, id, p, value, system);
            return Ok(ok);
        }
        let id = match rules.changed {
            true => "VALUESET_BAD_FILTER_VALUE_VALID_CODE_CHANGE",
            false => "VALUESET_BAD_FILTER_VALUE_VALID_CODE",
        };
        if rules.codes == CodeRule::Error {
            return Ok(rule!(m, code, &*literal, false, id, p, value, system, a.message()));
        }
        warning!(m, code, &*literal, false, id, p, value, system, a.message());
        Ok(ok)
    }

    fn check_filter_coding(&self, m: &mut Messages, f: &Filter, value: &str) -> Result<bool> {
        let (code, p) = ("invalid", f.property);
        let coding = if matches(value, LEGACY_CODING) {
            warning!(m, code, f.path, false, "VALUESET_BAD_FILTER_VALUE_CODED_LEGACY", p, value);
            value.rsplit_once('|').map(|(system, code)| Coding::new(Some(system), None, Some(code)))
        } else {
            read_coding(value)
        };
        let Some(coding) = coding else {
            return Ok(rule!(m, code, f.path, false, "VALUESET_BAD_FILTER_VALUE_CODED", p, value));
        };
        if self.settings.no_terminology_checks {
            return Ok(true);
        }
        let a = self.terminology.validate_coding(&self.settings.terminology, &coding, None)?;
        let id = "VALUESET_BAD_FILTER_VALUE_CODED_INVALID";
        Ok(rule!(m, code, f.path, a.is_ok(), id, p, value, a.message()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_codings() {
        let c = read_coding("http://x.org|1.0#a 'An a'").unwrap();
        // Java leaves the space before the quote in the code.
        assert_eq!((c.version.as_deref(), c.code.as_deref()), (Some("1.0"), Some("a ")));
        assert_eq!(c.display.as_deref(), Some("An a"));
        assert!(read_coding("a").is_none() && read_coding("x#a").is_some() && read_coding("http://x.org").is_some());
        assert!(matches("http://x.org|a", LEGACY_CODING) && !matches("http://x.org#a", LEGACY_CODING));
    }

    #[test]
    fn dates_have_no_year_zero() {
        assert!(matches("2020-02", DATE_TIME) && matches("2020-02-01T10:00:00Z", DATE_TIME));
        assert!(!matches("0000", DATE_TIME) && !matches("2020-13", DATE_TIME) && !matches("x", DATE_TIME));
        assert_eq!(without_comparator("ge2020"), "2020");
    }
}
