//! Operation parameters: those of the whole run (Java's expansion parameters), and requests.

use crate::json::Node;
use crate::terminology::model::{object, set, set_list, string, Value};
use std::sync::Arc;

#[derive(Debug, Clone, PartialEq)]
pub enum Content {
    Value(Value),
    Resource(Arc<Node>),
}

#[derive(Debug, Clone, PartialEq)]
pub struct Parameter {
    pub name: String,
    pub content: Content,
}

impl Parameter {
    pub fn text(&self) -> Option<&str> {
        match &self.content {
            Content::Value(v) => v.text(),
            Content::Resource(_) => None,
        }
    }

    pub fn value(&self) -> Option<&Value> {
        match &self.content {
            Content::Value(v) => Some(v),
            Content::Resource(_) => None,
        }
    }

    /// Whether this parameter takes the place of another: the same one if it can have only one
    /// value, or for some the one about the same URL (`url|version`).
    pub fn replaces(&self, other: &Parameter) -> bool {
        let url = |p: &Parameter| p.text().map(|t| t.split('|').next().unwrap_or(t).to_string());
        self.name == other.name
            && match self.name.as_str() {
                "designation" | "property" | "useSupplement" | "tx-resource" | "filterProperty"
                | "exclude-system" => false,
                "system-version" | "check-system-version" | "force-system-version"
                | "default-valueset-version" | "check-valueset-version"
                | "force-valueset-version" => url(self) == url(other),
                _ => true,
            }
    }

    /// Parameters that add up are never replaced.
    pub fn repeats(name: &str) -> bool {
        matches!(
            name,
            "designation" | "property" | "useSupplement" | "tx-resource" | "filterProperty"
                | "exclude-system"
        )
    }
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Parameters(pub Vec<Parameter>);

impl Parameters {
    /// What the validator starts with, for a locale such as `en-US`.
    pub fn standard(locale: &str) -> Parameters {
        let mut p = Parameters::default();
        let profile = "http://hl7.org/fhir/ExpansionProfile/dc8fd4bc-091a-424a-8a3b-6198ef146891";
        p.add("profile-url", Value::string(profile));
        p.add("defaultDisplayLanguage", Value::code(locale));
        p
    }

    /// Fixes the SNOMED CT edition, given its module, or removes a fixed one.
    pub fn set_snomed_edition(&mut self, module: Option<&str>) {
        self.0.retain(|p| {
            let sct = p.text().is_some_and(|t| t.starts_with("http://snomed.info/sct|"));
            !(p.name == "system-version" && sct && p.value().is_some_and(|v| v.kind == "Canonical"))
        });
        if let Some(m) = module {
            let version = format!("http://snomed.info/sct|http://snomed.info/sct/{m}");
            self.add("system-version", Value::new("Canonical", string(version)));
        }
    }

    pub fn read(n: &Node) -> Parameters {
        let one = |p: &Node| {
            let content = match p.get("resource") {
                Some(r) => Content::Resource(Arc::new(r.clone())),
                None => Content::Value(Value::read(p, "value")?),
            };
            Some(Parameter { name: p.str_at("name")?.to_string(), content })
        };
        Parameters(n.list("parameter").iter().filter_map(one).collect())
    }

    pub fn to_node(&self) -> Node {
        let one = |p: &Parameter| {
            let mut n = object([("name", string(&p.name))]);
            match &p.content {
                Content::Value(v) => v.write(&mut n),
                // Java does not write a resource with nothing in it.
                Content::Resource(r) if r.as_object().is_some_and(|o| o.props.iter().all(|p| p.name == "resourceType")) => {}
                Content::Resource(r) => set(&mut n, "resource", (**r).clone()),
            }
            n
        };
        let mut n = object([("resourceType", string("Parameters"))]);
        set_list(&mut n, "parameter", self.0.iter().map(one).collect());
        n
    }

    pub fn iter(&self) -> impl Iterator<Item = &Parameter> {
        self.0.iter()
    }

    pub fn named<'a, 'n>(
        &'a self,
        name: &'n str,
    ) -> impl Iterator<Item = &'a Parameter> + use<'a, 'n> {
        self.0.iter().filter(move |p| p.name == name)
    }

    pub fn has(&self, name: &str) -> bool {
        self.named(name).next().is_some()
    }

    pub fn text(&self, name: &str) -> Option<&str> {
        self.named(name).find_map(Parameter::text)
    }

    pub fn is_true(&self, name: &str) -> bool {
        self.text(name) == Some("true")
    }

    /// Whether a boolean parameter is true. A parameter that says so in a text is an error.
    pub fn flag(&self, name: &str) -> Result<bool, String> {
        for p in self.named(name) {
            if let (Content::Value(v), Some(text)) = (&p.content, p.text()) {
                if v.kind != "Boolean" {
                    let class = format!("org.hl7.fhir.model.core.{}Type", v.kind);
                    return Err(format!("Type mismatch: the type BooleanType was expected, but {class} was encountered"));
                }
                return Ok(text == "true");
            }
        }
        Ok(false)
    }

    pub fn add(&mut self, name: &str, value: Value) {
        self.0.push(Parameter { name: name.to_string(), content: Content::Value(value) });
    }

    pub fn add_resource(&mut self, name: &str, resource: Arc<Node>) {
        self.0.push(Parameter { name: name.to_string(), content: Content::Resource(resource) });
    }

    /// Replaces the first value of a parameter, or adds it.
    pub fn set(&mut self, name: &str, value: Value) {
        match self.0.iter_mut().find(|p| p.name == name) {
            Some(p) => p.content = Content::Value(value),
            None => self.add(name, value),
        }
    }

    /// `url|version` for a value set reference without a version, if a default is fixed.
    pub fn pin_value_set(&self, reference: &str) -> String {
        let pinned = (!reference.contains('|')).then(|| {
            let prefix = format!("{reference}|");
            let values = self.named("default-valueset-version").filter_map(Parameter::text);
            values.into_iter().find(|t| t.starts_with(&prefix))
        });
        pinned.flatten().unwrap_or(reference).to_string()
    }

    /// The rules for the version of a system: values of a parameter that start with `system|`.
    pub fn versions<'a, 'n>(
        &'a self,
        name: &'n str,
        system: &'n str,
    ) -> impl Iterator<Item = &'a str> + use<'a, 'n> {
        self.named(name).filter_map(Parameter::text).filter_map(move |t| {
            t.strip_prefix(system)?.strip_prefix('|')
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_flag_is_a_boolean() {
        let read = |value: &str| {
            let text = format!(r#"{{"parameter":[{{"name":"activeOnly",{value}}}]}}"#);
            Parameters::read(&crate::json::parse(&text).unwrap()).flag("activeOnly")
        };
        assert_eq!(read(r#""valueBoolean":true"#), Ok(true));
        assert_eq!(Parameters::default().flag("activeOnly"), Ok(false));
        assert!(read(r#""valueString":"true""#).unwrap_err().ends_with("org.hl7.fhir.model.core.StringType was encountered"));
    }
}
