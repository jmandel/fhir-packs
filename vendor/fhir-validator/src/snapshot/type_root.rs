//! `TypeProfileRootMerger`: when an element is given a data type profile, what the profile says
//! about its root also applies to the element.

use crate::timezone::TimeZone;
use crate::fhirpath::temporal::{DateTime, Kind};
use super::element::*;
use super::Message;
use crate::context::Context;
use crate::definitions::{parse_max, StructureDefinition};
use crate::json::Node;
use crate::message::Severity;
use crate::msg;
use crate::tree::{self, Choice};
use std::cmp::Ordering;

pub struct Merged {
    pub messages: Vec<Message>,
    /// False if something was left out without that being an error.
    pub complete: bool,
}

struct Merger<'a> {
    context: &'a Context,
    url: &'a str,
    path: &'a str,
    messages: Vec<Message>,
    complete: bool,
}

/// Adds what the root of `profile` states beyond the root of its type, `core`, to an element.
pub fn merge(
    context: &Context,
    element: &mut Node,
    profile: &StructureDefinition,
    core: Option<&StructureDefinition>,
    path: &str,
) -> Merged {
    let mut merger =
        Merger { context, url: &profile.url, path, messages: Vec::new(), complete: true };
    if let Some(root) = profile.snapshot.first() {
        let empty = tree::object();
        let core = core.and_then(|c| c.snapshot.first()).map_or(&empty, |c| &c.source);
        merger.merge(element, &root.source, core);
    }
    Merged { messages: merger.messages, complete: merger.complete }
}

impl Merger<'_> {
    fn error(&mut self, text: String) {
        self.push(Severity::Error, text)
    }

    fn push(&mut self, severity: Severity, text: String) {
        let location = self.path.to_string();
        let code = "business-rule";
        self.messages.push(Message { severity, code, location, text, ignorable: false, in_its_name: false });
    }

    fn merge(&mut self, element: &mut Node, root: &Node, core: &Node) {
        let (url, path) = (self.url, self.path);
        if tree::has(root, "slicing") {
            self.error(msg!("SNAPSHOT_TYPE_ROOT_SLICING", url, path));
        }
        for code in root.list("code") {
            let same = |c: &Node| {
                c.str_at("system") == code.str_at("system") && c.str_at("code") == code.str_at("code")
            };
            if !element.list("code").iter().any(same) {
                tree::list_mut(element, "code").push(code.clone());
            }
        }
        if root.get("min").is_some() && (element.get("min").is_none() || min(root) > min(element)) {
            tree::copy_element(root, element, "min");
        }
        // What is not a number does not matter here.
        let max = |n: &Node| parse_max(text(n, "max").as_deref()).unwrap_or(i32::MAX);
        if root.get("max").is_some() && (element.get("max").is_none() || max(root) < max(element)) {
            tree::copy_element(root, element, "max");
        }
        if tree::choice(root, "defaultValue").is_some() {
            let own = tree::choice(element, "defaultValue");
            if own.is_none() {
                tree::copy_choice(root, element, "defaultValue");
            } else if !own.zip(tree::choice(root, "defaultValue")).is_some_and(|(o, r)| same_choice(&o, &r, self.context.time_zone)) {
                self.error(msg!("SNAPSHOT_TYPE_ROOT_DEFAULT_CONFLICT", url, path));
            }
        }
        self.merge_fixed_or_pattern(element, root);
        self.merge_bound(element, root, "minValue", Ordering::Greater);
        self.merge_bound(element, root, "maxValue", Ordering::Less);
        let length = |n: &Node| n.get("maxLength").and_then(|l| l.primitive_text()?.parse::<i32>().ok());
        if let Some(l) = length(root) {
            if length(element).is_none_or(|e| l < e) {
                tree::copy_element(root, element, "maxLength");
            }
        }
        self.merge_constraints(element, root, core);
        for name in ["mustHaveValue", "mustSupport"] {
            if root.get(name).and_then(Node::as_bool) == Some(true) {
                tree::set(element, name, tree::boolean(true));
            }
        }
        let alternatives = tree::primitives(root, "valueAlternatives");
        if !alternatives.is_empty() {
            let mut own = tree::primitives(element, "valueAlternatives");
            if own.is_empty() {
                own = alternatives;
            } else {
                own.retain(|o| alternatives.iter().any(|a| a.text() == o.text()));
            }
            tree::set_primitives(element, "valueAlternatives", own);
        }
        for m in root.list("mapping") {
            let Some(map) = added_mapping(m, core) else { continue };
            let same = |k: &Node| {
                k.str_at("identity") == m.str_at("identity") && k.str_at("map") == Some(&map)
            };
            if !element.list("mapping").iter().any(same) {
                let mut m = m.clone();
                tree::set_text(&mut m, "map", &map);
                tree::list_mut(element, "mapping").push(m);
            }
        }
        self.merge_binding(element, root, core);
    }

    fn merge_fixed_or_pattern(&mut self, element: &mut Node, root: &Node) {
        let kind = |n: &Node| ["fixed", "pattern"].into_iter().find(|k| tree::choice(n, k).is_some());
        let Some(root_kind) = kind(root) else { return };
        let Some(own_kind) = kind(element) else {
            return tree::copy_choice(root, element, root_kind);
        };
        let value = tree::choice(root, root_kind).expect("found above");
        let own = tree::choice(element, own_kind).expect("found above");
        if !same_choice(&own, &value, self.context.time_zone) {
            let id = "SNAPSHOT_TYPE_ROOT_FIXED_CONFLICT";
            self.error(msg!(id, self.url, self.path, root_kind, own_kind));
        } else if root_kind == "fixed" && own_kind != "fixed" {
            tree::remove_choice(element, "pattern");
            tree::copy_choice(root, element, "fixed");
        }
    }

    /// Takes the tighter of two limits.
    fn merge_bound(&mut self, element: &mut Node, root: &Node, name: &str, tighter: Ordering) {
        let Some(limit) = tree::choice(root, name) else { return };
        let Some(own) = tree::choice(element, name) else {
            return tree::copy_choice(root, element, name);
        };
        match compare_values(&limit, &own, self.context.time_zone) {
            Some(order) if order == tighter => tree::copy_choice(root, element, name),
            Some(_) => {}
            None => {
                let id = "SNAPSHOT_TYPE_ROOT_VALUE_UNCOMPARABLE";
                let (a, b) = (describe(&limit), describe(&own));
                self.push(Severity::Warning, msg!(id, self.url, self.path, name, a, b));
            }
        }
    }

    fn merge_constraints(&mut self, element: &mut Node, root: &Node, core: &Node) {
        let find = |n: &Node, key: Option<&str>| {
            n.list("constraint").iter().find(|c| c.str_at("key") == key).cloned()
        };
        for c in root.list("constraint") {
            let key = c.str_at("key");
            if find(core, key).is_some() {
                continue;
            }
            let Some(existing) = find(element, key) else {
                let mut c = c.clone();
                if c.get("source").is_none() {
                    tree::set_text(&mut c, "source", self.url);
                }
                tree::list_mut(element, "constraint").push(c);
                continue;
            };
            let (new, old) = (c.str_at("expression"), existing.str_at("expression"));
            if let (Some(new), Some(old)) = (new, old) {
                if new.trim() != old.trim() {
                    let id = "SNAPSHOT_TYPE_ROOT_CONSTRAINT_CONFLICT";
                    self.error(msg!(id, self.url, self.path, key, new, old));
                }
            }
        }
    }

    fn merge_binding(&mut self, element: &mut Node, root: &Node, core: &Node) {
        let Some(binding) = root.get("binding") else { return };
        if tree::same_element(root, core, "binding", false) {
            return;
        }
        let own = element.get("binding").cloned();
        let same = own.as_ref().is_some_and(|o| self.same_binding(o, binding));
        if own.as_ref().and_then(|o| o.str_at("strength")) == Some("required") && !same {
            // Both apply, but snapshot generation cannot combine them.
            self.complete = false;
            return;
        }
        let mut new = own.clone().unwrap_or_else(tree::object);
        tree::remove(&mut new, "extension");
        tree::remove_element(&mut new, "description");
        for name in ["extension", "strength", "description", "valueSet"] {
            if tree::has(binding, name) {
                tree::copy_element(binding, &mut new, name);
            }
        }
        for additional in binding.list("additional") {
            let list = tree::list_mut(&mut new, "additional");
            let key = additional.str_at("key");
            let matching = list.iter().position(|a| match key {
                Some(_) => a.str_at("key") == key,
                None => tree::same(a, additional),
            });
            match matching {
                Some(i) => list[i] = additional.clone(),
                None => list.push(additional.clone()),
            }
        }
        if same {
            // One may state a version that the other leaves out.
            match own.as_ref().and_then(|o| o.str_at("valueSet")) {
                Some(url) => tree::set_text(&mut new, "valueSet", url),
                None => tree::remove_element(&mut new, "valueSet"),
            }
        }
        tree::set(element, "binding", new);
    }

    fn same_binding(&self, a: &Node, b: &Node) -> bool {
        if a.str_at("strength") != b.str_at("strength") {
            return false;
        }
        let (Some(a), Some(b)) = (a.str_at("valueSet"), b.str_at("valueSet")) else {
            return a.get("valueSet").is_none() && b.get("valueSet").is_none();
        };
        if a == b {
            return true;
        }
        let version = match (a.split_once('|'), b.split_once('|')) {
            (Some((_, v)), None) | (None, Some((_, v))) => v,
            _ => return false,
        };
        let url = without_version(a);
        url == without_version(b)
            && self.context.fetch_resource("ValueSet", url, None).is_some_and(|vs| {
                vs.node.str_at("version") == Some(version)
            })
    }
}

/// What a mapping adds to the one the type has, given that maps are joined by commas.
fn added_mapping(mapping: &Node, core: &Node) -> Option<String> {
    let map = mapping.str_at("map")?;
    for known in core.list("mapping") {
        if known.str_at("identity") != mapping.str_at("identity") {
            continue;
        }
        let Some(old) = known.str_at("map") else { continue };
        if old == map {
            return None;
        }
        if let Some(added) = map.strip_prefix(old).and_then(|r| r.strip_prefix(',')) {
            return Some(added.to_string());
        }
    }
    Some(map.to_string())
}

fn describe(value: &Choice) -> String {
    match value.value {
        Some(q) if value.type_name == "Quantity" => {
            let number = q.get("value").and_then(Node::primitive_text).unwrap_or("null");
            let unit = q.str_at("code").or(q.str_at("unit")).unwrap_or_default();
            format!("{number} {unit}")
        }
        Some(v) => v.primitive_text().unwrap_or(value.type_name).to_string(),
        None => String::new(),
    }
}

/// Whether two values are the same for Java's model. It compares what a text stands for, and not the text: of a date the moment
/// at which it begins, in the time zone of the machine if it has none.
pub fn same_choice(a: &Choice, b: &Choice, zone: TimeZone) -> bool {
    a.same_but(b, &|name, x, y| {
        let name = name.strip_prefix("value").filter(|n| !n.is_empty()).unwrap_or(name);
        match name {
            "date" | "dateTime" | "instant" | "Date" | "DateTime" | "Instant" | "start" | "end" | "creation" | "time" | "when" | "event" => {
                let read = |t: &str| DateTime::parse(Kind::DateTime, t, zone).ok();
                read(x).zip(read(y)).is_some_and(|(x, y)| !x.starts_before(&y) && !y.starts_before(&x))
            }
            "integer" | "integer64" | "positiveInt" | "unsignedInt" | "Integer" | "Integer64" | "PositiveInt" | "UnsignedInt" => {
                x.parse::<i64>().is_ok_and(|x| y.parse() == Ok(x))
            }
            "base64Binary" | "Base64Binary" | "data" | "hash" => {
                let content = |t: &str| t.split_whitespace().collect::<String>();
                content(x) == content(y)
            }
            _ => false,
        }
    })
}

/// Orders two values of numeric, date or Quantity types, if they can be compared.
pub fn compare_values(a: &Choice, b: &Choice, zone: TimeZone) -> Option<Ordering> {
    let is_number = |c: &Choice| {
        matches!(c.type_name, "integer" | "integer64" | "decimal" | "positiveInt" | "unsignedInt")
    };
    if is_number(a) && is_number(b) {
        return compare_decimals(a.text()?, b.text()?);
    }
    if a.type_name != b.type_name {
        return None;
    }
    match a.type_name {
        "Quantity" => {
            let (a, b) = (a.value?, b.value?);
            let same = |n: &str| a.str_at(n) == b.str_at(n);
            let coded = tree::has(a, "code") || tree::has(b, "code");
            let same_unit = if coded { same("system") && same("code") } else { same("unit") };
            let number = |n: &Node| n.get("value")?.primitive_text().map(str::to_string);
            same_unit.then(|| compare_decimals(&number(a)?, &number(b)?))?
        }
        "date" | "dateTime" | "instant" => {
            let read = |c: &Choice| DateTime::parse(Kind::DateTime, c.text()?, zone).ok();
            let (a, b) = (read(a)?, read(b)?);
            Some(b.starts_before(&a).cmp(&a.starts_before(&b)))
        }
        "time" => Some(a.text()?.cmp(b.text()?)),
        _ => None,
    }
}

/// Compares decimal numbers of any length exactly.
fn compare_decimals(a: &str, b: &str) -> Option<Ordering> {
    /// Sign, digits before and after the point; exponents are applied.
    fn parts(text: &str) -> Option<(bool, String, String)> {
        let (negative, text) = match text.strip_prefix('-') {
            Some(t) => (true, t),
            None => (false, text.strip_prefix('+').unwrap_or(text)),
        };
        let (number, exponent) = match text.split_once(['e', 'E']) {
            Some((n, e)) => (n, e.parse::<i32>().ok().filter(|e| e.abs() < 1000)?),
            None => (text, 0),
        };
        let (whole, fraction) = number.split_once('.').unwrap_or((number, ""));
        if whole.len() + fraction.len() == 0 || !(whole.chars().chain(fraction.chars())).all(|c| c.is_ascii_digit()) {
            return None;
        }
        let mut digits = format!("{whole}{fraction}");
        let mut point = whole.len() as i32 + exponent;
        while point < 0 {
            digits.insert(0, '0');
            point += 1;
        }
        while digits.len() < point as usize {
            digits.push('0');
        }
        let (whole, fraction) = digits.split_at(point as usize);
        Some((negative, whole.trim_start_matches('0').into(), fraction.trim_end_matches('0').into()))
    }
    let ((an, aw, af), (bn, bw, bf)) = (parts(a)?, parts(b)?);
    let zero = |w: &str, f: &str| w.is_empty() && f.is_empty();
    let (an, bn) = (an && !zero(&aw, &af), bn && !zero(&bw, &bf));
    if an != bn {
        return Some(if an { Ordering::Less } else { Ordering::Greater });
    }
    let size = aw.len().cmp(&bw.len()).then_with(|| aw.cmp(&bw)).then_with(|| af.cmp(&bf));
    Some(if an { size.reverse() } else { size })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compares_values() {
        use Ordering::*;
        let decimals = |a, b| compare_decimals(a, b).unwrap();
        assert_eq!(decimals("1.50", "1.5"), Equal);
        assert_eq!(decimals("-2", "1"), Less);
        assert_eq!(decimals("10", "9.99"), Greater);
        assert_eq!(decimals("1e2", "99"), Greater);
        assert_eq!(decimals("-0", "0"), Equal);
    }

    /// As Java 7.0.10 does with a profile that states the value of its base in another way.
    #[test]
    fn compares_what_texts_stand_for() {
        let same = |a: &str, b: &str| {
            let [a, b] = [a, b].map(|t| crate::json::parse(&format!("{{{t}}}")).unwrap());
            same_choice(&tree::choice(&a, "fixed").unwrap(), &tree::choice(&b, "fixed").unwrap(), TimeZone::default())
        };
        assert!(same(r#""fixedDate":"2010""#, r#""fixedDate":"2010-01-01""#));
        assert!(same(r#""fixedPeriod":{"start":"2010-01-01T01:00:00+01:00"}"#, r#""fixedPeriod":{"start":"2010-01-01T00:00:00Z"}"#));
        assert!(!same(r#""fixedDate":"2010""#, r#""fixedDate":"2010-01-02""#));
        assert!(same(r#""fixedInteger":"01""#, r#""fixedInteger":1"#) && !same(r#""fixedInteger":2"#, r#""fixedInteger":1"#));
        assert!(same(r#""fixedBase64Binary":"AA AA""#, r#""fixedBase64Binary":"AAAA""#));
        assert!(!same(r#""fixedDecimal":1.0"#, r#""fixedDecimal":1.00"#) && !same(r#""fixedString":"a ""#, r#""fixedString":"a""#));
    }
}
