//! `ProfileUtilities.updateFromDefinition`: what a differential element says replaces or adds to
//! what the snapshot element inherited.

use crate::characters::JavaText;
use super::element::*;
use super::engine::{type_characteristics, Engine, NOT_INHERITED, PROFILE_ELEMENT};
use super::paths::Job;
use super::type_root::compare_values;
use super::values::{meets_pattern, same_choice};
use super::{xver, Found, UncheckedBinding, UnknownProfiles};
use crate::chain::try_chain;
use crate::context::Resource;
use crate::convert;
use crate::definitions::{parse_max, working_code, SdKind, StructureDefinition};
use crate::json::Node;
use crate::message::Severity;
use crate::model;
use crate::msg;
use crate::resolution::Rule;
use crate::terminology::implicit;
use crate::terminology::model::check_systems;
use crate::terminology::parameters::Parameters;
use crate::terminology::contained_value_set;
use crate::timezone::TimeZone;
use crate::tree::{self, Choice, Primitive};
use std::cmp::Ordering;
use std::sync::Arc;

pub const OBLIGATION: &str = "http://hl7.org/fhir/StructureDefinition/obligation";
pub const OBLIGATION_TOOLS: &str = "http://hl7.org/fhir/tools/StructureDefinition/obligation";
const OBLIGATION_SOURCE: &str = "http://hl7.org/fhir/tools/StructureDefinition/snapshot-source";
const TRANSLATION: &str = "http://hl7.org/fhir/StructureDefinition/translation";
const ADDITIONAL_BINDING: &str = "http://hl7.org/fhir/tools/StructureDefinition/additional-binding";
const SUPPRESS: &str = "http://hl7.org/fhir/StructureDefinition/elementdefinition-suppress";

/// Extensions that a differential replaces rather than adds to.
const DEFAULT_INHERITED: [&str; 5] = [
    "http://hl7.org/fhir/StructureDefinition/questionnaire-optionRestriction",
    "http://hl7.org/fhir/StructureDefinition/questionnaire-referenceProfile",
    "http://hl7.org/fhir/StructureDefinition/questionnaire-referenceResource",
    "http://hl7.org/fhir/StructureDefinition/questionnaire-unitOption",
    "http://hl7.org/fhir/StructureDefinition/mimeType",
];

/// Extensions that a differential cannot change.
const NOT_OVERRIDING: [&str; 15] = [
    "http://hl7.org/fhir/StructureDefinition/elementdefinition-translatable",
    "http://hl7.org/fhir/tools/StructureDefinition/json-name",
    "http://hl7.org/fhir/tools/StructureDefinition/elementdefinition-json-name",
    "http://hl7.org/fhir/tools/StructureDefinition/implied-string-prefix",
    "http://hl7.org/fhir/tools/StructureDefinition/json-empty-behavior",
    "http://hl7.org/fhir/tools/StructureDefinition/json-nullable",
    "http://hl7.org/fhir/tools/StructureDefinition/json-primitive-choice",
    "http://hl7.org/fhir/tools/StructureDefinition/json-property-key",
    "http://hl7.org/fhir/tools/StructureDefinition/type-specifier",
    "http://hl7.org/fhir/tools/StructureDefinition/xml-choice-group",
    "http://hl7.org/fhir/tools/StructureDefinition/xml-namespace",
    "http://hl7.org/fhir/StructureDefinition/elementdefinition-namespace",
    "http://hl7.org/fhir/tools/StructureDefinition/xml-name",
    "http://hl7.org/fhir/StructureDefinition/elementdefinition-xml-name",
    "http://hl7.org/fhir/StructureDefinition/elementdefinition-defaulttype",
];

/// Extensions whose value in a differential replaces the inherited one.
const OVERRIDING: [&str; 21] = [
    "http://hl7.org/fhir/tools/StructureDefinition/elementdefinition-date-format",
    "http://hl7.org/fhir/tools/StructureDefinition/elementdefinition-date-rules",
    "http://hl7.org/fhir/StructureDefinition/designNote",
    "http://hl7.org/fhir/StructureDefinition/elementdefinition-allowedUnits",
    "http://hl7.org/fhir/StructureDefinition/elementdefinition-question",
    "http://hl7.org/fhir/StructureDefinition/entryFormat",
    "http://hl7.org/fhir/StructureDefinition/maxDecimalPlaces",
    "http://hl7.org/fhir/StructureDefinition/maxSize",
    "http://hl7.org/fhir/StructureDefinition/minLength",
    "http://hl7.org/fhir/StructureDefinition/questionnaire-choiceOrientation",
    "http://hl7.org/fhir/StructureDefinition/questionnaire-displayCategory",
    "http://hl7.org/fhir/StructureDefinition/questionnaire-hidden",
    "http://hl7.org/fhir/StructureDefinition/questionnaire-itemControl",
    "http://hl7.org/fhir/StructureDefinition/questionnaire-signatureRequired",
    "http://hl7.org/fhir/StructureDefinition/questionnaire-sliderStepValue",
    "http://hl7.org/fhir/StructureDefinition/questionnaire-supportLink",
    "http://hl7.org/fhir/StructureDefinition/questionnaire-unit",
    "http://hl7.org/fhir/StructureDefinition/questionnaire-unitValueSet",
    "http://hl7.org/fhir/StructureDefinition/questionnaire-usageMode",
    "http://hl7.org/fhir/StructureDefinition/structuredefinition-display-hint",
    "http://hl7.org/fhir/StructureDefinition/structuredefinition-explicit-type-name",
];

/// Notes on an obligation which structure it comes from.
pub fn mark_extension(ext: &mut Node, replace: bool, source: &str) {
    if !matches!(ext.str_at("url"), Some(OBLIGATION | OBLIGATION_TOOLS)) || source.is_empty() {
        return;
    }
    let known = [OBLIGATION_SOURCE, "source"].iter().any(|u| tree::has_extension(ext, u));
    if known && !replace {
        return;
    }
    let mark = tree::make_extension(OBLIGATION_SOURCE, ("valueCanonical", tree::string(source)));
    let list = tree::list_mut(ext, "extension");
    match list.iter_mut().find(|e| e.str_at("url") == Some(OBLIGATION_SOURCE)) {
        Some(old) => *old = mark,
        None => list.push(mark),
    }
}

pub fn mark_extensions(el: &El, replace: bool, source: &str) {
    let mut node = el.edit();
    let mark = |n: &mut Node| {
        if n.get("extension").is_some() {
            for ext in tree::list_mut(n, "extension") {
                mark_extension(ext, replace, source);
            }
        }
    };
    mark(&mut node);
    if let Some(binding) = tree::get_mut(&mut node, "binding") {
        mark(binding);
    }
    if has_types(&node) {
        tree::list_mut(&mut node, "type").iter_mut().for_each(mark);
    }
}

/// Removes extensions that only describe the definition they are in.
pub fn remove_uninherited(el: &El) {
    let mut node = el.edit();
    let remove = |n: &mut Node| tree::remove_extensions(n, |u| NOT_INHERITED.contains(&u));
    remove(&mut node);
    if let Some(binding) = tree::get_mut(&mut node, "binding") {
        remove(binding);
    }
}

fn update_extensions(target: &mut Node, stated: &Node, target_sd: &str, stated_sd: &str) -> Result<(), String> {
    tree::remove_extensions(target, |u| {
        NOT_INHERITED.contains(&u)
            || (DEFAULT_INHERITED.contains(&u) && tree::has_extension(stated, u))
    });
    for ext in stated.list("extension") {
        crate::budget::look();
        let url = ext.str_at("url").unwrap_or_default();
        if ext.str_at("url").is_none() && !target.list("extension").is_empty() {
            return Err("Cannot invoke \"String.equals(Object)\" because \"theUrl\" is null".into());
        }
        let mut ext = ext.clone();
        let exists = tree::has_extension(target, url);
        if exists && NOT_OVERRIDING.contains(&url) {
            for old in tree::list_mut(target, "extension") {
                if old.str_at("url") == Some(url) {
                    mark_extension(old, true, target_sd);
                }
            }
        } else if exists && OVERRIDING.contains(&url) {
            let is_same = |e: &&mut Node| e.str_at("url") == Some(url);
            let mut same = tree::has(target, "extension").then(|| tree::list_mut(target, "extension")).into_iter().flatten().filter(is_same);
            // JAVA-BUG(replaced-extension-that-is-a-modifier): one under `modifierExtension` counts as there, and is not found then. Right would be to
            // add the new one.
            let Some(old) = same.next() else {
                let (call, getter) = ("Extension.setValue(org.hl7.fhir.model.core.DataType)", "Element.getExtensionByUrl(String)");
                return Err(null_result(&format!("org.hl7.fhir.model.core.{call}"), getter));
            };
            if same.next().is_some() {
                return Err(format!("Url {url} must have only one match"));
            }
            tree::copy_choice(&ext, old, "value");
        } else {
            mark_extension(&mut ext, false, stated_sd);
            tree::add_extension(target, ext);
        }
    }
    Ok(())
}

/// Records where an element comes from in the base type.
pub fn update_base(el: &El, base: &Node) -> Result<(), String> {
    let from = base.get("base").filter(|b| !tree::is_empty(b)).unwrap_or(base);
    let mut own = el.node().get("base").cloned().unwrap_or_else(tree::object);
    tree::set_text(&mut own, "path", path(from));
    tree::set(&mut own, "min", tree::number(min(from)));
    match text(from, "max") {
        Some(max) => tree::set_text(&mut own, "max", &max),
        None => tree::remove_element(&mut own, "max"),
    }
    tree::set(&mut el.edit(), "base", own);
    Ok(())
}

/// Adds what a slice says about slicing to what is inherited.
pub fn update_slicing(target: &El, stated: &Node) {
    let Some(stated) = stated.get("slicing") else { return };
    let mut node = target.edit();
    let slicing = tree::child_mut(&mut node, "slicing");
    if tree::has(stated, "ordered") {
        tree::copy_element(stated, slicing, "ordered");
    }
    for d in stated.list("discriminator") {
        crate::budget::look();
        let same = |k: &Node| k.str_at("type") == d.str_at("type") && k.str_at("path") == d.str_at("path");
        if !slicing.list("discriminator").iter().any(same) {
            tree::list_mut(slicing, "discriminator").push(d.clone());
        }
    }
    if tree::has(stated, "rules") {
        tree::copy_element(stated, slicing, "rules");
    }
}

/// Fills what a profile's root leaves unsaid with what the element using it says.
pub fn fill_from_base(profile: &Node, usage: &Node) -> Result<Node, String> {
    let mut result = profile.clone();
    let fields = [
        "sliceName", "label", "definition", "short", "comment", "requirements", "min", "max",
        "example", "maxLength", "mustSupport", "isSummary", "isModifier", "isModifierReason",
        "mustHaveValue", "binding",
    ];
    for name in fields {
        if !tree::has(&result, name) && tree::has(usage, name) {
            tree::copy_element(usage, &mut result, name);
        }
    }
    for name in ["fixed", "pattern", "minValue", "maxValue"] {
        if tree::choice(&result, name).is_none() {
            tree::copy_choice(usage, &mut result, name);
        }
    }
    for code in usage.list("code") {
        crate::budget::look();
        let same = |c: &Node| {
            c.str_at("system") == code.str_at("system") && c.str_at("code") == code.str_at("code")
        };
        if !result.list("code").iter().any(same) {
            tree::list_mut(&mut result, "code").push(code.clone());
        }
    }
    add_texts(&mut result, usage, "alias", "StringType.getValue()")?;
    let mut keys = Keys::of(&result);
    for c in usage.list("constraint") {
        if !keys.has(c.str_at("key"))? {
            keys.add(c);
            tree::list_mut(&mut result, "constraint").push(c.clone());
        }
    }
    for ext in usage.list("extension") {
        crate::budget::look();
        if !tree::has_extension(&result, ext.str_at("url").unwrap_or_default()) {
            tree::add_extension(&mut result, ext.clone());
        }
    }
    Ok(result)
}

/// Adds the items of a repeating primitive that are not there yet. `getter` is what Java compares them by.
fn add_texts(target: &mut Node, from: &Node, name: &str, getter: &str) -> Result<(), String> {
    let mut items = tree::primitives(target, name);
    let before = items.len();
    for item in tree::primitives(from, name) {
        crate::budget::look();
        // JAVA-BUG(alias-without-a-value): one that comes after one without a value makes Java's search for it fail. Right would be to go on.
        match items.iter().find(|i| i.text().is_none() || i.text() == item.text()) {
            Some(known) if known.text().is_none() => return Err(null_result("String.equals(Object)", getter)),
            Some(_) => {}
            None => items.push(item),
        }
    }
    if items.len() > before {
        tree::set_primitives(target, name, items);
    }
    Ok(())
}

fn has_type_profile(node: &Node) -> bool {
    node.list("type").iter().any(has_profile)
}

/// Extensions keep little of the documentation of the elements they inherit. Returns whether this
/// is an extension.
pub fn check_extension_text(el: &El) -> bool {
    let mut node = el.edit();
    let at = path(&node);
    let base_path = node.get("base").and_then(|b| b.str_at("path"));
    let is_extension =
        (at == "Extension" || is_extension_path(at)) && base_path != Some("II.extension");
    let inline = el.inherited_slice.get() && !has_type_profile(&node);
    if is_extension && !inline {
        for name in ["comment", "requirements", "alias", "mapping"] {
            tree::remove_element(&mut node, name);
        }
        tree::set_text(&mut node, "definition", "An Extension");
        tree::set_text(&mut node, "short", "Extension");
    }
    is_extension
}

/// Whether two extensions on a text say the same kind of thing. Translations have to be to the same
/// language.
fn matching_extension(target: &mut Node, ext: &Node) -> Option<usize> {
    let url = ext.str_at("url");
    let language = |e: &Node| tree::extension_text(e, "lang").map(str::to_string);
    target.list("extension").iter().position(|e| {
        e.str_at("url") == url && (url != Some(TRANSLATION) || language(e) == language(ext))
    })
}

/// A text starting with `...` continues the inherited one.
fn merge_text(target: &mut Node, stated: &Node, name: &str, joiner: &str) {
    let (new, old) = (text(stated, name), text(target, name));
    let merged = match (new, &old) {
        (Some(new), Some(old)) if new.starts_with("...") => {
            let rest = &new[3..];
            let rest = if joiner == " " { rest.java_trim() } else { rest };
            Some(format!("{old}{joiner}{rest}"))
        }
        (Some(new), _) => Some(new),
        (None, old) => old.clone(),
    };
    let inherited = tree::extra(target, name).cloned();
    let mut extra = tree::extra(stated, name).cloned().unwrap_or_else(tree::object);
    for ext in inherited.iter().flat_map(|e| e.list("extension")) {
        match matching_extension(&mut extra, ext) {
            None => tree::add_extension(&mut extra, ext.clone()),
            Some(i) => {
                let known = &mut tree::list_mut(&mut extra, "extension")[i];
                tree::copy_choice(ext, known, "value");
            }
        }
    }
    tree::remove_element(target, name);
    if let Some(merged) = merged {
        tree::set_text(target, name, &merged);
    }
    if !tree::is_empty(&extra) {
        tree::set(target, &format!("_{name}"), extra);
    }
}

fn is_larger_max(new: Option<&str>, old: Option<&str>) -> Result<bool, String> {
    Ok(old != Some("*") && (new == Some("*") || parse_max(new)? > parse_max(old)?))
}

fn same_value(a: &Choice, b: &Choice, zone: TimeZone) -> bool {
    match (a.is_primitive(), b.is_primitive()) {
        (true, true) => a.text() == b.text(),
        // JAVA-BUG(other-fixed-value-than-the-base): right would be to compare the text of dates in complex values.
        _ => same_choice(a, b, zone),
    }
}

impl Engine<'_, '_> {
    /// Applies a differential element to a snapshot element. `from_slicer` is set when the
    /// snapshot element is a slice made from its slicer, whose flags a slice may relax.
    #[allow(clippy::too_many_arguments)]
    pub fn update_from_definition(
        &self,
        job: &Job,
        target: &El,
        stated: &El,
        profile_name: &str,
        source_sd: &Arc<StructureDefinition>,
        at: &str,
        from_slicer: bool,
    ) -> Result<(), String> {
        let derived_sd = job.derived;
        let warn = |code, text| self.report(Severity::Warning, code, &format!("{profile_name}.{}", stated.path()), text);
        let error = |text| self.report(Severity::Error, "business-rule", &format!("{profile_name}.{}", stated.path()), text);
        *stated.result.borrow_mut() = Some(target.clone());
        let types_before = target.node().list("type").len();
        let is_extension = check_extension_text(target);
        let id = target.id();
        let obligations: Vec<Node> = self
            .obligation_profiles
            .borrow()
            .iter()
            .filter_map(|sd| Some(sd.element_by_id(id.as_deref()?)?.source.clone()))
            .collect();
        {
            let mut node = target.edit();
            remove_second_translatable(&mut node);
            let (target_url, stated_url) = (derived_sd.versioned_url(), source_sd.versioned_url());
            update_extensions(&mut node, &stated.node(), &target_url, &stated_url)?;
            for ext in obligations.iter().flat_map(obligation_extensions) {
                let mut ext = ext.clone();
                tree::set_text(&mut ext, "url", OBLIGATION);
                tree::add_extension(&mut node, ext);
            }
        }
        self.apply_profile_texts(target, stated, source_sd, derived_sd)?;

        if stated.has_slice_name() {
            target.set_slice_name(stated.slice_name().as_deref());
        }
        {
            let (mut node, stated_node) = (target.edit(), stated.node());
            if tree::has(&stated_node, "short") && !tree::same_element(&stated_node, &node, "short", false) {
                tree::copy_element(&stated_node, &mut node, "short");
            }
            for name in ["definition", "comment", "requirements"] {
                let restated = || {
                    let original = target.original_text.borrow();
                    original.contains_key(name) && original.get(name) == text(&stated_node, name).as_ref()
                };
                if tree::has(&stated_node, name)
                    && !tree::same_element(&stated_node, &node, name, false)
                    && !restated()
                {
                    merge_text(&mut node, &stated_node, name, "\r\n");
                }
            }
            if tree::has(&stated_node, "label") && !tree::same_element(&stated_node, &node, "label", false) {
                merge_text(&mut node, &stated_node, "label", " ");
            }
            if !path(&node).contains('.') {
                tree::remove_element(&mut node, "requirements");
            }
            if tree::has(&stated_node, "alias") && !tree::same_element(&stated_node, &node, "alias", false) {
                add_texts(&mut node, &stated_node, "alias", "StringType.getValue()")?;
            }
        }

        let differs = |name: &str| {
            stated.has(name) && !tree::same_element(&stated.node(), &target.node(), name, false)
        };
        let copy = |name: &str| tree::copy_element(&stated.node(), &mut target.edit(), name);
        if differs("min") {
            // The minimum of a slice says nothing about that of the element.
            // JAVA-BUG(looser-than-the-base): right would be to ask whether the base element is a slice, and to check
            // extensible bindings, too.
            if stated.min() < target.min() && !stated.has_slice_name() {
                error(format!(
                    "Element {}: derived min ({}) cannot be less than the base min ({}) in {}",
                    target.path(), stated.min(), target.min(), source_sd.versioned_url()
                ))?;
            }
            copy("min");
        }
        if differs("max") {
            let (new, old) = (stated.max(), target.max());
            if is_larger_max(new.as_deref(), old.as_deref())? {
                let shown = |max: Option<String>| max.unwrap_or_else(|| "null".into());
                let (at, new, old) = (target.path(), shown(new), shown(old));
                error(format!("Element {at}: derived max ({new}) cannot be greater than the base max ({old})"))?;
            }
            copy("max");
        }
        self.apply_values(target, stated, profile_name)?;
        apply_examples(&mut target.edit(), &stated.node(), self.context().time_zone);
        if stated.has("maxLength") {
            let length = |e: &El| max_length(&e.node(), self.session.given.is_some());
            let old = length(target)?;
            match (old.and(length(stated).transpose()).transpose()?, old) {
                (Some(new), Some(old)) if new > old => {
                    let at = stated.path();
                    let (new, old) = (new.to_string(), old.to_string());
                    warn("business-rule", msg!("SNAPSHOT_DIFF_LOOSENS", at, "maxLength", new, old))?;
                }
                _ if differs("maxLength") => copy("maxLength"),
                _ => {}
            }
        }
        let zone = self.context().time_zone;
        for (name, looser) in [("maxValue", Ordering::Greater), ("minValue", Ordering::Less)] {
            let (stated_node, mut node) = (stated.node(), target.edit());
            let Some(new) = tree::choice(&stated_node, name) else { continue };
            let old = tree::choice(&node, name);
            let order = old.as_ref().map(|old| compare_values(&new, old, zone)).transpose()?.flatten();
            if order == Some(looser) {
                let old = old.and_then(|o| o.text());
                warn("business-rule", msg!("SNAPSHOT_DIFF_LOOSENS", stated.path(), name, new.text(), old))?;
            } else if !old.is_some_and(|old| same_choice(&new, &old, zone)) {
                tree::copy_choice(&stated_node, &mut node, name);
            }
        }
        self.apply_must_support(target, stated, &obligations, from_slicer, &error)?;
        if differs("mustHaveValue") {
            let is_true = |e: &El| e.node().get("mustHaveValue").and_then(Node::as_bool) == Some(true);
            if is_true(target) && !is_true(stated) && !from_slicer {
                error("Illegal constraint [must-have-value = false] when [must-have-value = true] in the base profile".into())?;
            }
            copy("mustHaveValue");
        }
        if differs("valueAlternatives") {
            add_texts(&mut target.edit(), &stated.node(), "valueAlternatives", "CanonicalType.getValue()")?;
        }
        if is_extension {
            for name in ["isModifier", "isModifierReason"] {
                if differs(name) {
                    copy(name);
                }
            }
            let is_modifier = target.node().get("isModifier").and_then(Node::as_bool) == Some(true);
            if is_modifier && !target.has("isModifierReason") {
                target.set_text("isModifierReason", "Modifier extensions are labelled as such because they modify the meaning or interpretation of the resource or element that contains them");
            }
        }
        self.apply_binding(target, stated, &obligations, source_sd, derived_sd, profile_name)?;
        if differs("isSummary") {
            // Some profiles for 1.4.0 are known to do this.
            if tree::has_value(&target.node(), "isSummary") && self.context().version != "1.4.0" {
                let value = |e: &El| text(&e.node(), "isSummary");
                let id = "Error_in_profile__at__Base_isSummary___derived_isSummary__";
                return Err(self.session.fatal(msg!(id, job.derived.shown_url(), stated.path(), value(target), value(stated))));
            }
            copy("isSummary");
        }
        self.apply_types(job, target, stated, source_sd, at)?;
        job.mappings.merge(&stated.node(), &mut target.edit())?;
        self.apply_constraints(target, stated, source_sd, profile_name)?;
        add_texts(&mut target.edit(), &stated.node(), "condition", "IdType.primitiveValue()")?;
        let types = target.types();
        let restricted = stated.has("type") && types.len() < types_before;
        self.remove_inapplicable(target, restricted)?;

        for kind in ["fixed", "pattern"] {
            let value_type = tree::choice(&target.node(), kind).map(|c| c.type_name.to_string());
            if let Some(value_type) = value_type {
                self.check_value_type(target, &value_type, source_sd, kind)?;
            }
        }
        Ok(())
    }

    /// The documentation of an extension or resource profile replaces that of the element which
    /// uses it.
    fn apply_profile_texts(
        &self,
        target: &El,
        stated: &El,
        source_sd: &StructureDefinition,
        derived_sd: &StructureDefinition,
    ) -> Result<(), String> {
        let mut profile = None;
        if target.has_slice_name() {
            if let [only] = target.types().as_slice() {
                if let Some(p) = first_profile(only) {
                    profile = self.find_stated(&p, source_sd)?;
                }
            }
        }
        let types = stated.types();
        let stated_profile = types.first().and_then(first_profile);
        let mut report_missing = true;
        if let Some(p) = stated_profile.as_ref().filter(|_| profile.is_none()) {
            let url = p.text().unwrap_or_default();
            profile = self.find_stated(p, derived_sd)?;
            if profile.is_none() {
                profile = self.cross_version_extension(url)?;
            }
            let is_data_type = |f: &Found| {
                f.sd.type_name != "Extension" && !matches!(f.sd.kind, SdKind::Resource | SdKind::Logical)
            };
            if profile.as_ref().is_some_and(is_data_type) {
                profile = None;
                report_missing = false;
            }
        }
        let used = profile.filter(|f| f.sd.kind == SdKind::Resource || f.sd.type_name == "Extension");
        if let Some(found) = used {
            let Some(root) = found.sd.root_or_none() else {
                return Err(msg!("SNAPSHOT_IS_EMPTY", found.sd.versioned_url()));
            };
            let root = &root.source;
            let mut node = target.edit();
            let web_url = super::web_url(&found.sd);
            let fix = |t: &str| self.fix_links(t, web_url.as_deref(), true);
            if let Some(definition) = root.str_at("definition") {
                tree::set_text(&mut node, "definition", &fix(definition));
            }
            if let Some(description) = root.get("binding").and_then(|b| b.str_at("description")) {
                let binding = tree::child_mut(&mut node, "binding");
                tree::set_text(binding, "description", &fix(description));
            }
            // Java sets the value alone, so extensions that the element has stay, such as translations.
            match root.str_at("short").filter(|s| !s.is_empty()) {
                Some(short) => tree::set_text(&mut node, "short", short),
                None => tree::remove_element(&mut node, "short"),
            }
            for name in ["comment", "requirements"] {
                if tree::has(root, name) {
                    tree::copy_element(root, &mut node, name);
                }
            }
            for name in ["alias", "mapping"] {
                tree::copy_element(root, &mut node, name);
            }
            return Ok(());
        }
        let (Some(p), 1) = (&stated_profile, types.len()) else { return Ok(()) };
        if !report_missing || p.extension(PROFILE_ELEMENT).is_some() {
            return Ok(());
        }
        let (type_name, url) = (working(&types[0]), p.text().unwrap_or_default());
        let rule = self.options.unknown_profiles;
        if type_name == "Extension" && rule != UnknownProfiles::All {
            return Err(format!("Unable to find Extension definition for {url}"));
        }
        if type_name != "Extension" && rule == UnknownProfiles::None {
            return Err(format!("Unable to find {type_name} profile {url}"));
        }
        Ok(())
    }

    /// The definition of an extension for an element of another version of FHIR.
    pub fn cross_version_extension(&self, url: &str) -> Result<Option<Found>, String> {
        let xver = self.context().xver();
        if !xver.matches(url) {
            return Ok(None);
        }
        match xver.status(url) {
            xver::Status::BadVersion => {
                Err(format!("Reference to invalid version in extension url {url}"))
            }
            xver::Status::Invalid => Err(format!("Reference to invalid extension {url}")),
            xver::Status::Unknown => Err(format!("Reference to unknown extension {url}")),
            xver::Status::Valid => {
                xver.definition(url).map(|sd| self.session.complete(sd)).transpose()
            }
            xver::Status::NotAllowed => Ok(None),
        }
    }

    fn apply_values(&self, target: &El, stated: &El, profile_name: &str) -> Result<(), String> {
        let kind = |n: &Node| ["fixed", "pattern"].into_iter().find(|k| tree::choice(n, k).is_some());
        let stated_node = stated.node();
        let Some(stated_kind) = kind(&stated_node) else { return Ok(()) };
        {
            let context = self.context();
            // Java has made moments to the second of the events of a Timing in a definition of STU3 or older.
            let is_old = ["1.", "3.0"].iter().any(|v| context.version.starts_with(v));
            let in_moments = |node: &Node| is_old.then(|| {
                let mut node = node.clone();
                convert::moments_in(&mut node, context.time_zone);
                node
            });
            let node = target.node();
            let (mine, theirs) = (in_moments(&node), in_moments(&stated_node));
            let (node, stated_node) = (mine.as_ref().unwrap_or(&*node), theirs.as_ref().unwrap_or(&*stated_node));
            let value = tree::choice(stated_node, stated_kind).expect("found above");
            let location = format!("{profile_name}.{}", stated.path());
            let report = |id: &str, own: &Choice| {
                let describe = |c: &Choice| model::describe(c.value, c.extra, c.type_name);
                let (new, old) = (describe(&value), describe(own));
                let text = msg!(id, stated_kind, stated.describe(), new, old);
                self.report(Severity::Error, "business-rule", &location, text)
            };
            if let Some(own) = tree::choice(node, "fixed") {
                let agrees = match stated_kind {
                    "fixed" => same_value(&own, &value, context.time_zone),
                    _ => meets_pattern(&own, &value),
                };
                if !agrees {
                    report("SNAPSHOT_DIFF_FIXED_CONFLICT", &own)?;
                }
            } else if let Some(own) = tree::choice(node, "pattern") {
                if !meets_pattern(&value, &own) {
                    report("SNAPSHOT_DIFF_PATTERN_CONFLICT", &own)?;
                }
            }
        }
        for name in ["fixed", "pattern"] {
            let Some(new) = tree::choice(&stated_node, name) else { continue };
            let is_same = tree::choice(&target.node(), name).is_some_and(|old| same_choice(&new, &old, self.context().time_zone));
            if !is_same {
                tree::copy_choice(&stated_node, &mut target.edit(), name);
            }
        }
        Ok(())
    }

    fn apply_must_support(
        &self,
        target: &El,
        stated: &El,
        obligations: &[Node],
        from_slicer: bool,
        error: &dyn Fn(String) -> Result<(), String>,
    ) -> Result<(), String> {
        let name = "mustSupport";
        if !stated.has(name) && !obligations.iter().any(|o| tree::has(o, name)) {
            return Ok(());
        }
        let mut wanted = tree::object();
        tree::copy_element(&stated.node(), &mut wanted, name);
        merge_must_support(&mut wanted, obligations);
        let is_true = |n: &Node| n.get(name).and_then(Node::as_bool) == Some(true);
        if tree::same_element(&target.node(), &wanted, name, false) {
            return Ok(());
        }
        if is_true(&target.node()) && !is_true(&stated.node()) && !from_slicer {
            error("Illegal constraint [must-support = false] when [must-support = true] in the base profile".into())?;
        }
        tree::copy_element(&wanted, &mut target.edit(), name);
        Ok(())
    }

    fn apply_binding(
        &self,
        target: &El,
        stated: &El,
        obligations: &[Node],
        source_sd: &StructureDefinition,
        derived_sd: &StructureDefinition,
        profile_name: &str,
    ) -> Result<(), String> {
        // JAVA-BUG(obligation-for-a-bound-element): a binding that only the obligation profile states goes on to the
        // comparison with the base, as one without a strength. Right would be to compare only what the profile states.
        if !stated.has("binding") && !obligations.iter().any(|o| tree::has(o, "binding")) {
            if let Some(binding) = tree::get_mut(&mut target.edit(), "binding") {
                tree::remove_extensions(binding, |u| NOT_INHERITED.contains(&u));
            }
            return Ok(());
        }
        let (target_url, stated_url) = (derived_sd.versioned_url(), source_sd.versioned_url());
        let mut wanted = stated.node().get("binding").cloned().unwrap_or_else(tree::object);
        let had_binding = target.has("binding");
        if had_binding {
            let mut node = target.edit();
            let binding = tree::child_mut(&mut node, "binding");
            update_extensions(binding, &wanted, &target_url, &stated_url)?;
        } else {
            // What this puts in an empty binding is replaced below, but it can fail.
            update_extensions(&mut tree::object(), &wanted, &target_url, &stated_url)?;
        }
        add_obligation_bindings(&mut wanted, obligations);
        if wanted.get("additional").is_some() || wanted.get("extension").is_some() {
            tree::set(&mut stated.edit(), "binding", wanted.clone());
        }
        let own = target.node().get("binding").cloned();
        if own.as_ref().is_some_and(|o| tree::same(o, &wanted)) {
            return Ok(());
        }
        let own = own.unwrap_or_else(tree::object);
        let required = |b: &Node| b.str_at("strength") == Some("required");
        if required(&own) && !required(&wanted) {
            let strength = |b: &Node| match b.str_at("strength") {
                None if tree::has(b, "strength") => {
                    let get = "ElementDefinition$ElementDefinitionBindingComponent.getStrength()";
                    Err(null_result("org.hl7.fhir.model.core.Enumerations$BindingStrength.toCode()", get))
                }
                stated => Ok(stated.filter(|s| !s.is_empty()).unwrap_or("(none)").to_string()),
            };
            let at = stated.path();
            let text = format!("illegal attempt to change the binding on {at} from {} to {}", strength(&own)?, strength(&wanted)?);
            self.report(Severity::Error, "business-rule", &format!("{profile_name}.{at}"), text)?;
        } else if required(&own) {
            if tree::has(&own, "valueSet") && tree::has(&wanted, "valueSet") {
                // One without a value is not found, and Java names it like this.
                let url = |b: &Node| b.str_at("valueSet").unwrap_or("null").to_string();
                let check = UncheckedBinding {
                    location: format!("{profile_name}.{}", stated.path()),
                    base_location: format!("{profile_name}.{}", target.path()),
                    base: url(&own),
                    derived: url(&wanted),
                };
                let rules = (Rule::of(&own, "valueSet")?, Rule::of(&wanted, "valueSet")?);
                self.check_subset(check, (source_sd, rules.0), (derived_sd, rules.1))?;
            }
        }
        let mut new = own;
        for name in ["extension", "description", "_description"] {
            tree::remove(&mut new, name);
        }
        for ext in wanted.list("extension") {
            let mut ext = ext.clone();
            mark_extension(&mut ext, false, &stated_url);
            tree::add_extension(&mut new, ext);
        }
        // Of these two Java takes the value alone.
        for name in ["strength", "description"] {
            match wanted.str_at(name) {
                Some(value) => tree::set_text(&mut new, name, value),
                None if tree::has(&wanted, name) => drop(tree::remove(&mut new, name)),
                None => {}
            }
        }
        if tree::has(&wanted, "valueSet") {
            tree::copy_element(&wanted, &mut new, "valueSet");
        }
        for additional in wanted.list("additional") {
            let same = |a: &Node| {
                a.get("valueSet").is_some()
                    && ["valueSet", "purpose"].iter().all(|n| a.str_at(n) == additional.str_at(n))
            };
            let list = tree::list_mut(&mut new, "additional");
            let known = list.iter_mut().find(|a| additional.list("usage").is_empty() && same(a));
            match known {
                Some(known) => {
                    for name in ["any", "shortDoco", "documentation"] {
                        if tree::has(additional, name) {
                            tree::copy_element(additional, known, name);
                        }
                    }
                }
                None => list.push(additional.clone()),
            }
        }
        tree::set(&mut target.edit(), "binding", new);
        Ok(())
    }

    /// A required binding can only be replaced by one to a subset of its value set.
    fn check_subset(
        &self,
        check: UncheckedBinding,
        source: (&StructureDefinition, Rule),
        derived: (&StructureDefinition, Rule),
    ) -> Result<(), String> {
        let find = |url: &str, (sd, rule): (&StructureDefinition, Rule)| {
            if let Some(id) = url.strip_prefix('#') {
                return Ok(contained_value_set(&sd.source, id).map(|n| Resource { node: Arc::new(n), package: None }));
            }
            let known = self.context().fetch_resource("ValueSet", url, rule.from(sd).and_then(|sd| sd.package.as_deref()));
            let made = || implicit::value_set(url, &Parameters::default()).map(|m| Resource { node: m.node, package: None });
            match (known.or_else(made), self.terminology) {
                (None, Some(terminology)) => terminology.find(url),
                (known, _) => Ok(known),
            }
        };
        let (old, new) = (&check.base, &check.derived);
        let warn = |at: &str, text: String| self.report(Severity::Warning, "business-rule", at, text);
        let (base, derived) = (find(old, source)?, find(new, derived)?);
        let Some(base) = base else {
            return warn(&check.base_location, format!("Binding {old} could not be located"));
        };
        let Some(derived) = derived else {
            return warn(&check.location, format!("Binding {new} could not be located"));
        };
        check_systems(&base.node).and_then(|()| check_systems(&derived.node))?;
        let Some(terminology) = self.terminology else {
            self.unchecked.borrow_mut().push(check);
            return Ok(());
        };
        let Some(base_codes) = terminology.expand(&base) else {
            return warn(&check.base_location, format!("Binding {old} could not be expanded"));
        };
        let Some(derived_codes) = terminology.expand(&derived) else {
            return warn(&check.location, format!("Binding {new} could not be expanded"));
        };
        let error = |text: String| self.report(Severity::Error, "business-rule", &check.location, text);
        if base_codes.too_costly {
            if derived_codes.too_costly || derived_codes.codes.len() > 100 {
                return warn(&check.location, format!("Unable to check if {new} is a proper subset of {old} - base value set is too large to check"));
            }
            if !derived_codes.codes.iter().all(|c| terminology.contains(&base, c)) {
                return error(format!("Binding {new} is not a subset of binding {old}"));
            }
            return Ok(());
        }
        if base_codes.codes.len() == 1000 || derived_codes.codes.len() == 1000 {
            return warn(&check.location, format!("Unable to check if {new} is a proper subset of {old} - value set is too large to check"));
        }
        let missing = derived_codes.all().into_iter().filter(|c| {
            !base_codes.all().iter().any(|b| b.system == c.system && b.code == c.code)
        });
        let missing = hash_order(missing.map(|c| c.code.clone()));
        if missing.is_empty() {
            return Ok(());
        }
        let missing = missing.join(",");
        // Java's text: ProfileUtilities, in two parts.
        error(format!("Binding {new} is not a subset of binding {old} because The codes '{missing}' are not in the base valueset"))
    }

    fn apply_types(
        &self,
        job: &Job,
        target: &El,
        stated: &El,
        source_sd: &StructureDefinition,
        at: &str,
    ) -> Result<(), String> {
        if !stated.has("type") || tree::same_element(&stated.node(), &target.node(), "type", false) {
            return Ok(());
        }
        let inherited = target.types();
        let specializing = !job.derived.constraint;
        let mut types = stated.types();
        if target.has("type") {
            for t in &mut types {
            crate::budget::look();
                self.check_type(job, target, stated, t, source_sd, at, specializing)?;
            }
            stated.set_types(types.clone());
        }
        for t in &mut types {
            crate::budget::look();
            let same = |b: &&Node| tree::has(b, "code") && tree::has(t, "code") && working(b) == working(t);
            if let Some(b) = inherited.iter().find(same).filter(|_| !specializing) {
                for name in ["aggregation", "versioning"] {
                    if !tree::has(t, name) {
                        tree::copy_element(b, t, name);
                    }
                }
            }
            if t.get("extension").is_some() {
                for ext in tree::list_mut(t, "extension") {
                    mark_extension(ext, false, &source_sd.versioned_url());
                }
            }
        }
        target.set_types(types);
        Ok(())
    }

    /// A type must be one of those inherited, or a kind of one that is abstract.
    #[allow(clippy::too_many_arguments)]
    fn check_type(
        &self,
        job: &Job,
        target: &El,
        stated: &El,
        t: &mut Node,
        source_sd: &StructureDefinition,
        at: &str,
        specializing: bool,
    ) -> Result<(), String> {
        let described = type_text(t);
        let inherited = target.types();
        let mut ok = false;
        std::iter::once(&*t).chain(&inherited).try_for_each(|t| self.check_code_is_clear(t))?;
        for base in &inherited {
            if !self.type_matches(t, base)? {
                continue;
            }
            for ext in base.list("extension") {
                let url = ext.str_at("url").unwrap_or_default();
                let must_support = "http://hl7.org/fhir/StructureDefinition/elementdefinition-type-must-support";
                let pattern = "http://hl7.org/fhir/StructureDefinition/elementdefinition-pattern";
                let copied = [pattern, OBLIGATION, OBLIGATION_TOOLS].contains(&url)
                    || (url == must_support && !tree::has_extension(t, url));
                if copied {
                    tree::add_extension(t, ext.clone());
                }
            }
            if !tree::has(t, "targetProfile") {
                ok = true;
                continue;
            }
            let allowed = tree::primitives(base, "targetProfile");
            for target in tree::primitives(t, "targetProfile") {
                crate::budget::look();
                let url = target.text().unwrap_or("null");
                target.rule()?;
                if !tree::has(base, "targetProfile")
                    || self.conforms_to_targets(at, &stated.path(), url, &allowed, &mut Vec::new())?
                    || specializing
                {
                    ok = true;
                    continue;
                }
                let id = "Error_at__The_target_profile__is_not__valid_constraint_on_the_base_";
                let text = msg!(id, job.derived.shown_url(), stated.path(), url, print_list(&allowed));
                self.report(Severity::Error, "business-rule", &stated.path(), text)?;
            }
        }
        if ok {
            return Ok(());
        }
        let id = "StructureDefinition__at__illegal_constrained_type__from__in_";
        let known = inherited.iter().map(type_text).filter(|t| t != "null").collect::<Vec<_>>().join(", ");
        Err(msg!(id, job.derived.shown_url(), stated.path(), described, known, source_sd.shown_url()))
    }

    fn type_matches(&self, t: &Node, base: &Node) -> Result<bool, String> {
        if tree::has(base, "code") {
            if working_code(base).is_none() {
                return Err("Cannot invoke \"String.equals(Object)\" because \"tt\" is null".into());
            }
            if working_code(base) == working_code(t) {
                return Ok(true);
            }
        }
        let context = self.context();
        let Some(wanted) = context.type_stated(working_code(base))? else { return Ok(false) };
        if !wanted.is_abstract && wanted.kind != SdKind::Logical {
            return Ok(false);
        }
        for sd in try_chain(context.type_stated(working_code(t))?, |sd| self.raw_base_of(sd)) {
            let sd = sd?;
            if sd.source.get("type").is_none() {
                // A type without a code makes Java look for structures without a type.
                let getter = "org.hl7.fhir.model.core.StructureDefinition.getType()";
                return Err(format!("Cannot invoke \"String.equals(Object)\" because the return value of \"{getter}\" is null"));
            }
            if sd.type_name == wanted.type_name {
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// Whether a target profile is derived from, or imposes, one of those allowed.
    fn conforms_to_targets(
        &self,
        at: &str,
        element: &str,
        url: &str,
        allowed: &[Primitive],
        seen: &mut Vec<String>,
    ) -> Result<bool, String> {
        // A listed profile may state a version that the reference leaves out.
        let listed = |u: &str| {
            let rest = |a: &Primitive| a.text().and_then(|t| t.strip_prefix(u)).map(|r| r.is_empty() || r.starts_with('|'));
            allowed.iter().any(|a| rest(a) == Some(true))
        };
        if listed(url) || (url.contains('|') && listed(without_version(url))) {
            return Ok(true);
        }
        let Some(sd) = self.context().structure_raw(url, None) else {
            let text = format!("Cannot check whether the target profile {url} on {element} is valid constraint on the base because it is not known");
            self.report_in_its_name(Severity::Warning, "business-rule", Some(at), text)?;
            return Ok(true);
        };
        // One that imposes itself says nothing new. Java does not end then.
        if seen.contains(&sd.versioned_url()) {
            return Ok(false);
        }
        seen.push(sd.versioned_url());
        if let Some(base) = &sd.base {
            Rule::of(&sd.source, "baseDefinition")?;
            if self.conforms_to_targets(at, element, base, allowed, seen)? {
                return Ok(true);
            }
        }
        let impose = "http://hl7.org/fhir/StructureDefinition/structuredefinition-imposeProfile";
        for ext in sd.source.list("extension").iter().filter(|e| e.str_at("url") == Some(impose)) {
            let url = tree::canonical_value(ext)?.unwrap_or_default();
            Rule::of(ext, "valueCanonical")?;
            if self.conforms_to_targets(at, element, url, allowed, seen)? {
                return Ok(true);
            }
        }
        Ok(false)
    }

    fn apply_constraints(
        &self,
        target: &El,
        stated: &El,
        source_sd: &StructureDefinition,
        profile_name: &str,
    ) -> Result<(), String> {
        let mut node = target.edit();
        if node.get("constraint").is_some() {
            for c in tree::list_mut(&mut node, "constraint") {
                if !tree::has(c, "source") {
                    tree::set_text(c, "source", &source_sd.url);
                }
            }
        }
        let mut keys = Keys::of(&node);
        for c in stated.node().list("constraint") {
            crate::budget::look();
            let key = c.str_at("key");
            if !keys.has(key)? {
                keys.add(c);
                tree::list_mut(&mut node, "constraint").push(c.clone());
                continue;
            }
            for k in node.list("constraint").iter().filter(|k| k.str_at("key") == key) {
                if let Some((new, old)) = other_expression(c, k)? {
                    let at = stated.path();
                    let text = msg!("SNAPSHOT_CONSTRAINT_KEY_CONFLICT", key, &at, new, old);
                    let location = format!("{profile_name}.{at}");
                    self.report(Severity::Error, "business-rule", &location, text)?;
                }
            }
        }
        Ok(())
    }

    /// Removes constraints that make no sense for the types that are left.
    pub fn remove_inapplicable(&self, el: &El, types_restricted: bool) -> Result<(), String> {
        if el.has("binding") && !self.has_bindable_type(el)? {
            el.remove("binding");
        }
        let types = el.types();
        if !types_restricted || types.is_empty() {
            return Ok(());
        }
        let mut all = Vec::new();
        for t in &types {
            let Some(known) = type_characteristics(self.context(), working(t))? else {
                return Ok(());
            };
            all.extend(known);
        }
        let has = |c: &str| all.iter().any(|k| k == c);
        let mut node = el.edit();
        let mut remove_extension =
            |name: &str| {
                let url = format!("http://hl7.org/fhir/StructureDefinition/{name}");
                tree::remove_extensions(&mut node, |u| u == url)
            };
        if !has("has-length") {
            remove_extension("minLength");
        }
        if !has("is-continuous") {
            remove_extension("maxDecimalPlaces");
        }
        if !has("has-size") {
            remove_extension("maxSize");
        }
        if !has("has-length") {
            tree::remove_element(&mut node, "maxLength");
        }
        if !has("has-range") {
            tree::remove_choice(&mut node, "minValue");
            tree::remove_choice(&mut node, "maxValue");
        }
        Ok(())
    }

    fn has_bindable_type(&self, el: &El) -> Result<bool, String> {
        const BINDABLE: [&str; 7] =
            ["Coding", "CodeableConcept", "Quantity", "uri", "string", "code", "CodeableReference"];
        let mut codes: Vec<String> = el.types().iter().map(|t| working(t).to_string()).collect();
        let at = el.path();
        if codes.is_empty() && !at.contains('.') {
            codes.push(at);
        }
        let style = "http://hl7.org/fhir/tools/StructureDefinition/elementdefinition-binding-style";
        for code in &codes {
            if BINDABLE.contains(&code.as_str()) {
                return Ok(true);
            }
            let styled = self.context().type_raw(code)?.is_some_and(|sd| sd.has_extension(&[style]));
            let known = type_characteristics(self.context(), code)?;
            if styled || known.is_some_and(|k| k.iter().any(|c| c == "can-bind")) {
                return Ok(true);
            }
        }
        Ok(false)
    }

    fn check_value_type(
        &self,
        target: &El,
        value_type: &str,
        sd: &StructureDefinition,
        kind: &str,
    ) -> Result<(), String> {
        let types = target.types();
        let allowed: Vec<String> = match target.path().contains('.') {
            true => types.iter().map(|t| working(t).to_string()).filter(|c| !c.is_empty()).collect(),
            false => vec![sd.type_name.clone()],
        };
        if allowed.iter().any(|t| t == value_type) {
            return Ok(());
        }
        let noun = if types.len() == 1 { "type" } else { "types" };
        let allowed = hash_order(allowed).join(", ");
        let text = format!("The {kind} value has type '{value_type}' which is not valid (valid {noun}: [{allowed}])");
        self.report_in_its_name(Severity::Error, "conflict", target.id().as_deref(), text)
    }

    /// Adds the obligations of other profiles to an element the differential does not mention.
    pub fn add_obligations(&self, el: &El) {
        let id = el.id();
        let profiles = self.obligation_profiles.borrow();
        let elements: Vec<&Node> = profiles
            .iter()
            .filter_map(|sd| Some(&sd.element_by_id(id.as_deref()?)?.source))
            .collect();
        if elements.is_empty() {
            return;
        }
        let elements: Vec<Node> = elements.into_iter().cloned().collect();
        let mut node = el.edit();
        for ext in elements.iter().flat_map(obligation_extensions) {
            tree::add_extension(&mut node, ext.clone());
        }
        if elements.iter().any(|e| tree::has(e, "mustSupport")) {
            merge_must_support(&mut node, &elements);
        }
        if elements.iter().any(|e| tree::has(e, "binding")) {
            add_obligation_bindings(tree::child_mut(&mut node, "binding"), &elements);
        }
    }
}

fn obligation_extensions(node: &Node) -> impl Iterator<Item = &Node> {
    let is = |e: &&Node| matches!(e.str_at("url"), Some(OBLIGATION | OBLIGATION_TOOLS));
    node.list("extension").iter().filter(is)
}

fn merge_must_support(node: &mut Node, obligations: &[Node]) {
    for o in obligations {
        for ext in tree::extra(o, "mustSupport").into_iter().flat_map(|e| e.list("extension")) {
            tree::add_extension(tree::child_mut(node, "_mustSupport"), ext.clone());
        }
        if o.get("mustSupport").and_then(Node::as_bool) == Some(true) {
            tree::set(node, "mustSupport", tree::boolean(true));
        }
    }
}

/// Bindings that inform users rather than constrain content come with obligations.
fn add_obligation_bindings(binding: &mut Node, obligations: &[Node]) {
    let constrains = |p: Option<&str>| matches!(p, Some("maximum" | "required" | "extensible"));
    for o in obligations.iter().filter_map(|o| o.get("binding")) {
        for ext in o.list("extension") {
            if ext.str_at("url") == Some(ADDITIONAL_BINDING)
                && !constrains(tree::extension_text(ext, "purpose"))
                && !binding.list("extension").iter().any(|e| tree::same(e, ext))
            {
                tree::add_extension(binding, ext.clone());
            }
        }
        for a in o.list("additional") {
            let known = binding.list("additional").iter().any(|k| tree::same(k, a));
            if !constrains(a.str_at("purpose")) && !known {
                tree::list_mut(binding, "additional").push(a.clone());
            }
        }
    }
}

/// Some R5 snapshots have this extension twice.
fn remove_second_translatable(node: &mut Node) {
    let url = "http://hl7.org/fhir/StructureDefinition/elementdefinition-translatable";
    let is = |e: &Node| e.str_at("url") == Some(url);
    if node.list("extension").iter().filter(|e| is(e)).count() == 2 {
        let list = tree::list_mut(node, "extension");
        if let Some(i) = list.iter().rposition(is) {
            list.remove(i);
        }
    }
}

fn apply_examples(target: &mut Node, stated: &Node, zone: TimeZone) {
    // With those that were added on the way, which one with the extension may take away again.
    let mut all: Vec<(Node, bool)> = target.list("example").iter().map(|e| (e.clone(), false)).collect();
    for ex in stated.list("example") {
        crate::budget::look();
        let suppress = tree::has_extension(ex, SUPPRESS);
        if suppress && ex.str_at("label") == Some("$all") {
            all.iter_mut().for_each(|(_, is_removed)| *is_removed = true);
            continue;
        }
        // JAVA-BUG(example-without-a-label): one without a label is like no other. Right would be that two without one are alike.
        let same = |k: &Node| {
            let values = tree::choice(ex, "value").zip(tree::choice(k, "value"));
            ex.str_at("label").is_some_and(|l| k.str_at("label") == Some(l)) && values.is_some_and(|(a, b)| same_choice(&a, &b, zone))
        };
        let mut found = false;
        for (_, is_removed) in all.iter_mut().filter(|(k, _)| same(k)) {
            *is_removed |= suppress;
            found = true;
        }
        if !suppress && !found {
            all.push((ex.clone(), false));
        }
    }
    let all: Vec<Node> = all.into_iter().filter(|(_, is_removed)| !is_removed).map(|(e, _)| e).collect();
    tree::remove(target, "example");
    if !all.is_empty() {
        tree::set(target, "example", tree::array(all));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::json::parse;

    fn value(json: &str) -> Node {
        parse(json).unwrap()
    }

    #[test]
    fn texts_can_continue_what_is_inherited() {
        let mut target = value(r#"{"definition":"old"}"#);
        merge_text(&mut target, &value(r#"{"definition":"...new"}"#), "definition", "\r\n");
        assert_eq!(target.str_at("definition"), Some("old\r\nnew"));
        merge_text(&mut target, &value(r#"{"definition":"other"}"#), "definition", "\r\n");
        assert_eq!(target.str_at("definition"), Some("other"));
    }
}
