//! Resources inside other resources: contained ones, bundle entries and parameters.

use super::advisor::ContainedPolicy;
use super::node::El;
use super::path::{special_name, Path};
use super::report::Messages;
use super::scope::Scope;
use super::settings::IdRule;
use super::text::join_with_last;
use super::{Definition, Result, Structure, Validator};
use crate::definitions::{TypeRef, FHIR_SD};
use crate::element::Special;
use crate::{hint, rule, rule_plural};
use std::rc::Rc;

impl Validator {
    /// Validates a nested resource against the profiles that `definition` allows it to have.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn validate_nested(
        &self,
        scope: &Scope,
        m: &mut Messages,
        el: &El,
        definition: &Definition,
        path: &Rc<Path>,
        step: &str,
        id: IdRule,
        parent: &Structure,
    ) -> Result<bool> {
        let at = || (el, path.literal());
        if el.is_null {
            return Ok(rule!(m, "invalid", at(), definition.nullable, "ELEMENT_CANNOT_BE_NULL"));
        }
        if self.advisor().contained_policy(step) == ContainedPolicy::Ignore {
            return Ok(true);
        }
        let name = el.fhir_type(&self.context);
        let mut types = Vec::new();
        let mut found = None;
        for t in &definition.types {
            types.push(t.raw_code.clone());
            if t.raw_code == "Resource" || t.raw_code == name {
                found = Some(t);
                break;
            }
        }
        path.comment(&name, el.id_text().as_deref());
        let Some(type_ref) = found else {
            let types = types.join(", ");
            return Ok(rule!(m, "informational", at(), false, "Bundle_BUNDLE_Entry_Type", name, types));
        };
        if !self.is_allowed_type(&name, type_ref, parent)? {
            return self.report_disallowed_type(m, el, path, &name, type_ref, parent);
        }
        if self.advisor().contained_policy(step) != ContainedPolicy::CheckValid {
            return Ok(true);
        }
        self.validate_allowed(scope, m, el, type_ref, &name, path, id, parent)
    }

    #[allow(clippy::too_many_arguments)]
    fn validate_allowed(
        &self,
        scope: &Scope,
        m: &mut Messages,
        el: &El,
        type_ref: &TypeRef,
        name: &str,
        path: &Rc<Path>,
        mut id: IdRule,
        parent: &Structure,
    ) -> Result<bool> {
        let mut ok = true;
        let at = || (el, path.literal());
        let nested = match el.special {
            Some(Special::Contained | Special::Logical) | None => scope.for_contained(el.clone()),
            _ => scope.for_entry(el.clone(), Some(scope.resource.clone())),
        };
        self.note_resource(&nested);
        // JAVA-BUG(said-once-in-a-trial): this also counts if the messages are thrown away. Right would be to forget it
        // with them.
        if el.is_contained() && crate::budget::insert(&mut self.state.borrow_mut().contained_seen, el.key()) {
            if let Some(id) = el.id_text() {
                let ids = path.ids();
                let known = ids.borrow_mut().insert(format!("!{id}"), el.clone());
                ok &= rule!(m, "duplicate", at(), known.is_none(), "RESOURCE_DUPLICATE_CONTAINED_ID", id);
            }
        }
        path.reset_ids();
        match el.special {
            // JAVA-BUG(id-of-the-issues-of-a-bundle): `BundleIssues` is missing here.
            Some(Special::BundleEntry | Special::BundleOutcome | Special::Parameter) => id = IdRule::Optional,
            Some(Special::Contained) => {
                path.set_contained();
                // JAVA-BUG(reference-to-the-container): right would be to ask for an id only if the resource does not
                // refer to `#`.
                id = IdRule::Required;
            }
            _ => {}
        }
        // JAVA-BUG(errors-that-do-not-count): the outcome of this first round of special checks does not count. Right
        // would be that it does.
        self.check_specials(scope, m, el, path, true, ok)?;
        let special = special_name(el.special);
        let contained = el.is_contained();
        let against = |m: &mut Messages, profile: Structure| {
            self.validate_resource(nested.clone(), m, el, Some(profile), id, path, false, contained)
        };
        match type_ref.profiles.as_slice() {
            [] => {
                let profile = self.find_profile(&format!("{FHIR_SD}{name}"), Some(parent));
                let known = profile.is_some();
                ok &= rule!(m, "invalid", at(), known, "Bundle_BUNDLE_Entry_NoProfile_TYPE", special, name);
                if let Some(p) = profile {
                    ok &= against(m, p)?;
                }
            }
            [url] => {
                let profile = self.find_profile(url, type_ref.source_for(url, parent)?);
                let known = profile.is_some();
                ok &= rule!(m, "invalid", at(), known, "Bundle_BUNDLE_Entry_NoProfile_EXPL", special, name, url);
                if let Some(p) = profile {
                    ok &= against(m, p)?;
                }
            }
            urls => {
                let mut outcomes = Vec::new();
                let mut matched = Vec::new();
                for url in urls {
                    let profile = self.find_profile(url, type_ref.source_for(url, parent)?);
                    let known = profile.is_some();
                    ok &= rule!(m, "invalid", at(), known, "Bundle_BUNDLE_Entry_NoProfile_TYPE", special, url);
                    let Some(p) = profile else { continue };
                    let mut own = m.fork();
                    // A check can fail without an error, which ends Java's run (`no-errors-but-failed`). Then nothing is wrong.
                    if against(&mut own, p)? || !own.has_errors() {
                        matched.push(url.clone());
                    }
                    outcomes.push((url, own));
                }
                ok &= report_choice(m, el, path, type_ref, &matched, &outcomes);
            }
        }
        Ok(ok)
    }

    /// Lets Java's rule about unused contained resources know that this one has been looked at.
    pub(super) fn note_resource(&self, scope: &Scope) {
        self.state.borrow_mut().internal_refs.entry(scope.resource.key()).or_default();
    }

    fn is_allowed_type(&self, name: &str, allowed: &TypeRef, parent: &Structure) -> Result<bool> {
        if (allowed.profiles.is_empty() && allowed.raw_code == "Resource") || allowed.raw_code == name {
            return Ok(true);
        }
        if allowed.code != "Resource" {
            return Ok(false);
        }
        let profiles = self.all_profiles(allowed, &allowed.profiles, parent)?;
        for sd in self.lineage_of(name) {
            let sd = sd?;
            if profiles.iter().any(|p| p.url == sd.url || p.type_name == sd.type_name) {
                return Ok(true);
            }
        }
        Ok(false)
    }

    fn report_disallowed_type(
        &self,
        m: &mut Messages,
        el: &El,
        path: &Path,
        name: &str,
        allowed: &TypeRef,
        parent: &Structure,
    ) -> Result<bool> {
        let mut types: Vec<String> = Vec::new();
        for sd in self.all_profiles(allowed, &allowed.profiles, parent)? {
            if !types.contains(&sd.type_name) {
                types.push(sd.type_name.clone());
            }
        }
        let at = (el, path.literal());
        Ok(match types.as_slice() {
            [only] => rule!(m, "informational", at, false, "Bundle_BUNDLE_Entry_Type2", name, only),
            _ => {
                let list = super::text::java_list(&types);
                rule_plural!(m, "informational", at, false, types.len(), "Bundle_BUNDLE_Entry_Type3", name, list)
            }
        })
    }

    /// Whether the resource in an entry has to have an id.
    pub(super) fn id_rule(&self, holder: &El, definition: &Definition, path: &str) -> Result<IdRule> {
        const EXPECTATION: &[&str] = &["http://hl7.org/fhir/tools/StructureDefinition/id-expectation"];
        if let Some(code) = definition.extension_text(EXPECTATION) {
            return match code.to_lowercase().as_str() {
                "optional" => Ok(IdRule::Optional),
                "required" => Ok(IdRule::Required),
                "prohibited" => Ok(IdRule::Prohibited),
                _ => Err(format!("Unkonwn Id Status code '{code}'").into()),
            };
        }
        let steps: Vec<&str> = crate::budget::collect(path.split('.'));
        let ends = |parent: &str, last: &str| {
            let named = |step: &str| {
                step == parent || (step.starts_with(parent) && step[parent.len()..].starts_with('['))
            };
            steps.len() > 2 && steps[steps.len() - 1] == last && named(steps[steps.len() - 2])
        };
        if !ends("entry", "resource") {
            let optional = ends("parameter", "resource") || ends("part", "resource") || ends("response", "outcome");
            return Ok(if optional { IdRule::Optional } else { IdRule::Required });
        }
        let request = holder.child("request");
        if holder.has_child("response") {
            return Ok(IdRule::Optional);
        }
        let Some(method) = request.as_ref().and_then(|r| r.child("method")) else {
            let url = holder.text("fullUrl").unwrap_or_default();
            let temporary = url.starts_with("urn:uuid:") || url.starts_with("urn:oid:");
            return Ok(if temporary { IdRule::Optional } else { IdRule::Required });
        };
        let has_url = request.is_some_and(|r| r.has_child("url"));
        let is_put = method.value.as_deref() == Some("PUT");
        Ok(if is_put && !has_url { IdRule::Required } else { IdRule::Optional })
    }
}

/// Reports how a resource fared against a choice of profiles.
fn report_choice(
    m: &mut Messages,
    el: &El,
    path: &Path,
    type_ref: &TypeRef,
    matched: &[String],
    outcomes: &[(&String, Messages)],
) -> bool {
    let at = || (el, path.literal());
    let special = special_name(el.special);
    let code = &type_ref.raw_code;
    let all = type_ref.profiles.join(", ");
    let id = "BUNDLE_BUNDLE_ENTRY_MULTIPLE_PROFILES_NO_MATCH";
    if rule!(m, "invalid", at(), !matched.is_empty(), id, "", special, code, all) {
        let id = "BUNDLE_BUNDLE_ENTRY_MULTIPLE_PROFILES_MULTIPLE_MATCHES";
        hint!(m, "invalid", at(), matched.len() == 1, id, "", special, code, matched.join(", "));
        return true;
    }
    // Java stops here if a profile is not known; that has been reported.
    for (url, outcome) in outcomes {
        let url = *url;
        let errors: Vec<String> =
            outcome.list.iter().filter(|m| m.severity.is_error()).map(|m| m.text.clone()).collect();
        let why = join_with_last(&errors, " and ");
        let id = "BUNDLE_BUNDLE_ENTRY_MULTIPLE_PROFILES_NO_MATCH_REASON";
        hint!(m, "invalid", at(), false, id, "", special, url, why);
    }
    false
}
