//! Checking extensions: whether they are known, and whether they may be used where they are.

use super::element::Visit;
use super::node::El;
use super::nulls::null_result;
use super::path::Path;
use super::report::Messages;
use super::text::{is_absolute, is_absolute_url, java_list};
use super::urls;
use super::{canonical, Definition, Failure, Result, Structure, Validator};
use crate::definitions::{extension, extension_text, StructureDefinition, FHIR_SD, NULL};
use crate::fhirpath::text::{hash_order, uncapitalize};
use crate::fhirpath::Focus;
use crate::json::{self, Node};
use crate::snapshot::xver::Status;
use crate::terminology::java::compare_versions;
use crate::terminology::model::StandardsStatus;
use crate::tree;
use crate::version;
use crate::{hint, msg, rule, warning};
use std::collections::BTreeSet;
use std::rc::Rc;
use std::sync::{Arc, OnceLock};

const VERSION_SPECIFIC: &str = "http://hl7.org/fhir/StructureDefinition/version-specific-use";
const FHIR_TYPE: &str = "http://hl7.org/fhir/StructureDefinition/structuredefinition-fhir-type";
const MATCHETYPE: &str = "http://hl7.org/fhir/tools/StructureDefinition/matchetype-";
const STANDARDS_STATUS: &str = "http://hl7.org/fhir/StructureDefinition/structuredefinition-standards-status";
const STATUS_REASON: &str =
    "http://hl7.org/fhir/StructureDefinition/structuredefinition-standards-status-reason";

/// Extensions that Java knows although no package defines them.
const SPECIAL: &[&str] = &[
    "http://hl7.org/fhir/StructureDefinition/elementdefinition-type-must-support",
    "http://hl7.org/fhir/StructureDefinition/instance-name",
    "http://hl7.org/fhir/StructureDefinition/instance-description",
    "http://hl7.org/fhir/build/StructureDefinition/definition",
    "http://hl7.org/fhir/build/StructureDefinition/binding-definition",
    "http://hl7.org/fhir/StructureDefinition/codesystem-properties-mode",
    "http://hl7.org/fhir/StructureDefinition/structuredefinition-rdf-type",
    "http://hl7.org/fhir/StructureDefinition/structuredefinition-conformance-derivedFrom",
    "http://hl7.org/fhir/StructureDefinition/structuredefinition-fmm-support",
];

pub fn is_special(url: &str) -> bool {
    SPECIAL.contains(&url)
}

/// The definition that Java has built in for one of these extensions.
fn special_definition(url: &str) -> Option<Structure> {
    static ALL: OnceLock<Vec<Structure>> = OnceLock::new();
    let all = ALL.get_or_init(|| {
        let source = json::parse(include_str!("../../resources/special-extensions.json"));
        let list = source.as_ref().ok().and_then(Node::as_array).unwrap_or_default();
        list.iter().map(|n| Arc::new(StructureDefinition::read(n.clone(), None))).collect()
    });
    all.iter().find(|sd| is_special(url) && sd.url == url).cloned()
}

/// A path without indexes.
fn without_indexes(path: &str) -> String {
    let mut out = String::new();
    let mut skipping = false;
    for c in path.chars() {
        match c {
            ']' if skipping => skipping = false,
            _ if skipping => {}
            '[' => skipping = true,
            c => out.push(c),
        }
    }
    out
}

/// The path within the resource that the last `resolve()` led to.
fn within_target(path: &str) -> String {
    let Some(at) = path.rfind(".resolve().").filter(|_| path.contains(".resolve().ofType(")) else {
        return path.to_string();
    };
    path[at + 18..].replacen(')', "", 1)
}

/// The name of a release, such as `R4B`.
pub(super) fn release_name(v: &str) -> &'static str {
    match version::maj_min(v).as_deref() {
        Some("1.0") => "R2",
        Some("1.4") => "R2B",
        Some("3.0") => "R3",
        Some("4.0") => "R4",
        Some("4.3") => "R4B",
        Some("5.0") => "R5",
        Some("6.0") => "R6",
        _ => "R?",
    }
}

/// The first and last version of FHIR that an extension or one of its contexts is for.
struct Versions<'a> {
    start: Option<&'a str>,
    end: Option<&'a str>,
}

impl Versions<'_> {
    fn of(node: &Node) -> Option<Versions<'_>> {
        let e = tree::extension(node, VERSION_SPECIFIC)?;
        let part = |name| tree::extension_text(e, name);
        Some(Versions { start: part("startFhirVersion"), end: part("endFhirVersion") })
    }

    fn includes(&self, version: &str) -> bool {
        let compare = |v: &str| compare_versions(version::maj_min(version).as_deref(), Some(v));
        self.start.is_none_or(|v| compare(v).is_ge()) && self.end.is_none_or(|v| compare(v).is_le())
    }
}

/// What a context rule can refer to: the element with the extension, and its paths.
struct Place<'a> {
    resource: &'a El,
    container: &'a El,
    stack: &'a Rc<Path>,
    /// All paths by which definitions can know the element, sorted.
    paths: Vec<String>,
}

impl Validator {
    #[allow(clippy::too_many_arguments)]
    pub(super) fn check_extension(
        &self,
        visit: &Visit,
        m: &mut Messages,
        path: &str,
        el: &El,
        definition: &Definition,
        profile: &Structure,
        stack: &Rc<Path>,
        url: &str,
    ) -> Result<bool> {
        let named = format!("{path}[url='{url}']");
        let at = || (el, named.as_str());
        let plain = url.split('|').next().unwrap_or(url);
        let is_modifier = el.name == "modifierExtension";
        let only_in_matchetypes =
            url.strip_prefix(MATCHETYPE).is_some_and(|n| matches!(n, "optional" | "count" | "value"));
        let allowed = visit.scope.matchetype || !only_in_matchetypes;
        let mut ok = rule!(m, "invalid", at(), allowed, "RESOURCE_NOT_MATCHETYPE_EXTENSION", url);
        let mut errored = false;
        let mut found = is_absolute_url(plain).then(|| self.extension_definition(plain)).flatten();
        if found.is_none() {
            found = self.cross_version_extension(m, el, &named, url, &mut errored);
        }
        if url.contains('|') {
            ok &= self.check_versioned_url(m, el, &named, url, &mut found);
        }
        if found.is_none() && !errored {
            if let Some(outer) = visit.extension.as_ref().filter(|_| !is_absolute(url)) {
                if *outer == profile.url {
                    let known = profile.snapshot.iter().any(|e| {
                        e.path == "Extension.extension.url" && e.fixed().and_then(|f| f.text()) == Some(url)
                    });
                    let id = "Extension_EXT_SubExtension_Invalid";
                    ok &= rule!(m, "invalid", at(), known, id, url, profile.versioned_url());
                }
            } else if is_special(url) {
                found = special_definition(url);
            } else if !urls::is_build_extension(url) {
                let (accepted, known) = self.is_accepted_extension(url);
                if rule!(m, "structure", (el, path), accepted, "Extension_EXT_Unknown_NotHere", url) {
                    hint!(m, "structure", (el, path), known, "Extension_EXT_Unknown", url);
                } else {
                    ok = false;
                }
            }
        }
        let Some(sd) = found else { return Ok(ok) };
        let same = definition.is_modifier == is_modifier;
        let id = if is_modifier { "Extension_EXT_Modifier_MismatchY" } else { "Extension_EXT_Modifier_MismatchN" };
        ok &= rule!(m, "structure", at(), same, id);
        ok &= self.check_extension_context(visit, m, &sd, is_modifier)?;
        self.check_definition_status(m, el, path, &sd, &msg!("MSG_DEPENDS_ON_EXTENSION"))?;
        let Some(root) = sd.snapshot.first() else {
            // Java makes a snapshot for each use of an extension for another version, and says why it cannot. For others it
            // has noted that in the log, and goes on with an empty one.
            let why = sd.generated.as_ref().filter(|_| self.context.xver().matches(url)).and_then(|g| g.error.clone());
            return Err(match why {
                Some(why) => why.into(),
                None if self.context.has_empty_element(&sd) => {
                    null_result("String.startsWith(String)", "org.hl7.fhir.model.core.ElementDefinition.getPath()")
                }
                None => "Index 0 out of bounds for length 0".to_string().into(),
            });
        };
        let id = if is_modifier { "Extension_EXT_Modifier_Y" } else { "Extension_EXT_Modifier_N" };
        ok &= rule!(m, "structure", at(), root.is_modifier == is_modifier, id, url);
        ok &= self.check_extension_type(m, el, path, &sd, url);
        let nested = Visit {
            el: el.clone(),
            path: stack.clone(),
            type_name: Some("Extension".into()),
            in_concept: false,
            check_display: true,
            extension: Some(url.to_string()),
            ..visit.clone()
        };
        Ok(self.validate_element(&nested, m, &sd, root)? && ok)
    }

    /// Whether an extension without a definition is accepted, and whether its publisher is known.
    fn is_accepted_extension(&self, url: &str) -> (bool, bool) {
        let is_example = url.contains("example.org") || url.contains("acme.com");
        let known = (self.settings.allow_examples && is_example)
            || url.contains("nema.org")
            || url.starts_with("http://hl7.org/fhir/tools/StructureDefinition/")
            || url == "http://hl7.org/fhir/StructureDefinition/structuredefinition-expression"
            || self.settings.extension_domains.iter().any(|d| url.starts_with(d));
        let accepted = known || self.settings.any_extensions_allowed;
        (accepted, known || url == "http://hl7.org/fhir/StructureDefinition/codesystem-properties-mode")
    }

    /// An extension that stands for an element of another version. Reports one that cannot exist.
    fn cross_version_extension(
        &self,
        m: &mut Messages,
        el: &El,
        path: &str,
        url: &str,
        errored: &mut bool,
    ) -> Option<Structure> {
        let xver = self.context.xver();
        if !xver.matches(url) {
            return None;
        }
        let (version, element) = (&url[20..23], &url[54..]);
        let status = xver.status(url);
        let (id, arg) = match status {
            Status::Valid => return self.find_profile(url, None),
            Status::BadVersion => ("Extension_EXT_Version_Invalid", version),
            Status::Unknown => ("Extension_EXT_Version_InvalidId", element),
            Status::Invalid => ("Extension_EXT_Version_NoChange", element),
            Status::NotAllowed => ("EXTENSION_EXT_VERSION_NOTALLOWED", element),
        };
        *errored = true;
        rule!(m, "invalid", (el, path), false, id, url, arg);
        None
    }

    /// The URL of an extension should not have a version.
    fn check_versioned_url(
        &self,
        m: &mut Messages,
        el: &El,
        path: &str,
        url: &str,
        found: &mut Option<Structure>,
    ) -> bool {
        let at = (el, path);
        match found {
            None => {
                *found = is_absolute_url(url).then(|| self.extension_definition(url)).flatten();
                if found.is_some() {
                    return rule!(m, "invalid", at, false, "EXT_VER_URL_IGNORE");
                }
                warning!(m, "invalid", at, false, "EXT_VER_URL_NO_MATCH");
                true
            }
            Some(sd) if sd.url == url => {
                warning!(m, "invalid", at, false, "EXT_VER_URL_MISLEADING");
                true
            }
            Some(sd) if sd.versioned_url() == url => rule!(m, "invalid", at, false, "EXT_VER_URL_NOT_ALLOWED"),
            Some(sd) => rule!(m, "invalid", at, false, "EXT_VER_URL_REVERSION", sd.version.as_deref()),
        }
    }

    /// Checks the type of the value against those that the definition allows.
    fn check_extension_type(&self, m: &mut Messages, el: &El, path: &str, sd: &Structure, url: &str) -> bool {
        let value = sd.snapshot.iter().find(|e| e.path.starts_with("Extension.value"));
        let mut types: Vec<String> = Vec::new();
        for t in value.filter(|v| !v.prohibited()).iter().flat_map(|v| &v.types) {
            if !types.contains(&t.code) {
                types.push(t.code.clone());
            }
        }
        if sd.url == FHIR_TYPE {
            types.extend(["uri", "url"].into_iter().filter(|t| !types.iter().any(|x| x == t)).map(String::from).collect::<Vec<_>>());
        }
        let actual = el.all_children().find_map(|c| {
            let name = c.name.strip_prefix("value")?;
            let primitive = uncapitalize(name);
            Some(if self.context.is_primitive(&primitive) { primitive } else { name.to_string() })
        });
        let at = (el, path);
        match actual {
            Some(t) => {
                let fits = types.contains(&t);
                let list = java_list(&hash_order(types));
                rule!(m, "structure", at, fits, "Extension_EXT_Type", url, list, t)
            }
            None if el.children_named("extension").is_empty() => {
                rule!(m, "structure", at, types.is_empty(), "Extension_EXT_Simple_ABSENT", url)
            }
            None if value.is_some_and(|v| v.min() > 0) => {
                rule!(m, "structure", at, types.is_empty(), "Extension_EXT_Simple_WRONG", url)
            }
            None => true,
        }
    }

    /// Checks that an extension is used where its definition allows it.
    fn check_extension_context(
        &self,
        visit: &Visit,
        m: &mut Messages,
        sd: &Structure,
        is_modifier: bool,
    ) -> Result<bool> {
        let stack = &visit.path;
        let on_id = |d: &Definition| d.base_path.as_deref() == Some("Resource.id");
        if stack.definition.as_ref().is_some_and(on_id) {
            return Ok(rule!(m, "business-rule", stack, false, "FHIR_RESOURCE_ID_CANT_BE_EXTENDED", &sd.url));
        }
        let mut paths = BTreeSet::from([without_indexes(&within_target(&stack.literal()))]);
        for p in stack.logical() {
            let p = without_indexes(&p);
            if matches!(p.as_str(), "ElementDefinition.example.value" | "ElementDefinition.pattern" | "ElementDefinition.fixed") {
                return Ok(true);
            }
            paths.insert(p);
        }
        let mut place = Place {
            resource: &visit.resource,
            container: &visit.el,
            stack,
            paths: paths.into_iter().collect(),
        };
        let fhir_version = visit.resource.property.structure.fhir_version.clone().unwrap_or_default();
        let at = || (&visit.el, stack.literal());
        if let Some(v) = Versions::of(&sd.source) {
            let known = (release_name(&fhir_version), fhir_version.as_str());
            for (limit, id) in [(v.start, "EXTENSION_FHIR_VERSION_EARLIEST"), (v.end, "EXTENSION_FHIR_VERSION_LATEST")] {
                let Some(limit) = limit else { continue };
                let is_start = Some(limit) == v.start && id.ends_with("EARLIEST");
                let single = Versions { start: is_start.then_some(limit), end: (!is_start).then_some(limit) };
                let fits = single.includes(&fhir_version);
                rule!(m, "business-rule", at(), fits, id, &sd.url, release_name(limit), limit, known.0, known.1);
            }
        }
        let mut tried: Vec<String> = Vec::new();
        let mut is_versioned = false;
        let mut ok = false;
        for (kind, expression, source) in self.contexts_of(sd) {
            if ok {
                break;
            }
            if let Some(v) = Versions::of(&source) {
                is_versioned = true;
                if !v.includes(&fhir_version) {
                    continue;
                }
            }
            let has_text = !expression.is_empty() || source.str_at("expression").is_some();
            let shown = if has_text { &expression } else { NULL };
            match kind.as_str() {
                // Java leaves it to the validation of the definition to say that something is missing.
                "element" if !has_text => {}
                "element" => {
                    tried.push(format!("e:{expression}"));
                    ok = self.is_element_context(m, sd, &place, &expression, &fhir_version)?;
                }
                "extension" => {
                    tried.push(format!("x:{shown}"));
                    let holder = match stack.el.name.starts_with("value") {
                        true => stack.parent.as_ref().map(|p| p.el.clone()).filter(|e| e.fhir_type(&self.context) == "Extension"),
                        false => Some(stack.el.clone()),
                    };
                    let url = holder.and_then(|e| e.text("url"));
                    ok = url.as_deref() == Some(&expression);
                    place.paths.extend(url.filter(|_| !ok));
                }
                "fhirpath" => {
                    tried.push(format!("p:{shown}"));
                    let e = self.parse(&expression)?;
                    let host = super::host::ScopeHost { validator: self, scope: visit.scope };
                    let focus = Focus::new(visit.resource.item(), visit.resource.item(), visit.scope.root.item());
                    let found = self.engine.evaluate(&e, &focus, &host)?;
                    ok = found.items.iter().any(|i| i.is_same(&visit.el.item()));
                }
                "" => return Err(msg!("Unrecognised_extension_context_", "null").into()),
                other => return Err(msg!("Unrecognised_extension_context_", other).into()),
            }
        }
        let version = match &sd.version {
            Some(v) => format!(" v{v}"),
            None if tree::has(&sd.source, "version") => format!(" v{NULL}"),
            None => String::new(),
        };
        let name = format!("{}{version}", sd.url);
        // Definitions made for elements of other versions are only a guide.
        let other_version = (sd.package.is_none() && self.context.xver().matches(&sd.url)).then(|| &sd.url[20..23]);
        if !ok {
            let (tried, paths) = (tried.join(", "), java_list(&place.paths));
            let id = |plain: &'static str, modifier: &'static str| if is_modifier { modifier } else { plain };
            if other_version.is_some() {
                let id = id("EXTENSION_EXTP_CONTEXT_WRONG_XVER", "EXTENSION_EXTM_CONTEXT_WRONG_XVER");
                warning!(m, "structure", at(), false, id, name, tried, paths, other_version);
            } else if is_versioned {
                let id = id("Extension_EXTP_Context_Wrong_VER", "Extension_EXTM_Context_Wrong_VER");
                rule!(m, "structure", at(), false, id, name, tried, paths, None::<&str>, fhir_version);
            } else {
                let id = id("Extension_EXTP_Context_Wrong", "Extension_EXTM_Context_Wrong");
                rule!(m, "structure", at(), false, id, name, tried, paths, None::<&str>);
            }
            return Ok(false);
        }
        for invariant in &sd.context_invariants {
            let e = self.parse(invariant)?;
            let host = super::host::ScopeHost { validator: self, scope: visit.scope };
            let focus = Focus::new(visit.el.item(), visit.resource.item(), visit.scope.root.item());
            if self.engine.evaluate_to_bool(&e, &focus, &host)?.0 {
                continue;
            }
            if other_version.is_some() {
                warning!(m, "structure", at(), false, "Profile_EXT_Not_Here", name, invariant);
                return Ok(true);
            }
            return Ok(rule!(m, "structure", at(), false, "Profile_EXT_Not_Here", name, invariant));
        }
        Ok(true)
    }

    /// The contexts of an extension that is being used, as kind, expression and definition.
    fn contexts_of(&self, sd: &Structure) -> Vec<(String, String, Node)> {
        *self.state.borrow_mut().corrected.entry(sd.versioned_url()).or_default() += 1;
        self.contexts_so_far(sd)
    }

    /// The contexts of an extension. Some were published with wrong ones, which Java corrects in the definition
    /// itself when the extension is first used, and so only for what comes after that. With several files Java
    /// goes on with the corrected definitions; here every file starts afresh.
    pub(super) fn contexts_so_far(&self, sd: &Structure) -> Vec<(String, String, Node)> {
        let mut list: Vec<(String, String, Node)> =
            sd.context.iter().map(|c| (c.kind.clone(), c.expression.clone(), c.source.clone())).collect();
        let uses = self.state.borrow().corrected.get(&sd.versioned_url()).copied().unwrap_or_default();
        if uses == 0 {
            return list;
        }
        let mut correct = |expression: &str| {
            if let Some(first) = list.first_mut() {
                first.1 = expression.to_string();
            }
        };
        let is_old = !super::is_version_from(&self.context.version, 5)
            && !self.context.version.starts_with("4.6");
        match sd.url.strip_prefix(FHIR_SD) {
            Some("structuredefinition-fhir-type") => correct("ElementDefinition.type"),
            Some("structuredefinition-normative-version") => correct("Element"),
            Some("capabilitystatement-expectation" | "capabilitystatement-prohibited") if is_old => correct("Element"),
            Some("regex") => {
                let correction = ("element".into(), "ElementDefinition.type".into(), tree::object());
                list.extend(std::iter::repeat_n(correction, uses));
            }
            _ => {}
        }
        list
    }

    fn is_element_context(
        &self,
        m: &mut Messages,
        sd: &Structure,
        place: &Place,
        expression: &str,
        fhir_version: &str,
    ) -> Result<bool> {
        let (profile, name) = match expression.split_once('#') {
            Some((url, name)) => (Some(url), name),
            None => (None, expression),
        };
        let is_canonical = || {
            let names = canonical::extended_names(fhir_version);
            place.paths.iter().any(|p| names.contains(&p.as_str()))
        };
        if matches!(name, "Element" | "Any" | "Base")
            || (name == "Resource" && place.container.is_resource(&self.context))
            || (name == "CanonicalResource" && is_canonical())
            || (profile.is_none() && self.is_named(&place.paths, name))
        {
            return Ok(true);
        }
        if !self.conforms_to_context(m, sd, place, expression, profile)? {
            return Ok(false);
        }
        // The element can be defined by something the actual type is based on.
        Ok(place.paths.iter().any(|p| {
            let (type_name, rest) = p.find('.').map_or((p.as_str(), ""), |i| p.split_at(i));
            p == name
                || self.fetch_type(type_name).is_some_and(|sd| {
                    self.lineage(sd).any(|sd| format!("{}{rest}", sd.type_name) == name)
                })
        }))
    }

    /// Whether one of the paths is that of the named element.
    fn is_named(&self, paths: &[String], name: &str) -> bool {
        let wanted: Vec<&str> = name.split('.').collect();
        paths.iter().any(|path| {
            if path == name {
                return true;
            }
            let parts: Vec<&str> = path.split('.').collect();
            let (mut i, mut j) = (0, 0);
            while i < parts.len() && j < wanted.len() {
                if parts[i] != wanted[j] {
                    let is_choice = wanted[j].strip_suffix("[x]") == Some(parts[i])
                        && parts.get(i + 1).is_some_and(|p| p.starts_with("ofType("));
                    if !is_choice {
                        return false;
                    }
                    i += 1;
                }
                i += 1;
                j += 1;
            }
            if i == parts.len() && j == wanted.len() {
                return true;
            }
            // An element that refers to itself can be nested to any depth.
            let sd = self.fetch_type(wanted[0]);
            let element = sd.and_then(|sd| sd.snapshot.iter().find(|e| e.path == name).cloned());
            element.is_some_and(|e| {
                e.content_reference.is_some() && parts.iter().skip(wanted.len()).all(|p| *p == e.tail())
            })
        })
    }

    fn conforms_to_context(
        &self,
        m: &mut Messages,
        sd: &Structure,
        place: &Place,
        expression: &str,
        profile: Option<&str>,
    ) -> Result<bool> {
        let name = place.resource.fhir_type(&self.context);
        let Some(url) = profile.filter(|p| *p != format!("{FHIR_SD}{name}")) else { return Ok(true) };
        let at = (place.container, place.stack.literal());
        let found = self.find_profile(url, Some(sd));
        let id = "EXTENSION_CONTEXT_UNABLE_TO_FIND_PROFILE";
        rule!(m, "unknown", at.clone(), found.is_some(), id, &sd.url, expression);
        let Some(found) = found else { return Ok(false) };
        if found.type_name != name {
            let id = "EXTENSION_CONTEXT_UNABLE_TO_CHECK_PROFILE";
            warning!(m, "unknown", at, false, id, &sd.url, expression, url);
            return Ok(true);
        }
        let resource = place.resource;
        let scope = super::scope::Scope::new(resource.clone());
        let path = Path::new(&self.context, resource.clone(), self.settings.language.clone());
        let mut own = self.messages();
        let rule = super::settings::IdRule::Optional;
        self.validate_resource(scope, &mut own, resource, Some(found), rule, &path, false, false)?;
        Ok(!own.has_errors())
    }

    /// Mentions once that a definition is deprecated, withdrawn or retired.
    pub(super) fn check_definition_status(
        &self,
        m: &mut Messages,
        el: &El,
        path: &str,
        sd: &Structure,
        what: &str,
    ) -> Result<()> {
        let url = sd.versioned_url();
        let standard = extension_text(&sd.source, &[STANDARDS_STATUS]).map_or(Ok(None), StandardsStatus::of);
        let standard = standard.map_err(Failure::Exception)?;
        let (state, id) = match (standard, sd.status.as_deref()) {
            (Some(StandardsStatus::Deprecated), _) => ("DEPRECATED", "MSG_DEPENDS_ON_DEPRECATED"),
            (Some(StandardsStatus::Withdrawn), _) => ("WITHDRAWN", "MSG_DEPENDS_ON_WITHDRAWN"),
            (_, Some("retired")) => ("RETIRED", "MSG_DEPENDS_ON_RETIRED"),
            _ => return Ok(()),
        };
        if !self.state.borrow_mut().mentioned.insert(format!("{url}:{state}")) {
            return Ok(());
        }
        let note = extension(&sd.source, &[STANDARDS_STATUS])
            .and_then(|e| tree::choice(e, "value"))
            .and_then(|v| tree::extension_text(v.extra?, STATUS_REASON));
        match note.filter(|n| state == "DEPRECATED" && !n.is_empty()) {
            Some(note) => {
                let note = super::markdown::plain_text(note);
                hint!(m, "business-rule", (el, path), false, "MSG_DEPENDS_ON_DEPRECATED_NOTE", what, url, note);
            }
            None => {
                hint!(m, "business-rule", (el, path), false, id, what, url, None::<&str>);
            }
        }
        Ok(())
    }
}
