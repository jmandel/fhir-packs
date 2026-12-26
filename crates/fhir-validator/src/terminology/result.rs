//! Outcomes of terminology requests.

use crate::json::Node;
use crate::message::Severity;
use crate::terminology::java::JavaSet;
use crate::terminology::model::{
    same_content,
    self, array, extension_text, object, set, set_list, set_text, string, url, CodeableConcept,
    ValueSet,
};

/// `TerminologyServiceErrorClass`
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ErrorClass {
    Unknown,
    NoService,
    ServerError,
    ResourceUnsupported,
    CodeSystemUnsupported,
    CodeSystemUnsupportedVersion,
    BlockedByOptions,
    InternalError,
    BusinessRule,
    TooCostly,
    Processing,
    ValueSetUnknown,
}

const CLASSES: [(ErrorClass, &str); 12] = [
    (ErrorClass::Unknown, "UNKNOWN"),
    (ErrorClass::NoService, "NOSERVICE"),
    (ErrorClass::ServerError, "SERVER_ERROR"),
    (ErrorClass::ResourceUnsupported, "RESOURCE_UNSUPPORTED"),
    (ErrorClass::CodeSystemUnsupported, "CODESYSTEM_UNSUPPORTED"),
    (ErrorClass::CodeSystemUnsupportedVersion, "CODESYSTEM_UNSUPPORTED_VERSION"),
    (ErrorClass::BlockedByOptions, "BLOCKED_BY_OPTIONS"),
    (ErrorClass::InternalError, "INTERNAL_ERROR"),
    (ErrorClass::BusinessRule, "BUSINESS_RULE"),
    (ErrorClass::TooCostly, "TOO_COSTLY"),
    (ErrorClass::Processing, "PROCESSING"),
    (ErrorClass::ValueSetUnknown, "VALUESET_UNKNOWN"),
];

impl ErrorClass {
    pub fn name(self) -> &'static str {
        CLASSES.iter().find(|(c, _)| *c == self).expect("every class has a name").1
    }

    pub fn from_name(name: &str) -> Option<ErrorClass> {
        if name == "VALUESET_UNSUPPORTED" {
            return Some(ErrorClass::ResourceUnsupported);
        }
        CLASSES.iter().find(|(_, n)| *n == name).map(|(c, _)| *c)
    }

    /// The failure is about the service, not the content.
    pub fn is_infrastructure(self) -> bool {
        use ErrorClass::*;
        matches!(self, NoService | ServerError | ResourceUnsupported)
    }
}

/// Codes of FHIR's `issue-type`.
const ISSUE_TYPES: [&str; 37] = [
    "business-rule", "code-invalid", "conflict", "deleted", "duplicate", "exception", "expired",
    "extension", "forbidden", "incomplete", "informational", "invalid", "invariant",
    "limited-filter", "lock-error", "login", "multiple-matches", "no-store", "not-found",
    "not-supported", "processing", "required", "security", "structure", "success", "suppressed",
    "throttled", "timeout", "too-costly", "too-long", "transient", "unknown", "value", "?",
    "information", "fatal", "error",
];

pub fn issue_type(code: &str) -> Option<&'static str> {
    ISSUE_TYPES.iter().find(|c| **c == code).copied()
}

pub fn severity(code: &str) -> Option<Severity> {
    [Severity::Fatal, Severity::Error, Severity::Warning, Severity::Information]
        .into_iter()
        .find(|s| s.code() == code)
}

/// `OperationOutcome.issue`
#[derive(Debug, Clone, PartialEq)]
pub struct Issue {
    pub severity: Severity,
    pub code: &'static str,
    pub text: Option<String>,
    /// `details.coding` as system and code; terminology issues have a `tx-issue-type`.
    pub codings: Vec<(String, String)>,
    pub expressions: Vec<String>,
    pub message_id: Option<String>,
    /// Address of the server that raised the issue.
    pub server: Option<String>,
    pub diagnostics: Option<String>,
    /// The text does not belong in the summary message.
    pub not_in_message: bool,
    /// An answer is copied for those who ask again.
    pub copied: crate::budget::Copied,
}

impl Issue {
    pub fn new(severity: Severity, code: &'static str, text: impl Into<String>) -> Issue {
        Issue {
            severity,
            code,
            text: Some(text.into()),
            codings: Vec::new(),
            expressions: Vec::new(),
            message_id: None,
            server: None,
            diagnostics: None,
            not_in_message: false,
            copied: crate::budget::Copied,
        }
    }

    /// With a `tx-issue-type` code.
    pub fn tx(mut self, code: &str) -> Issue {
        self.codings.push((url::TX_ISSUE_TYPE.to_string(), code.to_string()));
        self
    }

    pub fn at(mut self, expression: Option<String>) -> Issue {
        self.expressions.extend(expression);
        self
    }

    pub fn id(mut self, message_id: &str) -> Issue {
        self.message_id = Some(message_id.to_string());
        self
    }

    pub fn text(&self) -> &str {
        self.text.as_deref().unwrap_or("null")
    }

    pub fn is_tx(&self, code: &str) -> bool {
        self.codings.iter().any(|(s, c)| s == url::TX_ISSUE_TYPE && c == code)
    }

    pub fn is_error(&self) -> bool {
        self.severity.is_error()
    }

    pub fn read(n: &Node) -> Result<Issue, String> {
        let text = |name: &str| n.str_at(name).unwrap_or_default();
        let code = issue_type(text("code"));
        let details = n.get("details");
        let codings = details.map_or(&[][..], |d| d.list("coding"));
        let part = |c: &Node, name: &str| c.str_at(name).unwrap_or_default().to_string();
        let extensions = n.list("extension");
        Ok(Issue {
            severity: severity(text("severity"))
                .ok_or_else(|| format!("Unknown IssueSeverity code '{}'", text("severity")))?,
            code: code.ok_or_else(|| format!("Unknown IssueType code '{}'", text("code")))?,
            text: details.and_then(|d| d.str_at("text")).map(str::to_string),
            codings: codings.iter().map(|c| (part(c, "system"), part(c, "code"))).collect(),
            expressions: n
                .list("expression")
                .iter()
                .filter_map(|e| e.as_str().map(str::to_string))
                .collect(),
            message_id: extension_text(extensions, url::MESSAGE_ID),
            server: extension_text(extensions, url::ISSUE_SERVER),
            diagnostics: n.str_at("diagnostics").map(str::to_string),
            not_in_message: false,
            copied: crate::budget::Copied,
        })
    }

    pub fn to_node(&self) -> Node {
        let mut extensions = Vec::new();
        for (url, kind, value) in [
            (url::MESSAGE_ID, "String", &self.message_id),
            (url::ISSUE_SERVER, "Url", &self.server),
        ] {
            if let Some(v) = value {
                extensions.push(model::make_extension(url, &model::Value::new(kind, string(v))));
            }
        }
        let coding = |(s, c): &(String, String)| object([("system", string(s)), ("code", string(c))]);
        let mut details = object([]);
        set_list(&mut details, "coding", self.codings.iter().map(coding).collect());
        set_text(&mut details, "text", self.text.as_deref());
        let mut n = object([]);
        set_list(&mut n, "extension", extensions);
        set(&mut n, "severity", string(self.severity.code()));
        set(&mut n, "code", string(self.code));
        set(&mut n, "details", details);
        set_text(&mut n, "diagnostics", self.diagnostics.as_deref());
        set_list(&mut n, "expression", self.expressions.iter().map(string).collect());
        n
    }
}

pub fn outcome_node(issues: &[Issue]) -> Node {
    let mut n = object([("resourceType", string("OperationOutcome"))]);
    set_list(&mut n, "issue", issues.iter().map(Issue::to_node).collect());
    n
}

/// The concept a code was found to be.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Definition {
    pub code: Option<String>,
    pub display: Option<String>,
    pub definition: Option<String>,
}

impl Definition {
    pub fn new(code: Option<&str>, display: Option<&str>) -> Definition {
        let own = |s: Option<&str>| s.map(str::to_string);
        Definition { code: own(code), display: own(display), definition: None }
    }
}

/// Whether a code is valid, and what is known about it.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct ValidationResult {
    pub definition: Option<Definition>,
    pub preferred_display: Option<String>,
    pub system: Option<String>,
    pub version: Option<String>,
    /// Absent if there is nothing to report.
    pub severity: Option<Severity>,
    pub(super) messages: Vec<String>,
    pub error_class: Option<ErrorClass>,
    pub diagnostics: Option<String>,
    pub issues: Vec<Issue>,
    pub codeable_concept: Option<CodeableConcept>,
    pub unknown_systems: Option<JavaSet>,
    pub inactive: bool,
    /// Set for statuses other than active and inactive.
    pub status: Option<String>,
    /// Address of the server that answered; absent if the answer is local.
    pub server: Option<String>,
    /// An error about the display alone leaves the code valid.
    pub display_error_only: bool,
}

impl PartialEq for CodeableConcept {
    fn eq(&self, other: &CodeableConcept) -> bool {
        same_content(&self.to_node(), &other.to_node())
    }
}

impl ValidationResult {
    /// A valid code.
    pub fn found(
        system: Option<&str>,
        version: Option<&str>,
        definition: Option<Definition>,
        display: Option<String>,
    ) -> ValidationResult {
        ValidationResult {
            system: system.map(str::to_string),
            version: version.map(str::to_string),
            definition,
            preferred_display: display,
            ..Default::default()
        }
    }

    /// A problem, with no message beyond those of the issues. Java takes the texts of errors, or if
    /// there are none of the first warning, or of the first issue.
    pub fn from_issues(
        severity: Option<Severity>,
        message: Option<String>,
        issues: Vec<Issue>,
    ) -> ValidationResult {
        let mut r = ValidationResult { severity, ..Default::default() };
        r.add_message(message);
        r.mine_issues(&issues);
        for worst in [Some(Severity::Warning), None] {
            let relevant = |i: &&Issue| !i.not_in_message && worst.is_none_or(|w| i.severity == w);
            if r.messages.is_empty() {
                r.messages.extend(issues.iter().find(relevant).map(|i| i.text().to_string()));
            }
        }
        r.issues = issues;
        r
    }

    /// A problem with an error class.
    pub fn error(
        severity: Severity,
        message: impl Into<String>,
        class: Option<ErrorClass>,
        issues: Vec<Issue>,
    ) -> ValidationResult {
        let mut r = ValidationResult {
            severity: Some(severity),
            messages: vec![message.into()],
            error_class: class,
            ..Default::default()
        };
        r.mine_issues(&issues);
        r.issues = issues;
        r
    }

    /// Adds the texts of errors to the message.
    pub fn mine_issues(&mut self, issues: &[Issue]) {
        for i in issues.iter().filter(|i| i.severity == Severity::Error) {
            self.add_message(Some(i.text().to_string()));
        }
    }

    pub fn mine_own_issues(&mut self) {
        let issues = std::mem::take(&mut self.issues);
        self.mine_issues(&issues);
        self.issues = issues;
    }

    pub fn add_message(&mut self, message: Option<String>) {
        // Each one is compared with all before it.
        crate::budget::look_for(self.messages.len() * size_of::<String>());
        if let Some(m) = message.filter(|m| !self.messages.contains(m)) {
            crate::budget::push(&mut self.messages, m);
        }
    }

    pub fn set_message(&mut self, message: Option<String>) {
        self.messages = message.into_iter().collect();
    }

    pub fn is_ok(&self) -> bool {
        !self.severity.is_some_and(Severity::is_error) || self.display_error_only
    }

    pub fn message(&self) -> Option<String> {
        join_sorted(self.messages.iter())
    }

    /// The message without what the issues say.
    pub fn trimmed_message(&self) -> Option<String> {
        let said = |m: &&String| {
            crate::budget::look_for(self.issues.len() * size_of::<Issue>());
            self.issues.iter().any(|i| i.text.as_ref() == Some(m))
        };
        join_sorted(self.messages.iter().filter(|m| !said(m)))
    }

    /// Whether the message only repeats issues that are at least as severe as the result.
    pub fn message_is_in_issues(&self) -> bool {
        let severity = self.severity.unwrap_or(Severity::Information);
        self.messages.iter().all(|m| {
            crate::budget::look_for(self.issues.len() * size_of::<Issue>());
            self.issues.iter().any(|i| i.severity <= severity && i.text.as_ref() == Some(m))
        })
    }

    pub fn display(&self) -> Option<&str> {
        let defined = || self.definition.as_ref()?.display.as_deref();
        self.preferred_display.as_deref().or_else(defined)
    }

    pub fn code(&self) -> Option<&str> {
        self.definition.as_ref()?.code.as_deref()
    }

    pub fn set_status(&mut self, inactive: bool, status: Option<String>) {
        self.inactive = inactive;
        // The inactive flag already says as much as these two.
        if !matches!(status.as_deref(), Some("inactive" | "active")) {
            self.status = status;
        }
    }

    pub fn with_status(mut self, inactive: bool, status: Option<String>) -> ValidationResult {
        self.set_status(inactive, status);
        self
    }

    pub fn is_no_service(&self) -> bool {
        self.error_class == Some(ErrorClass::NoService)
    }

    /// Removes a path from the start of the issues' expressions.
    pub fn trim_path(&mut self, prefix: &str) {
        for i in &mut self.issues {
            i.expressions.retain(|e| e != prefix);
            for e in &mut i.expressions {
                if let Some(rest) = e.strip_prefix(prefix).and_then(|r| r.strip_prefix('.')) {
                    *e = rest.to_string();
                }
            }
        }
    }

    /// What Java's copy constructor keeps, which is how results come back from its cache.
    pub fn from_cache(&self) -> ValidationResult {
        ValidationResult { display_error_only: false, ..self.clone() }
    }

    /// Whether `from_cache` leaves nothing out.
    pub(super) fn is_kept_whole(&self) -> bool {
        !self.display_error_only
    }
}

fn join_sorted<'a>(messages: impl Iterator<Item = &'a String>) -> Option<String> {
    let set: JavaSet = messages.inspect(|_| crate::budget::look()).cloned().collect();
    (!set.is_empty()).then(|| set.sorted().join("; "))
}

/// What a value set contains, or why that is not known.
#[derive(Debug, Clone, Default)]
pub struct ExpansionOutcome {
    pub value_set: Option<std::sync::Arc<ValueSet>>,
    pub error: Option<String>,
    pub error_class: Option<ErrorClass>,
    pub all_errors: Vec<String>,
    pub from_server: bool,
    pub issues: Option<Vec<Issue>>,
    pub message_id: Option<&'static str>,
    pub code: Option<&'static str>,
    /// `internal`, or the hosts of the servers that were asked.
    pub source: Option<String>,
}

impl ExpansionOutcome {
    /// Whether both say the same, whoever read the value sets.
    pub(super) fn is_same(&self, other: &ExpansionOutcome) -> bool {
        let rest = |e: &ExpansionOutcome| ExpansionOutcome { value_set: None, ..e.clone() };
        let sets = [self, other].map(|e| e.value_set.as_ref());
        let same_set = match sets {
            [Some(a), Some(b)] => std::sync::Arc::ptr_eq(a, b) || a.is_same(b),
            [None, None] => true,
            _ => false,
        };
        same_set && format!("{:?}", rest(self)) == format!("{:?}", rest(other))
    }

    pub fn failed(
        error: impl Into<String>,
        class: ErrorClass,
        mut all_errors: Vec<String>,
        from_server: bool,
    ) -> ExpansionOutcome {
        let error = error.into();
        if !all_errors.contains(&error) {
            all_errors.push(error.clone());
        }
        ExpansionOutcome {
            error: Some(error),
            error_class: Some(class),
            all_errors,
            from_server,
            ..Default::default()
        }
    }

    pub fn is_ok(&self) -> bool {
        self.all_errors.is_empty() && self.error.is_none()
    }
}

/// How a server answers, besides the content.
pub fn issues_of(outcome: &Node) -> Result<Vec<Issue>, String> {
    outcome.list("issue").iter().map(Issue::read).collect()
}

pub fn unknown_systems_node(systems: &JavaSet) -> Node {
    array(systems.iter().map(string).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn takes_messages_from_issues() {
        let warning = Issue::new(Severity::Warning, "invalid", "w");
        let error = Issue::new(Severity::Error, "invalid", "e");
        let r = ValidationResult::from_issues(None, None, vec![warning.clone(), warning.clone()]);
        assert_eq!(r.message().as_deref(), Some("w"));
        let r = ValidationResult::from_issues(None, Some("x".into()), vec![warning, error]);
        assert_eq!(r.message().as_deref(), Some("e; x"));
        assert_eq!(r.trimmed_message().as_deref(), Some("x"));
    }

    #[test]
    fn trims_the_path_of_a_plain_code() {
        let issue = Issue::new(Severity::Error, "invalid", "e");
        let issues = vec![issue.clone().at(Some("$".into())), issue.at(Some("$.system".into()))];
        let mut r = ValidationResult::from_issues(None, None, issues);
        r.trim_path("$");
        assert!(r.issues[0].expressions.is_empty());
        assert_eq!(r.issues[1].expressions, ["system"]);
    }
}
