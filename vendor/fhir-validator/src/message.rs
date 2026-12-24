//! Validation messages, the unit of validator output.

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
    pub slice_info: Vec<ValidationMessage>,
    /// Marks an explanation of why slices did not match, which may later be dropped.
    pub slicing_hint: bool,
    /// For a slicing hint: whether it matters to the user even if other slices matched.
    pub critical: bool,
    pub signpost: bool,
    /// Comes from the terminology engine rather than from the validator itself.
    pub terminology: bool,
    /// Comes from the generation of a snapshot.
    pub snapshot: bool,
    /// Identifies messages that are one object in Java: what is then added to one is added to all.
    pub shared: Option<usize>,
    /// How much of what was added to it is in the text already.
    pub noted: usize,
    /// Constraint that failed, as `url#key`.
    pub invariant: Option<String>,
}

impl ValidationMessage {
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
            slice_info: Vec::new(),
            shared: None,
            noted: 0,
            slicing_hint: false,
            critical: false,
            signpost: false,
            terminology: false,
            snapshot: false,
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
