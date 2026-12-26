//! Codes and templates in CDA documents.

use super::coded::Coded;
use super::element::Visit;
use super::node::El;
use super::path::Path;
use super::report::Messages;
use super::values::Value;
use super::{Definition, Result, Structure, Validator};
use crate::definitions::extension_text;
use crate::terminology::model::{CodeableConcept, Coding};
use crate::{hint, rule, warning};
use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;

const BINDING_STYLE: &[&str] =
    &["http://hl7.org/fhir/tools/StructureDefinition/elementdefinition-binding-style"];
const CDA_TYPES: &str = "http://hl7.org/cda/stds/core/StructureDefinition/";
const UCUM_OID: &str = "2.16.840.1.113883.6.8";
/// Code systems that Java knows by their OID in any case.
const KNOWN: [(&str, &str); 3] = [
    ("2.16.840.1.113883.6.1", "http://loinc.org"),
    (UCUM_OID, "http://unitsofmeasure.org"),
    ("2.16.840.1.113883.6.96", "http://snomed.info/sct"),
];

/// A code system that has an OID.
pub struct Identified {
    url: String,
    version: String,
    /// Absent if it does not come from a package.
    status: Option<String>,
}

impl Identified {
    fn describe(&self) -> String {
        let status = self.status.as_ref().map(|s| format!("({s})")).unwrap_or_default();
        format!("{}|{}{status}", self.url, self.version)
    }
}

/// The best of several code systems with the same OID.
fn best(found: &[&Identified]) -> Option<String> {
    let first = |test: &dyn Fn(&Identified) -> bool| found.iter().find(|d| test(d)).map(|d| d.url.clone());
    first(&|d| d.status.is_none())
        .or_else(|| first(&|d| d.url.starts_with("http://hl7.org/fhir/")))
        .or_else(|| first(&|d| !d.url.contains("vsac")))
}

impl Validator {
    /// Checks the code of an element with a CDA type. Gives the result and whether it is a concept.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn check_cda_type(
        &self,
        visit: &Visit,
        m: &mut Messages,
        profile: &Structure,
        definition: &Definition,
        el: &El,
        step: &str,
        type_name: &str,
        path: &Rc<Path>,
    ) -> Result<(bool, bool)> {
        let Some(sd) = self.fetch_type(type_name) else { return Ok((true, false)) };
        if extension_text(&sd.source, BINDING_STYLE) != Some("CDA") || el.has_child("nullFlavor") {
            return Ok((true, false));
        }
        match sd.url.strip_prefix(CDA_TYPES) {
            Some("CS") => {
                let Some(code) = el.child("code") else { return Ok((false, false)) };
                let Some(text) = code.value.as_deref() else { return Ok((true, false)) };
                let v = Value {
                    scope: visit.scope,
                    path: step,
                    type_name: "code",
                    definition,
                    el: &code,
                    text,
                    profile,
                    stack: path,
                    parent: &visit.path,
                };
                Ok((self.check_primitive_binding(m, &v)?, false))
            }
            Some(t @ ("CV" | "PQ")) => {
                let (code, oid) = match t {
                    "PQ" => (el.text("unit"), Some(UCUM_OID.to_string())),
                    _ => (el.text("code"), el.text("codeSystem")),
                };
                let mut ok = true;
                let system = self.system_for_oid(m, el, step, oid.as_deref(), &mut ok);
                if oid.is_none() {
                    warning!(m, "code-invalid", (el, step), code.is_none(), "TERMINOLOGY_TX_SYSTEM_NO_CODE");
                }
                let (version, display) = (el.text("codeSystemVersion"), el.text("displayName"));
                let coded = Coded {
                    code: code.as_deref(),
                    system: system.as_deref(),
                    version: version.as_deref(),
                    display: display.as_deref(),
                };
                let (concept, show) = (visit.in_concept, visit.check_display);
                ok &= self.check_coded_element(m, step, el, profile, definition, concept, show, path, &coded)?;
                Ok((ok, false))
            }
            Some("CD" | "CE") => {
                let uses_mapping = |n: &crate::json::Node| {
                    let mappings = n.list("mapping").iter();
                    mappings.filter_map(|m| m.str_at("uri")).any(|u| u == "http://hl7.org/fhir/terminology-pattern")
                };
                if uses_mapping(&sd.source) {
                    return Err(self.missing("codes of CDA types with a terminology pattern"));
                }
                Ok((self.check_cda_concept(m, profile, definition, el, step, path)?, true))
            }
            _ => Ok((true, false)),
        }
    }

    fn check_cda_concept(
        &self,
        m: &mut Messages,
        profile: &Structure,
        definition: &Definition,
        el: &El,
        step: &str,
        path: &Rc<Path>,
    ) -> Result<bool> {
        if self.settings.no_terminology_checks || definition.binding.is_none() {
            return Ok(true);
        }
        let mut ok = true;
        let mut codings = Vec::new();
        if el.has_child("code") || el.has_child("codeSystem") {
            let oid = el.text("codeSystem");
            let system = self.system_for_oid(m, el, step, oid.as_deref(), &mut ok);
            if oid.is_none() {
                warning!(m, "code-invalid", (el, step), false, "TERMINOLOGY_TX_SYSTEM_NO_CODE");
            }
            let (version, code) = (el.text("codeSystemVersion"), el.text("code"));
            let coding = Coding::new(system.as_deref(), version.as_deref(), code.as_deref());
            codings.push(coding.with_display(el.text("displayName").as_deref()));
        }
        let concept = CodeableConcept::new(codings, el.text("originalText"));
        self.check_concept_bindings(m, step, el, profile, definition, path, &RefCell::new(concept), &mut false, &mut ok, &mut false)?;
        Ok(ok)
    }

    /// The URL of the code system with an OID, or the OID as a URN.
    fn system_for_oid(&self, m: &mut Messages, el: &El, step: &str, oid: Option<&str>, ok: &mut bool) -> Option<String> {
        let oid = oid?;
        let all = self.identified_systems(oid);
        let find = |retired: bool| {
            let mut found: Vec<&Identified> = Vec::new();
            let matching = all.iter().filter(|d| retired || d.status.as_deref() != Some("retired"));
            for d in matching {
                if !found.iter().any(|f| f.url == d.url && f.version == d.version) {
                    found.push(d);
                }
            }
            found.sort_by(|a, b| a.url.cmp(&b.url).then(b.version.cmp(&a.version)));
            found
        };
        let mut found = find(true);
        if found.len() > 1 {
            found = find(false);
        }
        let mut urls: Vec<&str> = found.iter().map(|d| d.url.as_str()).collect();
        urls.dedup();
        let (at, code) = ((el, step), "code-invalid");
        let unknown = Some(format!("urn:oid:{oid}"));
        match urls.as_slice() {
            [] => {
                warning!(m, code, at, false, "TERMINOLOGY_TX_UNKNOWN_OID", oid);
                unknown
            }
            [only] => Some(only.to_string()),
            _ => {
                let all = found.iter().map(|d| d.describe()).collect::<Vec<_>>().join(", ");
                let chosen = best(&found);
                match &chosen {
                    Some(url) => {
                        warning!(m, code, at, false, "TERMINOLOGY_TX_OID_MULTIPLE_MATCHES_CHOSEN", oid, url, all);
                        chosen
                    }
                    None => {
                        *ok &= rule!(m, code, at, false, "TERMINOLOGY_TX_OID_MULTIPLE_MATCHES", oid, all);
                        unknown
                    }
                }
            }
        }
    }

    /// Everything that an OID can mean.
    fn identified_systems(&self, oid: &str) -> Rc<Vec<Identified>> {
        if let Some(known) = self.state.borrow().identified.get(oid) {
            return known.clone();
        }
        let urn = format!("urn:oid:{oid}");
        let mut all = Vec::new();
        let added = self.context.resources_of_no_package("CodeSystem").map(|r| (r.node, false));
        for (node, is_packaged) in added.chain(self.context.packaged_systems(&urn).map(|n| (n, true))) {
            let Some(url) = node.str_at("url") else { continue };
            let status = node.str_at("status").filter(|_| is_packaged).map(str::to_string);
            // Java's index of a package needs a status.
            if is_packaged && status.is_none() {
                continue;
            }
            let identifiers = node.list("identifier").iter().filter_map(|i| i.str_at("value"));
            for _ in identifiers.chain([url]).filter(|v| **v == *urn) {
                all.push(Identified {
                    url: url.to_string(),
                    version: node.str_at("version").unwrap_or_default().to_string(),
                    status: status.clone(),
                });
            }
        }
        all.extend(KNOWN.iter().filter(|(known, _)| *known == oid).map(|(_, url)| Identified {
            url: url.to_string(),
            version: String::new(),
            status: None,
        }));
        let all = Rc::new(all);
        self.keep(|state| drop(state.identified.insert(oid.to_string(), all.clone())));
        all
    }

    /// Checks an element against the templates that it says it conforms to.
    pub(super) fn check_templates(&self, visit: &Visit, m: &mut Messages) -> Result<bool> {
        let (el, path) = (&visit.el, &visit.path);
        let mut ok = true;
        for t in el.children_named("templateId") {
            let (root, extension) = (t.text("root"), t.text("extension"));
            let (name, id) = match (root.as_deref().unwrap_or("null"), &extension) {
                (root, Some(e)) => (format!("urn:hl7ii:{root}:{e}"), "CDA_UNKNOWN_TEMPLATE_EXT"),
                (root, None) => (format!("urn:oid:{root}"), "CDA_UNKNOWN_TEMPLATE"),
            };
            let Some(url) = self.context.identified_structure(&name).map(|sd| sd.versioned_url()) else {
                hint!(m, "invalid", (el, path.literal()), false, id, root, extension);
                continue;
            };
            let Some(sd) = self.find_profile(&url, None) else { continue };
            let Some(first) = sd.root_or_none().cloned() else {
                // Own text: profiles that are found have a snapshot.
                return Err(format!("no snapshot for {url}").into());
            };
            let key = Arc::as_ptr(&first) as usize;
            let is_done = self.state.borrow().validated.contains(&(el.key(), key));
            if !is_done {
                // Java says this one always, the others only if the user wants to know.
                m.signpost((el, path.literal()).into(), "VALIDATION_VAL_PROFILE_SIGNPOST", &[sd.versioned_url().into()]);
                ok &= self.validate_element(visit, m, &sd, &first)?;
            }
        }
        Ok(ok)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prefers_what_a_test_adds_and_then_fhir_systems() {
        let system = |url: &str, status: Option<&str>| Identified {
            url: url.into(),
            version: "1".into(),
            status: status.map(Into::into),
        };
        let vsac = system("http://a.org/vsac", Some("active"));
        let other = system("http://b.org", Some("active"));
        let fhir = system("http://hl7.org/fhir/x", Some("draft"));
        let own = system("http://z.org", None);
        assert_eq!(best(&[&vsac, &other, &fhir, &own]).as_deref(), Some("http://z.org"));
        assert_eq!(best(&[&vsac, &other, &fhir]).as_deref(), Some("http://hl7.org/fhir/x"));
        assert_eq!(best(&[&vsac, &other]).as_deref(), Some("http://b.org"));
        assert_eq!(best(&[&vsac]), None);
        assert_eq!(fhir.describe(), "http://hl7.org/fhir/x|1(draft)");
    }
}
