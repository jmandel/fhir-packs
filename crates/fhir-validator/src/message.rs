//! Validation messages, the unit of validator output.

use std::sync::Arc;

/// The text of Java's `ClassCastException` for classes of the validator and its libraries.
pub(crate) fn cast_error(this: &str, wanted: &str) -> String {
    format!("class {this} cannot be cast to class {wanted} ({this} and {wanted} are in unnamed module of loader 'app')")
}

/// Whether an exception with this text is one of the Java machine, such as `NullPointerException`, and none of the validator's own.
pub(crate) fn is_of_the_machine(text: &str) -> bool {
    // Own text: the text about casts is in no class, but in the machine itself.
    text.starts_with("Cannot ") && text.contains(" because ") && text.ends_with(" is null")
        || text == "null" || text.contains(" out of bounds for length ") || text.starts_with("begin ") && text.contains(", end ")
        || text.starts_with("class ") && text.contains(" cannot be cast to class ")
}

/// What to tell the user about an exception. The words of the Java machine are about its own code.
pub(crate) fn reason(text: &str) -> &str {
    // Own text: only so much is known there.
    if is_of_the_machine(text) { "something is missing that is needed for it" } else { text }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Severity {
    Fatal,
    Error,
    Warning,
    Information,
}

impl Severity {
    pub fn code(self) -> &'static str {
        match self {
            Severity::Fatal => "fatal",
            Severity::Error => "error",
            Severity::Warning => "warning",
            Severity::Information => "information",
        }
    }

    pub fn is_error(self) -> bool {
        matches!(self, Severity::Fatal | Severity::Error)
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct ValidationMessage {
    pub severity: Severity,
    /// FHIR `issue-type` code, such as `structure` or `code-invalid`.
    pub code: &'static str,
    /// Negative when the message has no position.
    pub line: i32,
    pub col: i32,
    /// FHIRPath of the element the message is about.
    pub location: Option<String>,
    pub text: String,
    pub message_id: Option<String>,
    /// Terminology server the message came from.
    pub server: Option<String>,
    /// Profile being validated against, as `url|version`.
    pub context: Option<String>,
    /// Messages explaining why candidate slices did not match.
    pub slice_info: Explanations,
    /// Marks an explanation of why slices did not match, which may later be dropped.
    pub slicing_hint: bool,
    /// What a slicing hint says in HTML, beside the messages behind it.
    pub reason: Reason,
    /// For a slicing hint: whether it matters to the user even if other slices matched.
    pub critical: bool,
    pub signpost: bool,
    /// Comes from the terminology engine rather than from the validator itself.
    pub terminology: bool,
    /// Comes from the generation of a snapshot.
    pub snapshot: bool,
    /// Comes from a comparison with a matchetype.
    pub matchetype: bool,
    /// For such a message: whether the snapshot can be used nevertheless.
    pub ignorable: bool,
    /// Identifies messages that are one object in Java: what is then added to one is added to all.
    pub shared: Option<usize>,
    /// How much of what was added to it is in the text already.
    pub noted: usize,
    /// Constraint that failed, as `url#key`.
    pub invariant: Option<String>,
    /// Copies can be many and large.
    pub copied: crate::budget::Copied,
}

/// Messages that explain another one. These have explanations of their own, level under level, and a resource that
/// many slices refer to is explained in many places: so copies share them, and nothing changes them any more.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Explanations(Option<Arc<[ValidationMessage]>>);

impl From<Vec<ValidationMessage>> for Explanations {
    fn from(list: Vec<ValidationMessage>) -> Explanations {
        // It is copied into one piece.
        crate::budget::look_for_room::<ValidationMessage>(list.len());
        Explanations(if list.is_empty() { None } else { Some(list.into()) })
    }
}

impl std::ops::Deref for Explanations {
    type Target = [ValidationMessage];

    fn deref(&self) -> &[ValidationMessage] {
        self.0.as_deref().unwrap_or_default()
    }
}

/// Why an element did not match.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum Reason {
    /// The messages behind it say so.
    #[default]
    Messages,
    /// This text, as HTML, and the messages.
    Introduced(String),
    /// This expression of the slicing is false.
    Expression(String),
}

impl ValidationMessage {
    /// Which of Java's validators says this.
    pub fn source(&self) -> &'static str {
        match self {
            m if m.terminology => "TerminologyEngine",
            m if m.snapshot => "ProfileValidator",
            m if m.matchetype => "MatchetypeValidator",
            _ => "InstanceValidator",
        }
    }

    /// The message in one line, as in some of Java's exceptions.
    pub fn summary(&self) -> String {
        let level = self.severity.code().to_uppercase();
        let location = self.location.as_deref().unwrap_or("null");
        let at = match (self.line, self.col) {
            (line, col) if line >= 0 && col >= 0 => format!(" (line {line}, col{col})"),
            _ => String::new(),
        };
        let server = self.server.as_ref().map(|s| format!(" (src = {s})")).unwrap_or_default();
        format!("{level} @ {location}{at}: {}{server}", self.text)
    }

    /// A message at a position; optional details are absent.
    pub fn new(
        severity: Severity,
        code: &'static str,
        (line, col): (i32, i32),
        location: Option<String>,
        text: String,
    ) -> ValidationMessage {
        crate::budget::look_for(text.len());
        ValidationMessage {
            severity,
            code,
            line,
            col,
            location,
            text,
            message_id: None,
            server: None,
            context: None,
            slice_info: Explanations::default(),
            shared: None,
            noted: 0,
            slicing_hint: false,
            reason: Reason::Messages,
            critical: false,
            copied: crate::budget::Copied,
            signpost: false,
            terminology: false,
            snapshot: false,
            matchetype: false,
            ignorable: false,
            invariant: None,
        }
    }

    /// The location without the `/*Type/id*/` comments that mark nested resources.
    pub fn stripped_location(&self) -> Option<String> {
        self.location.as_ref().map(|_| self.location_parts().collect())
    }

    /// The parts of [`Self::stripped_location`].
    pub fn location_parts(&self) -> impl Iterator<Item = &str> {
        let mut rest = self.location.as_deref();
        std::iter::from_fn(move || {
            let text = rest?;
            let comment = text.split_once("/*").and_then(|(before, after)| Some((before, after.split_once("*/")?.1)));
            let (part, tail) = comment.map_or((text, None), |(before, tail)| (before, Some(tail)));
            rest = tail;
            Some(part)
        })
    }

    /// Java's equality, which it uses to withdraw messages: the text and location agree.
    pub fn same_as(&self, other: &ValidationMessage) -> bool {
        self.location.is_some() && self.text == other.text && self.location == other.location
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_summary_is_that_of_java() {
        let message = |line, location: Option<&str>| {
            ValidationMessage::new(Severity::Error, "invalid", (line, 7), location.map(String::from), "Wrong".into())
        };
        assert_eq!(message(3, Some("Bundle.id")).summary(), "ERROR @ Bundle.id (line 3, col7): Wrong");
        let from_server = ValidationMessage { server: Some("http://tx/r4".into()), ..message(-1, None) };
        assert_eq!(from_server.summary(), "ERROR @ null: Wrong (src = http://tx/r4)");
    }
}
