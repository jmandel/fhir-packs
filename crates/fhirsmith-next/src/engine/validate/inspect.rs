//! Per-coding inspection, version resolution, filter rejection diagnostics, and membership checks.
use super::diagnostic::{VersionPrecedenceInput, resolve_version_precedence};
use super::display::evaluate_display;
use super::{missing_input, system};
use crate::engine::compose::{AcceptsMemo, Clause, FilterPlan, Key, Membership, Node, NodeId, ver};
use crate::engine::wire::{arg, field, flag, list, standards_status, string};
use crate::engine::{Tx, TxError, View, unsupported};
use crate::fact::{Extensions, Fact, Property};
use serde_json::Value;
use std::collections::{HashMap, HashSet};

#[derive(Clone)]
pub(super) struct VersionProblem {
    pub code: &'static str,
    pub kind: &'static str,
    pub id: &'static str,
    pub field: &'static str,
    pub message: String,
    pub marker: Option<String>,
    pub warning: bool,
}

/// Structured fields for `NO_VALID_DISPLAY_FOUND_NONE_FOR_LANG_OK`, enabling direct
/// `(message_id, args)` localization (including `{4}` default display for nl/ar/pt/tl).
#[derive(Clone, Debug)]
pub(super) struct DisplayLanguageNote {
    pub text: String,
    pub display: String,
    pub system: String,
    pub code: String,
    pub effective_languages: String,
    pub default_display: String,
}

/// Typed representation of the validated Coding's resolved identity and display,
/// replacing raw `serde_json::Value` mutation in `Checked`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct CheckedCoding {
    pub system: Option<String>,
    pub version: Option<String>,
    pub code: Option<String>,
    pub display: Option<String>,
}

impl CheckedCoding {
    pub fn from_value(v: &Value) -> Self {
        Self {
            system: field(v, "system").map(str::to_owned),
            version: field(v, "version").map(str::to_owned),
            code: field(v, "code").map(str::to_owned),
            display: field(v, "display").map(str::to_owned),
        }
    }

    pub fn system(&self) -> Option<&str> {
        self.system.as_deref()
    }

    pub fn version(&self) -> Option<&str> {
        self.version.as_deref()
    }

    pub fn code(&self) -> Option<&str> {
        self.code.as_deref()
    }

    pub fn display(&self) -> Option<&str> {
        self.display.as_deref()
    }
}

#[derive(Clone, Default)]
pub(super) struct Checked {
    /// a coding of `url|version`: found in that code system, not in the value set
    pub piped: bool,
    pub version_problems: Vec<VersionProblem>,
    /// The last of `version_problems` is an include of a version that is not there, reported
    /// after what the other includes said of the code (validate.js check(): `unknownIncludes`
    /// at the end, FHIRsmith 9a599627)
    pub unknown_include_last: bool,
    pub binding_unavailable: bool,
    pub coding: CheckedCoding,
    pub issue: Option<(String, &'static str, &'static str)>,
    pub valid: bool,
    pub inactive: bool,
    pub excluded_inactive: bool,
    pub status: Option<String>,
    pub version_needed: bool,
    pub inactive_display: Option<String>,
    pub display_issue: Option<String>,
    pub display_language_note: Option<DisplayLanguageNote>,
    pub display_unavailable: bool,
    /// The code system's displays are only advisory (UCUM): a display that is not one of them
    /// is only a hint (information), and does not make the code invalid (FHIRsmith fd98355a,
    /// validate.js displaySeverity)
    pub advisory_display: bool,
    /// The concept has no display in the requested languages, only other designations
    /// (NO_KNOWN_DISPLAY)
    pub no_known_display: bool,
    pub display_whitespace: bool,
    /// An abstract code outside the value set, refused (`abstract = false`): the message.
    pub abstract_outside: Option<String>,
    pub unfixed_display: bool,
    pub retired_display: bool,
    pub normalized: Option<String>,
    pub alias_form: Option<(String, String)>,
    pub unknown: Option<String>,
    pub outside: bool,
    pub missing_code: bool,
    pub provider_reason: Option<String>,
    /// Why the filter includes do not have the code: part of the message (`filterLocate` of
    /// the code system's provider, for a code it does not have or one outside the filter)
    pub filter_reasons: Vec<String>,
    /// An unknown code looked for only in lists or filters is reported as
    /// `Unknown_Code_in_Version` whether or not the code system has a version (validate.js
    /// check(); only checkConceptSet of a whole code system tells the two apart)
    pub unknown_in_version: bool,
    /// (message id, text): validate.js unknownInFragment
    pub fragment_warning: Option<(&'static str, String)>,
    /// Warning emitted when validating against a CodeSystem with content = "example"
    /// (validate.js:1207-1210): populates both an issue and the summary `message`.
    pub example_warning: Option<String>,
    /// Code was present in a stored-expansion-only ValueSet, but its CodeSystem (at the
    /// expansion row's version, if any) could not be resolved (validate.js:970-1002).
    pub stored_unknown_version: Option<Option<String>>,
    pub deprecated_occurrence: Option<String>,
    /// Issues the code system reports about the code (ICD-11 axis warnings).
    pub code_issues: Vec<Value>,
    /// Errors in a Coding extension the code system defines: index, message id, text.
    pub extension_errors: Vec<(usize, &'static str, String)>,
    /// The version the request gave for the coding (Coding.version, or systemVersion or
    /// version beside a bare code)
    pub stated_version: Option<String>,
    /// The code was found in a code system: a coding that is not in the value set reports
    /// that code system's version (FHIRsmith validate.js reports `prov.version()` only for a
    /// code it located, else the version the coding gave)
    pub found: bool,
    /// A message part with no issue of its own: the coding's version of a code system that is
    /// not installed at all, when the include pins another version
    pub unknown_stated_version: Option<String>,
}

/// `named`: of a CodeSystem validation, the code system it names and its version: a coding of
/// another system is not in the value set of all of it (validate.js makeVsForCS), and one of
/// it in another version does not match that value set's include
struct ResolvedCoding<'a> {
    code: &'a str,
    system: String,
    version: String,
    checked: Checked,
    other_system: bool,
    report_unavailable: bool,
    supplied_version: Option<&'a str>,
    requested_version_present: bool,
}

enum CodingResolution<'a> {
    Done(Checked),
    Resolved(ResolvedCoding<'a>),
}

pub(super) fn inspect(
    view: &View,
    p: &Value,
    c: &Value,
    node: Option<&Node>,
    value_set_language: Option<&str>,
    named: Option<(&str, &str)>,
) -> Tx<Checked> {
    let resolved = match resolve_coding_version(view, p, c, node, named)? {
        CodingResolution::Done(checked) => return Ok(checked),
        CodingResolution::Resolved(resolved) => resolved,
    };
    // After a non-match JS looks up the coding's own version again. With
    // no named versions this produces a second, system-only marker (the
    // initial determineVersion issue names system|version).
    let retry = resolved.report_unavailable
        && resolved.version.is_empty()
        && !flag(p, "valueset-membership-only");
    let mut checked = check_membership_and_filters(view, p, c, node, value_set_language, resolved)?;
    if retry
        && (checked.outside || checked.missing_code)
        && let (Some(s), Some(v)) = (checked.coding.system(), checked.stated_version.as_deref())
        && checked
            .version_problems
            .iter()
            .any(|p| p.id == "UNKNOWN_CODESYSTEM_VERSION")
    {
        let (marker, message, id) = unknown_system_diagnostic(view, s, Some(v));
        if id == "UNKNOWN_CODESYSTEM_VERSION_NONE" {
            checked.unknown_include_last = true;
            checked.version_problems.push(VersionProblem {
                code: "not-found",
                kind: "not-found",
                id,
                field: "system",
                message,
                marker: Some(marker),
                warning: false,
            });
        }
    }
    Ok(checked)
}

fn resolve_coding_version<'a>(
    view: &View,
    p: &'a Value,
    c: &'a Value,
    node: Option<&Node>,
    named: Option<(&str, &str)>,
) -> Tx<CodingResolution<'a>> {
    let fail_coding = |msg: &str, field: &'static str| Checked {
        coding: CheckedCoding::from_value(c),
        issue: Some((msg.to_owned(), "invalid", field)),
        ..Default::default()
    };
    let Some(code) = field(c, "code") else {
        // On CodeSystem/$validate-code, FHIRsmith resolves the named CodeSystem before checking
        // whether the coding has a code (tx/workers/validate.js handleCodeSystemInner), so an
        // unknown CodeSystem (or unknown version of it) is reported as UNKNOWN_CODESYSTEM*
        // rather than "Coding has no code".
        if node.is_none()
            && let Some(s) = field(c, "system")
            && named.is_some_and(|(ns, _)| ns == s)
        {
            let supplied_ver = field(c, "version").or_else(|| string(p, "version"));
            if let Err(e) = view.version(s, supplied_ver)
                && e.status == 404
            {
                return Ok(CodingResolution::Done(Checked {
                    coding: CheckedCoding {
                        system: Some(s.to_owned()),
                        version: supplied_ver.map(str::to_owned),
                        ..Default::default()
                    },
                    unknown: Some(
                        supplied_ver.map_or_else(|| s.to_owned(), |v| format!("{s}|{v}")),
                    ),
                    issue: Some((e.message, "not-found", "system")),
                    ..Default::default()
                }));
            }
        }
        let message = match field(c, "system") {
            None => {
                "Coding has neither a system nor a code, so it cannot be validated. A system and a code should be provided"
                    .to_owned()
            }
            Some(system) => {
                // FHIRsmith 1.2.4 (`tx/workers/validate.js:1325-1332`): emit
                // `NO_CODE_PROVIDED_VERSION` / `NO_CODE_PROVIDED` naming the resolved
                // CodeSystem version (or coding version if unresolved).
                let supplied_ver = field(c, "version").or_else(|| {
                    if node.is_none() && named.is_some_and(|(ns, _)| ns == system) {
                        string(p, "version")
                    } else {
                        None
                    }
                });
                let resolved_ver = view
                    .version(system, supplied_ver)
                    .ok()
                    .filter(|v| !v.is_empty())
                    .or_else(|| supplied_ver.filter(|v| !v.is_empty()).map(str::to_owned));
                match resolved_ver {
                    Some(ver) => format!("No code provided for CodeSystem '{system}' version '{ver}'"),
                    None => format!("No code provided for CodeSystem '{system}'"),
                }
            }
        };
        // Nothing of a coding with no code is reported back (validate.js sets the system,
        // version and display it returns from a coding that has a code)
        let mut checked = fail_coding(&message, "input");
        checked.coding = CheckedCoding::default();
        return Ok(CodingResolution::Done(checked));
    };
    let systems = node.map(Node::included_editions).unwrap_or_default();
    let supplied = system(p, c, node.is_none());
    let mut inferred = None;
    if supplied.is_none()
        && flag(p, "inferSystem")
        && arg(p, "code").is_some()
        && arg(p, "coding").is_none()
        && arg(p, "codeableConcept").is_none()
        && let Some(n) = node
    {
        let mut possible = vec![];
        for (s, v) in systems {
            let lookup = view.fact(s, ver(v), code).map_err(|error| {
                if error.status != 404 {
                    return error;
                }
                let canonical = n.canonical.as_deref().unwrap_or("(inline ValueSet)");
                let bound = if v.is_empty() {
                    s.clone()
                } else {
                    format!("{s}|{v}")
                };
                TxError::new(
                    422,
                    "not-found",
                    format!(
                        "The System URI could not be determined for the code '{code}' in the ValueSet '{canonical}': a definition for the CodeSystem '{bound}' it includes could not be found"
                    ),
                )
                .with_terminology("not-found", "UNABLE_TO_INFER_CODESYSTEM_UNKNOWN_SYSTEM")
            })?;
            // validate.js systemsForCode -> checkConceptSet: an incomplete CodeSystem
            // (fragment / example / not-present) cannot prove code absence, so a code
            // absent from it still matches whole-system/accepting includes for inferSystem.
            let candidate_code = match lookup {
                Some(f) => Some(f.code().unwrap_or(code).to_owned()),
                None if !view.can_decide_code_absence(s, ver(v))
                    && view
                        .resolve_metadata("CodeSystem", s, ver(v))
                        .is_some_and(|cs| {
                            matches!(
                                cs["content"].as_str(),
                                Some("fragment" | "example" | "not-present")
                            )
                        }) =>
                {
                    Some(code.to_owned())
                }
                None => None,
            };
            if let Some(matched_code) = candidate_code
                && n.accepts(&Key {
                    system: s.clone(),
                    version: v.clone(),
                    code: matched_code,
                })?
                && !possible.contains(s)
            {
                possible.push(s.clone())
            }
        }
        if possible.len() == 1 {
            inferred = possible.pop()
        } else {
            let canonical = n.canonical.as_deref().unwrap_or("(inline ValueSet)");
            let undetermined = format!(
                "The System URI could not be determined for the code '{code}' in the ValueSet '{canonical}'"
            );
            let (message, reason) = if possible.is_empty() {
                (undetermined, "inference")
            } else {
                (
                    format!(
                        "{undetermined}: value set expansion has multiple matches: {}",
                        possible.join(",")
                    ),
                    "ambiguous",
                )
            };
            return Ok(CodingResolution::Done(Checked {
                coding: CheckedCoding {
                    code: Some(code.to_owned()),
                    ..Default::default()
                },
                issue: Some((message, "not-found", reason)),
                ..Default::default()
            }));
        }
    }
    let Some(s) = supplied.or(inferred.as_deref()) else {
        if arg(p, "codeableConcept").is_some() || arg(p, "coding").is_some() {
            return Ok(CodingResolution::Done(fail_coding(
                "Coding has no system. A code with no system has no defined meaning, and it cannot be validated. A system should be provided",
                "input",
            )));
        }
        return Err(missing_input(if node.is_some() {
            "ValueSet"
        } else {
            "CodeSystem"
        }));
    };
    // included_editions already contains distinct (system, version) pairs.
    let versions = systems
        .iter()
        .filter(|(sys, _)| sys == s)
        .map(|(_, v)| v.as_str());
    let mut peek = versions.clone();
    let first_version = peek.next();
    let multiple = peek.next().is_some();
    // extractCodedValue applies systemVersion when constructing a scalar
    // coding, never to every member of a CodeableConcept.
    let supplied_version = field(c, "version").or_else(|| {
        if node.is_none() {
            string(p, "version")
        } else if arg(p, "codeableConcept").is_none() {
            string(p, "systemVersion")
        } else {
            None
        }
    });
    let selected_overload = if multiple && supplied_version.is_none() {
        overloaded_release(view, node, s, code, c, versions)?
    } else {
        None
    };
    // Preserve compose order across imports. Stop at the first matching
    // version, falling back to the system's first include.
    let mut first = None;
    let applicable_clause = node
        .and_then(|n| {
            find_include(n, |clause| {
                if clause.system.as_deref() != Some(s) {
                    return false;
                }
                first.get_or_insert(clause);
                match (selected_overload, supplied_version) {
                    (Some(selected), _) => selected == clause.version,
                    (_, Some(submitted)) => view.version_matches(s, submitted, &clause.version),
                    _ => true,
                }
            })
        })
        .or(first);
    let has_system_in_vs = applicable_clause.is_some()
        || (first_version.is_some() && node.is_some_and(|n| n.stored.is_some()));
    // A resolved, versionless include supplies a default even when the submitted
    // version is unknown. Keep Some("") distinct from an unresolved include until
    // precedence is settled. An unversioned stored expansion alone proves neither.
    let compose_version = first_version.filter(|v| {
        !multiple && (!v.is_empty() || applicable_clause.is_some_and(Clause::resolved))
    });
    let declared_version = applicable_clause.and_then(|clause| clause.declared_version.as_deref());
    let submitted_installed =
        supplied_version.and_then(|submitted| view.unhinted_version(s, Some(submitted)).ok());
    // (a value set's includes are checked as it is compiled: compose.rs; on top-level
    // ValueSet/$validate-code, validate.js:1112-1113 also resolves the coding's system using
    // only the root ValueSet's direct include version, which rejects conflicting default
    // `system-version` rules with 400 SYSTEM_VERSION_MULTIPLE_DEFAULT.)
    if let Some(n) = node {
        let top_level_vs_version = n
            .includes
            .iter()
            .find(|clause| clause.system.as_deref() == Some(s))
            .and_then(|clause| clause.declared_version.as_deref());
        view.version_rule_conflict(s, top_level_vs_version)?;
    } else {
        view.version_rule_conflict(s, supplied_version)?;
    }
    let force_version = view.hint("force-system-version", s);
    // A code the value set check does not find is looked up again to report on it, in the
    // version the coding gives (validate.js `lookupVersion`): when that version is not
    // installed nothing is reported from the code system (no display, no unknown code)
    let report_unavailable = node.is_some()
        && supplied_version.is_some()
        && submitted_installed.is_none()
        && force_version.is_none();
    let default_version = view.hint("system-version", s);
    // (a check-valueset-version rule: check-system-version chooses no version, it checks the
    // one decided without it: catalog `version_rules`)
    let check_version = view.choosing_check(s);
    // An include with no version and no version rule binds to the version the coding names
    // when it is installed, as FHIRsmith's determineVersion (tx/workers/validate.js) does.
    let unversioned_submitted = submitted_installed
        .as_deref()
        .filter(|_| node.is_some() && declared_version.is_none());
    let base_criteria = force_version
        .or(selected_overload)
        .or(declared_version)
        .or(default_version)
        .or(check_version);
    let narrowed = submitted_installed.as_deref().filter(|submitted| {
        base_criteria.is_some_and(|criteria| view.version_matches(s, criteria, submitted))
    });
    // A coding version that is a pattern matching an installed version (`4.0.x` of 4.0.1),
    // with no version from the include or a rule, is the version the code is looked up in
    // as written; an installed code system answers its exact version only, so that version
    // is unknown (validate.js determineVersion: `versionIsMoreDetailed` picks the coding's
    // version, then provider.js getCodeSystemProvider finds no `url|4.0.x`)
    let pattern_submitted = supplied_version.filter(|submitted| {
        node.is_some()
            && declared_version.is_none()
            && submitted_installed.is_none()
            && view
                .listed_versions(s)
                .iter()
                .any(|v| v != submitted && view.version_matches(s, submitted, v))
    });
    let cs_named_version_match = if node.is_none()
        && let Some((_, named_version)) = named.filter(|(system, version)| {
            *system == s
                && !version.is_empty()
                && arg(p, "codeSystem").is_none()
                && supplied_version.is_some_and(|v| v != *version)
        })
        && view.fact(s, Some(named_version), code)?.is_some()
    {
        Some(named_version)
    } else {
        None
    };
    let requested = resolve_version_precedence(&VersionPrecedenceInput {
        in_value_set: node.is_some(),
        has_system_in_vs,
        narrowed,
        force_version,
        selected_overload,
        declared_version,
        default_version,
        check_version,
        unversioned_submitted,
        pattern_submitted,
        compose_version,
        supplied_version,
        cs_named_version_match,
    })
    .filter(|v| !v.is_empty());
    let mut checked = Checked {
        coding: CheckedCoding {
            system: Some(s.to_owned()),
            version: requested.map(str::to_owned),
            code: Some(code.to_owned()),
            display: None,
        },
        // A `systemVersion` is the coding's version only for a code given as `code` and
        // `system` (validate.js: the coding is made of those parameters); beside a Coding it
        // is a version rule, not reported for a code that is not found
        stated_version: if arg(p, "coding").is_some() || arg(p, "codeableConcept").is_some() {
            field(c, "version").map(str::to_owned)
        } else {
            supplied_version.map(str::to_owned)
        },
        ..Default::default()
    };
    let other_system = node.is_none() && named.is_some_and(|(system, _)| system != s);
    if node.is_none()
        && let Some((system, named_version)) = named
        && system == s
        && !named_version.is_empty()
        && let Some(stated) = field(c, "version")
        && !view.version_matches(s, stated, named_version)
    {
        checked.version_problems.push(VersionProblem {
            code: "invalid",
            kind: "vs-invalid",
            id: "VALUESET_VALUE_MISMATCH",
            field: "version",
            message: format!(
                "The code system '{s}' version '{named_version}' in the ValueSet include is different to the one in the value ('{stated}')"
            ),
            marker: None,
            warning: false,
        });
        // a coding version that is not installed is reported unknown too (determineVersion:
        // the coding's version looked for after the mismatch)
        if requested == Some(named_version) && view.unhinted_version(s, Some(stated)).is_err() {
            let (marker, message, id) = unknown_system_diagnostic(view, s, Some(stated));
            checked.version_problems.push(VersionProblem {
                code: "not-found",
                kind: "not-found",
                id,
                field: "system",
                message,
                marker: Some(marker),
                warning: false,
            });
        }
        // the code is looked for in the value set's version first, then in the coding's
        if view.unhinted_version(s, Some(named_version)).is_ok()
            && view.fact(s, Some(named_version), code)?.is_none()
        {
            checked.version_problems.push(VersionProblem {
                code: "code-invalid",
                kind: "invalid-code",
                id: "Unknown_Code_in_Version",
                field: "code",
                message: crate::engine::unknown_code_message(code, s, named_version).0,
                marker: None,
                warning: false,
            });
        }
    }
    // A metadata-only ValueSet is a legal resource. The R4 validation
    // result reports that the submitted membership could not be confirmed.
    if let Some(n) = node.filter(|n| n.no_membership_definition) {
        checked.outside = true;
        checked.issue = Some((outside_membership(n, s, code, c), "code-invalid", "code"));
        return Ok(CodingResolution::Done(checked));
    }
    // (on CodeSystem/$validate-code too: validate.js checkCoding before the code system)
    let is_value_set_system = if view.has_local_value_set(s) {
        match view.unhinted_version(s, None) {
            Ok(_) => false,
            Err(e) if e.status == 404 => true,
            Err(e) => return Err(e),
        }
    } else {
        match view.unhinted_version(s, None) {
            Ok(_) => false,
            Err(e) if e.status == 404 => view.resolve_fallible("ValueSet", s, None)?.is_some(),
            Err(e) => return Err(e),
        }
    };
    if is_value_set_system {
        checked.issue = Some((
            format!("The Coding references a value set, not a code system ('{s}')"),
            "invalid",
            "value-set-system",
        ));
        return Ok(CodingResolution::Done(checked));
    }
    let stored = node.and_then(|n| n.stored.as_deref());
    let stored_row = node.and_then(|n| n.find_stored(s, code, supplied_version));
    let lookup_requested = if stored.is_some() {
        match stored_row {
            Some(row) => (!row.key.version.is_empty())
                .then_some(row.key.version.as_str())
                .or(supplied_version),
            None => supplied_version,
        }
    } else {
        requested
    };
    let version = match view.version(s, lookup_requested) {
        Ok(v) => v,
        Err(e) if e.status == 404 && stored.is_some() => {
            if stored_row.is_none() && node.is_some_and(|n| !n.closed) {
                return Err(unsupported(
                    "Stored expansion cannot establish non-membership",
                ));
            }
            // tx/workers/validate.js:970-1001 + 1231-1404: when the stored expansion row pinned
            // a CodeSystem version that is not installed, `check()` records UNKNOWN_CODESYSTEM_VERSION
            // and returns `null`, then `checkCodeableConcept` still falls back to looking up the
            // coding in its own version (or the server's default when unversioned) to populate
            // `version`, `display`, `versionNeeded`, and canonical status issues.
            if stored_row.is_some()
                && !flag(p, "valueset-membership-only")
                && let Ok(fallback_ver) = view.version(s, supplied_version)
            {
                checked.binding_unavailable = true;
                let (marker, message, id) = unknown_system_diagnostic(view, s, lookup_requested);
                checked.version_problems.push(VersionProblem {
                    code: "not-found",
                    kind: "not-found",
                    id,
                    field: "system",
                    message,
                    marker: Some(marker),
                    warning: false,
                });
                fallback_ver
            } else {
                checked.coding.version = supplied_version.map(str::to_owned);
                if stored_row.is_some() {
                    checked.stored_unknown_version = Some(lookup_requested.map(str::to_owned));
                }
                checked.unknown =
                    Some(lookup_requested.map_or_else(|| s.to_owned(), |v| format!("{s}|{v}")));
                checked.issue = Some((e.message, "not-found", "system"));
                return Ok(CodingResolution::Done(checked));
            }
        }
        Err(e)
            if e.status == 404
                && node.is_some()
                && declared_version.is_some()
                && view.unhinted_version(s, None).is_ok() =>
        {
            checked.binding_unavailable = true;
            let requested = requested.unwrap();
            if let Some(submitted) = supplied_version.filter(|v| *v != requested) {
                checked.version_problems.push(VersionProblem {
                    code: "invalid",
                    kind: "vs-invalid",
                    id: "VALUESET_VALUE_MISMATCH",
                    field: "version",
                    message: format!(
                        "The code system '{s}' version '{requested}' in the ValueSet include is different to the one in the value ('{submitted}')"
                    ),
                    marker: None,
                    warning: false,
                });
            }
            let (marker, message, id) = unknown_system_diagnostic(view, s, Some(requested));
            let unknown = VersionProblem {
                code: "not-found",
                kind: "not-found",
                id,
                field: "system",
                message,
                marker: Some(marker),
                warning: false,
            };
            // The code is then looked up in the version the coding gives, or else the one the
            // include gives. When that version is only a supplement with the code system's url,
            // FHIRsmith reports that a supplement can't be used as Coding.system and does not
            // look the code up (tx/workers/validate.js validate, the `provS` branch for a code
            // the value set check could not confirm): no display, and the version as asked.
            let lookup = supplied_version.unwrap_or(requested);
            if submitted_installed.is_none()
                && view.unhinted_version(s, Some(lookup)).is_err()
                && let Some(supplement) = view.release_metadata("CodeSystem", s, Some(lookup))
                && supplement["content"] == "supplement"
            {
                checked.version_problems.push(VersionProblem {
                    code: "invalid",
                    kind: "invalid-data",
                    id: "CODESYSTEM_CS_NO_SUPPLEMENT",
                    field: "system",
                    message: format!(
                        "CodeSystem {s}|{lookup} is a supplement, so can't be used as a value in Coding.system"
                    ),
                    marker: None,
                    warning: false,
                });
                checked.version_problems.push(unknown);
                checked.coding.version = Some(lookup.to_owned());
                return Ok(CodingResolution::Done(checked));
            }
            // A coding version that is not installed either is reported unknown too, and
            // nothing is looked up (the unknown system named is the coding's), as both JS
            // servers answer
            if let Some(submitted) = supplied_version.filter(|v| *v != requested)
                && submitted_installed.is_none()
            {
                let (marker, message, id) = unknown_system_diagnostic(view, s, Some(submitted));
                checked.version_problems.push(VersionProblem {
                    marker: None,
                    ..unknown
                });
                checked.version_problems.push(VersionProblem {
                    code: "not-found",
                    kind: "not-found",
                    id,
                    field: "system",
                    message,
                    marker: Some(marker),
                    warning: false,
                });
                checked.coding.version = Some(submitted.to_owned());
                return Ok(CodingResolution::Done(checked));
            }
            // A forced version the code system lacks is reported while the value set is
            // prepared (no marker); the coding is then looked up again in its own version, else
            // the newest the includes name, and that is reported unknown (validate.js
            // checkCodeableConcept `lookupVersion`, the rule applied again)
            let again = force_version.and_then(|_| {
                let lookup = supplied_version
                    .map(str::to_owned)
                    .or_else(|| node.and_then(|n| vs_implied_version(n, s)))?;
                (lookup != requested).then(|| unknown_system_diagnostic(view, s, Some(&lookup)))
            });
            if let Some((marker, message, id)) = again {
                checked.version_problems.push(unknown);
                checked.version_problems.push(VersionProblem {
                    code: "not-found",
                    kind: "not-found",
                    id,
                    field: "system",
                    message,
                    marker: Some(marker),
                    warning: false,
                });
            } else {
                checked.version_problems.push(unknown);
            }
            // Otherwise the code is looked up in the version the coding gives and, with none,
            // in the pinned one, which is not installed: nothing is looked up, so there is no
            // display and no version (validate.js `lookupVersion = c.version || vsImpliedVersion`;
            // a default version rule does not apply to a stated version)
            // ... unless another include of the code system states no version: the includes
            // are a union, and the code is looked up in that one (validate.js check(),
            // `unknownIncludes`, FHIRsmith 9a599627; findVSVersionForSystem gives none)
            let any_version = node.is_some_and(|n| {
                any_include(n, &|clause| {
                    clause.system.as_deref() == Some(s) && clause.declared_version.is_none()
                })
            });
            let union_lookup =
                (submitted_installed.is_none() && supplied_version.is_none() && any_version)
                    .then(|| view.unhinted_version(s, None).ok())
                    .flatten();
            checked.unknown_include_last = union_lookup.is_some() && force_version.is_none();
            let Some(submitted) = submitted_installed.clone().or(union_lookup) else {
                checked.coding.version = None;
                return Ok(CodingResolution::Done(checked));
            };
            submitted
        }
        Err(e) if e.status == 404 => {
            // A code system not installed at all, an include pinning one version and the
            // coding naming another: both JS servers (tx/workers/validate.js) add the mismatch
            // and name the coding's version as unknown in the message, with no issue for it
            if node.is_some()
                && let Some(pinned) = declared_version.filter(|v| requested == Some(*v))
                && let Some(submitted) = supplied_version.filter(|v| v != &pinned)
                && view.unhinted_version(s, None).is_err()
            {
                checked.version_problems.push(VersionProblem {
                    code: "invalid",
                    kind: "vs-invalid",
                    id: "VALUESET_VALUE_MISMATCH",
                    field: "version",
                    message: format!(
                        "The code system '{s}' version '{pinned}' in the ValueSet include is different to the one in the value ('{submitted}')"
                    ),
                    marker: None,
                    warning: false,
                });
                checked.unknown_stated_version =
                    Some(unknown_system_diagnostic(view, s, Some(submitted)).1);
            }
            checked.unknown = Some(requested.map_or_else(|| s.to_owned(), |v| format!("{s}|{v}")));
            checked.issue = Some((e.message, "not-found", "system"));
            return Ok(CodingResolution::Done(checked));
        }
        Err(e) => return Err(e),
    };
    if node.is_none() {
        view.check_required_for(&[(s.to_owned(), version.clone())])?;
    }
    if !version.is_empty() {
        checked.coding.version = Some(version.clone());
    }
    if let Some(requirement) = view.system_check(s)
        && !view.version_matches(s, requirement, &version)
    {
        checked.version_problems.push(VersionProblem {
            code: "exception",
            kind: "version-error",
            id: "VALUESET_VERSION_CHECK",
            // FHIRsmith's issue names no element (worker.js checkVersion)
            field: "",
            message: format!(
                "The version '{version}' is not allowed for system '{s}': required to be '{requirement}' by a version-check parameter"
            ),
            marker: None,
            warning: false,
        });
    }
    if node.is_some()
        && has_system_in_vs
        && !checked.binding_unavailable
        && let Some(submitted) = supplied_version
        && !view.version_matches(s, submitted, &version)
        && (!version.is_empty() || compose_version == Some(""))
    {
        // (a default rule decides the version whether or not the coding's is installed:
        // worker.js determineVersionBase, then `result !== versionVS` in determineVersion)
        let effective_rule = force_version.or_else(|| {
            declared_version
                .is_none()
                .then_some(default_version)
                .flatten()
                .or_else(|| {
                    declared_version
                        .is_none()
                        .then_some(check_version)
                        .flatten()
                })
        });
        let warning = declared_version.is_none()
            && effective_rule.is_none()
            && submitted_installed.is_none()
            && !view.code_system_version_needed(s, ver(&version));
        let (id, message) = if let Some(criteria) = effective_rule {
            let declared = declared_version.unwrap_or("");
            (
                "VALUESET_VALUE_MISMATCH_CHANGED",
                format!(
                    "The code system '{s}' version '{criteria}' resulting from the version '{declared}' in the ValueSet include is different to the one in the value ('{submitted}')"
                ),
            )
        } else if warning || version.is_empty() {
            // JS renders cs.version() as null here. It isn't a version to look up.
            let version = if version.is_empty() { "null" } else { &version };
            (
                "VALUESET_VALUE_MISMATCH_DEFAULT",
                format!(
                    "The code system '{s}' version '{version}' for the versionless include in the ValueSet include is different to the one in the value ('{submitted}')"
                ),
            )
        } else {
            // (the include's version as it states it: validate.js determineVersion `versionVS`)
            let stated = declared_version.unwrap_or(&version);
            (
                "VALUESET_VALUE_MISMATCH",
                format!(
                    "The code system '{s}' version '{stated}' in the ValueSet include is different to the one in the value ('{submitted}')"
                ),
            )
        };
        checked.version_problems.push(VersionProblem {
            code: "invalid",
            kind: "vs-invalid",
            id,
            field: "version",
            message,
            marker: None,
            warning,
        });
        if submitted_installed.is_none() {
            // determineVersion reports UNKNOWN_CODESYSTEM_VERSION for a resolved
            // provider even when listVersions has no named releases.
            if version.is_empty() && arg(p, "codeableConcept").is_none() {
                checked.coding.version.clone_from(&checked.stated_version);
            }
            let (marker, message, id) =
                unknown_version_diagnostic(s, submitted, view.presented_versions(s), true);
            checked.version_problems.push(VersionProblem {
                code: "not-found",
                kind: "not-found",
                id,
                field: "system",
                message,
                marker: Some(marker),
                warning: false,
            });
        }
    }
    checked.version_needed = field(c, "version").is_none()
        && !(arg(p, "coding").is_none()
            && arg(p, "codeableConcept").is_none()
            && node.is_none()
            && string(p, "version").is_some())
        && view.code_system_version_needed(s, ver(&version));
    Ok(CodingResolution::Resolved(ResolvedCoding {
        code,
        system: s.to_owned(),
        version,
        checked,
        other_system,
        report_unavailable,
        supplied_version,
        requested_version_present: requested.is_some(),
    }))
}

fn check_membership_and_filters(
    view: &View,
    p: &Value,
    c: &Value,
    node: Option<&Node>,
    value_set_language: Option<&str>,
    resolved: ResolvedCoding<'_>,
) -> Tx<Checked> {
    let ResolvedCoding {
        code,
        system,
        version,
        mut checked,
        other_system,
        report_unavailable,
        supplied_version,
        requested_version_present,
    } = resolved;
    let s = system.as_str();
    let k = Key {
        system: s.into(),
        version: version.clone(),
        code: code.into(),
    };
    let evidence = view.fact(s, ver(&version), code)?;
    if evidence.is_none() {
        if !view.can_decide_code_absence(s, ver(&version))
            && let Some(content) = view
                .resolve_metadata("CodeSystem", s, ver(&version))
                .and_then(|cs| cs["content"].as_str().map(str::to_owned))
            && matches!(content.as_str(), "fragment" | "example" | "not-present")
        {
            checked.valid = if checked.binding_unavailable {
                false
            } else {
                match node {
                    None => true,
                    Some(n) => n.accepts(&k)?,
                }
            };
            if !checked.valid
                && !checked.binding_unavailable
                && let Some(n) = node
            {
                checked.outside = true;
                checked.issue = Some((outside_membership(n, s, code, c), "code-invalid", "code"));
            }
            let (id, edition) = if version.is_empty() {
                ("UNKNOWN_CODE_IN_FRAGMENT_NO_VERSION", String::new())
            } else {
                ("UNKNOWN_CODE_IN_FRAGMENT", format!(" version '{version}'"))
            };
            checked.fragment_warning = Some((
                id,
                format!(
                    "Unknown Code '{code}' in the CodeSystem '{s}'{edition} - note that the code system is labeled as a fragment, so the code may be valid in some other fragment"
                ),
            ));
            if checked.valid && content == "example" {
                let disp = field(c, "display").unwrap_or("undefined");
                checked.example_warning = Some(format!(
                    "The system {s} was found but did not contain enough information to properly validate the code \"{code}\" (\"{disp}\") (mode = example)"
                ));
            }
            return Ok(checked);
        }
        if node.is_none() && !requested_version_present {
            checked.coding.version = None;
        }
        checked.missing_code = true;
        let membership_only = node.is_some() && flag(p, "valueset-membership-only");
        // Why a filter include does not have the code is part of the message, also when the
        // coding's own version is not installed and only the include's version was asked
        // (validate.js checkConceptSet: the `filterLocate` reason). A filter that names a
        // code the code system does not have is not run (filterNamesUnknownCode).
        let runs =
            |clause: &Clause| clause.system.as_deref() == Some(s) && filters_run(view, clause);
        // (the implicit value set of all of SNOMED CT includes the whole system:
        // sqlite-v2/snomed.js _knownValueSet)
        let all_snomed = |n: &Node| {
            view.snomed_grammar(s)
                && n.canonical
                    .as_deref()
                    .is_some_and(|u| u.ends_with("?fhir_vs"))
        };
        let cpt_open_filter = |clause: &Clause| {
            clause.system.as_deref() == Some(s)
                && filters_run(view, clause)
                && match clause.filters.plan() {
                    FilterPlan::Fhir(fhir) | FilterPlan::Extended { fhir, .. } => {
                        !fhir.is_empty() && crate::edition::cpt_grammar::expression_passes(fhir)
                    }
                    FilterPlan::Whole => false,
                }
        };
        if !membership_only && node.is_some_and(|n| !all_snomed(n) && any_include(n, &runs)) {
            let cpt = view
                .edition_config(s, ver(&version).unwrap_or(""))
                .is_some_and(|c| c.cpt_grammar);
            // cs-cpt.js filterLocate (#486, cf552800): only an open CPT filter (`modified = true`)
            // parses `:` expressions and reports why an invalid expression failed to parse; closed
            // filters (`modified = false`, `modifier = true/false`, `kind = ...`) return null.
            if !cpt || node.is_some_and(|n| any_include(n, &cpt_open_filter)) {
                checked
                    .filter_reasons
                    .extend(filter_locate_reason(view, s, ver(&version), code));
            }
        }
        // The code system's reason is an issue when the code was looked for in the whole code
        // system (or the code system itself); a list of codes gives none (validate.js
        // checkConceptSet), nor does a filter, whose reason is in the message (above).
        let whole = |n: &Node| {
            any_include(n, &|clause| {
                clause.system.as_deref() == Some(s)
                    && !clause.has_filters()
                    && clause.concepts.lists_none()
            })
        };
        if membership_only
            || (report_unavailable && !node.is_some_and(|n| all_snomed(n) || whole(n)))
        {
            return Ok(checked);
        }
        let (msg, _) = crate::engine::unknown_code_message(code, s, &version);
        // On CodeSystem/$validate-code (`node.is_none()`), a secondary coding from another
        // system (`other_system`) is not matched against `makeVsForCS(codeSystem)`; FHIRsmith
        // validates it via `checkCodeableConcept`'s secondary CodeSystem lookup
        // (`tx/workers/validate.js:1305-1335`), which suppresses `ctxt.message` (`provider_reason`)
        // and unconditionally reports `Unknown_Code_in_Version`.
        if !other_system && node.is_none_or(|n| all_snomed(n) || whole(n)) {
            checked.provider_reason =
                view.invalid_code_reason(s, ver(&version), code)
                    .or_else(|| {
                        // tx/workers/validate.js:1928-1932: in ValueSet/$validate-code
                        // whole-system checkConceptSet, emit the remote server's NotFound
                        // message as an informational issue if it differs from `msg`.
                        node.is_some()
                            .then(|| view.virtual_not_found_reason(s, ver(&version), code))
                            .flatten()
                            .filter(|r| r != &msg)
                    });
        } else {
            checked.unknown_in_version = true;
        }
        // A code the include's version lacks is looked up again in the coding's own version
        // (checkCodeableConcept `lookupVersion`): found there, its display is reported, with
        // that version first. When a version mismatch already caused the ValueSet check to
        // look in a different version than the coding's stated version and the code DOES exist
        // in the coding's stated version, report it as not-in-ValueSet rather than an unknown
        // code in the mismatched version (validate.js:1232).
        if let Some(n) = node
            && let Some(own) = supplied_version.filter(|v| *v != version)
            && view.unhinted_version(s, Some(own)).is_ok()
            && let Some(fact) = view.fact(s, Some(own), code)?
        {
            if let Some(display) = fact.display() {
                checked.coding.display = Some(display.to_owned());
            }
            if checked.unknown_in_version
                && checked
                    .version_problems
                    .iter()
                    .any(|vp| vp.id.starts_with("VALUESET_VALUE_MISMATCH"))
            {
                checked.missing_code = false;
                checked.unknown_in_version = false;
                checked.outside = true;
                checked.found = true;
                checked.issue = Some((outside_membership(n, s, code, c), "code-invalid", "code"));
                return Ok(checked);
            }
        }
        checked.issue = Some((msg, "code-invalid", "code"));
        return Ok(checked);
    }
    let mut f = evidence.unwrap();
    let actual = f.code().unwrap_or(code).to_owned();
    let canonical = Key {
        code: actual.clone(),
        ..k
    };
    let written = (actual != code).then_some(code);
    // (an include took the code and an exclude left it out: what the include's check said of
    // the code's form stands, validate.js checkConceptSet of the includes before the excludes)
    // Only an exact coding proves that the canonical key was looked up.
    // An alias may need a separate lookup of its normal form.
    let mut memo = if written.is_none() {
        AcceptsMemo::with_fact(view, &canonical, &f)
    } else {
        AcceptsMemo::default()
    };
    let membership = if let Some(n) = node.filter(|_| !checked.binding_unavailable) {
        n.membership(&canonical, written, &mut memo)?
    } else {
        Membership::Absent
    };
    let only_excluded = matches!(membership, Membership::Excluded(_));
    if !checked.binding_unavailable
        && let Some(n) = node
        && !membership.accepted()
    {
        checked.outside = true;
        // Upstream JS validate.js checks includes (reporting ABSTRACT_CODE_NOT_ALLOWED on an
        // included abstract code when abstract=false) before checking excludes, across all
        // include forms (whole-system, listed concepts, filters, and imported value sets).
        if only_excluded
            && arg(p, "abstract").is_some()
            && !flag(p, "abstract")
            && !flag(p, "valueset-membership-only")
            && f.is_abstract()
        {
            checked.abstract_outside = Some(format!(
                "Code '{s}#{code}' is abstract, and not allowed in this context"
            ));
        }
        checked.filter_reasons = filter_rejection(view, n, &canonical, code, &f);
        checked.issue = Some((outside_membership(n, s, code, c), "code-invalid", "code"));
        if report_unavailable {
            return Ok(checked);
        }
    }
    checked.found = true;
    checked.outside |= other_system;
    // With the include's version not installed the code's membership is not known: it was
    // only looked up in the coding's version, to report on it
    checked.valid = !checked.outside && !checked.binding_unavailable;
    if !checked.outside
        && !checked.binding_unavailable
        && arg(p, "abstract").is_some()
        && !flag(p, "abstract")
        && f.is_abstract()
    {
        checked.valid = false;
        if let Some(n) = node
            && flag(p, "valueset-membership-only")
        {
            // validate.js:1878,1949,2044 skips ABSTRACT_CODE_NOT_ALLOWED under valueset-membership-only
            // and falls through to non-membership without emitting version/display.
            checked.outside = true;
            checked.issue = Some((outside_membership(n, s, code, c), "code-invalid", "code"));
        } else {
            checked.issue = Some((
                format!("Code '{s}#{code}' is abstract, and not allowed in this context"),
                "business-rule",
                "code",
            ));
        }
    }
    let config = view.edition_config(s, &version);
    let alias = |name: &str| {
        f.property(name)
            .and_then(Property::value_code)
            .map(str::to_owned)
    };
    // (a code outside the value set has none: validate.js notes it only for a member)
    if !checked.outside
        && !checked.binding_unavailable
        && f.report_alias.unwrap_or(actual == code)
        && let Some(name) = config.and_then(|e| e.alias_property.as_deref())
        && let Some(value) = alias(name)
    {
        checked.alias_form = Some((name.to_owned(), value));
    }
    checked.code_issues = f.issues.clone().unwrap_or_default();
    // An extension restating the alias form must be right, and is only used beside the
    // canonical code of an edition that has an alias form.
    if let Some(e) = config
        && let Some(url) = &e.alias_extension
    {
        for (i, ext) in list(c, "extension").iter().enumerate() {
            if field(ext, "url") != Some(url) {
                continue;
            }
            let value = field(ext, "valueCode").unwrap_or("");
            // FHIRsmith's messages (translations/Messages.properties).
            let (id, text) = match e.alias_property.as_deref() {
                None => (
                    "ICD11_CLASSIFICATION_CODE_SYSTEM",
                    format!(
                        "The classificationCode extension is only defined for ICD-11 MMS and ICF codings, not {s}"
                    ),
                ),
                Some(_) if code != actual => (
                    "ICD11_CLASSIFICATION_CODE_NOT_ID",
                    format!(
                        "The classificationCode extension is only used when the code is an entity id, and '{code}' is not one (the entity id is '{actual}')"
                    ),
                ),
                Some(property) => match alias(property) {
                    None => (
                        "ICD11_CLASSIFICATION_CODE_NONE",
                        format!(
                            "The classificationCode extension says '{value}', but '{code}' has no classification code"
                        ),
                    ),
                    Some(expected) if value != expected => (
                        "ICD11_CLASSIFICATION_CODE_WRONG",
                        format!(
                            "The classificationCode extension says '{value}', but the classification code of '{code}' is '{expected}'"
                        ),
                    ),
                    Some(_) => continue,
                },
            };
            checked.extension_errors.push((i, id, text));
        }
    }
    // A code not in its normal form is reported when the code system was asked for it as a
    // whole; membership through a list or a filter reports it only for a code system with
    // a classification code, or when the code differs from the code system's only by case
    // (validate.js checkConceptSet, `noteValueSetNormalForm`).
    let normal = f
        .other("normalized-code")
        .and_then(Value::as_str)
        .map(str::to_owned)
        .or_else(|| (actual != code && f.input_normal != Some(true)).then(|| actual.clone()));
    if (!checked.outside || only_excluded && !other_system)
        && let Some(normal) = normal
        && (normal.to_lowercase() == code.to_lowercase()
            || match node {
                Some(n) if !icd11_grammar(view, s, &version) => {
                    member_by_whole_system(n, &canonical, membership, &memo)
                }
                _ => true,
            })
    {
        checked.normalized = Some(normal)
    }
    let projection = if !checked.outside
        && !checked.binding_unavailable
        && let Some(n) = node
    {
        winning_occurrence(n, &canonical, written, membership, &memo)
    } else {
        None
    };
    if let Some((origin, _)) = projection
        && let bound = &origin.view
        && !view.same_validation_supplements(bound)
        && let Some(projected) = bound.fact(s, ver(&version), code)?
    {
        f = projected;
    }
    // the value set's own concept for the code (an include's concept, a stored member), read
    // as a fact
    // ValueSet.compose.include.concept.display is trimmed during $validate-code
    // (tx/workers/worker.js listDisplaysFromIncludeConcept: `c.display.trim()`).
    let mut override_concept = projection.and_then(|(_, a)| a).map(Fact::from_value);
    if let Some(c) = &mut override_concept
        && let Some(d) = c.display.as_deref()
    {
        let trimmed = d.trim();
        c.display = (!trimmed.is_empty()).then(|| crate::fact::Text::copy(trimmed));
    }
    if let Some((origin, _)) = projection
        && let Some(annotation) = &override_concept
        && let Some(status) = standards_status(annotation)
            .filter(|s| matches!(*s, "withdrawn" | "deprecated"))
            .or_else(|| {
                annotation
                    .extensions()
                    .iter()
                    .any(|e| {
                        e["url"] == "http://hl7.org/fhir/StructureDefinition/valueset-deprecated"
                    })
                    .then_some("deprecated")
            })
        && let Some(url) = &origin.canonical
    {
        checked.deprecated_occurrence = Some(format!(
            "The presence of the concept '{code}' in the system '{s}' in the value set {url} is marked with a status of {status} and its use should be reviewed"
        ));
    }
    evaluate_display(
        view,
        p,
        c,
        s,
        &version,
        code,
        &actual,
        &f,
        override_concept.as_ref(),
        value_set_language,
        &mut checked,
    )?;
    // a code not in the value set has no status when only membership is asked
    // (validate.js: !membershipOnly)
    let membership_outside = checked.outside && flag(p, "valueset-membership-only");
    // a code system resource's concept: the status FHIRsmith gives it (cs-cs.js getStatus,
    // `Indexed::fact_from`), reported when it is deprecated
    let known_status = f.status.as_ref().map(|status| status.as_deref());
    // the texts of the fact's properties of a code
    let texts = |key: &str| {
        f.properties()
            .iter()
            .filter(move |p| p.code() == Some(key))
            .filter_map(Property::value_str)
            .map(str::to_owned)
            .collect::<Vec<_>>()
    };
    let edition = view.edition_config(s, &version);
    if let Some(status) = known_status {
        if !membership_outside
            && !f.is_inactive()
            && status.is_some_and(|v| v.eq_ignore_ascii_case("deprecated"))
        {
            // (reported as `deprecated` whatever its case: validate.js DEPRECATED_CONCEPT_FOUND)
            checked.status = Some("deprecated".into());
        }
    } else if !membership_outside
        // (an active concept whose status values read `deprecated`: 5.1, `conceptStatus`)
        && (standards_status(&f) == Some("deprecated")
            || (!f.is_inactive()
                && edition.is_some_and(|c| {
                    c.deprecated_values()
                        .any(|(name, value)| texts(name).iter().any(|v| v == value))
                })))
    {
        checked.status = Some("deprecated".into());
    }
    // Under valueset-membership-only, JS sets inactive.value inside checkConceptSet when an
    // include matches the concept (even if a later exclude or activeOnly rejects it), and skips
    // the fallback CodeSystem lookup when no include matched (validate.js:1213, 1904, 2143).
    // When a concept is refused for being abstract (`abstract=false`), validate.js takes the
    // abstract branch of the `if ... else if (excludeInactives) ... else if (activeOnly)` chain
    // (validate.js:1943-1968, 2015-2031, 2109-2127), so STATUS_CODE_WARNING_CODE is NOT emitted
    // (though the fallback CodeSystem lookup at validate.js:1342 still records `inactive` when
    // `!valueset-membership-only`).
    let abstract_refused = arg(p, "abstract").is_some() && !flag(p, "abstract") && f.is_abstract();
    let matched_include = || {
        !abstract_refused
            && node.is_some_and(|n| {
                !n.active
                    && n.includes
                        .iter()
                        .any(|clause| clause.accepts(&n.view, &canonical).unwrap_or(false))
            })
    };
    if f.is_inactive()
        && (!membership_outside
            || matched_include()
            || (!abstract_refused && only_excluded && flag(p, "activeOnly")))
    {
        checked.inactive = true;
        if !abstract_refused && !checked.binding_unavailable {
            if let Some(n) = node {
                checked.excluded_inactive = ((!checked.outside || only_excluded)
                    && flag(p, "activeOnly"))
                    || (!n.accepts(&canonical)? && excluded_by_whole_system_rule(n, &canonical)?);
            } else {
                // a CodeSystem validation holds the code to the code system's own value set, which
                // activeOnly leaves the inactive codes out of (validate.js makeVsForCS)
                checked.excluded_inactive = !checked.outside && flag(p, "activeOnly");
            }
        }
        if flag(p, "activeOnly") {
            checked.valid = false
        }
        // When `activeOnly` / `compose.inactive=false` excludes this concept (`check()` returns
        // false in validate.js), any display mismatch comes from the fallback CodeSystem lookup
        // after `this-code-not-in-vs` (and is skipped under `valueset-membership-only`), rather
        // than marking the coding as a ValueSet member with a display rejection.
        if checked.excluded_inactive
            && checked
                .issue
                .as_ref()
                .is_some_and(|(_, _, field)| *field == "display")
        {
            let (msg, _, _) = checked.issue.take().unwrap();
            if !flag(p, "valueset-membership-only")
                && !report_unavailable
                && checked.display_issue.is_none()
            {
                checked.display_issue = Some(msg);
            }
        }
        if checked.excluded_inactive && report_unavailable {
            checked.display_issue = None;
            checked.display_language_note = None;
            checked.inactive_display = None;
        }
        // (5.1: the value of the concept's `role = 'status'` literal)
        let status_name = edition.and_then(|c| c.status_property());
        checked.status = match known_status {
            Some(status) => status.map(str::to_owned),
            None => f
                .other("status")
                .and_then(Value::as_str)
                .map(str::to_owned)
                .or_else(|| texts("status").into_iter().next())
                .or_else(|| status_name.and_then(|name| texts(name).into_iter().next())),
        };
        // a status literal never reported (RxNorm's obsolete or archived, cs-rxnorm.js
        // getStatus): read for the inactive concept
        if checked.status.is_none() && edition.is_some_and(|c| c.status_never_reported()) {
            checked.status = view
                .expansion_facts(s, ver(&version), &[code.to_owned()], true, true)?
                .get(code)
                .and_then(|fact| fact.unreported_status.as_deref())
                .map(str::to_owned);
        }
    }
    Ok(checked)
}

/// The release to check a coding against when the value set includes several releases of
/// its system and the coding states none: the most recent release whose concept has the
/// coding's display (any release when it has none) and is in the value set, else the most
/// recent release whose concept has the coding's display.
fn overloaded_release<'a>(
    view: &View,
    node: Option<&Node>,
    s: &str,
    code: &str,
    c: &Value,
    versions: impl Iterator<Item = &'a str>,
) -> Tx<Option<&'a str>> {
    let mut releases: Vec<_> = versions.collect();
    releases.sort_by_cached_key(|version| std::cmp::Reverse(crate::catalog::version_key(version)));
    let submitted_display = field(c, "display").filter(|text| !text.is_empty());
    let mut matching = None;
    let mut existing = None;
    for &release in &releases {
        let fact = match view.fact(s, ver(release), code) {
            Ok(fact) => fact,
            Err(error) if error.status == 404 => continue,
            Err(error) => return Err(error),
        };
        if let Some(fact) = fact.filter(|fact| {
            submitted_display.is_none_or(|display| {
                fact.display()
                    .is_some_and(|term| term.eq_ignore_ascii_case(display))
                    || fact.designations().iter().any(|name| {
                        name.value()
                            .is_some_and(|term| term.eq_ignore_ascii_case(display))
                    })
            })
        }) {
            existing.get_or_insert(release);
            let key = Key {
                system: s.into(),
                version: release.into(),
                code: fact.code().unwrap_or(code).into(),
            };
            if let Some(node) = node {
                match node.accepts(&key) {
                    Ok(true) => {
                        matching = Some(release);
                        break;
                    }
                    Ok(false) => {}
                    Err(error) if error.status == 404 => {}
                    Err(error) => return Err(error),
                }
            }
        }
    }
    Ok(matching.or(existing).or_else(|| releases.first().copied()))
}

/// Whether an include's filters are run for a code: it has filters, and none of them names
/// a code the code system does not have (validate.js filterNamesUnknownCode: such an include
/// matches nothing, and its code system is not asked)
fn filters_run(view: &View, clause: &Clause) -> bool {
    let Some(system) = clause.system.as_deref() else {
        return false;
    };
    // (whether filters run is the ordinary filters' question: an include with extended
    // filters alone gives no provider reason, `filter_rejection`)
    let fhir = match clause.filters.plan() {
        FilterPlan::Whole => return false,
        FilterPlan::Fhir(fhir) | FilterPlan::Extended { fhir, .. } => fhir,
    };
    if fhir.is_empty() {
        return false;
    }
    if clause.filter_codes_checked {
        return true;
    }
    // A fragment or an unresolved provider could not decide absence during compilation.
    fhir.iter().all(|f| {
        crate::engine::compose::filter_concept_codes(view, system, ver(&clause.version), f)
            .is_ok_and(|codes| {
                codes.is_empty()
                    || view
                        .probe_codes(system, ver(&clause.version), &codes)
                        .is_ok_and(|found| codes.iter().all(|c| found.contains_key(c)))
            })
    })
}

/// Why the filter includes of a code's system do not have it, though the code system does:
/// one reason per include, as FHIRsmith checks each include (validate.js checkConceptSet)
fn filter_rejection(
    view: &View,
    node: &Node,
    coding: &Key,
    code: &str,
    fact: &Fact,
) -> Vec<String> {
    let mut reasons = vec![];
    for clause in node.includes.iter().filter(|clause| {
        clause.system.as_deref() == Some(coding.system.as_str())
            && clause.version == coding.version
            && clause.imports.is_empty()
            && clause.concepts.is_empty()
            && filters_run(view, clause)
    }) {
        for reason in clause_rejection(view, clause, coding, code, fact) {
            if !reasons.contains(&reason) {
                reasons.push(reason);
            }
        }
    }
    reasons
}

/// Why one include's filters do not have a code the code system has, in the provider's words
/// (`filterLocate` of the include's filters: tx/cs/cs-ucum.js, cs-lang.js, cs-mimetypes.js
/// rejection(), cs-icd11.js filterCheck)
fn clause_rejection(
    view: &View,
    clause: &Clause,
    coding: &Key,
    code: &str,
    fact: &Fact,
) -> Vec<String> {
    if let Some(reason) = view.virtual_filter_error(
        &coding.system,
        (!coding.version.is_empty()).then_some(coding.version.as_str()),
        code,
    ) {
        return vec![reason];
    }
    // (the provider's words describe its own filters, the ordinary ones)
    let (fhir, _extended) = clause.filters.split();
    // compatibility.filterRejectMessageId: the provider's one reason (OMOP, cs-omop.js
    // filterCheck)
    if let Some(message) = view.edition_message(
        &coding.system,
        Some(coding.version.as_str()),
        |c| c.filter_reject_message_id.as_ref(),
        code,
    ) {
        return vec![message];
    }
    let open_grammar = view
        .edition_config(&coding.system, &coding.version)
        .filter(|config| config.open_grammar);
    // an expression is in no filter's selection, and is named by its canonical code, the
    // entity ids (cs-icd11.js filterCheck: `this.code(concept)`; sqlite-v2/icd11.js
    // _filterLocate)
    if open_grammar.is_some()
        && fact.input_normal.is_some()
        && let Some(canonical) = fact.code()
    {
        return vec![format!("'{canonical}' is not in the value set")];
    }
    if let Some(config) = open_grammar
        && fhir.len() == 1
    {
        // the code as the classification writes it (the short code), else the entity id
        let short = config
            .alias_property
            .as_deref()
            .and_then(|name| fact.property(name).and_then(Property::value_code));
        return vec![format!(
            "'{}' is not in the value set",
            short.unwrap_or(&coding.code)
        )];
    }
    // (a registry's filters read its concept as JSON: UCUM, BCP 47, MIME types)
    let registry = matches!(
        coding.system.as_str(),
        crate::procedural::UCUM | crate::procedural::LANG | crate::procedural::MIME
    )
    .then(|| fact.to_value());
    let registry_matches = |filter: &Value| {
        registry
            .as_ref()
            .and_then(|concept| view.registry_matches(&coding.system, concept, filter))
    };
    let mut out = vec![];
    for filter in fhir {
        let (Some(property), Some(expected)) = (field(filter, "property"), field(filter, "value"))
        else {
            continue;
        };
        // a BCP-47 component that must (not) be there (cs-lang.js IETFLanguageCodeFilter
        // describe)
        if coding.system == crate::procedural::LANG
            && filter["op"] == "exists"
            && matches!(expected, "true" | "false")
            && registry_matches(filter) == Some(false)
        {
            let (action, requirement) = if expected == "true" {
                ("does not contain", "required")
            } else {
                ("contains", "not allowed")
            };
            out.push(format!(
                "The language code {code} {action} a {property}, and it is {requirement}"
            ));
            continue;
        }
        if filter["op"] != "=" || registry_matches(filter) != Some(false) {
            continue;
        }
        let reason = match (coding.system.as_str(), property) {
            (crate::procedural::UCUM, "canonical") => Some(format!(
                "Code {} has canonical form {}, not {expected} as required",
                coding.code,
                registry
                    .as_ref()
                    .map_or("", crate::procedural::ucum_canonical_units)
            )),
            (crate::procedural::LANG, "language" | "region" | "script") => Some(format!(
                "The language code {code} does not have a {property} of '{expected}'"
            )),
            (crate::procedural::MIME, "base") => {
                Some(format!("The mime type '{code}' is not a {expected}"))
            }
            (crate::procedural::MIME, "registered") if expected == "true" => Some(format!(
                "The mime type '{code}' is not registered with IANA"
            )),
            (crate::procedural::MIME, "registered") => Some(format!(
                "The mime type '{code}' is registered with IANA, and this filter is for media types that are not"
            )),
            _ => None,
        };
        if let Some(reason) = reason {
            out.push(reason);
        }
    }
    out
}

/// A system written `url|version` as the code system and version it names, when that version
/// of the code system is there (provider.js getCodeSystemProvider); a version given beside it
/// that differs is refused ("Version inconsistent").
pub(super) fn piped_system<'a>(
    view: &View,
    system: &'a str,
    version: Option<&str>,
) -> Tx<Option<(&'a str, &'a str)>> {
    let Some((url, piped)) = system.split_once('|') else {
        return Ok(None);
    };
    if url.is_empty() || piped.is_empty() || view.unhinted_version(url, Some(piped)).is_err() {
        return Ok(None);
    }
    if let Some(version) = version
        && version != piped
    {
        return Err(TxError::new(
            422,
            "processing",
            format!("Version inconsistent in {system}: {piped} vs {version}"),
        )
        .with_terminology("invalid-data", "")
        .with_diagnostics());
    }
    Ok(Some((url, piped)))
}

pub(super) fn outside_membership(node: &Node, system: &str, code: &str, input: &Value) -> String {
    let mut label = system.to_owned();
    if let Some(version) = field(input, "version") {
        label.push('|');
        label.push_str(version);
    }
    label.push('#');
    label.push_str(code);
    if let Some(display) = field(input, "display") {
        label.push_str(&format!(" ('{display}')"));
    }
    let canonical = node.canonical.as_deref().unwrap_or("(unidentified)");
    format!("The provided code '{label}' is not in the value set '{canonical}'")
}

/// Whether the include that makes `k` a member takes its code system whole (no filter, no
/// listed codes), looking through system-less includes into their value sets. A value set
/// held as an expansion counts as whole.
fn member_by_whole_system(n: &Node, k: &Key, membership: Membership, memo: &AcceptsMemo) -> bool {
    match membership {
        Membership::Stored => true,
        Membership::Member(i) | Membership::Excluded(i) => {
            let clause = &n.includes[i];
            if clause.system.is_some() {
                return clause.whole_system(n);
            }
            clause.imports.first().is_some_and(|child| {
                memo.get(child.id, &k.version)
                    .is_some_and(|hit| member_by_whole_system(child, k, hit, memo))
            })
        }
        Membership::Absent => false,
    }
}

/// Whether a compose's `inactive = false` leaves the inactive code out through an include of
/// its whole code system, in this value set or one it imports: the one place FHIRsmith reports
/// "valid but is not active" for it (tx/workers/validate.js checkConceptSet; a listed code or
/// a filter's is left out without that issue).
fn excluded_by_whole_system_rule(n: &Node, k: &Key) -> Tx<bool> {
    fn walk(n: &Node, k: &Key, memo: &mut AcceptsMemo, seen: &mut HashSet<NodeId>) -> Tx<bool> {
        if !seen.insert(n.id) {
            return Ok(false);
        }
        if n.stored.is_some() {
            return Ok(false);
        }
        for c in &n.includes {
            if n.active
                && c.system.is_some()
                && !c.has_filters()
                && c.concepts.is_empty()
                && c.accepts_written_memo(&n.view, k, None, memo)?
            {
                return Ok(true);
            }
            for child in &c.imports {
                if walk(child, k, memo, seen)? {
                    return Ok(true);
                }
            }
        }
        Ok(false)
    }
    walk(n, k, &mut AcceptsMemo::default(), &mut HashSet::new())
}

/// Follow the membership traversal's winning path. All imports of a winning
/// clause matched, so the first supplies the display unless the clause lists codes.
fn winning_occurrence<'a>(
    n: &'a Node,
    k: &Key,
    written: Option<&str>,
    membership: Membership,
    memo: &AcceptsMemo,
) -> Option<(&'a Node, Option<&'a Value>)> {
    let c = match membership {
        Membership::Stored => {
            return n
                .find_stored(&k.system, &k.code, Some(&k.version))
                .map(|m| (n, m.annotation.as_deref()));
        }
        Membership::Member(i) => &n.includes[i],
        _ => return None,
    };
    if c.concepts.is_empty() {
        if let Some(child) = c.imports.first() {
            let hit = memo.get(child.id, &k.version)?;
            return winning_occurrence(child, k, written, hit, memo);
        }
        return Some((n, None));
    }
    // (whether the code system is case-insensitive is asked once, not per concept)
    let insensitive = std::cell::OnceCell::new();
    let insensitive = || {
        *insensitive.get_or_init(|| {
            c.system
                .as_ref()
                .is_some_and(|s| !n.view.case_sensitive(s, ver(&c.version)))
        })
    };
    // (the code as written first: validate.js checkConceptSet, `listedConcepts`)
    let a = written
        .and_then(|w| c.concepts.iter().find(|v| v["code"] == w))
        .or_else(|| {
            c.concepts.iter().find(|v| {
                v["code"] == k.code
                    || insensitive()
                        && field(v, "code").is_some_and(|s| s.eq_ignore_ascii_case(&k.code))
            })
        });
    Some((n, a))
}

/// An edition with the ICD-11 grammar (FHIRsmith serves its systems with tx/cs/cs-icd11.js).
fn icd11_grammar(view: &View, system: &str, version: &str) -> bool {
    view.edition_config(system, version)
        .is_some_and(|config| config.open_grammar)
}

/// The reason a code system's provider gives when a filter is asked for a code the code
/// system does not have (FHIRsmith `filterLocate`): LOINC says the code is not valid
/// (tx/cs/cs-loinc.js, sqlite-v2 provider.js `_filterLocate`), UCUM why the unit does not
/// parse (tx/cs/cs-ucum.js), SNOMED CT why the text is not an expression (its `locate`
/// message), BCP 47 and MIME types that the code is not one (cs-lang.js, cs-mimetypes.js),
/// ICD-11 that it is not valid there (cs-icd11.js); the others give none.
fn filter_locate_reason(
    view: &View,
    system: &str,
    version: Option<&str>,
    code: &str,
) -> Option<String> {
    if let Some(reason) = view.virtual_filter_error(system, version, code) {
        return Some(reason);
    }
    match system {
        _ if let Some(message) = view.edition_message(
            system,
            version,
            |c| c.filter_unknown_code_message_id.as_ref(),
            code,
        ) =>
        {
            // compatibility.filterUnknownCodeMessageId (LOINC, OMOP: their filterLocate)
            Some(message)
        }
        crate::procedural::UCUM => view
            .invalid_code_reason(system, version, code)
            .map(|reason| format!("Invalid UCUM code: {reason}")),
        crate::edition::SCT => view.invalid_code_reason(system, version, code),
        crate::procedural::LANG => Some(format!("Invalid language code: {code}")),
        crate::procedural::MIME => view
            .invalid_code_reason(system, version, code)
            .or_else(|| Some(format!("Invalid mime type '{code}'"))),
        _ if icd11_grammar(view, system, version.unwrap_or("")) => {
            view.invalid_code_reason(system, version, code)
        }
        _ if view
            .edition_config(system, version.unwrap_or(""))
            .is_some_and(|c| c.cpt_grammar) =>
        {
            view.invalid_code_reason(system, version, code)
        }
        _ => None,
    }
}

pub(in crate::engine) fn unknown_system_diagnostic(
    view: &View,
    system: &str,
    version: Option<&str>,
) -> (String, String, &'static str) {
    match version {
        Some(version) => {
            unknown_version_diagnostic(system, version, view.presented_versions(system), false)
        }
        None => (
            system.to_owned(),
            format!(
                "A definition for CodeSystem '{system}' could not be found, so the code cannot be validated"
            ),
            "UNKNOWN_CODESYSTEM",
        ),
    }
}

fn unknown_version_diagnostic(
    system: &str,
    version: &str,
    available: Vec<String>,
    resolved: bool,
) -> (String, String, &'static str) {
    let mut message = format!(
        "A definition for CodeSystem '{system}' version '{version}' could not be found, so the code cannot be validated."
    );
    if available.is_empty() && !resolved {
        message.push_str(" No versions of this code system are known");
        return (
            system.to_owned(),
            message,
            "UNKNOWN_CODESYSTEM_VERSION_NONE",
        );
    }
    message.push_str(" Valid versions: ");
    if let Some((last, previous)) = available.split_last() {
        let separator = match previous.len() {
            0 => "",
            1 => " or ",
            _ => " and ",
        };
        message.push_str(&previous.join(", "));
        message.push_str(separator);
        message.push_str(last);
    }
    (
        format!("{system}|{version}"),
        message,
        "UNKNOWN_CODESYSTEM_VERSION",
    )
}

/// Whether an include of the value set, or of a value set it imports at any depth, has
/// the property `test` checks.
pub(super) fn any_include(node: &Node, test: &impl Fn(&Clause) -> bool) -> bool {
    find_include(node, test).is_some()
}

fn find_include<'a>(
    node: &'a Node,
    mut test: impl FnMut(&'a Clause) -> bool,
) -> Option<&'a Clause> {
    fn walk<'a>(
        node: &'a Node,
        test: &mut impl FnMut(&'a Clause) -> bool,
        seen: &mut HashSet<NodeId>,
    ) -> Option<&'a Clause> {
        for clause in &node.includes {
            if test(clause) {
                return Some(clause);
            }
            for child in &clause.imports {
                if seen.insert(child.id)
                    && let Some(found) = walk(child, test, seen)
                {
                    return Some(found);
                }
            }
        }
        None
    }
    walk(node, &mut test, &mut HashSet::new())
}

/// Whether membership of a coding of `system`, a code system that is not available, is
/// unknown rather than false. FHIRsmith (tx/workers/validate.js ValueSetChecker.check) goes
/// through the includes in order, each answer replacing the one before until one is true:
/// an include of the system stops the check, unknown; an include of another system says
/// false; an include of value sets only says what the last of its value sets checked says
/// (each checked the same way, while the answer is still true). So an imported value set
/// of the system makes membership unknown only when no later include says false.
pub(super) fn might_include_unavailable_coding(node: &Node, system: &str) -> bool {
    /// None: unknown
    fn check(node: &Node, system: &str, memo: &mut HashMap<NodeId, Option<bool>>) -> Option<bool> {
        if let Some(&cached) = memo.get(&node.id) {
            return cached;
        }
        // validate.js check(): the includes are a union, so an include of the unavailable
        // system (whose imports are then not looked at) makes the answer unknown unless
        // another include has the code; a later include without it does not overwrite that
        // (FHIRsmith 9a599627, `unknownIncludes`)
        let mut result = Some(false);
        for clause in &node.includes {
            let mut included = match clause.system.as_deref() {
                None => Some(true),
                Some(s) if s == system => {
                    result = None;
                    continue;
                }
                Some(_) => Some(false),
            };
            for import in &clause.imports {
                if included == Some(true) {
                    included = check(import, system, memo);
                }
            }
            match included {
                Some(true) => {
                    result = Some(true);
                    break;
                }
                None => result = None,
                Some(false) => {}
            }
        }
        memo.insert(node.id, result);
        result
    }
    check(node, system, &mut HashMap::new()).is_none()
}

/// The version of `system` a value set implies (validate.js findVSVersionForSystem, FHIRsmith
/// bf4802f9, 0bfa7f3a): the newest its includes of it state, in it or a value set it imports,
/// and none when one of them states none (any version).
pub(super) fn vs_implied_version(node: &Node, system: &str) -> Option<String> {
    fn collect(
        node: &Node,
        system: &str,
        versions: &mut Vec<String>,
        any: &mut bool,
        seen: &mut HashSet<NodeId>,
    ) {
        if !seen.insert(node.id) {
            return;
        }
        for clause in &node.includes {
            if clause.system.as_deref() == Some(system) {
                match &clause.declared_version {
                    Some(v) => versions.push(v.clone()),
                    None => *any = true,
                }
            }
            for import in &clause.imports {
                collect(import, system, versions, any, seen);
            }
        }
    }
    let (mut versions, mut any) = (vec![], false);
    collect(node, system, &mut versions, &mut any, &mut HashSet::new());
    if any {
        return None;
    }
    versions
        .into_iter()
        .max_by_key(|v| crate::catalog::version_key(v))
}

/// Whether an include of `system` (in the value set or one it imports) states a version.
pub(super) fn includes_pin_a_version(node: &Node, system: &str) -> bool {
    any_include(node, &|clause| {
        clause.system.as_deref() == Some(system) && clause.declared_version.is_some()
    })
}
