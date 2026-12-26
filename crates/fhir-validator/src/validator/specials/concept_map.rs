//! Checks of concept maps, as in Java's `ConceptMapValidator`: the codes, properties and scopes. What
//! the mappings mean is checked in a module of its own.

use crate::validator::nulls::{null_pointer, null_result};
use super::concept_map_quality::Mappings;
use super::value_set::{has_many_versions, resolution_rule};
use crate::message::Severity;
use crate::terminology::java::{eq_ignore_case, JavaSet};
use crate::terminology::model::{versioned, CodeSystem, Coding, Concept, Content, Rule, ValueSet};
use crate::terminology::{ErrorClass, TerminologyError, ValidationOptions};
use crate::validator::node::El;
use crate::validator::path::Path;
use crate::validator::report::{Messages, Place};
use crate::validator::text::java_list;
use crate::validator::{Result, Validator};
use crate::{check_as, hint, rule, warning};
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;

/// The value set that a map is about.
pub(super) struct Scope {
    pub(super) url: String,
    pub(super) version: Option<String>,
    pub(super) set: Option<Arc<ValueSet>>,
}

/// The code system on one side of a group.
pub(super) struct System {
    pub(super) url: String,
    /// If it is stated with nothing but an extension, which Java cannot leave to a server.
    has_no_url: bool,
    pub(super) version: Option<String>,
    /// If its codes can be checked here.
    pub(super) defined: Option<Arc<CodeSystem>>,
}

impl System {
    pub(super) fn coding(&self, code: &str) -> Coding {
        Coding::new(Some(&self.url), self.version.as_deref(), Some(code))
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Side {
    Source,
    Target,
}

/// A property or attribute that the map defines.
struct Property {
    kind: Option<String>,
    codes: Option<Arc<CodeSystem>>,
}

/// Properties by code. The last of several with the same code counts.
#[derive(Default)]
struct Properties(Vec<(String, Property)>);

impl Properties {
    fn get(&self, code: &str) -> Option<&Property> {
        self.0.iter().rev().find(|(c, _)| c == code).map(|(_, p)| p)
    }

    /// The codes as Java prints the keys of a map.
    fn names(&self) -> String {
        let set: JavaSet = self.0.iter().map(|(c, _)| c.as_str()).collect();
        java_list(&set.iter().collect::<Vec<_>>())
    }
}

/// What is checked against, and what is left to ask a server.
struct Work<'a> {
    options: &'a ValidationOptions,
    properties: Properties,
    attributes: Properties,
    source_scope: Option<Scope>,
    target_scope: Option<Scope>,
    /// Whether codes of a system can be checked in batches.
    supported: HashMap<String, bool>,
    batch: Vec<(Rc<Path>, Coding)>,
}

impl Work<'_> {
    fn scope(&self, side: Side) -> Option<&Scope> {
        match side {
            Side::Source => self.source_scope.as_ref(),
            Side::Target => self.target_scope.as_ref(),
        }
    }
}

/// A group while its elements are checked.
struct Group<'a> {
    path: &'a Rc<Path>,
    source: Option<System>,
    target: Option<System>,
    /// The relationships seen, by source code, and by source and target.
    relationships: HashMap<Option<String>, String>,
}

fn pair(source: &str, target: &str) -> Option<String> {
    Some(format!("|{source}|{target}|"))
}

/// Code systems whose content is always left to a server.
pub(super) fn is_server_side_only(cs: &CodeSystem) -> bool {
    has_many_versions(cs.url())
}

fn is_complete(cs: &CodeSystem) -> bool {
    cs.content == Some(Content::Complete)
}

fn displays(c: &Concept) -> Vec<String> {
    let mut all: Vec<String> = c.display.iter().cloned().collect();
    for d in &c.designations {
        let value = d.value.clone().unwrap_or_else(|| "null".into());
        if !all.contains(&value) {
            all.push(value);
        }
    }
    all
}


impl Validator {
    pub(super) fn check_concept_map(&self, m: &mut Messages, el: &El, path: &Rc<Path>) -> Result<bool> {
        let mut ok = true;
        let options = self.options_in(path.language().as_deref());
        let mut work = Work {
            options: &options,
            properties: Properties::default(),
            attributes: Properties::default(),
            source_scope: None,
            target_scope: None,
            supported: HashMap::new(),
            batch: Vec::new(),
        };
        if self.is_r5_plus() {
            ok &= self.read_properties(m, el, path, &mut work)?;
        }
        work.source_scope = self.read_scope(m, el, path, ["sourceScope", "source"], &mut ok)?;
        work.target_scope = self.read_scope(m, el, path, ["targetScope", "target"], &mut ok)?;
        let mut mappings = Vec::new();
        for (i, group) in el.children_named("group").iter().enumerate() {
            let path = self.step(path, group, Some(i));
            let (is_valid, source, target) = self.check_map_group(m, group, &path, &mut work)?;
            ok &= is_valid;
            mappings.push(Mappings::read(self, group, &path, source, target));
        }
        if !path.is_contained() {
            ok &= self.check_shareable(m, el, path, "CONCEPTMAP", &[]);
        }
        ok &= self.check_mapped_codes(m, path, &work.batch)?;
        let scopes = (work.source_scope.as_ref(), work.target_scope.as_ref());
        self.check_mapping_quality(m, el, path, &options, &mappings, scopes)?;
        Ok(ok)
    }

    fn read_properties(&self, m: &mut Messages, el: &El, path: &Rc<Path>, work: &mut Work) -> Result<bool> {
        let mut ok = true;
        for (i, p) in el.children_named("property").iter().enumerate() {
            let path = self.step(path, p, Some(i));
            let (kind, system) = (p.text("type"), p.child("system"));
            let url = system.as_ref().and_then(|s| s.value.as_deref());
            let rule = resolution_rule(system.as_ref())?;
            let codes = url.and_then(|u| self.terminology.fetch_code_system(u, rule, None, None));
            let has_system = kind.as_deref() != Some("code") || url.is_some();
            let id = "CONCEPTMAP_GROUP_TARGET_PROPERTY_TYPE_NO_SYSTEM";
            ok &= rule!(m, "required", &path, has_system, id);
            let is_known = url.is_none() || codes.is_some();
            let id = "CONCEPTMAP_GROUP_TARGET_PROPERTY_TYPE_UNKNOWN_SYSTEM";
            warning!(m, "required", &path, is_known, id, url);
            work.properties.0.extend(p.text("code").map(|code| (code, Property { kind, codes })));
        }
        for a in el.children_named("additionalAttribute") {
            let attribute = || Property { kind: a.text("type"), codes: None };
            work.attributes.0.extend(a.text("code").map(|code| (code, attribute())));
        }
        Ok(ok)
    }

    /// Reads the reference to a value set that a map is about. Older versions have other names for it.
    fn read_scope(
        &self,
        m: &mut Messages,
        el: &El,
        path: &Rc<Path>,
        names: [&str; 2],
        ok: &mut bool,
    ) -> Result<Option<Scope>> {
        for name in names {
            let Some(e) = el.child(name) else { continue };
            let reference = e.child("reference").filter(|_| e.value.is_none()).or(Some(e));
            let Some(text) = reference.as_ref().and_then(|r| r.value.clone()) else { continue };
            let (url, version) = text.split_once('|').map_or((text.as_str(), None), |(u, v)| (u, Some(v)));
            let mut set = None;
            match self.terminology.fetch_any(&text) {
                Some((kind, r)) if kind == "ValueSet" => set = Some(self.terminology.read_value_set(&r)),
                Some((kind, _)) => {
                    *ok = false;
                    let at = format!("{}.{name}", path.literal());
                    rule!(m, "invalid", at.as_str(), false, "CONCEPTMAP_VS_NOT_A_VS", kind);
                }
                None => {}
            }
            if set.is_none() {
                set = self.terminology.find_value_set_for(url, Rule::Default, version, None)?;
            }
            return Ok(Some(Scope { url: url.to_string(), version: version.map(str::to_string), set }));
        }
        Ok(None)
    }

    fn check_map_group(
        &self,
        m: &mut Messages,
        el: &El,
        path: &Rc<Path>,
        work: &mut Work,
    ) -> Result<(bool, Option<System>, Option<System>)> {
        let source = self.read_group_system(m, el, path, work.scope(Side::Source), Side::Source)?;
        let target = self.read_group_system(m, el, path, work.scope(Side::Target), Side::Target)?;
        let mut group = Group { path, source, target, relationships: HashMap::new() };
        let mut ok = true;
        for (i, e) in el.children_named("element").iter().enumerate() {
            ok &= self.check_map_element(m, e, &self.step(path, e, Some(i)), work, &mut group)?;
        }
        Ok((ok, group.source, group.target))
    }

    /// Reads the code system of one side of a group. Messages have the position of the group.
    fn read_group_system(
        &self,
        m: &mut Messages,
        group: &El,
        path: &Rc<Path>,
        scope: Option<&Scope>,
        side: Side,
    ) -> Result<Option<System>> {
        let (name, id) = match side {
            Side::Source => ("source", "CONCEPTMAP_GROUP_SOURCE"),
            Side::Target => ("target", "CONCEPTMAP_GROUP_TARGET"),
        };
        let id = |what: &str| format!("{id}_{what}");
        let el = group.child(name);
        warning!(m, "required", path, el.is_some(), &id("MISSING"));
        let Some(el) = el else { return Ok(None) };
        let own = group.child(&format!("{name}Version"));
        let set = scope.and_then(|s| s.set.as_deref());
        if el.value.is_none() && own.is_none() {
            return Err(null_pointer("String.contains(java.lang.CharSequence)", "\"res.url\""));
        }
        let named = el.value.as_deref();
        let stated = named.unwrap_or_default();
        let (mut url, mut version) = (stated, None);
        if let Some(own) = &own {
            version = own.value.clone();
        } else if let Some((u, v)) = stated.split_once('|') {
            (url, version) = (u, Some(v.to_string()));
        } else if let Some(vs) = set {
            let versions = vs.includes().iter().filter(|i| i.is_for(stated)).filter_map(|i| i.version.clone());
            version = versions.last();
        }
        let rule = resolution_rule(Some(own.as_ref().unwrap_or(&el)))?;
        let mut defined = self.terminology.fetch_code_system(url, rule, version.as_deref(), set);
        let literal = self.step(path, &el, None).literal();
        let at = || (group, &*literal);
        match &defined {
            None => {
                warning!(m, "not-found", at(), scope.is_some(), &id("UNKNOWN"), named);
            }
            Some(cs) if is_server_side_only(cs) => {
                hint!(m, "business-rule", at(), false, &id("SERVER_SIDE"), stated);
                defined = None;
            }
            Some(cs) => {
                let content = cs.content.ok_or_else(|| {
                    let call = "org.hl7.fhir.model.core.Enumerations$CodeSystemContentMode.toCode()";
                    null_result(call, "org.hl7.fhir.model.core.CodeSystem.getContent()")
                })?;
                let is_usable = !matches!(content, Content::NotPresent | Content::Example | Content::Fragment);
                if !warning!(m, "not-found", at(), is_usable, &id("INCOMPLETE"), stated, content.code()) {
                    defined = None;
                }
            }
        }
        if let Some(cs) = &defined {
            if version.is_none() && rule != Rule::Latest && !has_many_versions(url) {
                self.warn_of_versions(m, Place::from(path), url, cs.version());
            }
        }
        Ok(Some(System { url: url.to_string(), has_no_url: named.is_none(), version, defined }))
    }

    fn check_map_element(
        &self,
        m: &mut Messages,
        el: &El,
        path: &Rc<Path>,
        work: &mut Work,
        group: &mut Group,
    ) -> Result<bool> {
        let mut ok = self.check_mapped_code(m, el, path, work, group, Side::Source)?;
        let source = el.text("code");
        for (i, target) in el.children_named("target").iter().enumerate() {
            let path = self.step(path, target, Some(i));
            ok &= self.check_mapped_code(m, target, &path, work, group, Side::Target)?;
            self.check_relationship(m, target, &path, group, source.as_deref());
            if self.is_r5_plus() {
                for (i, p) in target.children_named("property").iter().enumerate() {
                    ok &= self.check_map_property(m, p, &self.step(&path, p, Some(i)), work);
                }
                for kind in ["dependsOn", "product"] {
                    for (i, a) in target.children_named(kind).iter().enumerate() {
                        ok &= self.check_map_attribute(m, a, &self.step(&path, a, Some(i)), work);
                    }
                }
            }
        }
        if el.text("noMap").as_deref() == Some("true") {
            note_relationship(m, path, group, source.clone(), source.as_deref(), None, "noMap");
        }
        Ok(ok)
    }

    /// Checks the code of an element or target. Messages have its position.
    fn check_mapped_code(
        &self,
        m: &mut Messages,
        el: &El,
        path: &Rc<Path>,
        work: &mut Work,
        group: &Group,
        side: Side,
    ) -> Result<bool> {
        let Some(code) = el.child("code") else { return Ok(true) };
        let path = self.step(path, &code, None);
        let system = if side == Side::Source { &group.source } else { &group.target };
        let Some(system) = system else { return Ok(true) };
        let Some(cs) = &system.defined else {
            self.leave_to_server(m, &code, path, work, group, system, side)?;
            return Ok(true);
        };
        let id = |what: &str| match side {
            Side::Source => format!("CONCEPTMAP_GROUP_SOURCE_{what}"),
            Side::Target => format!("CONCEPTMAP_GROUP_TARGET_{what}"),
        };
        let text = match code.value.as_deref() {
            None if !cs.concepts.is_empty() => return Err(null_pointer("String.equals(Object)", "\"code\"")),
            text => text,
        };
        let severity = if is_complete(cs) { Severity::Error } else { Severity::Warning };
        // JAVA-BUG(case-of-a-mapped-code): right would be to ignore case if the code system does.
        let concept = text.and_then(|t| cs.find(t)).map(|i| &cs.concepts[i]);
        let url = cs.versioned_url();
        check_as!(severity, m, "required", &path, concept.is_some(), &id("CODE_INVALID"), text, &url);
        let (Some(concept), Some(text)) = (concept, text) else { return Ok(!is_complete(cs)) };
        if let Some(display) = el.child("display") {
            let given = display.value.as_deref().unwrap_or("null");
            let known = displays(concept);
            let fits = known.iter().any(|d| eq_ignore_case(d, given));
            let list = known.iter().map(|d| format!("'{d}'")).collect::<Vec<_>>().join(", ");
            warning!(m, "required", &path, fits, &id("DISPLAY_INVALID"), given, list, format!("{url}#{text}"));
        }
        let Some(vs) = work.scope(side).and_then(|s| s.set.as_ref()) else { return Ok(true) };
        if self.settings.no_terminology_checks {
            return Ok(true);
        }
        let options = membership(work.options);
        let a = self.terminology.validate_code(&options, &system.coding(text), Some(vs))?;
        if a.error_class == Some(ErrorClass::BlockedByOptions) {
            warning!(m, "required", &path, a.is_ok(), &id("CODE_CANT_CHECK"), text, url);
            return Ok(true);
        }
        // For a target, Java names the code system although it means the value set.
        let place = if side == Side::Source { vs.versioned_url() } else { url };
        let holds = check_as!(severity, m, "required", &path, a.is_ok(), &id("CODE_INVALID_VS"), text, place);
        Ok(holds || !is_complete(cs))
    }

    /// Keeps a code to be checked with others, if there is a server that can.
    #[allow(clippy::too_many_arguments)]
    fn leave_to_server(
        &self,
        m: &mut Messages,
        code: &El,
        path: Rc<Path>,
        work: &mut Work,
        group: &Group,
        system: &System,
        side: Side,
    ) -> Result<()> {
        if work.scope(side).is_none_or(|s| s.set.is_none()) {
            return Ok(());
        }
        if system.has_no_url {
            return Err(null_pointer("String.startsWith(String)", "\"system\""));
        }
        let key = versioned(&system.url, system.version.as_deref());
        let supported = match work.supported.get(&key) {
            Some(s) => *s,
            None => {
                let support = self.terminology.system_support(&system.url, system.version.as_deref());
                let supported = self.check_batch_support(m, group.path, &support, &key);
                work.supported.insert(key, supported);
                supported
            }
        };
        if supported {
            work.batch.push((path, system.coding(code.value.as_deref().unwrap_or_default())));
        }
        Ok(())
    }

    fn check_mapped_codes(&self, m: &mut Messages, path: &Rc<Path>, batch: &[(Rc<Path>, Coding)]) -> Result<bool> {
        let Some((first, _)) = batch.first() else { return Ok(true) };
        let kind = "business-rule";
        let limit = self.settings.code_system_limit;
        if limit > 0 && batch.len() > limit {
            let id = "CONCEPTMAP_VS_TOO_MANY_CODES";
            return Ok(hint!(m, kind, &*path.literal(), false, id, batch.len(), limit));
        }
        if self.settings.no_terminology_checks {
            return Ok(true);
        }
        let codings: Vec<Coding> = batch.iter().map(|(_, c)| c.clone()).collect();
        let answers = match self.terminology.validate_batch(&ValidationOptions::defaults(), &codings, None) {
            Err(TerminologyError::Fatal(e)) => return Ok(rule!(m, "exception", &*first.literal(), false, &e)),
            r => r?,
        };
        let mut ok = true;
        for ((path, c), a) in batch.iter().zip(&answers) {
            let (holds, system, code, version) = (a.is_ok(), &c.system, &c.code, &c.version);
            let (system, code, none) = (system.as_deref(), code.as_deref(), None::<&str>);
            match (a.error_class, version) {
                (Some(ErrorClass::CodeSystemUnsupported), _) => {
                    let id = "CONCEPTMAP_VS_CONCEPT_CODE_UNKNOWN_SYSTEM";
                    warning!(m, kind, path, holds, id, system, code, none);
                }
                (Some(ErrorClass::CodeSystemUnsupportedVersion), _) => {
                    let id = "CONCEPTMAP_VS_CONCEPT_CODE_UNKNOWN_SYSTEM_VERSION";
                    warning!(m, kind, path, holds, id, system, code, none, a.version.as_deref());
                }
                (_, None) => {
                    ok &= rule!(m, kind, path, holds, "CONCEPTMAP_VS_INVALID_CONCEPT_CODE", system, code, none);
                }
                (_, Some(v)) => {
                    let id = "CONCEPTMAP_VS_INVALID_CONCEPT_CODE_VER";
                    ok &= rule!(m, kind, path, holds, id, system, v, code, none);
                }
            }
        }
        Ok(ok)
    }

    /// Looks for mappings that are repeated or contradict each other.
    fn check_relationship(&self, m: &mut Messages, el: &El, path: &Rc<Path>, group: &mut Group, source: Option<&str>) {
        let name = if self.is_r5_plus() { "relationship" } else { "equivalence" };
        let (Some(source), Some(relationship)) = (source, el.text(name)) else { return };
        let own = Some(source.to_string());
        let Some(target) = el.text("code") else {
            return note_relationship(m, path, group, own, Some(source), None, &relationship);
        };
        if let Some(old) = group.relationships.get(&own) {
            let id = "CONCEPTMAP_GROUP_TARGET_DUPLICATION_DIFFERENT";
            warning!(m, "business-rule", path, false, id, source, "--", old, &relationship);
        }
        note_relationship(m, path, group, pair(source, &target), Some(source), Some(&target), &relationship);
    }

    fn check_map_property(&self, m: &mut Messages, el: &El, path: &Rc<Path>, work: &Work) -> bool {
        let (Some(code), Some(value)) = (el.child("code"), el.child("value")) else { return true };
        let name = code.value.as_deref().unwrap_or("null");
        let property = work.properties.get(name);
        let at = (&code, self.step(path, &code, None).literal());
        let id = "CONCEPTMAP_GROUP_TARGET_PROPERTY_INVALID";
        rule!(m, "required", at, property.is_some(), id, name, work.properties.names());
        let Some(property) = property else { return false };
        let literal = self.step(path, &value, None).literal();
        let at = || (&code, &*literal);
        let actual = value.fhir_type(&self.context);
        if !has_type(m, at().into(), property, &actual) {
            return false;
        }
        if actual != "code" {
            return true;
        }
        let Some(cs) = &property.codes else { return false };
        let text = value.value.as_deref();
        let is_defined = text.is_some_and(|t| cs.find(t).is_some());
        let id = "CONCEPTMAP_GROUP_TARGET_PROPERTY_CODE_INVALID";
        rule!(m, "required", at(), is_defined, id, text, cs.versioned_url())
    }

    fn check_map_attribute(&self, m: &mut Messages, el: &El, path: &Rc<Path>, work: &Work) -> bool {
        let Some(code) = el.child("attribute") else { return true };
        let name = code.value.as_deref().unwrap_or("null");
        let attribute = work.attributes.get(name);
        let at = (&code, self.step(path, &code, None).literal());
        let id = "CONCEPTMAP_GROUP_TARGET_PROPERTY_INVALID";
        rule!(m, "required", at, attribute.is_some(), id, name, work.attributes.names());
        let Some(attribute) = attribute else { return false };
        // There can be a value set in place of the value.
        let Some(value) = el.child("value") else { return true };
        let at = (&code, self.step(path, &value, None).literal());
        has_type(m, at.into(), attribute, &value.fhir_type(&self.context))
    }
}

fn has_type(m: &mut Messages, at: Place, property: &Property, actual: &str) -> bool {
    let expected = property.kind.as_deref();
    let id = "CONCEPTMAP_GROUP_TARGET_PROPERTY_TYPE_MISMATCH";
    rule!(m, "required", at, expected == Some(actual), id, actual, expected)
}

/// Options for asking only whether a code is in a value set, without a server.
pub(super) fn membership(options: &ValidationOptions) -> ValidationOptions {
    let mut options = options.copy();
    options.membership_only = true;
    options.use_server = false;
    options
}

/// Notes a relationship, and reports it if there is one already.
fn note_relationship(
    m: &mut Messages,
    path: &Rc<Path>,
    group: &mut Group,
    key: Option<String>,
    source: Option<&str>,
    target: Option<&str>,
    relationship: &str,
) {
    let target = target.unwrap_or("--");
    match group.relationships.get(&key) {
        None => {
            group.relationships.insert(key, relationship.to_string());
        }
        // JAVA-BUG(same-target-under-two-conditions): right would be to look at `dependsOn` and `product` too.
        Some(old) if old == relationship => {
            let id = "CONCEPTMAP_GROUP_TARGET_DUPLICATION";
            warning!(m, "business-rule", path, false, id, source, target, relationship);
        }
        Some(old) => {
            let id = "CONCEPTMAP_GROUP_TARGET_DUPLICATION_DIFFERENT";
            warning!(m, "business-rule", path, false, id, source, target, old, relationship);
        }
    }
}
