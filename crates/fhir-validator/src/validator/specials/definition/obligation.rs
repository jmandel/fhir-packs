//! Obligation profiles, which only add obligations to the profile they are based on.

use crate::validator::specials::resolution_rule;
use super::super::super::node::El;
use super::super::super::path::Path;
use super::super::super::report::Messages;
use super::super::super::{Result, Structure, Validator};
use super::{read_flag, Subject};
use crate::definitions::ElementDefinition;
use crate::rule;
use std::rc::Rc;

// JAVA-BUG(flag-of-an-obligation-profile): the published flag, `obligation-profile-flag`, is missing here.
const FLAG: &[&str] = &[
    "http://hl7.org/fhir/StructureDefinition/obligation-profile",
    "http://hl7.org/fhir/tools/StructureDefinition/obligation-profile",
];
const INHERITS: [&str; 2] = [
    "http://hl7.org/fhir/StructureDefinition/inherit-obligations",
    "http://hl7.org/fhir/tools/StructureDefinition/inherit-obligations",
];
const OBLIGATION: [&str; 2] = [
    "http://hl7.org/fhir/StructureDefinition/obligation",
    "http://hl7.org/fhir/tools/StructureDefinition/obligation",
];
const ADDITIONAL: &str = "http://hl7.org/fhir/tools/StructureDefinition/additional-binding";

/// Children with their positions, which Java only counts among neighbours of the same name.
fn numbered(el: &El) -> Vec<(El, usize)> {
    let mut list: Vec<(El, usize)> = Vec::new();
    for c in el.all_children() {
        let index = list.last().map_or(0, |(p, i)| if p.name == c.name { i + 1 } else { 0 });
        list.push((c, index));
    }
    list
}

impl Validator {
    pub(super) fn check_obligations(
        &self,
        m: &mut Messages,
        s: &Subject,
        path: &Rc<Path>,
        differentials: &[El],
    ) -> Result<bool> {
        let at = path.literal();
        let mut ok = true;
        if s.el.any_extension(FLAG).and_then(|e| e.child("value")?.primitive_value()).as_deref() == Some("true") {
            if rule!(m, "invalid", &*at, s.constraint, "SD_OBGLIGATION_PROFILE_DERIVATION") {
                for list in differentials {
                    let place = path.push(&self.context, list.clone(), None, None, None);
                    for (i, el) in list.children_named("element").iter().enumerate() {
                        crate::budget::look();
                        let place = place.push(&self.context, el.clone(), Some(i), None, None);
                        ok &= self.check_obligation_element(m, el, &place, &s.base);
                    }
                }
            } else {
                ok = false;
            }
        }
        for (i, e) in s.el.children_named("extension").iter().enumerate() {
            if e.text("url").is_some_and(|u| INHERITS.contains(&u.as_str())) {
                let place = path.push(&self.context, e.clone(), Some(i), None, None);
                ok &= self.check_inherited_obligations(m, s, e, &place.literal())?;
            }
        }
        Ok(ok)
    }

    fn check_inherited_obligations(&self, m: &mut Messages, s: &Subject, e: &El, at: &str) -> Result<bool> {
        let target = e.text("value");
        if !rule!(m, "invalid", at, target.is_some(), "SD_OBGLIGATION_INHERITS_PROFILE_NO_TARGET") {
            return Ok(false);
        }
        // JAVA-BUG(unknown-obligation-profile): it is never reported that the profile is not known, and the next
        // message is given in its place. Right would be `SD_OBGLIGATION_INHERITS_PROFILE_TARGET_NOT_FOUND`.
        resolution_rule(e.child("value").as_ref())?;
        let sd = self.structure(target.as_deref());
        let id = "SD_OBGLIGATION_INHERITS_PROFILE_NOT_RIGHT_TYPE";
        if !rule!(m, "invalid", at, read_flag(sd.as_ref(), FLAG), id, &target) {
            return Ok(false);
        }
        let (own, base) = (s.el.text("baseDefinition"), sd.and_then(|sd| sd.base.clone()));
        let id = "SD_OBGLIGATION_INHERITS_PROFILE_NOT_RIGHT_BASE";
        Ok(rule!(m, "invalid", at, own.is_some() && own == base, id, target, base, own))
    }

    fn check_obligation_element(&self, m: &mut Messages, el: &El, place: &Rc<Path>, base: &Structure) -> bool {
        let id = el.text("id");
        let definition = id.as_deref().and_then(|id| base.element_by_id(id));
        let at = place.literal();
        let text = "SD_OBGLIGATION_PROFILE_UNMATCHED";
        rule!(m, "invalid", &*at, definition.is_some(), text, &id, base.versioned_url());
        let Some(definition) = definition else { return false };
        let mut ok = true;
        for (child, i) in numbered(el) {
            let place = place.push(&self.context, child.clone(), Some(i), None, None);
            let at = place.literal();
            let at = &*at;
            let illegal = "SD_OBGLIGATION_PROFILE_ILLEGAL";
            ok &= match child.name.as_str() {
                "extension" => {
                    let url = child.text("url");
                    let fits = url.as_deref().is_some_and(|u| OBLIGATION.contains(&u));
                    let what = format!("extension#{}", url.as_deref().unwrap_or("null"));
                    rule!(m, "invalid", at, fits, illegal, &id, what)
                }
                // JAVA-BUG(obligation-on-a-slice): `sliceName` of a slice that the base has, and `type`, are missing
                // here.
                "mustSupport" | "min" | "max" | "id" => true,
                "binding" => {
                    let has = definition.binding.is_some();
                    rule!(m, "invalid", at, has, "SD_OBGLIGATION_PROFILE_ILLEGAL_BINDING", &id)
                        && self.check_obligation_binding(m, &child, &place, id.as_deref(), definition)
                }
                "path" => {
                    let (own, wanted) = (child.primitive_value(), &definition.path);
                    let same = own.as_ref() == Some(wanted);
                    rule!(m, "invalid", at, same, "SD_OBGLIGATION_PROFILE_PATH_WRONG", &id, own, wanted)
                }
                name => rule!(m, "invalid", at, false, illegal, &id, name),
            };
        }
        ok
    }

    /// Only bindings that add advice are allowed.
    fn check_obligation_binding(
        &self,
        m: &mut Messages,
        el: &El,
        place: &Rc<Path>,
        id: Option<&str>,
        definition: &ElementDefinition,
    ) -> bool {
        let mut ok = true;
        for (child, i) in numbered(el) {
            let at = place.push(&self.context, child.clone(), Some(i), None, None).literal();
            let at = &*at;
            let is_advice = |code: Option<&str>| !matches!(code, Some("maximum" | "required" | "extensible"));
            let wrong_code = "SD_OBGLIGATION_PROFILE_INVALID_BINDING_CODE";
            ok &= match child.name.as_str() {
                "extension" if child.text("url").as_deref() == Some(ADDITIONAL) && !self.is_r5_plus() => {
                    let code = child.extension_text("purpose");
                    rule!(m, "invalid", at, is_advice(code.as_deref()), wrong_code, id, code)
                }
                "extension" => {
                    let what = format!("extension#{}", child.text("url").unwrap_or_else(|| "null".into()));
                    rule!(m, "invalid", at, false, "SD_OBGLIGATION_PROFILE_ILLEGAL", id, what)
                }
                "additional" if self.is_r5_plus() => {
                    let code = child.text("purpose");
                    rule!(m, "invalid", at, is_advice(code.as_deref()), wrong_code, id, code)
                }
                "strength" => {
                    let wanted = definition.binding.as_ref().and_then(|b| b.strength).map(|s| s.code());
                    let own = child.primitive_value();
                    let same = wanted.is_some() && own.as_deref() == wanted;
                    let text = "SD_OBGLIGATION_PROFILE_INVALID_BINDING_STRENGTH";
                    rule!(m, "invalid", at, same, text, id, own, wanted)
                }
                name => rule!(m, "invalid", at, false, "SD_OBGLIGATION_PROFILE_ILLEGAL_ON_BINDING", id, name),
            };
        }
        ok
    }
}
