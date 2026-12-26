//! What the command line validator knows about URLs by itself, from Java's `ValidationEngine` and
//! `StandAloneValidatorFetcher`. What it finds elsewhere is in [`online`](crate::online).

use super::advisor::{ReferencePolicy, Standard};
use super::settings::Settings;
use super::{Failure, Result};
use crate::context::Context;
use crate::element::Tree;
use crate::terminology::model::Coding;
use std::sync::Arc;

pub const DEFAULT_COUNTRY: &str = "US";

pub fn settings(mut base: Settings, language: Option<String>, jurisdiction: Option<(&str, &str)>) -> Settings {
    base.locale = "en".into();
    base.language = language;
    base.jurisdiction = jurisdiction.map(|(system, code)| Coding::new(Some(system), None, Some(code)));
    base
}

pub fn defaults(language: Option<String>, allow_examples: bool) -> Settings {
    settings(Settings { allow_examples, ..Settings::default() }, language, Some(("urn:iso:std:iso:3166", DEFAULT_COUNTRY)))
}

pub fn advisor(check_references: bool) -> Standard {
    let references = if check_references { ReferencePolicy::CheckValid } else { ReferencePolicy::Ignore };
    Standard { references, check_references_to: Vec::new() }
}

/// URLs of other specifications that definitions are mapped to.
#[rustfmt::skip]
const MAPPINGS: &[&str] = &[
    "http://hl7.org/fhir/fivews", "http://hl7.org/fhir/workflow", "http://hl7.org/fhir/interface",
    "http://hl7.org/v2", "http://loinc.org", "http://snomed.org/attributebinding",
    "http://snomed.info/conceptdomain", "http://hl7.org/v3/cda", "http://hl7.org/v3", "http://nema.org/dicom",
    "http://w3.org/vcard", "http://ihe.net/xds", "http://www.w3.org/ns/prov", "http://ietf.org/rfc/2445",
    "http://www.omg.org/spec/ServD/1.0/", "http://metadata-standards.org/11179/",
    "http://ihe.net/data-element-exchange", "http://openehr.org", "http://siframework.org/ihe-sdc-profile",
    "http://siframework.org/cqf", "http://www.cdisc.org/define-xml",
    "http://www.cda-adc.ca/en/services/cdanet/", "http://www.pharmacists.ca/",
    "http://www.healthit.gov/quality-data-model", "http://hl7.org/orim", "http://hl7.org/fhir/w5",
    "http://hl7.org/fhir/logical", "http://hl7.org/fhir/auditevent", "http://hl7.org/fhir/provenance",
    "http://hl7.org/qidam", "http://cap.org/ecc", "http://fda.gov/UDI",
    "http://hl7.org/fhir/object-implementation", "http://github.com/MDMI/ReferentIndexContent",
    "http://ncpdp.org/SCRIPT10_6", "http://clinicaltrials.gov", "http://hl7.org/fhir/rr",
    "http://www.hl7.org/v3/PORX_RM020070UV", "https://bridgmodel.nci.nih.gov",
    "http://hl7.org/fhir/composition", "http://hl7.org/fhir/documentreference",
    "https://en.wikipedia.org/wiki/Identification_of_medicinal_products", "urn:iso:std:iso:11073:10201",
    "urn:iso:std:iso:11073:10207",
];

const ALWAYS_KNOWN: &[&str] = &[
    "http://hl7.org/fhir/w5", "http://hl7.org/fhir/fivews", "http://hl7.org/fhir/workflow",
    "http://hl7.org/fhir/ConsentPolicy/opt-out", "http://hl7.org/fhir/ConsentPolicy/opt-in",
    "http://loinc.org", "http://unitsofmeasure.org", "http://snomed.info/sct",
];

/// Whether definitions are mapped to a specification with this URL.
pub(crate) fn is_mapping(url: &str) -> bool {
    MAPPINGS.contains(&url)
}

/// Whether a NamingSystem has this URI as an identifier.
fn is_naming_system(context: &Context, url: &str) -> bool {
    context.identified("NamingSystem", url).next().is_some()
}

/// The part of a canonical URL before the resource type.
pub(crate) fn base_url(context: &Context, url: &str) -> Option<String> {
    let parts: Vec<&str> = crate::budget::collect(url.split('/'));
    let at = parts.iter().skip(1).position(|p| context.is_resource_name(p))?;
    Some(parts[..=at].join("/"))
}

/// Whether a URL resolves against a mounted offline pack.
pub fn resolves_pack_uri(context: &Context, url: &str, kind: &str) -> bool {
    if kind == "canonical" {
        return context.fetch_any(url).is_some();
    }
    !super::urls::is_known_space(url)
        || (kind == "uri" && is_mapping(url))
        || resolves_locally(context, url).unwrap_or(false)
}

/// Whether a URL resolves, if that is clear without looking elsewhere.
pub(crate) fn resolves_locally(context: &Context, url: &str) -> Option<bool> {
    let is_web = url.starts_with("http://") || url.starts_with("https://");
    if !is_web || context.fetch_any(url).is_some() || ALWAYS_KNOWN.contains(&url) {
        return Some(true);
    }
    if super::urls::is_known_sid(url) || is_naming_system(context, url) {
        return Some(true);
    }
    if url.contains("example.org") || url.contains("acme.com") {
        return Some(false);
    }
    // Maps can be imported by a pattern.
    let (start, end) = url.split_once('*').filter(|_| !url.contains('?'))?;
    let fits = |u: &str| u.starts_with(start) && u.ends_with(end);
    context.resources("StructureMap").any(|r| r.node.str_at("url").is_some_and(fits)).then_some(true)
}

/// A resource that is loaded, as content. An error is what Java says about a reference that is not a URL.
pub(crate) fn fetch_loaded(context: &Context, url: &str) -> Result<Option<Arc<Tree>>> {
    if let Some((kind, found)) = context.fetch_any(url) {
        // Java gives structures the snapshot that they lack.
        let canonical = found.node.str_at("url").filter(|_| kind == "StructureDefinition");
        let address = canonical.map(|u| found.node.str_at("version").map_or(u.to_string(), |v| format!("{u}|{v}")));
        let structure = address.and_then(|a| context.fetch_structure(&a, None));
        let made = structure.filter(|sd| sd.generated.is_some() && !sd.lacks_snapshot()).map(|sd| sd.resource());
        let mut node = made.unwrap_or_else(|| (*found.node).clone());
        // Java loads the definitions of packages when they are needed, and then without their narrative. Those that have no
        // id it loads at once.
        let is_lazy = found.package.is_some() && found.node.get("id").is_some();
        // Java gives a definition that has no id a random UUID when it loads it.
        if node.get("id").is_none() {
            crate::tree::set_text(&mut node, "id", &crate::terminology::java::name_uuid(url.as_bytes()));
        }
        // As Java writes it, which decides the places of messages about it.
        let mut node = crate::model::arrange(&node);
        if is_lazy {
            crate::tree::remove(&mut node, "text");
        }
        let text = crate::json::Composed(&node).to_string();
        // A loaded definition can make a type of FHIR one of resources, and then this content cannot be read.
        let unread = |e: String| Failure::Thrown("org.hl7.fhir.exceptions.FHIRFormatError", e);
        let options = crate::parse_json::Options { unchecked: true, ..Default::default() };
        return Ok(crate::parse_json::parse(context, &text, options).map_err(unread)?.0.map(Arc::new));
    }
    Err(Failure::Exception(format!(
        "The URL '{url}' is not known to the FHIR validator, and a resolution context has not been provided as part of the setup / parameters"
    )))
}

/// The versions of a definition that are loaded, with their packages.
pub(crate) fn canonical_versions(context: &Context, url: &str) -> Vec<String> {
    let mut found = context.registered(url.split('#').next().unwrap_or(url));
    // JAVA-BUG(guides-listed-twice): guides are looked for in two places, so each of them counts twice, and one version
    // alone is said to be ambiguous. Right would be each version once.
    let guides: Vec<_> = found.iter().filter(|(kind, ..)| *kind == "ImplementationGuide").copied().collect();
    found.extend(guides);
    let describe = |(_, version, package): (&str, Option<&str>, Option<&crate::package::PackageInfo>)| {
        let version = version.unwrap_or("{{unversioned}}");
        package.map_or(version.to_string(), |p| format!("{version} (from {})", p.vid()))
    };
    found.into_iter().map(describe).collect()
}
