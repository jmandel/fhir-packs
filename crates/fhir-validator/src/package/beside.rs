//! A core package that is loaded beside the one of the context, as Java's loaders do it (`doPatchUrls` of `BaseLoaderR5`):
//! its definitions get URLs with the version of FHIR, so that they do not take the place of the first package's.

use super::{Package, Stored};
use crate::convert::Release;
use crate::definitions::is_absolute_url;
use crate::json::Node;
use crate::tree;
use std::sync::atomic::{AtomicUsize, Ordering};

const BASE: &str = "http://hl7.org/fhir/";
const FHIR_TYPE: &str = "http://hl7.org/fhir/StructureDefinition/structuredefinition-fhir-type";
const XML_NAMESPACE: &str = "http://hl7.org/fhir/tools/StructureDefinition/xml-namespace";

/// What Java's loader for a release puts into the URLs. That of R2B says 4.3 and that of R6 says 5.0.
fn name_of(release: Release) -> &'static str {
    match release {
        Release::R2 => "1.0",
        Release::R3 => "3.0",
        Release::R4 => "4.0",
        Release::R2B | Release::R4B => "4.3",
        Release::R5 | Release::R6 => "5.0",
    }
}

impl Package {
    /// This package with such URLs. It shares nothing with it, since this is rare.
    pub(crate) fn beside_another_core(&self) -> Result<Package, String> {
        let patch = Patch(name_of(self.release()?));
        let mut entries = self.entries.clone();
        for e in &mut entries {
            e.url = e.url.take().map(|url| patch.url(&url, &e.resource_type));
        }
        let files = self.files.keys().filter_map(|f| Some((f.clone(), Stored::Plain(self.data(f)?.into_owned()))));
        let size = AtomicUsize::new(self.size.load(Ordering::Relaxed));
        Ok(Package {
            info: self.info.clone(),
            entries,
            others: self.others.clone(),
            files: files.collect(),
            patch: Some(patch),
            size,
            ..Package::default()
        })
    }
}

/// The version for the URLs.
#[derive(Clone, Copy)]
pub(super) struct Patch(&'static str);

impl Patch {
    fn url(self, url: &str, resource_type: &str) -> String {
        let Some(rest) = url.strip_prefix(BASE) else { return url.to_string() };
        let is_one = resource_type == "CodeSystem" || rest.strip_prefix(resource_type).is_some_and(|r| r.starts_with('/'));
        if is_one { format!("{BASE}{}/{rest}", self.0) } else { url.to_string() }
    }

    fn text(self, node: &mut Node, name: &str, resource_type: &str) {
        if let Some(url) = node.str_at(name) {
            let patched = self.url(url, resource_type);
            tree::set_text(node, name, &patched);
        }
    }

    pub(super) fn apply(self, node: &mut Node) {
        let Some(resource_type) = node.str_at("resourceType").map(str::to_string) else { return };
        self.text(node, "url", &resource_type);
        match resource_type.as_str() {
            "StructureDefinition" => {
                self.text(node, "baseDefinition", "StructureDefinition");
                tree::add_extension(node, tree::make_extension(XML_NAMESPACE, ("valueUri", tree::string(BASE))));
                for view in ["snapshot", "differential"] {
                    if let Some(view) = tree::get_mut(node, view).filter(|v| v.get("element").is_some()) {
                        tree::list_mut(view, "element").iter_mut().for_each(|e| self.element(e));
                    }
                }
            }
            "ValueSet" => {
                let Some(compose) = tree::get_mut(node, "compose") else { return };
                for name in ["include", "exclude"].into_iter().filter(|n| compose.get(n).is_some()).collect::<Vec<_>>() {
                    tree::list_mut(compose, name).iter_mut().for_each(|include| self.text(include, "system", "CodeSystem"));
                }
            }
            "OperationDefinition" => self.parameters(node, "parameter"),
            _ => {}
        }
    }

    fn parameters(self, node: &mut Node, name: &str) {
        if node.get(name).is_none() {
            return;
        }
        for parameter in tree::list_mut(node, name) {
            self.binding(parameter);
            self.parameters(parameter, "part");
        }
    }

    fn binding(self, node: &mut Node) {
        if let Some(binding) = tree::get_mut(node, "binding") {
            self.text(binding, "valueSet", "ValueSet");
        }
    }

    fn element(self, element: &mut Node) {
        self.text(element, "contentReference", "StructureDefinition");
        self.binding(element);
        if element.get("type").is_none() {
            return;
        }
        for kind in tree::list_mut(element, "type") {
            let of_type = |code: &str| format!("{BASE}{}/StructureDefinition/{code}", self.0);
            if let Some(code) = kind.str_at("code").filter(|c| !is_absolute_url(c)).map(of_type) {
                tree::set_text(kind, "code", &code);
            }
            for name in ["targetProfile", "profile"] {
                self.list(kind, name);
            }
            if let Some(code) = tree::extension_text(kind, FHIR_TYPE).map(of_type) {
                tree::remove_extensions(kind, |url| url == FHIR_TYPE);
                tree::add_extension(kind, tree::make_extension(FHIR_TYPE, ("valueUrl", tree::string(&code))));
            }
        }
    }

    fn list(self, node: &mut Node, name: &str) {
        let mut items = tree::primitives(node, name);
        for item in &mut items {
            let patched = item.text().map(|url| tree::string(&self.url(url, "StructureDefinition")));
            if patched.is_some() {
                item.value = patched;
            }
        }
        if !items.is_empty() {
            tree::set_primitives(node, name, items);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::json::{parse, Composed};

    fn patched(source: &str) -> String {
        let mut node = parse(source).unwrap();
        Patch(name_of(Release::R4B)).apply(&mut node);
        Composed(&node).to_string()
    }

    #[test]
    fn definitions_name_the_version() {
        let structure = r#"{"resourceType":"StructureDefinition","url":"http://hl7.org/fhir/StructureDefinition/A","baseDefinition":"http://hl7.org/fhir/StructureDefinition/B","differential":{"element":[{"type":[{"code":"string"},{"extension":[{"url":"http://hl7.org/fhir/StructureDefinition/structuredefinition-fhir-type","valueUrl":"id"}],"code":"http://hl7.org/fhirpath/System.String"},{"code":"Reference","targetProfile":["http://hl7.org/fhir/StructureDefinition/C","http://x.org/D"]}],"binding":{"valueSet":"http://hl7.org/fhir/ValueSet/v|4.3.0"}}]}}"#;
        let base = "http://hl7.org/fhir/4.3/StructureDefinition";
        let wanted = format!(
            r#"{{"resourceType":"StructureDefinition","url":"{base}/A","baseDefinition":"{base}/B","differential":{{"element":[{{"type":[{{"code":"{base}/string"}},{{"code":"http://hl7.org/fhirpath/System.String","extension":[{{"url":"{FHIR_TYPE}","valueUrl":"{base}/id"}}]}},{{"code":"{base}/Reference","targetProfile":["{base}/C","http://x.org/D"]}}],"binding":{{"valueSet":"http://hl7.org/fhir/4.3/ValueSet/v|4.3.0"}}}}]}},"extension":[{{"url":"{XML_NAMESPACE}","valueUri":"{BASE}"}}]}}"#
        );
        assert_eq!(patched(structure), wanted);
    }

    /// Java patches the systems of value sets, but not the value sets that they include.
    #[test]
    fn terminology_names_the_version() {
        let found = patched(r#"{"resourceType":"ValueSet","url":"http://hl7.org/fhir/ValueSet/v","compose":{"include":[{"system":"http://hl7.org/fhir/s","valueSet":["http://hl7.org/fhir/ValueSet/w"]}]}}"#);
        assert_eq!(found, r#"{"resourceType":"ValueSet","url":"http://hl7.org/fhir/4.3/ValueSet/v","compose":{"include":[{"system":"http://hl7.org/fhir/4.3/s","valueSet":["http://hl7.org/fhir/ValueSet/w"]}]}}"#);
    }
}
