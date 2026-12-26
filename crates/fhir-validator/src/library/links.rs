//! The definitions that content links to (docs/OWN-RULES.md). Its elements tell: the content is read with the types of one version of FHIR, and
//! this looks at all elements in one way.

use crate::context::Context;
use crate::definitions::is_absolute_url;
use crate::element::{Element, Tree};
use crate::terminology::SERVER_SYSTEMS;
use crate::validator::{canonical::listed, urls::is_well_known, EarlyReading};
use std::collections::BTreeSet;

/// A `canonical` is a link. So is a `uri` in these elements, by the path in the type that has them: those that name code systems and
/// structures, and those that are a `canonical` in a later version of FHIR.
const URIS: &[&str] = &[
    "Coding.system", "ConceptMap.group.element.target.dependsOn.system", "ConceptMap.group.source", "ConceptMap.group.target",
    "ElementDefinition.type.code", "Extension.url", "Quantity.system", "Questionnaire.item.definition",
    "QuestionnaireResponse.item.definition", "ValueSet.compose.exclude.system", "ValueSet.compose.include.system",
    "ValueSet.expansion.contains.system",
    // Since R4 or R5 a canonical.
    "CapabilityStatement.implementationGuide", "CapabilityStatement.instantiates", "CapabilityStatement.rest.compartment",
    "CapabilityStatement.rest.resource.searchParam.definition", "CodeSystem.valueSet", "ConceptMap.group.unmapped.url",
    "ConceptMap.source[x]", "ConceptMap.target[x]", "DataRequirement.profile", "ElementDefinition.binding.valueSet[x]",
    "ElementDefinition.constraint.source", "ElementDefinition.type.profile", "ElementDefinition.type.targetProfile",
    "GraphDefinition.link.target.profile", "GraphDefinition.profile", "ImplementationGuide.dependency.uri", "Meta.profile",
    "OperationDefinition.parameter.binding.valueSet[x]", "SearchParameter.derivedFrom", "StructureDefinition.baseDefinition",
    "StructureMap.import", "StructureMap.structure.url", "ValueSet.compose.include.valueSet",
];

/// The element beside one of these that has the version, if it is not `version`.
const VERSIONS: &[(&str, &str)] = &[("ConceptMap.group.source", "sourceVersion"), ("ConceptMap.group.target", "targetVersion")];

/// A canonical URL, which can have a version at its end.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct Link {
    pub url: String,
    /// The version that is written in an element of its own. It is often one of the content of a code system that no package has.
    pub version: Option<String>,
}

/// Absolute URLs. Not those of definitions that are in the content itself, and those that need no
/// definition: the systems that terminology servers know are among these. With a version in the URL each needs one, as the validator says that
/// it is unknown otherwise.
pub fn of(context: &Context, reading: &EarlyReading) -> BTreeSet<Link> {
    let trees = || reading.trees();
    let values = |t| elements(t).filter_map(move |(e, parent)| Some((t, e, parent, e.value.as_deref()?.trim())));
    let own: BTreeSet<&str> = trees().flat_map(values).filter(|(_, e, ..)| is_own_url(context, e)).map(|(.., v)| v).collect();
    let is_open = |v: &str| {
        let url = v.split(['|', '#']).next().unwrap_or(v);
        is_absolute_url(url) && !own.contains(url) && !is_well_known(v) && !SERVER_SYSTEMS.contains(&v)
    };
    let links = trees().flat_map(values).filter(|(_, e, parent, v)| is_open(v) && is_link(context, e, *parent));
    links.map(|(tree, e, _, v)| Link { url: v.to_string(), version: version_beside(tree, e) }).collect()
}

fn elements(tree: &Tree) -> impl Iterator<Item = (&Element, Option<&Element>)> {
    tree.elements.iter().map(|e| (e, e.parent.map(|p| &tree[p])))
}

fn version_beside(tree: &Tree, e: &Element) -> Option<String> {
    let path = path_of(e);
    if !URIS.contains(&path) || e.name == "url" || e.value.as_ref().is_some_and(|v| v.contains('|')) {
        return None;
    }
    let name = VERSIONS.iter().find(|(p, _)| *p == path).map_or("version", |(_, name)| name);
    tree[tree.child(e.parent?, name)?].value.clone().filter(|v| !v.is_empty())
}

/// The path in the type that has it.
fn path_of(e: &Element) -> &str {
    let definition = &e.property.definition;
    definition.base_path.as_deref().unwrap_or(&definition.path)
}

fn is_own_url(context: &Context, e: &Element) -> bool {
    e.name == "url" && e.property.definition.path.strip_suffix(".url").is_some_and(|t| context.is_resource_name(t))
}

fn is_link(context: &Context, e: &Element, parent: Option<&Element>) -> bool {
    let path = path_of(e);
    match e.fhir_type(context) {
        Ok(Some(t)) if t == "canonical" => true,
        Ok(Some(t)) if t == "uri" => URIS.contains(&path),
        // STU3 has references where later versions have a canonical.
        Ok(Some(t)) if t == "string" && path == "Reference.reference" => {
            context.version.starts_with("3.0") && parent.is_some_and(|p| {
                let mut targets = p.property.definition.types.iter().filter(|t| t.code == "Reference").flat_map(|t| &t.target_profiles).peekable();
                let names = listed(&context.version);
                targets.peek().is_some() && targets.all(|t| t.rsplit('/').next().is_some_and(|t| names.contains(&t)))
            })
        }
        _ => false,
    }
}
