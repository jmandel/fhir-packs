//! URLs that the validator knows without looking them up.

use super::node::El;
use super::text::{is_absolute_url, is_integer};
use super::Validator;
use crate::definitions::ElementDefinition;

/// Code systems and identifier systems with short names, from Java's `SIDUtilities`.
const SID: &str = "http://hl7.org/fhir/sid/";
#[rustfmt::skip]
const CODE_SYSTEMS: &[&str] = &[
    "ndc", "icpc-2", "icpc-1", "icpc-1-nl", "icd-9", "icd-10", "cvx", "srt", "icd-10-vn", "icd-10-cm", "icd-10-am",
    "icd-9-cm", "icf-nl", "ca-hc-npn", "ca-hc-din", "dsm5", "ex-icd-10-procedures",
];
const IDENTIFIERS: &[&str] = &["us-ssn", "us-npi", "eui-48/bluetooth", "eui-48/ethernet"];
const INCORRECT: &[&str] = &["icpc2", "icf-nl", "ca-hc-npn", "ca-hc-din", "dsm5"];

/// Mapping targets, for `StructureDefinition.mapping.uri`.
#[rustfmt::skip]
const MAPPINGS: &[&str] = &[
    "urn:hl7-org:v3/mif2", "http://cap.org/ecc", "http://clinicaltrials.gov", "http://fda.gov/UDI",
    "http://github.com/MDMI/ReferentIndexContent", "http://hl7.org/fhir/auditevent",
    "http://hl7.org/fhir/composition", "http://hl7.org/fhir/consent", "http://hl7.org/fhir/documentreference",
    "http://hl7.org/fhir/fivews", "http://hl7.org/fhir/interface", "http://hl7.org/fhir/logical",
    "http://hl7.org/fhir/object-implementation", "http://hl7.org/fhir/provenance", "http://hl7.org/fhir/rr",
    "http://hl7.org/fhir/w5", "http://hl7.org/fhir/workflow", "http://hl7.org/orim", "http://hl7.org/qidam",
    "http://hl7.org/v2", "http://hl7.org/v3/cda", "http://hl7.org/v3", "http://ietf.org/rfc/2445",
    "http://ihe.net/data-element-exchange", "http://loinc.org", "http://metadata-standards.org/11179/",
    "http://ncpdp.org/SCRIPT10_6", "http://nema.org/dicom", "http://openehr.org", "http://siframework.org/cqf",
    "http://siframework.org/ihe-sdc-profile", "http://snomed.info/conceptdomain",
    "http://snomed.org/attributebinding", "http://w3.org/vcard", "http://www.cda-adc.ca/en/services/cdanet/",
    "http://www.cdisc.org/define-xml", "http://www.healthit.gov/quality-data-model",
    "http://www.hl7.org/v3/PORX_RM020070UV", "http://www.omg.org/spec/ServD/1.0/", "http://www.pharmacists.ca/",
    "http://www.w3.org/ns/prov", "https://bridgmodel.nci.nih.gov", "https://dicomstandard.org/current",
    "https://profiles.ihe.net/ITI/TF/Volume3", "https://www.iso.org/obp/ui/#iso:std:iso:11238",
    "https://www.iso.org/obp/ui/#iso:std:iso:11615", "urn:iso:std:iso:11073:10201",
    "urn:iso:std:iso:11073:10207", "urn:iso:std:iso:11073:20701", "https://www.isbt128.org/uri/",
];
const SYSTEM_TYPES: &[&str] =
    &["Boolean", "String", "Integer", "Decimal", "Date", "Time", "DateTime", "Quantity"];
// JAVA-BUG(addresses-of-compartments): right would be `patient`, `encounter`, `practitioner`, `device` and
// `relatedPerson`.
const COMPARTMENTS: &[&str] = &["Patient", "Practitioner", "Group", "Device", "Encounter"];

const WEB_SOURCES: &[&str] = &[
    "http://hl7.org/fhir/tools/StructureDefinition/ig-page-name",
    "http://hl7.org/fhir/tools/StructureDefinition/web-source",
    "http://hl7.org/fhir/StructureDefinition/web-source",
];
pub const TEXT_LINK: &str = "http://hl7.org/fhir/StructureDefinition/textLink";

pub fn is_sid_code_system(url: &str) -> bool {
    url.strip_prefix(SID).is_some_and(|n| CODE_SYSTEMS.contains(&n))
}

pub fn is_known_sid(url: &str) -> bool {
    // Java takes any three letters for a country.
    let is_passport = |n: &str| n.strip_prefix("passport-").is_some_and(|c| c.len() == 3 && c.bytes().all(|b| b.is_ascii_alphabetic()));
    is_sid_code_system(url) || url.strip_prefix(SID).is_some_and(|n| IDENTIFIERS.contains(&n) || is_passport(n))
}

pub fn is_incorrect_sid(url: &str) -> bool {
    url.strip_prefix(SID).is_some_and(|n| INCORRECT.contains(&n))
}

pub fn is_example(url: &str) -> bool {
    let hosts = ["example.org", "acme.com", "acme.org", "example.com", "example.net"];
    hosts.iter().any(|h| url.contains(&format!("{h}/")) || url.ends_with(h))
        || url.starts_with("urn:oid:1.3.6.1.4.1.32473.")
        || url.starts_with("urn:oid:2.999.")
}

/// Namespaces in which everything that exists is known.
pub fn is_known_space(url: &str) -> bool {
    let spaces = ["http://hl7.org/fhir", "http://terminology.hl7.org/", "http://fhir.org/guides"];
    spaces.iter().any(|s| url.starts_with(s))
}

fn is_definition(url: &str) -> bool {
    let is_type = |n: &str| SYSTEM_TYPES.contains(&n);
    url == "urn:ietf:bcp:13"
        || url == "http://hl7.org/fhir/SearchParameter/Resource-filter"
        || url.strip_prefix("http://hl7.org/fhirpath/System.").is_some_and(is_type)
        || url.strip_prefix("http://hl7.org/fhir/CompartmentDefinition/").is_some_and(|n| COMPARTMENTS.contains(&n))
}

fn is_rfc(url: &str) -> bool {
    let rest = ["https://tools.ietf.org/html/rfc", "http://tools.ietf.org/html/rfc"];
    rest.iter().any(|p| url.strip_prefix(p).is_some_and(is_integer))
}

/// Whether a URL can be taken to exist, whatever the application says.
pub fn is_well_known(url: &str) -> bool {
    is_definition(url)
        || ["tel:", "mailto:", "llp:"].iter().any(|s| url.starts_with(s))
        || is_known_sid(url)
        || matches!(url, "urn:hl7-org:v3" | "urn:hl7-org:sdtc" | "http://unstats.un.org/unsd/methods/m49/m49.htm")
        || is_rfc(url)
        || MAPPINGS.contains(&url)
}

/// Extensions that build tools add.
pub fn is_build_extension(url: &str) -> bool {
    include_str!("../../resources/build-extensions.txt").lines().any(|l| l == url)
}

impl Validator {
    /// Whether a URL in this place need not be something that exists. With `is_example`, only
    /// considers what applies to example URLs too.
    pub(super) fn is_exempt_from_resolving(
        &self,
        definition: &ElementDefinition,
        is_absolute: bool,
        extension: Option<&str>,
        el: &El,
        is_example: bool,
    ) -> bool {
        let Some(base) = definition.base_path.as_deref() else { return false };
        if extension.is_some_and(|u| WEB_SOURCES.contains(&u)) {
            return true;
        }
        if base == "Extension.value[x]" {
            let extensions = el.ancestors().filter(|e| e.fhir_type(&self.context) == "Extension");
            let mut urls = extensions.filter_map(|e| e.text("url"));
            let mut last = None;
            for url in urls.by_ref() {
                let done = is_absolute_url(&url);
                last = Some(url);
                if done {
                    break;
                }
            }
            return last.is_none_or(|u| {
                matches!(
                    u.as_str(),
                    TEXT_LINK
                        | "http://hl7.org/fhir/uv/cql/StructureDefinition/cql-namespaceUri"
                        | "http://hl7.org/fhir/tools/StructureDefinition/xml-namespace"
                        | "http://hl7.org/fhir/StructureDefinition/elementdefinition-namespace"
                )
            });
        }
        if is_example {
            return false;
        }
        let in_both = matches!(
            base,
            "ImplementationGuide.definition.page.source[x]"
                | "ImplementationGuide.definition.page.name"
                | "ImplementationGuide.definition.page.name[x]"
                | "Requirements.statement.satisfiedBy"
                | "Bundle.entry.request.url"
                | "Endpoint.address"
                | "StructureDefinition.type"
                | "ElementDefinition.fixed[x]"
                | "ElementDefinition.pattern[x]"
        );
        in_both
            || (!is_absolute && base == "Extension.url")
            || (is_absolute
                && matches!(
                    base,
                    "Coding.system"
                        | "Attachment.url"
                        | "CapabilityStatement.implementation.url"
                        | "ImplementationGuide.dependsOn.uri"
                        | "StructureDefinition.mapping.uri"
                        | "MessageHeader.source.endpoint"
                        | "MessageHeader.source.endpoint[x]"
                        | "MessageHeader.destination.endpoint"
                        | "MessageHeader.destination.endpoint[x]"
                        | "QuestionnaireResponse.item.definition"
                ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_passport_can_be_of_any_country() {
        let is_known = |country: &str| is_known_sid(&format!("{SID}passport-{country}"));
        assert!(is_known("USA") && is_known("SSD") && is_known("xkx"));
        assert!(!is_known("US") && !is_known("USAA") && !is_known("U1A") && !is_known("USé"));
    }
}
