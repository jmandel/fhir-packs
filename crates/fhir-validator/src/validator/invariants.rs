//! Evaluating the constraints of definitions.

use super::fixes;
use super::node::El;
use super::report::{Messages, Place};
use super::scope::Scope;
use super::settings::Advice;
use super::{Definition, Result, Structure, Validator};
use crate::definitions::Constraint;
use crate::fhirpath::Focus;
use crate::message::{Severity, ValidationMessage};
use crate::{i18n, msg, rule, tree};

pub use fixes::fix_expression;

const BEST_PRACTICE: &str = "http://hl7.org/fhir/StructureDefinition/elementdefinition-bestpractice";

impl Validator {
    /// Checks the invariants of a definition. Each is evaluated once for an element, however many
    /// definitions have it, but its message appears each time.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn check_invariants(
        &self,
        scope: &Scope,
        m: &mut Messages,
        path: &str,
        profile: &Structure,
        definition: &Definition,
        resource: &El,
        el: &El,
    ) -> Result<bool> {
        if self.settings.no_invariants {
            return Ok(true);
        }
        let mut ok = true;
        for (i, c) in definition.constraints.iter().enumerate() {
            let expression = match &c.expression {
                Some(e) => e.as_str(),
                None if c.has_no_expression => "",
                None => continue,
            };
            let fixed = fix_expression(expression, Some(&c.key), &self.context.version);
            // JAVA-BUG(two-constraints-with-one-expression): two constraints with the same expression share their
            // message. Right would be to share only whether it is true.
            let key = (el.key(), self.state.borrow_mut().number(&fixed, &c.severity));
            let known = {
                let state = self.state.borrow();
                if state.fulfilled.contains(&key) { Some(Vec::new()) } else { state.failed.get(&key).cloned() }
            };
            let messages = match known {
                Some(mut messages) => {
                    self.add_notes(&mut messages);
                    messages
                }
                None => {
                    let mut own = m.fork();
                    let is_advice = definition
                        .source
                        .list("constraint")
                        .get(i)
                        // Java fails if it is no flag, or one without a value (`best-practice-without-a-value`).
                        .is_some_and(|n| tree::is_flagged(n, &[BEST_PRACTICE]));
                    let at = Place::from((el, path));
                    ok &= self.check_invariant(scope, &mut own, at, profile, resource, el, c, &fixed, is_advice);
                    if crate::context::is_refused() {
                        return Ok(false);
                    }
                    self.share(&mut own.list);
                    let messages = own.list.into_vec();
                    let mut state = self.state.borrow_mut();
                    match messages.is_empty() {
                        true => drop(crate::budget::insert(&mut state.fulfilled, key)),
                        false => {
                            crate::budget::look_for_table::<(((usize, usize), u32), Vec<ValidationMessage>)>(state.failed.len(), state.failed.capacity());
                            state.failed.insert(key, crate::budget::copy(&messages));
                        }
                    }
                    messages
                }
            };
            m.list.extend(messages);
        }
        Ok(ok)
    }

    #[allow(clippy::too_many_arguments)]
    fn check_invariant(
        &self,
        scope: &Scope,
        m: &mut Messages,
        at: Place,
        profile: &Structure,
        resource: &El,
        el: &El,
        c: &Constraint,
        expression: &str,
        is_advice: bool,
    ) -> bool {
        if c.key == "dom-3" || (c.key == "eld-24" && is_exempt_path(el)) {
            return true;
        }
        let parsed = match self.caught(self.parse(expression)) {
            Ok(e) => e,
            Err(e) => {
                let id = "Problem_processing_expression__in_profile__path__";
                let (source, path) = (c.expression.as_deref(), at.path.clone());
                return rule!(m, "invariant", at, false, id, source, profile.versioned_url(), path, e);
            }
        };
        let scope = Scope { profile: Some(profile.clone()), ..scope.clone() };
        let host = super::host::ScopeHost { validator: self, scope: &scope };
        let focus = Focus::new(el.item(), resource.item(), scope.root.item());
        crate::fhirpath::item::has_met_unread();
        let note = match self.caught(self.engine.evaluate_to_bool(&parsed, &focus, &host)) {
            Ok((true, _)) => return true,
            Ok((false, log)) => log,
            Err(e) => e,
        };
        if crate::fhirpath::item::has_met_unread() {
            return true;
        }
        self.report_invariant(m, at, profile, el, c, note, &parsed.text(parsed.root), is_advice)
    }

    #[allow(clippy::too_many_arguments)]
    fn report_invariant(
        &self,
        m: &mut Messages,
        at: Place,
        profile: &Structure,
        el: &El,
        c: &Constraint,
        mut note: String,
        expression: &str,
        is_advice: bool,
    ) -> bool {
        if self.settings.want_invariant_in_message {
            note = format!("{note} (inv = {expression})");
        }
        // An exception without a message is no text in Java, and only becomes "null" when it is joined to one.
        if !note.is_empty() && note != "null" {
            note = format!("{note} (log: {note})");
        }
        let human = c.human.as_deref();
        let human = match self.settings.for_publication {
            true => format!("{} ({})", human.unwrap_or("null"), c.expression.as_deref().unwrap_or("null")),
            false => human.unwrap_or("null").to_string(),
        };
        let mut text = match (subject(&at.path, el), &c.source) {
            (Some(id), Some(source)) => msg!("INV_FAILED_ID_SOURCE", &c.key, human, id, source),
            (None, Some(source)) => msg!("INV_FAILED_SOURCE", &c.key, human, source),
            (Some(id), None) => msg!("INV_FAILED_ID", &c.key, human, id),
            (None, None) => msg!("INV_FAILED", &c.key, human),
        } + &note;
        let id = format!("{}#{}", c.source.as_ref().unwrap_or(&profile.url), c.key);
        let severity = if is_advice {
            text += " (Best Practice Recommendation)";
            match self.settings.best_practice {
                Advice::Ignore => return true,
                Advice::Hint => Severity::Information,
                Advice::Warning => Severity::Warning,
                Advice::Error => Severity::Error,
            }
        } else {
            match c.severity.as_deref() {
                Some("error") => Severity::Error,
                Some("warning") => Severity::Warning,
                _ => return true,
            }
        };
        // JAVA-BUG(invariant-that-cannot-be-suppressed): right would be the id for errors too, not the text.
        let name = if severity.is_error() { &text } else { &id };
        if !m.is_suppressed(&at.path, name, &[]) {
            // The text is treated as a pattern once more.
            m.record(severity, "invariant", at, Some(&id), i18n::format(&text, &[]));
            if !m.list.is_empty() {
                m.list.update(m.list.len() - 1, |last| last.invariant = Some(id));
            }
        }
        !severity.is_error()
    }
}

/// `eld-24` does not apply to the definitions of ids and extension URLs.
fn is_exempt_path(el: &El) -> bool {
    el.text("path").is_some_and(|p| p.ends_with("xtension.url") || p.ends_with(".id"))
}

/// What a message about a definition is about: the element or code it defines.
fn subject(path: &str, el: &El) -> Option<String> {
    let path = match path.strip_suffix(']') {
        Some(p) => p.rsplit_once('[').map_or(p, |(p, _)| p),
        None => path,
    };
    match path {
        "StructureDefinition.snapshot.element" | "StructureDefinition.differential.element" => {
            el.first_text(&["id", "path"])
        }
        "SearchParameter" => el.text("code"),
        _ => {
            let (parent, _) = path.rsplit_once('.')?;
            subject(parent, &el.parent()?)
        }
    }
}
