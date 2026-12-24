//! Codes that say something is absent or not known, as in Java's `NegationValidator`. Such a code is
//! a statement in its own right, so refuting it, or giving a reaction with it, makes no sense.

use super::snomed_rules::Concept;
use super::SNOMED;
use crate::validator::node::El;
use crate::validator::path::Path;
use crate::validator::report::Messages;
use crate::validator::{Result, Validator};
use crate::warning;
use std::rc::Rc;

const ABSENT_UNKNOWN: &str = "http://hl7.org/fhir/uv/ips/CodeSystem/absent-unknown-uv-ips";
/// Patient not asked.
const NO_INFORMATION: &str = "1631000175102";
/// No known latex allergy. It is inactive, and so has lost the definition that says what it means.
const INACTIVE_NEGATION: &str = "716184000";

#[derive(Clone, Copy, PartialEq)]
enum Negation {
    KnownAbsent,
    NoInformation,
}

impl Validator {
    pub(super) fn check_negation(&self, m: &mut Messages, el: &El, name: &str, path: &Rc<Path>) -> Result<()> {
        if !matches!(name, "AllergyIntolerance" | "Condition") {
            return Ok(());
        }
        let Some(code) = el.child("code") else { return Ok(()) };
        for coding in code.children_named("coding") {
            let Some(c) = coding.text("code") else { continue };
            let Some(negation) = self.negation(&coding, &c)? else { continue };
            let label = coding.text("display").map_or_else(|| c.clone(), |d| format!("{c} ('{d}')"));
            let is_absent = negation == Negation::KnownAbsent;
            if is_refuted(el) {
                let at = path.push(&self.context, code.clone(), None, None, None);
                let id = if is_absent { "NEGATION_REFUTED" } else { "NEGATION_REFUTED_NO_INFO" };
                warning!(m, "business-rule", &at, false, id, &label);
            }
            let reaction = el.children_named("reaction").into_iter().next();
            if let Some(reaction) = reaction.filter(|_| name == "AllergyIntolerance") {
                let at = path.push(&self.context, reaction, Some(0), None, None);
                let id = if is_absent { "NEGATION_ALLERGY_REACTION" } else { "NEGATION_ALLERGY_REACTION_NO_INFO" };
                warning!(m, "business-rule", &at, false, id, &label);
            }
            break; // one statement about it is enough
        }
        Ok(())
    }

    fn negation(&self, coding: &El, code: &str) -> Result<Option<Negation>> {
        Ok(match coding.text("system").as_deref() {
            Some(ABSENT_UNKNOWN) if code.starts_with("no-known-") => Some(Negation::KnownAbsent),
            Some(ABSENT_UNKNOWN) if code.ends_with("-info") => Some(Negation::NoInformation),
            Some(SNOMED) if code == NO_INFORMATION => Some(Negation::NoInformation),
            Some(SNOMED) if code == INACTIVE_NEGATION => Some(Negation::KnownAbsent),
            Some(SNOMED) if !code.contains([':', '|']) => {
                let concept = self.snomed_concept(code, coding.text("version").as_deref(), None)?;
                concept.is_some_and(|c: Concept| c.is_known_absent()).then_some(Negation::KnownAbsent)
            }
            _ => None,
        })
    }
}

fn is_refuted(el: &El) -> bool {
    let Some(status) = el.child("verificationStatus") else { return false };
    // Up to R3 the status is a code.
    status.value.as_deref() == Some("refuted")
        || status.children_named("coding").iter().any(|c| c.text("code").as_deref() == Some("refuted"))
}
