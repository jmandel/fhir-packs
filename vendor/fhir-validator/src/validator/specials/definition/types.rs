//! The types of elements, with their profiles and targets.

use super::super::super::node::El;
use super::super::super::path::Path;
use super::super::super::report::Messages;
use super::super::super::text::java_list;
use super::super::super::{Failure, Result, Structure, Validator};
use super::{display, extension_values, read_flag, versions, Subject, VERSION_USE};
use crate::chain::chain;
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
    fn constrained_type(&self, sd: Structure) -> Option<Structure> {
        chain(Some(sd), |sd| self.structure_base(sd)).find(|sd| !sd.constraint)
    }

    /// Whether a type is, or is derived from through abstract types, the one with this name or URL.
    fn is_instance_of(&self, sd: &Structure, name: &str) -> bool {
        let is_open = |b: &Structure| self.is_r2() || b.is_abstract || b.kind == SdKind::Logical;
        let base_of = |sd: &Structure| self.structure_base(sd).filter(is_open);
        let mut bases = chain(Some(sd.clone()), base_of);
        bases.any(|sd| sd.type_name == name || sd.url == name)
    }

    pub(super) fn check_type_profiles(&self, m: &mut Messages, s: &Subject, t: &El, place: &Rc<Path>, path: &str) -> Result<bool> {
        let at = place.literal();
        let mut ok = true;
        let same_path = || s.sd.snapshot.iter().filter(|e| e.path == path);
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
                let at = push(&target);
                if self.is_for_this_version(&target)? {
                    ok &= self.check_target_profile(m, &target, &code, &at, path, s.logical);
                } else {
                    self.check_target_elsewhere(m, &target, &at)?;
                }
            }
        }
        Ok(ok)
    }

    /// Finds the profile that an element refers to, or an extension for an element of another version.
    fn find_type_profile(&self, m: &mut Messages, el: &El, at: &str) -> Result<Option<Structure>> {
        let Some(url) = el.primitive_value() else { return Ok(None) };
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
        let Some(t) = self.constrained_type(sd.clone()) else {
            return Ok(rule!(m, "exception", at, false, "SD_ED_TYPE_PROFILE_NOTYPE", url));
        };
        let fits = self.is_instance_of(&t, code);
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
            true => self.structure(url.as_deref()),
            false => self.find_type_profile(m, el, at)?,
        };
        warning!(m, "exception", at, sd.is_some(), "SD_ED_TYPE_PROFILE_UNKNOWN", &url);
        let Some(sd) = sd else { return Ok(true) };
        let Some(t) = self.constrained_type(sd.clone()) else {
            return Ok(rule!(m, "exception", at, false, "SD_ED_TYPE_PROFILE_NOTYPE", url));
        };
        let fits = if is_reference { sd.kind == SdKind::Resource } else { self.is_instance_of(&t, code) };
        let ok = rule!(m, "exception", at, fits, "SD_ED_TYPE_PROFILE_WRONG", &url, display(&t), code, path);
        let checks_modifier = !is_reference && t.type_name == "Extension";
        Ok((!checks_modifier || check_modifier(m, at, url.as_deref(), &sd, &t, code, path)) && ok)
    }

    fn check_target_profile(&self, m: &mut Messages, el: &El, code: &str, at: &str, path: &str, logical: bool) -> bool {
        let is_reference = matches!(code, "Reference" | "CodeableReference");
        if !is_reference && code != "canonical" {
            return rule!(m, "exception", at, false, "SD_ED_TYPE_NO_TARGET_PROFILE", code);
        }
        let url = el.primitive_value();
        let sd = self.structure(url.as_deref());
        warning!(m, "exception", at, sd.is_some(), "SD_ED_TYPE_PROFILE_UNKNOWN", &url);
        let Some(sd) = sd else { return true };
        let Some(t) = self.constrained_type(sd.clone()) else {
            return rule!(m, "exception", at, false, "SD_ED_TYPE_PROFILE_NOTYPE", url);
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
        rule!(m, "exception", at, fits, id, url, display(&t), code, path, wanted)
    }

    /// A target that is only for other versions has to exist in one of those.
    fn check_target_elsewhere(&self, m: &mut Messages, el: &El, at: &str) -> Result<()> {
        let limits = el.extension(VERSION_USE);
        let limit = |name: &str| limits.as_ref().and_then(|l| l.extension_text(name));
        let (start, end) = (limit(versions::START), limit(versions::END));
        let end = end.or_else(|| start.clone());
        let start = start.or_else(|| end.clone());
        let (Some(start), Some(end)) = (start, end) else { return Ok(()) };
        let url = el.primitive_value();
        let mut found = false;
        for v in versions::published(Some(&start), Some(&end))? {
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
        let parameters = |sd: &Structure| -> Vec<(Option<String>, Option<String>)> {
            let extensions = sd.source.list("extension").iter();
            let part = |e: &crate::json::Node, name: &str| tree::extension_text(e, name).map(str::to_string);
            let own = extensions.filter(|e| e.str_at("url") == Some(TYPE_PARAMETER));
            own.map(|e| (part(e, "name"), part(e, "type"))).collect()
        };
        for (name, wanted) in parameters(sd) {
            let (Some(name), Some(wanted)) = (name, wanted) else { continue };
            let Some(wanted_type) = self.fetch_type(&wanted) else { continue };
            let mut given = false;
            for e in t.extensions(TYPE_PARAMETER) {
                let Some(own) = e.extension("name") else {
                    rule!(m, "business-rule", at, false, "SD_TYPE_PARAMETER_UNKNOWN", code, "no name");
                    continue;
                };
                if own.text("value").as_ref() != Some(&name) {
                    continue;
                }
                given = true;
                let mut actual = e.extension_text("type");
                if let Some((_, own)) = parameters(&s.sd).into_iter().find(|(n, _)| n.is_some() && *n == actual) {
                    actual = own;
                }
                let found = actual.as_deref().and_then(|a| self.fetch_type(a));
                rule!(m, "business-rule", at, found.is_some(), "SD_TYPE_PARAMETER_UNKNOWN", code, &actual);
                let Some(found) = found else { continue };
                let url = sd.versioned_url();
                let fits = self.is_based_on(found.clone(), &wanted_type);
                let id = "SD_TYPE_PARAMETER_INVALID_REF";
                // Java would warn about abstract types here, but its condition never fails.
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
    let is_modifier = sd.snapshot.first().is_some_and(|e| e.is_modifier);
    let is_place = path.ends_with(".modifierExtension");
    let id = if is_modifier { "SD_ED_TYPE_PROFILE_NOT_MODIFIER" } else { "SD_ED_TYPE_PROFILE_IS_MODIFIER" };
    rule!(m, "exception", at, is_modifier == is_place, id, url, display(t), code, path)
}

fn can_be_target(t: &Structure) -> bool {
    extension_values(t, ext::TYPE_CHARACTERISTICS).contains(&"can-be-target") || read_flag(Some(t), &[LOGICAL_TARGET])
}
