//! Describes the first difference between two JSON objects, as in Java's `CompareUtilities`.

use crate::fhirpath::text::is_whitespace;
use crate::json::{Kind, Node};

/// The difference, if there is one. An error means that the expected object has something that Java
/// takes for a pattern, which is not implemented.
pub fn objects(id: &str, path: &str, expected: &Node, actual: &Node) -> Result<Option<String>, String> {
    let props = |n: &Node| -> Vec<(String, Node)> {
        let all = n.as_object().into_iter().flat_map(|o| &o.props);
        all.map(|p| (p.name.clone(), p.value.clone())).collect()
    };
    let expected_props = props(expected);
    if let Some((name, _)) = expected_props.iter().find(|(n, _)| n.starts_with('$') && n.ends_with('$')) {
        return Err(format!("Not implemented: comparing with the pattern {name}"));
    }
    for (name, value) in props(actual).iter().filter(|(n, _)| n != "fhir_comments") {
        let Some(wanted) = expected.get(name) else {
            return Ok(Some(format!("properties differ at {path}: unexpected property {name}")));
        };
        if let Some(found) = values(id, &format!("{path}.{name}"), wanted, value)? {
            return Ok(Some(found));
        }
    }
    let only_values = |n: &Node| n.as_array().is_some_and(|a| a.iter().all(|i| i.as_object().is_none()));
    let missing = expected_props.iter().find(|(n, v)| {
        n != "fhir_comments" && actual.get(n).is_none() && !only_values(v)
    });
    Ok(missing.map(|(name, _)| format!("properties differ at {path}: missing property {name}")))
}

fn values(id: &str, path: &str, expected: &Node, actual: &Node) -> Result<Option<String>, String> {
    let differ = |what: &str, expected: &str, actual: &str| {
        let expected = match expected.starts_with('$') && expected.ends_with('$') {
            true => return Err(format!("Not implemented: comparing with the pattern {expected}")),
            false => expected,
        };
        Ok(Some(format!("{what} at {path}\nExpected:\"{expected}\" for {id}\nActual  :\"{actual}\"")))
    };
    let text = |n: &Node| n.primitive_text().unwrap_or("null").to_string();
    let (e, a) = (text(expected), text(actual));
    match (&expected.kind, &actual.kind) {
        (Kind::Object(_), Kind::Object(_)) => objects(id, path, expected, actual),
        (Kind::Array(x), Kind::Array(y)) => {
            if x.items.len() != y.items.len() {
                let (x, y) = (x.items.len().to_string(), y.items.len().to_string());
                return differ("array item count differs", &x, &y);
            }
            for (i, (x, y)) in x.items.iter().zip(&y.items).enumerate() {
                if let Some(found) = values(id, &format!("{path}[{i}]"), x, y)? {
                    return Ok(Some(found));
                }
            }
            Ok(None)
        }
        (Kind::Object(_) | Kind::Array(_), _) | (_, Kind::Object(_) | Kind::Array(_)) => {
            let class = |n: &Node| format!("org.hl7.fhir.utilities.json.model.Json{}", n.type_name());
            differ("properties differ", &class(expected), &class(actual))
        }
        (Kind::Boolean(_), Kind::Boolean(_)) if e != a => differ("boolean property values differ", &e, &a),
        (Kind::Number(_), Kind::Number(_)) if e != a => differ("number property values differ", &e, &a),
        (Kind::String(_), Kind::String(_)) => {
            let is_narrative = a.contains("<div") && e.contains("<div");
            if is_narrative || e == a || same_bytes(&e, &a) {
                return Ok(None);
            }
            differ("string property values differ", &e, &a)
        }
        (Kind::Null, Kind::Null) | (Kind::Boolean(_), Kind::Boolean(_)) | (Kind::Number(_), Kind::Number(_)) => Ok(None),
        (Kind::Null, _) => differ("null Properties differ", "null", &a),
        _ => differ("property types differ", &e, &a),
    }
}

/// Whether both texts are base64 for the same bytes.
fn same_bytes(a: &str, b: &str) -> bool {
    let decode = |s: &str| {
        let plain: String = s.chars().filter(|c| !is_whitespace(*c)).collect();
        let is_base64 = !plain.is_empty()
            && plain.len() % 4 == 0
            && plain.trim_end_matches('=').bytes().all(|b| b.is_ascii_alphanumeric() || b == b'+' || b == b'/');
        is_base64.then(|| super::jose::decode(&plain)).unwrap_or_default()
    };
    let (a, b) = (decode(a), decode(b));
    !a.is_empty() && a == b
}
