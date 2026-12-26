//! Operators: equality, order, logic and arithmetic.

use crate::characters::JavaText;
use super::decimal::BigDecimal;
use super::engine::{fail, fail_plural};
use super::error::{Error, Result};
use super::eval::{utf16_len, Items, Looked, Run};
use super::host::{Coded, Coding, CodeProblem};
use super::index::{Different, Index, FEW};
use super::item::{compare_deep, Data, Item, Value};
use super::lexer::TIME_UNITS;
use super::model::Model;
use super::node::{Id, Operation, Quantity};
use super::temporal::{DateTime, Kind, Precision, Unit};
use super::text::{digit, equivalent, equivalent_numbers, parse_double, ParseNumber};
use super::ucum::{self, Decimal, Pair};
use crate::{msg, units};
use std::cmp::Ordering;

pub const UCUM: &str = "http://unitsofmeasure.org";
/// Decimals with this many digits, or an exponent this large, are never written out in full.
const MAX_DECIMAL_SIZE: i64 = 1000;
/// More than any date can be moved by, in any unit.
const MAX_DATE_ARITHMETIC: i64 = 1_000_000_000_000_000;

pub(super) const DATES: [&str; 3] = ["date", "dateTime", "instant"];
const NUMBERS: [&str; 4] = ["integer", "decimal", "unsignedInt", "positiveInt"];

pub fn is_normal_size(d: &BigDecimal) -> bool {
    (d.precision() as i64) < MAX_DECIMAL_SIZE && d.scale().abs() < MAX_DECIMAL_SIZE
}

/// What Java says about a date without a value that is compared.
const NO_YEAR: &str = r#"Cannot invoke "java.lang.Integer.intValue()" because the return value of "org.hl7.fhir.model.core.BaseDateTimeType.getYear()" is null"#;

const NO_PLAIN_VALUE: &str = r#"Cannot invoke "java.math.BigDecimal.toPlainString()" because the return value of "org.hl7.fhir.model.core.Quantity.getValue()" is null"#;
const NO_CODE: &str = r#"Cannot invoke "String.contains(java.lang.CharSequence)" because the return value of "org.fhir.ucum.Pair.getCode()" is null"#;
const NO_TIME: &str = r#"Cannot invoke "java.util.Date.getTime()" because the return value of "org.hl7.fhir.model.core.BaseDateTimeType.getValue()" is null"#;

/// Whether a date has a value. One can have only extensions, or a text of spaces, which Java reads as no date.
fn has_date(item: &Item, model: &Model) -> bool {
    !matches!(item, Item::Element(_)) || item.text(model).is_some_and(|t| !t.trim_matches(' ').is_empty())
}

/// Whether a decimal in a text can be worked with. Text that is not a decimal is left to whatever
/// uses it.
pub fn is_normal_text(text: &str) -> bool {
    text.len() as i64 <= MAX_DECIMAL_SIZE + 20
        && BigDecimal::parse(text).is_none_or(|d| is_normal_size(&d))
}

pub fn decimal_text(d: &BigDecimal) -> String {
    if is_normal_size(d) { d.to_plain_string() } else { d.to_string() }
}

/// Drops zeros after the decimal point.
pub fn trim_zeros(text: &str) -> &str {
    if !text.contains('.') || text.contains(['e', 'E']) {
        return text;
    }
    text.trim_end_matches('0').trim_end_matches('.')
}

fn same_decimal(a: Option<&str>, b: Option<&str>) -> bool {
    let (a, b) = (a.unwrap_or(""), b.unwrap_or(""));
    if is_normal_text(a) && is_normal_text(b) {
        if let (Some(a), Some(b)) = (BigDecimal::parse(a), BigDecimal::parse(b)) {
            return a.compare(&b) == Ordering::Equal;
        }
    }
    trim_zeros(a) == trim_zeros(b)
}

/// The order of Java strings, which compares UTF-16 units.
pub fn compare_text(a: &str, b: &str) -> Ordering {
    if a.is_ascii() || b.is_ascii() { a.cmp(b) } else { units::units(a).cmp(units::units(b)) }
}

fn is_ucum(q: &Quantity) -> bool {
    q.system.as_deref() == Some(UCUM)
}

fn is_ucum_or_none(q: &Quantity) -> bool {
    q.system.is_none() || is_ucum(q)
}

fn pair(q: &Quantity) -> Option<Pair> {
    let value = Decimal::parse(&q.value.as_ref()?.to_plain_string()).ok()?;
    Some(Pair { value, code: q.code.clone().unwrap_or("1".into()) })
}

fn canonical(q: &Quantity) -> Option<Pair> {
    if !is_ucum(q) || !q.value.as_ref().is_some_and(is_normal_size) {
        return None;
    }
    ucum::canonical_form(&pair(q)?).ok()
}

/// A calendar unit without its plural.
fn singular(unit: &str) -> &str {
    if TIME_UNITS.contains(&unit) { unit.trim_end_matches('s') } else { unit }
}

/// Whether the units are the same as written. If either has a code, the codes decide.
fn same_unit(a: &Quantity, b: &Quantity) -> bool {
    if a.code.is_some() || b.code.is_some() {
        return a.code == b.code;
    }
    a.unit.as_deref().map(singular) == b.unit.as_deref().map(singular)
}

/// A quantity in calendar years or months as the UCUM unit, which is what it is equivalent to.
fn calendar_as_ucum(q: &Quantity) -> Quantity {
    let code = match q.unit.as_deref().map(singular) {
        Some("year") => "a",
        Some("month") => "mo",
        _ => return q.clone(),
    };
    if q.code.is_some() || !is_ucum_or_none(q) {
        return q.clone();
    }
    Quantity { system: Some(UCUM.into()), code: Some(code.into()), ..q.clone() }
}

/// Whether a quantity is a plain number, which takes the unit of what it is added to.
fn is_plastic(q: &Quantity) -> bool {
    q.code.is_none() && q.unit.is_none() || q.code.as_deref() == Some("1") && is_ucum_or_none(q)
}

fn number(value: BigDecimal) -> Quantity {
    let (system, code) = (Some(UCUM.into()), Some("1".into()));
    Quantity { value: Some(value), system, code, ..Quantity::default() }
}

/// Whether the unit is a UCUM one with no dimension, such as `%`.
fn has_no_dimension(q: &Quantity) -> bool {
    let units = q.code.as_deref().filter(|_| is_ucum(q)).map(ucum::canonical_units);
    matches!(units, Some(Ok(u)) if u.is_empty() || u == "1")
}

/// A value in the unit of another quantity. The unit is the code, if that is a UCUM one.
fn in_unit_of(value: BigDecimal, q: &Quantity) -> Quantity {
    let coded = q.code.clone().filter(|_| is_ucum_or_none(q));
    Quantity {
        value: Some(value),
        comparator: None,
        unit: coded.or(q.unit.clone()),
        system: q.system.clone(),
        code: q.code.clone(),
    }
}

/// The calendar unit a quantity was written with, in the plural.
fn calendar_keyword(q: &Quantity) -> Option<String> {
    let unit = q.unit.as_deref().filter(|u| TIME_UNITS.contains(u))?;
    let keyword = format!("{}s", singular(unit));
    if let Some(code) = &q.code {
        let own = match keyword.as_str() {
            "weeks" => "wk",
            "days" => "d",
            "hours" => "h",
            "minutes" => "min",
            "seconds" => "s",
            "milliseconds" => "ms",
            _ => return None,
        };
        if !is_ucum_or_none(q) || code != own {
            return None;
        }
    }
    Some(keyword)
}

/// "year" or "month" for a calendar unit that UCUM does not have.
fn calendar_only(q: &Quantity) -> Option<&str> {
    let unit = q.unit.as_deref().filter(|_| q.code.is_none())?;
    Some(singular(unit)).filter(|u| matches!(*u, "year" | "month"))
}

fn convert(value: &BigDecimal, from: &str, to: &str) -> Option<BigDecimal> {
    let value = Decimal::parse(&value.to_plain_string()).ok()?;
    let converted = BigDecimal::parse(&ucum::convert(&value, from, to).ok()?.to_text())?;
    let tidy = converted.strip_trailing_zeros();
    Some(if tidy.scale() < 0 { tidy.round_to(0) } else { tidy })
}

/// Adds or subtracts, in the more granular unit of the two. Gives nothing if the units cannot go
/// together.
fn add_quantities(left: &Quantity, right: &Quantity, subtract: bool) -> Option<Quantity> {
    let (a, b) = (left.value.as_ref()?, right.value.as_ref()?);
    if !is_normal_size(a) || !is_normal_size(b) {
        return None;
    }
    let b = if subtract { b.negate() } else { b.clone() };
    let plain = |q: &Quantity, v: &BigDecimal| if is_plastic(q) { number(v.clone()) } else { q.clone() };
    let (left, right) = (plain(left, a), plain(right, right.value.as_ref()?));
    let (plastic_left, plastic_right) = (is_plastic(&left), is_plastic(&right));
    if plastic_left != plastic_right {
        let other = if plastic_left { &right } else { &left };
        if !has_no_dimension(other) {
            return Some(in_unit_of(a.add(&b), other));
        }
    }
    if same_unit(&left, &right) {
        let mut result = in_unit_of(a.add(&b), &left);
        let keyword = calendar_keyword(&left);
        if keyword.is_some() && keyword == calendar_keyword(&right) {
            result.unit = keyword;
        }
        return Some(result);
    }
    match (calendar_only(&left), calendar_only(&right)) {
        (None, None) => {}
        (Some("month"), Some(_)) => {
            return Some(in_unit_of(a.add(&b.multiply(&BigDecimal::from(12))), &left));
        }
        (Some(_), Some(_)) => {
            return Some(in_unit_of(a.multiply(&BigDecimal::from(12)).add(&b), &right));
        }
        _ => return None,
    }
    if !is_ucum(&left) || !is_ucum(&right) {
        return None;
    }
    let (from, to) = (left.code.as_deref()?, right.code.as_deref()?);
    let one = |code: &str| {
        ucum::canonical_form(&Pair { value: Decimal::one(), code: code.into() }).ok()
    };
    let (l, r) = (one(from)?, one(to)?);
    if l.code != r.code {
        return None;
    }
    match l.value.compare(&r.value) {
        Ordering::Equal => {
            Some(in_unit_of(a.add(&b), if plastic_left { &right } else { &left }))
        }
        Ordering::Less => Some(in_unit_of(a.add(&convert(&b, to, from)?), &left)),
        Ordering::Greater => Some(in_unit_of(convert(a, from, to)?.add(&b), &right)),
    }
}

/// Multiplies or divides by a plain number, keeping the unit.
fn scale_quantity(q: &Quantity, by: &Quantity, divide: bool) -> Result<Option<Quantity>> {
    let value = q.value.as_ref().ok_or_else(|| Error::new(NO_PLAIN_VALUE))?;
    let by = by.value.as_ref().ok_or_else(|| Error::new(r#"Cannot invoke "java.math.BigDecimal.toPlainString()" because "by" is null"#))?;
    let scaled = || {
        let (value, by) = (Decimal::parse(&value.to_plain_string()).ok()?, Decimal::parse(&by.to_plain_string()).ok()?);
        if divide && by.is_zero() {
            return None;
        }
        let scaled = if divide { value.divide(&by).ok()? } else { value.multiply(&by) };
        let mut result = in_unit_of(BigDecimal::parse(&scaled.to_text())?, q);
        result.unit = calendar_keyword(q).or(result.unit);
        Some(result)
    };
    Ok(scaled())
}

/// A UCUM quantity for a multiplication or division. Java joins the codes of both, whether there are any or not.
fn factor(q: &Quantity) -> Result<Option<Pair>> {
    if !is_ucum(q) {
        return Ok(None);
    }
    let value = q.value.as_ref().ok_or_else(|| Error::new(NO_PLAIN_VALUE))?;
    Ok(Decimal::parse(&value.to_plain_string()).ok().map(|value| Pair { value, code: q.code.clone().unwrap_or("null".into()) }))
}

fn from_pair(p: &Pair) -> Option<Quantity> {
    let code = if p.code.is_empty() { "1" } else { &p.code };
    Some(Quantity {
        value: Some(BigDecimal::parse(&p.value.to_text())?),
        comparator: None,
        unit: Some(code.into()),
        system: Some(UCUM.into()),
        code: Some(code.into()),
    })
}

fn empty() -> Items {
    Items::new()
}

fn one(item: impl Into<Item>) -> Items {
    vec![item.into()]
}

fn maybe(value: Option<impl Into<Item>>) -> Items {
    value.map(Into::into).into_iter().collect()
}

impl Run<'_> {
    pub fn operate(
        &mut self,
        left: Looked,
        operation: Operation,
        right: Looked,
        id: Id,
    ) -> Result<Items> {
        use Operation::*;
        Ok(match operation {
            Equals => maybe(self.equal_lists(&left, &right)?),
            NotEquals => maybe(self.unequal_lists(&left, &right)?),
            Equivalent => one(self.equivalent_lists(&left, &right, id)?),
            NotEquivalent => one(!self.equivalent_lists(&left, &right, id)?),
            LessThan | Greater | LessOrEqual | GreaterOrEqual => {
                maybe(self.compare(&left, &right, operation, id)?)
            }
            Union => {
                let mut result = Different::default();
                self.add_new(&left, &mut result, id)?;
                self.add_new(&right, &mut result, id)?;
                result.items
            }
            In => maybe(self.is_in(&left, &right, id)?),
            Contains => maybe(self.contains_all(&left, &right, id)?),
            MemberOf => maybe(self.any_member(&left, &right, id)?),
            And | Or | Xor | Implies => maybe(self.logic(&left, operation, &right, id)?),
            Plus | Minus => self.add(&left, &right, operation == Minus, id)?,
            Times | DivideBy => self.multiply(&left, &right, operation == DivideBy, id)?,
            Div | Mod => self.divide_whole(&left, &right, operation == Mod, id)?,
            Concatenate => one(self.concatenate(&left, &right, id, false)?),
            // Own text: `is` and `as` are done elsewhere.
            Is | As => return Err(Error::new("Types are not operands")),
        })
    }

    fn logic(
        &self,
        left: &[Item],
        operation: Operation,
        right: &[Item],
        id: Id,
    ) -> Result<Option<bool>> {
        let l = self.truth(left, id)?;
        if operation == Operation::Implies && l == Some(false) {
            return Ok(Some(true));
        }
        let r = self.truth(right, id)?;
        Ok(match operation {
            Operation::And if l == Some(false) || r == Some(false) => Some(false),
            Operation::Or if l == Some(true) || r == Some(true) => Some(true),
            Operation::And => l.zip(r).map(|_| true),
            Operation::Or => l.zip(r).map(|_| false),
            Operation::Xor => l.zip(r).map(|(l, r)| l != r),
            _ if r == Some(true) => Some(true),
            _ => l.zip(r).map(|_| false),
        })
    }

    /// FHIRPath equality; `None` if it cannot be decided.
    pub fn equals(&self, a: &Item, b: &Item) -> Result<Option<bool>> {
        crate::budget::look();
        let model = self.model;
        if let (Item::Value(Value { data: Data::Text("string", text), .. }), Item::Element(_)) = (a, b) {
            // What is below comes to the same. Each reference to a contained resource is looked for among the ids of all.
            if b.text(model).as_deref() != Some(text) && !b.has_type(model, &["decimal", "Quantity"]) {
                return Ok(Some(false));
            }
        }
        if let (Some(a), Some(b)) = (a.quantity(model)?, b.quantity(model)?) {
            return Ok(equal_quantities(&a, &b));
        }
        let primitive = (a.is_primitive(model), b.is_primitive(model));
        // Types of logical models can hold a value without being primitive.
        if (primitive.0 || a.has_text(model)) != (primitive.1 || b.has_text(model)) {
            return Ok(Some(false));
        }
        if a.has_type(model, &DATES) && b.has_type(model, &DATES) {
            return self.same_date(a, b);
        }
        if a.has_type(model, &["decimal"]) || b.has_type(model, &["decimal"]) {
            let (a, b) = (a.text(model), b.text(model));
            return Ok(Some(same_decimal(a.as_deref(), b.as_deref())));
        }
        if primitive == (true, true) {
            // JAVA-BUG(times-of-another-precision): times are compared as text, so 10:30:00 is not 10:30:00.0. Right would
            // be to compare them as `<` does.
            // JAVA-BUG(equal-text-of-another-type): 1 is '1' and true is 'true'. Right would be that values of different
            // types are not equal.
            return Ok(Some(a.text(model) == b.text(model)));
        }
        Ok(Some(compare_deep(a, b, model, self.engine.settings.zone)?))
    }

    fn same_date(&self, a: &Item, b: &Item) -> Result<Option<bool>> {
        // JAVA-BUG(dates-without-a-value-in-expressions): as in `date_time`, but it fails at another place if the other
        // date has a time zone.
        for (empty, other) in [(a, b), (b, a)] {
            if !has_date(empty, self.model) && has_date(other, self.model) && self.date_time(other)?.has_zone() {
                return Err(Error::new(NO_TIME));
            }
        }
        Ok(self.date_time(a)?.equals(&*self.date_time(b)?))
    }

    fn date_time(&self, item: &Item) -> Result<std::sync::Arc<DateTime>> {
        if !has_date(item, self.model) {
            // JAVA-BUG(dates-without-a-value-in-expressions): a date without a value is compared all the same, which
            // fails. Right would be no result.
            return Err(Error::new(NO_YEAR));
        }
        item.date_time(self.model, Kind::DateTime, self.engine.settings.zone)
    }

    pub fn holds(&self, list: &[Item], index: Option<&Index>, item: &Item) -> Result<bool> {
        self.find(list, index, item, |other| self.equals(other, item))
    }

    /// Adds the items that are not there yet.
    pub fn add_new(&mut self, items: &[Item], result: &mut Different, id: Id) -> Result<()> {
        for item in items {
            self.check_limits(id, result.items.len(), result.items.len())?;
            if !self.has(result, item)? {
                self.push(item, result);
            }
        }
        Ok(())
    }

    fn equal_lists(&self, left: &[Item], right: &[Item]) -> Result<Option<bool>> {
        if left.is_empty() || right.is_empty() {
            return Ok(None);
        }
        if left.len() != right.len() {
            return Ok(Some(false));
        }
        let mut result = Some(true);
        for (a, b) in left.iter().zip(right) {
            match self.equals(a, b)? {
                Some(false) => return Ok(Some(false)),
                None => result = None,
                Some(true) => {}
            }
        }
        Ok(result)
    }

    /// Java has this as true only when every pair differs.
    fn unequal_lists(&self, left: &[Item], right: &[Item]) -> Result<Option<bool>> {
        if !self.engine.settings.legacy_mode && (left.is_empty() || right.is_empty()) {
            return Ok(None);
        }
        if left.len() != right.len() {
            return Ok(Some(true));
        }
        let mut result = Some(true);
        for (a, b) in left.iter().zip(right) {
            match self.equals(a, b)? {
                // JAVA-BUG(lists-that-are-not-equal): one pair that is equal is enough for `!=` to be false. Right would
                // be the opposite of `=`.
                Some(true) => return Ok(Some(false)),
                None => result = None,
                Some(false) => {}
            }
        }
        Ok(result)
    }

    fn equivalent_lists(&mut self, left: &[Item], right: &[Item], id: Id) -> Result<bool> {
        if left.len() != right.len() {
            return Ok(false);
        }
        for a in left {
            self.check_limits(id, 0, right.len())?;
            let mut found = false;
            for b in right {
                if self.equivalent(a, b)? {
                    found = true;
                    break;
                }
            }
            if !found {
                return Ok(false);
            }
        }
        Ok(true)
    }

    fn equivalent(&self, a: &Item, b: &Item) -> Result<bool> {
        crate::budget::look();
        let model = self.model;
        if let (Some(a), Some(b)) = (a.quantity(model)?, b.quantity(model)?) {
            return Ok(equivalent_quantities(&a, &b));
        }
        let both = |types: &[&str]| a.has_type(model, types) && b.has_type(model, types);
        if both(&["integer"]) || both(&["boolean"]) {
            return Ok(self.equals(a, b)? == Some(true));
        }
        if both(&NUMBERS) {
            return Ok(equivalent_numbers(a.text(model).as_deref(), b.text(model).as_deref()));
        }
        if both(&["date", "dateTime", "time", "instant"]) {
            return Ok(self.same_date(a, b)? == Some(true));
        }
        if a.is_primitive(model) && b.is_primitive(model) {
            return Ok(equivalent(a.text(model).as_deref(), b.text(model).as_deref()));
        }
        if a.is_primitive(model) || b.is_primitive(model) {
            return Ok(false);
        }
        self.equivalent_children(a, b)
    }

    fn equivalent_children(&self, a: &Item, b: &Item) -> Result<bool> {
        let (a, b) = (self.named_children(a), self.named_children(b));
        if a.len() != b.len() {
            return Ok(false);
        }
        for (name, mine) in &a {
            let theirs = b.iter().find(|(n, _)| n == name).map(|(_, t)| t);
            let Some(theirs) = theirs.filter(|t| t.len() == mine.len()) else {
                return Ok(false);
            };
            for (x, y) in mine.iter().zip(theirs) {
                if !self.equivalent(x, y)? {
                    return Ok(false);
                }
            }
        }
        Ok(true)
    }

    /// The children by name, in their order: the first that cannot be compared ends it.
    fn named_children(&self, item: &Item) -> Vec<(String, Items)> {
        let mut all = Items::new();
        item.all_children(self.model, &mut all);
        let mut result: Vec<(String, Items)> = Vec::new();
        for child in all {
            match result.iter_mut().find(|(name, _)| *name == child.name()) {
                Some((_, same)) => same.push(child),
                None => result.push((child.name().to_string(), vec![child])),
            }
        }
        result
    }

    fn compare(
        &self,
        left: &[Item],
        right: &[Item],
        operation: Operation,
        id: Id,
    ) -> Result<Option<bool>> {
        let ([l], [r]) = (left, right) else { return Ok(None) };
        let model = self.model;
        let order = if l.is_primitive(model) && r.is_primitive(model) {
            let (Some(a), Some(b)) = (l.text(model), r.text(model)) else { return Ok(None) };
            let both = |types: &[&str]| l.has_type(model, types) && r.has_type(model, types);
            // JAVA-BUG(integers-that-are-less): `<` does not know the integer subtypes. Right would be to take them, as
            // the other three do.
            let numbers = if operation == Operation::LessThan { &NUMBERS[..2] } else { &NUMBERS };
            if l.is_text(model) && r.is_text(model) {
                Some(compare_text(&a, &b))
            } else if both(numbers) {
                let number = |s: &str| parse_double(s).ok_or_else(|| bad_double(s));
                let (a, b) = (number(&a)?, number(&b)?);
                if a.is_nan() || b.is_nan() {
                    return Ok(Some(false));
                }
                a.partial_cmp(&b)
            } else if both(&DATES) {
                let normal = |d: &DateTime| {
                    if d.precision() > Precision::Day { d.to_utc() } else { d.clone() }
                };
                // Java reads the texts of both before it looks at the date of either.
                if !has_date(l, model) && has_date(r, model) {
                    self.date_time(r)?;
                }
                normal(&*self.date_time(l)?).compare(&normal(&*self.date_time(r)?))
            } else if both(&["time"]) {
                self.time(l)?.compare(&self.time(r)?)
            } else {
                let (a, b) = (l.type_name(model), r.type_name(model));
                let (a, b) = (a.as_ref(), b.as_ref());
                return Err(fail!(self.engine, self.e, id, "FHIRPATH_CANT_COMPARE", a, b));
            }
        } else if l.type_name(model) == "Quantity" && r.type_name(model) == "Quantity" {
            match (l.quantity(model)?, r.quantity(model)?) {
                (Some(a), Some(b)) => compare_quantities(&a, &b),
                _ => None,
            }
        } else {
            None
        };
        Ok(order.map(|order| match operation {
            Operation::LessThan => order.is_lt(),
            Operation::Greater => order.is_gt(),
            Operation::LessOrEqual => order.is_le(),
            _ => order.is_ge(),
        }))
    }

    fn is_in(&self, left: &[Item], right: &Looked, id: Id) -> Result<Option<bool>> {
        if left.is_empty() {
            return Ok(None);
        }
        if right.is_empty() {
            return Ok(Some(false));
        }
        self.check_left_count(left, "in", id)?;
        let left = &left[0];
        self.find(right, self.kept_index(right), left, |r| self.equals(left, r)).map(Some)
    }

    /// The index of a list that is kept, as that is searched again.
    fn kept_index<'k>(&self, list: &'k Looked) -> Option<&'k Index> {
        let Looked::Kept(known) = list else { return None };
        (known.items.len() > FEW).then(|| known.index.get_or_init(|| self.index(&known.items)))
    }

    fn contains_all(&mut self, left: &Looked, right: &[Item], id: Id) -> Result<Option<bool>> {
        if right.is_empty() {
            return Ok(None);
        }
        let own = self.kept_index(left).is_none().then(|| self.index_for(left, right.len())).flatten();
        for r in right {
            self.check_limits(id, 0, left.len())?;
            if !self.holds(left, self.kept_index(left).or(own.as_ref()), r)? {
                return Ok(Some(false));
            }
        }
        Ok(Some(true))
    }

    fn any_member(&mut self, left: &[Item], right: &[Item], id: Id) -> Result<Option<bool>> {
        let url = self.first_text(right)?;
        if !self.host.has_value_set(&url)? {
            return Ok(None);
        }
        let mut result = Some(false);
        for item in left {
            self.check_limits(id, 0, 1)?;
            match self.membership(item, &url)? {
                Some(true) => return Ok(Some(true)),
                Some(false) => {}
                None => result = None,
            }
        }
        Ok(result)
    }

    pub fn coding(&self, item: &Item) -> Coding {
        let child = |name: &str| item.child_text(self.model, name);
        Coding {
            system: child("system"),
            version: child("version"),
            // Java takes an empty text for none here.
            code: child("code").filter(|c| !c.is_empty()),
            display: child("display"),
            written: None,
            // Java sets the parts of a single coding one by one, and only the texts.
            hollow_system: false,
            hollow_code: false,
        }
    }

    /// A coding within a concept. Java converts the whole concept, which trims codes, and keeps elements without a value.
    fn converted_coding(&self, item: &Item) -> Coding {
        let coding = self.coding(item);
        let is_hollow = |name: &str, text: &Option<String>| {
            let child = item.child(self.model, name).filter(|_| text.is_none());
            child.is_some_and(|c| ["id", "extension"].iter().any(|n| c.child(self.model, n).is_some()))
        };
        let (hollow_system, hollow_code) = (is_hollow("system", &coding.system), is_hollow("code", &coding.code));
        let code = coding.code.as_deref().map(|c| c.trim_matches(|c| c <= ' ').to_string());
        Coding { written: coding.code.clone().filter(|_| code != coding.code), code, hollow_system, hollow_code, ..coding }
    }

    pub fn concept(&self, item: &Item) -> Coded {
        let mut codings = Items::new();
        item.children(self.model, "coding", &mut codings);
        Coded::Concept {
            codings: codings.iter().map(|c| self.converted_coding(c)).collect(),
            text: item.child_text(self.model, "text"),
        }
    }

    /// Whether a code is in a value set; `None` if that cannot be determined.
    pub fn membership(&self, item: &Item, value_set: &str) -> Result<Option<bool>> {
        let coded = match item.type_name(self.model).as_ref() {
            name @ ("code" | "string" | "uri") => {
                match if name == "code" { self.host.coding_of_code(item)? } else { None } {
                    Some(coding) => Coded::Coding(coding),
                    None => Coded::Code(item.text(self.model).map(|t| t.into_owned()).unwrap_or_default()),
                }
            }
            "Coding" => Coded::Coding(self.coding(item)),
            "CodeableConcept" => self.concept(item),
            _ => return Ok(Some(false)),
        };
        if matches!(&coded, Coded::Concept { codings, .. } if codings.iter().any(|c| c.hollow_system)) {
            // JAVA-BUG(system-with-only-an-extension): as for a value set. Right would be a coding without a system.
            return Err(Error::new("Cannot invoke \"String.lastIndexOf(int)\" because \"system\" is null"));
        }
        let Some(found) = self.host.validate_code(&coded, value_set)? else { return Ok(None) };
        // JAVA-BUG(member-with-a-wrong-display): the answer to a code with another display is that it is not valid, so it
        // is no member. Right would be not to look at the display.
        let undecided = match found.problem {
            Some(CodeProblem::BlockedByOptions) => return Ok(None),
            Some(CodeProblem::Other) | None => found.has_unknown_systems,
            Some(_) => true,
        };
        Ok(if found.ok { Some(true) } else { Some(false).filter(|_| !undecided) })
    }

    fn check_left_count(&self, left: &[Item], operator: &str, id: Id) -> Result<()> {
        if left.len() <= 1 {
            return Ok(());
        }
        let (count, found) = (left.len(), self.join(left)?);
        Err(fail_plural!(self.engine, self.e, id, count, "FHIRPATH_LEFT_VALUE", operator, found))
    }

    fn check_right_count(&self, right: &[Item], operator: &str, id: Id) -> Result<()> {
        if right.len() <= 1 {
            return Ok(());
        }
        let count = right.len();
        Err(fail_plural!(self.engine, self.e, id, count, "FHIRPATH_RIGHT_VALUE", operator))
    }

    fn wrong_left(&self, item: &Item, operator: &str, id: Id) -> Error {
        let found = item.type_name(self.model);
        let found = found.as_ref();
        fail!(self.engine, self.e, id, "FHIRPATH_LEFT_VALUE_WRONG_TYPE", operator, found)
    }

    fn wrong_right(&self, item: &Item, operator: &str, id: Id) -> Error {
        let found = item.type_name(self.model);
        let found = found.as_ref();
        fail!(self.engine, self.e, id, "FHIRPATH_RIGHT_VALUE_WRONG_TYPE", operator, found)
    }

    fn incompatible(&self, l: &Item, r: &Item, operator: &str, id: Id) -> Error {
        let (l, r) = (l.type_name(self.model), r.type_name(self.model));
        let (l, r) = (l.as_ref(), r.as_ref());
        fail!(self.engine, self.e, id, "FHIRPATH_OP_INCOMPATIBLE", operator, l, r)
    }

    pub fn integer(&self, item: &Item) -> Result<i32> {
        if let Item::Value(super::item::Value { data: Data::Integer(n, _), .. }) = item {
            return Ok(*n);
        }
        let text = item.text(self.model);
        let text = text.ok_or_else(|| Error::new("Cannot parse null string"))?;
        text.parse_number().map_err(|_| bad_number(&text))
    }

    pub fn decimal(&self, item: &Item) -> Result<BigDecimal> {
        if let Item::Value(super::item::Value { data: Data::Decimal(d, _), .. }) = item {
            return Ok(d.clone());
        }
        let text = item.text(self.model).ok_or_else(|| Error::new(r#"Cannot invoke "String.toCharArray()" because "val" is null"#))?;
        BigDecimal::parse(&text).ok_or_else(|| bad_decimal(&text))
    }

    /// Both items as decimals, unless either is too big to work with.
    fn decimals(&self, l: &Item, r: &Item) -> Result<Option<(BigDecimal, BigDecimal)>> {
        let normal = |i: &Item| i.text(self.model).is_none_or(|t| is_normal_text(&t));
        if !normal(l) || !normal(r) {
            return Ok(None);
        }
        Ok(Some((self.decimal(l)?, self.decimal(r)?)))
    }

    /// Whether these are a quantity and a quantity or number.
    fn is_quantity_arithmetic(&self, l: &Item, r: &Item) -> bool {
        let (a, b) = (l.is_quantity(self.model), r.is_quantity(self.model));
        let number = |i: &Item| i.has_type(self.model, &["integer", "decimal"]);
        (a || b) && (a || number(l)) && (b || number(r))
    }

    /// A quantity, or a number as one.
    fn arithmetic_quantity(&self, item: &Item) -> Result<Option<Quantity>> {
        if item.is_quantity(self.model) {
            return Ok(item.quantity(self.model)?.map(|q| (*q).clone()));
        }
        if !item.text(self.model).is_none_or(|t| is_normal_text(&t)) {
            return Ok(None);
        }
        Ok(Some(number(self.decimal(item)?)))
    }

    fn add(&self, left: &[Item], right: &[Item], subtract: bool, id: Id) -> Result<Items> {
        let (Some(l), Some(r)) = (left.first(), right.first()) else { return Ok(empty()) };
        let model = self.model;
        let operator = if subtract { "-" } else { "+" };
        self.check_left_count(left, operator, id)?;
        let left_quantity =
            if subtract { l.has_type(model, &["Quantity"]) } else { l.is_quantity(model) };
        if !l.is_primitive(model) && !left_quantity {
            return Err(self.wrong_left(l, operator, id));
        }
        self.check_right_count(right, operator, id)?;
        let is_quantity = r.has_type(model, &["Quantity"]);
        let movable = ["date", "dateTime", "instant", "time", "integer", "decimal", "Quantity"];
        if !r.is_primitive(model) && !(l.has_type(model, &movable) && is_quantity) {
            return Err(self.wrong_right(r, operator, id));
        }
        if self.is_quantity_arithmetic(l, r) {
            let (a, b) = (self.arithmetic_quantity(l)?, self.arithmetic_quantity(r)?);
            return Ok(maybe(a.zip(b).and_then(|(a, b)| add_quantities(&a, &b, subtract))));
        }
        if !subtract && l.is_text(model) && r.is_text(model) {
            return Ok(one(self.concatenate(left, right, id, true)?));
        }
        let both = |types: &[&str]| l.has_type(model, types) && r.has_type(model, types);
        if both(&["integer"]) {
            let (a, b) = (i64::from(self.integer(l)?), i64::from(self.integer(r)?));
            let sum = if subtract { a - b } else { a + b };
            return Ok(maybe(i32::try_from(sum).ok()));
        }
        if both(&["integer", "decimal"]) {
            let sum = |(a, b): (BigDecimal, BigDecimal)| if subtract { a.subtract(&b) } else { a.add(&b) };
            return Ok(maybe(self.decimals(l, r)?.map(sum)));
        }
        if is_quantity && l.has_type(model, &["date", "dateTime", "instant", "time"]) {
            return self.move_date(l, r, subtract, id);
        }
        Err(self.incompatible(l, r, operator, id))
    }

    /// Moves a date or time by a duration.
    fn move_date(&self, l: &Item, r: &Item, back: bool, id: Id) -> Result<Items> {
        let missing = || Error::new(super::functions::NO_ABSOLUTE_VALUE);
        let q = r.quantity(self.model)?.ok_or_else(missing)?;
        let value = q.value.as_ref().ok_or_else(missing)?;
        if !is_normal_size(value) {
            return Ok(empty());
        }
        if l.has_type(self.model, &["time"]) {
            let Some(steps) = self.steps(&q, value, back, true, id)? else { return Ok(empty()) };
            let start = self.time(l)?;
            let moved = steps.into_iter().fold(start, |time, (unit, n)| time.add(unit, n));
            return Ok(one(Data::Time(moved.0.into())));
        }
        let is_date = l.has_type(self.model, &["date"]);
        let kind = if is_date { Kind::Date } else { Kind::DateTime };
        let date = match has_date(l, self.model) {
            true => Some((*l.date_time(self.model, kind, self.engine.settings.zone)?).clone()),
            false => None,
        };
        let Some(steps) = self.steps(&q, value, back, false, id)? else { return Ok(empty()) };
        let mut date = date.ok_or_else(|| Error::new("Cannot add to a date/time with no value"))?;
        steps.into_iter().for_each(|(unit, amount)| date.add(unit, amount));
        // Dates are in the years 1 to 9999.
        Ok(maybe(Some(date).filter(|d| (1..=9999).contains(&d.year()))))
    }

    /// How far to move, or nothing if it is further than any date can go.
    fn steps(
        &self,
        q: &Quantity,
        value: &BigDecimal,
        back: bool,
        time_only: bool,
        id: Id,
    ) -> Result<Option<Vec<(Unit, i64)>>> {
        let limit = BigDecimal::from(MAX_DATE_ARITHMETIC);
        if value.abs().compare(&limit) == Ordering::Greater {
            return Ok(None);
        }
        let signed = if back { value.negate() } else { value.clone() };
        let amount = signed.to_i64().unwrap_or(0);
        let unit = q.code.as_deref().or(q.unit.as_deref());
        let unit = unit.ok_or_else(|| Error::new(r#"Cannot invoke "String.hashCode()" because "<local8>" is null"#))?;
        let at = self.e[id].operator_start;
        let (unit, factor) = match unit {
            "years" | "year" if !time_only => (Unit::Year, 1),
            "months" | "month" if !time_only => (Unit::Month, 1),
            "weeks" | "week" | "wk" if !time_only => (Unit::Day, 7),
            "days" | "day" | "d" if !time_only => (Unit::Day, 1),
            "hours" | "hour" | "h" => (Unit::Hour, 1),
            "minutes" | "minute" | "min" => (Unit::Minute, 1),
            "seconds" | "second" | "s" => (Unit::Second, 1),
            "milliseconds" | "millisecond" | "ms" => (Unit::Milli, 1),
            "a" | "mo" if !time_only => {
                let id = "FHIRPATH_ARITHMETIC_QTY";
                return Err(Error::at(id, msg!(id, unit), at));
            }
            _ => {
                let id = "FHIRPATH_ARITHMETIC_UNIT";
                return Err(Error::at(id, msg!(id, q.code.as_deref()), at));
            }
        };
        if i32::try_from(amount * factor).is_err() {
            return Ok(None);
        }
        let mut steps = vec![(unit, amount * factor)];
        if unit == Unit::Second {
            let millis = ((signed.to_f64() - amount as f64) * 1000.0) as i64;
            if millis != 0 {
                steps.push((Unit::Milli, millis));
            }
        }
        Ok(Some(steps))
    }

    fn multiply(&self, left: &[Item], right: &[Item], divide: bool, id: Id) -> Result<Items> {
        let (Some(l), Some(r)) = (left.first(), right.first()) else { return Ok(empty()) };
        let model = self.model;
        let operator = if divide { "/" } else { "*" };
        self.check_left_count(left, operator, id)?;
        if !l.is_primitive(model) && l.quantity(model)?.is_none() {
            return Err(self.wrong_left(l, operator, id));
        }
        self.check_right_count(right, operator, id)?;
        if !r.is_primitive(model) && r.quantity(model)?.is_none() {
            return Err(self.wrong_right(r, operator, id));
        }
        let both = |types: &[&str]| l.has_type(model, types) && r.has_type(model, types);
        if divide && both(&NUMBERS) {
            let missing = || Error::new(r#"Cannot invoke "String.toLowerCase()" because "value" is null"#);
            let (a, b) = (l.text(model).ok_or_else(missing)?, r.text(model).ok_or_else(missing)?);
            if !is_normal_text(&a) || !is_normal_text(&b) {
                return Ok(empty());
            }
            // JAVA-BUG(division-that-does-not-end): the library for units keeps only as many digits as the operands have.
            // Right would be at least eight decimal places.
            // JAVA-BUG(division-of-large-numbers): the library for units does not read `1E+30`, which is what large
            // numbers look like, and then there is no result. Right would be `BigDecimal`, as for the other operators.
            let quotient = Decimal::parse(&a).and_then(|a| Decimal::parse(&b).map(|b| (a, b))).ok();
            let quotient = quotient.filter(|(_, b)| !b.is_zero()).and_then(|(a, b)| a.divide(&b).ok());
            // Written as UCUM does it, without an exponent.
            let decimal = |q: Decimal| Some(Data::Decimal(BigDecimal::parse(&q.to_text())?, q.to_text().into()));
            return Ok(maybe(quotient.and_then(decimal)));
        }
        if both(&["integer"]) {
            let product = i64::from(self.integer(l)?) * i64::from(self.integer(r)?);
            return Ok(maybe(i32::try_from(product).ok()));
        }
        if both(&["integer", "decimal"]) {
            return Ok(maybe(self.decimals(l, r)?.map(|(a, b)| a.multiply(&b))));
        }
        let mut quantities = None;
        if self.is_quantity_arithmetic(l, r) {
            quantities = self.arithmetic_quantity(l)?.zip(self.arithmetic_quantity(r)?);
        }
        let Some((a, b)) = quantities else { return Err(self.incompatible(l, r, operator, id)) };
        self.multiply_quantities(&a, &b, divide, id)
    }

    fn multiply_quantities(&self, a: &Quantity, b: &Quantity, divide: bool, id: Id) -> Result<Items> {
        let normal = |q: &Quantity| q.value.as_ref().is_none_or(is_normal_size);
        if !normal(a) || !normal(b) {
            return Ok(empty());
        }
        if is_plastic(b) || !divide && is_plastic(a) {
            let (q, by) = if !divide && is_plastic(a) { (b, a) } else { (a, b) };
            return Ok(maybe(scale_quantity(q, by, divide)?));
        }
        // JAVA-BUG(quantities-without-a-unit): a quantity without a code of UCUM is handed to the library for units as
        // null, which fails. Right would be no result.
        let names = if divide { ["dividend", "divisor"] } else { ["o1", "o2"] };
        let missing = |name: &str| Error::new(format!("Cannot invoke \"org.fhir.ucum.Pair.getValue()\" because \"{name}\" is null"));
        let has_codes = a.code.is_some() && b.code.is_some();
        let (a, b) = (factor(a)?, factor(b)?);
        let (a, b) = (a.ok_or_else(|| missing(names[0]))?, b.ok_or_else(|| missing(names[1]))?);
        if divide {
            if !has_codes && a.value.divide(&b.value).is_ok() {
                return Err(Error::new(NO_CODE));
            }
            return Ok(maybe(ucum::divide(&a, &b).ok().and_then(|p| from_pair(&p))));
        }
        match ucum::multiply(&a, &b) {
            Ok(p) => Ok(maybe(from_pair(&p))),
            Err(message) => Err(Error::at("", message, self.e[id].operator_start)),
        }
    }

    fn divide_whole(&self, left: &[Item], right: &[Item], rest: bool, id: Id) -> Result<Items> {
        let (Some(l), Some(r)) = (left.first(), right.first()) else { return Ok(empty()) };
        let model = self.model;
        let operator = if rest { "mod" } else { "div" };
        self.check_left_count(left, operator, id)?;
        if !l.is_primitive(model) {
            return Err(self.wrong_left(l, operator, id));
        }
        self.check_right_count(right, operator, id)?;
        if !r.is_primitive(model) {
            return Err(self.wrong_right(r, operator, id));
        }
        let both = |types: &[&str]| l.has_type(model, types) && r.has_type(model, types);
        if both(&["integer"]) {
            let (a, b) = (self.integer(l)?, self.integer(r)?);
            let found = if !rest {
                a.checked_div(b)
            } else if b == -1 {
                Some(0)
            } else {
                a.checked_rem(b)
            };
            return Ok(maybe(found));
        }
        if !both(&["integer", "decimal"]) {
            return Err(self.incompatible(l, r, operator, id));
        }
        let Ok(Some((a, b))) = self.decimals(l, r) else { return Ok(empty()) };
        if b.is_zero() {
            return Ok(empty());
        }
        if rest {
            return Ok(one(a.remainder(&b)));
        }
        let quotient = a.divide_to_integer(&b).to_i64().and_then(|n| i32::try_from(n).ok());
        Ok(maybe(quotient))
    }

    fn concatenate(&self, left: &[Item], right: &[Item], id: Id, plus: bool) -> Result<String> {
        self.check_left_count(left, "&", id)?;
        if let Some(l) = left.first().filter(|l| !l.is_text(self.model)) {
            return Err(self.wrong_left(l, "&", id));
        }
        self.check_right_count(right, "&", id)?;
        if let Some(r) = right.first().filter(|r| !r.is_text(self.model)) {
            return Err(self.wrong_right(r, "&", id));
        }
        let text = |items: &[Item], name: &str| match items.first() {
            None => Ok(String::new()),
            Some(item) => {
                let text = item.text(self.model).map(|t| t.into_owned());
                let source = if plus { r#"the return value of "org.hl7.fhir.model.Base.primitiveValue()""#.into() } else { format!("\"{name}\"") };
                let why = || format!(r#"Cannot invoke "String.length()" because {source} is null"#);
                text.ok_or_else(|| Error::new(why()))
            }
        };
        let (l, r) = (text(left, "l")?, text(right, "r")?);
        self.check_length(id, utf16_len(&l) + utf16_len(&r))?;
        Ok(units::joined(l + &r))
    }
}

pub fn bad_number(text: &str) -> Error {
    Error::new(format!("For input string: \"{text}\""))
}

/// The error of Java's `Double.valueOf`.
pub fn bad_double(text: &str) -> Error {
    let text = text.java_trim();
    if text.is_empty() {
        return Error::new("empty String");
    }
    let number = text.trim_start_matches(['-', '+']);
    let end = number.find(|c: char| !c.is_ascii_digit() && c != '.').unwrap_or(number.len());
    match number[..end].matches('.').count() {
        0 | 1 => bad_number(text),
        _ => Error::new("multiple points"),
    }
}

/// The error of Java's `BigDecimal`, which has none of its own for an empty text and a missing exponent, and other
/// words for texts of more than 18 characters.
pub fn bad_decimal(text: &str) -> Error {
    let number = text.strip_prefix(['-', '+']).unwrap_or(text);
    let (mut digits, mut points) = (0, 0);
    for c in number.chars() {
        match c {
            '.' if points == 0 => points = 1,
            '.' => return Error::new("Character array contains more than one decimal point."),
            'e' | 'E' => {
                let exponent = number.split_once(['e', 'E']).map_or("", |(_, e)| e);
                let exponent = exponent.strip_prefix(['-', '+']).unwrap_or(exponent);
                let is_number = exponent.bytes().all(|b| b.is_ascii_digit());
                return Error::new(match exponent.is_empty() {
                    true => "null",
                    false if is_number => "Too many nonzero exponent digits.",
                    false => "Not a digit.",
                });
            }
            c if digit(c).is_some() => digits += 1,
            _ if utf16_len(number) > 18 => return Error::new("Character array is missing \"e\" notation exponential mark."),
            c => {
                let what = r#"is neither a decimal digit number, decimal point, nor "e" notation exponential mark."#;
                return Error::new(format!("Character {c} {what}"));
            }
        }
    }
    Error::new(if digits == 0 && !number.is_empty() { "No digits found." } else { "null" })
}

fn equal_quantities(a: &Quantity, b: &Quantity) -> Option<bool> {
    let (x, y) = match (&a.value, &b.value) {
        (None, None) => return Some(true),
        (Some(x), Some(y)) => (x, y),
        _ => return None,
    };
    if let (Some(a), Some(b)) = (canonical(a), canonical(b)) {
        let same = same_decimal(Some(&a.value.to_text()), Some(&b.value.to_text()));
        return Some(a.code == b.code && same);
    }
    if !same_unit(a, b) {
        return None;
    }
    Some(same_decimal(Some(&x.to_string()), Some(&y.to_string())))
}

fn equivalent_quantities(a: &Quantity, b: &Quantity) -> bool {
    let (x, y) = match (&a.value, &b.value) {
        (None, None) => return true,
        (Some(x), Some(y)) => (x, y),
        _ => return false,
    };
    let (a, b) = (calendar_as_ucum(a), calendar_as_ucum(b));
    if let (Some(a), Some(b)) = (canonical(&a), canonical(&b)) {
        let (x, y) = (a.value.to_text(), b.value.to_text());
        return a.code == b.code && equivalent_numbers(Some(&x), Some(&y));
    }
    same_unit(&a, &b) && equivalent_numbers(Some(&x.to_string()), Some(&y.to_string()))
}

/// The order of two quantities, if their units can be compared.
fn compare_quantities(a: &Quantity, b: &Quantity) -> Option<Ordering> {
    let (x, y) = (a.value.as_ref()?, b.value.as_ref()?);
    if same_unit(a, b) {
        return Some(x.compare(y));
    }
    let (a, b) = (canonical(a)?, canonical(b)?);
    (a.code == b.code).then(|| a.value.compare(&b.value))
}
