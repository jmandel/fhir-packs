//! `SnomedProfileValidator`: the SNOMED CT codes that a profile fixes, against what SNOMED CT says about
//! them. The problems are those of instances, with the element that the profile fixes.

use super::super::super::report::Messages;
use super::super::super::{Result, Structure, Validator};
use super::super::snomed_rules::{laterality_refinement, Concept, Side, Use, ValueKind};
use super::super::SNOMED;
use super::fixed_codes::{codings, FixedCodes};
use crate::i18n::{self, Arg};
use crate::message::Severity;
use crate::terminology::model::Coding;
use crate::msg;

const LATERALITY: &str = "http://hl7.org/fhir/StructureDefinition/observation-structureLaterality";
const NOT_LATERAL: &str = "SCT_LATERALITY_NOT_LATERALIZABLE";

fn report(m: &mut Messages, at: &str, element: &str, severity: Severity, inner: String) -> bool {
    m.report(severity, "business-rule", at.into(), "SD_SCT_FIXED", &[element.into(), inner.into()]);
    !severity.is_error()
}

/// The element's id if it is in a slice, and its path otherwise.
fn name(fixed: &FixedCodes, id: &str) -> String {
    let path = fixed.get(id).map(|e| &e.path).filter(|p| !p.is_empty() && !id.contains(':'));
    path.map_or(id, |p| p).to_string()
}

impl Validator {
    pub(super) fn check_snomed_profile(&self, m: &mut Messages, sd: &Structure, at: &str) -> Result<bool> {
        let fixed = &FixedCodes::new(sd);
        let t = sd.type_name.as_str();
        let none = || Ok(ValueKind::Unknown);
        let mut ok = true;
        let kind = |m: &mut Messages, id: &str, place: Use| self.check_fixed_kind(m, fixed, at, id, place, &none);
        match t {
            "Condition" | "Procedure" => {
                let place = if t == "Condition" { Use::Condition } else { Use::Procedure };
                ok &= kind(m, &format!("{t}.code"), place)?;
                for id in with_slices(fixed, &format!("{t}.bodySite")) {
                    ok &= kind(m, &id, Use::BodySite)?;
                }
                if t == "Procedure" {
                    self.check_fixed_status(m, fixed, at)?;
                }
                self.check_fixed_sides(m, fixed, at, t, true)?;
            }
            "Observation" => {
                let mut owners = vec![t.to_string()];
                owners.extend(fixed.slices("Observation.component").map(|c| c.id.clone()));
                for owner in owners {
                    let value = || self.fixed_value_kind(fixed, &owner);
                    let id = format!("{owner}.code");
                    ok &= self.check_fixed_kind(m, fixed, at, &id, Use::Observation, &value)?;
                }
                ok &= kind(m, "Observation.bodySite", Use::BodySite)?;
                self.check_fixed_sides(m, fixed, at, t, false)?;
            }
            "Specimen" => {
                ok &= kind(m, "Specimen.type", Use::Specimen)?;
                ok &= kind(m, "Specimen.collection.bodySite", Use::BodySite)?;
            }
            "AllergyIntolerance" => ok &= kind(m, "AllergyIntolerance.code", Use::Allergy)?,
            "Medication" | "MedicationKnowledge" => ok &= kind(m, &format!("{t}.code"), Use::Medication)?,
            "MedicationRequest" | "MedicationStatement" | "MedicationAdministration" | "MedicationDispense" => {
                let place = if t == "MedicationStatement" { Use::MedicationStatement } else { Use::Medication };
                for end in ["medication[x]", "medication[x]:medicationCodeableConcept", "medication"] {
                    ok &= kind(m, &format!("{t}.{end}"), place)?;
                }
            }
            _ => {}
        }
        Ok(ok)
    }

    /// What the server says about a code, or about the concept that a laterality is added to.
    fn fixed_concept(&self, c: &Coding) -> Result<Option<Concept>> {
        let (code, version) = (c.code.as_deref().unwrap_or_default(), c.version.as_deref());
        match laterality_refinement(code) {
            Some((focus, _)) => self.active_concept(focus, version, None),
            None if code.contains([':', '|']) => Ok(None),
            None => self.active_concept(code, version, c.display.as_deref()),
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn check_fixed_kind(
        &self,
        m: &mut Messages,
        fixed: &FixedCodes,
        at: &str,
        id: &str,
        place: Use,
        value: &dyn Fn() -> Result<ValueKind>,
    ) -> Result<bool> {
        let mut ok = true;
        for c in fixed.codes(id, SNOMED, false) {
            let Some(concept) = self.fixed_concept(&c)? else { continue };
            if let Some(j) = self.judge_concept(place, &concept, value)? {
                ok &= report(m, at, &name(fixed, id), j.severity, i18n::format(j.id, &j.args));
            }
        }
        Ok(ok)
    }

    /// What the profile makes the value of an observation, or of a component.
    fn fixed_value_kind(&self, fixed: &FixedCodes, owner: &str) -> Result<ValueKind> {
        let id = format!("{owner}.value[x]");
        let Some(value) = fixed.get(&id) else { return Ok(ValueKind::Unknown) };
        if value.prohibited() {
            return Ok(ValueKind::None);
        }
        for id in [id.clone(), format!("{id}:valueCodeableConcept"), format!("{id}:valueBoolean")] {
            let Some(v) = fixed.value(&id) else { continue };
            match v.type_name {
                "boolean" => return Ok(ValueKind::YesNo),
                "CodeableConcept" => {
                    let codings = v.value.map(codings).unwrap_or_default();
                    match self.classify_value(&codings)? {
                        ValueKind::Unknown => {}
                        kind => return Ok(kind),
                    }
                }
                _ => {}
            }
        }
        let allows = |code: &str| value.types.iter().any(|t| t.code == code);
        Ok(match value.types.len() {
            0 => ValueKind::Unknown,
            _ if allows("CodeableConcept") => ValueKind::Unknown,
            1 if allows("boolean") => ValueKind::YesNo,
            _ if allows("boolean") => ValueKind::Unknown,
            _ => ValueKind::Result,
        })
    }

    /// A procedure that is only planned cannot be completed.
    fn check_fixed_status(&self, m: &mut Messages, fixed: &FixedCodes, at: &str) -> Result<()> {
        if fixed.text("Procedure.status") != Some("completed") {
            return Ok(());
        }
        for c in fixed.codes("Procedure.code", SNOMED, false) {
            if let Some(concept) = self.fixed_concept(&c)?.filter(Concept::is_planned) {
                let text = msg!("SCT_PROCEDURE_PLANNED_DONE", &concept.label);
                report(m, at, "Procedure.code", Severity::Warning, text);
            }
        }
        Ok(())
    }

    /// The sides given by the site of the code, the body site and the laterality extension have to be
    /// the same, and for structures that have a side.
    fn check_fixed_sides(&self, m: &mut Messages, fixed: &FixedCodes, at: &str, t: &str, uses_code: bool) -> Result<()> {
        let mut stated: Vec<(String, Side)> = Vec::new();
        if uses_code {
            for c in fixed.codes(&format!("{t}.code"), SNOMED, false) {
                let Some(concept) = self.fixed_concept(&c)? else { continue };
                let site = self.concept_site(&concept)?;
                stated.extend(site.filter(|s| s.side().is_stated()).map(|s| (s.label.clone(), s.side())));
            }
        }
        let no_side = |m: &mut Messages, id: &str, side: Side, of: &Concept| {
            let args: [Arg; 2] = [side.name().into(), (&of.label).into()];
            report(m, at, &name(fixed, id), Severity::Warning, i18n::format(NOT_LATERAL, &args));
        };
        let mut body_site: Option<Concept> = None;
        for id in with_slices(fixed, &format!("{t}.bodySite")) {
            for c in fixed.codes(&id, SNOMED, false) {
                let Some(concept) = self.fixed_concept(&c)? else { continue };
                let code = c.code.clone().unwrap_or_default();
                let given = laterality_refinement(&code).and_then(|(_, q)| Side::of_qualifier(q));
                match given.filter(|s| s.is_stated()) {
                    Some(side) if concept.side() == Side::None => no_side(m, &id, side, &concept),
                    Some(side) => stated.push((code, side)),
                    None if concept.side().is_stated() => stated.push((concept.label.clone(), concept.side())),
                    None => {}
                }
                body_site = Some(concept);
            }
        }
        let extension = format!("{t}.bodySite.extension");
        let says_side = |e: &crate::definitions::ElementDefinition| {
            e.types.iter().any(|t| t.profiles.iter().any(|p| p == LATERALITY))
        };
        for e in fixed.list.iter().filter(|e| !e.id.is_empty() && e.path == extension && says_side(e)) {
            let value = fixed.value(&format!("{}.value[x]", e.id)).filter(|v| v.type_name == "CodeableConcept");
            for c in value.and_then(|v| v.value).map(codings).unwrap_or_default() {
                let code = c.code.as_deref().filter(|_| c.system.as_deref() == Some(SNOMED)).unwrap_or_default();
                let Some(side) = Side::of_qualifier(code).filter(|s| s.is_stated()) else { continue };
                match body_site.as_ref().filter(|b| b.side() == Side::None) {
                    Some(b) => no_side(m, &e.id, side, b),
                    None => stated.push((format!("{code} ({LATERALITY})"), side)),
                }
            }
        }
        let Some((first, side)) = stated.first() else { return Ok(()) };
        if let Some((other, other_side)) = stated.iter().find(|(_, s)| s != side) {
            let text = msg!("SCT_LATERALITY_CONFLICT", first, side.name(), other, other_side.name());
            report(m, at, &format!("{t}.code, {t}.bodySite"), Severity::Warning, text);
        }
        Ok(())
    }
}

/// The ids of an element and its slices.
fn with_slices(fixed: &FixedCodes, id: &str) -> Vec<String> {
    std::iter::once(id.to_string()).chain(fixed.slices(id).map(|s| s.id.clone())).collect()
}
