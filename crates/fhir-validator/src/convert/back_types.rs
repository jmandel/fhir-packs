//! Converts the data types in a structure from the R6 shape to that of R4, as the classes in `datatypes40_N` do: the
//! other way of what the rules for R4 in `resources/conversions.txt` do to them.

use super::back::move_to;
use crate::json::{Kind, Node};
use crate::model;
use crate::tree::{self, string};

const SEQUENCE: &str = "http://hl7.org/fhir/4.0/StructureDefinition/extension-Dosage.sequence";
const TIMING: &str = "http://hl7.org/fhir/4.0/StructureDefinition/extension-TriggerDefinition.timing";
const OLD_TYPE: &str = "http://hl7.org/fhir/4.0/StructureDefinition/extension-OperationDefinition.parameter.type";

/// Elements that R4 does not have: the class, its place, the version for the address of the extension, and the element
/// with the type of its value.
const NEW: [(&str, &str, &str, &[(&str, &str)]); 6] = [
    ("Attachment", "Attachment", "5.0", &[("height", "PositiveInt"), ("width", "PositiveInt"), ("frames", "PositiveInt"), ("duration", "Decimal"), ("pages", "PositiveInt")]),
    ("TimingRepeatComponent", "Timing.repeat", "6.0", &[("startOffset", "Quantity"), ("endOffset", "Quantity")]),
    ("RelatedArtifact", "RelatedArtifact", "5.0", &[("resourceReference", "Reference")]),
    ("TriggerDefinition", "TriggerDefinition", "5.0", &[("code", "CodeableConcept"), ("subscriptionTopic", "Canonical")]),
    ("SampledData", "SampledData", "5.0", &[("codeMap", "Canonical"), ("offsets", "String")]),
    ("SampledData", "SampledData", "5.0", &[("interval", "Decimal"), ("intervalUnit", "Code")]),
];

/// Codes that R4 has where R6 has more.
const CODES: [(&str, &str, &str, &[&str]); 9] = [
    ("StructureDefinition", "StructureDefinition", "kind", &["primitive-type", "complex-type", "resource", "logical"]),
    ("StructureDefinition", "StructureDefinition", "derivation", &["specialization", "constraint"]),
    ("StructureDefinitionContextComponent", "StructureDefinition.context", "type", &["fhirpath", "element", "extension"]),
    ("RelatedArtifact", "RelatedArtifact", "type", &["documentation", "justification", "citation", "predecessor", "successor", "derived-from", "depends-on", "composed-of"]),
    ("TriggerDefinition", "TriggerDefinition", "type", &["named-event", "periodic", "data-changed", "data-added", "data-modified", "data-removed", "data-accessed", "data-access-ended"]),
    ("ParameterDefinition", "ParameterDefinition", "use", &["in", "out"]),
    ("DataRequirementSortComponent", "DataRequirement.sort", "direction", &["ascending", "descending"]),
    ("TimingRepeatComponent", "Timing.repeat", "durationUnit", UNITS),
    ("TimingRepeatComponent", "Timing.repeat", "periodUnit", UNITS),
];
const UNITS: &[&str] = &["s", "min", "h", "d", "wk", "mo", "a"];

/// Choices of which R4 allows fewer types.
const CHOICES: [(&str, &str, &str, &[&str]); 5] = [
    ("TimingRepeatComponent", "Timing.repeat", "bounds", &["Duration", "Range", "Period"]),
    ("DataRequirement", "DataRequirement", "subject", &["CodeableConcept", "Reference"]),
    ("DataRequirementDateFilterComponent", "DataRequirement.dateFilter", "value", &["DateTime", "Period", "Duration"]),
    ("TriggerDefinition", "TriggerDefinition", "timing", &["Timing", "Reference", "Date", "DateTime"]),
    ("UsageContext", "UsageContext", "value", &["CodeableConcept", "Quantity", "Range", "Reference"]),
];

/// Goes through an object of a class, what is inside first.
pub fn convert(node: &mut Node, class: &str) {
    if let Kind::Array(a) = &mut node.kind {
        return a.items.iter_mut().for_each(|n| convert(n, class));
    }
    let Kind::Object(o) = &mut node.kind else { return };
    for p in &mut o.props {
        // What is on a primitive value has extensions like any other.
        let inner = if p.name.starts_with('_') { Some("Extension") } else { model::class_in(class, &p.name) };
        if let Some(inner) = inner.filter(|c| *c != "Resource").map(str::to_string) {
            convert(&mut p.value, &inner);
        }
    }
    let address = |version: &str, path: &str, name: &str| format!("http://hl7.org/fhir/{version}/StructureDefinition/extension-{path}.{name}");
    if class == "SampledData" && node.str_at("intervalUnit") == Some("ms") && tree::extra(node, "intervalUnit").is_none() {
        tree::remove(node, "intervalUnit");
        ["", "_"].iter().for_each(|mark| tree::rename(node, &format!("{mark}interval"), &format!("{mark}period")));
    }
    for (_, path, version, names) in NEW.iter().filter(|n| n.0 == class) {
        names.iter().for_each(|(name, kind)| move_to(node, name, kind, &address(version, path, name)));
    }
    for (_, path, name, codes) in CODES.iter().filter(|c| c.0 == class) {
        if let Some(code) = node.str_at(name).filter(|c| !codes.contains(c)).map(string) {
            tree::remove(node, name);
            let ext = tree::make_extension(&address("6.0", path, name), ("valueCode", code));
            tree::add_extension(tree::child_mut(node, &format!("_{name}")), ext);
        }
    }
    for (_, path, name, kinds) in CHOICES.iter().filter(|c| c.0 == class) {
        let Some(kind) = tree::choice(node, name).map(|c| c.property[name.len()..].to_string()) else { continue };
        if !kinds.contains(&&*kind) {
            move_to(node, &format!("{name}{kind}"), &kind, &address("5.0", path, name));
        }
    }
    match class {
        "Attachment" => {
            // A whole number of 64 bits is a text in JSON, one of 32 bits is none.
            if let Some(size) = node.str_at("size").map(tree::number) {
                tree::set(node, "size", size);
            }
        }
        "Dosage" => dosage(node),
        "TriggerDefinition" => from_extension(node, TIMING, |n, name, value| tree::set(n, &name.replacen("value", "timing", 1), value)),
        "DataRequirement" => {
            let Some(extra) = tree::get_mut(node, "_type") else { return };
            let found = super::take_extensions(extra, OLD_TYPE);
            if tree::is_empty(extra) {
                tree::remove(node, "_type");
            }
            if let Some(old) = found.first().and_then(|e| tree::choice(e, "value")?.text()) {
                tree::set_text(node, "type", old);
            }
        }
        _ => {}
    }
}

/// Makes an element of the value of an extension.
fn from_extension(node: &mut Node, url: &str, set: impl Fn(&mut Node, &str, Node)) {
    for ext in super::take_extensions(node, url) {
        for mark in ["", "_"] {
            let Some(name) = tree::choice(&ext, "value").map(|c| c.property.to_string()) else { continue };
            if let Some(value) = ext.get(&format!("{mark}{name}")).cloned() {
                set(node, &format!("{mark}{name}"), value);
            }
        }
    }
}

/// R4 has a boolean or one reason for "as needed", a place that is no reference, and three elements for the highest doses.
fn dosage(node: &mut Node) {
    from_extension(node, SEQUENCE, |n, name, value| tree::set(n, if name.starts_with('_') { "_sequence" } else { "sequence" }, value));
    if let Some(reason) = tree::get_mut(node, "asNeededFor").and_then(|a| Some(tree::items_mut(a)?.remove(0))) {
        let others = tree::remove(node, "asNeededFor");
        tree::set(node, "asNeededCodeableConcept", reason);
        for reason in others.iter().flat_map(|o| o.as_array().unwrap_or_default()) {
            let url = "http://hl7.org/fhir/5.0/StructureDefinition/extension-Dosage.asNeededFor";
            tree::add_extension(node, tree::make_extension(url, ("valueCodeableConcept", reason.clone())));
        }
        move_to(node, "asNeeded", "Boolean", "http://hl7.org/fhir/5.0/StructureDefinition/extension-Dosage.asNeeded");
    } else {
        ["", "_"].iter().for_each(|mark| tree::rename(node, &format!("{mark}asNeeded"), &format!("{mark}asNeededBoolean")));
    }
    if let Some(concept) = tree::get_mut(node, "site").and_then(|s| tree::remove(s, "concept")) {
        tree::set(node, "site", concept);
    }
    let limits = tree::remove(node, "safety").and_then(|mut s| tree::remove(&mut s, "doseLimit"));
    for mut limit in limits.and_then(|mut l| tree::items_mut(&mut l).map(std::mem::take)).unwrap_or_default() {
        let Some(value) = tree::remove(&mut limit, "valueQuantity") else {
            ratio(node, limit, None);
            continue;
        };
        match limit.str_at("scope") {
            Some("administration") => tree::set(node, "maxDosePerAdministration", value),
            Some("lifetime") => tree::set(node, "maxDosePerLifetime", value),
            _ => ratio(node, limit, Some(value)),
        }
    }
}

/// The highest dose in a period: the limit without its scope, with other names.
fn ratio(node: &mut Node, mut limit: Node, value: Option<Node>) {
    tree::remove(&mut limit, "scope");
    let period = tree::remove(&mut limit, "period");
    value.into_iter().for_each(|v| tree::set(&mut limit, "numerator", v));
    period.into_iter().for_each(|p| tree::set(&mut limit, "denominator", p));
    tree::set(node, "maxDosePerPeriod", limit);
}

#[cfg(test)]
mod tests {
    use crate::{convert, json, tree};

    /// What a definition of R4 has in its fixed values and patterns is there again after the conversion and back.
    #[test]
    fn values_come_back_in_the_shape_of_r4() {
        let quantity = r#"{"value":3.0,"unit":"mg"}"#;
        let concept = r#"{"text":"arm"}"#;
        let extension = |url: &str, value: &str| format!(r#""extension":[{{"url":"http://hl7.org/fhir/{url}",{value}}}]"#);
        let values = [
            r#""patternAttachment":{"contentType":"text/plain","size":100}"#.to_string(),
            format!(r#""patternAttachment":{{{},"size":7}}"#, extension("5.0/StructureDefinition/extension-Attachment.pages", r#""valuePositiveInt":3"#)),
            format!(r#""patternSampledData":{{"origin":{quantity},"period":10,"dimensions":1,"data":"1 2"}}"#),
            r#""patternSampledData":{"_period":{"id":"p"},"dimensions":1}"#.into(),
            format!(r#""patternDosage":{{"sequence":2,"text":"x","asNeededBoolean":true,"site":{concept},"maxDosePerPeriod":{{"numerator":{quantity},"denominator":{quantity}}},"maxDosePerAdministration":{quantity},"maxDosePerLifetime":{quantity}}}"#),
            format!(r#""patternDosage":{{"_sequence":{{"id":"s"}},"asNeededCodeableConcept":{concept},"maxDosePerPeriod":{{"id":"r","denominator":{quantity}}}}}"#),
            format!(r#""patternTiming":{{"repeat":{{{},"count":2,"periodUnit":"d"}}}}"#, extension("6.0/StructureDefinition/extension-Timing.repeat.startOffset", &format!(r#""valueQuantity":{quantity}"#))),
            r#""patternTriggerDefinition":{"type":"periodic","timingReference":{"reference":"Schedule/1"}}"#.into(),
            r#""patternTriggerDefinition":{"type":"periodic","timingDate":"2020-01-01","data":[{"type":"Any"},{"type":"Media"},{"type":"Patient"}]}"#.into(),
            format!(r#""patternRelatedArtifact":{{{},"type":"citation","document":{{"size":1}}}}"#, extension("5.0/StructureDefinition/extension-RelatedArtifact.resourceReference", r#""valueReference":{"reference":"Basic/1"}"#)),
            r#""patternUsageContext":{"code":{"code":"x"},"valueReference":{"reference":"Group/1"}}"#.into(),
            r#""fixedAnnotation":{"authorString":"x","_time":{"extension":[{"url":"http://x.org/e","valueAttachment":{"size":5}}]},"text":"n"}"#.into(),
        ];
        for value in values {
            let old = format!(r#"{{"resourceType":"StructureDefinition","url":"http://x.org/s","differential":{{"element":[{{"path":"Patient.x",{value}}}]}}}}"#);
            let old = json::parse(&old).unwrap();
            let mut node = convert::to_current(old.clone(), "4.0.1").unwrap();
            convert::to_r4(&mut node);
            assert!(tree::same(&node, &old), "{old}\n{node}");
        }
    }
}
