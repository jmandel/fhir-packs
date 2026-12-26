//! Checks for particular resource types that definitions cannot express.
//!
//! [`Validator::check_specials`] decides which apply. Each type has a module with a function on
//! [`Validator`], called from [`Validator::check_type`]; one that is not written is recorded with
//! [`Validator::missing`], so that the outcome does not count.

mod bundle;
mod capability;
mod code_system;
mod code_system_properties;
mod code_system_supplement;
mod concept_map;
mod concept_map_quality;
mod contained;
pub(super) mod definition;
mod dstu2;
mod guide;
pub(crate) use guide::civil;
mod loinc_rules;
mod measure;
mod negation;
mod observation;
mod operation;
mod own_types;
mod parameters;
mod publisher;
mod questionnaire;
mod search_parameter;
mod shareable;
mod snomed;
mod snomed_rules;
mod structure_map;
pub use structure_map::MapMemory;
mod system_checkers;
mod value_set;
pub mod typed;
mod typed_json;
mod typed_xml;
mod value_set_expansion;
mod value_set_filter;
mod view;
mod vital_signs;
pub mod xhtml;

pub(super) use value_set::resolution_rule;

use super::node::El;
use super::path::Path;
use super::report::Messages;
use super::scope::Scope;
use super::{Result, Validator};
use crate::parse_json::VIEW_DEFINITION;
use crate::{hint, rule, warning};
use std::rc::Rc;

const STANDARDS_STATUS: &str = "http://hl7.org/fhir/StructureDefinition/structuredefinition-standards-status";
const SNOMED: &str = "http://snomed.info/sct";

impl Validator {
    /// Everything about a resource that depends on what it is rather than on a profile.
    pub(super) fn check_specials(
        &self,
        scope: &Scope,
        m: &mut Messages,
        el: &El,
        path: &Rc<Path>,
        is_contained: bool,
        _is_ok: bool,
    ) -> Result<bool> {
        let mut ok = true;
        if let Some(profile) = self.implied_profile(m, el, path) {
            let check = |m: &mut Messages| self.start_inner(scope, m, el, &profile, path, false, false);
            ok &= self.go_on_after(m, path, || profile.versioned_url(), check)?;
        }
        let name = el.fhir_type(&self.context);
        let rules = || format!("the rules for {name}");
        if self.is_canonical_type(&name) {
            ok &= self.check_canonical_resource(scope, m, el, path, is_contained);
        }
        // These look at everything at once, and could only guess.
        if el.tree.has_unread_part(el.id) {
            return Ok(ok);
        }
        // Own text: names the checks that Java does not finish.
        let snomed = || "what SNOMED CT says about its codes".into();
        // These are separate checks, but that one of them broke off is said by the validator itself.
        ok &= self.go_on_after(m, path, snomed, |m| {
            let _apart = m.apart(true);
            self.check_snomed(m, el, &name, path)
        })?;
        self.go_on_after(m, path, snomed, |m| {
            let _apart = m.apart(true);
            // Java does not ask whether this went well.
            self.check_negation(m, el, &name, path).map(|_| true)
        })?;
        ok &= self.go_on_after(m, path, rules, |m| {
            let _apart = m.apart(true);
            self.check_type(scope, m, el, &name, path)
        })?;
        Ok(ok)
    }

    /// Calls the validator for the type of the resource, if there is one.
    fn check_type(
        &self,
        scope: &Scope,
        m: &mut Messages,
        el: &El,
        name: &str,
        path: &Rc<Path>,
    ) -> Result<bool> {
        match name {
            "SearchParameter" => self.check_search_parameter(m, el, path),
            "OperationDefinition" => self.check_operation_definition(m, el, path),
            "ImplementationGuide" => self.check_implementation_guide(m, el, path),
            "ViewDefinition" => self.check_view_definition(m, el, path),
            "StructureMap" => self.check_structure_map(m, el, path),
            "StructureDefinition" => self.check_structure_definition(m, el, path),
            "CapabilityStatement" => {
                let _here = m.apart(false);
                self.check_capability_statement(m, el, path)
            }
            "ValueSet" => self.check_value_set(m, el, path),
            "ConceptMap" => self.check_concept_map(m, el, path),
            "CodeSystem" => self.check_code_system(scope, m, el, path),
            "Bundle" => self.check_bundle(scope, m, el, path),
            "Observation" => self.check_observation(m, el, path),
            "Parameters" => {
                self.check_parameters(m, el, path);
                Ok(true)
            }
            "Questionnaire" => self.check_questionnaire(m, el, path),
            "QuestionnaireResponse" => self.check_questionnaire_response(scope, m, el, path),
            "Measure" => self.check_measure(m, el, path),
            "MeasureReport" => self.check_measure_report(scope, m, el, path),
            _ => {
                let url = &el.property.structure.url;
                if url == VIEW_DEFINITION {
                    return Ok(self.check_view_source(m, el, &path.literal()));
                }
                Ok(true)
            }
        }
    }

    /// Checks of definitions in general: status, publisher and version.
    fn check_canonical_resource(
        &self,
        scope: &Scope,
        m: &mut Messages,
        el: &El,
        path: &Path,
        is_contained: bool,
    ) -> bool {
        let at = || (el, path.literal());
        let mut ok = true;
        let standard = el.extension_text(STANDARDS_STATUS).filter(|s| !s.is_empty());
        let status = el.text("status").filter(|s| !s.is_empty());
        if let (Some(standard), Some(status)) = (&standard, &status) {
            let (allowed, expected) = statuses(standard);
            let fits = |list: Option<&[&str]>| list.is_none_or(|l| l.contains(&status.as_str()));
            let id = "VALIDATION_VAL_STATUS_INCONSISTENT";
            if warning!(m, "business-rule", at(), fits(allowed), id, status, standard) {
                let id = "VALIDATION_VAL_STATUS_INCONSISTENT_HINT";
                hint!(m, "business-rule", at(), fits(expected), id, status, standard);
            }
        }
        if let (Some(text), true) = (el.text("description"), standard.as_deref() != Some("deprecated")) {
            let says_so = text.to_lowercase().contains("deprecated");
            let text = "Resource is not deprecated, but the description mentions deprecated - check whether it should be deprecated";
            hint!(m, "business-rule", at(), !says_so, text);
        }
        if self.settings.no_experimental_content {
            let experimental = el.text("experimental").as_deref() == Some("true");
            ok &= rule!(m, "business-rule", at(), !experimental, "VALIDATION_NO_EXPERIMENTAL_CONTENT");
        }
        let is_hl7 = el.text("url").is_some_and(|u| u.starts_with("http://hl7.org/fhir/"));
        if is_hl7 && !self.settings.is_example {
            ok &= self.check_publisher(m, el, path, is_contained.then_some(&scope.root));
        }
        if let Some(version) = el.text("version").filter(|v| !v.is_empty()) {
            let id = "VALIDATION_VAL_VERSION_NOHASH";
            warning!(m, "business-rule", at(), !version.contains('#'), id, version);
        }
        ok
    }
}

/// Statuses that go with a standards status: those that are allowed, and those that are expected.
fn statuses(standard: &str) -> (Option<&'static [&'static str]>, Option<&'static [&'static str]>) {
    let (allowed, expected): (&[&str], &[&str]) = match standard {
        "draft" => (&["draft"], &["draft"]),
        "normative" => (&["active"], &["active"]),
        "trial-use" => (&["draft", "active"], &["active"]),
        "informative" | "external" => (&["draft", "active", "retired"], &["draft", "active"]),
        "deprecated" | "withdrawn" => (&["retired"], &["retired"]),
        _ => return (None, None),
    };
    (Some(allowed), Some(expected))
}
