//! Fixed values, patterns, examples and limits, compared as Java compares them: by the elements of the classes of its model.

use crate::fhirpath::text::ParseNumber;
use crate::fhirpath::temporal::{DateTime, Kind};
use crate::json::Node;
use crate::model::{self, Element};
use crate::timezone::TimeZone;
use crate::tree::{self, Choice};

/// A value of an element: of a primitive one the value and what is beside it.
#[derive(Clone, Copy)]
struct Value<'a> {
    /// The type of a choice, the class of what has content, or of a primitive one what decides how its text is read.
    class: &'a str,
    is_primitive: bool,
    value: Option<&'a Node>,
    extra: Option<&'a Node>,
}

impl<'a> Value<'a> {
    fn of(c: &Choice<'a>) -> Value<'a> {
        Value { class: c.type_name, is_primitive: c.is_primitive(), value: c.value, extra: c.extra }
    }

    fn text(&self) -> Option<&'a str> {
        self.value?.primitive_text()
    }

    fn is_empty(&self) -> bool {
        self.value.is_none_or(tree::is_empty) && self.extra.is_none_or(tree::is_empty)
    }

    /// The object with the elements that it has: a primitive has only an id and extensions.
    fn content(&self) -> Option<(&'a Node, &'static [Element])> {
        let (node, class) = if self.is_primitive { (self.extra, "Element") } else { (self.value, self.class) };
        Some((node?, model::elements(class)?))
    }

    /// The values of one of its elements.
    fn all(&self, element: &Element) -> Vec<Value<'a>> {
        let Some((node, _)) = self.content() else { return Vec::new() };
        if element.is_choice() {
            return tree::choice(node, element.name).map(|c| Value::of(&c)).into_iter().collect();
        }
        let name = element.name;
        let (value, extra) = (node.get(name), tree::extra(node, name));
        let class = element.class().or(element.read_as()).unwrap_or_default();
        let one = |value, extra| Value { class, is_primitive: element.class().is_none(), value, extra };
        match (value.and_then(Node::as_array), extra.and_then(Node::as_array)) {
            (None, None) => Some(one(value, extra)).filter(|v| !v.is_empty()).into_iter().collect(),
            (values, extras) => {
                let (values, extras) = (values.unwrap_or_default(), extras.unwrap_or_default());
                (0..values.len().max(extras.len())).map(|i| one(values.get(i), extras.get(i))).collect()
            }
        }
    }
}

/// Whether two values are the same for Java's model. It compares what a text stands for, and not the text: of a date the moment
/// at which it begins, in the time zone of the machine if it has none.
pub fn same_choice(a: &Choice, b: &Choice, zone: TimeZone) -> bool {
    a.type_name == b.type_name && same(&Value::of(a), &Value::of(b), zone)
}

fn same(a: &Value, b: &Value, zone: TimeZone) -> bool {
    if a.is_primitive != b.is_primitive || a.class != b.class {
        return false;
    }
    if a.is_primitive && !same_text(a.class, a.text(), b.text(), zone) {
        return false;
    }
    let (x, y) = match (a.content(), b.content()) {
        (None, None) if a.is_primitive => return true,
        (None, None) => return a.value.zip(b.value).is_some_and(|(a, b)| tree::same(a, b)),
        (x, y) => (x, y),
    };
    let elements = x.or(y).map(|(_, e)| e).unwrap_or_default();
    elements.iter().all(|e| {
        let (x, y) = (a.all(e), b.all(e));
        let is_nothing = |l: &[Value]| l.is_empty() || matches!(l, [only] if only.is_empty());
        match (is_nothing(&x), is_nothing(&y)) {
            (true, true) => true,
            (false, false) => {
                x.len() == y.len() && x.iter().zip(&y).all(|(x, y)| x.is_empty() && y.is_empty() || same(x, y, zone))
            }
            _ => false,
        }
    })
}

fn same_text(class: &str, a: Option<&str>, b: Option<&str>, zone: TimeZone) -> bool {
    let (Some(a), Some(b)) = (a, b) else { return a == b };
    a == b || match class {
        "date" | "dateTime" | "instant" => {
            let read = |t: &str| DateTime::parse(Kind::DateTime, t, zone).ok();
            read(a).zip(read(b)).is_some_and(|(a, b)| !a.starts_before(&b) && !b.starts_before(&a))
        }
        "integer" | "integer64" | "positiveInt" | "unsignedInt" => a.parse_number::<i64>().is_ok_and(|a| b.parse_number() == Ok(a)),
        "decimal" => decimal(a).is_some_and(|a| decimal(b) == Some(a)),
        "base64Binary" => a.split_whitespace().flat_map(str::chars).eq(b.split_whitespace().flat_map(str::chars)),
        _ => false,
    }
}

/// What Java keeps of a decimal: the sign, the digits, and how many of them are behind the point. 1.0 and 1.00 are two values.
fn decimal(text: &str) -> Option<(bool, String, i64)> {
    let (number, exponent) = text.split_once(['e', 'E']).unwrap_or((text, "0"));
    let is_negative = number.starts_with('-');
    let (whole, part) = number.trim_start_matches(['-', '+']).split_once('.').unwrap_or((number.trim_start_matches(['-', '+']), ""));
    let digits = format!("{whole}{part}");
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let digits = digits.trim_start_matches('0').to_string();
    Some((is_negative && !digits.is_empty(), digits, part.len() as i64 - exponent.parse::<i64>().ok()?))
}

/// Whether everything in a pattern is in a value.
pub fn meets_pattern(value: &Choice, pattern: &Choice) -> bool {
    meets(&Value::of(value), &Value::of(pattern))
}

fn meets(value: &Value, pattern: &Value) -> bool {
    if pattern.is_primitive {
        // JAVA-BUG(pattern-met-by-another-type): the type is not looked at. Right would be that in a choice both have the same one.
        if pattern.text().is_some() && !(value.is_primitive && value.text() == pattern.text()) {
            return false;
        }
    } else if value.is_primitive || value.class != pattern.class {
        return false;
    }
    let Some((node, elements)) = pattern.content() else {
        return pattern.is_primitive || pattern.value.is_none_or(|p| value.value.is_some_and(|v| tree::same(v, p)));
    };
    if tree::is_empty(node) {
        return true;
    }
    elements.iter().all(|e| {
        let asked = pattern.all(e);
        if asked.is_empty() {
            return true;
        }
        let there = value.all(e);
        asked.iter().all(|p| there.iter().any(|v| meets(v, p)))
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::json::parse;

    fn check(way: impl Fn(&Choice, &Choice) -> bool, a: &str, b: &str) -> bool {
        let (a, b) = (parse(a).unwrap(), parse(b).unwrap());
        way(&tree::choice(&a, "x").unwrap(), &tree::choice(&b, "x").unwrap())
    }

    #[test]
    fn values_are_the_same_by_what_their_texts_stand_for() {
        let same = |a: &str, b: &str| check(|a, b| same_choice(a, b, TimeZone::default()), a, b);
        let sampled = |data: &str| format!(r#"{{"xSampledData":{{"origin":{{"value":0}},"dimensions":1,"data":"{data}"}}}}"#);
        assert!(same(&sampled("1 2 3"), &sampled("1 2 3")));
        assert!(!same(&sampled("1 2 3"), &sampled("12 3")), "a string, and no base64Binary");
        assert!(same(r#"{"xBase64Binary":"YWJj ZA=="}"#, r#"{"xBase64Binary":"YWJjZA=="}"#));
        assert!(same(r#"{"xMeta":{"lastUpdated":"2020-01-01T00:00:00Z"}}"#, r#"{"xMeta":{"lastUpdated":"2020-01-01T01:00:00.000+01:00"}}"#));
        assert!(same(r#"{"xTriggerDefinition":{"timingDate":"2020"}}"#, r#"{"xTriggerDefinition":{"timingDate":"2020-01-01"}}"#));
        assert!(!same(r#"{"xTriggerDefinition":{"timingDate":"2020-01-01"}}"#, r#"{"xTriggerDefinition":{"timingDateTime":"2020-01-01"}}"#));
        assert!(!same(r#"{"xDecimal":1.0}"#, r#"{"xDecimal":1.00}"#));
        assert!(same(r#"{"xQuantity":{"value":1e2}}"#, r#"{"xQuantity":{"value":1E+2}}"#));
        assert!(!same(r#"{"xHumanName":{"given":["a","b"]}}"#, r#"{"xHumanName":{"given":["b","a"]}}"#));
        assert!(!same(r#"{"xCode":"a","_xCode":{"id":"1"}}"#, r#"{"xCode":"a"}"#));
        assert!(same(r#"{"xMeta":{"tag":[{"code":"a"}]}}"#, r#"{"xMeta":{"tag":[{"code":"a"}],"profile":[]}}"#));
    }

    #[test]
    fn patterns_are_met_by_values_with_more() {
        let meets = |v: &str, p: &str| check(meets_pattern, v, p);
        let coding = r#"{"xCodeableConcept":{"coding":[{"system":"s","code":"a"},{"system":"t","code":"b"}]}}"#;
        assert!(meets(coding, r#"{"xCodeableConcept":{"coding":[{"code":"b"}]}}"#));
        assert!(!meets(coding, r#"{"xCodeableConcept":{"coding":[{"system":"s","code":"b"}]}}"#));
        assert!(meets(r#"{"xUri":"a"}"#, r#"{"xCanonical":"a"}"#));
        assert!(!meets(r#"{"xUri":"a"}"#, r#"{"xCanonical":"a","_xCanonical":{"id":"1"}}"#));
        // What is of any type is compared by its text, whatever its type.
        assert!(meets(r#"{"xTriggerDefinition":{"timingDate":"2020-01-01"}}"#, r#"{"xTriggerDefinition":{"timingDateTime":"2020-01-01"}}"#));
        assert!(!meets(r#"{"xTriggerDefinition":{"timingDate":"2020"}}"#, r#"{"xTriggerDefinition":{"timingDate":"2020-01-01"}}"#));
        let name = |given: &str, beside: &str| format!(r#"{{"xHumanName":{{"given":{given},"_given":{beside}}}}}"#);
        let own = r#"{"extension":[{"url":"http://x","valueCode":"a"}]}"#;
        assert!(meets(&name(r#"["b","a"]"#, &format!("[null,{own}]")), &name(r#"["a"]"#, &format!("[{own}]"))));
        assert!(!meets(&name(r#"["b","a"]"#, &format!("[{own}]")), &name(r#"["a"]"#, &format!("[{own}]"))), "beside another name");
    }
}
