//! Parameters, as in Java's `ParametersValidator`: parameters that have the name of one in the core
//! operations should have the same type.

use self::Kind::{Mixed, Resource, Value};
use crate::hint_plural;
use crate::hint;
use crate::validator::node::El;
use crate::validator::path::Path;
use crate::validator::report::Messages;
use crate::validator::text::join_with_last;
use crate::validator::Validator;
use std::rc::Rc;

#[derive(Clone, Copy)]
enum Kind {
    Value,
    Resource,
    Mixed,
}

/// Names of parameters, with what they are in the core operations. In order of name.
#[rustfmt::skip]
// JAVA-BUG(parameters-of-operations): The operations of the specification have other types for ten of these names.
const RULES: &[(&str, Kind, &[&str])] = &[
    ("_count", Value, &["integer"]),
    ("_since", Value, &["instant"]),
    ("_type", Value, &["code"]),
    ("abstract", Value, &["boolean"]),
    ("account", Resource, &["Reference"]),
    ("activeOnly", Value, &["boolean"]),
    ("activityDefinition", Resource, &["ActivityDefinition"]),
    ("additions", Resource, &["Resource"]),
    ("async", Value, &["boolean"]),
    ("chargeItem", Resource, &["Reference"]),
    ("check-system-version", Value, &["canonical"]),
    ("client", Value, &["canonical"]),
    ("code", Value, &["code", "string", "Coding"]),
    ("codeA", Value, &["code"]),
    ("codeB", Value, &["code"]),
    ("codeSystem", Resource, &["CodeSystem"]),
    ("codeableConcept", Value, &["CodeableConcept"]),
    ("coding", Value, &["Coding"]),
    ("codingA", Value, &["Coding"]),
    ("codingB", Value, &["Coding"]),
    ("collector", Value, &["string"]),
    ("compositional", Value, &["boolean"]),
    ("concept", Value, &["Coding"]),
    ("conceptMap", Resource, &["ConceptMap"]),
    ("conceptMapVersion", Value, &["string"]),
    ("content", Mixed, &["code", "Bundle", "Resource"]),
    ("context", Value, &["uri"]),
    ("contextDirection", Value, &["code"]),
    ("count", Value, &["integer"]),
    ("date", Value, &["dateTime"]),
    ("default", Value, &["code"]),
    ("definition", Mixed, &["string", "StructureDefinition"]),
    ("designation", Value, &["string"]),
    ("display", Value, &["string"]),
    ("displayLanguage", Value, &["code"]),
    ("duration", Value, &["decimal"]),
    ("encounter", Value, &["string"]),
    ("end", Value, &["date", "dateTime"]),
    ("eventsSinceNumber", Value, &["integer64"]),
    ("eventsUntilNumber", Value, &["integer64"]),
    ("exact", Value, &["boolean"]),
    ("exclude-system", Value, &["canonical"]),
    ("excludeNested", Value, &["boolean"]),
    ("excludeNotForUI", Value, &["boolean"]),
    ("excludePostCoordinated", Value, &["boolean"]),
    ("expiration", Value, &["dateTime"]),
    ("filter", Value, &["string"]),
    ("force-system-version", Value, &["canonical"]),
    ("graph", Value, &["uri"]),
    ("id", Value, &["id", "string"]),
    ("identifier", Value, &["Identifier"]),
    ("include", Value, &["boolean"]),
    ("includeDefinition", Value, &["boolean"]),
    ("includeDesignations", Value, &["boolean"]),
    ("intersection", Resource, &["CapabilityStatement"]),
    ("issues", Resource, &["OperationOutcome"]),
    ("lastReceivedOn", Value, &["dateTime"]),
    ("left", Value, &["canonical"]),
    ("limit", Value, &["positiveInt"]),
    ("local", Resource, &["Reference"]),
    ("location", Value, &["string"]),
    ("max", Value, &["positiveInt"]),
    ("measure", Mixed, &["string", "Measure"]),
    ("measureReport", Resource, &["MeasureReport"]),
    ("message", Value, &["string"]),
    ("meta", Value, &["Meta"]),
    ("mode", Value, &["code"]),
    ("name", Value, &["code", "string"]),
    ("offset", Value, &["integer"]),
    ("on-demand", Value, &["boolean"]),
    ("onlyCertainMatches", Value, &["boolean"]),
    ("organization", Value, &["string"]),
    ("outcome", Value, &["code"]),
    ("parameters", Resource, &["Parameters"]),
    ("patient", Value, &["id"]),
    ("period", Value, &["Period"]),
    ("periodEnd", Value, &["date"]),
    ("periodStart", Value, &["date"]),
    ("persist", Value, &["boolean"]),
    ("planDefinition", Resource, &["PlanDefinition"]),
    ("practitioner", Value, &["string"]),
    ("preferredOnly", Value, &["boolean"]),
    ("preview", Value, &["boolean"]),
    ("probes", Resource, &["Resource"]),
    ("profile", Mixed, &["canonical", "StructureDefinition"]),
    ("property", Value, &["code", "string"]),
    ("provider", Value, &["string"]),
    ("query", Value, &["string"]),
    ("removals", Resource, &["Resource"]),
    ("reportType", Value, &["code"]),
    ("resource", Mixed, &["code", "CapabilityStatement", "Resource"]),
    ("response-url", Value, &["url"]),
    ("result", Mixed, &["boolean", "string", "Binary", "Bundle", "CanonicalResource"]),
    ("result-patient", Resource, &["Patient"]),
    ("return", Mixed, &["Meta", "Bundle", "CapabilityStatement", "ConceptMap", "Library", "OperationOutcome", "Parameters", "Questionnaire", "QuestionnaireResponse", "Resource", "Specimen", "StructureDefinition", "ValueSet"]),
    ("right", Value, &["canonical"]),
    ("server", Value, &["canonical", "uri"]),
    ("setting", Value, &["CodeableConcept"]),
    ("settingContext", Value, &["CodeableConcept"]),
    ("source", Mixed, &["uri", "Observation"]),
    ("source-patient", Resource, &["Reference"]),
    ("source-patient-identifier", Value, &["Identifier"]),
    ("sourceCode", Value, &["code"]),
    ("sourceCodeableConcept", Value, &["CodeableConcept"]),
    ("sourceCoding", Value, &["Coding"]),
    ("sourceMap", Resource, &["StructureMap"]),
    ("sourceScope", Value, &["uri"]),
    ("sourceType", Value, &["code"]),
    ("specimenDefinition", Resource, &["SpecimenDefinition"]),
    ("srcMap", Value, &["string"]),
    ("start", Value, &["date", "dateTime"]),
    ("statistic", Value, &["code"]),
    ("statistics", Resource, &["Observation"]),
    ("status", Value, &["code"]),
    ("subject", Mixed, &["string", "uri", "Reference"]),
    ("subscription", Value, &["string"]),
    ("supportedOnly", Value, &["boolean"]),
    ("supportingMap", Resource, &["StructureMap"]),
    ("system", Value, &["uri"]),
    ("system-version", Value, &["canonical"]),
    ("systemVersion", Value, &["string"]),
    ("target", Value, &["string"]),
    ("target-patient", Resource, &["Reference"]),
    ("target-patient-identifier", Value, &["Identifier"]),
    ("targetCode", Value, &["uri"]),
    ("targetCodeableConcept", Value, &["uri"]),
    ("targetCoding", Value, &["uri"]),
    ("targetIdentifier", Value, &["string"]),
    ("targetScope", Value, &["uri"]),
    ("targetSystem", Value, &["uri"]),
    ("targetType", Value, &["code"]),
    ("token", Value, &["string"]),
    ("topic", Value, &["string"]),
    ("type", Value, &["CodeableConcept", "code"]),
    ("union", Resource, &["CapabilityStatement"]),
    ("url", Value, &["canonical", "string", "uri"]),
    ("usageContext", Value, &["UsageContext"]),
    ("useSupplement", Value, &["canonical"]),
    ("userLanguage", Value, &["CodeableConcept"]),
    ("userTaskContext", Value, &["CodeableConcept"]),
    ("userType", Value, &["CodeableConcept"]),
    ("valueSet", Resource, &["ValueSet"]),
    ("valueSetVersion", Value, &["string"]),
    ("version", Value, &["code", "string"]),
    ("ward", Value, &["string"]),
    ("websocket-url", Value, &["url"]),
];

impl Validator {
    pub(super) fn check_parameters(&self, m: &mut Messages, el: &El, path: &Rc<Path>) {
        for (i, parameter) in el.children_named("parameter").iter().enumerate() {
            let path = path.push(&self.context, parameter.clone(), Some(i), None, None);
            self.check_named_parameter(m, parameter, &path);
        }
    }

    fn check_named_parameter(&self, m: &mut Messages, parameter: &El, path: &Rc<Path>) {
        let Some(name) = parameter.text("name") else { return };
        let Ok(at) = RULES.binary_search_by(|(n, ..)| (*n).cmp(&name)) else { return };
        let (_, kind, types) = RULES[at];
        let type_of = |name: &str| parameter.child(name).map(|e| e.fhir_type(&self.context));
        let (value, resource) = (type_of("value"), type_of("resource"));
        let is_listed = value.as_deref().is_some_and(|v| types.contains(&v));
        let matches = |actual: &Option<String>| {
            let Some(actual) = actual else { return false };
            types.contains(&actual.as_str()) || (types.contains(&"Resource") && self.context.is_resource_name(actual))
        };
        let (holds, id, actual) = match kind {
            Value => {
                if !hint!(m, "business-rule", path, value.is_some(), "PARAMETERS_STD_NO_VALUE", &name) {
                    return;
                }
                (is_listed, "PARAMETERS_STD_WRONG_TYPE", value)
            }
            Resource => {
                if !hint!(m, "business-rule", path, resource.is_some(), "PARAMETERS_STD_NO_RESOURCE", &name) {
                    return;
                }
                (matches(&value) || matches(&resource), "PARAMETERS_STD_RES_WRONG_TYPE", resource)
            }
            Mixed if value.is_some() => (is_listed, "PARAMETERS_STD_WRONG_TYPE", value),
            // JAVA-BUG(resources-of-a-parameter): these two are never accepted, even where they are allowed. Right
            // would be to look for them in the list, as for others.
            Mixed if matches!(resource.as_deref(), Some("Resource" | "Parameters")) => {
                (false, "PARAMETERS_STD_RES_WRONG_TYPE_MIXED", resource)
            }
            Mixed => (matches(&resource), "PARAMETERS_STD_RES_WRONG_TYPE_MIXED", resource),
        };
        let names: Vec<String> = types.iter().map(|t| t.to_string()).collect();
        let list = join_with_last(&names, " or ");
        hint_plural!(m, "business-rule", path, holds, types.len(), id, name, actual, list);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rules_are_in_order() {
        assert!(RULES.windows(2).all(|w| w[0].0 < w[1].0));
    }
}
