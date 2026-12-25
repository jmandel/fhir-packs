//! Reading a request's parameters: the Parameters body and the query string as one
//! Parameters resource, with a typed value for each query parameter it knows; the
//! cache-id; and the resources supplied with the request.
use super::*;

pub(super) fn parse_query(query: &str) -> Vec<(String, String)> {
    form_urlencoded::parse(query.as_bytes())
        .into_owned()
        .collect()
}

pub(super) fn parameters(parameter: Vec<Value>) -> Value {
    json!({"resourceType":"Parameters","parameter":parameter})
}

pub(super) fn param_entries(parameters: &Value) -> &[Value] {
    parameters["parameter"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or(&[])
}

/// The request's parameters as one Parameters resource: the JSON body, else the query. A
/// body that is a resource of another type is refused as FHIRsmith's buildParameters refuses
/// it (tx/workers/worker.js), except a ValueSet sent to `$expand`, which is the value set to
/// expand (tx/workers/expand.js handleTypeLevelExpand); a JSON body that is no resource
/// carries no parameters.
pub(super) fn decode_parameters(
    query: &[(String, String)],
    headers: &HeaderMap,
    body: Bytes,
    operation: &str,
) -> Result<Value, Error> {
    let body = if body.is_empty() {
        None
    } else {
        // (a body that is UTF-8 is checked as such once, not string by string as it is read;
        // one that is not is read as bytes, for the error that names where)
        Some(
            match std::str::from_utf8(&body) {
                Ok(text) => fhirsmith_next::json_deep::from_str::<Value>(text),
                Err(_) => fhirsmith_next::json_deep::from_slice::<Value>(&body),
            }
            .map_err(|error| super::negotiate::invalid_json(format!("Invalid JSON: {error}")))?,
        )
    };
    parameters_of(query, headers, body, operation)
}

/// `decode_parameters` of a body already read (None: an empty body).
pub(super) fn parameters_of(
    query: &[(String, String)],
    headers: &HeaderMap,
    body: Option<Value>,
    operation: &str,
) -> Result<Value, Error> {
    parameters_of_with_skipped(query, headers, body, operation, &[])
}

/// Like [`parameters_of`], preserving original top-level parameter indices when `tx-resource`
/// entries were deferred out of `body["parameter"]`.
pub(super) fn parameters_of_with_skipped(
    query: &[(String, String)],
    headers: &HeaderMap,
    body: Option<Value>,
    operation: &str,
    skipped_top: &[usize],
) -> Result<Value, Error> {
    let translate = operation == "translate";
    let batch = operation == "batch-validate-code";
    let batch_params_required = || {
        Error::new(
            400,
            "invalid",
            "$batch-validate-code requires a Parameters resource body",
        )
        .with_message_id("TX_BATCH_VALIDATE_PARAMETERS_REQUIRED")
        .into_issue()
    };
    let mut from_body = false;
    let mut payload = if let Some(body) = body {
        match body["resourceType"].as_str() {
            Some("Parameters") => {
                if batch && body.get("parameter").is_some_and(|p| !p.is_array()) {
                    return Err(batch_params_required());
                }
                // a parameter with a modifier extension: every operation refuses it (tx/tx.js);
                // the resources in the parameters are checked where they are used
                fhirsmith_next::modifiers::check_parameters_with_skipped(&body, skipped_top)?;
                // then the types of its values, and a withdrawn cache-id parameter (tx/tx.js)
                super::param_types::parameter_type_issue_with_skipped(&body, skipped_top)?;
                from_body = true;
                body
            }
            _ if batch => return Err(batch_params_required()),
            Some("ValueSet") if operation == "expand" => {
                parameters(vec![json!({"name":"valueSet","resource":body})])
            }
            Some(other) if operation != "expand" => {
                return Err(Error::new(
                    400,
                    "invalid",
                    format!("Wrong type for resource. Expected Parameters but found {other}"),
                )
                .with_message_id("Wrong_type_for_resource_expected")
                .into_issue());
            }
            _ => parameters(vec![]),
        }
    } else if batch {
        return Err(batch_params_required());
    } else {
        parameters(vec![])
    };
    if payload.get("parameter").is_none() {
        payload["parameter"] = json!([]);
    }
    let entries = payload["parameter"]
        .as_array_mut()
        .ok_or_else(|| Error::new(400, "invalid", "Expected a Parameters.parameter array"))?;
    let mut seen_props: Option<std::collections::HashSet<&str>> = None;
    for (name, value) in query {
        // a Parameters body is all of the operation's parameters: the query's are not read
        // (tx/workers/worker.js buildParameters and each worker's own reading)
        if name == "_format"
            || (from_body && operation != "cache-control" && !name.starts_with('_'))
        {
            continue;
        }
        if !translate && operation != "cache-control" && name == "property" {
            let seen = seen_props.get_or_insert_with(std::collections::HashSet::new);
            if !seen.insert(value.as_str()) {
                continue;
            }
        }
        entries.push(if translate {
            translate_query_parameter(name, value)?
        } else {
            query_parameter(name, value)?
        });
    }
    for (header_name, parameter_name) in [
        ("accept-language", "__Accept-Language"),
        ("content-language", "__Content-Language"),
    ] {
        // (an empty header is none: worker.js addHttpParams tests the value's truth)
        if let Some(value) = headers
            .get(header_name)
            .and_then(|v| v.to_str().ok())
            .filter(|v| !v.is_empty())
        {
            entries.push(json!({"name":parameter_name,"valueCode":value}));
        }
    }
    Ok(payload)
}

/// The HTTP languages of a request's parameters (`__Accept-Language` and
/// `__Content-Language`, from the headers or given as parameters) as FHIRsmith reads them:
/// an entry its parser cannot read is left out, and a value with none it can is the system
/// default language (tx/params.js readParams, `fromAcceptLanguage` with `skipUnreadable`;
/// `Registries::readable_http_languages`).
pub(super) fn read_http_languages(catalog: &Catalog, payload: &mut Value) {
    let Some(entries) = payload["parameter"].as_array_mut() else {
        return;
    };
    for entry in entries.iter_mut().filter(|entry| {
        matches!(
            entry["name"].as_str(),
            Some("__Accept-Language" | "__Content-Language")
        )
    }) {
        let Some(map) = entry.as_object_mut() else {
            continue;
        };
        for (key, value) in map.iter_mut() {
            if key.starts_with("value")
                && let Some(read) = value
                    .as_str()
                    .and_then(|v| catalog.readable_http_languages(v))
            {
                *value = Value::String(read);
            }
        }
    }
}

fn translate_query_parameter(name: &str, value: &str) -> Result<Value, Error> {
    Ok(match name {
        "conceptMap"
        | "coding"
        | "codeableConcept"
        | "sourceCoding"
        | "sourceCodeableConcept"
        | "targetCoding"
        | "targetCodeableConcept"
        | "dependency"
        | "tx-resource" => {
            return Err(Error::new(
                400,
                "invalid",
                format!("Parameter '{name}' requires a POST Parameters body"),
            ));
        }
        "source" | "target" | "targetsystem" | "targetSystem" | "sourceScope" | "targetScope"
        | "sourceSystem" => json!({"name":name,"valueUri":value}),
        "sourceCode" | "targetCode" | "targetcode" => json!({"name":name,"valueCode":value}),
        // reversed only for `true` (translate.js: rev === true || rev === 'true')
        "reverse" => json!({"name":name,"valueBoolean":value == "true"}),
        _ => return query_parameter(name, value),
    })
}

fn query_parameter(name: &str, value: &str) -> Result<Value, Error> {
    let malformed = || {
        Error::new(
            400,
            "invalid",
            format!("Invalid value for parameter '{name}'"),
        )
    };
    let result = match name {
        // tx/params.js: parseIntOrDefault(value, -1), what `parseInt` reads
        "offset" | "count" => json!({"name":name,"valueInteger":js_int(value).unwrap_or(-1)}),
        "limit" => {
            json!({"name":name,"valueInteger":value.parse::<i32>().map_err(|_| malformed())?})
        }
        "activeOnly"
        | "versionsMatch"
        | "includeDesignations"
        | "includeDefinition"
        | "excludeNested"
        | "excludeNotForUI"
        | "excludePostCoordinated"
        | "abstract"
        | "inferSystem"
        | "default-to-latest-version"
        | "valueset-membership-only"
        | "no-cache"
        | "diagnostics"
        | "incomplete-ok"
        | "_incomplete"
        | "lenient-display-validation"
        | "incomplete"
        | "sealed" => match value.parse::<bool>() {
            Ok(value) => json!({"name":name,"valueBoolean":value}),
            // FHIRsmith reads anything but `true` as false (and an unreadable `abstract`
            // not at all): parameter_policy::read_as_fhirsmith decides, from the string
            Err(_) => json!({"name":name,"valueString":value}),
        },
        "cache-id" => json!({"name":name,"valueId":value}),
        "url" | "system" => json!({"name":name,"valueUri":value}),
        "code" | "mode" | "displayLanguage" | "property" => json!({"name":name,"valueCode":value}),
        "system-version"
        | "check-system-version"
        | "force-system-version"
        | "default-valueset-version"
        | "force-valueset-version"
        | "check-valueset-version"
        | "default-canonical-version"
        | "useSupplement" => json!({"name":name,"valueCanonical":value}),
        _ => json!({"name":name,"valueString":value}),
    };
    Ok(result)
}

pub(super) fn explicit_parameter<'a>(parameters: &'a Value, name: &str) -> Option<&'a str> {
    param_entries(parameters)
        .iter()
        .find(|entry| fhirsmith_next::parameter_name(entry) == Some(name))
        .and_then(|entry| {
            entry
                .as_object()?
                .iter()
                .find_map(|(key, value)| key.starts_with("value").then(|| value.as_str()).flatten())
        })
}

/// The cache a request names, as FHIRsmith reads it (tx/workers/worker.js
/// setupAdditionalResources): the first `cache-id` parameter with a value (only a form body
/// can carry one: a Parameters body's or the query's is refused, `param_types`), else the
/// `x-cache-id` header (repeated headers are one value joined with ", ", as Node joins them).
/// A comma in the id is two cache-ids, which is refused (CACHE_ID_DUPLICATE).
pub(super) fn cache_id(parameters: &Value, headers: &HeaderMap) -> Result<Option<String>, Error> {
    let parameter = explicit_parameter(parameters, "cache-id").filter(|id| !id.is_empty());
    let id = match parameter {
        Some(id) => id.to_owned(),
        None => {
            let mut values = vec![];
            for value in headers.get_all(CACHE_HEADER) {
                values.push(
                    value
                        .to_str()
                        .map_err(|_| Error::new(400, "invalid", "Invalid cache-id header"))?,
                );
            }
            if values.is_empty() || values.iter().all(|v| v.is_empty()) {
                return Ok(None);
            }
            values.join(", ")
        }
    };
    if id.contains(',') {
        return Err(Error::duplicate_cache_id(&id));
    }
    if id.len() > 128 {
        return Err(Error::new(400, "invalid", "Invalid cache-id"));
    }
    Ok(Some(id))
}

pub(super) fn supplied_resources(payload: &Value) -> impl Iterator<Item = &Value> {
    let entries = param_entries(payload);
    entries
        .iter()
        .filter(|p| fhirsmith_next::parameter_name(p) == Some("tx-resource"))
        .chain(entries.iter().filter(|p| {
            matches!(
                fhirsmith_next::parameter_name(p),
                Some("valueSet" | "codeSystem")
            )
        }))
        .filter_map(|p| {
            p.get("resource").filter(|resource| {
                resource["resourceType"] == "ConceptMap"
                    || matches!(
                        resource["resourceType"].as_str(),
                        Some("ValueSet" | "CodeSystem")
                    ) && resource["url"].as_str().is_some_and(|url| !url.is_empty())
            })
        })
}

/// The resources a request supplies to its session (`supplied_resources`, in that order;
/// in a batch, then each entry's), each `movable` when it is a `tx-resource`, which the
/// request drops once the session has it (`remove_transport_params`), or the request's own
/// `valueSet`, which it then reads through a placeholder (`session::Upload::slot`).
/// A placeholder (`uploads::decode`) is given as the resource it names (`known`), and an
/// upload read with its digest (`uploads::prepare`) with that digest and its text.
pub(super) fn supplied_uploads<'a>(
    payload: &'a mut Value,
    batch: bool,
    uploads: &'a super::uploads::Uploads,
) -> Vec<crate::session::Upload<'a>> {
    let known = uploads.known.as_slice();
    type Found<'a> = Vec<((usize, usize, usize), crate::session::Upload<'a>)>;
    // (the entry's position, 0 for the request's own; 0 a tx-resource, 1 another; position)
    fn add<'a>(
        entry: &'a mut Value,
        group: usize,
        position: usize,
        upload_ord: Option<usize>,
        found: &mut Found<'a>,
        known: &'a [super::uploads::Known],
        uploads: &'a super::uploads::Uploads,
    ) {
        let order = match fhirsmith_next::parameter_name(entry) {
            Some("tx-resource") => 0,
            Some("valueSet" | "codeSystem") => 1,
            _ => return,
        };
        let slot = group == 0 && fhirsmith_next::parameter_name(entry) == Some("valueSet");
        let placeholder = ((order == 0 || slot) && group == 0)
            .then(|| fhirsmith_next::placeholder_number(&entry["resource"]))
            .flatten()
            .and_then(|n| known.get(n));
        let read = upload_ord.and_then(|ord| uploads.read_at(ord, &entry["resource"]));
        let Some(resource) = entry.get_mut("resource") else {
            return;
        };
        if let Some(k) = placeholder {
            found.push((
                (group, order, position),
                crate::session::Upload {
                    resource,
                    movable: true,
                    known: Some((&*k.index, k.merged)),
                    slot: false,
                    read: None,
                },
            ));
        } else if resource["resourceType"] == "ConceptMap"
            || matches!(
                resource["resourceType"].as_str(),
                Some("ValueSet" | "CodeSystem")
            ) && resource["url"].as_str().is_some_and(|url| !url.is_empty())
        {
            found.push((
                (group, order, position),
                crate::session::Upload {
                    resource,
                    movable: order == 0 || slot,
                    known: None,
                    slot,
                    read,
                },
            ));
        }
    }
    let mut found: Found = Vec::new();
    let Some(entries) = payload.get_mut("parameter").and_then(Value::as_array_mut) else {
        return Vec::new();
    };
    let mut upload_ord = 0usize;
    for (position, entry) in entries.iter_mut().enumerate() {
        if batch
            && fhirsmith_next::parameter_name(entry) == Some("validation")
            && entry["resource"]["resourceType"] == "Parameters"
        {
            if let Some(inner) = entry
                .get_mut("resource")
                .and_then(|r| r.get_mut("parameter"))
                .and_then(Value::as_array_mut)
            {
                for (n, nested) in inner.iter_mut().enumerate() {
                    add(nested, position + 1, n, None, &mut found, known, uploads);
                }
            }
        } else {
            let my_upload_ord = super::uploads::is_upload_entry(entry).then(|| {
                let ord = upload_ord;
                upload_ord += 1;
                ord
            });
            add(
                entry,
                0,
                position,
                my_upload_ord,
                &mut found,
                known,
                uploads,
            );
        }
    }
    found.sort_by_key(|(key, _)| *key);
    found.into_iter().map(|(_, upload)| upload).collect()
}

pub(super) fn remove_transport_params(payload: &mut Value, remove_resources: bool) {
    if let Some(entries) = payload.get_mut("parameter").and_then(Value::as_array_mut) {
        entries.retain(|p| {
            fhirsmith_next::parameter_name(p) != Some("cache-id")
                && (!remove_resources || fhirsmith_next::parameter_name(p) != Some("tx-resource"))
        });
    }
}

/// `parseInt(text, 10)`: leading space, a sign and the digits there are; none is NaN.
pub(super) fn js_int(text: &str) -> Option<i32> {
    let t = text.trim_start();
    let (sign, t) = match t.as_bytes().first() {
        Some(b'-') => (-1i64, &t[1..]),
        Some(b'+') => (1, &t[1..]),
        _ => (1, t),
    };
    let digits: String = t.chars().take_while(char::is_ascii_digit).collect();
    if digits.is_empty() {
        return None;
    }
    let n = digits
        .parse::<i64>()
        .unwrap_or(i64::MAX)
        .saturating_mul(sign);
    Some(n.clamp(i32::MIN as i64, i32::MAX as i64) as i32)
}

/// `$expand` reads `count` and `offset` as tx/params.js does (parseIntOrDefault, -1 for
/// none): a negative or unreadable one is as if it were not there.
/// In R4 a readable one of another type is read as the integer it gives ("3", 3.5: 3),
/// and echoed as that integer (expand.js addParamInt); R5 refuses another type
/// (parameter_policy::validate).
pub(super) fn read_paging_as_fhirsmith(payload: &mut Value, r4: bool) {
    let Some(entries) = payload["parameter"].as_array_mut() else {
        return;
    };
    entries.retain_mut(|entry| {
        let name = fhirsmith_next::parameter_name(entry).unwrap_or_default();
        if !matches!(name, "count" | "offset") {
            return true;
        }
        let value = entry.as_object().and_then(|e| {
            e.iter()
                .find(|(k, _)| k.starts_with("value"))
                .map(|(_, v)| v)
        });
        let n = match value {
            Some(Value::Number(n)) => n
                .as_i64()
                .map(|n| n.clamp(i32::MIN as i64, i32::MAX as i64) as i32)
                .or_else(|| {
                    // JSON `-0` parses as `f64(-0.0)` in serde_json; in JS `JSON.parse("-0") === 0`
                    // and `-0` is an integer token (`-0` has no decimal point or exponent).
                    (n.as_f64().is_some_and(|f| f == 0.0 && f.is_sign_negative())
                        && n.to_string() == "-0.0")
                        .then_some(0)
                })
                .or_else(|| r4.then(|| js_int(&n.to_string())).flatten()),
            Some(Value::String(text)) if r4 => js_int(text),
            _ => None,
        };
        if !r4 && n.is_none() {
            // Leave invalid R5 types (e.g. JSON float or string) intact so
            // parameter_policy::validate_supplied rejects them with 400.
            return true;
        }
        let n = n.unwrap_or(-1);
        if n >= 0 {
            if !entry["valueInteger"].is_i64() {
                *entry = json!({"name": name, "valueInteger": n});
            }
            return true;
        }
        if name == "offset" {
            return false;
        }
        *entry = json!({"name": "count", "valueInteger": -1});
        true
    });
}
