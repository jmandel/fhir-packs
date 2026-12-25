//! `$validate-code` validation engine for `ValueSet` and `CodeSystem`.
//!
//! Organized into cohesive submodules:
//! - [`diagnostic`]: typed [`Diagnostic`](diagnostic::Diagnostic) records, CodeableConcept
//!   severity downgrades, localization, and pure decision helpers
//! - [`display`]: display selection, designation matching, and display verification
//! - [`inspect`]: per-coding inspection, version resolution, and filter rejection diagnostics
//! - [`request`]: request orchestration, CodeableConcept aggregation, ConceptMap checks, and
//!   boundary serialization
use super::*;

mod diagnostic;
mod display;
mod inspect;
mod request;
#[cfg(test)]
mod tests;

pub(super) use diagnostic::issue;
pub(super) use inspect::unknown_system_diagnostic;
pub(super) use request::{BatchTargets, validate};

pub(super) fn require_input(kind: &str, p: &Value) -> Tx<()> {
    if has_input(kind, p) {
        Ok(())
    } else {
        Err(missing_input(kind))
    }
}

/// Whether the parameters name something to validate, as tx/workers/validate.js
/// extractCodedValue finds it: a coding or codeableConcept (of that type: it reads valueCoding
/// and valueCodeableConcept only), or a non-empty code with a system (a code system's `url` or
/// `system`, a value set's `system`) or a truthy `inferSystem`. A code system resource given as
/// `codeSystem` names none.
pub(crate) fn has_input(kind: &str, p: &Value) -> bool {
    let named = |name: &str| string(p, name).is_some_and(|v| !v.is_empty());
    arg(p, "coding").is_some_and(Value::is_object)
        || arg(p, "codeableConcept").is_some_and(Value::is_object)
        || (named("code")
            && ((kind == "CodeSystem" && named("url"))
                || named("system")
                || arg(p, "inferSystem").is_some_and(|v| v != false && v != "" && !v.is_null())))
}

fn missing_input(kind: &str) -> TxError {
    let message = if kind == "ValueSet" {
        "Unable to find code to validate (looked for coding | codeableConcept | code+system | code+inferSystem in parameters"
    } else {
        "Unable to find code to validate (looked for coding | codeableConcept | code in parameters)"
    };
    let mut error = invalid(message).with_terminology("invalid-data", "");
    if kind == "ValueSet" {
        // FHIRsmith: 422 for a value set (tx/workers/validate.js:2442), 400 for a code system
        error.status = 422;
    }
    error
}

pub(super) fn coding(p: &Value) -> Tx<Value> {
    if let Some(c) = arg(p, "coding") {
        return Ok(c.clone());
    }
    let code = string(p, "code")
        .ok_or_else(|| invalid("A code, coding or codeableConcept is required"))?;
    let mut out = json!({"code":code});
    for (key, param) in [
        ("system", "system"),
        ("version", "systemVersion"),
        ("display", "display"),
    ] {
        if let Some(v) = string(p, param) {
            out[key] = v.into()
        }
    }
    Ok(out)
}

pub(super) fn system<'a>(p: &'a Value, c: &'a Value, cs_route: bool) -> Option<&'a str> {
    field(c, "system")
        .or_else(|| string(p, "system"))
        .or_else(|| {
            if cs_route {
                string(p, "url").or_else(|| arg(p, "codeSystem").and_then(|r| field(r, "url")))
            } else {
                None
            }
        })
}

/// FHIRsmith refuses a request whose displayLanguage names a language it does not know
/// (tx/params.js, displayLanguage): every operation, before anything else is read.
pub(super) fn check_display_language(view: &View, p: &Value) -> Tx<()> {
    if let Some(language) = string(p, "displayLanguage")
        && crate::LanguagePreferences::parse_raw(language)
            .ranges()
            .iter()
            .any(|&(tag, _)| {
                !tag.is_empty() && tag != "*" && view.display_language_problem(tag).is_some()
            })
    {
        return Err(TxError::new(
            400,
            "processing",
            format!("Invalid displayLanguage: '{language}'"),
        )
        .with_terminology("invalid-display", "INVALID_DISPLAY_NAME"));
    }
    Ok(())
}
