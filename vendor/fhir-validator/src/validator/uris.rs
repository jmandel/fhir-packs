//! Checking URIs: their form, and whether what they refer to exists.

use super::advisor::{Destination, ReferencePolicy};
use super::node::El;
use super::report::Messages;
use super::text::{self, is_absolute, is_absolute_url, java_list};
use super::urls;
use super::values::Value;
use super::{Result, Validator};
use crate::definitions::{TypeRef, FHIR_SD};
use crate::fhirpath::text::hash_order;
use crate::message::Severity;
use crate::terminology::model::url::RESOLUTION_METHOD;
use crate::{check_as, hint, rule, warning};

/// Text that an example in the specification has where a URI should be.
const KNOWN_MISTAKE: &str = "http://www.acme.com/identifiers/patient or urn:ietf:rfc:3986 if the Identifier.value itself is a full uri";

fn at<'a>(v: &Value<'a>) -> (&'a El, &'a str) {
    (v.el, v.path)
}

impl Validator {
    pub(super) fn check_uri(&self, m: &mut Messages, v: &Value) -> Result<bool> {
        let url = v.text;
        let type_name = v.type_name;
        let mut ok = rule!(m, "invalid", at(v), !url.starts_with("oid:"), "Type_Specific_Checks_DT_URI_OID");
        ok &= rule!(m, "invalid", at(v), !url.starts_with("uuid:"), "Type_Specific_Checks_DT_URI_UUID");
        let trimmed = url.trim_matches(text::is_whitespace);
        let clean = (trimmed == url && !url.contains(' ')) || url == KNOWN_MISTAKE;
        ok &= rule!(m, "invalid", at(v), clean, "Type_Specific_Checks_DT_URI_WS", url);
        ok &= v.check_length(m);
        if type_name == "oid" {
            ok &= rule!(m, "invalid", at(v), url.starts_with("urn:oid:"), "Type_Specific_Checks_DT_OID_Start");
        }
        if type_name == "uuid" {
            ok &= rule!(m, "invalid", at(v), url.starts_with("urn:uuid:"), "Type_Specific_Checks_DT_UUID_Strat");
        }
        if type_name == "canonical" {
            let complete = url.starts_with('#') || is_absolute_url(url);
            ok &= rule!(m, "invalid", at(v), complete, "TYPE_SPECIFIC_CHECKS_CANONICAL_ABSOLUTE", url);
        }
        if let Some(id) = url.strip_prefix("urn:uuid:") {
            let id = id.split('#').next().unwrap_or(id);
            let id = if type_name == "canonical" { id.rsplit_once('|').map_or(id, |(u, _)| u) } else { id };
            ok &= rule!(m, "invalid", at(v), text::is_uuid(id), "Type_Specific_Checks_DT_UUID_Valid", id);
        }
        if let Some(oid) = url.strip_prefix("urn:oid:") {
            let oid = if type_name == "canonical" { oid.split('|').next().unwrap_or(oid) } else { oid };
            let long_enough = oid.rfind('.').is_some_and(|i| i >= 4) || oid.starts_with("1.3");
            let valid = text::is_oid(oid) && long_enough;
            ok &= rule!(m, "invalid", at(v), valid, "Type_Specific_Checks_DT_OID_Valid", oid);
        }
        if self.is_own_url(v.el) {
            let id = match v.stack.is_contained() {
                true => "TYPE_SPECIFIC_CHECKS_CANONICAL_CONTAINED",
                false => "TYPE_SPECIFIC_CHECKS_CANONICAL_ABSOLUTE",
            };
            ok &= rule!(m, "invalid", at(v), is_absolute_url(url), id, url);
        } else if v.el.property.definition.path != "Bundle.entry.fullUrl" {
            ok &= self.check_url_target(m, v)?;
        }
        Ok(ok)
    }

    /// Whether this is the element in which a canonical resource states its URL.
    fn is_own_url(&self, el: &El) -> bool {
        let base = el.property.definition.base_path.as_deref();
        base.and_then(|b| b.strip_suffix(".url")).filter(|t| !t.contains('.')).is_some_and(|t| {
            t == "CanonicalResource" || t == "MetadataResource" || self.is_canonical_type(t)
        })
    }

    /// Checks that what a URL refers to exists, and for a canonical that it has the right type.
    fn check_url_target(&self, m: &mut Messages, v: &Value) -> Result<bool> {
        let mut ok = true;
        let url = v.text;
        let internal = url.strip_prefix('#');
        if let Some(id) = internal {
            self.note_internal_reference(&v.scope.resource, id);
        }
        if self.fetcher.is_none() || v.type_name == "uuid" {
            return Ok(true);
        }
        let found = match internal {
            Some(id) => self.count_targets(&v.scope.root, id, "$", &mut Vec::new()) > 0,
            None => {
                let found = self.resolves(url, v.type_name)?;
                if found && urls::is_incorrect_sid(url) {
                    let id = "TYPE_SPECIFIC_CHECKS_DT_SID_INCORRECT";
                    warning!(m, "informational", at(v), false, id, url);
                }
                found
            }
        };
        if found {
            return if v.type_name == "canonical" { self.check_canonical_type(m, v) } else { Ok(true) };
        }
        if url.starts_with("https:") {
            let insecure = url.replace("https://", "http://");
            let wrong = self.resolves(&insecure, v.type_name)?;
            hint!(m, "informational", at(v), !wrong, "TYPE_SPECIFIC_CHECKS_DT_URL_WRONG_HTTPS", url, insecure);
        }
        let destination = if internal.is_some() { Destination::Contained } else { Destination::External };
        if internal.is_some() {
            ok &= self.report_unknown_id(m, v);
        } else if v.type_name == "canonical" {
            let is_example = urls::is_example(url);
            if is_example && self.settings.allow_examples {
                return Ok(ok);
            }
            let policy = self.advisor().reference_policy(v.path, url, destination);
            let id = "TYPE_SPECIFIC_CHECKS_DT_CANONICAL_RESOLVE";
            if matches!(policy, ReferencePolicy::CheckExists | ReferencePolicy::CheckExistsAndType) {
                let severity = if urls::is_known_space(url) { Severity::Error } else { Severity::Warning };
                ok &= check_as!(severity, m, "invalid", at(v), false, id, url);
            } else if is_example {
                ok &= rule!(m, "invalid", at(v), false, "TYPE_SPECIFIC_CHECKS_DT_URL_EXAMPLE", url);
            } else {
                hint!(m, "invalid", at(v), false, id, url);
            }
        } else {
            ok &= self.report_unknown_url(m, v);
        }
        Ok(ok)
    }

    fn report_unknown_id(&self, m: &mut Messages, v: &Value) -> bool {
        let is_link = self.is_text_link(&v.parent.el);
        let base = v.definition.base_path.as_deref().unwrap_or_default();
        let publishing = self.settings.for_publication;
        let warning = "TYPE_SPECIFIC_CHECKS_DT_URL_INTERNAL_WARN";
        if base == "Meta.source" && matches!(v.type_name, "uri" | "url") && !is_link {
            let severity = if publishing { Severity::Warning } else { Severity::Information };
            check_as!(severity, m, "invalid", at(v), false, warning, v.text);
            return true;
        }
        let is_error = publishing
            || matches!(v.type_name, "canonical" | "Reference")
            || matches!(base, "ValueSet.compose.include.system" | "ValueSet.compose.exclude.system")
            || is_link;
        if is_error {
            return rule!(m, "invalid", at(v), false, "TYPE_SPECIFIC_CHECKS_DT_URL_INTERNAL", v.text);
        }
        warning!(m, "invalid", at(v), false, warning, v.text);
        true
    }

    fn report_unknown_url(&self, m: &mut Messages, v: &Value) -> bool {
        let url = v.text;
        let holder = &v.parent.el;
        let extension = (holder.fhir_type(&self.context) == "Extension").then(|| holder.text("url")).flatten();
        let is_exempt = |is_example| {
            self.is_exempt_from_resolving(v.definition, is_absolute(url), extension.as_deref(), v.el, is_example)
        };
        let is_example = urls::is_example(url);
        let id = "Type_Specific_Checks_DT_URL_Resolve";
        if (is_example && self.settings.allow_examples) || is_exempt(true) {
            return true;
        }
        if urls::is_known_space(url) {
            return rule!(m, "invalid", at(v), false, id, url);
        }
        if is_example {
            return rule!(m, "invalid", at(v), false, "TYPE_SPECIFIC_CHECKS_DT_URL_EXAMPLE", url);
        }
        if is_exempt(false) {
            return true;
        }
        if v.path.ends_with(".meta.source") {
            hint!(m, "invalid", at(v), false, id, url);
        } else {
            warning!(m, "invalid", at(v), false, id, url);
        }
        true
    }

    /// Whether an element is in an extension that links narrative to data.
    fn is_text_link(&self, el: &El) -> bool {
        let mut el = Some(el.clone());
        while let Some(e) = el.filter(|e| e.fhir_type(&self.context) == "Extension") {
            let url = e.text("url").unwrap_or_default();
            if is_absolute_url(&url) {
                return url == urls::TEXT_LINK;
            }
            el = e.parent();
        }
        false
    }

    fn resolves(&self, url: &str, type_name: &str) -> Result<bool> {
        if urls::is_well_known(url)
            || (self.settings.allow_examples && urls::is_example(url))
            || super::extension::is_special(url)
            || self.context.xver().matches(url)
        {
            return Ok(true);
        }
        match &self.fetcher {
            Some(f) => f.resolves(&self.context, url, type_name),
            None => Ok(false),
        }
    }

    /// The version of a canonical that the terminology parameters ask for.
    fn versioned_by_parameters(&self, url: &str) -> String {
        if url.contains('|') {
            return url.to_string();
        }
        let names: [&[&str]; 2] = [
            &["force-system-version", "force-valueset-version", "force-canonical-version"],
            &["system-version", "default-valueset-version", "default-canonical-version"],
        ];
        let find = |names: &&[&str]| {
            let named = self.terminology.parameters().iter().filter(|p| names.contains(&p.name.as_str()));
            named.filter_map(|p| p.text()).find(|t| t.starts_with(url)).map(str::to_string)
        };
        names.iter().find_map(find).unwrap_or_else(|| url.to_string())
    }

    /// Checks the type of the resource that a canonical refers to.
    fn check_canonical_type(&self, m: &mut Messages, v: &Value) -> Result<bool> {
        let internal = v.text.starts_with('#');
        let destination = if internal { Destination::Contained } else { Destination::External };
        let policy = self.advisor().reference_policy(v.path, v.text, destination);
        if !policy.checks_type() {
            return Ok(true);
        }
        let url = self.versioned_by_parameters(v.text);
        let contained = url.strip_prefix('#').and_then(|id| {
            let list = v.scope.root.children_named("contained");
            list.iter().find(|c| c.id_text().as_deref() == Some(id)).map(|c| (c.fhir_type(&self.context), None))
        });
        let found = contained.or_else(|| {
            let (name, r) = self.context.fetch_any(&url)?;
            Some((name.to_string(), r.node.str_at("version").map(str::to_string)))
        });
        let found = match (found, &self.fetcher) {
            (None, Some(f)) => match f.fetch_canonical(&self.context, &url) {
                Ok(r) => r.and_then(|r| {
                    let n = &r.node;
                    Some((n.str_at("resourceType")?.to_string(), n.str_at("version").map(str::to_string)))
                }),
                // Java ignores exceptions here.
                Err(super::Failure::Exception(_)) => return Ok(true),
                Err(e) => return Err(e),
            },
            (found, _) => found,
        };
        let Some((name, version)) = found else {
            let known = policy != ReferencePolicy::CheckValid;
            let severity = if internal { Severity::Error } else { Severity::Warning };
            check_as!(severity, m, "invalid", at(v), known, "TYPE_SPECIFIC_CHECKS_DT_CANONICAL_RESOLVE_NC", url);
            return Ok(true);
        };
        let declared = v.definition.types.iter().find(|t| t.raw_code == "canonical");
        let fits = declared.is_some_and(|t| self.is_target_type(t, &name, v));
        let id = "TYPE_SPECIFIC_CHECKS_DT_CANONICAL_TYPE";
        let expected = declared.map(|t| self.target_types(t, v)).unwrap_or_default();
        if !rule!(m, "invalid", at(v), fits, id, &url, &name, java_list(&hash_order(expected))) {
            return Ok(false);
        }
        let base = v.definition.base_path.as_deref().unwrap_or_default();
        let any_version = matches!(
            base,
            "ImplementationGuide.dependsOn.uri" | "ConceptMap.group.source" | "ConceptMap.group.target"
        );
        let takes_latest = v.el.extension_text(RESOLUTION_METHOD).as_deref() == Some("latest");
        if !url.contains('|') && !any_version && !takes_latest && self.is_canonical_type(&name) {
            let versions = self.fetcher.as_ref().map(|f| f.canonical_versions(&self.context, &url));
            let mut versions = versions.unwrap_or_default();
            // Java counts all that it found, but lists each version once.
            let count = versions.len();
            versions.sort();
            versions.dedup();
            let id = "TYPE_SPECIFIC_CHECKS_DT_CANONICAL_MULTIPLE_POSSIBLE_VERSIONS";
            warning!(m, "invalid", at(v), count <= 1, id, &url, version, versions.join(", "));
        }
        Ok(true)
    }

    fn is_target_type(&self, declared: &TypeRef, name: &str, v: &Value) -> bool {
        declared.target_profiles.is_empty()
            || declared.target_profiles.iter().any(|url| {
                let sd = self.find_profile(url, Some(v.profile));
                let t = sd.map(|sd| sd.type_name.clone()).or(url.strip_prefix(FHIR_SD).map(str::to_string));
                t.is_some_and(|t| t == "Resource" || t == "CanonicalResource" || t == name)
            })
    }

    fn target_types(&self, declared: &TypeRef, v: &Value) -> Vec<String> {
        let mut types = Vec::new();
        for url in &declared.target_profiles {
            let sd = self.find_profile(url, Some(v.profile));
            let t = sd.map(|sd| sd.type_name.clone()).or(url.strip_prefix(FHIR_SD).map(str::to_string));
            types.extend(t.filter(|t| !types.contains(t)));
        }
        types
    }
}
