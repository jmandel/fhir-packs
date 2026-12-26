//! StructureMap, as in Java's `StructureMapValidator`: its variables and paths, the types that its rules
//! make, and the groups that they call.

mod concept_map;
mod groups;
mod paths;
mod transform;
mod variables;

use crate::fhirpath::text::ParseNumber;
use crate::validator::specials::resolution_rule;
use crate::validator::nulls::null_pointer;
use crate::fhirpath::types::Status;
use crate::fhirpath::Engine;
use crate::json::Node;
use crate::validator::node::El;
use crate::validator::path::Path;
use crate::validator::report::Messages;
use crate::validator::text::is_valid_id;
use crate::validator::{Failure, Result, Structure, Validator};
use crate::{hint, rule, warning};
use paths::fhir_type_name;
use crate::definitions::StructureDefinition;
use std::cell::Cell;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::sync::Arc;
use variables::{MapHost, Place, Variable, Variables};

/// The name that the mapping language gives to variables that are only implied.
const AUTO_VARIABLE: &str = "vvv";
/// Stands for the group for the types of the implied variables.
const DEFAULT_GROUP: &str = "DefaultMappingGroupAnonymousAlias";

struct Map<'a> {
    v: &'a Validator,
    src: El,
    /// Maps that it imports.
    imports: Vec<Arc<Node>>,
    memory: MapMemory,
    /// Knows where the last expression was, which Java adds to all later errors.
    engine: Engine,
    /// How many faults had been caught before this map.
    faults: usize,
    /// Structures that have no snapshot in Java are used with the mended one.
    is_mended: bool,
    /// Whether Java ends here because a structure has no snapshot.
    is_ended: Cell<bool>,
}

/// What Java notes at the groups of a map, and finds there again if it validates the map once more.
#[derive(Default, Clone)]
pub struct MapMemory {
    /// Groups that have been checked because the types of their inputs were known.
    checked: HashSet<usize>,
    /// What groups are called with.
    parameters: HashMap<usize, Variables>,
}

/// What the sources of a rule say about its targets.
struct RuleInfo {
    max: i32,
    /// The variable of its only source.
    variable: Option<String>,
}

impl RuleInfo {
    fn limit(&mut self, max: i32) {
        self.max = if max == i32::MAX || self.max == i32::MAX { i32::MAX } else { self.max.wrapping_mul(max) };
    }
}

fn is_name(name: Option<&str>) -> bool {
    name.is_some_and(|n| {
        n.starts_with(|c: char| c.is_ascii_alphabetic()) && n.chars().all(|c| c.is_ascii_alphanumeric())
    })
}

impl Validator {
    pub(super) fn check_structure_map(&self, m: &mut Messages, el: &El, path: &Rc<Path>) -> Result<bool> {
        let memory = self.state.borrow_mut().map_memory.remove(&el.key()).unwrap_or_default();
        let (before, faults) = (m.list.len(), self.state.borrow().caught.len());
        let begin = |is_mended| {
            let mut engine = Engine::new(self.context.clone());
            engine.settings = self.engine.settings.clone();
            engine.model.is_mended = is_mended;
            let (src, memory, is_ended) = (el.clone(), memory.clone(), Cell::new(false));
            Map { v: self, src, imports: Vec::new(), memory, engine, faults, is_mended, is_ended }
        };
        let mut map = begin(false);
        let mut result = map.check(m, path);
        if map.is_ended.get() {
            // From here on it is known that Java says nothing about the map, so all of it is checked with the mended structures.
            m.list.change().truncate(before);
            self.state.borrow_mut().caught.truncate(faults);
            map = begin(true);
            result = map.check(m, path);
        }
        self.state.borrow_mut().map_memory.insert(el.key(), map.memory);
        result
    }
}

impl Map<'_> {
    fn check(&mut self, m: &mut Messages, path: &Rc<Path>) -> Result<bool> {
        let map = self;
        let el = map.src.clone();
        map.find_imports(m, path)?;
        let mut ok = true;
        let constants = map.read_constants(m, path, &mut ok)?;
        let groups = el.children_named("group");
        let context = &map.v.context;
        let push = |i: usize| path.push(context, groups[i].clone(), Some(i), None, None);
        // Calls say what untyped inputs are, so go on until nothing new is known.
        let mut found_some = true;
        while found_some {
            found_some = false;
            for (i, g) in groups.iter().enumerate() {
                let has_types = || g.children_named("input").iter().all(|i| i.has_child("type"));
                if map.memory.checked.contains(&g.id) || !(has_types() || map.memory.parameters.contains_key(&g.id)) {
                    continue;
                }
                found_some = true;
                map.memory.checked.insert(g.id);
                ok &= map.check_group(m, g, &push(i), &constants)?;
            }
        }
        for (i, g) in groups.iter().enumerate() {
            if map.memory.checked.contains(&g.id) {
                continue;
            }
            let path = push(i);
            hint!(m, "informational", &path, ok || map.has_fault(), "SM_ORPHAN_GROUP", g.text("name"));
            ok &= map.check_group(m, g, &path, &constants)?;
        }
        Ok(ok)
    }
}

impl Map<'_> {
    fn push(&self, path: &Rc<Path>, el: &El, index: Option<usize>) -> Rc<Path> {
        path.push(&self.v.context, el.clone(), index, None, None)
    }

    /// The definition of a type.
    fn fetch_type(&self, name: &str) -> Option<Structure> {
        let found = self.v.fetch_type(name);
        if self.is_mended { found.map(StructureDefinition::for_content) } else { found }
    }

    /// The root of a structure. If it has no snapshot, Java adds an empty element to that and takes it for the root.
    fn root_of(&self, sd: Arc<StructureDefinition>) -> Place {
        let sd = if self.is_mended { sd.for_content() } else { sd };
        let ed = sd.root_or_empty();
        Place { sd, ed }
    }

    /// Fails where Java ends if the element is the empty one of `root_of`.
    fn go_on_with(&self, place: Option<&Place>) -> Result<()> {
        if !place.is_some_and(Place::is_empty) {
            return Ok(());
        }
        // The empty element has no path, which ends the validation in Java: `map-of-a-structure-without-a-snapshot` in the ledger.
        if self.is_mended {
            // It could not be mended.
            return Err(null_pointer("String.contains(java.lang.CharSequence)", "\"path\""));
        }
        self.is_ended.set(true);
        // Own text: never shown, since the map is checked again.
        Err(Failure::Stop("a structure has no snapshot".into()))
    }

    /// Whether a part of the map could not be checked. It is not known then who calls which group.
    fn has_fault(&self) -> bool {
        self.v.state.borrow().caught.len() > self.faults
    }

    fn find_imports(&mut self, m: &mut Messages, path: &Rc<Path>) -> Result<()> {
        for (i, el) in self.src.children_named("import").iter().enumerate() {
            let path = self.push(path, el, Some(i));
            let Some(url) = el.primitive_value() else {
                warning!(m, "structure", &path, false, "SM_IMPORT_NO_VALUE", i);
                continue;
            };
            resolution_rule(Some(el))?;
            let context = &self.v.context;
            let mut found: Vec<Arc<Node>> =
                context.fetch_resource("StructureMap", &url, None).map(|r| r.node).into_iter().collect();
            if let (true, Some((start, end))) = (found.is_empty(), url.split_once('*')) {
                let fits = |u: &str| u.starts_with(start) && u.ends_with(end);
                let maps = context.resources("StructureMap").map(|r| r.node);
                found = maps.filter(|n| n.str_at("url").is_some_and(fits)).collect();
            }
            warning!(m, "invalid", &path, !found.is_empty(), "SM_IMPORT_NOT_FOUND", url);
            self.imports.extend(found);
        }
        Ok(())
    }

    /// Reads the constants of the map, and works out their types.
    fn read_constants(&self, m: &mut Messages, path: &Rc<Path>, ok: &mut bool) -> Result<Variables> {
        let mut constants = Variables::default();
        for el in self.src.children_named("const") {
            let at = (&el, path.literal());
            let name = el.text("name").filter(|n| !n.is_empty());
            *ok &= rule!(m, "invalid", at.clone(), name.is_some(), "SM_CONSTANT_NAME_MISSING");
            if let Some(name) = &name {
                constants.add(name, Some("source"))?;
            }
            let value = el.text("value").filter(|v| !v.is_empty());
            *ok &= rule!(m, "invalid", at.clone(), value.is_some(), "SM_CONSTANT_VALUE_MISSING", &name);
            let Some(value) = value else { continue };
            let host = MapHost { validator: self.v, variables: &constants };
            let checked =
                self.engine.parse(&value, &host).and_then(|e| self.engine.check(&e, None, None, None, &host));
            let Ok(checked) = self.v.caught(checked) else {
                *ok &= rule!(m, "value", at, false, "SM_CONSTANT_TYPE_UNDETERMINED", &name, value);
                continue;
            };
            let [uri] = checked.types.uris()[..] else { continue };
            let sd = self.v.fetch_type(&fhir_type_name(uri));
            if let (Some(name), Some(sd)) = (&name, sd) {
                let max = if checked.types.status == Some(Status::Singleton) { 1 } else { i32::MAX };
                let type_name =
                    if uri.starts_with("http://hl7.org/fhirpath/") { sd.type_name.clone() } else { uri.to_string() };
                constants.add(name, Some("source"))?.set_type(max, Some(self.root_of(sd)), Some(type_name));
            }
        }
        Ok(constants)
    }

    /// Checks a group. What fails in it ends the check of the group, or of one rule, since the variables of these are not known then.
    fn check_group(&mut self, m: &mut Messages, el: &El, path: &Rc<Path>, constants: &Variables) -> Result<bool> {
        // Own text: part of the message about a check that broke off, of which Java has none.
        let name = || format!("the rules for the group {}", el.text("name").unwrap_or_default());
        self.v.go_on_after(m, path, name, |m| self.check_whole_group(m, el, path, constants))
    }

    fn check_whole_group(&mut self, m: &mut Messages, el: &El, path: &Rc<Path>, constants: &Variables) -> Result<bool> {
        let name = el.text("name");
        // JAVA-BUG(groups-with-the-same-name): repeated names are looked for in a way that never finds any. Right would
        // be `SM_GROUP_NAME_DUPLICATE` for the second.
        let mut ok = rule!(m, "invalid", path, is_name(name.as_deref()), "SM_NAME_INVALID", name);
        if let Some(extends) = el.child("extends") {
            let name = extends.primitive_value();
            let found = self.find_group(name.as_deref()).is_some();
            let path = self.push(path, &extends, None);
            ok &= rule!(m, "not-supported", &path, found, "SM_RULEGROUP_NOT_FOUND", name);
        }
        let mut variables = constants.clone();
        let passed = self.memory.parameters.get(&el.id).cloned();
        for (i, input) in el.children_named("input").iter().enumerate() {
            let path = self.push(path, input, Some(i));
            ok &= self.check_input(m, el, input, &path, &mut variables, passed.as_ref())?;
        }
        for (i, r) in el.children_named("rule").iter().enumerate() {
            let path = self.push(path, r, Some(i));
            ok &= self.check_rule(m, r, &path, &variables)?;
        }
        Ok(ok)
    }

    fn check_input(
        &self,
        m: &mut Messages,
        group: &El,
        el: &El,
        path: &Rc<Path>,
        variables: &mut Variables,
        passed: Option<&Variables>,
    ) -> Result<bool> {
        let name = el.text("name");
        let mode = el.text("mode");
        let mut type_name = el.text("type");
        let passed = match passed.filter(|_| type_name.is_none()) {
            None => None,
            Some(p) => {
                let missing = || null_pointer("String.equals(Object)", "\"mode\"");
                let (name, mode) = (name.as_deref(), mode.as_ref().ok_or_else(missing)?);
                // A target can be passed as a source.
                p.find(name, mode == "source")?.or(p.find(name, mode == "target")?)
            }
        };
        if let Some(v) = passed {
            type_name = self.v.type_of_variable(v);
        }
        if !rule!(m, "not-supported", path, is_name(name.as_deref()), "SM_NAME_INVALID", &name) {
            return Ok(false);
        }
        let name = name.unwrap_or_default();
        if !rule!(m, "duplicate", path, !variables.has(&name), "SM_GROUP_INPUT_DUPLICATE", &name) {
            return Ok(false);
        }
        variables.add(&name, mode.as_deref())?;
        let known = matches!(mode.as_deref(), Some("source" | "target"));
        if !rule!(m, "invalid", path, known, "SM_GROUP_INPUT_MODE_INVALID", &name, &mode) {
            return Ok(false);
        }
        let is_told = type_name.is_some() || self.has_fault();
        warning!(m, "not-supported", path, is_told, "SM_GROUP_INPUT_NO_TYPE", &name, group.text("name"));
        let Some(type_name) = type_name else { return Ok(false) };
        let (place, stated) = match passed {
            Some(v) => (v.place.clone(), None),
            None => self.input_place(m, path, &type_name)?,
        };
        let fits = stated.as_ref().is_none_or(|s| Some(s) == mode.as_ref() || (s == "target" && mode.as_deref() == Some("source")));
        let id = "SM_GROUP_INPUT_MODE_MISMATCH";
        if !rule!(m, "not-supported", path, fits, id, type_name, &mode, stated) {
            return Ok(false);
        }
        variables.add(&name, mode.as_deref())?.set_type(1, place, None);
        Ok(true)
    }

    /// Finds what the type of an input stands for, and the mode in which the map uses it.
    fn input_place(&self, m: &mut Messages, path: &Rc<Path>, name: &str) -> Result<(Option<Place>, Option<String>)> {
        let structures = self.src.children_named("structure");
        let structure = structures.iter().find(|s| s.text("alias").as_deref() == Some(name));
        let sd = match structure {
            Some(s) => {
                let url = s.text("url");
                resolution_rule(s.child("url").as_ref())?;
                let sd = self.v.structure(url.as_deref()).or_else(|| self.fetch_structure(url.as_deref()?));
                warning!(m, "invalid", path, sd.is_some(), "SM_GROUP_INPUT_TYPE_UNKNOWN_STRUCTURE", name, url);
                sd
            }
            None => {
                let sd = self.v.fetch_named_type(name);
                rule!(m, "invalid", path, sd.is_some(), "SM_GROUP_INPUT_TYPE_UNKNOWN_TYPE", name);
                sd
            }
        };
        let place = sd.map(|sd| self.root_of(sd)).filter(|p| !self.is_mended || !p.is_empty());
        Ok((place, structure.and_then(|s| s.text("mode"))))
    }

    /// Asks the application for a structure that is not loaded.
    fn fetch_structure(&self, url: &str) -> Option<crate::validator::Structure> {
        let fetcher = self.v.fetcher.as_ref()?;
        let found = self.v.caught(fetcher.fetch_canonical(&self.v.context, url)).ok()??;
        // It can be of any type. Java casts it, and catches what that throws.
        if found.node.str_at("resourceType") != Some("StructureDefinition") {
            return None;
        }
        Some(Arc::new(crate::definitions::StructureDefinition::read((*found.node).clone(), found.package)))
    }

    fn check_rule(&mut self, m: &mut Messages, el: &El, path: &Rc<Path>, variables: &Variables) -> Result<bool> {
        // Own text: part of the message about a check that broke off, of which Java has none.
        let name = || format!("the rules for the rule {}", el.text("name").unwrap_or_default());
        self.v.go_on_after(m, path, name, |m| self.check_whole_rule(m, el, path, variables))
    }

    fn check_whole_rule(&mut self, m: &mut Messages, el: &El, path: &Rc<Path>, variables: &Variables) -> Result<bool> {
        let name = el.text("name");
        let valid = name.as_deref().is_some_and(is_valid_id);
        let mut ok = rule!(m, "invalid", path, valid, "SM_NAME_INVALID", name);
        let mut info = RuleInfo { max: 1, variable: None };
        let mut variables = variables.clone();
        for (i, source) in el.children_named("source").iter().enumerate() {
            let path = self.push(path, source, Some(i));
            ok &= self.check_source(m, source, &path, &mut variables, &mut info, i)?;
        }
        for (i, target) in el.children_named("target").iter().enumerate() {
            let path = self.push(path, target, Some(i));
            ok &= self.check_target(m, el, target, &path, &mut variables, &info)?;
        }
        for (i, r) in el.children_named("rule").iter().enumerate() {
            let path = self.push(path, r, Some(i));
            ok &= self.check_rule(m, r, &path, &variables)?;
        }
        for (i, d) in el.children_named("dependent").iter().enumerate() {
            let path = self.push(path, d, Some(i));
            ok &= self.check_dependent(m, d, &path, &variables)?;
        }
        Ok(ok)
    }

    fn check_source(
        &self,
        m: &mut Messages,
        el: &El,
        path: &Rc<Path>,
        variables: &mut Variables,
        info: &mut RuleInfo,
        index: usize,
    ) -> Result<bool> {
        let context = el.text("context");
        if index > 0 {
            info.variable = None;
        }
        if !rule!(m, "invalid", path, is_name(context.as_deref()), "SM_NAME_INVALID", &context) {
            return Ok(false);
        }
        let context = context.unwrap_or_default();
        let from = variables.get(&context, true).cloned();
        rule!(m, "unknown", path, from.is_some(), "SM_SOURCE_CONTEXT_UNKNOWN", context);
        let Some(from) = from else { return Ok(false) };
        let variable = el.text("variable");
        let Some(start) = &from.place else {
            // That its type is not known has been reported.
            if let Some(v) = &variable {
                variables.add(v, from.mode.as_deref())?;
            }
            return Ok(true);
        };
        let mut ok = true;
        let mut assigned = None;
        if hint!(m, "invalid", path, variable.is_some(), "SM_RULE_SOURCE_UNASSIGNED") {
            if rule!(m, "invalid", path, is_name(variable.as_deref()), "SM_NAME_INVALID", &variable) {
                let name = variable.unwrap_or_default();
                variables.add(&name, from.mode.as_deref())?;
                if index == 0 {
                    info.variable = Some(name.clone());
                }
                assigned = Some(name);
            } else {
                ok = false;
            }
        }
        let steps = self.steps(el, true);
        if steps.is_empty() {
            if let Some(name) = assigned {
                let (max, place, type_name) = (from.max, from.place.clone(), from.type_name.clone());
                variables.add(&name, from.mode.as_deref())?.set_type(max, place, type_name);
            }
            return Ok(ok);
        }
        let Some(found) = self.resolve(m, &steps, path, &from, true)? else { return Ok(false) };
        let ed = found.place.as_ref().expect("a place").ed.clone();
        let type_name = el.text("type");
        if let Some(t) = &type_name {
            let fits = self.has_type(&ed, Some(t))?;
            ok &= rule!(m, "invalid", path, fits, "SM_SOURCE_TYPE_INVALID", t, &ed.path, ed.type_summary());
        }
        // Java compares the minimum with that of the context, not of the element.
        let min = el.text("min");
        let own = start.ed.min();
        let fits = min.as_deref().and_then(|n| n.parse_number::<i32>().ok()).is_none_or(|n| n >= own);
        hint!(m, "invalid", path, fits, "SM_RULE_SOURCE_MIN_REDUNDANT", min, own);
        let stated = el.text("max");
        let mut max = stated.as_deref().and_then(|n| n.parse_number().ok()).unwrap_or(found.max);
        warning!(m, "invalid", path, max <= found.max, "SM_RULE_SOURCE_MAX_REDUNDANT", stated, from.max);
        if matches!(el.text("listMode").as_deref(), Some("first" | "last" | "only_one")) {
            max = max.min(1);
        }
        info.limit(max);
        if let Some(name) = assigned {
            variables.add(&name, from.mode.as_deref())?.set_type(max, found.place, type_name);
        }
        Ok(ok)
    }
}

/// The types of an element, sorted. One without a code is none.
fn types_of(v: &Variable) -> Vec<Option<String>> {
    let types = v.place.iter().flat_map(|p| &p.ed.types);
    let mut types: Vec<_> = types.map(|t| t.stated_code().map(str::to_string)).collect();
    types.sort();
    types
}
