//! Conforming to an implementation guide, which Java adds to FHIRPath's `conformsTo()`: the profiles of
//! the guide apply that are for the resource's type, and whose rules about its code are met.

use crate::characters::JavaText;
use super::node::El;
use super::text::is_absolute_url;
use super::{Result, Structure, Validator};
use crate::context::Resource;
use crate::definitions::{BindingStrength, ElementDefinition, StructureDefinition};
use crate::json::Node;
use crate::msg;
use crate::package::PackageInfo;
use crate::terminology::model::{CodeableConcept, Coding, Rule};
use crate::version;
use std::cmp::Ordering;
use std::sync::Arc;

/// Elements that say what a resource is about.
const CODE_ELEMENTS: [&str; 3] = ["code", "vaccineCode", "medication"];

/// What a profile asks of the code.
enum Need {
    /// All of these, as system and code; without a code any code of the system will do.
    Codings(Vec<(String, Option<String>)>),
    ValueSet(String),
}

fn text(n: &Node, name: &str) -> Option<String> {
    n.str_at(name).filter(|s| !s.is_empty()).map(str::to_string)
}

fn required_binding(d: &ElementDefinition) -> Option<Need> {
    let binding = d.binding.as_ref().filter(|b| b.strength == Some(BindingStrength::Required))?;
    binding.value_set.clone().map(Need::ValueSet)
}

fn needs_of_concept(d: &ElementDefinition) -> Vec<Need> {
    let value = d.fixed().or_else(|| d.pattern()).filter(|v| v.type_name == "CodeableConcept");
    let codings = value.and_then(|v| v.value).map_or(&[][..], |v| v.list("coding"));
    let whole = codings.iter().filter_map(|c| Some((text(c, "system")?, Some(text(c, "code")?))));
    let whole: Vec<_> = whole.collect();
    let codings = (!whole.is_empty()).then_some(Need::Codings(whole));
    codings.into_iter().chain(required_binding(d)).collect()
}

fn needs_of_slice(slice: &ElementDefinition, all: &[Arc<ElementDefinition>]) -> Vec<Need> {
    let value = slice.fixed().or_else(|| slice.pattern()).filter(|v| v.type_name == "Coding");
    let (mut system, mut code) = (None, None);
    if let Some(coding) = value.and_then(|v| v.value) {
        (system, code) = (text(coding, "system"), text(coding, "code"));
    } else {
        for d in all {
            let Some(rest) = d.id.strip_prefix(&slice.id).and_then(|r| r.strip_prefix('.')) else { continue };
            let value = d.fixed().or_else(|| d.pattern()).filter(|v| v.is_primitive());
            let Some(value) = value.and_then(|v| v.text().map(str::to_string)) else { continue };
            match rest {
                "system" => system = Some(value),
                "code" => code = Some(value),
                _ => {}
            }
        }
    }
    let coding = system.filter(|s| !s.is_empty()).map(|s| Need::Codings(vec![(s, code.filter(|c| !c.is_empty()))]));
    coding.into_iter().chain(required_binding(slice)).collect()
}

fn needs(sd: &StructureDefinition) -> Vec<Need> {
    let t = &sd.type_name;
    let concepts = [
        format!("{t}.code"),
        format!("{t}.vaccineCode"),
        format!("{t}.medication[x]"),
        format!("{t}.medication.concept"),
    ];
    let mut needs = Vec::new();
    for d in sd.elements_or_none().iter() {
        let is_slice = d.has_slice_name();
        if concepts.contains(&d.path) && (!is_slice || d.path.ends_with("[x]")) {
            needs.extend(needs_of_concept(d));
        } else if is_slice && d.min() >= 1 {
            let concept = d.path.strip_suffix(".coding");
            if concept.is_some_and(|c| concepts.iter().any(|p| p == c)) {
                needs.extend(needs_of_slice(d, sd.elements_or_none()));
            }
        }
    }
    needs
}

fn read_concept(el: &El) -> CodeableConcept {
    let coding = |c: &El| {
        // The conversion trims codes.
        let code = c.text("code").map(|c| c.java_trim().to_string());
        let coding = Coding::new(c.text("system").as_deref(), c.text("version").as_deref(), code.as_deref());
        Coding { display: c.text("display"), ..coding }
    };
    let codings = el.children_named("coding").iter().map(coding).collect();
    CodeableConcept::new(codings, el.text("text"))
}

impl Validator {
    /// Finds a guide by its URL, or by `package` or `package#version`.
    pub(super) fn find_guide(&self, reference: &str) -> Option<Resource> {
        if is_absolute_url(reference) {
            return self.context.fetch_resource("ImplementationGuide", reference, None);
        }
        let (id, version) = reference.split_once('#').map_or((reference, None), |(id, v)| (id, Some(v)));
        self.guide_of_package(id, version).filter(|_| !reference.is_empty())
    }

    fn guide_of_package(&self, id: &str, version: Option<&str>) -> Option<Resource> {
        let mut best: Option<Resource> = None;
        for guide in self.context.resources("ImplementationGuide") {
            let package = guide.package.as_deref();
            let own = guide.node.str_at("version");
            let is_named = guide.node.str_at("packageId") == Some(id) || package.is_some_and(|p| p.id == id);
            let fits = |v: &str| own == Some(v) || package.is_some_and(|p| p.version == v);
            if !is_named || !version.is_none_or(fits) {
                continue;
            }
            let is_later = best.as_ref().is_none_or(|b| match (own, b.node.str_at("version")) {
                (Some(a), Some(b)) => version::compare_resource_versions(Some(a), Some(b)) == Ordering::Greater,
                (a, _) => a.is_some(),
            });
            if is_later {
                best = Some(guide);
            }
        }
        best
    }

    /// A guide and those it depends on.
    fn guides_with(&self, guide: Resource) -> Vec<Resource> {
        let mut all: Vec<Resource> = Vec::new();
        let mut open = vec![guide];
        while let Some(g) = open.pop() {
            if all.iter().any(|k| Arc::ptr_eq(&k.node, &g.node)) {
                continue;
            }
            // Those further down come before the next ones, so they are taken from the end.
            for d in g.node.list("dependsOn").iter().rev() {
                let version = d.str_at("version");
                let by_package = d.str_at("packageId").and_then(|id| self.guide_of_package(id, version));
                let found = by_package.or_else(|| {
                    let uri = d.str_at("uri")?;
                    let url = version.map_or(uri.to_string(), |v| format!("{uri}|{v}"));
                    self.context.fetch_resource("ImplementationGuide", &url, None)
                });
                open.extend(found);
            }
            all.push(g);
        }
        all
    }

    fn profiles_of_guide(&self, guide: &Resource) -> Vec<Structure> {
        let is_usable = |sd: &Structure| {
            sd.source.str_at("derivation") == Some("constraint") && !sd.lacks_snapshot()
        };
        if let Some(package) = &guide.package {
            let is_own = |p: Option<&PackageInfo>| p.is_some_and(|p| p.id == package.id && p.version == package.version);
            let own = self.context.structures_of(is_own).filter(|sd| sd.source.str_at("derivation") == Some("constraint"));
            return own.filter_map(|sd| self.find_profile(&sd.versioned_url(), None)).filter(is_usable).collect();
        }
        let url = guide.node.str_at("url").unwrap_or_default();
        let Some((base, _)) = url.split_once("/ImplementationGuide/") else { return Vec::new() };
        let listed = guide.node.get("definition").map_or(&[][..], |d| d.list("resource")).iter();
        let references = listed.filter_map(|r| r.get("reference")?.str_at("reference"));
        let profiles = references.filter(|r| r.starts_with("StructureDefinition/"));
        profiles.filter_map(|r| self.find_profile(&format!("{base}/{r}"), None)).filter(is_usable).collect()
    }

    /// The profiles that a guide makes apply to a resource.
    pub(super) fn profiles_for(&self, guide: Resource, el: &El) -> Result<Vec<Structure>> {
        let type_name = el.fhir_type(&self.context);
        let codes: Vec<CodeableConcept> = CODE_ELEMENTS.iter().flat_map(|n| self.concepts(el, n)).collect();
        let mut found: Vec<Structure> = Vec::new();
        let has = |found: &[Structure], sd: &Structure| found.iter().any(|f| f.versioned_url() == sd.versioned_url());
        for g in self.guides_with(guide) {
            let globals = g.node.list("global").iter().filter(|x| x.str_at("type") == Some(&type_name));
            for sd in globals.filter_map(|x| self.find_profile(x.str_at("profile")?, None)) {
                if !has(&found, &sd) {
                    found.push(sd);
                }
            }
            for sd in self.profiles_of_guide(&g).into_iter().filter(|sd| sd.type_name == type_name) {
                // Its value set may not be there, so that the question alone can be an error.
                if has(&found, &sd) {
                    continue;
                }
                let needs = needs(&sd);
                if !needs.is_empty() && !codes.is_empty() && self.meets_all(&needs, &codes)? {
                    found.push(sd);
                }
            }
        }
        Ok(found)
    }

    fn concepts(&self, el: &El, name: &str) -> Vec<CodeableConcept> {
        let choice = format!("{name}[x]");
        let is_it = |c: &El| c.name == name || (c.name.starts_with(name) && c.property.definition.tail() == choice);
        let mut concepts = Vec::new();
        for c in el.all_children().filter(is_it) {
            match c.fhir_type(&self.context).as_str() {
                "CodeableConcept" => concepts.push(read_concept(&c)),
                "CodeableReference" => concepts.extend(c.child("concept").map(|c| read_concept(&c))),
                _ => {}
            }
        }
        concepts
    }

    fn meets_all(&self, needs: &[Need], codes: &[CodeableConcept]) -> Result<bool> {
        for need in needs {
            let ok = match need {
                Need::Codings(wanted) => wanted.iter().all(|(system, code)| {
                    codes.iter().flat_map(|c| &c.codings).any(|c| {
                        c.system.as_ref() == Some(system) && (code.is_none() || c.code == *code)
                    })
                }),
                Need::ValueSet(url) => self.is_any_in(url, codes)?,
            };
            if !ok {
                return Ok(false);
            }
        }
        Ok(true)
    }

    fn is_any_in(&self, url: &str, codes: &[CodeableConcept]) -> Result<bool> {
        let Some(set) = self.terminology.find_value_set(url, Rule::Default, None)? else {
            return Err(msg!("Unable_to_resolve_", url).into());
        };
        for concept in codes.iter().filter(|c| !c.codings.is_empty()) {
            let options = &self.settings.terminology;
            let answer = self.terminology.validate_concept(options, &mut concept.clone(), Some(&set))?;
            if answer.is_ok() {
                return Ok(true);
            }
            if answer.error_class.is_some_and(|c| c.is_infrastructure()) {
                return Err(answer.message().unwrap_or_else(|| "null".into()).into());
            }
        }
        Ok(false)
    }
}
