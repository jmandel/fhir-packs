//! Modifier extensions the server does not understand (FHIRsmith tx/library/extensions.js
//! `checkNoModifiersAnywhere`, `checkNoParameterModifiers`).
//!
//! A modifier extension changes the meaning of the element it is on, and there is nowhere in a
//! terminology resource where that does not matter. So a code system, supplement, value set or
//! concept map with a modifier extension the server does not understand, on the resource or on
//! any element at any depth, cannot be used: the operation that uses it is refused (422,
//! business-rule), naming the first such element by its path. Likewise a parameter of the
//! request (or a part of one, at any depth) with a modifier extension: the request is refused
//! (400). The resources inside parameters are not walked as parameters: each is checked when it
//! is used.

use crate::TxError;
use serde_json::Value;
use std::fmt::Write;

/// The first element of a resource that carries a modifier extension not in `known`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Finding {
    /// The element's path, as FHIRPath with indexes (`CodeSystem.concept[0].property[1]`).
    pub path: String,
    /// The urls of its unknown modifier extensions, each once, in order.
    pub urls: Vec<String>,
}

/// The modifier extensions the server understands, and where: the element path without
/// indexes, and the url. One is understood only on the element it is listed for.
pub(crate) type Known = [(&'static str, &'static str)];

/// The R4 ConceptMap equivalence carried by the Java convertors on an R5 target (FHIRsmith
/// tx/workers/translate.js CONCEPTMAP_KNOWN_MODIFIERS).
pub(crate) const CONCEPTMAP_KNOWN: &Known = &[(
    "ConceptMap.group.element.target",
    "http://hl7.org/fhir/1.0/StructureDefinition/extension-ConceptMap.element.target.equivalence",
)];

/// The modifier extensions the server understands on a resource of this type.
pub(crate) fn known_for(resource_type: &str) -> &'static Known {
    match resource_type {
        "ConceptMap" => CONCEPTMAP_KNOWN,
        _ => &[],
    }
}

const MAX_WALK_DEPTH: usize = 512;

/// The first element of `resource` (in document order, the resource itself first) with a
/// modifier extension not in `known`. Extensions, contained resources and the `_` siblings
/// of primitives are not the resource's own elements and are not walked.
pub(crate) fn find(resource: &Value, known: &Known) -> Option<Finding> {
    let kind = resource["resourceType"].as_str().unwrap_or("Resource");
    let mut path = kind.to_owned();
    let mut element = kind.to_owned();
    walk(resource, &mut path, &mut element, known, 0)
}

fn walk(
    value: &Value,
    path: &mut String,
    element: &mut String,
    known: &Known,
    depth: usize,
) -> Option<Finding> {
    if depth > MAX_WALK_DEPTH {
        return None;
    }
    match value {
        Value::Array(items) => {
            let at = path.len();
            for (i, item) in items.iter().enumerate() {
                write!(path, "[{i}]").expect("writing to a String cannot fail");
                let found = walk(item, path, element, known, depth + 1);
                path.truncate(at);
                if found.is_some() {
                    return found;
                }
            }
            None
        }
        Value::Object(members) => {
            if let Some(Value::Array(extensions)) = members.get("modifierExtension") {
                let mut urls: Vec<String> = vec![];
                for extension in extensions {
                    let url = extension["url"].as_str().unwrap_or("");
                    if known.iter().any(|(at, u)| at == element && *u == url) {
                        continue;
                    }
                    if !urls.iter().any(|u| u == url) {
                        urls.push(url.to_owned());
                    }
                }
                if !urls.is_empty() {
                    return Some(Finding {
                        path: path.clone(),
                        urls,
                    });
                }
            }
            let (at, element_at) = (path.len(), element.len());
            for (key, child) in members {
                if matches!(
                    key.as_str(),
                    "extension" | "modifierExtension" | "contained"
                ) || key.starts_with('_')
                    || !(child.is_object() || child.is_array())
                {
                    continue;
                }
                path.push('.');
                path.push_str(key);
                element.push('.');
                element.push_str(key);
                let found = walk(child, path, element, known, depth + 1);
                path.truncate(at);
                element.truncate(element_at);
                if found.is_some() {
                    return found;
                }
            }
            None
        }
        _ => None,
    }
}

/// The refusal of a resource with an unknown modifier extension (422, business-rule), as
/// FHIRsmith words it: `id` is the resource's url|version.
pub(crate) fn refusal(resource_type: &str, id: &str, finding: &Finding) -> TxError {
    let (kind, message_id) = match resource_type {
        "CodeSystem" => ("code system", "CODESYSTEM_MODIFIER_EXTENSION_UNKNOWN"),
        "ConceptMap" => ("concept map", "CONCEPTMAP_MODIFIER_EXTENSION_UNKNOWN"),
        _ => ("value set", "VALUESET_MODIFIER_EXTENSION_UNKNOWN"),
    };
    TxError::new(
        422,
        "business-rule",
        format!(
            "The {kind} {id} can't be processed: {} has a modifier extension that isn't understood ({})",
            finding.path,
            finding.urls.join(", ")
        ),
    )
    .with_terminology("vs-invalid", message_id)
    .with_expression(finding.path.clone())
}

/// The one set of implicit rules the server understands (FHIRsmith tx/library/extensions.js
/// `IMPLICIT_RULES_UNDERSTOOD`).
pub(crate) const IMPLICIT_RULES_UNDERSTOOD: &str =
    "https://hl7.org/fhir/implicit-rules/omitted-mandatory-interversion-code";

/// The refusal of a resource with implicit rules the server does not understand (422,
/// business-rule, vs-invalid; FHIRsmith d7681bf9, extensions.js `checkNoImplicitRules`): the
/// rules may change what everything in it means. Contained resources are checked where used.
pub(crate) fn implicit_rules_refusal(resource: &Value) -> Option<TxError> {
    let rules = resource["implicitRules"].as_str()?;
    if rules == IMPLICIT_RULES_UNDERSTOOD {
        return None;
    }
    let resource_type = resource["resourceType"].as_str().unwrap_or("Resource");
    let (kind, message_id) = match resource_type {
        "CodeSystem" => ("code system", "CODESYSTEM_IMPLICIT_RULES_UNKNOWN"),
        "ConceptMap" => ("concept map", "CONCEPTMAP_IMPLICIT_RULES_UNKNOWN"),
        _ => ("value set", "VALUESET_IMPLICIT_RULES_UNKNOWN"),
    };
    Some(
        TxError::new(
            422,
            "business-rule",
            format!(
                "The {kind} {} can't be processed: it has implicit rules that aren't understood ({rules})",
                vurl(resource)
            ),
        )
        .with_terminology("vs-invalid", message_id)
        .with_expression(format!("{resource_type}.implicitRules")),
    )
}

/// A resource's url|version, or its url, or nothing (FHIRsmith's `vurl`).
pub(crate) fn vurl(resource: &Value) -> String {
    match (resource["url"].as_str(), resource["version"].as_str()) {
        (Some(url), Some(version)) => format!("{url}|{version}"),
        (Some(url), None) => url.to_owned(),
        _ => String::new(),
    }
}

/// `resource` refused when it has an unknown modifier extension anywhere.
pub(crate) fn check_resource(resource: &Value) -> Result<(), TxError> {
    if let Some(refusal) = implicit_rules_refusal(resource) {
        return Err(refusal);
    }
    let kind = resource["resourceType"].as_str().unwrap_or("");
    match find(resource, known_for(kind)) {
        Some(finding) => Err(refusal(kind, &vurl(resource), &finding)),
        None => Ok(()),
    }
}

/// The parameters of a request (a Parameters resource) checked for modifier extensions: on a
/// parameter, or a part of one, at any depth. The server understands none, so the request is
/// refused (400). The resources in parameters are not walked here.
pub fn check_parameters(params: &Value) -> Result<(), TxError> {
    check_parameters_with_skipped(params, &[])
}

/// Like [`check_parameters`], accounting for sorted original 0-based indices of top-level
/// `tx-resource` parameters deferred out of `params["parameter"]`.
pub fn check_parameters_with_skipped(params: &Value, skipped_top: &[usize]) -> Result<(), TxError> {
    if params["resourceType"] != "Parameters" {
        return Ok(());
    }
    // implicit rules on the Parameters: they may change what the parameters mean (FHIRsmith
    // d7681bf9, extensions.js checkNoParameterImplicitRules, before the modifier extensions)
    if let Some(rules) = params["implicitRules"]
        .as_str()
        .filter(|r| *r != IMPLICIT_RULES_UNDERSTOOD)
    {
        return Err(TxError::new(
            400,
            "business-rule",
            format!(
                "The request can't be processed: the Parameters resource has implicit rules that aren't understood ({rules})"
            ),
        )
        .with_terminology("business-rule", "PARAMETERS_IMPLICIT_RULES_UNKNOWN")
        .with_expression("Parameters.implicitRules".into()));
    }
    check_parameter_list(&params["parameter"], "Parameters.parameter", skipped_top, 0)
}

fn check_parameter_list(
    list: &Value,
    path: &str,
    skipped_top: &[usize],
    depth: usize,
) -> Result<(), TxError> {
    if depth > MAX_WALK_DEPTH {
        return Ok(());
    }
    let Some(items) = list.as_array() else {
        return Ok(());
    };
    let mut orig = 0usize;
    let mut skip_pos = 0usize;
    for parameter in items {
        while skip_pos < skipped_top.len() && skipped_top[skip_pos] == orig {
            orig += 1;
            skip_pos += 1;
        }
        let i = orig;
        orig += 1;
        if !parameter.is_object() {
            continue;
        }
        let at = format!("{path}[{i}]");
        if let Some(extensions) = parameter["modifierExtension"]
            .as_array()
            .filter(|e| !e.is_empty())
        {
            let mut urls: Vec<&str> = vec![];
            for extension in extensions {
                let url = extension["url"].as_str().unwrap_or("");
                if !urls.contains(&url) {
                    urls.push(url);
                }
            }
            let name = parameter["name"]
                .as_str()
                .filter(|n| !n.is_empty())
                .map(|n| format!("'{n}' "))
                .unwrap_or_default();
            return Err(TxError::new(
                400,
                "business-rule",
                format!(
                    "The request can't be processed: the parameter {name}at {at} has a modifier extension that isn't understood ({})",
                    urls.join(", ")
                ),
            )
            // (FHIRsmith names no tx-issue-type: the default for business-rule)
            .with_terminology("business-rule", "PARAMETERS_MODIFIER_EXTENSION_UNKNOWN")
            .with_expression(at));
        }
        check_parameter_list(&parameter["part"], &format!("{at}.part"), &[], depth + 1)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const URL: &str = "urn:test:modifier";

    fn modifier() -> Value {
        json!([{"url": URL, "valueBoolean": true}])
    }

    #[test]
    fn a_resource_without_modifier_extensions_passes() {
        let cs = json!({"resourceType":"CodeSystem","url":"urn:cs","concept":[{"code":"a",
            "extension":[{"url":"urn:x","modifierExtension":modifier()}]}]});
        assert_eq!(find(&cs, &[]), None);
        assert!(check_resource(&cs).is_ok());
    }

    #[test]
    fn the_first_unknown_modifier_extension_is_named_by_its_path() {
        let mut cs = json!({"resourceType":"CodeSystem","url":"urn:cs","version":"1",
            "concept":[{"code":"a","concept":[{"code":"b"},{"code":"c","designation":[{"value":"x"}]}]}]});
        cs["concept"][0]["concept"][1]["designation"][0]["modifierExtension"] = modifier();
        let error = check_resource(&cs).unwrap_err();
        assert_eq!(error.status, 422);
        assert_eq!(error.code, "business-rule");
        assert_eq!(
            error.message,
            "The code system urn:cs|1 can't be processed: CodeSystem.concept[0].concept[1].designation[0] has a modifier extension that isn't understood (urn:test:modifier)"
        );
        let outcome = error.outcome();
        assert_eq!(
            outcome["issue"][0]["expression"],
            json!(["CodeSystem.concept[0].concept[1].designation[0]"])
        );
        assert_eq!(
            outcome["issue"][0]["extension"][0]["valueString"],
            "CODESYSTEM_MODIFIER_EXTENSION_UNKNOWN"
        );
    }

    #[test]
    fn the_resource_itself_and_each_kind_name_their_message() {
        let vs = json!({"resourceType":"ValueSet","url":"urn:vs","modifierExtension":[
            {"url":"urn:a"},{"url":"urn:b"},{"url":"urn:a"}]});
        let error = check_resource(&vs).unwrap_err();
        assert_eq!(
            error.message,
            "The value set urn:vs can't be processed: ValueSet has a modifier extension that isn't understood (urn:a, urn:b)"
        );
        let mut cm = json!({"resourceType":"ConceptMap","group":[{"element":[{"code":"a",
            "target":[{"code":"b","dependsOn":[{"attribute":"x"}]}]}]}]});
        cm["group"][0]["element"][0]["target"][0]["dependsOn"][0]["modifierExtension"] = modifier();
        let error = check_resource(&cm).unwrap_err();
        assert!(error.message.starts_with("The concept map  can't be processed: ConceptMap.group[0].element[0].target[0].dependsOn[0] has"));
    }

    #[test]
    fn a_known_modifier_extension_is_understood_only_where_it_is_listed() {
        let equivalence = CONCEPTMAP_KNOWN[0].1;
        let mut cm = json!({"resourceType":"ConceptMap","group":[{"element":[{"code":"a",
            "target":[{"code":"b"}]}]}]});
        cm["group"][0]["element"][0]["target"][0]["modifierExtension"] =
            json!([{"url": equivalence, "valueCode": "equal"}]);
        assert!(check_resource(&cm).is_ok());
        cm["group"][0]["element"][0]["modifierExtension"] =
            json!([{"url": equivalence, "valueCode": "equal"}]);
        assert_eq!(
            find(&cm, CONCEPTMAP_KNOWN).map(|f| f.path),
            Some("ConceptMap.group[0].element[0]".into())
        );
    }

    #[test]
    fn contained_resources_extensions_and_primitive_siblings_are_not_walked() {
        let vs = json!({"resourceType":"ValueSet",
            "contained":[{"resourceType":"CodeSystem","modifierExtension":modifier()}],
            "_version":{"modifierExtension":modifier()},
            "compose":{"include":[{"system":"urn:cs"}]}});
        assert!(check_resource(&vs).is_ok());
    }

    #[test]
    fn a_parameter_or_part_with_a_modifier_extension_refuses_the_request() {
        let mut p = json!({"resourceType":"Parameters","parameter":[
            {"name":"url","valueUri":"urn:vs"},
            {"name":"tx-resource","resource":{"resourceType":"CodeSystem","modifierExtension":modifier()}}]});
        assert!(check_parameters(&p).is_ok());
        p["parameter"][1]["modifierExtension"] = modifier();
        let error = check_parameters(&p).unwrap_err();
        assert_eq!(error.status, 400);
        assert_eq!(
            error.message,
            "The request can't be processed: the parameter 'tx-resource' at Parameters.parameter[1] has a modifier extension that isn't understood (urn:test:modifier)"
        );
        let outcome = error.outcome();
        assert!(outcome["issue"][0].get("diagnostics").is_none());
        assert_eq!(
            outcome["issue"][0]["details"]["coding"][0]["code"],
            "business-rule"
        );
        let nested = json!({"resourceType":"Parameters","parameter":[{"name":"a","part":[
            {"name":"b"},{"modifierExtension":modifier()}]}]});
        assert!(
            check_parameters(&nested)
                .unwrap_err()
                .message
                .contains("the parameter at Parameters.parameter[0].part[1] has")
        );
    }
}
