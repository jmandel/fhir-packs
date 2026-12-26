//! What cannot be checked to the end ends nothing else: one element, one slice, one definition or the rules for one kind of
//! resource. A message at its place says why, and the rest is checked.
//!
//! In Java an exception ends the validation of the whole file (`one-fault-ends-the-file` in docs/adjudications.json).

use super::report::{Messages, Place};
use super::element::Level;
use super::{Failure, Result, State, Validator};
use crate::{context, rule};

impl Failure {
    /// What to tell the user. The words of the Java machine are about its own code.
    pub(super) fn reason(&self) -> &str {
        crate::message::reason(self.text())
    }
}

impl Validator {
    /// Makes a check, and goes on after a failure, with a message at the place where it was. `against` is what the content is checked
    /// against.
    #[track_caller]
    pub(super) fn go_on_after(
        &self,
        m: &mut Messages,
        at: impl Into<Place>,
        against: impl FnOnce() -> String,
        check: impl FnOnce(&mut Messages) -> Result<bool>,
    ) -> Result<bool> {
        if self.checks.get() > 0 && context::is_refused() {
            // Own text: never shown, since the check around this one has needed the definition, and says so.
            return Err(Failure::Stop("a definition is refused".into()));
        }
        let result = {
            let _inside = Level::one_more(&self.checks);
            crate::faults::around(|| check(m))
        };
        let failure = match (context::take_refusal(), result) {
            (_, Err(missing @ Failure::Missing(_))) => return Err(missing),
            (Some(refusal), _) => Failure::Exception(self.reason_of(&refusal)),
            (None, Err(Failure::Exception(s) | Failure::Thrown(_, s) | Failure::Fatal(s))) => Failure::Exception(s),
            (None, result) => return result,
        };
        // Own text: Java ends here, and says only what the exception does.
        let text = format!("This could not be checked against {} to the end: {}", against(), failure.reason());
        let at = at.into();
        self.state.borrow_mut().caught.push((at.clone(), text.clone()));
        Ok(rule!(m, "exception", at, false, &*text))
    }

    /// Some messages are only looked at and then left out, such as those about slices that do not match, and about the target of a
    /// reference. But nothing passes because a check broke off, so what is lost of these is said at the end.
    pub(super) fn tell_of_faults(&self, m: &mut Messages) {
        let caught = std::mem::take(&mut self.state.borrow_mut().caught);
        for (at, text) in caught {
            if !m.list.iter().any(|m| m.severity.is_error() && m.text == text) {
                rule!(m, "exception", at, false, &*text);
            }
        }
    }

    /// Keeps something for later, unless a definition that it was made with is refused. Others would not learn of that.
    pub(super) fn keep(&self, change: impl FnOnce(&mut State)) {
        if !context::is_refused() {
            change(&mut self.state.borrow_mut());
        }
    }
}
