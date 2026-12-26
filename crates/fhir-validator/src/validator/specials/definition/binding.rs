//! Bindings of elements to value sets.

use crate::validator::specials::resolution_rule;
use crate::chain::try_chain;
use crate::validator::nulls::null_pointer;
use super::super::super::node::El;
use super::super::super::path::Path;
use super::super::super::report::Messages;
use super::super::super::text::java_list;
use super::super::super::{Result, Validator};
use super::{element_by_path, extension_values, Subject};
use crate::context::Context;
use crate::definitions::ext;
use crate::fhirpath::text::hash_order;
use crate::snapshot::type_characteristics;
use crate::terminology::model::{Coding, Rule, ValueSet};
use crate::terminology::{ErrorClass, ValidationOptions};
use crate::tree;
use crate::{hint, rule, warning};
use std::rc::Rc;
use std::sync::Arc;

const ADDITIONAL: &str = "http://hl7.org/fhir/tools/StructureDefinition/additional-binding";
const BINDING_STYLE: &str = "http://hl7.org/fhir/tools/StructureDefinition/elementdefinition-binding-style";

/// Types with coded values, in Java's lists.
const CODED: [&str; 5] = ["code", "Coding", "CodeableConcept", "Quantity", "CodeableReference"];
const PLAIN: [&str; 5] = ["string", "uri", "CodeableConcept", "Quantity", "CodeableReference"];

/// What a reference to a value set leads to.
struct Found {
    resource_type: String,
    experimental: bool,
}

impl Validator {
    fn is_bindable(&self, code: &str) -> Result<bool> {
        if CODED.contains(&code) || PLAIN.contains(&code) {
            return Ok(true);
        }
        if type_characteristics(&self.context, code)?.is_some_and(|c| c.iter().any(|c| c == "can-bind")) {
            return Ok(true);
        }
        for sd in try_chain(self.fetch_named_type(code), |sd| self.structure_base(sd)) {
            let sd = sd?;
            if sd.has_extension(&[BINDING_STYLE])
                || extension_values(&sd, ext::TYPE_CHARACTERISTICS).contains(&"can-bind")
                || PLAIN.contains(&sd.type_name.as_str())
            {
                return Ok(true);
            }
        }
        Ok(false)
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn check_binding(
        &self,
        m: &mut Messages,
        s: &Subject,
        is_snapshot: bool,
        binding: &El,
        place: &Rc<Path>,
        codes: &[String],
        path: &str,
        counts: bool,
    ) -> Result<bool> {
        let at = place.literal();
        let at = &*at;
        let mut ok = true;
        let types = java_list(&hash_order(codes.to_vec()));
        let is_bindable = |c: &String| self.is_bindable(c);
        if counts && !codes.iter().map(is_bindable).collect::<Result<Vec<bool>>>()?.contains(&true) {
            ok &= rule!(m, "business-rule", at, !is_snapshot, "SD_ED_BIND_NO_BINDABLE", path, &types);
        }
        if !is_snapshot {
            let bindable = codes.iter().filter(|c| CODED.contains(&c.as_str()) || matches!(c.as_str(), "string" | "url" | "uri"));
            hint!(m, "business-rule", at, bindable.count() <= 1, "SD_ED_BIND_MULTIPLE_TYPES", path, &types);
        }
        if let Some(value_set) = binding.child("valueSet") {
            let is_example = binding.text("strength").as_deref() == Some("example");
            if let Some(url) = has_reference(m, at, path, is_snapshot, &value_set) {
                resolution_rule(Some(&value_set))?;
                ok &= self.check_bound_value_set(m, s, at, path, &url, !is_example, true)?;
                for (all, id) in [
                    ("http://loinc.org/vs", "SD_ED_BIND_ALL_LOINC_CODES"),
                    ("http://snomed.info/sct?fhir_vs", "SD_ED_BIND_ALLSCT_CODES"),
                    ("http://hl7.org/fhir/ValueSet/cpt-all", "SD_ED_BIND_ALL_CPT_CODES"),
                ] {
                    warning!(m, "business-rule", at, url.as_deref() != Some(all), id, &url);
                }
            }
        }
        let push = |el: &El, i: usize| place.push(&self.context, el.clone(), Some(i), None, None);
        for (i, additional) in binding.children_named("additional").iter().enumerate() {
            let Some(value_set) = additional.child("valueSet") else { continue };
            let at = push(additional, i).literal();
            if let Some(url) = has_reference(m, &at, path, is_snapshot, &value_set) {
                resolution_rule(Some(&value_set))?;
                ok &= self.check_bound_value_set(m, s, &at, path, &url, true, false)?;
            }
        }
        for (i, additional) in binding.children_named("extension").iter().enumerate() {
            if additional.text("url").as_deref() == Some(ADDITIONAL) {
                ok &= self.check_additional_binding(m, s, is_snapshot, additional, &push(additional, i), path)?;
            }
        }
        Ok(ok)
    }

    /// An additional binding given as an extension.
    fn check_additional_binding(
        &self,
        m: &mut Messages,
        s: &Subject,
        is_snapshot: bool,
        binding: &El,
        place: &Rc<Path>,
        path: &str,
    ) -> Result<bool> {
        let at = place.literal();
        let mut ok = true;
        if let Some(extension) = binding.extension("valueSet") {
            let absent = || null_pointer("org.hl7.fhir.services.elementmodel.Element.hasPrimitiveValue()", "\"vv\"");
            let value = extension.child("value").ok_or_else(absent)?;
            if let Some(url) = has_reference(m, &at, path, is_snapshot, &value) {
                resolution_rule(Some(&value))?;
                ok &= self.check_bound_value_set(m, s, &at, path, &url, true, false)?;
            }
        }
        for usage in binding.plain_extensions("usage") {
            let absent = || null_pointer("org.hl7.fhir.services.elementmodel.Element.getProperty()", "\"element\"");
            let value = usage.child("value").ok_or_else(absent)?;
            let at = place.push(&self.context, value.clone(), None, None, None).literal();
            ok &= check_usage(m, s, &value, &value_type(&self.context, &value), &at);
        }
        Ok(ok)
    }

    #[allow(clippy::too_many_arguments)]
    fn check_bound_value_set(
        &self,
        m: &mut Messages,
        s: &Subject,
        at: &str,
        path: &str,
        url: &Option<String>,
        checks_status: bool,
        asks_server: bool,
    ) -> Result<bool> {
        let found = match url {
            Some(url) => self.find_bound(url, asks_server)?,
            None => None,
        };
        let known = found.is_some() || url.as_deref().map_or(Ok(false), |u| self.is_value_set_supported(u))?;
        warning!(m, "business-rule", at, known, "SD_ED_BIND_UNKNOWN_VS", path, url);
        let Some(found) = found else { return Ok(true) };
        let is_value_set = found.resource_type == "ValueSet";
        if !rule!(m, "business-rule", at, is_value_set, "SD_ED_BIND_NOT_VS", path, url, &found.resource_type) {
            return Ok(false);
        }
        let fits = !checks_status || !found.experimental || s.experimental;
        warning!(m, "business-rule", at, fits, "SD_ED_EXPERIMENTAL_BINDING", path, url);
        Ok(true)
    }

    fn find_bound(&self, url: &str, asks_server: bool) -> Result<Option<Found>> {
        let is_experimental = |n: &crate::json::Node| n.get("experimental").and_then(|e| e.primitive_text()) == Some("true");
        if let Some((name, r)) = self.terminology.fetch_any(url) {
            return Ok(Some(Found { resource_type: name, experimental: is_experimental(&r.node) }));
        }
        if !asks_server {
            return Ok(None);
        }
        // Java looks for any resource, which on servers can also be a code system.
        if let Some(cs) = self.terminology.find_code_system(url, Rule::Default, None)? {
            return Ok(Some(Found { resource_type: "CodeSystem".into(), experimental: cs.node.as_deref().is_some_and(is_experimental) }));
        }
        let vs = self.terminology.find_value_set_or_fail(url, Rule::Default, None, None)?;
        Ok(vs.map(|vs| Found { resource_type: "ValueSet".into(), experimental: is_experimental(&vs.node) }))
    }

    /// Whether a value set that is not known here can still be used.
    fn is_value_set_supported(&self, url: &str) -> Result<bool> {
        let mut node = tree::with(&[("resourceType", tree::string("ValueSet"))]);
        // Java's setter takes an empty text for none.
        if !url.is_empty() {
            tree::set(&mut node, "url", tree::string(url));
        }
        let vs = Arc::new(ValueSet::from_node(Arc::new(node), None));
        let mut options = ValidationOptions::default();
        (options.membership_only, options.use_client) = (true, false);
        let coding = Coding::new(Some("http://loinc.org"), None, Some("5792-7"));
        let result = self.terminology.validate_coding(&options, &coding, Some(&vs))?;
        Ok(result.error_class.is_none_or(|c| c == ErrorClass::Unknown))
    }
}

/// The canonical URL of a value set, unless Java stops because there is none.
fn has_reference(m: &mut Messages, at: &str, path: &str, is_snapshot: bool, el: &El) -> Option<Option<String>> {
    let url = el.primitive_value().or_else(|| el.text("reference"));
    let fits = !is_snapshot || url.is_some();
    warning!(m, "business-rule", at, fits, "SD_ED_SHOULD_BIND_WITH_VS", path).then_some(url)
}

/// An additional binding can depend on the value of an element of the same profile.
fn check_usage(m: &mut Messages, s: &Subject, usage: &El, value: &Option<String>, at: &str) -> bool {
    let Some(code) = usage.child("code") else { return true };
    let (system, code) = (code.text("system"), code.text("code"));
    if system.as_deref().is_none_or(|u| u != s.sd.url) {
        hint!(m, "business-rule", at, false, "SD_ED_ADDITIONAL_BINDING_USAGE_UNKNOWN", system, code);
        return true;
    }
    let path = code.as_deref().unwrap_or_default();
    let stated = s.sd.differential.iter().any(|e| e.path == path || e.path.strip_suffix("[x]") == Some(path));
    let known = stated || element_by_path(&s.sd, path).is_some();
    if !rule!(m, "business-rule", at, known, "SD_ED_ADDITIONAL_BINDING_USAGE_INVALID_ELEMENT", system, &code) {
        return false;
    }
    let wanted = "CodeableConcept";
    let id = "SD_ED_ADDITIONAL_BINDING_USAGE_INVALID_TYPE";
    value.as_ref().is_none_or(|t| rule!(m, "business-rule", at, t == wanted, id, t, wanted))
}

fn value_type(context: &Context, usage: &El) -> Option<String> {
    usage.child("value").map(|v| v.fhir_type(context))
}
