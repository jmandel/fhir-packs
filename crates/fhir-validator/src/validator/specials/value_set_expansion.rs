//! Checks of the expansion that a value set comes with: whether it is complete in itself, and
//! whether it agrees with the compose.

use super::value_set::{is_expansion_parameter, Subject, BATCH_SIZE};
use crate::fhirpath::text::{is_integer, ParseNumber};
use crate::compose::compose_dense;
use crate::terminology::java::{name_uuid, JavaSet};
use crate::terminology::model::{object, remove, set, string, Coding, Contains, Expansion, Value, ValueSet};
use crate::terminology::parameters::{Content, Parameter};
use crate::terminology::{ExpansionOptions, TerminologyError, ValidationResult};
use crate::validator::node::El;
use crate::validator::path::Path;
use crate::validator::report::Messages;
use crate::validator::{Result, Validator};
use crate::{hint, rule, warning, warning_plural};
use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;
use std::sync::Arc;

/// The compose is expanded to at least this many codes.
const EXPANSION_SIZE: usize = 1000;
/// More codes than this are not checked one by one.
const MOST_CHECKS: usize = 1000;
/// Codes listed in a message.
const EXAMPLES: usize = 5;

/// Parameters that decide which codes are in an expansion.
const MEMBERSHIP: [&str; 17] = [
    "activeOnly", "excludeNotForUI", "excludePostCoordinated", "versionsMatch", "filter", "date",
    "exclude-system", "system-version", "check-system-version", "force-system-version",
    "default-valueset-version", "check-valueset-version", "force-valueset-version",
    "default-to-latest-version", "valueSetVersion", "context", "contextDirection",
];
/// Those of them for which `false` is the same as nothing.
const FALSE_BY_DEFAULT: [&str; 5] = [
    "activeOnly", "excludeNotForUI", "excludePostCoordinated", "versionsMatch",
    "default-to-latest-version",
];
const SYSTEM_VERSIONS: [&str; 3] = ["system-version", "check-system-version", "force-system-version"];
/// Parameters that say what was used.
const USED: [&str; 3] = ["used-codesystem", "used-valueset", "used-supplement"];

/// Whether a parameter in the compose changes what is in the value set.
pub(super) fn changes_membership(name: &str) -> bool {
    is_membership(name) || matches!(name, "count" | "offset")
}

fn is_membership(name: &str) -> bool {
    MEMBERSHIP.contains(&name)
}

type Versions = BTreeMap<String, BTreeSet<String>>;
type Named = BTreeMap<String, BTreeSet<String>>;

/// What the codes of an expansion refer to.
#[derive(Default)]
struct Seen {
    /// `system|version`
    versioned: JavaSet,
    unversioned: JavaSet,
    /// `system#code`
    keys: JavaSet,
    properties: JavaSet,
    count: usize,
}

impl Seen {
    fn see(&mut self, contains: &El) {
        self.count += 1;
        if let Some(system) = contains.text("system") {
            match contains.text("version") {
                Some(v) => self.versioned.add(format!("{system}|{v}")),
                None => self.unversioned.add(system.clone()),
            };
            if let Some(code) = contains.text("code") {
                self.keys.add(format!("{system}#{code}"));
            }
        }
        for p in contains.children_named("property") {
            for p in p.children_named("subProperty").iter().chain([&p]) {
                p.text("code").into_iter().for_each(|c| {
                    self.properties.add(c);
                });
            }
        }
        contains.children_named("contains").iter().for_each(|c| self.see(c));
    }
}

/// The parameters of an expansion in the content.
struct Stated(Vec<(Option<String>, Option<String>)>);

impl Stated {
    fn read(expansion: &El) -> Stated {
        let parameters = expansion.children_named("parameter");
        Stated(parameters.iter().map(|p| (p.text("name"), p.text("value"))).collect())
    }

    fn pairs(&self) -> impl Iterator<Item = (&str, &str)> {
        self.0.iter().filter_map(|(n, v)| Some((n.as_deref()?, v.as_deref()?)))
    }

    /// The value of the first parameter with this name.
    fn value(&self, name: &str) -> Option<&str> {
        self.0.iter().find(|(n, _)| n.as_deref() == Some(name))?.1.as_deref()
    }
}

fn number(text: Option<&str>) -> i64 {
    text.filter(|t| is_integer(t)).and_then(|t| t.parse_number().ok()).unwrap_or(0)
}

fn is_unclosed(url: Option<&str>, value: Option<&str>) -> bool {
    match url {
        Some("http://hl7.org/fhir/StructureDefinition/valueset-unclosed") => value != Some("false"),
        Some("http://hl7.org/fhir/StructureDefinition/valueset-toocostly") => true,
        _ => false,
    }
}

/// Notes which version of something an expansion says it used.
fn add_used(used: &mut BTreeMap<&str, Versions>, name: &str, value: &str, ignore: Option<&str>) {
    // R4 had another name for this.
    let name = if name == "version" { "used-codesystem" } else { name };
    let Some(kind) = USED.iter().find(|k| **k == name) else { return };
    let (url, version) = value.split_once('|').unwrap_or((value, ""));
    if Some(url) == ignore {
        return;
    }
    let versions = used.entry(kind).or_default().entry(url.to_string()).or_default();
    if !version.is_empty() {
        versions.insert(version.to_string());
    }
}

/// Notes a parameter if it matters for what is in an expansion with codes from these systems.
fn add_comparable(parameters: &mut Named, systems: &JavaSet, name: &str, value: &str) {
    let about_other = SYSTEM_VERSIONS.contains(&name)
        && value.split_once('|').is_some_and(|(system, _)| !systems.contains(system));
    let is_default = FALSE_BY_DEFAULT.contains(&name) && value == "false";
    if is_membership(name) && !about_other && !is_default {
        parameters.entry(name.to_string()).or_default().insert(value.to_string());
    }
}

fn describe(parameters: &Named) -> String {
    let each = parameters.iter().flat_map(|(n, values)| values.iter().map(move |v| format!("{n}={v}")));
    let all: Vec<String> = each.collect();
    if all.is_empty() { "(none)".into() } else { all.join(", ") }
}

fn join(set: &BTreeSet<String>) -> String {
    set.iter().map(String::as_str).collect::<Vec<_>>().join(", ")
}

/// Lists codes, given as `system#code`.
fn show(keys: &JavaSet) -> String {
    let keys = keys.sorted();
    let codes = keys.iter().take(EXAMPLES).map(|k| k.split_once('#').map_or(*k, |(_, code)| code));
    let codes = codes.collect::<Vec<_>>().join(", ");
    // JAVA-BUG(texts-with-the-wrong-values): this says that there are more even if there are not.
    if keys.len() >= EXAMPLES { codes + ",..." } else { codes }
}

fn collect(list: &[Contains], systems: &mut JavaSet, keys: &mut JavaSet, count: &mut usize) {
    for c in list {
        if let Some(s) = &c.system {
            systems.add(s.clone());
        }
        if let Some(code) = &c.code {
            *count += 1;
            keys.add(format!("{}#{code}", c.system.as_deref().unwrap_or("null")));
        }
        collect(&c.contains, systems, keys, count);
    }
}

/// The value set without its identity and expansion. Its URL comes from its compose, so that the same
/// questions are asked every time.
fn anonymous(vs: &ValueSet) -> Arc<ValueSet> {
    let compose = vs.node.get("compose").cloned();
    let mut content = object([("resourceType", string("ValueSet"))]);
    compose.into_iter().for_each(|c| set(&mut content, "compose", c));
    let url = format!("urn:uuid:{}", name_uuid(compose_dense(&content, "ValueSet").as_bytes()));
    let mut node = (*vs.node).clone();
    remove(&mut node, "version");
    remove(&mut node, "expansion");
    set(&mut node, "url", string(url));
    Arc::new(ValueSet::from_node(Arc::new(node), None))
}

/// The answers about codes that only the stated expansion has.
#[derive(Default)]
struct Membership {
    extra: JavaSet,
    undetermined: JavaSet,
}

impl Membership {
    fn note(&mut self, key: &str, a: &ValidationResult) {
        if a.is_ok() && a.code().is_some() {
            return;
        }
        let is_known = a.error_class.is_none() && a.unknown_systems.as_ref().is_none_or(JavaSet::is_empty);
        if !a.is_ok() && is_known {
            self.extra.add(key);
        } else {
            self.undetermined.add(key);
        }
    }
}

impl Validator {
    pub(super) fn check_expansion(
        &self,
        m: &mut Messages,
        subject: &Subject,
        expansion: &El,
        path: &Rc<Path>,
    ) -> Result<bool> {
        let stated = Stated::read(expansion);
        let controls = stated.0.iter().any(|(n, _)| !n.as_deref().is_some_and(|n| n.starts_with("used-")));
        warning!(m, "business-rule", path, controls, "VALUESET_EXPANSION_PARAMETER_NOT_FOUND");
        let has_identifier = expansion.has_child("identifier");
        hint!(m, "business-rule", path, has_identifier, "VALUESET_EXPANSION_NO_IDENTIFIER");

        let mut seen = Seen::default();
        expansion.children_named("contains").iter().for_each(|c| seen.see(c));
        let (total, offset) = (expansion.text("total"), expansion.text("offset"));
        if let (Some(total), Some(offset)) = (&total, &offset) {
            if is_integer(total) && is_integer(offset) {
                // Java adds them in 32 bits.
                // JAVA-BUG(groups-count-as-concepts): right would be to count only entries that have a code and are not
                // abstract.
                let last = (number(Some(offset)) as i32).wrapping_add(seen.count as i32);
                let fits = i64::from(last) <= number(Some(total));
                let id = "VALUESET_EXPANSION_PARAMETER_COUNT_WRONG";
                warning!(m, "invalid", path, fits, id, total, seen.count, offset);
            }
        }

        let mut ok = true;
        let used: JavaSet =
            stated.pairs().filter(|(n, _)| *n == "used-codesystem").map(|(_, v)| v.to_string()).collect();
        for system in seen.unversioned.iter() {
            let is_version = |v: &&str| v.strip_prefix(system).is_some_and(|rest| rest.starts_with('|'));
            let matches: JavaSet = used.iter().filter(is_version).collect();
            if matches.is_empty() {
                let id = "VALUESET_EXPANSION_PARAMETER_SYSTEM_NEEDED";
                warning!(m, "invalid", path, false, id, system);
            }
            let list = matches.iter().collect::<Vec<_>>().join(", ");
            let id = "VALUESET_EXPANSION_PARAMETER_SYSTEM_MULTIPLE";
            ok &= rule!(m, "invalid", path, matches.len() <= 1, id, system, list);
        }
        let defined = expansion.children_named("property");
        for p in seen.properties.iter() {
            let is_defined = defined.iter().any(|d| d.text("code").as_deref() == Some(p));
            ok &= rule!(m, "invalid", path, is_defined, "VALUESET_EXPANSION_PROPERTY_NO_DEFN", p);
        }
        if let Some(vs) = Some(subject).filter(|s| s.el.has_child("compose")).and_then(|s| s.set(&self.context)) {
            self.compare_with_compose(m, subject, vs, expansion, path, &stated, &seen)?;
        }
        Ok(ok)
    }

    #[allow(clippy::too_many_arguments)]
    fn compare_with_compose(
        &self,
        m: &mut Messages,
        subject: &Subject,
        vs: &ValueSet,
        expansion: &El,
        path: &Rc<Path>,
        stated: &Stated,
        seen: &Seen,
    ) -> Result<()> {
        let vs = anonymous(vs);
        let options = ExpansionOptions { cache_ok: true, ..Default::default() };
        let size = (seen.count + 1).max(EXPANSION_SIZE);
        let outcome = self.terminology.expand_to(&options, &vs, size as i64)?;
        let set = outcome.value_set.as_ref().filter(|_| outcome.is_ok());
        let Some(set) = set else {
            let error = outcome.error.unwrap_or_else(|| "?".into());
            warning!(m, "informational", path, false, "VALUESET_EXPANSION_NOT_CHECKED", error);
            return Ok(());
        };
        let nothing = Expansion::default();
        let own = set.expansion.as_ref().unwrap_or(&nothing);
        if self.compare_versions(m, path, stated, seen, own, vs.url()) {
            // Other differences follow from this one.
            return Ok(());
        }

        let mut systems: JavaSet = seen.unversioned.iter().collect();
        for v in seen.versioned.iter() {
            systems.add(v.split('|').next().unwrap_or(v));
        }
        let (mut keys, mut count) = (JavaSet::new(), 0);
        collect(&own.contains, &mut systems, &mut keys, &mut count);
        let wanted = self.effective_parameters(subject, &systems);
        let mut given = Named::new();
        stated.pairs().for_each(|(n, v)| add_comparable(&mut given, &systems, n, v));
        if given != wanted {
            let id = "VALUESET_EXPANSION_PARAMS_DIFFERENT";
            warning!(m, "informational", path, false, id, describe(&given), describe(&wanted));
            return Ok(());
        }

        let unclosed = own.extensions.iter().any(|e| {
            let value = Value::read(e, "value");
            is_unclosed(e.str_at("url"), value.as_ref().and_then(Value::text))
        });
        let is_incomplete =
            own.total.is_some_and(|t| t > count as i64) || own.offset.is_some_and(|o| o > 0) || unclosed;

        let missing: JavaSet = keys.iter().filter(|k| !seen.keys.contains(k)).collect();
        let mut extra: JavaSet = seen.keys.iter().filter(|k| !keys.contains(k)).collect();
        if !is_page(expansion, stated, seen.count) {
            let id = "VALUESET_EXPANSION_MISSING";
            warning_plural!(m, "invalid", path, missing.is_empty(), missing.len(), id, show(&missing));
        }
        if is_incomplete && !extra.is_empty() {
            // Ask about the codes that might be in the part we did not get.
            let found = self.find_members(path, &vs, &extra)?;
            let unknown = found.undetermined;
            let id = "VALUESET_EXPANSION_EXTRA_INCOMPLETE";
            warning_plural!(m, "invalid", path, unknown.is_empty(), unknown.len(), id, show(&unknown));
            extra = found.extra;
        }
        let id = "VALUESET_EXPANSION_EXTRA";
        warning_plural!(m, "invalid", path, extra.is_empty(), extra.len(), id, show(&extra));
        Ok(())
    }

    /// Compares what the expansions say they used. Gives whether they used different versions.
    fn compare_versions(
        &self,
        m: &mut Messages,
        path: &Rc<Path>,
        stated: &Stated,
        seen: &Seen,
        own: &Expansion,
        url: &str,
    ) -> bool {
        let mut given: BTreeMap<&str, Versions> = BTreeMap::new();
        stated.pairs().for_each(|(n, v)| add_used(&mut given, n, v, None));
        let from_parameters: BTreeSet<String> =
            given.get("used-codesystem").into_iter().flat_map(|v| v.keys().cloned()).collect();
        seen.versioned.iter().for_each(|v| add_used(&mut given, "used-codesystem", v, None));
        let mut used: BTreeMap<&str, Versions> = BTreeMap::new();
        for (name, value) in own.parameters.iter().map(|p| &**p) {
            value.text().into_iter().for_each(|v| add_used(&mut used, name, v, Some(url)));
        }

        let mut differ = false;
        for kind in USED {
            let (given, used) = (given.remove(kind).unwrap_or_default(), used.remove(kind).unwrap_or_default());
            let is_system = kind == "used-codesystem";
            for (url, ours) in used.iter().filter(|(_, v)| !v.is_empty()) {
                match given.get(url).filter(|v| !v.is_empty()) {
                    None => {
                        // Without any parameters, or for a system without a version, this has been said.
                        let said = stated.0.is_empty() || (is_system && seen.unversioned.contains(url));
                        let id = "VALUESET_EXPANSION_USED_VERSION_MISSING";
                        warning!(m, "invalid", path, said, id, kind, url, join(ours));
                    }
                    Some(theirs) if theirs != ours => {
                        if is_system && !from_parameters.contains(url) {
                            let id = "VALUESET_EXPANSION_CONTAINS_VERSION_DIFFERENT";
                            warning!(m, "invalid", path, false, id, url, join(theirs), join(ours));
                        } else {
                            let id = "VALUESET_EXPANSION_USED_VERSION_DIFFERENT";
                            warning!(m, "invalid", path, false, id, kind, url, join(theirs), join(ours));
                        }
                        differ |= kind != "used-supplement";
                    }
                    Some(_) => {}
                }
            }
            if used.is_empty() {
                continue;
            }
            for (url, versions) in given.iter().filter(|(url, _)| !used.contains_key(*url)) {
                let versions = if versions.is_empty() { "?".into() } else { join(versions) };
                warning!(m, "invalid", path, false, "VALUESET_EXPANSION_USED_NOT_USED", kind, url, versions);
            }
        }
        differ
    }

    /// The parameters that decide what is in our expansion: those of the value set and of this run,
    /// which has the last word.
    fn effective_parameters(&self, subject: &Subject, systems: &JavaSet) -> Named {
        let mut wanted = Named::new();
        for compose in subject.el.children_named("compose") {
            for e in compose.children_named("extension").iter().filter(|e| is_expansion_parameter(e)) {
                if let (Some(n), Some(v)) = (e.extension_text("name"), e.extension_text("value")) {
                    add_comparable(&mut wanted, systems, &n, &v);
                }
            }
        }
        let run = || self.terminology.parameters().iter();
        for p in run() {
            if let Some(values) = wanted.get_mut(&p.name) {
                let other = |v: &String| Parameter { name: p.name.clone(), content: Content::Value(Value::string(v)) };
                values.retain(|v| !p.replaces(&other(v)));
                if values.is_empty() {
                    wanted.remove(&p.name);
                }
            }
        }
        for p in run() {
            p.text().into_iter().for_each(|v| add_comparable(&mut wanted, systems, &p.name, v));
        }
        wanted
    }

    /// Asks which codes are in the value set.
    fn find_members(&self, path: &Rc<Path>, vs: &Arc<ValueSet>, keys: &JavaSet) -> Result<Membership> {
        let mut found = Membership::default();
        let keys = keys.sorted();
        if self.settings.no_terminology_checks {
            found.undetermined = keys.into_iter().collect();
            return Ok(found);
        }
        let (keys, rest) = keys.split_at(keys.len().min(MOST_CHECKS));
        found.undetermined = rest.iter().copied().collect();
        let options = self.listed_options(path, Some(vs));
        let coding = |key: &str| {
            let (system, code) = key.split_once('#').unwrap_or((key, ""));
            Coding::new(Some(system), None, Some(code))
        };
        if let [key] = keys {
            let a = self.terminology.validate_coding(&options, &coding(key), Some(vs))?;
            found.note(key, &a);
            return Ok(found);
        }
        let mut chunks = keys.chunks(BATCH_SIZE);
        for chunk in chunks.by_ref() {
            let codings: Vec<Coding> = chunk.iter().map(|k| coding(k)).collect();
            match self.terminology.validate_batch(&options, &codings, Some(vs)) {
                // Java makes these keys from the codings again, which have no empty texts.
                Ok(answers) => chunk.iter().zip(&answers).for_each(|(k, a)| {
                    let (system, code) = k.split_once('#').unwrap_or((k, ""));
                    let text = |s| if str::is_empty(s) { "null" } else { s };
                    found.note(&format!("{}#{}", text(system), text(code)), a)
                }),
                Err(TerminologyError::Fatal(_)) => {
                    chunk.iter().chain(chunks.flatten()).for_each(|k| {
                        found.undetermined.add(*k);
                    });
                    break;
                }
                Err(e) => return Err(e.into()),
            }
        }
        Ok(found)
    }
}

/// Whether an expansion does not claim to list every code.
fn is_page(expansion: &El, stated: &Stated, count: usize) -> bool {
    let extensions = expansion.children_named("extension");
    if extensions.iter().any(|e| is_unclosed(e.text("url").as_deref(), e.text("value").as_deref()))
        || number(expansion.text("offset").as_deref()) > 0
        || number(stated.value("offset")) > 0
    {
        return true;
    }
    match expansion.text("total").filter(|t| is_integer(t)) {
        Some(total) => number(Some(&total)) > count as i64,
        None => {
            let asked = number(stated.value("count"));
            asked > 0 && count as i64 >= asked
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lists_a_few_codes() {
        let keys = |n: usize| (0..n).map(|i| format!("s#c{i}")).collect::<JavaSet>();
        assert_eq!(show(&keys(1)), "c0");
        assert_eq!(show(&keys(5)), "c0, c1, c2, c3, c4,...");
    }

    #[test]
    fn compares_parameters_that_matter() {
        let mut p = Named::new();
        let systems: JavaSet = ["s"].into_iter().collect();
        for (n, v) in [
            ("activeOnly", "false"),
            ("activeOnly", "true"),
            ("count", "10"),
            ("system-version", "s|1"),
            ("system-version", "t|1"),
        ] {
            add_comparable(&mut p, &systems, n, v);
        }
        assert_eq!(describe(&p), "activeOnly=true, system-version=s|1");
        assert_eq!(describe(&Named::new()), "(none)");
        assert!(changes_membership("count") && !changes_membership("displayLanguage") && !changes_membership(""));
    }
}
