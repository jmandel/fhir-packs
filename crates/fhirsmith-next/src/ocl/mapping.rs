use super::{OCL_CODESYSTEM_MARKER_EXTENSION, OclValidateOutcome};
use crate::fact::{Coding, Designation, Fact, PropValue, Property, Text};
use serde_json::{Value, json};
use std::collections::HashSet;
use std::sync::Arc;

/// Format an OCL API token for the `Authorization` header (matching `tx/ocl/http/client.cjs`).
pub fn format_auth_header(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    if trimmed.starts_with("Token ") || trimmed.starts_with("Bearer ") {
        Some(trimmed.to_owned())
    } else {
        Some(format!("Token {trimmed}"))
    }
}

/// Org-only OCL repo path validation (`tx/ocl/resolve/reference-resolver.js` `isOclRepoPath`).
pub fn is_ocl_org_repo_path(path: &str) -> bool {
    let s = path.trim();
    if s.contains("..") || !s.starts_with("/orgs/") {
        return false;
    }
    let mut parts = s.trim_matches('/').split('/');
    matches!(
        (parts.next(), parts.next(), parts.next(), parts.next()),
        (
            Some("orgs"),
            Some(org),
            Some("sources" | "collections"),
            Some(id)
        ) if !org.is_empty() && !id.is_empty()
    )
}

/// Safe same-host relative OCL path check (`tx/ocl/resolve/reference-resolver.js`).
pub fn is_safe_relative_ocl_path(path: &str) -> bool {
    let s = path.trim();
    s.starts_with('/') && !s.starts_with("//") && !s.contains("..") && !s.contains('\\')
}

/// Org-only check for an OCL repo JSON object (`tx/ocl/resolve/reference-resolver.js`).
pub fn is_org_owned(repo: &Value) -> bool {
    let Some(obj) = repo.as_object() else {
        return false;
    };
    let url = obj.get("url").and_then(Value::as_str).unwrap_or("");
    if !is_ocl_org_repo_path(url) {
        return false;
    }
    let owner_type = obj
        .get("owner_type")
        .or_else(|| obj.get("ownerType"))
        .and_then(Value::as_str);
    owner_type.is_none_or(|t| t == "Organization")
}

/// Public-access gate (`tx/ocl/resolve/public-access.js` `isPublicAccess`).
/// Fail-closed: only `"View"` or `"Edit"` (case-insensitive) is treated as public.
pub fn is_public_access(value: Option<&str>) -> bool {
    value
        .map(|s| s.trim().to_ascii_lowercase())
        .is_some_and(|s| s == "view" || s == "edit")
}

pub(super) fn extract_error_detail(json: Option<&Value>) -> Option<String> {
    let j = json?;
    if j["resourceType"].as_str() == Some("OperationOutcome")
        && let Some(issues) = j["issue"].as_array()
    {
        for issue in issues {
            if let Some(text) = issue["details"]["text"]
                .as_str()
                .or_else(|| issue["diagnostics"].as_str())
                .filter(|s| !s.is_empty())
            {
                return Some(text.to_owned());
            }
        }
    }
    j.get("detail")
        .or_else(|| j.get("message"))
        .or_else(|| j.get("error"))
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
}

pub(super) fn is_code_not_found_outcome(status: u16, json: Option<&Value>) -> bool {
    if !matches!(status, 400 | 404 | 422) {
        return false;
    }
    let Some(j) = json else {
        return false;
    };
    if j["resourceType"].as_str() != Some("OperationOutcome") {
        return false;
    }
    j["issue"].as_array().is_some_and(|issues| {
        issues.iter().any(|i| {
            matches!(
                i["code"].as_str(),
                Some("not-found" | "code-invalid" | "unknown")
            )
        })
    })
}

pub(super) fn find_bundle_next(bundle: &Value) -> Option<&str> {
    bundle["link"].as_array()?.iter().find_map(|link| {
        (link["relation"].as_str() == Some("next"))
            .then(|| link["url"].as_str())
            .flatten()
    })
}

pub(super) fn extract_fhir_candidates(body: &Value, kind: &str) -> Vec<Value> {
    match body["resourceType"].as_str() {
        Some("Bundle") => body["entry"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|e| e.get("resource"))
            .filter(|r| r["resourceType"].as_str() == Some(kind))
            .cloned()
            .collect(),
        Some(rt) if rt == kind => vec![body.clone()],
        _ => Vec::new(),
    }
}

pub(super) fn pick_best_candidate(
    candidates: Vec<Value>,
    url: &str,
    version: Option<&str>,
) -> Option<Value> {
    let mut matching: Vec<Value> = candidates
        .into_iter()
        .filter(|r| r["url"].as_str() == Some(url))
        .filter(|r| version.is_none_or(|v| r["version"].as_str() == Some(v)))
        .collect();
    if matching.is_empty() {
        return None;
    }
    matching.sort_by(|a, b| {
        let va = a["version"].as_str().unwrap_or("");
        let vb = b["version"].as_str().unwrap_or("");
        va.cmp(vb)
    });
    matching.pop()
}

pub(super) fn parse_fhir_lookup_parameters(code: &str, params: &Value) -> Fact {
    let list = params["parameter"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or(&[]);

    let mut fact = Fact {
        code: Some(Text::copy(code)),
        ..Fact::default()
    };
    let mut designations = Vec::new();
    let mut properties = Vec::new();
    let mut inactive = false;
    let mut abstract_ = false;
    let mut status: Option<String> = None;

    for p in list {
        match p["name"].as_str() {
            Some("display") => {
                if let Some(d) = p["valueString"].as_str() {
                    fact.display = Some(Text::copy(d));
                }
            }
            Some("definition") => {
                if let Some(d) = p["valueString"].as_str() {
                    fact.definition = Some(Text::copy(d));
                }
            }
            Some("designation") => {
                let parts = p["part"].as_array().map(Vec::as_slice).unwrap_or(&[]);
                let find = |n: &str| parts.iter().find(|x| x["name"].as_str() == Some(n));
                if let Some(val) = find("value").and_then(|x| x["valueString"].as_str()) {
                    let mut des = Designation::new(Text::copy(val));
                    if let Some(lang) = find("language")
                        .and_then(|x| {
                            x["valueCode"]
                                .as_str()
                                .or_else(|| x["valueString"].as_str())
                        })
                        .filter(|s| !s.is_empty())
                    {
                        des.set_language(Text::copy(lang));
                    }
                    if let Some(u) = find("use").and_then(|x| x["valueCoding"].as_object()) {
                        let mut coding = Coding::new();
                        if let Some(s) = u.get("system").and_then(Value::as_str) {
                            coding = coding.with_system(Text::copy(s));
                        }
                        if let Some(c) = u.get("code").and_then(Value::as_str) {
                            coding = coding.with_code(Text::copy(c));
                        }
                        if let Some(d) = u.get("display").and_then(Value::as_str) {
                            coding = coding.with_display(Text::copy(d));
                        }
                        des.set_use(Arc::new(coding));
                    }
                    designations.push(des);
                }
            }
            Some("property") => {
                let parts = p["part"].as_array().map(Vec::as_slice).unwrap_or(&[]);
                let find = |n: &str| parts.iter().find(|x| x["name"].as_str() == Some(n));
                let prop_code = find("code").and_then(|x| {
                    x["valueCode"]
                        .as_str()
                        .or_else(|| x["valueString"].as_str())
                });
                let val_part = find("value");
                if let (Some(pc), Some(vp)) = (prop_code, val_part) {
                    if pc == "inactive"
                        && let Some(b) = vp["valueBoolean"].as_bool()
                    {
                        inactive = b;
                    } else if pc == "notSelectable"
                        && let Some(b) = vp["valueBoolean"].as_bool()
                    {
                        abstract_ = b;
                    } else if pc == "status"
                        && let Some(s) = vp["valueCode"]
                            .as_str()
                            .or_else(|| vp["valueString"].as_str())
                    {
                        status = Some(s.to_owned());
                        if s.eq_ignore_ascii_case("inactive") || s.eq_ignore_ascii_case("retired") {
                            inactive = true;
                        }
                    }
                    if let Some(pv) = param_part_to_prop_value(vp) {
                        properties.push(Property::new(Text::copy(pc), pv));
                    }
                }
            }
            _ => {}
        }
    }

    fact.inactive = Some(inactive);
    fact.abstract_ = Some(abstract_);
    fact.status = Some(
        status
            .as_deref()
            .or(inactive.then_some("inactive"))
            .map(Text::copy),
    );
    if !designations.is_empty() {
        fact.designations = Some(designations);
    }
    if !properties.is_empty() {
        fact.properties = Some(properties);
    }
    fact
}

fn param_part_to_prop_value(vp: &Value) -> Option<PropValue> {
    if let Some(b) = vp["valueBoolean"].as_bool() {
        Some(PropValue::Boolean(b))
    } else if let Some(s) = vp["valueCode"].as_str() {
        Some(PropValue::Code(Text::copy(s)))
    } else if let Some(s) = vp["valueString"].as_str() {
        Some(PropValue::String(Text::copy(s)))
    } else if let Some(i) = vp["valueInteger"].as_i64() {
        Some(PropValue::Integer(i))
    } else if let Some(n) = vp["valueDecimal"].as_number() {
        Some(PropValue::Decimal(n.clone()))
    } else {
        vp["valueDateTime"]
            .as_str()
            .map(|s| PropValue::DateTime(Text::copy(s)))
    }
}

pub(super) fn parse_fhir_validate_parameters(params: &Value) -> OclValidateOutcome {
    let list = params["parameter"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or(&[]);
    let find = |n: &str| list.iter().find(|p| p["name"].as_str() == Some(n));
    OclValidateOutcome {
        result: find("result").and_then(|p| p["valueBoolean"].as_bool()) == Some(true),
        display: find("display")
            .and_then(|p| p["valueString"].as_str())
            .map(str::to_owned),
        message: find("message")
            .and_then(|p| p["valueString"].as_str())
            .map(str::to_owned),
        inactive: find("inactive").and_then(|p| p["valueBoolean"].as_bool()) == Some(true),
    }
}

/// Convert an OCL REST source payload into a FHIR CodeSystem resource (matches `cs-ocl.cjs`).
pub fn ocl_source_to_codesystem(source: &Value) -> Option<Value> {
    let obj = source.as_object()?;
    let canonical = obj
        .get("canonical_url")
        .or_else(|| obj.get("canonicalUrl"))
        .or_else(|| obj.get("url"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())?;
    let id = obj
        .get("id")
        .or_else(|| obj.get("mnemonic"))
        .or_else(|| obj.get("short_code"))
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())?;

    let name = obj
        .get("name")
        .or_else(|| obj.get("mnemonic"))
        .and_then(Value::as_str)
        .unwrap_or(id);
    let title = obj
        .get("full_name")
        .or_else(|| obj.get("fullName"))
        .and_then(Value::as_str)
        .unwrap_or(name);
    let case_sensitive = obj
        .get("case_sensitive")
        .or_else(|| obj.get("caseSensitive"))
        .and_then(Value::as_bool)
        .unwrap_or(false);

    let mut cs = json!({
        "resourceType": "CodeSystem",
        "id": id,
        "url": canonical,
        "name": name,
        "title": title,
        "status": "active",
        "experimental": obj.get("experimental").and_then(Value::as_bool).unwrap_or(false),
        "caseSensitive": case_sensitive,
        "content": "not-present",
        "extension": [{
            "url": OCL_CODESYSTEM_MARKER_EXTENSION,
            "valueBoolean": true
        }],
        "property": [
            { "code": "code", "uri": "http://hl7.org/fhir/concept-properties#code", "description": "Concept code", "type": "code" },
            { "code": "display", "description": "Concept display text", "type": "string" },
            { "code": "definition", "description": "Concept definition text", "type": "string" },
            { "code": "inactive", "uri": "http://hl7.org/fhir/concept-properties#inactive", "description": "Whether concept is inactive (retired)", "type": "boolean" }
        ]
    });
    if let Some(v) = obj
        .get("version")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
    {
        cs["version"] = Value::String(v.to_owned());
    }
    if let Some(d) = obj
        .get("description")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
    {
        cs["description"] = Value::String(d.to_owned());
    }
    if let Some(owner) = obj
        .get("owner")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
    {
        cs["publisher"] = Value::String(owner.to_owned());
    }
    if let Some(lang) = obj
        .get("default_locale")
        .or_else(|| obj.get("defaultLocale"))
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
    {
        cs["language"] = Value::String(lang.to_owned());
    }
    Some(cs)
}

/// Convert an OCL REST collection payload into a FHIR ValueSet resource (matches `vs-ocl.cjs`).
pub fn ocl_collection_to_valueset(collection: &Value) -> Option<Value> {
    let obj = collection.as_object()?;
    let canonical = obj
        .get("canonical_url")
        .or_else(|| obj.get("canonicalUrl"))
        .or_else(|| obj.get("url"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())?;
    let id = obj
        .get("id")
        .or_else(|| obj.get("short_code"))
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())?;

    let name = obj.get("name").and_then(Value::as_str).unwrap_or(id);
    let title = obj
        .get("full_name")
        .or_else(|| obj.get("fullName"))
        .and_then(Value::as_str)
        .unwrap_or(name);

    let mut vs = json!({
        "resourceType": "ValueSet",
        "id": id,
        "url": canonical,
        "name": name,
        "title": title,
        "status": "active",
        "experimental": obj.get("experimental").and_then(Value::as_bool).unwrap_or(false),
        "immutable": obj.get("immutable").and_then(Value::as_bool).unwrap_or(false)
    });
    if let Some(v) = obj
        .get("version")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
    {
        vs["version"] = Value::String(v.to_owned());
    }
    if let Some(d) = obj
        .get("description")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
    {
        vs["description"] = Value::String(d.to_owned());
    }
    if let Some(p) = obj
        .get("publisher")
        .or_else(|| obj.get("owner"))
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
    {
        vs["publisher"] = Value::String(p.to_owned());
    }
    if let Some(lang) = obj
        .get("default_locale")
        .or_else(|| obj.get("defaultLocale"))
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
    {
        vs["language"] = Value::String(lang.to_owned());
    }
    Some(vs)
}

/// Convert an OCL REST concept payload into a FHIR `CodeSystem.concept` entry
/// (matches `tx/ocl/mappers/concept-mapper.cjs`).
pub fn ocl_concept_to_fhir_concept(concept: &Value) -> Option<Value> {
    let obj = concept.as_object()?;
    let code = obj
        .get("code")
        .or_else(|| obj.get("id"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())?;

    let mut out = serde_json::Map::new();
    out.insert("code".into(), Value::String(code.to_owned()));

    if let Some(display) = obj
        .get("display_name")
        .or_else(|| obj.get("display"))
        .or_else(|| obj.get("name"))
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
    {
        out.insert("display".into(), Value::String(display.to_owned()));
    }

    if let Some(def) = obj
        .get("description")
        .or_else(|| obj.get("definition"))
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
    {
        out.insert("definition".into(), Value::String(def.to_owned()));
    }

    let designations = extract_ocl_designations_json(concept);
    if !designations.is_empty() {
        out.insert("designation".into(), Value::Array(designations));
    }

    let mut properties = Vec::new();
    if obj.get("retired").and_then(Value::as_bool) == Some(true) {
        properties.push(json!({"code": "inactive", "valueBoolean": true}));
    }
    if let Some(extras) = obj.get("extras").and_then(Value::as_object) {
        for (k, v) in extras {
            if k.is_empty() || v.is_null() {
                continue;
            }
            let prop = match v {
                Value::Bool(b) => json!({"code": k, "valueBoolean": b}),
                Value::Number(n) if n.is_i64() => {
                    json!({"code": k, "valueInteger": n.as_i64().unwrap()})
                }
                Value::Number(n) if n.is_f64() => {
                    json!({"code": k, "valueDecimal": n.as_f64().unwrap()})
                }
                Value::String(s) => json!({"code": k, "valueString": s}),
                other => json!({"code": k, "valueString": other.to_string()}),
            };
            properties.push(prop);
        }
    }
    if !properties.is_empty() {
        out.insert("property".into(), Value::Array(properties));
    }

    Some(Value::Object(out))
}

/// Convert an OCL REST concept payload directly into a `Fact`.
pub(super) fn ocl_concept_to_fact(concept: &Value) -> Option<Fact> {
    let fhir_concept = ocl_concept_to_fhir_concept(concept)?;
    Some(Fact::from_value(&fhir_concept))
}

pub(super) fn extract_ocl_designations_json(concept: &Value) -> Vec<Value> {
    let mut out = Vec::new();
    let mut seen: HashSet<(String, String)> = HashSet::new();
    let mut seen_values: HashSet<String> = HashSet::new();

    let mut add = |lang: Option<&str>, val: Option<&str>| {
        let Some(text) = val.map(str::trim).filter(|s| !s.is_empty()) else {
            return;
        };
        let lang_str = lang.map(str::trim).unwrap_or("");
        if lang_str.is_empty() && seen_values.contains(text) {
            return;
        }
        let key = (lang_str.to_owned(), text.to_owned());
        if !seen.insert(key) {
            return;
        }
        seen_values.insert(text.to_owned());
        let mut obj = serde_json::Map::new();
        if !lang_str.is_empty() {
            obj.insert("language".into(), Value::String(lang_str.to_owned()));
        }
        obj.insert("value".into(), Value::String(text.to_owned()));
        out.push(Value::Object(obj));
    };

    if let Some(names) = concept.get("names").and_then(Value::as_array) {
        for entry in names {
            add(
                entry.get("locale").and_then(Value::as_str),
                entry.get("name").and_then(Value::as_str),
            );
        }
    }
    if let Some(map) = concept
        .get("locale_display_names")
        .and_then(Value::as_object)
    {
        for (lang, val) in map {
            add(Some(lang.as_str()), val.as_str());
        }
    }
    out
}

pub(super) fn build_rest_concepts_path(repo: &Value, kind: &str) -> Option<String> {
    let obj = repo.as_object()?;
    if let (Some(owner), Some(id)) = (
        obj.get("owner").and_then(Value::as_str),
        obj.get("short_code")
            .or_else(|| obj.get("shortCode"))
            .or_else(|| obj.get("id"))
            .or_else(|| obj.get("mnemonic"))
            .and_then(Value::as_str),
    ) {
        return Some(format!(
            "/orgs/{}/{kind}/{}/concepts/",
            encode_path_segment(owner),
            encode_path_segment(id)
        ));
    }
    let url = obj.get("url").and_then(Value::as_str)?;
    let trimmed = url.trim_end_matches('/');
    Some(format!("{trimmed}/concepts/"))
}

pub(super) fn encode_query_component(s: &str) -> String {
    form_urlencoded::byte_serialize(s.as_bytes()).collect()
}

pub(super) fn encode_path_segment(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            use std::fmt::Write;
            let _ = write!(out, "%{b:02X}");
        }
    }
    out
}
