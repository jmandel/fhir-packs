//! How a request's parameters are read, as FHIRsmith reads them (tx/params.js TxParameters):
//! a parameter no operation reads is ignored, and only the parameters and forms FHIRsmith
//! itself refuses are refused.
use crate::TxError;
use serde_json::Value;

// What FHIRsmith's TxParameters.seeParameter reads (tx/params.js): the only parameters a
// nested `profile` can carry. For the first group the last value given wins; the second
// group accumulates.
const PROFILE_SINGLE: &[&str] = &[
    "displayLanguage",
    "no-cache",
    "includeDesignations",
    "includeDefinition",
    "activeOnly",
    "excludeNested",
    "excludeNotForUI",
    "excludePostCoordinated",
    "default-to-latest-version",
    "diagnostics",
    "lenient-display-validation",
    "valueset-membership-only",
    "versionsMatch",
    // not inferSystem: FHIRsmith decides whether a bare code is acceptable from the
    // request's own parameters (tx/workers/validate.js:2667)
    "abstract",
    "filter",
    "count",
    "offset",
    "limit",
    "sort",
];
const PROFILE_REPEATING: &[&str] = &[
    "system-version",
    "check-system-version",
    "force-system-version",
    "default-valueset-version",
    "force-valueset-version",
    "check-valueset-version",
    "designation",
    "property",
    "useSupplement",
];

// The parameters TxParameters.seeParameter reads through strToBool (library/utilities.js):
// true or "true" is true, every other value is false, and the parameter still counts as given.
const LENIENT_BOOLEAN: &[&str] = &[
    "no-cache",
    "includeDesignations",
    "includeDefinition",
    "activeOnly",
    "excludeNested",
    "excludeNotForUI",
    "excludePostCoordinated",
    "default-to-latest-version",
    "diagnostics",
    "lenient-display-validation",
    "valueset-membership-only",
    "versionsMatch",
    "inferSystem",
];

// The first primitive value of a parameter, in the order FHIRsmith's getValuePrimitive tries.
fn primitive(entry: &Value) -> Option<&Value> {
    const ORDER: [&str; 11] = [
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
        "valueId",
    ];
    // (the entry's members read once, not each name looked up)
    entry
        .as_object()?
        .iter()
        .filter_map(|(key, value)| Some((ORDER.iter().position(|k| k == key)?, value)))
        .min_by_key(|(rank, _)| *rank)
        .map(|(_, value)| value)
}

/// Rewrites an `$expand` or `$validate-code` request to what FHIRsmith reads from it
/// (tx/params.js seeParameter), so the engine sees one typed value per single-valued
/// parameter:
///
/// - each `profile` holding a Parameters resource is read like the request itself, at the
///   position of the `profile` entry. Only the parameters TxParameters reads take part;
///   anything else inside the profile (`url`, `valueSet`, `code` ...) is not looked at. Any
///   other `profile` is refused (`profile_refusal`);
/// - a boolean parameter is true for `true` or `"true"` and false for anything else;
///   `abstract` is the exception: a value that is neither true nor false is not read at all;
/// - of several values for a single-valued parameter the one read last wins, whether it
///   stands inside or outside a profile.
pub(crate) fn read_as_fhirsmith(parameters: &mut Value) -> Result<(), TxError> {
    let Some(entries) = parameters
        .get_mut("parameter")
        .and_then(Value::as_array_mut)
    else {
        return Ok(());
    };
    const MAX_PROFILE_DEPTH: usize = 32;
    fn flatten(
        entries: Vec<Value>,
        top: bool,
        depth: usize,
        out: &mut Vec<Value>,
    ) -> Result<(), TxError> {
        if depth > MAX_PROFILE_DEPTH {
            return Err(TxError::new(
                400,
                "invalid",
                format!("Nested 'profile' parameters exceed maximum depth of {MAX_PROFILE_DEPTH}"),
            ));
        }
        for mut entry in entries {
            let name = crate::parameter_name(&entry).unwrap_or_default();
            if name == "profile" {
                if let Some(error) = profile_refusal(&entry) {
                    return Err(error);
                }
                if let Some(Value::Array(inner)) =
                    entry["resource"].get_mut("parameter").map(Value::take)
                {
                    flatten(inner, false, depth + 1, out)?;
                }
            } else if name == "term" {
                // tx/params.js:459: `term` is a jQuery alias for `filter`
                if let Some(obj) = entry.as_object_mut() {
                    obj.insert("name".into(), Value::String("filter".into()));
                }
                out.push(entry);
            } else if top || PROFILE_SINGLE.contains(&name) || PROFILE_REPEATING.contains(&name) {
                out.push(entry);
            }
        }
        Ok(())
    }
    let mut flat = if entries
        .iter()
        .any(|entry| crate::parameter_name(entry) == Some("profile"))
    {
        let mut flat = Vec::with_capacity(entries.len());
        flatten(std::mem::take(entries), true, 0, &mut flat)?;
        flat
    } else {
        let mut flat = std::mem::take(entries);
        for entry in &mut flat {
            if crate::parameter_name(entry) == Some("term")
                && let Some(obj) = entry.as_object_mut()
            {
                obj.insert("name".into(), Value::String("filter".into()));
            }
        }
        flat
    };
    let mut seen = std::collections::HashSet::new();
    let mut keep = vec![true; flat.len()];
    for (index, entry) in flat.iter_mut().enumerate().rev() {
        let Some(name) = crate::parameter_name(entry) else {
            continue;
        };
        let value = primitive(entry).cloned();
        let value = value.as_ref();
        let read = |value: Option<&Value>| value.is_some_and(|v| v == true || v == "true");
        if name == "abstract" {
            let no = value.is_some_and(|v| v == false || v == "false");
            if !read(value) && !no {
                keep[index] = false;
                continue;
            }
            if !value.is_some_and(Value::is_boolean) {
                *entry = serde_json::json!({"name":"abstract","valueBoolean":!no});
            }
        } else if LENIENT_BOOLEAN.contains(&name) && !value.is_some_and(Value::is_boolean) {
            *entry = serde_json::json!({"name":name,"valueBoolean":read(value)});
        } else if matches!(name, "count" | "offset" | "limit")
            && let Some(s) = value.and_then(Value::as_str)
            && let Ok(n) = s.parse::<i64>()
        {
            *entry = serde_json::json!({"name":name,"valueInteger":n});
        }
        if let Some(name) = crate::parameter_name(entry)
            && (PROFILE_SINGLE.contains(&name) || name == "inferSystem")
            && !seen.insert(name.to_owned())
        {
            keep[index] = false;
        }
    }
    let mut keep = keep.into_iter();
    flat.retain(|_| keep.next().unwrap_or(true));
    *entries = flat;
    Ok(())
}

// Keep the applied-parameter order and choice fields shared with the response renderer.
pub(crate) const EXPANSION_ECHO: &[(&str, &str)] = &[
    ("filter", "valueString"),
    ("displayLanguage", "valueCode"),
    ("designation", "valueString"),
    ("excludeNested", "valueBoolean"),
    ("activeOnly", "valueBoolean"),
    ("includeDesignations", "valueBoolean"),
    ("includeDefinition", "valueBoolean"),
    ("excludeNotForUI", "valueBoolean"),
    ("excludePostCoordinated", "valueBoolean"),
    ("offset", "valueInteger"),
    ("count", "valueInteger"),
];

// Query parameters have already been decoded to FHIR JSON. A POST can supply
// both the wrong choice field and the wrong JSON primitive for the right field.
fn string_carrier_value(entry: &Value) -> Option<&str> {
    const STRING_CARRIERS: [&str; 6] = [
        "valueString",
        "valueCode",
        "valueUri",
        "valueUrl",
        "valueCanonical",
        "valueId",
    ];
    STRING_CARRIERS
        .iter()
        .find_map(|k| entry.get(*k).and_then(Value::as_str))
}

fn expand_scalar_valid(name: &str, entry: &Value) -> bool {
    let carrier = match EXPANSION_ECHO.iter().find(|(n, _)| *n == name) {
        Some((_, carrier)) => *carrier,
        None => return true,
    };
    let value = &entry[carrier];
    let string_val = string_carrier_value(entry);
    let valid = match carrier {
        "valueInteger" => {
            value.as_i64().is_some_and(|n| i32::try_from(n).is_ok())
                || value
                    .as_f64()
                    .is_some_and(|f| f == 0.0 && f.is_sign_negative())
                || string_val.is_some_and(|s| s.parse::<i32>().is_ok())
        }
        "valueBoolean" => value.is_boolean() || matches!(string_val, Some("true" | "false")),
        _ => value.is_string() || string_val.is_some(),
    };
    valid && has_single_carrier(entry)
}

fn has_single_carrier(entry: &Value) -> bool {
    entry.as_object().is_some_and(|fields| {
        fields
            .keys()
            .filter(|key| key.starts_with("value") || matches!(key.as_str(), "resource" | "part"))
            .count()
            == 1
    })
}

/// What FHIRsmith refuses of a `profile` parameter (tx/params.js seeParameter): anything but
/// an inline Parameters resource.
pub(crate) fn profile_refusal(entry: &Value) -> Option<TxError> {
    let refuse = |message: String, id: &str| {
        Some(TxError::new(400, "not-supported", message).with_terminology("not-supported", id))
    };
    let start = "The parameter 'profile' is only supported as an inline Parameters resource";
    if let Some(resource) = entry.get("resource") {
        return match resource["resourceType"].as_str() {
            Some("Parameters") => None,
            other => refuse(
                format!("{start}, not a resource of type {}", other.unwrap_or("")),
                "TX_PARAM_PROFILE_RESOURCE",
            ),
        };
    }
    match primitive(entry) {
        Some(value) => refuse(
            format!(
                "{start}, not the value '{}'",
                value
                    .as_str()
                    .map_or_else(|| value.to_string(), str::to_owned)
            ),
            "TX_PARAM_PROFILE_VALUE",
        ),
        None => {
            let kind = entry
                .as_object()
                .and_then(|fields| fields.keys().find(|key| key.starts_with("value")))
                .map_or("value", |key| key.trim_start_matches("value"));
            refuse(
                format!("{start}, not a value of type {kind}"),
                "TX_PARAM_PROFILE_TYPE",
            )
        }
    }
}

/// The parameters FHIRsmith refuses before it does any work: `exclude-system` (tx/params.js),
/// `context` on `$expand` (tx/workers/expand.js), `reverse` on an R5 `$translate`
/// (tx/workers/translate.js), a `profile` that is not an inline Parameters resource, and a
/// version rule that is not `url|version`. On R5 a value of the wrong type, or a second value
/// of a single-valued parameter, is refused too.
#[cfg(test)]
pub(crate) fn validate(
    release: crate::release::Release,
    kind: &str,
    operation: &str,
    parameters: &Value,
) -> Result<(), TxError> {
    validate_supplied(
        release,
        crate::parity::Parity::default(),
        kind,
        operation,
        parameters,
        |r| r["resourceType"].as_str().map(str::to_owned),
        |_| false,
    )
}

/// `validate` with each parameter's resource type as `resource_type` reads it (the
/// resource a placeholder names: `View::supplied_resource`).
/// How deeply FHIRsmith lets a code system's concepts, or a value set's expansion, nest
/// (tx/library/nesting-limit.js MAX_NESTING_DEPTH).
pub(crate) const MAX_NESTING_DEPTH: usize = 100;

/// The message of `nesting_refusal_at` for a code system.
fn code_system_nesting_message(resource: &Value) -> String {
    let message = format!(
        "Invalid CodeSystem: concept is nested more than {MAX_NESTING_DEPTH} levels deep, which is not supported"
    );
    // (codesystem.js _invalid: the code system it is in)
    let text = |key: &str| resource.get(key).and_then(Value::as_str);
    let id = match text("url") {
        Some(url) if !url.is_empty() => {
            format!("{url}|{}", text("version").unwrap_or(""))
        }
        _ => text("name")
            .filter(|n| !n.is_empty())
            .unwrap_or("unknown")
            .to_owned(),
    };
    format!("{message} (in {id})")
}
/// FHIRsmith's refusal of a supplied CodeSystem whose concepts, or a ValueSet whose
/// `expansion.contains`, nest more than `MAX_NESTING_DEPTH` levels deep (nesting-limit.js
/// countNested, as CodeSystem and ValueSet construction call it); None for another resource.
/// `depth`: how deeply the concepts of a code system held apart (`Indexed::upload`) nest.
pub(crate) fn nesting_refusal_at(resource: &Value, depth: Option<usize>) -> Option<String> {
    if let Some(depth) = depth
        && resource.get("resourceType").and_then(Value::as_str) == Some("CodeSystem")
    {
        return (depth > MAX_NESTING_DEPTH).then(|| code_system_nesting_message(resource));
    }
    let (items, child, path) = match resource.get("resourceType").and_then(Value::as_str)? {
        "CodeSystem" => (
            resource.get("concept"),
            "concept",
            "Invalid CodeSystem: concept",
        ),
        "ValueSet" => (
            resource.get("expansion").and_then(|e| e.get("contains")),
            "contains",
            "Invalid ValueSet: expansion.contains",
        ),
        _ => return None,
    };
    let mut stack: Vec<(&[Value], usize)> = vec![(items?.as_array()?.as_slice(), 1)];
    while let Some((list, depth)) = stack.pop() {
        if depth > MAX_NESTING_DEPTH {
            let message = format!(
                "{path} is nested more than {MAX_NESTING_DEPTH} levels deep, which is not supported"
            );
            if child == "contains" {
                return Some(message);
            }
            return Some(code_system_nesting_message(resource));
        }
        for item in list {
            if let Some(children) = item.get(child).and_then(Value::as_array)
                && !children.is_empty()
            {
                stack.push((children, depth + 1));
            }
        }
    }
    None
}

pub(crate) fn validate_supplied(
    release: crate::release::Release,
    parity: crate::parity::Parity,
    kind: &str,
    operation: &str,
    parameters: &Value,
    resource_type: impl Fn(&Value) -> Option<String>,
    display_language_invalid: impl Fn(&str) -> bool,
) -> Result<(), TxError> {
    let Some(entries) = parameters.get("parameter").and_then(Value::as_array) else {
        return Ok(());
    };
    let translate = kind == "ConceptMap" && operation == "translate";
    // UPSTREAM-BUG-014: upstream JS (tx/workers/worker.js findParameter, tx/params.js)
    // never rejects repeated singleton parameters in R4 or R5.
    let refuse_repeats = !parity.reproduces(crate::parity::Bug::RepeatedParameterAccepted);
    let mut singular = std::collections::HashSet::new();
    for entry in entries {
        let Some(name) = crate::parameter_name(entry) else {
            continue;
        };
        match name {
            "exclude-system" => {
                return Err(TxError::new(
                    400,
                    "not-supported",
                    "The parameter 'exclude-system' is not supported by this system",
                )
                .with_terminology("not-supported", "TX_PARAM_NOT_SUPPORTED"));
            }
            "context" if operation == "expand" => {
                return Err(TxError::new(
                    400,
                    "not-supported",
                    "The context parameter is not yet supported",
                ));
            }
            "profile" => {
                if let Some(error) = profile_refusal(entry) {
                    return Err(error);
                }
            }
            _ => {}
        }
        let value = entry.as_object().and_then(|o| {
            o.iter()
                .find(|(key, _)| key.starts_with("value"))
                .map(|(_, value)| value)
        });
        if matches!(
            name,
            "system-version"
                | "force-system-version"
                | "check-system-version"
                | "default-valueset-version"
                | "force-valueset-version"
                | "check-valueset-version"
        ) && !value
            .and_then(Value::as_str)
            .and_then(|s| s.split_once('|'))
            .is_some_and(|(url, version)| !url.is_empty() && !version.is_empty())
        {
            // tx/params.js seeVersionRule
            let text = value
                .and_then(Value::as_str)
                .map_or_else(|| "undefined".to_owned(), str::to_owned);
            let of = if name.ends_with("-valueset-version") {
                "value set"
            } else {
                "code system"
            };
            return Err(TxError::new(
                400,
                "invalid",
                format!(
                    "The value '{text}' of the parameter '{name}' isn't valid: it must be the url of a {of}, then '|', then the version"
                ),
            )
            .with_terminology("invalid-data", "TX_PARAM_VERSION_RULE_INVALID"));
        }
        if name == "displayLanguage"
            && let Some(language) = value.and_then(Value::as_str)
            && language.split(',').any(|item| {
                let tag = item.trim().split(';').next().unwrap_or("").trim();
                !tag.is_empty() && tag != "*" && display_language_invalid(tag)
            })
        {
            // tx/params.js seeParameter('displayLanguage') validates displayLanguage in
            // request parameter order alongside version rules (TX_PARAM_VERSION_RULE_INVALID).
            return Err(TxError::new(
                400,
                "processing",
                format!("Invalid displayLanguage: '{language}'"),
            )
            .with_terminology("invalid-display", "INVALID_DISPLAY_NAME"));
        }
        if !release.is_legacy() && !translate {
            let single = matches!(
                name,
                "url"
                    | "valueSet"
                    | "valueSetVersion"
                    | "codeSystem"
                    | "filter"
                    | "date"
                    | "offset"
                    | "count"
                    | "includeDesignations"
                    | "includeDefinition"
                    | "activeOnly"
                    | "excludeNested"
                    | "excludeNotForUI"
                    | "excludePostCoordinated"
                    | "displayLanguage"
                    | "code"
                    | "system"
                    | "systemVersion"
                    | "version"
                    | "display"
                    | "coding"
                    | "codeableConcept"
                    | "abstract"
                    | "codeA"
                    | "codeB"
                    | "codingA"
                    | "codingB"
            );
            if refuse_repeats && single && !singular.insert(name) {
                return Err(TxError::new(
                    400,
                    "invalid",
                    format!("Parameter '{name}' can only occur once"),
                ));
            }
            let valid = match name {
                "valueSet" => resource_type(&entry["resource"]).as_deref() == Some("ValueSet"),
                "codeSystem" => resource_type(&entry["resource"]).as_deref() == Some("CodeSystem"),
                "coding" | "codingA" | "codingB" => entry["valueCoding"].is_object(),
                "codeableConcept" => entry["valueCodeableConcept"].is_object(),
                "useSupplement" => entry["valueCanonical"].is_string(),
                _ => true,
            };
            if !valid || (operation == "expand" && !expand_scalar_valid(name, entry)) {
                return Err(TxError::new(
                    400,
                    "invalid",
                    format!("Invalid FHIR type for parameter '{name}'"),
                ));
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::release::Release;
    use serde_json::json;

    /// UPSTREAM-BUG-014: a repeated single-valued R5 parameter is accepted, as FHIRsmith
    /// does, unless the parity profile turns that off.
    #[test]
    fn repeated_r5_parameter_follows_the_parity_profile() {
        use crate::parity::Parity;
        let p = json!({"resourceType":"Parameters","parameter":[
            {"name":"url","valueUri":"urn:a"},{"name":"url","valueUri":"urn:b"}]});
        let check = |parity| {
            validate_supplied(
                Release::R5,
                parity,
                "ValueSet",
                "expand",
                &p,
                |_| None,
                |_| false,
            )
        };
        assert!(check(Parity::default()).is_ok());
        let e = check(Parity::SPEC).unwrap_err();
        assert_eq!(e.status, 400);
        assert!(
            validate_supplied(
                Release::R4,
                Parity::SPEC,
                "ValueSet",
                "expand",
                &p,
                |_| None,
                |_| false,
            )
            .is_ok()
        );
    }

    #[test]
    fn parameters_fhirsmith_does_not_read_are_ignored_and_its_refusals_kept() {
        let check = |release, kind, operation, parameter: Value| {
            validate(release, kind, operation, &json!({"parameter":parameter}))
        };
        for (kind, operation) in [
            ("CodeSystem", "lookup"),
            ("ValueSet", "expand"),
            ("ValueSet", "validate-code"),
            ("ConceptMap", "translate"),
        ] {
            assert!(
                check(
                    Release::R4,
                    kind,
                    operation,
                    json!([{"name":"t107","valueString":"x"},
                {"name":"_pretty","valueString":"true"}])
                )
                .is_ok()
            );
            let error = check(
                Release::R4,
                kind,
                operation,
                json!([{"name":"exclude-system","valueCanonical":"urn:x|1"}]),
            )
            .unwrap_err();
            assert_eq!((error.status, error.code.as_str()), (400, "not-supported"));
        }
        // translate reads any carrier and the first of repeated values
        assert!(
            check(
                Release::R5,
                "ConceptMap",
                "translate",
                json!([
            {"name":"sourceCode","valueString":"a"},{"name":"sourceCode","valueCode":"b"}])
            )
            .is_ok()
        );
        // (R5 `reverse` is refused by the translation, once the concept is read)
        assert!(
            check(
                Release::R5,
                "ConceptMap",
                "translate",
                json!([{"name":"reverse","valueBoolean":true}])
            )
            .is_ok()
        );
        assert!(
            check(
                Release::R4,
                "ConceptMap",
                "translate",
                json!([{"name":"reverse","valueBoolean":true}])
            )
            .is_ok()
        );
        assert_eq!(
            check(
                Release::R4,
                "ValueSet",
                "expand",
                json!([{"name":"context","valueUri":"urn:x"}])
            )
            .unwrap_err()
            .status,
            400
        );
        let error = check(
            Release::R4,
            "ValueSet",
            "expand",
            json!([{"name":"profile","valueUri":"urn:p"}]),
        )
        .unwrap_err();
        assert!(
            error.outcome()["issue"][0]["details"]["text"]
                .as_str()
                .unwrap()
                .ends_with("not the value 'urn:p'")
        );
    }

    #[test]
    fn expand_accepts_what_fhirsmith_reads_and_ignores() {
        // tx/params.js reads all of these on any operation; none changes an expansion
        // (abstract is read by validation only, excludePostCoordinated is only echoed,
        // no-cache only varies FHIRsmith's cache key).
        for entry in [
            json!({"name":"abstract","valueBoolean":false}),
            json!({"name":"excludePostCoordinated","valueBoolean":true}),
            json!({"name":"excludePostCoordinated","valueBoolean":false}),
            json!({"name":"no-cache","valueBoolean":true}),
            json!({"name":"force-valueset-version","valueCanonical":"urn:vs|1"}),
            json!({"name":"check-valueset-version","valueCanonical":"urn:vs|1"}),
        ] {
            let p = json!({"parameter":[{"name":"url","valueUri":"urn:vs"}, entry]});
            assert!(
                validate(Release::R4, "ValueSet", "expand", &p).is_ok(),
                "{p}"
            );
        }
        assert!(
            EXPANSION_ECHO
                .iter()
                .any(|(name, _)| *name == "excludePostCoordinated")
        );
    }

    #[test]
    fn a_profile_is_read_in_place_and_the_later_single_value_wins() {
        let names = |p: &Value| -> Vec<(String, Value)> {
            p["parameter"]
                .as_array()
                .unwrap()
                .iter()
                .map(|e| {
                    let value = e
                        .as_object()
                        .unwrap()
                        .iter()
                        .find(|(k, _)| k.starts_with("value"))
                        .map(|(_, v)| v.clone())
                        .unwrap_or(Value::Null);
                    (e["name"].as_str().unwrap().to_owned(), value)
                })
                .collect()
        };
        let mut p = json!({"resourceType":"Parameters","parameter":[
            {"name":"url","valueUri":"urn:outer"},
            {"name":"count","valueInteger":3},
            {"name":"property","valueCode":"a"},
            {"name":"profile","resource":{"resourceType":"Parameters","parameter":[
                {"name":"count","valueInteger":2},
                {"name":"offset","valueInteger":5},
                {"name":"url","valueUri":"urn:inner"},
                {"name":"property","valueCode":"b"},
                {"name":"profile","resource":{"resourceType":"Parameters","parameter":[
                    {"name":"sort","valueString":"code"}]}}]}},
            {"name":"offset","valueInteger":1}
        ]});
        read_as_fhirsmith(&mut p).unwrap();
        assert_eq!(
            names(&p),
            [
                ("url".to_owned(), json!("urn:outer")),
                ("property".to_owned(), json!("a")),
                ("count".to_owned(), json!(2)),
                ("property".to_owned(), json!("b")),
                ("sort".to_owned(), json!("code")),
                ("offset".to_owned(), json!(1)),
            ]
        );
        let mut old = json!({"parameter":[
            {"name":"profile","resource":{"resourceType":"ExpansionProfile"}}]});
        let error = read_as_fhirsmith(&mut old).unwrap_err();
        assert_eq!((error.status, error.code.as_str()), (400, "not-supported"));
    }

    // Each answer below is what FHIRsmith (32e35f4d) echoed or did for the same request.
    #[test]
    fn booleans_are_read_leniently_and_the_last_single_value_wins() {
        let read = |entries: Value| {
            let mut p = json!({"parameter":entries});
            read_as_fhirsmith(&mut p).unwrap();
            p["parameter"].clone()
        };
        // count=1&count=2 uses and echoes 2; excludeNested=true&excludeNested=false is false
        assert_eq!(
            read(json!([
                {"name":"count","valueInteger":1},
                {"name":"excludeNested","valueBoolean":true},
                {"name":"count","valueInteger":2},
                {"name":"excludeNested","valueBoolean":false}
            ])),
            json!([
                {"name":"count","valueInteger":2},
                {"name":"excludeNested","valueBoolean":false}
            ])
        );
        // activeOnly=maybe, =TRUE, = and includeDesignations=1 are all false, and echoed
        for value in [json!("maybe"), json!("TRUE"), json!(""), json!(1)] {
            assert_eq!(
                read(json!([{"name":"activeOnly","valueString":value}])),
                json!([{"name":"activeOnly","valueBoolean":false}])
            );
        }
        assert_eq!(
            read(json!([{"name":"activeOnly","valueString":"true"}])),
            json!([{"name":"activeOnly","valueBoolean":true}])
        );
        // abstract=maybe is not read; abstract=false is
        assert_eq!(
            read(json!([
                {"name":"abstract","valueString":"false"},
                {"name":"abstract","valueString":"maybe"}
            ])),
            json!([{"name":"abstract","valueBoolean":false}])
        );
        // the request's target is not single-valued in this sense: the first url is used
        assert_eq!(
            read(json!([{"name":"url","valueUri":"a"},{"name":"url","valueUri":"b"}])),
            json!([{"name":"url","valueUri":"a"},{"name":"url","valueUri":"b"}])
        );
    }

    #[test]
    fn rust_only_expand_parameters_are_accepted_and_ignored() {
        for entry in [
            json!({"name":"incomplete-ok","valueBoolean":false}),
            json!({"name":"_incomplete","valueBoolean":true}),
            json!({"name":"default-canonical-version","valueCanonical":"urn:vs|1"}),
            json!({"name":"default-canonical-version","valueString":"no version"}),
        ] {
            let p = json!({"parameter":[{"name":"url","valueUri":"urn:vs"}, entry]});
            assert!(
                validate(Release::R4, "ValueSet", "expand", &p).is_ok(),
                "{p}"
            );
        }
    }

    #[test]
    fn r5_expand_checks_choice_and_json_primitive_before_execution() {
        for entry in [
            json!({"name":"activeOnly","valueBoolean":1}),
            json!({"name":"includeDesignations","valueBoolean":"false"}),
            json!({"name":"count","valueInteger":"1"}),
            json!({"name":"count","valueInteger":1.5}),
            json!({"name":"offset","valueInteger":2147483648_i64}),
            json!({"name":"count","valueInteger":2,"valueString":"1"}),
            json!({"name":"filter","valueString":"x","resource":{"resourceType":"ValueSet"}}),
        ] {
            assert!(
                validate(
                    crate::release::Release::R5,
                    "ValueSet",
                    "expand",
                    &json!({"parameter":[entry]})
                )
                .is_err()
            );
        }
        for entry in [
            json!({"name":"count","valueInteger":-1}),
            json!({"name":"offset","valueInteger":0}),
            json!({"name":"activeOnly","valueBoolean":false}),
        ] {
            assert!(
                validate(
                    crate::release::Release::R5,
                    "ValueSet",
                    "expand",
                    &json!({"parameter":[entry]})
                )
                .is_ok()
            );
        }
    }
}
