//! Request-level `$validate-code` orchestration, typed `Diagnostic` accumulation,
//! CodeableConcept aggregation, ConceptMap cross-coding checks, and boundary rendering.
use super::diagnostic::{
    Diagnostic, Severity, coding_not_checked, downgrade_unknown_system_for_matched_cc, has_error,
    has_unknown_code_in_version, localise_diagnostics, localise_summary_messages,
    resolve_result_validity,
};
use super::display::lenient_display;
use super::inspect::{
    Checked, CheckedCoding, any_include, includes_pin_a_version, inspect,
    might_include_unavailable_coding, outside_membership, piped_system, unknown_system_diagnostic,
    vs_implied_version,
};
use super::{check_display_language, coding, missing_input, require_input, system};
use crate::engine::answer::{Answer, Param, Params, Res};
use crate::engine::compose::{
    AcceptsMemo, Clause, Definition, Key, Node, NodeId, definition, root,
    same_url_supplement_issues, value_set_display_language, ver,
};
use crate::engine::wire::{
    arg, field, flag, list, parameters, part, resource, standards_status, string,
};
use crate::engine::{Tx, TxError, View, invalid};
use serde_json::{Value, json};
use std::borrow::Cow;
use std::cell::OnceCell;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

type Compiled = (Definition, Rc<Node>);

struct BatchTarget {
    view: View,
    compiled: OnceCell<Compiled>,
}

/// At most two ValueSet targets plus the last reusable CodeSystem view for one batch.
/// Borrow the local parameter from the original request, never from the temporary merged Parameters.
#[derive(Default)]
pub(in crate::engine) struct BatchTargets<'a> {
    inherited: Option<Box<BatchTarget>>,
    local: Option<(&'a Value, Box<BatchTarget>)>,
    cs_view: Option<(Vec<Value>, View)>,
}

/// Whether a `$batch-validate-code` entry parameter can change `View` bindings
/// (mirrors `View::with_params_inner`).
fn is_view_param(name: &str) -> bool {
    matches!(
        name,
        "includeDesignations"
            | "property"
            | "designation"
            | "useSupplement"
            | "system-version"
            | "force-system-version"
            | "check-system-version"
            | "default-valueset-version"
            | "force-valueset-version"
            | "check-valueset-version"
            | "displayLanguage"
            | "__Accept-Language"
            | "__Content-Language"
    )
}

impl<'a> BatchTargets<'a> {
    pub(in crate::engine) fn validate(
        &mut self,
        view: &View,
        kind: &str,
        bound: &Value,
        local: &'a [Value],
    ) -> Tx<Answer> {
        let independent = || validate(&view.with_batch_entry(bound), kind, bound);
        if kind != "ValueSet" {
            let params = list(bound, "parameter");
            if params.iter().any(|p| {
                matches!(
                    field(p, "name"),
                    Some("tx-resource" | "valueSet" | "codeSystem")
                ) && p.get("resource").is_some()
            }) {
                return independent();
            }
            let view_key_matches = self.cs_view.as_ref().is_some_and(|(prev, _)| {
                let mut cur = params
                    .iter()
                    .filter(|p| field(p, "name").is_some_and(is_view_param));
                let mut prev_it = prev.iter();
                loop {
                    match (cur.next(), prev_it.next()) {
                        (Some(a), Some(b)) if a == b => {}
                        (None, None) => return true,
                        _ => return false,
                    }
                }
            });
            if !view_key_matches {
                let key: Vec<Value> = params
                    .iter()
                    .filter(|p| field(p, "name").is_some_and(is_view_param))
                    .cloned()
                    .collect();
                self.cs_view = Some((key, view.with_batch_entry(bound)));
            }
            let cached = &self.cs_view.as_ref().expect("set above").1;
            return validate(cached, kind, bound);
        }
        // Any other option (language, version rule, supplement, tx-resource,
        // duplicate target, etc.) gets an independent view and compilation.
        let mut key = None;
        for param in local {
            match field(param, "name") {
                Some(
                    "code" | "system" | "systemVersion" | "coding" | "codeableConcept" | "display",
                ) => {}
                Some("valueSet" | "url") if key.is_none() => key = Some(param),
                _ => return independent(),
            }
        }
        let bind = || {
            Box::new(BatchTarget {
                view: view.with_batch_entry(bound),
                compiled: OnceCell::new(),
            })
        };
        let target = if let Some(key) = key {
            // Compare the whole parameter. Canonical URL and version alone do
            // not identify an inline definition.
            if self.local.as_ref().is_some_and(|(prev, _)| *prev != key) {
                self.local = None;
            }
            &self.local.get_or_insert_with(|| (key, bind())).1
        } else {
            self.inherited.get_or_insert_with(bind)
        };
        validate_entry(&target.view, kind, bound, Some(&target.compiled))
    }
}

pub(in crate::engine) fn validate(view: &View, kind: &str, p: &Value) -> Tx<Answer> {
    validate_entry(view, kind, p, None)
}

fn validate_entry(
    view: &View,
    kind: &str,
    p: &Value,
    cache: Option<&OnceCell<Compiled>>,
) -> Tx<Answer> {
    check_display_language(view, p)?;
    if kind == "ValueSet" {
        if let Some(v) = crate::engine::compose::listed::validate(view, p)? {
            return Ok(Answer::Value(v));
        }
    }
    let mut warnings = same_url_supplement_issues(view, p);
    let (mut result, already_localised) = match validate_request(view, kind, p, cache) {
        Ok(out) => out,
        Err(e) => {
            return Err(if warnings.is_empty() {
                e
            } else {
                e.with_issues(warnings)
            });
        }
    };
    if already_localised {
        if !warnings.is_empty() {
            crate::engine::messages::localise_issues(&mut warnings, p);
            add_issues(&mut result, warnings);
        }
    } else {
        if !warnings.is_empty() {
            add_issues(&mut result, warnings);
        }
        // A validation's messages in the request's language; its errors stay in English, as do the
        // CodeSystem route's own code system not being found (resolveCodeSystem renders those
        // with `opContext.HTTPLanguages`, which an OperationContext does not have)
        let resolve_failed =
            kind == "CodeSystem" && result.parameter.first().is_some_and(|q| q.name == "issues");
        let english_only: &[&str] = if resolve_failed {
            &[
                "UNKNOWN_CODESYSTEM",
                "UNKNOWN_CODESYSTEM_VERSION",
                "UNKNOWN_CODESYSTEM_VERSION_NONE",
            ]
        } else {
            &[]
        };
        crate::engine::messages::localise_result(&mut result, p, english_only, &[]);
    }
    Ok(Answer::Text(result.text()))
}

/// Adds issues to the `issues` OperationOutcome of a validation result, which is created
/// in its place among the (name-ordered) parameters when there is none.
fn add_issues(result: &mut Params, issues: Vec<Value>) {
    let params = &mut result.parameter;
    if let Some(outcome) = params
        .iter_mut()
        .find(|p| p.name == "issues")
        .and_then(Param::resource_mut)
        .and_then(|r| r["issue"].as_array_mut())
    {
        outcome.extend(issues);
        return;
    }
    let at = params
        .iter()
        .position(|p| &*p.name > "issues")
        .unwrap_or(params.len());
    params.insert(at, Param::resource("issues", outcome(issues)));
}

/// An OperationOutcome of these issues, as a parameter's resource.
fn outcome(issues: Vec<Value>) -> Res<'static> {
    Res::Json(Cow::Owned(crate::object([
        ("resourceType", "OperationOutcome".into()),
        ("issue", issues.into()),
    ])))
}

/// Render typed [`Diagnostic`]s to a FHIR `OperationOutcome` at the wire boundary.
fn outcome_from_diagnostics(diagnostics: &[Diagnostic]) -> Res<'static> {
    outcome(diagnostics.iter().map(Diagnostic::to_issue_json).collect())
}

/// A prepare error reports the first coding's system, and its version or the version its
/// code system has (validate.js handlePrepareError), not the code system that was not found.
fn prepare_error_identity(view: &View, mut out: Params<'static>, first: &Value) -> Params<'static> {
    let params = &mut out.parameter;
    params.retain(|x| !matches!(&*x.name, "system" | "version"));
    let at = params
        .iter()
        .position(|x| x.name == "code")
        .unwrap_or(params.len());
    let mut identity = vec![];
    if let Some(system) = field(first, "system") {
        identity.push(Param::value("system", "valueUri", system.to_owned()));
        let version = field(first, "version")
            .map(str::to_owned)
            .or_else(|| view.version(system, None).ok().filter(|v| !v.is_empty()));
        if let Some(version) = version {
            identity.push(Param::value("version", "valueString", version));
        }
    }
    params.splice(at..at, identity);
    out
}

fn unknown_code_system(
    view: &View,
    p: &Value,
    input: &Value,
    checked: &Checked,
) -> Params<'static> {
    unknown_code_system_at(view, p, input, checked, 0)
}

fn unknown_code_system_at(
    view: &View,
    p: &Value,
    input: &Value,
    checked: &Checked,
    coding_index: usize,
) -> Params<'static> {
    let system = checked
        .coding
        .system()
        .expect("unresolved coding has a system");
    let version = view
        .hint("force-system-version", system)
        .or_else(|| checked.coding.version())
        .or_else(|| view.hint("system-version", system));
    let (cause, message, id) = unknown_system_diagnostic(view, system, version);
    let concept = arg(p, "codeableConcept");
    let coding_parameter = arg(p, "coding").is_some();
    let cc_path = format!("CodeableConcept.coding[{coding_index}].system");
    let path = if concept.is_some() {
        cc_path.as_str()
    } else if coding_parameter {
        "Coding.system"
    } else {
        "system"
    };
    // A supplement named as the system is not an unknown code system (no
    // x-caused-by-unknown-system: validate.js, the `provS` branch)
    let supplement = view
        .release_metadata("CodeSystem", system, version)
        .filter(|cs| cs["content"] == "supplement");
    let (mut message, diagnostic) = if let Some(ref supplement) = supplement {
        let url = field(supplement, "version")
            .map_or_else(|| system.to_owned(), |v| format!("{system}|{v}"));
        let message = format!(
            "CodeSystem {url} is a supplement, so can't be used as a value in Coding.system"
        );
        let diagnostic = Diagnostic::new(
            Severity::Error,
            "invalid",
            "invalid-data",
            "CODESYSTEM_CS_NO_SUPPLEMENT",
            &message,
        )
        .with_expression(Some(path))
        .with_coding_index(Some(coding_index));
        (message, diagnostic)
    } else {
        let diagnostic = Diagnostic::new(Severity::Error, "not-found", "not-found", id, &message)
            .with_expression(Some(path))
            .with_coding_index(Some(coding_index));
        (message, diagnostic)
    };
    let mut diagnostics = vec![diagnostic];
    if supplement.is_none() {
        for (vurl, why) in view.ecosystem_problems() {
            if vurl.split('|').next() == Some(system) {
                let text = crate::ecosystem::unavailable_message(&vurl, &why);
                diagnostics.push(Diagnostic::new(
                    Severity::Error,
                    "transient",
                    "not-found",
                    "ECOSYSTEM_SERVER_UNAVAILABLE",
                    &text,
                ));
                message.push_str("; ");
                message.push_str(&text);
            }
        }
    }
    if url::Url::parse(system) == Err(url::ParseError::RelativeUrlWithoutBase) {
        diagnostics.push(
            Diagnostic::new(
                Severity::Error,
                "invalid",
                "invalid-data",
                "Terminology_TX_System_Relative",
                "Coding.system must be an absolute reference, not a local reference",
            )
            .with_expression(Some(path))
            .with_coding_index(Some(coding_index)),
        );
    }
    let mut parts = vec![
        Param::resource("issues", outcome_from_diagnostics(&diagnostics)),
        Param::value("result", "valueBoolean", false),
        Param::value("message", "valueString", message),
    ];
    if let Some(v) = concept {
        parts.push(Param::value(
            "codeableConcept",
            "valueCodeableConcept",
            v.clone(),
        ));
    } else {
        parts.push(Param::value("system", "valueUri", system.to_owned()));
        if let Some(v) = field(input, "version")
            .or_else(|| (!coding_parameter).then(|| string(p, "version")).flatten())
            .or_else(|| {
                supplement
                    .is_some()
                    .then(|| view.installed_supplement_version(system, version))
                    .flatten()
            })
        {
            parts.push(Param::value("version", "valueString", v.to_owned()));
        }
        if let Some(c) = field(input, "code") {
            parts.push(Param::value("code", "valueCode", c.to_owned()));
        }
    }
    if supplement.is_none() {
        parts.push(Param::value(
            "x-caused-by-unknown-system",
            "valueCanonical",
            cause,
        ));
    }
    Params::new(parts)
}

fn release_issue(resource: &Value, url: &str, source: &Value, out: &mut Vec<Diagnostic>) {
    let status = standards_status(resource);
    let (label, id) = match status {
        Some("deprecated") => ("deprecated", "MSG_DEPRECATED"),
        Some("withdrawn") => ("withdrawn", "MSG_WITHDRAWN"),
        _ if resource["status"] == "retired" => ("retired", "MSG_RETIRED"),
        _ if resource["experimental"] == true && source["experimental"] != true => {
            ("experimental", "MSG_EXPERIMENTAL")
        }
        _ if (resource["status"] == "draft" || status == Some("draft"))
            && source["status"] != "draft"
            && standards_status(source) != Some("draft") =>
        {
            ("draft", "MSG_DRAFT_SRC_STATUS")
        }
        _ => return,
    };
    let kind = field(resource, "resourceType").unwrap_or("CodeSystem");
    let mut message = format!("Reference to {label} {kind} {url}");
    if label == "draft" {
        let mut source_url = field(source, "url").unwrap_or("").to_owned();
        if let Some(v) = field(source, "version") {
            source_url.push('|');
            source_url.push_str(v);
        }
        message.push_str(&format!(
            " from {} {} {source_url}",
            field(source, "status").unwrap_or(""),
            field(source, "resourceType").unwrap_or("ValueSet")
        ));
    }
    let next = Diagnostic::new(
        Severity::Information,
        "business-rule",
        "status-check",
        id,
        message,
    );
    if !out.contains(&next) {
        out.push(next);
    }
}

#[allow(clippy::too_many_arguments)]
fn check_releases(
    n: &Node,
    source: &Value,
    system: &str,
    version: Option<&str>,
    key: Option<&Key>,
    unavailable: bool,
    out: &mut Vec<Diagnostic>,
    seen: &mut HashSet<NodeId>,
    memo: &mut AcceptsMemo,
) -> Tx<()> {
    if !seen.insert(n.id) {
        return Ok(());
    }
    let non_fatal =
        |e: &TxError| e.status == 404 || matches!(e.code.as_str(), "not-found" | "not-supported");
    let visit_clause = |clause: &Clause,
                        has_more: bool,
                        out: &mut Vec<Diagnostic>,
                        seen: &mut HashSet<NodeId>,
                        memo: &mut AcceptsMemo|
     -> Tx<bool> {
        // an include of a code system that is not there: nothing in it (not its imports
        // either) is looked at (validate.js check(): `unknownIncludes`, `continue`)
        if unavailable && clause.system.as_deref() == Some(system) {
            return Ok(false);
        }
        if clause.system.as_deref() == Some(system) {
            let v = ver(&clause.version).or(version);
            if let Some(meta) = n.view.release_metadata("CodeSystem", system, v) {
                let resolved_ver = v.or_else(|| field(&meta, "version"));
                let canonical =
                    resolved_ver.map_or_else(|| system.to_owned(), |v| format!("{system}|{v}"));
                release_issue(&meta, &canonical, source, out);
            }
        }
        // Once this clause's status is recorded, its match only controls whether
        // we visit its imports or a later clause. The last leaf needs no filter query.
        if !has_more && clause.imports.is_empty() {
            return Ok(false);
        }
        // validate.js:875-900, 928-937: checkCanonicalStatus runs on each imported ValueSet
        // reference itself, but checker.check(...) only recurses into an imported ValueSet
        // when the clause's local system/filter check and earlier imports still match.
        let mut matches = match (clause.system.as_deref(), key) {
            (None, _) => true,
            (Some(_), Some(k)) => match clause.accepts_local(&n.view, k, None, memo) {
                Ok(hit) => hit,
                Err(e) if non_fatal(&e) => false,
                Err(e) => return Err(e),
            },
            (Some(s), None) => s == system,
        };
        for (index, child) in clause.imports.iter().enumerate() {
            let child_meta = child
                .canonical
                .as_deref()
                .and_then(|u| child.view.value_set_metadata(u, None));
            if let (Some(url), Some(meta)) = (&child.canonical, &child_meta) {
                release_issue(meta, url, source, out);
            }
            if matches {
                check_releases(
                    child,
                    child_meta.as_deref().unwrap_or(source),
                    system,
                    version,
                    key,
                    unavailable,
                    out,
                    seen,
                    memo,
                )?;
                // As for a leaf, only a subsequent import or clause needs
                // the membership result after its metadata has been visited.
                if (has_more || index + 1 < clause.imports.len())
                    && let Some(k) = key
                {
                    matches = match child.accepts_import(k, None, memo) {
                        Ok(hit) => hit,
                        Err(e) if non_fatal(&e) => false,
                        Err(e) => return Err(e),
                    };
                }
            }
        }
        Ok(matches)
    };
    // validate.js:816-930 evaluates includes in order until one accepts the coding, and only
    // evaluates excludes when an include accepted it (stopping at the first matching exclude).
    let mut included = key.is_none();
    for (i, clause) in n.includes.iter().enumerate() {
        let has_more = i + 1 < n.includes.len() || !n.excludes.is_empty();
        if visit_clause(clause, has_more, out, seen, memo)? && key.is_some() {
            included = true;
            break;
        }
    }
    if included {
        for (i, clause) in n.excludes.iter().enumerate() {
            if visit_clause(clause, i + 1 < n.excludes.len(), out, seen, memo)? && key.is_some() {
                break;
            }
        }
    }
    Ok(())
}

fn locked_value_set_vurl(view: &View, p: &Value) -> Option<String> {
    fn find_locked(
        view: &View,
        p: &Value,
        vs: &Value,
        seen: &mut HashSet<String>,
    ) -> Option<String> {
        let url = field(vs, "url").unwrap_or("undefined");
        let vurl = match field(vs, "version") {
            Some(v) if !v.is_empty() => format!("{url}|{v}"),
            _ => url.to_owned(),
        };
        if !seen.insert(vurl.clone()) {
            return None;
        }
        let compose = vs.get("compose")?;
        if compose.get("lockedDate").is_some() {
            return Some(vurl);
        }
        for key in ["include", "exclude"] {
            for clause in list(compose, key) {
                for import in list(clause, "valueSet") {
                    let Some(raw) = import.as_str() else {
                        continue;
                    };
                    let (u, v) = match raw.split_once('|') {
                        Some((u, v)) if !v.is_empty() => (u, Some(v)),
                        _ => (raw, None),
                    };
                    if let Ok(imported) = definition(view, u, v, p)
                        && let Some(found) = find_locked(view, p, &imported, seen)
                    {
                        return Some(found);
                    }
                }
            }
        }
        None
    }
    let mut seen = HashSet::new();
    if let Some(vs) = arg(p, "valueSet") {
        let vs = view.supplied_resource(vs);
        return find_locked(view, p, vs, &mut seen);
    }
    let url = string(p, "url")?;
    let version = string(p, "valueSetVersion");
    let vs = definition(view, url, version, p).ok()?;
    find_locked(view, p, &vs, &mut seen)
}

fn validation_import_failure(view: &View, p: &Value, error: TxError) -> Tx<Params<'static>> {
    let mut diagnostic = error.outcome();
    diagnostic["issue"][0]
        .as_object_mut()
        .unwrap()
        .remove("expression");
    // (validate.js handlePrepareError: issues, result, message, then the input)
    let mut parts = vec![
        Param::resource("issues", Res::Json(Cow::Owned(diagnostic))),
        Param::value("result", "valueBoolean", false),
        Param::value("message", "valueString", error.message),
    ];
    if let Some(concept) = arg(p, "codeableConcept") {
        parts.push(Param::value(
            "codeableConcept",
            "valueCodeableConcept",
            concept.clone(),
        ));
    } else {
        let input = coding(p)?;
        if let Some(system) = system(p, &input, false) {
            parts.push(Param::value("system", "valueUri", system.to_owned()));
            if let Some(code) = field(&input, "code") {
                // the version the code would be checked in, and no display: the value set
                // could not be read, so the code was not looked at
                let requested = field(&input, "version");
                if let Ok(version) = view.version(system, requested)
                    && !version.is_empty()
                {
                    parts.push(Param::value("version", "valueString", version));
                }
                parts.push(Param::value("code", "valueCode", code.to_owned()));
            }
        }
    }
    Ok(Params::new(parts))
}

struct PreparedTarget {
    resolved: Option<(Definition, Rc<Node>)>,
    rewritten_p: Option<Value>,
    codings: Vec<Value>,
    named: Option<String>,
    named_version: String,
    named_piped: bool,
    resolved_by_url: bool,
    started: crate::clock::Instant,
}

impl PreparedTarget {
    fn params<'a>(&'a self, orig: &'a Value) -> &'a Value {
        self.rewritten_p.as_ref().unwrap_or(orig)
    }
}

enum TargetPrep {
    Early(Params<'static>),
    Ready(PreparedTarget),
}

/// Returns `(params, already_localised)`: `true` when the main typed `Diagnostic` pipeline
/// already localized its diagnostics and summary message, `false` for early prepare-error returns
/// that still use `messages::localise_result`.
fn validate_request(
    view: &View,
    kind: &str,
    p: &Value,
    cache: Option<&OnceCell<Compiled>>,
) -> Tx<(Params<'static>, bool)> {
    let target = match prepare_target(view, kind, p, cache)? {
        TargetPrep::Early(params) => return Ok((params, false)),
        TargetPrep::Ready(target) => target,
    };
    let results = match validate_codeable_concept(view, kind, p, &target)? {
        ConceptOutcome::Early(params) => return Ok((params, false)),
        ConceptOutcome::Checked(results) => results,
    };
    Ok((assemble_params(view, p, &target, results)?, true))
}

/// No coding in this CodeableConcept identified a known provider. Keep
/// per-coding issues, but report each distinct cause only once.
fn unknown_coding_systems(view: &View, p: &Value, cc: &Value) -> Params<'static> {
    let codings = list(cc, "coding");
    let mut diagnostics = Vec::new();
    let mut messages = Vec::new();
    let mut unknown_systems = Vec::new();
    for (i, c) in codings.iter().enumerate() {
        let Some(system) = field(c, "system").filter(|s| !s.is_empty()) else {
            continue;
        };
        let path = format!("CodeableConcept.coding[{i}].system");
        let version = view
            .hint("force-system-version", system)
            .or_else(|| string(p, "version"))
            .or_else(|| field(c, "version"))
            .or_else(|| view.hint("system-version", system));
        if ((view.has_local_value_set(system)
            || (url::Url::parse(system).is_err()
                && version.is_none()
                && view.value_set_with_id(system)))
            && view.unhinted_version(system, None).is_err())
            || (view.unhinted_version(system, None).is_err()
                && view.resolve("ValueSet", system, None).is_some())
        {
            let msg = format!("The Coding references a value set, not a code system ('{system}')");
            diagnostics.push(
                Diagnostic::new(
                    Severity::Error,
                    "invalid",
                    "invalid-data",
                    "Terminology_TX_System_ValueSet2",
                    &msg,
                )
                .with_expression(Some(&path))
                .with_coding_index(Some(i)),
            );
            if !messages.contains(&msg) {
                messages.push(msg);
            }
            continue;
        }
        let (cause, msg, id) = unknown_system_diagnostic(view, system, version);
        diagnostics.push(
            Diagnostic::new(Severity::Error, "not-found", "not-found", id, &msg)
                .with_expression(Some(&path))
                .with_coding_index(Some(i)),
        );
        if url::Url::parse(system) == Err(url::ParseError::RelativeUrlWithoutBase) {
            diagnostics.push(
                Diagnostic::new(
                    Severity::Error,
                    "invalid",
                    "invalid-data",
                    "Terminology_TX_System_Relative",
                    "Coding.system must be an absolute reference, not a local reference",
                )
                .with_expression(Some(&path))
                .with_coding_index(Some(i)),
            );
        }
        if !messages.contains(&msg) {
            messages.push(msg);
        }
        if !unknown_systems.contains(&cause) {
            unknown_systems.push(cause);
        }
    }
    let mut parts = vec![
        Param::resource("issues", outcome_from_diagnostics(&diagnostics)),
        Param::value("result", "valueBoolean", false),
        Param::value("message", "valueString", messages.join("; ")),
        Param::value("codeableConcept", "valueCodeableConcept", cc.clone()),
    ];
    for us in unknown_systems {
        parts.push(Param::value(
            "x-caused-by-unknown-system",
            "valueCanonical",
            us,
        ));
    }
    Params::new(parts)
}

fn prepare_target(
    view: &View,
    kind: &str,
    p: &Value,
    cache: Option<&OnceCell<Compiled>>,
) -> Tx<TargetPrep> {
    if kind == "ValueSet" && resource(p, "valueSet").is_none() && string(p, "url").is_none() {
        return Err(
            invalid("No ValueSet specified - provide url parameter or valueSet resource")
                .into_issue(),
        );
    }
    let cached = cache.and_then(OnceCell::get);
    let resolved = if let Some(target) = cached {
        Some(target.clone())
    } else if kind == "ValueSet" {
        let compiling = crate::trace::span(crate::trace::Kind::Sql, None, || {
            "compile compose: resolve the value set, its imports and code systems".into()
        });
        let compiled = root(view, p, true);
        drop(compiling);
        match compiled {
            Ok(resolved) => Some(resolved),
            Err(error)
                if error.code == "not-found"
                    && error
                        .expression()
                        .is_some_and(|path| path.ends_with(".valueSet")) =>
            {
                return Ok(TargetPrep::Early(validation_import_failure(
                    view, p, error,
                )?));
            }
            Err(error)
                if error.code == "not-supported"
                    && error.message == "Historical lockedDate resolution is unavailable" =>
            {
                let vurl = locked_value_set_vurl(view, p)
                    .unwrap_or_else(|| string(p, "url").unwrap_or("undefined").to_owned());
                let err = TxError::new(
                    422,
                    "business-rule",
                    format!(
                        "Cannot process ValueSet {vurl} due to the presence of a lockedDate on the compose"
                    ),
                )
                .into_issue();
                return Ok(TargetPrep::Early(validation_import_failure(view, p, err)?));
            }
            Err(error) => return Err(error),
        }
    } else {
        None
    };
    if kind == "ValueSet" {
        require_input(kind, p)?;
        // validate.js:381-384,483-489: only CodeSystems that actually resolved (not unknown or
        // unindexed `example`/`not-present` tx-resources) can satisfy required supplements.
        if cached.is_none()
            && let Some(target @ (_, n)) = &resolved
        {
            if n.view.has_required_supplements() {
                let mut editions = vec![];
                n.editions(&mut editions, true);
                editions.retain(|(sys, v)| n.view.version(sys, ver(v)).is_ok());
                n.view.check_required_for(&editions)?;
            }
            if let Some(cache) = cache {
                cache.get_or_init(|| target.clone());
            }
        }
    }
    // CodeSystem/$validate-code takes a code with inferSystem and no system as a coding with
    // none, which it cannot validate (validate.js extractCodedValue, handleCodeSystemInner:
    // Coding_has_no_system__cannot_validate, answered by handlePrepareError)
    if kind == "CodeSystem"
        && arg(p, "codeableConcept").is_none()
        && arg(p, "coding").is_none()
        && string(p, "url").is_none()
        && string(p, "system").is_none()
        && arg(p, "codeSystem").is_none()
        && arg(p, "inferSystem").is_some_and(|v| v != false && v != "" && !v.is_null())
        && let Some(code) = string(p, "code")
    {
        let message = "Coding has no system. A code with no system has no defined meaning, and it cannot be validated. A system should be provided";
        let diagnostic = Diagnostic::new(
            Severity::Warning,
            "invalid",
            "invalid-data",
            "Coding_has_no_system__cannot_validate",
            message,
        );
        return Ok(TargetPrep::Early(Params::new(vec![
            Param::resource("issues", outcome_from_diagnostics(&[diagnostic])),
            Param::value("result", "valueBoolean", false),
            Param::value("message", "valueString", message),
            Param::value("code", "valueCode", code.to_owned()),
        ])));
    }
    // CodeSystem/$validate-code naming a value set (its url, else the first coding's system)
    // as the code system: resolveCodeSystem throws, answered by handlePrepareError
    // (validate.js handleCodeSystemInner). For a multi-coding CodeableConcept with no url or
    // codeSystem parameter, `resolveCodeSystemForCoded` handles every coding below.
    let multi_cc_without_url = kind == "CodeSystem"
        && arg(p, "codeSystem").is_none()
        && string(p, "url").is_none()
        && arg(p, "codeableConcept").is_some_and(|cc| list(cc, "coding").len() >= 2);
    if kind == "CodeSystem" && arg(p, "codeSystem").is_none() && !multi_cc_without_url {
        let cc = arg(p, "codeableConcept");
        let first = cc
            .and_then(|cc| list(cc, "coding").first())
            .or_else(|| arg(p, "coding"));
        let (coded_system, coded_version, coded_code) = match first {
            Some(c) => (field(c, "system"), field(c, "version"), field(c, "code")),
            None => (
                string(p, "url").or_else(|| string(p, "system")),
                string(p, "version"),
                string(p, "code"),
            ),
        };
        if let Some(named) = string(p, "url").or(coded_system)
            && ((view.has_local_value_set(named)
                || (url::Url::parse(named).is_err()
                    && string(p, "version")
                        .or(string(p, "url").map_or(coded_version, |_| None))
                        .is_none()
                    && view.value_set_with_id(named)))
                && view.unhinted_version(named, None).is_err()
                || (view.unhinted_version(named, None).is_err()
                    && view.resolve("ValueSet", named, None).is_some()))
        {
            let message =
                format!("The Coding references a value set, not a code system ('{named}')");
            let path = if cc.is_some() {
                "CodeableConcept.coding[0].system"
            } else if arg(p, "coding").is_some() {
                "Coding.system"
            } else {
                "system"
            };
            let diagnostic = Diagnostic::new(
                Severity::Error,
                "invalid",
                "invalid-data",
                "Terminology_TX_System_ValueSet2",
                &message,
            )
            .with_expression(Some(path));
            let mut out = vec![
                Param::resource("issues", outcome_from_diagnostics(&[diagnostic])),
                Param::value("result", "valueBoolean", false),
                Param::value("message", "valueString", message),
            ];
            if let Some(cc) = cc {
                out.push(Param::value(
                    "codeableConcept",
                    "valueCodeableConcept",
                    cc.clone(),
                ));
            } else {
                if let Some(system) = coded_system {
                    out.push(Param::value("system", "valueUri", system.to_owned()));
                }
                if let Some(version) = coded_version {
                    out.push(Param::value("version", "valueString", version.to_owned()));
                }
                if let Some(code) = coded_code {
                    out.push(Param::value("code", "valueCode", code.to_owned()));
                }
            }
            return Ok(TargetPrep::Early(Params::new(out)));
        }
    }
    let node = resolved.as_ref().map(|(_, n)| n.as_ref());
    let view = node.map(|n| &n.view).unwrap_or(view);
    let cc = arg(p, "codeableConcept");
    let codings = if let Some(v) = cc {
        list(v, "coding").to_vec()
    } else {
        let mut c = coding(p)?;
        // CodeSystem/$validate-code builds the coding of a `code` from `url`, and from
        // `system` only without one (validate.js extractCodedValue)
        if kind == "CodeSystem"
            && arg(p, "coding").is_none()
            && let Some(url) = string(p, "url")
        {
            c["system"] = url.into();
        }
        // and its version from `version` (systemVersion is a value set's parameter)
        if kind == "CodeSystem" && arg(p, "coding").is_none() {
            match string(p, "version") {
                Some(version) => c["version"] = version.into(),
                None => {
                    if let Some(c) = c.as_object_mut() {
                        c.remove("version");
                    }
                }
            }
        }
        vec![c]
    };
    if codings.is_empty() {
        let Some(n) = node else {
            return Err(missing_input(kind));
        };
        let canonical = n.canonical.as_deref().unwrap_or("(unidentified)");
        let message = format!("No valid coding was found for the value set '{canonical}'");
        let diagnostic = Diagnostic::new(
            Severity::Error,
            "code-invalid",
            "not-in-vs",
            "TX_GENERAL_CC_ERROR_MESSAGE",
            &message,
        )
        .with_args(vec![Some(canonical.to_owned())]);
        // (validate.js: result, message, codeableConcept, issues)
        return Ok(TargetPrep::Early(Params::new(vec![
            Param::value("result", "valueBoolean", false),
            Param::value("message", "valueString", message),
            Param::value(
                "codeableConcept",
                "valueCodeableConcept",
                cc.unwrap().clone(),
            ),
            Param::resource("issues", outcome_from_diagnostics(&[diagnostic])),
        ])));
    }
    // CodeSystem/$validate-code with a multi-coding CodeableConcept and no url/codeSystem
    // parameter (validate.js resolveCodeSystemForCoded, 4be18cdf / b35799fc): the code system
    // is the first coding whose system is known so coding order doesn't matter; if none of
    // the codings' systems is known, every coding with a system is reported (each issue at its
    // own coding, each distinct unknown system as x-caused-by-unknown-system).
    let mut named_coding_idx = 0usize;
    if multi_cc_without_url {
        let mut found_idx: Option<(usize, bool)> = None;
        let mut any_system = false;
        for (i, c) in codings.iter().enumerate() {
            let Some(system) = field(c, "system").filter(|s| !s.is_empty()) else {
                continue;
            };
            any_system = true;
            let asked_ver = string(p, "version").or_else(|| field(c, "version"));
            let piped = piped_system(view, system, asked_ver)?;
            let (check_sys, check_ver) = match piped {
                Some((u, v)) => (u, Some(v)),
                None => (system, asked_ver),
            };
            let effective_ver = view
                .hint("force-system-version", check_sys)
                .or(check_ver)
                .or_else(|| view.hint("system-version", check_sys))
                .or_else(|| view.choosing_check(check_sys));
            let meta = view.release_metadata("CodeSystem", check_sys, effective_ver);
            let known = piped.is_some()
                || view.version(check_sys, check_ver).is_ok()
                || meta.is_some()
                || view.has_unindexed_cs(check_sys, effective_ver);
            if known {
                let is_supp = meta.is_some_and(|m| m["content"] == "supplement");
                found_idx = Some((i, is_supp));
                break;
            }
        }
        match found_idx {
            Some((i, true)) => {
                let checked = Checked {
                    coding: CheckedCoding::from_value(&codings[i]),
                    ..Default::default()
                };
                return Ok(TargetPrep::Early(unknown_code_system_at(
                    view,
                    p,
                    &codings[i],
                    &checked,
                    i,
                )));
            }
            Some((i, false)) => {
                named_coding_idx = i;
            }
            None if any_system => {
                return Ok(TargetPrep::Early(unknown_coding_systems(
                    view,
                    p,
                    cc.expect("multi-coding concept"),
                )));
            }
            None => {}
        }
    }
    // (a url written `url|version` names that version of the code system, as `url` and
    // `version` would: resolveCodeSystem, provider.js getCodeSystemProvider; a code given
    // with it keeps the system as written)
    let named_piped = match string(p, "url")
        .map(|url| (url, string(p, "version")))
        .or_else(|| {
            codings
                .get(named_coding_idx)
                .and_then(|c| Some((field(c, "system")?, field(c, "version"))))
        })
        .filter(|_| kind == "CodeSystem" && arg(p, "codeSystem").is_none())
    {
        Some((url, version)) => piped_system(view, url, version)?,
        None => None,
    };
    let rewritten_p = named_piped.map(|(url, version)| {
        let mut q = p.clone();
        if let Some(params) = q["parameter"].as_array_mut() {
            params.retain(|x| !matches!(field(x, "name"), Some("url" | "version")));
            params.push(part("url", "valueUri", url));
            params.push(part("version", "valueString", version));
        }
        q
    });
    let p = rewritten_p.as_ref().unwrap_or(p);
    // CodeSystem/$validate-code checks the codings against the value set of all of the code
    // system it names (its `codeSystem`, else `url`, else the first known coding's system:
    // validate.js resolveCodeSystemForCoded, makeVsForCS), in the version `version` or that
    // coding gives
    let named = (kind == "CodeSystem")
        .then(|| {
            arg(p, "codeSystem")
                .and_then(|r| field(r, "url"))
                .or_else(|| string(p, "url"))
                .or_else(|| field(&codings[named_coding_idx], "system"))
                .map(str::to_owned)
        })
        .flatten();
    let named_version = named
        .as_deref()
        .map(|system| {
            let from_coding = arg(p, "codeSystem").is_none() && string(p, "url").is_none();
            let asked = string(p, "version").or_else(|| {
                from_coding
                    .then(|| field(&codings[named_coding_idx], "version"))
                    .flatten()
            });
            view.version(system, asked).unwrap_or_default()
        })
        .unwrap_or_default();
    let started = crate::clock::Instant::now();
    // CodeSystem/$validate-code resolves its code system from `url` and `version` when a url
    // is given, whatever versions the codings name (validate.js resolveCodeSystem): a version
    // that is not there ends the request
    if kind == "CodeSystem"
        && arg(p, "codeSystem").is_none()
        && (arg(p, "coding").is_some() || arg(p, "codeableConcept").is_some())
        && let (Some(url), Some(version)) = (string(p, "url"), string(p, "version"))
        && view.resolve("ValueSet", url, None).is_none()
        && !view.has_unindexed_cs(url, Some(version))
        && view
            .version(url, Some(version))
            .is_err_and(|e| e.status == 404)
        && let Some(first) = codings.first()
    {
        let checked = Checked {
            coding: CheckedCoding {
                system: Some(url.to_owned()),
                version: Some(version.to_owned()),
                ..Default::default()
            },
            ..Default::default()
        };
        let out = unknown_code_system(view, p, first, &checked);
        // (a url written `url|version` is not the coding's system)
        return Ok(TargetPrep::Early(
            if url.contains('|') && field(first, "system") != Some(url) {
                prepare_error_identity(view, out, first)
            } else {
                out
            },
        ));
    }
    // (so does a url written `url|version` that names no code system that is there, whatever
    // the codings' systems are)
    if kind == "CodeSystem"
        && arg(p, "codeSystem").is_none()
        && named_piped.is_none()
        && (arg(p, "coding").is_some() || arg(p, "codeableConcept").is_some())
        && let Some(url) = string(p, "url").filter(|u| u.contains('|'))
        && string(p, "version").is_none()
        && view.resolve("ValueSet", url, None).is_none()
        && view.unhinted_version(url, None).is_err()
        && let Some(first) = codings.first()
        && field(first, "system") != Some(url)
    {
        let checked = Checked {
            coding: CheckedCoding {
                system: Some(url.to_owned()),
                ..Default::default()
            },
            ..Default::default()
        };
        return Ok(TargetPrep::Early(prepare_error_identity(
            view,
            unknown_code_system(view, p, first, &checked),
            first,
        )));
    }
    // (with no version rule for it: a rule's version is the one resolved)
    let resolved_by_url = kind == "CodeSystem"
        && string(p, "version").is_none()
        && string(p, "url").is_some_and(|url| {
            ["force-system-version", "system-version"]
                .iter()
                .all(|rule| view.hint(rule, url).is_none())
                && view.choosing_check(url).is_none()
                && view.version_unchecked(url, None).is_ok()
        });
    let is_named_piped = named_piped.is_some();
    Ok(TargetPrep::Ready(PreparedTarget {
        resolved,
        rewritten_p,
        codings,
        named,
        named_version,
        named_piped: is_named_piped,
        resolved_by_url,
        started,
    }))
}

enum ConceptOutcome {
    Early(Params<'static>),
    Checked(Vec<Checked>),
}

fn validate_single_coding(
    view: &View,
    p: &Value,
    c: &Value,
    node: Option<&Node>,
    value_set_language: Option<&str>,
    named_system: Option<(&str, &str)>,
    named_piped: bool,
) -> Tx<Checked> {
    let checking = crate::trace::span(crate::trace::Kind::Set, None, || {
        format!(
            "check {} {}",
            field(c, "system").unwrap_or(""),
            field(c, "code").unwrap_or("")
        )
    });
    // A coding of `url|version` is looked up in that version of the code system, and is
    // not in a value set that includes the code system by its url (the providers find a
    // code system by url|version; the value set's includes compare the system as written)
    let piped = match field(c, "system") {
        Some(system) => piped_system(view, system, field(c, "version"))?,
        None => None,
    };
    let checked = match piped {
        Some((url, version)) => {
            let mut asked = c.clone();
            asked["system"] = url.into();
            asked["version"] = view
                .unhinted_version(url, Some(version))
                .unwrap_or_else(|_| version.to_owned())
                .into();
            let mut checked = inspect(view, p, &asked, node, value_set_language, named_system)?;
            if checked.found {
                checked.coding.system = field(c, "system").map(str::to_owned);
                checked.piped = true;
                checked.outside = true;
                checked.valid = false;
                if let (Some(n), Some(code)) = (node, field(c, "code"))
                    && !checked
                        .issue
                        .as_ref()
                        .is_some_and(|(_, _, f)| *f == "display")
                {
                    checked.issue = Some((
                        outside_membership(n, field(c, "system").unwrap_or(""), code, c),
                        "code-invalid",
                        "code",
                    ));
                }
            } else {
                // (an unknown code is reported in the system as written)
                checked.coding.system = field(c, "system").map(str::to_owned);
                if c.get("version").is_none() {
                    checked.coding.version = None;
                }
                let raw = field(c, "system").unwrap_or("");
                if let Some((message, _, _)) = checked.issue.as_mut() {
                    *message = message.replace(
                        &format!("CodeSystem '{url}'"),
                        &format!("CodeSystem '{raw}'"),
                    );
                }
            }
            checked
        }
        None => inspect(view, p, c, node, value_set_language, named_system)?,
    };
    let mut checked = checked;
    // (a code not found is reported with the version the request gave it, not the one
    // a `url|version` or `system|version` named)
    if (named_piped || piped.is_some()) && !checked.found {
        checked.stated_version = field(c, "version").map(str::to_owned);
        if c.get("version").is_none() {
            checked.coding.version = None;
        }
    }
    drop(checking);
    Ok(checked)
}

fn validate_codeable_concept(
    view: &View,
    kind: &str,
    orig_p: &Value,
    target: &PreparedTarget,
) -> Tx<ConceptOutcome> {
    let p = target.params(orig_p);
    let node = target.resolved.as_ref().map(|(_, n)| n.as_ref());
    let view = node.map(|n| &n.view).unwrap_or(view);
    let value_set_language = target
        .resolved
        .as_ref()
        .and_then(|(vs, _)| value_set_display_language(vs, orig_p));
    let named = target.named.as_deref();
    let named_system = named.map(|system| (system, target.named_version.as_str()));
    // Look up a possible duplicate by code, then compare the entire coding.
    // Keep every position for diagnostics. A pair needs no lookup table.
    let count = target.codings.len();
    let mut results: Vec<Checked> = Vec::with_capacity(count.min(256));
    let mut seen = HashMap::with_capacity(if count > 2 { count.min(256) } else { 0 });
    for (i, c) in target.codings.iter().enumerate() {
        view.check()?;
        let code = field(c, "code");
        let previous = if count <= 2 {
            i.checked_sub(1)
        } else if i < 256 {
            code.and_then(|key| seen.insert(key, i))
        } else {
            code.and_then(|key| seen.get(key).copied())
        };
        let checked = if let Some(index) = previous
            && results[index].valid
            && target.codings[index] == *c
        {
            results[index].clone()
        } else {
            validate_single_coding(
                view,
                p,
                c,
                node,
                value_set_language,
                named_system,
                target.named_piped,
            )?
        };
        // FHIRsmith resolves the code system of a CodeSystem validation from the first
        // coding before any coding is checked (tx/workers/validate.js handleCodeSystemInner),
        // so an unavailable first system ends the request whatever the other codings are.
        if kind == "CodeSystem"
            && results.is_empty()
            && checked.unknown.is_some()
            && named == field(c, "system")
            && !target.resolved_by_url
            && !named.is_some_and(|s| {
                let effective_ver = view
                    .hint("force-system-version", s)
                    .or_else(|| field(c, "version"))
                    .or_else(|| view.hint("system-version", s))
                    .or_else(|| view.choosing_check(s));
                view.release_metadata("CodeSystem", s, effective_ver)
                    .is_some_and(|m| m["content"] != "supplement")
                    || view.has_unindexed_cs(s, effective_ver)
            })
        {
            return Ok(ConceptOutcome::Early(unknown_code_system(
                view, p, c, &checked,
            )));
        }
        // a coding with no code ends the check: the codings after it are not looked at
        // (validate.js checkCodeableConcept `noCode = true; break`)
        let stop = code.is_none_or(str::is_empty);
        results.push(checked);
        if stop {
            break;
        }
    }
    Ok(ConceptOutcome::Checked(results))
}

struct DiagnosticState {
    parts: Vec<Param<'static>>,
    diagnostics: Vec<Diagnostic>,
    status_diagnostics: Vec<Diagnostic>,
    messages: Vec<String>,
    membership_unknown: bool,
    unknown_marker: &'static str,
    unknown_markers: HashSet<(&'static str, String)>,
    seen_unknown_systems: HashSet<String>,
    version_messages: HashSet<String>,
    seen_unknown_codes: HashSet<(String, String, String)>,
    reported_inactive: Option<usize>,
}

/// The input and result for one coding, plus the request-wide decisions
/// that affect severity and membership. Output is accumulated in submission order.
struct CodingDiagnostics<'a> {
    view: &'a View,
    p: &'a Value,
    cc: Option<&'a Value>,
    resolved: Option<&'a (Definition, Rc<Node>)>,
    node: Option<&'a Node>,
    submitted: &'a Value,
    named: Option<&'a str>,
    any_member: bool,
    valid: bool,
    i: usize,
    c: &'a Checked,
}

impl CodingDiagnostics<'_> {
    fn emit(&self, state: &mut DiagnosticState) -> Tx<()> {
        state.messages.extend(self.c.filter_reasons.iter().cloned());
        let late = self.versions(state);
        self.canonical_status(state)?;
        if self.report_unavailable_or_incomplete(state) {
            return Ok(());
        }
        let Some(outside) = self.membership(state) else {
            return Ok(());
        };
        state.diagnostics.extend(late);
        self.display(state, outside);
        self.extensions_and_status(state);
        Ok(())
    }

    fn path(&self, field: &str) -> String {
        let Self { cc, p, i, .. } = *self;
        let coding = if cc.is_some() {
            Some(format!("CodeableConcept.coding[{i}]"))
        } else if arg(p, "coding").is_some() {
            Some("Coding".to_owned())
        } else {
            None
        };
        match (coding, field) {
            (Some(coding), "") => coding,
            (Some(coding), field) => format!("{coding}.{field}"),
            (None, "") => "code".into(),
            (None, field) => field.into(),
        }
    }

    fn versions(&self, state: &mut DiagnosticState) -> Option<Diagnostic> {
        let Self { i, c, .. } = *self;
        let DiagnosticState {
            parts,
            diagnostics,
            messages,
            unknown_markers,
            ..
        } = state;
        let unknown_marker = state.unknown_marker;
        // tx/workers/validate.js:1146-1155 emits CODESYSTEM_VERSION_NEEDED immediately after
        // resolving the code system provider, BEFORE calling this.check(...) (which runs
        // determineVersion / findCodeSystem(checkVer=true) and emits VALUESET_VERSION_CHECK /
        // VALUESET_VALUE_MISMATCH*).
        if c.version_needed
            && let Some(system) = c.coding.system()
        {
            let message = format!(
                "The code system '{system}' says that a version must be specified when it is referenced (versionNeeded = true), but this coding has no version"
            );
            diagnostics.push(
                Diagnostic::new(
                    Severity::Warning,
                    "business-rule",
                    "invalid-data",
                    "CODESYSTEM_VERSION_NEEDED",
                    &message,
                )
                .with_expression(Some(self.path("version")))
                .with_coding_index(Some(i))
                .with_summary(true)
                .with_args(vec![Some(system.to_owned())]),
            );
            messages.push(message);
        }
        // the version checks come before the code system's status (validate.js check():
        // determineVersion, then findCodeSystem and checkCanonicalStatusCS)
        let mut late_problem = None;
        for (at, problem) in c.version_problems.iter().enumerate() {
            // determineVersion emits each mismatch message and unknown
            // version once, keeping the first coding's expression.
            if self.cc.is_some()
                && matches!(
                    problem.id,
                    "VALUESET_VALUE_MISMATCH_DEFAULT" | "UNKNOWN_CODESYSTEM_VERSION"
                )
                && !state.version_messages.insert(problem.message.clone())
            {
                continue;
            }
            let expression = (!problem.field.is_empty()).then(|| self.path(problem.field));
            let late = c.unknown_include_last && at + 1 == c.version_problems.len();
            let issue = Diagnostic::new(
                if problem.warning {
                    Severity::Warning
                } else {
                    Severity::Error
                },
                problem.code,
                problem.kind,
                problem.id,
                &problem.message,
            )
            .with_expression(expression)
            .with_coding_index(Some(i))
            .with_summary(!problem.warning);
            if late {
                late_problem = Some(issue);
            } else {
                diagnostics.push(issue);
            }
            if !problem.warning {
                messages.push(problem.message.clone());
            }
            if let Some(marker) = &problem.marker
                && unknown_markers.insert((unknown_marker, marker.clone()))
            {
                parts.push(Param::value(
                    unknown_marker,
                    "valueCanonical",
                    marker.clone(),
                ));
            }
        }
        late_problem
    }

    fn canonical_status(&self, state: &mut DiagnosticState) -> Tx<()> {
        let Self {
            view,
            p,
            cc,
            resolved,
            i,
            c,
            ..
        } = *self;
        let DiagnosticState {
            diagnostics,
            messages,
            ..
        } = state;
        if let Some(system) = c.coding.system() {
            let version = c.coding.version();
            if let Some((vs, n)) = resolved {
                // A submitted system that is not available skips the includes of it (and
                // their imports), and the other includes are still visited: they are a union
                // (validate.js check(), FHIRsmith 9a599627). The root status is checked
                // independently.
                let key = c.coding.code().map(|code| Key {
                    system: system.to_owned(),
                    version: version.unwrap_or_default().to_owned(),
                    code: c.normalized.as_deref().unwrap_or(code).to_owned(),
                });
                check_releases(
                    n,
                    vs,
                    system,
                    version,
                    key.as_ref(),
                    c.unknown.is_some(),
                    diagnostics,
                    &mut HashSet::new(),
                    &mut AcceptsMemo::default(),
                )?;
                if c.unknown.is_none() {
                    // Stored-expansion-only ValueSets have no `compose.include` clauses for
                    // `check_releases` to visit, so check the resolved CodeSystem's release
                    // status (`MSG_DRAFT_SRC_STATUS`, `MSG_RETIRED`, etc.) directly against
                    // the ValueSet (matching FHIRsmith `validate.js` stored-expansion path).
                    if vs.get("compose").is_none()
                        && vs.get("expansion").is_some()
                        && !c.outside
                        && c.found
                        && let Some(meta) = n.view.release_metadata("CodeSystem", system, version)
                    {
                        let resolved_ver = version.or_else(|| field(&meta, "version"));
                        let canonical = resolved_ver
                            .map_or_else(|| system.to_owned(), |v| format!("{system}|{v}"));
                        release_issue(&meta, &canonical, vs, diagnostics);
                    }
                    // validate.js:1282: when a coding is not in the ValueSet and membershipOnly
                    // is false, the fallback CodeSystem lookup checks canonical status against
                    // the outer root ValueSet (`this.valueSet`).
                    if (c.outside
                        || c.missing_code
                        || (c.binding_unavailable && (c.found || c.fragment_warning.is_some())))
                        && !flag(p, "valueset-membership-only")
                        && let Some(meta) = n.view.release_metadata("CodeSystem", system, version)
                    {
                        let resolved_ver = version.or_else(|| field(&meta, "version"));
                        let canonical = resolved_ver
                            .map_or_else(|| system.to_owned(), |v| format!("{system}|{v}"));
                        release_issue(&meta, &canonical, vs, diagnostics);
                    }
                }
            } else if let Some(meta) = view.release_metadata("CodeSystem", system, version)
                && (standards_status(&*meta).is_some()
                    || meta["status"] == "draft"
                    || meta["status"] == "retired"
                    || meta["experimental"] == true)
            {
                let resolved_ver = version.or_else(|| field(&meta, "version"));
                let url =
                    resolved_ver.map_or_else(|| system.to_owned(), |v| format!("{system}|{v}"));
                let source = json!({
                    "resourceType": "ValueSet",
                    "status": "active",
                    "url": field(&meta, "valueSet")
                        .map(str::to_owned)
                        .unwrap_or_else(|| format!("{system}/vs")),
                    "version": resolved_ver
                });
                release_issue(&meta, &url, &source, diagnostics);
            }
        }
        // the code in another form is reported after canonical status check (validate.js check:
        // checkCanonicalStatusCS at line 623/858 before addNormalisationIssue at line 668/1866)
        if let (Some(normal), Some(code), Some(system)) =
            (c.normalized.as_deref(), c.coding.code(), c.coding.system())
            && normal != code
        {
            let system = c
                .coding
                .version()
                .map_or_else(|| system.to_owned(), |v| format!("{system}|{v}"));
            let (id, message) = if normal.eq_ignore_ascii_case(code) {
                (
                    "CODE_CASE_DIFFERENCE",
                    format!(
                        "The code '{code}' differs from the correct code '{normal}' by case. Although the code system '{system}' is case insensitive, implementers are strongly encouraged to use the correct case anyway"
                    ),
                )
            } else {
                (
                    "CODE_NOT_IN_NORMAL_FORM",
                    format!(
                        "The code '{code}' is valid, but it is not the normal form for the code system '{system}'; the normal form is '{normal}'"
                    ),
                )
            };
            diagnostics.push(
                Diagnostic::new(
                    Severity::Information,
                    "business-rule",
                    "code-rule",
                    id,
                    message,
                )
                .with_expression(Some(self.path("code")))
                .with_coding_index(Some(i))
                .with_args(vec![
                    Some(code.to_owned()),
                    Some(normal.to_owned()),
                    Some(system),
                ]),
            );
        }
        if let Some(message) = &c.deprecated_occurrence {
            diagnostics.push(
                Diagnostic::new(
                    Severity::Warning,
                    "business-rule",
                    "code-comment",
                    "CONCEPT_DEPRECATED_IN_VALUESET",
                    message,
                )
                .with_expression(Some(self.path("code")))
                .with_coding_index(Some(i)),
            );
        }
        if let Some((id, message)) = &c.fragment_warning {
            diagnostics.push(
                Diagnostic::new(
                    Severity::Warning,
                    "code-invalid",
                    "invalid-code",
                    *id,
                    message,
                )
                .with_expression(Some(self.path("code")))
                .with_coding_index(Some(i)),
            );
        }
        if let Some(message) = &c.example_warning {
            let expression = if cc.is_some() {
                Some(format!("CodeableConcept.coding[{i}]"))
            } else if arg(p, "coding").is_some() {
                Some("Coding".to_owned())
            } else {
                None
            };
            diagnostics.push(
                Diagnostic::new(Severity::Warning, "not-found", "vs-invalid", "", message)
                    .with_expression(expression)
                    .with_coding_index(Some(i))
                    .with_summary(true),
            );
            messages.push(message.clone());
        }
        Ok(())
    }

    fn report_unavailable_or_incomplete(&self, state: &mut DiagnosticState) -> bool {
        let Self {
            view,
            p,
            cc,
            node,
            submitted,
            named,
            any_member,
            valid,
            i,
            c,
            ..
        } = *self;
        let DiagnosticState {
            parts,
            diagnostics,
            messages,
            membership_unknown,
            unknown_markers,
            seen_unknown_systems,
            ..
        } = state;
        if let Some(node) = node
            && let Some(unavailable) = &c.unknown
            && let (Some(system), Some(code)) = (c.coding.system(), c.coding.code())
        {
            // validate.js:825,1213: under valueset-membership-only, unknown systems do not
            // emit UNKNOWN_CODESYSTEM / UNKNOWN_CODESYSTEM_CODING_NOT_CHECKED or unknown-system
            // markers — only the membership non-match is reported.
            if flag(p, "valueset-membership-only") {
                let message = outside_membership(node, system, code, submitted);
                diagnostics.push(Diagnostic::not_in_value_set(
                    cc.is_some(),
                    &message,
                    self.path("code"),
                    Some(i),
                ));
                if cc.is_none() {
                    messages.push(message);
                }
                return true;
            }
            let version = match &c.stored_unknown_version {
                Some(stored_ver) => stored_ver.as_deref(),
                None => view
                    .hint("force-system-version", system)
                    .or_else(|| c.coding.version())
                    .or_else(|| view.hint("system-version", system)),
            };
            let (marker, mut message, mut id) = unknown_system_diagnostic(view, system, version);
            // For a system the value set includes, FHIRsmith takes the coding's version only
            // when the code system has that version (validate.js determineVersion): of a code
            // system with no versions at all the issue is that the system is unknown, and the
            // version is reported in the message only. A version the include states is used
            // as it is, and the issue names it.
            let affects_membership = c.stored_unknown_version.is_some()
                || might_include_unavailable_coding(node, system);
            let mut version_message = None;
            if let Some(stored_ver) = &c.stored_unknown_version {
                // validate.js:970-998 + 1249-1297: when the stored expansion row pinned a version
                // that failed lookup, the fallback CodeSystem lookup uses the coding's own version
                // and appends its message (without adding a duplicate issue when the unknown-system
                // marker is already recorded).
                if stored_ver.as_deref() != c.stated_version.as_deref()
                    && view
                        .unhinted_version(system, c.stated_version.as_deref())
                        .is_err()
                {
                    version_message = Some(
                        unknown_system_diagnostic(view, system, c.stated_version.as_deref()).1,
                    );
                }
            }
            // A systemVersion beside a Coding is not the coding's version: it is in neither.
            if affects_membership
                && c.stored_unknown_version.is_none()
                && id == "UNKNOWN_CODESYSTEM_VERSION_NONE"
                && !includes_pin_a_version(node, system)
                && view.hint("force-system-version", system).is_none()
                && view.hint("system-version", system).is_none()
            {
                let (_, unversioned, unversioned_id) =
                    unknown_system_diagnostic(view, system, None);
                let versioned = std::mem::replace(&mut message, unversioned);
                version_message = c.stated_version.is_some().then_some(versioned);
                id = unversioned_id;
            }
            let membership_issue_index = diagnostics.len();
            if !affects_membership {
                let reason = outside_membership(node, system, code, submitted);
                diagnostics.push(Diagnostic::not_in_value_set(
                    cc.is_some(),
                    &reason,
                    self.path("code"),
                    Some(i),
                ));
                if cc.is_none() {
                    messages.push(reason);
                }
            }
            let invalid_system_url = url::Url::parse(system).is_err();
            if invalid_system_url {
                let notice = "Coding.system must be an absolute reference, not a local reference";
                // tx/workers/validate.js:1234-1243: Coding.system / CodeableConcept.coding[i].system,
                // or no expression (empty issuePath) for plain system+code parameters.
                let rel_path =
                    (cc.is_some() || arg(p, "coding").is_some()).then(|| self.path("system"));
                diagnostics.push(
                    Diagnostic::new(
                        Severity::Error,
                        "invalid",
                        "invalid-data",
                        "Terminology_TX_System_Relative",
                        notice,
                    )
                    .with_expression(rel_path)
                    .with_coding_index(Some(i))
                    .with_summary(true),
                );
                messages.push(notice.into());
            }
            // A version rule that names a version the code system lacks: FHIRsmith reports it
            // while preparing the value set (no unknown-system marker), then looks the coding
            // up again in its own version, else the newest the value set's includes name,
            // else none (checkCodeableConcept `lookupVersion`), the rules applied again, and
            // reports that as unknown in the version it looked for.
            let ruled = affects_membership
                && c.stored_unknown_version.is_none()
                && (view.hint("force-system-version", system).is_some()
                    || (c.stated_version.is_none()
                        && (view.hint("system-version", system).is_some()
                            || view.choosing_check(system).is_some())));
            let looked_again = ruled.then(|| {
                let lookup_version = c
                    .stated_version
                    .clone()
                    .or_else(|| vs_implied_version(node, system));
                unknown_system_diagnostic(view, system, lookup_version.as_deref())
            });
            let (severity, args) = if valid {
                id = "UNKNOWN_CODESYSTEM_CODING_NOT_CHECKED";
                message = coding_not_checked(unavailable);
                (Severity::Warning, Some(vec![Some(unavailable.clone())]))
            } else {
                *membership_unknown |= affects_membership;
                let name = if affects_membership {
                    "x-caused-by-unknown-system"
                } else {
                    "x-unknown-system"
                };
                if unknown_markers.insert((name, marker.clone())) {
                    parts.push(Param::value(name, "valueCanonical", marker.clone()));
                }
                if let Some((again_marker, again, _)) = &looked_again
                    && *again != message
                    && unknown_markers.insert((name, again_marker.clone()))
                {
                    parts.push(Param::value(name, "valueCanonical", again_marker.clone()));
                }
                (Severity::Error, None)
            };
            // (a forced version the code system lacks, and the coding names another: the
            // mismatch comes first, determineVersion `cs === null && result !== versionCoding`)
            if severity == Severity::Error
                && looked_again.is_some()
                && let (Some(rule), Some(stated)) = (
                    view.hint("force-system-version", system),
                    c.stated_version.as_deref(),
                )
                && rule != stated
            {
                let mismatch = format!(
                    "The code system '{system}' version '{rule}' in the ValueSet include is different to the one in the value ('{stated}')"
                );
                diagnostics.push(
                    Diagnostic::new(
                        Severity::Error,
                        "invalid",
                        "vs-invalid",
                        "VALUESET_VALUE_MISMATCH",
                        &mismatch,
                    )
                    .with_expression(Some(self.path("version")))
                    .with_coding_index(Some(i))
                    .with_summary(true),
                );
                messages.push(mismatch);
            }
            // reportUnknownIncludeSystem emits an issue per coding for an
            // unavailable unversioned include. Fallback lookups still deduplicate.
            let added_unknown_issue = seen_unknown_systems.insert(marker.clone())
                || (affects_membership
                    && id == "UNKNOWN_CODESYSTEM"
                    && c.stored_unknown_version.is_none());
            if added_unknown_issue {
                let mut diag = Diagnostic::new(severity, "not-found", "not-found", id, &message)
                    .with_expression(Some(self.path("system")))
                    .with_coding_index(Some(i))
                    .with_summary(true);
                if let Some(a) = args {
                    diag = diag.with_args(a);
                }
                diagnostics.push(diag);
            }
            if severity == Severity::Error
                && let Some((again_marker, again, again_id)) = &looked_again
                && *again != message
            {
                if seen_unknown_systems.insert(again_marker.clone()) {
                    diagnostics.push(
                        Diagnostic::new(
                            Severity::Error,
                            "not-found",
                            "not-found",
                            *again_id,
                            again,
                        )
                        .with_expression(Some(self.path("system")))
                        .with_coding_index(Some(i))
                        .with_summary(true),
                    );
                }
                messages.push(again.clone());
            }
            if (added_unknown_issue || invalid_system_url)
                && !affects_membership
                && (cc.is_none()
                    || any_include(node, &|clause| clause.system.as_deref() == Some(system)))
            {
                // The unavailable/relative system issues are reported before the independently
                // determined ValueSet membership error: for a Coding/code always, for a coding
                // of a CodeableConcept when the value set has an include of the system, whose
                // check reports it (validate.js coding loop, then post-loop not-in-vs).
                diagnostics[membership_issue_index..].rotate_left(1);
            }
            messages.push(message);
            if severity == Severity::Error {
                messages.extend(version_message);
                messages.extend(c.unknown_stated_version.clone());
            }
            return true;
        }
        // a coding of a CodeSystem validation whose code system is not available (not the
        // first, which ends the request): when another coding is valid, one of another system
        // than the one named is downgraded to a warning, keeping the original `UNKNOWN_CODESYSTEM*`
        // message & id rather than `UNKNOWN_CODESYSTEM_CODING_NOT_CHECKED` because there is no
        // ValueSet (validate.js #2272, upstream `0710cbbd` `internallyDefined`)
        if node.is_none()
            && c.unknown.is_some()
            && let Some(system) = c.coding.system()
        {
            let version = view
                .hint("force-system-version", system)
                .or_else(|| c.coding.version())
                .or_else(|| view.hint("system-version", system))
                .or_else(|| {
                    (named == Some(system))
                        .then(|| string(p, "version"))
                        .flatten()
                })
                .or_else(|| {
                    (named == Some(system))
                        .then(|| view.unindexed_cs_version(system))
                        .flatten()
                });
            let (marker, message, id) = unknown_system_diagnostic(view, system, version);
            let added_unknown_issue = seen_unknown_systems.insert(marker.clone());
            if any_member && named != Some(system) {
                if added_unknown_issue {
                    diagnostics.push(
                        Diagnostic::new(Severity::Warning, "not-found", "not-found", id, &message)
                            .with_expression(Some(self.path("system")))
                            .with_coding_index(Some(i))
                            .with_summary(true),
                    );
                }
                messages.push(message);
                // validate.js:1522 emits x-caused-by-unknown-system for every unknown system
                // when the overall CodeableConcept is invalid (!valid) and ok !== false.
                if !valid && unknown_markers.insert(("x-caused-by-unknown-system", marker.clone()))
                {
                    parts.push(Param::value(
                        "x-caused-by-unknown-system",
                        "valueCanonical",
                        marker,
                    ));
                }
            } else {
                if added_unknown_issue {
                    diagnostics.push(
                        Diagnostic::new(Severity::Error, "not-found", "not-found", id, &message)
                            .with_expression(Some(self.path("system")))
                            .with_coding_index(Some(i))
                            .with_summary(true),
                    );
                }
                messages.push(message);
                let name = if any_member || named == Some(system) {
                    "x-caused-by-unknown-system"
                } else {
                    "x-unknown-system"
                };
                if unknown_markers.insert((name, marker.clone())) {
                    parts.push(Param::value(name, "valueCanonical", marker));
                }
            }
            return true;
        }
        if let Some((message, _, "input")) = c
            .issue
            .as_ref()
            .map(|(msg, code, field)| (msg, *code, *field))
        {
            let system = field(submitted, "system");
            let submitted_code = field(submitted, "code");
            let id = match (system, submitted_code) {
                (None, None) => "Coding_has_no_system_or_code__cannot_validate",
                (None, Some(_)) => "Coding_has_no_system__cannot_validate",
                (Some(_), None) => {
                    if message.contains("' version '") {
                        "NO_CODE_PROVIDED_VERSION"
                    } else {
                        "NO_CODE_PROVIDED"
                    }
                }
                _ => "",
            };
            diagnostics.push(
                Diagnostic::new(Severity::Warning, "invalid", "invalid-data", id, message)
                    .with_expression(Some(self.path("")))
                    .with_coding_index(Some(i))
                    .with_summary(true),
            );
            if let (Some(node), Some(submitted_code)) = (node, submitted_code) {
                let reason = outside_membership(node, "", submitted_code, submitted);
                diagnostics.push(Diagnostic::not_in_value_set(
                    cc.is_some(),
                    &reason,
                    self.path("code"),
                    Some(i),
                ));
                if cc.is_none() {
                    messages.push(reason);
                }
            }
            messages.push(message.clone());
            return true;
        }
        false
    }

    fn membership(&self, state: &mut DiagnosticState) -> Option<Vec<Diagnostic>> {
        let Self {
            view,
            cc,
            node,
            submitted,
            valid,
            i,
            c,
            ..
        } = *self;
        let DiagnosticState {
            diagnostics,
            messages,
            membership_unknown,
            seen_unknown_codes,
            ..
        } = state;
        let mut deferred_membership = None;
        // a code or Coding outside the value set: FHIRsmith adds the membership summary once
        // the coding's own display check has been reported (validate.js)
        let mut outside_tail: Vec<Diagnostic> = vec![];
        if let Some(message) = &c.abstract_outside {
            diagnostics.push(
                Diagnostic::new(
                    Severity::Error,
                    "business-rule",
                    "code-rule",
                    "ABSTRACT_CODE_NOT_ALLOWED",
                    message,
                )
                .with_expression(Some(self.path("code")))
                .with_coding_index(Some(i))
                .with_summary(true),
            );
            messages.push(message.clone());
        }
        *membership_unknown |= c.binding_unavailable;
        if c.missing_code
            && !c.binding_unavailable
            && let (Some(node), Some(system), Some(code)) =
                (node, c.coding.system(), c.coding.code())
        {
            let message = outside_membership(node, system, code, submitted);
            let notice =
                Diagnostic::not_in_value_set(cc.is_some(), &message, self.path("code"), Some(i));
            // a Coding or code reports its unknown code before the value set membership, as
            // FHIRsmith adds that issue while checking the coding and the membership summary
            // after; a coding of a CodeableConcept too when the value set includes all of its
            // system, whose check looks the code up (validate.js checkConceptSet), else the code
            // is looked up only once it is found not to be in the value set (checkCodeableConcept)
            // (the implicit value set of all of SNOMED CT includes the whole system:
            // sqlite-v2/snomed.js _knownValueSet)
            if cc.is_none()
                || (view.snomed_grammar(system)
                    && node
                        .canonical
                        .as_deref()
                        .is_some_and(|u| u.ends_with("?fhir_vs")))
                || any_include(node, &|clause| {
                    clause.system.as_deref() == Some(system)
                        && !clause.has_filters()
                        && clause.concepts.lists_none()
                })
            {
                deferred_membership = Some(notice);
            } else {
                diagnostics.push(notice);
            }
            if cc.is_none() {
                messages.push(message);
            }
        }
        if c.excluded_inactive {
            let code = c.coding.code().unwrap_or_default();
            let message = format!("The concept '{code}' is valid but is not active");
            diagnostics.push(
                Diagnostic::new(
                    Severity::Error,
                    "business-rule",
                    "code-rule",
                    "STATUS_CODE_WARNING_CODE",
                    &message,
                )
                .with_expression(Some(self.path("code")))
                .with_coding_index(Some(i))
                .with_summary(true)
                .with_args(vec![Some("not active".into()), Some(code.to_owned())]),
            );
            messages.push(message);
        }
        if let Some((msg, code, issue_field)) = &c.issue {
            if matches!(*issue_field, "ambiguous" | "inference")
                && let Some(node) = node
                && let Some(code) = c.coding.code()
            {
                let message = outside_membership(node, "", code, submitted);
                let expression = self.path("code");
                // the inference's issue first: validate.js check() adds it, and the summary
                // not-in-vs issue comes after the codings are checked
                diagnostics.push(
                    Diagnostic::new(
                        Severity::Error,
                        "not-found",
                        "cannot-infer",
                        if *issue_field == "ambiguous" {
                            "Unable_to_resolve_system__value_set_has_multiple_matches"
                        } else {
                            "UNABLE_TO_INFER_CODESYSTEM"
                        },
                        msg,
                    )
                    .with_expression(Some(&expression))
                    .with_coding_index(Some(i))
                    .with_summary(true),
                );
                diagnostics.push(Diagnostic::not_in_value_set(
                    false,
                    &message,
                    expression,
                    Some(i),
                ));
                messages.push(message);
                messages.push(msg.clone());
                return None;
            }
            if *issue_field == "value-set-system"
                && let Some(node) = node
                && let (Some(system), Some(code)) = (c.coding.system(), c.coding.code())
            {
                let reason = outside_membership(node, system, code, submitted);
                diagnostics.push(Diagnostic::not_in_value_set(
                    false,
                    &reason,
                    self.path("code"),
                    Some(i),
                ));
                diagnostics.push(
                    Diagnostic::new(
                        Severity::Error,
                        "invalid",
                        "invalid-data",
                        "Terminology_TX_System_ValueSet2",
                        msg,
                    )
                    .with_expression(Some(self.path("system")))
                    .with_coding_index(Some(i))
                    .with_summary(true),
                );
                messages.push(reason);
                messages.push(msg.clone());
                return None;
            }
            if *issue_field == "value-set-system" {
                diagnostics.push(
                    Diagnostic::new(
                        Severity::Error,
                        "invalid",
                        "invalid-data",
                        "Terminology_TX_System_ValueSet2",
                        msg,
                    )
                    .with_expression(Some(self.path("system")))
                    .with_coding_index(Some(i))
                    .with_summary(true),
                );
                messages.push(msg.clone());
                return None;
            }
            let expr = self.path(issue_field);
            let (tx, id) = match (*code, *issue_field) {
                ("invalid", "display") if c.retired_display => {
                    ("display-comment", "INACTIVE_DISPLAY_FOUND")
                }
                ("invalid", "display") => (
                    "invalid-display",
                    if c.unfixed_display {
                        "Display_Name_Not_Fixed_use_Supplement"
                    } else if c.no_known_display {
                        "NO_KNOWN_DISPLAY"
                    } else if c.display_unavailable {
                        "NO_VALID_DISPLAY_FOUND_NONE_FOR_LANG_ERR"
                    } else if c.display_whitespace {
                        "Display_Name_WS_for__should_be_one_of__instead_of"
                    } else {
                        "Display_Name_for__should_be_one_of__instead_of"
                    },
                ),
                ("code-invalid", _) if c.outside => (
                    if cc.is_some() {
                        "this-code-not-in-vs"
                    } else {
                        "not-in-vs"
                    },
                    "None_of_the_provided_codes_are_in_the_value_set_one",
                ),
                ("code-invalid", _) => (
                    "invalid-code",
                    if c.unknown_in_version || msg.contains(" version '") {
                        "Unknown_Code_in_Version"
                    } else {
                        "Unknown_Code_in"
                    },
                ),
                ("business-rule", _) => ("code-rule", "ABSTRACT_CODE_NOT_ALLOWED"),
                ("not-found", _) if c.unknown.is_some() => ("not-found", "UNKNOWN_CODESYSTEM"),
                ("not-found", _) => ("cannot-infer", "UNABLE_TO_INFER_CODESYSTEM"),
                _ => ("invalid-data", ""),
            };
            let advisory = c.advisory_display && *issue_field == "display";
            let info = cc.is_some() && c.outside || c.unfixed_display || advisory;
            // (an abstract code refused stays an error beside a valid coding: check() raises
            // it as one, validate.js)
            let level = if info {
                Severity::Information
            } else if (c.valid || valid) && *code != "business-rule" {
                Severity::Warning
            } else {
                Severity::Error
            };
            // validate.js:1921 emits Unknown_Code_in_Version per coding without `ts` dedup when a
            // whole-system include checks the code (`deferred_membership.is_some()`); only the
            // fallback CodeSystem lookup (validate.js:1318) deduplicates by system|version#code.
            let dup_unknown_code = cc.is_some()
                && c.missing_code
                && *code == "code-invalid"
                && !c.outside
                && deferred_membership.is_none()
                && !seen_unknown_codes.insert((
                    c.coding.system().unwrap_or("").to_owned(),
                    c.coding.version().unwrap_or("").to_owned(),
                    c.coding.code().unwrap_or("").to_owned(),
                ));
            let in_summary =
                (!info || c.unfixed_display || advisory) && !(c.valid && c.retired_display);
            let tail = if *code == "code-invalid" && c.outside && cc.is_none() {
                &mut outside_tail
            } else {
                &mut *diagnostics
            };
            if !dup_unknown_code {
                tail.push(
                    Diagnostic::new(level, *code, tx, id, msg)
                        .with_expression(Some(&expr))
                        .with_coding_index(Some(i))
                        .with_summary(in_summary),
                );
            }
            if let Some(reason) = &c.provider_reason {
                tail.push(
                    Diagnostic::new(
                        Severity::Information,
                        "code-invalid",
                        "invalid-code",
                        "",
                        reason,
                    )
                    .with_expression(Some(&expr))
                    .with_coding_index(Some(i)),
                );
            }
            if in_summary && !messages.contains(msg) {
                messages.push(msg.clone())
            }
        }
        diagnostics.extend(deferred_membership);
        Some(outside_tail)
    }

    fn display(&self, state: &mut DiagnosticState, outside_tail: Vec<Diagnostic>) {
        let Self {
            p,
            cc,
            node,
            submitted,
            i,
            c,
            ..
        } = *self;
        let DiagnosticState {
            diagnostics,
            messages,
            ..
        } = state;
        let rejected_inside_vs = !c.outside
            && (c.excluded_inactive
                || c.issue
                    .as_ref()
                    .is_some_and(|(_, kind, _)| *kind == "business-rule"));
        if cc.is_some()
            && rejected_inside_vs
            && let (Some(n), Some(system), Some(code)) = (node, c.coding.system(), c.coding.code())
        {
            // (for CodeableConcept, validate.js emits `this-code-not-in-vs` information before
            // the fallback CodeSystem display check at validate.js:1194-1201 vs 1398)
            let message = outside_membership(n, system, code, submitted);
            diagnostics.push(Diagnostic::not_in_value_set(
                true,
                message,
                self.path("code"),
                Some(i),
            ));
        }
        if let Some(note) = &c.display_language_note {
            diagnostics.push(
                Diagnostic::new(
                    Severity::Information,
                    "invalid",
                    "invalid-display",
                    "NO_VALID_DISPLAY_FOUND_NONE_FOR_LANG_OK",
                    &note.text,
                )
                .with_expression(Some(self.path("display")))
                .with_coding_index(Some(i))
                .with_summary(true)
                .with_args(vec![
                    Some(note.display.clone()),
                    Some(note.system.clone()),
                    Some(note.code.clone()),
                    Some(note.effective_languages.clone()),
                    Some(note.default_display.clone()),
                ]),
            );
            messages.push(note.text.clone());
        }
        if let Some(msg) = &c.display_issue {
            let lenient = lenient_display(p) || (c.outside && c.display_unavailable);
            let (tx, id) = if c.retired_display {
                ("display-comment", "INACTIVE_DISPLAY_FOUND")
            } else {
                (
                    "invalid-display",
                    if c.unfixed_display {
                        "Display_Name_Not_Fixed_use_Supplement"
                    } else if c.no_known_display {
                        "NO_KNOWN_DISPLAY"
                    } else if c.display_unavailable {
                        if c.outside {
                            "NO_VALID_DISPLAY_AT_ALL"
                        } else {
                            "NO_VALID_DISPLAY_FOUND_NONE_FOR_LANG_ERR"
                        }
                    } else if c.display_whitespace {
                        "Display_Name_WS_for__should_be_one_of__instead_of"
                    } else {
                        "Display_Name_for__should_be_one_of__instead_of"
                    },
                )
            };
            diagnostics.push(
                Diagnostic::new(
                    if c.advisory_display {
                        Severity::Information
                    } else if lenient {
                        Severity::Warning
                    } else {
                        Severity::Error
                    },
                    "invalid",
                    tx,
                    id,
                    msg,
                )
                .with_expression(Some(self.path("display")))
                .with_coding_index(Some(i))
                .with_summary(true),
            );
            messages.push(msg.clone());
        }
        diagnostics.extend(outside_tail);
        if cc.is_none()
            && rejected_inside_vs
            && let (Some(n), Some(system), Some(code)) = (node, c.coding.system(), c.coding.code())
        {
            let message = outside_membership(n, system, code, submitted);
            diagnostics.push(Diagnostic::not_in_value_set(
                false,
                &message,
                self.path("code"),
                Some(i),
            ));
            messages.push(message);
        }
        if let Some(message) = &c.inactive_display {
            let lenient = lenient_display(p);
            diagnostics.push(
                Diagnostic::new(
                    if c.advisory_display {
                        Severity::Information
                    } else if lenient {
                        Severity::Warning
                    } else {
                        Severity::Error
                    },
                    "invalid",
                    "display-comment",
                    "INACTIVE_DISPLAY_FOUND",
                    message,
                )
                .with_expression(Some(self.path("display")))
                .with_coding_index(Some(i))
                .with_summary(true),
            );
            messages.push(message.clone());
        }
    }

    fn extensions_and_status(&self, state: &mut DiagnosticState) {
        let Self {
            p,
            cc,
            node,
            valid,
            i,
            c,
            ..
        } = *self;
        let DiagnosticState {
            parts,
            diagnostics,
            status_diagnostics,
            messages,
            ..
        } = state;
        // tx/workers/validate.js:1211-1215 runs `checkCodingExtensions` then `checkCodeIssues`
        // after display validation (`checkDisplays`), so display errors precede ICD-11 axis
        // warnings.
        for (index, id, text) in &c.extension_errors {
            let expression = self.path(&format!("extension[{index}]"));
            diagnostics.push(
                Diagnostic::new(Severity::Error, "invalid", "invalid-data", *id, text)
                    .with_expression(Some(expression))
                    .with_coding_index(Some(i))
                    .with_summary(true),
            );
            messages.push(text.clone());
        }
        for code_issue in &c.code_issues {
            diagnostics.push(
                Diagnostic::new(
                    Severity::from_str_or_warning(
                        field(code_issue, "severity").unwrap_or("warning"),
                    ),
                    field(code_issue, "code").unwrap_or("business-rule"),
                    field(code_issue, "type").unwrap_or("code-rule"),
                    field(code_issue, "id").unwrap_or(""),
                    field(code_issue, "text").unwrap_or(""),
                )
                .with_expression(Some(self.path("code")))
                .with_coding_index(Some(i)),
            );
        }
        if !c.inactive && c.status.as_deref() == Some("deprecated") {
            let code = c.coding.code().unwrap_or_default();
            let message =
                format!("The concept '{code}' is deprecated and its use should be reviewed");
            // on the input as a whole, nothing for a bare code (validate.js: issuePath)
            let expression = if cc.is_some() {
                Some("CodeableConcept")
            } else {
                arg(p, "coding").is_some().then_some("Coding")
            };
            // (reported with the inactive status, once the codings are: validate.js)
            status_diagnostics.push(
                Diagnostic::new(
                    Severity::Warning,
                    "business-rule",
                    "code-comment",
                    "DEPRECATED_CONCEPT_FOUND",
                    &message,
                )
                .with_expression(expression)
                .with_coding_index(Some(i))
                .with_summary(true)
                .with_args(vec![None, Some(code.to_owned())]),
            );
            messages.push(message);
        }
        if state.reported_inactive == Some(i) {
            let code = c.coding.code().unwrap_or_default();
            let status = c.status.as_deref().unwrap_or("inactive");
            let additional = if matches!(status, "inactive" | "DISCOURAGED") {
                ""
            } else {
                " and inactive"
            };
            let message = format!(
                "The concept '{code}' has a status of {status}{additional} and its use should be reviewed"
            );
            // FHIRsmith reports the inactive status once the codings, the membership summary
            // and the value set's own problems are reported (validate.js, `inactive.value`)
            status_diagnostics.push(
                Diagnostic::new(
                    Severity::Warning,
                    "business-rule",
                    "code-comment",
                    "INACTIVE_CONCEPT_FOUND",
                    &message,
                )
                .with_expression(Some(self.path("")))
                .with_coding_index(Some(i))
                .with_summary(true),
            );
            messages.push(message);
        }
        if !valid
            && !(node.is_some() && flag(p, "valueset-membership-only"))
            && let Some(s) = &c.unknown
        {
            parts.push(Param::value(
                "x-unknown-system",
                "valueCanonical",
                s.clone(),
            ))
        }
    }
}

fn localise_validation(
    p: &Value,
    target: &PreparedTarget,
    diagnostics: &mut [Diagnostic],
    messages: &mut Vec<String>,
) -> Option<Param<'static>> {
    if diagnostics.is_empty() && messages.is_empty() {
        return None;
    }
    // Localize typed diagnostics once before boundary serialization, then localize and
    // UTF-16 sort summary messages using the exact diagnostic translation pairs.
    // Mirror `tx/workers/validate.js:315-316`: when no HTTP `Accept-Language` or
    // `Content-Language` header was supplied, fall back to `ValueSet.language` for message
    // localization (`HTTPLanguages`).
    let vs_localise_p = (arg(p, "__Accept-Language").is_none()
        && arg(p, "__Content-Language").is_none())
    .then(|| {
        target
            .resolved
            .as_ref()
            .and_then(|(def, _)| field(def, "language"))
            .filter(|l| !l.trim().is_empty())
            .map(|language| {
                parameters(vec![
                    json!({"name":"__Accept-Language", "valueString":language}),
                ])
            })
    })
    .flatten();
    let localise_p = vs_localise_p.as_ref().unwrap_or(p);
    // JS pushes the unversioned include failure once per coding directly
    // into the summary. Other messages are added only once.
    if messages.len() > 1 {
        messages.sort_by(|a, b| a.encode_utf16().cmp(b.encode_utf16()));
        messages.dedup();
        let mut seen = HashSet::new();
        let unique = messages.len();
        for d in diagnostics
            .iter()
            .filter(|d| d.message_id == "UNKNOWN_CODESYSTEM" && d.in_summary)
        {
            if !seen.insert(&d.text) {
                messages.push(d.text.clone());
            }
        }
        if unique != messages.len() {
            messages.sort_by(|a, b| a.encode_utf16().cmp(b.encode_utf16()));
        }
    }
    let translation_pairs = localise_diagnostics(diagnostics, localise_p, &[]);
    if !messages.is_empty() {
        localise_summary_messages(messages, &translation_pairs);
        return Some(Param::value("message", "valueString", messages.join("; ")));
    }
    None
}

fn consolidate_unknown_markers(parts: &mut Vec<Param<'static>>, any_matched: bool) {
    // Every distinct unknown system in the order first seen, named for the whole result:
    // `x-unknown-system` when no coding is in the value set or might be (none matched, none
    // of a system the value set includes that is unavailable), else
    // `x-caused-by-unknown-system` (validate.js:1515-1522; parameters.js addParamCanonical
    // keeps distinct values per name, b35799fc).
    let marker = |q: &Param| matches!(&*q.name, "x-unknown-system" | "x-caused-by-unknown-system");
    if let Some(first) = parts.iter().position(marker) {
        let caused = any_matched || parts.iter().any(|q| q.name == "x-caused-by-unknown-system");
        let name = if caused {
            "x-caused-by-unknown-system"
        } else {
            "x-unknown-system"
        };
        let mut seen = HashSet::new();
        let mut values = Vec::new();
        for q in parts.iter() {
            if marker(q)
                && let Some((_, v)) = q.typed()
                && let Some(s) = v.as_str()
                && seen.insert(s)
            {
                values.push(v.clone());
            }
        }
        parts.retain(|q| !marker(q));
        for (idx, value) in values.into_iter().enumerate() {
            parts.insert(first + idx, Param::value(name, "valueCanonical", value));
        }
    }
}

fn assemble_params(
    view: &View,
    orig_p: &Value,
    target: &PreparedTarget,
    results: Vec<Checked>,
) -> Tx<Params<'static>> {
    let p = target.params(orig_p);
    let resolved = &target.resolved;
    let node = resolved.as_ref().map(|(_, n)| n.as_ref());
    let view = node.map(|n| &n.view).unwrap_or(view);
    let cc = arg(p, "codeableConcept");
    let codings = &target.codings;
    let named = target.named.as_deref();
    let named_version = target.named_version.as_str();
    let started = target.started;
    let any_member = results.iter().any(|c| c.valid);
    let hard_error = results.iter().any(|c| {
        !c.valid
            && c.issue
                .as_ref()
                .is_some_and(|(_, _, f)| *f == "display" || c.missing_code)
    });
    let version_error = results.iter().any(|c| !c.version_problems.is_empty());
    let extension_error = results.iter().any(|c| !c.extension_errors.is_empty());
    let eligible = any_member && !hard_error && !extension_error;
    let valid = eligible && !version_error;
    let display_rejection = |c: &&Checked| {
        !c.excluded_inactive
            && c.issue
                .as_ref()
                .is_some_and(|(_, _, field)| *field == "display")
    };
    // the first coding in the value set, a wrong display or not (validate.js: the display
    // goes with the code that's reported, the first coding that's in the value set)
    let selected = results
        .iter()
        .find(|c| c.valid || display_rejection(c))
        .unwrap_or(&results[0]);
    let mut parts = vec![Param::value("result", "valueBoolean", valid)];
    // (a CodeableConcept's coding found only in the coding's own version, not in the one
    // the validation resolved, is in no value set: checkCodeableConcept reports no coding)
    let identified_member = results.iter().any(|c| {
        c.valid
            && !c
                .version_problems
                .iter()
                .any(|v| v.id == "Unknown_Code_in_Version")
    });
    if cc.is_none() || identified_member || display_rejection(&selected) {
        let project_identity = cc.is_none() || !selected.binding_unavailable;
        if project_identity && let Some(v) = selected.coding.system() {
            parts.push(Param::value("system", "valueUri", v.to_owned()));
        }
        if let Some(v) = &selected.normalized {
            parts.push(Param::value("normalized-code", "valueCode", v.clone()))
        }
        // a coding that is not in the value set is reported with the version the request
        // gave it, else the version of the code system the code was found in, not one it
        // was only resolved to (FHIRsmith validate.js tver and `prov.version()`); one that
        // is, but with a wrong display, with the version it was found in (pver)
        // (only membership asked, and the code not in the value set: the code system is
        // not read for it, so no version of its own and no display: validate.js
        // membershipOnly)
        let membership_outside =
            selected.outside && !selected.valid && flag(p, "valueset-membership-only");
        if project_identity && let Some(v) = selected.coding.code() {
            parts.push(Param::value("code", "valueCode", v.to_owned()));
        }
        let version = if membership_outside {
            selected.stated_version.as_deref()
        } else if !selected.valid && !display_rejection(&selected) {
            selected
                .stated_version
                .as_deref()
                .or_else(|| selected.found.then(|| selected.coding.version()).flatten())
        } else {
            selected.coding.version()
        };
        if let Some(v) = version {
            parts.push(Param::value("version", "valueString", v.to_owned()));
        }
        if !membership_outside && let Some(v) = selected.coding.display() {
            parts.push(Param::value("display", "valueString", v.to_owned()));
        }
        if project_identity && let Some((name, value)) = &selected.alias_form {
            parts.push(Param::value(name.clone(), "valueCode", value.clone()))
        }
        if selected.inactive {
            parts.push(Param::value("inactive", "valueBoolean", true));
        }
        if let Some(status) = &selected.status
            && status != "inactive"
        {
            parts.push(Param::value("status", "valueCode", status.clone()));
        }
    } else if results
        .iter()
        .any(|c| !c.inactive && c.status.as_deref() == Some("deprecated"))
    {
        // (a deprecated coding is reported whether or not a coding is: validate.js adds the
        // status parameter with DEPRECATED_CONCEPT_FOUND)
        parts.push(Param::value("status", "valueCode", "deprecated"));
    }
    let mut diagnostics: Vec<Diagnostic> = vec![];
    let status_diagnostics: Vec<Diagnostic> = vec![];
    let messages: Vec<String> = vec![];
    let membership_unknown = false;
    // An unknown version named by a coding that is not in the value set did not cause the
    // failure: validate.js reports it as x-unknown-system when no coding is (`ok === false`)
    let unknown_marker = if results
        .iter()
        .all(|c| (c.outside || c.missing_code || c.excluded_inactive) && !c.binding_unavailable)
    {
        "x-unknown-system"
    } else {
        "x-caused-by-unknown-system"
    };
    let unknown_markers = HashSet::new();
    let seen_unknown_systems = HashSet::new();
    let seen_unknown_codes = HashSet::new();
    // FHIRsmith keeps one `inactive` record for the request and emits INACTIVE_CONCEPT_FOUND once:
    // matched/fallback inactive codings keep the first (`!inactive.value`, validate.js:1342,1971),
    // whereas codings excluded by `activeOnly` / `compose.inactive=false` overwrite `inactive`
    // unconditionally (validate.js:1957,2022,2118,2210).
    let mut reported_inactive: Option<usize> = None;
    for (i, c) in results.iter().enumerate() {
        if c.inactive && (reported_inactive.is_none() || c.excluded_inactive) {
            reported_inactive = Some(i);
        }
    }
    // tx/workers/validate.js:1102 checks the root ValueSet's canonical status before iterating
    // codings, so MSG_RETIRED/MSG_DRAFT/etc. on the root ValueSet precedes version/coding issues.
    if let Some((vs, n)) = resolved
        && let Some(url) = &n.canonical
    {
        release_issue(vs, url, vs, &mut diagnostics);
    }
    let mut state = DiagnosticState {
        parts,
        diagnostics,
        status_diagnostics,
        messages,
        membership_unknown,
        unknown_marker,
        unknown_markers,
        seen_unknown_systems,
        seen_unknown_codes,
        version_messages: HashSet::new(),
        reported_inactive,
    };
    for (i, c) in results.iter().enumerate() {
        CodingDiagnostics {
            view,
            p,
            cc,
            resolved: resolved.as_ref(),
            node,
            submitted: &codings[i],
            named,
            any_member,
            valid,
            i,
            c,
        }
        .emit(&mut state)?;
    }
    let DiagnosticState {
        mut parts,
        mut diagnostics,
        status_diagnostics,
        mut messages,
        membership_unknown,
        seen_unknown_systems,
        ..
    } = state;
    if !valid
        && cc.is_some()
        && let Some(n) = node
        && !membership_unknown
        && results.iter().all(|c| {
            c.outside
                || c.missing_code
                || c.unknown.is_some()
                || c.excluded_inactive
                || c.issue
                    .as_ref()
                    .is_some_and(|(_, kind, _)| *kind == "business-rule")
                || c.issue
                    .as_ref()
                    .is_some_and(|(_, _, field)| *field == "input")
        })
    {
        let canonical = n.canonical.as_deref().unwrap_or("(unidentified)");
        let msg = format!("No valid coding was found for the value set '{canonical}'");
        diagnostics.push(
            Diagnostic::new(
                Severity::Error,
                "code-invalid",
                "not-in-vs",
                "TX_GENERAL_CC_ERROR_MESSAGE",
                &msg,
            )
            .with_summary(true)
            .with_args(vec![Some(canonical.to_owned())]),
        );
        messages.push(msg);
    }
    // A CodeSystem validation none of whose codings is of the code system it names: they are
    // not in its value set, said only when nothing else is an error (validate.js
    // checkCodeableConcept, `internallyDefined`)
    if let Some(system) = named
        && results.iter().all(|c| c.outside)
        && !has_error(&diagnostics)
    {
        let value_set = view
            .release_metadata("CodeSystem", system, ver(named_version))
            .and_then(|cs| field(&cs, "valueSet").map(str::to_owned))
            .unwrap_or_else(|| format!("{system}/vs"));
        let value_set = if named_version.is_empty() {
            value_set
        } else {
            format!("{value_set}|{named_version}")
        };
        let (id, message, expression, args) = if cc.is_some() {
            (
                "TX_GENERAL_CC_ERROR_MESSAGE",
                format!("No valid coding was found for the value set '{value_set}'"),
                None,
                Some(vec![Some(value_set.clone())]),
            )
        } else {
            let c = &codings[0];
            let mut given = field(c, "system").unwrap_or_default().to_owned();
            if let Some(version) = field(c, "version") {
                given = format!("{given}|{version}");
            }
            given = format!("{given}#{}", field(c, "code").unwrap_or_default());
            if let Some(display) = field(c, "display") {
                given = format!("{given} ('{display}')");
            }
            (
                "None_of_the_provided_codes_are_in_the_value_set_one",
                format!("The provided code '{given}' is not in the value set '{value_set}'"),
                Some(if arg(p, "coding").is_some() {
                    "Coding.code"
                } else {
                    "code"
                }),
                None,
            )
        };
        let mut diag = Diagnostic::new(Severity::Error, "code-invalid", "not-in-vs", id, &message)
            .with_expression(expression)
            .with_summary(true);
        if let Some(a) = args {
            diag = diag.with_args(a);
        }
        diagnostics.push(diag);
        messages.push(message);
    }
    // the value set's own problems, when the code is not in it (validate.js: `ok === false`;
    // a member with a wrong display is not)
    let in_value_set = results
        .iter()
        .any(|c| !c.outside && !c.missing_code && c.unknown.is_none());
    if !valid && !membership_unknown && !in_value_set {
        let invalid = match node {
            Some(node) => node.invalid_messages()?,
            None => Vec::new(),
        };
        for message in &invalid {
            diagnostics.push(
                Diagnostic::new(
                    Severity::Error,
                    "invalid",
                    "vs-invalid",
                    "VALUESET_INVALID_FOR_VALIDATION",
                    message,
                )
                .with_summary(true),
            );
            messages.push(message.clone());
        }
    }
    diagnostics.extend(status_diagnostics);
    if cc.is_some() {
        diagnostics.extend(check_codings_diagnostics(view, codings)?);
    }
    // A CodeableConcept another coding of which is in the value set: a coding whose code
    // system is not available does not veto that membership also when the result is false
    // for another reason; its error is a warning (validate.js #2272, `matchedCodings`).
    // (a coding whose code is in the value set is matched whatever its display: validate.js
    // check() is true for it, and the display is checked after)
    // (not an inactive code activeOnly leaves out, nor an abstract code refused: check()
    // is false for those)
    let matched = |c: &Checked| {
        (c.valid || display_rejection(&c))
            && !c.piped
            && !c.excluded_inactive
            && !c
                .issue
                .as_ref()
                .is_some_and(|(_, kind, _)| *kind == "business-rule")
    };
    let any_matched = results.iter().any(matched);
    if cc.is_some() && any_matched && !valid {
        for (j, (coding, checked)) in codings.iter().zip(&results).enumerate() {
            // (of a CodeSystem validation, a coding of the code system named was checked)
            let Some(system) = field(coding, "system")
                .filter(|system| !matched(checked) && named != Some(*system))
            else {
                continue;
            };
            let unavailable = match field(coding, "version") {
                Some(v) => format!("{system}|{v}"),
                None => system.to_owned(),
            };
            downgrade_unknown_system_for_matched_cc(
                &mut diagnostics,
                &mut messages,
                j,
                &unavailable,
                node.is_some(),
            );
        }
    }
    if !seen_unknown_systems.is_empty() {
        let unknown_urls: HashSet<&str> = seen_unknown_systems
            .iter()
            .filter_map(|s| s.split('|').next())
            .collect();
        let severity = if valid {
            Severity::Warning
        } else {
            Severity::Error
        };
        for (vurl, why) in view.ecosystem_problems() {
            if vurl
                .split('|')
                .next()
                .is_some_and(|u| unknown_urls.contains(u))
            {
                let text = crate::ecosystem::unavailable_message(&vurl, &why);
                diagnostics.push(
                    Diagnostic::new(
                        severity,
                        "transient",
                        "not-found",
                        "ECOSYSTEM_SERVER_UNAVAILABLE",
                        &text,
                    )
                    .with_summary(!valid),
                );
                if !valid {
                    messages.push(text);
                }
            }
        }
    }
    // Queries on typed Diagnostic fields before localization & JSON rendering.
    let found_elsewhere = has_unknown_code_in_version(&diagnostics);
    let any_error = has_error(&diagnostics);
    parts.extend(localise_validation(
        p,
        target,
        &mut diagnostics,
        &mut messages,
    ));
    if let Some(v) = cc {
        let mut projected = v.clone();
        // (a coding of another system than the one a CodeSystem validation names is outside
        // its value set even when its own code system has the code)
        if let Some(codings) = projected["coding"].as_array_mut() {
            for (coding, checked) in codings.iter_mut().zip(&results) {
                let other_system = named.is_some_and(|s| field(coding, "system") != Some(s));
                // The reference adds the resolved version after validating an
                // out-of-set code against a known provider. Successful members
                // echo their original Coding, as do missing codes or providers.
                // (an inactive code activeOnly leaves out is outside it too; a membership-only
                // check looks at no code system)
                let refused = checked
                    .issue
                    .as_ref()
                    .is_some_and(|(_, kind, _)| *kind == "business-rule");
                if (checked.outside
                    || other_system
                    || checked.excluded_inactive
                    || refused
                    || (checked.binding_unavailable && checked.found))
                    && !flag(p, "valueset-membership-only")
                    && checked.unknown.is_none()
                    && !checked.missing_code
                    && checked.fragment_warning.is_none()
                    && coding["version"].is_null()
                    && let Some(version) = checked.coding.version()
                {
                    coding["version"] = version.into()
                }
            }
        }
        parts.push(Param::value(
            "codeableConcept",
            "valueCodeableConcept",
            projected,
        ))
    }
    if !diagnostics.is_empty() {
        parts.push(Param::resource(
            "issues",
            outcome_from_diagnostics(&diagnostics),
        ))
    }
    if flag(p, "diagnostics") {
        parts.push(Param::value(
            "diagnostics",
            "valueString",
            format!(
                "Validated {} coding(s) in {} microseconds",
                codings.len(),
                started.elapsed().as_micros()
            ),
        ))
    }
    // FHIRsmith's order (tx/workers/validate.js checkCodeableConcept): result, system, the
    // unknown-system markers, normalized-code, code and its alias form, version, display,
    // then the rest as added. A coding that is not in the value set but was found in its code
    // system has its version added while that code system is consulted, so first.
    let alias = selected.alias_form.as_ref().map(|(name, _)| name.as_str());
    let rank = |q: &Param| match Some(&*q.name) {
        // (the version of a coding that is not in the value set (validate.js check() is not
        // true for it) but was found when looked up again: added then, so first)
        Some("version")
            if cc.is_none()
                && !valid
                && ((!matched(selected) && selected.found)
                    // (or found only in the coding's own version, once not in the one
                    // resolved: checkCodeableConcept `lookupVersion`)
                    || (selected.coding.display().is_some() && found_elsewhere))
                && !flag(p, "valueset-membership-only") =>
        {
            0
        }
        Some("result") => 1,
        Some("system") => 2,
        Some("x-unknown-system" | "x-caused-by-unknown-system") => 3,
        Some("normalized-code") => 4,
        Some("code") => 5,
        name if name.is_some() && name == alias => 6,
        Some("version") => 7,
        Some("display") => 8,
        _ => 9,
    };
    // When a CodeableConcept has both a matching coding (`valid` before error check) and an
    // error on another coding (e.g. abstract code), any unknown system coding still emits
    // `x-caused-by-unknown-system` (validate.js:1492 `else if (!valid)`).
    if valid && any_error && !(node.is_some() && flag(p, "valueset-membership-only")) {
        for c in &results {
            if let Some(s) = &c.unknown {
                parts.push(Param::value(
                    "x-caused-by-unknown-system",
                    "valueCanonical",
                    s.clone(),
                ));
            }
        }
    }
    consolidate_unknown_markers(&mut parts, any_matched);
    // The result is false when anything is an error (validate.js checkCodeableConcept:
    // `ok === true && !op.hasErrors()`)
    // A version problem on an unmatched coding can have been downgraded
    // to a warning. Only remaining errors can veto a matched concept.
    let final_valid = resolve_result_validity(eligible, &diagnostics);
    if final_valid && !valid {
        parts.retain(|p| !matches!(&*p.name, "x-unknown-system" | "x-caused-by-unknown-system"));
    }
    if final_valid != valid
        && let Some(result) = parts.iter_mut().find(|q| q.name == "result")
    {
        result.set_value(final_valid.into());
    }
    parts.sort_by_key(rank);
    Ok(Params::new(parts))
}

#[cfg(test)]
thread_local! {
    /// The steps `check_codings` takes: each coding grouped, each group and candidate visited,
    /// each finding added (tests: no more than the answer's size).
    pub(super) static CHECK_CODINGS_STEPS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}
#[inline]
fn check_codings_step(_n: usize) {
    #[cfg(test)]
    CHECK_CODINGS_STEPS.with(|s| s.set(s.get() + _n));
}

#[cfg(test)]
pub(super) fn check_codings(view: &View, codings: &[Value]) -> Tx<Vec<Value>> {
    Ok(check_codings_diagnostics(view, codings)?
        .iter()
        .map(Diagnostic::to_issue_json)
        .collect())
}

/// What the ConceptMaps say about the codings of a CodeableConcept together: hints and
/// warnings only (tx/workers/check-codings.js, the server side of the core validator's
/// TranslationValidator). Each coding is read forwards through the maps from its system to
/// the system of each other coding; one finding names every map that says it.
fn check_codings_diagnostics(view: &View, codings: &[Value]) -> Tx<Vec<Diagnostic>> {
    let codings: Vec<&Value> = codings
        .iter()
        .filter(|c| field(c, "system").is_some() && field(c, "code").is_some())
        .collect();
    if codings.len() < 2 {
        return Ok(vec![]);
    }
    // each coding described once, and the codings grouped by the system (and version)
    // they name, in the order the groups first appear
    let described: Vec<String> = codings
        .iter()
        .map(|c| {
            let system = field(c, "system").unwrap();
            let code = field(c, "code").unwrap();
            match field(c, "version") {
                Some(v) => format!("{system}|{v}#{code}"),
                None => format!("{system}#{code}"),
            }
        })
        .collect();
    struct Group<'a> {
        target: crate::engine::translate::CodingTarget<'a>,
        members: Vec<usize>,
        /// each code's positions in `members`
        by_code: HashMap<&'a str, Vec<usize>>,
    }
    let mut groups: Vec<Group<'_>> = vec![];
    let mut group_of: HashMap<String, usize> = HashMap::new();
    for (j, other) in codings.iter().enumerate() {
        let system = field(other, "system").unwrap();
        let dest = match field(other, "version") {
            Some(v) => format!("{system}|{v}"),
            None => system.to_owned(),
        };
        let g = *group_of.entry(dest.clone()).or_insert_with(|| {
            groups.push(Group {
                target: crate::engine::translate::CodingTarget::new(dest),
                members: vec![],
                by_code: HashMap::new(),
            });
            groups.len() - 1
        });
        let group = &mut groups[g];
        group
            .by_code
            .entry(field(other, "code").unwrap())
            .or_default()
            .push(group.members.len());
        group.members.push(j);
    }
    // (message id, source, other, detail) -> maps, in the order first found
    type FindingKey = (&'static str, String, String, String);
    let mut findings: Vec<(FindingKey, Vec<String>)> = vec![];
    let mut found: HashMap<FindingKey, usize> = HashMap::new();
    let mut add = |key: FindingKey, map: &str| {
        check_codings_step(1);
        let at = match found.get(&key) {
            Some(&i) => i,
            None => {
                found.insert(key.clone(), findings.len());
                findings.push((key, vec![]));
                findings.len() - 1
            }
        };
        if !findings[at].1.iter().any(|m| m == map) {
            findings[at].1.push(map.to_owned());
        }
    };
    for (i, source) in codings.iter().enumerate() {
        // the groups of the other codings, in the order the other codings name them
        let mut targets: Vec<(usize, &mut Group<'_>)> = groups
            .iter_mut()
            .filter_map(|g| {
                let first = g.members.iter().copied().find(|&j| j != i)?;
                Some((first, g))
            })
            .collect();
        targets.sort_by_key(|(first, _)| *first);
        let src = &described[i];
        for (_, group) in targets {
            // what the maps say from the source to the group's system: nothing, mostly, and
            // then its codings are not visited
            let statements = crate::engine::translate::statements(view, source, &mut group.target)?;
            if statements.is_empty() {
                continue;
            }
            // the group's codings but the source: positions k in `candidates`
            let candidates: Vec<usize> =
                group.members.iter().copied().filter(|&j| j != i).collect();
            check_codings_step(1 + candidates.len());
            let own = group.members.iter().position(|&j| j == i);
            // a position in `members` as one in `candidates`
            let shift = |m: usize| match own {
                Some(o) if m > o => Some(m - 1),
                Some(o) if m == o => None,
                _ => Some(m),
            };
            for st in statements {
                let mut confirmed = vec![false; candidates.len()];
                let mut denied = vec![false; candidates.len()];
                let mut any_confirmed = false;
                let mut mapped: Vec<&str> = vec![];
                for (code, not_related) in &st.targets {
                    if !not_related && !mapped.contains(&code.as_str()) {
                        mapped.push(code);
                    }
                    for k in group
                        .by_code
                        .get(code.as_str())
                        .into_iter()
                        .flatten()
                        .filter_map(|&m| shift(m))
                    {
                        if *not_related {
                            denied[k] = true;
                        } else {
                            confirmed[k] = true;
                            any_confirmed = true;
                        }
                    }
                }
                for (k, &j) in candidates.iter().enumerate() {
                    if denied[k] && !confirmed[k] {
                        add(
                            (
                                "TRANSLATION_WARNING_DENIED",
                                src.clone(),
                                described[j].clone(),
                                String::new(),
                            ),
                            &st.map,
                        );
                    }
                }
                if any_confirmed {
                    continue;
                }
                if st.no_map {
                    let others = candidates
                        .iter()
                        .map(|&j| described[j].as_str())
                        .collect::<Vec<_>>()
                        .join(", ");
                    let system = field(codings[candidates[0]], "system").unwrap().to_owned();
                    add(
                        ("TRANSLATION_WARNING_NOMAP", src.clone(), others, system),
                        &st.map,
                    );
                } else if !mapped.is_empty() {
                    mapped.sort_unstable();
                    let codes = mapped.join(", ");
                    for (k, &j) in candidates.iter().enumerate() {
                        if !denied[k] {
                            add(
                                (
                                    "TRANSLATION_WARNING_OTHER",
                                    src.clone(),
                                    described[j].clone(),
                                    codes.clone(),
                                ),
                                &st.map,
                            );
                        }
                    }
                }
            }
        }
    }
    Ok(findings
        .into_iter()
        .map(|((id, source, other, detail), mut maps)| {
            maps.sort();
            let one = maps.len() == 1;
            let (noun, maps) = (
                if one { "ConceptMap" } else { "ConceptMaps" },
                maps.join(", "),
            );
            let head = format!(
                "This CodeableConcept has the codes {source} and {other}, but the {noun} {maps}"
            );
            let msg = match id {
                "TRANSLATION_WARNING_NOMAP" => format!(
                    "{head} {} that {source} has no mapping to {detail}",
                    if one { "says" } else { "say" }
                ),
                "TRANSLATION_WARNING_DENIED" => format!(
                    "{head} {} that {source} is not related to {other}",
                    if one { "says" } else { "say" }
                ),
                _ => format!(
                    "{head} {} {source} to {detail}. Check that these codes belong together",
                    if one { "maps" } else { "map" }
                ),
            };
            let severity = if id == "TRANSLATION_WARNING_OTHER" {
                Severity::Information
            } else {
                Severity::Warning
            };
            Diagnostic::new(severity, "business-rule", "code-comment", id, msg)
                .with_expression(Some("CodeableConcept"))
        })
        .collect())
}
