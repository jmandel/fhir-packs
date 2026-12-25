//! Pure search query/body parsing, JS-compatible value/version matching, LIKE matching,
//! and CodeSystem/ValueSet/ConceptMap filter predicates.
use super::super::{
    BodyKind, Error,
    negotiate::{invalid_json, parse_xml_body},
    param_types, parse_query,
};
use fhirsmith_next::{Hit, release::Release};
use serde_json::Value;

/// tx/workers/search.js ALLOWED_PARAMS: the parameters a search reads (those that start
/// with '_' are control parameters, not matched).
pub(super) const ALLOWED: &[&str] = &[
    "url",
    "url:below",
    "url:contains",
    "version",
    "content-mode",
    "date",
    "description",
    "supplements",
    "identifier",
    "jurisdiction",
    "name",
    "publisher",
    "status",
    "system",
    "title",
    "text",
    "source-system",
    "target-system",
];

/// tx/workers/search.js SUMMARY_ELEMENTS: what `_summary=true` keeps.
pub(super) fn summary_elements(kind: &str) -> Vec<String> {
    let mut elements = vec![
        "meta",
        "url",
        "version",
        "name",
        "title",
        "status",
        "experimental",
        "date",
        "publisher",
        "description",
        "jurisdiction",
    ];
    if kind == "CodeSystem" {
        elements.push("content");
    }
    elements.into_iter().map(str::to_owned).collect()
}

/// The columns a value set or concept map database holds (INDEXED_COLUMNS): a search that
/// asks only for these builds each entry from the columns alone, without `meta`.
pub(super) const INDEXED: &[&str] = &[
    "id",
    "url",
    "version",
    "date",
    "description",
    "name",
    "publisher",
    "status",
    "title",
];

pub(super) const SORT_FIELDS: &[&str] = &["id", "url", "version", "date", "name", "vurl"];
pub(super) const TAG_SYSTEM: &str = "http://terminology.hl7.org/CodeSystem/v3-ObservationValue";

/// One item inside a search parameter (preserving string vs non-string primitive vs non-primitive
/// JSON values, matching `tx/workers/search.js` PR `#492` `9b9a3f94`).
#[derive(Clone)]
pub(in crate::http) enum ParamItem {
    /// A string value (query param, form value, XML value, or JSON string; also empty for skipped JSON null in array).
    String(String),
    /// A non-string JSON primitive (number or boolean), rendered via JS `String(v)`.
    Primitive(String),
    /// A non-primitive JSON value (object or nested array), rendered via JS `String(v)`.
    NonPrimitive(String),
}

impl ParamItem {
    pub(super) fn text(&self) -> &str {
        match self {
            Self::String(s) | Self::Primitive(s) | Self::NonPrimitive(s) => s.as_str(),
        }
    }

    pub(super) fn as_str_exact(&self) -> Option<&str> {
        match self {
            Self::String(s) => Some(s.as_str()),
            Self::Primitive(_) | Self::NonPrimitive(_) => None,
        }
    }

    pub(super) fn is_primitive(&self) -> bool {
        matches!(self, Self::String(_) | Self::Primitive(_))
    }

    pub(super) fn is_empty_string(&self) -> bool {
        matches!(self, Self::String(s) if s.is_empty())
    }
}

/// A request parameter as Express hands it over: a repeated name or JSON array is a list.
#[derive(Clone)]
pub(in crate::http) enum Param {
    One(ParamItem),
    Many(Vec<ParamItem>),
}

impl Param {
    /// `firstVal` from `tx/workers/search.js` (`Array.isArray(v) ? v[0] : v`).
    pub(super) fn first(&self) -> Option<&ParamItem> {
        match self {
            Self::One(item) => Some(item),
            Self::Many(items) => items.first(),
        }
    }

    /// Non-empty first string (for string switches like `_summary`, `_sort`, `_total`).
    pub(super) fn first_str(&self) -> Option<&str> {
        self.first()
            .and_then(ParamItem::as_str_exact)
            .filter(|s| !s.is_empty())
    }

    /// First item's JS `String(v)` if present and not an empty string (for `_offset`, `_count`).
    pub(super) fn first_text(&self) -> Option<&str> {
        self.first()
            .filter(|item| !item.is_empty_string())
            .map(ParamItem::text)
    }

    /// Comma-joined JS `String(value)` (used for `_elements`).
    pub(super) fn joined_text(&self) -> Option<String> {
        match self {
            Self::One(item) if !item.is_empty_string() => Some(item.text().to_owned()),
            Self::One(_) => None,
            Self::Many(items) => {
                let joined = items
                    .iter()
                    .map(ParamItem::text)
                    .collect::<Vec<_>>()
                    .join(",");
                (!joined.is_empty()).then_some(joined)
            }
        }
    }

    /// Iterate non-empty items (matching `searchParamsFor` and pagination link serialization).
    pub(super) fn iter_non_empty(&self) -> impl Iterator<Item = &ParamItem> {
        let slice = match self {
            Self::One(item) => std::slice::from_ref(item),
            Self::Many(items) => items.as_slice(),
        };
        slice.iter().filter(|item| !item.is_empty_string())
    }
}

fn json_param_item(value: &Value) -> ParamItem {
    match value {
        Value::Null => ParamItem::String(String::new()),
        Value::String(text) => ParamItem::String(text.clone()),
        Value::Number(_) | Value::Bool(_) => ParamItem::Primitive(js_string(value)),
        Value::Object(_) | Value::Array(_) => ParamItem::NonPrimitive(js_string(value)),
    }
}

/// The parameters of a search posted to `_search` (tx/workers/search.js extractParams,
/// FHIRsmith 865f1b35, d7681bf9): the query's, with the body's merged in. A form or a JSON
/// object without a resourceType replaces the query's values of the names it has; a
/// Parameters resource (JSON or XML) adds each parameter's primitive value to the query's
/// (one that has a resource, parts or another value is refused: 400
/// TX_SEARCH_PARAM_NOT_PRIMITIVE); any other resource is refused (400
/// Wrong_type_for_resource_expected), as is a JSON body that is not an object (400
/// TX_SEARCH_PARAMS_NOT_OBJECT).
pub(in crate::http) fn posted_search_parameters(
    kind: Option<BodyKind>,
    body: &[u8],
    release: Release,
    query: &[(String, String)],
) -> Result<Vec<(String, Param)>, Error> {
    let mut base = grouped(query);
    let resource = match kind {
        Some(BodyKind::Form) => {
            spread(
                &mut base,
                grouped(&parse_query(&String::from_utf8_lossy(body))),
            );
            return Ok(base);
        }
        Some(BodyKind::Xml) => match parse_xml_body(body, release)? {
            Some(value) => value,
            None => return Ok(base),
        },
        Some(BodyKind::Json) if !body.iter().all(u8::is_ascii_whitespace) => {
            if let Some(at) = fhirsmith_next::json_deep::too_deep(body) {
                return Err(invalid_json(fhirsmith_next::json_deep::too_deep_message(
                    body, at,
                )));
            }
            let value = fhirsmith_next::json_deep::from_slice::<Value>(body)
                .map_err(|error| invalid_json(format!("Invalid JSON: {error}")))?;
            match value {
                Value::Null => return Ok(base),
                Value::Object(ref members) if members.get("resourceType").is_none() => {
                    let body = members
                        .iter()
                        .filter_map(|(name, value)| {
                            let param = match value {
                                Value::Null => return None,
                                Value::Array(items) => {
                                    Param::Many(items.iter().map(json_param_item).collect())
                                }
                                other => Param::One(json_param_item(other)),
                            };
                            Some((name.clone(), param))
                        })
                        .collect();
                    spread(&mut base, body);
                    return Ok(base);
                }
                Value::Object(_) => value,
                _ => {
                    return Err(
                        Error::new(400, "invalid", "Search parameters must be an object")
                            .with_message_id("TX_SEARCH_PARAMS_NOT_OBJECT")
                            .into_issue(),
                    );
                }
            }
        }
        _ => return Ok(base),
    };
    // (a resourceType that is not a string is no resource: JS tests it for truth)
    match resource["resourceType"].as_str() {
        Some("Parameters") => {}
        Some(other) if !other.is_empty() => {
            return Err(Error::new(
                400,
                "invalid",
                format!("Wrong type for resource. Expected Parameters but found {other}"),
            )
            .with_message_id("Wrong_type_for_resource_expected")
            .into_issue());
        }
        _ => return Ok(base),
    }
    // (tx/tx.js checks a Parameters body before any route reads it)
    fhirsmith_next::modifiers::check_parameters(&resource)?;
    param_types::parameter_type_issue(&resource)?;
    for entry in resource["parameter"].as_array().into_iter().flatten() {
        let Some(name) = entry["name"].as_str().filter(|n| !n.is_empty()) else {
            continue;
        };
        let value = PRIMITIVE_VALUES
            .iter()
            .find_map(|key| entry.get(*key).filter(|v| !v.is_null()));
        let Some(value) = value else {
            let other_value = entry
                .as_object()
                .is_some_and(|m| m.keys().any(|k| k.starts_with("value")));
            if entry.get("resource").is_some() || entry.get("part").is_some() || other_value {
                return Err(Error::new(
                    400,
                    "invalid",
                    format!("Search parameter '{name}' must have a primitive value"),
                )
                .with_message_id("TX_SEARCH_PARAM_NOT_PRIMITIVE")
                .into_issue());
            }
            continue;
        };
        let item = ParamItem::String(js_string(value));
        match base.iter_mut().find(|(n, _)| n == name) {
            Some((_, Param::Many(values))) => values.push(item),
            Some((_, param)) => {
                let Param::One(first) = std::mem::replace(param, Param::Many(Vec::new())) else {
                    unreachable!()
                };
                *param = Param::Many(vec![first, item]);
            }
            None => base.push((name.to_owned(), Param::One(item))),
        }
    }
    Ok(base)
}

/// The primitive `value[x]` of a parameter (library/utils/utilities.js getValuePrimitive), in
/// the order it looks for them.
const PRIMITIVE_VALUES: &[&str] = &[
    "valueString",
    "valueCode",
    "valueUri",
    "valueUrl",
    "valueCanonical",
    "valueBoolean",
    "valueInteger",
    "valueDecimal",
    "valueDate",
    "valueDateTime",
    "valueTime",
    "valueInstant",
    "valueId",
    "valueOid",
    "valueUuid",
    "valueMarkdown",
    "valueBase64Binary",
    "valuePositiveInt",
    "valueUnsignedInt",
    "valueInteger64",
];

/// `{...base, ...body}`: the body's value of a name in place of the query's, new names after.
fn spread(base: &mut Vec<(String, Param)>, body: Vec<(String, Param)>) {
    for (name, param) in body {
        match base.iter_mut().find(|(n, _)| *n == name) {
            Some((_, existing)) => *existing = param,
            None => base.push((name, param)),
        }
    }
}

/// The parameters in the order of their first appearance, a repeated name as a list
/// (Node's querystring).
pub(in crate::http) fn grouped(query: &[(String, String)]) -> Vec<(String, Param)> {
    let mut out: Vec<(String, Param)> = Vec::new();
    // each name's first entry in `out`
    let mut at: std::collections::HashMap<&str, usize> = std::collections::HashMap::new();
    for (name, value) in query {
        let item = ParamItem::String(value.clone());
        match at.get(name.as_str()).map(|&i| &mut out[i]) {
            Some((_, param)) => match param {
                Param::One(first) => {
                    let first = std::mem::replace(first, ParamItem::String(String::new()));
                    *param = Param::Many(vec![first, item]);
                }
                Param::Many(values) => values.push(item),
            },
            None => {
                at.insert(name, out.len());
                out.push((name.clone(), Param::One(item)));
            }
        }
    }
    out
}

/// JavaScript's `String(value)` of a JSON value (iterative, single buffer to avoid
/// O(depth * N) quadratic copying and deep stack recursion on nested arrays).
pub(super) fn js_string(value: &Value) -> String {
    use std::fmt::Write as _;
    enum Work<'a> {
        Val(&'a Value, bool),
        Comma,
    }
    let mut out = String::new();
    let mut stack = vec![Work::Val(value, false)];
    while let Some(item) = stack.pop() {
        match item {
            Work::Comma => out.push(','),
            Work::Val(v, in_array) => match v {
                Value::Null => {
                    if !in_array {
                        out.push_str("null");
                    }
                }
                Value::String(text) => out.push_str(text),
                Value::Array(items) => {
                    for (i, child) in items.iter().enumerate().rev() {
                        stack.push(Work::Val(child, true));
                        if i > 0 {
                            stack.push(Work::Comma);
                        }
                    }
                }
                Value::Object(_) => out.push_str("[object Object]"),
                Value::Number(n) => match n.as_f64() {
                    Some(f) if f.fract() == 0.0 && f.abs() < 1e21 => {
                        let _ = write!(out, "{}", f as i64);
                    }
                    _ => {
                        let _ = write!(out, "{n}");
                    }
                },
                Value::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
            },
        }
    }
    out
}

/// JavaScript's `parseInt(text)`: leading space, a sign, a `0x` prefix, then the digits
/// there are; none is NaN.
pub(in crate::http) fn parse_int(text: &str) -> Option<f64> {
    let t = text.trim_start();
    let (negative, t) = match t.as_bytes().first() {
        Some(b'-') => (true, &t[1..]),
        Some(b'+') => (false, &t[1..]),
        _ => (false, t),
    };
    let (radix, t) = if t.len() > 1 && (t.starts_with("0x") || t.starts_with("0X")) {
        (16, &t[2..])
    } else {
        (10, t)
    };
    let digits: String = t.chars().take_while(|c| c.is_digit(radix)).collect();
    if digits.is_empty() {
        return None;
    }
    let value = digits.chars().fold(0f64, |n, c| {
        n * radix as f64 + c.to_digit(radix).unwrap() as f64
    });
    Some(if negative { -value } else { value })
}

/// library/utilities.js isInteger: a string that `parseInt` gives back unchanged.
pub(in crate::http) fn is_integer(text: &str) -> bool {
    parse_int(text).is_some_and(|n| js_number(n) == text)
}

/// JavaScript's text of a number that a search computes (`NaN` for 0/0).
pub(super) fn js_number(n: f64) -> String {
    if n.is_nan() {
        "NaN".into()
    } else if n.is_infinite() {
        if n > 0.0 { "Infinity" } else { "-Infinity" }.into()
    } else if n == 0.0 {
        "0".into()
    } else if n.fract() == 0.0 && n.abs() < 1e21 {
        format!("{}", n as i64)
    } else {
        n.to_string()
    }
}

/// `decodeURIComponent`: the error a malformed escape throws.
pub(in crate::http) fn decode_uri_component(text: &str) -> Result<String, Error> {
    let malformed = || Error::new(500, "exception", "URI malformed");
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            let hex = text
                .get(i + 1..i + 3)
                .and_then(|h| u8::from_str_radix(h, 16).ok())
                .ok_or_else(malformed)?;
            out.push(hex);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8(out).map_err(|_| malformed())
}

/// SQLite's `LIKE` (no escape): `%` any run, `_` any one character, ASCII letters without
/// regard to case.
pub(in crate::http) fn like(text: &str, pattern: &str) -> bool {
    // `%<literal>%`, the pattern every search but `url:below` builds: a substring, ASCII
    // case ignored, as below
    if let Some(literal) = pattern
        .strip_prefix('%')
        .and_then(|p| p.strip_suffix('%'))
        .filter(|literal| !literal.contains(['%', '_']))
        && let Some(found) = contains_ignoring_ascii_case(text, literal)
    {
        return found;
    }
    let t: Vec<char> = text.chars().map(|c| c.to_ascii_lowercase()).collect();
    let p: Vec<char> = pattern.chars().map(|c| c.to_ascii_lowercase()).collect();
    let (mut ti, mut pi) = (0, 0);
    let mut star: Option<(usize, usize)> = None;
    while ti < t.len() {
        if pi < p.len() && (p[pi] == '_' || (p[pi] != '%' && p[pi] == t[ti])) {
            ti += 1;
            pi += 1;
        } else if pi < p.len() && p[pi] == '%' {
            star = Some((pi, ti));
            pi += 1;
        } else if let Some((sp, st)) = star {
            pi = sp + 1;
            ti = st + 1;
            star = Some((sp, st + 1));
        } else {
            return false;
        }
    }
    p[pi..].iter().all(|&c| c == '%')
}

/// Whether `text` contains `literal`, ASCII letters compared without case (SQLite's
/// LIKE): one compiled search per thread for the literal last asked for, since a search
/// asks the same of every resource. `None` if the literal cannot be compiled.
fn contains_ignoring_ascii_case(text: &str, literal: &str) -> Option<bool> {
    thread_local! {
        static LAST: std::cell::RefCell<Option<(String, Option<regex::bytes::Regex>)>> =
            const { std::cell::RefCell::new(None) };
    }
    LAST.with(|last| {
        let mut last = last.borrow_mut();
        if last.as_ref().is_none_or(|(asked, _)| asked != literal) {
            let compiled = regex::bytes::RegexBuilder::new(&regex::escape(literal))
                .case_insensitive(true)
                .unicode(false)
                .build()
                .ok();
            *last = Some((literal.to_owned(), compiled));
        }
        let (_, compiled) = last.as_ref().expect("set above");
        compiled.as_ref().map(|re| re.is_match(text.as_bytes()))
    })
}

fn contains_like(column: Option<&str>, value: &str) -> bool {
    column.is_some_and(|text| like(text, &format!("%{value}%")))
}

/// A database column: the element's text, NULL when it is absent or empty (`|| null`).
pub(super) fn column<'a>(json: &'a Value, name: &str) -> Option<&'a str> {
    json[name].as_str().filter(|text| !text.is_empty())
}

/// library/version-utilities.js guessVersionFormat
fn guess_version_format(v: &str) -> Option<&'static str> {
    if v.is_empty() {
        return None;
    }
    let digit = |c: char| c.is_ascii_digit();
    let (mut dots, mut dashes, mut digits, mut letters) = (0, 0, 0, 0);
    for c in v.chars() {
        if digit(c) {
            digits += 1;
        } else if c.is_ascii_alphabetic() {
            letters += 1;
        } else if c == '.' {
            dots += 1;
        } else if c == '-' {
            dashes += 1;
        }
    }
    if digits == v.chars().count() {
        return Some("integer");
    }
    let part_ok = |part: &str, min: u32, max: u32| {
        !part.is_empty()
            && part.len() <= 4
            && part.chars().all(digit)
            && part.parse::<u32>().is_ok_and(|n| (min..=max).contains(&n))
    };
    let date = || {
        if v.len() >= 4 && dashes > 0 {
            if v.find('-') == Some(4) && part_ok(&v[..4], 1000, 9999) {
                if v.len() == 5 {
                    return true;
                }
                return match v[5..].find('-').map(|i| i + 5) {
                    None => v.get(6..).is_some_and(|m| part_ok(m, 1, 12)),
                    Some(7) => {
                        v.get(5..7).is_some_and(|m| part_ok(m, 1, 12))
                            && v.get(8..).is_some_and(|d| part_ok(d, 1, 31))
                    }
                    Some(_) => false,
                };
            }
            false
        } else if dashes == 0 && (4..=8).contains(&v.len()) {
            if !v.chars().all(digit) {
                return false;
            }
            match v.len() {
                4 => part_ok(v, 1000, 9999),
                6 => part_ok(&v[..4], 1000, 9999) && part_ok(&v[4..6], 1, 12),
                8 => {
                    part_ok(&v[..4], 1000, 9999)
                        && part_ok(&v[4..6], 1, 12)
                        && part_ok(&v[6..8], 1, 31)
                }
                _ => false,
            }
        } else {
            false
        }
    };
    if date() {
        return Some("date");
    }
    let semver = dots == 2
        && v.split('.').all(|part| {
            !part.is_empty() && (matches!(part, "*" | "x" | "X") || part.chars().all(digit))
        });
    if semver {
        return Some("semver");
    }
    if digits > 0 && ((dots > 0 && dots <= 4) || (letters > 0 && letters <= digits * 2)) {
        return Some("natural");
    }
    None
}

/// A semantic version's parts: major, minor, patch, release label, build label.
type Semver<'a> = (
    &'a str,
    &'a str,
    Option<&'a str>,
    Option<&'a str>,
    Option<&'a str>,
);

fn parse_semver(v: &str) -> Option<Semver<'_>> {
    let (rest, build) = match v.split_once('+') {
        Some((rest, build)) => (rest, Some(build)),
        None => (v, None),
    };
    let (core, label) = match rest.split_once('-') {
        Some((core, label)) => (core, Some(label)),
        None => (rest, None),
    };
    let parts: Vec<_> = core.split('.').collect();
    match parts.as_slice() {
        [major, minor] => Some((major, minor, None, label, build)),
        [major, minor, patch] => Some((major, minor, Some(patch), label, build)),
        _ => None,
    }
}

fn integer_or_x(part: &str) -> bool {
    matches!(part, "x" | "X" | "*") || is_integer(part)
}

/// VersionUtilities.versionSearchMatches
pub(in crate::http) fn version_search_matches(
    criteria: &str,
    candidate: Option<&str>,
    algorithm: Option<&str>,
) -> bool {
    let Some(candidate) = candidate.filter(|c| !c.is_empty()) else {
        return false;
    };
    if criteria == candidate {
        return true;
    }
    match algorithm.or_else(|| guess_version_format(candidate)) {
        Some("semver") => {
            let Some(c) = parse_semver(criteria) else {
                return false;
            };
            let Some(v) = parse_semver(candidate) else {
                return false;
            };
            if !(is_integer(c.0) && integer_or_x(c.1) && c.2.is_none_or(integer_or_x)) {
                return false;
            }
            if !(is_integer(v.0) && is_integer(v.1) && v.2.is_none_or(is_integer)) {
                return false;
            }
            let part = |c: Option<&str>, v: Option<&str>, x: bool| match c {
                None => v.is_none(),
                Some(c) if c == "*" || (x && matches!(c, "x" | "X")) => v.is_some(),
                Some(c) => Some(c) == v,
            };
            part(Some(c.0), Some(v.0), true)
                && part(Some(c.1), Some(v.1), true)
                && part(c.2, v.2, true)
                && part(c.3, v.3, false)
                && part(c.4, v.4, false)
        }
        Some("integer") => false,
        _ => candidate.starts_with(criteria),
    }
}

/// VersionUtilities.versionAlgorithmOf
fn version_algorithm(json: &Value) -> Option<&str> {
    json["versionAlgorithmCoding"]["code"]
        .as_str()
        .filter(|code| !code.is_empty())
        .or_else(|| {
            json["versionAlgorithmString"]
                .as_str()
                .filter(|s| !s.is_empty())
        })
}

/// tx/workers/search.js matchValue
fn match_value(value: &Value, wanted: &str) -> bool {
    !value.is_null() && js_string(value).to_lowercase().contains(wanted)
}

fn match_jurisdiction(jurisdictions: &Value, wanted: &str) -> bool {
    jurisdictions.as_array().into_iter().flatten().any(|cc| {
        cc["coding"].as_array().into_iter().flatten().any(|coding| {
            ["code", "display"].iter().any(|key| {
                coding[key]
                    .as_str()
                    .is_some_and(|text| !text.is_empty() && text.to_lowercase().contains(wanted))
            })
        }) || cc["text"]
            .as_str()
            .is_some_and(|text| !text.is_empty() && text.to_lowercase().contains(wanted))
    })
}

/// tx/workers/search.js searchCodeSystemResources / searchCodeSystemProviders: each
/// parameter (lower cased but for url, url:below and version) matches part of the element
/// it names, without regard to case.
/// A code system search's parameters as `code_system_matches` reads them: each with its
/// value as matched (made once for the search, not for each code system).
pub(super) fn code_system_criteria(params: &[(String, String)]) -> Vec<(&str, String)> {
    params
        .iter()
        .map(|(name, raw)| {
            let wanted = match name.as_str() {
                "url" | "url:below" | "version" => raw.clone(),
                _ => raw.to_lowercase(),
            };
            (name.as_str(), wanted)
        })
        .collect()
}

pub(super) fn code_system_matches(
    json: &Value,
    criteria: &[(&str, String)],
    placeholder: bool,
) -> bool {
    criteria.iter().all(|(name, wanted)| {
        let (name, wanted) = (*name, wanted.as_str());
        match name {
            "jurisdiction" => match_jurisdiction(&json["jurisdiction"], wanted),
            "text" => {
                // `json.title + json.description`: undefined + undefined is NaN
                let part = |key: &str| match &json[key] {
                    Value::Null => None,
                    value => Some(js_string(value)),
                };
                let text = match (part("title"), part("description")) {
                    (None, None) => "NaN".to_owned(),
                    (title, description) => {
                        title.unwrap_or_else(|| "undefined".into())
                            + &description.unwrap_or_else(|| "undefined".into())
                    }
                };
                text.to_lowercase().contains(wanted)
            }
            "version" => version_search_matches(
                wanted,
                json["version"].as_str(),
                if placeholder {
                    None
                } else {
                    version_algorithm(json)
                },
            ),
            "url" | "system" => json["url"].as_str() == Some(wanted),
            "url:below" => json["url"].as_str().unwrap_or("").starts_with(wanted),
            "url:contains" => json["url"]
                .as_str()
                .unwrap_or("")
                .to_lowercase()
                .contains(wanted),
            "content-mode" => match_value(&json["content"], wanted),
            other => match_value(&json[other], wanted),
        }
    })
}

/// Whether `database_matches` matches a parameter in the resource's JSON text (its last
/// arm).
pub(super) fn matches_content(name: &str) -> bool {
    !matches!(
        name,
        "url"
            | "url:below"
            | "url:contains"
            | "version"
            | "name"
            | "title"
            | "status"
            | "publisher"
            | "description"
            | "date"
            | "identifier"
            | "jurisdiction"
            | "system"
    )
}

/// tx/vs/vs-database.js and tx/cm/cm-database.js `_buildSearchQuery`: the conditions
/// of the SQL query a value set or concept map provider runs.
pub(super) fn database_matches(kind: &str, hit: &Hit<'_>, params: &[(String, String)]) -> bool {
    let concept_map = kind == "ConceptMap";
    let json = hit.resource;
    params.iter().all(|(name, value)| match name.as_str() {
        "url" => json["url"].as_str() == Some(value.as_str()),
        "url:below" => json["url"]
            .as_str()
            .is_some_and(|url| url.starts_with(value.as_str())),
        "url:contains" => json["url"].as_str().is_some_and(|url| {
            url.to_ascii_lowercase()
                .contains(&value.to_ascii_lowercase())
        }),
        "version" => {
            let prefix = value
                .find(['x', 'X', '*', '?'])
                .map_or(value.as_str(), |i| &value[..i]);
            column(json, "version").is_some_and(|version| {
                version.len() >= prefix.len()
                    && version.is_char_boundary(prefix.len())
                    && version[..prefix.len()].eq_ignore_ascii_case(prefix)
            }) && version_search_matches(value, json["version"].as_str(), version_algorithm(json))
        }
        "name" | "title" | "status" | "publisher" | "description" | "date" => {
            contains_like(column(json, name), value)
        }
        "identifier" => {
            let identifiers = match &json["identifier"] {
                Value::Array(items) => items.iter().collect(),
                Value::Null => Vec::new(),
                single => vec![single],
            };
            identifiers.iter().any(|id| {
                column(id, "system") == Some(value.as_str())
                    || contains_like(column(id, "value"), value)
            })
        }
        "jurisdiction" => json["jurisdiction"]
            .as_array()
            .into_iter()
            .flatten()
            .any(|cc| {
                cc["coding"].as_array().into_iter().flatten().any(|coding| {
                    column(coding, "system") == Some(value.as_str())
                        || contains_like(column(coding, "code"), value)
                })
            }),
        "system" => hit.include_systems().iter().any(|(system, version)| {
            if concept_map {
                like(system, &format!("%{value}%"))
            } else if let Some((url, wanted)) = value.split_once('|') {
                system == url && version.as_deref() == Some(wanted)
            } else {
                system == value
            }
        }),
        _ => {
            debug_assert!(matches_content(name));
            let content = hit.text();
            if concept_map {
                like(&content, &format!("%\"{name}\"%{value}%"))
            } else {
                like(&content, &format!("%{value}%"))
            }
        }
    })
}

/// `Array.prototype.slice(start, end)` bounds for a list of `len`.
pub(super) fn js_slice(len: usize, start: f64, end: f64) -> std::ops::Range<usize> {
    let bound = |n: f64| {
        if n < 0.0 {
            (len as f64 + n).max(0.0) as usize
        } else {
            n.min(len as f64) as usize
        }
    };
    let (s, e) = (bound(start), bound(end));
    s..e.max(s)
}
