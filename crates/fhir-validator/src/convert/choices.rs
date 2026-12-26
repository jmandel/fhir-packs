//! The order in which Java's typed parsers look for the type of a choice such as `value[x]`. If content has
//! several, which is not allowed, the parsers take the one that comes first here, and do not see the others.

use super::Release;

// No text: names of types.
const R2: &str = "\
Identifier Coding Reference Signature SampledData Quantity Period Attachment Ratio Range Annotation \
CodeableConcept Money SimpleQuantity Duration Count Distance Age HumanName ContactPoint Meta Address \
Timing ElementDefinition Date DateTime Code String Integer Oid Uri Uuid Instant Boolean Base64Binary \
UnsignedInt Markdown Time Id PositiveInt Decimal";

// No text: names of types.
const R2B: &str = "\
Period Coding Range Quantity Attachment Ratio Annotation SampledData Reference CodeableConcept Identifier \
Signature Age Count Money Distance Duration SimpleQuantity TriggerDefinition ElementDefinition Timing \
ModuleMetadata ActionDefinition Address HumanName DataRequirement Meta ParameterDefinition ContactPoint \
Markdown Integer DateTime UnsignedInt Code Date Decimal Uri Id Base64Binary Time Oid PositiveInt String \
Boolean Uuid Instant";

// No text: names of types.
const R3: &str = "\
Reference Quantity Period Attachment Duration Count Range Annotation Money Identifier Coding Signature \
SampledData Ratio Distance Age CodeableConcept SimpleQuantity Meta Address TriggerDefinition Contributor \
DataRequirement Dosage RelatedArtifact ContactDetail HumanName ContactPoint UsageContext Timing \
ElementDefinition ParameterDefinition Date DateTime Code String Integer Oid Uri Uuid Instant Boolean \
Base64Binary UnsignedInt Markdown Time Id PositiveInt Decimal";

// No text: names of types.
const R4: &str = "\
Extension Narrative Meta Address Contributor Attachment Count DataRequirement Dosage Money HumanName \
ContactPoint MarketingStatus Identifier SubstanceAmount Coding SampledData Population Ratio Distance Age \
Reference TriggerDefinition Quantity Period Duration Range RelatedArtifact Annotation ProductShelfLife \
ContactDetail UsageContext Expression Signature Timing ProdCharacteristic CodeableConcept \
ParameterDefinition Date DateTime Code String Integer Oid Canonical Uri Uuid Url Instant Boolean \
Base64Binary UnsignedInt Markdown Time Id PositiveInt Decimal";

// No text: names of types.
const R4B: &str = "\
Date DateTime Code String Integer Integer64 Oid Canonical Uri Uuid Url Instant Boolean Base64Binary \
UnsignedInt Markdown Time Id PositiveInt Decimal Address Age Annotation Attachment CodeableConcept \
CodeableReference Coding ContactDetail ContactPoint Contributor Count DataRequirement Distance Dosage \
Duration ElementDefinition Expression Extension HumanName Identifier MarketingStatus Meta Money Narrative \
ParameterDefinition Period Population ProdCharacteristic ProductShelfLife Quantity Range Ratio RatioRange \
Reference RelatedArtifact SampledData Signature Timing TriggerDefinition UsageContext";

// No text: names of types.
const R5: &str = "\
Date DateTime Code String Integer Integer64 Oid Canonical Uri Uuid Url Instant Boolean Base64Binary \
UnsignedInt Markdown Time Id PositiveInt Decimal Address Age Annotation Attachment Availability \
CodeableConcept CodeableReference Coding ContactDetail ContactPoint Contributor Count DataRequirement \
Distance Dosage Duration ElementDefinition Expression ExtendedContactDetail Extension HumanName \
Identifier MarketingStatus Meta MonetaryComponent Money Narrative ParameterDefinition Period \
ProductShelfLife Quantity Range Ratio RatioRange Reference RelatedArtifact SampledData Signature Timing \
TriggerDefinition UsageContext VirtualServiceDetail";

// No text: names of types.
const R6: &str = "\
Date DateTime Code String Integer Integer64 Oid Canonical Uri Uuid Url Instant Boolean Base64Binary \
UnsignedInt Markdown Time Id PositiveInt Decimal RatioRange Quantity Period Money HumanName \
DosageCondition Timing ExtendedContactDetail Expression CodeableConcept ProductShelfLife RelatedArtifact \
DataRequirement Age Meta Signature ElementDefinition Identifier UsageContext Coding ParameterDefinition \
DosageSafety Narrative Attachment Ratio Range DosageDetails RelativeTime Annotation TriggerDefinition \
Address MarketingStatus MonetaryComponent CodeableReference ContactPoint Extension Duration Distance \
ContactDetail Count SampledData Availability Dosage Reference VirtualServiceDetail";

/// The place of a type, as it is written in names, in that order.
pub fn rank(suffix: &str, release: Release) -> usize {
    let order = match release {
        Release::R2 => R2,
        Release::R2B => R2B,
        Release::R3 => R3,
        Release::R4 => R4,
        Release::R4B => R4B,
        Release::R5 => R5,
        Release::R6 => R6,
    };
    order.split(' ').position(|t| t == suffix).unwrap_or(usize::MAX)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn primitives_come_first_from_r4b() {
        assert!(rank("Date", Release::R4) > rank("Quantity", Release::R4));
        assert!(rank("Date", Release::R4B) < rank("Quantity", Release::R4B));
        assert!(rank("DateTime", Release::R6) < rank("Integer", Release::R6) && rank("Nope", Release::R5) == usize::MAX);
        assert!(rank("Integer", Release::R2B) < rank("DateTime", Release::R2B));
    }
}
