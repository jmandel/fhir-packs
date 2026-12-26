//! Why a local answer could not be given. The kinds mirror Java's exceptions, because what happens
//! next depends on them.

use crate::terminology::model::{Rule, Stated};
use crate::terminology::result::{ErrorClass, ExpansionOutcome, Issue};
use crate::terminology::service::TerminologyError;

#[derive(Debug)]
pub enum Failure {
    /// `VSCheckerException`
    Checker { message: String, issues: Vec<Issue>, class: Option<ErrorClass>, warning: bool },
    /// `TerminologyServiceProtectionException`: the request is refused.
    Refused {
        message: String,
        class: ErrorClass,
        issue_type: &'static str,
        message_id: Option<&'static str>,
        code: &'static str,
        diagnostics: Option<String>,
    },
    /// `NoTerminologyServiceException`
    NoService(Option<String>),
    /// `TerminologyServiceException`, with the outcome of a failed expansion if there is one.
    Service(String, Option<Box<ExpansionOutcome>>),
    /// `UnknownValueSetException`
    UnknownValueSet(String),
    /// `OperationIsTooCostly`
    TooCostly(String),
    /// `CodeSystemProviderExtension`
    Provider(String),
    /// Any other exception.
    Other(String),
    /// Not something Java catches.
    Abort(TerminologyError),
}

impl Failure {
    /// Java's `getMessage()`.
    pub fn message(&self) -> Option<&str> {
        match self {
            Failure::Checker { message, .. } | Failure::Refused { message, .. } => Some(message),
            Failure::NoService(m) => m.as_deref(),
            Failure::Service(m, _)
            | Failure::UnknownValueSet(m)
            | Failure::TooCostly(m)
            | Failure::Provider(m)
            | Failure::Other(m) => Some(m),
            Failure::Abort(e) => Some(e.text()),
        }
    }
}

/// The rule that a reference states, when it is needed.
pub fn rule_of(rule: &Stated) -> Result<Rule, Failure> {
    rule.clone().map_err(Failure::Other)
}

impl From<TerminologyError> for Failure {
    fn from(e: TerminologyError) -> Failure {
        Failure::Abort(e)
    }
}
