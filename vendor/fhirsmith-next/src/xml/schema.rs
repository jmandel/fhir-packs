use crate::release::Release;

// ============================================================================
// FHIR R4 / R5 Schema Tables
// ============================================================================

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum TypeKind {
    String,
    Boolean,
    Integer,
    PositiveInt,
    UnsignedInt,
    Decimal,
    Xhtml,
    Resource,
    Complex(&'static str),
    Choice(&'static str),
}

#[derive(Clone, Copy, Debug)]
pub(super) struct FieldSpec {
    pub(super) name: &'static str,
    pub(super) kind: TypeKind,
    pub(super) is_array: bool,
    pub(super) is_attr: bool,
}

#[derive(Clone, Copy, Debug)]
pub(super) struct TypeSpec {
    pub(super) is_resource: bool,
    pub(super) fields: &'static [FieldSpec],
}

const fn s(name: &'static str) -> FieldSpec {
    FieldSpec {
        name,
        kind: TypeKind::String,
        is_array: false,
        is_attr: false,
    }
}
const fn sa(name: &'static str) -> FieldSpec {
    FieldSpec {
        name,
        kind: TypeKind::String,
        is_array: true,
        is_attr: false,
    }
}
const fn attr(name: &'static str) -> FieldSpec {
    FieldSpec {
        name,
        kind: TypeKind::String,
        is_array: false,
        is_attr: true,
    }
}
const fn b(name: &'static str) -> FieldSpec {
    FieldSpec {
        name,
        kind: TypeKind::Boolean,
        is_array: false,
        is_attr: false,
    }
}
const fn int(name: &'static str) -> FieldSpec {
    FieldSpec {
        name,
        kind: TypeKind::Integer,
        is_array: false,
        is_attr: false,
    }
}
const fn pos(name: &'static str) -> FieldSpec {
    FieldSpec {
        name,
        kind: TypeKind::PositiveInt,
        is_array: false,
        is_attr: false,
    }
}
const fn uint(name: &'static str) -> FieldSpec {
    FieldSpec {
        name,
        kind: TypeKind::UnsignedInt,
        is_array: false,
        is_attr: false,
    }
}
const fn dec(name: &'static str) -> FieldSpec {
    FieldSpec {
        name,
        kind: TypeKind::Decimal,
        is_array: false,
        is_attr: false,
    }
}
const fn xhtml(name: &'static str) -> FieldSpec {
    FieldSpec {
        name,
        kind: TypeKind::Xhtml,
        is_array: false,
        is_attr: false,
    }
}
const fn res(name: &'static str) -> FieldSpec {
    FieldSpec {
        name,
        kind: TypeKind::Resource,
        is_array: false,
        is_attr: false,
    }
}
const fn resa(name: &'static str) -> FieldSpec {
    FieldSpec {
        name,
        kind: TypeKind::Resource,
        is_array: true,
        is_attr: false,
    }
}
const fn cx(name: &'static str, ty: &'static str) -> FieldSpec {
    FieldSpec {
        name,
        kind: TypeKind::Complex(ty),
        is_array: false,
        is_attr: false,
    }
}
const fn cxa(name: &'static str, ty: &'static str) -> FieldSpec {
    FieldSpec {
        name,
        kind: TypeKind::Complex(ty),
        is_array: true,
        is_attr: false,
    }
}
const fn ch(prefix: &'static str) -> FieldSpec {
    FieldSpec {
        name: prefix,
        kind: TypeKind::Choice(prefix),
        is_array: false,
        is_attr: false,
    }
}

// --- Resources ---

const PARAMETERS_SPEC: TypeSpec = TypeSpec {
    is_resource: true,
    fields: &[
        s("id"),
        cx("meta", "Meta"),
        s("implicitRules"),
        s("language"),
        cxa("parameter", "Parameters.parameter"),
    ],
};

const PARAMETERS_PARAMETER_SPEC: TypeSpec = TypeSpec {
    is_resource: false,
    fields: &[
        attr("id"),
        cxa("extension", "Extension"),
        cxa("modifierExtension", "Extension"),
        s("name"),
        ch("value"),
        res("resource"),
        cxa("part", "Parameters.parameter"),
    ],
};

const OPERATION_OUTCOME_SPEC: TypeSpec = TypeSpec {
    is_resource: true,
    fields: &[
        s("id"),
        cx("meta", "Meta"),
        s("implicitRules"),
        s("language"),
        cx("text", "Narrative"),
        resa("contained"),
        cxa("extension", "Extension"),
        cxa("modifierExtension", "Extension"),
        cxa("issue", "OperationOutcome.issue"),
    ],
};

const OPERATION_OUTCOME_ISSUE_SPEC: TypeSpec = TypeSpec {
    is_resource: false,
    fields: &[
        attr("id"),
        cxa("extension", "Extension"),
        cxa("modifierExtension", "Extension"),
        s("severity"),
        s("code"),
        cx("details", "CodeableConcept"),
        s("diagnostics"),
        sa("location"),
        sa("expression"),
    ],
};

const VALUE_SET_SPEC: TypeSpec = TypeSpec {
    is_resource: true,
    fields: &[
        s("id"),
        cx("meta", "Meta"),
        s("implicitRules"),
        s("language"),
        cx("text", "Narrative"),
        resa("contained"),
        cxa("extension", "Extension"),
        cxa("modifierExtension", "Extension"),
        s("url"),
        cxa("identifier", "Identifier"),
        s("version"),
        ch("versionAlgorithm"),
        s("name"),
        s("title"),
        s("status"),
        b("experimental"),
        s("date"),
        s("publisher"),
        cxa("contact", "ContactDetail"),
        s("description"),
        cxa("useContext", "UsageContext"),
        cxa("jurisdiction", "CodeableConcept"),
        b("immutable"),
        s("purpose"),
        s("copyright"),
        b("extensible"),
        s("copyrightLabel"),
        s("approvalDate"),
        s("lastReviewDate"),
        cx("effectivePeriod", "Period"),
        cxa("topic", "CodeableConcept"),
        cxa("author", "ContactDetail"),
        cxa("editor", "ContactDetail"),
        cxa("reviewer", "ContactDetail"),
        cxa("endorser", "ContactDetail"),
        cxa("relatedArtifact", "RelatedArtifact"),
        cx("compose", "ValueSet.compose"),
        cx("expansion", "ValueSet.expansion"),
        cx("scope", "ValueSet.scope"),
    ],
};

const VALUE_SET_COMPOSE_SPEC: TypeSpec = TypeSpec {
    is_resource: false,
    fields: &[
        attr("id"),
        cxa("extension", "Extension"),
        cxa("modifierExtension", "Extension"),
        s("lockedDate"),
        b("inactive"),
        cxa("include", "ValueSet.compose.include"),
        cxa("exclude", "ValueSet.compose.include"),
        sa("property"),
    ],
};

const VALUE_SET_COMPOSE_INCLUDE_SPEC: TypeSpec = TypeSpec {
    is_resource: false,
    fields: &[
        attr("id"),
        cxa("extension", "Extension"),
        cxa("modifierExtension", "Extension"),
        s("system"),
        s("version"),
        cxa("concept", "ValueSet.compose.include.concept"),
        cxa("filter", "ValueSet.compose.include.filter"),
        sa("valueSet"),
        s("copyright"),
    ],
};

const VALUE_SET_COMPOSE_CONCEPT_SPEC: TypeSpec = TypeSpec {
    is_resource: false,
    fields: &[
        attr("id"),
        cxa("extension", "Extension"),
        cxa("modifierExtension", "Extension"),
        s("code"),
        s("display"),
        cxa("designation", "CodeSystem.concept.designation"),
    ],
};

const VALUE_SET_COMPOSE_FILTER_SPEC: TypeSpec = TypeSpec {
    is_resource: false,
    fields: &[
        attr("id"),
        cxa("extension", "Extension"),
        cxa("modifierExtension", "Extension"),
        s("property"),
        s("op"),
        s("value"),
    ],
};

const VALUE_SET_COMPOSE_FILTER_R6_SPEC: TypeSpec = TypeSpec {
    is_resource: false,
    fields: &[
        attr("id"),
        cxa("extension", "Extension"),
        cxa("modifierExtension", "Extension"),
        s("property"),
        s("op"),
        s("value"),
        cxa("filter", "ValueSet.compose.include.filter"),
    ],
};

const VALUE_SET_EXPANSION_SPEC: TypeSpec = TypeSpec {
    is_resource: false,
    fields: &[
        attr("id"),
        cxa("extension", "Extension"),
        cxa("modifierExtension", "Extension"),
        s("identifier"),
        s("next"),
        s("timestamp"),
        uint("total"),
        uint("offset"),
        cxa("parameter", "ValueSet.expansion.parameter"),
        cxa("property", "ValueSet.expansion.property"),
        cxa("contains", "ValueSet.expansion.contains"),
    ],
};

const VALUE_SET_EXPANSION_PARAMETER_R3_SPEC: TypeSpec = TypeSpec {
    is_resource: false,
    fields: &[
        attr("id"),
        cxa("extension", "Extension"),
        cxa("modifierExtension", "Extension"),
        s("name"),
        s("valueString"),
        b("valueBoolean"),
        int("valueInteger"),
        dec("valueDecimal"),
        s("valueUri"),
        s("valueCode"),
    ],
};

const VALUE_SET_EXPANSION_PARAMETER_SPEC: TypeSpec = TypeSpec {
    is_resource: false,
    fields: &[
        attr("id"),
        cxa("extension", "Extension"),
        cxa("modifierExtension", "Extension"),
        s("name"),
        s("valueString"),
        b("valueBoolean"),
        int("valueInteger"),
        dec("valueDecimal"),
        s("valueUri"),
        s("valueCode"),
        s("valueDateTime"),
    ],
};

const VALUE_SET_EXPANSION_PROPERTY_SPEC: TypeSpec = TypeSpec {
    is_resource: false,
    fields: &[
        attr("id"),
        cxa("extension", "Extension"),
        cxa("modifierExtension", "Extension"),
        s("code"),
        s("uri"),
    ],
};

const VALUE_SET_EXPANSION_CONTAINS_SPEC: TypeSpec = TypeSpec {
    is_resource: false,
    fields: &[
        attr("id"),
        cxa("extension", "Extension"),
        cxa("modifierExtension", "Extension"),
        s("system"),
        b("abstract"),
        b("inactive"),
        s("version"),
        s("code"),
        s("display"),
        cxa("designation", "CodeSystem.concept.designation"),
        cxa("property", "ValueSet.expansion.contains.property"),
        cxa("contains", "ValueSet.expansion.contains"),
    ],
};

const VALUE_SET_EXPANSION_CONTAINS_PROPERTY_SPEC: TypeSpec = TypeSpec {
    is_resource: false,
    fields: &[
        attr("id"),
        cxa("extension", "Extension"),
        cxa("modifierExtension", "Extension"),
        s("code"),
        ch("value"),
        cxa(
            "subProperty",
            "ValueSet.expansion.contains.property.subProperty",
        ),
    ],
};

const VALUE_SET_EXPANSION_CONTAINS_SUBPROPERTY_SPEC: TypeSpec = TypeSpec {
    is_resource: false,
    fields: &[
        attr("id"),
        cxa("extension", "Extension"),
        cxa("modifierExtension", "Extension"),
        s("code"),
        ch("value"),
    ],
};

const VALUE_SET_SCOPE_SPEC: TypeSpec = TypeSpec {
    is_resource: false,
    fields: &[
        attr("id"),
        cxa("extension", "Extension"),
        cxa("modifierExtension", "Extension"),
        s("inclusionCriteria"),
        s("exclusionCriteria"),
    ],
};

const CODE_SYSTEM_R3_SPEC: TypeSpec = TypeSpec {
    is_resource: true,
    fields: &[
        s("id"),
        cx("meta", "Meta"),
        s("implicitRules"),
        s("language"),
        cx("text", "Narrative"),
        resa("contained"),
        cxa("extension", "Extension"),
        cxa("modifierExtension", "Extension"),
        s("url"),
        cx("identifier", "Identifier"),
        s("version"),
        s("name"),
        s("title"),
        s("status"),
        b("experimental"),
        s("date"),
        s("publisher"),
        cxa("contact", "ContactDetail"),
        s("description"),
        cxa("useContext", "UsageContext"),
        cxa("jurisdiction", "CodeableConcept"),
        s("purpose"),
        s("copyright"),
        b("caseSensitive"),
        s("valueSet"),
        s("hierarchyMeaning"),
        b("compositional"),
        b("versionNeeded"),
        s("content"),
        uint("count"),
        cxa("filter", "CodeSystem.filter"),
        cxa("property", "CodeSystem.property"),
        cxa("concept", "CodeSystem.concept"),
    ],
};

const CODE_SYSTEM_SPEC: TypeSpec = TypeSpec {
    is_resource: true,
    fields: &[
        s("id"),
        cx("meta", "Meta"),
        s("implicitRules"),
        s("language"),
        cx("text", "Narrative"),
        resa("contained"),
        cxa("extension", "Extension"),
        cxa("modifierExtension", "Extension"),
        s("url"),
        cxa("identifier", "Identifier"),
        s("version"),
        ch("versionAlgorithm"),
        s("name"),
        s("title"),
        s("status"),
        b("experimental"),
        s("date"),
        s("publisher"),
        cxa("contact", "ContactDetail"),
        s("description"),
        cxa("useContext", "UsageContext"),
        cxa("jurisdiction", "CodeableConcept"),
        s("purpose"),
        s("copyright"),
        s("copyrightLabel"),
        s("approvalDate"),
        s("lastReviewDate"),
        cx("effectivePeriod", "Period"),
        cxa("topic", "CodeableConcept"),
        cxa("author", "ContactDetail"),
        cxa("editor", "ContactDetail"),
        cxa("reviewer", "ContactDetail"),
        cxa("endorser", "ContactDetail"),
        cxa("relatedArtifact", "RelatedArtifact"),
        b("caseSensitive"),
        s("valueSet"),
        s("hierarchyMeaning"),
        b("compositional"),
        b("versionNeeded"),
        s("content"),
        s("supplements"),
        uint("count"),
        cxa("filter", "CodeSystem.filter"),
        cxa("property", "CodeSystem.property"),
        cxa("concept", "CodeSystem.concept"),
    ],
};

const CODE_SYSTEM_FILTER_SPEC: TypeSpec = TypeSpec {
    is_resource: false,
    fields: &[
        attr("id"),
        cxa("extension", "Extension"),
        cxa("modifierExtension", "Extension"),
        s("code"),
        s("description"),
        sa("operator"),
        s("value"),
    ],
};

const CODE_SYSTEM_PROPERTY_SPEC: TypeSpec = TypeSpec {
    is_resource: false,
    fields: &[
        attr("id"),
        cxa("extension", "Extension"),
        cxa("modifierExtension", "Extension"),
        s("code"),
        s("uri"),
        s("description"),
        s("type"),
    ],
};

const CODE_SYSTEM_CONCEPT_SPEC: TypeSpec = TypeSpec {
    is_resource: false,
    fields: &[
        attr("id"),
        cxa("extension", "Extension"),
        cxa("modifierExtension", "Extension"),
        s("code"),
        s("display"),
        s("definition"),
        cxa("designation", "CodeSystem.concept.designation"),
        cxa("property", "CodeSystem.concept.property"),
        cxa("concept", "CodeSystem.concept"),
    ],
};

const DESIGNATION_SPEC: TypeSpec = TypeSpec {
    is_resource: false,
    fields: &[
        attr("id"),
        cxa("extension", "Extension"),
        cxa("modifierExtension", "Extension"),
        s("language"),
        cx("use", "Coding"),
        cxa("additionalUse", "Coding"),
        s("value"),
    ],
};

// STU3 CodeSystem.concept.property.value[x] did not include `valueDecimal` (added in R4).
const CODE_SYSTEM_CONCEPT_PROPERTY_R3_SPEC: TypeSpec = TypeSpec {
    is_resource: false,
    fields: &[
        attr("id"),
        cxa("extension", "Extension"),
        cxa("modifierExtension", "Extension"),
        s("code"),
        s("valueCode"),
        cx("valueCoding", "Coding"),
        s("valueString"),
        int("valueInteger"),
        b("valueBoolean"),
        s("valueDateTime"),
    ],
};

const CODE_SYSTEM_CONCEPT_PROPERTY_SPEC: TypeSpec = TypeSpec {
    is_resource: false,
    fields: &[
        attr("id"),
        cxa("extension", "Extension"),
        cxa("modifierExtension", "Extension"),
        s("code"),
        s("valueCode"),
        cx("valueCoding", "Coding"),
        s("valueString"),
        int("valueInteger"),
        b("valueBoolean"),
        s("valueDateTime"),
        dec("valueDecimal"),
    ],
};

const CONCEPT_MAP_R4_SPEC: TypeSpec = TypeSpec {
    is_resource: true,
    fields: &[
        s("id"),
        cx("meta", "Meta"),
        s("implicitRules"),
        s("language"),
        cx("text", "Narrative"),
        resa("contained"),
        cxa("extension", "Extension"),
        cxa("modifierExtension", "Extension"),
        s("url"),
        cx("identifier", "Identifier"),
        s("version"),
        s("name"),
        s("title"),
        s("status"),
        b("experimental"),
        s("date"),
        s("publisher"),
        cxa("contact", "ContactDetail"),
        s("description"),
        cxa("useContext", "UsageContext"),
        cxa("jurisdiction", "CodeableConcept"),
        s("purpose"),
        s("copyright"),
        ch("source"),
        ch("target"),
        cxa("group", "ConceptMap.group"),
    ],
};

const CONCEPT_MAP_R5_SPEC: TypeSpec = TypeSpec {
    is_resource: true,
    fields: &[
        s("id"),
        cx("meta", "Meta"),
        s("implicitRules"),
        s("language"),
        cx("text", "Narrative"),
        resa("contained"),
        cxa("extension", "Extension"),
        cxa("modifierExtension", "Extension"),
        s("url"),
        cxa("identifier", "Identifier"),
        s("version"),
        ch("versionAlgorithm"),
        s("name"),
        s("title"),
        s("status"),
        b("experimental"),
        s("date"),
        s("publisher"),
        cxa("contact", "ContactDetail"),
        s("description"),
        cxa("useContext", "UsageContext"),
        cxa("jurisdiction", "CodeableConcept"),
        s("purpose"),
        s("copyright"),
        s("copyrightLabel"),
        s("approvalDate"),
        s("lastReviewDate"),
        cx("effectivePeriod", "Period"),
        cxa("topic", "CodeableConcept"),
        cxa("author", "ContactDetail"),
        cxa("editor", "ContactDetail"),
        cxa("reviewer", "ContactDetail"),
        cxa("endorser", "ContactDetail"),
        cxa("relatedArtifact", "RelatedArtifact"),
        cxa("property", "ConceptMap.property"),
        cxa("additionalAttribute", "ConceptMap.additionalAttribute"),
        ch("sourceScope"),
        ch("targetScope"),
        cxa("group", "ConceptMap.group"),
    ],
};

const CONCEPT_MAP_PROPERTY_SPEC: TypeSpec = TypeSpec {
    is_resource: false,
    fields: &[
        attr("id"),
        cxa("extension", "Extension"),
        cxa("modifierExtension", "Extension"),
        s("code"),
        s("uri"),
        s("description"),
        s("type"),
        s("system"),
    ],
};

const CONCEPT_MAP_ADDITIONAL_ATTR_SPEC: TypeSpec = TypeSpec {
    is_resource: false,
    fields: &[
        attr("id"),
        cxa("extension", "Extension"),
        cxa("modifierExtension", "Extension"),
        s("code"),
        s("uri"),
        s("description"),
        s("type"),
    ],
};

const CONCEPT_MAP_GROUP_SPEC: TypeSpec = TypeSpec {
    is_resource: false,
    fields: &[
        attr("id"),
        cxa("extension", "Extension"),
        cxa("modifierExtension", "Extension"),
        s("source"),
        s("sourceVersion"),
        s("target"),
        s("targetVersion"),
        cxa("element", "ConceptMap.group.element"),
        cx("unmapped", "ConceptMap.group.unmapped"),
    ],
};

const CONCEPT_MAP_GROUP_ELEMENT_SPEC: TypeSpec = TypeSpec {
    is_resource: false,
    fields: &[
        attr("id"),
        cxa("extension", "Extension"),
        cxa("modifierExtension", "Extension"),
        s("code"),
        s("display"),
        s("valueSet"),
        b("noMap"),
        cxa("target", "ConceptMap.group.element.target"),
    ],
};

const CONCEPT_MAP_GROUP_TARGET_SPEC: TypeSpec = TypeSpec {
    is_resource: false,
    fields: &[
        attr("id"),
        cxa("extension", "Extension"),
        cxa("modifierExtension", "Extension"),
        s("code"),
        s("display"),
        s("valueSet"),
        s("equivalence"),
        s("relationship"),
        s("comment"),
        cxa("property", "ConceptMap.group.element.target.property"),
        cxa("dependsOn", "ConceptMap.group.element.target.dependsOn"),
        cxa("product", "ConceptMap.group.element.target.dependsOn"),
    ],
};

const CONCEPT_MAP_TARGET_PROPERTY_SPEC: TypeSpec = TypeSpec {
    is_resource: false,
    fields: &[
        attr("id"),
        cxa("extension", "Extension"),
        cxa("modifierExtension", "Extension"),
        s("code"),
        ch("value"),
    ],
};

const CONCEPT_MAP_DEPENDS_ON_R3_SPEC: TypeSpec = TypeSpec {
    is_resource: false,
    fields: &[
        attr("id"),
        cxa("extension", "Extension"),
        cxa("modifierExtension", "Extension"),
        s("property"),
        s("system"),
        s("code"),
        s("display"),
    ],
};

const CONCEPT_MAP_DEPENDS_ON_R4_SPEC: TypeSpec = TypeSpec {
    is_resource: false,
    fields: &[
        attr("id"),
        cxa("extension", "Extension"),
        cxa("modifierExtension", "Extension"),
        s("property"),
        s("system"),
        s("value"),
        s("display"),
    ],
};

const CONCEPT_MAP_DEPENDS_ON_R5_SPEC: TypeSpec = TypeSpec {
    is_resource: false,
    fields: &[
        attr("id"),
        cxa("extension", "Extension"),
        cxa("modifierExtension", "Extension"),
        s("attribute"),
        ch("value"),
        s("valueSet"),
    ],
};

const CONCEPT_MAP_UNMAPPED_SPEC: TypeSpec = TypeSpec {
    is_resource: false,
    fields: &[
        attr("id"),
        cxa("extension", "Extension"),
        cxa("modifierExtension", "Extension"),
        s("mode"),
        s("code"),
        s("display"),
        s("valueSet"),
        s("relationship"),
        s("url"),
        s("otherMap"),
    ],
};

const CAPABILITY_STATEMENT_R3_SPEC: TypeSpec = TypeSpec {
    is_resource: true,
    fields: &[
        s("id"),
        cx("meta", "Meta"),
        s("implicitRules"),
        s("language"),
        cx("text", "Narrative"),
        resa("contained"),
        cxa("extension", "Extension"),
        cxa("modifierExtension", "Extension"),
        s("url"),
        cx("identifier", "Identifier"),
        s("version"),
        s("name"),
        s("title"),
        s("status"),
        b("experimental"),
        s("date"),
        s("publisher"),
        cxa("contact", "ContactDetail"),
        s("description"),
        cxa("useContext", "UsageContext"),
        cxa("jurisdiction", "CodeableConcept"),
        s("purpose"),
        s("copyright"),
        s("kind"),
        sa("instantiates"),
        cx("software", "CapabilityStatement.software"),
        cx("implementation", "CapabilityStatement.implementation"),
        s("fhirVersion"),
        s("acceptUnknown"),
        sa("format"),
        sa("patchFormat"),
        sa("implementationGuide"),
        cxa("rest", "CapabilityStatement.rest"),
        cxa("messaging", "CapabilityStatement.messaging"),
        cxa("document", "CapabilityStatement.document"),
    ],
};

const CAPABILITY_STATEMENT_SPEC: TypeSpec = TypeSpec {
    is_resource: true,
    fields: &[
        s("id"),
        cx("meta", "Meta"),
        s("implicitRules"),
        s("language"),
        cx("text", "Narrative"),
        resa("contained"),
        cxa("extension", "Extension"),
        cxa("modifierExtension", "Extension"),
        s("url"),
        cxa("identifier", "Identifier"),
        s("version"),
        ch("versionAlgorithm"),
        s("name"),
        s("title"),
        s("status"),
        b("experimental"),
        s("date"),
        s("publisher"),
        cxa("contact", "ContactDetail"),
        s("description"),
        cxa("useContext", "UsageContext"),
        cxa("jurisdiction", "CodeableConcept"),
        s("purpose"),
        s("copyright"),
        s("copyrightLabel"),
        s("kind"),
        sa("instantiates"),
        sa("imports"),
        cx("software", "CapabilityStatement.software"),
        cx("implementation", "CapabilityStatement.implementation"),
        s("fhirVersion"),
        sa("format"),
        sa("patchFormat"),
        sa("acceptLanguage"),
        sa("implementationGuide"),
        cxa("rest", "CapabilityStatement.rest"),
        cxa("messaging", "CapabilityStatement.messaging"),
        cxa("document", "CapabilityStatement.document"),
    ],
};

const CAPABILITY_STATEMENT_SOFTWARE_SPEC: TypeSpec = TypeSpec {
    is_resource: false,
    fields: &[
        attr("id"),
        cxa("extension", "Extension"),
        cxa("modifierExtension", "Extension"),
        s("name"),
        s("version"),
        s("releaseDate"),
    ],
};

const CAPABILITY_STATEMENT_IMPL_SPEC: TypeSpec = TypeSpec {
    is_resource: false,
    fields: &[
        attr("id"),
        cxa("extension", "Extension"),
        cxa("modifierExtension", "Extension"),
        s("description"),
        s("url"),
        cx("custodian", "Reference"),
    ],
};

const CAPABILITY_STATEMENT_REST_SPEC: TypeSpec = TypeSpec {
    is_resource: false,
    fields: &[
        attr("id"),
        cxa("extension", "Extension"),
        cxa("modifierExtension", "Extension"),
        s("mode"),
        s("documentation"),
        cx("security", "CapabilityStatement.rest.security"),
        cxa("resource", "CapabilityStatement.rest.resource"),
        cxa(
            "interaction",
            "CapabilityStatement.rest.resource.interaction",
        ),
        cxa(
            "searchParam",
            "CapabilityStatement.rest.resource.searchParam",
        ),
        cxa("operation", "CapabilityStatement.rest.resource.operation"),
        sa("compartment"),
    ],
};

const CAPABILITY_STATEMENT_SECURITY_SPEC: TypeSpec = TypeSpec {
    is_resource: false,
    fields: &[
        attr("id"),
        cxa("extension", "Extension"),
        cxa("modifierExtension", "Extension"),
        b("cors"),
        cxa("service", "CodeableConcept"),
        s("description"),
    ],
};

const CAPABILITY_STATEMENT_RESOURCE_SPEC: TypeSpec = TypeSpec {
    is_resource: false,
    fields: &[
        attr("id"),
        cxa("extension", "Extension"),
        cxa("modifierExtension", "Extension"),
        s("type"),
        s("profile"),
        sa("supportedProfile"),
        s("documentation"),
        cxa(
            "interaction",
            "CapabilityStatement.rest.resource.interaction",
        ),
        s("versioning"),
        b("readHistory"),
        b("updateCreate"),
        b("conditionalCreate"),
        s("conditionalRead"),
        b("conditionalUpdate"),
        b("conditionalPatch"),
        s("conditionalDelete"),
        sa("referencePolicy"),
        sa("searchInclude"),
        sa("searchRevInclude"),
        cxa(
            "searchParam",
            "CapabilityStatement.rest.resource.searchParam",
        ),
        cxa("operation", "CapabilityStatement.rest.resource.operation"),
    ],
};

const CAPABILITY_STATEMENT_INTERACTION_SPEC: TypeSpec = TypeSpec {
    is_resource: false,
    fields: &[
        attr("id"),
        cxa("extension", "Extension"),
        cxa("modifierExtension", "Extension"),
        s("code"),
        s("documentation"),
    ],
};

const CAPABILITY_STATEMENT_SEARCH_PARAM_SPEC: TypeSpec = TypeSpec {
    is_resource: false,
    fields: &[
        attr("id"),
        cxa("extension", "Extension"),
        cxa("modifierExtension", "Extension"),
        s("name"),
        s("definition"),
        s("type"),
        s("documentation"),
    ],
};

const CAPABILITY_STATEMENT_OPERATION_R3_SPEC: TypeSpec = TypeSpec {
    is_resource: false,
    fields: &[
        attr("id"),
        cxa("extension", "Extension"),
        cxa("modifierExtension", "Extension"),
        s("name"),
        cx("definition", "Reference"),
    ],
};

const CAPABILITY_STATEMENT_OPERATION_SPEC: TypeSpec = TypeSpec {
    is_resource: false,
    fields: &[
        attr("id"),
        cxa("extension", "Extension"),
        cxa("modifierExtension", "Extension"),
        s("name"),
        s("definition"),
        s("documentation"),
    ],
};

const CAPABILITY_STATEMENT_MESSAGING_SPEC: TypeSpec = TypeSpec {
    is_resource: false,
    fields: &[
        attr("id"),
        cxa("extension", "Extension"),
        cxa("modifierExtension", "Extension"),
        cxa("endpoint", "CapabilityStatement.messaging.endpoint"),
        uint("reliableCache"),
        s("documentation"),
        cxa(
            "supportedMessage",
            "CapabilityStatement.messaging.supportedMessage",
        ),
    ],
};

const CAPABILITY_STATEMENT_ENDPOINT_SPEC: TypeSpec = TypeSpec {
    is_resource: false,
    fields: &[
        attr("id"),
        cxa("extension", "Extension"),
        cxa("modifierExtension", "Extension"),
        cx("protocol", "Coding"),
        s("address"),
    ],
};

const CAPABILITY_STATEMENT_MESSAGE_SPEC: TypeSpec = TypeSpec {
    is_resource: false,
    fields: &[
        attr("id"),
        cxa("extension", "Extension"),
        cxa("modifierExtension", "Extension"),
        s("mode"),
        s("definition"),
    ],
};

const CAPABILITY_STATEMENT_DOCUMENT_SPEC: TypeSpec = TypeSpec {
    is_resource: false,
    fields: &[
        attr("id"),
        cxa("extension", "Extension"),
        cxa("modifierExtension", "Extension"),
        s("mode"),
        s("documentation"),
        s("profile"),
    ],
};

const TERMINOLOGY_CAPABILITIES_SPEC: TypeSpec = TypeSpec {
    is_resource: true,
    fields: &[
        s("id"),
        cx("meta", "Meta"),
        s("implicitRules"),
        s("language"),
        cx("text", "Narrative"),
        resa("contained"),
        cxa("extension", "Extension"),
        cxa("modifierExtension", "Extension"),
        s("url"),
        cxa("identifier", "Identifier"),
        s("version"),
        ch("versionAlgorithm"),
        s("name"),
        s("title"),
        s("status"),
        b("experimental"),
        s("date"),
        s("publisher"),
        cxa("contact", "ContactDetail"),
        s("description"),
        cxa("useContext", "UsageContext"),
        cxa("jurisdiction", "CodeableConcept"),
        s("purpose"),
        s("copyright"),
        s("copyrightLabel"),
        s("kind"),
        cx("software", "TerminologyCapabilities.software"),
        cx("implementation", "TerminologyCapabilities.implementation"),
        b("lockedDate"),
        cxa("codeSystem", "TerminologyCapabilities.codeSystem"),
        cx("expansion", "TerminologyCapabilities.expansion"),
        s("codeSearch"),
        cx("validateCode", "TerminologyCapabilities.validateCode"),
        cx("translation", "TerminologyCapabilities.translation"),
        cx("closure", "TerminologyCapabilities.closure"),
    ],
};

const TC_SOFTWARE_SPEC: TypeSpec = TypeSpec {
    is_resource: false,
    fields: &[
        attr("id"),
        cxa("extension", "Extension"),
        cxa("modifierExtension", "Extension"),
        s("name"),
        s("version"),
    ],
};

const TC_IMPL_SPEC: TypeSpec = TypeSpec {
    is_resource: false,
    fields: &[
        attr("id"),
        cxa("extension", "Extension"),
        cxa("modifierExtension", "Extension"),
        s("description"),
        s("url"),
    ],
};

const TC_CODE_SYSTEM_SPEC: TypeSpec = TypeSpec {
    is_resource: false,
    fields: &[
        attr("id"),
        cxa("extension", "Extension"),
        cxa("modifierExtension", "Extension"),
        s("uri"),
        cxa("version", "TerminologyCapabilities.codeSystem.version"),
        s("content"),
        b("subsumption"),
    ],
};

const TC_CODE_SYSTEM_VERSION_SPEC: TypeSpec = TypeSpec {
    is_resource: false,
    fields: &[
        attr("id"),
        cxa("extension", "Extension"),
        cxa("modifierExtension", "Extension"),
        s("code"),
        b("isDefault"),
        b("compositional"),
        sa("language"),
        cxa(
            "filter",
            "TerminologyCapabilities.codeSystem.version.filter",
        ),
        sa("property"),
    ],
};

const TC_CODE_SYSTEM_FILTER_SPEC: TypeSpec = TypeSpec {
    is_resource: false,
    fields: &[
        attr("id"),
        cxa("extension", "Extension"),
        cxa("modifierExtension", "Extension"),
        s("code"),
        sa("op"),
    ],
};

const TC_EXPANSION_SPEC: TypeSpec = TypeSpec {
    is_resource: false,
    fields: &[
        attr("id"),
        cxa("extension", "Extension"),
        cxa("modifierExtension", "Extension"),
        b("hierarchical"),
        b("paging"),
        b("incomplete"),
        cxa("parameter", "TerminologyCapabilities.expansion.parameter"),
        s("textFilter"),
    ],
};

const TC_EXPANSION_PARAM_SPEC: TypeSpec = TypeSpec {
    is_resource: false,
    fields: &[
        attr("id"),
        cxa("extension", "Extension"),
        cxa("modifierExtension", "Extension"),
        s("name"),
        s("documentation"),
    ],
};

const TC_VALIDATE_CODE_SPEC: TypeSpec = TypeSpec {
    is_resource: false,
    fields: &[
        attr("id"),
        cxa("extension", "Extension"),
        cxa("modifierExtension", "Extension"),
        b("translations"),
    ],
};

const TC_TRANSLATION_SPEC: TypeSpec = TypeSpec {
    is_resource: false,
    fields: &[
        attr("id"),
        cxa("extension", "Extension"),
        cxa("modifierExtension", "Extension"),
        b("needsMap"),
    ],
};

const TC_CLOSURE_SPEC: TypeSpec = TypeSpec {
    is_resource: false,
    fields: &[
        attr("id"),
        cxa("extension", "Extension"),
        cxa("modifierExtension", "Extension"),
        b("translation"),
    ],
};

const BUNDLE_SPEC: TypeSpec = TypeSpec {
    is_resource: true,
    fields: &[
        s("id"),
        cx("meta", "Meta"),
        s("implicitRules"),
        s("language"),
        cx("identifier", "Identifier"),
        s("type"),
        s("timestamp"),
        uint("total"),
        cxa("link", "Bundle.link"),
        cxa("entry", "Bundle.entry"),
        cx("signature", "Signature"),
        res("issues"),
    ],
};

const BUNDLE_LINK_SPEC: TypeSpec = TypeSpec {
    is_resource: false,
    fields: &[
        attr("id"),
        cxa("extension", "Extension"),
        cxa("modifierExtension", "Extension"),
        s("relation"),
        s("url"),
    ],
};

const BUNDLE_ENTRY_SPEC: TypeSpec = TypeSpec {
    is_resource: false,
    fields: &[
        attr("id"),
        cxa("extension", "Extension"),
        cxa("modifierExtension", "Extension"),
        cxa("link", "Bundle.link"),
        s("fullUrl"),
        res("resource"),
        cx("search", "Bundle.entry.search"),
        cx("request", "Bundle.entry.request"),
        cx("response", "Bundle.entry.response"),
    ],
};

const BUNDLE_ENTRY_SEARCH_SPEC: TypeSpec = TypeSpec {
    is_resource: false,
    fields: &[
        attr("id"),
        cxa("extension", "Extension"),
        cxa("modifierExtension", "Extension"),
        s("mode"),
        dec("score"),
    ],
};

const BUNDLE_ENTRY_REQUEST_SPEC: TypeSpec = TypeSpec {
    is_resource: false,
    fields: &[
        attr("id"),
        cxa("extension", "Extension"),
        cxa("modifierExtension", "Extension"),
        s("method"),
        s("url"),
        s("ifNoneMatch"),
        s("ifModifiedSince"),
        s("ifMatch"),
        s("ifNoneExist"),
    ],
};

const BUNDLE_ENTRY_RESPONSE_SPEC: TypeSpec = TypeSpec {
    is_resource: false,
    fields: &[
        attr("id"),
        cxa("extension", "Extension"),
        cxa("modifierExtension", "Extension"),
        s("status"),
        s("location"),
        s("etag"),
        s("lastModified"),
        res("outcome"),
    ],
};

const NAMING_SYSTEM_SPEC: TypeSpec = TypeSpec {
    is_resource: true,
    fields: &[
        s("id"),
        cx("meta", "Meta"),
        s("implicitRules"),
        s("language"),
        cx("text", "Narrative"),
        resa("contained"),
        cxa("extension", "Extension"),
        cxa("modifierExtension", "Extension"),
        s("url"),
        cxa("identifier", "Identifier"),
        s("version"),
        ch("versionAlgorithm"),
        s("name"),
        s("title"),
        s("status"),
        s("kind"),
        b("experimental"),
        s("date"),
        s("publisher"),
        cxa("contact", "ContactDetail"),
        s("responsible"),
        cx("type", "CodeableConcept"),
        s("description"),
        cxa("useContext", "UsageContext"),
        cxa("jurisdiction", "CodeableConcept"),
        s("purpose"),
        s("copyright"),
        s("copyrightLabel"),
        s("approvalDate"),
        s("lastReviewDate"),
        cx("effectivePeriod", "Period"),
        cxa("topic", "CodeableConcept"),
        cxa("author", "ContactDetail"),
        cxa("editor", "ContactDetail"),
        cxa("reviewer", "ContactDetail"),
        cxa("endorser", "ContactDetail"),
        cxa("relatedArtifact", "RelatedArtifact"),
        s("usage"),
        cxa("uniqueId", "NamingSystem.uniqueId"),
    ],
};

const NAMING_SYSTEM_UNIQUE_ID_SPEC: TypeSpec = TypeSpec {
    is_resource: false,
    fields: &[
        attr("id"),
        cxa("extension", "Extension"),
        cxa("modifierExtension", "Extension"),
        s("type"),
        s("value"),
        b("preferred"),
        s("comment"),
        cx("period", "Period"),
        b("authoritative"),
    ],
};

// --- Complex Datatypes ---

pub(super) const EXTENSION_SPEC: TypeSpec = TypeSpec {
    is_resource: false,
    fields: &[
        attr("id"),
        cxa("extension", "Extension"),
        attr("url"),
        ch("value"),
    ],
};

const CODING_SPEC: TypeSpec = TypeSpec {
    is_resource: false,
    fields: &[
        attr("id"),
        cxa("extension", "Extension"),
        s("system"),
        s("version"),
        s("code"),
        s("display"),
        b("userSelected"),
    ],
};

const CODEABLE_CONCEPT_SPEC: TypeSpec = TypeSpec {
    is_resource: false,
    fields: &[
        attr("id"),
        cxa("extension", "Extension"),
        cxa("coding", "Coding"),
        s("text"),
    ],
};

const IDENTIFIER_SPEC: TypeSpec = TypeSpec {
    is_resource: false,
    fields: &[
        attr("id"),
        cxa("extension", "Extension"),
        s("use"),
        cx("type", "CodeableConcept"),
        s("system"),
        s("value"),
        cx("period", "Period"),
        cx("assigner", "Reference"),
    ],
};

const CONTACT_DETAIL_SPEC: TypeSpec = TypeSpec {
    is_resource: false,
    fields: &[
        attr("id"),
        cxa("extension", "Extension"),
        s("name"),
        cxa("telecom", "ContactPoint"),
    ],
};

const CONTACT_POINT_SPEC: TypeSpec = TypeSpec {
    is_resource: false,
    fields: &[
        attr("id"),
        cxa("extension", "Extension"),
        s("system"),
        s("value"),
        s("use"),
        pos("rank"),
        cx("period", "Period"),
    ],
};

const USAGE_CONTEXT_SPEC: TypeSpec = TypeSpec {
    is_resource: false,
    fields: &[
        attr("id"),
        cxa("extension", "Extension"),
        cx("code", "Coding"),
        ch("value"),
    ],
};

const QUANTITY_SPEC: TypeSpec = TypeSpec {
    is_resource: false,
    fields: &[
        attr("id"),
        cxa("extension", "Extension"),
        dec("value"),
        s("comparator"),
        s("unit"),
        s("system"),
        s("code"),
    ],
};

const PERIOD_SPEC: TypeSpec = TypeSpec {
    is_resource: false,
    fields: &[
        attr("id"),
        cxa("extension", "Extension"),
        s("start"),
        s("end"),
    ],
};

const REFERENCE_SPEC: TypeSpec = TypeSpec {
    is_resource: false,
    fields: &[
        attr("id"),
        cxa("extension", "Extension"),
        s("reference"),
        s("type"),
        cx("identifier", "Identifier"),
        s("display"),
    ],
};

const META_SPEC: TypeSpec = TypeSpec {
    is_resource: false,
    fields: &[
        attr("id"),
        cxa("extension", "Extension"),
        s("versionId"),
        s("lastUpdated"),
        s("source"),
        sa("profile"),
        cxa("security", "Coding"),
        cxa("tag", "Coding"),
    ],
};

const NARRATIVE_SPEC: TypeSpec = TypeSpec {
    is_resource: false,
    fields: &[
        attr("id"),
        cxa("extension", "Extension"),
        s("status"),
        xhtml("div"),
    ],
};

const RELATED_ARTIFACT_SPEC: TypeSpec = TypeSpec {
    is_resource: false,
    fields: &[
        attr("id"),
        cxa("extension", "Extension"),
        s("type"),
        cxa("classifier", "CodeableConcept"),
        s("label"),
        s("display"),
        s("citation"),
        s("url"),
        cx("document", "Attachment"),
        s("resource"),
        cx("resourceReference", "Reference"),
        s("publicationStatus"),
        s("publicationDate"),
    ],
};

const SIGNATURE_SPEC: TypeSpec = TypeSpec {
    is_resource: false,
    fields: &[
        attr("id"),
        cxa("extension", "Extension"),
        cxa("type", "Coding"),
        s("when"),
        cx("who", "Reference"),
        cx("onBehalfOf", "Reference"),
        s("targetFormat"),
        s("sigFormat"),
        s("data"),
    ],
};

const RANGE_SPEC: TypeSpec = TypeSpec {
    is_resource: false,
    fields: &[
        attr("id"),
        cxa("extension", "Extension"),
        cx("low", "Quantity"),
        cx("high", "Quantity"),
    ],
};

const RATIO_SPEC: TypeSpec = TypeSpec {
    is_resource: false,
    fields: &[
        attr("id"),
        cxa("extension", "Extension"),
        cx("numerator", "Quantity"),
        cx("denominator", "Quantity"),
    ],
};

const RATIO_RANGE_SPEC: TypeSpec = TypeSpec {
    is_resource: false,
    fields: &[
        attr("id"),
        cxa("extension", "Extension"),
        cx("lowNumerator", "Quantity"),
        cx("highNumerator", "Quantity"),
        cx("denominator", "Quantity"),
    ],
};

const HUMAN_NAME_SPEC: TypeSpec = TypeSpec {
    is_resource: false,
    fields: &[
        attr("id"),
        cxa("extension", "Extension"),
        s("use"),
        s("text"),
        s("family"),
        sa("given"),
        sa("prefix"),
        sa("suffix"),
        cx("period", "Period"),
    ],
};

const ADDRESS_SPEC: TypeSpec = TypeSpec {
    is_resource: false,
    fields: &[
        attr("id"),
        cxa("extension", "Extension"),
        s("use"),
        s("type"),
        s("text"),
        sa("line"),
        s("city"),
        s("district"),
        s("state"),
        s("postalCode"),
        s("country"),
        cx("period", "Period"),
    ],
};

const ATTACHMENT_R4_SPEC: TypeSpec = TypeSpec {
    is_resource: false,
    fields: &[
        attr("id"),
        cxa("extension", "Extension"),
        s("contentType"),
        s("language"),
        s("data"),
        s("url"),
        uint("size"),
        s("hash"),
        s("title"),
        s("creation"),
    ],
};

const ATTACHMENT_R5_SPEC: TypeSpec = TypeSpec {
    is_resource: false,
    fields: &[
        attr("id"),
        cxa("extension", "Extension"),
        s("contentType"),
        s("language"),
        s("data"),
        s("url"),
        s("size"),
        s("hash"),
        s("title"),
        s("creation"),
        pos("height"),
        pos("width"),
        pos("frames"),
        dec("duration"),
        pos("pages"),
    ],
};

const MONEY_SPEC: TypeSpec = TypeSpec {
    is_resource: false,
    fields: &[
        attr("id"),
        cxa("extension", "Extension"),
        dec("value"),
        s("currency"),
    ],
};

const EXPRESSION_SPEC: TypeSpec = TypeSpec {
    is_resource: false,
    fields: &[
        attr("id"),
        cxa("extension", "Extension"),
        s("description"),
        s("name"),
        s("language"),
        s("expression"),
        s("reference"),
    ],
};

const TIMING_SPEC: TypeSpec = TypeSpec {
    is_resource: false,
    fields: &[
        attr("id"),
        cxa("extension", "Extension"),
        cxa("modifierExtension", "Extension"),
        sa("event"),
        cx("repeat", "Timing.repeat"),
        cx("code", "CodeableConcept"),
    ],
};

const TIMING_REPEAT_SPEC: TypeSpec = TypeSpec {
    is_resource: false,
    fields: &[
        attr("id"),
        cxa("extension", "Extension"),
        ch("bounds"),
        pos("count"),
        pos("countMax"),
        dec("duration"),
        dec("durationMax"),
        s("durationUnit"),
        pos("frequency"),
        pos("frequencyMax"),
        dec("period"),
        dec("periodMax"),
        s("periodUnit"),
        sa("dayOfWeek"),
        sa("timeOfDay"),
        sa("when"),
        uint("offset"),
    ],
};

const PARAMETER_DEFINITION_SPEC: TypeSpec = TypeSpec {
    is_resource: false,
    fields: &[
        attr("id"),
        cxa("extension", "Extension"),
        s("name"),
        s("use"),
        int("min"),
        s("max"),
        s("documentation"),
        s("type"),
        s("profile"),
    ],
};

const DATA_REQUIREMENT_SPEC: TypeSpec = TypeSpec {
    is_resource: false,
    fields: &[
        attr("id"),
        cxa("extension", "Extension"),
        s("type"),
        sa("profile"),
        ch("subject"),
        sa("mustSupport"),
        cxa("codeFilter", "DataRequirement.codeFilter"),
        cxa("dateFilter", "DataRequirement.dateFilter"),
        cxa("valueFilter", "DataRequirement.valueFilter"),
        pos("limit"),
        cxa("sort", "DataRequirement.sort"),
    ],
};

const DATA_REQUIREMENT_CODE_FILTER_SPEC: TypeSpec = TypeSpec {
    is_resource: false,
    fields: &[
        attr("id"),
        cxa("extension", "Extension"),
        s("path"),
        s("searchParam"),
        s("valueSet"),
        cxa("code", "Coding"),
    ],
};

const DATA_REQUIREMENT_DATE_FILTER_SPEC: TypeSpec = TypeSpec {
    is_resource: false,
    fields: &[
        attr("id"),
        cxa("extension", "Extension"),
        s("path"),
        s("searchParam"),
        ch("value"),
    ],
};

const DATA_REQUIREMENT_VALUE_FILTER_SPEC: TypeSpec = TypeSpec {
    is_resource: false,
    fields: &[
        attr("id"),
        cxa("extension", "Extension"),
        s("path"),
        s("searchParam"),
        s("comparator"),
        ch("value"),
    ],
};

const DATA_REQUIREMENT_SORT_SPEC: TypeSpec = TypeSpec {
    is_resource: false,
    fields: &[
        attr("id"),
        cxa("extension", "Extension"),
        s("path"),
        s("direction"),
    ],
};

const TRIGGER_DEFINITION_SPEC: TypeSpec = TypeSpec {
    is_resource: false,
    fields: &[
        attr("id"),
        cxa("extension", "Extension"),
        s("type"),
        s("name"),
        cx("code", "CodeableConcept"),
        s("subscriptionTopic"),
        ch("timing"),
        cxa("data", "DataRequirement"),
        cx("condition", "Expression"),
    ],
};

const CODEABLE_REFERENCE_SPEC: TypeSpec = TypeSpec {
    is_resource: false,
    fields: &[
        attr("id"),
        cxa("extension", "Extension"),
        cx("concept", "CodeableConcept"),
        cx("reference", "Reference"),
    ],
};

const AVAILABILITY_SPEC: TypeSpec = TypeSpec {
    is_resource: false,
    fields: &[
        attr("id"),
        cxa("extension", "Extension"),
        cxa("availableTime", "Availability.availableTime"),
        cxa("notAvailableTime", "Availability.notAvailableTime"),
    ],
};

const AVAILABILITY_AVAILABLE_SPEC: TypeSpec = TypeSpec {
    is_resource: false,
    fields: &[
        attr("id"),
        cxa("extension", "Extension"),
        sa("daysOfWeek"),
        b("allDay"),
        s("availableStartTime"),
        s("availableEndTime"),
    ],
};

const AVAILABILITY_NOT_AVAILABLE_SPEC: TypeSpec = TypeSpec {
    is_resource: false,
    fields: &[
        attr("id"),
        cxa("extension", "Extension"),
        s("description"),
        cx("during", "Period"),
    ],
};

const EXTENDED_CONTACT_DETAIL_SPEC: TypeSpec = TypeSpec {
    is_resource: false,
    fields: &[
        attr("id"),
        cxa("extension", "Extension"),
        cx("purpose", "CodeableConcept"),
        cxa("name", "HumanName"),
        cxa("telecom", "ContactPoint"),
        cx("address", "Address"),
        cx("organization", "Reference"),
        cx("period", "Period"),
    ],
};

const ANNOTATION_SPEC: TypeSpec = TypeSpec {
    is_resource: false,
    fields: &[
        attr("id"),
        cxa("extension", "Extension"),
        ch("author"),
        s("time"),
        s("text"),
    ],
};

pub(super) const GENERIC_DOMAIN_RESOURCE_SPEC: TypeSpec = TypeSpec {
    is_resource: true,
    fields: &[
        s("id"),
        cx("meta", "Meta"),
        s("implicitRules"),
        s("language"),
        cx("text", "Narrative"),
        resa("contained"),
        cxa("extension", "Extension"),
        cxa("modifierExtension", "Extension"),
    ],
};

pub(super) const GENERIC_ELEMENT_SPEC: TypeSpec = TypeSpec {
    is_resource: false,
    fields: &[
        attr("id"),
        cxa("extension", "Extension"),
        cxa("modifierExtension", "Extension"),
    ],
};

pub(super) fn lookup_type(name: &str, release: Release) -> Option<&'static TypeSpec> {
    Some(match name {
        // Resources
        "Parameters" => &PARAMETERS_SPEC,
        "Parameters.parameter" => &PARAMETERS_PARAMETER_SPEC,
        "OperationOutcome" => &OPERATION_OUTCOME_SPEC,
        "OperationOutcome.issue" => &OPERATION_OUTCOME_ISSUE_SPEC,
        "ValueSet" => &VALUE_SET_SPEC,
        "ValueSet.compose" => &VALUE_SET_COMPOSE_SPEC,
        "ValueSet.compose.include" => &VALUE_SET_COMPOSE_INCLUDE_SPEC,
        "ValueSet.compose.include.concept" => &VALUE_SET_COMPOSE_CONCEPT_SPEC,
        "ValueSet.compose.include.filter" => match release {
            Release::R3 | Release::R4 | Release::R5 => &VALUE_SET_COMPOSE_FILTER_SPEC,
            Release::R6 => &VALUE_SET_COMPOSE_FILTER_R6_SPEC,
        },
        "ValueSet.expansion" => &VALUE_SET_EXPANSION_SPEC,
        "ValueSet.expansion.parameter" => match release {
            Release::R3 => &VALUE_SET_EXPANSION_PARAMETER_R3_SPEC,
            Release::R4 | Release::R5 | Release::R6 => &VALUE_SET_EXPANSION_PARAMETER_SPEC,
        },
        "ValueSet.expansion.property" => &VALUE_SET_EXPANSION_PROPERTY_SPEC,
        "ValueSet.expansion.contains" => &VALUE_SET_EXPANSION_CONTAINS_SPEC,
        "ValueSet.expansion.contains.property" => &VALUE_SET_EXPANSION_CONTAINS_PROPERTY_SPEC,
        "ValueSet.expansion.contains.property.subProperty" => {
            &VALUE_SET_EXPANSION_CONTAINS_SUBPROPERTY_SPEC
        }
        "ValueSet.scope" => &VALUE_SET_SCOPE_SPEC,
        "CodeSystem" => match release {
            Release::R3 => &CODE_SYSTEM_R3_SPEC,
            Release::R4 | Release::R5 | Release::R6 => &CODE_SYSTEM_SPEC,
        },
        "CodeSystem.filter" => &CODE_SYSTEM_FILTER_SPEC,
        "CodeSystem.property" => &CODE_SYSTEM_PROPERTY_SPEC,
        "CodeSystem.concept" => &CODE_SYSTEM_CONCEPT_SPEC,
        "CodeSystem.concept.designation" => &DESIGNATION_SPEC,
        "CodeSystem.concept.property" => match release {
            Release::R3 => &CODE_SYSTEM_CONCEPT_PROPERTY_R3_SPEC,
            Release::R4 | Release::R5 | Release::R6 => &CODE_SYSTEM_CONCEPT_PROPERTY_SPEC,
        },
        "ConceptMap" => match release {
            Release::R3 | Release::R4 => &CONCEPT_MAP_R4_SPEC,
            Release::R5 | Release::R6 => &CONCEPT_MAP_R5_SPEC,
        },
        "ConceptMap.property" => &CONCEPT_MAP_PROPERTY_SPEC,
        "ConceptMap.additionalAttribute" => &CONCEPT_MAP_ADDITIONAL_ATTR_SPEC,
        "ConceptMap.group" => &CONCEPT_MAP_GROUP_SPEC,
        "ConceptMap.group.element" => &CONCEPT_MAP_GROUP_ELEMENT_SPEC,
        "ConceptMap.group.element.target" => &CONCEPT_MAP_GROUP_TARGET_SPEC,
        "ConceptMap.group.element.target.property" => &CONCEPT_MAP_TARGET_PROPERTY_SPEC,
        "ConceptMap.group.element.target.dependsOn" => match release {
            Release::R3 => &CONCEPT_MAP_DEPENDS_ON_R3_SPEC,
            Release::R4 => &CONCEPT_MAP_DEPENDS_ON_R4_SPEC,
            Release::R5 | Release::R6 => &CONCEPT_MAP_DEPENDS_ON_R5_SPEC,
        },
        "ConceptMap.group.unmapped" => &CONCEPT_MAP_UNMAPPED_SPEC,
        "CapabilityStatement" => match release {
            Release::R3 => &CAPABILITY_STATEMENT_R3_SPEC,
            Release::R4 | Release::R5 | Release::R6 => &CAPABILITY_STATEMENT_SPEC,
        },
        "CapabilityStatement.software" => &CAPABILITY_STATEMENT_SOFTWARE_SPEC,
        "CapabilityStatement.implementation" => &CAPABILITY_STATEMENT_IMPL_SPEC,
        "CapabilityStatement.rest" => &CAPABILITY_STATEMENT_REST_SPEC,
        "CapabilityStatement.rest.security" => &CAPABILITY_STATEMENT_SECURITY_SPEC,
        "CapabilityStatement.rest.resource" => &CAPABILITY_STATEMENT_RESOURCE_SPEC,
        "CapabilityStatement.rest.resource.interaction" => &CAPABILITY_STATEMENT_INTERACTION_SPEC,
        "CapabilityStatement.rest.resource.searchParam" => &CAPABILITY_STATEMENT_SEARCH_PARAM_SPEC,
        "CapabilityStatement.rest.resource.operation" => match release {
            Release::R3 => &CAPABILITY_STATEMENT_OPERATION_R3_SPEC,
            Release::R4 | Release::R5 | Release::R6 => &CAPABILITY_STATEMENT_OPERATION_SPEC,
        },
        "CapabilityStatement.messaging" => &CAPABILITY_STATEMENT_MESSAGING_SPEC,
        "CapabilityStatement.messaging.endpoint" => &CAPABILITY_STATEMENT_ENDPOINT_SPEC,
        "CapabilityStatement.messaging.supportedMessage" => &CAPABILITY_STATEMENT_MESSAGE_SPEC,
        "CapabilityStatement.document" => &CAPABILITY_STATEMENT_DOCUMENT_SPEC,
        "TerminologyCapabilities" => &TERMINOLOGY_CAPABILITIES_SPEC,
        "TerminologyCapabilities.software" => &TC_SOFTWARE_SPEC,
        "TerminologyCapabilities.implementation" => &TC_IMPL_SPEC,
        "TerminologyCapabilities.codeSystem" => &TC_CODE_SYSTEM_SPEC,
        "TerminologyCapabilities.codeSystem.version" => &TC_CODE_SYSTEM_VERSION_SPEC,
        "TerminologyCapabilities.codeSystem.version.filter" => &TC_CODE_SYSTEM_FILTER_SPEC,
        "TerminologyCapabilities.expansion" => &TC_EXPANSION_SPEC,
        "TerminologyCapabilities.expansion.parameter" => &TC_EXPANSION_PARAM_SPEC,
        "TerminologyCapabilities.validateCode" => &TC_VALIDATE_CODE_SPEC,
        "TerminologyCapabilities.translation" => &TC_TRANSLATION_SPEC,
        "TerminologyCapabilities.closure" => &TC_CLOSURE_SPEC,
        "Bundle" => &BUNDLE_SPEC,
        "Bundle.link" => &BUNDLE_LINK_SPEC,
        "Bundle.entry" => &BUNDLE_ENTRY_SPEC,
        "Bundle.entry.search" => &BUNDLE_ENTRY_SEARCH_SPEC,
        "Bundle.entry.request" => &BUNDLE_ENTRY_REQUEST_SPEC,
        "Bundle.entry.response" => &BUNDLE_ENTRY_RESPONSE_SPEC,
        "NamingSystem" => &NAMING_SYSTEM_SPEC,
        "NamingSystem.uniqueId" => &NAMING_SYSTEM_UNIQUE_ID_SPEC,
        // Complex Datatypes
        "Extension" => &EXTENSION_SPEC,
        "Coding" => &CODING_SPEC,
        "CodeableConcept" => &CODEABLE_CONCEPT_SPEC,
        "Identifier" => &IDENTIFIER_SPEC,
        "ContactDetail" => &CONTACT_DETAIL_SPEC,
        "ContactPoint" => &CONTACT_POINT_SPEC,
        "UsageContext" => &USAGE_CONTEXT_SPEC,
        "Quantity" | "Age" | "Count" | "Distance" | "Duration" | "SimpleQuantity" => &QUANTITY_SPEC,
        "Period" => &PERIOD_SPEC,
        "Reference" => &REFERENCE_SPEC,
        "Meta" => &META_SPEC,
        "Narrative" => &NARRATIVE_SPEC,
        "RelatedArtifact" => &RELATED_ARTIFACT_SPEC,
        "Signature" => &SIGNATURE_SPEC,
        "Range" => &RANGE_SPEC,
        "Ratio" => &RATIO_SPEC,
        "RatioRange" => &RATIO_RANGE_SPEC,
        "HumanName" => &HUMAN_NAME_SPEC,
        "Address" => &ADDRESS_SPEC,
        "Attachment" => match release {
            Release::R3 | Release::R4 => &ATTACHMENT_R4_SPEC,
            Release::R5 | Release::R6 => &ATTACHMENT_R5_SPEC,
        },
        "Money" => &MONEY_SPEC,
        "Expression" => &EXPRESSION_SPEC,
        "Timing" => &TIMING_SPEC,
        "Timing.repeat" => &TIMING_REPEAT_SPEC,
        "ParameterDefinition" => &PARAMETER_DEFINITION_SPEC,
        "DataRequirement" => &DATA_REQUIREMENT_SPEC,
        "DataRequirement.codeFilter" => &DATA_REQUIREMENT_CODE_FILTER_SPEC,
        "DataRequirement.dateFilter" => &DATA_REQUIREMENT_DATE_FILTER_SPEC,
        "DataRequirement.valueFilter" => &DATA_REQUIREMENT_VALUE_FILTER_SPEC,
        "DataRequirement.sort" => &DATA_REQUIREMENT_SORT_SPEC,
        "TriggerDefinition" => &TRIGGER_DEFINITION_SPEC,
        "CodeableReference" => &CODEABLE_REFERENCE_SPEC,
        "Availability" => &AVAILABILITY_SPEC,
        "Availability.availableTime" => &AVAILABILITY_AVAILABLE_SPEC,
        "Availability.notAvailableTime" => &AVAILABILITY_NOT_AVAILABLE_SPEC,
        "ExtendedContactDetail" => &EXTENDED_CONTACT_DETAIL_SPEC,
        "Annotation" => &ANNOTATION_SPEC,
        _ => return None,
    })
}

/// Resolve the FHIR type of a choice element's suffix (e.g. `"Boolean"` in `valueBoolean`,
/// `"Coding"` in `valueCoding`).
pub(super) fn choice_suffix_kind(suffix: &str) -> TypeKind {
    match suffix {
        "Boolean" => TypeKind::Boolean,
        "Integer" => TypeKind::Integer,
        "PositiveInt" => TypeKind::PositiveInt,
        "UnsignedInt" => TypeKind::UnsignedInt,
        "Decimal" => TypeKind::Decimal,
        "Base64Binary" | "Canonical" | "Code" | "Date" | "DateTime" | "Id" | "Instant"
        | "Integer64" | "Markdown" | "Oid" | "String" | "Time" | "Uri" | "Url" | "Uuid" => {
            TypeKind::String
        }
        "Quantity" | "Age" | "Count" | "Distance" | "Duration" | "SimpleQuantity" => {
            TypeKind::Complex("Quantity")
        }
        "Coding" => TypeKind::Complex("Coding"),
        "CodeableConcept" => TypeKind::Complex("CodeableConcept"),
        "Identifier" => TypeKind::Complex("Identifier"),
        "ContactDetail" => TypeKind::Complex("ContactDetail"),
        "ContactPoint" => TypeKind::Complex("ContactPoint"),
        "UsageContext" => TypeKind::Complex("UsageContext"),
        "Period" => TypeKind::Complex("Period"),
        "Reference" => TypeKind::Complex("Reference"),
        "Meta" => TypeKind::Complex("Meta"),
        "Narrative" => TypeKind::Complex("Narrative"),
        "RelatedArtifact" => TypeKind::Complex("RelatedArtifact"),
        "Signature" => TypeKind::Complex("Signature"),
        "Range" => TypeKind::Complex("Range"),
        "Ratio" => TypeKind::Complex("Ratio"),
        "RatioRange" => TypeKind::Complex("RatioRange"),
        "HumanName" => TypeKind::Complex("HumanName"),
        "Address" => TypeKind::Complex("Address"),
        "Attachment" => TypeKind::Complex("Attachment"),
        "Money" => TypeKind::Complex("Money"),
        "Expression" => TypeKind::Complex("Expression"),
        "Timing" => TypeKind::Complex("Timing"),
        "ParameterDefinition" => TypeKind::Complex("ParameterDefinition"),
        "DataRequirement" => TypeKind::Complex("DataRequirement"),
        "TriggerDefinition" => TypeKind::Complex("TriggerDefinition"),
        "CodeableReference" => TypeKind::Complex("CodeableReference"),
        "Availability" => TypeKind::Complex("Availability"),
        "ExtendedContactDetail" => TypeKind::Complex("ExtendedContactDetail"),
        "Annotation" => TypeKind::Complex("Annotation"),
        _ => TypeKind::Complex(""),
    }
}

pub(super) fn is_primitive_kind(kind: TypeKind) -> bool {
    matches!(
        kind,
        TypeKind::String
            | TypeKind::Boolean
            | TypeKind::Integer
            | TypeKind::PositiveInt
            | TypeKind::UnsignedInt
            | TypeKind::Decimal
    )
}

/// Whether `name` matches choice prefix `prefix` (starts with `prefix`, followed by an ASCII
/// uppercase letter, and is NOT an explicit non-choice field of `spec` such as `valueSet`).
pub(super) fn matches_choice(name: &str, prefix: &str, spec: &TypeSpec) -> bool {
    let Some(rest) = name.strip_prefix(prefix) else {
        return false;
    };
    if !rest.bytes().next().is_some_and(|b| b.is_ascii_uppercase()) {
        return false;
    }
    !spec
        .fields
        .iter()
        .any(|f| !matches!(f.kind, TypeKind::Choice(_)) && f.name == name)
}

// --- Known FHIR Resource Types per Release ---

const R3: u8 = 1;
const R4: u8 = 2;
const R5: u8 = 4;
const R_ALL: u8 = R3 | R4 | R5;

/// Sorted FHIR resource type names per release (derived from the R3/R4/R5 core packages,
/// matching `library/fhir/fhir-xml.js` `model.resources`).
pub(super) const FHIR_RESOURCES: &[(&str, u8)] = &[
    ("Account", R_ALL),
    ("ActivityDefinition", R_ALL),
    ("ActorDefinition", R5),
    ("AdministrableProductDefinition", R5),
    ("AdverseEvent", R_ALL),
    ("AllergyIntolerance", R_ALL),
    ("Appointment", R_ALL),
    ("AppointmentResponse", R_ALL),
    ("ArtifactAssessment", R5),
    ("AuditEvent", R_ALL),
    ("Basic", R_ALL),
    ("Binary", R_ALL),
    ("BiologicallyDerivedProduct", R4 | R5),
    ("BiologicallyDerivedProductDispense", R5),
    ("BodySite", R3),
    ("BodyStructure", R4 | R5),
    ("Bundle", R_ALL),
    ("CanonicalResource", R5),
    ("CapabilityStatement", R_ALL),
    ("CarePlan", R_ALL),
    ("CareTeam", R_ALL),
    ("CatalogEntry", R4),
    ("ChargeItem", R_ALL),
    ("ChargeItemDefinition", R4 | R5),
    ("Citation", R5),
    ("Claim", R_ALL),
    ("ClaimResponse", R_ALL),
    ("ClinicalImpression", R_ALL),
    ("ClinicalUseDefinition", R5),
    ("CodeSystem", R_ALL),
    ("Communication", R_ALL),
    ("CommunicationRequest", R_ALL),
    ("CompartmentDefinition", R_ALL),
    ("Composition", R_ALL),
    ("ConceptMap", R_ALL),
    ("Condition", R_ALL),
    ("ConditionDefinition", R5),
    ("Consent", R_ALL),
    ("Contract", R_ALL),
    ("Coverage", R_ALL),
    ("CoverageEligibilityRequest", R4 | R5),
    ("CoverageEligibilityResponse", R4 | R5),
    ("DataElement", R3),
    ("DetectedIssue", R_ALL),
    ("Device", R_ALL),
    ("DeviceAssociation", R5),
    ("DeviceComponent", R3),
    ("DeviceDefinition", R4 | R5),
    ("DeviceDispense", R5),
    ("DeviceMetric", R_ALL),
    ("DeviceRequest", R_ALL),
    ("DeviceUsage", R5),
    ("DeviceUseStatement", R3 | R4),
    ("DiagnosticReport", R_ALL),
    ("DocumentManifest", R3 | R4),
    ("DocumentReference", R_ALL),
    ("DomainResource", R_ALL),
    ("EffectEvidenceSynthesis", R4),
    ("EligibilityRequest", R3),
    ("EligibilityResponse", R3),
    ("Encounter", R_ALL),
    ("EncounterHistory", R5),
    ("Endpoint", R_ALL),
    ("EnrollmentRequest", R_ALL),
    ("EnrollmentResponse", R_ALL),
    ("EpisodeOfCare", R_ALL),
    ("EventDefinition", R4 | R5),
    ("Evidence", R4 | R5),
    ("EvidenceReport", R5),
    ("EvidenceVariable", R4 | R5),
    ("ExampleScenario", R4 | R5),
    ("ExpansionProfile", R3),
    ("ExplanationOfBenefit", R_ALL),
    ("FamilyMemberHistory", R_ALL),
    ("Flag", R_ALL),
    ("FormularyItem", R5),
    ("GenomicStudy", R5),
    ("Goal", R_ALL),
    ("GraphDefinition", R_ALL),
    ("Group", R_ALL),
    ("GuidanceResponse", R_ALL),
    ("HealthcareService", R_ALL),
    ("ImagingManifest", R3),
    ("ImagingSelection", R5),
    ("ImagingStudy", R_ALL),
    ("Immunization", R_ALL),
    ("ImmunizationEvaluation", R4 | R5),
    ("ImmunizationRecommendation", R_ALL),
    ("ImplementationGuide", R_ALL),
    ("Ingredient", R5),
    ("InsurancePlan", R4 | R5),
    ("InventoryItem", R5),
    ("InventoryReport", R5),
    ("Invoice", R4 | R5),
    ("Library", R_ALL),
    ("Linkage", R_ALL),
    ("List", R_ALL),
    ("Location", R_ALL),
    ("ManufacturedItemDefinition", R5),
    ("Measure", R_ALL),
    ("MeasureReport", R_ALL),
    ("Media", R3 | R4),
    ("Medication", R_ALL),
    ("MedicationAdministration", R_ALL),
    ("MedicationDispense", R_ALL),
    ("MedicationKnowledge", R4 | R5),
    ("MedicationRequest", R_ALL),
    ("MedicationStatement", R_ALL),
    ("MedicinalProduct", R4),
    ("MedicinalProductAuthorization", R4),
    ("MedicinalProductContraindication", R4),
    ("MedicinalProductDefinition", R5),
    ("MedicinalProductIndication", R4),
    ("MedicinalProductIngredient", R4),
    ("MedicinalProductInteraction", R4),
    ("MedicinalProductManufactured", R4),
    ("MedicinalProductPackaged", R4),
    ("MedicinalProductPharmaceutical", R4),
    ("MedicinalProductUndesirableEffect", R4),
    ("MessageDefinition", R_ALL),
    ("MessageHeader", R_ALL),
    ("MetadataResource", R5),
    ("MolecularSequence", R4 | R5),
    ("NamingSystem", R_ALL),
    ("NutritionIntake", R5),
    ("NutritionOrder", R_ALL),
    ("NutritionProduct", R5),
    ("Observation", R_ALL),
    ("ObservationDefinition", R4 | R5),
    ("OperationDefinition", R_ALL),
    ("OperationOutcome", R_ALL),
    ("Organization", R_ALL),
    ("OrganizationAffiliation", R4 | R5),
    ("PackagedProductDefinition", R5),
    ("Parameters", R_ALL),
    ("Patient", R_ALL),
    ("PaymentNotice", R_ALL),
    ("PaymentReconciliation", R_ALL),
    ("Permission", R5),
    ("Person", R_ALL),
    ("PlanDefinition", R_ALL),
    ("Practitioner", R_ALL),
    ("PractitionerRole", R_ALL),
    ("Procedure", R_ALL),
    ("ProcedureRequest", R3),
    ("ProcessRequest", R3),
    ("ProcessResponse", R3),
    ("Provenance", R_ALL),
    ("Questionnaire", R_ALL),
    ("QuestionnaireResponse", R_ALL),
    ("ReferralRequest", R3),
    ("RegulatedAuthorization", R5),
    ("RelatedPerson", R_ALL),
    ("RequestGroup", R3 | R4),
    ("RequestOrchestration", R5),
    ("Requirements", R5),
    ("ResearchDefinition", R4),
    ("ResearchElementDefinition", R4),
    ("ResearchStudy", R_ALL),
    ("ResearchSubject", R_ALL),
    ("Resource", R_ALL),
    ("RiskAssessment", R_ALL),
    ("RiskEvidenceSynthesis", R4),
    ("Schedule", R_ALL),
    ("SearchParameter", R_ALL),
    ("Sequence", R3),
    ("ServiceDefinition", R3),
    ("ServiceRequest", R4 | R5),
    ("Slot", R_ALL),
    ("Specimen", R_ALL),
    ("SpecimenDefinition", R4 | R5),
    ("StructureDefinition", R_ALL),
    ("StructureMap", R_ALL),
    ("Subscription", R_ALL),
    ("SubscriptionStatus", R5),
    ("SubscriptionTopic", R5),
    ("Substance", R_ALL),
    ("SubstanceDefinition", R5),
    ("SubstanceNucleicAcid", R4 | R5),
    ("SubstancePolymer", R4 | R5),
    ("SubstanceProtein", R4 | R5),
    ("SubstanceReferenceInformation", R4 | R5),
    ("SubstanceSourceMaterial", R4 | R5),
    ("SubstanceSpecification", R4),
    ("SupplyDelivery", R_ALL),
    ("SupplyRequest", R_ALL),
    ("Task", R_ALL),
    ("TerminologyCapabilities", R4 | R5),
    ("TestPlan", R5),
    ("TestReport", R_ALL),
    ("TestScript", R_ALL),
    ("Transport", R5),
    ("ValueSet", R_ALL),
    ("VerificationResult", R4 | R5),
    ("VisionPrescription", R_ALL),
];

pub(super) fn is_known_fhir_resource(name: &str, release: Release) -> bool {
    let bit = match release {
        Release::R3 => R3,
        Release::R4 => R4,
        Release::R5 | Release::R6 => R5,
    };
    FHIR_RESOURCES
        .binary_search_by_key(&name, |&(n, _)| n)
        .is_ok_and(|idx| (FHIR_RESOURCES[idx].1 & bit) != 0)
}
