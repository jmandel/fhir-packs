//! The types of elements, with their profiles and targets.

use crate::validator::specials::resolution_rule;
use super::super::super::node::El;
use super::super::super::path::Path;
use super::super::super::report::Messages;
use super::super::super::text::java_list;
use super::super::super::{Failure, Result, Structure, Validator};
use super::versions::{published, Limits};
use super::{display, extension_values, read_flag, Subject};
use crate::chain::try_chain;
use crate::convert::Release;
use crate::definitions::{ext, SdKind};
use crate::fhirpath::text::hash_order;
use crate::snapshot::xver::Status;
use crate::{msg, rule, rule_plural, tree, warning};
use std::rc::Rc;

pub const TYPE_PARAMETER: &str = "http://hl7.org/fhir/tools/StructureDefinition/type-parameter";
const LOGICAL_TARGET: &str = "http://hl7.org/fhir/tools/StructureDefinition/logical-target";

impl Validator {
    fn is_r2(&self) -> bool {
        matches!(Release::of(&self.context.version), Some(Release::R2 | Release::R2B))
    }

    /// The type that a profile constrains.
    fn constrained_type(&self, sd: Structure) -> Result<Option<Structure>> {
        try_chain(Some(sd), |sd| self.structure_base(sd)).find(|sd| sd.as_ref().map_or(true, |sd| !sd.constraint)).transpose()
    }

    /// Whether a type is, or is derived from through abstract types, the one with this name or URL.
    fn is_instance_of(&self, sd: &Structure, name: &str) -> Result<bool> {
        let is_open = |b: &Structure| self.is_r2() || b.is_abstract || b.kind == SdKind::Logical;
        for sd in try_chain(Some(sd.clone()), |sd| Ok::<_, Failure>(self.structure_base(sd)?.filter(is_open))) {
            let sd = sd?;
            if sd.type_name == name || sd.url == name {
                return Ok(true);
            }
        }
        Ok(false)
    }

    pub(super) fn check_type_profiles(&self, m: &mut Messages, s: &Subject, t: &El, place: &Rc<Path>, path: &str) -> Result<bool> {
        let at = place.literal();
        let mut ok = true;
        let same_path = || s.sd.elements_or_none().iter().filter(|e| e.path == path);
        let code = match t.text("code") {
            None => {
                let mut found = same_path();
                match (found.next().map(|e| e.types.as_slice()), found.next()) {
                    (Some([only]), None) => Some(only.raw_code.clone()),
                    _ => None,
                }
            }
            Some(code) => {
                let mut known: Vec<String> = Vec::new();
                for t in same_path().flat_map(|e| &e.types) {
                    if !known.contains(&t.raw_code) {
                        known.push(t.raw_code.clone());
                    }
                }
                let fits = known.is_empty() || known.contains(&code);
                let (count, known) = (known.len(), hash_order(known));
                let id = "SD_ED_TYPE_PROFILE_WRONG_TYPE";
                let url = s.sd.versioned_url();
                ok &= rule_plural!(m, "exception", &*at, fits, count, id, &code, java_list(&known), url);
                Some(code)
            }
        };
        let Some(code) = code else { return Ok(ok) };
        let push = |el: &El| place.push(&self.context, el.clone(), None, None, None).literal();
        for profile in t.children_named("profile") {
            let at = push(&profile);
            ok &= match self.is_r2() {
                true => self.check_r2_profile(m, &profile, &code, &at, path)?,
                false => self.check_type_profile(m, &profile, &code, &at, path)?,
            };
        }
        if !self.is_r2() {
            for target in t.children_named("targetProfile") {
                let place = place.push(&self.context, target.clone(), None, None, None);
                let at = place.literal();
                let (mut limits, are_valid) = Limits::of(m, &target, &place, true);
                ok &= are_valid;
                if limits.include(&self.context.version)? {
                    ok &= self.check_target_profile(m, &target, &code, &at, path, s.logical)?;
                } else {
                    ok &= limits.has_plain_start(m, &place);
                    self.check_target_elsewhere(m, &target, &limits, &at)?;
                }
            }
        }
        Ok(ok)
    }

    /// Finds the profile that an element refers to, or an extension for an element of another version.
    fn find_type_profile(&self, m: &mut Messages, el: &El, at: &str) -> Result<Option<Structure>> {
        let Some(url) = el.primitive_value() else { return Ok(None) };
        resolution_rule(Some(el))?;
        match self.structure(Some(&url)) {
            Some(sd) => Ok(Some(sd)),
            None => self.find_cross_version(m, el, at, &url),
        }
    }

    fn find_cross_version(&self, m: &mut Messages, el: &El, at: &str, url: &str) -> Result<Option<Structure>> {
        let xver = self.context.xver();
        if !xver.matches(url) {
            return Ok(None);
        }
        let (version, element) = (&url[20..23], &url[54..]);
        let (id, arg) = match xver.status(url) {
            Status::Valid => {
                let found = self.find_profile(url, None);
                // Java makes the snapshot on the spot.
                let failure = found.as_ref().and_then(|sd| sd.generated.as_ref()?.error.clone());
                return failure.map_or(Ok(found), |e| Err(e.into()));
            }
            Status::BadVersion => ("Extension_EXT_Version_Invalid", version),
            Status::Unknown => ("Extension_EXT_Version_InvalidId", element),
            Status::Invalid => ("Extension_EXT_Version_NoChange", element),
            Status::NotAllowed => ("EXTENSION_EXT_VERSION_NOTALLOWED", element),
        };
        rule!(m, "invalid", (el, format!("{at}[url='{url}']")), false, id, url, arg);
        Ok(None)
    }

    fn check_type_profile(&self, m: &mut Messages, el: &El, code: &str, at: &str, path: &str) -> Result<bool> {
        let url = el.primitive_value();
        let sd = self.find_type_profile(m, el, at)?;
        warning!(m, "exception", at, sd.is_some(), "SD_ED_TYPE_PROFILE_UNKNOWN", &url);
        let Some(sd) = sd else { return Ok(true) };
        let Some(t) = self.constrained_type(sd.clone())? else {
            return Ok(rule!(m, "exception", at, false, "SD_ED_TYPE_PROFILE_NOTYPE", url));
        };
        let fits = self.is_instance_of(&t, code)?;
        if !rule!(m, "exception", at, fits, "SD_ED_TYPE_PROFILE_WRONG", &url, display(&t), code, path) {
            return Ok(false);
        }
        let is_extension = t.type_name == "Extension";
        let what = if is_extension { "MSG_DEPENDS_ON_EXTENSION" } else { "MSG_DEPENDS_ON_PROFILE" };
        self.check_definition_status(m, el, path, &sd, &msg!(what))?;
        Ok(!is_extension || check_modifier(m, at, url.as_deref(), &sd, &t, code, path))
    }

    /// Before R3, `profile` also held the targets of references.
    fn check_r2_profile(&self, m: &mut Messages, el: &El, code: &str, at: &str, path: &str) -> Result<bool> {
        let url = el.primitive_value();
        let is_reference = code == "Reference";
        let sd = match is_reference {
            true => {
                resolution_rule(Some(el))?;
                self.structure(url.as_deref())
            }
            false => self.find_type_profile(m, el, at)?,
        };
        warning!(m, "exception", at, sd.is_some(), "SD_ED_TYPE_PROFILE_UNKNOWN", &url);
        let Some(sd) = sd else { return Ok(true) };
        let Some(t) = self.constrained_type(sd.clone())? else {
            return Ok(rule!(m, "exception", at, false, "SD_ED_TYPE_PROFILE_NOTYPE", url));
        };
        let fits = if is_reference { sd.kind == SdKind::Resource } else { self.is_instance_of(&t, code)? };
        let ok = rule!(m, "exception", at, fits, "SD_ED_TYPE_PROFILE_WRONG", &url, display(&t), code, path);
        let checks_modifier = !is_reference && t.type_name == "Extension";
        Ok((!checks_modifier || check_modifier(m, at, url.as_deref(), &sd, &t, code, path)) && ok)
    }

    fn check_target_profile(&self, m: &mut Messages, el: &El, code: &str, at: &str, path: &str, logical: bool) -> Result<bool> {
        let is_reference = matches!(code, "Reference" | "CodeableReference");
        if !is_reference && code != "canonical" {
            return Ok(rule!(m, "exception", at, false, "SD_ED_TYPE_NO_TARGET_PROFILE", code));
        }
        let url = el.primitive_value();
        resolution_rule(Some(el))?;
        let sd = self.structure(url.as_deref());
        warning!(m, "exception", at, sd.is_some(), "SD_ED_TYPE_PROFILE_UNKNOWN", &url);
        let Some(sd) = sd else { return Ok(true) };
        let Some(t) = self.constrained_type(sd.clone())? else {
            return Ok(rule!(m, "exception", at, false, "SD_ED_TYPE_PROFILE_NOTYPE", url));
        };
        let (fits, wanted) = match is_reference {
            true => (sd.kind == SdKind::Resource || (logical && can_be_target(&t)), "Resource"),
            false => {
                let name = t.type_name.as_str();
                let fits = matches!(name, "Resource" | "CanonicalResource") || self.is_canonical_type(name);
                (fits, "Canonical Resource")
            }
        };
        let id = "SD_ED_TYPE_PROFILE_WRONG_TARGET";
        Ok(rule!(m, "exception", at, fits, id, url, display(&t), code, path, wanted))
    }

    /// A target that is only for other versions has to exist in one of those.
    fn check_target_elsewhere(&self, m: &mut Messages, el: &El, limits: &Limits, at: &str) -> Result<()> {
        let end = limits.end.as_ref().or(limits.start.as_ref());
        let start = limits.start.as_ref().or(end);
        let (Some(start), Some(end)) = (start, end) else { return Ok(()) };
        let url = el.primitive_value();
        let mut found = false;
        for v in published(Some(start), Some(end))? {
            // Java takes a version that it cannot load for one that has it.
            let context = match self.context_of_version(v) {
                Ok(context) => context,
                Err(Failure::Exception(_)) => {
                    found = true;
                    continue;
                }
                Err(e) => return Err(e),
            };
            if url.as_deref().is_some_and(|u| context.fetch_structure(u, None).is_some()) {
                found = true;
                break;
            }
        }
        warning!(m, "exception", at, found, "SD_ED_TYPE_PROFILE_UNKNOWN", url);
        Ok(())
    }

    /// Checks what is given for the type parameters of a generic type.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn check_type_arguments(
        &self,
        m: &mut Messages,
        s: &Subject,
        at: &str,
        t: &El,
        code: &str,
        sd: &Structure,
        path: &str,
    ) -> Result<()> {
        // Java catches what is thrown here and shows its text, also for an extension without a value.
        let part = |e: &crate::json::Node, name: &str| -> Result<Option<String>> {
            Ok(tree::only_extension_text(e, name).map_err(Failure::Exception)?.map(str::to_string))
        };
        let parameters = |sd: &Structure| {
            let all = sd.source.list("extension").iter().filter(|e| e.str_at("url") == Some(TYPE_PARAMETER));
            all.cloned().collect::<Vec<_>>()
        };
        let nothing = || {
            let of = "org.hl7.fhir.services.elementmodel.Element.getExtensionValue(String[])";
            let called = "org.hl7.fhir.model.Base.primitiveValue()";
            Failure::Exception(format!("Cannot invoke \"{called}\" because the return value of \"{of}\" is null"))
        };
        let stated = |e: El| e.child("value").map(|v| v.value.clone()).ok_or_else(nothing);
        for parameter in parameters(sd) {
            let (Some(name), Some(wanted)) = (part(&parameter, "name")?, part(&parameter, "type")?) else { continue };
            let Some(wanted_type) = self.fetch_named_type(&wanted) else { continue };
            let mut given = false;
            for e in t.plain_extensions(TYPE_PARAMETER) {
                let Some(own) = e.extension("name") else {
                    rule!(m, "business-rule", at, false, "SD_TYPE_PARAMETER_UNKNOWN", code, "no name");
                    continue;
                };
                let own_name = stated(own)?;
                if own_name.as_ref() != Some(&name) {
                    continue;
                }
                given = true;
                let own_type = e.extension("type").ok_or_else(nothing)?;
                let mut actual = stated(own_type)?;
                for own in parameters(&s.sd) {
                    let own_name = part(&own, "name")?;
                    if own_name.is_some() && own_name == actual {
                        actual = part(&own, "type")?;
                        break;
                    }
                }
                // Nothing has an empty type: a definition without one has null.
                let found = actual.as_deref().and_then(|a| self.fetch_named_type(a));
                rule!(m, "business-rule", at, found.is_some(), "SD_TYPE_PARAMETER_UNKNOWN", code, &actual);
                let Some(found) = found else { continue };
                let url = sd.versioned_url();
                let fits = self.is_based_on(found.clone(), &wanted_type)?;
                let id = "SD_TYPE_PARAMETER_INVALID_REF";
                // JAVA-BUG(abstract-type-parameter): the warning about abstract types has a condition that never fails.
                // Right would be to give it if the type is abstract.
                rule!(m, "business-rule", at, fits, id, code, &actual, url, &name, &wanted);
            }
            let id = "SD_TYPE_PARAM_NOT_SPECIFIED";
            rule!(m, "business-rule", at, given, id, code, sd.versioned_url(), name, path);
        }
        Ok(())
    }
}

/// Modifier extensions go in `modifierExtension`, and others in `extension`.
fn check_modifier(m: &mut Messages, at: &str, url: Option<&str>, sd: &Structure, t: &Structure, code: &str, path: &str) -> bool {
    let is_modifier = sd.root_or_none().is_some_and(|e| e.is_modifier);
    let is_place = path.ends_with(".modifierExtension");
    let id = if is_modifier { "SD_ED_TYPE_PROFILE_NOT_MODIFIER" } else { "SD_ED_TYPE_PROFILE_IS_MODIFIER" };
    rule!(m, "exception", at, is_modifier == is_place, id, url, display(t), code, path)
}

fn can_be_target(t: &Structure) -> bool {
    extension_values(t, ext::TYPE_CHARACTERISTICS).contains(&"can-be-target") || read_flag(Some(t), &[LOGICAL_TARGET])
}
