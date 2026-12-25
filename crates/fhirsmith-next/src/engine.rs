//! Resolve once, then use the same composition predicates for expansion and validation.
use crate::{TxError, View};
use serde::{Serialize, Serializer, ser::SerializeMap};
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
mod answer;
pub(crate) mod closure;
mod compare;
mod compose;
mod expand;
mod lookup;
mod messages;
mod stored_expansion;
mod subsumes;
mod translate;
pub use translate::INSTANCE as TRANSLATE_INSTANCE;
mod validate;
/// Whether `$validate-code` parameters name something to validate (validate.js
/// extractCodedValue).
pub fn has_validation_input(kind: &str, params: &serde_json::Value) -> bool {
    validate::has_input(kind, params)
}

/// Localise an English message tagged with `id` according to an HTTP `Accept-Language` header.
pub fn localise_message(accept_language: Option<&str>, id: &str, english: &str) -> String {
    accept_language
        .and_then(|header| messages::localise_header(header, id, english))
        .unwrap_or_else(|| english.to_owned())
}
/// Whether this server's translations hold the message `id` (the message ids of
/// `data/fhirsmith-messages.json`; a terminology file may only name those).
pub fn message_known(id: &str) -> bool {
    messages::has_message(id)
}

/// The message `id` with `params` filling `{0}`, `{1}`, ... in the request's HTTP languages
/// (an Accept-Language value; English where none has it). None: no such message.
pub fn translate_message(
    http_languages: Option<&str>,
    id: &str,
    params: &[&str],
) -> Option<String> {
    messages::translate(http_languages, id, params)
}

/// The messages whose English template is `text` with each place written as one of `names` in
/// braces (`Code '{code}' is not in the value set`): (id, the names in place order).
pub fn messages_reading(text: &str, names: &[&str]) -> Vec<(String, Vec<String>)> {
    messages::messages_reading(text, names)
}
mod wire;
use answer::Answer;
use compose::*;
use wire::*;

type Tx<T> = Result<T, TxError>;

fn invalid(message: impl Into<String>) -> TxError {
    TxError::new(400, "invalid", message)
}
fn unsupported(message: impl Into<String>) -> TxError {
    TxError::new(422, "not-supported", message)
}
fn missing(message: impl Into<String>) -> TxError {
    TxError::new(404, "not-found", message)
}

/// Port of upstream `tx/library/canonical-resource.js` `checkContained`:
/// only `ValueSet` resources contained inside a `ValueSet` (without nested `contained`)
/// are supported. Any other contained resource (e.g. a contained `CodeSystem`) is rejected
/// with HTTP 400 `not-supported` (`CONTAINED_RESOURCE_NOT_SUPPORTED`).
fn check_contained(r: &Value) -> Tx<()> {
    let Some(r_type) = field(r, "resourceType") else {
        return Ok(());
    };
    if !matches!(r_type, "ValueSet" | "CodeSystem" | "ConceptMap") {
        return Ok(());
    }
    let Some(contained) = r.get("contained").filter(|v| !v.is_null()) else {
        return Ok(());
    };
    let mut which = r_type.to_owned();
    if let Some(id) = field(r, "id") {
        which.push('/');
        which.push_str(id);
    }
    if let Some(url) = field(r, "url") {
        which.push_str(" (");
        which.push_str(url);
        which.push(')');
    }
    let Some(items) = contained.as_array() else {
        return Err(TxError::new(
            400,
            "structure",
            format!("{which}: contained must be an array"),
        )
        .with_terminology("invalid-data", "CONTAINED_RESOURCE_NOT_SUPPORTED")
        .with_expression(format!("{r_type}.contained")));
    };
    for (i, c) in items.iter().enumerate() {
        let ct = c.as_object().and_then(|_| field(c, "resourceType"));
        let problem = if r_type != "ValueSet" {
            let what = ct.unwrap_or("resource");
            Some(format!(
                "{which} contains a {what}: this server only supports ValueSets contained in a ValueSet"
            ))
        } else if ct != Some("ValueSet") {
            let what = ct.unwrap_or("resource with no resourceType");
            Some(format!(
                "{which} contains a {what}: this server only supports ValueSets contained in a ValueSet"
            ))
        } else if c
            .get("contained")
            .and_then(Value::as_array)
            .is_some_and(|nested| !nested.is_empty())
        {
            let suffix = field(c, "id")
                .map(|id| format!(" #{id}"))
                .unwrap_or_default();
            Some(format!(
                "{which}: the contained ValueSet{suffix} itself contains resources, which is not allowed"
            ))
        } else {
            None
        };
        if let Some(problem) = problem {
            return Err(TxError::new(400, "not-supported", problem)
                .with_terminology("not-supported", "CONTAINED_RESOURCE_NOT_SUPPORTED")
                .with_expression(format!("{r_type}.contained[{i}]")));
        }
    }
    Ok(())
}

/// Validate a single resource for concept/expansion nesting depth and unsupported `contained`
/// resources (`tx/workers/worker.js` `wrapRawResourceAsync`).
pub fn check_supplied_resource_shape(resource: &Value) -> Tx<()> {
    if let Some(message) = crate::parameter_policy::nesting_refusal_at(resource, None) {
        return Err(TxError::new(400, "structure", message)
            .with_terminology("invalid-data", "")
            .with_diagnostics());
    }
    check_contained(resource)
}

/// Validate all supplied resources across a `$batch-validate-code` Parameters payload for
/// Pass 1 (`frontLoadBatch`, `tx/workers/batch-validate.js:260` -> `collectSuppliedResources`):
/// `tx-resource` unconditionally, plus `valueSet`/`codeSystem` carrying a `url`, across top-level
/// and nested `validation` Parameters, before mutating an unsealed session cache.
pub fn check_batch_frontload_resources<'a>(
    params: &'a Value,
    resolve: impl Fn(&'a Value) -> Option<&'a Value>,
) -> Tx<()> {
    fn check_entries<'a>(
        params: &'a Value,
        batch: bool,
        resolve: &impl Fn(&'a Value) -> Option<&'a Value>,
    ) -> Tx<()> {
        for entry in list(params, "parameter") {
            let name = field(entry, "name");
            if let Some(raw) = entry.get("resource") {
                if name == Some("tx-resource") {
                    check_supplied_resource_shape(resolve(raw).unwrap_or(raw))?;
                } else if matches!(name, Some("valueSet" | "codeSystem")) {
                    let res = resolve(raw).unwrap_or(raw);
                    if field(res, "url").is_some_and(|u| !u.is_empty()) {
                        check_supplied_resource_shape(res)?;
                    }
                } else if batch && name == Some("validation") {
                    check_entries(raw, false, resolve)?;
                }
            }
        }
        Ok(())
    }
    check_entries(params, true, &resolve)
}

fn check_nesting_in_params(view: &View, params: &Value, operation: &str, batch: bool) -> Tx<()> {
    for entry in list(params, "parameter") {
        let name = field(entry, "name");
        if matches!(
            name,
            Some("tx-resource" | "codeSystem" | "valueSet" | "left" | "right")
        ) && let Some(r) = entry.get("resource")
            && let Some(message) = crate::parameter_policy::nesting_refusal_at(
                view.supplied_resource(r),
                view.supplied_packed_depth(r),
            )
        {
            let error =
                TxError::new(400, "structure", message).with_terminology("invalid-data", "");
            return Err(if operation == "subsumes" {
                error
            } else {
                error.with_diagnostics()
            });
        } else if batch
            && name == Some("validation")
            && let Some(sub) = entry.get("resource")
        {
            check_nesting_in_params(view, sub, operation, false)?;
        }
    }
    Ok(())
}

fn check_contained_in_params(view: &View, params: &Value, batch: bool) -> Tx<()> {
    for entry in list(params, "parameter") {
        let name = field(entry, "name");
        if matches!(
            name,
            Some("tx-resource" | "codeSystem" | "valueSet" | "conceptMap" | "left" | "right")
        ) && let Some(r) = entry.get("resource")
        {
            check_contained(view.supplied_resource(r))?;
        } else if batch
            && name == Some("validation")
            && let Some(sub) = entry.get("resource")
        {
            check_contained_in_params(view, sub, false)?;
        }
    }
    Ok(())
}

/// FHIRsmith's message for a code a code system does not have, and its message id
/// (tx/workers/worker.js `Unknown_Code_in_VersionSCT`, `SCTVersion`): the version named when
/// there is one, and for SNOMED CT always, with the edition's name.
fn unknown_code_message(code: &str, system: &str, version: &str) -> (String, &'static str) {
    let mut message = format!("Unknown code '{code}' in the CodeSystem '{system}'");
    if system == crate::edition::SCT {
        let edition = if version.is_empty() {
            ""
        } else {
            sct_edition_name(version)
        };
        message.push_str(&format!(" version '{version}' ({edition})"));
        (message, "Unknown_Code_in_Version_SCT")
    } else if !version.is_empty() {
        message.push_str(&format!(" version '{version}'"));
        (message, "Unknown_Code_in_Version")
    } else {
        (message, "Unknown_Code_in")
    }
}

/// The SNOMED CT edition a version URI names (worker.js `SCTVersion`).
fn sct_edition_name(version: &str) -> &'static str {
    crate::edition::snomed_edition_name(version.split('/').nth(4).unwrap_or_default())
        .unwrap_or("unknown")
}

pub fn execute(view: &View, resource_type: &str, operation: &str, params: &Value) -> Tx<Value> {
    execute_release(
        crate::release::Release::R4,
        view,
        resource_type,
        operation,
        params,
    )
}

/// Rewrites a request to what FHIRsmith reads from it, in place. See
/// `parameter_policy::read_as_fhirsmith`.
pub fn read_as_fhirsmith(params: &mut Value) -> Tx<()> {
    crate::parameter_policy::read_as_fhirsmith(params).map_err(|mut err| {
        messages::localise_error(&mut err, params);
        err
    })
}

/// Whether validating against the value set named `url` may need a costly set evaluation:
/// an installed value set that does (`Catalog::costly_value_set`), or an implicit SNOMED CT
/// value set whose ECL is more than one concept or its descendants (`?fhir_vs=ecl/`).
pub fn costly_value_set(catalog: &crate::Catalog, url: &str) -> bool {
    catalog.costly_value_set(url) || compose::costly_implicit(catalog, url)
}

pub fn execute_release(
    release: crate::release::Release,
    view: &View,
    resource_type: &str,
    operation: &str,
    params: &Value,
) -> Tx<Value> {
    execute_inner(release, view, resource_type, operation, params, None).map(Answer::into_value)
}

/// A wire response: an answer already written as JSON text (`text`; `resource` is then
/// null), or a resource, whose plain expansion's contains rows can be streamed directly.
#[doc(hidden)]
pub struct WireResponse {
    pub resource: Value,
    flat: Option<expand::FlatPage>,
    text: Option<Box<serde_json::value::RawValue>>,
}

impl Serialize for WireResponse {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        if let Some(text) = &self.text {
            return text.serialize(serializer);
        }
        let Some(flat) = &self.flat else {
            return self.resource.serialize(serializer);
        };
        let resource = self
            .resource
            .as_object()
            .expect("flat expansion is a resource");
        let mut root = serializer.serialize_map(Some(resource.len()))?;
        for (key, value) in resource {
            if key == "expansion" {
                root.serialize_entry(key, &WireExpansion { value, flat })?;
            } else {
                root.serialize_entry(key, value)?;
            }
        }
        root.end()
    }
}

struct WireExpansion<'a> {
    value: &'a Value,
    flat: &'a expand::FlatPage,
}

impl Serialize for WireExpansion<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let expansion = self.value.as_object().expect("flat expansion is an object");
        let mut map = serializer.serialize_map(Some(expansion.len()))?;
        for (key, value) in expansion {
            if key == "contains" {
                map.serialize_entry(key, self.flat)?;
            } else {
                map.serialize_entry(key, value)?;
            }
        }
        map.end()
    }
}

#[doc(hidden)]
pub fn execute_release_wire(
    release: crate::release::Release,
    view: &View,
    resource_type: &str,
    operation: &str,
    params: &Value,
    allow_flat: bool,
) -> Tx<WireResponse> {
    // (a written answer is read back where the caller changes or summarises the resource)
    let wire = allow_flat && !crate::trace::active();
    let mut flat = None;
    let answer = execute_inner(
        release,
        view,
        resource_type,
        operation,
        params,
        wire.then_some(&mut flat),
    )?;
    Ok(match answer {
        Answer::Text(text) if wire => WireResponse {
            resource: Value::Null,
            flat,
            text: Some(text),
        },
        answer => WireResponse {
            resource: answer.into_value(),
            flat,
            text: None,
        },
    })
}

fn execute_inner(
    release: crate::release::Release,
    view: &View,
    resource_type: &str,
    operation: &str,
    params: &Value,
    flat: Option<&mut Option<expand::FlatPage>>,
) -> Tx<Answer> {
    execute_inner_body(release, view, resource_type, operation, params, flat).map_err(|mut err| {
        messages::localise_error(&mut err, params);
        err
    })
}

fn execute_inner_body(
    release: crate::release::Release,
    view: &View,
    resource_type: &str,
    operation: &str,
    params: &Value,
    flat: Option<&mut Option<expand::FlatPage>>,
) -> Tx<Answer> {
    let mut bound;
    let view = if release == view.release {
        view
    } else {
        bound = view.clone();
        bound.release = release;
        &bound
    };
    let operation = operation.trim_start_matches('$');
    // Refuse inline CodeSystems that this server supports itself (`05a916c9`,
    // `TerminologyWorker.refuseSpecialCodeSystem`), before parsing/indexing or running.
    // For `$batch-validate-code`, sessionless and sealed-cache batches evaluate these checks
    // per-entry inside `batch()` (matching `tx/workers/batch-validate.js`), while unsealed
    // session front-loading runs them at HTTP dispatch before mutating the session cache.
    if operation != "batch-validate-code" {
        view.catalog()
            .refuse_special_in_params(params, false, |r| Some(view.supplied_resource(r)))?;
    }
    // (the request's parameter names, read once while the operation reads it)
    let _names = names_read(params);
    let wildcard;
    // (a request that names no language has nothing to cut: no copy of the view)
    let view = if operation.contains("validate") || !view.names_languages() {
        view
    } else {
        wildcard = view.with_implicit_wildcard();
        &wildcard
    };
    // a supplied resource nested too deeply is refused as it is read (FHIRsmith's CodeSystem
    // and ValueSet constructors); for `$batch-validate-code`, checked per-entry in `batch()`.
    if operation != "batch-validate-code" {
        check_nesting_in_params(view, params, operation, false)?;
        check_contained_in_params(view, params, false)?;
    }
    if operation == "validate-code" && matches!(resource_type, "ValueSet" | "CodeSystem") {
        // FHIRsmith looks for the value set before the code (tx/workers/validate.js
        // handleValueSetInner)
        if resource_type == "ValueSet"
            && arg(params, "url").is_none()
            && resource(params, "valueSet").is_none()
        {
            return Err(invalid(
                "No ValueSet specified - provide url parameter or valueSet resource",
            )
            .into_issue());
        }
        // a value set is resolved before the code is looked for (validate_request)
        if resource_type == "CodeSystem" {
            validate::require_input(resource_type, params)?;
        }
    }
    crate::parameter_policy::validate_supplied(
        release,
        view.parity(),
        resource_type,
        operation,
        params,
        |r| {
            view.supplied_resource(r)["resourceType"]
                .as_str()
                .map(str::to_owned)
        },
        |tag| view.display_language_problem(tag).is_some(),
    )?;
    let mut normalized_params = None;
    let params = if release == crate::release::Release::R3
        && list(params, "parameter")
            .iter()
            .any(|p| p.get("resource").is_some_and(Value::is_object))
    {
        let mut copy = params.clone();
        if crate::release::parameters_to_r5(&mut copy, crate::release::Release::R3) {
            normalized_params = Some(copy);
        }
        normalized_params.as_ref().unwrap_or(params)
    } else {
        params
    };
    let answer = match (resource_type, operation) {
        ("ConceptMap", "translate") => translate::run(view, params).map(Answer::Value),
        ("ValueSet", "expand") => expand::expand(view, params, flat).map(Answer::Value),
        ("ValueSet", "compare") => compare::run(view, params).map(Answer::Value),
        ("CodeSystem", "subsumes") => subsumes::run(view, params),
        ("CodeSystem", "lookup") => lookup::lookup(view, params),
        ("ValueSet" | "CodeSystem", "validate-code") => {
            validate::validate(&view.for_validation(), resource_type, params)
        }
        ("ValueSet" | "CodeSystem", "batch-validate-code") => batch(view, resource_type, params),
        _ => Err(unsupported(format!(
            "Unknown operation {resource_type}/{operation}"
        ))),
    }?;
    if release == crate::release::Release::R3 {
        let converted = match answer {
            Answer::Value(mut v) => {
                crate::release::resource_from_r5(&mut v, crate::release::Release::R3);
                Answer::Value(v)
            }
            Answer::Text(raw) if raw.get().contains("\"valueCanonical\"") => {
                let mut v: Value = serde_json::from_str(raw.get()).expect("an answer is JSON");
                crate::release::resource_from_r5(&mut v, crate::release::Release::R3);
                Answer::Value(v)
            }
            other => other,
        };
        return Ok(converted);
    }
    Ok(answer)
}

fn check_batch_resources(view: &View, globals: &[&Value]) -> Tx<()> {
    for g in globals {
        if let Some(raw) = g.get("resource") {
            let res = view.supplied_resource(raw);
            view.catalog().refuse_special_code_system(
                res["resourceType"].as_str().unwrap_or(""),
                res.get("url").and_then(Value::as_str),
                res.get("version").and_then(Value::as_str),
            )?;
            if let Some(message) =
                crate::parameter_policy::nesting_refusal_at(res, view.supplied_packed_depth(raw))
            {
                return Err(TxError::new(400, "structure", message)
                    .with_terminology("invalid-data", "")
                    .with_diagnostics());
            }
            check_contained(res)?;
        }
    }
    Ok(())
}

fn batch(view: &View, kind: &str, params: &Value) -> Tx<Answer> {
    // Plain code entries cannot ask for display verification, localization,
    // abstract filtering or ValueSet membership. Avoid hydrating lookup-only
    // relationships and designations for their prefetch.
    let code_only = kind == "CodeSystem"
        && list(params, "parameter")
            .iter()
            .all(|parameter| match field(parameter, "name") {
                Some("validation") => list(&parameter["resource"], "parameter").iter().all(|p| {
                    matches!(
                        field(p, "name"),
                        Some("code" | "system" | "url" | "version")
                    )
                }),
                Some("system" | "url" | "version") => true,
                _ => false,
            });
    // The envelope can contain thousands of validation entries. Bind its defaults
    // once so a missing default doesn't scan the whole batch for each coding.
    let target_url = arg(params, "url");
    let global_vs = target_url.is_some() || arg(params, "valueSet").is_some();
    let global_system = string(params, "system");
    let global_version = string(params, "version");
    let cs_entries = kind == "CodeSystem"
        || (!global_vs
            && values(params, "validation")
                .all(|p| arg(p, "url").is_none() && arg(p, "valueSet").is_none()));
    let entries_view = view.for_batch_entries();
    let batch_view = if cs_entries {
        entries_view.for_code_system_batch(code_only)
    } else {
        entries_view.for_value_set_batch()
    };
    let view = &batch_view;
    let common = [
        "tx-resource",
        "url",
        "lenient-display-validation",
        "__Accept-Language",
        "__Content-Language",
    ];
    let (resources, globals): (Vec<_>, Vec<_>) = list(params, "parameter")
        .iter()
        .filter(|p| {
            let name = field(p, "name").unwrap_or("");
            common.contains(&name)
                || if kind == "ValueSet" {
                    name == "valueSet"
                } else {
                    ["version", "system", "codeSystem"].contains(&name)
                }
        })
        .partition(|g| g["name"] == "tx-resource");
    // Shared resources are checked only on the first well-formed entry. Return
    // any refusal inside each entry and leave an empty batch successful.
    let shared = std::cell::LazyCell::new(|| check_batch_resources(view, &resources));
    // Warm raw edition rows only. Entry-local bindings and display choices
    // are applied during validation, including for duplicate codings.
    let mut groups: HashMap<(String, Option<String>), HashSet<String>> = HashMap::new();
    let mut prefetched_keys = 0usize;
    for entry in values(params, "validation") {
        view.check()?;
        if prefetched_keys >= 2048 {
            break;
        }
        let route_cs = kind == "CodeSystem"
            || (!global_vs && arg(entry, "url").is_none() && arg(entry, "valueSet").is_none());
        let system_default = string(entry, "system").or(global_system).or_else(|| {
            route_cs
                .then(|| string(entry, "url").or_else(|| target_url.and_then(Value::as_str)))
                .flatten()
        });
        let version_default = string(entry, "systemVersion").or_else(|| {
            route_cs
                .then(|| string(entry, "version").or(global_version))
                .flatten()
        });
        // the entry's own version rules for a system (`system|version`), which choose its
        // edition as `View::version` does: forced, else the coding's, else the default
        let hint = |name: &'static str, system: &str| -> Option<&Value> {
            values(entry, name).find(|v| {
                v.as_str()
                    .and_then(|v| v.strip_prefix(system))
                    .is_some_and(|rest| rest.starts_with('|'))
            })
        };
        let hint = |name: &'static str, system: &str| {
            hint(name, system)
                .and_then(Value::as_str)
                .map(|v| &v[system.len() + 1..])
        };
        let mut add = |code: Option<&str>, system: Option<&str>, version: Option<&str>| {
            if prefetched_keys < 2048
                && let (Some(c), Some(s)) = (code, system.or(system_default))
            {
                let version = hint("force-system-version", s)
                    .or(version)
                    .or(version_default)
                    .or_else(|| hint("system-version", s));
                let fresh = groups
                    .entry((s.into(), version.map(str::to_owned)))
                    .or_default()
                    .insert(c.into());
                prefetched_keys += usize::from(fresh);
            }
        };
        add(string(entry, "code"), None, None);
        for coding in arg(entry, "coding").into_iter().chain(
            arg(entry, "codeableConcept")
                .into_iter()
                .flat_map(|v| list(v, "coding")),
        ) {
            add(
                field(coding, "code"),
                field(coding, "system"),
                field(coding, "version"),
            );
        }
    }
    for ((system, version), codes) in groups {
        for chunk in codes.into_iter().collect::<Vec<_>>().chunks(256) {
            view.check()?;
            // Unknown systems stay entry-specific. A locally uploaded edition
            // might exist in that entry alone.
            if view.version(&system, version.as_deref()).is_ok() {
                view.prefetch(&system, version.as_deref(), chunk)?
            }
        }
    }
    let mut targets = validate::BatchTargets::default();
    let mut output = vec![];
    for entry in list(params, "parameter")
        .iter()
        .filter(|p| p["name"] == "validation")
    {
        view.check()?;
        let nested = entry.get("resource");
        if nested.and_then(|r| r["resourceType"].as_str()) != Some("Parameters")
            || nested
                .and_then(|r| r.get("parameter"))
                .is_some_and(|p| !p.is_array())
        {
            return Err(TxError::new(
                400,
                "invalid",
                "Each validation entry must carry a Parameters resource",
            )
            .with_terminology(
                "invalid-data",
                "TX_BATCH_VALIDATE_ENTRY_PARAMETERS_REQUIRED",
            ));
        }
        let nested = nested.expect("checked resourceType == Parameters");
        let mut run = || -> Tx<Answer> {
            shared.as_ref().map_err(Clone::clone)?;
            let local = list(nested, "parameter");
            let mut inherited: Vec<_> = globals
                .iter()
                .filter(|g| !local.iter().any(|p| p["name"] == g["name"]))
                .map(|g| (*g).clone())
                .collect();
            let merged;
            let bound = if inherited.is_empty() {
                nested
            } else {
                inherited.extend_from_slice(local);
                merged = parameters(inherited);
                &merged
            };
            view.catalog()
                .refuse_special_in_params(bound, false, |r| Some(view.supplied_resource(r)))?;
            check_nesting_in_params(view, bound, "validate-code", false)?;
            check_contained_in_params(view, bound, false)?;
            let route = if kind == "ValueSet"
                && (arg(bound, "valueSet").is_some() || arg(bound, "url").is_some())
            {
                "ValueSet"
            } else {
                "CodeSystem"
            };
            if route == "CodeSystem" {
                validate::require_input(route, bound)?;
            }
            crate::parameter_policy::validate_supplied(
                view.release,
                view.parity(),
                route,
                "validate-code",
                bound,
                |r| {
                    view.supplied_resource(r)["resourceType"]
                        .as_str()
                        .map(str::to_owned)
                },
                |tag| view.display_language_problem(tag).is_some(),
            )?;
            targets.validate(view, route, bound, local)
        };
        let resource = match run() {
            Ok(answer) => answer.into_res(),
            Err(e) if e.status >= 500 => return Err(e),
            Err(e) => answer::Res::Json(std::borrow::Cow::Owned(e.outcome())),
        };
        output.push(answer::Param::resource("validation", resource));
    }
    // batch-validate.js answers with the list, empty or not
    Ok(Answer::Text(
        answer::Params {
            parameter: output,
            keep_empty: true,
        }
        .text(),
    ))
}

#[cfg(test)]
mod case_display_tests;
#[cfg(test)]
mod parity_tests;
#[cfg(test)]
mod tests;
