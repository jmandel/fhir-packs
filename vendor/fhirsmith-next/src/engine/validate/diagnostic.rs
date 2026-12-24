//! Typed validation diagnostics and pure decision helpers for `$validate-code`.
//!
//! Instead of building and scraping raw `serde_json::Value` `OperationOutcome.issue` objects
//! during validation, `validate_request()` accumulates typed [`Diagnostic`] values, performs
//! CodeableConcept severity downgrades, error/validity queries, and localization on typed fields,
//! and renders FHIR `OperationOutcome.issue` JSON once at the wire boundary.
use crate::engine::messages;
use serde_json::{Value, json};

/// FHIR OperationOutcome issue severity.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Severity {
    Error,
    Warning,
    Information,
}

impl Severity {
    pub(super) fn as_str(self) -> &'static str {
        match self {
            Self::Error => "error",
            Self::Warning => "warning",
            Self::Information => "information",
        }
    }

    pub(super) fn from_str_or_warning(s: &str) -> Self {
        match s {
            "error" | "fatal" => Self::Error,
            "information" => Self::Information,
            _ => Self::Warning,
        }
    }
}

/// A typed validation issue accumulated during `$validate-code` before wire serialization.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Diagnostic {
    pub severity: Severity,
    pub code: String,
    pub detail_code: String,
    pub message_id: String,
    pub text: String,
    pub expression: Option<String>,
    pub in_summary: bool,
    pub coding_index: Option<usize>,
    /// Structured template arguments for direct `(message_id, args)` localization without
    /// reverse-parsing the English text when available.
    pub args: Option<Vec<Option<String>>>,
}

impl Diagnostic {
    pub(super) fn new(
        severity: Severity,
        code: impl Into<String>,
        detail_code: impl Into<String>,
        message_id: impl Into<String>,
        text: impl Into<String>,
    ) -> Self {
        Self {
            severity,
            code: code.into(),
            detail_code: detail_code.into(),
            message_id: message_id.into(),
            text: text.into(),
            expression: None,
            in_summary: false,
            coding_index: None,
            args: None,
        }
    }

    pub(super) fn with_expression(mut self, expression: Option<impl Into<String>>) -> Self {
        self.expression = expression.map(Into::into);
        self
    }

    pub(super) fn with_coding_index(mut self, coding_index: Option<usize>) -> Self {
        self.coding_index = coding_index;
        self
    }

    pub(super) fn with_summary(mut self, in_summary: bool) -> Self {
        self.in_summary = in_summary;
        self
    }

    pub(super) fn with_args(mut self, args: Vec<Option<String>>) -> Self {
        self.args = Some(args);
        self
    }

    /// The issue that a coding is not in the value set. Of one coding among those of a
    /// CodeableConcept (`among_codings`) it is information, as another coding may be in the
    /// value set; otherwise it is an error. Some causes (an unresolvable system, a value set
    /// used as a system, an inactive or abstract code) report it as an error either way.
    pub(super) fn not_in_value_set(
        among_codings: bool,
        message: impl Into<String>,
        path: impl Into<String>,
        coding_index: Option<usize>,
    ) -> Self {
        Self::new(
            if among_codings {
                Severity::Information
            } else {
                Severity::Error
            },
            "code-invalid",
            if among_codings {
                "this-code-not-in-vs"
            } else {
                "not-in-vs"
            },
            "None_of_the_provided_codes_are_in_the_value_set_one",
            message,
        )
        .with_expression(Some(path))
        .with_coding_index(coding_index)
        .with_summary(!among_codings)
    }

    /// Whether this diagnostic is an unknown-code-system error that can be downgraded to a
    /// warning when another coding in a `CodeableConcept` matched the value set.
    pub(super) fn is_unknown_system_error(&self) -> bool {
        self.severity == Severity::Error
            && matches!(
                self.message_id.as_str(),
                "UNKNOWN_CODESYSTEM"
                    | "UNKNOWN_CODESYSTEM_VERSION"
                    | "UNKNOWN_CODESYSTEM_VERSION_NONE"
            )
    }

    /// Whether this diagnostic reports `Unknown_Code_in_Version`.
    pub(super) fn is_unknown_code_in_version(&self) -> bool {
        self.message_id == "Unknown_Code_in_Version"
    }

    /// Render this typed diagnostic into a FHIR `OperationOutcome.issue` JSON object at the
    /// wire boundary.
    pub(super) fn to_issue_json(&self) -> Value {
        issue(
            self.severity.as_str(),
            &self.code,
            &self.detail_code,
            &self.message_id,
            &self.text,
            self.expression.as_deref(),
        )
    }
}

/// Render a FHIR `OperationOutcome.issue` JSON object.
pub(in crate::engine) fn issue(
    severity: &str,
    code: &str,
    tx: &str,
    id: &str,
    msg: &str,
    path: Option<&str>,
) -> Value {
    let mut v = json!({
        "severity": severity,
        "code": code,
        "details": {
            "text": msg,
            "coding": [{
                "system": "http://hl7.org/fhir/tools/CodeSystem/tx-issue-type",
                "code": tx
            }]
        }
    });
    if let Some(p) = path {
        v["expression"] = json!([p]);
    }
    if !id.is_empty() {
        v["extension"] = json!([{
            "url": "http://hl7.org/fhir/StructureDefinition/operationoutcome-message-id",
            "valueString": id
        }]);
    }
    v
}

/// validate.js `UNKNOWN_CODESYSTEM_CODING_NOT_CHECKED`.
pub(super) fn coding_not_checked(unavailable: &str) -> String {
    format!(
        "A definition for the code system '{unavailable}' could not be found, so this coding was not checked. The CodeableConcept is still valid: another coding is in the value set"
    )
}

/// Whether any accumulated diagnostic has `error` severity.
pub(super) fn has_error(diagnostics: &[Diagnostic]) -> bool {
    diagnostics.iter().any(|d| d.severity == Severity::Error)
}

/// Whether any accumulated diagnostic carries `Unknown_Code_in_Version`.
pub(super) fn has_unknown_code_in_version(diagnostics: &[Diagnostic]) -> bool {
    diagnostics
        .iter()
        .any(Diagnostic::is_unknown_code_in_version)
}

/// Final `result` boolean calculation (`ok === true && !op.hasErrors()`).
pub(super) fn resolve_result_validity(
    valid_before_errors: bool,
    diagnostics: &[Diagnostic],
) -> bool {
    valid_before_errors && !has_error(diagnostics)
}

/// Downgrade an unknown-code-system error on `coding_index` to a warning when another coding
/// in the `CodeableConcept` matched the value set (`validate.js #2272`, `matchedCodings`).
///
/// In ValueSet validation (`in_value_set == true`), the message id and text switch to
/// `UNKNOWN_CODESYSTEM_CODING_NOT_CHECKED` and the summary `messages` list is updated in place.
/// In CodeSystem validation (`in_value_set == false`, JS `internallyDefined`), only the severity
/// becomes `Warning` while the original message id and text are preserved.
pub(super) fn downgrade_unknown_system_for_matched_cc(
    diagnostics: &mut [Diagnostic],
    messages: &mut Vec<String>,
    coding_index: usize,
    unavailable: &str,
    in_value_set: bool,
) {
    let at = format!("CodeableConcept.coding[{coding_index}].system");
    for diag in diagnostics {
        let matches_coding =
            diag.coding_index == Some(coding_index) || diag.expression.as_deref() == Some(&at);
        if diag.is_unknown_system_error()
            && matches_coding
            && diag.expression.as_deref() == Some(&at)
        {
            diag.severity = Severity::Warning;
            if in_value_set {
                diag.message_id = "UNKNOWN_CODESYSTEM_CODING_NOT_CHECKED".to_owned();
                let now = coding_not_checked(unavailable);
                let was = std::mem::replace(&mut diag.text, now.clone());
                diag.args = Some(vec![Some(unavailable.to_owned())]);
                messages.retain(|m| m != &was);
                messages.push(now);
            }
        }
    }
}

/// Localize typed diagnostics in place, preferring direct `(message_id, args)` rendering when
/// structured arguments are present and falling back to template-based localization otherwise.
/// Returns `(english, localised)` pairs for every diagnostic whose text changed.
pub(super) fn localise_diagnostics(
    diagnostics: &mut [Diagnostic],
    params: &Value,
    english_only: &[&str],
) -> Vec<(String, String)> {
    let mut pairs = Vec::new();
    for diag in diagnostics {
        if diag.message_id.is_empty() || english_only.contains(&diag.message_id.as_str()) {
            continue;
        }
        let localised = diag
            .args
            .as_deref()
            .and_then(|args| messages::localise_with_args(params, &diag.message_id, args))
            .or_else(|| messages::localise_text(params, &diag.message_id, &diag.text, &[]));
        if let Some(local) = localised
            && local != diag.text
        {
            let old = std::mem::replace(&mut diag.text, local.clone());
            pairs.push((old, local));
        }
    }
    pairs
}

/// Apply `(english, localised)` translations to summary messages and re-sort in JS UTF-16 order
/// (`mt.sort()` in `tx/workers/validate.js:1590`), deduplicating identical entries.
pub(super) fn localise_summary_messages(messages: &mut Vec<String>, pairs: &[(String, String)]) {
    if pairs.is_empty() || messages.is_empty() {
        return;
    }
    let mut sorted_pairs: Vec<&(String, String)> = pairs.iter().collect();
    sorted_pairs.sort_by_key(|(old, _)| std::cmp::Reverse(old.len()));
    for msg in messages.iter_mut() {
        if let Some((_, local)) = sorted_pairs.iter().find(|(old, _)| old == msg) {
            *msg = local.clone();
        } else {
            for (old, local) in &sorted_pairs {
                if msg.contains(old.as_str()) {
                    *msg = msg.replace(old.as_str(), local);
                }
            }
        }
    }
    messages.sort_by(|a, b| a.encode_utf16().cmp(b.encode_utf16()));
    messages.dedup();
}

/// Pure inputs for version-resolution precedence in `inspect()`.
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct VersionPrecedenceInput<'a> {
    pub in_value_set: bool,
    pub has_system_in_vs: bool,
    pub narrowed: Option<&'a str>,
    pub force_version: Option<&'a str>,
    pub selected_overload: Option<&'a str>,
    pub declared_version: Option<&'a str>,
    pub default_version: Option<&'a str>,
    pub check_version: Option<&'a str>,
    pub unversioned_submitted: Option<&'a str>,
    pub pattern_submitted: Option<&'a str>,
    pub compose_version: Option<&'a str>,
    pub supplied_version: Option<&'a str>,
    /// For `CodeSystem/$validate-code`: when the named CodeSystem version differs from
    /// `supplied_version` and already contains the code, validate in `named_version`.
    pub cs_named_version_match: Option<&'a str>,
}

/// Pure decision helper implementing FHIRsmith's version-resolution precedence for
/// `ValueSet/$validate-code` and `CodeSystem/$validate-code`.
pub(super) fn resolve_version_precedence<'a>(
    input: &VersionPrecedenceInput<'a>,
) -> Option<&'a str> {
    if input.in_value_set && !input.has_system_in_vs {
        // When the ValueSet does not include this system anywhere in its compose tree or
        // stored expansion, look up the coding in its own stated version rather than
        // overriding it with a default system-version rule (validate.js lookupVersion).
        input
            .supplied_version
            .or(input.force_version)
            .or(input.default_version)
            .or(input.check_version)
    } else if input.in_value_set {
        input
            .narrowed
            .or(input.force_version)
            .or(input.selected_overload)
            .or(input.declared_version)
            .or(input.default_version)
            .or(input.check_version)
            .or(input.unversioned_submitted)
            .or(input.pattern_submitted)
            .or(input.compose_version)
            .or(input.supplied_version)
    } else if let Some(named_version) = input.cs_named_version_match {
        Some(named_version)
    } else {
        // CodeSystem validation with no version asked takes a check rule's version, known
        // or not (worker.js determineVersionBase, then resolveCodeSystem).
        input.supplied_version.or_else(|| {
            input
                .check_version
                .filter(|_| input.force_version.is_none() && input.default_version.is_none())
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn diagnostic_renders_expected_fhir_issue_json() {
        let diag = Diagnostic::new(
            Severity::Error,
            "code-invalid",
            "invalid-code",
            "Unknown_Code_in_Version",
            "Unknown code 'x' in the CodeSystem 'http://example.org' version '1.0'",
        )
        .with_expression(Some("Coding.code"))
        .with_coding_index(Some(0));

        assert_eq!(
            diag.to_issue_json(),
            json!({
                "severity": "error",
                "code": "code-invalid",
                "details": {
                    "text": "Unknown code 'x' in the CodeSystem 'http://example.org' version '1.0'",
                    "coding": [{
                        "system": "http://hl7.org/fhir/tools/CodeSystem/tx-issue-type",
                        "code": "invalid-code"
                    }]
                },
                "expression": ["Coding.code"],
                "extension": [{
                    "url": "http://hl7.org/fhir/StructureDefinition/operationoutcome-message-id",
                    "valueString": "Unknown_Code_in_Version"
                }]
            })
        );

        let bare = Diagnostic::new(
            Severity::Warning,
            "not-found",
            "vs-invalid",
            "",
            "example warning",
        );
        let rendered = bare.to_issue_json();
        assert!(rendered.get("expression").is_none());
        assert!(rendered.get("extension").is_none());
    }

    #[test]
    fn downgrade_unknown_system_in_valueset_vs_codesystem_mode() {
        let original = "A definition for CodeSystem 'http://missing.example' could not be found, so the code cannot be validated";
        let mut vs_diags = vec![
            Diagnostic::new(
                Severity::Error,
                "not-found",
                "not-found",
                "UNKNOWN_CODESYSTEM",
                original,
            )
            .with_expression(Some("CodeableConcept.coding[1].system"))
            .with_coding_index(Some(1)),
            Diagnostic::new(
                Severity::Error,
                "invalid",
                "invalid-display",
                "Display_Name_for__should_be_one_of__instead_of",
                "Wrong Display Name",
            )
            .with_expression(Some("CodeableConcept.coding[0].display"))
            .with_coding_index(Some(0)),
        ];
        let mut messages = vec![original.to_owned(), "Wrong Display Name".to_owned()];

        downgrade_unknown_system_for_matched_cc(
            &mut vs_diags,
            &mut messages,
            1,
            "http://missing.example",
            true,
        );
        assert_eq!(vs_diags[0].severity, Severity::Warning);
        assert_eq!(
            vs_diags[0].message_id,
            "UNKNOWN_CODESYSTEM_CODING_NOT_CHECKED"
        );
        assert_eq!(
            vs_diags[0].text,
            coding_not_checked("http://missing.example")
        );
        assert!(!messages.contains(&original.to_owned()));
        assert!(messages.contains(&coding_not_checked("http://missing.example")));
        // Non-unknown-system error on coding[0] stays untouched
        assert_eq!(vs_diags[1].severity, Severity::Error);
        assert!(has_error(&vs_diags));
        assert!(!resolve_result_validity(true, &vs_diags));

        // In CodeSystem mode (`in_value_set == false`), severity becomes Warning while
        // keeping the original UNKNOWN_CODESYSTEM message_id and text.
        let mut cs_diags = vec![
            Diagnostic::new(
                Severity::Error,
                "not-found",
                "not-found",
                "UNKNOWN_CODESYSTEM",
                original,
            )
            .with_expression(Some("CodeableConcept.coding[1].system"))
            .with_coding_index(Some(1)),
        ];
        let mut cs_messages = vec![original.to_owned()];
        downgrade_unknown_system_for_matched_cc(
            &mut cs_diags,
            &mut cs_messages,
            1,
            "http://missing.example",
            false,
        );
        assert_eq!(cs_diags[0].severity, Severity::Warning);
        assert_eq!(cs_diags[0].message_id, "UNKNOWN_CODESYSTEM");
        assert_eq!(cs_diags[0].text, original);
        assert_eq!(cs_messages, vec![original.to_owned()]);
        assert!(!has_error(&cs_diags));
        assert!(resolve_result_validity(true, &cs_diags));
    }

    #[test]
    fn unknown_code_in_version_and_validity_queries_use_typed_fields() {
        let diags = vec![
            Diagnostic::not_in_value_set(
                true,
                "not in vs",
                "CodeableConcept.coding[0].code",
                Some(0),
            ),
            Diagnostic::new(
                Severity::Warning,
                "code-invalid",
                "invalid-code",
                "Unknown_Code_in_Version",
                "Unknown code",
            ),
        ];
        assert!(!has_error(&diags));
        assert!(has_unknown_code_in_version(&diags));
        assert!(resolve_result_validity(true, &diags));
        assert!(!resolve_result_validity(false, &diags));
    }

    #[test]
    fn version_resolution_precedence_matches_specification() {
        // ValueSet containing system: narrowed > force > overload > declared > default > check > unversioned > pattern > compose > supplied
        let base = VersionPrecedenceInput {
            in_value_set: true,
            has_system_in_vs: true,
            narrowed: Some("4.0.1"),
            force_version: Some("4.0.0"),
            selected_overload: Some("3.0.0"),
            declared_version: Some("2.0.0"),
            default_version: Some("1.5.0"),
            check_version: Some("1.4.0"),
            unversioned_submitted: Some("1.3.0"),
            pattern_submitted: Some("1.2.x"),
            compose_version: Some("1.1.0"),
            supplied_version: Some("1.0.0"),
            cs_named_version_match: None,
        };
        assert_eq!(resolve_version_precedence(&base), Some("4.0.1"));
        assert_eq!(
            resolve_version_precedence(&VersionPrecedenceInput {
                narrowed: None,
                ..base
            }),
            Some("4.0.0")
        );
        assert_eq!(
            resolve_version_precedence(&VersionPrecedenceInput {
                narrowed: None,
                force_version: None,
                ..base
            }),
            Some("3.0.0")
        );
        assert_eq!(
            resolve_version_precedence(&VersionPrecedenceInput {
                narrowed: None,
                force_version: None,
                selected_overload: None,
                ..base
            }),
            Some("2.0.0")
        );

        // ValueSet NOT containing system: supplied > force > default > check
        let outside = VersionPrecedenceInput {
            in_value_set: true,
            has_system_in_vs: false,
            force_version: Some("4.0.0"),
            default_version: Some("1.5.0"),
            supplied_version: Some("1.0.0"),
            ..Default::default()
        };
        assert_eq!(resolve_version_precedence(&outside), Some("1.0.0"));
        assert_eq!(
            resolve_version_precedence(&VersionPrecedenceInput {
                supplied_version: None,
                ..outside
            }),
            Some("4.0.0")
        );

        // CodeSystem route: named version match > supplied > check (when no force/default)
        assert_eq!(
            resolve_version_precedence(&VersionPrecedenceInput {
                in_value_set: false,
                supplied_version: Some("1.0.0"),
                cs_named_version_match: Some("2.0.0"),
                ..Default::default()
            }),
            Some("2.0.0")
        );
        assert_eq!(
            resolve_version_precedence(&VersionPrecedenceInput {
                in_value_set: false,
                check_version: Some("3.0.0"),
                ..Default::default()
            }),
            Some("3.0.0")
        );
        assert_eq!(
            resolve_version_precedence(&VersionPrecedenceInput {
                in_value_set: false,
                force_version: Some("4.0.0"),
                check_version: Some("3.0.0"),
                ..Default::default()
            }),
            None
        );
    }

    #[test]
    fn typed_args_localize_dutch_display_note_without_round_trip_parsing() {
        let english = "There are no valid display names found for the code http://snomed.info/sct#1179527004 for language(s) 'nl'. The display is 'Lidocaine synonym' which is a valid display for the default language";
        let default_display = "Lidocaine preferred default";
        let mut diagnostics = vec![
            Diagnostic::new(
                Severity::Information,
                "invalid",
                "invalid-display",
                "NO_VALID_DISPLAY_FOUND_NONE_FOR_LANG_OK",
                english,
            )
            .with_expression(Some("Coding.display"))
            .with_args(vec![
                Some("Lidocaine synonym".into()),
                Some("http://snomed.info/sct".into()),
                Some("1179527004".into()),
                Some("nl".into()),
                Some(default_display.into()),
            ]),
        ];
        let mut messages = vec![english.to_owned()];
        let params = json!({
            "resourceType": "Parameters",
            "parameter": [{"name": "__Accept-Language", "valueCode": "nl-NL, nl;q=0.9"}]
        });
        let pairs = localise_diagnostics(&mut diagnostics, &params, &[]);
        localise_summary_messages(&mut messages, &pairs);

        let expected = format!(
            "Er zijn geen geldige weergavenamen gevonden voor de code http://snomed.info/sct#1179527004 voor taal/talen 'nl'. De weergavenaam '{default_display}' is de standaard weergavenaam"
        );
        assert_eq!(diagnostics[0].text, expected);
        assert_eq!(messages, vec![expected]);
    }
}
