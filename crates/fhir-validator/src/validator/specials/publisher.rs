//! Who publishes a definition: rules for those with HL7 URLs.

use crate::message::Severity;
use crate::validator::node::El;
use crate::validator::path::Path;
use crate::validator::report::Messages;
use crate::validator::Validator;
use crate::{rule, warning};

const WORKGROUP: &str = "http://hl7.org/fhir/StructureDefinition/structuredefinition-wg";

/// Work groups by code: name, other name that is accepted, and web page.
#[rustfmt::skip]
const WORK_GROUPS: &[(&str, &str, Option<&str>, Option<&str>)] = &[
    ("aid", "Application Implementation and Design", None, Some("http://www.hl7.org/Special/committees/java")),
    ("arden", "Arden Syntax", None, Some("http://www.hl7.org/Special/committees/arden")),
    ("brr", "Biomedical Research and Regulation", None, Some("http://www.hl7.org/Special/committees/rcrim")),
    ("cbcc", "Community Based Collaborative Care", None, Some("http://www.hl7.org/Special/committees/cbcc")),
    ("cdamg", "CDA Management Group", None, Some("http://www.hl7.org/Special/committees/cdamg")),
    ("cds", "Clinical Decision Support", None, Some("http://www.hl7.org/Special/committees/dss")),
    ("cg", "Clinical Genomics", None, Some("http://www.hl7.org/Special/committees/clingenomics")),
    ("cgp", "Cross-Group Projects", None, Some("http://www.hl7.org/Special/committees/cgp")),
    ("cic", "Clinical Interoperability Council", None, Some("http://www.hl7.org/Special/committees/cic")),
    ("cimi", "Clinical Information Modeling Initiative", None, Some("http://www.hl7.org/Special/committees/cimi")),
    ("claims", "Payer/Provider Information Exchange Work Group", None, Some("http://www.hl7.org/Special/committees/claims")),
    ("cqi", "Clinical Quality Information", None, Some("http://www.hl7.org/Special/committees/cqi")),
    ("dev", "Devices", None, Some("http://www.hl7.org/Special/committees/healthcaredevices")),
    ("ec", "Emergency Care", None, Some("http://www.hl7.org/Special/committees/emergencycare")),
    ("ehr", "Electronic Health Records", None, Some("http://www.hl7.org/Special/committees/ehr")),
    ("fhir", "FHIR Infrastructure", None, Some("http://www.hl7.org/Special/committees/fiwg")),
    ("fhir-pd", "FHIR Product Director", None, Some("http://www.hl7.org/Special/committees/fhirmg")),
    ("fm", "Financial Management", None, Some("http://www.hl7.org/Special/committees/fm")),
    ("fmg", "FHIR Management Group", None, Some("http://www.hl7.org/Special/committees/fhirmg")),
    ("hsi", "Health Standards Integration", None, Some("http://www.hl7.org/Special/committees/hsi")),
    ("hsswg", "Human and Social Services", None, Some("http://www.hl7.org/Special/committees/hsswg")),
    ("hta", "Terminology Authority", None, Some("http://www.hl7.org/Special/committees/termauth")),
    ("ictc", "Conformance", None, Some("http://www.hl7.org/Special/committees/ictc")),
    ("ii", "Imaging Integration", None, Some("http://www.hl7.org/Special/committees/imagemgt")),
    ("inm", "Infrastructure And Messaging", None, Some("http://www.hl7.org/Special/committees/inm")),
    ("its", "Implementable Technology Specifications", None, Some("http://www.hl7.org/Special/committees/xml")),
    ("lhs", "Learning Health Systems", None, Some("http://www.hl7.org/Special/committees/lhs")),
    ("mnm", "Modeling and Methodology", None, Some("http://www.hl7.org/Special/committees/mnm")),
    ("mobile", "Mobile Health", None, Some("http://www.hl7.org/Special/committees/mobile")),
    ("oo", "Orders and Observations", None, Some("http://www.hl7.org/Special/committees/orders")),
    ("pa", "Patient Administration", None, Some("http://www.hl7.org/Special/committees/pafm")),
    ("pc", "Patient Care", None, Some("http://www.hl7.org/Special/committees/patientcare")),
    ("pe", "Patient Empowerment", None, Some("http://www.hl7.org/Special/committees/patientempowerment")),
    ("pher", "Public Health", None, Some("http://www.hl7.org/Special/committees/pher")),
    ("phx", "Pharmacy", None, Some("http://www.hl7.org/Special/committees/medication")),
    ("sd", "Structured Documents", None, Some("http://www.hl7.org/Special/committees/structure")),
    ("sec", "Security", None, Some("http://www.hl7.org/Special/committees/secure")),
    ("soa", "Services Oriented Architecture", None, Some("http://www.hl7.org/Special/committees/soa")),
    ("ti", "Terminology Infrastructure", Some("Vocabulary"), Some("http://www.hl7.org/Special/committees/Vocab")),
    ("tsmg", "Terminology Services Management Group (TSMG)", None, Some("TSMG) (http://www.hl7.org/Special/committees/tsmg")),
    ("us", "US Realm Steering Committee", None, Some("http://www.hl7.org/Special/committees/usrealm")),
    ("v2", "V2 Management Group", None, Some("http://www.hl7.org/Special/committees/v2management")),
    ("vocab", "Terminology Infrastructure", Some("Vocabulary"), Some("http://www.hl7.org/Special/committees/Vocab")),
];

impl Validator {
    /// Checks that the publisher and contacts of an HL7 definition are those of its work group.
    pub(super) fn check_publisher(&self, m: &mut Messages, el: &El, path: &Path, container: Option<&El>) -> bool {
        let at = || (el, path.literal());
        let publisher = el.text("publisher");
        let stated = el.extensions(WORKGROUP).len();
        let mut ok = rule!(m, "business-rule", at(), stated <= 1, "VALIDATION_HL7_PUBLISHER_MULTIPLE_WGS");
        let group = el.extension_text(WORKGROUP);
        // JAVA-BUG(work-group-of-the-container): the contained resource is asked for the extension, and not its
        // container, so the group of the container only counts if the extension is there without a value. Right would be
        // `container.has_extension(WORKGROUP)`.
        let container = container.filter(|_| group.is_none() && el.has_extension(WORKGROUP));
        if let Some(container) = container {
            let theirs = container.extension_text(WORKGROUP);
            let known = theirs.and_then(|g| WORK_GROUPS.iter().find(|w| w.0 == g));
            if let (Some(p), Some(w)) = (&publisher, known) {
                ok = self.check_publisher_name(m, el, path, w, p, true);
            }
            return ok;
        }
        let url = el.text("url").unwrap_or_default();
        let exempt = url.contains("http://hl7.org/fhir/sid") || !self.settings.for_publication;
        let needed = group.is_some() || exempt;
        if !rule!(m, "business-rule", at(), needed, "VALIDATION_HL7_WG_NEEDED", WORKGROUP) {
            return ok;
        }
        let Some(group) = group else { return ok };
        let known = WORK_GROUPS.iter().find(|w| w.0 == group);
        rule!(m, "business-rule", at(), known.is_some(), "VALIDATION_HL7_WG_UNKNOWN", &group);
        let Some(w) = known else { return ok };
        let expected = format!("HL7 International / {}", w.1);
        let id = "VALIDATION_HL7_PUBLISHER_MISSING";
        warning!(m, "business-rule", at(), publisher.is_some(), id, &group, expected);
        if let Some(p) = &publisher {
            ok = self.check_publisher_name(m, el, path, w, p, ok);
        }
        let contacts = el.children_named("contact").into_iter().flat_map(|c| c.children_named("telecom"));
        let is_url = |t: &El| t.text("system").as_deref() == Some("url");
        let mut urls = contacts.filter(is_url).filter_map(|t| t.text("value"));
        let page = w.3.unwrap_or("null");
        let has_page = urls.any(|u| page.starts_with(&u));
        warning!(m, "business-rule", at(), has_page, "VALIDATION_HL7_WG_URL", &group, page);
        ok
    }

    /// Compares the publisher with the work group's names.
    fn check_publisher_name(
        &self,
        m: &mut Messages,
        el: &El,
        path: &Path,
        group: &(&str, &str, Option<&str>, Option<&str>),
        publisher: &str,
        ok: bool,
    ) -> bool {
        let severity = if publisher.contains('/') { Severity::Error } else { Severity::Warning };
        let expected = format!("HL7 International / {}", group.1);
        let ok = ok && publisher == expected;
        match group.2.filter(|_| !ok) {
            None => {
                let id = "VALIDATION_HL7_PUBLISHER_MISMATCH";
                crate::check_as!(severity, m, "business-rule", (el, path.literal()), ok, id, group.0, expected, publisher)
            }
            // JAVA-BUG(second-name-of-a-work-group): `ok` stays false even if the other name is used. Right would be to
            // accept that name.
            Some(other) => {
                let other = format!("HL7 International / {other}");
                let ok = ok && publisher == other;
                let id = "VALIDATION_HL7_PUBLISHER_MISMATCH2";
                let at = (el, path.literal());
                crate::check_as!(severity, m, "business-rule", at, ok, id, group.0, expected, other, publisher)
            }
        }
    }
}
