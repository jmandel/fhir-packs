//! Value sets and code systems that are defined by something other than a resource of their own.

use crate::context::Resource;
use crate::definitions::ElementDefinition;
use crate::json::Node;
use crate::terminology::model::{
    array, object, string, Canonical, CodeSystem, Concept, Content, ValueSet,
};
use crate::terminology::parameters::Parameters;
use std::sync::Arc;

const SCT: &str = "http://snomed.info/sct";
const LOINC: &str = "http://loinc.org";
const SCT_COPYRIGHT: &str = "This value set includes content from SNOMED CT, which is copyright © 2002+ International Health Terminology Standards Development Organisation (SNOMED International), and distributed by agreement between SNOMED International and HL7. Implementer use of SNOMED CT is not covered by this agreement";
const LOINC_COPYRIGHT: &str = "This content LOINC® is copyright © 1995 Regenstrief Institute, Inc. and the LOINC Committee, and available at no cost under the license at http://loinc.org/terms-of-use";

/// Generates a value set from its URL: SNOMED CT, LOINC, UCUM and MIME types define some.
pub fn value_set(url: &str, parameters: &Parameters) -> Option<ValueSet> {
    value_set_of_version(url, None, parameters)
}

/// The same with a version of the code system, instead of the default.
pub fn value_set_of_version(url: &str, version: Option<&str>, parameters: &Parameters) -> Option<ValueSet> {
    let default_version = |system: &str| version.or_else(|| parameters.versions("default-version", system).next());
    let filter = |property: &str, op: &str, value: &str| Some([property, op, value].map(String::from));
    let make = |name: String, title: String, version: Option<&str>, system: &str, f| {
        generate(url, name, title, version, system, f)
    };
    if url.starts_with(SCT) {
        let version = default_version(SCT);
        // JAVA-BUG(edition-of-an-implicit-value-set): what stands before the `?`, an edition or version, is not read.
        // Right would be to take it as the version.
        let query = url.split_once('?').map_or(url, |(_, q)| q);
        let (name, title, f) = if query == "fhir_vs" {
            ("SCTValueSetAll".into(), "All Codes SCT ValueSet".into(), None)
        } else if let Some(code) = query.strip_prefix("fhir_vs=isa/") {
            let title = format!("SCT ValueSet for {code}");
            (format!("SCTValueSetFor{code}"), title, filter("concept", "is-a", code))
        } else if query == "fhir_vs=refset" {
            let title = "SCT Reference Set List".to_string();
            ("SCTReferenceSetList".into(), title, filter("concept", "is-a", "refset-base"))
        } else {
            let code = query.strip_prefix("fhir_vs=refset/")?;
            let title = format!("SCT Reference Set {code}");
            (format!("SCTRefSet{code}"), title, filter("concept", "in", code))
        };
        return Some(make(name, title, version, SCT, f));
    }
    if let Some(tail) = url.strip_prefix("http://loinc.org/vs") {
        let version = default_version(LOINC);
        let code = tail.strip_prefix('/').unwrap_or("");
        return Some(if code.starts_with("LL") {
            let title = format!("LOINC Answer Codes for {code}");
            let f = filter("LIST", "=", code);
            let mut vs = make(format!("LOINCAnswers{code}"), title, version, LOINC, f);
            vs.sent_by_url = true;
            vs
        } else if code.starts_with("LP") {
            let title = format!("LOINC Codes for Part {code}");
            let f = filter("ancestor", "=", code);
            make(format!("LOINCPartList{code}"), title, version, LOINC, f)
        } else if tail.is_empty() {
            make("LOINCCodes".into(), "All LOINC codes".into(), version, LOINC, None)
        } else if code == "valid-hl7-attachment-requests" {
            let f = filter("ValidHL7AttachmentRequest", "=", "Y");
            let title = "HL7 Attachment Requests".into();
            make("HL7AttachmentRequests".into(), title, version, LOINC, f)
        } else {
            return None;
        });
    }
    match url {
        "http://unitsofmeasure.org/vs" => {
            let title = "All Ucum Codes".into();
            Some(make("AllUcumCodes".into(), title, None, "http://unitsofmeasure.org", None))
        }
        "http://hl7.org/fhir/ValueSet/mimetypes" => {
            Some(make(String::new(), String::new(), None, "urn:ietf:bcp:13", None))
        }
        _ => None,
    }
}

fn generate(
    url: &str,
    name: String,
    title: String,
    version: Option<&str>,
    system: &str,
    filter: Option<[String; 3]>,
) -> ValueSet {
    let mut include = vec![("system", string(system))];
    if let Some([property, op, value]) = filter {
        let f = [("property", string(property)), ("op", string(op)), ("value", string(value))];
        include.push(("filter", array(vec![object(f)])));
    }
    let name_tail = |start: &str| name.strip_prefix(start).map(str::to_string);
    let mut props = vec![("resourceType", string("ValueSet")), ("url", string(url))];
    props.extend(version.map(|v| ("version", string(v))));
    if !name.is_empty() {
        props.extend([("name", string(&*name)), ("title", string(title))]);
    }
    props.push(("status", string("active")));
    // Servers get these texts, so they are Java's.
    let description = if let Some(code) = name_tail("SCTValueSetFor") {
        Some(format!("SNOMED CT Concepts that is-a {code}"))
    } else if let Some(code) = name_tail("SCTRefSet") {
        Some(format!("SNOMED CT Reference Set {code}"))
    } else {
        match (&*name, system) {
            ("SCTValueSetAll", _) => Some("Value Set for All SNOMED CT Concepts".into()),
            ("SCTReferenceSetList", _) => Some("SNOMED CT Reference Sets".into()),
            (_, "urn:ietf:bcp:13") => {
                Some("This value set includes all possible codes from BCP-13 (http://tools.ietf.org/html/bcp13)".into())
            }
            _ => None,
        }
    };
    props.extend(description.map(|d| ("description", string(d))));
    match system {
        SCT => props.push(("copyright", string(SCT_COPYRIGHT))),
        LOINC => props.push(("copyright", string(LOINC_COPYRIGHT))),
        _ => {}
    }
    props.push(("compose", object([("include", array(vec![object(include)]))])));
    ValueSet::from_node(Arc::new(object(props)), None)
}

/// Treats a resource that is not a code system as one: a structure's elements, a questionnaire's
/// items, or the statements of requirements or a measure.
/// `elements` are those of a structure's snapshot.
pub fn code_system(resource_type: &str, resource: &Resource, elements: &[Arc<ElementDefinition>]) -> Option<CodeSystem> {
    let n = &*resource.node;
    let mut cs = CodeSystem {
        meta: Canonical::read("CodeSystem", n, resource.package.clone()),
        content: Some(Content::Complete),
        case_sensitive: Some(true),
        ..CodeSystem::default()
    };
    cs.meta.extensions = Vec::new();
    let concept = |code: Option<&str>, display: Option<&str>, definition: Option<&str>| Concept {
        code: code.map(str::to_string),
        display: display.map(str::to_string),
        definition: definition.map(str::to_string),
        ..Concept::default()
    };
    match resource_type {
        "StructureDefinition" => {
            for e in elements.iter().map(|e| &e.source) {
                let display = e.str_at("label").or(e.str_at("short"));
                cs.add_concept(None, concept(e.str_at("id"), display, e.str_at("definition")));
            }
        }
        "Questionnaire" => {
            fn add(cs: &mut CodeSystem, parent: Option<usize>, items: &[Node]) {
                for i in items {
                    let mut c = Concept::new(i.str_at("linkId").unwrap_or_default());
                    c.display = i.str_at("text").map(str::to_string);
                    let position = cs.add_concept(parent, c);
                    add(cs, Some(position), i.list("item"));
                }
            }
            cs.hierarchy_meaning = Some("grouped-by".into());
            add(&mut cs, None, n.list("item"));
        }
        "Requirements" => {
            for s in n.list("statement") {
                let display = s.str_at("label").or(s.str_at("key"));
                cs.add_concept(None, concept(s.str_at("key"), display, s.str_at("requirement")));
            }
        }
        "Measure" => {
            let read = |n: &Node| {
                let display = n.get("code").and_then(|c| c.str_at("text"));
                concept(n.str_at("linkId"), display, n.str_at("description"))
            };
            cs.hierarchy_meaning = Some("grouped-by".into());
            for g in n.list("group") {
                let group = cs.add_concept(None, read(g));
                for p in g.list("population") {
                    cs.add_concept(Some(group), read(p));
                }
                for s in g.list("stratifier") {
                    let stratifier = cs.add_concept(Some(group), read(s));
                    for c in s.list("component") {
                        cs.add_concept(Some(stratifier), read(c));
                    }
                }
            }
        }
        _ => return None,
    }
    Some(cs)
}

/// The other way Java makes a code system from a structure, used where a coding's system is a
/// structure that is not known as a code system.
pub fn code_system_of_elements(resource: &Resource, elements: &[Arc<ElementDefinition>]) -> CodeSystem {
    let mut cs = CodeSystem {
        meta: Canonical::read("CodeSystem", &resource.node, resource.package.clone()),
        content: Some(Content::Complete),
        ..CodeSystem::default()
    };
    cs.meta.language = None;
    cs.meta.extensions = Vec::new();
    for id in elements.iter().map(|e| e.id.as_str()) {
        cs.add_concept(None, Concept { display: Some(id.into()), ..Concept::new(id) });
    }
    cs
}
