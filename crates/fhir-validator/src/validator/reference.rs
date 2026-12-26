//! Checking references: whether they can be resolved, and what they point to.

use super::advisor::{Destination, ReferencePolicy};
use super::bundle::type_list;
use super::children::slicing_hint;
use super::node::El;
use super::path::Path;
use super::report::{Messages, Place};
use super::scope::Scope;
use super::settings::IdRule;
use super::text::{is_absolute, is_absolute_url, is_valid_id, java_list};
use super::{Definition, Failure, Result, Structure, Validator};
use crate::definitions::{type_url, TypeRef, FHIR_SD, NULL};
use crate::element::Special;
use crate::fhirpath::text::is_whitespace;
use crate::message::{Reason, ValidationMessage};
use crate::{hint, msg, rule, tree, warning};
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;

/// A resource that a reference was resolved to.
pub struct Resolved {
    /// The resource that contains the target, or the target itself.
    pub resource: El,
    pub focus: El,
    pub is_external: bool,
    pub path: Rc<Path>,
}

/// Whether a list has a profile, perhaps with a version.
fn names_profile(list: &[String], url: &str) -> bool {
    list.iter().any(|p| p.strip_prefix(url).is_some_and(|rest| rest.is_empty() || rest.starts_with('|')))
}

/// The profiles that a target can have, for a message: without those that have no value.
fn sorted_targets(t: &TypeRef) -> Vec<&str> {
    let mut targets: Vec<&str> = t.target_profiles.iter().map(String::as_str).filter(|p| *p != NULL).collect();
    targets.sort();
    targets
}

/// Whether any profile allows any type of resource.
fn allows_all(t: &TypeRef) -> bool {
    t.target_profiles.is_empty() || names_profile(&t.target_profiles, &format!("{FHIR_SD}Resource"))
}

impl Validator {
    #[allow(clippy::too_many_arguments)]
    // JAVA-BUG(versioning-of-a-reference): `versioning` of the type is not looked at.
    pub(super) fn check_reference(
        &self,
        scope: &Scope,
        m: &mut Messages,
        path: &str,
        el: &El,
        profile: &Structure,
        definition: &Definition,
        stack: &Rc<Path>,
    ) -> Result<bool> {
        let at = || (el, path);
        let reference = el.text("reference").filter(|r| !r.is_empty());
        let Some(reference) = reference else {
            let identifier = el.child("identifier");
            let has = |name: &str| identifier.as_ref().and_then(|i| i.text(name)).is_some_and(|v| !v.is_empty());
            // JAVA-BUG(reference-with-a-reason): right would be to say nothing if the reference has an extension.
            if !path.contains("element.pattern") && !has("system") && !has("value") {
                let display = el.text("display").is_some_and(|d| !d.is_empty());
                warning!(m, "structure", at(), display, "Reference_REF_NoDisplay");
            }
            return Ok(true);
        };
        let reference = reference.as_str();
        if reference == "http://tools.ietf.org/html/bcp47" {
            return Ok(true);
        }
        let is_word = !reference.chars().any(|c| c.is_ascii() && is_whitespace(c));
        let mut ok = rule!(m, "invalid", at(), is_word, "REFERENCE_REF_INVALID_REF", reference);
        if is_word {
            let suspicious = self.is_suspicious(reference);
            warning!(m, "structure", at(), !suspicious, "REFERENCE_REF_SUSPICIOUS", reference);
        }
        let mut found = self.resolve_locally(scope, m, reference, stack, path, Some(el), &mut ok);
        let destination = if let Some(id) = reference.strip_prefix('#') {
            self.note_internal_reference(&scope.resource, id);
            Destination::Contained
        } else if found.is_some() {
            Destination::Internal
        } else {
            Destination::External
        };
        let query_type = reference.split_once('?').map(|(t, _)| t).filter(|t| self.context.is_resource_name(t));
        let policy = match destination {
            Destination::External => self.advisor().reference_policy(path, reference, destination),
            _ => ReferencePolicy::CheckValid,
        };
        if query_type.is_some() {
            let valid = self.is_search_url(reference);
            ok &= rule!(m, "invalid", at(), valid, "REFERENCE_REF_QUERY_INVALID", reference);
            let in_transaction = self.in_transaction(scope);
            ok &= rule!(m, "invalid", at(), in_transaction, "REFERENCE_REF_QUERY_NOT_TRANSACTION", reference);
        } else if policy.checks_existence() {
            if found.is_none() && destination != Destination::Contained {
                found = self.resolve_externally(m, reference, at().into(), path)?;
            }
            let is_example = reference.contains("example.org") || reference.contains("acme.com");
            let accepted = (self.settings.allow_examples && is_example)
                || found.is_some()
                || policy == ReferencePolicy::CheckTypeIfExists;
            ok &= rule!(m, "structure", at(), accepted, "Reference_REF_CantResolve", reference);
        }
        let type_name = match (&found, query_type) {
            (Some(f), _) => Some(f.focus.fhir_type(&self.context)),
            (None, Some(t)) => Some(t.to_string()),
            _ => self.type_in_url(reference),
        };
        let declared = definition.types.iter().find(|t| t.raw_code == "Reference");
        let Some(declared) = declared else {
            return Err(String::from("Cannot invoke \"TypeRefComponent.hasTargetProfile(String)\" because \"type\" is null").into());
        };
        // JAVA-BUG(type-of-a-logical-reference): a reference without `reference` does not come here.
        if let Some(stated) = el.text("type").filter(|t| !t.is_empty()) {
            ok &= self.check_stated_type(m, el, path, profile, declared, &stated, type_name.as_deref())?;
        }
        if let (Some(f), true) = (&found, policy.checks_type()) {
            ok &= self.check_target(scope, m, el, path, profile, declared, reference, f, policy, type_name.as_deref())?;
            if !declared.aggregation.is_empty() && !self.settings.no_aggregation_checks {
                ok &= self.check_aggregation(m, el, path, declared, destination, stack);
            }
        }
        if found.is_none() {
            let allowed = declared.aggregation.is_empty() || declared.aggregation.iter().any(|a| a == "referenced");
            ok &= rule!(m, "required", path, allowed, "Reference_REF_NotFound_Bundle", reference);
            if let (Some(t), true) = (&type_name, self.settings.assume_valid_rest_references) {
                ok &= self.check_assumed_type(m, el, path, profile, declared, reference, t)?;
            }
        }
        Ok(ok)
    }

    /// Whether a relative reference does not look like one to a RESTful server.
    fn is_suspicious(&self, reference: &str) -> bool {
        if !self.settings.assume_valid_rest_references
            || is_absolute_url(reference)
            || reference.starts_with('#')
        {
            return false;
        }
        match crate::terminology::java::split(reference, '/').as_slice() {
            [t, id] | [t, id, "_history", _] if !(self.context.is_resource_name(t) && is_valid_id(id)) => true,
            [_, _] => false,
            [_, _, "_history", version] => !is_valid_id(version),
            _ => true,
        }
    }

    fn in_transaction(&self, scope: &Scope) -> bool {
        let places = [scope.grouping.as_ref(), Some(&scope.root), Some(&scope.resource)];
        let bundle = places.into_iter().flatten().find(|e| self.is_bundle(e));
        bundle.is_some_and(|b| b.text("type").as_deref() == Some("transaction"))
    }

    fn resolve_externally(
        &self,
        m: &mut Messages,
        reference: &str,
        at: Place,
        path: &str,
    ) -> Result<Option<Resolved>> {
        if self.fetcher.is_none() {
            return Err(msg!("Resource_resolution_services_not_provided").into());
        }
        let fetched = self.fetch(reference);
        let class = match &fetched {
            Err(Failure::Thrown(class, _)) => class,
            _ => "org.hl7.fhir.exceptions.FHIRException",
        };
        let el = match self.caught(fetched) {
            Ok(el) => el,
            Err(e) => {
                hint!(m, "informational", at, false, "REFERENCE_RESOLUTION_FAILED", reference, class, e);
                None
            }
        };
        Ok(el.map(|el| Resolved {
            path: Path::resolved(el.clone(), path, self.settings.language.clone()),
            resource: el.clone(),
            focus: el,
            is_external: true,
        }))
    }

    /// The type a reference states against what the profile allows and what the reference is to.
    #[allow(clippy::too_many_arguments)]
    fn check_stated_type(
        &self,
        m: &mut Messages,
        el: &El,
        path: &str,
        profile: &Structure,
        declared: &TypeRef,
        stated: &str,
        actual: Option<&str>,
    ) -> Result<bool> {
        let mut ok = true;
        let url = if is_absolute(stated) { stated.to_string() } else { format!("{FHIR_SD}{stated}") };
        // Java looks at the list as it is here, also if nothing in it has a value. Not every version drops an empty text.
        let listed = tree::primitives(&declared.source, "targetProfile");
        let hollow: Vec<String> = listed.iter().map(|p| p.text().unwrap_or(NULL).to_string()).collect();
        let allowed = if declared.target_profiles.is_empty() { &hollow } else { &declared.target_profiles };
        let allows_all = allowed.is_empty() || names_profile(allowed, &format!("{FHIR_SD}Resource"));
        if !names_profile(allowed, &url) && !allows_all {
            let mut matches = false;
            for target in allowed {
                let sd = self.resolve_profile(profile, declared, target)?;
                let id = "Reference_REF_CantResolveProfile";
                ok &= rule!(m, "not-found", (el, path), sd.is_some(), id, target);
                if sd.is_some_and(|sd| format!("{FHIR_SD}{}", sd.type_name) == url) {
                    matches = true;
                    break;
                }
            }
            let targets: Vec<String> = allowed.iter().map(|t| format!("CanonicalType[{t}]")).collect();
            let id = "Reference_REF_WrongTarget";
            ok &= rule!(m, "structure", (el, path), matches, id, stated, java_list(&targets));
        }
        let same = actual.is_none_or(|a| a == stated);
        Ok(ok & rule!(m, "structure", (el, path), same, "Reference_REF_BadTargetType", stated, actual))
    }

    /// Checks the target of a reference against the profiles that the definition allows.
    #[allow(clippy::too_many_arguments)]
    fn check_target(
        &self,
        scope: &Scope,
        m: &mut Messages,
        el: &El,
        path: &str,
        profile: &Structure,
        declared: &TypeRef,
        reference: &str,
        found: &Resolved,
        policy: ReferencePolicy,
        type_name: Option<&str>,
    ) -> Result<bool> {
        let at = || (el, path);
        if !warning!(m, "structure", at(), type_name.is_some(), "Reference_REF_NoType") || allows_all(declared) {
            return Ok(true);
        }
        let type_name = type_name.unwrap_or_default();
        let mut ok = true;
        let mut types: Vec<String> = Vec::new();
        let mut profiles: Vec<Structure> = Vec::new();
        for target in &declared.target_profiles {
            let sd = self.resolve_profile(profile, declared, target)?;
            ok &= rule!(m, "structure", at(), sd.is_some(), "Reference_REF_CantResolveProfile", target);
            if let Some(sd) = sd {
                if !types.contains(&sd.type_name) {
                    types.push(sd.type_name.clone());
                }
                if sd.type_name == type_name {
                    profiles.push(sd);
                }
            }
        }
        if policy != ReferencePolicy::CheckValid {
            let targets = sorted_targets(declared);
            let id = "Reference_REF_CantMatchType";
            // Java means to put a semicolon between them, but puts it before a list.
            let choices = format!("; [{}]", targets.join(", "));
            ok &= rule!(m, "structure", at(), !profiles.is_empty(), id, reference, choices);
        } else {
            ok &= self.check_target_profiles(scope, m, el, path, declared, reference, found, &profiles)?;
        }
        let id = "Reference_REF_BadTargetType";
        let matches = !profiles.is_empty();
        ok &= rule!(m, "structure", at(), matches, id, type_name, type_list(types));
        Ok(ok)
    }

    #[allow(clippy::too_many_arguments)]
    fn check_target_profiles(
        &self,
        scope: &Scope,
        m: &mut Messages,
        el: &El,
        path: &str,
        declared: &TypeRef,
        reference: &str,
        found: &Resolved,
        profiles: &[Structure],
    ) -> Result<bool> {
        type Outcome = (Structure, Vec<ValidationMessage>);
        let (mut good, mut bad): (Vec<Outcome>, Vec<Outcome>) = (Vec::new(), Vec::new());
        let mut good_count = 0;
        for p in profiles {
            let mut own = m.fork();
            let nested = scope.for_reference(p.clone(), found.resource.clone(), found.is_external);
            self.note_resource(&nested);
            found.path.reset_ids();
            let rule = IdRule::Optional;
            self.validate_resource(nested, &mut own, &found.focus, Some(p.clone()), rule, &found.path, true, false)?;
            let is_bad = own.has_errors();
            good_count += usize::from(!is_bad);
            let list = if is_bad { &mut bad } else { &mut good };
            // JAVA-BUG(target-profile-named-twice): a profile that is named twice counts as two. Right would be one.
            list.retain(|(sd, _)| !Arc::ptr_eq(sd, p));
            list.push((p.clone(), own.list.into_vec()));
        }
        let at = || (el, path);
        let show = self.settings.show_messages_from_references;
        // JAVA-BUG(messages-about-a-target): every message about the target counts as a fault of the reference, also a warning.
        // Right would be that only an error does.
        let add = |m: &mut Messages, messages: Vec<ValidationMessage>| {
            let before = m.list.len();
            m.add_new(messages);
            m.list.len() == before
        };
        let mut ok = true;
        let explain = |m: &mut Messages, bad: Vec<Outcome>| {
            for (sd, messages) in bad {
                let text = msg!("Details_for__matching_against_Profile_", reference, sd.versioned_url());
                slicing_hint(m, "structure", (el, path).into(), false, text, messages.into(), Reason::Messages);
            }
        };
        match good_count {
            1 if show => ok &= add(m, good.remove(0).1),
            1 => {}
            0 => {
                let targets = sorted_targets(declared);
                let id = "Reference_REF_CantMatchChoice";
                // JAVA-BUG(target-that-is-no-vital-sign): the profiles of the specification begin like this too. Right
                // would be to ask whether it is the definition of a type.
                let is_core = |sd: &Structure| sd.url.starts_with(FHIR_SD);
                let quiet = if show { profiles.len() == 1 } else { profiles.iter().all(is_core) };
                ok &= rule!(m, "structure", at(), quiet, id, reference, targets.join(", "));
                if show {
                    for (_, messages) in bad {
                        ok &= add(m, messages);
                    }
                } else {
                    explain(m, bad);
                }
            }
            _ => {
                let mut names: Vec<&Structure> = good.iter().map(|(sd, _)| sd).collect();
                names.sort_by(|a, b| a.url.cmp(&b.url));
                let names: Vec<String> = names.iter().map(|sd| sd.versioned_url()).collect();
                // JAVA-BUG(profile-and-its-parent-as-targets): right would be to say this only if none of the profiles
                // is derived from another one, or not at all.
                let id = "Reference_REF_MultipleMatches";
                warning!(m, "structure", at(), false, id, reference, names.join(", "));
                if show {
                    for (_, messages) in good {
                        ok &= add(m, messages);
                    }
                } else {
                    explain(m, bad);
                }
            }
        }
        Ok(ok)
    }

    fn check_aggregation(
        &self,
        m: &mut Messages,
        el: &El,
        path: &str,
        declared: &TypeRef,
        destination: Destination,
        stack: &Path,
    ) -> bool {
        let mut ok = false;
        for mode in &declared.aggregation {
            ok |= match mode.as_str() {
                "contained" => destination == Destination::Contained,
                "bundled" => {
                    let outside = self.settings.enforce_aggregation_outside_bundles.unwrap_or(!self.is_r5_plus());
                    !(stack.in_bundle() || outside) || destination == Destination::Internal
                }
                "referenced" => destination != Destination::Contained,
                _ => false,
            };
        }
        let modes = declared.aggregation.iter().filter(|m| *m != NULL).cloned().collect::<Vec<_>>().join(", ");
        rule!(m, "structure", (el, path), ok, "Reference_REF_Aggregation", destination.code(), modes)
    }

    /// Checks the type in the URL of a reference that cannot be resolved.
    #[allow(clippy::too_many_arguments)]
    fn check_assumed_type(
        &self,
        m: &mut Messages,
        el: &El,
        path: &str,
        profile: &Structure,
        declared: &TypeRef,
        reference: &str,
        type_name: &str,
    ) -> Result<bool> {
        let targets = self.all_profiles(declared, &declared.target_profiles, profile)?;
        let mut types: Vec<String> = Vec::new();
        for sd in targets {
            if !types.contains(&sd.type_name) {
                types.push(sd.type_name.clone());
            }
        }
        let actual = self.find_profile(&type_url(type_name), Some(profile));
        let mut ok = types.is_empty();
        if !ok {
            for sd in actual.into_iter().flat_map(|sd| self.lineage(sd)) {
                ok |= types.contains(&sd?.type_name);
            }
        }
        Ok(rule!(m, "structure", (el, path), ok, "Reference_REF_BadTargetType2", type_name, reference, type_list(types)))
    }

    /// Finds a profile, which can be contained in the one that refers to it.
    fn resolve_profile(&self, profile: &Structure, declared: &TypeRef, url: &str) -> Result<Option<Structure>> {
        match url.strip_prefix('#') {
            None => Ok(self.find_profile(url, declared.source_for(url, profile)?)),
            Some(id) => {
                let contained = profile.source.list("contained").iter();
                let found = contained.filter(|c| c.str_at("id") == Some(id))
                    .find(|c| c.str_at("resourceType") == Some("StructureDefinition"));
                Ok(found.map(|c| std::sync::Arc::new(crate::definitions::StructureDefinition::read(c.clone(), None))))
            }
        }
    }

    /// The resource type in a RESTful URL, by its position.
    fn type_in_url(&self, url: &str) -> Option<String> {
        let parts = crate::terminology::java::split(url, '/');
        let n = parts.len();
        let name = match n {
            // `reference-of-slashes` in docs/adjudications.json: Java ends at a text of slashes only, which has no parts.
            0 | 1 => return None,
            2 => parts[0],
            _ if parts[n - 2] == "_history" && n >= 4 => parts[n - 4],
            _ => parts[n - 2],
        };
        // JAVA-BUG(type-in-an-address): there are also definitions of `id` and `code`. Right would be to ask for a type
        // of resource.
        let known = !name.is_empty() && self.context.fetch_structure(&format!("{FHIR_SD}{name}"), None).is_some();
        known.then(|| name.to_string())
    }

    /// Finds the target of a reference in the content: a contained resource, or one in the same
    /// bundle or parameters.
    #[allow(clippy::too_many_arguments)]
    pub fn resolve_locally(
        &self,
        scope: &Scope,
        m: &mut Messages,
        reference: &str,
        stack: &Rc<Path>,
        path: &str,
        source: Option<&El>,
        ok: &mut bool,
    ) -> Option<Resolved> {
        if reference == "#/" {
            return self.resolve_signed_bundle(source?);
        }
        if let Some(id) = reference.strip_prefix('#') {
            return self.resolve_contained(id, stack);
        }
        let language = || self.settings.language.clone();
        let local = |path: Rc<Path>, comment: bool| {
            let el = path.el.clone();
            if comment {
                path.comment(&el.fhir_type(&self.context), el.id_text().as_deref());
            }
            Some(Resolved { resource: el.clone(), focus: el, is_external: false, path })
        };
        let mut full_url: Option<String> = None;
        let start = stack.el.clone();
        for focus in std::iter::once(start.clone()).chain(start.ancestors()) {
            let entry = focus.parent().filter(|p| p.name == "entry" && self.is_entry(&focus));
            if let (Some(entry), None) = (entry, &full_url) {
                full_url = entry.text("fullUrl");
                let code = entry.parent().and_then(|b| b.text("type"));
                // JAVA-BUG(entry-without-a-full-url): `transaction` and `batch` are missing here.
                let exempt = matches!(code.as_deref(), Some("batch-response" | "transaction-response"));
                let id = "Bundle_BUNDLE_Entry_NoFullUrl";
                *ok &= rule!(m, "required", (&entry, &entry.path), exempt || full_url.is_some(), id);
            }
            if self.is_bundle(&focus) {
                let code = focus.text("type");
                let found =
                    self.reference_in_bundle(m, &focus, reference, full_url.as_deref(), path, code.as_deref(), ok)?;
                return local(Path::new(&self.context, found.resource, language()), true);
            }
            if focus.special == Some(Special::Parameter) && focus.parent().is_some() {
                let parameters = std::iter::once(focus.clone())
                    .chain(focus.ancestors())
                    .find(|e| e.fhir_type(&self.context) == "Parameters");
                if let Some(found) = parameters.and_then(|p| self.find_in_parameters(&p, "parameter", reference, stack)) {
                    return local(found, true);
                }
            }
        }
        let bundle = scope.grouping.as_ref().filter(|g| self.is_bundle(g))?;
        let code = bundle.text("type");
        let entry = self.bundle_index(bundle).entry_of(source?)?;
        let full_url = entry.text("fullUrl");
        let found = self.reference_in_bundle(m, bundle, reference, full_url.as_deref(), path, code.as_deref(), ok)?;
        let root = Path::new(&self.context, scope.root.clone(), language());
        let entry = root.enter(&self.context, found.entry, Some(found.index));
        local(entry.enter(&self.context, found.resource, None), true)
    }

    /// In the Provenance of a signed bundle, `#/` is the bundle.
    fn resolve_signed_bundle(&self, source: &El) -> Option<Resolved> {
        let provenance = source.parent()?;
        let bundle = provenance.parent()?.parent()?;
        let applies = source.name == "target"
            && provenance.fhir_type(&self.context) == "Provenance"
            && self.is_entry(&provenance)
            && bundle.is_resource(&self.context)
            && self.is_bundle(&bundle);
        applies.then(|| Resolved {
            path: Path::resolved(bundle.clone(), &bundle.fhir_type(&self.context), self.settings.language.clone()),
            resource: bundle.clone(),
            focus: bundle,
            is_external: false,
        })
    }

    fn resolve_contained(&self, id: &str, stack: &Rc<Path>) -> Option<Resolved> {
        let mut was_contained = false;
        let mut focus = stack.el.clone();
        let mut path = stack.clone();
        loop {
            if focus.is_resource(&self.context) {
                if id.is_empty() && !focus.is_contained() && was_contained {
                    return Some(Resolved { resource: focus.clone(), focus, is_external: false, path });
                }
                was_contained |= focus.is_contained();
                let contained = self.contained_by_id(&focus);
                if let Some((i, target)) = contained.get(id).cloned() {
                    let path = path.enter(&self.context, target.clone(), Some(i));
                    path.comment(&target.fhir_type(&self.context), target.id_text().as_deref());
                    return Some(Resolved { resource: focus, focus: target, is_external: false, path });
                }
            }
            if matches!(focus.special, Some(Special::BundleEntry | Special::Parameter)) {
                return None; // contained resources are not visible from outside
            }
            focus = focus.parent()?;
            path = match &path.parent {
                Some(p) => p.clone(),
                None => {
                    let name = focus.fhir_type(&self.context);
                    Path::resolved(focus.clone(), &name, self.settings.language.clone())
                }
            };
        }
    }

    fn contained_by_id(&self, container: &El) -> Rc<HashMap<String, (usize, El)>> {
        if let Some(found) = self.state.borrow().contained.get(&container.key()) {
            return found.clone();
        }
        let mut by_id = HashMap::new();
        for (i, c) in container.children_named("contained").into_iter().enumerate() {
            if let Some(id) = c.id_text() {
                by_id.entry(id).or_insert((i, c));
            }
        }
        let by_id = Rc::new(by_id);
        self.state.borrow_mut().contained.insert(container.key(), by_id.clone());
        by_id
    }

    fn find_in_parameters(&self, holder: &El, name: &str, reference: &str, path: &Rc<Path>) -> Option<Rc<Path>> {
        for parameter in holder.children_named(name) {
            // JAVA-BUG(place-in-parameters): the parameters are not counted, so each has the place of the first. Right
            // would be the index of the parameter.
            let path = path.enter(&self.context, parameter.clone(), Some(0));
            if let Some(resource) = parameter.child("resource") {
                let id = resource.id_text().unwrap_or_else(|| "null".into());
                if format!("{}/{id}", resource.fhir_type(&self.context)) == reference {
                    return Some(path.enter(&self.context, resource, None));
                }
            }
            if let Some(found) = self.find_in_parameters(&parameter, "part", reference, &path) {
                return Some(found);
            }
        }
        None
    }
}
