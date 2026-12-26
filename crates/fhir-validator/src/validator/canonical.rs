//! Which resource types are canonical resources, by version.

use super::{Structure, Validator};
use crate::convert::Release;
use crate::version;

/// Interfaces that a resource type implements.
const IMPLEMENTS: &str = "http://hl7.org/fhir/StructureDefinition/structuredefinition-implements";

const R2: &[&str] = &[
    "ConceptMap", "Conformance", "DataElement", "ImplementationGuide", "NamingSystem",
    "OperationDefinition", "SearchParameter", "StructureDefinition", "TestScript", "ValueSet",
];
// JAVA-BUG(library-of-stu3): `Library` is missing here.
const R3: &[&str] = &[
    "ActivityDefinition", "CapabilityStatement", "CodeSystem", "CompartmentDefinition",
    "ConceptMap", "DataElement", "ExpansionProfile", "GraphDefinition", "ImplementationGuide",
    "Measure", "MessageDefinition", "OperationDefinition", "PlanDefinition", "Questionnaire",
    "SearchParameter", "ServiceDefinition", "StructureDefinition", "StructureMap", "TestScript",
    "ValueSet",
];
const R4: &[&str] = &[
    "ActivityDefinition", "CapabilityStatement", "ChargeItemDefinition", "CodeSystem",
    "CompartmentDefinition", "ConceptMap", "EffectEvidenceSynthesis", "EventDefinition",
    "Evidence", "EvidenceVariable", "ExampleScenario", "GraphDefinition", "ImplementationGuide",
    "Library", "Measure", "MessageDefinition", "NamingSystem", "OperationDefinition",
    "PlanDefinition", "Questionnaire", "ResearchDefinition", "ResearchElementDefinition",
    "RiskEvidenceSynthesis", "SearchParameter", "StructureDefinition", "StructureMap",
    "TerminologyCapabilities", "TestScript", "ValueSet",
];
const R4B: &[&str] = &[
    "ActivityDefinition", "CapabilityStatement", "ChargeItemDefinition", "Citation", "CodeSystem",
    "CompartmentDefinition", "ConceptMap", "EventDefinition", "Evidence", "EvidenceReport",
    "EvidenceVariable", "ExampleScenario", "GraphDefinition", "ImplementationGuide", "Library",
    "Measure", "MessageDefinition", "NamingSystem", "OperationDefinition", "PlanDefinition",
    "Questionnaire", "ResearchDefinition", "ResearchElementDefinition", "SearchParameter",
    "SpecimenDefinition", "StructureDefinition", "StructureMap", "SubscriptionTopic",
    "TerminologyCapabilities", "TestScript", "ValueSet",
];
const R5: &[&str] = &[
    "ActivityDefinition", "ActorDefinition", "CapabilityStatement", "ChargeItemDefinition",
    "Citation", "CodeSystem", "CompartmentDefinition", "ConceptMap", "ConditionDefinition",
    "EventDefinition", "Evidence", "EvidenceReport", "EvidenceVariable", "ExampleScenario",
    "GraphDefinition", "ImplementationGuide", "Library", "Measure", "MessageDefinition",
    "NamingSystem", "ObservationDefinition", "OperationDefinition", "PlanDefinition",
    "Questionnaire", "Requirements", "SearchParameter", "SpecimenDefinition",
    "StructureDefinition", "StructureMap", "SubscriptionTopic", "TerminologyCapabilities",
    "TestPlan", "TestScript", "ValueSet",
];
const R6: &[&str] = &[
    "ActivityDefinition", "ActorDefinition", "CapabilityStatement", "ChargeItemDefinition",
    "Citation", "CodeSystem", "CompartmentDefinition", "ConceptMap", "ConditionDefinition",
    "DeviceDefinition", "EventDefinition", "Evidence", "EvidenceVariable", "ExampleScenario",
    "Group", "ImplementationGuide", "Library", "Measure", "MessageDefinition", "NamingSystem",
    "ObservationDefinition", "OperationDefinition", "PlanDefinition", "Questionnaire",
    "Requirements", "SearchParameter", "SpecimenDefinition", "StructureDefinition", "StructureMap",
    "SubscriptionTopic", "TerminologyCapabilities", "ValueSet",
];

/// Java's list of canonical resource types for a version of FHIR.
pub(crate) fn listed(version: &str) -> &'static [&'static str] {
    match Release::of(version) {
        Some(Release::R2 | Release::R2B) => R2,
        Some(Release::R3) => R3,
        Some(Release::R4) => R4,
        Some(Release::R4B) => R4B,
        Some(Release::R5) => R5,
        Some(Release::R6) => R6,
        None => &[],
    }
}

/// The types that an extension for canonical resources can be used on, which for R4 includes some
/// that R5 introduced.
pub fn extended_names(version: &str) -> Vec<&'static str> {
    let mut names = listed(version).to_vec();
    if version::maj_min(version).as_deref() == Some("4.0") {
        names.extend(["ActorDefinition", "Requirements", "SubscriptionTopic", "TestPlan"]);
    }
    names
}

impl Validator {
    /// Whether resources of a type have a canonical URL.
    pub fn is_canonical_type(&self, name: &str) -> bool {
        let sd = self.fetch_type(name);
        let by_list = sd.is_none() || !self.is_r5_plus();
        (by_list && listed(&self.context.version).contains(&name))
            || sd.is_some_and(|sd| self.implements_canonical(sd, 0))
    }

    fn implements_canonical(&self, sd: Structure, depth: usize) -> bool {
        // These are definitions of types, which say nothing about the version of their base.
        self.lineage(sd).map_while(Result::ok).any(|sd| {
            let extensions = sd.source.list("extension").iter();
            let implemented = extensions
                .filter(|e| e.str_at("url") == Some(IMPLEMENTS))
                .filter_map(|e| crate::tree::choice(e, "value")?.text());
            let is_canonical = |url: &str| {
                url == "http://hl7.org/fhir/StructureDefinition/CanonicalResource"
                    || (depth < 10
                        && self.find_profile(url, None).is_some_and(|i| self.implements_canonical(i, depth + 1)))
            };
            sd.type_name == "CanonicalResource" || implemented.into_iter().any(is_canonical)
        })
    }
}
