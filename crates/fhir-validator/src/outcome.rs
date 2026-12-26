//! OperationOutcome issues, and the comparison used by the official test runner
//! (`ValidationTests.checkOutcomes`).
//!
//! Own texts: this program runs the test suite, for us.

use crate::json::Node;
use crate::message::ValidationMessage;

const EXT: &str = "http://hl7.org/fhir/StructureDefinition/operationoutcome-";

#[derive(Debug, Clone, PartialEq)]
pub struct Issue {
    pub severity: String,
    pub code: String,
    pub text: String,
    pub diagnostics: Option<String>,
    pub expression: Option<String>,
    pub server: Option<String>,
    pub context: Option<String>,
}

impl Issue {
    pub fn from_message(m: &ValidationMessage) -> Issue {
        Issue {
            severity: m.severity.code().into(),
            code: m.code.into(),
            text: m.text.clone(),
            diagnostics: (m.line >= 0 && m.col >= 0).then(|| format!("[{},{}]", m.line, m.col)),
            expression: m.location.clone(),
            server: m.server.clone(),
            context: m.context.clone(),
        }
    }

    pub fn from_json(n: &Node) -> Issue {
        let text = |v: Option<&Node>| v.and_then(Node::primitive_text).map(str::to_string);
        let ext = |name: &str| {
            let url = format!("{EXT}{name}");
            let found = n.list("extension").iter().find(|e| e.str_at("url") == Some(&url))?;
            let value = found.as_object()?.props.iter().find(|p| p.name.starts_with("value"))?;
            text(Some(&value.value))
        };
        Issue {
            severity: text(n.get("severity")).unwrap_or_default(),
            code: text(n.get("code")).unwrap_or_default(),
            text: text(n.get("details").and_then(|d| d.get("text"))).unwrap_or_default(),
            diagnostics: text(n.get("diagnostics")),
            expression: text(n.list("expression").first()),
            server: ext("issue-server"),
            context: ext("issue-context"),
        }
    }

    /// The runner's `findMatchingIssue` test, with `self` as the actual issue.
    fn matches(&self, expected: &Issue) -> bool {
        self.expression == expected.expression
            && self.code == expected.code
            && self.severity == expected.severity
            && self.diagnostics == expected.diagnostics
            && self.server == expected.server
            && text_matches(&self.text, &expected.text)
    }
}

impl std::fmt::Display for Issue {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        write!(
            f,
            "{}/{} {} @ {}: {}",
            self.severity,
            self.code,
            self.diagnostics.as_deref().unwrap_or("[-]"),
            self.expression.as_deref().unwrap_or("-"),
            self.text
        )?;
        match &self.server {
            Some(s) => write!(f, " (from {s})"),
            None => Ok(()),
        }
    }
}

/// Texts are equal once trimmed; a trailing "..." on either side matches any remainder.
fn text_matches(a: &str, b: &str) -> bool {
    match (a.strip_suffix("..."), b.strip_suffix("...")) {
        (Some(a), _) => b.starts_with(a),
        (_, Some(b)) => a.starts_with(b),
        _ => a.trim() == b.trim(),
    }
}

/// Differences between actual and expected issues, as the official runner reports them. Empty
/// means the test passes.
pub fn compare(actual: &[Issue], expected: &[Issue]) -> Vec<String> {
    let mut fails = Vec::new();
    let mut matched = vec![false; actual.len()];
    for goal in expected {
        match actual.iter().position(|a| a.matches(goal)) {
            Some(i) => matched[i] = true,
            None => fails.push(format!("missing:    {goal}")),
        }
    }
    for (issue, matched) in actual.iter().zip(matched) {
        if !matched {
            fails.push(format!("unexpected: {issue}"));
        }
    }
    if fails.is_empty() && actual.len() != expected.len() {
        fails.push(format!("issue count {} should be {}", actual.len(), expected.len()));
    }
    fails
}

#[cfg(test)]
mod tests {
    use super::*;

    fn issue(text: &str) -> Issue {
        Issue {
            severity: "error".into(),
            code: "invalid".into(),
            text: text.into(),
            diagnostics: Some("[1,2]".into()),
            expression: Some("Patient".into()),
            server: None,
            context: None,
        }
    }

    #[test]
    fn compares_like_the_official_runner() {
        assert!(compare(&[issue("abc")], &[issue("abc ")]).is_empty());
        assert!(compare(&[issue("abcdef")], &[issue("abc...")]).is_empty());
        assert_eq!(compare(&[issue("x")], &[issue("y")]).len(), 2);
        assert_eq!(compare(&[issue("x")], &[issue("x"), issue("x")]).len(), 1);
        let moved = Issue { diagnostics: Some("[1,3]".into()), ..issue("x") };
        assert_eq!(compare(&[moved], &[issue("x")]).len(), 2);
    }
}
