//! Functions on FHIR documents, which Java's engine adds to FHIRPath: `section()`, `entry()`,
//! `entryIn()`, `resources()`, `resourcesIn()`, `sameSubject()`, `hasCoding()`, `isKnown()` and
//! `hasData()`.

use super::error::{Error, Result};
use super::eval::{Env, Items, Run};
use super::host::CodeProblem;
use super::item::Item;
use super::node::{Function, Id};
use super::text::is_absolute_url;
use crate::characters::unit;
use crate::msg;
use std::collections::HashMap;

const EMPTY_REASON: &str = "http://terminology.hl7.org/CodeSystem/list-empty-reason";

/// How many matches an input item can have, or it adds nothing to the result.
struct Bounds {
    least: usize,
    most: Option<usize>,
}

impl Bounds {
    fn allow(&self, count: usize) -> bool {
        count >= self.least && self.most.is_none_or(|most| count <= most)
    }
}

/// What to look for in a Coding; nothing matches anything.
struct Wanted {
    system: Option<String>,
    code: Option<String>,
    version: Option<String>,
}

/// A document's entries by the ways a reference can name them.
#[derive(Default)]
struct BundleIndex {
    by_url: HashMap<String, Items>,
    by_type_and_id: HashMap<String, Items>,
}

/// Indexes of the documents and Compositions seen during one call.
#[derive(Default)]
struct Seen {
    sections: Vec<(Item, Items)>,
    bundles: Vec<(Item, BundleIndex)>,
}

fn doc_error(id: &'static str, message: String) -> Error {
    Error::coded(id, message)
}

fn count(text: &str) -> Option<usize> {
    let digits = !text.is_empty() && text.len() <= 9 && text.bytes().all(|b| b.is_ascii_digit());
    text.parse().ok().filter(|_| digits)
}

/// A URL with a scheme and no white space, and at most one version.
fn is_canonical(url: &str) -> bool {
    let Some((scheme, rest)) = url.split_once(':') else { return false };
    let mut chars = scheme.chars();
    let scheme_ok = chars.next().is_some_and(unit::is_letter)
        && chars.all(|c| unit::is_letter_or_digit(c) || "+.-".contains(c));
    let mut parts = rest.split('|');
    let has_path = parts.next().is_some_and(|p| !p.is_empty());
    let version_ok = parts.next().is_none_or(|v| !v.is_empty()) && parts.next().is_none();
    let short = url.encode_utf16().count() <= 320;
    short && scheme_ok && has_path && version_ok && !url.contains(unit::is_whitespace)
}

fn is_type_name(name: &str) -> bool {
    (2..=64).contains(&name.len())
        && name.starts_with(|c: char| c.is_ascii_uppercase())
        && name.bytes().all(|b| b.is_ascii_alphabetic())
}

/// What comes before `Type/id` in a full URL that a server could have.
fn restful_base(url: &str, type_name: &str, id: &str) -> Option<String> {
    let id_ok = (1..=64).contains(&id.len())
        && id.bytes().all(|b| b.is_ascii_alphanumeric() || b"-.".contains(&b));
    let base = url.strip_suffix(&format!("{type_name}/{id}")).filter(|_| id_ok)?;
    if base.is_empty() {
        return Some(String::new());
    }
    let rest = base.strip_prefix("http://").or(base.strip_prefix("https://"))?;
    let allowed = |b: u8| b.is_ascii_alphanumeric() || b"\\.:%$-_/".contains(&b);
    let ok = (rest.is_empty() || rest.ends_with('/')) && rest.bytes().all(allowed);
    ok.then(|| base.to_string())
}

impl Run<'_> {
    pub fn document_function(
        &mut self,
        env: &Env,
        focus: &[Item],
        id: Id,
        function: Function,
    ) -> Result<Items> {
        use Function::*;
        let one = |b: Option<bool>| b.map(super::item::Item::from).into_iter().collect::<Items>();
        let mut seen = Seen::default();
        match function {
            SameSubject => {
                let other = match self.e[id].parameters() {
                    [] => None,
                    _ => Some(self.parameter(env, id, 0)?),
                };
                return Ok(one(self.same_subject(focus, other, &mut seen, id)?));
            }
            IsKnown => return Ok(one(self.all_sections_are(focus, &mut seen, id, Self::is_known)?)),
            HasData => return Ok(one(self.all_sections_are(focus, &mut seen, id, Self::has_data)?)),
            _ => {}
        }
        let parameters: Vec<Items> = (0..self.e[id].parameters().len())
            .map(|i| self.parameter(env, id, i))
            .collect::<Result<_>>()?;
        if parameters.iter().any(|p| p.len() > 1) {
            return Ok(Items::new());
        }
        let text = |i: usize| {
            let item = parameters.get(i)?.first()?;
            item.text(self.model).map(|t| t.into_owned())
        };
        let name = function.code();
        let wanted = |version| Wanted { system: text(0), code: text(1), version };
        match function {
            HasCoding => Ok(one(self.has_coding(focus, &wanted(text(2)), id)?)),
            Section => {
                let bounds = self.bounds(name, &parameters, 2, (1, Some(1)))?;
                self.sections(focus, &wanted(None), &bounds, id)
            }
            Entry => {
                let bounds = self.bounds(name, &parameters, 2, (0, None))?;
                let wanted = wanted(None);
                self.entries(focus, &bounds, &mut seen, id, |run, r| Ok(run.has_code(r, &wanted)))
            }
            EntryIn => {
                let url = self.value_set(name, &parameters)?;
                let bounds = self.bounds(name, &parameters, 1, (0, None))?;
                let Some(url) = url else { return Ok(Items::new()) };
                let mut found = false;
                self.entries(focus, &bounds, &mut seen, id, |run, r| {
                    if !found {
                        run.find_value_set(name, &url)?;
                        found = true;
                    }
                    run.is_code_in(name, &url, r)
                })
            }
            Resources => {
                let of_type = self.resource_type(name, &parameters, 2)?;
                let wanted = wanted(None);
                let mut all = self.document_resources(focus, of_type.as_deref(), id)?;
                all.retain(|r| self.has_code(r, &wanted));
                Ok(all)
            }
            _ => {
                let url = self.value_set(name, &parameters)?;
                let of_type = self.resource_type(name, &parameters, 1)?;
                let Some(url) = url else { return Ok(Items::new()) };
                let all = self.document_resources(focus, of_type.as_deref(), id)?;
                if !all.is_empty() {
                    self.find_value_set(name, &url)?;
                }
                let mut result = Items::new();
                for r in all {
                    self.check_limits(id, result.len(), 1)?;
                    if self.is_code_in(name, &url, &r)? {
                        result.push(r);
                    }
                }
                Ok(result)
            }
        }
    }

    fn bounds(
        &self,
        name: &str,
        parameters: &[Items],
        index: usize,
        default: (usize, Option<usize>),
    ) -> Result<Bounds> {
        let text = |i: usize, default: String| match parameters.get(i).and_then(|p| p.first()) {
            Some(item) => item.text(self.model).map(|t| t.into_owned()),
            None => Some(default),
        };
        let least = text(index, default.0.to_string());
        let most = text(index + 1, default.1.map_or("*".into(), |m| m.to_string()));
        let parsed = least.as_deref().and_then(count).zip(match most.as_deref() {
            Some("*") => Some(None),
            Some(m) => count(m).map(Some),
            None => None,
        });
        match parsed {
            Some((least, most)) if most.is_none_or(|m| m >= least) => Ok(Bounds { least, most }),
            _ => {
                let id = "FHIRPATH_DOC_BOUNDS";
                Err(doc_error(id, msg!(id, name, least, most)))
            }
        }
    }

    fn value_set(&self, name: &str, parameters: &[Items]) -> Result<Option<String>> {
        let Some(item) = parameters.first().and_then(|p| p.first()) else { return Ok(None) };
        let url = item.text(self.model).map(|t| t.into_owned());
        match url {
            Some(url) if is_canonical(&url) => Ok(Some(url)),
            url => {
                let id = "FHIRPATH_DOC_VALUESET";
                Err(doc_error(id, msg!(id, name, url)))
            }
        }
    }

    fn resource_type(&self, name: &str, parameters: &[Items], index: usize) -> Result<Option<String>> {
        let Some(item) = parameters.get(index).and_then(|p| p.first()) else { return Ok(None) };
        let found = item.text(self.model).map(|t| t.into_owned());
        match found {
            Some(found) if is_type_name(&found) => Ok(Some(found)),
            found => {
                let id = "FHIRPATH_DOC_TYPE";
                Err(doc_error(id, msg!(id, name, found)))
            }
        }
    }

    fn values(&self, item: &Item, name: &str) -> Items {
        let mut result = Items::new();
        item.children(self.model, name, &mut result);
        result
    }

    fn has_type_name(&self, item: &Item, name: &str) -> bool {
        item.type_name(self.model) == name
    }

    fn matches_coding(&self, coding: &Item, wanted: &Wanted) -> bool {
        let is = |wanted: &Option<String>, name: &str| {
            wanted.is_none() || *wanted == coding.child_text(self.model, name)
        };
        is(&wanted.system, "system") && is(&wanted.code, "code") && is(&wanted.version, "version")
    }

    fn has_coding(&mut self, focus: &[Item], wanted: &Wanted, id: Id) -> Result<Option<bool>> {
        for item in focus {
            self.check_limits(id, 0, 1)?;
            let codings = match item.type_name(self.model).as_ref() {
                "Coding" => vec![item.clone()],
                "CodeableConcept" => self.values(item, "coding"),
                _ => continue,
            };
            if codings.iter().any(|c| self.matches_coding(c, wanted)) {
                return Ok(Some(true));
            }
        }
        Ok(if focus.is_empty() { None } else { Some(false) })
    }

    /// The concepts that say what a resource is.
    fn codes(&self, resource: &Item) -> Items {
        let mut result = Items::new();
        for name in ["code", "vaccineCode", "medication"] {
            for value in self.values(resource, name) {
                match value.type_name(self.model).as_ref() {
                    "CodeableConcept" => result.push(value),
                    "CodeableReference" => result.extend(value.child(self.model, "concept")),
                    _ => {}
                }
            }
        }
        result
    }

    fn has_code(&self, resource: &Item, wanted: &Wanted) -> bool {
        let codes = self.codes(resource);
        codes.iter().any(|c| self.values(c, "coding").iter().any(|c| self.matches_coding(c, wanted)))
    }

    fn find_value_set(&self, name: &str, url: &str) -> Result<()> {
        if self.host.has_value_set(url)? {
            return Ok(());
        }
        let id = "FHIRPATH_DOC_VALUESET_UNKNOWN";
        Err(doc_error(id, msg!(id, name, url)))
    }

    fn is_code_in(&self, name: &str, url: &str, resource: &Item) -> Result<bool> {
        for code in self.codes(resource) {
            if self.values(&code, "coding").is_empty() {
                continue;
            }
            let found = self.host.validate_code(&self.concept(&code), url)?.unwrap_or_default();
            if found.ok {
                return Ok(true);
            }
            use CodeProblem::*;
            if let Some(Infrastructure | ValueSetUnknown | TooCostly | InternalError) = found.problem {
                let id = "FHIRPATH_DOC_VALUESET_NO_ANSWER";
                return Err(doc_error(id, msg!(id, name, url, found.message)));
            }
        }
        Ok(false)
    }

    /// The Composition an item is, or is the document of.
    fn composition(&self, item: &Item) -> Option<Item> {
        if self.has_type_name(item, "Composition") {
            return Some(item.clone());
        }
        if !self.has_type_name(item, "Bundle") {
            return None;
        }
        let entries = self.values(item, "entry").into_iter();
        let mut resources = entries.filter_map(|e| e.child(self.model, "resource"));
        resources.find(|r| self.has_type_name(r, "Composition"))
    }

    /// All the sections in an item, with nested ones after the one they are in.
    fn nested_sections(&self, item: &Item, out: &mut Items) {
        for section in self.values(item, "section") {
            out.push(section.clone());
            self.nested_sections(&section, out);
        }
    }

    fn sections(&mut self, focus: &[Item], wanted: &Wanted, bounds: &Bounds, id: Id) -> Result<Items> {
        let mut result = Items::new();
        for item in focus {
            self.check_limits(id, result.len(), 1)?;
            let Some(composition) = self.composition(item) else { continue };
            let mut found = Items::new();
            self.nested_sections(&composition, &mut found);
            found.retain(|s| {
                let code = s.child(self.model, "code");
                code.is_some_and(|c| {
                    self.values(&c, "coding").iter().any(|c| self.matches_coding(c, wanted))
                })
            });
            if bounds.allow(found.len()) {
                result.extend(found);
            }
        }
        Ok(result)
    }

    /// The document that the evaluation is on.
    fn document(&self) -> Option<&Item> {
        let candidates = [&self.focus.root, &self.focus.resource];
        candidates.into_iter().flatten().find(|r| self.has_type_name(r, "Bundle"))
    }

    fn holds_section(&self, composition: &Item, section: &Item, seen: &mut Seen) -> bool {
        let known = seen.sections.iter().position(|(c, _)| c.is_same(composition));
        let index = known.unwrap_or_else(|| {
            let mut all = Items::new();
            self.nested_sections(composition, &mut all);
            seen.sections.push((composition.clone(), all));
            seen.sections.len() - 1
        });
        seen.sections[index].1.iter().any(|s| s.is_same(section))
    }

    /// The Composition that an item is a section of.
    fn section_composition(&self, item: &Item, seen: &mut Seen) -> Option<Item> {
        if item.is_resource(self.model) || item.is_primitive(self.model) {
            return None;
        }
        if let Some(bundle) = self.document() {
            for entry in self.values(bundle, "entry") {
                let Some(r) = entry.child(self.model, "resource") else { continue };
                if self.has_type_name(&r, "Composition") && self.holds_section(&r, item, seen) {
                    return Some(r);
                }
            }
        }
        let root = self.focus.root.as_ref().filter(|r| self.has_type_name(r, "Composition"));
        let composition = root.or(self.focus.resource.as_ref())?;
        let holds = self.has_type_name(composition, "Composition")
            && self.holds_section(composition, item, seen);
        holds.then(|| composition.clone())
    }

    fn entries(
        &mut self,
        focus: &[Item],
        bounds: &Bounds,
        seen: &mut Seen,
        id: Id,
        mut wanted: impl FnMut(&Self, &Item) -> Result<bool>,
    ) -> Result<Items> {
        let mut result = Items::new();
        for item in focus {
            if item.is_resource(self.model) || item.is_primitive(self.model) {
                continue;
            }
            let mut found = Items::new();
            for resource in self.section_entries(item, seen) {
                self.check_limits(id, result.len(), 1)?;
                if wanted(self, &resource)? {
                    found.push(resource);
                }
            }
            if bounds.allow(found.len()) {
                result.extend(found);
            }
        }
        Ok(result)
    }

    /// What a section's entries refer to. References that do not resolve are left out.
    fn section_entries(&self, section: &Item, seen: &mut Seen) -> Items {
        let bundle = self.document().cloned();
        let composition = self.section_composition(section, seen);
        let mut result = Items::new();
        for entry in self.values(section, "entry") {
            let reference = entry.child_text(self.model, "reference").unwrap_or_default();
            if reference.is_empty() {
                continue;
            }
            result.extend(if let Some(wanted) = reference.strip_prefix('#') {
                let contained = composition.iter().flat_map(|c| self.values(c, "contained"));
                contained.into_iter().find(|c| c.id(self.model).as_deref() == Some(wanted))
            } else if let Some(bundle) = &bundle {
                self.in_bundle(bundle, &reference, composition.as_ref(), seen)
            } else {
                self.host.resolve_reference(Some(&reference), None, &entry).ok().flatten()
            });
        }
        result
    }

    fn index_bundle(&self, bundle: &Item) -> BundleIndex {
        let mut index = BundleIndex::default();
        for entry in self.values(bundle, "entry") {
            let url = entry.child_text(self.model, "fullUrl");
            if let Some(url) = &url {
                index.by_url.entry(url.clone()).or_default().push(entry.clone());
            }
            let Some(resource) = entry.child(self.model, "resource") else { continue };
            if let Some(id) = resource.id(self.model) {
                let key = format!("{}/{id}", resource.type_name(self.model));
                index.by_type_and_id.entry(key).or_default().push(entry.clone());
            }
            let meta = resource.child(self.model, "meta");
            let version = meta.and_then(|m| m.child_text(self.model, "versionId"));
            if let (Some(url), Some(version)) = (url, version) {
                let key = format!("{url}/_history/{version}");
                index.by_url.entry(key).or_default().push(entry);
            }
        }
        index
    }

    /// Resolves a reference as the validator does in a Bundle.
    fn in_bundle(
        &self,
        bundle: &Item,
        reference: &str,
        composition: Option<&Item>,
        seen: &mut Seen,
    ) -> Option<Item> {
        let known = seen.bundles.iter().position(|(b, _)| b.is_same(bundle));
        let position = known.unwrap_or_else(|| {
            seen.bundles.push((bundle.clone(), self.index_bundle(bundle)));
            seen.bundles.len() - 1
        });
        let index = &seen.bundles[position].1;
        let only = |entries: Option<&Items>| match entries.map(Vec::as_slice) {
            Some([only]) => only.child(self.model, "resource"),
            _ => None,
        };
        let reference = reference.split('#').next().unwrap_or(reference);
        if is_absolute_url(reference) {
            return only(index.by_url.get(reference));
        }
        let base = composition.and_then(|c| {
            let holds = |e: &&Item| e.child(self.model, "resource").is_some_and(|r| r.is_same(c));
            let entries = self.values(bundle, "entry");
            let url = entries.iter().find(holds)?.child_text(self.model, "fullUrl")?;
            restful_base(&url, &c.type_name(self.model), &c.id(self.model)?)
        });
        if let Some(entries) = base.and_then(|b| index.by_url.get(&format!("{b}{reference}"))) {
            return only(Some(entries));
        }
        // From R4 on, a relative reference needs a full URL to be relative to.
        let old = ["1.", "3."].iter().any(|v| self.model.context.version.starts_with(v));
        let (name, rest) = reference.split_once('/').filter(|_| old)?;
        let id = rest.split('/').next().filter(|id| !id.is_empty())?;
        let known = self.model.context.is_resource_name(name);
        known.then(|| only(index.by_type_and_id.get(&format!("{name}/{id}"))))?
    }

    /// The resources of the documents that the items are, or are in.
    fn document_resources(&mut self, focus: &[Item], of_type: Option<&str>, id: Id) -> Result<Items> {
        let mut documents: Items = Items::new();
        let mut result = Items::new();
        for item in focus {
            self.check_limits(id, result.len(), 1)?;
            let own = Some(item).filter(|i| self.has_type_name(i, "Bundle"));
            let Some(bundle) = own.or(self.document()).cloned() else { continue };
            if documents.iter().any(|d| d.is_same(&bundle)) {
                continue;
            }
            let entries = self.values(&bundle, "entry").into_iter();
            let resources = entries.filter_map(|e| e.child(self.model, "resource"));
            result.extend(resources.filter(|r| of_type.is_none_or(|t| self.has_type_name(r, t))));
            documents.push(bundle);
        }
        Ok(result)
    }

    fn subject(&self, resource: &Item) -> Option<Item> {
        if resource.is_primitive(self.model) {
            return None;
        }
        let mut found = self.values(resource, "subject");
        if found.is_empty() {
            found = self.values(resource, "patient");
        }
        if found.len() == 1 { found.pop() } else { None }
    }

    fn same_subject(
        &mut self,
        focus: &[Item],
        other: Option<Items>,
        seen: &mut Seen,
        id: Id,
    ) -> Result<Option<bool>> {
        self.check_limits(id, 0, 1)?;
        let [item] = focus else { return Ok(None) };
        let other = match &other {
            None => None,
            Some(other) => match other.as_slice() {
                [only] => Some(only.clone()),
                _ if self.section_composition(item, seen).is_some()
                    && item.child(self.model, "focus").is_none() =>
                {
                    return Ok(Some(true))
                }
                _ => return Ok(None),
            },
        };
        let (own, target) = if let Some(composition) = self.section_composition(item, seen) {
            // For a section, what counts is what it is about, if it says so.
            let Some(own) = item.child(self.model, "focus") else { return Ok(Some(true)) };
            (Some(own), self.subject(&other.unwrap_or(composition)))
        } else {
            let document = self.document().filter(|d| {
                d.child_text(self.model, "type").as_deref() == Some("document")
            });
            let other = other.or_else(|| document.and_then(|d| self.composition(d)));
            (self.subject(item), other.and_then(|o| self.subject(&o)))
        };
        Ok(own.zip(target).map(|(a, b)| self.same_reference(&a, &b)))
    }

    /// Whether references are the same as written, without resolving them.
    fn same_reference(&self, a: &Item, b: &Item) -> bool {
        let text = |i: &Item, name: &str| {
            i.child_text(self.model, name).filter(|t| !t.is_empty())
        };
        if let (Some(a), Some(b)) = (text(a, "reference"), text(b, "reference")) {
            return a == b;
        }
        let identifiers = (a.child(self.model, "identifier"), b.child(self.model, "identifier"));
        let (Some(a), Some(b)) = identifiers else { return false };
        let value = text(&a, "value");
        value.is_some()
            && value == b.child_text(self.model, "value")
            && a.child_text(self.model, "system") == b.child_text(self.model, "system")
    }

    fn all_sections_are(
        &mut self,
        focus: &[Item],
        seen: &mut Seen,
        id: Id,
        holds: fn(&Self, &Item) -> bool,
    ) -> Result<Option<bool>> {
        for item in focus {
            self.check_limits(id, 0, 1)?;
            if self.section_composition(item, seen).is_none() || !holds(self, item) {
                return Ok(Some(false));
            }
        }
        Ok(if focus.is_empty() { None } else { Some(true) })
    }

    /// Whether a section does not say that its content is unknown.
    fn is_known(&self, section: &Item) -> bool {
        let Some(reason) = section.child(self.model, "emptyReason") else { return true };
        let wanted = Wanted {
            system: Some(EMPTY_REASON.into()),
            code: Some("nilknown".into()),
            version: None,
        };
        self.values(&reason, "coding").iter().any(|c| self.matches_coding(c, &wanted))
    }

    /// Whether a section has entries, or says why it has none.
    fn has_data(&self, section: &Item) -> bool {
        section.child(self.model, "emptyReason").is_some()
            || !self.values(section, "entry").is_empty()
    }
}
