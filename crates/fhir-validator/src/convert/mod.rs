//! Converts definitions from any FHIR version to the R6 shape, as Java's `conv10_50` ... `conv50_N`
//! classes do when a definition is loaded. Differences that validation cannot see are left alone.

mod back;
mod back_r3;
mod back_types;
pub mod choices;
mod elements;
mod fixes;
mod known;
mod old;
mod resources;
mod restored;
mod steps;
mod table;
mod types;
pub mod xml;

use crate::context::Context;
use crate::enumerations;
use crate::fhirpath::decimal::BigDecimal;
use crate::fhirpath::text::uncapitalize;
use crate::json::{self, Kind, Node, Property};
use crate::tree;
use crate::version;
use table::Known;
use std::collections::HashSet;
use std::sync::OnceLock;

pub use back::to_r4;
pub use back_r3::to_r3;
pub use known::{keep_known, Found};
pub(crate) use known::{Expected, Object};
pub use elements::fix_2016_structure;
pub use fixes::{fix_installed, fix_loaded, fix_registered, split_code_system};
pub use resources::inline_code_system;
pub use steps::{event_in, moments_in};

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
    /// The release that a version belongs to, or was on the way to.
    pub fn of(version: &str) -> Option<Release> {
        Some(match version::maj_min(version).as_deref()? {
            "1.0" => Release::R2,
            "1.4" => Release::R2B,
            "3.0" => Release::R3,
            "4.0" | "3.2" | "3.3" | "3.5" => Release::R4,
            "4.1" | "4.3" => Release::R4B,
            "5.0" | "4.5" => Release::R5,
            "6.0" => Release::R6,
            _ => return None,
        })
    }

    /// The package that Java validates the whole release with, as `id#version`.
    pub fn core_package(self) -> &'static str {
        match self {
            Release::R2 => "hl7.fhir.r2.core#1.0.2",
            Release::R2B => "hl7.fhir.r2b.core#1.4.0",
            Release::R3 => "hl7.fhir.r3.core#3.0.2",
            Release::R4 => "hl7.fhir.r4.core#4.0.1",
            Release::R4B => "hl7.fhir.r4b.core#4.3.0",
            Release::R5 => "hl7.fhir.r5.core#5.0.0",
            Release::R6 => "hl7.fhir.r6.core#6.0.0-snapshot1",
        }
    }
}

/// The types that Java's converters refuse, by version, from `tools/unconverted.py`.
static UNCONVERTED: &str = include_str!("../../resources/unconverted.txt");

/// The conversions that Java makes one after the other. What is older than R4 goes through R5.
fn steps(release: Release) -> &'static [(&'static str, &'static str)] {
    match release {
        Release::R2 => &[("R2", "R5"), ("R5", "RN")],
        Release::R2B => &[("R2B", "R5"), ("R5", "RN")],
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

const NO_INPUT: &str = "ConversionFactory received null input. Conversion advisor set to failFastOnNullInput.";
/// The text of the only failure to convert that is an `Error` in Java, which most of its code does not catch.
pub const UNSUPPORTED: &str = "This conversion is not supported. Consult code maintainers";

/// Whether Java can convert a resource. Each of its conversions looks at what is contained first.
pub(crate) fn check_convertible(node: &Node, release: Release) -> Result<(), String> {
    fn check(node: &Node, step: &(&str, &str), release: Option<Release>, of: Release) -> Result<(), String> {
        let Some(name) = node.str_at("resourceType") else { return Ok(()) };
        let (from, to) = step;
        let checked = Checked { from, to, release: of, resource: name };
        if is_unconverted(from, false, name) {
            return Err(format!("The resource {name} cannot be converted from {from} to {to}"));
        }
        // Java makes an empty one of a consent, and of the other one parameters, which contain nothing.
        if matches!(name, "Consent" | "ExpansionProfile") && of == Release::R3 {
            return Ok(());
        }
        if let Some(release) = release.filter(|r| name == "DataElement" && *r <= Release::R3) {
            data_element(&mut node.clone(), release)?;
        }
        let root = Known::of(of, name);
        node.list("contained").iter().chain(inner_resources(node).into_iter().filter(|r| !is_blank(r))).try_for_each(|c| check(c, step, release, of))?;
        node.as_object().into_iter().flat_map(|o| &o.props).filter(|p| p.name != "contained").try_for_each(|p| match steps::half(of, name, &p.name) {
            Some(part) => {
                let entries = p.value.as_array().unwrap_or_default();
                let parts = entries.iter().filter_map(Node::as_object).flat_map(|o| &o.props).filter(|q| q.name == part);
                parts.into_iter().try_for_each(|q| checked.check_values(q, root.inner(&p.name)))
            }
            None => checked.check_values(p, root),
        })?;
        if let Some(id) = node.get("_id").filter(|_| node.get("id").is_some()) {
            id.get("extension").map_or(Ok(()), |e| checked.check_extensions(e, Known::of(of, "id")))?;
        }
        release.map_or(Ok(()), |r| check_codes(node, r))
    }
    steps(release).iter().enumerate().try_for_each(|(i, step)| check(node, step, Some(release).filter(|_| i == 0), release))
}

/// The resources that a set of parameters or a bundle has outside `contained`.
fn inner_resources(node: &Node) -> Vec<&Node> {
    fn add<'n>(node: &'n Node, found: &mut Vec<&'n Node>) {
        for p in node.as_object().into_iter().flat_map(|o| &o.props).filter(|p| p.name != "contained") {
            for value in p.value.as_array().unwrap_or(std::slice::from_ref(&p.value)) {
                if value.str_at("resourceType").is_some() { found.push(value) } else { add(value, found) }
            }
        }
    }
    let mut found = Vec::new();
    if matches!(node.str_at("resourceType"), Some("Bundle" | "Parameters")) {
        add(node, &mut found);
    }
    found
}

/// Puts others in place of the resources that `inner_resources` finds.
fn replace_inner(node: &mut Node, others: &mut impl Iterator<Item = Node>) {
    match &mut node.kind {
        Kind::Object(o) => {
            for p in o.props.iter_mut().filter(|p| p.name != "contained") {
                if p.value.str_at("resourceType").is_some() {
                    others.next().into_iter().for_each(|other| p.value = other);
                } else {
                    replace_inner(&mut p.value, others);
                }
            }
        }
        Kind::Array(a) => a.items.iter_mut().for_each(|n| replace_inner(n, others)),
        _ => {}
    }
}

/// A resource with nothing but its type.
fn is_blank(resource: &Node) -> bool {
    resource.as_object().is_some_and(|o| !o.props.is_empty() && o.props.iter().all(|p| p.name == "resourceType"))
}

/// Java does not write them.
fn drop_blank(node: &mut Node) {
    match &mut node.kind {
        Kind::Object(o) => {
            o.props.retain(|p| !is_blank(&p.value));
            o.props.iter_mut().filter(|p| p.name != "contained").for_each(|p| drop_blank(&mut p.value));
        }
        Kind::Array(a) => a.items.iter_mut().for_each(drop_blank),
        _ => {}
    }
}

/// What `check_values` needs to know: the conversion and the version of the resource.
struct Checked<'c> {
    from: &'c str,
    to: &'c str,
    release: Release,
    resource: &'c str,
}

impl Checked<'_> {
    /// Whether Java can convert the values of all extensions and elements in a property of an object. What the converter
    /// drops it does not read.
    fn check_values(&self, p: &json::Property, parent: Known) -> Result<(), String> {
        if p.name == "_id" {
            return Ok(());
        }
        if p.name == "extension" {
            return self.check_extensions(&p.value, parent);
        }
        if p.name == "modifierExtension" {
            return self.check_modifiers(&p.value, parent);
        }
        let is_scalar = !matches!(p.value.kind, Kind::Object(_) | Kind::Array(_));
        if is_scalar && matches!(self.check_type(p), Ok(None)) {
            return Ok(());
        }
        self.check_fits(p, false)?;
        let known = parent.inner(tree::plain(&p.name));
        let items = p.value.as_array().unwrap_or(std::slice::from_ref(&p.value));
        let described = known.described(self.release);
        let kind = if described.is_some() { self.check_type(p)?.map(|k| Known::of(self.release, k)).filter(|k| k.is_any()) } else { None };
        let described = kind.or(described);
        if known.is_read() {
            let holder = described.unwrap_or(known);
            items.iter().filter_map(|i| i.get("extension")).try_for_each(|e| self.check_extensions(e, holder))?;
            items.iter().filter_map(|i| i.get("modifierExtension")).try_for_each(|e| self.check_modifiers(e, holder))?;
        }
        if p.name.starts_with('_') {
            return Ok(());
        }
        let Some(place) = described else { return Ok(()) };
        self.check_types(&p.name, items)?;
        items.iter().filter_map(Node::as_object).flat_map(|o| &o.props).filter(|p| !is_extension(&p.name)).try_for_each(|p| self.check_values(p, place))
    }

    /// Whether Java's model has the types that data requirements and parameters name. It stops at the type `List` of R3.
    fn check_types(&self, name: &str, items: &[Node]) -> Result<(), String> {
        let is_typed = match name {
            "dataRequirement" => true,
            "input" | "output" => self.resource == "PlanDefinition",
            _ if name.ends_with("DataRequirement") => true,
            _ if self.release == Release::R3 => name == "eventData",
            "data" => !matches!(self.resource, "Consent" | "AuditEvent"),
            "parameter" => self.resource == "Library",
            _ => name.ends_with("ParameterDefinition"),
        };
        let is_unknown = |code: &str, later: &str| match self.release {
            Release::R3 => code == "List",
            Release::R4 | Release::R4B => {
                let known = enumerations::find("DataRequirement.type", Release::R6).is_some_and(|(_, known)| known.contains(&code));
                !known && !code.is_empty() && (later == code || later == "DeviceUsage")
            }
            _ => false,
        };
        for code in items.iter().filter(|_| is_typed).filter_map(|v| v.str_at("type")) {
            let later = if code == "List" { "ListResource" } else { types::successor(code).unwrap_or(code) };
            if is_unknown(code, later) {
                return Err(format!("Unknown FHIRTypes code '{later}'"));
            }
        }
        Ok(())
    }

    /// Types that elements of any type cannot have where Java puts the value: in the model of R5, and for R4 in an extension for it.
    fn check_fits(&self, p: &json::Property, is_in_extension: bool) -> Result<(), String> {
        let refused: &[&str] = match self.from {
            "R3" => &["Contributor"],
            "R4" => &["Extension", "Narrative", "ProductShelfLife"],
            _ => return Ok(()),
        };
        let found = ["defaultValue", "fixed", "pattern", "value"].iter().find_map(|n| Some((*n, p.name.strip_prefix(n).filter(|k| refused.contains(k))?)));
        let Some((name, kind)) = found.filter(|_| (is_in_extension || self.resource == "StructureDefinition") && !tree::is_empty(&p.value)) else { return Ok(()) };
        let path = match name {
            _ if is_in_extension || self.from == "R4" => "Extension.value".to_string(),
            "value" => "ElementDefinition.example.value".to_string(),
            name => format!("ElementDefinition.{name}"),
        };
        Err(format!("Not the right type for {path}[x]: {kind}"))
    }

    /// The type that the name of an element of any type says, if Java can convert it.
    fn check_type<'p>(&self, p: &'p json::Property) -> Result<Option<&'p str>, String> {
        // From R4, it keeps what later versions have no type for in an extension.
        if self.from == "R4" {
            return Ok(None);
        }
        const CHOICES: [&str; 8] = ["address", "value", "defaultValue", "fixed", "pattern", "example", "minValue", "maxValue"];
        let kind = CHOICES.iter().filter_map(|c| p.name.strip_prefix(c)).find(|t| t.starts_with(char::is_uppercase));
        let Some(kind) = kind.filter(|_| !tree::is_empty(&p.value)) else { return Ok(None) };
        let kind = if kind == "Integer64" { "integer64" } else { kind };
        match is_unconverted(self.from, true, kind) {
            true => Err(format!("The type {kind} cannot be converted from {} to {}", self.from, self.to)),
            false => Ok(Some(kind)),
        }
    }

    fn check_modifiers(&self, extensions: &Node, holder: Known) -> Result<(), String> {
        if holder.inner("modifierExtension").is_read() { self.check_extensions(extensions, holder) } else { Ok(()) }
    }

    /// The same for the extensions of an element. One that becomes an element is not converted as such.
    fn check_extensions(&self, extensions: &Node, holder: Known) -> Result<(), String> {
        let is_restored = |e: &&Node| self.from == "R5" && holder.is_restored(e);
        let items = extensions.as_array().unwrap_or(std::slice::from_ref(extensions));
        let of_extension = Known::of(self.release, "Extension");
        items.iter().filter(|e| !is_restored(e)).filter_map(Node::as_object).flat_map(|o| &o.props).try_for_each(|p| match p.name.as_str() {
            "_id" => Ok(()),
            "extension" => self.check_extensions(&p.value, of_extension),
            _ => self.check_fits(p, true).and_then(|()| self.check_values(p, of_extension)),
        })
    }
}

fn is_extension(name: &str) -> bool {
    matches!(name, "extension" | "modifierExtension")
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
    (Release::R3, Release::R3, "Library.parameter.type", "ParameterDefinition.type"),
    (Release::R2, Release::R3, "CapabilityStatement.fhirVersion", "StructureDefinition.fhirVersion"),
    (Release::R2, Release::R2B, "Conformance.fhirVersion", "StructureDefinition.fhirVersion"),
    (Release::R2, Release::R3, "Bundle.link.relation", "Bundle.link.relation"),
    (Release::R2, Release::R3, "Bundle.entry.link.relation", "Bundle.link.relation"),
    (Release::R4, Release::R4B, "Bundle.link.relation", "Bundle.link.relation"),
    (Release::R4, Release::R4B, "Bundle.entry.link.relation", "Bundle.link.relation"),
    (Release::R4, Release::R4B, "CapabilityStatement.patchFormat", "CapabilityStatement.patchFormat"),
    (Release::R2, Release::R2B, "ImplementationGuide.fhirVersion", "StructureDefinition.fhirVersion"),
    (Release::R3, Release::R3, "ImplementationGuide.fhirVersion", "StructureDefinition.fhirVersion"),
    (Release::R2, Release::R3, "StructureDefinition.fhirVersion", "StructureDefinition.fhirVersion"),
];

/// Elements with a code that has to be there for Java to convert them, if there is anything else: the versions, where they
/// are, and the class of the code.
const NEEDED: [(&str, &str); 3] = [
    ("CapabilityStatement.rest.resource.interaction.code", "r5.model.CapabilityStatement$TypeRestfulInteraction"),
    ("ActorDefinition.type", "r5.model.Enumerations$ExampleScenarioActorType"),
    ("ExampleScenario.actor.type", "r5.model.Enumerations$ExampleScenarioActorType"),
];

/// Everything that is at a path below a node. A parameter may have parts, and these too: they come right after it.
fn all_at<'n>(node: &'n Node, path: &str) -> Vec<&'n Node> {
    fn add<'n>(node: &'n Node, step: &str, found: &mut Vec<&'n Node>) {
        for value in node.get(step).map_or(&[][..], |v| v.as_array().unwrap_or(std::slice::from_ref(v))) {
            found.push(value);
            if matches!(step, "parameter" | "part") {
                add(value, "part", found);
            }
        }
    }
    path.split('.').fold(vec![node], |nodes, step| {
        let mut found = Vec::new();
        nodes.into_iter().for_each(|n| add(n, step, &mut found));
        found
    })
}

/// The defaults in a map are texts in later versions, and Java converts no others. Nor does it convert some targets.
fn check_map(node: &Node, release: Release) -> Result<(), String> {
    fn check_rule(rule: &Node, release: Release, model: &str) -> Result<(), String> {
        for source in rule.list("source") {
            // Of a text that is no base 64 nothing is read.
            let is_bytes = |p: &Property| p.name != "defaultValueBase64Binary" || p.value.as_str().is_none_or(|t| !crate::fhirpath::text::renew_base64(t).is_empty());
            let names = source.as_object().into_iter().flat_map(|o| &o.props).filter(|p| !tree::is_empty(&p.value) && is_bytes(p));
            let kind = names.filter_map(|p| tree::plain(&p.name).strip_prefix("defaultValue")).next();
            if let Some(kind) = kind.filter(|k| !matches!(*k, "" | "String" | "Code" | "Markdown")) {
                if release == Release::R4 && is_unconverted("R4", true, kind) {
                    return Err(format!("The type {kind} cannot be converted from R4 to RN"));
                }
                let lower = uncapitalize(kind);
                let class = format!("{model}.{kind}{}", if Context::has_primitive(&lower) { "Type" } else { "" });
                let text = format!("{model}.StringType");
                return Err(crate::message::cast_error(&class, &text));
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
    for (path, class) in NEEDED.into_iter().filter(|_| release == Release::R5) {
        let Some(rest) = path.strip_prefix(name).and_then(|r| r.strip_prefix('.')) else { continue };
        let (parent, last_step) = rest.rsplit_once('.').unwrap_or(("", rest));
        let parents = if parent.is_empty() { vec![node] } else { all_at(node, parent) };
        let has_none = |p: &&Node| {
            let codes = p.get(last_step).map_or(&[][..], |v| v.as_array().unwrap_or(std::slice::from_ref(v)));
            let extra = p.get(&format!("_{last_step}")).map_or(&[][..], |v| v.as_array().unwrap_or(std::slice::from_ref(v)));
            let is_missing = |i: usize| codes.get(i).and_then(Node::primitive_text).is_none_or(str::is_empty);
            extra.iter().enumerate().any(|(i, e)| is_missing(i) && !tree::is_empty(e))
        };
        if parents.iter().any(has_none) {
            return Err(format!(
                "Cannot invoke \"org.hl7.fhir.{class}.ordinal()\" because the return value of \"org.hl7.fhir.{}.model.Enumeration.getValue()\" is null",
                class.split('.').next().unwrap_or_default()
            ));
        }
    }
    let is_extensible_unknown = |n: &Node| n.get("extensible").is_none() && n.get("_extensible").is_some_and(|e| !tree::is_empty(e));
    if name == "ValueSet" && release == Release::R3 && is_extensible_unknown(node) {
        return Err(steps::no_flag("dstu3"));
    }
    if matches!(release, Release::R4 | Release::R4B) {
        // Java looks for one extension of a guide by its address.
        let extensions = node.get("definition").map_or(&[][..], |d| d.list("extension"));
        let has_any = extensions.iter().any(|e| !tree::is_empty(e));
        if name == "ImplementationGuide" && has_any && extensions.iter().any(|e| e.get("url").is_none()) {
            let url = format!("org.hl7.fhir.{}.model.Extension.getUrl()", if release == Release::R4 { "r4" } else { "r4b" });
            return Err(format!("Cannot invoke \"String.equals(Object)\" because the return value of \"{url}\" is null"));
        }
    }
    if name == "StructureMap" && (Release::R3..=Release::R4B).contains(&release) {
        check_map(node, release)?;
    }
    Ok(())
}

/// Converts a resource written for `version`, which was JSON or is content that Java writes as JSON first.
pub fn to_current(node: Node, version: &str) -> Result<Node, String> {
    converted(node, version, false)
}

/// The same, with the refusals that Java has when it then writes the resource.
pub fn to_written(node: Node, version: &str) -> Result<Node, String> {
    converted(node, version, true)
}

fn converted(mut node: Node, version: &str, is_written: bool) -> Result<Node, String> {
    if Release::of(version).is_some_and(|r| r <= Release::R3) {
        without_exponents(&mut node);
    }
    read_to_current(node, version, Writing { is_asked: is_written, reason: None })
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
    // One that is out of all proportion stays.
    if text.contains(['e', 'E']) { BigDecimal::parse(text)?.in_full() } else { None }
}

/// Converts a definition that is as Java's parser for `version` read it.
pub(crate) fn definition_to_current(node: Node, version: &str) -> Result<Node, String> {
    read_to_current(node, version, Writing::default())
}

/// Java loads some definitions that it cannot write, for entries of lists in which there is nothing. A conversion goes on when it
/// meets one: here is the first reason, and only who wants to write the definition makes an error of it.
#[derive(Default)]
struct Writing {
    is_asked: bool,
    reason: Option<String>,
}

impl Writing {
    fn check(&mut self, find: impl FnOnce() -> Result<(), String>) {
        if self.is_asked && self.reason.is_none() {
            self.reason = find().err();
        }
    }
}

fn read_to_current(mut node: Node, version: &str, mut writing: Writing) -> Result<Node, String> {
    let release =
        Release::of(version).ok_or_else(|| format!("Unsupported FHIR version {version}"))?;
    // What is in today's model already stays as it is.
    if release == Release::R6 {
        remove_unknown_values(&mut node, release);
        drop_nothing(&mut node, release);
        return Ok(node);
    }
    if release <= Release::R2B {
        old::drop_void(&mut node)?;
    }
    drop_empty(&mut node);
    remove_unknown_values(&mut node, release);
    check_convertible(&node, release)?;
    drop_nothing(&mut node, release);
    let result = convert(&mut node, release, &mut writing);
    // Java would have stopped at the reason, whatever comes after it.
    writing.reason.map_or(result, Err)?;
    if release <= Release::R2B {
        old::check_limits(&node)?;
    }
    drop_nothing(&mut node, release);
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

/// Removes empty texts; Java has an extension without an address and one with an empty address. In lists they are entries
/// without a value.
fn drop_empty(node: &mut Node) {
    match &mut node.kind {
        Kind::Object(o) => {
            // The converters ask whether the parts of an additional binding have a value, and one without a text is one.
            let is_part = o.props.iter().any(|p| p.name == "url" && p.value.as_str().is_some_and(|u| elements::ADDITIONAL_PARTS.contains(&u)));
            for p in o.props.iter_mut().filter(|p| is_part && p.name.starts_with("value") && p.value.as_str() == Some("")) {
                p.value.kind = Kind::Null;
            }
            o.props.retain(|p| p.name == "url" || p.value.as_str() != Some(""));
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

/// Removes single objects in which there is nothing, which Java does not see. In lists they are entries.
/// The converters leave out a differential of empty elements as well. Read as it is, Java looks at them one by one.
fn drop_nothing(node: &mut Node, release: Release) {
    // `old::drop_void` did it.
    if release <= Release::R2B {
        return;
    }
    match &mut node.kind {
        Kind::Object(o) => {
            o.props.retain(|p| {
                let is_dropped = p.value.as_object().is_some() || matches!(p.name.as_str(), "extension" | "modifierExtension");
                let is_read = release == Release::R6 && p.name == "differential" && !p.value.list("element").is_empty();
                p.name.starts_with('_') || !is_dropped || is_read || !tree::is_empty(&p.value)
            });
            o.props.iter_mut().for_each(|p| drop_nothing(&mut p.value, release));
        }
        Kind::Array(a) => a.items.iter_mut().for_each(|i| drop_nothing(i, release)),
        _ => {}
    }
}

fn convert(node: &mut Node, release: Release, writing: &mut Writing) -> Result<(), String> {
    if release == Release::R6 {
        return Ok(());
    }
    if release <= Release::R3 {
        state_canonicals(node);
    }
    if release <= Release::R2B {
        remove_comments(node);
    }
    // Java converts what is older than R4 to R5 first.
    if release == Release::R5 || release <= Release::R3 {
        old::all_quantities(node, release);
        forget_quantities(node);
    }
    if node.get("contained").is_some() {
        for resource in tree::list_mut(node, "contained") {
            convert(resource, release, writing)?;
        }
        // Java does not write a list of nothing but resources with nothing in them.
        let has_nothing = |r: &Node| r.as_object().is_some_and(|o| o.props.iter().all(|p| p.name == "resourceType" || tree::is_empty(&p.value)));
        if node.list("contained").iter().all(has_nothing) {
            tree::remove(node, "contained");
        }
    }
    // Each is converted for itself, and meanwhile there is one with nothing but its type.
    let mut inner: Vec<Node> = inner_resources(node).into_iter().cloned().collect();
    if !inner.is_empty() {
        inner.iter_mut().filter(|r| !is_blank(r)).try_for_each(|r| convert(r, release, writing))?;
        let blank = |r: &Node| tree::with(&[("resourceType", tree::string(r.str_at("resourceType").unwrap_or_default()))]);
        replace_inner(node, &mut inner.iter().map(blank).collect::<Vec<_>>().into_iter());
        convert_definition(node, release, writing)?;
        replace_inner(node, &mut inner.into_iter());
        drop_blank(node);
        return Ok(());
    }
    convert_definition(node, release, writing)
}

fn convert_definition(node: &mut Node, release: Release, writing: &mut Writing) -> Result<(), String> {
    if release == Release::R3 {
        writing.check(|| steps::check_aggregations(node));
    }
    match node.str_at("resourceType") {
        Some("StructureDefinition") => elements::structure_definition(node, release)?,
        Some("DataElement") if release <= Release::R3 => data_element(node, release)?,
        Some("Basic") => resources::basic(node, release),
        _ => {}
    }
    steps::values(node, release, "");
    writing.check(|| steps::check_entries(node, release));
    steps::prepare(node, release, writing)?;
    let unwritten = table::convert(node, release)?;
    steps::finish(node, release)?;
    writing.check(|| unwritten.map_or(Ok(()), Err));
    writing.check(|| steps::check_codes(node, release));
    Ok(())
}

/// Java's conversion from R5 only keeps the id and extensions of these kinds of quantity, in elements like `fixed[x]` and
/// in extensions.
fn forget_quantities(node: &mut Node) {
    // JAVA-BUG(quantities-lost-in-conversion): the conversion from R5 keeps only the id and the extensions of these four.
    // Right would be to copy the value and the unit too, as from R4.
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

/// Turns references in such extensions, at any depth, into canonicals. Each contained resource has its turn.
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
        ["display", "identifier"].iter().for_each(|n| tree::remove_element(&mut reference, n));
        if !tree::is_empty(&reference) {
            tree::set(node, "_valueCanonical", reference);
        }
    }
    match &mut node.kind {
        Kind::Object(o) => o.props.iter_mut().filter(|p| p.name != "contained").for_each(|p| state_canonicals(&mut p.value)),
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
                        // Most have one of a few types that all versions know.
                        let is_known = |t: &str| matches!(t, "Boolean" | "Code" | "Integer" | "String" | "Uri") || choices::rank(t, release) != usize::MAX;
                        e.props.retain(|p| tree::plain(&p.name).strip_prefix("value").is_none_or(is_known));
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
    use crate::timezone::TimeZone;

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
    fn the_first_unknown_type_of_an_operation_is_named_parts_included() {
        let r = r#"{"resourceType":"OperationDefinition","parameter":[
            {"name":"p","type":"string"},
            {"name":"q","type":"Reference","part":[{"name":"r","part":[{"name":"r1","type":"ProcedureRequest"}]}]},
            {"name":"t","type":"Type"}]}"#;
        let refused = to_current(crate::json::parse(r).unwrap(), "3.0.2").map(drop);
        assert_eq!(refused, Err("Unknown FHIRTypes code 'ProcedureRequest'".into()));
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
        for version in ["4.0.1", "4.3.0", "5.0.0"] {
            assert_eq!(converted(version), [None, Some("a".to_string())]);
        }
    }

    #[test]
    fn single_objects_with_nothing_in_them_are_not_there_but_for_a_differential_of_r6() {
        let source = r#"{"resourceType":"StructureDefinition","snapshot":{"element":[{}]},"differential":{"element":[{"id":""}]}}"#;
        let is_there = |version: &str| {
            let node = to_current(json::parse(source).unwrap(), version).unwrap();
            ["snapshot", "differential"].map(|n| node.get(n).is_some())
        };
        assert_eq!([is_there("4.0.1"), is_there("5.0.0"), is_there("6.0.0-snapshot1")], [[false, false], [false, false], [false, true]]);
    }

    #[test]
    fn a_list_with_nothing_that_java_writes_is_left_out() {
        let map = r#"{"resourceType":"StructureMap","group":[{"rule":[{"name":"a","target":[{"contextType":"variable"}]}]}]}"#;
        let made = crate::model::arrange(&to_current(json::parse(map).unwrap(), "3.0.2").unwrap());
        let rule = &made.list("group")[0].list("rule")[0];
        assert!(rule.get("name").is_some() && rule.get("target").is_none());
    }

    #[test]
    fn java_compares_an_aggregation_with_one_that_has_no_value() {
        let converted = |values: &str, companions: &str| {
            let kind = format!(r#"{{"code":"Reference","aggregation":{values},"_aggregation":{companions}}}"#);
            let source = format!(r#"{{"resourceType":"StructureDefinition","snapshot":{{"element":[{{"path":"A","type":[{kind}]}}]}}}}"#);
            to_written(json::parse(&source).unwrap(), "3.0.2").map(drop).unwrap_err()
        };
        assert!(converted(r#"[null,"referenced"]"#, r#"[{"id":"x"},null]"#).contains("AggregationMode.equals(Object)"));
        assert!(converted(r#"["referenced",null]"#, r#"[null,{"id":"x"}]"#).contains("Enumeration.setModelContext("));
    }

    #[test]
    fn moments_do_not_go_by_a_zone_before_one_is_given() {
        let source = r#"{"resourceType":"PlanDefinition","contained":[{"resourceType":"DocumentReference","created":"2020-01-01"}],
            "action":[{"timingTiming":{"event":["2020-01-01","2020-01-01T02:00:00Z"]}}]}"#;
        let mut node = to_current(json::parse(source).unwrap(), "3.0.2").unwrap();
        let moments = |node: &Node| (node.list("contained")[0].str_at("date").map(str::to_string), node.list("action")[0].get("timingTiming").map(Node::to_string));
        let given = |day: &str, first: &str, second: &str| (Some(day.to_string()), Some(format!(r#"{{"event":["{first}","{second}"]}}"#)));
        assert_eq!(moments(&node), given("2020-01-01", "2020-01-01", "2020-01-01T02:00:00Z"));
        moments_in(&mut node, TimeZone::named("America/Chicago").unwrap());
        assert_eq!(moments(&node), given("2020-01-01", "2020-01-01T00:00:00-06:00", "2019-12-31T20:00:00-06:00"));
    }

    #[test]
    fn a_definition_of_today_keeps_an_object_with_an_empty_entry() {
        let source = r#"{"resourceType":"StructureDefinition","url":"http://e.org/P","differential":{"element":[{}]}}"#;
        let has_one = |version: &str| to_current(json::parse(source).unwrap(), version).unwrap().get("differential").is_some();
        assert_eq!(["3.0.2", "4.0.1", "4.3.0", "5.0.0", "6.0.0-snapshot1"].map(has_one), [false, false, false, false, true]);
    }

    #[test]
    fn java_loads_some_definitions_that_it_cannot_write() {
        let study = r#"{"resourceType":"ImagingStudy","procedure":[{"concept":{"text":"a"}},{"reference":{"reference":"A/a"}}]}"#;
        let holder = format!(r#"{{"resourceType":"NamingSystem","name":"A","contained":[{study}]}}"#);
        for source in [study, &holder] {
            assert!(to_current(json::parse(source).unwrap(), "5.0.0").is_ok());
            assert!(to_written(json::parse(source).unwrap(), "5.0.0").unwrap_err().contains("Reference.setModelContext("));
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
    fn a_graph_of_r4_starts_at_a_node_and_one_of_r4b_nowhere() {
        let start = |version: &str| {
            let r = r#"{"resourceType":"GraphDefinition","url":"http://example.org/x","start":"Patient"}"#;
            to_current(crate::json::parse(r).unwrap(), version).unwrap().str_at("start").map(str::to_string)
        };
        assert_eq!([start("4.0.1"), start("4.3.0")], [Some("node0".to_string()), None]);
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
    fn an_element_with_only_an_id_that_has_no_value_is_there_from_r4b_on() {
        let source = r#"{"resourceType":"StructureDefinition","differential":{"element":[{"_id":{"id":"a"}}]}}"#;
        let is_there = |version: &str| to_current(crate::json::parse(source).unwrap(), version).unwrap().get("differential").is_some_and(|d| !crate::tree::is_empty(d));
        assert_eq!(["3.0.2", "4.0.1", "4.3.0", "5.0.0"].map(is_there), [false, false, true, true]);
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
