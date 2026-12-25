//! The types of a request's parameter values, checked before any of them is read, as
//! FHIRsmith checks them (tx/library/parameter-types.js `parameterTypeIssue`, run by tx/tx.js
//! on the query of every request and on every Parameters body): a value that is not what its
//! `value[x]` says it is (`valueCode: 42`), a parameter the operations know with a value of the
//! wrong kind (`url` as a `valueInteger`, `count=two`), or a `cache-id` parameter anywhere (it
//! is withdrawn: the cache-id travels in the `X-Cache-Id` header) is a 400 naming the
//! parameter. The first problem in parameter order is the answer.
//!
//! Not checked: the entries of a `$batch` Bundle (FHIRsmith hands them to the workers
//! directly) and a form body's parameters (they are no Parameters resource there).
use super::Error;
use serde_json::{Map, Value, json};

// value[x] primitive types, by the JSON type FHIR represents them with
const JSON_STRING: &[&str] = &[
    "String",
    "Code",
    "Uri",
    "Url",
    "Canonical",
    "Id",
    "Oid",
    "Uuid",
    "Markdown",
    "Base64Binary",
    "Date",
    "DateTime",
    "Instant",
    "Time",
    "Integer64",
];
const JSON_NUMBER: &[&str] = &["Integer", "PositiveInt", "UnsignedInt", "Decimal"];
const WHOLE: &[&str] = &["Integer", "PositiveInt", "UnsignedInt"];
const INT32_MIN: f64 = i32::MIN as f64;
const INT32_MAX: f64 = i32::MAX as f64;

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    String,
    Boolean,
    Integer,
    Coding,
    CodeableConcept,
}

/// The kind of value each parameter the operations read must have.
fn kind_of(name: &str) -> Option<Kind> {
    Some(match name {
        "url"
        | "valueSetVersion"
        | "system"
        | "systemVersion"
        | "version"
        | "code"
        | "display"
        | "displayLanguage"
        | "filter"
        | "context"
        | "property"
        | "designation"
        | "useSupplement"
        | "system-version"
        | "check-system-version"
        | "force-system-version"
        | "default-valueset-version"
        | "check-valueset-version"
        | "force-valueset-version"
        | "codeA"
        | "codeB"
        | "sourceCode"
        | "sourceSystem"
        | "sourceScope"
        | "targetCode"
        | "targetSystem"
        | "targetScope"
        | "conceptMapVersion"
        | "cache-id"
        | "date" => Kind::String,
        "activeOnly"
        | "excludeNested"
        | "excludeNotForUI"
        | "excludePostCoordinated"
        | "includeDesignations"
        | "includeDefinition"
        | "abstract"
        | "lenient-display-validation"
        | "membershipOnly"
        | "inferSystem"
        | "default-to-latest-version"
        | "no-cache"
        | "valueset-membership-only"
        | "diagnostics"
        | "reverse" => Kind::Boolean,
        "count" | "offset" | "limit" => Kind::Integer,
        "coding" | "codingA" | "codingB" | "sourceCoding" | "targetCoding" => Kind::Coding,
        "codeableConcept" | "sourceCodeableConcept" => Kind::CodeableConcept,
        _ => return None,
    })
}

fn kind_name(kind: Kind) -> &'static str {
    match kind {
        Kind::String => "a string (or code, uri...)",
        Kind::Boolean => "a boolean",
        Kind::Integer => "an integer",
        Kind::Coding => "a Coding",
        Kind::CodeableConcept => "a CodeableConcept",
    }
}

/// whether a value of this type is a value of this kind
fn kind_accepts(kind: Kind, kind_type: &str, value: &Value) -> bool {
    let text = value.as_str();
    match kind {
        Kind::String => JSON_STRING.contains(&kind_type),
        Kind::Boolean => {
            kind_type == "Boolean"
                || (JSON_STRING.contains(&kind_type) && matches!(text, Some("true" | "false")))
        }
        Kind::Integer => {
            if WHOLE.contains(&kind_type) {
                value.as_f64().is_some_and(|n| {
                    n.is_finite() && n.fract() == 0.0 && (INT32_MIN..=INT32_MAX).contains(&n)
                })
            } else if JSON_STRING.contains(&kind_type) {
                text.is_some_and(|t| {
                    let digits = t.strip_prefix('-').unwrap_or(t);
                    !digits.is_empty()
                        && digits.bytes().all(|b| b.is_ascii_digit())
                        && t.parse::<i32>().is_ok()
                })
            } else {
                false
            }
        }
        Kind::Coding => kind_type == "Coding",
        Kind::CodeableConcept => kind_type == "CodeableConcept",
    }
}

/// All value[x] entries of a parameter: `(type, value)` for every key that is `value`
/// followed by a character that upper-cases to itself (JavaScript's test, PR `#492` `f880fd15`).
fn values_of(p: &Map<String, Value>) -> Vec<(&str, &Value)> {
    p.iter()
        .filter_map(|(key, value)| {
            let rest = key.strip_prefix("value")?;
            let first = rest.chars().next()?;
            (first.to_uppercase().eq(std::iter::once(first))).then_some((rest, value))
        })
        .collect()
}

/// why the value is not valid JSON for its type (PR `#492` `4505b793`: 32-bit FHIR integer bounds)
fn json_problem(kind_type: &str, value: &Value) -> Option<&'static str> {
    if JSON_STRING.contains(&kind_type) {
        return (!value.is_string()).then_some("string");
    }
    if JSON_NUMBER.contains(&kind_type) {
        let Some(n) = value.as_f64().filter(|n| n.is_finite()) else {
            return Some("number");
        };
        if WHOLE.contains(&kind_type) {
            if n.fract() != 0.0 {
                return Some("whole number");
            }
            if kind_type == "Integer" && !(INT32_MIN..=INT32_MAX).contains(&n) {
                return Some("32-bit signed integer");
            }
            if kind_type == "PositiveInt" && !(1.0..=INT32_MAX).contains(&n) {
                return Some("positive 32-bit integer");
            }
            if kind_type == "UnsignedInt" && !(0.0..=INT32_MAX).contains(&n) {
                return Some("non-negative 32-bit integer");
            }
        }
        return None;
    }
    if kind_type == "Boolean" {
        return (!value.is_boolean()).then_some("boolean");
    }
    None
}

/// What is not valid JSON in a Coding or CodeableConcept value.
struct Complex<'a> {
    at: String,
    path: String,
    value: &'a Value,
    wanted: &'static str,
}

fn complex_problem<'a>(kind_type: &str, value: &'a Value) -> Option<Complex<'a>> {
    let elements: &[(&str, &str)] = match kind_type {
        "Coding" => &[
            ("system", "string"),
            ("version", "string"),
            ("code", "string"),
            ("display", "string"),
            ("userSelected", "boolean"),
        ],
        "CodeableConcept" => &[("text", "string")],
        _ => return None,
    };
    let Some(object) = value.as_object() else {
        return Some(Complex {
            at: kind_type.to_owned(),
            path: String::new(),
            value,
            wanted: "object",
        });
    };
    for (name, json) in elements {
        if let Some(element) = object.get(*name) {
            let ok = match *json {
                "string" => element.is_string(),
                _ => element.is_boolean(),
            };
            if !ok {
                return Some(Complex {
                    at: format!("{kind_type}.{name}"),
                    path: format!(".{name}"),
                    value: element,
                    wanted: json,
                });
            }
        }
    }
    if kind_type == "CodeableConcept"
        && let Some(coding) = object.get("coding")
    {
        let Some(codings) = coding.as_array() else {
            return Some(Complex {
                at: "CodeableConcept.coding".into(),
                path: ".coding".into(),
                value: coding,
                wanted: "array",
            });
        };
        for (i, c) in codings.iter().enumerate() {
            if let Some(problem) = complex_problem("Coding", c) {
                return Some(Complex {
                    at: format!(
                        "CodeableConcept.{}",
                        problem.at.replacen("Coding", "coding", 1)
                    ),
                    path: format!(".coding[{i}]{}", problem.path),
                    ..problem
                });
            }
        }
    }
    None
}

/// JavaScript's truth of a JSON value.
fn truthy(value: Option<&Value>) -> bool {
    match value {
        None | Some(Value::Null) => false,
        Some(Value::Bool(b)) => *b,
        Some(Value::Number(n)) => n.as_f64().is_some_and(|f| f != 0.0),
        Some(Value::String(s)) => !s.is_empty(),
        Some(_) => true,
    }
}

const MAX_PARAM_DEPTH: usize = 128;

/// `JSON.stringify` of a value (numbers as JavaScript writes them), bounded in depth and
/// output size when truncating for display.
fn stringify_bounded(
    value: &Value,
    depth: usize,
    max_utf16: usize,
    out: &mut String,
    utf16: &mut usize,
) {
    if *utf16 > max_utf16 {
        return;
    }
    let push_str = |s: &str, out: &mut String, utf16: &mut usize| {
        if *utf16 > max_utf16 {
            return;
        }
        for ch in s.chars() {
            out.push(ch);
            *utf16 += ch.len_utf16();
            if *utf16 > max_utf16 {
                break;
            }
        }
    };
    if depth > MAX_PARAM_DEPTH {
        push_str("...", out, utf16);
        return;
    }
    match value {
        Value::Number(n) => {
            let text = match n.as_f64() {
                Some(f) if n.is_f64() && f.fract() == 0.0 && f.abs() < 1e21 => {
                    format!("{}", f as i64)
                }
                _ => n.to_string(),
            };
            push_str(&text, out, utf16);
        }
        Value::Array(items) => {
            push_str("[", out, utf16);
            for (i, item) in items.iter().enumerate() {
                if *utf16 > max_utf16 {
                    break;
                }
                if i > 0 {
                    push_str(",", out, utf16);
                }
                stringify_bounded(item, depth + 1, max_utf16, out, utf16);
            }
            push_str("]", out, utf16);
        }
        Value::Object(members) => {
            push_str("{", out, utf16);
            for (i, (k, v)) in members.iter().enumerate() {
                if *utf16 > max_utf16 {
                    break;
                }
                if i > 0 {
                    push_str(",", out, utf16);
                }
                push_str(&Value::from(k.as_str()).to_string(), out, utf16);
                push_str(":", out, utf16);
                stringify_bounded(v, depth + 1, max_utf16, out, utf16);
            }
            push_str("}", out, utf16);
        }
        other => push_str(&other.to_string(), out, utf16),
    }
}

/// a value as the message shows it: its JSON, cut at 60 characters
fn display(value: &Value) -> String {
    let mut s = String::new();
    let mut utf16 = 0usize;
    stringify_bounded(value, 0, 60, &mut s, &mut utf16);
    if utf16 > 60 {
        let cut: Vec<u16> = s.encode_utf16().take(60).collect();
        format!("{}...", String::from_utf16_lossy(&cut))
    } else {
        s
    }
}

/// `String(p.name)` for the message
fn name_text(p: &Map<String, Value>) -> String {
    match p.get("name") {
        None => "undefined".into(),
        Some(Value::String(s)) => s.clone(),
        Some(other) => {
            let mut s = String::new();
            let mut utf16 = 0usize;
            stringify_bounded(other, 0, 256, &mut s, &mut utf16);
            s
        }
    }
}

fn refusal(code: &str, tx: &str, id: &str, path: &str, message: String) -> Error {
    let mut error = Error::coded(400, code, tx, message)
        .with_message_id(id)
        .into_issue();
    error.outcome["issue"][0]["expression"] = json!([path]);
    error
}

/// the 400 for a cache-id parameter at the path
fn cache_id_issue(path: &str) -> Error {
    refusal(
        "not-supported",
        "not-supported",
        "TX_PARAM_CACHE_ID_WITHDRAWN",
        path,
        "The parameter 'cache-id' is no longer supported: start a cache with $cache-control (mode=start), and send the cache-id it returns in the HTTP header 'X-Cache-Id'".into(),
    )
}

fn entries(list: Option<&Value>) -> &[Value] {
    list.and_then(Value::as_array).map_or(&[], Vec::as_slice)
}

fn is_parameters(resource: Option<&Value>) -> bool {
    resource.and_then(|r| r.get("resourceType")) == Some(&Value::from("Parameters"))
}

/// a cache-id parameter anywhere in the list (parts and nested Parameters too)
fn cache_id_in(list: Option<&Value>, path: &str, depth: usize) -> Option<Error> {
    if depth > MAX_PARAM_DEPTH {
        return None;
    }
    for (i, p) in entries(list).iter().enumerate() {
        let here = format!("{path}[{i}]");
        let Some(p) = p.as_object() else { continue };
        if p.get("name").and_then(Value::as_str) == Some("cache-id") {
            return Some(cache_id_issue(&here));
        }
        let inner = cache_id_in(p.get("part"), &format!("{here}.part"), depth + 1).or_else(|| {
            is_parameters(p.get("resource"))
                .then(|| {
                    cache_id_in(
                        p["resource"].get("parameter"),
                        &format!("{here}.resource.parameter"),
                        depth + 1,
                    )
                })
                .flatten()
        });
        if inner.is_some() {
            return inner;
        }
    }
    None
}

/// `top`: the list is an operation's parameters (not parts), so the known names are checked.
/// `skipped_top`: sorted original 0-based indices of `tx-resource` parameters deferred out of
/// `list` by `json_parse::parse_operation`, so reported FHIRPath indices match the request JSON.
fn check(
    list: Option<&Value>,
    path: &str,
    top: bool,
    skipped_top: &[usize],
    depth: usize,
) -> Option<Error> {
    if depth > MAX_PARAM_DEPTH {
        return None;
    }
    let mut orig = 0usize;
    let mut skip_pos = 0usize;
    for p in entries(list) {
        while skip_pos < skipped_top.len() && skipped_top[skip_pos] == orig {
            orig += 1;
            skip_pos += 1;
        }
        let here = format!("{path}[{orig}]");
        orig += 1;
        let Some(p) = p.as_object() else { continue };
        let name = p.get("name").and_then(Value::as_str);
        if name == Some("cache-id") {
            return Some(cache_id_issue(&here));
        }
        let values = values_of(p);
        let content_count = values.len()
            + usize::from(p.contains_key("resource"))
            + usize::from(p.contains_key("part"));
        if content_count > 1 {
            return Some(refusal(
                "invalid",
                "invalid-data",
                "TX_PARAM_MULTIPLE_VALUES",
                &here,
                format!(
                    "Parameter '{}' must have at most one value[x], resource, or part",
                    name_text(p)
                ),
            ));
        }
        let v = (values.len() == 1).then(|| values[0]);
        if let Some((kind_type, value)) = v {
            if let Some(wanted) = json_problem(kind_type, value) {
                return Some(refusal(
                    "invalid",
                    "invalid-data",
                    "TX_PARAM_INVALID_VALUE",
                    &here,
                    format!(
                        "The parameter '{}' has the value {} as a value{kind_type}, which isn't valid: a value{kind_type} is a JSON {wanted}",
                        name_text(p),
                        display(value)
                    ),
                ));
            }
            if let Some(problem) = complex_problem(kind_type, value) {
                return Some(refusal(
                    "invalid",
                    "invalid-data",
                    "TX_PARAM_INVALID_VALUE",
                    &format!("{here}.value{kind_type}{}", problem.path),
                    format!(
                        "The parameter '{}' has the value {} as a {}, which isn't valid: a {} is a JSON {}",
                        name_text(p),
                        display(problem.value),
                        problem.at,
                        problem.at,
                        problem.wanted
                    ),
                ));
            }
        }
        if let Some(kind) = name.filter(|_| top).and_then(kind_of) {
            let ok = v.is_some_and(|(kind_type, value)| kind_accepts(kind, kind_type, value));
            if !ok && (v.is_some() || truthy(p.get("resource")) || truthy(p.get("part"))) {
                let actual = match v {
                    Some((kind_type, _)) => format!("a value{kind_type}"),
                    None if truthy(p.get("resource")) => "a resource".into(),
                    None => "parts".into(),
                };
                return Some(refusal(
                    "invalid",
                    "invalid-data",
                    "TX_PARAM_WRONG_TYPE",
                    &here,
                    format!(
                        "The parameter '{}' has {actual}, but its value must be {}",
                        name.unwrap_or_default(),
                        kind_name(kind)
                    ),
                ));
            }
        }
        if truthy(p.get("part"))
            && let Some(issue) = check(
                p.get("part"),
                &format!("{here}.part"),
                false,
                &[],
                depth + 1,
            )
        {
            return Some(issue);
        }
        // a Parameters inside a parameter: a $batch-validate-code validation entry is a
        // $validate-code's parameters, checked as the top level's are; another (a profile,
        // say) only for the cache-id, as its parameters' types are its own business
        if is_parameters(p.get("resource")) {
            let nested = p["resource"].get("parameter");
            let at = format!("{here}.resource.parameter");
            let inner = if name == Some("validation") {
                check(nested, &at, true, &[], depth + 1)
            } else {
                cache_id_in(nested, &at, depth + 1)
            };
            if inner.is_some() {
                return inner;
            }
        }
    }
    None
}

/// The first problem with the types of a Parameters resource's values, as a 400.
pub(super) fn parameter_type_issue(parameters: &Value) -> Result<(), Error> {
    parameter_type_issue_with_skipped(parameters, &[])
}

/// Like [`parameter_type_issue`], accounting for deferred top-level `tx-resource` indices.
pub(super) fn parameter_type_issue_with_skipped(
    parameters: &Value,
    skipped_top: &[usize],
) -> Result<(), Error> {
    match check(
        parameters.get("parameter"),
        "Parameters.parameter",
        true,
        skipped_top,
        0,
    ) {
        Some(error) => Err(error),
        None => Ok(()),
    }
}

/// `parameter_type_issue` of the query, each value a `valueString`, in the order of
/// `req.query` (Node's querystring): a name's values together, at its first appearance, and
/// names that are array indexes first, in their numeric order (JavaScript's property order).
pub(super) fn query_type_issue(query: &[(String, String)]) -> Result<(), Error> {
    if query.is_empty() {
        return Ok(());
    }
    let mut grouped: std::collections::HashMap<&str, Vec<&str>> = std::collections::HashMap::new();
    let mut names: Vec<&str> = Vec::new();
    for (name, value) in query {
        let entry = grouped.entry(name.as_str()).or_insert_with(|| {
            names.push(name.as_str());
            Vec::new()
        });
        entry.push(value.as_str());
    }
    let index = |name: &str| -> Option<u32> {
        (name == "0" || !name.starts_with('0'))
            .then(|| name.parse::<u32>().ok())
            .flatten()
            .filter(|&n| n != u32::MAX && name.bytes().all(|b| b.is_ascii_digit()))
    };
    let (mut indexes, others): (Vec<&str>, Vec<&str>) =
        names.into_iter().partition(|name| index(name).is_some());
    indexes.sort_by_key(|name| index(name));
    let mut parameter: Vec<Value> = Vec::with_capacity(query.len());
    for name in indexes.into_iter().chain(others) {
        if let Some(values) = grouped.remove(name) {
            for v in values {
                parameter.push(json!({"name": name, "valueString": v}));
            }
        }
    }
    parameter_type_issue(&json!({"resourceType": "Parameters", "parameter": parameter}))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn refused(parameters: Value) -> Value {
        parameter_type_issue(&json!({"resourceType":"Parameters","parameter":parameters}))
            .expect_err("refused")
            .outcome["issue"][0]
            .clone()
    }

    fn id(issue: &Value) -> &str {
        issue["extension"][0]["valueString"].as_str().unwrap()
    }

    #[test]
    fn a_cache_id_parameter_anywhere_is_refused_at_its_path() {
        let issue = refused(json!([
            {"name":"url","valueUri":"http://x"},
            {"name":"cache-id","valueId":"abc"}
        ]));
        assert_eq!(id(&issue), "TX_PARAM_CACHE_ID_WITHDRAWN");
        assert_eq!(issue["code"], "not-supported");
        assert_eq!(issue["details"]["coding"][0]["code"], "not-supported");
        assert_eq!(issue["expression"], json!(["Parameters.parameter[1]"]));
        assert!(issue.get("diagnostics").is_none());
        let in_part = refused(json!([{"name":"x","part":[{"name":"cache-id","valueString":"a"}]}]));
        assert_eq!(
            in_part["expression"],
            json!(["Parameters.parameter[0].part[0]"])
        );
        let nested = refused(
            json!([{"name":"profile","resource":{"resourceType":"Parameters",
            "parameter":[{"name":"a","valueInteger":1.5},{"name":"cache-id","valueId":"a"}]}}]),
        );
        // (a nested Parameters other than a validation entry: only the cache-id is looked for)
        assert_eq!(
            nested["expression"],
            json!(["Parameters.parameter[0].resource.parameter[1]"])
        );
    }

    #[test]
    fn the_first_problem_in_order_is_the_answer() {
        let issue = refused(json!([
            {"name":"url","valueInteger":123},
            {"name":"cache-id","valueId":"abc"}
        ]));
        assert_eq!(id(&issue), "TX_PARAM_WRONG_TYPE");
        assert_eq!(
            issue["details"]["text"],
            "The parameter 'url' has a valueInteger, but its value must be a string (or code, uri...)"
        );
        let issue = refused(json!([
            {"name":"validation","resource":{"resourceType":"Parameters",
                "parameter":[{"name":"coding","valueCoding":{"system":"s","code":42}}]}}
        ]));
        assert_eq!(id(&issue), "TX_PARAM_INVALID_VALUE");
        assert_eq!(
            issue["expression"],
            json!(["Parameters.parameter[0].resource.parameter[0].valueCoding.code"])
        );
        assert_eq!(
            issue["details"]["text"],
            "The parameter 'coding' has the value 42 as a Coding.code, which isn't valid: a Coding.code is a JSON string"
        );
    }

    #[test]
    fn values_and_kinds() {
        let ok = |p: Value| {
            parameter_type_issue(&json!({"resourceType":"Parameters","parameter":p})).is_ok()
        };
        assert!(ok(
            json!([{"name":"count","valueString":"2"},{"name":"x-thing","valueInteger":3}])
        ));
        assert!(!ok(json!([{"name":"count","valueString":"two"}])));
        assert!(!ok(json!([{"name":"activeOnly","valueBoolean":"yes"}])));
        assert!(ok(json!([{"name":"activeOnly","valueString":"true"}])));
        assert!(ok(json!([{"name":"count","valueInteger":2.0}])));
        let issue = refused(json!([{"name":"cc","valueCodeableConcept":{"coding":{"code":"m"}}}]));
        assert_eq!(
            issue["details"]["text"],
            "The parameter 'cc' has the value {\"code\":\"m\"} as a CodeableConcept.coding, which isn't valid: a CodeableConcept.coding is a JSON array"
        );
        let issue = refused(json!([{"name":"x","part":[{"name":"a","valueInteger":1.5}]}]));
        assert_eq!(
            issue["expression"],
            json!(["Parameters.parameter[0].part[0]"])
        );
    }

    #[test]
    fn the_query_is_read_in_node_order() {
        let q = |pairs: &[(&str, &str)]| {
            query_type_issue(
                &pairs
                    .iter()
                    .map(|(a, b)| (a.to_string(), b.to_string()))
                    .collect::<Vec<_>>(),
            )
            .err()
            .map(|e| e.outcome["issue"][0]["expression"][0].clone())
        };
        assert_eq!(q(&[("url", "x"), ("count", "1")]), None);
        assert_eq!(
            q(&[("a", "1"), ("count", "two"), ("a", "2")]),
            Some(json!("Parameters.parameter[2]"))
        );
        assert_eq!(
            q(&[("cache-id", "x"), ("2", "y")]),
            Some(json!("Parameters.parameter[1]"))
        );
    }

    #[test]
    fn pr492_multi_value_and_int32_bounds() {
        // f880fd15: multiple value[x] or mixed choice (value[x] + resource/part) -> TX_PARAM_MULTIPLE_VALUES
        let multi = refused(json!([{"name":"code","valueCode":"a","valueString":"b"}]));
        assert_eq!(id(&multi), "TX_PARAM_MULTIPLE_VALUES");
        assert_eq!(
            multi["details"]["text"],
            "Parameter 'code' must have at most one value[x], resource, or part"
        );
        assert_eq!(multi["expression"], json!(["Parameters.parameter[0]"]));
        assert!(multi.get("diagnostics").is_none());

        let mixed = refused(json!([{"name":"x","valueString":"a","part":[]}]));
        assert_eq!(id(&mixed), "TX_PARAM_MULTIPLE_VALUES");

        let mixed_res =
            refused(json!([{"name":"x","valueString":"a","resource":{"resourceType":"ValueSet"}}]));
        assert_eq!(id(&mixed_res), "TX_PARAM_MULTIPLE_VALUES");

        // 4505b793: 32-bit signed/positive/unsigned integer bounds
        let over_int = refused(json!([{"name":"count","valueInteger":2147483648_i64}]));
        assert_eq!(id(&over_int), "TX_PARAM_INVALID_VALUE");
        assert!(
            over_int["details"]["text"]
                .as_str()
                .unwrap()
                .contains("32-bit signed integer")
        );

        let under_int = refused(json!([{"name":"offset","valueInteger":-2147483649_i64}]));
        assert_eq!(id(&under_int), "TX_PARAM_INVALID_VALUE");

        let zero_pos = refused(json!([{"name":"x","valuePositiveInt":0}]));
        assert_eq!(id(&zero_pos), "TX_PARAM_INVALID_VALUE");
        assert!(
            zero_pos["details"]["text"]
                .as_str()
                .unwrap()
                .contains("positive 32-bit integer")
        );

        let neg_uint = refused(json!([{"name":"x","valueUnsignedInt":-1}]));
        assert_eq!(id(&neg_uint), "TX_PARAM_INVALID_VALUE");
        assert!(
            neg_uint["details"]["text"]
                .as_str()
                .unwrap()
                .contains("non-negative 32-bit integer")
        );

        // String-encoded integer overflow on count/offset -> TX_PARAM_WRONG_TYPE
        let str_over = refused(json!([{"name":"count","valueString":"9999999999"}]));
        assert_eq!(id(&str_over), "TX_PARAM_WRONG_TYPE");

        // Boundary values remain accepted
        assert!(
            parameter_type_issue(&json!({
                "resourceType": "Parameters",
                "parameter": [
                    {"name":"count","valueInteger":2147483647},
                    {"name":"offset","valueInteger":-2147483648_i64},
                    {"name":"limit","valueString":"2147483647"},
                    {"name":"p","valuePositiveInt":1},
                    {"name":"u","valueUnsignedInt":0}
                ]
            }))
            .is_ok()
        );
    }
}
