//! OperationDefinition, as in Java's `OperationDefinitionValidator`: whether its parameters agree with
//! the profiles for them.

use crate::fhirpath::text::ParseNumber;
use crate::validator::specials::resolution_rule;
use crate::chain::chain;
use crate::validator::nulls::null_pointer;
use super::definition::navigator::Navigator;
use crate::validator::node::El;
use crate::validator::path::Path;
use crate::validator::report::Messages;
use crate::validator::text::join_with_last;
use crate::validator::{Result, Structure, Validator};
use crate::{rule, warning};
use std::rc::Rc;

const ALLOWED_TYPE: &str = "http://hl7.org/fhir/StructureDefinition/operationdefinition-allowed-type";

/// What a profile or parameter is about, for messages.
struct Subject<'a> {
    /// `in` or `out`.
    direction: &'a str,
    name: &'a str,
    /// The profile, as `url|version`.
    profile: &'a str,
}

fn describe(list: &[String]) -> String {
    if list.is_empty() {
        return "(none)".into();
    }
    // Java leaves out those that have no value.
    let mut list: Vec<String> = list.iter().filter(|t| *t != "null").cloned().collect();
    list.sort_by(|a, b| a.encode_utf16().cmp(b.encode_utf16()));
    match list.as_slice() {
        [first @ .., last] if !first.is_empty() => format!("{} and {last}", first.join(",")),
        list => join_with_last(list, ""),
    }
}

fn read_max(max: Option<&str>) -> Option<i32> {
    match max {
        Some("*") => Some(i32::MAX),
        max => max?.parse_number().ok(),
    }
}

impl Validator {
    pub(super) fn check_operation_definition(&self, m: &mut Messages, el: &El, path: &Rc<Path>) -> Result<bool> {
        let mut ok = self.check_operation_base(m, el, path)?;
        for (name, direction) in [("inputProfile", "in"), ("outputProfile", "out")] {
            if let Some(url) = el.child(name) {
                let path = path.push(&self.context, url.clone(), None, None, None);
                ok &= self.check_parameters_profile(m, el, &url, direction, &path)?;
            }
        }
        Ok(ok)
    }

    /// An operation cannot be based on itself.
    fn check_operation_base(&self, m: &mut Messages, el: &El, path: &Rc<Path>) -> Result<bool> {
        let url = el.text("url");
        let mut last = url.clone();
        // Java looks at what the URL says, which is not the reference.
        if el.has_child("base") {
            resolution_rule(el.child("url").as_ref())?;
        }
        let find = |url: &String| self.context.fetch_resource("OperationDefinition", url, None);
        // Others can be based on each other. Java never ends then.
        for base in chain(el.text("base"), |url| find(url)?.node.str_at("base").map(str::to_string)) {
            let Some(r) = find(&base) else { break };
            let Some(url) = &url else { return Err(null_pointer("String.equals(Object)", "\"url\"")) };
            if r.node.str_at("url") == Some(url) {
                return Ok(rule!(m, "unknown", path, false, "OPDEF_CIRCULAR_DEFINITION", url, last));
            }
            last = Some(base);
        }
        Ok(true)
    }

    fn check_parameters_profile(
        &self,
        m: &mut Messages,
        el: &El,
        url: &El,
        direction: &str,
        path: &Rc<Path>,
    ) -> Result<bool> {
        let value = url.primitive_value();
        // Java describes the element rather than its value.
        let shown = format!("{}={}[{}]", url.name, url.fhir_type(&self.context), value.clone().unwrap_or_else(|| format!("{} children", url.all_children().count())));
        resolution_rule(Some(url))?;
        let sd = self.structure(value.as_deref());
        rule!(m, "unknown", path, sd.is_some(), "OPDEF_PROFILE_NOT_FOUND", direction, &shown);
        let Some(sd) = sd else { return Ok(false) };
        let fits = sd.type_name == "Parameters";
        if !rule!(m, "invalid", path, fits, "OPDEF_PROFILE_NOT_PARAMETERS", direction, &shown) {
            return Ok(false);
        }
        let context = &self.context;
        let parameters = el.children_named("parameter");
        let sliced = Navigator::new(&sd)?.child(context, "parameter")?.filter(|p| p.has_slices());
        let mut ok = true;
        let mut matched = Vec::new();
        for slice in sliced.iter().flat_map(|p| p.slices()) {
            let slice_name = slice.current().source.str_at("sliceName").map(str::to_string);
            let name = slice.child(context, "name")?;
            rule!(m, "unknown", path, name.is_some(), "OPDEF_PROFILE_NO_SLICE", direction, &slice_name);
            let Some(name) = name else {
                ok = false;
                continue;
            };
            let e = name.current();
            // Java asks here whether there is a profile, and then fails for a name without a value (`parameter-name-that-is-not-fixed`).
            // The same for a value that has only extensions, unless the operation has no parameters to compare the name with.
            let value = e.fixed().or(e.pattern()).filter(|v| v.text().is_some() || parameters.is_empty());
            rule!(m, "unknown", path, value.is_some(), "OPDEF_PROFILE_NO_FIXED", direction, slice_name);
            let Some(value) = value else {
                ok = false;
                continue;
            };
            let name = value.text();
            let is_it = |p: &El| p.text("name").as_deref() == name && p.text("use").as_deref() == Some(direction);
            let index = parameters.iter().position(is_it);
            let profile = sd.versioned_url();
            warning!(m, "unknown", path, index.is_some(), "OPDEF_PROFILE_NOT_IN_PARAM", direction, name, &profile);
            if let Some(i) = index {
                matched.push(i);
                let path = path.push(context, parameters[i].clone(), Some(i), None, None);
                let subject = Subject { direction, name: name.unwrap_or_default(), profile: &profile };
                ok &= self.compare_parameter(m, &subject, &slice, &parameters[i], &path, &sd)?;
            }
        }
        for (i, p) in parameters.iter().enumerate() {
            if !matched.contains(&i) && p.text("use").as_deref() == Some(direction) {
                let path = path.push(context, p.clone(), Some(i), None, None);
                warning!(m, "unknown", &path, false, "OPDEF_PROFILE_NOT_IN_PROFILE", direction, p.text("name"));
            }
        }
        Ok(ok)
    }

    fn compare_parameter(
        &self,
        m: &mut Messages,
        s: &Subject,
        slice: &Navigator,
        el: &El,
        path: &Rc<Path>,
        sd: &Structure,
    ) -> Result<bool> {
        let e = slice.current();
        let mut ok = true;
        let mut differs = |m: &mut Messages, what: &str, own: Option<String>, same: bool, profile: crate::i18n::Arg| {
            let id = "OPDEF_PROFILE_NOT_VALUE_MISMATCH";
            let sd = format!("StructureDefinition[{}]", sd.versioned_url());
            ok &= rule!(m, "unknown", path, same, id, s.direction, s.name, what, own, profile.clone(), sd);
        };
        let min = el.text("min");
        if let Some(own) = min.as_deref().and_then(|n| n.parse_number::<i32>().ok()).filter(|n| *n > -1) {
            differs(m, "min", min, own == e.min(), e.min().into());
        }
        let max = el.text("max");
        if let (Some(own), Some(profile)) = (read_max(max.as_deref()), read_max(e.max.as_deref())) {
            differs(m, "max", max, own == profile, e.max.as_ref().into());
        }

        let extensions = el.extensions(ALLOWED_TYPE);
        let listed = el.children_named("allowedType");
        let types: Vec<String> = if !extensions.is_empty() {
            extensions.iter().map(|e| e.text("value").unwrap_or_else(|| "null".into())).collect()
        } else if !listed.is_empty() {
            listed.iter().map(|e| e.primitive_value().unwrap_or_else(|| "null".into())).collect()
        } else {
            el.child("type").iter().map(|e| e.primitive_value().unwrap_or_else(|| "null".into())).collect()
        };
        let targets: Vec<String> =
            el.children_named("targetProfile").iter().map(|e| e.primitive_value().unwrap_or_else(|| "null".into())).collect();

        let (mut profile_types, mut profile_targets) = (Vec::new(), Vec::new());
        let context = &self.context;
        let part = |name: &str| slice.child(context, name);
        let (value, resource, parts) = (part("value")?, part("resource")?, part("part")?);
        for (place, other) in [(&value, &resource), (&resource, &value)] {
            let Some(place) = place else { continue };
            let is_required = |n: &Option<Rc<Navigator>>| n.as_ref().is_some_and(|n| n.current().min() > 0);
            if place.current().prohibited() || is_required(other) || is_required(&parts) {
                continue;
            }
            for t in &place.current().types {
                let fits = types.contains(&t.code);
                let id = "OPDEF_PROFILE_TYPE_NOT_IN_PARAMS";
                ok &= rule!(m, "invalid", path, fits, id, s.direction, s.name, &t.code, describe(&types), s.profile);
                profile_types.push(t.code.clone());
                profile_targets.extend(t.target_profiles.iter().cloned());
            }
        }
        for t in &types {
            let fits = profile_types.contains(t);
            let id = "OPDEF_PROFILE_TYPE_NOT_IN_PROFILE";
            ok &= rule!(m, "invalid", path, fits, id, s.direction, s.name, t, describe(&profile_types), s.profile);
        }
        for t in &targets {
            let fits = profile_targets.contains(t);
            let id = "OPDEF_PROFILE_PROFILE_NOT_IN_PROFILE";
            ok &= rule!(m, "invalid", path, fits, id, s.direction, s.name, t, describe(&profile_targets), s.profile);
        }
        // A parameter of any type cannot say what references in it point to.
        if el.text("type").is_some_and(|t| t != "Element") {
            for t in &profile_targets {
                let fits = targets.contains(t);
                let id = "OPDEF_PROFILE_PROFILE_NOT_IN_PARAMS";
                ok &= rule!(m, "invalid", path, fits, id, s.direction, s.name, t, describe(&targets), s.profile);
            }
        }
        Ok(ok)
    }
}
