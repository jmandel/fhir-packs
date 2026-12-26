//! Checking the values of primitives.

use crate::characters::JavaText;
use crate::fhirpath::text::ParseNumber;
use crate::validator::nulls::null_pointer;
use super::node::El;
use super::path::Path;
use super::report::{Messages, Place};
use super::scope::Scope;
use super::settings::Advice;
use super::text::{self, is_absolute_url, is_whitespace, DecimalProblem};
use super::{fixes, Definition, Result, Structure, Validator};
use crate::definitions::{extension_text, BindingStrength, ElementDefinition, SdKind, FHIR_SD};
use crate::element::Format;
use crate::fhirpath::decimal::BigDecimal;
use crate::fhirpath::regex::Pattern;
use crate::fhirpath::temporal::{DateTime, Kind, Precision, Unit};
use crate::fhirpath::text::{escape_json, hash_order};
use crate::fhirpath::ucum;
use crate::message::Severity;
use crate::timezone::TimeZone;
use crate::tree::{self, Choice};
use crate::{hint, rule, rule_plural, warning, warning_plural};
use std::collections::BTreeSet;
use std::rc::Rc;
use std::sync::OnceLock;

const REGEX: &[&str] = &["http://hl7.org/fhir/StructureDefinition/regex"];
const MIN_LENGTH: &[&str] = &["http://hl7.org/fhir/StructureDefinition/minLength"];
pub(super) const MAX_DECIMALS: &[&str] = &["http://hl7.org/fhir/StructureDefinition/maxDecimalPlaces"];
const DATE_RULES: &[&str] =
    &["http://hl7.org/fhir/tools/StructureDefinition/elementdefinition-date-rules"];
const NO_DATE_RULES: &str = "Cannot invoke \"String.contains(java.lang.CharSequence)\" because the return value of \
    \"org.hl7.fhir.model.extensions.ExtensionUtilities.readStringExtension(org.hl7.fhir.model.core.Element, String)\" is null";
const RENDERING_XHTML: &str = "http://hl7.org/fhir/StructureDefinition/rendering-xhtml";
const UCUM: &str = "http://unitsofmeasure.org";
const ADDITIONAL_RESOURCES: &str = "https://fhir.github.io/ig-registry/additional-resources.json";
const DATE_TIME_ERROR: &str = "Type_Specific_Checks_DT_DateTime_Valid";

const DATE_TIME: &str = r"([0-9]([0-9]([0-9][1-9]|[1-9]0)|[1-9]00)|[1-9]000)(-(0[1-9]|1[0-2])(-(0[1-9]|[1-2][0-9]|3[0-1])(T([01][0-9]|2[0-3]):[0-5][0-9]:([0-5][0-9]|60)(\.[0-9]+)?(Z|(\+|-)((0[0-9]|1[0-3]):[0-5][0-9]|14:00))?)?)?)?";
const DATE: &str = r"([0-9]([0-9]([0-9][1-9]|[1-9]0)|[1-9]00)|[1-9]000)(-(0[1-9]|1[0-2])(-(0[1-9]|[1-2][0-9]|3[0-1]))?)?";
// JAVA-BUG(time-with-a-fraction): right would be to allow a fraction after the seconds.
const TIME: &str = r"([01][0-9]|2[0-3]):[0-5][0-9]:([0-5][0-9]|60)";
const INSTANT: &str = r"-?[0-9]{4}-(0[1-9]|1[0-2])-(0[1-9]|[1-2][0-9]|3[0-1])T([01][0-9]|2[0-3]):[0-5][0-9]:([0-5][0-9]|60)(\.[0-9]+)?(Z|(\+|-)((0[0-9]|1[0-3]):[0-5][0-9]|14:00))";

fn matches(pattern: &'static str, value: &str) -> bool {
    static PATTERNS: [OnceLock<Pattern>; 4] = [const { OnceLock::new() }; 4];
    let index = [DATE_TIME, DATE, TIME, INSTANT].iter().position(|p| *p == pattern).unwrap_or_default();
    let compiled = PATTERNS[index].get_or_init(|| Pattern::new(pattern).expect("a valid pattern"));
    compiled.matches(value) == Ok(true)
}

/// A primitive being checked.
pub(super) struct Value<'a> {
    pub scope: &'a Scope,
    pub path: &'a str,
    pub type_name: &'a str,
    pub definition: &'a Definition,
    pub el: &'a El,
    pub text: &'a str,
    pub profile: &'a Structure,
    pub stack: &'a Rc<Path>,
    pub parent: &'a Rc<Path>,
}

impl Value<'_> {
    fn at(&self) -> Place {
        Place::from((self.el, self.path))
    }

    fn is_core(&self) -> bool {
        self.profile.url.starts_with(FHIR_SD) && self.profile.kind != SdKind::Logical
    }

    /// A date rule applies in core definitions, or if the definition asks for it.
    fn has_date_rule(&self, name: &str) -> bool {
        self.is_core() || self.definition.extension_text(DATE_RULES).is_some_and(|r| r.contains(name))
    }

    pub(super) fn check_length(&self, m: &mut Messages) -> bool {
        let limit = self.definition.max_length;
        let ok = limit.is_none_or(|l| l == 0 || text::length(self.text) as i64 <= i64::from(l));
        rule!(m, "invalid", self.at(), ok, "Type_Specific_Checks_DT_Primitive_Length", limit)
    }
}

/// Durations and the like are quantities too.
pub(super) fn is_quantity(c: &Choice) -> bool {
    matches!(c.type_name, "Quantity" | "Duration" | "Age" | "Count" | "Distance" | "MoneyQuantity" | "SimpleQuantity")
}

impl Validator {
    #[allow(clippy::too_many_arguments)]
    pub(super) fn check_primitive(
        &self,
        scope: &Scope,
        m: &mut Messages,
        path: &str,
        type_name: &str,
        definition: &Definition,
        el: &El,
        profile: &Structure,
        stack: &Rc<Path>,
        parent: &Rc<Path>,
    ) -> Result<bool> {
        let mut ok = true;
        for child in el.all_children() {
            ok &= rule!(m, "invalid", (&child, path), child.name != "value", "ILLEGAL_PROPERTY", "value");
        }
        let text = el.primitive_value();
        let Some(text) = text.as_deref().filter(|t| !t.is_blank()) else {
            return Ok(self.check_no_value(m, path, definition, el, profile, text.as_deref()) && ok);
        };
        let v = Value { scope, path, type_name, definition, el, text, profile, stack, parent };
        ok &= self.check_characters(m, &v);
        if scope.matchetype && text.starts_with('$') {
            check_placeholder(m, &v);
            return Ok(ok);
        }
        self.check_value(m, &v, ok)
    }

    /// A primitive without a value needs extensions that say why.
    fn check_no_value(
        &self,
        m: &mut Messages,
        path: &str,
        definition: &ElementDefinition,
        el: &El,
        profile: &Structure,
        text: Option<&str>,
    ) -> bool {
        let at = || (el, path);
        let explained = el.has_children();
        let mut ok = true;
        match text {
            None => ok &= rule!(m, "invalid", at(), explained, "Type_Specific_Checks_DT_Primitive_ValueExt"),
            Some("") => ok &= rule!(m, "invalid", at(), explained, "Type_Specific_Checks_DT_Primitive_NotEmpty"),
            Some(t) if t.chars().all(is_whitespace) => {
                // JAVA-BUG(value-that-is-only-a-space): right only for strings; for other types it is an error.
                if matches!(el.tree.format, Format::Xml | Format::Turtle) {
                    warning!(m, "informational", at(), explained, "Type_Specific_Checks_DT_Primitive_WS_XML");
                } else {
                    hint!(m, "informational", at(), explained, "Type_Specific_Checks_DT_Primitive_WS_OTHER");
                }
            }
            Some(_) => {}
        }
        let strength = definition.binding.as_ref().and_then(|b| b.strength);
        if strength == Some(BindingStrength::Required) {
            let is_other_version = |e: &El| e.text("url").is_some_and(|u| self.context.xver().matches(&u));
            match el.children_named("extension").into_iter().find(is_other_version) {
                Some(e) => {
                    let (value, url) = (e.text("value"), e.text("url"));
                    let id = "Terminology_TX_Code_ValueSet_XVER_SOURCE";
                    warning!(m, "code-invalid", at(), false, id, value, url);
                }
                None => ok = rule!(m, "code-invalid", at(), false, "Terminology_TX_Code_ValueSet_MISSING"),
            }
        }
        let (id, versioned) = (definition.shown_id(), profile.versioned_url());
        let optional = !definition.must_have_value;
        ok &= rule!(m, "invalid", at(), optional, "PRIMITIVE_MUSTHAVEVALUE_MESSAGE", id, &versioned);
        let alternatives = &definition.value_alternatives;
        if !alternatives.is_empty() {
            let found = alternatives.iter().any(|u| el.has_extension(u));
            let (count, list) = (alternatives.len(), alternatives.join(", "));
            let code = "PRIMITIVE_VALUE_ALTERNATIVES_MESSAGE";
            ok &= rule_plural!(m, "invalid", at(), found, count, code, id, versioned, list);
        }
        ok
    }

    /// Characters that can mislead readers, or that XML does not allow.
    fn check_characters(&self, m: &mut Messages, v: &Value) -> bool {
        let mut ok = true;
        if text::has_directions(v.text) {
            let allowed = !self.settings.no_bidi_characters;
            let shown = text::show_directions(v.text);
            let id = "UNICODE_BIDI_CONTROLS_CHARS_DISALLOWED";
            if rule!(m, "code-invalid", v.at(), allowed, id, shown) {
                let problem = text::unmatched_direction(v.text);
                let id = "UNICODE_BIDI_CONTROLS_CHARS_MATCH";
                warning!(m, "invalid", v.at(), problem.is_none(), id, problem);
            } else {
                ok = false;
            }
        }
        let mut bad: Vec<String> = Vec::new();
        for c in v.text.chars().filter(|c| *c < ' ' && !matches!(c, '\r' | '\n' | '\t')) {
            let code = format!("{:x}", c as u32);
            if !bad.contains(&code) {
                bad.push(code);
            }
        }
        let list = text::java_list(&hash_order(bad.clone()));
        warning_plural!(m, "invalid", v.at(), bad.is_empty(), bad.len(), "UNICODE_XML_BAD_CHARS", list);
        ok
    }

    /// Checks a value by its type, then against what the definition says about it.
    fn check_value(&self, m: &mut Messages, v: &Value, mut ok: bool) -> Result<bool> {
        ok &= self.check_length_and_pattern(m, v)?;
        if v.type_name != "xhtml" {
            self.check_for_html(m, v, &mut ok);
        }
        match v.type_name {
            "boolean" => {
                let valid = matches!(v.text, "true" | "false");
                ok &= rule!(m, "invalid", v.at(), valid, "Type_Specific_Checks_DT_Boolean_Value");
            }
            "uri" | "oid" | "uuid" | "url" | "canonical" => ok &= self.check_uri(m, v)?,
            "id" => {
                let is_own_rule = v.definition.base_path.as_deref() == Some("Resource.id")
                    || v.definition.path == "ElementDefinition.id";
                let valid = is_own_rule || text::is_valid_id(v.text);
                ok &= rule!(m, "invalid", v.at(), valid, "Type_Specific_Checks_DT_ID_Valid", v.text);
            }
            "string" => ok &= check_string(m, v),
            "dateTime" => self.check_date_time(m, v, &mut ok)?,
            "time" => check_time(m, v, &mut ok),
            "date" => ok &= self.check_date(m, v)?,
            "base64Binary" => ok &= self.check_base64(m, v),
            "integer" | "unsignedInt" | "positiveInt" | "integer64" => ok &= check_integer(m, v),
            "decimal" => ok &= check_decimal(m, v),
            "instant" => ok &= self.check_instant(m, v)?,
            "code" => {
                let valid = has_code_spacing(v.text);
                ok &= rule!(m, "invalid", v.at(), valid, "Type_Specific_Checks_DT_Code_WS", v.text);
                ok &= v.check_length(m);
            }
            _ => {}
        }
        if v.definition.binding.is_some() {
            let is_type = v.definition.path == "StructureDefinition.type"
                && v.profile.url == format!("{FHIR_SD}StructureDefinition");
            ok = if is_type {
                self.check_structure_type(m, v)?
            } else {
                self.check_primitive_binding(m, v)? && ok
            };
        }
        // JAVA-BUG(length-of-markdown): right would be to check the length of every type.
        if v.type_name == "markdown" {
            ok &= self.check_markdown(m, v);
        }
        if let (Some(x), "xhtml") = (&v.el.xhtml, v.type_name) {
            ok &= self.check_xhtml(v.scope, m, v.path, v.el, x, v.stack);
        }
        ok &= self.check_definition_values(m, v.path, v.el, v.definition, v.profile, &v.definition.id)?;
        if ok {
            ok &= self.check_type_pattern(m, v);
        }
        Ok(ok)
    }

    fn check_length_and_pattern(&self, m: &mut Messages, v: &Value) -> Result<bool> {
        let mut ok = true;
        if v.definition.has_extension(MIN_LENGTH) {
            let least = least_length(v.definition);
            let length = text::length(v.text);
            ok &= rule!(m, "invalid", v.at(), length as i64 >= least, "PRIMITIVE_TOO_SHORT", length, least);
        }
        if let Some(own) = tree::stated_extension_text(&v.definition.source, REGEX[0])? {
            // JAVA-BUG(regex-on-the-type): right would be to use the regex of a type if the element has none.
            let of_type = v.definition.types.iter().find(|t| tree::has_extension(&t.source, REGEX[0]));
            let regex = of_type.map_or(Ok(Some(own)), |t| tree::stated_extension_text(&t.source, REGEX[0]))?;
            let Some(regex) = regex else { return Ok(ok) };
            ok &= match Pattern::new(regex).and_then(|p| p.matches(v.text)) {
                Ok(fits) => rule!(m, "invalid", v.at(), fits, "Type_Specific_Checks_DT_Primitive_Regex", v.text, regex),
                // Java ends the run here; for the regex of a type it reports this.
                Err(e) => {
                    let id = "TYPE_SPECIFIC_CHECKS_DT_PRIMITIVE_REGEX_EXCEPTION";
                    rule!(m, "invalid", v.at(), false, id, regex, v.type_name, e.to_string())
                }
            };
        }
        Ok(ok)
    }

    fn check_for_html(&self, m: &mut Messages, v: &Value, ok: &mut bool) {
        let clean = || !text::has_html_tag(v.text);
        if self.settings.security_checks {
            *ok &= rule!(m, "invalid", v.at(), clean(), "SECURITY_STRING_CONTENT_ERROR");
        } else if v.type_name != "markdown" {
            let holder = &v.parent.el;
            let is_xhtml = holder.fhir_type(&self.context) == "Extension"
                && holder.text("url").as_deref() == Some(RENDERING_XHTML);
            hint!(m, "invalid", v.at(), is_xhtml || clean(), "SECURITY_STRING_CONTENT_WARNING");
        }
    }

    // ---- dates and times

    fn check_date_time(&self, m: &mut Messages, v: &Value, ok: &mut bool) -> Result<()> {
        *ok &= rule!(m, "invalid", v.at(), matches(DATE_TIME, v.text), DATE_TIME_ERROR, v.text);
        let mut valid = *ok;
        if v.has_date_rule("tz-for-time") {
            // Java counts in units of UTF-16, and digits may be of any script.
            let has_zone = v.text.encode_utf16().skip(10).any(|c| ['-', '+', 'Z'].iter().any(|z| c == *z as u16));
            let complete = !v.text.contains('T') || has_zone;
            valid &= rule!(m, "invalid", v.at(), complete, "Type_Specific_Checks_DT_DateTime_TZ");
        }
        if valid {
            valid &= self.check_date_range(m, v, true)?;
        }
        valid &= v.check_length(m);
        if valid {
            // Unlike for other types, the year is checked unless the definition has other rules.
            let checks_year = v.has_date_rule("year-valid") || !v.definition.has_extension(DATE_RULES);
            valid = self.check_parsed(m, v, Kind::DateTime, checks_year, DATE_TIME_ERROR);
        }
        *ok &= valid;
        Ok(())
    }

    fn check_date(&self, m: &mut Messages, v: &Value) -> Result<bool> {
        let id = "Type_Specific_Checks_DT_Date_Valid";
        let mut ok = rule!(m, "invalid", v.at(), matches(DATE, v.text), id, v.text);
        if ok {
            ok &= self.check_date_range(m, v, false)?;
        }
        ok &= v.check_length(m);
        Ok(ok && self.check_parsed(m, v, Kind::Date, v.has_date_rule("year-valid"), id))
    }

    fn check_instant(&self, m: &mut Messages, v: &Value) -> Result<bool> {
        let id = "Type_Specific_Checks_DT_DateTime_Regex";
        let ok = rule!(m, "invalid", v.at(), matches(INSTANT, v.text), id, v.text);
        let id = "Type_Specific_Checks_DT_Instant_Valid";
        Ok(ok
            && self.check_date_range(m, v, true)?
            && self.check_parsed(m, v, Kind::Instant, v.has_date_rule("year-valid"), id))
    }

    /// Checks that Java could read a date, and that the year makes sense.
    fn check_parsed(&self, m: &mut Messages, v: &Value, kind: Kind, checks_year: bool, id: &str) -> bool {
        let zone = self.engine.settings.zone;
        match DateTime::parse(kind, v.text, zone) {
            Err(e) => rule!(m, "invalid", v.at(), false, id, e.to_string()),
            // Java uses the text of the rules where it catches what goes wrong with a date.
            Ok(_) if kind != Kind::DateTime && !v.is_core() && v.definition.has_extension(DATE_RULES) && v.definition.extension_text(DATE_RULES).is_none() => {
                rule!(m, "invalid", v.at(), false, id, NO_DATE_RULES)
            }
            Ok(_) => {
                if checks_year {
                    let latest = DateTime::now(zone).year() + 80;
                    let year = v.text.get(..4).and_then(|y| y.parse::<i64>().ok());
                    let reasonable = year.is_some_and(|y| (1800..=latest).contains(&y));
                    let id = "Type_Specific_Checks_DT_DateTime_Reasonable";
                    warning!(m, "invalid", v.at(), reasonable, id, v.text);
                }
                true
            }
        }
    }

    /// Checks a date against `minValue` and `maxValue`, which can be relative to now.
    fn check_date_range(&self, m: &mut Messages, v: &Value, has_time: bool) -> Result<bool> {
        let (max, min) = (v.definition.max_value(), v.definition.min_value());
        let invalid = |m: &mut Messages| {
            let id = if has_time { DATE_TIME_ERROR } else { "Type_Specific_Checks_DT_Date_Valid" };
            Ok(rule!(m, "invalid", v.at(), false, id, v.text))
        };
        let Ok(value) = DateTime::parse(Kind::DateTime, v.text, self.engine.settings.zone) else {
            return invalid(m);
        };
        let is_moment = |c: &Choice| {
            c.type_name == "date" || (has_time && matches!(c.type_name, "dateTime" | "instant"))
        };
        let mut ok = true;
        if let Some(max) = &max {
            if is_quantity(max) {
                match self.check_relative(m, v, &value, max, true, has_time) {
                    Some(fits) => ok &= fits,
                    None => return invalid(m),
                }
            } else if !is_moment(max) || max.text().is_none_or(str::is_empty) {
                // JAVA-BUG(maximum-that-is-a-date): the test whether the maximum has a value lacks a `!`, so one without
                // a value is compared, which fails as if the date were wrong.
                return invalid(m);
            }
            // JAVA-BUG(maximum-that-is-a-date): for the same reason a maximum with a value is never compared. Right would
            // be the comparison that the minimum has.
        }
        if let Some(min) = &min {
            if is_quantity(min) {
                match self.check_relative(m, v, &value, min, false, has_time) {
                    Some(fits) => ok &= fits,
                    None => return invalid(m),
                }
            } else if is_moment(min) {
                let limit = min.text().and_then(|t| {
                    DateTime::parse(Kind::DateTime, t, self.engine.settings.zone).ok()
                });
                let after = limit.is_some_and(|l| value.starts_before(&l));
                ok &= rule!(m, "invalid", v.at(), !after, "TYPE_SPECIFIC_CHECKS_DT_DT_LT", min.text());
            } else {
                // Java looks at the maximum here.
                match &max {
                    None => {}
                    Some(max) if max.type_name == "date" => {
                        let limit = max.text().and_then(|t| {
                            DateTime::parse(Kind::DateTime, t, self.engine.settings.zone).ok()
                        });
                        let before = limit.is_some_and(|l| l.starts_before(&value));
                        warning!(m, "invalid", v.at(), !before, "TYPE_SPECIFIC_CHECKS_DT_DT_GT", max.text());
                    }
                    Some(_) => return invalid(m),
                }
            }
        }
        Ok(ok)
    }

    /// Checks a date against a limit that is a time before or after now. Gives nothing where Java cannot
    /// work out the limit, which it takes for a fault of the date.
    fn check_relative(
        &self,
        m: &mut Messages,
        v: &Value,
        value: &DateTime,
        limit: &Choice,
        is_max: bool,
        has_time: bool,
    ) -> Option<bool> {
        let part = |name: &str| limit.value.and_then(|q| q.get(name)?.primitive_text());
        let (system, code) = (part("system").unwrap_or("null"), part("code").unwrap_or("null"));
        let system = if system == UCUM { String::new() } else { format!(" {system}#") };
        let comparator = part("comparator");
        let shown =
            format!("{}{}{system}{code}", comparator.unwrap_or_default(), part("value").unwrap_or("null"));
        let amount = part("value").and_then(BigDecimal::parse);
        let step = match code {
            "a" => Some((Unit::Year, 1)),
            "mo" => Some((Unit::Month, 1)),
            "ms" => Some((Unit::Milli, 1)),
            "wk" => Some((Unit::Milli, 7 * 86_400_000)),
            "d" => Some((Unit::Milli, 86_400_000)),
            "h" => Some((Unit::Milli, 3_600_000)),
            "min" => Some((Unit::Milli, 60_000)),
            "s" => Some((Unit::Milli, 1000)),
            _ => None,
        };
        let is_whole = |a: &BigDecimal| a.strip_trailing_zeros().scale() <= 0;
        let exact = amount.zip(step).filter(|(a, (_, scale))| *scale > 1 || is_whole(a));
        let exact = exact.filter(|_| part("system") == Some(UCUM));
        if !rule!(m, "invalid", v.stack, comparator.is_none(), "TYPE_SPECIFIC_CHECKS_DT_QTY_COMP", &shown) {
            return Some(false);
        }
        // Java fails for a unit or a number that is there without a value, if it gets to use it.
        let has = |name: &str| limit.value.is_some_and(|q| tree::has(q, name));
        let is_hollow = part("code").is_none() || step.is_some() && part("value").is_none();
        if has("value") && has("code") && part("system") == Some(UCUM) && is_hollow {
            return None;
        }
        if !rule!(m, "invalid", v.stack, exact.is_some(), "TYPE_SPECIFIC_CHECKS_DT_QTY_VALUE", &shown)
        {
            return Some(false);
        }
        let (amount, (unit, scale)) = exact?;
        let steps = amount.multiply(&BigDecimal::parse(&scale.to_string())?);
        if amount.is_negative() || !is_whole(&steps) {
            return None;
        }
        let steps = steps.to_i64()?;
        if unit != Unit::Milli && i32::try_from(steps).is_err() {
            return None;
        }
        let mut now = DateTime::now(self.engine.settings.zone);
        now.add(unit, if is_max { steps } else { -steps });
        let day = |d: &DateTime| {
            let mut d = d.clone();
            d.set_precision(Precision::Day);
            d.text().to_string()
        };
        let edge = match self.advisor().relative_date_placeholder() {
            Some(p) => p.to_string(),
            None if has_time => {
                let mut exact = now.clone();
                exact.set_precision(Precision::Milli);
                exact.text().to_string()
            }
            None => day(&now),
        };
        if is_max {
            let ok = !now.starts_before(value);
            Some(rule!(m, "invalid", v.at(), ok, "TYPE_SPECIFIC_CHECKS_DT_QTY_GT_MAX", day(value), shown, edge))
        } else {
            let ok = !value.starts_before(&now);
            let value = format!("DateTimeType[{}]", value.text());
            Some(rule!(m, "invalid", v.at(), ok, "TYPE_SPECIFIC_CHECKS_DT_QTY_GT_MIN", value, shown, edge))
        }
    }

    // ---- other types

    fn check_base64(&self, m: &mut Messages, v: &Value) -> bool {
        let valid = text::is_base64(v.text);
        let mut ok = true;
        // JAVA-BUG(said-once-in-a-trial): this also counts if the messages are thrown away, as those of a trial are.
        // Right would be to forget it with them.
        if crate::budget::insert(&mut self.state.borrow_mut().base64_seen, v.el.key()) {
            if valid {
                let clean = !v.text.chars().any(is_whitespace);
                let id = match self.is_r5_plus() {
                    true => "TYPE_SPECIFIC_CHECKS_DT_BASE64_NO_WS_ERROR",
                    false => "TYPE_SPECIFIC_CHECKS_DT_BASE64_NO_WS_WARNING",
                };
                warning!(m, "invalid", v.at(), clean, id);
            } else {
                let shown = if text::length(v.text) < 100 { v.text } else { "(snip)" };
                ok = rule!(m, "invalid", v.at(), false, "Type_Specific_Checks_DT_Base64_Valid", shown);
            }
        } else if !valid {
            // Reported before; Java then goes on as if the content were valid.
        }
        let limit = super::measures::largest_size(v.definition);
        if let (true, Some(limit)) = (ok, limit) {
            let size = text::base64_size(v.text);
            let id = "TYPE_SPECIFIC_CHECKS_DT_BASE64_TOO_LONG";
            ok &= rule!(m, "structure", v.at(), size as i64 <= limit, id, size, limit);
        }
        ok
    }

    fn check_markdown(&self, m: &mut Messages, v: &Value) -> bool {
        if self.settings.html_in_markdown == Advice::Ignore {
            return true;
        }
        // Definitions of narrative elements talk about HTML.
        let is_about_html = v.path.ends_with(".comment")
            && v.parent.el.text("path").is_some_and(|p| p.ends_with(".text.div"));
        let html = if is_about_html { None } else { super::markdown::first_html(v.text) };
        let Some(html) = html else { return true };
        let start: String = html.java_trim().chars().take(2).collect();
        let is_error = self.settings.html_in_markdown == Advice::Error;
        let severity = if is_error { Severity::Error } else { Severity::Warning };
        let id = "TYPE_SPECIFIC_CHECKS_DT_MARKDOWN_HTML";
        crate::check_as!(severity, m, "invalid", v.at(), false, id, start) || !is_error
    }

    /// Checks a value against the regular expression in the definition of its type.
    fn check_type_pattern(&self, m: &mut Messages, v: &Value) -> bool {
        let name = v.el.fhir_type(&self.context);
        if matches!(name.as_str(), "id" | "base64Binary" | "markdown") {
            return true;
        }
        let Some(regex) = self.type_pattern(&name) else { return true };
        let regex = fixes::fix_regex(&regex);
        let external = v.el.property.date_format.as_deref().map(|f| external_date(f, v.text));
        let failed = |m: &mut Messages, e: String| {
            let id = "TYPE_SPECIFIC_CHECKS_DT_PRIMITIVE_REGEX_EXCEPTION";
            rule!(m, "invalid", v.at(), false, id, regex, &name, e)
        };
        let external = match external.transpose() {
            Ok(e) => e,
            Err(e) => return failed(m, e),
        };
        let pattern = match self.engine.pattern(regex) {
            Ok(p) => p,
            Err(e) => return failed(m, e.to_string()),
        };
        let fits = |s: &str| pattern.matches(s) == Ok(true);
        if fits(v.text) || external.as_deref().is_some_and(fits) {
            return true;
        }
        match external {
            None => {
                let id = "Type_Specific_Checks_DT_Primitive_Regex_Type";
                rule!(m, "invalid", v.at(), false, id, v.text, &name, regex)
            }
            Some(e) => {
                let id = "TYPE_SPECIFIC_CHECKS_DT_PRIMITIVE_REGEX_TYPE_ALT";
                rule!(m, "invalid", v.at(), false, id, v.text, e, &name, regex)
            }
        }
    }

    fn type_pattern(&self, name: &str) -> Option<String> {
        if let Some(known) = self.state.borrow().type_patterns.get(name) {
            return known.clone();
        }
        let find = |e: &Definition| {
            let on_type = || e.types.iter().find_map(|t| extension_text(&t.source, REGEX));
            e.extension_text(REGEX).or_else(on_type).map(str::to_string)
        };
        let sd = self.fetch_type(name);
        let found =
            sd.and_then(|sd| sd.elements_or_none().iter().filter(|e| e.path.ends_with(".value")).find_map(find));
        self.keep(|state| drop(state.type_patterns.insert(name.to_string(), found.clone())));
        found
    }

    /// The type a structure defines or constrains has to exist.
    fn check_structure_type(&self, m: &mut Messages, v: &Value) -> Result<bool> {
        let sd = &v.parent.el;
        if sd.tree.has_unread_part(sd.id) {
            return Ok(true);
        }
        let (url, kind) = (sd.text("url"), sd.text("kind"));
        let is_profile = sd.text("derivation").as_deref() == Some("constraint");
        if is_absolute_url(v.text) {
            let base = |u: &str| u.rsplit_once('/').map_or(u.to_string(), |(b, _)| b.to_string());
            if url.is_none() && !is_profile {
                return Err(null_pointer("String.contains(java.lang.CharSequence)", "\"url\""));
            }
            let url = url.unwrap_or_default();
            let own = base(&url);
            let same = is_profile || base(v.text) == own || base(v.text) == own.replace("StructureDefinition/", "");
            warning!(m, "invalid", v.at(), same, "SD_TYPE_NOT_MATCH_NS", v.text, &url);
            let logical = kind.as_deref() == Some("logical");
            return Ok(rule!(m, "invalid", v.at(), logical, "SD_TYPE_NOT_LOGICAL", v.text, kind));
        }
        if self.context.is_core_type(v.text) {
            let ok = url.as_deref() == Some(&*format!("{FHIR_SD}{}", v.text)) || is_profile;
            return Ok(rule!(m, "invalid", v.at(), ok, "SD_TYPE_NOT_DERIVED", v.text));
        }
        let read = self.approved_resources();
        let names = self.settings.additional_resources.as_ref().or(read.as_ref().as_ref());
        // Java means to say this once, and to go on, but fails with a null pointer.
        if names.is_none() && !std::mem::replace(&mut self.state.borrow_mut().registry_unread, true) {
            warning!(m, "invalid", v.at(), false, "SD_TYPE_ADDITIONAL_UNCHECKABLE", ADDITIONAL_RESOURCES);
        }
        let known = names.is_some_and(|n| n.contains(v.text));
        Ok(rule!(m, "invalid", v.at(), known, "SD_TYPE_NOT_LOCAL", v.text))
    }

    fn approved_resources(&self) -> Rc<Option<BTreeSet<String>>> {
        if self.settings.additional_resources.is_some() {
            return Rc::default();
        }
        let read = || Rc::new(self.fetcher.as_ref().and_then(|f| f.additional_resources()));
        self.state.borrow_mut().registry.get_or_insert_with(read).clone()
    }
}

fn check_placeholder(m: &mut Messages, v: &Value) {
    let types: &[&str] = match v.text {
        "$semver$" | "$token$" | "$version$" => &["code"],
        "$url$" => &["url", "uri", "uuid", "oid", "canonical"],
        "$string$" => &["string"],
        "$date$" => &["date", "dateTime"],
        "$id$" => &["id"],
        "$instant$" => &["dateTime", "instant"],
        "$uuid$" => &["url", "uri", "uuid", "canonical"],
        "$$" => return,
        t => {
            let known = ["$external:", "$choice:", "$fragments:"].iter().any(|p| t.starts_with(p));
            rule!(m, "invalid", v.at(), known, "RESOURCE_MATCHETYPE_UNKNOWN_PATTERN", t);
            return;
        }
    };
    let fits = types.contains(&v.type_name);
    warning!(m, "invalid", v.at(), fits, "RESOURCE_MATCHETYPE_SUSPECT_TYPE", v.type_name, v.text);
}

fn check_string(m: &mut Messages, v: &Value) -> bool {
    let shown = || escape_json(v.text);
    let blank = v.text.chars().all(is_whitespace);
    if warning!(m, "invalid", v.at(), !blank, "Type_Specific_Checks_DT_String_WS_ALL", shown()) {
        let trimmed = v.text.trim_matches([' ', '\t', '\n', '\r']) == v.text;
        warning!(m, "invalid", v.at(), trimmed, "Type_Specific_Checks_DT_String_WS", shown());
    }
    let short = text::length(v.text) <= 1_048_576;
    rule!(m, "invalid", v.at(), short, "Type_Specific_Checks_DT_String_Length") && v.check_length(m)
}

fn check_time(m: &mut Messages, v: &Value, ok: &mut bool) {
    let id = "Type_Specific_Checks_DT_Time_Valid";
    *ok &= rule!(m, "invalid", v.at(), matches(TIME, v.text), id, v.text);
    if !*ok {
        return;
    }
    let limit = |c: Option<Choice>| c.filter(|c| c.type_name == "time")?.text().map(str::to_string);
    // Times of the same form compare as text.
    let max = limit(v.definition.max_value());
    let fits = max.as_deref().is_none_or(|l| l >= v.text);
    *ok &= rule!(m, "invalid", v.at(), fits, "TYPE_SPECIFIC_CHECKS_DT_DT_GT", max.unwrap_or_default());
    let min = limit(v.definition.min_value());
    let fits = min.as_deref().is_none_or(|l| l <= v.text);
    *ok &= rule!(m, "invalid", v.at(), fits, "TYPE_SPECIFIC_CHECKS_DT_DT_LT", min.unwrap_or_default());
}

/// The shortest length that an extension states, which Java reads from an integer or the whole part of a decimal. For
/// any other value it fails, see `limit-without-a-value` in docs/adjudications.json: then there is no limit.
fn least_length(definition: &ElementDefinition) -> i64 {
    let extension = tree::extension(&definition.source, MIN_LENGTH[0]);
    let Some(value) = extension.and_then(|e| tree::choice(e, "value")) else { return 0 };
    let text = value.text().unwrap_or_default();
    match value.type_name {
        "integer" | "positiveInt" | "unsignedInt" => text.parse_number().unwrap_or(0),
        "decimal" => BigDecimal::parse(text).map_or(0, |n| i64::from(n.low_bits() as i32)),
        _ => 0,
    }
}

fn check_integer(m: &mut Messages, v: &Value) -> bool {
    let is_long = v.type_name == "integer64";
    let (valid, id, limits) = match is_long {
        true => (text::is_long(v.text), "Type_Specific_Checks_DT_Integer64_Valid", "integer64"),
        false => (text::is_integer(v.text), "Type_Specific_Checks_DT_Integer_Valid", "integer"),
    };
    if !rule!(m, "invalid", v.at(), valid, id, v.text) {
        return false;
    }
    let number = v.text.parse_number::<i64>().unwrap_or_default();
    let limit = |c: Option<Choice>| {
        let is_same = |t: &str| t == limits || (!is_long && matches!(t, "positiveInt" | "unsignedInt"));
        c.filter(|c| is_same(c.type_name))?.text().map(str::to_string)
    };
    let value = |l: &Option<String>| l.as_ref().and_then(|l| l.parse_number::<i64>().ok());
    let max = limit(v.definition.max_value());
    let fits = value(&max).is_none_or(|l| l >= number);
    let mut ok = rule!(m, "invalid", v.at(), fits, "Type_Specific_Checks_DT_Integer_GT", max.unwrap_or_default());
    let min = limit(v.definition.min_value());
    let fits = value(&min).is_none_or(|l| l <= number);
    ok &= rule!(m, "invalid", v.at(), fits, "Type_Specific_Checks_DT_Integer_LT", min.unwrap_or_default());
    match v.type_name {
        "unsignedInt" => ok & rule!(m, "invalid", v.at(), number >= 0, "Type_Specific_Checks_DT_Integer_LT0"),
        "positiveInt" => ok & rule!(m, "invalid", v.at(), number > 0, "Type_Specific_Checks_DT_Integer_LT1"),
        _ => ok,
    }
}

fn check_decimal(m: &mut Messages, v: &Value) -> bool {
    let problem = text::decimal_problem(v.text);
    let valid = problem != Some(DecimalProblem::Syntax);
    let mut ok = rule!(m, "invalid", v.at(), valid, "Type_Specific_Checks_DT_Decimal_Valid", v.text);
    if valid {
        warning!(m, "value", v.at(), problem.is_none(), "Type_Specific_Checks_DT_Decimal_Range", v.text);
        let is_number = |c: &Choice| {
            matches!(c.type_name, "decimal" | "integer" | "positiveInt" | "unsignedInt") && c.text().is_some()
        };
        // The limits appear in messages as Java writes the objects.
        let shown = |c: &Choice| {
            let class = c.java_class();
            format!("{}[{}]", class.rsplit('.').next().unwrap_or_default(), c.text().unwrap_or_default())
        };
        // JAVA-BUG(exponent-with-a-plus-sign): the numbers are read by the library for units, which does not know `1E+3`,
        // and then no limit is looked at. A limit gets there as `BigDecimal` writes it, which is that for `1e3`, and then
        // nothing fits. Right would be `BigDecimal`.
        let number = ucum::Decimal::parse(v.text).ok();
        let limit = |c: &Choice| ucum::Decimal::parse(&BigDecimal::parse(c.text()?)?.to_string()).ok();
        let order = |c: &Choice| Some(number.as_ref()?.compare(&limit(c)?));
        let is_read = number.is_some();
        if let Some(max) = v.definition.max_value().filter(is_number).filter(|_| is_read) {
            let fits = order(&max).is_some_and(|o| o.is_le());
            ok &= rule!(m, "invalid", v.at(), fits, "Type_Specific_Checks_DT_Decimal_GT", shown(&max));
        }
        if let Some(min) = v.definition.min_value().filter(is_number).filter(|_| is_read) {
            let fits = order(&min).is_some_and(|o| o.is_ge());
            ok &= rule!(m, "invalid", v.at(), fits, "Type_Specific_Checks_DT_Decimal_LT", shown(&min));
        }
    }
    ok & check_decimal_places(m, v.at(), v.text, v.definition)
}

pub(super) fn check_decimal_places(m: &mut Messages, at: Place, value: &str, d: &ElementDefinition) -> bool {
    let Some(limit) = d.extension_text(MAX_DECIMALS).and_then(|n| n.parse_number::<i64>().ok()) else { return true };
    let places = value.split_once('.').map_or(0, |(_, f)| f.len());
    rule!(m, "structure", at, places as i64 <= limit, "TYPE_SPECIFIC_CHECKS_DT_DECIMAL_CHARS", places, limit)
}

/// Codes have single spaces between words, and no other whitespace.
fn has_code_spacing(s: &str) -> bool {
    let mut after_space = true;
    for c in s.chars() {
        if c == ' ' && after_space || c != ' ' && is_whitespace(c) {
            return false;
        }
        after_space = c == ' ';
    }
    !after_space || s.is_empty()
}

/// A date in the form that CDA uses.
fn external_date(format: &str, value: &str) -> std::result::Result<String, String> {
    if !matches!(format, "v3" | "YYYYMMDDHHMMSS.UUUU[+|-ZZzz]") {
        return Err(crate::msg!("Unknown_Date_format_", format));
    }
    DateTime::parse(Kind::DateTime, value, TimeZone::default()).map_err(|e| e.to_string())?;
    let keep = |(i, c): (usize, char)| {
        let separator = c == ':' || (i == 10 && c == 'T') || (c == '-' && (i == 4 || i == 7));
        (!separator).then_some(c)
    };
    Ok(value.chars().enumerate().filter_map(keep).collect())
}
