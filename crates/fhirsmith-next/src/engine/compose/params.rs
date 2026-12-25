//! ValueSet expansion-parameter merging, display language resolution, and supplement warnings.
use super::super::*;
use super::definition;

/// The `valueSetVersion` asked for: an empty one is none (FHIRsmith tests it for truth).
pub(in crate::engine) fn value_set_version(p: &Value) -> Option<&str> {
    string(p, "valueSetVersion").filter(|v| !v.is_empty())
}

pub(in crate::engine) fn value_set_display_language<'a>(
    vs: &'a Value,
    p: &'a Value,
) -> Option<&'a str> {
    string(p, "displayLanguage")
        .or_else(|| {
            list(&vs["compose"], "extension").iter().find_map(|ext| {
                if !field(ext, "url")
                    .is_some_and(|url| url.ends_with("/valueset-expansion-parameter"))
                {
                    return None;
                }
                let extensions = list(ext, "extension");
                let read = |name| {
                    extensions
                        .iter()
                        .find(|item| item["url"] == name)
                        .and_then(typed)
                        .and_then(|(_, value)| value.as_str())
                };
                (read("name") == Some("displayLanguage"))
                    .then(|| read("value"))
                    .flatten()
            })
        })
        .or_else(|| string(p, "__Accept-Language"))
        // (Content-Language is the HTTP language when there is no Accept-Language: tx/params.js)
        .or_else(|| string(p, "__Content-Language"))
        .or_else(|| field(vs, "language"))
}

/// Applies `ValueSet.compose.extension` `valueset-expansion-parameter` entries onto request
/// parameters with upstream JS `TxParameters.seeParameter(..., overwrite = false)` rules:
/// accumulating parameters always append (properties deduplicated), while single-valued
/// parameters only apply when not already set in the request (or by an earlier extension).
/// Returns `Some((merged_params, delta_params))` when at least one extension parameter was applied.
pub(in crate::engine) fn merge_expansion_parameters(
    vs: &Value,
    p: &Value,
) -> Option<(Value, Value)> {
    const HL7_VSEP: &str = "http://hl7.org/fhir/StructureDefinition/valueset-expansion-parameter";
    const TOOLS_VSEP: &str =
        "http://hl7.org/fhir/tools/StructureDefinition/valueset-expansion-parameter";
    let exts = list(&vs["compose"], "extension");
    if !exts
        .iter()
        .any(|e| matches!(field(e, "url"), Some(HL7_VSEP | TOOLS_VSEP)))
    {
        return None;
    }
    let existing = list(p, "parameter");
    let mut seen_single: HashSet<String> = existing
        .iter()
        .filter_map(|entry| {
            field(entry, "name").map(|n| if n == "term" { "filter" } else { n }.to_owned())
        })
        .collect();
    let mut seen_props: HashSet<String> = existing
        .iter()
        .filter(|entry| field(entry, "name") == Some("property"))
        .filter_map(|entry| {
            typed(entry)
                .and_then(|(_, v)| v.as_str())
                .map(str::to_owned)
        })
        .collect();
    let mut added: Vec<Value> = Vec::new();
    for ext in exts {
        if !matches!(field(ext, "url"), Some(HL7_VSEP | TOOLS_VSEP)) {
            continue;
        }
        let sub = list(ext, "extension");
        let name = sub
            .iter()
            .find(|item| item["url"] == "name")
            .and_then(typed)
            .and_then(|(_, v)| v.as_str());
        let value = sub
            .iter()
            .find(|item| item["url"] == "value")
            .and_then(typed);
        let (Some(name), Some((vkey, vval))) = (name, value) else {
            continue;
        };
        let as_bool = |v: &Value| -> bool {
            v.as_bool()
                .unwrap_or_else(|| v.as_str().is_some_and(|s| s.eq_ignore_ascii_case("true")))
        };
        let as_int = |v: &Value| -> Option<i64> {
            v.as_i64()
                .or_else(|| v.as_str().and_then(|s| s.trim().parse::<i64>().ok()))
        };
        match name {
            "system-version"
            | "check-system-version"
            | "force-system-version"
            | "default-valueset-version"
            | "force-valueset-version"
            | "check-valueset-version" => {
                // one rule of each kind for each url: the value set's is a default, so a rule
                // the request (or an earlier extension) has for the same url and kind wins
                // (params.js seeVersionRule, overwrite false)
                let url_of = |v: &Value| {
                    v.as_str()
                        .and_then(|v| v.split_once('|'))
                        .filter(|(u, v)| !u.is_empty() && !v.is_empty())
                        .map(|(u, _)| u.to_owned())
                };
                let ruled = url_of(vval).is_some_and(|url| {
                    existing.iter().chain(added.iter()).any(|e| {
                        field(e, "name") == Some(name)
                            && typed(e).and_then(|(_, v)| url_of(v)).as_deref()
                                == Some(url.as_str())
                    })
                });
                if !ruled {
                    added.push(json!({"name": name, (vkey): vval}));
                }
            }
            "designation" | "useSupplement" => {
                added.push(json!({"name": name, (vkey): vval}));
            }
            "property" => {
                if let Some(prop) = vval.as_str()
                    && !prop.is_empty()
                    && seen_props.insert(prop.to_owned())
                {
                    added.push(json!({"name": "property", "valueCode": prop}));
                }
            }
            "displayLanguage" => {
                if seen_single.insert("displayLanguage".into()) {
                    added.push(json!({"name": "displayLanguage", (vkey): vval}));
                }
            }
            "includeDesignations"
            | "includeDefinition"
            | "activeOnly"
            | "excludeNested"
            | "excludeNotForUI"
            | "excludePostCoordinated"
            | "default-to-latest-version"
            | "diagnostics"
            | "lenient-display-validation"
            | "valueset-membership-only"
            | "versionsMatch"
            | "inferSystem"
            | "no-cache" => {
                if seen_single.insert(name.to_owned()) {
                    added.push(json!({"name": name, "valueBoolean": as_bool(vval)}));
                }
            }
            "abstract" => {
                let tri = if vval == true || vval.as_str() == Some("true") {
                    Some(true)
                } else if vval == false || vval.as_str() == Some("false") {
                    Some(false)
                } else {
                    None
                };
                if let Some(b) = tri
                    && seen_single.insert("abstract".into())
                {
                    added.push(json!({"name": "abstract", "valueBoolean": b}));
                }
            }
            "term" | "filter" => {
                if seen_single.insert("filter".into()) {
                    added.push(json!({"name": "filter", (vkey): vval}));
                }
            }
            "count" | "offset" | "limit" => {
                if seen_single.insert(name.to_owned())
                    && let Some(n) = as_int(vval)
                {
                    added.push(json!({"name": name, "valueInteger": n}));
                }
            }
            "sort" if seen_single.insert("sort".into()) => {
                added.push(json!({"name": "sort", (vkey): vval}));
            }
            _ => {}
        }
    }
    if added.is_empty() {
        return None;
    }
    let delta = json!({"resourceType": "Parameters", "parameter": added});
    let mut merged = if p.is_object() {
        p.clone()
    } else {
        json!({"resourceType": "Parameters", "parameter": []})
    };
    if merged.get("parameter").and_then(Value::as_array).is_none() {
        merged["parameter"] = json!([]);
    }
    merged["parameter"]
        .as_array_mut()
        .unwrap()
        .extend(delta["parameter"].as_array().unwrap().iter().cloned());
    Some((merged, delta))
}

/// The warnings for supplements supplied with the request that carry the url of a code system
/// the request uses: one the value set names in its compose, or one a coding names.
pub(in crate::engine) fn same_url_supplement_issues(view: &View, p: &Value) -> Vec<Value> {
    if !view.has_same_url_supplements() {
        return vec![];
    }
    let mut systems: Vec<String> = vec![];
    let resolved = match resource(p, "valueSet") {
        Some(vs) => Some(view.supplied_resource(vs).clone()),
        None => string(p, "url").and_then(|url| {
            definition(view, url, value_set_version(p), &Value::Null)
                .ok()
                .map(|d| (*d).clone())
        }),
    };
    if let Some(vs) = &resolved {
        for clause in ["include", "exclude"] {
            systems.extend(
                list(&vs["compose"], clause)
                    .iter()
                    .filter_map(|c| field(c, "system"))
                    .map(str::to_owned),
            );
        }
    }
    systems.extend(string(p, "system").map(str::to_owned));
    for coding in arg(p, "coding").into_iter().chain(
        arg(p, "codeableConcept")
            .into_iter()
            .flat_map(|c| list(c, "coding")),
    ) {
        systems.extend(field(coding, "system").map(str::to_owned));
    }
    let mut seen = HashSet::new();
    systems
        .iter()
        .flat_map(|system| view.same_url_supplements(system))
        .filter(|vurl| seen.insert(vurl.clone()))
        .map(|vurl| {
            super::super::validate::issue(
                "warning",
                "invalid",
                "version-error",
                "CODESYSTEM_CS_SUPP_SAME_URL",
                &format!(
                    "The supplement '{vurl}' has the url of the code system it supplements, so it claims to be a version of that code system. A supplement needs a canonical url of its own"
                ),
                None,
            )
        })
        .collect()
}

#[cfg(test)]
mod expansion_parameter_tests {
    use super::*;

    /// A value set's own version rule is a default: the request's rule for the same url and
    /// kind wins, a rule for another url or of another kind is added (params.js
    /// seeVersionRule, upstream 2ce8fadc).
    #[test]
    fn a_value_set_version_rule_gives_way_to_the_requests() {
        let ext = |name: &str, value: &str| {
            json!({"url":"http://hl7.org/fhir/StructureDefinition/valueset-expansion-parameter","extension":[
                {"url":"name","valueCode":name},{"url":"value","valueCanonical":value}]})
        };
        let vs = json!({"compose":{"extension":[
            ext("system-version", "http://loinc.org|2.76"),
            ext("system-version", "http://snomed.info/sct|1"),
            ext("check-system-version", "http://loinc.org|2.76"),
            ext("system-version", "http://snomed.info/sct|2"),
        ]}});
        let p = json!({"resourceType":"Parameters","parameter":[
            {"name":"system-version","valueCanonical":"http://loinc.org|2.77"}]});
        let (merged, _) = merge_expansion_parameters(&vs, &p).unwrap();
        let rules: Vec<String> = list(&merged, "parameter")
            .iter()
            .map(|e| {
                format!(
                    "{} {}",
                    field(e, "name").unwrap(),
                    typed(e).unwrap().1.as_str().unwrap()
                )
            })
            .collect();
        assert_eq!(
            rules,
            [
                "system-version http://loinc.org|2.77",
                "system-version http://snomed.info/sct|1",
                "check-system-version http://loinc.org|2.76",
            ]
        );
    }
}
