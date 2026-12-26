//! Validating a resource against its type, the profiles it claims, and those that apply to it.

use crate::resolution::Rule;
use crate::tree::Choice;
use super::node::El;
use super::nulls::null_result;
use super::path::Path;
use super::report::Messages;
use super::scope::Scope;
use super::settings::{IdRule, Matchetypes};
use super::text::is_valid_id;
use super::{imposed, Result, Structure, Validator};
use crate::context::Resource;
use crate::definitions::{SdKind, StructureDefinition};
use crate::element::{Format, FHIR_NS};
use crate::{hint, rule, version, warning};
use std::collections::{BTreeSet, HashMap};
use std::rc::Rc;
use std::sync::Arc;

const ADDITIONAL_RESOURCE: &[&str] =
    &["http://hl7.org/fhir/tools/StructureDefinition/additional-resource"];
const MATCHETYPE: &str = "http://hl7.org/fhir/tools/StructureDefinition/matchetype";

impl Validator {
    /// Validates a resource against `profile`, or its own definition, and everything it implies.
    /// `for_reference` means the resource is checked as the target of a reference.
    #[allow(clippy::too_many_arguments)]
    pub fn validate_resource(
        &self,
        scope: Scope,
        m: &mut Messages,
        el: &El,
        profile: Option<Structure>,
        id: IdRule,
        path: &Rc<Path>,
        for_reference: bool,
        from_contained: bool,
    ) -> Result<bool> {
        if el.tree.is_unread(el.id) {
            return Ok(true);
        }
        let against = || profile.as_ref().unwrap_or(&el.property.structure).versioned_url();
        self.go_on_after(m, path, against, |m| {
            self.validate_whole(scope, m, el, profile.clone(), id, path, for_reference, from_contained)
        })
    }

    #[allow(clippy::too_many_arguments)]
    fn validate_whole(
        &self,
        mut scope: Scope,
        m: &mut Messages,
        el: &El,
        profile: Option<Structure>,
        mut id: IdRule,
        path: &Rc<Path>,
        for_reference: bool,
        from_contained: bool,
    ) -> Result<bool> {
        let (mut el, mut path) = (el.clone(), path.clone());
        let mut name = el.fhir_type(&self.context);
        let profile = profile.unwrap_or_else(|| el.property.structure.clone());
        if name == "Bundle" && !type_matches(&name, &profile) {
            // A document or message can be validated against the profile of its first resource.
            if let Some(first) = self.first_entry(&path) {
                let first_type = first.el.fhir_type(&self.context);
                // JAVA-BUG(only-the-first-entry): the Bundle and its other entries are not validated. Right would be to
                // do that too.
                if type_matches(&first_type, &profile) {
                    (el, name, id) = (first.el.clone(), first_type, IdRule::Optional);
                    path = first;
                }
            }
        }
        let mut ok = true;
        if el.property.structure.kind != SdKind::Logical {
            ok &= self.check_resource_id(m, &el, id, &path)?;
        }
        let extension = el.extension(MATCHETYPE);
        scope.matchetype = extension.as_ref().is_some_and(|e| {
            matches!(e.text("value").as_deref(), Some("partial" | "complete" | "true"))
        });
        let at = (&el, path.literal());
        ok &= match (extension.is_some(), self.settings.matchetypes) {
            (true, setting) => {
                rule!(m, "invalid", at, setting != Matchetypes::Disallowed, "RESOURCE_MATCHETYPE_DISALLOWED")
            }
            (false, setting) => {
                rule!(m, "invalid", at, setting != Matchetypes::Required, "RESOURCE_MATCHETYPE_REQUIRED")
            }
        };
        let named = is_name_of(&profile, &name, el.tree.format);
        let id = "Validation_VAL_Profile_WrongType";
        let versioned = profile.versioned_url();
        let wanted = profile.source.str_at("type");
        if rule!(m, "invalid", (&el, path.literal()), named, id, wanted, &name, versioned) {
            ok &= self.start(&scope, m, &el, &profile, &path, from_contained)?;
        } else {
            ok = false;
        }
        if !for_reference {
            ok &= self.check_contained_are_used(m, &el, &path);
        }
        Ok(ok)
    }

    fn check_resource_id(&self, m: &mut Messages, el: &El, rule: IdRule, path: &Rc<Path>) -> Result<bool> {
        let child = el.child("id");
        let at = (el, path.literal());
        let mut ok = match (rule, &child) {
            (IdRule::Required, None) => rule!(m, "invalid", at, false, "Resource_RES_ID_Missing"),
            (IdRule::Prohibited, Some(_)) => {
                rule!(m, "invalid", at, false, "Resource_RES_ID_Prohibited")
            }
            _ => true,
        };
        if let Some(c) = child {
            // In R3 the resource named Resource says nothing about a base.
            let of = "org.hl7.fhir.model.core.ElementDefinition$ElementDefinitionBaseComponent.getPath()";
            let base = c.property.definition.base_path.as_deref();
            if base.ok_or_else(|| null_result("String.equals(Object)", of))? != "Resource.id" {
                return Ok(ok);
            }
            let definition = c.property.definition.clone();
            let at = path.push(&self.context, c.clone(), None, Some(definition), None);
            let value = c.primitive_value();
            let length = value.as_deref().map_or(0, |v| v.encode_utf16().count());
            ok &= if length > 64 {
                rule!(m, "invalid", &at, false, "Resource_RES_ID_Malformed_Length", length)
            } else {
                let valid = value.as_deref().is_some_and(is_valid_id);
                rule!(m, "invalid", &at, valid, "Resource_RES_ID_Malformed_Chars", value)
            };
        }
        Ok(ok)
    }

    fn first_entry(&self, bundle: &Rc<Path>) -> Option<Rc<Path>> {
        let entry = bundle.el.children_named("entry").into_iter().next()?;
        let resource = entry.child("resource")?;
        let entry = bundle.enter(&self.context, entry, Some(0));
        let definition = resource.property.definition.clone();
        let type_root = self.fetch_type(&resource.fhir_type(&self.context))?.root_or_none()?.clone();
        Some(entry.push(&self.context, resource, None, Some(definition), Some(&type_root)))
    }

    /// The type that a profile constrains.
    fn specialization(&self, profile: &Structure) -> Result<Structure> {
        for sd in self.lineage(profile.clone()) {
            let sd = sd?;
            if !(sd.constraint && sd.base.is_some()) {
                return Ok(sd);
            }
        }
        Ok(profile.clone())
    }

    fn start(
        &self,
        scope: &Scope,
        m: &mut Messages,
        el: &El,
        profile: &Structure,
        path: &Rc<Path>,
        from_contained: bool,
    ) -> Result<bool> {
        let mut ok = !m.has_errors();
        ok &= self.check_additional_resource(m, el, &self.specialization(profile)?, path);
        if let Some(language) = el.text("language").filter(|l| !l.is_empty()) {
            path.set_language(language);
        }
        self.signpost(m, el, path, "VALIDATION_VAL_PROFILE_SIGNPOST", &[profile.versioned_url()]);
        ok &= self.start_inner(scope, m, el, profile, path, scope.check_specials, from_contained)?;
        ok &= self.apply_imposed(scope, m, el, profile, &path.literal(), path, from_contained)?;
        ok &= self.apply_claimed(scope, m, el, profile, path, from_contained)?;
        ok &= self.apply_global(scope, m, el, path, from_contained)?;
        Ok(ok)
    }

    /// Says which profile applies and why, if the user wants to know.
    pub(super) fn signpost(&self, m: &mut Messages, el: &El, path: &Path, id: &str, args: &[String]) {
        if self.settings.crumb_trails {
            let args: Vec<crate::i18n::Arg> = args.iter().map(|a| a.into()).collect();
            m.signpost((el, path.literal()).into(), id, &args);
        }
    }

    /// Resources defined outside the core specification have to name their definition.
    fn check_additional_resource(&self, m: &mut Messages, el: &El, sd: &Structure, path: &Path) -> bool {
        let stated = el.rare.resource_definition.as_deref().filter(|d| !d.is_empty());
        let additional = crate::tree::is_flagged(&sd.source, ADDITIONAL_RESOURCE) && !sd.constraint;
        let expected = sd.versioned_url();
        let at = (el, path.literal());
        match stated {
            None if additional => {
                rule!(m, "invalid", at, false, "VALIDATION_ADDITIONAL_RESOURCE_ABSENT", expected)
            }
            None => true,
            Some(d) if d == expected => {
                if !additional {
                    warning!(m, "invalid", at, false, "VALIDATION_ADDITIONAL_RESOURCE_NO", d);
                }
                true
            }
            Some(d) if additional => {
                rule!(m, "invalid", at, false, "VALIDATION_ADDITIONAL_RESOURCE_WRONG", d, expected)
            }
            Some(d) => {
                rule!(m, "invalid", at, false, "VALIDATION_ADDITIONAL_RESOURCE_NO_WRONG", d, expected)
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn apply_imposed(
        &self,
        scope: &Scope,
        m: &mut Messages,
        el: &El,
        profile: &Structure,
        at: &str,
        path: &Rc<Path>,
        from_contained: bool,
    ) -> Result<bool> {
        let mut ok = true;
        for value in imposed(profile) {
            let value = value.as_ref().map(Choice::as_uri).transpose()?;
            let url = value.and_then(|v| v.text());
            let rule = value.and_then(|v| v.extra).map_or(Ok(Rule::Default), Rule::stated)?;
            let Some(sd) = url.and_then(|u| self.find_profile(u, rule.from(profile))) else {
                let id = "VALIDATION_VAL_PROFILE_DEPENDS_NOT_RESOLVED";
                warning!(m, "business-rule", (el, at), false, id, url, profile.versioned_url());
                continue;
            };
            let args = [sd.url.clone(), profile.versioned_url()];
            self.signpost(m, el, path, "VALIDATION_VAL_PROFILE_SIGNPOST_DEP", &args);
            path.reset_ids();
            ok &= self.start_inner(scope, m, el, &sd, path, false, from_contained)?;
        }
        Ok(ok)
    }

    /// Validates against the profiles in `meta.profile`.
    fn apply_claimed(
        &self,
        scope: &Scope,
        m: &mut Messages,
        el: &El,
        profile: &Structure,
        path: &Rc<Path>,
        from_contained: bool,
    ) -> Result<bool> {
        let mut ok = true;
        // JAVA-BUG(claim-that-fails-elsewhere): this is also done if the question is whether a resource fits another
        // profile. Right would be not to.
        let claims = el.child("meta").map(|meta| meta.children_named("profile")).unwrap_or_default();
        for (i, claim) in claims.iter().enumerate() {
            let at = format!("{}.meta.profile[{i}]", path.literal());
            let Some(url) = claim.primitive_value() else {
                warning!(m, "structure", (claim, &at), false, "VALIDATION_VAL_PROFILE_NO_VALUE", i);
                continue;
            };
            if profile.url == url {
                continue;
            }
            // JAVA-BUG(version-in-the-url-of-a-core-profile): the beginning of the URL is not looked at, 4.3 is
            // missing, and another profile than that of the type is not applied. Right would be to take the URL without
            // the version.
            if let Some((base, version)) = split_versioned_type_url(&url) {
                let id = if !version::matches(&format!("{version}.*"), &self.context.version) {
                    hint!(m, "structure", (el, &at), false, "VALIDATION_VAL_PROFILE_OTHER_VERSION", version);
                    continue;
                } else if base == profile.url {
                    "VALIDATION_VAL_PROFILE_THIS_VERSION_OK"
                } else {
                    let other = self.find_profile(&base, Some(profile)).map(|sd| sd.type_name.clone());
                    let other = other.unwrap_or_else(|| "null".into());
                    ok &= rule!(m, "structure", (el, &at), false, "VALIDATION_VAL_PROFILE_THIS_VERSION_OTHER", other);
                    continue;
                };
                hint!(m, "structure", (el, &at), false, id);
                continue;
            }
            let found = match self.find_profile(&url, Some(profile)) {
                Some(sd) => Some(sd),
                None => self.fetch_claimed(m, el, &at, &url)?,
            };
            let Some(sd) = found else { continue };
            // JAVA-BUG(claim-for-another-type): right would be to check first that the profile is for this type, as for
            // those that the user names.
            self.signpost(m, el, path, "VALIDATION_VAL_PROFILE_SIGNPOST_META", &[sd.versioned_url()]);
            path.reset_ids();
            ok &= self.start_inner(scope, m, el, &sd, path, false, from_contained)?;
            // JAVA-BUG(profile-that-is-imposed-by-an-imposed-one): only one step. Right would be all of them, as for
            // the profiles that the user names.
            ok &= self.apply_imposed(scope, m, el, &sd, &at, path, from_contained)?;
        }
        Ok(ok)
    }

    /// Asks the application for a profile that is not loaded.
    fn fetch_claimed(&self, m: &mut Messages, el: &El, at: &str, url: &str) -> Result<Option<Structure>> {
        let place = (el, at);
        let Some(fetcher) = &self.fetcher else {
            warning!(m, "structure", place, false, "Validation_VAL_Profile_Unknown", url);
            return Ok(None);
        };
        if !fetcher.fetches_canonicals(url) {
            warning!(m, "structure", place, false, "VALIDATION_VAL_PROFILE_UNKNOWN_NOT_POLICY", url);
            return Ok(None);
        }
        // Java asks once for each URL, and gives the same answer from then on.
        let known = self.state.borrow().claimed.get(url).cloned();
        let again = known.is_some();
        let answer = match known {
            Some(a) => a,
            None => {
                let answer = self.caught(fetcher.fetch_canonical(&self.context, url)).and_then(as_structure);
                self.keep(|state| drop(state.claimed.insert(url.to_string(), answer.clone())));
                answer
            }
        };
        match answer {
            Ok(None) => Ok(None),
            Ok(Some(Resource { node, package })) => {
                let is_loaded = self.context.fetch_any_raw(url).is_some();
                // It stays one of its package, though the context also has it without one from now on.
                let sd = StructureDefinition::read((*node).clone(), package);
                if !again {
                    self.context.add_again(&sd);
                }
                // Java only generates a snapshot for a profile from the web when it finds it the next time, among those it
                // has. What the fetcher takes from there, for example by its id, has one.
                let sd = Arc::new(sd);
                Ok(Some(if is_loaded { self.context.completed(sd) } else { sd }))
            }
            Err(e) if !again && e.starts_with("java.net.UnknownHostException:") => {
                // JAVA-BUG(host-of-a-versioned-url): a URL with a version cannot be read, and the host is given as `??`.
                // Right would be the host of the URL without its version.
                let host = crate::online::url::java_host(url).unwrap_or_else(|| "??".into());
                let id = "VALIDATION_VAL_PROFILE_UNKNOWN_ERROR_NETWORK";
                warning!(m, "structure", place, false, id, url, host);
                Ok(None)
            }
            Err(e) => {
                warning!(m, "structure", place, false, "VALIDATION_VAL_PROFILE_UNKNOWN_ERROR", url, e);
                Ok(None)
            }
        }
    }

    /// Validates against the profiles that guides apply to all resources of a type.
    fn apply_global(
        &self,
        scope: &Scope,
        m: &mut Messages,
        el: &El,
        path: &Rc<Path>,
        from_contained: bool,
    ) -> Result<bool> {
        let mut ok = true;
        let name = el.fhir_type(&self.context);
        for guide in self.context.guides() {
            let text = |n: &str| guide.str_at(n).unwrap_or_default().to_string();
            let guide_url = match text("version").as_str() {
                "" => text("url"),
                v => format!("{}|{v}", text("url")),
            };
            for global in guide.list("global").iter().filter(|g| g.str_at("type") == Some(&name)) {
                let url = global.str_at("profile").unwrap_or_default();
                let sd = self.find_profile(url, None);
                let id = "VALIDATION_VAL_GLOBAL_PROFILE_UNKNOWN";
                warning!(m, "structure", (el, path.literal()), sd.is_some(), id, url, &guide_url);
                if let Some(sd) = sd {
                    let args = [sd.versioned_url(), guide_url.clone()];
                    self.signpost(m, el, path, "VALIDATION_VAL_PROFILE_SIGNPOST_GLOBAL", &args);
                    path.reset_ids();
                    ok &= self.start_inner(scope, m, el, &sd, path, false, from_contained)?;
                }
            }
        }
        Ok(ok)
    }

    /// Validates a resource against one profile. The outcome is kept, for when the same resource
    /// has to conform to the profile for another reason.
    #[allow(clippy::too_many_arguments)]
    pub fn start_inner(
        &self,
        scope: &Scope,
        m: &mut Messages,
        el: &El,
        profile: &Structure,
        path: &Rc<Path>,
        check_specials: bool,
        from_contained: bool,
    ) -> Result<bool> {
        self.check_deadline()?;
        m.set_profile(profile.versioned_url());
        let _here = m.apart(false);
        self.start_with(scope, m, el, profile, path, check_specials, from_contained)
    }

    #[allow(clippy::too_many_arguments)]
    fn start_with(
        &self,
        scope: &Scope,
        m: &mut Messages,
        el: &El,
        profile: &Structure,
        path: &Rc<Path>,
        check_specials: bool,
        from_contained: bool,
    ) -> Result<bool> {
        // The content was read by a snapshot that Java does not have, see `StructureDefinition::for_content`.
        let own = &el.property.structure;
        let profile = if profile.lacks_snapshot() && own.url == profile.url { own } else { profile };
        let mut ok = true;
        // JAVA-BUG(two-versions-of-a-profile): outcomes are kept by the URL without the version. Right would be to keep
        // them with it.
        let known = self.state.borrow().outcomes.get(&el.key()).and_then(|o| o.get(&profile.url)).map(|o| crate::budget::copy(o));
        if let Some(mut outcome) = known {
            // JAVA-BUG(entry-seen-by-a-reference): the checks for all resources, below, are left out if the profile was
            // looked at before without them. Right would be to make them.
            self.add_notes(&mut outcome);
            self.add_notes_to(&mut m.list);
            for message in outcome {
                // JAVA-BUG(warning-hides-the-error): this also leaves out an error if a warning with its text and place
                // is there. Right would be to put the error in place of the warning.
                if !m.knows(&message) {
                    ok &= !message.severity.is_error();
                    m.list.push(message);
                }
            }
            return Ok(ok);
        }
        let at = (el, path.literal());
        let id = "Validation_VAL_Profile_NoSnapshot";
        if rule!(m, "structure", at, !profile.lacks_snapshot(), id, profile.versioned_url()) {
            let store = |messages| {
                let mut state = self.state.borrow_mut();
                state.outcomes.entry(el.key()).or_default().insert(profile.url.clone(), messages);
            };
            // JAVA-BUG(two-that-refer-to-each-other): while a resource is looked at, it counts as right, and what is
            // found out about others with this is kept. Right would be not to keep that.
            store(Vec::new());
            let mut local = m.fork();
            let visit = super::element::Visit::of_resource(scope, el, path, &el.name);
            let result = self.validate_element(&visit, &mut local, profile, &profile.elements_or_none()[0]);
            if result.is_err() && self.state.borrow().is_late {
                // What was found until the time was up is kept.
                m.merge(local.list);
                return result;
            }
            ok &= result?;
            self.share(&mut local.list);
            store(crate::budget::copy(&local.list));
            self.add_notes_to(&mut local.list);
            self.add_notes_to(&mut m.list);
            m.merge(local.list);
            // Java collects the messages of a resource first, and only then counts them.
            m.go_on()?;
        } else {
            ok = false;
        }
        if check_specials {
            ok &= self.check_specials(scope, m, el, path, from_contained, ok)?;
            ok &= self.check_resource_rules(m, el, path);
        }
        Ok(ok)
    }

    /// Rules for the language of the narrative, and for security labels.
    fn check_resource_rules(&self, m: &mut Messages, el: &El, path: &Path) -> bool {
        if let (Some(language), Some(div)) =
            (el.text("language"), el.child("text").and_then(|t| t.child("div")))
        {
            check_narrative_language(m, &language, &div, &path.literal());
        }
        let mut ok = true;
        let labels = el.child("meta").map(|meta| meta.children_named("security")).unwrap_or_default();
        let mut seen = Vec::new();
        for (i, label) in labels.iter().enumerate() {
            let part = |name: &str| label.text(name).unwrap_or_else(|| "null".into());
            let code = format!("{}#{}", part("system"), part("code"));
            // JAVA-BUG(place-of-a-security-label): the place of a repeated label is `meta.profile`. Right would be
            // `meta.security`.
            let at = format!("{}.meta.profile[{i}]", path.literal());
            let id = "Meta_RES_Security_Duplicate";
            ok &= rule!(m, "business-rule", (label, at), !seen.contains(&code), id, &code);
            seen.push(code);
        }
        ok
    }

    /// Contained resources have to be referred to, unless they refer to their container.
    fn check_contained_are_used(&self, m: &mut Messages, el: &El, path: &Rc<Path>) -> bool {
        let contained = el.children_named("contained");
        let state = self.state.borrow();
        let refs: Option<Vec<_>> =
            contained.iter().map(|c| state.internal_refs.get(&c.key()).cloned()).collect();
        let own = state.internal_refs.get(&el.key()).cloned().unwrap_or_default();
        // It is not known what a part refers to that was not read or not checked to the end.
        let is_open = !state.caught.is_empty() || !el.tree.unread.is_empty();
        drop(state);
        // If some have not been validated, it is too early to tell.
        let Some(refs) = refs else { return true };
        let ids: Vec<Option<String>> = contained.iter().map(|c| c.id_text()).collect();
        let mut by_id: HashMap<&str, Vec<usize>> = HashMap::new();
        for (i, id) in ids.iter().enumerate().filter_map(|(i, id)| Some((i, id.as_deref()?))) {
            by_id.entry(id).or_default().push(i);
        }
        // Each is only wanted once.
        let mut take = |ids: &BTreeSet<String>| -> Vec<usize> {
            ids.iter().filter_map(|id| by_id.remove(id.as_str())).flatten().collect()
        };
        let mut used = vec![false; ids.len()];
        let mut found = take(&own);
        found.extend((0..ids.len()).filter(|i| refs[*i].contains("")));
        // What a used resource refers to is used as well.
        while let Some(i) = found.pop() {
            if !std::mem::replace(&mut used[i], true) {
                found.extend(take(&refs[i]));
            }
        }
        let mut ok = true;
        for (i, c) in contained.into_iter().enumerate() {
            let id = c.id_text();
            let at = path.push(&self.context, c, Some(i), None, None);
            ok &= rule!(m, "invalid", &at, used[i] || is_open, "CONTAINED_ORPHAN_DOM3", id);
        }
        ok
    }
}

fn check_narrative_language(m: &mut Messages, language: &str, div: &El, path: &str) {
    let Some(xhtml) = &div.xhtml else { return };
    let languages = |n: &crate::xhtml::XhtmlNode| {
        (n.attribute("lang").map(str::to_string), n.attribute("xml:lang").map(str::to_string))
    };
    let mut stated = languages(xhtml);
    let is_language = super::specials::xhtml::is_language_div;
    let only_languages = !xhtml.children.is_empty()
        && xhtml.children.iter().all(|n| is_language(n) || !super::specials::xhtml::has_content(n));
    if stated == (None, None) && only_languages {
        if let Some(first) = xhtml.children.iter().find(|n| is_language(n)) {
            stated = languages(first);
        }
    }
    let (lang, xml_lang) = stated;
    let mut warn = |id: &str, args: &[&str]| {
        let args: Vec<crate::i18n::Arg> = args.iter().map(|a| (*a).into()).collect();
        m.report(crate::message::Severity::Warning, "business-rule", (div, path).into(), id, &args);
    };
    if lang.is_none() && xml_lang.is_none() {
        return warn("Language_XHTML_Lang_Missing1", &[]);
    }
    match &lang {
        None => warn("Language_XHTML_Lang_Missing2", &[]),
        // JAVA-BUG(language-tags-by-case): right would be to compare without case.
        Some(l) if l != language => warn("Language_XHTML_Lang_Different1", &[language, l]),
        _ => {}
    }
    match &xml_lang {
        None => warn("Language_XHTML_Lang_Missing3", &[]),
        Some(l) if l != language && Some(l) != lang.as_ref() => {
            warn("Language_XHTML_Lang_Different2", &[language, l])
        }
        _ => {}
    }
}

/// Whether a resource with this name is what the profile is about.
fn type_matches(name: &str, profile: &StructureDefinition) -> bool {
    match profile.kind {
        SdKind::Logical => {
            name == profile.type_name || name == profile.name || Some(name) == profile.id.as_deref()
        }
        _ => name == profile.type_name,
    }
}

// JAVA-BUG(profile-of-all-resources): right would be to compare with the types that the resource is derived from too.
fn is_name_of(profile: &StructureDefinition, name: &str, format: Format) -> bool {
    name == profile.type_name
        || name == profile.type_tail()
        || (format == Format::Xml && crate::element::xml_name(profile) == Some(name))
}

/// Splits `http://hl7.org/fhir/4.0/StructureDefinition/Patient` into the plain URL and the version.
fn split_versioned_type_url(url: &str) -> Option<(String, &str)> {
    let version = url.get(20..24)?.strip_suffix('/')?;
    let known = matches!(version, "1.0" | "1.4" | "3.0" | "4.0" | "5.0" | "6.0");
    known.then(|| (format!("{FHIR_NS}/{}", &url[24..]), version))
}

/// Java casts what it fetched, and reports the exception if it is something else.
fn as_structure(found: Option<Resource>) -> std::result::Result<Option<Resource>, String> {
    let kind = found.as_ref().and_then(|r| r.node.str_at("resourceType")).unwrap_or("StructureDefinition");
    if kind == "StructureDefinition" {
        return Ok(found);
    }
    let [from, to] = [kind, "StructureDefinition"].map(|t| format!("org.hl7.fhir.model.core.{t}"));
    Err(crate::message::cast_error(&from, &to))
}
