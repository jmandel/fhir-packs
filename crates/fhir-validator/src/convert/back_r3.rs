//! Converts a `StructureDefinition` from the R6 shape to that of STU3, as Java's `StructureDefinition50_N` and
//! `StructureDefinition30_50` do one after the other when it writes one. What the older versions have in common, a type for
//! each profile, one kind of context for all, a value set as a URI or a reference, is in functions of its own.

use super::back::{extension, put, XPATH};
use super::take_extensions;
use crate::definitions::FHIR_SD;
use crate::json::{Kind, Node};
use crate::model;
use crate::tree::{self, string};

const R5: &str = "http://hl7.org/fhir/5.0/StructureDefinition/extension-ElementDefinition.";
const MODIFIER_REASON: &str = "http://hl7.org/fhir/4.0/StructureDefinition/extension-ElementDefinition.isModifierReason";
/// What Java puts there for a definition of STU3, which has no such element.
const NO_REASON: &str = "No Modifier Reason provideed in previous versions of FHIR";
/// Whether the value set was given as a URI.
const SOURCE_TYPE: &str = "http://hl7.org/fhir/StructureDefinition/structuredefinition-fhir-type";
const ACTUAL_NAME: &str = "http://hl7.org/fhir/tools/StructureDefinition/original-resource-name";

/// Extensions whose value was a reference before there were canonicals.
const REFERENCES: [&str; 17] = [
    "11179-permitted-value-conceptmap", "11179-permitted-value-valueset", "codesystem-map", "cqif-library", "elementdefinition-allowedUnits",
    "elementdefinition-inheritedExtensibleValueSet", "elementdefinition-maxValueSet", "elementdefinition-minValueSet", "event-instantiatesCanonical",
    "questionnaire-allowedProfile", "questionnaire-deMap", "questionnaire-sourceStructureMap", "questionnaire-targetStructureMap",
    "questionnaire-unit-valueSet", "valueset-map", "valueset-supplement", "valueset-system",
];

/// Value sets that stand for something that is none.
const EXTERNAL: [(&str, &str); 11] = [
    ("genenames", "http://www.genenames.org"),
    ("variants", "http://varnomen.hgvs.org/"),
    ("ref-sequences", "http://www.ncbi.nlm.nih.gov/nuccore?db=nuccore"),
    ("ensembl", "http://www.ensembl.org/"),
    ("clinvar", "http://www.ncbi.nlm.nih.gov/clinvar/variation"),
    ("cosmic", "http://cancer.sanger.ac.uk/cancergenome/projects/cosmic/"),
    ("bbsnp", "http://www.ncbi.nlm.nih.gov/projects/SNP/"),
    ("sequenceontology", "http://www.sequenceontology.org/"),
    ("allelename", "http://www.ebi.ac.uk/"),
    ("currencies", "https://www.iso.org/iso-4217-currency-codes.html"),
    ("mimetypes", "http://www.rfc-editor.org/bcp/bcp13.txt"),
];

/// Elements that STU3 does not have, by class.
const NEW: [(&str, &[&str]); 14] = [
    ("StructureDefinition", &["versionAlgorithm", "copyrightLabel"]),
    ("ElementDefinition", &["sliceIsConstraining"]),
    ("TypeRefComponent", &["versioning"]),
    ("ElementDefinitionConstraintComponent", &["suppress"]),
    ("Attachment", &["height", "width", "frames", "duration", "pages"]),
    ("TimingRepeatComponent", &["startOffset", "endOffset"]),
    ("RelatedArtifact", &["classifier", "label", "resourceReference", "publicationStatus", "publicationDate"]),
    ("TriggerDefinition", &["code", "subscriptionTopic", "condition"]),
    ("SampledData", &["intervalUnit", "codeMap", "offsets"]),
    ("Signature", &["targetFormat"]),
    ("DataRequirement", &["subject", "limit", "sort", "valueFilter"]),
    ("DataRequirementCodeFilterComponent", &["searchParam"]),
    ("DataRequirementDateFilterComponent", &["searchParam"]),
    ("Meta", &["source"]),
];

/// Elements that Java copies as bare values, without their extensions.
const PLAIN: [(&str, &[&str]); 13] = [
    ("StructureDefinition", &["implicitRules", "fhirVersion", "contextInvariant", "type", "baseDefinition"]),
    ("ElementDefinition", &["alias", "condition"]),
    ("TypeRefComponent", &["profile", "targetProfile"]),
    ("ElementDefinitionConstraintComponent", &["source"]),
    ("Meta", &["profile"]),
    ("Reference", &["reference"]),
    ("Attachment", &["url", "size"]),
    ("Annotation", &["text"]),
    ("Timing", &["event"]),
    ("TimingRepeatComponent", &["count", "countMax", "frequency", "frequencyMax", "timeOfDay"]),
    ("RelatedArtifact", &["citation"]),
    ("DataRequirement", &["type", "profile", "mustSupport"]),
    ("ParameterDefinition", &["type"]),
];

/// The types of values that Java's model of STU3 has too. Canonicals and URLs become URIs.
// No text: names of types.
const TYPES: &str = " Address Age Annotation Attachment Base64Binary Boolean Canonical Code CodeableConcept Coding ContactDetail ContactPoint \
    Count DataRequirement Date DateTime Decimal Distance Dosage Duration ElementDefinition HumanName Id Identifier Instant Integer Integer64 \
    Markdown Meta Money Oid ParameterDefinition Period PositiveInt Quantity Range Ratio Reference RelatedArtifact SampledData Signature String \
    Time Timing TriggerDefinition UnsignedInt Uri Url UsageContext Uuid ";
const CHOICES: [(&str, &[&str]); 5] = [
    ("ElementDefinition", &["defaultValue", "fixed", "pattern", "minValue", "maxValue"]),
    ("ElementDefinitionExampleComponent", &["value"]),
    ("Extension", &["value"]),
    ("UsageContext", &["value"]),
    ("Annotation", &["author"]),
];

/// The resources of STU3, as Java lists them for the kind of a context.
// No text: names of types.
const RESOURCES: &str = " Account ActivityDefinition AllergyIntolerance AdverseEvent Appointment AppointmentResponse AuditEvent Basic Binary \
    BodySite Bundle CapabilityStatement CarePlan CareTeam ChargeItem Claim ClaimResponse ClinicalImpression CodeSystem \
    Communication CommunicationRequest CompartmentDefinition Composition ConceptMap Condition Consent Contract Coverage \
    DataElement DetectedIssue Device DeviceComponent DeviceMetric DeviceRequest DeviceUseStatement DiagnosticReport \
    DocumentManifest DocumentReference EligibilityRequest EligibilityResponse Encounter Endpoint EnrollmentRequest \
    EnrollmentResponse EpisodeOfCare ExpansionProfile ExplanationOfBenefit FamilyMemberHistory Flag Goal GraphDefinition \
    Group GuidanceResponse HealthcareService ImagingManifest ImagingStudy Immunization ImmunizationRecommendation \
    ImplementationGuide Library Linkage List Location Measure MeasureReport Media Medication MedicationAdministration \
    MedicationDispense MedicationRequest MedicationStatement MessageDefinition MessageHeader NamingSystem NutritionOrder \
    Observation OperationDefinition OperationOutcome Organization Parameters Patient PaymentNotice PaymentReconciliation \
    Person PlanDefinition Practitioner PractitionerRole Procedure ProcedureRequest ProcessRequest ProcessResponse \
    Provenance Questionnaire QuestionnaireResponse ReferralRequest RelatedPerson RequestGroup ResearchStudy \
    ResearchSubject RiskAssessment Schedule SearchParameter Sequence ServiceDefinition Slot Specimen StructureDefinition \
    StructureMap Subscription Substance SupplyDelivery SupplyRequest Task TestScript TestReport ValueSet \
    VisionPrescription ";

/// Converts a structure to the shape of STU3. What the value of an event of a Timing is by the time zone is there already.
pub fn to_r3(node: &mut Node) -> Result<(), String> {
    if let Some(inner) = node.list("contained").first() {
        // Own text: Java converts what is contained, too.
        return Err(format!("A definition for STU3 with a contained {} cannot be written: this program does not convert it back", inner.str_at("resourceType").unwrap_or("resource")));
    }
    convert(node, "StructureDefinition")
}

/// Goes through an object of a class, what is inside first.
fn convert(node: &mut Node, class: &str) -> Result<(), String> {
    if let Kind::Array(a) = &mut node.kind {
        return a.items.iter_mut().try_for_each(|n| convert(n, class));
    }
    let Kind::Object(o) = &mut node.kind else { return Ok(()) };
    for p in &mut o.props {
        let inner = if p.name.starts_with('_') { Some("Extension") } else { model::class_in(class, &p.name) };
        if let Some(inner) = inner.map(str::to_string) {
            convert(&mut p.value, &inner)?;
        }
    }
    let of_class = |table: &'static [(&str, &'static [&str])]| table.iter().filter(|t| t.0 == class).flat_map(|t| t.1);
    for name in of_class(&NEW) {
        if *name == "versionAlgorithm" { tree::remove_choice(node, name) } else { tree::remove_element(node, name) }
    }
    for name in of_class(&PLAIN) {
        tree::remove(node, &format!("_{name}"));
    }
    for name in of_class(&CHOICES) {
        value(node, name)?;
    }
    match class {
        "StructureDefinition" => context(node),
        "ElementDefinition" => element(node),
        "ElementDefinitionConstraintComponent" => {
            if let Some(text) = take_extensions(node, XPATH).first().and_then(|e| tree::choice(e, "value")?.text()) {
                tree::set_text(node, "xpath", text);
            }
        }
        "ElementDefinitionBindingComponent" => binding(node),
        _ => data(node, class),
    }
    Ok(())
}

/// Gives a value the name of its type in STU3.
fn value(node: &mut Node, name: &str) -> Result<(), String> {
    let Some(kind) = tree::choice(node, name).map(|c| c.property[name.len()..].to_string()) else { return Ok(()) };
    if !TYPES.contains(&format!(" {kind} ")) {
        return Err(format!("The type {kind} cannot be converted from R5 to R3"));
    }
    let new = match &*kind {
        "Canonical" if node.str_at("url").and_then(|u| u.strip_prefix(FHIR_SD)).is_some_and(|u| REFERENCES.contains(&u)) => {
            let (text, extra) = (tree::remove(node, "valueCanonical"), tree::remove(node, "_valueCanonical"));
            let mut reference = extra.unwrap_or_else(tree::object);
            text.into_iter().for_each(|t| tree::set(&mut reference, "reference", t));
            tree::set(node, "valueReference", reference);
            return Ok(());
        }
        "Canonical" | "Url" => "Uri",
        "Integer64" => "Decimal",
        _ => return Ok(()),
    };
    rename(node, &format!("{name}{kind}"), &format!("{name}{new}"));
    if let (Some(number), "Decimal") = (node.str_at(&format!("{name}{new}")).map(tree::number), new) {
        tree::set(node, &format!("{name}{new}"), number);
    }
    Ok(())
}

/// One kind of context for all of them, by the first.
fn context(node: &mut Node) {
    let Some(mut all) = tree::remove(node, "context") else { return };
    let all = tree::items_mut(&mut all).map(std::mem::take).unwrap_or_default();
    if let Some(first) = all.first() {
        let expression = first.str_at("expression").unwrap_or_default();
        let kind = first.str_at("type").map(|kind| match kind {
            "fhirpath" => "resource",
            "element" if RESOURCES.contains(&format!(" {} ", expression.split('.').next().unwrap_or_default())) => "resource",
            "element" => "datatype",
            other => other,
        });
        put(node, "contextType", kind.map(string), tree::extra(first, "type").cloned());
    }
    let expression = |c: &Node| c.str_at("expression").map(|e| string(if e == "Element" { "*" } else { e }));
    tree::set(node, "context", tree::array(all.iter().filter_map(expression).collect()));
}

fn element(node: &mut Node) {
    if let Some(mut types) = tree::remove(node, "type") {
        let types = tree::items_mut(&mut types).map(std::mem::take).unwrap_or_default();
        tree::set(node, "type", tree::array(types.iter().flat_map(split).collect()));
    }
    let reason = node.str_at("isModifierReason").filter(|r| *r != NO_REASON).map(string);
    tree::remove_element(node, "isModifierReason");
    if let Some(reason) = reason {
        // One that is there already, from a definition of STU3, has the new text then.
        let known = tree::list_mut(node, "extension").iter_mut().find(|e| e.str_at("url") == Some(MODIFIER_REASON));
        match known {
            Some(known) => {
                tree::remove_choice(known, "value");
                tree::set(known, "valueString", reason);
            }
            None => tree::add_extension(node, extension(MODIFIER_REASON, "valueString", Some(reason), None)),
        }
    }
    if tree::has(node, "mustHaveValue") {
        let ext = extension(&format!("{R5}mustHaveValue"), "valueBoolean", node.get("mustHaveValue").cloned(), tree::extra(node, "mustHaveValue").cloned());
        tree::remove_element(node, "mustHaveValue");
        tree::add_extension(node, ext);
    }
    for item in tree::primitives(node, "valueAlternatives") {
        tree::add_extension(node, extension(&format!("{R5}valueAlternatives"), "valueUri", item.value, item.extra));
    }
    tree::remove_element(node, "valueAlternatives");
}

/// A type for each profile. All have the extensions, and the last one how the references are aggregated.
fn split(node: &Node) -> Vec<Node> {
    let is_reference = matches!(node.str_at("code"), Some("Reference" | "canonical" | "CodeableReference"));
    let (each, once) = if is_reference { ("targetProfile", "profile") } else { ("profile", "targetProfile") };
    let mut first = node.clone();
    ["profile", "targetProfile", "aggregation", "_aggregation"].iter().for_each(|n| drop(tree::remove(&mut first, n)));
    if let (true, Some(profile)) = (is_reference, tree::texts(node, once).first()) {
        tree::set_text(&mut first, once, profile);
    }
    let mut made: Vec<Node> = tree::texts(node, each).iter().map(|url| {
        let mut one = first.clone();
        tree::set_text(&mut one, each, url);
        one
    }).collect();
    // The other ones have the code alone, and not what is on it.
    made.iter_mut().skip(1).for_each(|t| drop(tree::remove(t, "_code")));
    if made.is_empty() {
        made.push(first);
    }
    let last = made.last_mut().expect("there is one");
    for name in ["aggregation", "_aggregation"] {
        node.get(name).into_iter().for_each(|v| tree::set(last, name, v.clone()));
    }
    made
}

fn binding(node: &mut Node) {
    let is_uri = tree::extra(node, "valueSet").and_then(|e| tree::extension_text(e, SOURCE_TYPE)).map(|t| t == "uri");
    let url = node.str_at("valueSet").map(str::to_string);
    tree::remove_element(node, "valueSet");
    if let Some(url) = url {
        value_set(node, &url, is_uri);
    }
    for mut additional in tree::remove(node, "additional").as_ref().and_then(Node::as_array).unwrap_or_default().iter().cloned() {
        let mut inner = tree::remove(&mut additional, "extension").as_ref().and_then(Node::as_array).unwrap_or_default().to_vec();
        if let Some(purpose) = additional.str_at("purpose") {
            inner.push(extension("purpose", "valueCode", Some(string(purpose)), None));
        }
        for (name, property) in [("valueSet", "valueUri"), ("documentation", "valueMarkdown"), ("shortDoco", "valueString")] {
            if tree::has(&additional, name) {
                inner.push(extension(name, property, additional.get(name).cloned(), tree::extra(&additional, name).cloned()));
            }
        }
        inner.extend(additional.list("usage").iter().map(|u| extension("usage", "valueUsageContext", Some(u.clone()), None)));
        if tree::has(&additional, "any") {
            inner.push(extension("any", "valueBoolean", additional.get("any").cloned(), tree::extra(&additional, "any").cloned()));
        }
        let mut ext = tree::object();
        additional.get("id").into_iter().for_each(|id| tree::set(&mut ext, "id", id.clone()));
        tree::set(&mut ext, "extension", tree::array(inner));
        // JAVA-BUG(additional-binding-without-a-url): the extension gets no URL. Right would be the one by which it is read.
        tree::add_extension(node, ext);
    }
}

/// A value set is a URI or a reference in the versions before R4.
fn value_set(node: &mut Node, url: &str, is_uri: Option<bool>) {
    let external = url.strip_prefix("http://hl7.org/fhir/ValueSet/").and_then(|name| EXTERNAL.iter().find(|e| e.0 == name)).map(|e| e.1);
    match (is_uri, external) {
        (Some(true), _) | (None, Some(_)) => tree::set_text(node, "valueSetUri", external.unwrap_or(url)),
        _ => tree::set(node, "valueSetReference", reference(url)),
    }
}

fn reference(url: &str) -> Node {
    tree::with(&[("reference", string(url))])
}

fn data(node: &mut Node, class: &str) {
    match class {
        "Attachment" => {
            if let Some(size) = node.str_at("size").map(tree::number) {
                tree::set(node, "size", size);
            }
        }
        "Dosage" => dosage(node),
        "SampledData" => rename(node, "interval", "period"),
        "Money" => rename(node, "currency", "code"),
        "Identifier" if node.str_at("use") == Some("old") => tree::set_text(node, "use", "temp"),
        "Signature" => {
            for (from, to) in [("who", "whoReference"), ("onBehalfOf", "onBehalfOfReference"), ("sigFormat", "contentType"), ("data", "blob")] {
                rename(node, from, to);
            }
        }
        "ParameterDefinition" => {
            let profile = node.str_at("profile").map(reference);
            tree::remove_element(node, "profile");
            profile.into_iter().for_each(|p| tree::set(node, "profile", p));
        }
        "RelatedArtifact" => {
            let url = node.get("document").and_then(|d| d.str_at("url")).map(str::to_string);
            url.into_iter().for_each(|u| tree::set_text(node, "url", &u));
            let mut resource = tree::remove(node, "_resource");
            if let Some(url) = node.str_at("resource").map(string) {
                tree::set(resource.get_or_insert_with(tree::object), "reference", url);
            }
            resource.into_iter().for_each(|r| tree::set(node, "resource", r));
        }
        "TriggerDefinition" => {
            rename(node, "name", "eventName");
            if let Some(name) = tree::choice(node, "timing").map(|c| c.property.to_string()) {
                rename(node, &name, &format!("eventT{}", &name[1..]));
            }
            if let Some(data) = tree::remove(node, "data").and_then(|d| d.as_array()?.first().cloned()) {
                tree::set(node, "eventData", data);
            }
        }
        "DataRequirement" => {
            if let Some(name) = take_extensions(node, ACTUAL_NAME).first().and_then(|e| tree::choice(e, "value")?.text()) {
                tree::set_text(node, "type", name);
            }
        }
        "DataRequirementCodeFilterComponent" => {
            rename(node, "code", "valueCoding");
            let url = node.str_at("valueSet").map(str::to_string);
            tree::remove_element(node, "valueSet");
            url.into_iter().for_each(|u| value_set(node, &u, None));
        }
        _ => {}
    }
}

/// STU3 has one dose with its rate, and a boolean or one reason for "as needed".
fn dosage(node: &mut Node) {
    rename(node, "asNeeded", "asNeededBoolean");
    if let Some(reason) = tree::remove(node, "asNeededFor").and_then(|a| a.as_array()?.first().cloned()) {
        tree::remove_element(node, "asNeededBoolean");
        tree::set(node, "asNeededCodeableConcept", reason);
    }
    if let Some(concept) = tree::get_mut(node, "site").and_then(|s| tree::remove(s, "concept")) {
        tree::set(node, "site", concept);
    }
    if let Some(first) = tree::remove(node, "doseAndRate").and_then(|a| a.as_array()?.first().cloned()) {
        for name in ["dose", "rate"] {
            if let Some(value) = tree::choice(&first, name) {
                value.value.into_iter().for_each(|v| tree::set(node, value.property, v.clone()));
            }
        }
    }
}

fn rename(node: &mut Node, from: &str, to: &str) {
    ["", "_"].iter().for_each(|mark| tree::rename(node, &format!("{mark}{from}"), &format!("{mark}{to}")));
}
