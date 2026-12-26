//! SNOMED CT codes against what SNOMED CT says about them, as in Java's `SnomedResourceValidator`:
//! the kind of concept, procedures that are only planned, and which side of the body is meant.

use super::snomed_rules::{laterality_refinement, Concept, Side, Use, ValueKind};
use super::SNOMED;
use crate::terminology::model::Coding;
use crate::validator::node::El;
use crate::validator::path::Path;
use crate::validator::report::Messages;
use crate::validator::{Result, Validator};
use crate::{hint, warning};
use std::rc::Rc;

const LATERALITY: &str = "http://hl7.org/fhir/StructureDefinition/observation-structureLaterality";

/// A SNOMED CT coding, and the concept element that it is in.
struct Coded {
    el: El,
    path: Rc<str>,
    code: String,
    version: Option<String>,
    display: Option<String>,
}

/// Sides that were given, with where they come from, and a structure for which none was.
#[derive(Default)]
struct Sides {
    stated: Vec<(String, Side)>,
    unstated: Option<String>,
}

impl Sides {
    fn add(&mut self, structure: &Concept) {
        match structure.side() {
            Side::None => {}
            Side::Unstated => {
                self.unstated.get_or_insert_with(|| structure.label.clone());
            }
            side => self.stated.push((structure.label.clone(), side)),
        }
    }
}

impl Validator {
    pub(super) fn check_snomed(&self, m: &mut Messages, el: &El, name: &str, path: &Rc<Path>) -> Result<bool> {
        match name {
            "Condition" | "Procedure" => {
                let is_procedure = name == "Procedure";
                let place = if is_procedure { Use::Procedure } else { Use::Condition };
                self.check_concept_use(m, el, "code", path, place)?;
                for (i, site) in el.children_named("bodySite").iter().enumerate() {
                    let path = path.push(&self.context, site.clone(), Some(i), None, None);
                    self.check_snomed_codings(m, &self.snomed_codings(site, &path), Use::BodySite, el)?;
                }
                if is_procedure {
                    self.check_planned(m, el, path)?;
                }
                self.check_laterality(m, el, path, true)?;
            }
            "Observation" => {
                self.check_concept_use(m, el, "code", path, Use::Observation)?;
                for (i, component) in el.children_named("component").iter().enumerate() {
                    let path = path.push(&self.context, component.clone(), Some(i), None, None);
                    self.check_concept_use(m, component, "code", &path, Use::Observation)?;
                }
                self.check_concept_use(m, el, "bodySite", path, Use::BodySite)?;
                self.check_laterality(m, el, path, false)?;
            }
            "Specimen" => {
                self.check_concept_use(m, el, "type", path, Use::Specimen)?;
                if let Some(collection) = el.child("collection") {
                    let path = path.push(&self.context, collection.clone(), None, None, None);
                    self.check_concept_use(m, &collection, "bodySite", &path, Use::BodySite)?;
                }
            }
            "AllergyIntolerance" => self.check_concept_use(m, el, "code", path, Use::Allergy)?,
            "Medication" | "MedicationKnowledge" => self.check_concept_use(m, el, "code", path, Use::Medication)?,
            "MedicationStatement" => self.check_concept_use(m, el, "medication", path, Use::MedicationStatement)?,
            "MedicationRequest" | "MedicationAdministration" | "MedicationDispense" => {
                self.check_concept_use(m, el, "medication", path, Use::Medication)?
            }
            _ => {}
        }
        // None of these rules reports an error, which is all that would make the content invalid.
        Ok(true)
    }

    /// Checks the codes in a child with this name.
    fn check_concept_use(&self, m: &mut Messages, owner: &El, name: &str, path: &Rc<Path>, place: Use) -> Result<()> {
        self.check_snomed_codings(m, &self.codings_of(owner, name, path), place, owner)
    }

    fn check_snomed_codings(&self, m: &mut Messages, codings: &[Coded], place: Use, owner: &El) -> Result<()> {
        for c in codings {
            let Some(concept) = self.concept_of(c)? else { continue };
            if let Some(j) = self.judge_concept(place, &concept, || self.observed_kind(owner))? {
                m.report(j.severity, "business-rule", (&c.el, &c.path).into(), j.id, &j.args);
            }
        }
        Ok(())
    }

    fn codings_of(&self, owner: &El, name: &str, path: &Rc<Path>) -> Vec<Coded> {
        let Some(el) = owner.child(name) else { return Vec::new() };
        let path = path.push(&self.context, el.clone(), None, None, None);
        self.snomed_codings(&el, &path)
    }

    /// The SNOMED CT codings of a CodeableConcept, or of the concept in a CodeableReference.
    fn snomed_codings(&self, el: &El, path: &Rc<Path>) -> Vec<Coded> {
        let (el, path) = match el.fhir_type(&self.context).as_str() {
            "CodeableConcept" => (el.clone(), path.clone()),
            "CodeableReference" => {
                let Some(concept) = el.child("concept") else { return Vec::new() };
                let path = path.push(&self.context, concept.clone(), None, None, None);
                (concept, path)
            }
            _ => return Vec::new(),
        };
        let codings = el.children_named("coding").into_iter();
        let snomed = codings.filter(|c| c.text("system").as_deref() == Some(SNOMED));
        let read = |c: El| {
            Some(Coded {
                code: c.text("code")?.trim_matches(|c| c <= ' ').to_string(),
                version: c.text("version"),
                display: c.text("display"),
                el: el.clone(),
                path: path.literal(),
            })
        };
        snomed.filter_map(read).collect()
    }

    /// The concept that a code is for. If the code refines a concept's laterality, that is the concept.
    fn concept_of(&self, c: &Coded) -> Result<Option<Concept>> {
        let version = c.version.as_deref();
        match laterality_refinement(&c.code) {
            Some((focus, _)) => self.active_concept(focus, version, None),
            None if c.code.contains([':', '|']) => Ok(None),
            None => self.active_concept(&c.code, version, c.display.as_deref()),
        }
    }

    fn observed_kind(&self, owner: &El) -> Result<ValueKind> {
        let Some(value) = owner.child("value") else { return Ok(ValueKind::None) };
        match value.fhir_type(&self.context).as_str() {
            "boolean" => Ok(ValueKind::YesNo),
            "CodeableConcept" => {
                let read = |c: &El| {
                    let part = |name: &str| c.text(name);
                    Coding::new(part("system").as_deref(), part("version").as_deref(), part("code").as_deref())
                };
                let codings: Vec<Coding> = value.children_named("coding").iter().map(read).collect();
                self.classify_value(&codings)
            }
            _ => Ok(ValueKind::Result),
        }
    }

    /// A planned procedure cannot be completed.
    fn check_planned(&self, m: &mut Messages, el: &El, path: &Rc<Path>) -> Result<()> {
        if el.text("status").as_deref() != Some("completed") {
            return Ok(());
        }
        for c in self.codings_of(el, "code", path) {
            if let Some(concept) = self.concept_of(&c)? {
                let id = "SCT_PROCEDURE_PLANNED_DONE";
                warning!(m, "business-rule", (&c.el, &c.path), !concept.is_planned(), id, &concept.label);
            }
        }
        Ok(())
    }

    /// Checks that the sides given by the code, the body sites and the extension for laterality agree,
    /// and are for structures that have a side.
    // JAVA-BUG(both-knees): right would be to allow two sites on two sides.
    fn check_laterality(&self, m: &mut Messages, el: &El, path: &Rc<Path>, by_code: bool) -> Result<()> {
        let mut sides = Sides::default();
        if by_code {
            for c in self.codings_of(el, "code", path) {
                let Some(concept) = self.concept_of(&c)? else { continue };
                if let Some(site) = self.concept_site(&concept)? {
                    sides.add(&site);
                }
            }
        }
        let mut structure = None;
        for (i, site) in el.children_named("bodySite").iter().enumerate() {
            let path = path.push(&self.context, site.clone(), Some(i), None, None);
            for c in self.snomed_codings(site, &path) {
                let Some(concept) = self.concept_of(&c)? else { continue };
                let given = laterality_refinement(&c.code).and_then(|(_, side)| Side::of_qualifier(side));
                match given.filter(|s| s.is_stated()) {
                    Some(side) => {
                        if check_has_side(m, site, &c.path, side, Some(&concept)) {
                            sides.stated.push((c.code, side));
                        }
                    }
                    None => sides.add(&concept),
                }
                structure = Some(concept);
            }
            for extension in site.plain_extensions(LATERALITY) {
                let Some(value) = extension.child("value") else { continue };
                let path = path.push(&self.context, extension.clone(), None, None, None);
                for c in self.snomed_codings(&value, &path) {
                    let Some(side) = Side::of_qualifier(&c.code).filter(|s| s.is_stated()) else { continue };
                    if check_has_side(m, &extension, &c.path, side, structure.as_ref()) {
                        sides.stated.push((format!("{} ({LATERALITY})", c.code), side));
                    }
                }
            }
        }
        let at = (el, path.literal());
        let first = sides.stated.first();
        if let Some(((a, side), (b, other))) = first.and_then(|f| Some((f, sides.stated.iter().find(|s| s.1 != f.1)?))) {
            let id = "SCT_LATERALITY_CONFLICT";
            warning!(m, "business-rule", at, false, id, a, side.name(), b, other.name());
        } else if let (None, Some(label)) = (first, &sides.unstated) {
            hint!(m, "business-rule", at, false, "SCT_LATERALITY_MISSING", label);
        }
        Ok(())
    }
}

/// Reports a side that is given for a structure that has none, such as the stomach.
fn check_has_side(m: &mut Messages, el: &El, path: &str, side: Side, structure: Option<&Concept>) -> bool {
    let has_side = structure.is_none_or(|s| s.side() != Side::None);
    let label = structure.map_or("", |s| &s.label);
    warning!(m, "business-rule", (el, path), has_side, "SCT_LATERALITY_NOT_LATERALIZABLE", side.name(), label)
}
