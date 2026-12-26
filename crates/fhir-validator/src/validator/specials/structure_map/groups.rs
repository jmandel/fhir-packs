//! Groups of a map and of those it imports, and the rules that call them.

use crate::validator::nulls::null_pointer;
use super::paths::same_type;
use super::variables::{Variable, Variables};
use super::{Map, AUTO_VARIABLE, DEFAULT_GROUP};
use crate::json::Node;
use crate::terminology::model::versioned_url;
use crate::validator::node::El;
use crate::validator::path::Path;
use crate::validator::report::Messages;
use crate::validator::Result;
use crate::{rule, warning};
use std::rc::Rc;
use std::sync::Arc;

pub struct Input {
    name: Option<String>,
    type_name: Option<String>,
    mode: Option<String>,
}

/// A group that a rule refers to.
pub struct Group {
    name: String,
    inputs: Vec<Input>,
    /// The map it was imported from.
    map: Option<Arc<Node>>,
    /// The group itself, if it is in this map.
    el: Option<El>,
}

fn known_mode(mode: Option<String>) -> Option<String> {
    mode.filter(|m| m == "source" || m == "target")
}

fn read_inputs(group: &Node) -> Vec<Input> {
    let text = |n: &Node, name: &str| n.str_at(name).map(str::to_string);
    let read = |i: &Node| Input { name: text(i, "name"), type_name: text(i, "type"), mode: known_mode(text(i, "mode")) };
    group.list("input").iter().map(read).collect()
}

/// The URL that a map's alias for a type stands for.
fn alias_in(map: &Node, name: &str, mode: Option<&str>) -> Option<String> {
    let found = map.list("structure").iter().find(|s| {
        s.str_at("alias") == Some(name) && mode.is_none_or(|m| s.str_at("mode") == Some(m))
    });
    found.and_then(|s| s.str_at("url")).map(str::to_string)
}

impl Map<'_> {
    fn read_group(&self, el: &El) -> Group {
        let text = |i: &El, name| i.text(name).filter(|t| !t.is_empty());
        let read = |i: &El| Input { name: text(i, "name"), type_name: text(i, "type"), mode: known_mode(i.text("mode")) };
        Group {
            name: el.text("name").unwrap_or_default(),
            inputs: el.children_named("input").iter().map(read).collect(),
            map: None,
            el: Some(el.clone()),
        }
    }

    pub fn find_group(&self, name: Option<&str>) -> Option<Group> {
        let name = name?;
        if let Some(el) = self.src.children_named("group").iter().find(|g| g.text("name").as_deref() == Some(name)) {
            return Some(self.read_group(el));
        }
        self.imported_groups().find(|(_, g)| g.str_at("name") == Some(name)).map(|(map, g)| Group {
            name: name.to_string(),
            inputs: read_inputs(g),
            map: Some(map.clone()),
            el: None,
        })
    }

    fn imported_groups(&self) -> impl Iterator<Item = (&Arc<Node>, &Node)> {
        self.imports.iter().flat_map(|m| m.list("group").iter().map(move |g| (m, g))).inspect(|_| crate::budget::look())
    }

    /// The URL that an alias in this map stands for, or the name itself.
    pub fn resolve_alias(&self, name: Option<String>, mode: Option<&str>) -> Option<String> {
        let structures = self.src.children_named("structure");
        let found = structures.iter().find(|s| {
            let alias = s.text("alias");
            alias.is_some() && alias == name && mode.is_none_or(|m| s.text("mode").as_deref() == Some(m))
        });
        found.map_or(name, |s| s.text("url"))
    }

    fn input_type(&self, group: &Group, input: &Input) -> Option<String> {
        match &group.map {
            None => self.resolve_alias(input.type_name.clone(), None),
            Some(map) => {
                let name = input.type_name.as_deref()?;
                Some(alias_in(map, name, None).unwrap_or_else(|| name.to_string()))
            }
        }
    }

    /// The type that a copy to a choice will have, if the default group for the source's type says so.
    pub fn infer_type(&self, source: Option<&Variable>, rule: &El, transform: &str, parameters: &[El]) -> Option<String> {
        if !matches!(transform, "create" | "copy") || !parameters.is_empty() {
            return None;
        }
        let v = source?;
        let ed = &v.place.as_ref()?.ed;
        let type_name = match (&v.type_name, ed.types.as_slice()) {
            (Some(_), _) => self.v.type_of_variable(v)?,
            (None, [only]) => only.stated_code()?.to_string(),
            _ => return None,
        };
        let dependents = rule.children_named("dependent");
        let takes_any = match dependents.as_slice() {
            [] => false,
            [only] if only.text("name").as_deref() == Some(DEFAULT_GROUP) => true,
            _ => return None,
        };
        self.imported_groups().find_map(|(map, g)| {
            let inputs = read_inputs(g);
            let [from, to] = inputs.as_slice() else { return None };
            // Without a dependent rule, only groups for both a type and a pair of types are used.
            if !takes_any && g.str_at("typeMode") != Some("type-and-types") {
                return None;
            }
            let stated = |i: &Input| {
                let name = i.type_name.as_deref()?;
                let mode = if i.mode.as_deref() == Some("source") { "source" } else { "target" };
                Some(alias_in(map, name, Some(mode)).unwrap_or_else(|| name.to_string()))
            };
            stated(from).filter(|t| same_type(t, &type_name)).and_then(|_| stated(to))
        })
    }

    /// Whether there is a group that maps one type to another by default.
    fn has_default_group(&self, source: (&str, &str), target: (&str, &str)) -> bool {
        let pairs = |from: Option<String>, to: Option<String>| {
            let (Some(from), Some(to)) = (from, to) else { return false };
            (same_type(&from, source.0) && same_type(&to, target.0))
                || (same_type(&from, source.1) && same_type(&to, target.1))
        };
        let is_default = |mode: Option<&str>| matches!(mode, Some("types" | "type-and-types"));
        let modes = |i: &[Input]| {
            matches!(i, [a, b] if a.mode.as_deref() == Some("source") && b.mode.as_deref() == Some("target"))
        };
        let url_of = |name: Option<&str>| self.v.fetch_named_type(name?).map(|sd| sd.url.clone());
        let own = self.src.children_named("group").into_iter().any(|g| {
            let inputs = self.read_group(&g).inputs;
            // JAVA-BUG(alias-of-the-own-map): aliases are looked for in the wrong place, so only names of types work.
            // Right would be to look in the structures of the map.
            let stated = |i: usize| url_of(inputs[i].type_name.as_deref());
            is_default(g.text("typeMode").as_deref()) && modes(&inputs) && pairs(stated(0), stated(1))
        });
        own || self.imported_groups().any(|(map, g)| {
            let inputs = read_inputs(g);
            let stated = |i: usize| {
                let name = inputs[i].type_name.as_deref()?;
                alias_in(map, name, None).or_else(|| url_of(Some(name)))
            };
            is_default(g.str_at("typeMode")) && modes(&inputs) && pairs(stated(0), stated(1))
        })
    }

    /// Checks a call of a group.
    pub fn check_dependent(&mut self, m: &mut Messages, el: &El, path: &Rc<Path>, variables: &Variables) -> Result<bool> {
        let name = el.text("name");
        if name.as_deref() == Some(DEFAULT_GROUP) {
            return self.check_default_group(m, path, variables);
        }
        let group = self.find_group(name.as_deref());
        rule!(m, "not-found", path, group.is_some(), "SM_RULEGROUP_NOT_FOUND", &name);
        let Some(group) = group else { return Ok(false) };
        let is_r5 = self.v.is_r5_plus();
        let parameters = el.children_named(if is_r5 { "parameter" } else { "variable" });
        let (count, wanted) = (parameters.len(), group.inputs.len());
        // JAVA-BUG(errors-that-do-not-count): this does not count against the map. Right would be that it does.
        if !rule!(m, "invalid", path, count == wanted, "SM_RULEGROUP_PARAM_COUNT_MISMATCH", name, count, wanted) {
            return Ok(true);
        }
        let mut ok = true;
        let mut passed = Variables::default();
        for (i, (p, input)) in parameters.iter().zip(&group.inputs).enumerate() {
            let Some(mode) = input.mode.as_deref() else {
                // That the mode is missing is reported elsewhere.
                ok = false;
                continue;
            };
            let place = path.push(&self.v.context, p.clone(), Some(i), None, None);
            let is_source = mode == "source";
            let mut v = self.parameter(p, variables, is_source)?;
            if v.is_none() && is_source {
                // A target can be used as a source.
                v = self.parameter(p, variables, false)?;
            }
            // Java describes them all for the next message, also if it is not given.
            variables.0.iter().try_for_each(|v| self.go_on_with(v.place.as_ref()))?;
            let id = "SM_DEPENDENT_PARAM_NOT_FOUND";
            let known = || self.v.describe_variables(variables);
            rule!(m, "invalid", &place, v.is_some(), id, &input.name, mode, known());
            let Some(mut v) = v else {
                ok = false;
                continue;
            };
            let missing = || null_pointer("String.equals(Object)", "\"v.mode\"");
            let own = v.mode.as_deref().ok_or_else(missing)?;
            let fits = own == mode || (own == "target" && is_source);
            let id = "SM_DEPENDENT_PARAM_MODE_MISMATCH";
            if !rule!(m, "invalid", &place, fits, id, p.text("name"), own, mode, &group.name) {
                ok = false;
                continue;
            }
            let wanted = self.input_type(&group, input);
            let fits = self.variable_fits(&v, wanted.as_deref());
            let url = group.map.as_ref().map(|m| versioned_url(m));
            let id = "SM_DEPENDENT_PARAM_TYPE_MISMATCH";
            let t = &input.type_name;
            let shown = self.v.describe_variable(&v);
            let url = url.as_deref().unwrap_or("$this");
            if !rule!(m, "invalid", &place, fits, id, &input.name, shown, t, &group.name, t, url) {
                ok = false;
                continue;
            }
            v.is_named = input.name.is_some();
            v.name = input.name.clone().unwrap_or_else(|| "null".into());
            passed.0.push(v);
        }
        if let Some(el) = group.el.filter(|_| ok) {
            match self.memory.parameters.get(&el.id) {
                Some(before) => {
                    let (a, b) = (self.v.describe_variables(before), self.v.describe_variables(&passed));
                    let id = "SM_DEPENDENT_PARAM_TYPE_MISMATCH_DUPLICATE";
                    warning!(m, "invalid", path, before.matches(&passed)?, id, &group.name, a, b);
                }
                None => {
                    self.memory.parameters.insert(el.id, passed);
                }
            }
        }
        Ok(ok)
    }

    /// Checks that there is a default group for the types of the implied variables.
    fn check_default_group(&self, m: &mut Messages, path: &Rc<Path>, variables: &Variables) -> Result<bool> {
        let typed = |is_source| {
            let v = variables.get(AUTO_VARIABLE, is_source)?;
            Some((self.v.type_of_variable(v), &v.place.as_ref()?.sd))
        };
        let (Some((source, a)), Some((target, b))) = (typed(true), typed(false)) else { return Ok(true) };
        for v in [true, false].iter().filter_map(|s| variables.get(AUTO_VARIABLE, *s)) {
            self.go_on_with(v.place.as_ref().filter(|_| v.type_name.is_none()))?;
        }
        rule!(m, "not-found", path, source.is_some(), "SM_SOURCE_TYPE_NOT_FOUND");
        let Some(source) = source else { return Ok(false) };
        rule!(m, "not-found", path, target.is_some(), "SM_TARGET_TYPE_NOT_FOUND");
        let Some(target) = target else { return Ok(false) };
        let found = self.has_default_group((&source, &a.url), (&target, &b.url));
        let show = |t: &str, sd: &crate::definitions::StructureDefinition| match sd.url.as_str() {
            "" => format!("{t} (??)"),
            _ => format!("{t} ({})", sd.versioned_url()),
        };
        let id = "SM_MATCHING_RULEGROUP_NOT_FOUND";
        Ok(rule!(m, "not-found", path, found, id, show(&source, a), show(&target, b)))
    }

    /// The variable that a parameter names, or its value as one.
    fn parameter(&self, p: &El, variables: &Variables, is_source: bool) -> Result<Option<Variable>> {
        if !self.v.is_r5_plus() {
            // JAVA-BUG(call-of-a-group-in-r4): from the mapping language, the parser gives this string a child `value`. Java looks for a
            // variable without a name then, which ends the validation. Right would be a string with a value.
            let name = p.primitive_value().or_else(|| p.child("value")?.primitive_value());
            return Ok(variables.find(name.as_deref(), is_source)?.cloned());
        }
        let missing = || null_pointer("org.hl7.fhir.services.elementmodel.Element.fhirType()", "\"v\"");
        let value = p.child("value").ok_or_else(missing)?;
        let type_name = value.fhir_type(&self.v.context);
        if type_name == "id" {
            return Ok(variables.find(value.primitive_value().as_deref(), is_source)?.cloned());
        }
        let missing = || null_pointer("org.hl7.fhir.model.core.StructureDefinition.getSnapshot()", "\"sd\"");
        let place = Some(self.root_of(self.v.fetch_type(&type_name).ok_or_else(missing)?));
        Ok(Some(Variable { name: "$".into(), is_named: true, mode: Some("source".into()), max: 1, place, type_name: None }))
    }
}
