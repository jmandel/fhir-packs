//! `SnapshotGenerationPreProcessor`: combines the differentials of additional bases with that of
//! the profile, before the profile is applied to its base.

use crate::fhirpath::text::ParseNumber;
use super::constrain::mark_extensions;
use super::element::*;
use super::engine::Engine;
use super::lookup::Children;
use super::navigator::{fill_gaps, Nav};
use super::sort::no_path;
use super::type_root::{compare_decimals, compare_values};
use super::values::same_choice;
use crate::definitions::{parse_max, ElementDefinition, StructureDefinition, NULL};
use crate::fhirpath::text::is_decimal;
use crate::json::Node;
use crate::message::cast_error;
use crate::model;
use crate::msg;
use crate::resolution::Rule;
use crate::tree::{self, Choice, Primitive};
use std::cmp::Ordering;
use std::collections::{BTreeSet, HashMap};
use std::rc::Rc;
use std::sync::Arc;

const ADDITIONAL_BASE: &str =
    "http://hl7.org/fhir/StructureDefinition/structuredefinition-additionalBase";

/// The additional bases on the way to the one that is being merged, and what those that are done say.
#[derive(Default)]
struct Merged {
    waiting: Vec<String>,
    done: HashMap<String, Vec<El>>,
}

/// The other base that is being merged, for messages.
struct Merge<'a, 's, 'c> {
    engine: &'a Engine<'s, 'c>,
    url: String,
    output: Vec<El>,
}

impl Engine<'_, '_> {
    /// Notes where the extensions in a differential come from, and adds what the profile's
    /// additional bases say.
    pub fn merge_additional_bases(
        &self,
        derived: &StructureDefinition,
        differential: Vec<El>,
    ) -> Result<Vec<El>, String> {
        self.merge_bases_after(derived, differential, &mut Merged::default())
    }

    fn merge_bases_after(
        &self,
        derived: &StructureDefinition,
        mut differential: Vec<El>,
        merged: &mut Merged,
    ) -> Result<Vec<El>, String> {
        for el in &differential {
            mark_extensions(el, false, &derived.versioned_url());
        }
        if !derived.has_extension(&[ADDITIONAL_BASE]) {
            return Ok(differential);
        }
        let others = additional_bases(derived);
        fill_gaps(derived, &mut differential)?;
        if merged.waiting.contains(&derived.versioned_url()) {
            // Own text: Java follows them until its stack is full.
            return Err(format!("{} is based on itself", derived.versioned_url()));
        }
        merged.waiting.push(derived.versioned_url());
        for base in others {
            let value = tree::choice(base, "value");
            if value.is_none() && tree::value_text(base).is_none() {
                let method = "org.hl7.fhir.model.core.DataType.primitiveValue()";
                return Err(format!("Cannot invoke \"{method}\" because the return value of \"org.hl7.fhir.model.core.Extension.getValue()\" is null"));
            }
            let url = tree::value_text(base).unwrap_or("null").to_string();
            value.and_then(|v| v.extra).map_or(Ok(Rule::Default), Rule::read)?;
            let other = self.context().structure_raw(&url, None);
            let other = other.ok_or_else(|| format!("Unable to find additional base '{url}'"))?;
            if other.type_name != derived.type_name {
                return Err("Type mismatch".into());
            }
            let elements = other.differential.iter().map(|e| Element::from_definition(e)).collect();
            if other.lacks_snapshot() && other.differential.is_empty() && tree::has(&other.source, "differential") {
                // Making its snapshot failed when Java looked for it, and left an element without anything.
                return Err(no_path("contains(java.lang.CharSequence)"));
            }
            let known = merged.done.get(&other.versioned_url());
            let elements = match known.map(|all| all.iter().map(|e| e.duplicate()).collect::<Vec<El>>()) {
                Some(elements) => elements,
                None => {
                    let mut elements = self.merge_bases_after(&other, elements, merged)?;
                    fill_gaps(&other, &mut elements)?;
                    let copies = elements.iter().map(|e| e.duplicate()).collect();
                    merged.done.insert(other.versioned_url(), copies);
                    elements
                }
            };
            let merge = Merge { engine: self, url: other.versioned_url(), output: Vec::new() };
            differential = merge.run(derived, &elements, &differential)?;
        }
        merged.waiting.pop();
        Ok(differential)
    }
}

fn additional_bases(sd: &StructureDefinition) -> Vec<&Node> {
    sd.source.list("extension").iter().filter(|e| e.str_at("url") == Some(ADDITIONAL_BASE)).collect()
}

/// The type that an element's path or its only type says it has.
fn stated_type(nav: &Nav) -> Option<String> {
    if let Some(t) = nav.implied_type.get() {
        return Some(t.clone());
    }
    match nav.current()?.types().as_slice() {
        [only] => text(only, "code"),
        _ => None,
    }
}

fn node_of(nav: &Nav) -> Result<&El, String> {
    // Own text: every place that is visited has an element.
    nav.current().ok_or_else(|| "The differential has no root".to_string())
}

impl Merge<'_, '_, '_> {
    fn run(
        mut self,
        derived: &StructureDefinition,
        base: &[El],
        source: &[El],
    ) -> Result<Vec<El>, String> {
        // Java asks for the first of each.
        let (Some(first), Some(own)) = (base.first(), source.first()) else {
            return Err("Index 0 out of bounds for length 0".into());
        };
        let root = self.element(first, own)?;
        self.output.push(root);
        let type_name = &derived.type_name;
        let sd = self.engine.context().fetch_type(type_name);
        let sd = sd.ok_or_else(|| msg!("Unknown_type__at_", type_name, type_name))?;
        let children = Children { list: sd.children(0), source: sd };
        let (base, source) = (Nav::root(type_name, base), Nav::root(type_name, source));
        self.children(Some(&base), Some(&source), &children)?;
        Ok(self.output)
    }

    fn incompatible(&self, path: &str, a: impl ToString, b: impl ToString) -> String {
        msg!("SD_ADDITIONAL_BASE_INCOMPATIBLE_VALUES", &self.url, path, a.to_string(), b.to_string())
    }

    fn copy(&mut self, nav: &Nav) -> Result<(), String> {
        self.output.push(node_of(nav)?.duplicate());
        Ok(())
    }

    fn children(
        &mut self,
        base: Option<&Nav>,
        source: Option<&Nav>,
        types: &Children,
    ) -> Result<(), String> {
        let engine = self.engine;
        for child in &types.list {
            let find = |nav: Option<&Nav>| -> Result<Option<Rc<Nav>>, String> {
                nav.map_or(Ok(None), |n| n.child(engine, child.tail()))
            };
            match (find(base)?, find(source)?) {
                (Some(b), Some(s)) => self.both(&b, &s, types, child)?,
                (Some(b), None) => {
                    self.copy(&b)?;
                    if !b.children(engine)?.is_empty() {
                        let inner = self.content(types, child, None, Some(&b))?;
                        self.children(Some(&b), None, &inner)?;
                    }
                    self.contents_of_slices(&b, types, child, false)?;
                }
                (None, Some(s)) => {
                    self.copy(&s)?;
                    self.contents_of_slices(&s, types, child, true)?;
                    if !s.children(engine)?.is_empty() {
                        let inner = self.content(types, child, Some(&s), None)?;
                        self.children(None, Some(&s), &inner)?;
                    }
                }
                (None, None) => {}
            }
        }
        Ok(())
    }

    /// As in Java, the slices themselves are not copied, only what is in them.
    fn contents_of_slices(
        &mut self,
        nav: &Nav,
        types: &Children,
        child: &ElementDefinition,
        of_source: bool,
    ) -> Result<(), String> {
        if !nav.has_slices() {
            return Ok(());
        }
        for slice in nav.slices(self.engine)? {
            let (source, base) = if of_source { (Some(&*slice), None) } else { (None, Some(&*slice)) };
            let inner = self.content(types, child, source, base)?;
            self.children(base, source, &inner)?;
        }
        Ok(())
    }

    /// Merges an element that both sides have, with its slices and content.
    fn both(
        &mut self,
        base: &Nav,
        source: &Nav,
        types: &Children,
        child: &ElementDefinition,
    ) -> Result<(), String> {
        let engine = self.engine;
        match (base.has_slices(), source.has_slices()) {
            (false, false) => {
                let merged = self.element(node_of(base)?, node_of(source)?)?;
                self.output.push(merged);
                if !source.children(engine)?.is_empty() || !base.children(engine)?.is_empty() {
                    let inner = self.content(types, child, Some(source), Some(base))?;
                    self.children(Some(base), Some(source), &inner)?;
                }
                return Ok(());
            }
            (true, true) => {}
            _ => return Err("Not done yet".into()),
        }
        let none = tree::object();
        let base_slicing = base.slicing().unwrap_or(none.clone());
        let source_slicing = source.slicing().unwrap_or(none);
        if !is_consistent(&base_slicing, &source_slicing)? {
            let (a, b) = (describe_slicing(&base_slicing)?, describe_slicing(&source_slicing)?);
            return Err(self.incompatible(&format!("{}.slicing", child.path), a, b));
        }
        let merged = self.element(node_of(base)?, node_of(source)?)?;
        self.output.push(merged);
        let inner = self.content(types, child, Some(source), Some(base))?;
        self.children(Some(base), Some(source), &inner)?;
        let mut handled: Vec<Rc<Nav>> = Vec::new();
        for slice in source.slices(engine)? {
            let Some(found) = self.matching_slice(base, &slice, &source_slicing)? else {
                self.copy(&slice)?;
                let inner = self.content(types, child, Some(&slice), None)?;
                self.children(None, Some(&slice), &inner)?;
                continue;
            };
            let merged = self.element(node_of(&found)?, node_of(&slice)?)?;
            self.output.push(merged);
            let inner = self.content(types, child, Some(&found), Some(&slice))?;
            self.children(Some(&found), Some(&slice), &inner)?;
            handled.push(found);
        }
        for slice in base.slices(engine)? {
            if !handled.iter().any(|h| Rc::ptr_eq(h, &slice)) {
                self.copy(&slice)?;
                let inner = self.content(types, child, None, Some(&slice))?;
                self.children(Some(&slice), None, &inner)?;
            }
        }
        Ok(())
    }

    /// What an element can contain, by its type.
    fn content(
        &self,
        types: &Children,
        child: &ElementDefinition,
        source: Option<&Nav>,
        base: Option<&Nav>,
    ) -> Result<Children, String> {
        let context = self.engine.context();
        if child.types.len() <= 1 {
            return context.child_map(&types.source, child, true, None);
        }
        let path = format!("{}.type", child.path);
        let type_name = match (source.and_then(stated_type), base.and_then(stated_type)) {
            (Some(a), Some(b)) if a != b => return Err(self.incompatible(&path, a, b)),
            (a, b) => a.or(b),
        };
        let type_name = type_name
            .ok_or_else(|| msg!("SD_ADDITIONAL_BASE_INDETERMINATE_TYPE", &self.url, path))?;
        context.child_map(&types.source, child, true, Some(&type_name))
    }

    fn matching_slice(
        &self,
        base: &Nav,
        slice: &Nav,
        slicing: &Node,
    ) -> Result<Option<Rc<Nav>>, String> {
        let wanted = self.discriminator_values(slice, slicing)?;
        let mut found = None;
        for candidate in base.slices(self.engine)? {
            if self.discriminator_values(&candidate, slicing)? == wanted {
                if found.is_some() {
                    return Err(self.engine.session.fatal("Duplicate slice".into()));
                }
                found = Some(candidate);
            }
        }
        Ok(found)
    }

    /// The values that tell a slice from others, printed so that equal ones are the same.
    fn discriminator_values(&self, slice: &Nav, slicing: &Node) -> Result<Vec<String>, String> {
        let discriminators = slicing.list("discriminator").iter();
        discriminators.map(|d| self.discriminator_value(slice, d)).collect()
    }

    fn discriminator_value(&self, slice: &Nav, discriminator: &Node) -> Result<String, String> {
        let path = discriminator.str_at("path").unwrap_or_default();
        let unsupported = || self.engine.session.fatal("Not supported yet".into());
        match discriminator.str_at("type") {
            Some("type") if path == "$this" => Ok(match slice.implied_type.get() {
                Some(t) => t.clone(),
                None => type_summary(&node_of(slice)?.types()),
            }),
            Some("value") => {
                let nav = slice.following_types();
                let Some(child) = nav.child(self.engine, path)? else { return Ok(String::new()) };
                let element = node_of(&child)?.node();
                let value = tree::choice(&element, "fixed").or(tree::choice(&element, "pattern"));
                let value = value.ok_or_else(unsupported)?;
                let value_type = value.type_name;
                let describe = |value, extra| model::describe(value, extra, value_type);
                Ok(format!("{value_type} {} {}", describe(value.value, None), describe(None, value.extra)))
            }
            _ => Err(unsupported()),
        }
    }

    /// Combines what two differentials say of one element. Extensions and the name of a slice are
    /// lost, as in Java.
    fn element(&self, base: &El, source: &El) -> Result<El, String> {
        let (base, source) = (base.node(), source.node());
        let path = path(&source);
        let mut merged = tree::with(&[("path", tree::string(path))]);
        tree::copy_element(&source, &mut merged, "slicing");
        const FROM_EITHER: [&str; 12] = [
            "label", "short", "definition", "comment", "requirements", "meaningWhenMissing",
            "orderMeaning", "mustHaveValue", "mustSupport", "isModifier", "isModifierReason",
            "isSummary",
        ];
        for name in FROM_EITHER {
            copy_first(&source, &base, &mut merged, name);
        }
        let number = |n: &Node, name: &str| n.get(name)?.primitive_text()?.parse_number::<i64>().ok();
        let pick = |name: &str, from_source: fn(i64, i64) -> bool| match (
            number(&source, name),
            number(&base, name),
        ) {
            (Some(s), Some(b)) if !from_source(s, b) => (&base, &source),
            _ => (&source, &base),
        };
        for (name, rule) in [("min", (|s, b| s > b) as fn(i64, i64) -> bool), ("maxLength", |s, b| s < b)] {
            let (first, second) = pick(name, rule);
            copy_first(first, second, &mut merged, name);
        }
        let max = |n: &Node| parse_max(n.str_at("max"));
        let both = tree::has(&source, "max") && tree::has(&base, "max");
        let of_base = tree::has(&base, "max") && (!both || max(&source)? >= max(&base)?);
        let (first, second) = if of_base { (&base, &source) } else { (&source, &base) };
        copy_first(first, second, &mut merged, "max");

        self.values(&base, &source, &mut merged, path)?;
        self.limits(&base, &source, &mut merged, path)?;
        for name in ["alias", "code", "example", "constraint", "mapping"] {
            // Java means to leave out what is there already, but compares objects, not their content.
            let of = |n: &Node| tree::primitives(n, name);
            let all: Vec<tree::Primitive> = of(&source).into_iter().chain(of(&base)).collect();
            if !all.is_empty() {
                tree::set_primitives(&mut merged, name, all);
            }
        }
        // For the same reason the alternatives that both have are never found.
        if !(tree::has(&source, "valueAlternatives") && tree::has(&base, "valueAlternatives")) {
            copy_first(&source, &base, &mut merged, "valueAlternatives");
        }
        self.types(&base, &source, &mut merged, path)?;
        if tree::has(&source, "binding") && tree::has(&base, "binding") {
            return Err(self.engine.session.fatal("not done yet".into()));
        }
        copy_first(&source, &base, &mut merged, "binding");
        Ok(Element::new(merged))
    }

    /// Fixed values and patterns.
    fn values(&self, base: &Node, source: &Node, merged: &mut Node, path: &str) -> Result<(), String> {
        let of = tree::choice;
        let fixed_path = format!("{path}.fixed");
        let pattern_path = format!("{path}.pattern");
        let (name, combined) = match (of(source, "fixed"), of(base, "fixed")) {
            (Some(s), Some(b)) if !same_choice(&s, &b, self.engine.context().time_zone) => {
                return Err(self.incompatible(&fixed_path, java_text(&s), java_text(&b)));
            }
            (Some(s), None) if of(base, "pattern").is_some() => {
                let p = of(base, "pattern").expect("a pattern");
                ("fixed", Some(self.pattern(&fixed_path, &s, &p, false)?))
            }
            (None, Some(b)) if of(source, "pattern").is_some() => {
                let p = of(source, "pattern").expect("a pattern");
                ("fixed", Some(self.pattern(&pattern_path, &b, &p, false)?))
            }
            (None, None) => match (of(source, "pattern"), of(base, "pattern")) {
                (Some(s), Some(b)) => {
                    ("pattern", Some(self.pattern(&pattern_path, &s, &b, true)?))
                }
                _ => ("pattern", None),
            },
            _ => ("fixed", None),
        };
        if let Some((type_name, value)) = combined {
            tree::set(merged, &format!("{name}{}", capitalize(&type_name)), value);
            return Ok(());
        }
        let from = if of(source, name).is_some() { source } else { base };
        tree::copy_choice(from, merged, name);
        Ok(())
    }

    /// Adds to `a` what `b` requires, unless `a` is exact. Fails if they contradict.
    fn pattern(
        &self,
        path: &str,
        a: &Choice,
        b: &Choice,
        can_add: bool,
    ) -> Result<(String, Node), String> {
        if a.type_name != b.type_name {
            return Err(self.incompatible(path, a.type_name, b.type_name));
        }
        let none = tree::object();
        let value = self.combine(path, a.value.unwrap_or(&none), b.value.unwrap_or(&none), can_add)?;
        Ok((a.type_name.to_string(), value))
    }

    fn combine(&self, path: &str, a: &Node, b: &Node, can_add: bool) -> Result<Node, String> {
        let (Some(x), Some(y)) = (a.as_object(), b.as_object()) else {
            let (x, y) = (a.primitive_text(), b.primitive_text());
            if x != y {
                let path = format!("{path}.value");
                return Err(self.incompatible(&path, x.unwrap_or("null"), y.unwrap_or("null")));
            }
            return Ok(a.clone());
        };
        let mut merged = a.clone();
        let names: BTreeSet<&String> = x.props.iter().chain(&y.props).map(|p| &p.name).collect();
        for name in names {
            let path = format!("{path}.{name}");
            match (x.get(name), y.get(name)) {
                (None, Some(new)) => {
                    if !can_add {
                        return Err(self.incompatible(&path, "null", "null"));
                    }
                    tree::set(&mut merged, name, new.clone());
                }
                (Some(old), Some(new)) => {
                    let value = match new.as_array() {
                        None => self.combine(&path, old, new, can_add)?,
                        Some(_) => self.combine_lists(&path, name, old, new, can_add)?,
                    };
                    tree::set(&mut merged, name, value);
                }
                _ => {}
            }
        }
        Ok(merged)
    }

    /// An instance has to have all values of both lists.
    fn combine_lists(
        &self,
        path: &str,
        name: &str,
        old: &Node,
        new: &Node,
        can_add: bool,
    ) -> Result<Node, String> {
        let mut all = old.as_array().unwrap_or_default().to_vec();
        for item in new.as_array().unwrap_or_default() {
            crate::budget::look();
            if all.iter().any(|a| tree::same(a, item)) {
                continue;
            }
            if !can_add {
                let type_name = if name == "coding" { "Coding" } else { "string" };
                let value =
                    Choice { property: name, type_name, value: Some(item), extra: None };
                return Err(self.incompatible(path, "(not present)", java_text(&value)));
            }
            all.push(item.clone());
        }
        Ok(tree::array(all))
    }

    /// The narrower of the limits on values.
    fn limits(&self, base: &Node, source: &Node, merged: &mut Node, path: &str) -> Result<(), String> {
        for name in ["minValue", "maxValue"] {
            let (s, b) = (tree::choice(source, name), tree::choice(base, name));
            let from_source = match (&s, &b) {
                (Some(s), Some(b)) => self.is_lower(&format!("{path}.{name}"), s, b)? == (name == "maxValue"),
                (s, _) => s.is_some(),
            };
            tree::copy_choice(if from_source { source } else { base }, merged, name);
        }
        Ok(())
    }

    fn is_lower(&self, path: &str, a: &Choice, b: &Choice) -> Result<bool, String> {
        let is_date = |c: &Choice| matches!(c.type_name, "date" | "dateTime" | "instant");
        let (mut path, mut texts, mut types) = (path.to_string(), (a.text(), b.text()), (a.type_name, b.type_name));
        if types == ("Quantity", "Quantity") {
            let part = |c: &Choice<'_>, name| c.value.and_then(|v| text(v, name));
            let units = (part(a, "unit"), part(b, "unit"));
            if units.0 != units.1 {
                let or_null = |u: Option<String>| u.unwrap_or_else(|| NULL.into());
                return Err(self.incompatible(&format!("{path}.unit"), or_null(units.0), or_null(units.1)));
            }
            let value = |c: &Choice<'_>| c.value.and_then(|v| v.get("value")?.primitive_text().map(str::to_string));
            let values = (value(a), value(b));
            path.push_str(".value");
            types = ("decimal", "decimal");
            texts = (None, None);
            if let (Some(a), Some(b)) = &values {
                if let Some(order) = decimals(a, b) {
                    return Ok(order.is_lt());
                }
            }
        }
        if is_date(a) && is_date(b) {
            // JAVA-BUG(dates-in-additional-bases): only a dateTime is allowed to be one. Right would be to compare all of them.
            if let Some(other) = [a, b].into_iter().find(|c| c.type_name != "dateTime") {
                let class = if other.type_name == "date" { "DateType" } else { "InstantType" };
                let of = |name: &str| format!("org.hl7.fhir.model.core.{name}");
                return Err(cast_error(&of(class), &of("DateTimeType")));
            }
            return Ok(compare_values(a, b, self.engine.context().time_zone)? == Some(Ordering::Less));
        }
        let order = texts.0.zip(texts.1).and_then(|(a, b)| decimals(a, b));
        order.map(Ordering::is_lt).ok_or_else(|| self.incompatible(&path, types.0, types.1))
    }

    fn types(&self, base: &Node, source: &Node, merged: &mut Node, path: &str) -> Result<(), String> {
        if !tree::has(source, "type") || !tree::has(base, "type") {
            copy_first(source, base, merged, "type");
            return Ok(());
        }
        let (of_source, of_base) = (source.list("type"), base.list("type"));
        let mut types = Vec::new();
        for a in of_source {
            for b in of_base.iter().filter(|b| working(b) == working(a)) {
                types.push(self.merge_type(path, a, b)?);
            }
        }
        if types.is_empty() {
            let path = format!("{path}.type");
            return Err(self.incompatible(&path, type_summary(of_source), type_summary(of_base)));
        }
        tree::set(merged, "type", tree::array(types));
        Ok(())
    }

    fn merge_type(&self, path: &str, a: &Node, b: &Node) -> Result<Node, String> {
        let mut merged = a.clone();
        match (profiles(a).as_slice(), profiles(b).as_slice()) {
            (_, []) => {}
            ([], _) => tree::copy_element(b, &mut merged, "profile"),
            ([x], [y]) => {
                let profile = self.joint_profile(path, x, y)?;
                let profile = match profile {
                    Joint::First => x.clone(),
                    Joint::Second => y.clone(),
                    Joint::Other(url) => Primitive::new(&url),
                };
                tree::set_primitives(&mut merged, "profile", vec![profile]);
            }
            _ => return Err("Not handled yet: multiple profiles".into()),
        }
        if !tree::has(a, "targetProfile") {
            tree::copy_element(b, &mut merged, "targetProfile");
        }
        let at = format!("{path}.type[{}].aggregation", working(a));
        let has = |name: &str| tree::has(a, name) && tree::has(b, name);
        // Java compares objects here, so equal aggregations count as different too.
        if has("aggregation") {
            let print = |t: &Node| {
                let items = tree::texts(t, "aggregation").into_iter();
                format!("[{}]", items.map(|i| format!("Enumeration[{i}]")).collect::<Vec<_>>().join(", "))
            };
            return Err(self.incompatible(&at, print(a), print(b)));
        }
        if has("versioning") && text(a, "versioning") != text(b, "versioning") {
            let print = |t: &Node| text(t, "versioning").unwrap_or_default().to_uppercase();
            return Err(self.incompatible(&at, print(a), print(b)));
        }
        Ok(merged)
    }

    /// The profile that implies both.
    fn joint_profile(&self, path: &str, a: &Primitive, b: &Primitive) -> Result<Joint, String> {
        let find = |p: &Primitive| {
            p.rule()?;
            let url = p.text().unwrap_or_default();
            let sd = self.engine.context().structure_raw(url, None);
            sd.ok_or_else(|| format!("Unknown type profile at '{path}': {url}"))
        };
        let (x, y) = (find(a)?, find(b)?);
        if self.specializes(&x, &y) {
            return Ok(Joint::First);
        }
        if self.specializes(&y, &x) {
            return Ok(Joint::Second);
        }
        let derives = |sd: &StructureDefinition, from: &StructureDefinition| {
            bases(sd).iter().any(|b| *b == from.url || *b == from.versioned_url())
        };
        let joint = self.engine.context().structures().find(|sd| derives(sd, &x) && derives(sd, &y));
        joint.map(|sd| Joint::Other(sd.url.clone())).ok_or_else(|| {
            let (x, y) = (x.versioned_url(), y.versioned_url());
            msg!("SD_ADDITIONAL_BASE_NO_TYPE", &self.url, path, x, y)
        })
    }

    fn specializes(&self, sd: &Arc<StructureDefinition>, other: &Arc<StructureDefinition>) -> bool {
        let bases = bases(sd);
        let mut bases = bases.iter().filter_map(|b| self.engine.context().structure_raw(b, None));
        bases.any(|b| Arc::ptr_eq(&b, other) || self.specializes(&b, other))
    }
}

enum Joint {
    First,
    Second,
    Other(String),
}

fn bases(sd: &StructureDefinition) -> Vec<String> {
    let others = additional_bases(sd).into_iter().filter_map(|e| Some(tree::choice(e, "value")?.text()?.to_string()));
    sd.base.iter().cloned().chain(others).collect()
}

fn copy_first(first: &Node, second: &Node, to: &mut Node, name: &str) {
    let from = if tree::has(first, name) { first } else { second };
    if tree::has(from, name) {
        tree::copy_element(from, to, name);
    }
}

fn is_consistent(a: &Node, b: &Node) -> Result<bool, String> {
    let (x, y) = (a.list("discriminator"), b.list("discriminator"));
    if text(a, "rules") != text(b, "rules") || x.len() != y.len() {
        return Ok(false);
    }
    for d in x {
        let mut found = false;
        for e in y {
            if !found && text(d, "type") == text(e, "type") {
                let path = d.str_at("path").ok_or_else(|| null_result("String.equals(Object)", &format!("{DISCRIMINATOR}.getPath()")))?;
                found = e.str_at("path") == Some(path);
            }
        }
        if !found {
            return Ok(false);
        }
    }
    Ok(true)
}

const DISCRIMINATOR: &str = "ElementDefinition$ElementDefinitionSlicingDiscriminatorComponent";

fn describe_slicing(slicing: &Node) -> Result<String, String> {
    let missing = |code: &str, of: &str| null_result(&format!("org.hl7.fhir.model.core.ElementDefinition${code}.toCode()"), of);
    let discriminators = slicing.list("discriminator").iter().map(|d| {
        let kind = text(d, "type").ok_or_else(|| missing("DiscriminatorType", &format!("{DISCRIMINATOR}.getType()")))?;
        // Java shows a path that is missing as `null`.
        Ok(format!("{kind}:{}", d.str_at("path").unwrap_or("null")))
    });
    let discriminators = discriminators.collect::<Result<Vec<_>, String>>()?.join(", ");
    let rules = match tree::has(slicing, "rules") {
        true => text(slicing, "rules")
            .ok_or_else(|| missing("SlicingRules", "ElementDefinition$ElementDefinitionSlicingComponent.getRules()"))? + ":",
        false => String::new(),
    };
    let ordered = if tree::has(slicing, "ordered") { " (ordered)" } else { "" };
    Ok(format!("{rules}{discriminators}{ordered}"))
}

/// A value the way Java's `toString` prints it.
fn java_text(value: &Choice) -> String {
    let coding = |c: &Node| {
        let part = |name: &str| c.str_at(name).unwrap_or("null").to_string();
        let mut out = c.str_at("system").unwrap_or_default().to_string();
        if tree::has(c, "version") {
            out += &format!("|{}", part("version"));
        }
        out += &format!("#{}", part("code"));
        if tree::has(c, "display") {
            out += &format!(" ('{}')", part("display"));
        }
        out
    };
    let Some(node) = value.value else { return "null".into() };
    match value.type_name {
        "Coding" => coding(node),
        "CodeableConcept" if tree::has(node, "coding") => {
            let codings: Vec<String> = node.list("coding").iter().map(coding).collect();
            format!("[{}]", codings.join(", "))
        }
        "CodeableConcept" => format!("[{}]", node.str_at("text").unwrap_or("null")),
        "string" => node.primitive_text().unwrap_or("null").to_string(),
        name => match node.primitive_text() {
            Some(text) => format!("{}Type[{text}]", capitalize(name)),
            // Java adds a number that changes from run to run.
            None => format!("org.hl7.fhir.model.core.{name}"),
        },
    }
}

/// Orders two texts, if both are decimal numbers.
fn decimals(a: &str, b: &str) -> Option<Ordering> {
    let is_number = |t: &str| is_decimal(t, true, false);
    (is_number(a) && is_number(b)).then(|| compare_decimals(a, b)).flatten()
}
