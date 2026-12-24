//! Codes for types of FHIR, as `Utilities40_N` and `Utilities43_N` convert them.

use super::{each, Release};
use crate::json::Node;
use crate::tree;

/// Where Java keeps the name that it has replaced.
const ORIGINAL: &str = "http://hl7.org/fhir/4.0/StructureDefinition/extension-OperationDefinition.parameter.type";

/// The type of today for one that is gone.
pub fn successor(name: &str) -> Option<&'static str> {
    Some(match name {
        "Any" => "Resource",
        "Media" => "DocumentReference",
        "DeviceUseStatement" => "DeviceUsage",
        "DocumentManifest" => "List",
        "RequestGroup" => "RequestOrchestration",
        "MedicinalProduct" => "MedicinalProductDefinition",
        "MedicinalProductAuthorization" => "RegulatedAuthorization",
        "MedicinalProductIngredient" => "Ingredient",
        "MedicinalProductManufactured" => "ManufacturedItemDefinition",
        "MedicinalProductPackaged" => "PackagedProductDefinition",
        "MedicinalProductPharmaceutical" => "AdministrableProductDefinition",
        "SubstanceSpecification" | "MedicinalProductContraindication" | "MedicinalProductIndication" | "MedicinalProductInteraction"
        | "MedicinalProductUndesirableEffect" | "ClinicalUseDefinition" => "SubstanceDefinition",
        "EffectEvidenceSynthesis" | "CatalogEntry" | "ResearchDefinition" | "ResearchElementDefinition" | "RiskEvidenceSynthesis" | "Contributor"
        | "ProdCharacteristic" | "SubstanceAmount" => "Basic",
        _ => return None,
    })
}

/// Replaces a type that is gone, and keeps its name.
pub fn replace(node: &mut Node, name: &str, new: &str) {
    let Some(old) = node.str_at(name).map(str::to_string) else { return };
    tree::set_text(node, name, new);
    let kept = tree::make_extension(ORIGINAL, ("valueCode", tree::string(&old)));
    tree::add_extension(tree::child_mut(node, &format!("_{name}")), kept);
}

/// The type of a `ParameterDefinition` or a `DataRequirement`.
fn convert(node: &mut Node) {
    if let Some(new) = node.str_at("type").and_then(successor) {
        replace(node, "type", new);
    }
}

pub fn library(node: &mut Node, release: Release) {
    if matches!(release, Release::R4 | Release::R4B) {
        each(node, "parameter", convert);
        each(node, "dataRequirement", convert);
    }
}
