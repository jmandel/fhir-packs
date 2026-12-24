//! Converts definitions from any FHIR version to the R6 shape, as Java's `conv10_50` ... `conv50_N`
//! classes do when a definition is loaded. Differences that validation cannot see are left alone.

mod back;
pub mod choices;
mod elements;
mod fixes;
mod resources;
mod types;
pub mod xml;

use crate::context::Context;
use crate::enumerations;
use crate::fhirpath::decimal::BigDecimal;
use crate::fhirpath::text::uncapitalize;
use crate::json::{self, Kind, Node, Property};
use crate::tree;
use crate::version;
use std::collections::HashSet;
use std::sync::OnceLock;

pub use back::to_r4;
pub use fixes::{fix_loaded, fix_registered, split_code_system};
pub use resources::inline_code_system;

/// FHIR releases whose definitions differ in shape.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Release {
    R2,
    R2B,
    R3,
    R4,
    R4B,
    R5,
    R6,
}

impl Release {
    pub fn of(version: &str) -> Option<Release> {
        Some(match version::maj_min(version).as_deref()? {
            "1.0" => Release::R2,
            "1.4" => Release::R2B,
            "3.0" => Release::R3,
            "4.0" => Release::R4,
            "4.1" | "4.3" => Release::R4B,
            "5.0" => Release::R5,
            v if v.starts_with("6.") => Release::R6,
            _ => return None,
        })
    }
}

/// The types that Java's converters refuse, by version, from `tools/unconverted.py`.
static UNCONVERTED: &str = include_str!("../../resources/unconverted.txt");

/// The conversions that Java makes one after the other. What is older than R4 goes through R5.
fn steps(release: Release) -> &'static [(&'static str, &'static str)] {
    match release {
        Release::R3 => &[("R3", "R5"), ("R5", "RN")],
        Release::R4 => &[("R4", "RN")],
        Release::R4B => &[("R4B", "RN")],
        Release::R5 => &[("R5", "RN")],
        _ => &[],
    }
}

/// Whether the converter from a version refuses a type of resources or, with `is_data`, of data.
fn is_unconverted(from: &str, is_data: bool, name: &str) -> bool {
    static NAMES: OnceLock<HashSet<(&str, bool, &str)>> = OnceLock::new();
    let names = NAMES.get_or_init(|| {
        let of = |line: &'static str| {
            let (from, names) = line.split_once(' ').unwrap_or((line, ""));
            let (from, is_data) = from.strip_suffix(":data").map_or((from, false), |f| (f, true));
            names.split(' ').map(move |n| (from, is_data, n))
        };
        UNCONVERTED.lines().flat_map(of).collect()
    });
    names.contains(&(from, is_data, name))
}

/// The text of the only failure to convert that is an `Error` in Java, which most of its code does not catch.
pub const UNSUPPORTED: &str = "This conversion is not supported. Consult code maintainers";

/// Whether Java can convert a resource. Each of its conversions looks at what is contained first.
pub(crate) fn check_convertible(node: &Node, release: Release) -> Result<(), String> {
    fn check(node: &Node, step: &(&str, &str), release: Option<Release>) -> Result<(), String> {
        let Some(name) = node.str_at("resourceType") else { return Ok(()) };
        let (from, to) = step;
        if is_unconverted(from, false, name) {
            return Err(format!("The resource {name} cannot be converted from {from} to {to}"));
        }
        if let Some(release) = release.filter(|r| name == "DataElement" && *r <= Release::R3) {
            data_element(&mut node.clone(), release)?;
        }
        node.list("contained").iter().try_for_each(|c| check(c, step, release))?;
        node.as_object().into_iter().flat_map(|o| &o.props).filter(|p| p.name != "contained").try_for_each(|p| check_values(p, step))?;
        release.map_or(Ok(()), |r| check_codes(node, r))
    }
    steps(release).iter().enumerate().try_for_each(|(i, step)| check(node, step, Some(release).filter(|_| i == 0)))
}

/// Whether Java can convert the values of all extensions and elements in a property.
fn check_values(p: &json::Property, step: &(&str, &str)) -> Result<(), String> {
    const CHOICES: [&str; 7] = ["value", "defaultValue", "fixed", "pattern", "example", "minValue", "maxValue"];
    let (from, to) = step;
    let kinds = CHOICES.iter().filter_map(|c| p.name.strip_prefix(c)).filter(|t| t.starts_with(char::is_uppercase));
    // From R4, it keeps what later versions have no type for in an extension.
    for kind in kinds.filter(|_| *from != "R4" && !tree::is_empty(&p.value)) {
        let kind = if kind == "Integer64" { "integer64" } else { kind };
        if is_unconverted(from, true, kind) {
            return Err(format!("The type {kind} cannot be converted from {from} to {to}"));
        }
    }
    let items = p.value.as_array().unwrap_or(std::slice::from_ref(&p.value));
    items.iter().filter_map(Node::as_object).flat_map(|o| &o.props).try_for_each(|p| check_values(p, step))
}

/// Elements that have any code in old versions and an enumeration in later ones: the versions, where they are, and the
/// element that has the enumeration.
const CODED: [(Release, Release, &str, &str); 17] = [
    (Release::R2, Release::R2B, "SearchParameter.base", "SearchParameter.base"),
    (Release::R3, Release::R3, "SearchParameter.base", "SearchParameter.base"),
    (Release::R2, Release::R3, "SearchParameter.target", "SearchParameter.target"),
    (Release::R2, Release::R2B, "OperationDefinition.type", "OperationDefinition.resource"),
    (Release::R3, Release::R3, "OperationDefinition.resource", "OperationDefinition.resource"),
    (Release::R2, Release::R3, "OperationDefinition.parameter.type", "OperationDefinition.parameter.type"),
    (Release::R2, Release::R3, "OperationDefinition.parameter.part.type", "OperationDefinition.parameter.type"),
    (Release::R2, Release::R3, "OperationDefinition.parameter.part.part.type", "OperationDefinition.parameter.type"),
    (Release::R3, Release::R3, "Library.parameter.type", "ParameterDefinition.type"),
    (Release::R2, Release::R3, "CapabilityStatement.fhirVersion", "StructureDefinition.fhirVersion"),
    (Release::R2, Release::R3, "Bundle.link.relation", "Bundle.link.relation"),
    (Release::R4, Release::R4B, "Bundle.link.relation", "Bundle.link.relation"),
    (Release::R4, Release::R4B, "CapabilityStatement.patchFormat", "CapabilityStatement.patchFormat"),
    (Release::R4, Release::R4B, "CompartmentDefinition.resource.code", "CompartmentDefinition.resource.code"),
    (Release::R2, Release::R2B, "ImplementationGuide.fhirVersion", "StructureDefinition.fhirVersion"),
    (Release::R3, Release::R3, "ImplementationGuide.fhirVersion", "StructureDefinition.fhirVersion"),
    (Release::R2, Release::R3, "StructureDefinition.fhirVersion", "StructureDefinition.fhirVersion"),
];

/// Elements with a code that has to be there for Java to convert them, if there is anything else: the versions, where they
/// are, and the class of the code.
const NEEDED: [(Release, Release, &str, &str); 18] = [
    (Release::R4, Release::R4, "ActivityDefinition.kind", "r4.model.ActivityDefinition$ActivityDefinitionKind"),
    (Release::R4, Release::R4, "Composition.relatesTo.code", "r4.model.Composition$DocumentRelationshipType"),
    (Release::R4, Release::R4, "DetectedIssue.severity", "r4.model.DetectedIssue$DetectedIssueSeverity"),
    (Release::R4, Release::R4, "DeviceMetric.category", "r4.model.DeviceMetric$DeviceMetricCategory"),
    (Release::R4, Release::R4, "DeviceMetric.calibration.type", "r4.model.DeviceMetric$DeviceMetricCalibrationType"),
    (Release::R4, Release::R4, "DeviceMetric.calibration.state", "r4.model.DeviceMetric$DeviceMetricCalibrationState"),
    (Release::R4, Release::R4, "AllergyIntolerance.category", "r4.model.AllergyIntolerance$AllergyIntoleranceCategory"),
    (Release::R4B, Release::R4B, "Composition.relatesTo.code", "r4b.model.Enumerations$DocumentRelationshipType"),
    (Release::R4B, Release::R4B, "DetectedIssue.severity", "r4b.model.DetectedIssue$DetectedIssueSeverity"),
    (Release::R4B, Release::R4B, "Device.deviceName.type", "r4b.model.Enumerations$DeviceNameType"),
    (Release::R4B, Release::R4B, "DeviceDefinition.deviceName.type", "r4b.model.Enumerations$DeviceNameType"),
    (Release::R4B, Release::R4B, "DeviceMetric.category", "r4b.model.DeviceMetric$DeviceMetricCategory"),
    (Release::R4B, Release::R4B, "DeviceMetric.calibration.type", "r4b.model.DeviceMetric$DeviceMetricCalibrationType"),
    (Release::R4B, Release::R4B, "DeviceMetric.calibration.state", "r4b.model.DeviceMetric$DeviceMetricCalibrationState"),
    (Release::R4B, Release::R4B, "AllergyIntolerance.category", "r4b.model.AllergyIntolerance$AllergyIntoleranceCategory"),
    (Release::R5, Release::R5, "CapabilityStatement.rest.resource.interaction.code", "r5.model.CapabilityStatement$TypeRestfulInteraction"),
    (Release::R5, Release::R5, "ActorDefinition.type", "r5.model.Enumerations$ExampleScenarioActorType"),
    (Release::R5, Release::R5, "ExampleScenario.actor.type", "r5.model.Enumerations$ExampleScenarioActorType"),
];

/// Everything that is at a path below a node.
fn all_at<'n>(node: &'n Node, path: &str) -> Vec<&'n Node> {
    path.split('.').fold(vec![node], |found, step| {
        let values = found.into_iter().filter_map(|n| n.get(step));
        values.flat_map(|v| v.as_array().unwrap_or(std::slice::from_ref(v))).collect()
    })
}

/// Whether Java's model has the types that data requirements and parameters name, anywhere in a resource of R4 or R4B.
fn check_types(node: &Node, resource: &str) -> Result<(), String> {
    if let Some(items) = node.as_array() {
        return items.iter().try_for_each(|n| check_types(n, resource));
    }
    for p in node.as_object().into_iter().flat_map(|o| &o.props) {
        let is_typed = match p.name.as_str() {
            "dataRequirement" | "valueDataRequirement" | "valueParameterDefinition" => true,
            "data" => resource != "Consent" && resource != "AuditEvent",
            "input" | "output" => resource == "PlanDefinition",
            "parameter" => resource == "Library",
            _ => false,
        };
        let values = p.value.as_array().unwrap_or(std::slice::from_ref(&p.value));
        for code in values.iter().filter(|_| is_typed).filter_map(|v| v.str_at("type")) {
            let known = enumerations::find("DataRequirement.type", Release::R6).is_some_and(|(_, known)| known.contains(&code));
            if !known && !code.is_empty() && types::successor(code).is_none() {
                return Err(format!("Unknown FHIRTypes code '{code}'"));
            }
        }
        check_types(&p.value, resource)?;
    }
    Ok(())
}

/// The defaults in a map are texts in later versions, and Java converts no others. Nor does it convert some targets.
fn check_map(node: &Node, release: Release) -> Result<(), String> {
    fn check_rule(rule: &Node, release: Release, model: &str) -> Result<(), String> {
        for source in rule.list("source") {
            let names = source.as_object().into_iter().flat_map(|o| &o.props).filter(|p| !tree::is_empty(&p.value));
            let kind = names.filter_map(|p| p.name.trim_start_matches('_').strip_prefix("defaultValue")).next();
            if let Some(kind) = kind.filter(|k| !matches!(*k, "" | "String" | "Code" | "Markdown")) {
                if release == Release::R4 && is_unconverted("R4", true, kind) {
                    return Err(format!("The type {kind} cannot be converted from R4 to RN"));
                }
                let lower = uncapitalize(kind);
                let class = format!("{model}.{kind}{}", if Context::has_primitive(&lower) { "Type" } else { "" });
                let text = format!("{model}.StringType");
                return Err(format!(
                    "class {class} cannot be cast to class {text} ({class} and {text} are in unnamed module of loader 'app')"
                ));
            }
        }
        if release != Release::R4 && rule.list("target").iter().any(|t| tree::has(t, "contextType") && t.str_at("contextType") != Some("variable")) {
            return Err(UNSUPPORTED.into());
        }
        rule.list("rule").iter().try_for_each(|r| check_rule(r, release, model))
    }
    let model = if release == Release::R3 { "org.hl7.fhir.r5.model" } else { "org.hl7.fhir.model.core" };
    node.list("group").iter().flat_map(|g| g.list("rule")).try_for_each(|r| check_rule(r, release, model))
}

/// Whether later versions have the codes of a resource.
fn check_codes(node: &Node, release: Release) -> Result<(), String> {
    let Some(name) = node.str_at("resourceType") else { return Ok(()) };
    // Those before R4 are converted to R5 first.
    let target = if release < Release::R4 { Release::R5 } else { Release::R6 };
    for (first, last, path, coded) in CODED {
        let Some(rest) = path.strip_prefix(name).and_then(|r| r.strip_prefix('.')) else { continue };
        if !(first..=last).contains(&release) {
            continue;
        }
        let Some((kind, known)) = enumerations::find(coded, target) else { continue };
        for code in all_at(node, rest).iter().filter_map(|n| n.primitive_text()).filter(|c| !c.is_empty()) {
            let code = match (code, *kind) {
                ("Any", "FHIRTypes") => "Resource",
                ("Type", "FHIRTypes") if release == Release::R2B => "DataType",
                ("STU3", _) if release == Release::R3 && name == "CapabilityStatement" => "3.0.2",
                _ => code,
            };
            if path == "ImplementationGuide.fhirVersion" && release == Release::R3 {
                // Any version of a release stands for the last one.
                if !version::is_semver_with_wildcards(code) {
                    return Err(format!("Invalid version: '{code}\""));
                }
                if version::maj_min(code).is_some_and(|v| ["1.0", "1.4", "3.0", "4.0", "4.3", "5.0", "6.0"].contains(&&*v)) {
                    continue;
                }
            }
            if !known.contains(&code) {
                return Err(format!("Unknown {kind} code '{code}'"));
            }
        }
    }
    for (first, last, path, class) in NEEDED {
        let Some(rest) = path.strip_prefix(name).and_then(|r| r.strip_prefix('.')) else { continue };
        let (parent, last_step) = rest.rsplit_once('.').unwrap_or(("", rest));
        let parents = if parent.is_empty() { vec![node] } else { all_at(node, parent) };
        let has_none = |p: &&Node| {
            let codes = p.get(last_step).map_or(&[][..], |v| v.as_array().unwrap_or(std::slice::from_ref(v)));
            let extra = p.get(&format!("_{last_step}")).map_or(&[][..], |v| v.as_array().unwrap_or(std::slice::from_ref(v)));
            let is_missing = |i: usize| codes.get(i).and_then(Node::primitive_text).is_none_or(str::is_empty);
            extra.iter().enumerate().any(|(i, e)| is_missing(i) && !tree::is_empty(e))
        };
        if (first..=last).contains(&release) && parents.iter().any(has_none) {
            return Err(format!(
                "Cannot invoke \"org.hl7.fhir.{class}.ordinal()\" because the return value of \"org.hl7.fhir.{}.model.Enumeration.getValue()\" is null",
                class.split('.').next().unwrap_or_default()
            ));
        }
    }
    let is_extensible_unknown = |n: &Node| n.get("extensible").is_none() && n.get("_extensible").is_some_and(|e| !tree::is_empty(e));
    if name == "ValueSet" && release == Release::R3 && is_extensible_unknown(node) {
        let value = "org.hl7.fhir.dstu3.model.BooleanType.getValue()";
        return Err(format!("Cannot invoke \"java.lang.Boolean.booleanValue()\" because the return value of \"{value}\" is null"));
    }
    if matches!(release, Release::R4 | Release::R4B) {
        // Java looks for one extension of a guide by its address.
        let extensions = node.get("definition").map_or(&[][..], |d| d.list("extension"));
        if name == "ImplementationGuide" && extensions.iter().any(|e| e.str_at("url").is_none()) {
            let url = format!("org.hl7.fhir.{}.model.Extension.getUrl()", if release == Release::R4 { "r4" } else { "r4b" });
            return Err(format!("Cannot invoke \"String.equals(Object)\" because the return value of \"{url}\" is null"));
        }
        check_types(node, name)?;
    }
    if name == "StructureMap" && (Release::R3..=Release::R4B).contains(&release) {
        check_map(node, release)?;
    }
    Ok(())
}

/// Converts a resource written for `version`, which was JSON or is content that Java writes as JSON first.
pub fn to_current(mut node: Node, version: &str) -> Result<Node, String> {
    if Release::of(version).is_some_and(|r| r <= Release::R3) {
        without_exponents(&mut node);
    }
    definition_to_current(node, version)
}

/// Up to STU3 Java writes the numbers of JSON in full, and has no exponents then.
fn without_exponents(node: &mut Node) {
    rewrite_numbers(node, &plain_number);
}

/// Writes numbers with an exponent as `BigDecimal.toString` does it.
pub(crate) fn with_java_exponents(node: &mut Node) {
    rewrite_numbers(node, &|n| n.contains(['e', 'E']).then(|| BigDecimal::parse(n))?.map(|n| n.to_string()));
}

fn rewrite_numbers(node: &mut Node, rewrite: &dyn Fn(&str) -> Option<String>) {
    match &mut node.kind {
        Kind::Object(o) => o.props.iter_mut().for_each(|p| rewrite_numbers(&mut p.value, rewrite)),
        Kind::Array(a) => a.items.iter_mut().for_each(|i| rewrite_numbers(i, rewrite)),
        Kind::Number(n) => {
            if let Some(new) = rewrite(n) {
                *n = new;
            }
        }
        _ => {}
    }
}

/// A number with an exponent as `BigDecimal.toPlainString` writes it.
pub(crate) fn plain_number(text: &str) -> Option<String> {
    let exponent = text.split(['e', 'E']).nth(1)?;
    // One that is out of all proportion stays.
    let is_small = exponent.trim_start_matches(['+', '-']).trim_start_matches('0').len() <= 5;
    BigDecimal::parse(text).filter(|_| is_small).map(|n| n.to_plain_string())
}

/// Converts a definition that is as Java's parser for `version` read it.
pub(crate) fn definition_to_current(mut node: Node, version: &str) -> Result<Node, String> {
    let release =
        Release::of(version).ok_or_else(|| format!("Unsupported FHIR version {version}"))?;
    if release != Release::R6 {
        drop_empty(&mut node);
    }
    remove_unknown_values(&mut node, release);
    check_convertible(&node, release)?;
    convert(&mut node, release)?;
    Ok(node)
}

/// A DataElement, which there is up to STU3, becomes the definition of a type.
fn data_element(node: &mut Node, release: Release) -> Result<(), String> {
    if tree::has(node, "url") && release != Release::R2B {
        let model = if release == Release::R3 { "dstu3" } else { "dstu2" };
        let source = format!("org.hl7.fhir.{model}.model.DataElement.getUrl()");
        let missing = || format!("Cannot invoke \"String.replace(java.lang.CharSequence, java.lang.CharSequence)\" because the return value of \"{source}\" is null");
        let url = node.str_at("url").ok_or_else(missing)?.replace("/DataElement/", "/StructureDefinition/de-");
        tree::remove_element(node, "url");
        tree::set_text(node, "url", &url);
    }
    for name in ["stringency", "topic", "specimen"] {
        tree::remove_element(node, name);
    }
    if let Some(elements) = tree::remove(node, "element") {
        let mut snapshot = tree::object();
        tree::set(&mut snapshot, "element", elements);
        tree::set(node, "snapshot", snapshot);
    }
    tree::set_text(node, "resourceType", "StructureDefinition");
    elements::structure_definition(node, release)?;
    tree::set_text(node, "kind", "complex-type");
    tree::set(node, "abstract", tree::boolean(false));
    if let Some(name) = node.str_at("name").map(str::to_string) {
        tree::set_text(node, "type", &name);
    }
    tree::set_text(node, "baseDefinition", "http://hl7.org/fhir/StructureDefinition/Element");
    tree::set_text(node, "derivation", "specialization");
    Ok(())
}

/// Removes elements without content, and empty texts. In lists they stay, as elements without a value.
fn drop_empty(node: &mut Node) {
    match &mut node.kind {
        Kind::Object(o) => {
            o.props.retain(|p| match p.value.kind {
                Kind::Object(_) => !tree::is_empty(&p.value),
                _ => p.value.as_str() != Some(""),
            });
            o.props.iter_mut().for_each(|p| drop_empty(&mut p.value));
        }
        Kind::Array(a) => {
            for item in &mut a.items {
                match item.as_str() {
                    Some("") => item.kind = Kind::Null,
                    _ => drop_empty(item),
                }
            }
        }
        _ => {}
    }
}

fn convert(node: &mut Node, release: Release) -> Result<(), String> {
    if release == Release::R6 {
        return Ok(());
    }
    if node.str_at("resourceType") == Some("Conformance") {
        tree::set_text(node, "resourceType", "CapabilityStatement");
    }
    remove_unknown_values(node, release);
    if release <= Release::R3 {
        state_canonicals(node);
    }
    if release <= Release::R2B {
        remove_comments(node);
    }
    if release == Release::R2B {
        // The 2016 list of contact systems ended with `other`.
        each(node, "contact", |c| {
            each(c, "telecom", |t| {
                if t.str_at("system") == Some("other") {
                    tree::set_text(t, "system", "url");
                }
            });
        });
    }
    // Java converts what is older than R4 to R5 first.
    if release == Release::R5 || release <= Release::R3 {
        forget_quantities(node);
    }
    if node.get("contained").is_some() {
        for resource in tree::list_mut(node, "contained") {
            convert(resource, release)?;
        }
    }
    match node.str_at("resourceType") {
        Some("StructureDefinition") => elements::structure_definition(node, release)?,
        Some("DataElement") if release <= Release::R3 => data_element(node, release)?,
        Some("ValueSet") => resources::value_set(node, release),
        Some("CodeSystem") => resources::code_system(node, release),
        Some("ConceptMap") => resources::concept_map(node, release),
        Some("Questionnaire") => {
            resources::check_answers(node)?;
            resources::questionnaire(node, release);
        }
        Some("Measure") => resources::measure(node, release),
        Some("SearchParameter") => resources::search_parameter(node, release),
        Some("OperationDefinition") => resources::operation_definition(node, release),
        Some("StructureMap") => resources::structure_map(node, release),
        Some("CapabilityStatement") => resources::capability_statement(node, release),
        Some("ImplementationGuide") => resources::implementation_guide(node, release),
        Some("NamingSystem") => resources::naming_system(node, release),
        Some("Basic") => resources::basic(node, release),
        Some("Library") => types::library(node, release),
        // Java leaves these out for R4B alone.
        Some("GraphDefinition") if release == Release::R4B => ["start", "profile", "link"].iter().for_each(|n| {
            tree::remove(node, n);
            tree::remove(node, &format!("_{n}"));
        }),
        _ => {}
    }
    if release >= Release::R4 {
        let url = "http://hl7.org/fhir/5.0/StructureDefinition/extension-CanonicalResource.versionAlgorithm";
        promote_choice(node, url, "versionAlgorithm");
    }
    Ok(())
}

/// Java's conversion from R5 only keeps the id and extensions of these kinds of quantity, in elements like `fixed[x]` and
/// in extensions.
fn forget_quantities(node: &mut Node) {
    const KINDS: [&str; 4] = ["Duration", "Age", "Count", "Distance"];
    let is_quantity = |p: &Property| matches!(p.value.kind, Kind::Object(_)) && !p.name.starts_with('_') && KINDS.iter().any(|k| p.name.ends_with(k));
    match &mut node.kind {
        Kind::Object(o) => {
            for p in &mut o.props {
                if is_quantity(p) {
                    for part in ["value", "comparator", "unit", "system", "code"] {
                        tree::remove(&mut p.value, part);
                        tree::remove(&mut p.value, &format!("_{part}"));
                    }
                } else {
                    forget_quantities(&mut p.value);
                }
            }
            o.props.retain(|p| !is_quantity(p) || !tree::is_empty(&p.value));
        }
        Kind::Array(a) => a.items.iter_mut().for_each(forget_quantities),
        _ => {}
    }
}

/// Extensions of `StructureDefinition`s and others that refer to definitions, which are canonical
/// from R4 and were references before.
const CANONICAL_EXTENSIONS: [&str; 17] = [
    "11179-permitted-value-conceptmap",
    "11179-permitted-value-valueset",
    "codesystem-map",
    "cqif-library",
    "elementdefinition-allowedUnits",
    "elementdefinition-inheritedExtensibleValueSet",
    "elementdefinition-maxValueSet",
    "elementdefinition-minValueSet",
    "event-instantiatesCanonical",
    "questionnaire-allowedProfile",
    "questionnaire-deMap",
    "questionnaire-sourceStructureMap",
    "questionnaire-targetStructureMap",
    "questionnaire-unit-valueSet",
    "valueset-map",
    "valueset-supplement",
    "valueset-system",
];

/// Turns references in such extensions, at any depth, into canonicals.
fn state_canonicals(node: &mut Node) {
    let is_canonical = |n: &Node| {
        let name = n.str_at("url").and_then(|u| u.strip_prefix("http://hl7.org/fhir/StructureDefinition/"));
        n.get("valueReference").is_some() && name.is_some_and(|n| CANONICAL_EXTENSIONS.contains(&n))
    };
    if is_canonical(node) {
        let mut reference = tree::remove(node, "valueReference").expect("a reference");
        if let Some(target) = tree::remove(&mut reference, "reference") {
            tree::set(node, "valueCanonical", target);
        }
        tree::remove(&mut reference, "display");
        if !tree::is_empty(&reference) {
            tree::set(node, "_valueCanonical", reference);
        }
    }
    match &mut node.kind {
        Kind::Object(o) => o.props.iter_mut().for_each(|p| state_canonicals(&mut p.value)),
        Kind::Array(a) => a.items.iter_mut().for_each(state_canonicals),
        _ => {}
    }
}

/// Removes the values of extensions whose types this version of FHIR does not have, which its typed parser does not see.
fn remove_unknown_values(node: &mut Node, release: Release) {
    match &mut node.kind {
        Kind::Object(o) => o.props.iter_mut().for_each(|p| {
            if matches!(p.name.as_ref(), "extension" | "modifierExtension") {
                let extensions = match &mut p.value.kind {
                    Kind::Array(a) => a.items.as_mut_slice(),
                    _ => &mut [],
                };
                for extension in extensions {
                    if let Kind::Object(e) = &mut extension.kind {
                        let kind = |name: &str| name.trim_start_matches('_').strip_prefix("value").map(|t| choices::rank(t, release));
                        e.props.retain(|p| kind(&p.name) != Some(usize::MAX));
                    }
                }
            }
            remove_unknown_values(&mut p.value, release);
        }),
        Kind::Array(a) => a.items.iter_mut().for_each(|n| remove_unknown_values(n, release)),
        _ => {}
    }
}

/// JSON had comments as a property at first.
fn remove_comments(node: &mut Node) {
    tree::remove(node, "fhir_comments");
    match &mut node.kind {
        Kind::Object(o) => o.props.iter_mut().for_each(|p| remove_comments(&mut p.value)),
        Kind::Array(a) => a.items.iter_mut().for_each(remove_comments),
        _ => {}
    }
}

/// Turns extensions that stand for an element of a later version into that element.
fn promote(node: &mut Node, url: &str, name: &str, repeats: bool) {
    let found = take_extensions(node, url);
    if found.is_empty() {
        return;
    }
    let mut primitives = tree::primitives(node, name);
    for ext in &found {
        let Some(value) = tree::choice(ext, "value") else { continue };
        if value.is_primitive() {
            let item =
                tree::Primitive { value: value.value.cloned(), extra: value.extra.cloned() };
            if !repeats {
                primitives.clear();
            }
            primitives.push(item);
        } else if let Some(v) = value.value {
            match repeats {
                true => tree::list_mut(node, name).push(v.clone()),
                false => tree::set(node, name, v.clone()),
            }
        }
    }
    match (repeats, primitives.pop()) {
        (_, None) => {}
        (true, Some(last)) => {
            primitives.push(last);
            tree::set_primitives(node, name, primitives);
        }
        (false, Some(only)) => set_primitive(node, name, only),
    }
}

/// As `promote`, for an element with a choice of types.
fn promote_choice(node: &mut Node, url: &str, name: &str) {
    for ext in take_extensions(node, url) {
        let Some(value) = tree::choice(&ext, "value") else { continue };
        let property = format!("{name}{}", &value.property["value".len()..]);
        let item = tree::Primitive { value: value.value.cloned(), extra: value.extra.cloned() };
        tree::remove_choice(node, name);
        set_primitive(node, &property, item);
    }
}

fn set_primitive(node: &mut Node, name: &str, item: tree::Primitive) {
    tree::remove_element(node, name);
    if let Some(v) = item.value {
        tree::set(node, name, v);
    }
    if let Some(e) = item.extra {
        tree::set(node, &format!("_{name}"), e);
    }
}

/// Removes and returns the extensions with a URL.
fn take_extensions(node: &mut Node, url: &str) -> Vec<Node> {
    if !tree::has_extension(node, url) {
        return Vec::new();
    }
    let found = node.list("extension").iter().filter(|e| e.str_at("url") == Some(url));
    let found: Vec<Node> = found.cloned().collect();
    tree::remove_extensions(node, |u| u == url);
    found
}

/// Applies a function to each item of a list, if there is one.
fn each(node: &mut Node, name: &str, mut f: impl FnMut(&mut Node)) {
    if node.get(name).is_some() {
        tree::list_mut(node, name).iter_mut().for_each(&mut f);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn types_that_are_gone_are_replaced_in_libraries() {
        let library = r#"{"resourceType":"Library","parameter":[{"use":"out","type":"Any"}],"dataRequirement":[{"type":"Media"},{"type":"Patient"}]}"#;
        let convert = |version: &str| to_current(crate::json::parse(library).unwrap(), version).unwrap();
        for version in ["4.0.1", "4.3.0"] {
            let node = convert(version);
            let kept = |list: &str, i: usize| {
                let n = &node.list(list)[i];
                let old = n.get("_type").map(|e| e.list("extension")[0].str_at("valueCode").unwrap());
                (n.str_at("type").unwrap().to_string(), old.map(str::to_string))
            };
            assert_eq!(kept("parameter", 0), ("Resource".into(), Some("Any".into())));
            assert_eq!(kept("dataRequirement", 0), ("DocumentReference".into(), Some("Media".into())));
            assert_eq!(kept("dataRequirement", 1), ("Patient".into(), None));
        }
        assert_eq!(convert("5.0.0").list("dataRequirement")[0].str_at("type"), Some("Media"));
    }

    #[test]
    fn some_contained_resources_cannot_be_converted() {
        let with = |name: &str, version: &str| {
            let r = format!(r#"{{"resourceType":"StructureDefinition","contained":[{{"resourceType":"{name}"}}]}}"#);
            to_current(crate::json::parse(&r).unwrap(), version).map(drop)
        };
        let extended = r#"{"resourceType":"Patient","extension":[{"url":"x","valueCanonical":"y"}]}"#;
        let converted = |version: &str| to_current(crate::json::parse(extended).unwrap(), version).unwrap().to_string();
        assert!(converted("4.0.1").contains("valueCanonical") && !converted("3.0.2").contains("valueCanonical"));
        let lasting = r#"{"resourceType":"Questionnaire","extension":[{"url":"x","valueDuration":{"value":1,"code":"wk"}}]}"#;
        let kept = |version: &str| to_current(crate::json::parse(lasting).unwrap(), version).unwrap().to_string().contains("valueDuration");
        assert_eq!(["3.0.2", "4.0.1", "5.0.0"].map(kept), [false, true, false]);
        let refused = "The resource SubstanceSpecification cannot be converted from R4 to RN".to_string();
        assert_eq!(with("SubstanceSpecification", "4.0.1"), Err(refused));
        assert_eq!(with("Patient", "4.0.1"), Ok(()));
        let fixed = |kind: &str, version: &str| {
            let r = format!(r#"{{"resourceType":"StructureDefinition","differential":{{"element":[{{"fixed{kind}":{{"id":"x"}}}}]}}}}"#);
            to_current(crate::json::parse(&r).unwrap(), version).map(drop)
        };
        assert_eq!(fixed("CodeableReference", "5.0.0"), Err("The type CodeableReference cannot be converted from R5 to RN".into()));
        assert_eq!(fixed("Period", "4.0.1"), Ok(()));
        assert_eq!(with("List", "5.0.0"), Ok(()));
        assert!(with("Basic", "5.0.0").is_err() && with("Basic", "3.0.2").is_err() && with("Basic", "6.0.0").is_ok());
    }
    #[test]
    fn empty_texts_in_lists_have_no_value_after_a_conversion() {
        let source = r#"{"resourceType":"StructureDefinition","name":"","contextInvariant":["","a"]}"#;
        let converted = |version: &str| {
            let node = to_current(json::parse(source).unwrap(), version).unwrap();
            assert!(node.get("name").is_none());
            node.list("contextInvariant").iter().map(|n| n.as_str().map(str::to_string)).collect::<Vec<_>>()
        };
        let a = Some("a".to_string());
        for version in ["3.0.2", "4.0.1", "4.3.0", "5.0.0"] {
            assert_eq!(converted(version), [None, a.clone()], "{version}");
        }
    }

    #[test]
    fn some_definitions_cannot_be_converted() {
        let convert = |name: &str, version: &str| {
            let r = format!(r#"{{"resourceType":"{name}","url":"http://example.org/x"}}"#);
            to_current(crate::json::parse(&r).unwrap(), version).map(drop)
        };
        let refused = "The resource SubscriptionTopic cannot be converted from R4B to RN".to_string();
        assert_eq!(convert("SubscriptionTopic", "4.3.0"), Err(refused));
        assert!(convert("Evidence", "5.0.0").is_err() && convert("Evidence", "4.0.1").is_ok());
        assert!(convert("SubscriptionTopic", "5.0.0").is_ok());
        assert!(convert("TestPlan", "5.0.0").is_err() && convert("TestScript", "4.3.0").is_ok());
    }

    #[test]
    fn a_graph_of_r4b_loses_where_it_starts() {
        let start = |version: &str| {
            let r = r#"{"resourceType":"GraphDefinition","url":"http://example.org/x","start":"Patient"}"#;
            to_current(crate::json::parse(r).unwrap(), version).unwrap().str_at("start").map(str::to_string)
        };
        assert_eq!([start("4.0.1"), start("4.3.0")], [Some("Patient".to_string()), None]);
    }

    #[test]
    fn maps_with_targets_by_type_cannot_be_converted() {
        let sd = |kind: &str| {
            let map = format!(r#"{{"resourceType":"StructureMap","group":[{{"rule":[{{"rule":[{{"target":[{{"contextType":"{kind}"}}]}}]}}]}}]}}"#);
            to_current(crate::json::parse(&format!(r#"{{"resourceType":"StructureDefinition","contained":[{map}]}}"#)).unwrap(), "3.0.2").map(drop)
        };
        assert_eq!(sd("variable"), Ok(()));
        assert!(sd("type").is_err());
        assert_eq!(sd(""), Ok(()));
        // An id alone counts as a kind that is not "variable".
        assert!(sd(r#"","_contextType":{"id":"a"},"variable":"v"#).is_err());
    }

    #[test]
    fn a_data_element_defines_a_type() {
        let source = r#"{"resourceType":"DataElement","url":"http://x/DataElement/a","name":"A","stringency":"comparable","element":[{"path":"A"}]}"#;
        let sd = to_current(crate::json::parse(source).unwrap(), "3.0.2").unwrap();
        let shown = |name: &str| sd.str_at(name).unwrap_or_default().to_string();
        assert_eq!(shown("resourceType") + " " + &shown("url"), "StructureDefinition http://x/StructureDefinition/de-a");
        assert_eq!(shown("type") + " " + &shown("kind") + " " + &shown("derivation"), "A complex-type specialization");
        assert!(sd.get("snapshot").is_some_and(|s| s.list("element").len() == 1) && sd.get("stringency").is_none());
        assert!(to_current(crate::json::parse(&source.replace(r#""url":"http://x/DataElement/a""#, r#""_url":{"id":"u"}"#)).unwrap(), "3.0.2").is_err());
    }

    #[test]
    fn numbers_are_written_in_full_up_to_stu3() {
        let source = r#"{"resourceType":"StructureDefinition","differential":{"element":[{"path":"A","fixedDecimal":1.20e2}]}}"#;
        let has = |version: &str, number: &str| to_current(crate::json::parse(source).unwrap(), version).unwrap().to_string().contains(number);
        assert!(has("3.0.2", ":120") && has("4.0.1", "1.20e2"));
        assert_eq!(plain_number("12.5"), None);
        assert_eq!(plain_number("5e-3").as_deref(), Some("0.005"));
        assert_eq!(plain_number("1e999999999"), None);
    }
}
