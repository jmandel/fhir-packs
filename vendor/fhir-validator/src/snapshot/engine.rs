//! `ProfileUtilities.generateSnapshot`: the steps around walking the base, and the checks on the
//! result.

use super::element::*;
use super::mappings::Mappings;
use super::paths;
use super::{Active, Found, Message, Options, Session, Terminology, UncheckedBinding};
use crate::chain::try_chain;
use crate::context::Context;
use crate::fhirpath::text::hash_order;
use crate::definitions::{Generated, extension_text, has_readable_min, is_absolute_url, type_url, SdKind, StructureDefinition};
use crate::json::Node;
use crate::message::Severity;
use crate::msg;
use crate::terminology::java::split;
use crate::tree;
use crate::version;
use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::sync::Arc;

const TOOLS: &str = "http://hl7.org/fhir/tools/StructureDefinition/";
const SD: &str = "http://hl7.org/fhir/StructureDefinition/";

/// Extensions that describe one definition and do not carry over to those derived from it.
pub const NOT_INHERITED: [&str; 15] = [
    "http://hl7.org/fhir/tools/StructureDefinition/binding-definition",
    "http://hl7.org/fhir/tools/StructureDefinition/no-binding",
    "http://hl7.org/fhir/StructureDefinition/elementdefinition-isCommonBinding",
    "http://hl7.org/fhir/StructureDefinition/structuredefinition-standards-status",
    "http://hl7.org/fhir/StructureDefinition/structuredefinition-category",
    "http://hl7.org/fhir/StructureDefinition/structuredefinition-fmm",
    "http://hl7.org/fhir/StructureDefinition/structuredefinition-implements",
    "http://hl7.org/fhir/StructureDefinition/structuredefinition-explicit-type-name",
    "http://hl7.org/fhir/StructureDefinition/structuredefinition-security-category",
    "http://hl7.org/fhir/StructureDefinition/structuredefinition-wg",
    "http://hl7.org/fhir/StructureDefinition/structuredefinition-normative-version",
    "http://hl7.org/fhir/tools/StructureDefinition/obligation-profile",
    "http://hl7.org/fhir/StructureDefinition/obligation-profile",
    "http://hl7.org/fhir/StructureDefinition/structuredefinition-standards-status-reason",
    "http://hl7.org/fhir/StructureDefinition/structuredefinition-summary",
];

pub(super) struct Engine<'s, 'c> {
    pub session: &'s Session<'c>,
    pub options: &'s Options,
    pub terminology: Option<&'s dyn Terminology>,
    messages: RefCell<Vec<Message>>,
    pub unchecked: RefCell<Vec<UncheckedBinding>>,
    /// Profiles whose obligations the current one inherits.
    pub obligation_profiles: RefCell<Vec<Arc<StructureDefinition>>>,
}

impl<'s, 'c> Engine<'s, 'c> {
    pub fn new(
        session: &'s Session<'c>,
        options: &'s Options,
        terminology: Option<&'s dyn Terminology>,
    ) -> Engine<'s, 'c> {
        Engine {
            session,
            options,
            terminology,
            messages: RefCell::default(),
            unchecked: RefCell::default(),
            obligation_profiles: RefCell::default(),
        }
    }

    pub fn context(&self) -> &'c Context {
        self.session.context
    }

    pub fn take_messages(&self) -> Vec<Message> {
        self.messages.take()
    }

    pub fn push(&self, message: Message) -> Result<(), String> {
        let stop = message.severity == Severity::Error && self.options.fail_on_error;
        let text = message.text.clone();
        self.messages.borrow_mut().push(message);
        if stop { Err(text) } else { Ok(()) }
    }

    /// Records a message without stopping, whatever the options.
    pub fn push_only(&self, message: Message) {
        self.messages.borrow_mut().push(message);
    }

    pub fn report(
        &self,
        severity: Severity,
        code: &'static str,
        location: &str,
        text: String,
    ) -> Result<(), String> {
        let location = location.to_string();
        self.push(Message { severity, code, location, text, ignorable: false, in_its_name: false })
    }

    /// The same for what Java's generator says in the validator's name.
    pub fn report_in_its_name(
        &self,
        severity: Severity,
        code: &'static str,
        location: &str,
        text: String,
    ) -> Result<(), String> {
        let location = location.to_string();
        self.push(Message { severity, code, location, text, ignorable: false, in_its_name: true })
    }

    fn report_ignorable(
        &self,
        severity: Severity,
        location: String,
        text: String,
    ) -> Result<(), String> {
        self.push(Message { severity, code: "value", location, text, ignorable: true, in_its_name: false })
    }

    pub fn find_profile(
        &self,
        url: &str,
        source: &StructureDefinition,
    ) -> Result<Option<Found>, String> {
        self.session.find_profile(url, source.package.as_deref())
    }

    /// Finds a profile without regard to where the reference is, even if it is unfinished.
    pub fn fetch(&self, url: &str) -> Option<Found> {
        self.session.fetch_or_partial(url)
    }

    pub fn fetch_type(&self, name: &str) -> Result<Option<Found>, String> {
        self.session.fetch_type(name)
    }

    fn check_not_generating(
        &self,
        sd: &Arc<StructureDefinition>,
        role: &str,
    ) -> Result<(), String> {
        if self.session.active(sd).is_none() {
            return Ok(());
        }
        self.session.note_collision();
        let id = "Attempt_to_use_a_snapshot_on_profile__as__before_it_is_generated";
        Err(msg!(id, &sd.url, role))
    }

    /// The structure with its snapshot. Java tries again if it could not be generated, without sorting this time.
    pub fn with_snapshot(&self, found: Found) -> Result<Found, String> {
        if found.partial || found.sd.has_snapshot() {
            return Ok(found);
        }
        let sd = self.base_with_snapshot(&found.sd, None)?;
        match sd.snapshot.is_empty() {
            true => Err(msg!("SNAPSHOT_IS_EMPTY", sd.versioned_url())),
            false => Ok(Found { sd, ..found }),
        }
    }

    /// Applies the differential of `raw` to `base`.
    pub fn generate(
        &self,
        base: &Arc<StructureDefinition>,
        raw: &Arc<StructureDefinition>,
        web_url: Option<&str>,
    ) -> Result<StructureDefinition, String> {
        let role = format!("Base for generating a snapshot for the profile {}", raw.url);
        self.check_not_generating(base, &role)?;
        self.check_not_generating(raw, "Focus for generating a snapshot")?;
        // A type or derivation with only an extension is there, but is none that Java knows.
        if base.type_name.is_empty() && !tree::has(&base.source, "type") {
            return Err(msg!("Base_profile__has_no_type", &base.url));
        }
        if raw.type_name.is_empty() && !tree::has(&raw.source, "type") {
            return Err(msg!("Derived_profile__has_no_type", &raw.url));
        }
        if !tree::has(&raw.source, "derivation") {
            let id = "Derived_profile__has_no_derivation_value_and_so_cant_be_processed";
            return Err(msg!(id, &raw.url));
        }
        if base.type_name.is_empty() {
            let of = "org.hl7.fhir.model.core.StructureDefinition.getType()";
            return Err(format!("Cannot invoke \"String.equals(Object)\" because the return value of \"{of}\" is null"));
        }
        let specialization = raw.source.str_at("derivation") == Some("specialization");
        if base.type_name != raw.type_name && raw.constraint {
            let id = "Base__Derived_profiles_have_different_types____vs___";
            let type_name = Some(&raw.type_name).filter(|t| !t.is_empty());
            return Err(msg!(id, &base.url, &base.type_name, &raw.url, type_name));
        }
        let base = match base.has_snapshot() {
            true => base.clone(),
            false => self.base_with_snapshot(base, web_url)?,
        };
        self.check_type_parameters(&base, raw)?;
        let circular = |a: &Rc<Active>| a.raw.url == raw.url && a.in_engine == self.number();
        if self.session.active.borrow().iter().any(circular) {
            let active = self.session.active.borrow();
            let urls: Vec<&str> = active.iter().map(|a| a.raw.url.as_str()).collect();
            self.session.note_collision();
            let id = "Circular_snapshot_references_detected_cannot_generate_snapshot_stack__";
            return Err(msg!(id, format!("[{}]", urls.join(", "))));
        }

        self.session.note_begun(raw);
        let elements = Rc::new(RefCell::new(Vec::new()));
        self.session.active.borrow_mut().push(Rc::new(Active {
            raw: raw.clone(),
            elements: elements.clone(),
            usable: Cell::new(false),
            in_engine: self.number(),
        }));
        let web_url = web_url.map(|w| match w.is_empty() || w.ends_with('/') {
            true => w.to_string(),
            false => format!("{w}/"),
        });
        let result = self.apply(&base, raw, &elements, web_url.as_deref(), specialization);
        self.session.active.borrow_mut().pop();
        result
    }

    /// Tells nested use of one engine from use of another for a structure that was fetched.
    fn number(&self) -> usize {
        self as *const Self as usize
    }

    fn base_with_snapshot(
        &self,
        base: &Arc<StructureDefinition>,
        web_url: Option<&str>,
    ) -> Result<Arc<StructureDefinition>, String> {
        self.session.check_not_waiting(base)?;
        let made = self.session.remake(base, self.options.fix_slice_names, || {
            let url = base.base.as_deref().unwrap_or_default();
            let found = self.find_profile(url, base)?;
            let Some(grandparent) = found else {
                return Err(msg!("Unable_to_find_base__for_", base.source.str_at("baseDefinition"), &base.url));
            };
            self.check_not_generating(&grandparent.sd, "an extension base")?;
            self.generate(&grandparent.sd, base, web_url)
        });
        Ok(Arc::new(made?))
    }

    fn check_type_parameters(
        &self,
        base: &StructureDefinition,
        derived: &StructureDefinition,
    ) -> Result<(), String> {
        let url = format!("{TOOLS}type-parameter");
        let parameter = |sd: &StructureDefinition| {
            tree::extension(&sd.source, &url).map(|e| tree::extension_text(e, "type").map(str::to_string))
        };
        let Some(of_base) = parameter(base) else { return Ok(()) };
        let (bu, du) = (base.versioned_url(), derived.versioned_url());
        let Some(of_derived) = parameter(derived) else {
            return Err(msg!("SD_TYPE_PARAMETER_MISSING", bu, of_base, du));
        };
        let find = |name: &Option<String>, url: &str| -> Result<Found, String> {
            let found = self.fetch_type(name.as_deref().unwrap_or_default())?;
            found.ok_or_else(|| msg!("SD_TYPE_PARAMETER_UNKNOWN", url, name.as_ref()))
        };
        let wanted = find(&of_base, &bu)?;
        for sd in try_chain(Some(find(&of_derived, &du)?.sd), |sd| self.raw_base_of(sd)) {
            if sd?.url == wanted.sd.url {
                return Ok(());
            }
        }
        Err(msg!("SD_TYPE_PARAMETER_INVALID", bu, of_base, du, of_derived))
    }

    fn apply(
        &self,
        base: &Arc<StructureDefinition>,
        raw: &Arc<StructureDefinition>,
        result: &Rc<RefCell<Vec<El>>>,
        web_url: Option<&str>,
        specialization: bool,
    ) -> Result<StructureDefinition, String> {
        let stated: Vec<El> =
            raw.differential.iter().map(|e| Element::from_definition(e)).collect();
        check_paths(&stated, &raw.type_name, &raw.url)?;
        check_slice_names(&stated, &raw.url)?;
        if raw.differential.is_empty() && tree::has(&raw.source, "differential") {
            // It has an extension or an id, so Java looks at the first element. That adds one, which it finds when it tries
            // again because another structure is based on this one.
            if self.session.remade.borrow().last().is_some_and(|sd| sd.url == raw.url) {
                return Err(msg!("No_path_on_element_in_differential_in_", &raw.url));
            }
            let path = "org.hl7.fhir.model.core.ElementDefinition.getPath()";
            return Err(format!("Cannot invoke \"String.contains(java.lang.CharSequence)\" because the return value of \"{path}\" is null"));
        }
        check_root_type(raw).map_err(|e| self.session.fatal(e))?;
        // Java writes every minimum to its log, whether the log is on or not.
        raw.differential.iter().chain(base.snapshot.iter()).try_for_each(|e| has_readable_min(&e.source))?;

        let mut source = raw.source.clone();
        self.copy_inherited_extensions(base, &mut source, web_url)?;
        self.session.note_extended(raw, &source);
        self.find_obligation_profiles(raw)?;

        check_aggregations(&raw.differential)?;
        // The working copy is changed on the way, unlike what the author stated.
        let differential: Vec<El> = stated.iter().map(|e| e.duplicate()).collect();
        let differential = self.merge_additional_bases(raw, differential)?;
        let differential = Rc::new(RefCell::new(differential));
        let mut start = base.snapshot.clone();
        if specialization {
            let (from, to) = (base.type_tail(), raw.type_tail());
            start = Arc::new(start.iter().map(|e| renamed(e, from, to)).collect());
        }
        let mut mappings = Mappings::new(base, raw, &self.context().version)?;
        let job = paths::Job {
            engine: self,
            derived: raw,
            result,
            url: &raw.url,
            mappings: &mappings,
        };
        paths::process(&job, base, start, &differential, web_url)?;

        self.apply_choice_groups(raw, result)?;
        self.remove_targets_for_other_versions(result)?;
        if specialization {
            self.add_new_elements(&job, base, &differential, web_url)?;
        }
        remove_prohibited_types(result);
        if raw.kind != SdKind::Logical {
            if let Some(root) = result.borrow().first().filter(|r| !r.types().is_empty()) {
                let id = "type_on_first_snapshot_element_for__in__from_";
                return Err(self.session.fatal(msg!(id, root.path(), &raw.url, &base.url)));
            }
        }
        mappings.update(&mut source, &result.borrow());
        if raw.type_name == "Extension" && raw.context.is_empty() {
            tree::copy_element(&base.source, &mut source, "context");
        }
        self.set_ids(&stated, &raw.url, raw)?;
        self.set_ids(&result.borrow(), &raw.url, raw)?;
        result.borrow().iter().try_for_each(|e| has_readable_min(&e.node()))?;
        self.check_all_used(raw, &differential.borrow())?;
        for ed in result.borrow().iter() {
            tidy(&mut ed.edit(), specialization)?;
        }
        prohibit_excluded_type_slices(&result.borrow());
        self.check_slice_counts(raw, &result.borrow())?;
        self.check_type_profiles(raw, &result.borrow())?;

        if let Some(v) = &base.version {
            let url = format!("{TOOLS}snapshot-base-version");
            let ext = tree::make_extension(&url, ("valueString", tree::string(v)));
            tree::remove(&mut source, "snapshot");
            tree::add_extension(tree::child_mut(&mut source, "snapshot"), ext);
        }
        let mut done = StructureDefinition::read(source, raw.package.clone());
        let lasting_mappings = mappings.lasting;
        done.generated = Some(Arc::new(Generated { lasting_mappings, ..Generated::default() }));
        done.snapshot = Arc::new(result.borrow().iter().map(|e| e.into_definition()).collect());
        done.differential = Arc::new(stated.iter().map(|e| e.into_definition()).collect());
        Ok(done)
    }

    fn copy_inherited_extensions(
        &self,
        base: &StructureDefinition,
        derived: &mut Node,
        web_url: Option<&str>,
    ) -> Result<(), String> {
        for ext in base.source.list("extension") {
            let has_some = |list| !derived.list(list).is_empty();
            if ext.str_at("url").is_none() && (has_some("modifierExtension") || has_some("extension")) {
                return Err("Cannot invoke \"String.equals(Object)\" because \"url\" is null".into());
            }
            let url = ext.str_at("url").unwrap_or_default();
            if NOT_INHERITED.contains(&url) {
                continue;
            }
            let behaviour = self.context().structure_raw(url, None).and_then(|sd| {
                let name = "http://hl7.org/fhir/tools/StructureDefinition/snapshot-behavior";
                extension_text(&sd.source, &[name]).map(str::to_string)
            });
            let behaviour = behaviour.as_deref().unwrap_or("defer");
            let exists = tree::has_extension(derived, url);
            if behaviour == "ignore" || (exists && !matches!(behaviour, "add" | "overwrite")) {
                continue;
            }
            let mut ext = ext.clone();
            if let Some(text) = ext.str_at("valueMarkdown").map(str::to_string) {
                let text = self.fix_links(&text, web_url, false);
                tree::set_text(&mut ext, "valueMarkdown", &text);
            }
            if exists && behaviour == "overwrite" {
                let list = tree::list_mut(derived, "extension");
                if let Some(old) = list.iter_mut().find(|e| e.str_at("url") == Some(url)) {
                    tree::copy_choice(&ext, old, "value");
                }
            } else {
                tree::add_extension(derived, ext);
            }
        }
        Ok(())
    }

    fn find_obligation_profiles(&self, derived: &StructureDefinition) -> Result<(), String> {
        let urls = [format!("{SD}inherit-obligations"), format!("{TOOLS}inherit-obligations")];
        let flags = [format!("{SD}obligation-profile-flag"), format!("{TOOLS}obligation-profile")];
        for ext in derived.source.list("extension") {
            if !urls.iter().any(|u| ext.str_at("url") == Some(u)) {
                continue;
            }
            let Some(url) = tree::canonical_value(ext)? else { continue };
            let Some(found) = self.find_profile(url, derived)? else { continue };
            let flagged = flags.iter().any(|f| tree::extension_text(&found.sd.source, f) == Some("true"));
            let base = |sd: &StructureDefinition| sd.base.as_deref().map(|b| without_version(b).to_string());
            if flagged && base(&found.sd) == base(derived) {
                self.obligation_profiles.borrow_mut().push(found.sd);
            }
        }
        Ok(())
    }

    /// Elements that a new type adds to those of its base.
    fn add_new_elements(
        &self,
        job: &paths::Job,
        base: &Arc<StructureDefinition>,
        differential: &Rc<RefCell<Vec<El>>>,
        web_url: Option<&str>,
    ) -> Result<(), String> {
        let (result, derived) = (job.result, job.derived);
        let elements = differential.borrow().clone();
        for (i, e) in elements.iter().enumerate() {
            let path = e.path();
            if e.result.borrow().is_some() || !path.contains('.') {
                continue;
            }
            if let Some(existing) = in_current_context(&path, &result.borrow()) {
                let at = format!("StructureDefinition.differential.element[{i}]");
                self.update_from_definition(job, &existing, e, &derived.name, base, &at, false)?;
                *e.result.borrow_mut() = Some(existing);
                continue;
            }
            let at = last_child_for_parent(&path, &result.borrow())?;
            let outcome = e.duplicate();
            self.update_urls(&outcome, &derived.url, web_url, true)?;
            super::constrain::mark_extensions(&outcome, true, &derived.versioned_url());
            *e.result.borrow_mut() = Some(outcome.clone());
            result.borrow_mut().insert(at, outcome.clone());
            let walks_in = elements.get(i + 1).is_some_and(|n| is_child(&n.path(), &path));
            if walks_in {
                let types = outcome.types();
                if types.len() > 1 {
                    let id = e.id().unwrap_or_default();
                    return Err(format!("Unsupported scenario: specialization walks into multiple types at {id}"));
                }
                let type_name = types.first().map(working).unwrap_or_default().to_string();
                self.add_type_elements(result, &outcome, &type_name, &path, &derived.url, web_url)?;
            }
        }
        Ok(())
    }

    fn add_type_elements(
        &self,
        result: &Rc<RefCell<Vec<El>>>,
        focus: &El,
        type_name: &str,
        path: &str,
        url: &str,
        web_url: Option<&str>,
    ) -> Result<(), String> {
        let Some(found) = self.fetch_type(type_name)? else { return Ok(()) };
        let source = found.sd.versioned_url();
        for ed in found.sd.snapshot.iter() {
            if ed.path.contains('.') {
                let outcome = Element::from_definition(ed);
                self.update_urls(&outcome, url, web_url, true)?;
                let at = ed.path.replace(found.sd.type_tail(), path);
                outcome.set_text("path", &at);
                super::constrain::mark_extensions(&outcome, false, &source);
                result.borrow_mut().push(outcome);
                continue;
            }
            let constraints = ed.source.list("constraint");
            if !constraints.is_empty() {
                tree::list_mut(&mut focus.edit(), "constraint").extend(constraints.iter().cloned());
            }
            for ext in ed.source.list("extension") {
                let url = ext.str_at("url").unwrap_or_default();
                if !NOT_INHERITED.contains(&url) && !tree::has_extension(&focus.node(), url) {
                    let mut ext = ext.clone();
                    super::constrain::mark_extension(&mut ext, false, &source);
                    tree::add_extension(&mut focus.edit(), ext);
                }
            }
        }
        Ok(())
    }

    /// Targets can be limited to some versions of FHIR.
    fn remove_targets_for_other_versions(&self, result: &Rc<RefCell<Vec<El>>>) -> Result<(), String> {
        let version = &self.context().version;
        for ed in result.borrow().iter() {
            let mut node = ed.edit();
            let limited = |t: &Node| t.get("_targetProfile").is_some();
            if !node.list("type").iter().any(limited) {
                continue;
            }
            for t in tree::list_mut(&mut node, "type") {
                let mut kept = Vec::new();
                for p in tree::primitives(t, "targetProfile") {
                    if p.extra.as_ref().map_or(Ok(true), |e| applies_to_version(e, version))? {
                        kept.push(p);
                    }
                }
                tree::set_primitives(t, "targetProfile", kept);
            }
        }
        Ok(())
    }

    /// Some constraints say that at most one of several elements may be present. If one of them is
    /// required, the others are prohibited.
    fn apply_choice_groups(
        &self,
        derived: &StructureDefinition,
        result: &Rc<RefCell<Vec<El>>>,
    ) -> Result<(), String> {
        let mut remove: Vec<El> = Vec::new();
        let elements = result.borrow().clone();
        for (i, element) in elements.iter().enumerate() {
            let skip = element.has_slicing()
                || element.max().as_deref() == Some("0")
                || remove.iter().any(|r| Rc::ptr_eq(r, element));
            if skip {
                continue;
            }
            let groups: Vec<Vec<String>> = element
                .node()
                .list("constraint")
                .iter()
                .filter_map(|c| choice_group(c.str_at("expression")?))
                .collect();
            if groups.is_empty() {
                continue;
            }
            let path = element.path();
            let children: Vec<&El> = elements[i + 1..]
                .iter()
                .take_while(|e| is_child(&e.path(), &path) && !e.has_slice_name())
                .filter(|e| !e.path()[path.len() + 1..].contains('.'))
                .collect();
            let names: Vec<String> = children.iter().map(|c| tail(&c.path()).to_string()).collect();
            for group in groups {
                let known = group.iter().all(|n| names.contains(n));
                let of_group = children.iter().zip(&names).filter(|(_, n)| group.contains(n));
                let allowed = of_group.filter(|(c, _)| c.max().as_deref() != Some("0")).count();
                if !known || allowed <= 1 {
                    continue;
                }
                if (1..names.len()).any(|n| names[..n].contains(&names[n])) {
                    return Err(self.session.fatal("huh?".into()));
                }
                let mut mandated: Option<String> = None;
                for (child, name) in children.iter().zip(&names) {
                    if !group.contains(name) || child.min() != 1 {
                        continue;
                    }
                    if let Some(first) = &mandated {
                        let url = &derived.url;
                        let text = format!("Error: there are two mandatory elements in {url} when there can only be one: {first} and {name}");
                        return Err(self.session.fatal(text));
                    }
                    mandated = Some(name.clone());
                }
                let Some(mandated) = mandated else { continue };
                for (child, name) in children.iter().zip(&names) {
                    if group.contains(name) && *name != mandated {
                        child.set_text("max", "0");
                        let path = child.path();
                        let from = elements.iter().position(|e| Rc::ptr_eq(e, child));
                        let below = elements[from.expect("listed") + 1..].iter();
                        remove.extend(below.take_while(|e| is_child(&e.path(), &path)).cloned());
                    }
                }
            }
        }
        result.borrow_mut().retain(|e| !remove.iter().any(|r| Rc::ptr_eq(r, e)));
        Ok(())
    }

    /// Every element of the differential must have been used.
    fn check_all_used(&self, derived: &StructureDefinition, elements: &[El]) -> Result<(), String> {
        let mut unused = Vec::new();
        for (i, e) in elements.iter().enumerate() {
            if e.result.borrow().is_some() {
                continue;
            }
            unused.push(match e.id() {
                Some(id) => format!("id: {id}"),
                None => format!("path: {}", e.path()),
            });
            if let Some(id) = e.id().filter(|_| !e.error_reported.get()) {
                let text = format!("No match found for {id} in the generated snapshot: check that the path and definitions are legal in the differential (including order)");
                let at = format!("StructureDefinition.differential.element[{i}]");
                self.report(Severity::Error, "value", &at, text)?;
            }
        }
        if unused.is_empty() {
            return Ok(());
        }
        let noun = if unused.len() == 1 { "element" } else { "elements" };
        let text = format!(
            "The profile {} has {} {noun} in the differential ({}) that don't have a matching element in the snapshot: check that the path and definitions are legal in the differential (including order)",
            derived.url,
            unused.len(),
            unused.join(", ")
        );
        self.report(Severity::Error, "value", &derived.url, text)
    }

    /// Gives every element an id made from its path and the slices it is in. References to other
    /// elements become absolute, with the type of `sd` as their base.
    pub fn set_ids(
        &self,
        elements: &[El],
        name: &str,
        sd: &StructureDefinition,
    ) -> Result<(), String> {
        let source = match sd.kind {
            SdKind::Logical => sd.url.clone(),
            _ => format!("{SD}{}", sd.type_name),
        };
        let mut seen: HashMap<String, String> = HashMap::new();
        let mut slices: HashMap<String, String> = HashMap::new();
        for (i, ed) in elements.iter().enumerate() {
            let path = ed.path();
            if path.is_empty() {
                let i = i.to_string();
                return Err(msg!("No_path_on_element_Definition__in_", i, name));
            }
            slices.retain(|p, _| p.len() <= path.len() && *p != path);
            if let Some(s) = ed.slice_name() {
                slices.insert(path.clone(), s);
            }
            let id = element_id(&path, &slices);
            ed.set_text("id", &id);
            if let Some(first) = seen.get(&id) {
                let text = msg!("Same_id_on_multiple_elements__in_", &id, first, &path, name);
                self.report(Severity::Error, "business-rule", &format!("{name}.{id}"), text)?;
            }
            seen.insert(id, path);
            let reference = text(&ed.node(), "contentReference");
            if let Some(r) = reference.filter(|r| r.starts_with('#')) {
                ed.set_text("contentReference", &format!("{source}{r}"));
            }
        }
        Ok(())
    }

    /// Slices must fit in the cardinality of what they slice.
    fn check_slice_counts(&self, derived: &StructureDefinition, elements: &[El]) -> Result<(), String> {
        let type_name = derived.type_tail();
        let mut slicers: HashMap<String, Counter> = HashMap::new();
        let mut reslicers: HashMap<String, Counter> = HashMap::new();
        let mut by_name: HashMap<String, Counter> = HashMap::new();
        for (i, ed) in elements.iter().enumerate() {
            let (path, slice, slicing) = (ed.path(), ed.slice_name(), ed.has_slicing());
            if slicing && slice.is_none() {
                slicers.insert(path.clone(), Counter::new(ed, i));
            } else if !slicing {
                let over = |p: &String| depth(p) >= depth(&path) && *p != path;
                for p in java_order(&slicers).into_iter().filter(over) {
                    let mut slicer = slicers.remove(&p).expect("listed");
                    self.check_reslices(&p, &mut slicer, &mut reslicers)?;
                    self.check_counts(&slicer)?;
                }
            }
            if path.contains('.') && !is_child(&path, type_name) {
                let (id, url) = (ed.id().unwrap_or_default(), derived.versioned_url());
                let text = format!("The element {id} in the profile '{url} doesn't have the right path (should start with {type_name}.");
                return Err(self.session.fatal(text));
            }
            let Some(slice) = slice else { continue };
            let id = ed.id().unwrap_or_default();
            let at = format!("StructureDefinition.snapshot.element[{i}]");
            let Some(slicer) = slicers.get_mut(&path) else {
                let text = format!("The element {id} launches straight into slicing without the slicing being set up properly first");
                self.report_ignorable(Severity::Error, at, text)?;
                continue;
            };
            let parent = slice.rsplit_once('/').map(|(p, _)| format!("{path}:{p}"));
            let resliced = parent.filter(|p| by_name.contains_key(p));
            by_name.insert(format!("{path}:{slice}"), Counter::new(ed, i));
            let counter = match resliced {
                Some(key) => {
                    let parent = &by_name[&key];
                    let new = Counter::new(&parent.focus, parent.index);
                    reslicers.entry(key).or_insert(new)
                }
                None => slicer,
            };
            if !counter.count(ed, &slice)? {
                let text = msg!("SNAPSHOT_DUPLICATE_SLICE_NAME", &slice, &id, i.to_string());
                self.report_ignorable(Severity::Error, at, text)?;
            }
        }
        for path in java_order(&slicers) {
            let mut slicer = slicers.remove(&path).expect("listed");
            self.check_reslices(&path, &mut slicer, &mut reslicers)?;
            self.check_counts(&slicer)?;
        }
        Ok(())
    }

    /// Checks the deepest reslices first. What they need counts towards the slice they are in.
    fn check_reslices(
        &self,
        path: &str,
        slicer: &mut Counter,
        reslicers: &mut HashMap<String, Counter>,
    ) -> Result<(), String> {
        let prefix = format!("{path}:");
        let mut keys = java_order(reslicers);
        keys.retain(|k| k.starts_with(&prefix));
        keys.sort_by_key(|k| std::cmp::Reverse(k.matches('/').count()));
        for key in keys {
            let resliced = reslicers.remove(&key).expect("listed");
            self.check_counts(&resliced)?;
            let own = resliced.focus.min();
            if resliced.min > own {
                let parent = key[prefix.len()..].rsplit_once('/').map(|(p, _)| format!("{prefix}{p}"));
                let parent = parent.and_then(|p| reslicers.get_mut(&p));
                parent.unwrap_or(slicer).min += resliced.min - own;
            }
        }
        Ok(())
    }

    fn check_counts(&self, counter: &Counter) -> Result<(), String> {
        let focus = &counter.focus;
        let base_max = focus.node().get("base").and_then(|b| text(b, "max"));
        if base_max.as_deref() == Some("1") {
            return Ok(());
        }
        let at = format!("StructureDefinition.snapshot.element[{}]", counter.index);
        let id = focus.id();
        if counter.min > focus.min() {
            if focus.auto_added_slicing.get() {
                focus.set_min(counter.min);
            } else if focus.max().is_none() || counter.min <= focus.max_as_int()? {
                let severity = match self.options.for_publication {
                    true => Severity::Error,
                    false => Severity::Information,
                };
                let text = msg!("SD_SLICE_MIN_EXCEEDS_SLICER", id.as_ref(), focus.min(), counter.min);
                self.report_ignorable(severity, at.clone(), text)?;
            }
        }
        if counter.max > focus.max_as_int()? {
            let text = msg!("SD_SLICE_MAX_EXCEEDS_SLICER", id, focus.max(), counter.max);
            self.report(Severity::Information, "value", &at, text)?;
        }
        Ok(())
    }

    /// The profiles on types must exist, and be for the type.
    fn check_type_profiles(&self, derived: &StructureDefinition, elements: &[El]) -> Result<(), String> {
        for (i, ed) in elements.iter().enumerate() {
            for t in ed.types() {
                for p in profiles(&t) {
                    let url = p.text().unwrap_or_default().to_string();
                    let mut found = self.find_profile(&url, derived)?;
                    let xver = self.context().xver();
                    if found.is_none() && xver.matches(&url) && xver.status(&url) == super::xver::Status::Valid {
                        found = xver.definition(&url).map(|sd| Found { sd, partial: false });
                    }
                    let Some(found) = found else {
                        let at = format!("StructureDefinition.snapshot.element[{i}]");
                        // An empty text is one, too, and there may be none.
                        let shown = p.text().unwrap_or("null");
                        let text = format!("The type of profile {shown} cannot be checked as the profile is not known");
                        self.report(Severity::Warning, "value", &at, text)?;
                        continue;
                    };
                    let sd = &found.sd;
                    let mut stated = working(&t).to_string();
                    if ed.path() == "Bundle.entry.response.outcome" {
                        stated = "OperationOutcome".into();
                    }
                    let inconsistent = || {
                        let text = format!("The profile {url} has type {} which is not consistent with the stated type {stated}", sd.type_name);
                        self.report(Severity::Error, "value", &derived.url, text)
                    };
                    let mut actual = sd.type_name.clone();
                    let element = p.extension(PROFILE_ELEMENT).is_some();
                    if element {
                        let id = profile_element(&p)?;
                        match sd.element_by_id(id.unwrap_or_default()) {
                            Some(e) => actual = e.type_summary(),
                            None => inconsistent()?,
                        }
                    }
                    if actual != stated && (element || !self.is_compatible(&stated, sd)?) {
                        inconsistent()?;
                    }
                }
            }
        }
        Ok(())
    }

    fn is_compatible(&self, base: &str, sd: &StructureDefinition) -> Result<bool, String> {
        let Some(wanted) = self.context().type_raw(base)? else {
            return Err(format!("Unknown type {base}"));
        };
        if wanted.type_name == sd.type_name {
            return Ok(true);
        }
        for t in try_chain(self.context().type_raw(&sd.type_name)?, |sd| self.raw_base_of(sd)) {
            let t = t?;
            if t.type_name == wanted.type_name || t.url == wanted.url {
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// What a structure is based on.
    pub fn raw_base_of(&self, sd: &Arc<StructureDefinition>) -> Result<Option<Arc<StructureDefinition>>, String> {
        let Some(base) = &sd.base else { return Ok(None) };
        Ok(self.find_profile(base, sd)?.map(|f| f.sd))
    }

    // Lookups of types by name.

    pub fn is_data_type(&self, name: &str) -> Result<bool, String> {
        Ok(match self.context().type_raw(name)? {
            Some(sd) => sd.kind == SdKind::Complex && !sd.constraint,
            None => false,
        })
    }

    pub fn is_constrained_data_type(&self, name: &str) -> Result<bool, String> {
        Ok(match self.context().type_raw(name)? {
            Some(sd) => sd.kind == SdKind::Complex && sd.constraint,
            None => matches!(name, "SimpleQuantity" | "MoneyQuantity"),
        })
    }

    pub fn is_primitive(&self, name: &str) -> Result<bool, String> {
        let sd = self.context().type_raw(name)?;
        Ok(sd.is_some_and(|sd| sd.kind == SdKind::Primitive))
    }

    /// The structure that describes the content of a type: its profile if it has one.
    pub fn profile_for_type(
        &self,
        t: &Node,
        source: &StructureDefinition,
    ) -> Result<Option<Found>, String> {
        if let Some(p) = first_profile(t) {
            if let Some(found) = self.find_profile(p.text().unwrap_or_default(), source)? {
                return Ok(Some(found));
            }
        }
        self.fetch_type(working(t))
    }
}

pub const PROFILE_ELEMENT: &str =
    "http://hl7.org/fhir/StructureDefinition/elementdefinition-profile-element";

/// The element of a profile that a reference to the profile names, as Java's getExtensionString gives it.
pub fn profile_element(profile: &tree::Primitive) -> Result<Option<&str>, String> {
    let Some(extra) = &profile.extra else { return Ok(None) };
    let mut found = extra.list("extension").iter().filter(|e| e.str_at("url") == Some(PROFILE_ELEMENT));
    let Some(first) = found.next() else { return Ok(None) };
    if found.next().is_some() {
        return Err(format!("Multiple matching extensions found for extension '{PROFILE_ELEMENT}'"));
    }
    match tree::choice(first, "value") {
        Some(v) if v.value.is_some_and(|v| v.as_object().is_some()) => {
            Err(format!("Extension '{PROFILE_ELEMENT}' could not be converted to a string"))
        }
        Some(v) => Ok(v.text()),
        None if tree::value_text(first).is_some() => Ok(Some("")),
        None => Err("Cannot invoke \"org.hl7.fhir.model.core.DataType.isPrimitive()\" because the return value of \"org.hl7.fhir.model.core.Extension.getValue()\" is null".into()),
    }
}

/// What the slices of an element add up to.
struct Counter {
    focus: El,
    index: usize,
    min: i32,
    max: i32,
    names: HashSet<String>,
}

impl Counter {
    fn new(focus: &El, index: usize) -> Counter {
        Counter { focus: focus.clone(), index, min: 0, max: 0, names: HashSet::new() }
    }

    /// Adds a slice. Returns false if there was one with its name.
    fn count(&mut self, slice: &El, name: &str) -> Result<bool, String> {
        self.min += slice.min();
        if self.max < i32::MAX {
            self.max = self.max.saturating_add(slice.max_as_int()?);
        }
        Ok(self.names.insert(name.to_string()))
    }
}

/// The keys in the order of a `HashMap` to which they were added in the order of the elements.
fn java_order(counters: &HashMap<String, Counter>) -> Vec<String> {
    let mut keys: Vec<&String> = counters.keys().collect();
    keys.sort_by_key(|k| counters[*k].index);
    hash_order(keys).into_iter().cloned().collect()
}

fn renamed(
    ed: &crate::definitions::ElementDefinition,
    from: &str,
    to: &str,
) -> Arc<crate::definitions::ElementDefinition> {
    let el = Element::from_definition(ed);
    el.set_text("id", &ed.id.replacen(from, to, 1));
    el.set_text("path", &ed.path.replacen(from, to, 1));
    el.into_definition()
}

fn in_current_context(path: &str, elements: &[El]) -> Option<El> {
    for e in elements.iter().rev() {
        let p = e.path();
        if p == path {
            return Some(e.clone());
        }
        let head = p.rfind('.').map_or(p.as_str(), |i| &p[..=i]);
        if !path.starts_with(head) {
            return None;
        }
    }
    None
}

fn last_child_for_parent(path: &str, elements: &[El]) -> Result<usize, String> {
    let parent = path.rsplit_once('.').map_or("", |(p, _)| p);
    let start = elements.iter().position(|e| e.path() == parent).ok_or_else(|| {
        format!("Unable to find parent path {parent} for element {path} (internal code error)")
    })?;
    let below = elements[start..].iter().take_while(|e| e.path().starts_with(parent)).count();
    Ok(start + below)
}

fn remove_prohibited_types(result: &Rc<RefCell<Vec<El>>>) {
    let elements = result.borrow();
    for (i, ed) in elements.iter().enumerate() {
        let types = ed.types();
        if types.len() < 2 {
            continue;
        }
        let path = ed.path();
        let slices: Vec<(String, bool)> = elements[i + 1..]
            .iter()
            .filter(|e| {
                let p = e.path();
                let named = stem(&path).and_then(|s| p.strip_prefix(s));
                p == path || named.is_some_and(|rest| !rest.is_empty() && !rest.contains('.'))
            })
            .filter_map(|e| match e.types().as_slice() {
                [only] => Some((working(only).to_string(), e.max().as_deref() == Some("0"))),
                _ => None,
            })
            .collect();
        let prohibited = |t: &Node| {
            let slice = slices.iter().find(|(code, _)| code == working(t));
            slice.is_some_and(|(_, prohibited)| *prohibited)
        };
        if types.iter().any(prohibited) {
            ed.set_types(types.iter().filter(|t| !prohibited(t)).cloned().collect());
        }
    }
}

fn tidy(node: &mut Node, specialization: bool) -> Result<(), String> {
    if node.get("mapping").is_some() {
        for m in tree::list_mut(node, "mapping") {
            if let Some(map) = m.str_at("map").map(|m| m.trim().to_string()) {
                tree::set_text(m, "map", &map);
            }
        }
    }
    if node.get("constraint").is_some() {
        for c in tree::list_mut(node, "constraint") {
            if c.str_at("source").is_none() && tree::has(c, "source") {
                return Err("Cannot invoke \"String.contains(java.lang.CharSequence)\" because \"ref\" is null".into());
            }
            let source = c.str_at("source").filter(|s| !s.is_empty() && !is_absolute_url(s)).map(|s| {
                match s.split_once('.') {
                    Some((type_name, _)) => format!("{}#{s}", type_url(type_name)),
                    None => type_url(s),
                }
            });
            if let Some(source) = source {
                tree::set_text(c, "source", &source);
            }
        }
    }
    if specialization && !tree::has(node, "base") {
        let mut base = tree::object();
        for name in ["path", "min", "max"] {
            tree::copy_element(node, &mut base, name);
        }
        tree::set(node, "base", base);
    }
    Ok(())
}

/// An inherited slice for a type that is no longer allowed cannot be used.
fn prohibit_excluded_type_slices(elements: &[El]) {
    let mut slicers: HashMap<String, El> = HashMap::new();
    for ed in elements {
        let path = ed.path();
        if !ed.has_slice_name() {
            if is_type_slicing(&ed.node()) {
                slicers.insert(path, ed.clone());
            } else {
                slicers.remove(&path);
            }
            continue;
        }
        let Some(slicer) = slicers.get(&path) else { continue };
        let types = ed.types();
        let [only] = types.as_slice() else { continue };
        let allowed = slicer.types();
        let allowed = allowed.is_empty() || allowed.iter().any(|t| working(t) == working(only));
        if !allowed && ed.max().as_deref() != Some("0") && ed.min() == 0 {
            ed.set_text("max", "0");
        }
    }
}

fn element_id(path: &str, slices: &HashMap<String, String>) -> String {
    let mut id = String::new();
    let mut end = 0;
    for part in split(path, '.') {
        let first = end == 0;
        end += part.len() + usize::from(!first);
        if first {
            id += part;
            continue;
        }
        id.push('.');
        id += &part.replace('_', "-");
        if let Some(slice) = slices.get(&path[..end]) {
            id.push(':');
            id += slice;
        }
    }
    id
}

/// Whether something limited to some versions of FHIR applies to this one.
pub fn applies_to_version(node: &Node, version: &str) -> Result<bool, String> {
    let url = "http://hl7.org/fhir/StructureDefinition/version-specific-use";
    let Some(ext) = tree::extension(node, url) else { return Ok(true) };
    version::applies(tree::extension_text(ext, "startFhirVersion"), tree::extension_text(ext, "endFhirVersion"), version)
}

/// The names in an expression of the form `(a | b).count() <= 1`, which allows one of them.
fn choice_group(expression: &str) -> Option<Vec<String>> {
    let rest = expression.trim().strip_prefix('(')?;
    let (names, rest) = rest.split_once(')')?;
    let names: Vec<String> = names.split('|').map(|n| n.trim().trim_matches('`').to_string()).collect();
    let is_name = |n: &String| {
        let start = n.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_');
        start && n.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
    };
    if !names.iter().all(is_name) {
        return None;
    }
    // Anything applied to the group must be functions or names, and then the comparison.
    let mut rest = rest.trim_start();
    while let Some(after) = rest.strip_prefix('.') {
        let end = after.find(|c: char| !c.is_ascii_alphanumeric()).unwrap_or(after.len());
        rest = after[end..].trim_start();
        if let Some(args) = rest.strip_prefix('(') {
            let (args, after) = args.split_once(')')?;
            if args.contains('(') {
                return None;
            }
            rest = after.trim_start();
        }
    }
    let value = rest.strip_prefix("<=").or(rest.strip_prefix('='))?;
    (value.trim() == "1").then_some(names)
}

fn check_root_type(derived: &StructureDefinition) -> Result<(), String> {
    let Some(root) = derived.differential.first() else { return Ok(()) };
    if !root.path.contains('.') && !root.types.is_empty() && derived.kind != SdKind::Logical {
        return Err(msg!("type_on_first_differential_element"));
    }
    Ok(())
}

/// A slice name can be used once for an element.
fn check_slice_names(elements: &[El], url: &str) -> Result<(), String> {
    let mut seen = HashSet::new();
    let mut stack: Vec<(String, String)> = Vec::new();
    for ed in elements {
        let path = ed.path();
        while stack.last().is_some_and(|(p, _)| !is_child(&path, p)) {
            stack.pop();
        }
        let mut key = match stack.last() {
            Some((p, k)) => format!("{k}{}", &path[p.len()..]),
            None => path.clone(),
        };
        if ed.has_slice_name() {
            let slice = ed.slice_name().unwrap_or_else(|| "null".into());
            key = format!("{key}:{slice}");
            if !seen.insert(key.clone()) {
                return Err(msg!("SNAPSHOT_DIFF_DUPLICATE_SLICE_NAME", slice, path, url));
            }
        }
        stack.push((path, key));
    }
    Ok(())
}

/// In R4, an empty item of an aggregation is nothing at all after the conversion, and Java cannot copy that.
fn check_aggregations(elements: &[Arc<crate::definitions::ElementDefinition>]) -> Result<(), String> {
    let has_nothing = |t: &crate::definitions::TypeRef| {
        tree::primitives(&t.source, "aggregation").iter().any(|a| a.value.is_none() && a.extra.is_none())
    };
    if !elements.iter().flat_map(|e| &e.types).any(has_nothing) {
        return Ok(());
    }
    Err("Cannot invoke \"org.hl7.fhir.model.Base.copy(java.util.EnumSet)\" because \"e\" is null".into())
}

fn check_paths(elements: &[El], type_name: &str, url: &str) -> Result<(), String> {
    let root = url_tail(type_name);
    for ed in elements {
        let path = ed.path();
        if path.is_empty() {
            // For Java a path with extensions alone is there, but has no value.
            return Err(match tree::extra(&ed.node(), "path").is_some_and(|e| !tree::is_empty(e)) {
                true => msg!("No_path_value_on_element_in_differential_in_", url),
                false => msg!("No_path_on_element_in_differential_in_", url),
            });
        }
        // Java never clears the flag that allows the root path, so it is accepted anywhere.
        if path != root && !is_child(&path, root) {
            let hint = format!(" (or be '{root}')");
            return Err(msg!("Illegal_path__in_differential_in__must_start_with_", &path, url, root, hint));
        }
        if !path.contains('.') {
            continue;
        }
        for part in split(&path, '.') {
            if part.is_empty() {
                return Err(msg!("Illegal_path__in_differential_in__name_portion_mising_", &path, url));
            }
            if part.encode_utf16().count() > 64 {
                let id = "Illegal_path__in_differential_in__name_portion_exceeds_64_chars_in_length";
                return Err(msg!(id, &path, url));
            }
            for c in part.chars() {
                if c.is_whitespace() {
                    let id = "Illegal_path__in_differential_in__no_unicode_whitespace";
                    return Err(msg!(id, &path, url));
                }
                if ",:;'\"/|?!@#$%^&*(){}".contains(c) || !(' '..='z').contains(&c) {
                    let id = "Illegal_path__in_differential_in__illegal_character_";
                    return Err(msg!(id, &path, url, c.to_string()));
                }
            }
            if stem(part).unwrap_or(part).contains(['[', ']']) {
                return Err(msg!("Illegal_path__in_differential_in__illegal_characters_", &path, url));
            }
        }
    }
    Ok(())
}

/// What kinds of constraint make sense on a type: `can-bind`, `has-length`, `has-range`,
/// `is-continuous`, `has-size` and others. `None` if nothing is known about the type.
pub fn type_characteristics(context: &Context, type_name: &str) -> Option<Vec<String>> {
    let url = "http://hl7.org/fhir/StructureDefinition/structuredefinition-type-characteristics";
    let sd = context.type_raw(type_name).ok().flatten();
    if let Some(sd) = sd.filter(|sd| sd.has_extension(&[url])) {
        let extensions = sd.source.list("extension").iter().filter(|e| e.str_at("url") == Some(url));
        return Some(extensions.filter_map(|e| Some(tree::choice(e, "value")?.text()?.to_string())).collect());
    }
    let known = known_characteristics(type_name)?;
    Some(known.split_whitespace().map(str::to_string).collect())
}

/// The characteristics of the core types, for when their definitions do not say.
pub fn known_characteristics(type_name: &str) -> Option<&'static str> {
    Some(match type_name {
        "integer" | "integer64" | "date" | "positiveInt" | "unsignedInt" => "has-range has-length",
        "decimal" | "instant" | "dateTime" | "time" => "has-range is-continuous has-length",
        "base64Binary" => "has-size",
        "string" => "has-length do-translations can-bind",
        "uri" | "code" | "oid" | "url" | "uuid" => "has-length can-bind",
        "canonical" => "has-target has-length",
        "id" => "has-length",
        "markdown" => "do-translations has-length",
        "Address" => "do-translations",
        "Age" | "Distance" | "Duration" | "Quantity" | "MoneyQuantity" | "SimpleQuantity" => {
            "has-range is-continuous can-bind has-units"
        }
        "Attachment" => "has-size do-translations",
        "CodeableConcept" | "Coding" => "can-bind do-translations",
        "CodeableReference" => "has-target can-bind do-translations",
        "Count" => "has-range",
        "Money" => "has-range is-continuous",
        "Range" => "has-units can-bind",
        "Ratio" | "RatioRange" => "has-units",
        "Reference" => "has-target",
        "Extension" => "can-bind",
        "boolean" | "xhtml" | "Annotation" | "ContactPoint" | "HumanName" | "Identifier" | "Period"
        | "SampledData" | "Signature" | "Timing" | "ContactDetail" | "Contributor"
        | "DataRequirement" | "Expression" | "ParameterDefinition" | "RelatedArtifact"
        | "TriggerDefinition" | "UsageContext" | "Dosage" | "Meta" | "Resource" | "Narrative"
        | "MarketingStatus" | "ExtendedContactDetail" | "VirtualServiceDetail" | "Availability"
        | "MonetaryComponent" | "ElementDefinition" | "BackboneElement" | "Element" | "Base" => "",
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recognises_choice_groups() {
        let names = |e: &str| choice_group(e).map(|g| g.join(","));
        assert_eq!(names("(a | b | c).count() <= 1").as_deref(), Some("a,b,c"));
        assert_eq!(names("(a|b).count() = 1").as_deref(), Some("a,b"));
        assert_eq!(names("(a.x | b).count() = 1"), None);
        assert_eq!(names("(a | b).count() = 1 or c"), None);
        assert_eq!(names("a.exists() = 1"), None);
    }

    #[test]
    fn ids_name_slices() {
        let slices = HashMap::from([("A.b".to_string(), "s".to_string()), ("A.b.c_d".into(), "t".into())]);
        assert_eq!(element_id("A.b.c_d.e", &slices), "A.b:s.c-d:t.e");
    }

    #[test]
    fn limits_versions() {
        let ext = r#"{"extension":[{"url":"http://hl7.org/fhir/StructureDefinition/version-specific-use",
            "extension":[{"url":"startFhirVersion","valueCode":"4.0"},{"url":"endFhirVersion","valueCode":"4.3"}]}]}"#;
        let node = crate::json::parse(ext).unwrap();
        let applies = |v| applies_to_version(&node, v).unwrap();
        assert!(applies("4.0.1") && applies("4.3.0"));
        assert!(!applies("5.0.0") && !applies("3.0.2"));
    }
}
