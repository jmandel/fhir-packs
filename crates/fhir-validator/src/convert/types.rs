//! Codes for types of FHIR, as `Utilities40_N` and `Utilities43_N` convert them.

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
